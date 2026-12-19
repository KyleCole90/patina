//! Queries for `ConversationMessage`'s broadcast policy and its templates
//! (`web-core` `routes/inbox/broadcast.rs`).

use sqlx::{Error, FromRow, PgPool};

/// The message as the templates read it (`asset` and `asset.conversation`).
#[derive(FromRow)]
pub struct ConvMsg {
    pub id: i64,
    pub conversation_id: i64,
    pub author_id: Option<i64>,
    pub body: Option<String>,
    pub has_attachments: bool,
    pub has_media_objects: bool,
    pub attachment_ids: Option<String>,
    pub subject: Option<String>,
    pub context_type: Option<String>,
    pub context_id: Option<i64>,
    pub tags: Option<String>,
}

pub async fn message(pool: &PgPool, id: i64) -> Result<Option<ConvMsg>, Error> {
    sqlx::query_as(
        "SELECT cm.id, cm.conversation_id, cm.author_id, cm.body,
                COALESCE(cm.has_attachments, false) AS has_attachments,
                COALESCE(cm.has_media_objects, false) AS has_media_objects,
                cm.attachment_ids, c.subject, c.context_type, c.context_id, c.tags
           FROM conversation_messages cm
           JOIN conversations c ON c.id = cm.conversation_id
          WHERE cm.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `name`, `short_name`, `avatar_image_url` and `User#email`.
pub async fn author(
    pool: &PgPool,
    user_id: i64,
) -> Result<Option<(Option<String>, Option<String>, Option<String>, Option<String>)>, Error> {
    sqlx::query_as(
        "SELECT u.name, u.short_name, u.avatar_image_url,
                (SELECT path FROM communication_channels WHERE user_id = u.id AND path_type = 'email'
                 AND workflow_state <> 'retired' ORDER BY position, id LIMIT 1)
           FROM users u WHERE u.id = $1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn account_names(pool: &PgPool, id: i64) -> Result<Vec<(i64, String)>, Error> {
    sqlx::query_as("SELECT id, name FROM accounts WHERE id = $1").bind(id).fetch_all(pool).await
}

/// `asset.attachments`: id, display name, size, uuid.
pub async fn attachments(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, String, Option<i64>, Option<String>)>, Error> {
    sqlx::query_as("SELECT id, COALESCE(display_name, ''), size, uuid FROM attachments WHERE id = ANY($1) ORDER BY id")
        .bind(ids)
        .fetch_all(pool)
        .await
}

/// `conversation.conversation_participants.select(&:subscribed?)`
pub async fn subscribed_user_ids(pool: &PgPool, conversation_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar("SELECT user_id FROM conversation_participants WHERE conversation_id = $1 AND subscribed IS TRUE")
        .bind(conversation_id)
        .fetch_all(pool)
        .await
}

pub async fn message_user_ids(pool: &PgPool, message_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar("SELECT user_id FROM conversation_message_participants WHERE conversation_message_id = $1")
        .bind(message_id)
        .fetch_all(pool)
        .await
}

pub async fn conversation_tags(pool: &PgPool, conversation_id: i64) -> Result<Option<String>, Error> {
    Ok(sqlx::query_scalar::<_, Option<String>>("SELECT tags FROM conversations WHERE id = $1")
        .bind(conversation_id)
        .fetch_optional(pool)
        .await?
        .flatten())
}

/// `exclude_pending_temporary_enrollment_recipients`' `exclude_ids`.
pub async fn pending_temporary_only(pool: &PgPool, courses: &[i64], users: &[i64]) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM enrollments
          WHERE course_id = ANY($1) AND user_id = ANY($2) AND temporary_enrollment_source_user_id IS NOT NULL
            AND user_id NOT IN (SELECT e.user_id FROM enrollments e WHERE e.course_id = ANY($1) AND e.user_id = ANY($2)
              AND (e.temporary_enrollment_source_user_id IS NULL OR EXISTS (SELECT 1 FROM enrollment_states s
                   WHERE s.enrollment_id = e.id AND s.state = 'active')))",
    )
    .bind(courses)
    .bind(users)
    .fetch_all(pool)
    .await
}

/// The root account's `settings` and `allowed_services`.
pub async fn account_settings_and_services(
    pool: &PgPool,
    id: i64,
) -> Result<(Option<String>, Option<String>), Error> {
    Ok(sqlx::query_as("SELECT settings, allowed_services FROM accounts WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .unwrap_or_default())
}
