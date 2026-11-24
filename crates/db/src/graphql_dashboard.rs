//! Postgres queries for Wave 5 GraphQL dashboard operations (`ops_dashboard.rs`).

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

// ============================================================================
// 1. GetDashboardNotifications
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
// 2. UpdateWidgetDashboardConfig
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
// Shared dashboard user / course / enrollment helpers
// ============================================================================

pub async fn user_exists(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM public.users WHERE id = $1)")
        .bind(user_id)
        .fetch_one(pool)
        .await
}

/// Checks if a user's roles in `root_account_id` are strictly a subset of `["user", "student"]`.
/// Matches `user.roles(domain_root_account).all? { |r| ["student", "user"].include?(r) }`.
pub async fn user_has_non_student_role_in_root(
    pool: &PgPool,
    user_id: i64,
    root_account_id: i64,
) -> Result<bool, sqlx::Error> {
    // Any active enrollment of type Observer/Teacher/TA/Designer in this root_account,
    // OR any StudentViewEnrollment (fake_student?), OR any active account_user in this root_account.
    sqlx::query_scalar(
        "SELECT (
            EXISTS(
                SELECT 1 FROM public.enrollments e
                WHERE e.user_id = $1
                  AND e.root_account_id = $2
                  AND e.workflow_state = 'active'
                  AND e.type IN ('ObserverEnrollment', 'TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')
            )
            OR EXISTS(
                SELECT 1 FROM public.enrollments e
                WHERE e.user_id = $1
                  AND e.type = 'StudentViewEnrollment'
                  AND e.workflow_state <> 'deleted'
            )
            OR EXISTS(
                SELECT 1 FROM public.account_users au
                JOIN public.accounts a ON a.id = au.account_id
                WHERE au.user_id = $1
                  AND au.workflow_state <> 'deleted'
                  AND (a.id = $2 OR a.root_account_id = $2)
            )
        )",
    )
    .bind(user_id)
    .bind(root_account_id)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct DashboardEnrollmentRow {
    pub enrollment_id: i64,
    pub course_id: i64,
    pub course_workflow_state: String,
    pub course_conclude_at: Option<NaiveDateTime>,
    pub course_restrict_to_dates: Option<bool>,
    pub course_homeroom: Option<bool>,
    pub course_horizon: Option<bool>,
    pub course_account_id: i64,
    pub term_end_at: Option<NaiveDateTime>,
    pub section_end_at: Option<NaiveDateTime>,
    pub enrollment_type: String,
    pub enrollment_workflow_state: String,
    pub es_state: Option<String>,
    pub es_restricted_access: Option<bool>,
    pub es_state_is_current: Option<bool>,
    pub es_access_is_current: Option<bool>,
    pub es_state_valid_until: Option<NaiveDateTime>,
}

/// Loads all non-deleted enrollments for `User#current_course_ids_for_dashboard`.
pub async fn dashboard_enrollments_for_user(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<DashboardEnrollmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id AS enrollment_id,
                e.course_id,
                c.workflow_state AS course_workflow_state,
                c.conclude_at AS course_conclude_at,
                c.restrict_enrollments_to_course_dates AS course_restrict_to_dates,
                c.homeroom_course AS course_homeroom,
                c.horizon_course AS course_horizon,
                c.account_id AS course_account_id,
                et.end_at AS term_end_at,
                cs.end_at AS section_end_at,
                e.type AS enrollment_type,
                e.workflow_state AS enrollment_workflow_state,
                es.state AS es_state,
                es.restricted_access AS es_restricted_access,
                es.state_is_current AS es_state_is_current,
                es.access_is_current AS es_access_is_current,
                es.state_valid_until AS es_state_valid_until
         FROM public.enrollments e
         JOIN public.courses c ON c.id = e.course_id
         LEFT JOIN public.enrollment_terms et ON et.id = c.enrollment_term_id
         LEFT JOIN public.course_sections cs ON cs.id = e.course_section_id
         LEFT JOIN public.enrollment_states es ON es.enrollment_id = e.id
         WHERE e.user_id = $1
           AND e.workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `User#cached_course_ids_for_observed_user(observed_user)`:
/// active_or_pending_by_date observer enrollments for `observer_id` observing `observed_user_id`.
pub async fn observer_course_ids_for_student(
    pool: &PgPool,
    observer_id: i64,
    observed_user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.course_id
         FROM public.enrollments e
         JOIN public.enrollment_states es ON es.enrollment_id = e.id
         WHERE e.user_id = $1
           AND e.type = 'ObserverEnrollment'
           AND e.associated_user_id = $2
           AND es.restricted_access = FALSE
           AND es.state IN ('active', 'invited', 'pending_invited', 'pending_active')",
    )
    .bind(observer_id)
    .bind(observed_user_id)
    .fetch_all(pool)
    .await
}

