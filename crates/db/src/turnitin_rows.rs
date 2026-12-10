//! What `Submission#resubmit_to_turnitin` reads and writes.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

#[derive(Debug, FromRow)]
pub struct TurnitinSubmission {
    pub id: i64,
    pub user_id: i64,
    pub submission_type: Option<String>,
    pub excused: Option<bool>,
    pub attempt: Option<i32>,
    pub group_id: Option<i64>,
    pub attachment_id: Option<i64>,
    pub attachment_ids: Option<String>,
    pub turnitin_data: Option<String>,
}

pub async fn submission(pool: &PgPool, id: i64) -> Result<Option<TurnitinSubmission>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, submission_type, excused, attempt, group_id, attachment_id, attachment_ids, turnitin_data \
         FROM public.submissions WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `Submission#attachments`: attachments linked via `attachment_associations` whose
/// ids appear in `attachment_ids_for_version`.
pub async fn submission_attachments(pool: &PgPool, submission_id: i64, ids: &[i64]) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT a.id, a.content_type FROM public.attachments a \
         WHERE a.id IN ( \
           SELECT aa.attachment_id FROM public.attachment_associations aa \
           WHERE aa.context_type = 'Submission' AND aa.context_id = $1 AND aa.attachment_id = ANY($2) \
         )",
    )
    .bind(submission_id)
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `assignment.vericite_enabled?`.
pub async fn assignment_vericite_enabled(pool: &PgPool, assignment_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT COALESCE(vericite_enabled, false) FROM public.assignments WHERE id = $1")
        .bind(assignment_id)
        .fetch_optional(pool)
        .await
        .map(|v| v.unwrap_or(false))
}

#[derive(Debug, FromRow)]
pub struct ExternalToolTagRow {
    pub content_id: Option<i64>,
    pub content_type: Option<String>,
    pub url: Option<String>,
}

/// `assignment.external_tool_tag`: active `content_tags` with `content_type = 'ContextExternalTool'`.
pub async fn assignment_external_tool_tag(pool: &PgPool, assignment_id: i64) -> Result<Option<ExternalToolTagRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT content_id, content_type, url FROM public.content_tags \
         WHERE context_type = 'Assignment' AND context_id = $1 \
           AND content_type = 'ContextExternalTool' AND workflow_state <> 'deleted' \
         ORDER BY id LIMIT 1",
    )
    .bind(assignment_id)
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

/// The `save`: `turnitin_data` (when it changed) and `updated_at`, then
/// `touch_user` and `delete_ignores` (`submitting` and non-permanent `grading` ignores).
#[allow(clippy::too_many_arguments)]
pub async fn save(
    pool: &PgPool,
    submission_id: i64,
    turnitin_data: Option<&str>,
    user_id: i64,
    assignment_id: i64,
    has_submission_or_excused: bool,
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
    if has_submission_or_excused {
        sqlx::query(
            "DELETE FROM public.ignores WHERE asset_type = 'Assignment' AND asset_id = $1 AND user_id = $2 AND purpose = 'submitting'",
        )
        .bind(assignment_id)
        .bind(user_id)
        .execute(pool)
        .await?;
        let any_needs_grading: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM public.submissions
                WHERE assignment_id = $1
                  AND submission_type IS NOT NULL
                  AND (excused = FALSE OR excused IS NULL)
                  AND (workflow_state = 'pending_review'
                       OR (workflow_state IN ('submitted', 'graded')
                           AND (score IS NULL OR grade_matches_current_submission = FALSE)))
             )",
        )
        .bind(assignment_id)
        .fetch_one(pool)
        .await?;
        if !any_needs_grading {
            sqlx::query(
                "DELETE FROM public.ignores
                 WHERE asset_type = 'Assignment' AND asset_id = $1
                   AND purpose = 'grading' AND permanent = FALSE",
            )
            .bind(assignment_id)
            .execute(pool)
            .await?;
        }
    }
    sqlx::query("UPDATE public.users SET updated_at = $2 WHERE id = $1").bind(user_id).bind(now).execute(pool).await?;
    Ok(())
}
