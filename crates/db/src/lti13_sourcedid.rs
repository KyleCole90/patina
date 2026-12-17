//! Reads for `BasicLTI::Sourcedid.load!` and the assignment write
//! `lti_api#turnitin_outcomes_placement` makes.

use chrono::NaiveDateTime;
use sqlx::PgPool;

/// What `Sourcedid.load!` finds for one decoded token.
#[derive(Debug, Default)]
pub struct SourcedidRows {
    /// `Course.active.find_by(id:)`
    pub course: bool,
    /// `course.student_enrollments.active.find_by(user_id:)`
    pub student: bool,
    /// `course.assignments.active.find_by(id:)`: `turnitin_enabled`
    pub assignment_turnitin: Option<bool>,
    /// `assignment.external_tool_tag.url`
    pub tag_url: Option<Option<String>>,
}

pub async fn load(pool: &PgPool, course_id: i64, assignment_id: i64, user_id: i64) -> Result<SourcedidRows, sqlx::Error> {
    let course: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.courses WHERE id = $1 AND workflow_state <> 'deleted')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    if !course {
        return Ok(SourcedidRows::default());
    }
    let student: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.enrollments WHERE course_id = $1 AND user_id = $2
           AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment'))",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    let assignment_turnitin: Option<bool> = sqlx::query_scalar(
        "SELECT turnitin_enabled FROM public.assignments
         WHERE id = $1 AND context_type = 'Course' AND context_id = $2 AND workflow_state <> 'deleted'",
    )
    .bind(assignment_id)
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    let tag_url: Option<Option<String>> = sqlx::query_scalar(
        "SELECT url FROM public.content_tags WHERE context_type = 'Assignment' AND context_id = $1 ORDER BY id LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await?;
    Ok(SourcedidRows { course, student, assignment_turnitin, tag_url })
}

/// `assignment.update_attribute(:turnitin_enabled, false)`'s row write.
pub async fn disable_turnitin(pool: &PgPool, assignment_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    sqlx::query("UPDATE assignments SET turnitin_enabled = false, updated_at = $2 WHERE id = $1")
        .bind(scope.stored(assignment_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}
