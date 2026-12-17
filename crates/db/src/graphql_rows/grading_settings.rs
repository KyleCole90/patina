//! Read and save the gradebook settings exposed by GraphQL.
use super::*;
use crate::graphql_grading::StandardGradeStatusRow;
use sqlx::Error;

pub async fn save_standard(
    pool: &PgPool,
    account: i64,
    id: Option<i64>,
    name: &str,
    color: &str,
    now: NaiveDateTime,
) -> Result<StandardGradeStatusRow, Error> {
    if let Some(id) = id {
        sqlx::query_as(
            "UPDATE standard_grade_statuses SET color=$3,
          updated_at=CASE WHEN color IS DISTINCT FROM $3 THEN $4 ELSE updated_at END
          WHERE id=$1 AND root_account_id=$2 RETURNING id,status_name,color",
        )
        .bind(id)
        .bind(account)
        .bind(color)
        .bind(now)
        .fetch_one(pool)
        .await
    } else {
        sqlx::query_as("INSERT INTO standard_grade_statuses(root_account_id,status_name,color,created_at,updated_at)
          VALUES ($1,$2,$3,$4,$4) RETURNING id,status_name,color")
          .bind(account).bind(name).bind(color).bind(now).fetch_one(pool).await
    }
}

pub async fn sticker_submission(
    pool: &PgPool,
    account: i64,
    assignment: i64,
    anonymous: &str,
) -> Result<Option<i64>, Error> {
    sqlx::query_scalar("SELECT id FROM submissions WHERE root_account_id=$1 AND assignment_id=$2 AND anonymous_id=$3 LIMIT 1")
    .bind(account).bind(assignment).bind(anonymous).fetch_optional(pool).await
}

pub async fn course_policy(pool: &PgPool, course: i64) -> Result<Option<(i64, bool)>, Error> {
    sqlx::query_as("SELECT id, post_manually FROM post_policies WHERE course_id=$1 AND assignment_id IS NULL ORDER BY id LIMIT 1")
    .bind(course).fetch_optional(pool).await
}

/// Course#apply_post_policy! visits only assignments that do not already
/// have the requested policy. Assignment#ensure_post_policy also visits
/// their sub-assignments.
pub async fn changed_assignments(
    pool: &PgPool,
    course: i64,
    manual: bool,
) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar("WITH eligible AS (
       SELECT a.id FROM assignments a
       WHERE a.context_type='Course' AND a.context_id=$1 AND a.type='Assignment'
         AND a.workflow_state <> 'deleted' AND a.anonymous_grading=false AND a.moderated_grading=false
         AND NOT EXISTS (SELECT 1 FROM post_policies p WHERE p.assignment_id=a.id AND p.post_manually=$2)
    )
    SELECT id FROM eligible UNION ALL
    SELECT a.id FROM assignments a JOIN eligible e ON e.id=a.parent_assignment_id
       WHERE a.type='SubAssignment' AND a.workflow_state <> 'deleted' AND ($2 OR NOT a.anonymous_grading)
         AND NOT EXISTS (SELECT 1 FROM post_policies p WHERE p.assignment_id=a.id AND p.post_manually=$2)
    ORDER BY id")
    .bind(course).bind(manual).fetch_all(pool).await
}

pub async fn set_course_policy(
    pool: &PgPool,
    course: i64,
    root: i64,
    manual: bool,
    now: NaiveDateTime,
) -> Result<i64, Error> {
    let prev = course_policy(pool, course).await?;
    if let Some((id, old)) = prev
        && old == manual
    {
        return Ok(id);
    }
    let mut tx = pool.begin().await?;
    crate::courses_rows::upsert_course_post_policy_with_root(&mut tx, course, root, manual, now)
        .await?;
    if prev.is_some() || manual {
        crate::enrollments_store::touch_course(&mut tx, course, now).await?;
    }
    tx.commit().await?;
    course_policy(pool, course)
        .await?
        .map(|(id, _)| id)
        .ok_or(Error::RowNotFound)
}
