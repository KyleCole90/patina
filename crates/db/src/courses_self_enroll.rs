//! Reads for `SelfEnrollmentsController#new` (`GET /enroll/:code`) and the
//! course roster's `custom_links`.

use sqlx::{FromRow, PgPool};

#[derive(Clone, Debug, FromRow)]
pub struct EnrollCourse {
    pub id: i64,
    pub name: Option<String>,
    pub workflow_state: String,
    pub self_enrollment: Option<bool>,
    pub sis_source_id: Option<String>,
    pub self_enrollment_limit: Option<i32>,
    /// `Course#soft_concluded?("StudentEnrollment")` prefers the restricted
    /// course end, then the first student override, then the term.
    pub student_end_at: Option<chrono::NaiveDateTime>,
    /// `MasterCourses::MasterTemplate.is_master_course?`.
    pub is_master: bool,
    /// Settings YAML from the course's account up to the root.
    pub account_settings: Vec<Option<String>>,
}

/// `Account#self_enrollment_course_for(code)`: `all_courses`, deleted included.
pub async fn course_for_code(pool: &PgPool, root_id: i64, code: &str) -> Result<Option<EnrollCourse>, sqlx::Error> {
    sqlx::query_as(
        "SELECT c.id, c.name, c.workflow_state, c.self_enrollment, c.sis_source_id, c.self_enrollment_limit,
                COALESCE(CASE WHEN c.restrict_enrollments_to_course_dates THEN c.conclude_at END,
                         (SELECT o.end_at FROM public.enrollment_dates_overrides o
                          WHERE o.enrollment_term_id = t.id AND o.enrollment_type = 'StudentEnrollment'
                          ORDER BY o.id LIMIT 1), t.end_at) AS student_end_at,
                EXISTS (SELECT 1 FROM public.master_courses_master_templates m
                        WHERE m.course_id = c.id AND m.workflow_state = 'active') AS is_master,
                ARRAY(WITH RECURSIVE chain(id, settings, parent, depth) AS (
                        SELECT a.id, a.settings, a.parent_account_id, 0 FROM public.accounts a WHERE a.id = c.account_id
                        UNION ALL
                        SELECT a.id, a.settings, a.parent_account_id, chain.depth + 1 FROM public.accounts a JOIN chain ON a.id = chain.parent)
                      SELECT settings FROM chain ORDER BY depth) AS account_settings
         FROM public.courses c LEFT JOIN public.enrollment_terms t ON t.id = c.enrollment_term_id
         WHERE c.root_account_id = $1 AND c.self_enrollment_code = $2
         ORDER BY c.id LIMIT 1",
    )
    .bind(root_id)
    .bind(code)
    .fetch_optional(pool)
    .await
}

/// `Course#user_is_student?(user, include_future:)`: a StudentEnrollment
/// whose enrollment state is active (or, with `include_future`, pending).
pub async fn user_is_student(pool: &PgPool, course_id: i64, user_id: i64, include_future: bool) -> Result<bool, sqlx::Error> {
    let states: &[&str] = if include_future { &["active", "invited", "pending_invited", "pending_active"] } else { &["active"] };
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.enrollments e JOIN public.enrollment_states s ON s.enrollment_id = e.id
                        WHERE e.course_id = $1 AND e.user_id = $2 AND e.type = 'StudentEnrollment' AND s.state = ANY($3))",
    )
    .bind(course_id)
    .bind(user_id)
    .bind(states)
    .fetch_one(pool)
    .await
}

/// `Course#self_enrolled_students.size`.
pub async fn self_enrolled_count(pool: &PgPool, course_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM public.enrollments
         WHERE course_id = $1 AND type IN ('StudentEnrollment', 'StudentViewEnrollment') AND self_enrolled
           AND workflow_state NOT IN ('deleted', 'completed', 'rejected', 'inactive')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// The root's first active authentication provider: (auth_type, jit_provisioning, settings).
pub async fn first_provider(pool: &PgPool, root_id: i64) -> Result<Option<(String, Option<bool>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT auth_type, jit_provisioning, settings::text FROM public.authentication_providers
         WHERE account_id = $1 AND workflow_state = 'active' ORDER BY position NULLS LAST, id LIMIT 1",
    )
    .bind(root_id)
    .fetch_optional(pool)
    .await
}

