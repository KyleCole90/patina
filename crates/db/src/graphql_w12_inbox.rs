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

/// `load_association(:conversation_participants)`, in Rails' own SQL and with
/// no ORDER BY: the order is whatever plan Postgres picks for it (heap order
/// from a seq scan, user order from the `(conversation_id, user_id)` index),
/// so the query must stay the same shape, planned for its actual value.
pub async fn conversation_participants(pool: &PgPool, conversation_id: i64) -> Result<Vec<ParticipantRow>, Error> {
    sqlx::query_as(
        "SELECT \"conversation_participants\".* FROM \"conversation_participants\" \
         WHERE \"conversation_participants\".\"conversation_id\" = $1",
    )
    .bind(conversation_id)
    .persistent(false)
    .fetch_all(pool)
    .await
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

/// The dates `ConversationsHelper#soft_concluded_course_for_user?` reads.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct CourseConclusion {
    pub workflow_state: String,
    pub conclude_at: Option<chrono::NaiveDateTime>,
    pub restrict_enrollments_to_course_dates: Option<bool>,
    pub term_end_at: Option<chrono::NaiveDateTime>,
    pub enrollment_term_id: Option<i64>,
}

pub async fn course_conclusion(pool: &PgPool, course_id: i64) -> Result<Option<CourseConclusion>, Error> {
    sqlx::query_as(
        "SELECT c.workflow_state, c.conclude_at, c.restrict_enrollments_to_course_dates, \
           t.end_at AS term_end_at, c.enrollment_term_id \
         FROM courses c LEFT JOIN enrollment_terms t ON t.id = c.enrollment_term_id WHERE c.id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// `enrollment_term.enrollment_dates_overrides.where(enrollment_type:).first`'s
/// `end_at`, `None` without an override.
pub async fn term_override_end_at(
    pool: &PgPool,
    term_id: i64,
    enrollment_type: &str,
) -> Result<Option<Option<chrono::NaiveDateTime>>, Error> {
    let row: Option<(Option<chrono::NaiveDateTime>,)> = sqlx::query_as(
        "SELECT end_at FROM enrollment_dates_overrides WHERE enrollment_term_id = $1 \
         AND enrollment_type = $2 ORDER BY id LIMIT 1",
    )
    .bind(term_id)
    .bind(enrollment_type)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(e,)| e))
}

/// `course.enrollments.active.where(user_id:).map(&:type)`.
pub async fn active_enrollment_types(pool: &PgPool, course_id: i64, user_id: i64) -> Result<Vec<String>, Error> {
    sqlx::query_scalar(
        "SELECT type FROM enrollments WHERE course_id = $1 AND user_id = $2 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Whether a section of the course has its own end date still ahead
/// (`restrict_enrollments_to_section_dates` with `end_at >= now`).
pub async fn course_has_open_dated_section(pool: &PgPool, course_id: i64, now: chrono::NaiveDateTime) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM course_sections WHERE course_id = $1 AND workflow_state <> 'deleted' \
         AND restrict_enrollments_to_section_dates AND end_at IS NOT NULL AND end_at >= $2)",
    )
    .bind(course_id)
    .bind(now)
    .fetch_one(pool)
    .await
}

/// `missing_right_to_send_any_recipient`: a recipient who is neither an
/// instructor of the course (`user_is_instructor?`) nor observed by `me`.
pub async fn recipient_missing_right(pool: &PgPool, course_id: i64, me: i64, user_ids: &[i64]) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM unnest($3::bigint[]) AS r(id) \
         WHERE NOT EXISTS(SELECT 1 FROM enrollments e JOIN enrollment_states s ON s.enrollment_id = e.id \
             WHERE e.course_id = $1 AND e.user_id = r.id AND s.state = 'active' \
             AND e.type IN ('TeacherEnrollment', 'TaEnrollment')) \
         AND NOT EXISTS(SELECT 1 FROM enrollments o WHERE o.user_id = $2 \
             AND o.type = 'ObserverEnrollment' AND o.associated_user_id = r.id))",
    )
    .bind(course_id)
    .bind(me)
    .bind(user_ids)
    .fetch_one(pool)
    .await
}

