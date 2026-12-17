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

#[derive(Debug, FromRow)]
pub struct Document {
    pub id: i64,
    pub document_id: Option<String>,
    pub process_state: Option<String>,
}

pub async fn document(pool: &PgPool, attachment: i64) -> Result<Option<Document>, sqlx::Error> {
    sqlx::query_as("SELECT id, document_id, process_state FROM public.canvadocs WHERE attachment_id = $1 LIMIT 1")
        .bind(attachment).fetch_optional(pool).await
}

pub async fn create_document(pool: &PgPool, attachment: i64, now: chrono::NaiveDateTime) -> Result<Document, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, attachment).await?;
    let mut __res: Document = {
    sqlx::query_as(
        "INSERT INTO canvadocs (attachment_id, created_at, updated_at)
         VALUES ($1, $2, $2) RETURNING id, document_id, process_state",
    ).bind(scope.stored(attachment)?).bind(now).fetch_one(&mut *scope.tx).await

    }?;
    __res.id = scope.returned(__res.id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn save_document(
    pool: &PgPool, id: i64, remote: &str, status: Option<&str>, now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE canvadocs SET document_id=$2, process_state=$3, updated_at=$4 WHERE id=$1")
        .bind(scope.stored(id)?).bind(remote).bind(status).bind(now).execute(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn processing(pool: &PgPool, attachment: i64, now: chrono::NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, attachment).await?;
    sqlx::query("UPDATE attachments SET workflow_state='processing', updated_at=$2 WHERE id=$1")
        .bind(scope.stored(attachment)?).bind(now).execute(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn viewed(pool: &PgPool, attachment: i64, now: chrono::NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, attachment).await?;
    sqlx::query("UPDATE attachments SET viewed_at=$2, updated_at=$2 WHERE id=$1")
        .bind(scope.stored(attachment)?).bind(now).execute(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn link_submission(
    pool: &PgPool, doc: i64, submission: i64,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, submission).await?;
    sqlx::query(
        "INSERT INTO canvadocs_submissions (canvadoc_id, submission_id)
         SELECT $1, $2 WHERE NOT EXISTS (
             SELECT 1 FROM canvadocs_submissions WHERE canvadoc_id=$1 AND submission_id=$2
         )",
    ).bind(scope.stored(doc)?).bind(scope.stored(submission)?).execute(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn annotation_upload(
    pool: &PgPool, id: i64, remote: &str, status: Option<&str>, annotations: bool, now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE canvadocs SET document_id=$2, process_state=$3, has_annotations=$4, updated_at=$5 WHERE id=$1")
        .bind(scope.stored(id)?).bind(remote).bind(status).bind(annotations.then_some(true)).bind(now).execute(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn upload_failed(pool: &PgPool, id: i64, now: chrono::NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE attachments SET workflow_state='errored', updated_at=$2 WHERE id=$1")
        .bind(scope.stored(id)?).bind(now).execute(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    Ok(())
}
