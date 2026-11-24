//! Database row structs and queries owned by the Wave 5 `graphql-grading` worker.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

// ============================================================================
// Asset Reports (`GetCourseAssignmentsAssetReports`, `LtiAssetReportsForStudent`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct CourseAssetAssignmentRow {
    pub id: i64,
    pub title: Option<String>,
    pub workflow_state: String,
    pub only_visible_to_overrides: bool,
    pub hide_in_gradebook: bool,
}

pub async fn user_exists(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    let exists: Option<i32> = sqlx::query_scalar("SELECT 1 FROM users WHERE id = $1 LIMIT 1")
        .bind(user_id)
        .fetch_optional(pool)
        .await?;
    Ok(exists.is_some())
}

/// Checks `ObserverEnrollment.observed_students(course, observer_id, include_restricted_access: false)`
/// contains `student_id`.
pub async fn observer_can_view_student(
    pool: &PgPool,
    course_id: i64,
    observer_id: i64,
    student_id: i64,
) -> Result<bool, sqlx::Error> {
    let exists: Option<i32> = sqlx::query_scalar(
        "SELECT 1
         FROM enrollments oe
         INNER JOIN enrollments se
           ON se.course_id = oe.course_id
          AND se.user_id = oe.associated_user_id
          AND se.type IN ('StudentEnrollment', 'StudentViewEnrollment')
          AND se.workflow_state IN ('active', 'invited')
         INNER JOIN enrollment_states es
           ON es.enrollment_id = se.id
          AND es.restricted_access = false
         WHERE oe.course_id = $1
           AND oe.type = 'ObserverEnrollment'
           AND oe.workflow_state IN ('active', 'invited')
           AND oe.user_id = $2
           AND oe.associated_user_id = $3
         LIMIT 1",
    )
    .bind(course_id)
    .bind(observer_id)
    .bind(student_id)
    .fetch_optional(pool)
    .await?;
    Ok(exists.is_some())
}

