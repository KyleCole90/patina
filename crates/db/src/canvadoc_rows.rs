//! What `Attachment#canvadocable?` and `doc_preview_attributes` read.

use sqlx::{FromRow, PgPool};

/// The `canvadocs` plugin setting's `settings` YAML, when it is enabled
/// (`PluginSetting.settings_for_plugin(:canvadocs)`).
pub async fn canvadocs_settings(pool: &PgPool) -> Result<Option<Option<String>>, sqlx::Error> {
    sqlx::query_scalar("SELECT settings FROM public.plugin_settings WHERE name = 'canvadocs' AND disabled IS NOT TRUE LIMIT 1")
        .fetch_optional(pool)
        .await
}

#[derive(Debug, FromRow)]
pub struct CanvadocAttachment {
    pub id: i64,
    pub filename: Option<String>,
    pub content_type: Option<String>,
    pub context_type: Option<String>,
    pub context_id: Option<i64>,
    pub workflow_state: Option<String>,
    /// `folder.for_submissions? || folder.for_student_annotation_documents?`
    pub submission_folder: bool,
    /// `canvadoc` exists, and its `has_annotations` column.
    pub has_canvadoc: bool,
    pub canvadoc_annotations: bool,
}

pub async fn canvadoc_attachments(pool: &PgPool, ids: &[i64]) -> Result<Vec<CanvadocAttachment>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id, a.filename, a.content_type, a.context_type, a.context_id, a.workflow_state, \
                COALESCE(f.submission_context_code IS NOT NULL OR f.unique_type = 'student_annotation_documents', false) AS submission_folder, \
                cd.id IS NOT NULL AS has_canvadoc, COALESCE(cd.has_annotations, false) AS canvadoc_annotations \
         FROM public.attachments a \
         LEFT JOIN public.folders f ON f.id = a.folder_id \
         LEFT JOIN public.canvadocs cd ON cd.attachment_id = a.id \
         WHERE a.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `course.enrollments.find_by(user:)`'s type (no ORDER BY, as Rails).
pub async fn first_enrollment_type(pool: &PgPool, course_id: i64, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT type FROM public.enrollments WHERE course_id = $1 AND user_id = $2 LIMIT 1")
        .bind(course_id)
        .bind(user_id)
        .fetch_optional(pool)
        .await
}

/// `assignment.anonymous_instructor_annotations`.
pub async fn anonymous_instructor_annotations(pool: &PgPool, assignment_id: i64) -> Result<Option<bool>, sqlx::Error> {
    sqlx::query_scalar("SELECT anonymous_instructor_annotations FROM public.assignments WHERE id = $1")
        .bind(assignment_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}
