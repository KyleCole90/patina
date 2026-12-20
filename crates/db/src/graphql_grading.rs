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
         WHERE course_id = $1 AND deleted_at IS NULL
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

// ============================================================================
// Cluster B — Gradebook Enhanced SRGB queries:
// - `GradebookOutcomesQuery` (77)
// - `GradebookSubmissionsQuery` (77)
// - `GradebookAssignmentsQuery` (77)
// - `GradebookStudentQuery` (54)
// - `GradebookSubmissionCommentsQuery` (40)
// ============================================================================

pub async fn find_course_root_outcome_group_id(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM learning_outcome_groups
         WHERE context_type = 'Course'
           AND context_id = $1
           AND workflow_state <> 'deleted'
           AND learning_outcome_group_id IS NULL
         ORDER BY id ASC LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct CourseOutcomeRow {
    pub id: i64,
    pub short_description: String,
    pub description: Option<String>,
    pub display_name: Option<String>,
    pub calculation_method: Option<String>,
    pub calculation_int: Option<i16>,
    pub data: Option<String>,
    pub assessed: bool,
}

pub async fn course_root_group_outcomes(
    pool: &PgPool,
    root_group_id: i64,
) -> Result<Vec<CourseOutcomeRow>, sqlx::Error> {
    sqlx::query_as(
        "WITH RECURSIVE levels AS (
           SELECT id FROM learning_outcome_groups
           WHERE id = $1 AND workflow_state <> 'deleted'
           UNION ALL
           SELECT child.id FROM learning_outcome_groups child
           INNER JOIN levels parent ON parent.id = child.learning_outcome_group_id
           WHERE child.workflow_state <> 'deleted'
         )
         SELECT lo.id,
                lo.short_description,
                lo.description,
                lo.display_name,
                lo.calculation_method,
                lo.calculation_int,
                lo.data,
                EXISTS (
                  SELECT 1 FROM learning_outcome_results lor
                  WHERE lor.learning_outcome_id = lo.id
                    AND lor.workflow_state <> 'deleted'
                ) AS assessed
         FROM content_tags ct
         INNER JOIN learning_outcomes lo
           ON lo.id = ct.content_id AND lo.workflow_state <> 'deleted'
         INNER JOIN learning_outcome_groups logs
           ON logs.id = ct.associated_asset_id
         WHERE ct.workflow_state <> 'deleted'
           AND ct.tag_type = 'learning_outcome_association'
           AND ct.associated_asset_type = 'LearningOutcomeGroup'
           AND ct.content_type = 'LearningOutcome'
           AND ct.associated_asset_id IN (SELECT id FROM levels)
         ORDER BY LOWER(COALESCE(logs.title, '')) ASC,
                  LOWER(COALESCE(lo.short_description, '')) ASC,
                  ct.id ASC",
    )
    .bind(root_group_id)
    .fetch_all(pool)
    .await
}

pub async fn course_all_student_user_ids(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id
         FROM enrollments
         WHERE course_id = $1
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct GradebookSubmissionRow {
    pub id: i64,
    pub assignment_id: i64,
    pub user_id: i64,
    pub workflow_state: String,
    pub grade: Option<String>,
    pub score: Option<f64>,
    pub points_deducted: Option<f64>,
    pub submission_type: Option<String>,
    pub submitted_at: Option<NaiveDateTime>,
    pub cached_due_date: Option<NaiveDateTime>,
    pub grading_period_id: Option<i64>,
    pub excused: bool,
    pub redo_request: Option<bool>,
    pub sticker: Option<String>,
    pub proxy_submitter_short_name: Option<String>,
    pub late_policy_status: Option<String>,
    pub custom_grade_status_id: Option<i64>,
    pub custom_grade_status_name: Option<String>,
    pub grader_id: Option<i64>,
    pub posted_at: Option<NaiveDateTime>,
    pub graded_at: Option<NaiveDateTime>,
    pub grade_matches_current_submission: Option<bool>,
    pub cached_quiz_lti: bool,
    pub asgn_has_sub_assignments: bool,
    pub asgn_anonymous_grading: bool,
    pub asgn_settings: Option<String>,
    pub asgn_moderated_grading: bool,
    pub asgn_grades_published_at: Option<NaiveDateTime>,
    pub asgn_anonymous_peer_reviews: bool,
    pub asgn_submission_types: Option<String>,
    pub asgn_grading_type: Option<String>,
    pub asgn_points_possible: Option<f64>,
    pub asgn_grading_standard_id: Option<i64>,
    pub asgn_quiz_lti: bool,
}

pub async fn gradebook_course_submissions(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
    include_peer_review_sub_assignments: bool,
) -> Result<Vec<GradebookSubmissionRow>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT s.id,
                s.assignment_id,
                s.user_id,
                s.workflow_state,
                s.grade,
                s.score,
                s.points_deducted::float8 AS points_deducted,
                s.submission_type,
                s.submitted_at,
                s.cached_due_date,
                s.grading_period_id,
                COALESCE(s.excused, false) AS excused,
                s.redo_request,
                s.sticker,
                pu.short_name AS proxy_submitter_short_name,
                s.late_policy_status,
                s.custom_grade_status_id,
                cgs.name AS custom_grade_status_name,
                s.grader_id,
                s.posted_at,
                s.graded_at,
                s.grade_matches_current_submission,
                COALESCE(s.cached_quiz_lti, false) AS cached_quiz_lti,
                COALESCE(a.has_sub_assignments, false) AS asgn_has_sub_assignments,
                COALESCE(a.anonymous_grading, false) AS asgn_anonymous_grading,
                a.settings::text AS asgn_settings,
                COALESCE(a.moderated_grading, false) AS asgn_moderated_grading,
                a.grades_published_at AS asgn_grades_published_at,
                COALESCE(a.anonymous_peer_reviews, false) AS asgn_anonymous_peer_reviews,
                a.submission_types AS asgn_submission_types,
                a.grading_type AS asgn_grading_type,
                a.points_possible AS asgn_points_possible,
                a.grading_standard_id AS asgn_grading_standard_id,
                (COALESCE(a.submission_types = 'external_tool', false) AND EXISTS (
                  SELECT 1 FROM content_tags ct_ext
                  INNER JOIN context_external_tools cet ON cet.id = ct_ext.content_id
                  WHERE ct_ext.context_type = 'Assignment'
                    AND ct_ext.context_id = a.id
                    AND ct_ext.content_type = 'ContextExternalTool'
                    AND cet.tool_id = 'Quizzes 2'
                )) AS asgn_quiz_lti
         FROM submissions s
         INNER JOIN assignments a ON a.id = s.assignment_id
         LEFT JOIN users pu ON pu.id = s.proxy_submitter_id
         LEFT JOIN custom_grade_statuses cgs ON cgs.id = s.custom_grade_status_id
         WHERE a.context_type = 'Course'
           AND a.context_id = $1
           AND a.workflow_state = 'published'
           AND (($3 AND a.type IN ('Assignment', 'PeerReviewSubAssignment'))
                OR (NOT $3 AND a.type = 'Assignment'))
           AND s.user_id = ANY($2)
           AND s.workflow_state IN ('graded', 'pending_review', 'submitted', 'ungraded', 'unsubmitted')
         ORDER BY s.id ASC",
    )
    .bind(course_id)
    .bind(user_ids)
    .bind(include_peer_review_sub_assignments)
    .fetch_all(pool)
    .await
}

pub async fn unposted_anonymous_assignment_ids(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar(
        "SELECT DISTINCT a.id
         FROM assignments a
         WHERE a.id = ANY($1)
           AND COALESCE(a.anonymous_grading, false) = true
           AND EXISTS (
             SELECT 1
             FROM submissions s
             INNER JOIN enrollments e
               ON e.user_id = s.user_id
              AND e.course_id = a.context_id
             WHERE s.assignment_id = a.id
               AND s.workflow_state <> 'deleted'
               AND s.posted_at IS NULL
               AND e.type = 'StudentEnrollment'
               AND e.workflow_state = 'active'
           )",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct PostPolicyRow {
    pub assignment_id: Option<i64>,
    pub post_manually: bool,
}

pub async fn course_post_policies(
    pool: &PgPool,
    course_id: i64,
    assignment_ids: &[i64],
) -> Result<Vec<PostPolicyRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT assignment_id, COALESCE(post_manually, false) AS post_manually
         FROM post_policies
         WHERE (course_id = $1 AND assignment_id IS NULL)
            OR (assignment_id = ANY($2))",
    )
    .bind(course_id)
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct GradebookAssignmentRow {
    pub id: i64,
    pub parent_assignment_id: Option<i64>,
    pub assignment_group_id: Option<i64>,
    pub grading_type: Option<String>,
    pub title: Option<String>,
    pub omit_from_final_grade: bool,
    pub points_possible: Option<f64>,
    pub position: Option<i32>,
    pub submission_types: Option<String>,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub group_category_id: Option<i64>,
    pub grade_group_students_individually: bool,
    pub allowed_attempts: Option<i32>,
    pub anonymous_grading: bool,
    pub context_id: i64,
    pub grades_published_at: Option<NaiveDateTime>,
    pub moderated_grading: bool,
    pub workflow_state: String,
    pub only_visible_to_overrides: bool,
    pub has_sub_assignments: bool,
    pub peer_reviews: bool,
    pub sub_assignment_tag: Option<String>,
}