/// `User#participating_course_ids`: `enrollments.current.active_by_date.distinct.pluck(:course_id)`.
pub async fn participating_course_ids(pool: &PgPool, user_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.course_id
         FROM public.enrollments e
         JOIN public.enrollment_states es ON es.enrollment_id = e.id
         JOIN public.courses c ON c.id = e.course_id
         WHERE e.user_id = $1
           AND e.workflow_state = 'active'
           AND es.state = 'active'
           AND (
             c.workflow_state = 'available'
             OR (
               c.workflow_state IN ('created', 'claimed')
               AND e.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment')
             )
           )",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Check if any of the given courses has any active grading period (via course or term).
pub async fn current_grading_periods_for_courses(
    pool: &PgPool,
    course_ids: &[i64],
    now: NaiveDateTime,
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(Vec::new());
    }
    // Check course-level grading_period_groups first, then term-level grading_period_groups.
    sqlx::query_as(
        "WITH course_gp AS (
            SELECT c.id AS course_id, gp.id AS gp_id, 1 AS prio
            FROM public.courses c
            JOIN public.grading_period_groups gpg ON gpg.course_id = c.id AND gpg.workflow_state = 'active'
            JOIN public.grading_periods gp ON gp.grading_period_group_id = gpg.id AND gp.workflow_state = 'active'
            WHERE c.id = ANY($1)
              AND gp.start_date < $2 AND $2 <= gp.end_date
            UNION ALL
            SELECT c.id AS course_id, gp.id AS gp_id, 2 AS prio
            FROM public.courses c
            JOIN public.enrollment_terms et ON et.id = c.enrollment_term_id
            JOIN public.grading_period_groups gpg ON gpg.id = et.grading_period_group_id AND gpg.workflow_state = 'active'
            JOIN public.grading_periods gp ON gp.grading_period_group_id = gpg.id AND gp.workflow_state = 'active'
            WHERE c.id = ANY($1)
              AND NOT EXISTS (
                SELECT 1 FROM public.grading_period_groups cg
                WHERE cg.course_id = c.id AND cg.workflow_state = 'active'
              )
              AND gp.start_date < $2 AND $2 <= gp.end_date
         )
         SELECT DISTINCT ON (course_id) course_id, gp_id
         FROM course_gp
         ORDER BY course_id, prio ASC, gp_id ASC",
    )
    .bind(course_ids)
    .bind(now)
    .fetch_all(pool)
    .await
}

// ============================================================================
// 3. GetUserCourseWork
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct CourseWorkSubmissionRow {
    pub id: i64,
    pub assignment_id: i64,
    pub course_id: i64,
    pub cached_due_date: Option<NaiveDateTime>,
    pub submitted_at: Option<NaiveDateTime>,
    pub workflow_state: String,
    pub excused: Option<bool>,
    pub late_policy_status: Option<String>,
    pub seconds_late_override: Option<i64>,
    pub custom_grade_status_id: Option<i64>,
    pub grader_id: Option<i64>,
    pub submission_type: Option<String>,
    pub cached_quiz_lti: bool,
    pub score: Option<f64>,
    pub grading_period_id: Option<i64>,
    pub assignment_name: Option<String>,
    pub assignment_due_at: Option<NaiveDateTime>,
    pub points_possible: Option<f64>,
    pub submission_types: Option<String>,
    pub assignment_workflow_state: String,
    pub quiz_id: Option<i64>,
    pub assignment_kind: Option<String>,
    pub sub_assignment_tag: Option<String>,
    pub parent_assignment_id: Option<i64>,
    pub quiz_title: Option<String>,
    pub discussion_id: Option<i64>,
    pub discussion_title: Option<String>,
    pub course_name: Option<String>,
    pub has_active_overrides: bool,
    pub is_quiz_lti_tag: bool,
}

