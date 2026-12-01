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
