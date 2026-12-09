//! `course_reports` rows for `CourseReportsController`.

use chrono::NaiveDateTime;
use sqlx::{PgConnection, PgPool};

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct CourseReport {
    pub id: i64,
    pub course_id: i64,
    pub user_id: i64,
    pub attachment_id: Option<i64>,
    pub workflow_state: String,
    pub report_type: String,
    pub parameters: Option<String>,
    pub start_at: Option<NaiveDateTime>,
    pub end_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
}

const COLUMNS: &str = "id, course_id, user_id, attachment_id, workflow_state, report_type, parameters, start_at, end_at, created_at";

/// `@context.course_reports.active.find(id)`.
pub async fn active_in_course(pool: &PgPool, course_id: i64, id: i64) -> Result<Option<CourseReport>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM public.course_reports WHERE course_id = $1 AND workflow_state <> 'deleted' AND id = $2 LIMIT 1"
    ))
    .bind(course_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `@context.course_reports.active.where(user:, report_type:).by_recency.take`.
pub async fn last_for(pool: &PgPool, course_id: i64, user_id: i64, report_type: &str) -> Result<Option<CourseReport>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM public.course_reports WHERE course_id = $1 AND workflow_state <> 'deleted' \
         AND user_id = $2 AND report_type = $3 ORDER BY created_at DESC LIMIT 1"
    ))
    .bind(course_id)
    .bind(user_id)
    .bind(report_type)
    .fetch_optional(pool)
    .await
}

/// `report.progress` (`has_one :progress`, no order): its `completion`.
pub async fn progress_completion(pool: &PgPool, report_id: i64) -> Result<Option<Option<f64>>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT completion FROM public.progresses WHERE context_type = 'CourseReport' AND context_id = $1 LIMIT 1",
    )
    .bind(report_id)
    .fetch_optional(pool)
    .await
}

/// `@context.course_reports.create(user:, course:, report_type:, root_account:, parameters:)`.
pub async fn create(
    conn: &mut PgConnection,
    root_account_id: i64,
    course_id: i64,
    user_id: i64,
    report_type: &str,
    parameters: Option<&str>,
    now: NaiveDateTime,
) -> Result<CourseReport, sqlx::Error> {
    sqlx::query_as(&format!(
        "INSERT INTO public.course_reports (root_account_id, course_id, user_id, workflow_state, report_type, parameters, created_at, updated_at) \
         VALUES ($1, $2, $3, 'created', $4, $5, $6, $6) RETURNING {COLUMNS}"
    ))
    .bind(root_account_id)
    .bind(course_id)
    .bind(user_id)
    .bind(report_type)
    .bind(parameters)
    .bind(now)
    .fetch_one(conn)
    .await
}

/// `completion: 0` on the report's new Progress.
pub async fn zero_progress(conn: &mut sqlx::PgConnection, progress_id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE public.progresses SET completion = 0 WHERE id = $1").bind(progress_id).execute(conn).await?;
    Ok(())
}