/// Fetches candidate submissions for `UserType#course_work_submissions_connection`
/// ordered by `cached_due_date ASC NULLS LAST, assignments.due_at ASC NULLS LAST`.
pub async fn course_work_submissions(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
) -> Result<Vec<CourseWorkSubmissionRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT s.id,
                s.assignment_id,
                a.context_id AS course_id,
                s.cached_due_date,
                s.submitted_at,
                s.workflow_state,
                s.excused,
                s.late_policy_status,
                s.seconds_late_override,
                s.custom_grade_status_id,
                s.grader_id,
                s.submission_type,
                COALESCE(s.cached_quiz_lti, FALSE) AS cached_quiz_lti,
                s.score,
                s.grading_period_id,
                a.title AS assignment_name,
                a.due_at AS assignment_due_at,
                a.points_possible,
                a.submission_types,
                a.workflow_state AS assignment_workflow_state,
                q.id AS quiz_id,
                a.type AS assignment_kind,
                a.sub_assignment_tag,
                a.parent_assignment_id,
                q.title AS quiz_title,
                dt.id AS discussion_id,
                dt.title AS discussion_title,
                c.name AS course_name,
                EXISTS(
                    SELECT 1 FROM public.assignment_overrides ao
                    WHERE ao.assignment_id = a.id AND ao.workflow_state = 'active'
                ) AS has_active_overrides,
                EXISTS(
                    SELECT 1 FROM public.content_tags ct
                    JOIN public.context_external_tools cet ON cet.id = ct.content_id
                    WHERE ct.context_id = a.id
                      AND ct.context_type = 'Assignment'
                      AND ct.tag_type = 'context_external_tool'
                      AND ct.workflow_state <> 'deleted'
                      AND cet.tool_id = 'Quizzes 2'
                ) AS is_quiz_lti_tag
         FROM public.submissions s
         JOIN public.assignments a ON a.id = s.assignment_id
         JOIN public.courses c ON c.id = a.context_id AND a.context_type = 'Course'
         LEFT JOIN LATERAL (
             SELECT qz.id, qz.title
             FROM public.quizzes qz
             WHERE qz.assignment_id = a.id
             ORDER BY qz.id ASC
             LIMIT 1
         ) q ON TRUE
         LEFT JOIN LATERAL (
             SELECT d.id, d.title
             FROM public.discussion_topics d
             WHERE d.assignment_id = a.id AND d.root_topic_id IS NULL
             ORDER BY d.created_at ASC
             LIMIT 1
         ) dt ON TRUE
         WHERE s.user_id = $1
           AND a.context_id = ANY($2)
           AND a.workflow_state = 'published'
           AND c.workflow_state = 'available'
           AND s.workflow_state <> 'deleted'
           AND a.has_sub_assignments = FALSE
         ORDER BY s.cached_due_date ASC NULLS LAST, a.due_at ASC NULLS LAST, s.id ASC",
    )
    .bind(user_id)
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct AssignmentOverrideRow {
    pub assignment_id: i64,
    pub set_type: Option<String>,
    pub set_id: Option<i64>,
    pub due_at: Option<NaiveDateTime>,
    pub due_at_overridden: bool,
    pub unassign_item: bool,
    pub context_module_id: Option<i64>,
}

