//! What `Types::CourseType` reads below a `course` root for a viewer
//! outside the course (w32 graphql-public).

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

/// The course columns its plain fields read.
#[derive(Clone, Debug, FromRow)]
pub struct CourseFields {
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub syllabus_body: Option<String>,
    pub group_weighting_scheme: Option<String>,
    pub horizon_course: Option<bool>,
    pub career_learning_library_only: Option<bool>,
    pub sis_source_id: Option<String>,
    pub grading_standard_id: Option<i64>,
    pub enrollment_term_id: Option<i64>,
}

pub async fn course_fields(pool: &PgPool, course_id: i64) -> Result<Option<CourseFields>, sqlx::Error> {
    sqlx::query_as(
        "SELECT created_at, updated_at, syllabus_body, group_weighting_scheme, horizon_course,
                career_learning_library_only, sis_source_id, grading_standard_id, enrollment_term_id
         FROM courses WHERE id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// `active_course_sections.order(best_unicode_collation_key("name"))`.
pub async fn active_sections(pool: &PgPool, course_id: i64) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT id, name FROM course_sections
           WHERE course_id = $1 AND workflow_state <> 'deleted'
           ORDER BY name COLLATE public."und-u-kn-true", id"#,
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `active_folders`: nondeleted course folders by `folders.name`.
pub async fn active_folder_ids(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM folders
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'
         ORDER BY name, id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn grading_standard_title(pool: &PgPool, id: i64) -> Result<Option<Option<String>>, sqlx::Error> {
    sqlx::query_scalar("SELECT title FROM grading_standards WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// Whether `CourseSubmissionDataLoader` or `ObservedStudentsLoader` can find
/// anything for this user in this course: a submission to a published
/// assignment, or an observer enrollment.
pub async fn viewer_has_course_work(pool: &PgPool, user_id: i64, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1 FROM submissions s JOIN assignments a ON a.id = s.assignment_id
             WHERE s.user_id = $1 AND a.context_type = 'Course' AND a.context_id = $2
               AND a.workflow_state = 'published')
         OR EXISTS (
             SELECT 1 FROM enrollments
             WHERE user_id = $1 AND course_id = $2 AND type = 'ObserverEnrollment')",
    )
    .bind(user_id)
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// `CourseModuleProgressionDataLoader`: the workflow states of the user's
/// current or evaluated progressions on the course's modules.
pub async fn module_progression_states(pool: &PgPool, user_id: i64, course_id: i64) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT p.workflow_state FROM context_module_progressions p
         JOIN context_modules m ON m.id = p.context_module_id
         WHERE p.user_id = $1 AND m.context_type = 'Course' AND m.context_id = $2
           AND (p.current = true OR p.evaluated_at IS NOT NULL)",
    )
    .bind(user_id)
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Whether the user has any stream item instance in the course, the rows
/// `ActivityStreamSummaryLoader` counts from.
pub async fn has_course_stream_items(pool: &PgPool, user_id: i64, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM stream_item_instances
                        WHERE user_id = $1 AND context_type = 'Course' AND context_id = $2)",
    )
    .bind(user_id)
    .bind(course_id)
    .fetch_one(pool)
    .await
}