/// Checks whether `user_id` is a participating observer in `course_id`
/// (`course.participating_observers`: active `ObserverEnrollment` with `restricted_access = false`).
pub async fn is_participating_observer(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let exists: Option<i32> = sqlx::query_scalar(
        "SELECT 1
         FROM enrollments e
         INNER JOIN enrollment_states es ON es.enrollment_id = e.id
         WHERE e.course_id = $1
           AND e.user_id = $2
           AND e.type = 'ObserverEnrollment'
           AND e.workflow_state = 'active'
           AND es.state = 'active'
           AND es.restricted_access = false
         LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(exists.is_some())
}

/// Checks whether `user_id` has an active or invited enrollment in `course_id`
/// (matching `course.current_users` in `Course#users_visible_to`).
pub async fn user_is_current_course_user(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let exists: Option<i32> = sqlx::query_scalar(
        "SELECT 1
         FROM enrollments
         WHERE course_id = $1
           AND user_id = $2
           AND workflow_state IN ('active', 'invited')
         LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(exists.is_some())
}

/// Checks whether `course.includes_user?(user)` is true (any non-deleted enrollment).
pub async fn course_includes_user(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let exists: Option<i32> = sqlx::query_scalar(
        "SELECT 1
         FROM enrollments
         WHERE course_id = $1
           AND user_id = $2
           AND workflow_state NOT IN ('deleted', 'rejected')
         LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(exists.is_some())
}

/// Checks whether `course` has any active module-level overrides or conditional release rules
/// that could affect DifferentiableAssignment visibility.
pub async fn course_has_module_or_cr_overrides(
    pool: &PgPool,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    let has_mod_ov: Option<i32> = sqlx::query_scalar(
        "SELECT 1
         FROM assignment_overrides ao
         INNER JOIN context_modules cm ON cm.id = ao.context_module_id
         WHERE cm.context_type = 'Course'
           AND cm.context_id = $1
           AND cm.workflow_state <> 'deleted'
           AND ao.workflow_state = 'active'
         LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    if has_mod_ov.is_some() {
        return Ok(true);
    }
    let has_cr: Option<i32> = sqlx::query_scalar(
        "SELECT 1
         FROM conditional_release_rules
         WHERE course_id = $1 AND workflow_state = 'active'
         LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    Ok(has_cr.is_some())
}

/// Lists active Course `Assignment` rows ordered by `assignment_groups.position, assignments.position, assignments.id`
/// matching `Interfaces::AssignmentsConnectionInterface#apply_assignment_order`.
pub async fn course_assignments_for_asset_reports(
    pool: &PgPool,
    course_id: i64,
    published_only: bool,
    hide_in_gradebook_filter: bool,
    grading_period_id: Option<i64>,
) -> Result<Vec<CourseAssetAssignmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id, a.title, a.workflow_state,
                COALESCE(a.only_visible_to_overrides, false) AS only_visible_to_overrides,
                COALESCE(a.hide_in_gradebook, false) AS hide_in_gradebook
         FROM assignments a
         INNER JOIN assignment_groups ag ON ag.id = a.assignment_group_id
         WHERE a.context_type = 'Course'
           AND a.context_id = $1
           AND a.type = 'Assignment'
           AND a.workflow_state <> 'deleted'
           AND (NOT $2 OR a.workflow_state = 'published')
           AND (NOT $3 OR COALESCE(a.hide_in_gradebook, false) = false)
           AND ($4::bigint IS NULL OR EXISTS (
                 SELECT 1 FROM submissions s
                 WHERE s.assignment_id = a.id AND s.grading_period_id = $4
               ))
         ORDER BY ag.position ASC NULLS LAST, a.position ASC NULLS LAST, a.id ASC",
    )
    .bind(course_id)
    .bind(published_only)
    .bind(hide_in_gradebook_filter)
    .bind(grading_period_id)
    .fetch_all(pool)
    .await
}

pub async fn any_assignment_has_lti_asset_processors(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(false);
    }
    let exists: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM lti_asset_processors
         WHERE assignment_id = ANY($1) AND workflow_state <> 'deleted'
         LIMIT 1",
    )
    .bind(assignment_ids)
    .fetch_optional(pool)
    .await?;
    Ok(exists.is_some())
}

#[derive(Clone, Debug, FromRow)]
pub struct AssetReportSubmissionRow {
    pub id: i64,
    pub assignment_id: i64,
    pub user_id: i64,
    pub submission_type: Option<String>,
}

pub async fn submissions_for_assignments_and_user(
    pool: &PgPool,
    assignment_ids: &[i64],
    user_id: i64,
) -> Result<Vec<AssetReportSubmissionRow>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT id, assignment_id, user_id, submission_type
         FROM submissions
         WHERE assignment_id = ANY($1)
           AND user_id = $2
           AND workflow_state IN ('submitted', 'pending_review', 'graded', 'unsubmitted')
         ORDER BY user_id ASC, id ASC",
    )
    .bind(assignment_ids)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SubmissionWithAssignmentLtiRow {
    pub submission_id: i64,
    pub submission_user_id: i64,
    pub submission_type: Option<String>,
    pub assignment_id: i64,
    pub assignment_title: Option<String>,
    pub assignment_context_type: String,
    pub assignment_context_id: i64,
    pub assignment_root_account_id: i64,
    pub assignment_workflow_state: String,
}

pub async fn find_submission_with_assignment_for_lti(
    pool: &PgPool,
    submission_id: i64,
) -> Result<Option<SubmissionWithAssignmentLtiRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.id AS submission_id,
                s.user_id AS submission_user_id,
                s.submission_type,
                a.id AS assignment_id,
                a.title AS assignment_title,
                a.context_type AS assignment_context_type,
                a.context_id AS assignment_context_id,
                a.root_account_id AS assignment_root_account_id,
                a.workflow_state AS assignment_workflow_state
         FROM submissions s
         INNER JOIN assignments a ON a.id = s.assignment_id
         WHERE s.id = $1",
    )
    .bind(submission_id)
    .fetch_optional(pool)
    .await
}

#[allow(dead_code)]
pub type _UnusedNaiveDateTime = NaiveDateTime;
