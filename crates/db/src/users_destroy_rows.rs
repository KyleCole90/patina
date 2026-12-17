//! Rows for `users#destroy` (`User#destroy`, `remove_from_root_account(:all)`).

use chrono::NaiveDateTime;
use sqlx::{PgConnection, PgPool};

pub struct DestroyScope {
    /// `(id, account_id)` of active pseudonyms, by `[position, id]`
    pub pseudonyms: Vec<(i64, i64)>,
    /// `(id, root_account_id)` of active account users
    pub account_users: Vec<(i64, i64)>,
    /// enrollments, group memberships, observer links or eportfolios
    pub cascades: bool,
}

pub async fn destroy_scope(pool: &PgPool, user_id: i64) -> Result<DestroyScope, sqlx::Error> {
    let pseudonyms = sqlx::query_as(
        "SELECT id, account_id FROM public.pseudonyms
         WHERE user_id = $1 AND workflow_state <> 'deleted' ORDER BY position NULLS LAST, id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    let account_users = sqlx::query_as(
        "SELECT id, root_account_id FROM public.account_users
         WHERE user_id = $1 AND workflow_state <> 'deleted' ORDER BY id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    let cascades = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.enrollments WHERE user_id = $1)
             OR EXISTS (SELECT 1 FROM public.group_memberships WHERE user_id = $1 AND workflow_state <> 'deleted')
             OR EXISTS (SELECT 1 FROM public.user_observers WHERE (user_id = $1 OR observer_id = $1) AND workflow_state <> 'deleted')
             OR EXISTS (SELECT 1 FROM public.eportfolios WHERE user_id = $1 AND workflow_state <> 'deleted')",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(DestroyScope { pseudonyms, account_users, cascades })
}

/// `update_account_associations` once no login, enrollment or admin row is left.
pub async fn delete_all_user_associations(conn: &mut PgConnection, user_id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM user_account_associations WHERE user_id = $1")
        .bind(user_id)
        .execute(conn)
        .await
        .map(drop)
}

/// `workflow_state = "deleted"; deleted_at = Time.now.utc; save`.
pub async fn mark_user_deleted(conn: &mut PgConnection, user_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE users SET workflow_state = 'deleted', deleted_at = $2, updated_at = $2 WHERE id = $1")
        .bind(user_id)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
}

/// `gradebook_filters.in_batches.destroy_all`.
pub async fn delete_gradebook_filters(conn: &mut PgConnection, user_id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM gradebook_filters WHERE user_id = $1")
        .bind(user_id)
        .execute(conn)
        .await
        .map(drop)
}

/// `AccountUser#destroy` with no `current_user` (`remove_from_root_account(:all)`
/// passes `updating_user: nil`): deleted, the user touched, and an audit
/// record with no performing user.
pub async fn soft_delete_account_user_unattributed(
    pool: &PgPool,
    id: i64,
    user_id: i64,
    root_account_id: i64,
    audit_uuid: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE account_users SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    sqlx::query("UPDATE users SET updated_at = $2 WHERE id = $1")
        .bind(scope.stored(user_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    sqlx::query(
        "INSERT INTO auditor_account_user_records
             (performing_user_id, root_account_id, account_user_id, action, hostname, uuid, event_type, created_at)
         VALUES (NULL, $1, $2, 'deleted', 'canvas-rust', $3, 'account_user', $4)",
    )
    .bind(scope.stored(root_account_id)?)
    .bind(scope.stored(id)?)
    .bind(audit_uuid)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await
}

pub async fn active_enrollments(pool: &PgPool, user: i64) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as("SELECT id, course_id FROM public.enrollments WHERE user_id = $1 AND workflow_state <> 'deleted' ORDER BY id")
        .bind(user).fetch_all(pool).await
}

pub async fn active_memberships(pool: &PgPool, user: i64) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as("SELECT id, group_id FROM public.group_memberships WHERE user_id = $1 AND workflow_state <> 'deleted' ORDER BY id")
        .bind(user).fetch_all(pool).await
}

/// MicrosoftSync::PartialSyncChange.upsert_for_enrollment uses server time
/// so the replication watermark is comparable to the stored timestamp.
pub async fn schedule_partial_sync(
    conn: &mut PgConnection, group: i64, e: &crate::enrollments_store::EnrollmentRow,
) -> Result<bool, sqlx::Error> {
    let count = sqlx::query("UPDATE microsoft_sync_groups SET workflow_state = 'scheduled'
        WHERE id = $1 AND workflow_state <> 'deleted'")
        .bind(group).execute(&mut *conn).await?.rows_affected();
    if count == 0 {
        return Ok(false);
    }
    let role = match e.kind.as_str() {
        "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment" => "owner",
        _ => "member",
    };
    sqlx::query("INSERT INTO microsoft_sync_partial_sync_changes
        (user_id, course_id, enrollment_type, root_account_id, created_at, updated_at)
        VALUES ($1, $2, $3, $4, NOW(), NOW())
        ON CONFLICT (user_id, course_id, enrollment_type) DO UPDATE SET updated_at = NOW()")
        .bind(e.user_id).bind(e.course_id).bind(role).bind(e.root_account_id).execute(conn).await?;
    Ok(true)
}
