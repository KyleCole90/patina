//! Queries for discussion-checkpoint parents and discussion entries in
//! `Api::V1::Submission#submission_json`.

use chrono::NaiveDateTime;
use sqlx::PgPool;

/// `assignment.discussion_topic`: `has_one` with `root_topic_id IS NULL ORDER BY created_at`
/// (no workflow filter). Returns `(id, group_category_id, reply_to_entry_required_count)`.
pub async fn assignment_root_topic(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<(i64, Option<i64>, i32)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, group_category_id, reply_to_entry_required_count
         FROM public.discussion_topics
         WHERE assignment_id = $1 AND root_topic_id IS NULL
         ORDER BY created_at, id LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

/// `assignment.sub_assignments` (`-> { active }`, no ORDER BY). Postgres returns these in
/// physical order for every non-parallel plan (seq, index, bitmap), so `ORDER BY ctid`
/// reproduces Rails' order on the same table state. Returns `(id, sub_assignment_tag)`.
pub async fn active_sub_assignments(
    pool: &PgPool,
    parent_id: i64,
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, sub_assignment_tag FROM public.assignments
         WHERE parent_assignment_id = $1 AND type = 'SubAssignment'
           AND workflow_state <> 'deleted'
         ORDER BY ctid",
    )
    .bind(parent_id)
    .fetch_all(pool)
    .await
}

#[derive(Debug, sqlx::FromRow)]
pub struct SubSubmissionRow {
    pub id: i64,
    pub workflow_state: String,
    pub published_grade: Option<String>,
    pub published_score: Option<f64>,
}

/// `sub_assignment.submissions.find_by(user_id:)` (active) and whether any row exists.
pub async fn sub_submission_for_user(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
) -> Result<(Option<SubSubmissionRow>, bool), sqlx::Error> {
    let rows: Vec<SubSubmissionRow> = sqlx::query_as(
        "SELECT id, workflow_state, published_grade, published_score::float8 AS published_score
         FROM public.submissions
         WHERE assignment_id = $1 AND user_id = $2 ORDER BY id",
    )
    .bind(assignment_id)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    let any = !rows.is_empty();
    Ok((rows.into_iter().find(|r| r.workflow_state != "deleted"), any))
}

/// `discussion_topic.discussion_entries.non_top_level_for_user(user)
///  .order(created_at: :asc).offset(n - 1).limit(1).pick(:created_at)`.
pub async fn nth_reply_created_at(
    pool: &PgPool,
    topic_id: i64,
    user_id: i64,
    n: i32,
) -> Result<Option<NaiveDateTime>, sqlx::Error> {
    let row: Option<(Option<NaiveDateTime>,)> = sqlx::query_as(
        "SELECT created_at FROM public.discussion_entries
         WHERE discussion_topic_id = $1 AND user_id = $2
           AND workflow_state <> 'deleted' AND root_entry_id IS NOT NULL
         ORDER BY created_at, created_at OFFSET $3 LIMIT 1",
    )
    .bind(topic_id)
    .bind(user_id)
    .bind(i64::from(n - 1))
    .fetch_optional(pool)
    .await?;
    Ok(row.and_then(|r| r.0))
}

/// `discussion_topic.discussion_entries.active.for_user(user)` ids, by `created_at`.
pub async fn active_entry_ids_for_user(
    pool: &PgPool,
    topic_id: i64,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.discussion_entries
         WHERE discussion_topic_id = $1 AND user_id = $2 AND workflow_state <> 'deleted'
         ORDER BY created_at, id",
    )
    .bind(topic_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// A group topic's entries for a user: `DiscussionEntry.active.where(discussion_topic_id:
/// topic.child_topics.select(:id)).for_user(user_id).sort_by(&:created_at)`.
pub async fn active_child_topic_entry_ids_for_user(
    pool: &PgPool,
    root_topic_id: i64,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT e.id FROM public.discussion_entries e
         WHERE e.discussion_topic_id IN (SELECT t.id FROM public.discussion_topics t WHERE t.root_topic_id = $1)
           AND e.user_id = $2 AND e.workflow_state <> 'deleted'
         ORDER BY e.created_at, e.id",
    )
    .bind(root_topic_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}