pub async fn active_overrides_for_assignments(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<AssignmentOverrideRow>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT assignment_id, set_type, set_id, due_at, due_at_overridden,
                COALESCE(unassign_item, FALSE) AS unassign_item,
                context_module_id
         FROM public.assignment_overrides
         WHERE assignment_id = ANY($1)
           AND workflow_state = 'active'
         ORDER BY id ASC",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

/// Returns `(course_id, course_section_id, workflow_state, enrollment_type)` for `user_id` in `course_ids`.
pub async fn user_course_sections(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
) -> Result<Vec<(i64, i64, String, String)>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT course_id, course_section_id, workflow_state, type
         FROM public.enrollments
         WHERE user_id = $1
           AND course_id = ANY($2)
           AND workflow_state <> 'deleted'
           AND course_section_id IS NOT NULL
         ORDER BY id ASC",
    )
    .bind(user_id)
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// Returns `assignment_override_id`s where `user_id` is an active adhoc override student.
pub async fn user_adhoc_override_ids(
    pool: &PgPool,
    user_id: i64,
    assignment_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar(
        "SELECT aos.assignment_override_id
         FROM public.assignment_override_students aos
         JOIN public.assignment_overrides ao ON ao.id = aos.assignment_override_id
         WHERE aos.user_id = $1
           AND aos.workflow_state = 'active'
           AND ao.assignment_id = ANY($2)
           AND ao.workflow_state = 'active'",
    )
    .bind(user_id)
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

// ============================================================================
// 4. GetUserCourseStatistics
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct CurrentCourseEnrollmentRow {
    pub enrollment_id: i64,
    pub course_id: i64,
    pub course_name: Option<String>,
}

/// `Loaders::UserCourseEnrollmentLoader.for(current_only: true, exclude_pending_enrollments: true)`.
pub async fn current_course_enrollments(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<CurrentCourseEnrollmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id AS enrollment_id, e.course_id, c.name AS course_name
         FROM public.enrollments e
         JOIN public.courses c ON c.id = e.course_id
         JOIN public.enrollment_states es ON es.enrollment_id = e.id
         WHERE e.user_id = $1
           AND e.workflow_state = 'active'
           AND es.state = 'active'
           AND (
             c.workflow_state = 'available'
             OR (
               c.workflow_state IN ('created', 'claimed')
               AND e.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment')
             )
           )
         ORDER BY e.id ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Observed students per course matching `ObserverEnrollment.observed_students(course, user, include_restricted_access: false)`.
/// Returns `(course_id, student_user_id)` pairs.
pub async fn observed_students_in_courses(
    pool: &PgPool,
    observer_id: i64,
    course_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT se.course_id, se.user_id
         FROM public.enrollments se
         JOIN public.enrollment_states ses ON ses.enrollment_id = se.id
         WHERE se.course_id = ANY($2)
           AND se.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
           AND se.type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND ses.restricted_access = FALSE
           AND EXISTS (
             SELECT 1 FROM public.enrollments oe
             WHERE oe.course_id = se.course_id
               AND oe.type = 'ObserverEnrollment'
               AND oe.user_id = $1
               AND oe.associated_user_id = se.user_id
               AND oe.workflow_state NOT IN ('rejected', 'deleted')
           )
         ORDER BY se.id ASC",
    )
    .bind(observer_id)
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct StatSubmissionRow {
    pub course_id: i64,
    pub cached_due_date: Option<NaiveDateTime>,
    pub submitted_at: Option<NaiveDateTime>,
    pub workflow_state: String,
    pub excused: Option<bool>,
    pub late_policy_status: Option<String>,
    pub seconds_late_override: Option<i64>,
    pub custom_grade_status_id: Option<i64>,
    pub grader_id: Option<i64>,
    pub submission_type: Option<String>,
    pub cached_quiz_lti: bool,
    pub score: Option<f64>,
    pub grading_period_id: Option<i64>,
    pub submission_types: Option<String>,
    pub assignment_kind: Option<String>,
    pub sub_assignment_tag: Option<String>,
    pub is_quiz_lti_tag: bool,
}

/// Fetches active submissions for a `(user_id, course_ids)` pair for `SubmissionStatisticsType`.
pub async fn stat_submissions_for_user_courses(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
) -> Result<Vec<StatSubmissionRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT a.context_id AS course_id,
                s.cached_due_date,
                s.submitted_at,
                s.workflow_state,
                s.excused,
                s.late_policy_status,
                s.seconds_late_override,
                s.custom_grade_status_id,
                s.grader_id,
                s.submission_type,
                COALESCE(s.cached_quiz_lti, FALSE) AS cached_quiz_lti,
                s.score,
                s.grading_period_id,
                a.submission_types,
                a.type AS assignment_kind,
                a.sub_assignment_tag,
                EXISTS(
                    SELECT 1 FROM public.content_tags ct
                    JOIN public.context_external_tools cet ON cet.id = ct.content_id
                    WHERE ct.context_id = a.id
                      AND ct.context_type = 'Assignment'
                      AND ct.tag_type = 'context_external_tool'
                      AND ct.workflow_state <> 'deleted'
                      AND cet.tool_id = 'Quizzes 2'
                ) AS is_quiz_lti_tag
         FROM public.submissions s
         JOIN public.assignments a ON a.id = s.assignment_id
         WHERE s.user_id = $1
           AND s.workflow_state <> 'deleted'
           AND a.context_id = ANY($2)
           AND a.context_type = 'Course'
           AND a.workflow_state = 'published'
           AND a.has_sub_assignments = FALSE",
    )
    .bind(user_id)
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

// ============================================================================
// 5. GetUserCourses (Inbox)
// ============================================================================

/// Default email for `User#email`: first unretired email communication channel by position.
pub async fn user_default_email(pool: &PgPool, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT path
         FROM public.communication_channels
         WHERE user_id = $1
           AND path_type = 'email'
           AND workflow_state <> 'retired'
         ORDER BY position ASC NULLS LAST, id ASC
         LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct UserGroupRow {
    pub id: i64,
    pub name: Option<String>,
    pub context_type: Option<String>,
    pub context_id: Option<i64>,
}

/// Active collaborative groups for `UserType#favorite_groups_connection(include_non_collaborative: false)`.
pub async fn user_active_collaborative_groups(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<UserGroupRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT g.id, g.name, g.context_type, g.context_id
         FROM public.groups g
         JOIN public.group_memberships gm ON gm.group_id = g.id
         WHERE gm.user_id = $1
           AND gm.workflow_state <> 'deleted'
           AND g.workflow_state <> 'deleted'
           AND g.non_collaborative = FALSE
         ORDER BY g.id ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct InboxEnrollmentRow {
    pub id: i64,
    pub enrollment_type: String,
    pub workflow_state: String,
    pub course_id: i64,
    pub course_name: Option<String>,
    pub course_conclude_at: Option<NaiveDateTime>,
    pub course_restrict_to_dates: Option<bool>,
    pub section_end_at: Option<NaiveDateTime>,
    pub section_restrict_to_dates: Option<bool>,
    pub es_state: Option<String>,
    pub es_restricted_access: Option<bool>,
    pub es_state_is_current: Option<bool>,
    pub es_access_is_current: Option<bool>,
    pub es_state_valid_until: Option<NaiveDateTime>,
}

/// `Loaders::UserCourseEnrollmentLoader.for(horizon_courses:, exclude_pending_enrollments: true)`.
pub async fn inbox_user_enrollments(
    pool: &PgPool,
    user_id: i64,
    horizon_courses: Option<bool>,
) -> Result<Vec<InboxEnrollmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id,
                e.type AS enrollment_type,
                e.workflow_state,
                e.course_id,
                c.name AS course_name,
                c.conclude_at AS course_conclude_at,
                c.restrict_enrollments_to_course_dates AS course_restrict_to_dates,
                cs.end_at AS section_end_at,
                cs.restrict_enrollments_to_section_dates AS section_restrict_to_dates,
                es.state AS es_state,
                es.restricted_access AS es_restricted_access,
                es.state_is_current AS es_state_is_current,
                es.access_is_current AS es_access_is_current,
                es.state_valid_until AS es_state_valid_until
         FROM public.enrollments e
         JOIN public.courses c ON c.id = e.course_id
         JOIN public.enrollment_states es ON es.enrollment_id = e.id
         LEFT JOIN public.course_sections cs ON cs.id = e.course_section_id
         WHERE e.user_id = $1
           AND e.workflow_state <> 'deleted'
           AND c.workflow_state <> 'deleted'
           AND es.state NOT IN ('pending_active', 'pending_invited', 'creation_pending')
           AND ($2::boolean IS NULL OR c.horizon_course = $2)
         ORDER BY e.id ASC",
    )
    .bind(user_id)
    .bind(horizon_courses)
    .fetch_all(pool)
    .await
}

// ============================================================================
// 6. GetUserAnnouncements
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct UserAnnouncementRow {
    pub participant_id: i64,
    pub participant_workflow_state: String,
    pub topic_id: i64,
    pub title: Option<String>,
    pub message: Option<String>,
    pub created_at: NaiveDateTime,
    pub context_id: i64,
    pub course_name: Option<String>,
    pub locked: Option<bool>,
    pub anonymous_state: Option<String>,
    pub author_id: Option<i64>,
    pub author_name: Option<String>,
    pub author_avatar_image_url: Option<String>,
    pub author_avatar_image_source: Option<String>,
    pub author_avatar_state: Option<String>,
}

/// Fetches announcements matching `UserType#discussion_participants_connection(filter: { isAnnouncement: true, readState: ... })`.
pub async fn user_announcements(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    read_state: Option<&str>,
    now: NaiveDateTime,
) -> Result<Vec<UserAnnouncementRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(Vec::new());
    }
    let wf_filter: Option<&str> = match read_state {
        Some("read") => Some("read"),
        Some("unread") => Some("unread"),
        _ => None,
    };
    sqlx::query_as(
        "SELECT dtp.id AS participant_id,
                dtp.workflow_state AS participant_workflow_state,
                dt.id AS topic_id,
                dt.title,
                dt.message,
                dt.created_at,
                dt.context_id,
                c.name AS course_name,
                dt.locked,
                dt.anonymous_state,
                u.id AS author_id,
                u.name AS author_name,
                u.avatar_image_url AS author_avatar_image_url,
                u.avatar_image_source AS author_avatar_image_source,
                u.avatar_state AS author_avatar_state
         FROM public.discussion_topic_participants dtp
         JOIN public.discussion_topics dt ON dt.id = dtp.discussion_topic_id
         JOIN public.courses c ON c.id = dt.context_id AND dt.context_type = 'Course'
         LEFT JOIN public.users u ON u.id = dt.user_id
         WHERE dtp.user_id = $1
           AND dt.type = 'Announcement'
           AND dt.workflow_state IN ('active', 'unpublished')
           AND dt.context_id = ANY($2)
           AND ($3::text IS NULL OR dtp.workflow_state = $3)
           AND (dt.unlock_at IS NULL OR dt.unlock_at < $4)
           AND (dt.delayed_post_at IS NULL OR dt.delayed_post_at < $4)
           AND (dt.lock_at IS NULL OR dt.lock_at > $4)
         ORDER BY dt.created_at DESC, dtp.id ASC",
    )
    .bind(user_id)
    .bind(course_ids)
    .bind(wf_filter)
    .bind(now)
    .fetch_all(pool)
    .await
}

