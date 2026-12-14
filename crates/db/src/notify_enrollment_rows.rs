//! What `Enrollment`'s broadcast policy and its message templates read:
//! the `enrollment_accepted` recipients and the facts the
//! `enrollment_*` templates render.

use sqlx::{FromRow, PgPool};

/// `course.participating_admins.restrict_to_sections([section_id]) - [user]`,
/// then, under `temporary_enrollments`, only admins with an active
/// enrollment (or an active temporary one) in that section.
pub async fn enrollment_accepted_recipients(
    pool: &PgPool,
    course_id: i64,
    section_id: i64,
    user_id: i64,
    temporary_enrollments: bool,
) -> Result<Vec<i64>, sqlx::Error> {
    let admins: Vec<i64> = sqlx::query_scalar(
        "SELECT e.user_id FROM public.users u JOIN public.enrollments e ON e.user_id = u.id \
         WHERE e.course_id = $1 AND e.type IN ('TaEnrollment', 'TeacherEnrollment', 'DesignerEnrollment') \
           AND e.workflow_state = 'active' \
           AND (e.limit_privileges_to_course_section IS NULL OR e.limit_privileges_to_course_section <> true \
                OR e.course_section_id IN ($2)) \
           AND u.id <> $3",
    )
    .bind(course_id)
    .bind(section_id)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    if !temporary_enrollments || admins.is_empty() {
        return Ok(admins);
    }
    let keep: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT e.user_id FROM public.enrollments e \
         JOIN public.enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.user_id = ANY($1) AND e.course_section_id = $2 \
           AND (e.temporary_enrollment_source_user_id IS NULL AND e.workflow_state = 'active' \
                OR (e.temporary_enrollment_source_user_id IS NOT NULL AND es.state = 'active'))",
    )
    .bind(&admins)
    .bind(section_id)
    .fetch_all(pool)
    .await?;
    Ok(admins.into_iter().filter(|a| keep.contains(a)).collect())
}

/// The enrollment as the `enrollment_*` message templates read it.
#[derive(Clone, Debug, FromRow)]
pub struct EnrollmentNoteFacts {
    pub id: i64,
    pub kind: String,
    pub uuid: Option<String>,
    pub course_id: i64,
    pub course_name: String,
    pub root_account_id: i64,
    /// `course.root_account.name`
    pub account_name: Option<String>,
    /// `role.name` when the role isn't built in
    pub role: Option<String>,
    pub user_id: i64,
    pub user_name: Option<String>,
    pub user_workflow_state: String,
    pub user_locale: Option<String>,
    /// `user.pseudonym.unique_id`
    pub login: Option<String>,
}

pub async fn enrollment_note_facts(pool: &PgPool, enrollment_id: i64) -> Result<Option<EnrollmentNoteFacts>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id, e.type AS kind, e.uuid, e.course_id, c.name AS course_name, c.root_account_id, \
                a.name AS account_name, CASE WHEN r.workflow_state <> 'built_in' THEN r.name END AS role, \
                e.user_id, u.name AS user_name, u.workflow_state AS user_workflow_state, u.locale AS user_locale, \
                (SELECT p.unique_id FROM public.pseudonyms p WHERE p.user_id = e.user_id \
                    AND p.workflow_state <> 'deleted' ORDER BY p.position, p.id LIMIT 1) AS login \
           FROM public.enrollments e JOIN public.courses c ON c.id = e.course_id \
           JOIN public.users u ON u.id = e.user_id \
           LEFT JOIN public.accounts a ON a.id = c.root_account_id \
           LEFT JOIN public.roles r ON r.id = e.role_id \
          WHERE e.id = $1",
    )
    .bind(enrollment_id)
    .fetch_optional(pool)
    .await
}

/// `user.communication_channel`: the first unretired channel, with its
/// `confirmation_code`.
#[derive(Clone, Debug, FromRow)]
pub struct DefaultChannel {
    pub id: i64,
    pub path: String,
    pub confirmation_code: Option<String>,
}

pub async fn default_channel(pool: &PgPool, user_id: i64) -> Result<Option<DefaultChannel>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, path, confirmation_code FROM public.communication_channels \
         WHERE user_id = $1 AND workflow_state <> 'retired' ORDER BY position, id LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// `user.registered?`
pub async fn user_registered(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    let state: Option<String> = sqlx::query_scalar("SELECT workflow_state FROM public.users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await?;
    Ok(state.as_deref() == Some("registered"))
}

/// `course.participating_instructors_by_date`: active teachers and TAs whose
/// enrollment state is active.
pub async fn course_instructors_by_date(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.user_id FROM public.enrollments e \
         JOIN public.enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_id = $1 AND e.type IN ('TaEnrollment', 'TeacherEnrollment') \
           AND e.workflow_state = 'active' AND es.state = 'active' ORDER BY e.user_id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}