/// `Course#user_has_been_student?` for each of `user_ids`: the ones with an
/// `all_student_enrollments` row (any state but deleted).
pub async fn users_who_have_been_students(pool: &PgPool, course_id: i64, user_ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM public.enrollments
         WHERE course_id = $1 AND user_id = ANY($2) AND workflow_state <> 'deleted'
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment')",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// `self_enrollment` settings YAML from the course's account up to the root.
pub async fn course_account_settings_chain(pool: &PgPool, course_id: i64) -> Result<Vec<Option<String>>, sqlx::Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE chain(id, settings, parent, depth) AS (
           SELECT a.id, a.settings, a.parent_account_id, 0 FROM public.accounts a
             JOIN public.courses c ON c.account_id = a.id WHERE c.id = $1
           UNION ALL
           SELECT a.id, a.settings, a.parent_account_id, chain.depth + 1 FROM public.accounts a JOIN chain ON a.id = chain.parent)
         SELECT settings FROM chain ORDER BY depth",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `Enrollment#self_enrolled`.
pub async fn enrollment_self_enrolled(pool: &PgPool, enrollment_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT COALESCE(self_enrolled, false) FROM public.enrollments WHERE id = $1")
        .bind(enrollment_id)
        .fetch_one(pool)
        .await
}

/// `/courses` (`load_enrollments_for_index`) per enrollment: its
/// `enrollment_states` row `(state, restricted_access, current)`, where
/// current means no recalculation is due, and its section's dates.
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct IndexEnrollmentState {
    pub enrollment_id: i64,
    pub state: Option<String>,
    pub restricted_access: Option<bool>,
    pub current: Option<bool>,
    pub section_start_at: Option<chrono::NaiveDateTime>,
    pub section_end_at: Option<chrono::NaiveDateTime>,
    pub section_name: Option<String>,
}

pub async fn index_enrollment_states(
    pool: &PgPool,
    enrollment_ids: &[i64],
    now: chrono::NaiveDateTime,
) -> Result<Vec<IndexEnrollmentState>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id AS enrollment_id, s.state, s.restricted_access,
                (s.state_is_current AND s.access_is_current AND (s.state_valid_until IS NULL OR s.state_valid_until > $2)) AS current,
                cs.start_at AS section_start_at, cs.end_at AS section_end_at, cs.name AS section_name
         FROM public.enrollments e
         LEFT JOIN public.enrollment_states s ON s.enrollment_id = e.id
         LEFT JOIN public.course_sections cs ON cs.id = e.course_section_id
         WHERE e.id = ANY($1)",
    )
    .bind(enrollment_ids)
    .bind(now)
    .fetch_all(pool)
    .await
}

/// `NavMenuLinkTabs.course_tabs`: the course's own active links (no ORDER
/// BY), then the account chain's active `course_nav` links by
/// `(account_id, id)`, as `(id, label, url, from_course)`.
pub async fn course_nav_menu_links(
    pool: &PgPool,
    course_id: i64,
    account_ids: &[i64],
) -> Result<Vec<(i64, String, String, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, label, url, true FROM public.nav_menu_links WHERE course_id = $1 AND workflow_state = 'active'
         UNION ALL
         (SELECT id, label, url, false FROM public.nav_menu_links
          WHERE account_id = ANY($2) AND course_nav AND workflow_state = 'active' ORDER BY account_id, id)",
    )
    .bind(course_id)
    .bind(account_ids)
    .fetch_all(pool)
    .await
}

/// A course's active assignments for `course_json`'s needs_grading_count:
/// `(id, moderated and unpublished, has checkpoints)`.
pub async fn course_grading_assignments(pool: &PgPool, course_id: i64) -> Result<Vec<(i64, bool, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, (COALESCE(moderated_grading, false) AND grades_published_at IS NULL),
                COALESCE(has_sub_assignments, false)
         FROM public.assignments WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}
