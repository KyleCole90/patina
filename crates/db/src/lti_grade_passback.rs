//! Reads for `lti_api#grade_passback` (`BasicLTI::BasicOutcomes`): the
//! sourcedid's assignment and the student's submission.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

#[derive(Clone, Debug, FromRow)]
pub struct Assignment {
    pub id: i64,
    pub grading_type: Option<String>,
    pub points_possible: Option<f64>,
    pub title: Option<String>,
    pub assignment_group_id: Option<i64>,
    /// `post_policy.post_manually`
    pub post_manually: Option<bool>,
}

/// `course.assignments.active.find_by(id:)`
pub async fn active_assignment(pool: &PgPool, course_id: i64, id: i64) -> Result<Option<Assignment>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id, a.grading_type, a.points_possible, a.title, a.assignment_group_id,
           (SELECT pp.post_manually FROM public.post_policies pp WHERE pp.assignment_id = a.id LIMIT 1) AS post_manually
         FROM public.assignments a
         WHERE a.id = $1 AND a.context_type = 'Course' AND a.context_id = $2
           AND a.type = 'Assignment' AND a.workflow_state <> 'deleted'",
    )
    .bind(id)
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct Submission {
    pub id: i64,
    pub score: Option<f64>,
    pub workflow_state: String,
    pub excused: Option<bool>,
    pub submission_type: Option<String>,
    pub grader_id: Option<i64>,
    pub cached_due_date: Option<NaiveDateTime>,
}

/// `assignment.submissions.where(user_id:).first` (`active`), or with
/// `all`, `all_submissions` (`submission_for_student`).
pub async fn submission(pool: &PgPool, assignment_id: i64, user_id: i64, all: bool) -> Result<Option<Submission>, sqlx::Error> {
    let active = if all { "" } else { "AND workflow_state <> 'deleted'" };
    sqlx::query_as(&format!(
        "SELECT id, score, workflow_state, excused, submission_type, grader_id, cached_due_date
         FROM public.submissions WHERE assignment_id = $1 AND user_id = $2 {active} ORDER BY id LIMIT 1"
    ))
    .bind(assignment_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// What `submission.submission_comments.create!(comment:)` reads for the
/// comment `handle_replace_result` leaves when the assignment has no points.
#[derive(Clone, Debug, FromRow)]
pub struct ToolComment {
    pub assignment_id: i64,
    pub assignment_title: String,
    pub published: bool,
    pub course_name: String,
    pub course_code: String,
    pub available: bool,
    pub student_name: String,
    pub attempt: Option<i32>,
    pub course_id: i64,
    pub root_account_id: i64,
    /// `infer_details`: `submission.assignment.anonymous_peer_reviews`
    pub anonymous: bool,
    /// `Assignment#auditable?`: the comment would write an audit event
    pub auditable: bool,
    /// `ContentParticipation.content_posted?`
    pub content_posted: bool,
    /// a `Submission Comment` notification the broadcast policy could send
    pub notifies: bool,
}

pub async fn tool_comment(pool: &PgPool, assignment_id: i64, submission_id: i64) -> Result<Option<ToolComment>, sqlx::Error> {
    sqlx::query_as(
        "SELECT c.id AS course_id, c.root_account_id, a.id AS assignment_id,
           COALESCE(a.title, '') AS assignment_title, a.workflow_state = 'published' AS published,
           COALESCE(c.name, '') AS course_name, COALESCE(c.course_code, '') AS course_code,
           c.workflow_state = 'available' AS available, COALESCE(u.short_name, u.name, '') AS student_name,
           CASE WHEN s.workflow_state <> 'unsubmitted' THEN s.attempt::int END AS attempt,
           COALESCE(a.anonymous_peer_reviews, false) AS anonymous,
           (COALESCE(a.anonymous_grading, false) OR COALESCE(a.moderated_grading, false)) AS auditable,
           (NOT COALESCE(
              (SELECT pp.post_manually FROM public.post_policies pp WHERE pp.assignment_id = a.id LIMIT 1),
              (SELECT pp.post_manually FROM public.post_policies pp
                WHERE pp.course_id = c.id AND pp.assignment_id IS NULL LIMIT 1),
              false)
            OR s.posted_at IS NOT NULL) AS content_posted,
           EXISTS(SELECT 1 FROM public.notifications WHERE name = 'Submission Comment') AS notifies
         FROM public.assignments a
         JOIN public.courses c ON c.id = a.context_id AND a.context_type = 'Course'
         JOIN public.submissions s ON s.id = $2 AND s.assignment_id = a.id
         JOIN public.users u ON u.id = s.user_id
         WHERE a.id = $1",
    )
    .bind(assignment_id)
    .bind(submission_id)
    .fetch_optional(pool)
    .await
}

/// The author-less comment: `author_name` is `t(:unknown_author, "Someone")`,
/// and `update_submission` recounts the visible comments.
pub async fn insert_tool_comment(
    pool: &PgPool,
    submission_id: i64,
    facts: &ToolComment,
    comment: &str,
    add_comment: bool,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, submission_id).await?;
    if add_comment {
        sqlx::query("UPDATE submissions SET updated_at = $2 WHERE id = $1")
            .bind(scope.stored(submission_id)?).bind(now).execute(&mut *scope.tx).await?;
    }
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO submission_comments (
           submission_id, context_id, context_type, root_account_id, author_id, author_name,
           comment, hidden, draft, created_at, updated_at, anonymous, cached_attachments, workflow_state, attempt, attachment_ids
         ) VALUES ($1, $2, 'Course', $3, NULL, 'Someone', $4, false, false, $5, $5, $6, E'--- []\\n', 'active', $7, $8)
         RETURNING id",
    )
    .bind(scope.stored(submission_id)?)
    .bind(scope.stored(facts.course_id)?)
    .bind(scope.stored(facts.root_account_id)?)
    .bind(comment)
    .bind(now)
    .bind(facts.anonymous)
    .bind(if add_comment { facts.attempt } else { None })
    .bind(add_comment.then_some(""))
    .fetch_one(&mut *scope.tx)
    .await?;
    let __res = scope.returned(id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `Submission#read_state` right after a participation write: unread if any
/// of the user's items is.
pub async fn participation_unread(pool: &PgPool, submission_id: i64, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COALESCE(bool_or(workflow_state = 'unread'), false) FROM public.content_participations
         WHERE content_type = 'Submission' AND content_id = $1 AND user_id = $2",
    )
    .bind(submission_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}
