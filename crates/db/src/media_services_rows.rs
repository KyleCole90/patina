//! Rows for the media player routes (`media_objects#iframe_media_player`, `#show`).

use sqlx::PgPool;

/// `MediaObject.by_media_id(media_id).take` found a row.
pub async fn media_object_exists(pool: &PgPool, media_id: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.media_objects
                         WHERE media_id = $1 OR (old_media_id = $1 AND old_media_id IS NOT NULL))",
    )
    .bind(media_id)
    .fetch_one(pool)
    .await
}

/// A `plugin_settings` row named `name` exists (`Canvas::Plugin#settings`
/// reads it; with none, the plugin has only its default settings).
pub async fn plugin_setting_exists(pool: &PgPool, name: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.plugin_settings WHERE name = $1)")
        .bind(name)
        .fetch_one(pool)
        .await
}

/// `developer_keys.unified_tool_id` (`None` when the key is missing too).
pub async fn developer_key_unified_tool_id(pool: &PgPool, id: i64) -> Result<Option<String>, sqlx::Error> {
    let v: Option<Option<String>> = sqlx::query_scalar("SELECT unified_tool_id FROM public.developer_keys WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(v.flatten())
}

/// `@context.web_conferences.find(id)`'s `type` for a course conference.
pub async fn course_conference_type(pool: &PgPool, course_id: i64, id: i64) -> Result<Option<String>, sqlx::Error> {
    let v: Option<Option<String>> = sqlx::query_scalar(
        "SELECT type FROM public.web_conferences WHERE context_type = 'Course' AND context_id = $1 AND id = $2",
    )
    .bind(course_id)
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(v.flatten())
}

/// What `canvadoc_sessions#create` reads of a submission and its assignment.
#[derive(sqlx::FromRow)]
pub struct AnnotationSubmission {
    pub assignment_id: i64,
    pub course_id: i64,
    pub anonymous_id: Option<String>,
    pub posted_at: Option<chrono::NaiveDateTime>,
    pub group_id: Option<i64>,
    pub submission_type: Option<String>,
    pub id: i64,
    pub user_id: i64,
    pub attempt: Option<i32>,
    pub extra_attempts: Option<i32>,
    pub root_account_id: Option<i64>,
    pub assignment_workflow_state: String,
    pub annotatable_attachment_id: Option<i64>,
    pub allowed_attempts: Option<i32>,
}

/// `Submission.active.find(id)` with its assignment.
pub async fn annotation_submission(pool: &PgPool, id: i64) -> Result<Option<AnnotationSubmission>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.id, s.user_id, s.attempt, s.extra_attempts, s.root_account_id,
                s.assignment_id, a.context_id AS course_id, s.anonymous_id, s.posted_at, s.group_id, s.submission_type,
                a.workflow_state AS assignment_workflow_state, a.annotatable_attachment_id, a.allowed_attempts
           FROM public.submissions s JOIN public.assignments a ON a.id = s.assignment_id
          WHERE s.id = $1 AND s.workflow_state <> 'deleted'",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `canvadocs_annotation_contexts.find_by(...)` on the submission: the
/// draft's (`attempt` `None`, for `attachment_id`) or an attempt's (any attachment).
pub async fn annotation_context_launch_id(
    pool: &PgPool,
    submission_id: i64,
    attachment_id: Option<i64>,
    attempt: Option<i32>,
) -> Result<Option<String>, sqlx::Error> {
    match attempt {
        None => sqlx::query_scalar(
            "SELECT launch_id FROM public.canvadocs_annotation_contexts
              WHERE submission_id = $1 AND attachment_id = $2 AND submission_attempt IS NULL LIMIT 1",
        )
        .bind(submission_id)
        .bind(attachment_id)
        .fetch_optional(pool)
        .await,
        Some(n) => sqlx::query_scalar(
            "SELECT launch_id FROM public.canvadocs_annotation_contexts
              WHERE submission_id = $1 AND submission_attempt = $2 LIMIT 1",
        )
        .bind(submission_id)
        .bind(n)
        .fetch_optional(pool)
        .await,
    }
}

/// `find_or_create_by`'s create of a draft annotation context.
pub async fn insert_draft_annotation_context(
    pool: &PgPool,
    submission_id: i64,
    attachment_id: i64,
    root_account_id: i64,
    launch_id: &str,
    now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    sqlx::query(
        "INSERT INTO canvadocs_annotation_contexts
           (attachment_id, submission_id, root_account_id, launch_id, submission_attempt, created_at, updated_at)
         VALUES ($1, $2, $3, $4, NULL, $5, $5)",
    )
    .bind(scope.stored(attachment_id)?)
    .bind(scope.stored(submission_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(launch_id)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// A quiz's assignment for `QuizSubmission#update_assignment_submission`:
/// its `submission_types`, and the user's submission id when one exists.
pub async fn quiz_assignment_submission(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
) -> Result<Option<(Option<String>, Option<i64>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.submission_types, s.id FROM public.assignments a
           LEFT JOIN public.submissions s ON s.assignment_id = a.id AND s.user_id = $2
          WHERE a.id = $1 ORDER BY s.id LIMIT 1",
    )
    .bind(assignment_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// `self.submission = ...` on a quiz submission that has none yet.
pub async fn link_quiz_submission(pool: &PgPool, quiz_submission_id: i64, submission_id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, submission_id).await?;
    sqlx::query("UPDATE quiz_submissions SET submission_id = $1 WHERE id = $2 AND submission_id IS NULL")
        .bind(scope.stored(submission_id)?)
        .bind(scope.stored(quiz_submission_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// The BigBlueButton plugin rows: (name, settings YAML, disabled).
pub async fn bbb_plugin_settings(pool: &PgPool) -> Result<Vec<(String, Option<String>, Option<bool>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT name, settings, disabled FROM public.plugin_settings
          WHERE name IN ('big_blue_button', 'big_blue_button_fallback') ORDER BY id",
    )
    .fetch_all(pool)
    .await
}