/// `course.membership_for_user(user)` exists.
pub async fn has_course_membership(pool: &PgPool, course_id: i64, user_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM enrollments WHERE course_id = $1 AND user_id = $2)")
        .bind(course_id)
        .bind(user_id)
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

/// Active sections of `course_id` with their conclusion-date fields
/// (`Course#sections_visible_to` -> `section.concluded?`).
pub async fn course_section_dates(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<(i64, Option<chrono::NaiveDateTime>, bool)>, Error> {
    sqlx::query_as(
        "SELECT id, end_at, COALESCE(restrict_enrollments_to_section_dates, false)
         FROM course_sections
         WHERE course_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// First associated root account id for `user_id` (`user.associated_root_accounts.first`).
pub async fn first_associated_root_account(pool: &PgPool, user_id: i64) -> Result<Option<i64>, Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT COALESCE(NULLIF(a.root_account_id, 0), a.id) AS rid
         FROM accounts a
         WHERE a.workflow_state <> 'deleted'
           AND (EXISTS (SELECT 1 FROM user_account_associations uaa
                         WHERE uaa.user_id = $1 AND uaa.account_id = a.id)
             OR EXISTS (SELECT 1 FROM pseudonyms p
                         WHERE p.user_id = $1 AND p.account_id = a.id AND p.workflow_state <> 'deleted'))
         ORDER BY rid ASC
         LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// User ids in `ids` whose workflow_state is in `MessageableUser::AVAILABLE_CONDITIONS`.
pub async fn available_user_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<i64>, Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar(
        "SELECT id FROM users
         WHERE id = ANY($1) AND workflow_state IN ('registered', 'pre_registered')",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// Whether `user_id` has an active membership in `group_id`.
pub async fn has_group_membership(pool: &PgPool, group_id: i64, user_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM group_memberships
         WHERE group_id = $1 AND user_id = $2 AND workflow_state = 'accepted')",
    )
    .bind(group_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Attachment fields needed for `InboxAttachment` (`Types::FileType`) on a `ConversationMessage`.
#[derive(Clone, Debug, FromRow)]
pub struct MessageAttachmentRow {
    pub id: i64,
    pub display_name: Option<String>,
    pub filename: Option<String>,
    pub content_type: Option<String>,
    pub uuid: Option<String>,
    pub file_state: Option<String>,
    pub locked: Option<bool>,
    pub unlock_at: Option<chrono::NaiveDateTime>,
    pub lock_at: Option<chrono::NaiveDateTime>,
    pub thumbnail_id: Option<i64>,
}

/// `message.attachment_associations.map(&:attachment).compact`.
pub async fn message_attachments(pool: &PgPool, message_id: i64) -> Result<Vec<MessageAttachmentRow>, Error> {
    sqlx::query_as(
        "SELECT a.id, a.display_name, a.filename, a.content_type, a.uuid, a.file_state,
                a.locked, a.unlock_at, a.lock_at,
                (SELECT t.id FROM thumbnails t
                 WHERE t.parent_id = a.id AND t.thumbnail = 'thumb'
                 ORDER BY t.id ASC LIMIT 1) AS thumbnail_id
         FROM attachment_associations aa
         JOIN attachments a ON a.id = aa.attachment_id
         WHERE aa.context_type = 'ConversationMessage' AND aa.context_id = $1
         ORDER BY aa.id ASC",
    )
    .bind(message_id)
    .fetch_all(pool)
    .await
}

/// Whether `CanvasKaltura::ClientV3.config` is non-nil (plugin_settings `kaltura` exists with partner_id & subpartner_id).
pub async fn kaltura_plugin_settings(pool: &PgPool) -> Result<Option<String>, Error> {
    sqlx::query_scalar(
        "SELECT settings FROM plugin_settings
         WHERE name = 'kaltura' AND (disabled IS NULL OR disabled = false)
         ORDER BY id ASC LIMIT 1",
    )
    .fetch_optional(pool)
    .await
    .map(|o| o.flatten())
}
