//! Writes for small GraphQL mutations (wave 12, graphql-writes): `SetOverrideScore`.

use chrono::NaiveDateTime;
use sqlx::{Error, FromRow, PgPool};

#[derive(Clone, Debug, FromRow)]
pub struct EnrollmentBrief {
    pub id: i64,
    pub enrollment_type: String,
    pub course_id: i64,
    pub user_id: i64,
}

/// `Enrollment.active.find(id)`.
pub async fn active_enrollment(pool: &PgPool, id: i64) -> Result<Option<EnrollmentBrief>, Error> {
    sqlx::query_as(
        "SELECT id, type AS enrollment_type, course_id, user_id FROM enrollments \
         WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `StudentEnrollment.active.where(course:, user:)` ids.
pub async fn active_student_enrollment_ids(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT id FROM enrollments WHERE type = 'StudentEnrollment' \
         AND workflow_state <> 'deleted' AND course_id = $1 AND user_id = $2 ORDER BY id",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ScoreRow {
    pub id: i64,
    pub override_score: Option<f64>,
    pub custom_grade_status_id: Option<i64>,
    pub grading_period_id: Option<i64>,
    pub root_account_id: Option<i64>,
}

/// `enrollment.find_score(grading_period_id:)` or the course score.
pub async fn find_score(
    pool: &PgPool,
    enrollment_id: i64,
    grading_period_id: Option<i64>,
) -> Result<Option<ScoreRow>, Error> {
    let cols = "id, override_score::float8 AS override_score, custom_grade_status_id, \
                grading_period_id, root_account_id";
    match grading_period_id {
        Some(gp) => {
            let sql = format!(
                "SELECT {cols} FROM scores WHERE enrollment_id = $1 AND workflow_state = 'active' \
                 AND grading_period_id = $2 ORDER BY id LIMIT 1"
            );
            sqlx::query_as(&sql).bind(enrollment_id).bind(gp).fetch_optional(pool).await
        }
        None => {
            let sql = format!(
                "SELECT {cols} FROM scores WHERE enrollment_id = $1 AND workflow_state = 'active' \
                 AND course_score ORDER BY id LIMIT 1"
            );
            sqlx::query_as(&sql).bind(enrollment_id).fetch_optional(pool).await
        }
    }
}

pub async fn set_override_score(
    pool: &PgPool,
    score_id: i64,
    override_score: Option<f64>,
    now: NaiveDateTime,
) -> Result<(), Error> {
    sqlx::query("UPDATE scores SET override_score = $2, updated_at = $3 WHERE id = $1")
        .bind(score_id)
        .bind(override_score)
        .bind(now)
        .execute(pool)
        .await?;
    Ok(())
}

/// Grading-scheme facts `Course#score_to_grade` reads.
pub async fn course_grading_facts(pool: &PgPool, course_id: i64) -> Result<Option<(i64, i64, Option<i64>)>, Error> {
    sqlx::query_as("SELECT account_id, root_account_id, grading_standard_id FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
}

/// True when an account in the course account's chain has a grading standard
/// (`Account#default_grading_standard`).
pub async fn account_chain_has_grading_standard(pool: &PgPool, account_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE chain(id, parent_account_id, grading_standard_id, depth) AS ( \
           SELECT id, parent_account_id, grading_standard_id, 0 FROM accounts WHERE id = $1 \
           UNION ALL \
           SELECT a.id, a.parent_account_id, a.grading_standard_id, c.depth + 1 \
           FROM accounts a JOIN chain c ON a.id = c.parent_account_id WHERE c.depth < 50) \
         SELECT EXISTS(SELECT 1 FROM chain WHERE grading_standard_id IS NOT NULL)",
    )
    .bind(account_id)
    .fetch_one(pool)
    .await
}

/// `Auditors::GradeChange.record(override_grade_change:)` (ActiveRecord stream).
#[allow(clippy::too_many_arguments)]
pub async fn insert_override_grade_change(
    pool: &PgPool,
    account_id: i64,
    root_account_id: i64,
    course_id: i64,
    student_id: i64,
    grader_id: i64,
    score_before: Option<f64>,
    score_after: Option<f64>,
    grading_period_id: Option<i64>,
    created_at: NaiveDateTime,
    grade_after: Option<&str>,
    grade_before: Option<&str>,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO auditor_grade_change_records ( \
           uuid, account_id, root_account_id, assignment_id, context_id, context_type, \
           event_type, excused_after, excused_before, grade_after, grade_before, \
           graded_anonymously, grader_id, points_possible_after, points_possible_before, \
           request_id, score_after, score_before, student_id, submission_id, \
           submission_version_number, created_at, grading_period_id \
         ) VALUES (gen_random_uuid()::text, $1, $2, NULL, $3, 'Course', 'grade_change', false, false, \
           $10, $11, false, $4, NULL, NULL, 'MISSING', $5, $6, $7, NULL, 0, $8, $9)",
    )
    .bind(account_id)
    .bind(root_account_id)
    .bind(course_id)
    .bind(grader_id)
    .bind(score_after)
    .bind(score_before)
    .bind(student_id)
    .bind(created_at)
    .bind(grading_period_id)
    .bind(grade_after)
    .bind(grade_before)
    .execute(pool)
    .await?;
    Ok(())
}
