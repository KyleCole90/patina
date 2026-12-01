//! Rows the LLM-backed discussion actions read and write before their call.

use chrono::NaiveDateTime;
use sqlx::PgPool;

/// Whether the topic has any summary of this config version with no parent
/// (`fetch_or_create_summary` would reuse one whose content hash matches).
pub async fn root_summary_exists(pool: &PgPool, topic_id: i64, llm_config_version: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.discussion_topic_summaries \
         WHERE discussion_topic_id = $1 AND llm_config_version = $2 AND parent_id IS NULL)",
    )
    .bind(topic_id)
    .bind(llm_config_version)
    .fetch_one(pool)
    .await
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
    sqlx::query_scalar(
        "INSERT INTO public.error_reports (backtrace, message, created_at, updated_at, email, data, category) \
         VALUES ('', $1, $2, $2, $3, $4, $5) RETURNING id",
    )
    .bind(message)
    .bind(now)
    .bind(email)
    .bind(data)
    .bind(category)
    .fetch_one(pool)
    .await
}

/// `unprocessed_entries`' candidates: the topic's live root entries by the course's
/// active students, as `root_discussion_entries.where(user_id:)` reads them (no ORDER BY).
pub async fn insight_candidate_entries(pool: &PgPool, topic_id: i64, course_id: i64) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id FROM public.discussion_entries \
         WHERE discussion_topic_id = $1 AND parent_id IS NULL AND workflow_state <> 'deleted' \
           AND user_id IN (SELECT user_id FROM public.enrollments \
                           WHERE course_id = $2 AND workflow_state <> 'deleted' AND type = 'StudentEnrollment')",
    )
    .bind(topic_id)
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Whether any insight entry for these discussion entries stores a hash that could be a
/// `hash_for_dynamic_content` value (64 lowercase hex digits).
pub async fn insight_entries_have_real_hash(pool: &PgPool, topic_id: i64, entry_ids: &[i64]) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.discussion_topic_insight_entries \
         WHERE discussion_topic_id = $1 AND discussion_entry_id = ANY($2) AND dynamic_content_hash ~ '^[0-9a-f]{64}$')",
    )
    .bind(topic_id)
    .bind(entry_ids)
    .fetch_one(pool)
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