pub async fn gradebook_course_assignments(
    pool: &PgPool,
    course_id: i64,
    published_only: bool,
    hide_in_gradebook_filter: bool,
) -> Result<Vec<GradebookAssignmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id,
                a.parent_assignment_id,
                a.assignment_group_id,
                a.grading_type,
                a.title,
                COALESCE(a.omit_from_final_grade, false) AS omit_from_final_grade,
                a.points_possible,
                a.position,
                a.submission_types,
                a.due_at,
                a.unlock_at,
                a.lock_at,
                a.group_category_id,
                COALESCE(a.grade_group_students_individually, false) AS grade_group_students_individually,
                a.allowed_attempts,
                COALESCE(a.anonymous_grading, false) AS anonymous_grading,
                a.context_id,
                a.grades_published_at,
                COALESCE(a.moderated_grading, false) AS moderated_grading,
                a.workflow_state,
                COALESCE(a.only_visible_to_overrides, false) AS only_visible_to_overrides,
                COALESCE(a.has_sub_assignments, false) AS has_sub_assignments,
                COALESCE(a.peer_reviews, false) AS peer_reviews,
                a.sub_assignment_tag
         FROM assignments a
         INNER JOIN assignment_groups ag ON ag.id = a.assignment_group_id
         WHERE a.context_type = 'Course'
           AND a.context_id = $1
           AND a.type = 'Assignment'
           AND a.workflow_state <> 'deleted'
           AND (NOT $2 OR a.workflow_state = 'published')
           AND (NOT $3 OR COALESCE(a.hide_in_gradebook, false) = false)
         ORDER BY ag.position ASC NULLS LAST, a.position ASC NULLS LAST, a.id ASC",
    )
    .bind(course_id)
    .bind(published_only)
    .bind(hide_in_gradebook_filter)
    .fetch_all(pool)
    .await
}

pub async fn peer_review_sub_assignments_for_parents(
    pool: &PgPool,
    parent_ids: &[i64],
) -> Result<Vec<GradebookAssignmentRow>, sqlx::Error> {
    if parent_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT a.id,
                a.parent_assignment_id,
                a.assignment_group_id,
                a.grading_type,
                a.title,
                COALESCE(a.omit_from_final_grade, false) AS omit_from_final_grade,
                a.points_possible,
                a.position,
                a.submission_types,
                a.due_at,
                a.unlock_at,
                a.lock_at,
                a.group_category_id,
                COALESCE(a.grade_group_students_individually, false) AS grade_group_students_individually,
                a.allowed_attempts,
                COALESCE(a.anonymous_grading, false) AS anonymous_grading,
                a.context_id,
                a.grades_published_at,
                COALESCE(a.moderated_grading, false) AS moderated_grading,
                a.workflow_state,
                COALESCE(a.only_visible_to_overrides, false) AS only_visible_to_overrides,
                COALESCE(a.has_sub_assignments, false) AS has_sub_assignments,
                COALESCE(a.peer_reviews, false) AS peer_reviews,
                a.sub_assignment_tag
         FROM assignments a
         WHERE a.parent_assignment_id = ANY($1)
           AND a.type = 'PeerReviewSubAssignment'
           AND a.workflow_state <> 'deleted'",
    )
    .bind(parent_ids)
    .fetch_all(pool)
    .await
}