// ============================================================================
// 7. GetCourseInstructorsPaginated
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct CourseInstructorEnrollmentRow {
    pub user_id: i64,
    pub user_name: Option<String>,
    pub sortable_name: Option<String>,
    pub short_name: Option<String>,
    pub avatar_image_url: Option<String>,
    pub avatar_image_source: Option<String>,
    pub avatar_state: Option<String>,
    pub course_id: i64,
    pub course_name: Option<String>,
    pub course_code: Option<String>,
    pub enrollment_type: String,
    pub role_id: i64,
    pub role_name: String,
    pub enrollment_state: String,
}

/// Fetches deduplicated instructor enrollments ordered by `users.sortable_name ASC`,
/// with each instructor's enrollments ordered by `courses.name ASC` (matching `InstructorQuery`).
pub async fn course_instructors(
    pool: &PgPool,
    course_ids: &[i64],
    enrollment_types: &[&str],
    now: NaiveDateTime,
) -> Result<Vec<CourseInstructorEnrollmentRow>, sqlx::Error> {
    if course_ids.is_empty() || enrollment_types.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "WITH dedup AS (
            SELECT DISTINCT ON (e.course_id, e.user_id)
                   e.id, e.user_id, e.course_id, e.type, e.role_id, e.workflow_state
            FROM public.enrollments e
            JOIN public.enrollment_states es ON es.enrollment_id = e.id
            JOIN public.courses c ON c.id = e.course_id
            WHERE e.workflow_state = 'active'
              AND e.course_id = ANY($1)
              AND e.type = ANY($2)
              AND es.restricted_access = FALSE
              AND es.state = 'active'
              AND c.workflow_state = 'available'
              AND (c.conclude_at IS NULL OR c.conclude_at > $3)
            ORDER BY e.course_id,
                     e.user_id,
                     CASE
                       WHEN es.restricted_access THEN 3
                       WHEN es.state = 'active' THEN 0
                       WHEN es.state IN ('invited', 'creation_pending', 'pending_active', 'pending_invited') THEN 1
                       WHEN es.state = 'completed' THEN 2
                       WHEN es.state = 'inactive' THEN 3
                       WHEN es.state = 'rejected' THEN 4
                       WHEN es.state = 'deleted' THEN 5
                       ELSE 6
                     END,
                     e.id
         )
         SELECT u.id AS user_id,
                u.name AS user_name,
                u.sortable_name,
                u.short_name,
                u.avatar_image_url,
                u.avatar_image_source,
                u.avatar_state,
                c.id AS course_id,
                c.name AS course_name,
                c.course_code,
                d.type AS enrollment_type,
                r.id AS role_id,
                r.name AS role_name,
                d.workflow_state AS enrollment_state
         FROM dedup d
         JOIN public.users u ON u.id = d.user_id
         JOIN public.courses c ON c.id = d.course_id
         JOIN public.roles r ON r.id = d.role_id
         ORDER BY u.sortable_name ASC, u.id ASC, c.name ASC, c.id ASC",
    )
    .bind(course_ids)
    .bind(enrollment_types)
    .bind(now)
    .fetch_all(pool)
    .await
}
