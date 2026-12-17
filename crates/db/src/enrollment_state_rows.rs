//! The rows `EnrollmentState#ensure_current_state` reads and writes.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

/// An enrollment joined to its `enrollment_states` row (absent when the
/// enrollment has none).
#[derive(Clone, Debug, FromRow)]
pub struct EnrollmentWithState {
    pub id: i64,
    pub user_id: i64,
    pub course_id: i64,
    pub course_section_id: i64,
    pub kind: String,
    pub workflow_state: String,
    pub start_at: Option<crate::civil_date::WideTime>,
    pub end_at: Option<crate::civil_date::WideTime>,
    pub temporary_enrollment_source_user_id: Option<i64>,
    pub has_state: bool,
    pub state: Option<String>,
    pub state_is_current: Option<bool>,
    pub state_started_at: Option<crate::civil_date::WideTime>,
    pub state_valid_until: Option<crate::civil_date::WideTime>,
    pub restricted_access: Option<bool>,
    pub access_is_current: Option<bool>,
    pub lock_version: Option<i32>,
}

pub async fn enrollment_with_state(pool: &PgPool, id: i64) -> Result<Option<EnrollmentWithState>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id, e.user_id, e.course_id, e.course_section_id, e.type AS kind, e.workflow_state,
                e.start_at, e.end_at, e.temporary_enrollment_source_user_id,
                (es.enrollment_id IS NOT NULL) AS has_state, es.state, es.state_is_current,
                es.state_started_at, es.state_valid_until, es.restricted_access,
                es.access_is_current, es.lock_version
         FROM enrollments e
         LEFT JOIN enrollment_states es ON es.enrollment_id = e.id
         WHERE e.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// The new values `ensure_current_state` saves.
pub struct NewState<'a> {
    pub state: &'a str,
    pub state_started_at: Option<crate::civil_date::WideTime>,
    pub state_valid_until: Option<crate::civil_date::WideTime>,
    pub restricted_access: bool,
    pub access_is_current: bool,
}

/// `Enrollment#enrollment_state` first creates a blank row and then
/// saves its recalculated values (lock version 1). Do both in one insert.
/// A concurrent creator wins, so the caller must reload on conflict.
pub async fn create_state<'c>(
    conn: impl sqlx::Executor<'c, Database = sqlx::Postgres>,
    enrollment_id: i64,
    new: &NewState<'_>,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(
        "INSERT INTO enrollment_states
            (enrollment_id, state, state_is_current, state_started_at, state_valid_until,
             restricted_access, access_is_current, updated_at, lock_version, root_account_id)
         SELECT id, $2, TRUE, $3, $4, $5, TRUE, $6, 1, root_account_id
           FROM enrollments WHERE id = $1
         ON CONFLICT (enrollment_id) DO NOTHING",
    )
    .bind(enrollment_id)
    .bind(new.state)
    .bind(new.state_started_at)
    .bind(new.state_valid_until)
    .bind(new.restricted_access)
    .bind(now)
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// `save!` with optimistic locking: false when another writer bumped
/// `lock_version` first (Rails' `StaleObjectError`).
pub async fn save_state(
    pool: &PgPool,
    enrollment_id: i64,
    lock_version: i32,
    new: &NewState<'_>,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, enrollment_id).await?;
    let done = sqlx::query(
        "UPDATE enrollment_states
         SET state = $3, state_is_current = TRUE, state_started_at = $4, state_valid_until = $5,
             restricted_access = $6, access_is_current = $7, lock_version = $2 + 1, updated_at = $8
         WHERE enrollment_id = $1 AND lock_version = $2",
    )
    .bind(scope.stored(enrollment_id)?)
    .bind(lock_version)
    .bind(new.state)
    .bind(new.state_started_at)
    .bind(new.state_valid_until)
    .bind(new.restricted_access)
    .bind(new.access_is_current)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(done.rows_affected() == 1)
}

/// `user.touch` after the state changed.
pub async fn touch_user(pool: &PgPool, user_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    sqlx::query("UPDATE users SET updated_at = $2 WHERE id = $1")
        .bind(scope.stored(user_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await
}
