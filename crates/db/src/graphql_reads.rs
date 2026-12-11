//! Postgres queries for the wave 12 GraphQL read resolvers
//! (`routes/graphql/ops_reads.rs`).

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

/// `Course#active_assignments` (type `Assignment`) joined to its assignment group,
/// ordered like `AssignmentsConnectionInterface#apply_assignment_order` for courses.
#[derive(Clone, Debug, FromRow)]
pub struct GradeSummaryAsg {
    pub id: i64,
    pub title: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub due_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub points_possible: Option<f64>,
    pub grading_type: Option<String>,
    pub submission_types: Option<String>,
    pub workflow_state: String,
    pub assignment_group_id: Option<i64>,
    pub grading_standard_id: Option<i64>,
    pub position: Option<i32>,
    pub grade_group_students_individually: Option<bool>,
    pub group_category_id: Option<i64>,
    pub omit_from_final_grade: Option<bool>,
    pub suppress_assignment: Option<bool>,
    pub allowed_attempts: Option<i32>,
    pub moderated_grading: Option<bool>,
    pub grades_published_at: Option<NaiveDateTime>,
    pub only_visible_to_overrides: Option<bool>,
    pub has_sub_assignments: Option<bool>,
    pub peer_reviews: Option<bool>,
    pub anonymous_grading: Option<bool>,
    pub anonymous_peer_reviews: Option<bool>,
    pub ag_name: Option<String>,
    pub ag_group_weight: Option<f64>,
}

/// `assignments_scope(course, gp, nil, user_id)` + `apply_assignment_order` for a
/// scoped user who sees only published assignments.
pub async fn grade_summary_assignments(
    pool: &PgPool,
    course_id: i64,
    published_only: bool,
    hide_in_gradebook_filter: bool,
    grading_period_id: Option<i64>,
) -> Result<Vec<GradeSummaryAsg>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id, a.title, a.created_at, a.updated_at, a.due_at, a.lock_at, a.unlock_at,
                a.points_possible, a.grading_type, a.submission_types, a.workflow_state,
                a.assignment_group_id, a.grading_standard_id, a.position,
                a.grade_group_students_individually, a.group_category_id,
                a.omit_from_final_grade, a.suppress_assignment, a.allowed_attempts,
                a.moderated_grading, a.grades_published_at, a.only_visible_to_overrides,
                a.has_sub_assignments, a.peer_reviews, a.anonymous_grading,
                a.anonymous_peer_reviews,
                ag.name AS ag_name, ag.group_weight AS ag_group_weight
         FROM public.assignments a
         INNER JOIN public.assignment_groups ag ON ag.id = a.assignment_group_id
         WHERE a.context_type = 'Course' AND a.context_id = $1
           AND a.type = 'Assignment'
           AND a.workflow_state <> 'deleted'
           AND (NOT $2 OR a.workflow_state = 'published')
           AND (NOT $3 OR a.hide_in_gradebook = FALSE)
           AND ($4::bigint IS NULL OR EXISTS (
                SELECT 1 FROM public.submissions s
                WHERE s.assignment_id = a.id AND s.workflow_state <> 'deleted'
                  AND s.grading_period_id = $4))
         ORDER BY ag.position, a.position, a.id",
    )
    .bind(course_id)
    .bind(published_only)
    .bind(hide_in_gradebook_filter)
    .bind(grading_period_id)
    .fetch_all(pool)
    .await
}

/// Any active override (assignment, quiz or module) in the course, or content
/// only visible to overrides: visibility and overridden dates then need
/// `AssignmentOverrideApplicator`.
pub async fn course_has_differentiation(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 WHERE EXISTS (
           SELECT 1 FROM public.assignment_overrides ao
           LEFT JOIN public.assignments a ON a.id = ao.assignment_id
           LEFT JOIN public.context_modules cm ON cm.id = ao.context_module_id
           LEFT JOIN public.quizzes q ON q.id = ao.quiz_id
           LEFT JOIN public.wiki_pages wp ON wp.id = ao.wiki_page_id
           LEFT JOIN public.discussion_topics dt ON dt.id = ao.discussion_topic_id
           WHERE ao.workflow_state = 'active'
             AND ((a.context_type = 'Course' AND a.context_id = $1)
               OR (cm.context_type = 'Course' AND cm.context_id = $1)
               OR (q.context_type = 'Course' AND q.context_id = $1)
               OR (wp.context_type = 'Course' AND wp.context_id = $1)
               OR (dt.context_type = 'Course' AND dt.context_id = $1)))
         OR EXISTS (SELECT 1 FROM public.assignments WHERE context_type = 'Course'
             AND context_id = $1 AND only_visible_to_overrides AND workflow_state <> 'deleted')
         OR EXISTS (SELECT 1 FROM public.quizzes WHERE context_type = 'Course'
             AND context_id = $1 AND only_visible_to_overrides AND workflow_state <> 'deleted')
         OR EXISTS (SELECT 1 FROM public.discussion_topics WHERE context_type = 'Course'
             AND context_id = $1 AND only_visible_to_overrides AND workflow_state <> 'deleted')
         OR EXISTS (SELECT 1 FROM public.wiki_pages WHERE context_type = 'Course'
             AND context_id = $1 AND only_visible_to_overrides AND workflow_state <> 'deleted')",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

#[derive(Clone, Debug, FromRow)]
pub struct GradeSummarySub {
    pub id: i64,
    pub assignment_id: i64,
    pub workflow_state: String,
    pub submission_type: Option<String>,
    pub score: Option<f64>,
    pub grade: Option<String>,
    pub excused: Option<bool>,
    pub custom_grade_status_id: Option<i64>,
    pub custom_status_name: Option<String>,
    pub grading_period_id: Option<i64>,
    pub posted_at: Option<NaiveDateTime>,
    pub posted_comments_at: Option<NaiveDateTime>,
    pub graded_at: Option<NaiveDateTime>,
    pub submitted_at: Option<NaiveDateTime>,
    pub updated_at: NaiveDateTime,
    pub student_entered_score: Option<f64>,
    pub late_policy_status: Option<String>,
    pub seconds_late_override: Option<i64>,
    pub cached_due_date: Option<NaiveDateTime>,
    pub cached_quiz_lti: Option<bool>,
    pub grade_matches_current_submission: Option<bool>,
    pub attempt: Option<i32>,
    pub auto_grade_result_present: bool,
}

/// `SubmissionSearch` for one user with `includeUnsubmitted: true`.
pub async fn user_submissions(
    pool: &PgPool,
    assignment_ids: &[i64],
    user_id: i64,
) -> Result<Vec<GradeSummarySub>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.id, s.assignment_id, s.workflow_state, s.submission_type, s.score, s.grade,
                s.excused, s.custom_grade_status_id, cgs.name AS custom_status_name,
                s.grading_period_id, s.posted_at, s.posted_comments_at, s.graded_at,
                s.submitted_at, s.updated_at, s.student_entered_score, s.late_policy_status,
                s.seconds_late_override, s.cached_due_date, s.cached_quiz_lti,
                s.grade_matches_current_submission, s.attempt,
                EXISTS (SELECT 1 FROM public.auto_grade_results agr
                        WHERE agr.submission_id = s.id
                          AND agr.attempt = COALESCE(s.attempt, 1)) AS auto_grade_result_present
         FROM public.submissions s
         LEFT JOIN public.custom_grade_statuses cgs ON cgs.id = s.custom_grade_status_id
         WHERE s.assignment_id = ANY($1) AND s.user_id = $2
           AND s.workflow_state IN ('submitted', 'pending_review', 'graded', 'unsubmitted')
         ORDER BY s.user_id, s.id",
    )
    .bind(assignment_ids)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Per assignment: distinct `grading_period_id`s of active submissions and whether
