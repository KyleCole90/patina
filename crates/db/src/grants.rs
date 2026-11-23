//! The few grant queries ported routes need before `policy` lands. Each is
//! one `given` block of a Rails policy, named for it.
//! TODO(policy): replace with policy's grants.

use sqlx::PgPool;

/// Whether `user_id` has a non-deleted `account_users` row on any of
/// `accounts` (`AccountUser.active`, as `Account#account_users_for` reads it).
pub async fn has_account_user(
    pool: &PgPool,
    user_id: i64,
    accounts: &[i64],
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.account_users
         WHERE user_id = $1 AND account_id = ANY($2) AND workflow_state <> 'deleted')",
    )
    .bind(user_id)
    .bind(accounts)
    .fetch_one(pool)
    .await
}

/// `enrollments.for_user(user).not_inactive_by_date.exists?` on a course.
pub async fn has_not_inactive_enrollment(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.enrollments e
         JOIN public.enrollment_states s ON s.enrollment_id = e.id
         WHERE e.course_id = $1 AND e.user_id = $2 AND NOT s.restricted_access
           AND s.state IN ('active', 'invited', 'completed', 'pending_invited', 'pending_active'))",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `Account` policy: `courses.where(id: user.enrollments.active.admin
/// .pluck(:course_id)).exists?`, a teacher, TA, or designer enrollment in a
/// course directly under the account.
pub async fn has_admin_enrollment_in_account(
    pool: &PgPool,
    account_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.enrollments e
         JOIN public.courses c ON c.id = e.course_id
         WHERE e.user_id = $2 AND c.account_id = $1 AND e.workflow_state <> 'deleted'
           AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')
           AND (c.workflow_state IN ('created', 'claimed')
                OR (e.workflow_state = 'active' AND c.workflow_state = 'available')))",
    )
    .bind(account_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}