pub async fn assignments_with_submitted_submissions(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar(
        "SELECT DISTINCT assignment_id
         FROM submissions
         WHERE assignment_id = ANY($1)
           AND workflow_state <> 'deleted'
           AND submission_type IS NOT NULL
           AND user_id IS NOT NULL",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

pub async fn assignments_with_active_overrides(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar(
        "SELECT DISTINCT assignment_id
         FROM assignment_overrides
         WHERE assignment_id = ANY($1)
           AND workflow_state = 'active'",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

pub async fn course_has_active_grading_periods(
    pool: &PgPool,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    let exists: Option<i32> = sqlx::query_scalar(
        "SELECT 1
         FROM grading_periods gp
         INNER JOIN grading_period_groups gpg ON gpg.id = gp.grading_period_group_id
         LEFT JOIN enrollment_terms et ON et.grading_period_group_id = gpg.id
         LEFT JOIN courses c ON c.id = $1
         WHERE gp.workflow_state = 'active'
           AND gpg.workflow_state = 'active'
           AND (gpg.course_id = $1 OR et.id = c.enrollment_term_id)
         LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    Ok(exists.is_some())
}

#[derive(Clone, Debug, FromRow)]
pub struct GradebookStudentEnrollmentRow {
    pub enrollment_id: i64,
    pub user_id: i64,
    pub user_name: Option<String>,
    pub section_id: i64,
    pub section_name: String,
    pub enrollment_type: String,
    pub limit_privileges_to_course_section: bool,
    pub workflow_state: String,
    pub unposted_current_score: Option<f64>,
    pub unposted_final_score: Option<f64>,
}

pub async fn gradebook_student_enrollments(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<GradebookStudentEnrollmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id AS enrollment_id,
                e.user_id,
                u.name AS user_name,
                cs.id AS section_id,
                cs.name AS section_name,
                e.type AS enrollment_type,
                COALESCE(e.limit_privileges_to_course_section, false) AS limit_privileges_to_course_section,
                e.workflow_state,
                sc.unposted_current_score,
                sc.unposted_final_score
         FROM enrollments e
         INNER JOIN users u ON u.id = e.user_id
         INNER JOIN course_sections cs ON cs.id = e.course_section_id
         LEFT JOIN scores sc
           ON sc.enrollment_id = e.id
          AND sc.course_score = true
          AND sc.workflow_state = 'active'
         WHERE e.course_id = $1
           AND e.user_id = $2
           AND e.workflow_state <> 'deleted'
         ORDER BY e.id ASC",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn student_matches_gradebook_user_filter(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<Option<String>>, sqlx::Error> {
    let row: Option<(Option<String>,)> = sqlx::query_as(
        "SELECT u.name
         FROM users u
         WHERE u.id = $2
           AND EXISTS (
             SELECT 1 FROM enrollments e
             WHERE e.course_id = $1
               AND e.user_id = u.id
               AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
               AND e.workflow_state IN ('active', 'invited', 'completed')
           )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(n,)| n))
}

pub async fn user_login_id_in_root_account(
    pool: &PgPool,
    user_id: i64,
    root_account_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT unique_id
         FROM pseudonyms
         WHERE user_id = $1
           AND account_id = $2
           AND workflow_state <> 'deleted'
         ORDER BY position ASC NULLS LAST, id ASC
         LIMIT 1",
    )
    .bind(user_id)
    .bind(root_account_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct CourseGradingStandardRow {
    pub grading_standard_id: Option<i64>,
    pub settings: Option<String>,
}

pub async fn course_grading_standard_row(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<CourseGradingStandardRow>, sqlx::Error> {
    sqlx::query_as("SELECT grading_standard_id, settings FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SubmissionForCommentsRow {
    pub submission_id: i64,
    pub submission_user_id: i64,
    pub submission_attempt: Option<i32>,
    pub submission_grade: Option<String>,
    pub submission_score: Option<f64>,
    pub submission_posted_at: Option<NaiveDateTime>,
    pub submission_posted_comments_at: Option<NaiveDateTime>,
    pub assignment_id: i64,
    pub course_id: i64,
    pub root_account_id: i64,
    pub moderated_grading: bool,
    pub grader_comments_visible_to_graders: bool,
    pub final_grader_id: Option<i64>,
    pub grader_id: Option<i64>,
    pub pending_external_review: bool,
    pub anonymous_grading: bool,
    pub anonymous_peer_reviews: bool,
    pub grades_published_at: Option<NaiveDateTime>,
    pub assignment_workflow_state: String,
}

pub async fn find_submission_for_comments(
    pool: &PgPool,
    submission_id: i64,
) -> Result<Option<SubmissionForCommentsRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.id AS submission_id,
                s.user_id AS submission_user_id,
                s.attempt AS submission_attempt,
                s.grade AS submission_grade,
                s.score AS submission_score,
                s.posted_at AS submission_posted_at,
                s.posted_comments_at AS submission_posted_comments_at,
                a.id AS assignment_id,
                a.context_id AS course_id,
                a.root_account_id,
                COALESCE(a.moderated_grading, false) AS moderated_grading,
                COALESCE(a.grader_comments_visible_to_graders, false) AS grader_comments_visible_to_graders,
                a.final_grader_id, s.grader_id,
                COALESCE(s.workflow_state = 'pending_review' AND s.submitted_at IS NOT NULL
                    AND a.submission_types = 'external_tool', false) AS pending_external_review,
                COALESCE(a.anonymous_grading, false) AS anonymous_grading,
                COALESCE(a.anonymous_peer_reviews, false) AS anonymous_peer_reviews,
                a.grades_published_at,
                a.workflow_state AS assignment_workflow_state
         FROM submissions s
         INNER JOIN assignments a ON a.id = s.assignment_id
         WHERE s.id = $1 AND a.context_type = 'Course'",
    )
    .bind(submission_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SubmissionCommentRow {
    pub id: i64,
    pub comment: Option<String>,
    pub author_id: Option<i64>,
    pub author_name: Option<String>,
    pub author_short_name: Option<String>,
    pub author_avatar_image_url: Option<String>,
    pub author_avatar_image_source: Option<String>,
    pub author_avatar_state: Option<String>,
    pub attempt: Option<i32>,
    pub draft: bool,
    pub hidden: bool,
    pub anonymous: bool,
    pub teacher_only_comment: bool,
    pub assessment_request_id: Option<i64>,
    pub assessment_recipient: bool,
    pub media_comment_id: Option<String>,
    pub attachment_ids: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

pub async fn submission_comments_for_submission(
    pool: &PgPool,
    submission_id: i64,
    viewer: i64,
) -> Result<Vec<SubmissionCommentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT sc.id,
                sc.comment,
                sc.author_id,
                u.name AS author_name,
                u.short_name AS author_short_name,
                u.avatar_image_url AS author_avatar_image_url,
                u.avatar_image_source AS author_avatar_image_source,
                u.avatar_state AS author_avatar_state,
                sc.attempt,
                COALESCE(sc.draft, false) AS draft,
                COALESCE(sc.hidden, false) AS hidden,
                COALESCE(sc.anonymous, false) AS anonymous,
                COALESCE(sc.teacher_only_comment, false) AS teacher_only_comment,
                sc.assessment_request_id,
                COALESCE(ar.user_id = $2 OR (sc.group_comment_id IS NOT NULL
                    AND ar.assessor_id = sc.author_id AND EXISTS (
                        SELECT FROM submissions s JOIN group_memberships gm ON gm.group_id = s.group_id
                        WHERE s.id = sc.submission_id AND gm.user_id = $2 AND gm.workflow_state = 'accepted'
                    )), false) AS assessment_recipient,
                sc.media_comment_id,
                sc.attachment_ids,
                sc.created_at,
                sc.updated_at
         FROM submission_comments sc
         LEFT JOIN assessment_requests ar ON ar.id = sc.assessment_request_id
         LEFT JOIN users u ON u.id = sc.author_id
         WHERE sc.submission_id = $1
           AND sc.provisional_grade_id IS NULL
           AND COALESCE(sc.workflow_state, 'active') <> 'deleted'
         ORDER BY sc.created_at ASC, sc.id ASC",
    )
    .bind(submission_id)
    .bind(viewer)
    .fetch_all(pool)
    .await
}

// ============================================================================
// Cluster C (Part 1) — Peer Review Configuration & Allocation Rules:
// - `GetPeerReviewConfiguration` (58)
// - `GetAllocationRules` (60)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct PeerReviewAssignmentConfigRow {
    pub id: i64,
    pub context_type: String,
    pub context_id: i64,
    pub root_account_id: i64,
    pub type_name: Option<String>,
    pub workflow_state: String,
    pub group_category_id: Option<i64>,
    pub peer_reviews: Option<bool>,
    pub peer_review_count: Option<i32>,
    pub anonymous_peer_reviews: Option<bool>,
    pub intra_group_peer_reviews: Option<bool>,
    pub peer_review_submission_required: Option<bool>,
    pub peer_review_across_sections: Option<bool>,
}

pub async fn find_assignment_for_peer_review_config(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<PeerReviewAssignmentConfigRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_type, context_id, root_account_id,
                type AS type_name, workflow_state, group_category_id,
                peer_reviews, peer_review_count, anonymous_peer_reviews,
                intra_group_peer_reviews, peer_review_submission_required,
                peer_review_across_sections
         FROM assignments
         WHERE id = $1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_peer_review_sub_assignment_points(
    pool: &PgPool,
    parent_assignment_id: i64,
) -> Result<Option<Option<f64>>, sqlx::Error> {
    let row: Option<(Option<f64>,)> = sqlx::query_as(
        "SELECT points_possible
         FROM assignments
         WHERE parent_assignment_id = $1
           AND type = 'PeerReviewSubAssignment'
           AND workflow_state <> 'deleted'
         ORDER BY id ASC LIMIT 1",
    )
    .bind(parent_assignment_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(p,)| p))
}

#[derive(Clone, Debug, FromRow)]
pub struct AllocationRuleRow {
    pub id: i64,
    pub must_review: bool,
    pub review_permitted: bool,
    pub applies_to_assessor: bool,
    pub assessor_id: Option<i64>,
    pub assessor_name: Option<String>,
    pub assessee_id: Option<i64>,
    pub assessee_name: Option<String>,
}

pub async fn active_allocation_rules(
    pool: &PgPool,
    assignment_id: i64,
    search_term: Option<&str>,
) -> Result<Vec<AllocationRuleRow>, sqlx::Error> {
    if let Some(term) = search_term.filter(|s| !s.is_empty()) {
        let pattern = format!("%{term}%");
        sqlx::query_as(
            "SELECT ar.id,
                    COALESCE(ar.must_review, false) AS must_review,
                    COALESCE(ar.review_permitted, false) AS review_permitted,
                    COALESCE(ar.applies_to_assessor, false) AS applies_to_assessor,
                    ar.assessor_id,
                    au.name AS assessor_name,
                    ar.assessee_id,
                    eu.name AS assessee_name
             FROM allocation_rules ar
             INNER JOIN users au ON au.id = ar.assessor_id
             INNER JOIN users eu ON eu.id = ar.assessee_id
             WHERE ar.assignment_id = $1
               AND ar.workflow_state = 'active'
               AND (au.name ILIKE $2 OR eu.name ILIKE $2)
             ORDER BY ar.id ASC",
        )
        .bind(assignment_id)
        .bind(pattern)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT ar.id,
                    COALESCE(ar.must_review, false) AS must_review,
                    COALESCE(ar.review_permitted, false) AS review_permitted,
                    COALESCE(ar.applies_to_assessor, false) AS applies_to_assessor,
                    ar.assessor_id,
                    au.name AS assessor_name,
                    ar.assessee_id,
                    eu.name AS assessee_name
             FROM allocation_rules ar
             LEFT JOIN users au ON au.id = ar.assessor_id
             LEFT JOIN users eu ON eu.id = ar.assessee_id
             WHERE ar.assignment_id = $1
               AND ar.workflow_state = 'active'
             ORDER BY ar.id ASC",
        )
        .bind(assignment_id)
        .fetch_all(pool)
        .await
    }
}

pub async fn peer_review_must_review_counts(
    pool: &PgPool,
    assignment_id: i64,
    user_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT assessor_id, COUNT(*)::bigint
         FROM allocation_rules
         WHERE assignment_id = $1
           AND workflow_state = 'active'
           AND must_review = true
           AND assessor_id = ANY($2)
         GROUP BY assessor_id",
    )
    .bind(assignment_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

pub async fn peer_review_completed_counts(
    pool: &PgPool,
    assignment_id: i64,
    user_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT ar.assessor_id, COUNT(*)::bigint
         FROM assessment_requests ar
         INNER JOIN submissions s ON s.id = ar.asset_id AND ar.asset_type = 'Submission'
         WHERE s.assignment_id = $1
           AND ar.workflow_state = 'completed'
           AND ar.assessor_id = ANY($2)
         GROUP BY ar.assessor_id",
    )
    .bind(assignment_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

// ============================================================================
// Cluster C (Part 2) — Peer Review Student & Reviewer queries:
// - `GetPeerReviewAssignment` (108)
// - `GetReviewerSubmission` (56)
// - `GetAssignedStudents` (10)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct PeerReviewAssignmentDetailRow {
    pub id: i64,
    pub context_type: String,
    pub context_id: i64,
    pub root_account_id: i64,
    pub type_name: Option<String>,
    pub workflow_state: String,
    pub title: Option<String>,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub description: Option<String>,
    pub submission_types: Option<String>,
    pub points_possible: Option<f64>,
    pub peer_reviews: Option<bool>,
    pub peer_review_count: Option<i32>,
    pub peer_review_submission_required: Option<bool>,
    pub anonymous_peer_reviews: Option<bool>,
    pub moderated_grading: bool,
    pub anonymous_grading: bool,
    pub grades_published_at: Option<NaiveDateTime>,
    pub only_visible_to_overrides: bool,
}

pub async fn find_peer_review_assignment_detail(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<PeerReviewAssignmentDetailRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_type, context_id, root_account_id,
                type AS type_name, workflow_state, title, due_at, unlock_at, lock_at,
                description, submission_types, points_possible,
                peer_reviews, peer_review_count, peer_review_submission_required,
                anonymous_peer_reviews,
                COALESCE(moderated_grading, false) AS moderated_grading,
                COALESCE(anonymous_grading, false) AS anonymous_grading,
                grades_published_at,
                COALESCE(only_visible_to_overrides, false) AS only_visible_to_overrides
         FROM assignments
         WHERE id = $1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct PeerReviewSubAssignmentDatesRow {
    pub id: i64,
    pub points_possible: Option<f64>,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
}

pub async fn find_peer_review_sub_assignment_dates(
    pool: &PgPool,
    parent_assignment_id: i64,
) -> Result<Option<PeerReviewSubAssignmentDatesRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, points_possible, due_at, unlock_at, lock_at
         FROM assignments
         WHERE parent_assignment_id = $1
           AND type = 'PeerReviewSubAssignment'
           AND workflow_state <> 'deleted'
         ORDER BY id ASC LIMIT 1",
    )
    .bind(parent_assignment_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct AssignmentUserSubmissionBriefRow {
    pub id: i64,
    pub submitted_at: Option<NaiveDateTime>,
    pub submission_type: Option<String>,
    pub workflow_state: String,
}

pub async fn assignment_user_submissions_brief(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
) -> Result<Vec<AssignmentUserSubmissionBriefRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, submitted_at, submission_type, workflow_state
         FROM submissions
         WHERE assignment_id = $1
           AND user_id = $2
           AND workflow_state IN ('submitted', 'pending_review', 'graded')
         ORDER BY user_id ASC, id ASC",
    )
    .bind(assignment_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct AssessmentRequestDetailRow {
    pub id: i64,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub user_id: i64,
    pub user_short_name: Option<String>,
    pub rubric_assessment_id: Option<i64>,
    pub asset_id: i64,
    pub sub_attempt: Option<i32>,
    pub sub_body: Option<String>,
    pub sub_submission_type: Option<String>,
    pub sub_url: Option<String>,
    pub sub_submitted_at: Option<NaiveDateTime>,
    pub sub_media_comment_id: Option<String>,
    pub sub_attachment_ids: Option<String>,
    pub sub_attachment_id: Option<i64>,
    pub sub_user_id: i64,
    pub sub_anonymous_id: Option<String>,
    pub assessor_sub_submission_type: Option<String>,
}

pub async fn assessment_requests_for_assessor_and_assignment(
    pool: &PgPool,
    assignment_id: i64,
    course_id: i64,
    assessor_id: i64,
) -> Result<Vec<AssessmentRequestDetailRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT ar.id,
                ar.workflow_state,
                ar.created_at,
                ar.user_id,
                COALESCE(u.short_name, u.name) AS user_short_name,
                ar.rubric_assessment_id,
                ar.asset_id,
                s.attempt AS sub_attempt,
                s.body AS sub_body,
                s.submission_type AS sub_submission_type,
                s.url AS sub_url,
                s.submitted_at AS sub_submitted_at,
                s.media_comment_id AS sub_media_comment_id,
                s.attachment_ids AS sub_attachment_ids,
                s.attachment_id AS sub_attachment_id,
                s.user_id AS sub_user_id,
                s.anonymous_id AS sub_anonymous_id,
                asub.submission_type AS assessor_sub_submission_type
         FROM assessment_requests ar
         INNER JOIN submissions s ON s.id = ar.asset_id AND ar.asset_type = 'Submission'
         INNER JOIN users u ON u.id = ar.user_id
         LEFT JOIN submissions asub ON asub.id = ar.assessor_asset_id AND ar.assessor_asset_type = 'Submission'
         WHERE ar.assessor_id = $3
           AND s.assignment_id = $1
           AND ar.workflow_state <> 'deleted'
           AND EXISTS (
             SELECT 1 FROM enrollments e
             INNER JOIN enrollment_states es ON es.enrollment_id = e.id
             WHERE e.course_id = $2
               AND e.user_id = ar.user_id
               AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
               AND e.workflow_state = 'active'
               AND es.state = 'active'
               AND es.restricted_access = false
           )
         ORDER BY ar.id ASC",
    )
    .bind(assignment_id)
    .bind(course_id)
    .bind(assessor_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct RubricAssociationWithRubricRow {
    pub association_id: i64,
    pub hide_points: bool,
    pub hide_score_total: bool,
    pub use_for_grading: bool,
    pub rubric_id: i64,
    pub rubric_title: Option<String>,
    pub rubric_data: Option<String>,
    pub free_form_criterion_comments: bool,
    pub rubric_hide_score_total: bool,
    pub points_possible: Option<f64>,
    pub rating_order: Option<String>,
    pub button_display: Option<String>,
}

/// `assignment.rubric_association` (its oldest grading one) when active.
pub async fn find_active_rubric_for_assignment(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<RubricAssociationWithRubricRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT ra.id AS association_id,
                COALESCE(ra.hide_points, false) AS hide_points,
                COALESCE(ra.hide_score_total, false) AS hide_score_total,
                COALESCE(ra.use_for_grading, false) AS use_for_grading,
                r.id AS rubric_id,
                r.title AS rubric_title,
                r.data AS rubric_data,
                COALESCE(r.free_form_criterion_comments, false) AS free_form_criterion_comments,
                COALESCE(r.hide_score_total, false) AS rubric_hide_score_total,
                r.points_possible,
                r.rating_order,
                r.button_display
         FROM (SELECT * FROM rubric_associations
               WHERE association_type = 'Assignment' AND association_id = $1 AND purpose = 'grading'
               ORDER BY created_at, id LIMIT 1) ra
         INNER JOIN rubrics r ON r.id = ra.rubric_id
         WHERE ra.workflow_state = 'active'
           AND r.workflow_state <> 'deleted'",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct RubricAssessmentRow {
    pub id: i64,
    pub user_id: Option<i64>,
    pub rubric_id: Option<i64>,
    pub rubric_association_id: Option<i64>,
    pub score: Option<f64>,
    pub data: Option<String>,
    pub assessment_type: Option<String>,
    pub assessor_id: Option<i64>,
    pub assessor_name: Option<String>,
    pub assessor_short_name: Option<String>,
    pub artifact_attempt: Option<i32>,
}

/// `rubric_assessment.versions` (`order(number: :desc)`): `(versionable_id, yaml)`.
pub async fn rubric_assessment_version_yamls(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT versionable_id, COALESCE(yaml, '') FROM versions
         WHERE versionable_type = 'RubricAssessment' AND versionable_id = ANY($1)
         ORDER BY versionable_id, number DESC",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `(name, short_name)` of each user in `ids`.
pub async fn user_names(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, Option<String>, Option<String>)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as("SELECT id, name, COALESCE(short_name, name) FROM users WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

pub async fn rubric_assessments_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<RubricAssessmentRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT ra.id, ra.user_id, ra.rubric_id, ra.rubric_association_id,
                ra.score, ra.data, ra.assessment_type, ra.assessor_id,
                u.name AS assessor_name, COALESCE(u.short_name, u.name) AS assessor_short_name,
                ra.artifact_attempt
         FROM rubric_assessments ra
         LEFT JOIN users u ON u.id = ra.assessor_id
         WHERE ra.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn rubric_assessments_for_submission(
    pool: &PgPool,
    submission_id: i64,
) -> Result<Vec<RubricAssessmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT ra.id, ra.user_id, ra.rubric_id, ra.rubric_association_id,
                ra.score, ra.data, ra.assessment_type, ra.assessor_id,
                u.name AS assessor_name, COALESCE(u.short_name, u.name) AS assessor_short_name,
                ra.artifact_attempt
         FROM rubric_assessments ra
         LEFT JOIN users u ON u.id = ra.assessor_id
         WHERE ra.artifact_type = 'Submission'
           AND ra.artifact_id = $1
         ORDER BY ra.id ASC",
    )
    .bind(submission_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ReviewerSubmissionRow {
    pub id: i64,
    pub user_id: i64,
    pub attempt: Option<i32>,
    pub posted_at: Option<NaiveDateTime>,
    pub posted_comments_at: Option<NaiveDateTime>,
    pub assignment_id: i64,
    pub course_id: i64,
    pub root_account_id: i64,
    pub moderated_grading: bool,
    pub anonymous_grading: bool,
    pub anonymous_peer_reviews: bool,
    pub grades_published_at: Option<NaiveDateTime>,
    pub grader_names_visible_to_final_grader: bool,
}

pub async fn find_reviewer_submission(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
) -> Result<Option<ReviewerSubmissionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.id,
                s.user_id,
                s.attempt,
                s.posted_at,
                s.posted_comments_at,
                a.id AS assignment_id,
                a.context_id AS course_id,
                a.root_account_id,
                COALESCE(a.moderated_grading, false) AS moderated_grading,
                COALESCE(a.anonymous_grading, false) AS anonymous_grading,
                COALESCE(a.anonymous_peer_reviews, false) AS anonymous_peer_reviews,
                a.grades_published_at,
                COALESCE(a.grader_names_visible_to_final_grader, false) AS grader_names_visible_to_final_grader
         FROM submissions s
         INNER JOIN assignments a ON a.id = s.assignment_id
         WHERE s.assignment_id = $1
           AND s.user_id = $2
           AND s.workflow_state <> 'deleted'
           AND a.context_type = 'Course'
         ORDER BY s.id ASC LIMIT 1",
    )
    .bind(assignment_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct AssignedAssessmentBriefRow {
    pub asset_id: i64,
    pub workflow_state: String,
    pub asset_submission_type: Option<String>,
}

pub async fn assigned_assessments_for_submission(
    pool: &PgPool,
    submission_id: i64,
) -> Result<Vec<AssignedAssessmentBriefRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT ar.asset_id,
                ar.workflow_state,
                s.submission_type AS asset_submission_type
         FROM assessment_requests ar
         LEFT JOIN submissions s ON s.id = ar.asset_id AND ar.asset_type = 'Submission'
         WHERE ar.assessor_asset_type = 'Submission'
           AND ar.assessor_asset_id = $1
           AND ar.workflow_state <> 'deleted'
         ORDER BY ar.id ASC",
    )
    .bind(submission_id)
    .fetch_all(pool)
    .await
}

// ============================================================================
// Cluster D & Bonus — Student Comments, NextSubmission, GradeSummary,
// ScheduledPost, CommentBankItems, AccountGradingStatus
// ============================================================================


pub async fn submission_participation_state(
    pool: &PgPool,
    submission_id: i64,
    user_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT workflow_state FROM content_participations
         WHERE content_type = 'Submission'
           AND content_id = $1
           AND user_id = $2
         ORDER BY id DESC
         LIMIT 1",
    )
    .bind(submission_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn viewed_submission_comment_ids(
    pool: &PgPool,
    user_id: i64,
    comment_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if comment_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar(
        "SELECT submission_comment_id
         FROM viewed_submission_comments
         WHERE user_id = $1 AND submission_comment_id = ANY($2)",
    )
    .bind(user_id)
    .bind(comment_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ScheduledPostRow {
    pub id: i64,
    pub post_comments_at: NaiveDateTime,
    pub post_grades_at: NaiveDateTime,
}

pub async fn find_scheduled_post_for_assignment(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<ScheduledPostRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, post_comments_at, post_grades_at
         FROM scheduled_posts
         WHERE assignment_id = $1
         ORDER BY id ASC LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct CommentBankItemRow {
    pub id: i64,
    pub comment: Option<String>,
}

pub async fn user_comment_bank_items(
    pool: &PgPool,
    user_id: i64,
    query: Option<&str>,
) -> Result<Vec<CommentBankItemRow>, sqlx::Error> {
    if let Some(q) = query.map(str::trim).filter(|s| !s.is_empty()) {
        let pattern = format!("%{q}%");
        sqlx::query_as(
            "SELECT id, comment
             FROM comment_bank_items
             WHERE user_id = $1
               AND workflow_state <> 'deleted'
               AND comment ILIKE $2
             ORDER BY id ASC",
        )
        .bind(user_id)
        .bind(pattern)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT id, comment
             FROM comment_bank_items
             WHERE user_id = $1
               AND workflow_state <> 'deleted'
             ORDER BY id ASC",
        )
        .bind(user_id)
        .fetch_all(pool)
        .await
    }
}

#[derive(Clone, Debug, FromRow)]
pub struct CustomGradeStatusRow {
    pub id: i64,
    pub color: String,
    pub name: String,
    pub icon: Option<String>,
}

pub async fn account_custom_grade_statuses(
    pool: &PgPool,
    account_id: i64,
) -> Result<Vec<CustomGradeStatusRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, color, name, icon
         FROM custom_grade_statuses
         WHERE root_account_id = $1 AND workflow_state = 'active'
         ORDER BY id ASC",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct StandardGradeStatusRow {
    pub id: i64,
    pub color: String,
    pub status_name: String,
}

pub async fn account_standard_grade_statuses(
    pool: &PgPool,
    account_id: i64,
) -> Result<Vec<StandardGradeStatusRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, color, status_name
         FROM standard_grade_statuses
         WHERE root_account_id = $1
         ORDER BY id ASC",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct AssignmentGroupGradeSummaryRow {
    pub id: i64,
    pub name: Option<String>,
    pub group_weight: Option<f64>,
    pub position: Option<i32>,
    pub rules: Option<String>,
}

pub async fn grade_summary_assignment_groups(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<AssignmentGroupGradeSummaryRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, group_weight, position, rules
         FROM assignment_groups
         WHERE context_type = 'Course'
           AND context_id = $1
           AND workflow_state = 'available'
         ORDER BY position ASC NULLS LAST, id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct AssignmentGroupScoreRow {
    pub assignment_group_id: i64,
    pub current_score: Option<f64>,
    pub override_score: Option<f64>,
    pub final_score: Option<f64>,
    pub course_section_id: i64,
    pub enrollment_type: String,
    pub user_id: i64,
    pub limit_privileges_to_course_section: bool,
}

pub async fn assignment_group_scores_for_course(
    pool: &PgPool,
    course_id: i64,
    group_ids: &[i64],
    only_user_id: Option<i64>,
) -> Result<Vec<AssignmentGroupScoreRow>, sqlx::Error> {
    if group_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT sc.assignment_group_id,
                sc.current_score,
                sc.override_score,
                sc.final_score,
                COALESCE(e.course_section_id, 0) AS course_section_id,
                e.type AS enrollment_type,
                e.user_id,
                COALESCE(e.limit_privileges_to_course_section, false) AS limit_privileges_to_course_section
         FROM scores sc
         INNER JOIN enrollments e ON e.id = sc.enrollment_id
         WHERE sc.assignment_group_id = ANY($1)
           AND sc.workflow_state = 'active'
           AND e.course_id = $2
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND e.workflow_state <> 'deleted'
           AND ($3::bigint IS NULL OR e.user_id = $3)
         ORDER BY sc.id ASC",
    )
    .bind(group_ids)
    .bind(course_id)
    .bind(only_user_id)
    .fetch_all(pool)
    .await
}

pub async fn assignment_titles_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as("SELECT id, title FROM assignments WHERE id = ANY($1) ORDER BY id ASC")
        .bind(ids)
        .fetch_all(pool)
        .await
}

pub async fn course_group_weighting_scheme(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT group_weighting_scheme FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

pub async fn user_course_override_scores(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<Option<f64>>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT sc.override_score
         FROM enrollments e
         LEFT JOIN scores sc
           ON sc.enrollment_id = e.id
          AND sc.course_score = true
          AND sc.workflow_state = 'active'
         WHERE e.course_id = $1
           AND e.user_id = $2
           AND e.workflow_state <> 'deleted'
         ORDER BY e.id ASC",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn course_has_active_grading_period_group(
    pool: &PgPool,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    let exists: Option<i32> = sqlx::query_scalar(
        "SELECT 1
         FROM grading_period_groups gpg
         LEFT JOIN enrollment_terms et ON et.grading_period_group_id = gpg.id
         LEFT JOIN courses c ON c.id = $1
         WHERE gpg.workflow_state = 'active'
           AND (gpg.course_id = $1 OR et.id = c.enrollment_term_id)
         LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    Ok(exists.is_some())
}

pub async fn submission_has_auto_grade_result(
    pool: &PgPool,
    submission_id: i64,
    attempt: Option<i32>,
) -> Result<bool, sqlx::Error> {
    let eff = attempt.unwrap_or(1);
    let exists: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM auto_grade_results
         WHERE submission_id = $1 AND attempt = $2
         LIMIT 1",
    )
    .bind(submission_id)
    .bind(eff)
    .fetch_optional(pool)
    .await?;
    Ok(exists.is_some())
}

pub async fn user_course_enrollment_types(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT user_id, type
         FROM enrollments
         WHERE course_id = $1
           AND user_id = ANY($2)
           AND workflow_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

pub async fn assigned_students_for_course(
    pool: &PgPool,
    course_id: i64,
    cleaned_search: Option<&str>,
    sections: Option<&[i64]>,
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if let Some(term) = cleaned_search.filter(|s| !s.is_empty()) {
        let pattern = format!("%{term}%");
        sqlx::query_as(
            "SELECT DISTINCT u.id, u.name
             FROM users u
             INNER JOIN enrollments e ON e.user_id = u.id
             INNER JOIN enrollment_states es ON es.enrollment_id = e.id
             WHERE e.course_id = $1
               AND e.type = 'StudentEnrollment'
               AND e.workflow_state = 'active'
               AND es.state = 'active'
               AND es.restricted_access = false
               AND ($3::int8[] IS NULL OR e.course_section_id = ANY($3))
               AND (
                 REPLACE(REPLACE(COALESCE(u.sortable_name, ''), ',', ''), ' ', '') ILIKE $2
                 OR REPLACE(COALESCE(u.name, ''), ' ', '') ILIKE $2
               )
             ORDER BY u.id ASC",
        )
        .bind(course_id)
        .bind(pattern)
        .bind(sections)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT DISTINCT u.id, u.name
             FROM users u
             INNER JOIN enrollments e ON e.user_id = u.id
             INNER JOIN enrollment_states es ON es.enrollment_id = e.id
             WHERE e.course_id = $1
               AND e.type = 'StudentEnrollment'
               AND e.workflow_state = 'active'
               AND es.state = 'active'
               AND es.restricted_access = false
             AND ($2::int8[] IS NULL OR e.course_section_id = ANY($2))
             ORDER BY u.id ASC",
        )
        .bind(course_id)
        .bind(sections)
        .fetch_all(pool)
        .await
    }
}

pub async fn course_user_has_enrollment_for_users_conn(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let exists: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM enrollments
         WHERE course_id = $1
           AND user_id = $2
           AND workflow_state IN ('active', 'invited', 'completed', 'inactive')
         LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(exists.is_some())
}

// ============================================================================
// Wave 6: Grading periods + discussion checkpoints for GraphQL grading ops
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct GradingPeriodGroupRow {
    pub id: i64,
    pub title: Option<String>,
    pub weighted: bool,
    pub display_totals_for_all_grading_periods: bool,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct GradingPeriodRow {
    pub id: i64,
    pub grading_period_group_id: i64,
    pub title: Option<String>,
    pub start_date: Option<NaiveDateTime>,
    pub end_date: Option<NaiveDateTime>,
    pub close_date: Option<NaiveDateTime>,
    pub weight: Option<f64>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub group_weighted: bool,
    pub group_display_totals: bool,
}

/// `Course#relevant_grading_period_group`: active course-level group first,
/// else active group attached to the course's `enrollment_term`.
pub async fn course_relevant_grading_period_group(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<GradingPeriodGroupRow>, sqlx::Error> {
    let direct: Option<GradingPeriodGroupRow> = sqlx::query_as(
        "SELECT id, title,
                COALESCE(weighted, FALSE) AS weighted,
                COALESCE(display_totals_for_all_grading_periods, FALSE) AS display_totals_for_all_grading_periods,
                created_at, updated_at
         FROM grading_period_groups
         WHERE course_id = $1 AND workflow_state = 'active'
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    if direct.is_some() {
        return Ok(direct);
    }
    sqlx::query_as(
        "SELECT gpg.id, gpg.title,
                COALESCE(gpg.weighted, FALSE) AS weighted,
                COALESCE(gpg.display_totals_for_all_grading_periods, FALSE) AS display_totals_for_all_grading_periods,
                gpg.created_at, gpg.updated_at
         FROM courses c
         INNER JOIN enrollment_terms et ON et.id = c.enrollment_term_id
         INNER JOIN grading_period_groups gpg ON gpg.id = et.grading_period_group_id
         WHERE c.id = $1 AND gpg.workflow_state = 'active'
         LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// `GradingPeriod.for(course).order(:start_date)`.
pub async fn course_grading_periods(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<GradingPeriodRow>, sqlx::Error> {
    let direct: Vec<GradingPeriodRow> = sqlx::query_as(
        "SELECT gp.id, gp.grading_period_group_id, gp.title,
                gp.start_date, gp.end_date, gp.close_date,
                gp.weight::double precision AS weight,
                gp.created_at, gp.updated_at,
                COALESCE(gpg.weighted, FALSE) AS group_weighted,
                COALESCE(gpg.display_totals_for_all_grading_periods, FALSE) AS group_display_totals
         FROM grading_periods gp
         INNER JOIN grading_period_groups gpg ON gpg.id = gp.grading_period_group_id
         WHERE gpg.course_id = $1
           AND gpg.workflow_state = 'active'
           AND gp.workflow_state = 'active'
         ORDER BY gp.start_date ASC NULLS LAST, gp.id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    if !direct.is_empty() {
        return Ok(direct);
    }
    sqlx::query_as(
        "SELECT gp.id, gp.grading_period_group_id, gp.title,
                gp.start_date, gp.end_date, gp.close_date,
                gp.weight::double precision AS weight,
                gp.created_at, gp.updated_at,
                COALESCE(gpg.weighted, FALSE) AS group_weighted,
                COALESCE(gpg.display_totals_for_all_grading_periods, FALSE) AS group_display_totals
         FROM courses c
         INNER JOIN enrollment_terms et ON et.id = c.enrollment_term_id
         INNER JOIN grading_period_groups gpg ON gpg.id = et.grading_period_group_id
         INNER JOIN grading_periods gp ON gp.grading_period_group_id = gpg.id
         WHERE c.id = $1
           AND gpg.workflow_state = 'active'
           AND gp.workflow_state = 'active'
         ORDER BY gp.start_date ASC NULLS LAST, gp.id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn grading_periods_for_group(
    pool: &PgPool,
    group_id: i64,
) -> Result<Vec<GradingPeriodRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT gp.id, gp.grading_period_group_id, gp.title,
                gp.start_date, gp.end_date, gp.close_date,
                gp.weight::double precision AS weight,
                gp.created_at, gp.updated_at,
                COALESCE(gpg.weighted, FALSE) AS group_weighted,
                COALESCE(gpg.display_totals_for_all_grading_periods, FALSE) AS group_display_totals
         FROM grading_periods gp
         INNER JOIN grading_period_groups gpg ON gpg.id = gp.grading_period_group_id
         WHERE gp.grading_period_group_id = $1
           AND gp.workflow_state = 'active'
         ORDER BY gp.id ASC",
    )
    .bind(group_id)
    .fetch_all(pool)
    .await
}

pub async fn enrollment_term_ids_for_group(
    pool: &PgPool,
    group_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM enrollment_terms
         WHERE grading_period_group_id = $1
         ORDER BY id ASC",
    )
    .bind(group_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct UserCourseOverrideScoreRow {
    pub course_section_id: i64,
    pub enrollment_type: String,
    pub limit_privileges_to_course_section: bool,
    pub override_score: Option<f64>,
}

pub async fn user_course_override_score_rows_for_period(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
    grading_period_id: Option<i64>,
) -> Result<Vec<UserCourseOverrideScoreRow>, sqlx::Error> {
    if let Some(gpid) = grading_period_id {
        sqlx::query_as(
            "SELECT COALESCE(e.course_section_id, 0) AS course_section_id,
                    e.type AS enrollment_type,
                    COALESCE(e.limit_privileges_to_course_section, false) AS limit_privileges_to_course_section,
                    sc.override_score
             FROM enrollments e
             LEFT JOIN scores sc
               ON sc.enrollment_id = e.id
              AND sc.grading_period_id = $3
              AND sc.workflow_state = 'active'
             WHERE e.course_id = $1
               AND e.user_id = $2
               AND e.workflow_state <> 'deleted'
             ORDER BY e.id ASC",
        )
        .bind(course_id)
        .bind(user_id)
        .bind(gpid)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT COALESCE(e.course_section_id, 0) AS course_section_id,
                    e.type AS enrollment_type,
                    COALESCE(e.limit_privileges_to_course_section, false) AS limit_privileges_to_course_section,
                    sc.override_score
             FROM enrollments e
             LEFT JOIN scores sc
               ON sc.enrollment_id = e.id
              AND sc.course_score = true
              AND sc.workflow_state = 'active'
             WHERE e.course_id = $1
               AND e.user_id = $2
               AND e.workflow_state <> 'deleted'
             ORDER BY e.id ASC",
        )
        .bind(course_id)
        .bind(user_id)
        .fetch_all(pool)
        .await
    }
}

pub async fn user_course_override_scores_for_period(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
    grading_period_id: Option<i64>,
) -> Result<Vec<Option<f64>>, sqlx::Error> {
    if let Some(gpid) = grading_period_id {
        sqlx::query_scalar(
            "SELECT sc.override_score
             FROM enrollments e
             LEFT JOIN scores sc
               ON sc.enrollment_id = e.id
              AND sc.grading_period_id = $3
              AND sc.workflow_state = 'active'
             WHERE e.course_id = $1
               AND e.user_id = $2
               AND e.workflow_state <> 'deleted'
             ORDER BY e.id ASC",
        )
        .bind(course_id)
        .bind(user_id)
        .bind(gpid)
        .fetch_all(pool)
        .await
    } else {
        user_course_override_scores(pool, course_id, user_id).await
    }
}

#[derive(Clone, Debug, FromRow)]
pub struct CheckpointRow {
    pub id: i64,
    pub parent_assignment_id: i64,
    pub title: Option<String>,
    pub sub_assignment_tag: String,
    pub points_possible: f64,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub only_visible_to_overrides: bool,
}

/// `Assignment#ordered_sub_assignments` (`active.order(sub_assignment_tag: :desc)`).
pub async fn checkpoints_for_assignments(
    pool: &PgPool,
    parent_ids: &[i64],
) -> Result<Vec<CheckpointRow>, sqlx::Error> {
    if parent_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT id, parent_assignment_id, title,
                COALESCE(sub_assignment_tag, '') AS sub_assignment_tag,
                COALESCE(points_possible, 0.0)::double precision AS points_possible,
                due_at, unlock_at, lock_at,
                COALESCE(only_visible_to_overrides, FALSE) AS only_visible_to_overrides
         FROM assignments
         WHERE parent_assignment_id = ANY($1)
           AND type = 'SubAssignment'
           AND workflow_state NOT IN ('deleted', 'deleting', 'failed_to_duplicate', 'failed_to_migrate')
         ORDER BY sub_assignment_tag DESC, id ASC",
    )
    .bind(parent_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SubAssignmentSubRow {
    pub id: i64,
    pub parent_assignment_id: i64,
    pub assignment_id: i64,
    pub user_id: i64,
    pub sub_assignment_tag: String,
    pub grade: Option<String>,
    pub score: Option<f64>,
    pub published_grade: Option<String>,
    pub published_score: Option<f64>,
    pub grade_matches_current_submission: Option<bool>,
    pub excused: bool,
    pub points_deducted: Option<f64>,
    pub posted_at: Option<NaiveDateTime>,
    pub workflow_state: String,
    pub submission_type: Option<String>,
    pub graded_at: Option<NaiveDateTime>,
    pub grader_id: Option<i64>,
}

/// Include deleted rows to distinguish a missing submission from an inactive one for `(parent_assignment_id, user_id)` pairs.
pub async fn sub_assignment_submissions_for_parents(
    pool: &PgPool,
    parent_ids: &[i64],
    user_ids: &[i64],
) -> Result<Vec<SubAssignmentSubRow>, sqlx::Error> {
    if parent_ids.is_empty() || user_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT s.id,
                a.parent_assignment_id,
                s.assignment_id,
                s.user_id,
                COALESCE(a.sub_assignment_tag, '') AS sub_assignment_tag,
                s.grade,
                s.score,
                s.published_grade,
                s.published_score,
                s.grade_matches_current_submission,
                COALESCE(s.excused, FALSE) AS excused,
                s.points_deducted::float8 AS points_deducted,
                s.posted_at,
                s.workflow_state,
                s.submission_type,
                s.graded_at,
                s.grader_id
         FROM assignments a
         INNER JOIN submissions s
           ON s.assignment_id = a.id
          AND s.user_id = ANY($2)
         WHERE a.parent_assignment_id = ANY($1)
           AND a.type = 'SubAssignment'
           AND a.workflow_state NOT IN ('deleted', 'deleting', 'failed_to_duplicate', 'failed_to_migrate')
         ORDER BY a.id ASC, s.id ASC",
    )
    .bind(parent_ids)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

// ============================================================================
// Wave 11: GetStudentSubmissionComments attachments & media objects
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct CommentAttachmentRow {
    pub id: i64,
    pub display_name: Option<String>,
    pub filename: Option<String>,
    pub content_type: Option<String>,
    pub uuid: Option<String>,
    pub file_state: Option<String>,
    pub locked: Option<bool>,
    pub lock_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
}

pub async fn comment_attachments_for_assignment(
    pool: &PgPool,
    assignment_id: i64,
    ids: &[i64],
) -> Result<Vec<CommentAttachmentRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT id, display_name, filename, content_type, uuid, file_state, locked, lock_at, unlock_at
         FROM attachments
         WHERE id = ANY($1)
           AND context_type = 'Assignment'
           AND context_id = $2
           AND COALESCE(file_state, 'available') NOT IN ('deleted', 'broken')
         ORDER BY id ASC",
    )
    .bind(ids)
    .bind(assignment_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct CommentMediaObjectRow {
    pub id: i64,
    pub media_id: String,
    pub title: Option<String>,
    pub media_type: Option<String>,
    pub attachment_id: Option<i64>,
}

pub async fn media_objects_by_media_ids(
    pool: &PgPool,
    media_ids: &[String],
) -> Result<Vec<CommentMediaObjectRow>, sqlx::Error> {
    if media_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT id, media_id, title, media_type, attachment_id
         FROM media_objects
         WHERE media_id = ANY($1)
         ORDER BY id ASC",
    )
    .bind(media_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct CommentMediaTrackRow {
    pub id: i64,
    pub media_object_id: i64,
    pub attachment_id: Option<i64>,
    pub locale: Option<String>,
    pub content: Option<String>,
    pub kind: Option<String>,
}

pub async fn media_tracks_for_objects(
    pool: &PgPool,
    media_object_ids: &[i64],
) -> Result<Vec<CommentMediaTrackRow>, sqlx::Error> {
    if media_object_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT id, media_object_id, attachment_id, locale, content, kind
         FROM media_tracks
         WHERE media_object_id = ANY($1)
           AND COALESCE(workflow_state, 'active') <> 'deleted'
         ORDER BY locale ASC NULLS LAST, id ASC",
    )
    .bind(media_object_ids)
    .fetch_all(pool)
    .await
}

/// The submission ids of a page of `CourseType#submissions_connection` in
/// the order Rails reads them: its own SQL (no ORDER BY) with the user and
/// assignment ids inlined as ActiveRecord inlines them.
pub async fn rails_order_submission_ids(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
    include_peer_review_sub_assignments: bool,
    offset: usize,
) -> Result<Vec<i64>, sqlx::Error> {
    use sqlx::Row;
    let types = if include_peer_review_sub_assignments { "'Assignment', 'PeerReviewSubAssignment'" } else { "'Assignment'" };
    let aids: Vec<i64> = sqlx::query_scalar(&format!(
        "SELECT id FROM assignments WHERE context_id = $1 AND context_type = 'Course' \
         AND workflow_state = 'published' AND type IN ({types})"
    ))
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    if user_ids.is_empty() || aids.is_empty() {
        return Ok(vec![]);
    }
    let cond = |col: &str, ids: &[i64]| match ids {
        [one] => format!("\"submissions\".\"{col}\" = {one}"),
        _ => format!(
            "\"submissions\".\"{col}\" IN ({})",
            ids.iter().map(i64::to_string).collect::<Vec<_>>().join(", ")
        ),
    };
    let sql = format!(
        "SELECT \"submissions\".* FROM \"public\".\"submissions\" INNER JOIN \"public\".\"assignments\" \
         ON \"assignments\".\"id\" = \"submissions\".\"assignment_id\" WHERE (submissions.workflow_state <> 'deleted') \
         AND {} AND {} AND \"submissions\".\"workflow_state\" IN ('graded', 'pending_review', 'submitted', 'ungraded', 'unsubmitted') \
         LIMIT 100 OFFSET {offset}",
        cond("user_id", user_ids),
        cond("assignment_id", &aids)
    );
    sqlx::query(&sql).fetch_all(pool).await?.iter().map(|r| r.try_get("id")).collect()
}

/// Submission lookup for `Mutations::MarkSubmissionCommentsRead` (`Submission.find`).
#[derive(Clone, Debug, FromRow)]
pub struct SubmissionForMarkReadRow {
    pub id: i64,
    pub assignment_id: i64,
    pub course_id: i64,
}

pub async fn find_submission_for_mark_read(
    pool: &PgPool,
    submission_id: i64,
) -> Result<Option<SubmissionForMarkReadRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.id, s.assignment_id, a.context_id AS course_id
         FROM submissions s
         INNER JOIN assignments a ON a.id = s.assignment_id
         WHERE s.id = $1",
    )
    .bind(submission_id)
    .fetch_optional(pool)
    .await
}

/// `submission.submission_comments.where(id: ids).limit(200).pluck(:id)`.
pub async fn submission_comment_ids_for_mark_read(
    pool: &PgPool,
    submission_id: i64,
    comment_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if comment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT id FROM submission_comments
         WHERE submission_id = $1 AND provisional_grade_id IS NULL AND id = ANY($2)
         ORDER BY created_at ASC
         LIMIT 200",
    )
    .bind(submission_id)
    .bind(comment_ids)
    .fetch_all(pool)
    .await
}

/// `ViewedSubmissionComment.create!(submission_comment_id:, user:, viewed_at:)`.
pub async fn insert_viewed_submission_comment(
    pool: &PgPool,
    user_id: i64,
    submission_comment_id: i64,
    viewed_at: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    sqlx::query(
        "INSERT INTO viewed_submission_comments (user_id, submission_comment_id, viewed_at)
         VALUES ($1, $2, $3)",
    )
    .bind(scope.stored(user_id)?)
    .bind(scope.stored(submission_comment_id)?)
    .bind(viewed_at)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `SubmissionComment.where(id: ids)` returning ids in DB scan order.
pub async fn submission_comment_ids_where(
    pool: &PgPool,
    comment_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if comment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT id FROM submission_comments WHERE id = ANY($1)",
    )
    .bind(comment_ids)
    .fetch_all(pool)
    .await
}

/// `Assignment#ordered_moderation_graders_with_slot_taken`: the graders' user
/// ids, in `anonymous_id` order (their 1-based position names them).
pub async fn slot_taking_moderation_grader_ids(pool: &PgPool, assignment_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT user_id FROM moderation_graders WHERE assignment_id = $1 AND slot_taken \
         ORDER BY anonymous_id",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await
}

/// `Assignment#grader_names_visible_to_final_grader?`.
pub async fn grader_names_visible_to_final_grader(pool: &PgPool, assignment_id: i64) -> Result<bool, sqlx::Error> {
    let v: Option<bool> = sqlx::query_scalar("SELECT grader_names_visible_to_final_grader FROM assignments WHERE id = $1")
        .bind(assignment_id)
        .fetch_optional(pool)
        .await?;
    Ok(v.unwrap_or(true))
}

/// A rubric assessment's own association, whatever its state
/// (`load_association(:rubric_association)`), with its rubric's data.
#[derive(Clone, Debug, FromRow)]
pub struct AssessmentAssociationRow {
    pub association_id: i64,
    pub hide_points: bool,
    pub hide_score_total: bool,
    pub use_for_grading: bool,
    pub rubric_data: Option<String>,
}

pub async fn rubric_association_by_id(
    pool: &PgPool,
    association_id: i64,
) -> Result<Option<AssessmentAssociationRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT ra.id AS association_id,
                COALESCE(ra.hide_points, false) AS hide_points,
                COALESCE(ra.hide_score_total, false) AS hide_score_total,
                COALESCE(ra.use_for_grading, false) AS use_for_grading,
                r.data AS rubric_data
         FROM rubric_associations ra
         LEFT JOIN rubrics r ON r.id = ra.rubric_id
         WHERE ra.id = $1",
    )
    .bind(association_id)
    .fetch_optional(pool)
    .await
}

/// `Assignment#rubric_association` (its first grading association by
/// `created_at`, whatever its state): the id, and whether it is active.
pub async fn assignment_grading_association(pool: &PgPool, assignment_id: i64) -> Result<Option<(i64, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, workflow_state = 'active' FROM rubric_associations \
         WHERE association_type = 'Assignment' AND association_id = $1 AND purpose = 'grading' \
         ORDER BY created_at, id LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

/// `Loaders::MediaObjectLoader`: the media object for a `media_id`, any state.
pub async fn media_object_by_media_id(
    pool: &PgPool,
    media_id: &str,
) -> Result<Option<(i64, Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as("SELECT id, media_type, title FROM media_objects WHERE media_id = $1 ORDER BY id DESC LIMIT 1")
        .bind(media_id)
        .fetch_optional(pool)
        .await
}

/// Graded pages and topics use the assignment's dates. Quizzes also
/// check a manual unlock on the viewer's first submission.
pub async fn peer_review_submittable(
    pool: &PgPool,
    assignment: i64,
    kind: &str,
    user: i64,
) -> Result<Option<(i64, bool)>, sqlx::Error> {
    let query = match kind {
        "DiscussionTopic" => "SELECT id, COALESCE(could_be_locked, false)
            FROM discussion_topics WHERE assignment_id = $1 AND root_topic_id IS NULL
            ORDER BY created_at LIMIT 1",
        "WikiPage" => "SELECT id, COALESCE(could_be_locked, false)
            FROM wiki_pages WHERE assignment_id = $1 LIMIT 1",
        "Quizzes::Quiz" => return sqlx::query_as(
            "SELECT q.id, NOT COALESCE((SELECT manually_unlocked FROM quiz_submissions
             WHERE quiz_id = q.id AND user_id = $2 ORDER BY id LIMIT 1), false)
             FROM quizzes q WHERE assignment_id = $1 LIMIT 1",
        ).bind(assignment).bind(user).fetch_optional(pool).await,
        _ => return Ok(None),
    };
    sqlx::query_as(query).bind(assignment).fetch_optional(pool).await
}

#[derive(FromRow)]
pub struct SubmissionNode {
    pub root_account_id: i64,
    pub quiz_submission_id: Option<i64>,
    pub graded_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub anonymous_id: Option<String>,
    pub grading_period_id: Option<i64>,
    pub group_id: Option<i64>,
    pub student_entered_score: Option<f64>,
    pub redo_request: Option<bool>,
}

pub async fn submission_node(pool: &PgPool, id: i64) -> Result<SubmissionNode, sqlx::Error> {
    sqlx::query_as(
        "SELECT root_account_id, quiz_submission_id, graded_at, created_at, updated_at, anonymous_id, grading_period_id, group_id,
                student_entered_score::float8, redo_request
         FROM submissions WHERE id = $1",
    )
    .bind(id)
    .fetch_one(pool)
    .await
}

pub async fn policy_context(pool: &PgPool, id: i64) -> Result<(i64, Option<i64>), sqlx::Error> {
    sqlx::query_as("SELECT course_id, assignment_id FROM post_policies WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
}

pub async fn quiz_node(
    pool: &PgPool,
    id: i64,
) -> Result<(NaiveDateTime, NaiveDateTime, bool, bool, Option<i64>), sqlx::Error> {
    sqlx::query_as(
        "SELECT created_at, updated_at, COALESCE(anonymous_submissions, false),
                COALESCE(quiz_type IN ('assignment', 'graded_survey'), false), assignment_id
         FROM quizzes WHERE id = $1",
    )
    .bind(id)
    .fetch_one(pool)
    .await
}

pub async fn assessment_updated_at(pool: &PgPool, id: i64) -> Result<NaiveDateTime, sqlx::Error> {
    sqlx::query_scalar("SELECT updated_at FROM rubric_assessments WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
}

#[derive(FromRow)]
pub struct ProvisionalNode {
    pub id: i64,
    pub grade: Option<String>,
    pub score: Option<f64>,
    pub is_final: bool,
    pub selected: bool,
    pub anonymous_id: Option<String>,
}

/// A non-moderator sees only their own grades and only while a grader.
pub async fn provisional_nodes(
    pool: &PgPool,
    submission: i64,
    viewer: i64,
    moderator: bool,
) -> Result<Option<Vec<ProvisionalNode>>, sqlx::Error> {
    if !moderator && !sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM submissions s JOIN moderation_graders g
         ON g.assignment_id = s.assignment_id WHERE s.id = $1 AND g.user_id = $2)",
    ).bind(submission).bind(viewer).fetch_one(pool).await? {
        return Ok(None);
    }
    sqlx::query_as(
        "SELECT p.id, p.grade, p.score::float8, p.final AS is_final,
                sel.id IS NOT NULL AS selected, g.anonymous_id
         FROM moderated_grading_provisional_grades p
         JOIN submissions s ON s.id = p.submission_id
         LEFT JOIN moderation_graders g ON g.assignment_id = s.assignment_id AND g.user_id = p.scorer_id
         LEFT JOIN moderated_grading_selections sel ON sel.selected_provisional_grade_id = p.id
         WHERE p.submission_id = $1 AND ($2 OR p.scorer_id = $3) ORDER BY p.id",
    )
    .bind(submission)
    .bind(moderator)
    .bind(viewer)
    .fetch_all(pool)
    .await
    .map(Some)
}

pub async fn policy_manual(pool: &PgPool, id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT COALESCE(post_manually, false) FROM post_policies WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
}

pub async fn period_group(pool: &PgPool, id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT grading_period_group_id FROM grading_periods WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
}

pub async fn assignment_policy_id(pool: &PgPool, assignment: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM post_policies WHERE assignment_id = $1 LIMIT 1")
        .bind(assignment)
        .fetch_optional(pool)
        .await
}

pub async fn submission_dates_differ(pool: &PgPool, assignment: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT count(DISTINCT cached_due_date) > 1 FROM submissions WHERE assignment_id = $1")
        .bind(assignment)
        .fetch_one(pool)
        .await
}

pub async fn last_comment_by(pool: &PgPool, submission: i64, user: i64) -> Result<Option<NaiveDateTime>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT max(created_at) FROM submission_comments
         WHERE submission_id = $1 AND author_id = $2 AND draft IS NOT TRUE",
    )
    .bind(submission)
    .bind(user)
    .fetch_one(pool)
    .await
}

pub async fn provisional_score_by(pool: &PgPool, submission: i64, user: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM moderated_grading_provisional_grades p
          JOIN submissions s ON s.id = p.submission_id JOIN assignments a ON a.id = s.assignment_id
          WHERE p.submission_id = $1 AND p.scorer_id = $2 AND p.score IS NOT NULL
            AND a.moderated_grading AND a.grades_published_at IS NULL)",
    )
    .bind(submission)
    .bind(user)
    .fetch_one(pool)
    .await
}

pub async fn identity_count(pool: &PgPool, assignment_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT count(DISTINCT user_id) FROM submissions WHERE assignment_id = $1 AND workflow_state <> 'deleted'")
        .bind(assignment_id)
        .fetch_one(pool)
        .await
}

#[derive(FromRow)]
pub struct AutoGradeNode {
    pub id: i64,
    pub attempt: i32,
    pub grade_data: String,
    pub error_message: Option<String>,
    pub grading_attempts: i32,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

pub async fn auto_grade_node(pool: &PgPool, id: i64, attempt: i32) -> Result<Option<AutoGradeNode>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, attempt, grade_data::text, error_message, grading_attempts, created_at, updated_at
         FROM auto_grade_results WHERE submission_id = $1 AND attempt = $2",
    )
    .bind(id)
    .bind(attempt)
    .fetch_optional(pool)
    .await
}