/// any active submission with a `submission_type` has a user
/// (`AssignmentHasSubmissionsLoader`).
pub async fn assignment_submission_meta(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<(i64, Vec<Option<i64>>, bool)>, sqlx::Error> {
    let rows: Vec<(i64, Vec<Option<i64>>, bool)> = sqlx::query_as(
        "SELECT s.assignment_id,
                ARRAY_AGG(s.grading_period_id ORDER BY s.id),
                BOOL_OR(s.submission_type IS NOT NULL AND s.user_id IS NOT NULL)
         FROM public.submissions s
         WHERE s.assignment_id = ANY($1) AND s.workflow_state <> 'deleted'
         GROUP BY s.assignment_id",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// Assignment ids with an active grading rubric association.
pub async fn active_rubric_assignment_ids(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT association_id FROM public.rubric_associations
         WHERE association_type = 'Assignment' AND association_id = ANY($1)
           AND purpose = 'grading' AND workflow_state = 'active'",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

pub async fn any_rubric_assessments(pool: &PgPool, submission_ids: &[i64]) -> Result<bool, sqlx::Error> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM public.rubric_assessments WHERE artifact_type = 'Submission'
           AND artifact_id = ANY($1) LIMIT 1",
    )
    .bind(submission_ids)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

pub async fn any_lti_asset_processors(pool: &PgPool, assignment_ids: &[i64]) -> Result<bool, sqlx::Error> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM public.lti_asset_processors WHERE assignment_id = ANY($1) LIMIT 1",
    )
    .bind(assignment_ids)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

#[derive(Clone, Debug, FromRow)]
pub struct ScoreStatisticRow {
    pub assignment_id: i64,
    pub count: i32,
    pub lower_q: Option<f64>,
    pub maximum: Option<f64>,
    pub mean: Option<f64>,
    pub median: Option<f64>,
    pub minimum: Option<f64>,
    pub upper_q: Option<f64>,
}

pub async fn score_statistics(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<ScoreStatisticRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT assignment_id, count, lower_q, maximum, mean, median, minimum, upper_q
         FROM public.score_statistics WHERE assignment_id = ANY($1)",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

/// `context_module_tags` of each assignment joined to its module.
#[derive(Clone, Debug, FromRow)]
pub struct AsgModuleRow {
    pub assignment_id: i64,
    pub module_id: i64,
    pub name: Option<String>,
    pub position: Option<i32>,
}

pub async fn assignment_modules(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<AsgModuleRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT ct.content_id AS assignment_id, cm.id AS module_id, cm.name, cm.position
         FROM public.content_tags ct
         INNER JOIN public.context_modules cm ON cm.id = ct.context_module_id
         WHERE ct.content_type = 'Assignment' AND ct.content_id = ANY($1)
           AND ct.tag_type = 'context_module' AND ct.workflow_state <> 'deleted'
         ORDER BY ct.id",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

/// A module's tags with the assignment title when the content is an assignment.
#[derive(Clone, Debug, FromRow)]
pub struct ModuleTagRow {
    pub context_module_id: i64,
    pub workflow_state: String,
    pub content_type: Option<String>,
    pub content_id: Option<i64>,
    pub content_exists: Option<bool>,
    pub assignment_title: Option<String>,
}

pub async fn module_tags(pool: &PgPool, module_ids: &[i64]) -> Result<Vec<ModuleTagRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT ct.context_module_id, ct.workflow_state, ct.content_type, ct.content_id,
                CASE
                  WHEN ct.content_id IS NULL OR ct.content_id = 0 THEN TRUE
                  WHEN ct.content_type = 'Assignment' THEN a.id IS NOT NULL
                  WHEN ct.content_type = 'WikiPage' THEN EXISTS (SELECT 1 FROM public.wiki_pages w WHERE w.id = ct.content_id)
                  WHEN ct.content_type IN ('Quizzes::Quiz', 'Quiz') THEN EXISTS (SELECT 1 FROM public.quizzes q WHERE q.id = ct.content_id)
                  WHEN ct.content_type = 'DiscussionTopic' THEN EXISTS (SELECT 1 FROM public.discussion_topics d WHERE d.id = ct.content_id)
                  WHEN ct.content_type = 'Attachment' THEN EXISTS (SELECT 1 FROM public.attachments f WHERE f.id = ct.content_id)
                  WHEN ct.content_type IN ('ExternalUrl', 'ContextModuleSubHeader') THEN TRUE
                  ELSE NULL
                END AS content_exists,
                a.title AS assignment_title
         FROM public.content_tags ct
         LEFT JOIN public.assignments a ON ct.content_type = 'Assignment' AND a.id = ct.content_id
         WHERE ct.context_module_id = ANY($1) AND ct.tag_type = 'context_module'
         ORDER BY ct.context_module_id, ct.position, ct.title, ct.id",
    )
    .bind(module_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SubCommentRow {
    pub id: i64,
    pub submission_id: i64,
    pub comment: Option<String>,
    pub created_at: NaiveDateTime,
    pub author_id: Option<i64>,
    pub draft: Option<bool>,
    pub hidden: Option<bool>,
    pub attempt: Option<i32>,
    pub assessment_request_id: Option<i64>,
    pub anonymous: Option<bool>,
    pub author_name: Option<String>,
    pub author_short_name: Option<String>,
}

/// `submission_comments` (non-provisional, `order(:created_at)`).
pub async fn submission_comments(
    pool: &PgPool,
    submission_ids: &[i64],
) -> Result<Vec<SubCommentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT sc.id, sc.submission_id, sc.comment, sc.created_at, sc.author_id, sc.draft,
                sc.hidden, sc.attempt, sc.assessment_request_id, sc.anonymous,
                u.name AS author_name, u.short_name AS author_short_name
         FROM public.submission_comments sc
         LEFT JOIN public.users u ON u.id = sc.author_id
         WHERE sc.submission_id = ANY($1) AND sc.provisional_grade_id IS NULL
         ORDER BY sc.submission_id, sc.created_at, sc.id",
    )
    .bind(submission_ids)
    .fetch_all(pool)
    .await
}

/// `content_participations` rows (submission id, content_item, workflow_state) for a user.
pub async fn submission_participations(
    pool: &PgPool,
    submission_ids: &[i64],
    user_id: i64,
) -> Result<Vec<(i64, Option<String>, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT content_id, content_item, workflow_state FROM public.content_participations
         WHERE content_type = 'Submission' AND content_id = ANY($1) AND user_id = $2",
    )
    .bind(submission_ids)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Submission ids with an unread `rubric` participation by anyone
/// (`HasUnreadRubricAssessmentLoader`).
pub async fn unread_rubric_submission_ids(
    pool: &PgPool,
    submission_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT content_id FROM public.content_participations
         WHERE content_type = 'Submission' AND content_id = ANY($1)
           AND workflow_state = 'unread' AND content_item = 'rubric'",
    )
    .bind(submission_ids)
    .fetch_all(pool)
    .await
}

/// `post_policies` rows for the course: (assignment_id, post_manually).
pub async fn post_policies(pool: &PgPool, course_id: i64) -> Result<Vec<(Option<i64>, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT assignment_id, COALESCE(post_manually, FALSE) FROM public.post_policies
         WHERE course_id = $1",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Enrollments of `user_id` in the course: (type, workflow_state, associated_user_id).
pub async fn user_enrollments(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<(String, String, Option<i64>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT type, workflow_state, associated_user_id FROM public.enrollments
         WHERE course_id = $1 AND user_id = $2",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// (title, data YAML) of a grading standard.
pub async fn grading_standard(
    pool: &PgPool,
    id: i64,
) -> Result<Option<(Option<String>, Option<String>, Option<i32>)>, sqlx::Error> {
    sqlx::query_as("SELECT title, data, version FROM public.grading_standards WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// (name, course_code) of a course.
pub async fn course_name_code(
    pool: &PgPool,
    id: i64,
) -> Result<Option<(Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as("SELECT name, course_code FROM public.courses WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// Observer enrollments of `user_id` in the course that are active or pending
/// (`course.observer_enrollments.for_user(user).active_or_pending.exists?`).
pub async fn has_active_or_pending_observer_enrollment(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM public.enrollments WHERE course_id = $1 AND user_id = $2
           AND type = 'ObserverEnrollment'
           AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

/// `users.name` (`User#short_name` is `short_name || name`).
pub async fn user_name(pool: &PgPool, id: i64) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(Option<String>,)> = sqlx::query_as("SELECT name FROM public.users WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(row.and_then(|r| r.0))
}

// ============================================================================
// GetStudentAssignment
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct StudentAsgRow {
    pub id: i64,
    pub context_id: i64,
    pub context_type: String,
    #[sqlx(rename = "type")]
    pub kind: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub due_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub points_possible: Option<f64>,
    pub grading_type: Option<String>,
    pub submission_types: Option<String>,
    pub allowed_attempts: Option<i32>,
    pub allowed_extensions: Option<String>,
    pub grade_group_students_individually: Option<bool>,
    pub group_category_id: Option<i64>,
    pub turnitin_settings: Option<String>,
    pub rubric_self_assessment_enabled: Option<bool>,
    pub workflow_state: String,
    pub could_be_locked: Option<bool>,
    pub moderated_grading: Option<bool>,
    pub anonymous_grading: Option<bool>,
    pub peer_reviews: Option<bool>,
    pub has_sub_assignments: Option<bool>,
    pub anonymous_peer_reviews: Option<bool>,
    pub grading_standard_id: Option<i64>,
    pub ag_name: Option<String>,
}

pub async fn student_assignment(pool: &PgPool, id: i64) -> Result<Option<StudentAsgRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id, a.context_id, a.context_type, a.type, a.title, a.description, a.due_at,
                a.lock_at, a.unlock_at, a.points_possible, a.grading_type, a.submission_types,
                a.allowed_attempts, a.allowed_extensions, a.grade_group_students_individually,
                a.group_category_id, a.turnitin_settings, a.rubric_self_assessment_enabled,
                a.workflow_state, a.could_be_locked, a.moderated_grading, a.anonymous_grading,
                a.peer_reviews, a.has_sub_assignments, a.anonymous_peer_reviews,
                a.grading_standard_id, ag.name AS ag_name
         FROM public.assignments a
         LEFT JOIN public.assignment_groups ag ON ag.id = a.assignment_group_id
         WHERE a.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct StudentSubRow {
    pub id: i64,
    pub assignment_id: i64,
    pub user_id: i64,
    pub attempt: Option<i32>,
    pub body: Option<String>,
    pub grade: Option<String>,
    pub score: Option<f64>,
    pub points_deducted: Option<f64>,
    pub graded_anonymously: Option<bool>,
    pub extra_attempts: Option<i32>,
    pub workflow_state: String,
    pub custom_grade_status_id: Option<i64>,
    pub custom_status_name: Option<String>,
    pub late_policy_status: Option<String>,
    pub media_comment_id: Option<String>,
    pub attachment_id: Option<i64>,
    pub attachment_ids: Option<String>,
    pub proxy_submitter_id: Option<i64>,
    pub resource_link_lookup_uuid: Option<String>,
    pub sticker: Option<String>,
    pub submission_type: Option<String>,
    pub submitted_at: Option<NaiveDateTime>,
    pub turnitin_data: Option<String>,
    pub url: Option<String>,
    pub posted_at: Option<NaiveDateTime>,
    pub posted_comments_at: Option<NaiveDateTime>,
    pub excused: Option<bool>,
    pub grade_matches_current_submission: Option<bool>,
    pub cached_due_date: Option<NaiveDateTime>,
    pub cached_quiz_lti: Option<bool>,
    pub seconds_late_override: Option<i64>,
    pub grader_id: Option<i64>,
    pub auto_grade_result_present: bool,
    pub has_drafts: bool,
    pub has_assigned_assessments: bool,
    pub has_originality_reports: bool,
}

pub async fn student_submission(pool: &PgPool, id: i64) -> Result<Option<StudentSubRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.id, s.assignment_id, s.user_id, s.attempt, s.body, s.grade, s.score,
                s.points_deducted::float8 AS points_deducted, s.graded_anonymously, s.extra_attempts, s.workflow_state,
                s.custom_grade_status_id, cgs.name AS custom_status_name, s.late_policy_status,
                s.media_comment_id, s.attachment_id, s.attachment_ids, s.proxy_submitter_id,
                s.resource_link_lookup_uuid, s.sticker, s.submission_type, s.submitted_at,
                s.turnitin_data, s.url, s.posted_at, s.posted_comments_at, s.excused,
                s.grade_matches_current_submission, s.cached_due_date, s.cached_quiz_lti,
                s.seconds_late_override, s.grader_id,
                EXISTS (SELECT 1 FROM public.auto_grade_results agr WHERE agr.submission_id = s.id
                          AND agr.attempt = COALESCE(s.attempt, 1)) AS auto_grade_result_present,
                EXISTS (SELECT 1 FROM public.submission_drafts d WHERE d.submission_id = s.id) AS has_drafts,
                EXISTS (SELECT 1 FROM public.assessment_requests ar WHERE ar.assessor_asset_id = s.id
                          AND ar.assessor_asset_type = 'Submission') AS has_assigned_assessments,
                EXISTS (SELECT 1 FROM public.originality_reports o WHERE o.submission_id = s.id) AS has_originality_reports
         FROM public.submissions s
         LEFT JOIN public.custom_grade_statuses cgs ON cgs.id = s.custom_grade_status_id
         WHERE s.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Comments not yet viewed by `user_id` (`UnreadCommentCountLoader`), by attempt.
pub async fn unviewed_comment_attempts(
    pool: &PgPool,
    submission_id: i64,
    user_id: i64,
) -> Result<Vec<Option<i32>>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT sc.attempt FROM public.submission_comments sc
         WHERE sc.submission_id = $1 AND sc.provisional_grade_id IS NULL
           AND NOT EXISTS (SELECT 1 FROM public.viewed_submission_comments v
                           WHERE v.submission_comment_id = sc.id AND v.user_id = $2)",
    )
    .bind(submission_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Modules of the assignment's non-deleted module tags: (module id, name, position).
pub async fn assignment_module_list(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Vec<(i64, Option<String>, Option<i32>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT cm.id, cm.name, cm.position FROM public.content_tags ct
         INNER JOIN public.context_modules cm ON cm.id = ct.context_module_id
         WHERE ct.content_type = 'Assignment' AND ct.content_id = $1
           AND ct.tag_type = 'context_module' AND ct.workflow_state <> 'deleted'
         ORDER BY ct.id",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await
}

/// `Account#closest_turnitin_originality` for the course's account chain.
pub async fn closest_turnitin_originality(pool: &PgPool, account_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE chain(id, parent_account_id, turnitin_originality, depth) AS (
           SELECT id, parent_account_id, turnitin_originality, 0 FROM public.accounts WHERE id = $1
           UNION ALL
           SELECT a.id, a.parent_account_id, a.turnitin_originality, c.depth + 1
           FROM public.accounts a JOIN chain c ON a.id = c.parent_account_id)
         SELECT turnitin_originality FROM chain
         WHERE turnitin_originality IS NOT NULL AND turnitin_originality <> ''
         ORDER BY depth LIMIT 1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await
}

/// `submission.assigned_assessments`: requests where this submission is the assessor's.
#[derive(Clone, Debug, FromRow)]
pub struct AssignedAssessmentRow {
    pub id: i64,
    pub user_id: i64,
    pub user_name: Option<String>,
    pub user_short_name: Option<String>,
    pub workflow_state: String,
    pub asset_id: i64,
    pub asset_type: String,
    pub asset_submission_type: Option<String>,
    pub asset_anonymous_id: Option<String>,
}

/// `submission.assigned_assessments`, in the order of the preload
/// `load_association` issues (no ORDER BY): the ids come from that same SQL,
/// with the id inlined as Rails inlines it.
pub async fn assigned_assessments(pool: &PgPool, submission_id: i64) -> Result<Vec<AssignedAssessmentRow>, sqlx::Error> {
    use sqlx::Row;
    let order: Vec<i64> = sqlx::query(&format!(
        "SELECT \"assessment_requests\".* FROM \"public\".\"assessment_requests\" \
         WHERE \"assessment_requests\".\"assessor_asset_type\" = 'Submission' \
         AND \"assessment_requests\".\"assessor_asset_id\" = {submission_id}"
    ))
    .fetch_all(pool)
    .await?
    .iter()
    .map(|r| r.try_get("id"))
    .collect::<Result<_, _>>()?;
    let mut rows = assigned_assessment_rows(pool, submission_id).await?;
    rows.sort_by_key(|r| order.iter().position(|id| *id == r.id));
    Ok(rows)
}

async fn assigned_assessment_rows(pool: &PgPool, submission_id: i64) -> Result<Vec<AssignedAssessmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT ar.id, ar.user_id, u.name AS user_name, u.short_name AS user_short_name, ar.workflow_state,
                ar.asset_id, ar.asset_type, s.submission_type AS asset_submission_type,
                s.anonymous_id AS asset_anonymous_id
         FROM public.assessment_requests ar
         LEFT JOIN public.users u ON u.id = ar.user_id
         LEFT JOIN public.submissions s ON ar.asset_type = 'Submission' AND s.id = ar.asset_id
         WHERE ar.assessor_asset_id = $1 AND ar.assessor_asset_type = 'Submission'",
    )
    .bind(submission_id)
    .fetch_all(pool)
    .await
}

/// `CourseOutcomeAlignmentStatsLoader` counts: (total_outcomes, aligned_outcomes,
/// total_alignments, total_artifacts, aligned_artifacts, artifact_alignments, bank_alignments).
pub async fn course_alignment_stats(
    pool: &PgPool,
    course_id: i64,
) -> Result<(i64, i64, i64, i64, i64, i64, i64), sqlx::Error> {
    sqlx::query_as(
        "SELECT
           (SELECT COUNT(*) FROM public.content_tags WHERE context_type = 'Course' AND context_id = $1
              AND workflow_state <> 'deleted' AND tag_type = 'learning_outcome_association'
              AND associated_asset_type = 'LearningOutcomeGroup' AND content_type = 'LearningOutcome'),
           (SELECT COUNT(DISTINCT learning_outcome_id) FROM public.content_tags WHERE context_type = 'Course'
              AND context_id = $1 AND workflow_state <> 'deleted' AND tag_type = 'learning_outcome'
              AND content_type IN ('Rubric', 'Assignment', 'AssessmentQuestionBank')),
           (SELECT COUNT(*) FROM public.content_tags WHERE context_type = 'Course' AND context_id = $1
              AND workflow_state <> 'deleted' AND tag_type = 'learning_outcome'
              AND content_type IN ('Rubric', 'Assignment', 'AssessmentQuestionBank')),
           (SELECT COUNT(*) FROM public.assignments WHERE context_type = 'Course' AND context_id = $1
              AND type = 'Assignment' AND workflow_state <> 'deleted'),
           (SELECT COUNT(DISTINCT content_id) FROM public.content_tags WHERE context_type = 'Course'
              AND context_id = $1 AND workflow_state <> 'deleted' AND tag_type = 'learning_outcome'
              AND content_type = 'Assignment'),
           (SELECT COUNT(*) FROM public.content_tags WHERE context_type = 'Course' AND context_id = $1
              AND workflow_state <> 'deleted' AND tag_type = 'learning_outcome' AND content_type = 'Assignment'),
           (SELECT COUNT(*) FROM public.content_tags WHERE context_type = 'Course' AND context_id = $1
              AND workflow_state <> 'deleted' AND tag_type = 'learning_outcome'
              AND content_type = 'AssessmentQuestionBank')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// Direct alignment rows of `OutcomeAlignmentLoader` (Rubric and Assignment tags),
/// one per module the aligned assignment, quiz or discussion sits in.
#[derive(Clone, Debug, FromRow)]
pub struct DirectAlignmentRow {
    pub id: i64,
    pub learning_outcome_id: i64,
    pub content_id: i64,
    pub content_type: String,
    pub context_id: i64,
    pub context_type: String,
    pub title: Option<String>,
    pub assignment_id: Option<i64>,
    pub assignment_submission_types: Option<String>,
    pub assignment_workflow_state: Option<String>,
    pub discussion_id: Option<i64>,
    pub quiz_id: Option<i64>,
    pub module_id: Option<i64>,
    pub module_name: Option<String>,
    pub module_workflow_state: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct OutcomeAlignmentRow {
    pub id: i64,
    pub alignment_type: String,
    pub learning_outcome_id: i64,
    pub content_id: i64,
    pub content_type: String,
    pub context_id: i64,
    pub context_type: String,
    pub title: Option<String>,
    pub assignment_id: Option<i64>,
    pub assignment_submission_types: Option<String>,
    pub assignment_workflow_state: Option<String>,
    pub discussion_id: Option<i64>,
    pub quiz_id: Option<i64>,
    pub module_id: Option<i64>,
    pub module_name: Option<String>,
    pub module_workflow_state: Option<String>,
}

/// Direct (Rubric, Assignment, AssessmentQuestionBank) + indirect (via AssessmentQuestionBank -> Quizzes)
/// alignments for `outcome_ids` in `course_id` (`Loaders::OutcomeAlignmentLoader`).
pub async fn all_outcome_alignments(
    pool: &PgPool,
    course_id: i64,
    outcome_ids: &[i64],
) -> Result<Vec<OutcomeAlignmentRow>, sqlx::Error> {
    if outcome_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "WITH asg AS (
           SELECT a.id AS assignment_id, a.submission_types AS assignment_submission_types,
                  a.workflow_state AS assignment_workflow_state, dt.id AS discussion_id, q.id AS quiz_id
           FROM public.assignments a
           LEFT JOIN public.discussion_topics dt ON dt.assignment_id = a.id AND dt.root_topic_id IS NULL
           LEFT JOIN public.quizzes q ON q.assignment_id = a.id
           WHERE a.context_type = 'Course' AND a.context_id = $1 AND a.type = 'Assignment'
             AND a.workflow_state <> 'deleted'),
         mods AS (
           SELECT cm.id AS module_id, cm.name AS module_name, cm.workflow_state AS module_workflow_state,
                  mt.content_id AS assignment_content_id, mt.content_type AS assignment_content_type
           FROM public.context_modules cm
           JOIN public.content_tags mt ON mt.context_module_id = cm.id
           WHERE cm.context_type = 'Course' AND cm.context_id = $1 AND cm.workflow_state <> 'deleted'
             AND mt.workflow_state <> 'deleted'),
         direct AS (
           SELECT ct.id, 'direct'::text AS alignment_type, ct.learning_outcome_id, ct.content_id,
                  ct.content_type, ct.context_id, ct.context_type,
                  CASE
                    WHEN ct.content_type = 'AssessmentQuestionBank' THEN qb.title
                    WHEN ct.content_type = 'Rubric' THEN r.title
                    ELSE ct.title
                  END AS title,
                  asg.assignment_id, asg.assignment_submission_types, asg.assignment_workflow_state,
                  asg.discussion_id, asg.quiz_id, mods.module_id, mods.module_name, mods.module_workflow_state
           FROM public.content_tags ct
           LEFT JOIN asg ON ct.content_type = 'Assignment' AND ct.content_id = asg.assignment_id
           LEFT JOIN public.assessment_question_banks qb ON ct.content_type = 'AssessmentQuestionBank' AND qb.id = ct.content_id
           LEFT JOIN public.rubrics r ON ct.content_type = 'Rubric' AND r.id = ct.content_id
           LEFT JOIN mods ON (asg.quiz_id = mods.assignment_content_id AND mods.assignment_content_type = 'Quizzes::Quiz')
                          OR (asg.discussion_id = mods.assignment_content_id AND mods.assignment_content_type = 'DiscussionTopic')
                          OR (asg.assignment_id = mods.assignment_content_id AND mods.assignment_content_type = 'Assignment')
           WHERE ct.tag_type = 'learning_outcome' AND ct.workflow_state <> 'deleted'
             AND ct.context_type = 'Course' AND ct.context_id = $1
             AND ct.learning_outcome_id = ANY($2)
             AND ct.content_type IN ('Rubric', 'Assignment', 'AssessmentQuestionBank')
         ),
         indirect AS (
           SELECT DISTINCT a.id, 'indirect'::text AS alignment_type, ct.learning_outcome_id, a.id AS content_id,
                  'Assignment'::text AS content_type, a.context_id, a.context_type, q.title AS title,
                  a.id AS assignment_id, a.submission_types AS assignment_submission_types,
                  a.workflow_state AS assignment_workflow_state, NULL::bigint AS discussion_id, q.id AS quiz_id,
                  mods.module_id, mods.module_name, mods.module_workflow_state
           FROM public.content_tags ct
           JOIN public.assessment_question_banks b ON b.id = ct.content_id AND b.workflow_state <> 'deleted'
             AND b.context_type = 'Course' AND b.context_id = $1
           JOIN public.assessment_questions aq ON aq.assessment_question_bank_id = b.id AND aq.workflow_state <> 'deleted'
           JOIN public.quiz_questions qq ON qq.assessment_question_id = aq.id AND qq.workflow_state <> 'deleted'
           JOIN public.quizzes q ON q.id = qq.quiz_id AND q.workflow_state <> 'deleted'
           JOIN public.assignments a ON a.id = q.assignment_id AND a.workflow_state <> 'deleted'
             AND a.context_type = 'Course' AND a.context_id = $1 AND a.type = 'Assignment'
           LEFT JOIN mods ON q.id = mods.assignment_content_id AND mods.assignment_content_type = 'Quizzes::Quiz'
           WHERE ct.tag_type = 'learning_outcome' AND ct.workflow_state <> 'deleted'
             AND ct.context_type = 'Course' AND ct.context_id = $1
             AND ct.content_type = 'AssessmentQuestionBank'
             AND ct.learning_outcome_id = ANY($2)
         )
         SELECT * FROM direct
         UNION
         SELECT * FROM indirect",
    )
    .bind(course_id)
    .bind(outcome_ids)
    .fetch_all(pool)
    .await
}

/// Indirect question-bank alignment stats for `CourseOutcomeAlignmentStatsLoader`:
/// returns `(indirect_artifact_alignments_count, total_aligned_artifacts_count)`.
pub async fn course_indirect_alignment_stats(
    pool: &PgPool,
    course_id: i64,
) -> Result<(i64, i64), sqlx::Error> {
    let direct_art_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT content_id FROM public.content_tags
         WHERE tag_type = 'learning_outcome' AND workflow_state <> 'deleted'
           AND context_type = 'Course' AND context_id = $1 AND content_type = 'Assignment'
           AND content_id IS NOT NULL",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    let bank_rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT content_id, COUNT(*)::bigint FROM public.content_tags
         WHERE tag_type = 'learning_outcome' AND workflow_state <> 'deleted'
           AND context_type = 'Course' AND context_id = $1 AND content_type = 'AssessmentQuestionBank'
           AND content_id IS NOT NULL
         GROUP BY content_id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    let mut art_set: std::collections::HashSet<Option<i64>> = direct_art_ids.into_iter().map(Some).collect();
    let mut indirect_total: i64 = 0;
    for (bank_id, outcome_count) in bank_rows {
        let quiz_rows: Vec<(i64, Option<i64>)> = sqlx::query_as(
            "SELECT DISTINCT q.id, q.assignment_id
             FROM public.assessment_questions aq
             JOIN public.quiz_questions qq ON qq.assessment_question_id = aq.id AND qq.workflow_state <> 'deleted'
             JOIN public.quizzes q ON q.id = qq.quiz_id AND q.workflow_state <> 'deleted'
               AND q.context_type = 'Course' AND q.context_id = $1
             WHERE aq.assessment_question_bank_id = $2",
        )
        .bind(course_id)
        .bind(bank_id)
        .fetch_all(pool)
        .await?;
        let distinct_quizzes = quiz_rows.len() as i64;
        for (_, aid) in quiz_rows {
            art_set.insert(aid);
        }
        indirect_total += distinct_quizzes * outcome_count;
    }
    Ok((indirect_total, art_set.len() as i64))
}

pub async fn course_name_code_settings(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<(Option<String>, Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as("SELECT name, course_code, settings FROM public.courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
}

pub async fn direct_alignments(
    pool: &PgPool,
    course_id: i64,
    outcome_ids: &[i64],
) -> Result<Vec<DirectAlignmentRow>, sqlx::Error> {
    sqlx::query_as(
        "WITH asg AS (
           SELECT a.id AS assignment_id, a.submission_types AS assignment_submission_types,
                  a.workflow_state AS assignment_workflow_state, dt.id AS discussion_id, q.id AS quiz_id
           FROM public.assignments a
           LEFT JOIN public.discussion_topics dt ON dt.assignment_id = a.id AND dt.root_topic_id IS NULL
           LEFT JOIN public.quizzes q ON q.assignment_id = a.id
           WHERE a.context_type = 'Course' AND a.context_id = $1 AND a.type = 'Assignment'
             AND a.workflow_state <> 'deleted'),
         mods AS (
           SELECT cm.id AS module_id, cm.name AS module_name, cm.workflow_state AS module_workflow_state,
                  mt.content_id AS assignment_content_id, mt.content_type AS assignment_content_type
           FROM public.context_modules cm
           JOIN public.content_tags mt ON mt.context_module_id = cm.id
           WHERE cm.context_type = 'Course' AND cm.context_id = $1 AND cm.workflow_state <> 'deleted'
             AND mt.workflow_state <> 'deleted')
         SELECT ct.id, ct.learning_outcome_id, ct.content_id, ct.content_type, ct.context_id, ct.context_type,
                CASE WHEN ct.content_type = 'Rubric' THEN r.title ELSE ct.title END AS title,
                asg.assignment_id, asg.assignment_submission_types, asg.assignment_workflow_state,
                asg.discussion_id, asg.quiz_id, mods.module_id, mods.module_name, mods.module_workflow_state
         FROM public.content_tags ct
         LEFT JOIN asg ON ct.content_type = 'Assignment' AND ct.content_id = asg.assignment_id
         LEFT JOIN public.rubrics r ON ct.content_type = 'Rubric' AND r.id = ct.content_id
         LEFT JOIN mods ON (asg.quiz_id = mods.assignment_content_id AND mods.assignment_content_type = 'Quizzes::Quiz')
                        OR (asg.discussion_id = mods.assignment_content_id AND mods.assignment_content_type = 'DiscussionTopic')
                        OR (asg.assignment_id = mods.assignment_content_id AND mods.assignment_content_type = 'Assignment')
         WHERE ct.tag_type = 'learning_outcome' AND ct.workflow_state <> 'deleted'
           AND ct.context_type = 'Course' AND ct.context_id = $1
           AND ct.learning_outcome_id = ANY($2) AND ct.content_type IN ('Rubric', 'Assignment')",
    )
    .bind(course_id)
    .bind(outcome_ids)
    .fetch_all(pool)
    .await
}

/// Outcome ids with an alignment tag of any supported type in the course, and
/// whether any of them is a question bank alignment.
pub async fn course_aligned_outcome_ids(pool: &PgPool, course_id: i64) -> Result<Vec<(i64, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT learning_outcome_id, BOOL_OR(content_type = 'AssessmentQuestionBank')
         FROM public.content_tags
         WHERE tag_type = 'learning_outcome' AND workflow_state <> 'deleted'
           AND context_type = 'Course' AND context_id = $1
           AND content_type IN ('Rubric', 'Assignment', 'AssessmentQuestionBank')
           AND learning_outcome_id IS NOT NULL
         GROUP BY learning_outcome_id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `course.enrollments.not_fake.active_by_date.of_observer_type
///   .where(associated_user_id: ids).distinct.pluck(:user_id)`
pub async fn active_observer_ids_of(pool: &PgPool, course_id: i64, student_ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.user_id FROM public.enrollments e
         JOIN public.enrollment_states es ON es.enrollment_id = e.id
         WHERE e.course_id = $1 AND e.workflow_state <> 'deleted' AND e.type = 'ObserverEnrollment'
           AND es.state = 'active' AND e.associated_user_id = ANY($2)
         ORDER BY e.user_id",
    )
    .bind(course_id)
    .bind(student_ids)
    .fetch_all(pool)
    .await
}

// ============================================================================
// ViewableSubmissionsQuery
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct ViewableSubRow {
    pub id: i64,
    pub user_id: i64,
    pub assignment_id: i64,
    pub course_id: i64,
    pub workflow_state: String,
    pub attempt: Option<i32>,
    pub posted_at: Option<NaiveDateTime>,
    pub posted_comments_at: Option<NaiveDateTime>,
    pub submitted_at: Option<NaiveDateTime>,
    pub grade: Option<String>,
    pub score: Option<f64>,
    pub last_comment_created_at: Option<NaiveDateTime>,
    pub last_comment_at: Option<NaiveDateTime>,
    pub assignment_title: Option<String>,
    pub assignment_published: bool,
    pub moderated_grading: Option<bool>,
    pub anonymous_grading: Option<bool>,
    pub anonymous_peer_reviews: Option<bool>,
}

/// `current_user.visible_stream_item_instances(only_active_courses:)` joined to
/// submissions with comments (`User#viewable_submissions_connection`).
pub async fn viewable_submissions(
    pool: &PgPool,
    user_id: i64,
    course_filter: Option<i64>,
    submission_user: Option<i64>,
) -> Result<Vec<ViewableSubRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT DISTINCT s.id, s.user_id, s.assignment_id, a.context_id AS course_id, s.workflow_state,
                s.attempt, s.posted_at, s.posted_comments_at, s.submitted_at, s.grade, s.score,
                (SELECT sc.created_at FROM public.submission_comments sc
                 WHERE sc.submission_id = s.id AND sc.provisional_grade_id IS NULL
                 ORDER BY sc.created_at DESC LIMIT 1) AS last_comment_created_at,
                s.last_comment_at, a.title AS assignment_title,
                a.workflow_state = 'published' AS assignment_published,
                a.moderated_grading, a.anonymous_grading, a.anonymous_peer_reviews
         FROM public.stream_item_instances sii
         JOIN public.stream_items si ON si.id = sii.stream_item_id
         JOIN public.submissions s ON s.id = si.asset_id
         JOIN public.assignments a ON a.id = s.assignment_id
         WHERE sii.user_id = $1 AND sii.hidden = FALSE AND si.asset_type = 'Submission'
           AND s.workflow_state <> 'deleted' AND s.submission_comments_count > 0
           AND sii.context_type = 'Course'
           AND (($2::bigint IS NOT NULL AND sii.context_id = $2)
             OR ($2::bigint IS NULL AND sii.context_id IN (
                 SELECT e.course_id FROM public.enrollments e
                 JOIN public.courses c ON c.id = e.course_id
                 JOIN public.enrollment_states es ON es.enrollment_id = e.id
                 WHERE e.user_id = $1 AND e.workflow_state = 'active'
                   AND c.workflow_state = 'available' AND es.state = 'active')))
           AND ($3::bigint IS NULL OR s.user_id = $3)",
    )
    .bind(user_id)
    .bind(course_filter)
    .bind(submission_user)
    .fetch_all(pool)
    .await
}

/// Comment ids `user_id` has viewed (`viewed_submission_comments`).
pub async fn viewed_comment_ids(pool: &PgPool, user_id: i64, comment_ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT submission_comment_id FROM public.viewed_submission_comments
         WHERE user_id = $1 AND submission_comment_id = ANY($2)",
    )
    .bind(user_id)
    .bind(comment_ids)
    .fetch_all(pool)
    .await
}

/// (name, workflow_state, conclude_at set, term end_at set) of a course.
pub async fn course_conclusion(
    pool: &PgPool,
    id: i64,
) -> Result<Option<(Option<String>, String, bool, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT c.name, c.workflow_state, c.conclude_at IS NOT NULL,
                COALESCE(t.end_at IS NOT NULL, FALSE)
         FROM public.courses c LEFT JOIN public.enrollment_terms t ON t.id = c.enrollment_term_id
         WHERE c.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// The user has `course_nicknames` preferences.
pub async fn user_has_course_nicknames(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM public.user_preference_values WHERE user_id = $1 AND key = 'course_nicknames' LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    if found.is_some() {
        return Ok(true);
    }
    let prefs: Option<Option<String>> = sqlx::query_scalar("SELECT preferences FROM public.users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await?;
    Ok(prefs.flatten().is_some_and(|p| p.contains("course_nicknames")))
}

/// Any non-deleted, enabled external tool in the course or its account chain.
pub async fn any_external_tool(pool: &PgPool, course_id: i64, account_ids: &[i64]) -> Result<bool, sqlx::Error> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM public.context_external_tools t
         WHERE t.workflow_state NOT IN ('deleted', 'disabled')
           AND ((t.context_type = 'Course' AND t.context_id = $1)
             OR (t.context_type = 'Account' AND t.context_id = ANY($2)))
         LIMIT 1",
    )
    .bind(course_id)
    .bind(account_ids)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

/// Active `scores` rows for a grading period: enrollment_id -> (unposted current, unposted final).
pub async fn grading_period_scores(
    pool: &PgPool,
    enrollment_ids: &[i64],
    grading_period_id: i64,
) -> Result<Vec<(i64, Option<f64>, Option<f64>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT enrollment_id, unposted_current_score, unposted_final_score FROM public.scores
         WHERE enrollment_id = ANY($1) AND grading_period_id = $2 AND workflow_state = 'active'",
    )
    .bind(enrollment_ids)
    .bind(grading_period_id)
    .fetch_all(pool)
    .await
}

/// The user's non-deleted enrollments in the course: (section, limit_privileges_to_course_section).
pub async fn user_section_visibilities(pool: &PgPool, course_id: i64, user_id: i64) -> Result<Vec<(i64, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT course_section_id, COALESCE(limit_privileges_to_course_section, FALSE) FROM public.enrollments
         WHERE course_id = $1 AND user_id = $2 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Users with an active student enrollment in any of the sections.
pub async fn users_in_sections(pool: &PgPool, course_id: i64, section_ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM public.enrollments
         WHERE course_id = $1 AND course_section_id = ANY($2)
           AND type = 'StudentEnrollment' AND workflow_state = 'active'",
    )
    .bind(course_id)
    .bind(section_ids)
    .fetch_all(pool)
    .await
}

/// Enrollment ids in the course whose section is one of `section_ids`.
pub async fn enrollment_ids_in_sections(pool: &PgPool, course_id: i64, section_ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM public.enrollments WHERE course_id = $1 AND course_section_id = ANY($2)")
        .bind(course_id)
        .bind(section_ids)
        .fetch_all(pool)
        .await
}

/// Moderation facts for `SubmissionComment#can_view_comment?`:
/// (grader_comments_visible_to_graders, final_grader_id, grades published, submission grader_id).
pub async fn moderation_facts(
    pool: &PgPool,
    submission_id: i64,
) -> Result<Option<(bool, Option<i64>, bool, Option<i64>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT COALESCE(a.grader_comments_visible_to_graders, FALSE), a.final_grader_id,
                a.grades_published_at IS NOT NULL, s.grader_id
         FROM public.submissions s JOIN public.assignments a ON a.id = s.assignment_id
         WHERE s.id = $1",
    )
    .bind(submission_id)
    .fetch_optional(pool)
    .await
}

/// One submission in the `ViewableSubRow` shape.
pub async fn viewable_submission_by_id(pool: &PgPool, id: i64) -> Result<Option<ViewableSubRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.id, s.user_id, s.assignment_id, a.context_id AS course_id, s.workflow_state,
                s.attempt, s.posted_at, s.posted_comments_at, s.submitted_at, s.grade, s.score,
                NULL::timestamp AS last_comment_created_at, s.last_comment_at, a.title AS assignment_title,
                a.workflow_state = 'published' AS assignment_published,
                a.moderated_grading, a.anonymous_grading, a.anonymous_peer_reviews
         FROM public.submissions s JOIN public.assignments a ON a.id = s.assignment_id
         WHERE s.id = $1 AND a.context_type = 'Course'",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Active `lti_asset_processors` of an assignment: (id, title, icon jsonb as text, tool id).
pub async fn active_asset_processors(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Vec<(i64, Option<String>, Option<String>, Option<i64>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, title, icon::text, context_external_tool_id FROM public.lti_asset_processors
         WHERE assignment_id = $1 AND workflow_state = 'active'",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await
}

/// `Lti::AssetProcessor#discussion_ap?` (the assignment takes discussion submissions).
pub async fn assignment_is_discussion(pool: &PgPool, assignment_id: i64) -> Result<bool, sqlx::Error> {
    let v: Option<Option<String>> = sqlx::query_scalar("SELECT submission_types FROM public.assignments WHERE id = $1")
        .bind(assignment_id)
        .fetch_optional(pool)
        .await?;
    Ok(v.flatten().is_some_and(|t| t.contains("discussion_topic")))
}

/// Any active LTI asset report for the submission (from an active processor),
/// or a group assignment (whose mates' reports Rails merges in).
pub async fn submission_has_asset_reports_or_group(pool: &PgPool, submission_id: i64) -> Result<bool, sqlx::Error> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 WHERE EXISTS (
           SELECT 1 FROM public.lti_asset_reports r
           JOIN public.lti_assets la ON la.id = r.lti_asset_id
           JOIN public.lti_asset_processors p ON p.id = r.lti_asset_processor_id AND p.workflow_state = 'active'
           WHERE la.submission_id = $1 AND r.workflow_state = 'active')
         OR EXISTS (SELECT 1 FROM public.submissions s JOIN public.assignments a ON a.id = s.assignment_id
                    WHERE s.id = $1 AND a.group_category_id IS NOT NULL)",
    )
    .bind(submission_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

#[derive(Clone, Debug, FromRow)]
pub struct AssetReportRow {
    pub id: i64,
    pub comment: Option<String>,
    pub error_code: Option<String>,
    pub indication_alt: Option<String>,
    pub indication_color: Option<String>,
    pub priority: i32,
    pub processing_progress: Option<String>,
    pub processor_id: i64,
    pub result: Option<String>,
    pub title: Option<String>,
    pub visible_to_owner: Option<bool>,
    pub attachment_id: Option<i64>,
    pub submission_attempt: Option<i32>,
    pub discussion_entry_version_id: Option<i64>,
    pub asset_created_at: NaiveDateTime,
}

/// `Lti::AssetReport.active.for_active_processors.for_submissions([id])`,
/// ordered by `lti_assets.created_at DESC` (ties resolved by the caller).
pub async fn submission_asset_reports(pool: &PgPool, submission_id: i64) -> Result<Vec<AssetReportRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT r.id, r.comment, r.error_code, r.indication_alt, r.indication_color, r.priority,
                r.processing_progress, r.lti_asset_processor_id AS processor_id, r.result, r.title,
                r.visible_to_owner, la.attachment_id, la.submission_attempt, la.discussion_entry_version_id,
                la.created_at AS asset_created_at
         FROM public.lti_asset_reports r
         JOIN public.lti_assets la ON la.id = r.lti_asset_id
         JOIN public.lti_asset_processors p ON p.id = r.lti_asset_processor_id AND p.workflow_state = 'active'
         WHERE la.submission_id = $1 AND r.workflow_state = 'active'
         ORDER BY la.created_at DESC",
    )
    .bind(submission_id)
    .fetch_all(pool)
    .await
}

/// The submission is on a group assignment (Rails merges group mates' reports).
pub async fn submission_in_group_assignment(pool: &PgPool, submission_id: i64) -> Result<bool, sqlx::Error> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM public.submissions s JOIN public.assignments a ON a.id = s.assignment_id
         WHERE s.id = $1 AND (a.group_category_id IS NOT NULL OR s.group_id IS NOT NULL)",
    )
    .bind(submission_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

/// Any of the courses may have an `alt_name` setting (`friendly_name`
/// for an elementary course).
pub async fn any_course_alt_name(pool: &PgPool, ids: &[i64]) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.courses WHERE id = ANY($1) AND settings LIKE '%alt_name%')")
        .bind(ids)
        .fetch_one(pool)
        .await
}

pub async fn user_preferences_raw(pool: &PgPool, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar::<_, Option<String>>("SELECT preferences FROM public.users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

/// `values` in `Canvas::ICU.collation_key` order (`und-u-kn-true`).
pub async fn icu_order(pool: &PgPool, values: &[String]) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT v FROM unnest($1::text[]) AS v ORDER BY v COLLATE public.\"und-u-kn-true\"")
        .bind(values)
        .fetch_all(pool)
        .await
}

#[derive(Clone, Debug, FromRow)]
pub struct MessageableUserBrief {
    pub id: i64,
    pub name: Option<String>,
    pub short_name: Option<String>,
}

/// `MessageableUser.where(id: ids)`'s page as Rails reads it (no ORDER BY,
/// `LIMIT 20 OFFSET <offset>`), plus total matching count for `hasNextPage`.
/// The ids are inlined as ActiveRecord inlines them.
pub async fn messageable_users_page(
    pool: &PgPool,
    ids: &[i64],
    search_parts: &[&str],
    offset: usize,
) -> Result<(Vec<MessageableUserBrief>, usize), sqlx::Error> {
    use sqlx::Row;
    if ids.is_empty() {
        return Ok((Vec::new(), 0));
    }
    let id_cond = match ids {
        [one] => format!("\"users\".\"id\" = {one}"),
        _ => format!(
            "\"users\".\"id\" IN ({})",
            ids.iter().map(i64::to_string).collect::<Vec<_>>().join(", ")
        ),
    };
    let mut where_sql = id_cond;
    let mut patterns: Vec<String> = Vec::with_capacity(search_parts.len());
    for (idx, part) in search_parts.iter().enumerate() {
        let esc = part
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        patterns.push(format!("%{esc}%"));
        let p = idx + 1;
        where_sql.push_str(&format!(
            " AND (LOWER(\"users\".\"name\") LIKE LOWER(${p}) OR LOWER(\"users\".\"short_name\") LIKE LOWER(${p}))"
        ));
    }
    let page_sql = format!(
        "SELECT \"users\".* FROM \"public\".\"users\" WHERE {where_sql} LIMIT 20 OFFSET {offset}"
    );
    let mut q = sqlx::query(&page_sql);
    for pat in &patterns {
        q = q.bind(pat);
    }
    let rows = q.fetch_all(pool).await?;
    let page: Vec<MessageableUserBrief> = rows
        .iter()
        .map(|r| {
            Ok(MessageableUserBrief {
                id: r.try_get("id")?,
                name: r.try_get("name")?,
                short_name: r.try_get("short_name")?,
            })
        })
        .collect::<Result<_, sqlx::Error>>()?;

    let count_sql = format!("SELECT COUNT(*) FROM \"public\".\"users\" WHERE {where_sql}");
    let mut cq = sqlx::query_scalar::<_, i64>(&count_sql);
    for pat in &patterns {
        cq = cq.bind(pat);
    }
    let total = cq.fetch_one(pool).await? as usize;
    Ok((page, total))
}

/// Active/invited/concluded-admin teacher/TA user IDs in `course_id`, for
/// `MessageableUser::Calculator#messageable_users_in_group_scope(..., show_teachers: true)`.
pub async fn course_teacher_ta_user_ids(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.user_id
         FROM public.enrollments e
         INNER JOIN public.users u ON u.id = e.user_id
         WHERE e.course_id = $1
           AND e.type IN ('TeacherEnrollment', 'TaEnrollment')
           AND e.workflow_state IN ('active', 'invited', 'completed')
           AND u.workflow_state NOT IN ('deleted', 'rejected')",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Active `discussion_topic_section_visibilities.course_section_id` for a topic.
pub async fn topic_section_visibility_ids(pool: &PgPool, topic_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT course_section_id FROM public.discussion_topic_section_visibilities
         WHERE discussion_topic_id = $1 AND workflow_state = 'active'",
    )
    .bind(topic_id)
    .fetch_all(pool)
    .await
}

/// Active `course_section_id`s for a list of users in a course.
pub async fn user_active_section_ids(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<Vec<(i64, i64, String, bool)>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT e.user_id, e.course_section_id, e.type,
                COALESCE(e.limit_privileges_to_course_section, false)
         FROM public.enrollments e
         LEFT JOIN public.enrollment_states es ON es.enrollment_id = e.id
         WHERE e.course_id = $1
           AND e.user_id = ANY($2)
           AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive')
           AND (e.temporary_enrollment_source_user_id IS NULL OR es.state = 'active')",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// Active group_ids for a list of users.
pub async fn user_active_group_ids(
    pool: &PgPool,
    user_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT gm.user_id, gm.group_id
         FROM public.group_memberships gm
         INNER JOIN public.groups g ON g.id = gm.group_id
         WHERE gm.user_id = ANY($1)
           AND gm.workflow_state = 'accepted'
           AND g.workflow_state <> 'deleted'",
    )
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// Rubric assessment rows for `GetAssignments` `rubricAssessmentsConnection`.
#[derive(Clone, Debug, FromRow)]
pub struct SubRubricAssessmentRow {
    pub id: i64,
    pub artifact_id: i64,
    pub artifact_attempt: Option<i32>,
    pub assessment_type: Option<String>,
    pub score: Option<f64>,
    pub data: Option<String>,
    pub rubric_id: i64,
    pub rubric_association_id: Option<i64>,
    pub ra_hide_points: Option<bool>,
    pub ra_hide_score_total: Option<bool>,
    pub ra_use_for_grading: Option<bool>,
    pub assessor_id: Option<i64>,
    pub assessor_name: Option<String>,
    pub assessor_short_name: Option<String>,
}

pub async fn rubric_assessments_for_submissions(
    pool: &PgPool,
    submission_ids: &[i64],
) -> Result<Vec<SubRubricAssessmentRow>, sqlx::Error> {
    if submission_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT ra.id, ra.artifact_id, ra.artifact_attempt, ra.assessment_type, ra.score,
                ra.data, ra.rubric_id, ra.rubric_association_id,
                ras.hide_points AS ra_hide_points,
                ras.hide_score_total AS ra_hide_score_total,
                ras.use_for_grading AS ra_use_for_grading,
                ra.assessor_id, u.name AS assessor_name, u.short_name AS assessor_short_name
         FROM public.rubric_assessments ra
         LEFT JOIN public.rubric_associations ras ON ras.id = ra.rubric_association_id
         LEFT JOIN public.users u ON u.id = ra.assessor_id
         WHERE ra.artifact_type = 'Submission'
           AND ra.artifact_id = ANY($1)
         ORDER BY ra.id",
    )
    .bind(submission_ids)
    .fetch_all(pool)
    .await
}

/// Active/invited/completed enrollment types for a list of users in a course.
pub async fn user_course_enrollment_types(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT user_id, type FROM public.enrollments
         WHERE course_id = $1 AND user_id = ANY($2)
           AND workflow_state NOT IN ('deleted', 'rejected')
         ORDER BY id",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// Active LTI asset processors for assignments (`GetAssignments`).
#[derive(Clone, Debug, FromRow)]
pub struct LtiAssetProcessorRow {
    pub id: i64,
    pub assignment_id: i64,
    pub title: Option<String>,
    pub icon_url: Option<String>,
    pub cet_id: i64,
    pub cet_name: Option<String>,
    pub cet_settings: Option<String>,
}

pub async fn lti_asset_processors_for_assignments(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<LtiAssetProcessorRow>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT lap.id, lap.assignment_id, lap.title,
                lap.icon->>'url' AS icon_url,
                cet.id AS cet_id, cet.name AS cet_name, cet.settings AS cet_settings
         FROM public.lti_asset_processors lap
         INNER JOIN public.context_external_tools cet ON cet.id = lap.context_external_tool_id
         WHERE lap.assignment_id = ANY($1)
           AND lap.workflow_state <> 'deleted'
         ORDER BY lap.id",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

/// Active LTI asset reports for submissions (`SubmissionLtiAssetReportsLoader`).
#[derive(Clone, Debug, FromRow)]
pub struct LtiAssetReportRow {
    pub id: i64,
    pub submission_id: i64,
    pub comment: Option<String>,
    pub error_code: Option<String>,
    pub indication_alt: Option<String>,
    pub indication_color: Option<String>,
    pub priority: i32,
    pub processing_progress: String,
    pub lti_asset_processor_id: i64,
    pub result: Option<String>,
    pub title: Option<String>,
    pub visible_to_owner: Option<bool>,
    pub attachment_id: Option<i64>,
    pub attachment_name: Option<String>,
    pub submission_attempt: Option<i32>,
    pub discussion_entry_version_id: Option<i64>,
    pub dev_message: Option<String>,
    pub dev_created_at: Option<NaiveDateTime>,
    pub sub_attachment_ids: Option<String>,
    pub sub_attempt: Option<i32>,
}

pub async fn lti_asset_reports_for_submissions(
    pool: &PgPool,
    submission_ids: &[i64],
    for_student: bool,
) -> Result<Vec<LtiAssetReportRow>, sqlx::Error> {
    if submission_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT r.id, la.submission_id, r.comment, r.error_code, r.indication_alt,
                r.indication_color, r.priority, r.processing_progress,
                r.lti_asset_processor_id, r.result, r.title, r.visible_to_owner,
                la.attachment_id, att.display_name AS attachment_name,
                la.submission_attempt, la.discussion_entry_version_id,
                dev.message AS dev_message, dev.created_at AS dev_created_at,
                s.attachment_ids AS sub_attachment_ids, s.attempt AS sub_attempt
         FROM public.lti_asset_reports r
         INNER JOIN public.lti_assets la ON la.id = r.lti_asset_id
         INNER JOIN public.lti_asset_processors lap ON lap.id = r.lti_asset_processor_id
         INNER JOIN public.submissions s ON s.id = la.submission_id
         LEFT JOIN public.attachments att ON att.id = la.attachment_id
         LEFT JOIN public.discussion_entry_versions dev ON dev.id = la.discussion_entry_version_id
         WHERE r.workflow_state <> 'deleted'
           AND lap.workflow_state <> 'deleted'
           AND la.submission_id = ANY($1)
           AND (NOT $2 OR r.visible_to_owner = true)
           AND (la.discussion_entry_version_id IS NULL OR NOT EXISTS (
                SELECT 1 FROM public.discussion_entry_versions dev2
                WHERE dev2.discussion_entry_id = dev.discussion_entry_id
                  AND dev2.version > dev.version))
         ORDER BY la.created_at DESC, r.id",
    )
    .bind(submission_ids)
    .bind(for_student)
    .fetch_all(pool)
    .await
}

/// Group category & current active group for `GetStudentAssignment` `groupSet`.
pub async fn group_set_for_user(
    pool: &PgPool,
    group_category_id: i64,
    user_id: i64,
) -> Result<Option<(i64, Option<String>, Option<(i64, Option<String>)>)>, sqlx::Error> {
    let cat: Option<(i64, Option<String>)> = sqlx::query_as(
        "SELECT id, name FROM public.group_categories
         WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(group_category_id)
    .fetch_optional(pool)
    .await?;
    let Some((gc_id, gc_name)) = cat else {
        return Ok(None);
    };
    let grp: Option<(i64, Option<String>)> = sqlx::query_as(
        "SELECT g.id, g.name
         FROM public.groups g
         INNER JOIN public.group_memberships gm ON gm.group_id = g.id
         WHERE g.group_category_id = $1
           AND g.workflow_state <> 'deleted'
           AND gm.user_id = $2
           AND gm.workflow_state = 'accepted'
         ORDER BY g.id LIMIT 1",
    )
    .bind(gc_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(Some((gc_id, gc_name, grp)))
}

/// Attachment metadata for `GetStudentAssignment` `SubmissionFile` / `SubmissionDraftFile`.
#[derive(Clone, Debug, FromRow)]
pub struct SubFileRow {
    pub id: i64,
    pub display_name: Option<String>,
    pub content_type: Option<String>,
    pub filename: Option<String>,
    pub size: Option<i64>,
    pub uuid: Option<String>,
    pub locked: Option<bool>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub thumbnail_uuid: Option<String>,
}

pub async fn student_submission_files(
    pool: &PgPool,
    attachment_ids: &[i64],
) -> Result<Vec<SubFileRow>, sqlx::Error> {
    if attachment_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT a.id, a.display_name, a.content_type, a.filename, a.size, a.uuid,
                a.locked, a.unlock_at, a.lock_at,
                (SELECT t.uuid FROM public.thumbnails t
                 WHERE t.parent_id = a.id ORDER BY t.id LIMIT 1) AS thumbnail_uuid
         FROM public.attachments a
         WHERE a.id = ANY($1) AND a.file_state <> 'deleted'",
    )
    .bind(attachment_ids)
    .fetch_all(pool)
    .await
}

/// `QuizSubmission#completed?` (`workflow_state IN ('complete', 'pending_review')`).
pub async fn quiz_submission_completed(
    pool: &PgPool,
    submission_id: i64,
) -> Result<bool, sqlx::Error> {
    let ws: Option<String> = sqlx::query_scalar(
        "SELECT workflow_state FROM public.quiz_submissions
         WHERE submission_id = $1 ORDER BY id DESC LIMIT 1",
    )
    .bind(submission_id)
    .fetch_optional(pool)
    .await?;
    Ok(matches!(ws.as_deref(), Some("complete" | "pending_review")))
}

/// `User#short_name` (`COALESCE(short_name, name)`) for `proxySubmitter`.
pub async fn user_short_name(pool: &PgPool, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT COALESCE(short_name, name) FROM public.users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
}

/// Active `MediaObject` and its `MediaTrack` rows by `media_id`.
#[derive(Clone, Debug, FromRow)]
pub struct MediaObjectBasicRow {
    pub id: i64,
    pub media_type: Option<String>,
    pub title: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct MediaTrackBasicRow {
    pub id: i64,
    pub locale: Option<String>,
    pub content: Option<String>,
    pub kind: Option<String>,
}

pub async fn media_object_with_tracks(
    pool: &PgPool,
    media_id: &str,
) -> Result<Option<(MediaObjectBasicRow, Vec<MediaTrackBasicRow>)>, sqlx::Error> {
    let mo: Option<MediaObjectBasicRow> = sqlx::query_as(
        "SELECT id, media_type, title FROM public.media_objects
         WHERE media_id = $1 AND workflow_state <> 'deleted'
         ORDER BY id DESC LIMIT 1",
    )
    .bind(media_id)
    .fetch_optional(pool)
    .await?;
    let Some(mo) = mo else {
        return Ok(None);
    };
    let tracks: Vec<MediaTrackBasicRow> = sqlx::query_as(
        "SELECT id, locale, content, kind FROM public.media_tracks
         WHERE media_object_id = $1 ORDER BY id",
    )
    .bind(mo.id)
    .fetch_all(pool)
    .await?;
    Ok(Some((mo, tracks)))
}

/// `SubmissionDraft` row for `(submission_id, submission_attempt)`.
#[derive(Clone, Debug, FromRow)]
pub struct SubDraftRow {
    pub id: i64,
    pub active_submission_type: Option<String>,
    pub body: Option<String>,
    pub url: Option<String>,
    pub media_object_id: Option<String>,
    pub context_external_tool_id: Option<i64>,
    pub lti_launch_url: Option<String>,
    pub resource_link_lookup_uuid: Option<String>,
}

pub async fn submission_draft_for_attempt(
    pool: &PgPool,
    submission_id: i64,
    submission_attempt: i32,
) -> Result<Option<(SubDraftRow, Vec<i64>, Option<(i64, Option<String>, Option<String>, Option<String>)>)>, sqlx::Error> {
    let draft: Option<SubDraftRow> = sqlx::query_as(
        "SELECT id, active_submission_type, body, url, media_object_id,
                context_external_tool_id, lti_launch_url,
                resource_link_lookup_uuid::text AS resource_link_lookup_uuid
         FROM public.submission_drafts
         WHERE submission_id = $1 AND submission_attempt = $2
         ORDER BY id LIMIT 1",
    )
    .bind(submission_id)
    .bind(submission_attempt)
    .fetch_optional(pool)
    .await?;
    let Some(draft) = draft else {
        return Ok(None);
    };
    let att_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT attachment_id FROM public.submission_draft_attachments
         WHERE submission_draft_id = $1 ORDER BY id",
    )
    .bind(draft.id)
    .fetch_all(pool)
    .await?;
    let cet = match draft.context_external_tool_id {
        Some(tid) => sqlx::query_as(
            "SELECT id, description, name, settings FROM public.context_external_tools
             WHERE id = $1 AND workflow_state <> 'deleted'",
        )
        .bind(tid)
        .fetch_optional(pool)
        .await?,
        None => None,
    };
    Ok(Some((draft, att_ids, cet)))
}

/// Active `OriginalityReport` rows for a submission.
#[derive(Clone, Debug, FromRow)]
pub struct OriginalityReportRow {
    pub id: i64,
    pub attachment_id: Option<i64>,
    pub originality_score: Option<f64>,
    pub originality_report_url: Option<String>,
    pub workflow_state: String,
    pub submission_time: Option<NaiveDateTime>,
}

pub async fn submission_originality_reports(
    pool: &PgPool,
    submission_id: i64,
) -> Result<Vec<OriginalityReportRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, attachment_id, originality_score, originality_report_url,
                workflow_state, submission_time
         FROM public.originality_reports
         WHERE submission_id = $1 AND workflow_state <> 'deleted'
         ORDER BY id",
    )
    .bind(submission_id)
    .fetch_all(pool)
    .await
}
