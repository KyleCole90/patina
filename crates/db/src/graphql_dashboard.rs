//! Postgres queries for Wave 5 GraphQL dashboard operations (`ops_dashboard.rs`).

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

// ============================================================================
// GetDashboardNotifications
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct AccountNameRow {
    pub id: i64,
    pub name: Option<String>,
}

/// Fetch account names for a list of account IDs.
pub async fn account_names_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<AccountNameRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as("SELECT id, name FROM public.accounts WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

#[derive(Clone, Debug, FromRow)]
pub struct InvitedEnrollmentRow {
    pub id: i64,
    pub uuid: Option<String>,
    pub course_id: i64,
    pub course_name: Option<String>,
    pub role_name: String,
    pub role_base_role_type: String,
    pub role_workflow_state: String,
    pub role_account_settings: Option<String>,
    pub role_root_account_settings: Option<String>,
}

/// `user.enrollments.invited_by_date.joins(:course).where.not(courses: { workflow_state: 'deleted' })`.
pub async fn invited_enrollments_for_user(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<InvitedEnrollmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id,
                e.uuid,
                e.course_id,
                c.name AS course_name,
                r.name AS role_name,
                r.base_role_type AS role_base_role_type,
                r.workflow_state AS role_workflow_state,
                ra.settings AS role_account_settings,
                rra.settings AS role_root_account_settings
         FROM public.enrollments e
         JOIN public.enrollment_states es ON es.enrollment_id = e.id
         JOIN public.courses c ON c.id = e.course_id
         JOIN public.roles r ON r.id = e.role_id
         LEFT JOIN public.accounts ra ON ra.id = r.account_id
         LEFT JOIN public.accounts rra ON rra.id = r.root_account_id
         WHERE e.user_id = $1
           AND es.restricted_access = FALSE
           AND es.state IN ('invited', 'pending_invited')
           AND c.workflow_state <> 'deleted'
         ORDER BY e.id ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Checks if another user shares an active email address with `user_id` and has an
/// invited enrollment (`User#temporary_invitations`).
pub async fn has_temporary_invitations(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1
            FROM public.communication_channels cc1
            JOIN public.communication_channels cc2
              ON LOWER(cc2.path) = LOWER(cc1.path)
             AND cc2.path_type = 'email'
             AND cc2.workflow_state IN ('active', 'unconfirmed')
             AND cc2.user_id <> cc1.user_id
            JOIN public.enrollments e ON e.user_id = cc2.user_id
            JOIN public.enrollment_states es ON es.enrollment_id = e.id
            WHERE cc1.user_id = $1
              AND cc1.path_type = 'email'
              AND cc1.workflow_state = 'active'
              AND es.restricted_access = FALSE
              AND es.state IN ('invited', 'pending_invited')
         )",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

// ============================================================================
// UpdateWidgetDashboardConfig
// ============================================================================

/// `User#educator_dashboard_user?`:
/// `enrollments.of_content_admins.active_or_pending.exists?`
pub async fn is_educator_dashboard_user(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1
            FROM public.enrollments
            WHERE user_id = $1
              AND type IN ('TeacherEnrollment', 'DesignerEnrollment')
              AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
         )",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

// ============================================================================
// Shared dashboard user/course helpers (for subsequent targets)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct DashboardEnrollmentRow {
    pub enrollment_id: i64,
    pub course_id: i64,
    pub course_workflow_state: String,
    pub course_start_at: Option<NaiveDateTime>,
    pub course_conclude_at: Option<NaiveDateTime>,
    pub course_restrict_to_dates: Option<bool>,
    pub course_homeroom: Option<bool>,
    pub course_horizon: Option<bool>,
    pub course_account_id: i64,
    pub course_root_account_id: i64,
    pub course_account_settings: Option<String>,
    pub course_root_account_settings: Option<String>,
    pub term_start_at: Option<NaiveDateTime>,
    pub term_end_at: Option<NaiveDateTime>,
    pub section_start_at: Option<NaiveDateTime>,
    pub section_end_at: Option<NaiveDateTime>,
    pub section_restrict_to_dates: Option<bool>,
    pub enrollment_type: String,
    pub enrollment_workflow_state: String,
    pub enrollment_start_at: Option<NaiveDateTime>,
    pub enrollment_end_at: Option<NaiveDateTime>,
    pub es_state: Option<String>,
    pub es_restricted_access: Option<bool>,
    pub es_state_is_current: Option<bool>,
}
