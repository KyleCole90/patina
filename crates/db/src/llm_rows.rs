//! Rows the LLM-backed discussion actions read and write.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

#[derive(Debug, FromRow)]
pub struct TopicForLlm {
    pub id: i64,
    pub context_id: i64,
    pub user_id: Option<i64>,
    pub title: Option<String>,
    pub message: Option<String>,
    pub summary_enabled: Option<bool>,
}

pub async fn topic_for_llm(pool: &PgPool, topic_id: i64) -> Result<Option<TopicForLlm>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_id, user_id, title, message, summary_enabled \
         FROM public.discussion_topics WHERE id = $1",
    )
    .bind(topic_id)
    .fetch_optional(pool)
    .await
}

/// `course.enrollments.active.select(:user_id, :type)` (no ORDER BY, matching Rails).
pub async fn active_course_enrollments(pool: &PgPool, course_id: i64) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT user_id, type FROM public.enrollments \
         WHERE course_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

#[derive(Debug, FromRow)]
pub struct SummaryEntryRow {
    pub id: i64,
    pub parent_id: Option<i64>,
    pub user_id: Option<i64>,
    pub message: Option<String>,
}

/// `topic.discussion_entries.active` (no ORDER BY, matching Rails).
pub async fn active_topic_entries(pool: &PgPool, topic_id: i64) -> Result<Vec<SummaryEntryRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, parent_id, user_id, message FROM public.discussion_entries \
         WHERE discussion_topic_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(topic_id)
    .fetch_all(pool)
    .await
}

#[derive(Debug, FromRow)]
pub struct ExistingSummary {
    pub id: i64,
    pub summary: String,
}

/// `topic.summaries.where(llm_config_version:, dynamic_content_hash:, parent:).order(created_at: :desc).first`.
pub async fn find_matching_summary(
    pool: &PgPool,
    topic_id: i64,
    llm_config_version: &str,
    dynamic_content_hash: &str,
    parent_id: Option<i64>,
) -> Result<Option<ExistingSummary>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, summary FROM public.discussion_topic_summaries \
         WHERE discussion_topic_id = $1 AND llm_config_version = $2 AND dynamic_content_hash = $3 \
           AND parent_id IS NOT DISTINCT FROM $4 \
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(topic_id)
    .bind(llm_config_version)
    .bind(dynamic_content_hash)
    .bind(parent_id)
    .fetch_optional(pool)
    .await
}

pub struct NewSummary<'a> {
    pub root_account_id: i64,
    pub discussion_topic_id: i64,
    pub llm_config_version: &'a str,
    pub dynamic_content_hash: &'a str,
    pub user_id: i64,
    pub user_input: Option<&'a str>,
    pub summary: &'a str,
    pub input_tokens: i32,
    pub output_tokens: i32,
    pub generation_time: f64,
    pub parent_id: Option<i64>,
    pub locale: Option<&'a str>,
    pub now: NaiveDateTime,
}

