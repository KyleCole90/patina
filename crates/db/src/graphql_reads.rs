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
                ARRAY_AGG(DISTINCT s.grading_period_id),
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
) -> Result<Option<(Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as("SELECT title, data FROM public.grading_standards WHERE id = $1")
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
