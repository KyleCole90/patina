//! Lookups for the context-scoped group web routes
//! (`/courses/:course_id/groups/:id`, `/accounts/:account_id/groups/:id`).

use sqlx::PgPool;

/// `(context_type, context_id)` of a group, any workflow state.
pub async fn group_context(pool: &PgPool, group_id: i64) -> Result<Option<(String, i64)>, sqlx::Error> {
    sqlx::query_as("SELECT context_type, context_id FROM public.groups WHERE id = $1")
        .bind(group_id)
        .fetch_optional(pool)
        .await
}

/// `get_context`'s `@context_enrollment` candidates for a course page:
/// `(uuid, workflow_state, enrollment_states.state)` of each of the user's
/// enrollments in the course, whether the course is available, and whether
/// the user has any course nicknames.
pub async fn course_memberships(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<(bool, bool, Vec<(String, String, String)>), sqlx::Error> {
    let available: Option<bool> = sqlx::query_scalar("SELECT workflow_state = 'available' FROM public.courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await?;
    let nicknames: Option<bool> =
        sqlx::query_scalar("SELECT COALESCE(preferences, '') LIKE '%course_nicknames%' FROM public.users WHERE id = $1")
            .bind(user_id)
            .fetch_optional(pool)
            .await?;
    let rows = sqlx::query_as(
        "SELECT e.uuid, e.workflow_state, es.state FROM public.enrollments e
         JOIN public.enrollment_states es ON es.enrollment_id = e.id
         WHERE e.course_id = $1 AND e.user_id = $2",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok((available.unwrap_or(false), nicknames.unwrap_or(false), rows))
}

/// Whether the account is active, and whether the user has an active
/// `account_users` row on it (`get_context`'s `@context_membership`).
pub async fn account_membership(pool: &PgPool, account_id: i64, user_id: i64) -> Result<(bool, bool), sqlx::Error> {
    sqlx::query_as(
        "SELECT COALESCE((SELECT workflow_state = 'active' FROM public.accounts WHERE id = $1), false),
                EXISTS (SELECT 1 FROM public.account_users WHERE account_id = $1 AND user_id = $2 AND workflow_state = 'active')",
    )
    .bind(account_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}
