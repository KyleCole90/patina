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
