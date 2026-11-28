//! Reads for the inbox GraphQL mutations (wave 12, graphql-writes):
//! `CreateConversation` and `AddConversationMessage` payloads.

use sqlx::{Error, FromRow, PgPool};

use crate::graphql_inbox_outcomes::VisibleConversationMessageRow;

#[derive(Clone, Debug, FromRow)]
pub struct ParticipantRow {
    pub id: i64,
    pub conversation_id: i64,
    pub user_id: i64,
    pub label: Option<String>,
    pub workflow_state: String,
}

const CP_COLS: &str = "id, conversation_id, user_id, label, workflow_state";

/// `conversation.conversation_participants` (no ORDER BY in Rails; the
/// association loads through the `conversation_id` index, which is id order
/// for rows inserted together).
pub async fn conversation_participants(pool: &PgPool, conversation_id: i64) -> Result<Vec<ParticipantRow>, Error> {
    let sql = format!(
        "SELECT {CP_COLS} FROM conversation_participants WHERE conversation_id = $1 ORDER BY id"
    );
    sqlx::query_as(&sql).bind(conversation_id).fetch_all(pool).await
}

/// The current user's participants for `conversation_ids`, ordered like
/// `CreateConversation`'s batch reload.
pub async fn my_participants(pool: &PgPool, user_id: i64, conversation_ids: &[i64]) -> Result<Vec<ParticipantRow>, Error> {
    let sql = format!(
        "SELECT {CP_COLS} FROM conversation_participants WHERE user_id = $1 \
         AND conversation_id = ANY($2) \
         ORDER BY visible_last_authored_at DESC NULLS FIRST, last_message_at DESC NULLS FIRST, id DESC"
    );
    sqlx::query_as(&sql).bind(user_id).bind(conversation_ids).fetch_all(pool).await
}

/// `Conversation#context.name`.
pub async fn context_name(pool: &PgPool, context_type: &str, context_id: i64) -> Result<Option<String>, Error> {
    let sql = match context_type {
        "Course" => "SELECT name FROM courses WHERE id = $1",
        "Account" => "SELECT name FROM accounts WHERE id = $1",
        "Group" => "SELECT name FROM groups WHERE id = $1",
        _ => return Ok(None),
    };
    let row: Option<(Option<String>,)> = sqlx::query_as(sql).bind(context_id).fetch_optional(pool).await?;
    Ok(row.and_then(|(n,)| n))
}

/// An available course with no date that could soft conclude it (course,
/// term or section end dates).
pub async fn course_cannot_conclude(pool: &PgPool, course_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM courses c \
           LEFT JOIN enrollment_terms t ON t.id = c.enrollment_term_id \
         WHERE c.id = $1 AND c.workflow_state = 'available' AND c.conclude_at IS NULL \
           AND t.end_at IS NULL \
           AND NOT EXISTS(SELECT 1 FROM course_sections s WHERE s.course_id = c.id \
             AND s.workflow_state <> 'deleted' AND s.end_at IS NOT NULL))",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// `context.enrollments.active.where(user: recipients).select(:user_id).distinct.count`
pub async fn enrolled_user_count(pool: &PgPool, course_id: i64, user_ids: &[i64]) -> Result<i64, Error> {
    sqlx::query_scalar(
        "SELECT COUNT(DISTINCT user_id) FROM enrollments WHERE course_id = $1 \
         AND workflow_state <> 'deleted' AND user_id = ANY($2)",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_one(pool)
    .await
}

pub async fn message_row(pool: &PgPool, id: i64) -> Result<Option<VisibleConversationMessageRow>, Error> {
    sqlx::query_as(
        "SELECT id, conversation_id, author_id, created_at, body, media_comment_id, \
         has_attachments, has_media_objects FROM conversation_messages WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Any private conversation between the two users (`Conversation.initiate`
/// would reuse one).
pub async fn private_conversation_exists(pool: &PgPool, a: i64, b: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM conversation_participants p1 \
           JOIN conversation_participants p2 ON p2.conversation_id = p1.conversation_id \
           JOIN conversations c ON c.id = p1.conversation_id \
         WHERE p1.user_id = $1 AND p2.user_id = $2 AND c.private_hash IS NOT NULL)",
    )
    .bind(a)
    .bind(b)
    .fetch_one(pool)
    .await
}

/// Whether any account sets `feature` (a hidden flag is off without a row).
pub async fn feature_flag_row_exists(pool: &PgPool, feature: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM feature_flags WHERE feature = $1)")
        .bind(feature)
        .fetch_one(pool)
        .await
}
