//! What `Submission#resubmit_to_turnitin` reads and writes.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

#[derive(Debug, FromRow)]
pub struct TurnitinSubmission {
    pub id: i64,
    pub user_id: i64,
    pub submission_type: Option<String>,
    pub attempt: Option<i32>,
    pub group_id: Option<i64>,
    pub turnitin_data: Option<String>,
}

pub async fn submission(pool: &PgPool, id: i64) -> Result<Option<TurnitinSubmission>, sqlx::Error> {
    sqlx::query_as("SELECT id, user_id, submission_type, attempt, group_id, turnitin_data FROM public.submissions WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// One account of a course's chain: `turnitin_account_id`, whether a shared secret is
/// stored, `settings`, and its parent.
#[derive(Debug, FromRow)]
pub struct TurnitinAccount {
    pub turnitin_account_id: Option<String>,
    pub has_secret: bool,
    pub settings: Option<String>,
    pub parent_account_id: Option<i64>,
}

pub async fn account(pool: &PgPool, id: i64) -> Result<Option<TurnitinAccount>, sqlx::Error> {
    sqlx::query_as(
        "SELECT turnitin_account_id, COALESCE(turnitin_crypted_secret, '') <> '' AS has_secret, settings, parent_account_id \
         FROM public.accounts WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `Canvas::Plugin.find(:vericite).enabled?`: an enabled setting.
pub async fn vericite_enabled(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM public.plugin_settings WHERE name = 'vericite' AND disabled IS NOT TRUE)")
        .fetch_one(pool)
        .await
}

/// Non-permanent "grading" ignores on the assignment (`delete_ignores` may delete them).
pub async fn grading_ignores_exist(pool: &PgPool, assignment_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.ignores WHERE asset_type = 'Assignment' AND asset_id = $1 \
         AND purpose = 'grading' AND permanent = false)",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

/// The `save`: `turnitin_data` (when it changed) and `updated_at`, then
/// `touch_user` and `delete_ignores`' "submitting" ignore.
pub async fn save(
    pool: &PgPool,
    submission_id: i64,
    turnitin_data: Option<&str>,
    user_id: i64,
    assignment_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if let Some(data) = turnitin_data {
        sqlx::query("UPDATE public.submissions SET turnitin_data = $2, updated_at = $3 WHERE id = $1")
            .bind(submission_id)
            .bind(data)
            .bind(now)
            .execute(pool)
            .await?;
    }
    sqlx::query(
        "DELETE FROM public.ignores WHERE asset_type = 'Assignment' AND asset_id = $1 AND user_id = $2 AND purpose = 'submitting'",
    )
    .bind(assignment_id)
    .bind(user_id)
    .execute(pool)
    .await?;
    sqlx::query("UPDATE public.users SET updated_at = $2 WHERE id = $1").bind(user_id).bind(now).execute(pool).await?;
    Ok(())
}