pub async fn insert_summary(pool: &PgPool, s: &NewSummary<'_>) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, s.root_account_id).await?;
    let __res = {
    sqlx::query_scalar(
        "INSERT INTO discussion_topic_summaries \
         (root_account_id, discussion_topic_id, llm_config_version, dynamic_content_hash, \
          user_id, user_input, summary, input_tokens, output_tokens, generation_time, \
          parent_id, locale, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $13) \
         RETURNING id",
    )
    .bind(scope.stored(s.root_account_id)?)
    .bind(scope.stored(s.discussion_topic_id)?)
    .bind(s.llm_config_version)
    .bind(s.dynamic_content_hash)
    .bind(scope.stored(s.user_id)?)
    .bind(s.user_input)
    .bind(s.summary)
    .bind(s.input_tokens)
    .bind(s.output_tokens)
    .bind(s.generation_time)
    .bind(scope.stored_opt(s.parent_id)?)
    .bind(s.locale)
    .bind(s.now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    let __res = scope.returned(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn enable_topic_summary(pool: &PgPool, topic_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, topic_id).await?;
    let __res = {
    sqlx::query("UPDATE discussion_topics SET summary_enabled = true, updated_at = $2 WHERE id = $1")
        .bind(scope.stored(topic_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `ErrorReport.log_exception` for `Canvas::Errors.capture_exception(type, e)`:
/// the request's context hash is in `data`, and no request columns are set.
pub async fn insert_captured_error_report(
    pool: &PgPool,
    category: &str,
    message: &str,
    email: &str,
    data: &str,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let mut tx = crate::shards::begin_write(pool).await?;
    let __res = {
    sqlx::query_scalar(
        "INSERT INTO error_reports (backtrace, message, created_at, updated_at, email, data, category) \
         VALUES ('', $1, $2, $2, $3, $4, $5) RETURNING id",
    )
    .bind(message)
    .bind(now)
    .bind(email)
    .bind(data)
    .bind(category)
    .fetch_one(&mut *tx)
    .await

    }?;
    tx.commit().await?;
    Ok(__res)
}

#[derive(Debug, FromRow)]
pub struct InsightCandidateEntry {
    pub id: i64,
    pub user_id: i64,
    pub message: Option<String>,
    pub attachment_id: Option<i64>,
    pub att_display_name: Option<String>,
    pub att_filename: Option<String>,
    pub att_content_type: Option<String>,
    pub att_word_count: Option<i32>,
}

/// `unprocessed_entries`' candidates: the topic's live root entries by the course's
/// active students, with their attachment metadata for `PromptPresenter#content_for_insight`.
pub async fn insight_candidate_entries(pool: &PgPool, topic_id: i64, course_id: i64) -> Result<Vec<InsightCandidateEntry>, sqlx::Error> {
    sqlx::query_as(
        "SELECT de.id, de.user_id, de.message, de.attachment_id, \
                a.display_name AS att_display_name, a.filename AS att_filename, \
                a.content_type AS att_content_type, a.word_count AS att_word_count \
         FROM public.discussion_entries de \
         LEFT JOIN public.attachments a ON a.id = de.attachment_id \
         WHERE de.discussion_topic_id = $1 AND de.parent_id IS NULL AND de.workflow_state <> 'deleted' \
           AND de.user_id IN (SELECT user_id FROM public.enrollments \
                              WHERE course_id = $2 AND workflow_state <> 'deleted' AND type = 'StudentEnrollment')",
    )
    .bind(topic_id)
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Existing `(discussion_entry_id, dynamic_content_hash)` pairs in `discussion_topic_insight_entries`.
pub async fn existing_insight_entry_hashes(
    pool: &PgPool,
    topic_id: i64,
    entry_ids: &[i64],
    hashes: &[String],
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    if entry_ids.is_empty() || hashes.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT discussion_entry_id, dynamic_content_hash \
         FROM public.discussion_topic_insight_entries \
         WHERE discussion_topic_id = $1 AND discussion_entry_id = ANY($2) AND dynamic_content_hash = ANY($3)",
    )
    .bind(topic_id)
    .bind(entry_ids)
    .bind(hashes)
    .fetch_all(pool)
    .await
}

/// `course.locale`.
pub async fn course_locale(pool: &PgPool, course_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT locale FROM public.courses WHERE id = $1").bind(course_id).fetch_optional(pool).await.map(Option::flatten)
}

/// `processed_entries`: the latest insight entry per discussion entry in this locale,
/// as (its entry's `workflow_state`, its entry's `user_id`).
pub async fn processed_insight_entries(
    pool: &PgPool,
    topic_id: i64,
    insight_id: i64,
    locale: &str,
) -> Result<Vec<(String, Option<i64>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT state, user_id FROM ( \
           SELECT DISTINCT ON (ie.discussion_entry_id) de.workflow_state AS state, de.user_id, ie.discussion_entry_id \
           FROM public.discussion_topic_insight_entries ie \
           JOIN public.discussion_entries de ON de.id = ie.discussion_entry_id \
           WHERE ie.discussion_topic_id = $1 AND ie.locale = $2 \
             AND (de.workflow_state <> 'deleted' OR ie.discussion_topic_insight_id = $3) \
           ORDER BY ie.discussion_entry_id ASC, ie.created_at DESC) latest \
         ORDER BY discussion_entry_id",
    )
    .bind(topic_id)
    .bind(locale)
    .bind(insight_id)
    .fetch_all(pool)
    .await
}

pub async fn save_insight(
    pool: &PgPool,
    insight: i64,
    topic: i64,
    entry: i64,
    root: i64,
    locale: &str,
    hash: &str,
    evaluation: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO discussion_topic_insight_entries
        (discussion_topic_insight_id, discussion_topic_id, discussion_entry_id, discussion_entry_version_id,root_account_id,locale,dynamic_content_hash,ai_evaluation,created_at,updated_at)
        VALUES ($1,$2,$3,(SELECT id FROM discussion_entry_versions WHERE discussion_entry_id=$3 ORDER BY version DESC LIMIT 1),$4,$5,$6,$7::jsonb,$8,$8)")
        .bind(insight).bind(topic).bind(entry).bind(root).bind(locale).bind(hash).bind(evaluation).bind(now).execute(pool).await?;
    Ok(())
}
