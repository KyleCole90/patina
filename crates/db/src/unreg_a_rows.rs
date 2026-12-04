//! Rows the routes-unreg-a ports read (block editor templates, date details).

use sqlx::PgPool;

/// `user.pseudonym&.account_id`: `has_one :pseudonym, -> { where("workflow_state<>'deleted'").ordered }`.
/// `None` means `User#account` falls back to `Account.default`.
pub async fn user_pseudonym_account(pool: &PgPool, user_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT account_id FROM public.pseudonyms WHERE user_id = $1 AND workflow_state <> 'deleted' \
         ORDER BY position, id LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// `@context.context_modules.not_deleted.find(id)`: `(id, unlock_at, migration_id)`.
pub async fn course_module(
    pool: &PgPool,
    course_id: i64,
    id: i64,
) -> Result<Option<(i64, Option<chrono::NaiveDateTime>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, unlock_at, migration_id FROM public.context_modules \
         WHERE context_id = $1 AND context_type = 'Course' AND workflow_state <> 'deleted' AND id = $2",
    )
    .bind(course_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `@context.attachments.not_deleted.find(id)` found a row.
pub async fn course_attachment_exists(pool: &PgPool, course_id: i64, id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.attachments \
         WHERE context_id = $1 AND context_type = 'Course' AND file_state <> 'deleted' AND id = $2)",
    )
    .bind(course_id)
    .bind(id)
    .fetch_one(pool)
    .await
}
