//! Database queries for the `inbox` route group (`ConversationsController` and
//! `SearchController`). Reads core tables (`users`, `courses`, `enrollments`,
//! `course_sections`, `groups`, `group_memberships`, `accounts`, `folders`,
//! `enrollment_terms`, `pseudonyms`, `account_users`, `user_account_associations`)
//! and reads/writes `conversations`, `conversation_participants`,
//! `conversation_messages`, `conversation_message_participants`,
//! `conversation_batches`, and `stream_item_instances`.

use chrono::NaiveDateTime;
use sqlx::{Error, FromRow, PgConnection, PgPool};

#[derive(Clone, Debug, FromRow)]
pub struct ConversationRow {
    pub id: i64,
    pub private_hash: Option<String>,
    pub has_attachments: bool,
    pub has_media_objects: bool,
    pub tags: Option<String>,
    pub root_account_ids: Option<String>,
    pub subject: Option<String>,
    pub context_type: Option<String>,
    pub context_id: Option<i64>,
    pub updated_at: Option<NaiveDateTime>,
}

#[derive(Clone, Debug, PartialEq, FromRow)]
pub struct ConversationParticipantRow {
    pub id: i64,
    pub conversation_id: i64,
    pub user_id: i64,
    pub last_message_at: Option<NaiveDateTime>,
    pub subscribed: Option<bool>,
    pub workflow_state: String,
    pub last_authored_at: Option<NaiveDateTime>,
    pub has_attachments: bool,
    pub has_media_objects: bool,
    pub message_count: Option<i32>,
    pub label: Option<String>,
    pub tags: Option<String>,
    pub visible_last_authored_at: Option<NaiveDateTime>,
    pub root_account_ids: Option<String>,
    pub private_hash: Option<String>,
    pub updated_at: Option<NaiveDateTime>,
}

#[derive(Clone, Debug, FromRow)]
pub struct ConversationMessageRow {
    pub id: i64,
    pub conversation_id: Option<i64>,
    pub author_id: Option<i64>,
    pub created_at: Option<NaiveDateTime>,
    pub generated: Option<bool>,
    pub body: Option<String>,
    pub forwarded_message_ids: Option<String>,
    pub media_comment_id: Option<String>,
    pub media_comment_type: Option<String>,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub asset_id: Option<i64>,
    pub asset_type: Option<String>,
    pub attachment_ids: Option<String>,
    pub has_attachments: Option<bool>,
    pub has_media_objects: Option<bool>,
    pub root_account_ids: Option<String>,
    pub automated: bool,
    pub inbox_settings_ooo_hash: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct ConversationMessageWithTags {
    pub id: i64,
    pub conversation_id: Option<i64>,
    pub author_id: Option<i64>,
    pub created_at: Option<NaiveDateTime>,
    pub generated: Option<bool>,
    pub body: Option<String>,
    pub forwarded_message_ids: Option<String>,
    pub media_comment_id: Option<String>,
    pub media_comment_type: Option<String>,
    pub attachment_ids: Option<String>,
    pub has_attachments: Option<bool>,
    pub has_media_objects: Option<bool>,
    pub root_account_ids: Option<String>,
    pub cmp_tags: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct DeletedMessageRow {
    pub cmp_id: i64,
    pub user_id: Option<i64>,
    pub deleted_at: Option<NaiveDateTime>,
    pub message_id: i64,
    pub conversation_id: Option<i64>,
    pub author_id: Option<i64>,
    pub created_at: Option<NaiveDateTime>,
    pub generated: Option<bool>,
    pub body: Option<String>,
    pub forwarded_message_ids: Option<String>,
    pub media_comment_id: Option<String>,
    pub media_comment_type: Option<String>,
    pub attachment_ids: Option<String>,
    pub has_attachments: Option<bool>,
    pub has_media_objects: Option<bool>,
    pub root_account_ids: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct MediaObjectRow {
    pub id: i64,
    pub media_id: String,
    pub old_media_id: Option<String>,
    pub media_type: Option<String>,
    pub title: Option<String>,
    pub user_entered_title: Option<String>,
    pub user_id: Option<i64>,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub root_account_id: Option<i64>,
    pub attachment_id: Option<i64>,
    pub workflow_state: String,
}

#[derive(Clone, Debug, FromRow)]
pub struct ConversationBatchRow {
    pub id: i64,
    pub workflow_state: String,
    pub user_id: i64,
    pub recipient_ids: Option<String>,
    pub root_conversation_message_id: i64,
    pub conversation_message_ids: Option<String>,
    pub tags: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub context_type: Option<String>,
    pub context_id: Option<i64>,
    pub subject: Option<String>,
    pub group: Option<bool>,
}

#[derive(Clone, Debug, FromRow)]
pub struct UserBrief {
    pub id: i64,
    pub name: Option<String>,
    pub short_name: Option<String>,
    pub sortable_name: Option<String>,
    pub uuid: Option<String>,
    pub pronouns: Option<String>,
    pub avatar_image_url: Option<String>,
    pub avatar_image_source: Option<String>,
    pub avatar_state: Option<String>,
    pub workflow_state: String,
    pub updated_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct ParticipantUserRow {
    pub conversation_id: i64,
    pub id: i64,
    pub name: Option<String>,
    pub short_name: Option<String>,
    pub sortable_name: Option<String>,
    pub uuid: Option<String>,
    pub pronouns: Option<String>,
    pub avatar_image_url: Option<String>,
    pub avatar_image_source: Option<String>,
    pub avatar_state: Option<String>,
    pub workflow_state: String,
    pub updated_at: NaiveDateTime,
    pub last_authored_at: Option<NaiveDateTime>,
}

#[derive(Clone, Debug, FromRow)]
pub struct CourseBrief {
    pub id: i64,
    pub name: Option<String>,
    pub account_id: i64,
    pub root_account_id: i64,
    pub workflow_state: String,
    pub conclude_at: Option<NaiveDateTime>,
    pub restrict_enrollments_to_course_dates: Option<bool>,
    pub enrollment_term_id: i64,
}

#[derive(Clone, Debug, FromRow)]
pub struct CatalogCourseRow {
    pub id: i64,
    pub name: Option<String>,
    pub public_description: Option<String>,
    pub open_enrollment: Option<bool>,
    pub self_enrollment: Option<bool>,
    pub self_enrollment_code: Option<String>,
    pub course_code: Option<String>,
    pub account_id: i64,
    pub root_account_id: i64,
    pub enrollment_term_id: i64,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct SectionBrief {
    pub id: i64,
    pub name: String,
    pub course_id: i64,
    pub workflow_state: String,
    pub default_section: Option<bool>,
    pub start_at: Option<NaiveDateTime>,
    pub end_at: Option<NaiveDateTime>,
    pub restrict_enrollments_to_section_dates: Option<bool>,
}

#[derive(Clone, Debug, FromRow)]
pub struct GroupBrief {
    pub id: i64,
    pub name: Option<String>,
    pub context_type: String,
    pub context_id: i64,
    pub workflow_state: String,
    pub non_collaborative: bool,
    pub group_category_id: Option<i64>,
    pub category_name: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct EnrollmentTermBrief {
    pub id: i64,
    pub name: Option<String>,
    pub end_at: Option<NaiveDateTime>,
    pub sis_source_id: Option<String>,
    pub workflow_state: String,
    pub default_term: bool,
}

#[derive(Clone, Debug, FromRow)]
pub struct TermOverrideRow {
    pub enrollment_term_id: i64,
    pub enrollment_type: String,
    pub end_at: Option<NaiveDateTime>,
}

#[derive(Clone, Debug, FromRow)]
pub struct AccountBrief {
    pub id: i64,
    pub name: Option<String>,
    pub parent_account_id: Option<i64>,
    pub root_account_id: Option<i64>,
    pub workflow_state: String,
    pub settings: Option<String>,
    pub allowed_services: Option<String>,
    pub default_locale: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct UserEnrollmentContextRow {
    pub user_id: i64,
    pub course_id: i64,
    pub course_section_id: i64,
    #[sqlx(rename = "type")]
    pub kind: String,
    pub workflow_state: String,
    pub associated_user_id: Option<i64>,
    pub limit_privileges_to_course_section: bool,
    pub temporary_enrollment_source_user_id: Option<i64>,
    pub date_state: Option<String>,
    pub course_workflow_state: String,
}

const CONV_COLS: &str = "id, private_hash, has_attachments, has_media_objects, tags, \
    root_account_ids, subject, context_type, context_id, updated_at";

const CP_COLS: &str = "id, conversation_id, user_id, last_message_at, subscribed, \
    workflow_state, last_authored_at, has_attachments, has_media_objects, message_count, \
    label, tags, visible_last_authored_at, root_account_ids, private_hash, updated_at";

const MSG_COLS: &str = "id, conversation_id, author_id, created_at, generated, body, \
    forwarded_message_ids, media_comment_id, media_comment_type, context_id, context_type, \
    asset_id, asset_type, attachment_ids, has_attachments, has_media_objects, \
    root_account_ids, automated, inbox_settings_ooo_hash";

/// Count of switchman shards; >1 means a multi-shard test environment.
pub async fn shard_count(pool: &PgPool) -> Result<i64, Error> {
    sqlx::query_scalar("SELECT COUNT(*) FROM public.switchman_shards")
        .fetch_one(pool)
        .await
}

/// Reset `users.unread_conversations_count` if out of sync with visible unread CPs.
// write-safety: a recount; Rails' rerun finds the counter in sync
pub async fn reset_unread_conversations_counter(pool: &PgPool, user_id: i64) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let unread: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM conversation_participants \
         WHERE user_id = $1 AND last_message_at IS NOT NULL AND workflow_state = 'unread'",
    )
    .bind(scope.stored(user_id)?)
    .fetch_one(&mut *scope.tx)
    .await?;
    sqlx::query(
        "UPDATE users SET unread_conversations_count = $2 \
         WHERE id = $1 AND unread_conversations_count IS DISTINCT FROM $2",
    )
    .bind(scope.stored(user_id)?)
    .bind(unread as i32)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `Conversation#reset_unread_counts` for a list of users.
pub async fn reset_unread_counts_for_users(pool: &PgPool, user_ids: &[i64]) -> Result<(), Error> {
    if user_ids.is_empty() {
        return Ok(());
    }

    for (u_shard, shard_uids) in crate::shards::group_by_shard(user_ids) {
        let mut scope = crate::shards::WriteScope::for_shard(pool, u_shard).await?;
        let stored_uids = scope.stored_slice(&shard_uids)?;
        let rows: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT user_id, COUNT(*) FROM conversation_participants \
             WHERE user_id = ANY($1) AND last_message_at IS NOT NULL AND workflow_state = 'unread' \
             GROUP BY user_id",
        )
        .bind(&stored_uids)
        .fetch_all(&mut *scope.tx)
        .await?;
        let mut map = std::collections::HashMap::with_capacity(rows.len());
        for (uid, cnt) in rows {
            map.insert(uid, cnt as i32);
        }
        for &stored_uid in &stored_uids {
            let cnt = *map.get(&stored_uid).unwrap_or(&0);
            sqlx::query(
                "UPDATE users SET unread_conversations_count = $2 \
                 WHERE id = $1 AND unread_conversations_count IS DISTINCT FROM $2",
            )
            .bind(stored_uid)
            .bind(cnt)
            .execute(&mut *scope.tx)
            .await?;
        }
        scope.tx.commit().await?;
    }
    Ok(())
}

/// `ConversationParticipant#update_unread_count`.
pub async fn bump_unread_count(
    pool: &PgPool,
    user_id: i64,
    delta: i32,
    now: NaiveDateTime,
) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let stored = scope.stored(user_id)?;
    bump_unread_count_on(&mut *scope.tx, stored, delta, now).await?;
    scope.tx.commit().await?;
    Ok(())
}

pub(crate) async fn bump_unread_count_on<'a>(
    pool: impl sqlx::Executor<'a, Database = sqlx::Postgres>,
    user_id: i64,
    delta: i32,
    now: NaiveDateTime,
) -> Result<(), Error> {
    sqlx::query(
        "UPDATE users \
         SET unread_conversations_count = GREATEST(COALESCE(unread_conversations_count, 0) + $2, 0), \
             updated_at = $3 \
         WHERE id = $1",
    )
    .bind(user_id)
    .bind(delta)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

/// `User#conversation_attachments_folder`: find or create `'my files'` root folder
/// and `'conversation attachments'` subfolder for the user.
pub async fn get_or_create_conversation_attachments_folder(
    pool: &PgPool,
    user_id: i64,
    _root_account_id: i64,
    now: NaiveDateTime,
) -> Result<i64, Error> {
    crate::files_store::user_default_folder(pool, user_id, "conversation attachments", now).await
}

/// Active non-deleted course enrollment types for `inbox_settings_student?`.
pub async fn active_inbox_enrollment_types(
    pool: &PgPool,
    user_id: i64,
    root_account_id: i64,
) -> Result<Vec<String>, Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.type FROM enrollments e \
         JOIN courses c ON c.id = e.course_id \
         WHERE e.user_id = $1 AND e.root_account_id = $2 \
           AND e.workflow_state = 'active' AND c.workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .bind(root_account_id)
    .fetch_all(pool)
    .await
}

/// Sub-account ids in `root_account_id` associated with `user_id` (`valid_account_context?`).
pub async fn user_associated_sub_accounts(
    pool: &PgPool,
    user_id: i64,
    root_account_id: i64,
) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT a.id FROM accounts a \
         JOIN user_account_associations uaa ON uaa.account_id = a.id \
         WHERE uaa.user_id = $1 AND a.root_account_id = $2 AND a.workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .bind(root_account_id)
    .fetch_all(pool)
    .await
}

/// Whether the user has an active `account_users` row (`AccountUser.active.where(user_id:).exists?`).
pub async fn user_has_active_account_user(pool: &PgPool, user_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM account_users \
         WHERE user_id = $1 AND workflow_state = 'active')",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Whether user has the `"admin"` role on `site_admin` (`user.roles(Account.site_admin).include?("admin")`).
pub async fn user_is_site_admin(pool: &PgPool, user_id: i64, site_admin_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM account_users au \
           JOIN accounts a ON a.id = au.account_id \
           WHERE au.user_id = $1 AND au.workflow_state = 'active' \
             AND (au.account_id = $2 OR a.root_account_id = $2) \
         )",
    )
    .bind(user_id)
    .bind(site_admin_id)
    .fetch_one(pool)
    .await
}

/// `conversations.tags` holds asset strings (`course_1,group_2`) written
/// under the conversation's shard, so ids are relative to that shard.
fn map_tag_ids(tags: &str, mut f: impl FnMut(i64) -> Result<i64, Error>) -> Result<String, Error> {
    let mut out = Vec::new();
    for tag in tags.split(',') {
        match tag.rsplit_once('_') {
            Some((kind, id)) if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) => {
                out.push(format!("{kind}_{}", f(id.parse().map_err(|_| Error::Protocol("tag id".into()))?)?));
            }
            _ => out.push(tag.to_string()),
        }
    }
    Ok(out.join(","))
}

/// Read side of [`map_tag_ids`]: tags of conversations on another shard,
/// relative to the login shard like every other id a request sees.
async fn login_relative_tags(pool: &PgPool, rows: &mut [ConversationRow]) -> Result<(), Error> {
    if rows.iter().all(|r| canvas_core::id::GlobalId(r.id).shard() == 0) {
        return Ok(());
    }
    let login = crate::shards::default_shard_id(pool).await?;
    for row in rows {
        let shard = canvas_core::id::GlobalId(row.id).shard();
        if let (Some(tags), true) = (row.tags.as_deref(), shard != 0 && shard != login) {
            row.tags = Some(map_tag_ids(tags, |id| crate::shards::relative_to(id, shard, login))?);
        }
    }
    Ok(())
}

/// `Conversation.find_by(id:)`.
pub async fn find_conversation(pool: &PgPool, id: i64) -> Result<Option<ConversationRow>, Error> {
    let mut row: Option<ConversationRow> = sqlx::query_as(&format!("SELECT {CONV_COLS} FROM conversations WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await?;
    login_relative_tags(pool, row.as_mut_slice()).await?;
    Ok(row)
}

pub async fn find_conversations(pool: &PgPool, ids: &[i64]) -> Result<Vec<ConversationRow>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let mut rows: Vec<ConversationRow> = sqlx::query_as(&format!(
        "SELECT {CONV_COLS} FROM conversations WHERE id = ANY($1)"
    ))
    .bind(ids)
    .fetch_all(pool)
    .await?;
    login_relative_tags(pool, &mut rows).await?;
    Ok(rows)
}

/// Find a user's `ConversationParticipant` for `conversation_id`.
pub async fn find_participant(
    pool: &PgPool,
    user_id: i64,
    conversation_id: i64,
    allow_deleted: bool,
) -> Result<Option<ConversationParticipantRow>, Error> {
    let extra = if allow_deleted { "" } else { " AND message_count > 0" };
    sqlx::query_as(&format!(
        "SELECT {CP_COLS} FROM conversation_participants \
         WHERE user_id = $1 AND conversation_id = $2 \
           AND id / 10000000000000 = user_id / 10000000000000{extra} LIMIT 1"
    ))
    .bind(user_id)
    .bind(conversation_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_participants_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<ConversationParticipantRow>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(&format!(
        "SELECT {CP_COLS} FROM conversation_participants \
         WHERE id = ANY($1) \
         ORDER BY visible_last_authored_at DESC, last_message_at DESC, id DESC"
    ))
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn conversation_participant_user_ids(
    pool: &PgPool,
    conversation_id: i64,
) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT user_id FROM conversation_participants \
         WHERE conversation_id = $1 AND id / 10000000000000 = conversation_id / 10000000000000",
    )
    .bind(conversation_id)
    .fetch_all(pool)
    .await
}

pub async fn conversation_participant_count(
    pool: &PgPool,
    conversation_id: i64,
) -> Result<i64, Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM conversation_participants \
         WHERE conversation_id = $1 AND id / 10000000000000 = conversation_id / 10000000000000",
    )
    .bind(conversation_id)
    .fetch_one(pool)
    .await
}

/// Scope for `ConversationsController#infer_scope`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConversationScope {
    Inbox,
    Unread,
    Starred,
    Sent,
    Archived,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterMode {
    Or,
    And,
}

/// The other shards holding conversations `user_id` participates in: the
/// user's participant rows point at them by global id.
pub async fn conversation_shards(pool: &PgPool, user_id: i64) -> Result<Vec<i64>, Error> {
    use canvas_core::id::IDS_PER_SHARD;
    sqlx::query_scalar(
        "SELECT DISTINCT conversation_id / $2 FROM conversation_participants
          WHERE user_id = $1 AND conversation_id >= $2",
    ).bind(user_id).bind(IDS_PER_SHARD).fetch_all(pool).await
}

/// List `ConversationParticipantRow` for `user_id` under `scope`, `filters`, and `filter_mode`.
/// If `require_messages` is true, adds `message_count > 0` (as in `index`).
/// If `restrict_conversation_ids` is Some, restricts to those conversation IDs (`infer_visibility`).
pub async fn list_conversation_participants(
    pool: &PgPool,
    user_id: i64,
    scope: ConversationScope,
    filters: &[String],
    filter_mode: FilterMode,
    require_messages: bool,
    restrict_conversation_ids: Option<&[i64]>,
) -> Result<Vec<ConversationParticipantRow>, Error> {
    let mut wheres: Vec<String> = vec![
        "cp.user_id = $1".into(),
        "cp.id / 10000000000000 = cp.user_id / 10000000000000".into(),
    ];
    let order = match scope {
        ConversationScope::Inbox => {
            wheres.push("cp.last_message_at IS NOT NULL".into());
            wheres.push("cp.workflow_state IN ('read', 'unread')".into());
            "cp.last_message_at DESC, cp.conversation_id DESC"
        }
        ConversationScope::Unread => {
            wheres.push("cp.last_message_at IS NOT NULL".into());
            wheres.push("cp.workflow_state = 'unread'".into());
            "cp.last_message_at DESC, cp.conversation_id DESC"
        }
        ConversationScope::Archived => {
            wheres.push("cp.last_message_at IS NOT NULL".into());
            wheres.push("cp.workflow_state = 'archived'".into());
            "cp.last_message_at DESC, cp.conversation_id DESC"
        }
        ConversationScope::Starred => {
            wheres.push("cp.label = 'starred'".into());
            "cp.updated_at DESC, cp.conversation_id DESC"
        }
        ConversationScope::Sent => {
            wheres.push("cp.visible_last_authored_at IS NOT NULL".into());
            "cp.visible_last_authored_at DESC, cp.conversation_id DESC"
        }
    };
    if require_messages {
        wheres.push("cp.message_count > 0".into());
    }

    let mut bind_idx = 2usize;
    let mut text_binds: Vec<String> = Vec::new();
    let mut i64_array_binds: Vec<Vec<i64>> = Vec::new();
    let mut i64_binds: Vec<i64> = Vec::new();

    // Order of bind types: we'll track slots via an enum.
    enum Bind {
        Text(String),
        I64Array(Vec<i64>),
        I64(i64),
    }
    let mut binds: Vec<Bind> = Vec::new();

    if let Some(ids) = restrict_conversation_ids {
        wheres.push(format!("cp.conversation_id = ANY(${bind_idx})"));
        binds.push(Bind::I64Array(ids.to_vec()));
        bind_idx += 1;
    }

    if !filters.is_empty() {
        let mut user_filter_ids: Vec<i64> = Vec::new();
        let mut tag_conditions: Vec<String> = Vec::new();

        for f in filters {
            if let Some(rest) = f.strip_prefix("user_") {
                if let Ok(uid) = rest.parse::<i64>() {
                    user_filter_ids.push(uid);
                    continue;
                }
            }
            // course_N, group_N, section_N or raw tag: delimiter-bounded wildcard match
            let escaped = escape_like(f);
            let pat = format!("%,{escaped},%");
            tag_conditions.push(format!("(',' || COALESCE(cp.tags, '') || ',') LIKE ${bind_idx}"));
            binds.push(Bind::Text(pat));
            bind_idx += 1;
        }

        let mut all_conds: Vec<String> = Vec::new();
        if !user_filter_ids.is_empty() {
            if filter_mode == FilterMode::Or || user_filter_ids.len() == 1 {
                all_conds.push(format!(
                    "EXISTS (SELECT 1 FROM conversation_participants cp2 \
                     WHERE cp2.conversation_id = cp.conversation_id AND cp2.user_id = ANY(${bind_idx}))"
                ));
                binds.push(Bind::I64Array(user_filter_ids));
                bind_idx += 1;
            } else {
                let count = user_filter_ids.len() as i64;
                all_conds.push(format!(
                    "(SELECT COUNT(*) FROM conversation_participants cp2 \
                      WHERE cp2.conversation_id = cp.conversation_id AND cp2.user_id = ANY(${bind_idx})) = ${}",
                    bind_idx + 1
                ));
                binds.push(Bind::I64Array(user_filter_ids));
                binds.push(Bind::I64(count));
                bind_idx += 2;
            }
        }
        all_conds.extend(tag_conditions);

        let _ = (&mut text_binds, &mut i64_array_binds, &mut i64_binds, bind_idx);

        if all_conds.is_empty() {
            return Ok(vec![]);
        }
        let sep = if filter_mode == FilterMode::Or { " OR " } else { " AND " };
        wheres.push(format!("({})", all_conds.join(sep)));
    }

    let sql = format!(
        "SELECT {CP_COLS} FROM conversation_participants cp \
         WHERE {} ORDER BY {order}",
        wheres.join(" AND ")
    );
    let mut q = sqlx::query_as::<_, ConversationParticipantRow>(&sql).bind(user_id);
    for b in binds {
        q = match b {
            Bind::Text(s) => q.bind(s),
            Bind::I64Array(v) => q.bind(v),
            Bind::I64(n) => q.bind(n),
        };
    }
    q.fetch_all(pool).await
}

/// `Conversation.preload_participants`: users in each conversation ordered by
/// (on `associated_shards`, `[Shard.default]` in OSS: login-shard rows only)
/// `last_authored_at DESC NULLS LAST, COALESCE(short_name, name) COLLATE "und-u-kn-true"`.
pub async fn preload_participants(
    pool: &PgPool,
    conversation_ids: &[i64],
) -> Result<Vec<ParticipantUserRow>, Error> {
    if conversation_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT cp.conversation_id, u.id, u.name, u.short_name, u.sortable_name, u.uuid, \
                u.pronouns, u.avatar_image_url, u.avatar_image_source, u.avatar_state, \
                u.workflow_state, u.updated_at, cp.last_authored_at \
         FROM users u \
         JOIN conversation_participants cp ON cp.user_id = u.id \
         WHERE cp.conversation_id = ANY($1) \
           AND cp.id < 10000000000000 \
         ORDER BY cp.last_authored_at DESC NULLS LAST, \
                  (COALESCE(u.short_name, u.name) COLLATE public.\"und-u-kn-true\"), u.id",
    )
    .bind(conversation_ids)
    .fetch_all(pool)
    .await
}

/// Latest human non-deleted message per `(conversation_id, user_id)` (optionally filtered by `author_id`).
pub async fn preload_latest_messages(
    pool: &PgPool,
    user_id: i64,
    conversation_ids: &[i64],
    author_id: Option<i64>,
) -> Result<Vec<ConversationMessageWithTags>, Error> {
    if conversation_ids.is_empty() {
        return Ok(vec![]);
    }
    let author_clause = if author_id.is_some() {
        " AND cm.author_id = $3"
    } else {
        ""
    };
    let sql = format!(
        "SELECT DISTINCT ON (cm.conversation_id) \
                cm.id, cm.conversation_id, cm.author_id, cm.created_at, cm.generated, cm.body, \
                cm.forwarded_message_ids, cm.media_comment_id, cm.media_comment_type, \
                cm.attachment_ids, cm.has_attachments, cm.has_media_objects, \
                cm.root_account_ids, cmp.tags AS cmp_tags \
         FROM conversation_messages cm \
         JOIN conversation_message_participants cmp ON cmp.conversation_message_id = cm.id \
         WHERE cm.conversation_id = ANY($1) AND cmp.user_id = $2 \
           AND NOT COALESCE(cm.generated, false) \
           AND (cmp.workflow_state <> 'deleted' OR cmp.workflow_state IS NULL){author_clause} \
         ORDER BY cm.conversation_id DESC, cm.created_at DESC, cm.id DESC"
    );
    let mut q = sqlx::query_as::<_, ConversationMessageWithTags>(&sql)
        .bind(conversation_ids)
        .bind(user_id);
    if let Some(aid) = author_id {
        q = q.bind(aid);
    }
    q.fetch_all(pool).await
}

/// `cp.messages`: all non-deleted messages for `(conversation_id, user_id)`, newest first.
pub async fn participant_messages(
    pool: &PgPool,
    conversation_id: i64,
    user_id: i64,
) -> Result<Vec<ConversationMessageWithTags>, Error> {
    sqlx::query_as(
        "SELECT cm.id, cm.conversation_id, cm.author_id, cm.created_at, cm.generated, cm.body, \
                cm.forwarded_message_ids, cm.media_comment_id, cm.media_comment_type, \
                cm.attachment_ids, cm.has_attachments, cm.has_media_objects, \
                cm.root_account_ids, cmp.tags AS cmp_tags \
         FROM conversation_messages cm \
         JOIN conversation_message_participants cmp ON cmp.conversation_message_id = cm.id \
         WHERE cm.conversation_id = $1 AND cmp.user_id = $2 \
           AND (cmp.workflow_state <> 'deleted' OR cmp.workflow_state IS NULL) \
         ORDER BY cm.created_at DESC, cm.id DESC",
    )
    .bind(conversation_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn find_messages_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<ConversationMessageRow>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(&format!(
        "SELECT {MSG_COLS} FROM conversation_messages WHERE id = ANY($1) ORDER BY created_at DESC, id DESC"
    ))
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `message.conversation_message_participants.pluck(:user_id)` batched across
/// messages. The pluck has no order: heap order, which an update moves.
pub async fn message_participating_user_ids(
    pool: &PgPool,
    message_ids: &[i64],
) -> Result<Vec<(i64, i64)>, Error> {
    if message_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT conversation_message_id, user_id \
         FROM conversation_message_participants \
         WHERE conversation_message_id = ANY($1) AND user_id IS NOT NULL",
    )
    .bind(message_ids)
    .fetch_all(pool)
    .await
}

/// Whether any message in `message_ids` has `attachment_associations` rows.
pub async fn messages_have_attachment_associations(
    pool: &PgPool,
    message_ids: &[i64],
) -> Result<bool, Error> {
    if message_ids.is_empty() {
        return Ok(false);
    }
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM attachment_associations \
         WHERE context_type = 'ConversationMessage' AND context_id = ANY($1))",
    )
    .bind(message_ids)
    .fetch_one(pool)
    .await
}

/// Ordered `attachment_id`s associated with a `ConversationMessage`.
pub async fn attachment_ids_for_message(pool: &PgPool, message_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT attachment_id FROM attachment_associations \
         WHERE context_type = 'ConversationMessage' AND context_id = $1 \
           AND attachment_id IS NOT NULL \
         ORDER BY id",
    )
    .bind(message_id)
    .fetch_all(pool)
    .await
}

/// Filter `ids` to active attachments in `folder_id` (`User#conversation_attachments_folder`).
pub async fn filter_user_conversation_attachment_ids(
    pool: &PgPool,
    folder_id: i64,
    ids: &[i64],
) -> Result<Vec<i64>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT id FROM attachments \
         WHERE folder_id = $1 AND id = ANY($2) AND file_state <> 'deleted' \
         ORDER BY id",
    )
    .bind(folder_id)
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// Insert `attachment_associations` for a `ConversationMessage` (`ConversationMessage#update_attachment_associations`).
pub async fn insert_message_attachment_associations(
    pool: &PgPool,
    message_id: i64,
    attachment_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), Error> {
    if attachment_ids.is_empty() {
        return Ok(());
    }

    let mut scope = crate::shards::WriteScope::for_parent(pool, message_id).await?;    sqlx::query(
        "INSERT INTO attachment_associations \
         (attachment_id, context_type, context_id, root_account_id, created_at, updated_at) \
         SELECT a.id, 'ConversationMessage', $1, a.root_account_id, $3, $3 \
         FROM attachments a \
         WHERE a.id = ANY($2) \
         ORDER BY a.id",
    )
    .bind(scope.stored(message_id)?)
    .bind(scope.stored_slice(attachment_ids)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `MediaObject.by_media_id(media_id).first`.
pub async fn find_media_object_by_media_id(
    pool: &PgPool,
    media_id: &str,
) -> Result<Option<MediaObjectRow>, Error> {
    sqlx::query_as(
        "SELECT id, media_id, old_media_id, media_type, title, user_entered_title, \
                user_id, context_id, context_type, root_account_id, attachment_id, workflow_state \
         FROM media_objects \
         WHERE media_id = $1 OR (old_media_id = $1 AND old_media_id IS NOT NULL) \
         ORDER BY id LIMIT 1",
    )
    .bind(media_id)
    .fetch_optional(pool)
    .await
}

/// Update `media_objects.context_type` / `context_id` (`ConversationsHelper#infer_media_comment`).
pub async fn update_media_object_context(
    pool: &PgPool,
    id: i64,
    context_type: &str,
    context_id: i64,
    now: NaiveDateTime,
) -> Result<MediaObjectRow, Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: MediaObjectRow = {
    sqlx::query_as(
        "UPDATE media_objects \
         SET context_type = $2, context_id = $3, updated_at = $4 \
         WHERE id = $1 \
         RETURNING id, media_id, old_media_id, media_type, title, user_entered_title, \
                   user_id, context_id, context_type, root_account_id, attachment_id, workflow_state",
    )
    .bind(scope.stored(id)?)
    .bind(context_type)
    .bind(scope.stored(context_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.context_id = scope.returned_opt(__res.context_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    __res.attachment_id = scope.returned_opt(__res.attachment_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Create a `MediaObject` and its `before_create :create_attachment` pending attachment
/// in `Folder.media_folder(user)` (`ConversationsHelper#infer_media_comment`).
pub async fn create_media_object_for_user(
    pool: &PgPool,
    media_id: &str,
    media_type: &str,
    user_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<MediaObjectRow, Error> {
    let existing_att: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM attachments WHERE media_entry_id = $1 ORDER BY id LIMIT 1",
    )
    .bind(media_id)
    .fetch_optional(pool)
    .await?;

    let attachment_id = if existing_att.is_some() {
        None
    } else {
        let folder = crate::files_store::get_or_create_unique_folder(
            pool,
            "User",
            user_id,
            0,
            "media",
            "Uploaded Media",
            now,
        )
        .await?;
        let pos: i32 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(position), 0) + 1 FROM attachments WHERE folder_id = $1",
        )
        .bind(folder.id)
        .fetch_one(pool)
        .await?;
        let att_id: i64 = { let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?; let __raw = sqlx::query_scalar(
            "INSERT INTO attachments \
             (context_type, context_id, root_account_id, folder_id, \
              filename, display_name, content_type, media_entry_id, \
              uuid, locked, file_state, workflow_state, position, category, \
              visibility_level, only_visible_to_overrides, modified_at, created_at, updated_at) \
             VALUES ('User', $1, $2, $3, \
                     'Untitled', 'Untitled', $4, $5, \
                     md5(random()::text || clock_timestamp()::text), false, 'hidden', 'pending_upload', $6, 'uncategorized', \
                     'inherit', false, $7, $7, $7) \
             RETURNING id",
        )
        .bind(scope.stored(user_id)?)
        .bind(scope.stored(root_account_id)?)
        .bind(scope.stored(folder.id)?)
        .bind(media_type)
        .bind(media_id)
        .bind(pos)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; __r };
        Some(att_id)
    };

    { let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?; let mut __r: MediaObjectRow = sqlx::query_as(
        "INSERT INTO media_objects \
         (media_id, media_type, user_id, context_type, context_id, root_account_id, \
          attachment_id, workflow_state, created_at, updated_at) \
         VALUES ($1, $2, $3, 'User', $3, $4, $5, 'active', $6, $6) \
         RETURNING id, media_id, old_media_id, media_type, title, user_entered_title, \
                   user_id, context_id, context_type, root_account_id, attachment_id, workflow_state",
    )
    .bind(media_id)
    .bind(media_type)
    .bind(scope.stored(user_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(scope.stored_opt(attachment_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?;
    __r.id = scope.returned(__r.id)?;
    __r.user_id = scope.returned_opt(__r.user_id)?;
    __r.context_id = scope.returned_opt(__r.context_id)?;
    __r.root_account_id = scope.returned_opt(__r.root_account_id)?;
    __r.attachment_id = scope.returned_opt(__r.attachment_id)?;
    scope.tx.commit().await?; Ok(__r) }
}

/// `Users` by IDs.
pub async fn users_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<UserBrief>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, short_name, sortable_name, uuid, pronouns, \
                avatar_image_url, avatar_image_source, avatar_state, workflow_state, updated_at \
         FROM users WHERE id = ANY($1) ORDER BY id",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// MessageableUser.where(id: visible_user_ids) builds a fresh relation
/// after discussion visibility checks, dropping the enrollment ORDER BY.
pub async fn discussion_recipients(pool: &PgPool, ids: &[i64]) -> Result<Vec<UserBrief>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, short_name, sortable_name, uuid, pronouns,
                avatar_image_url, avatar_image_source, avatar_state, workflow_state, updated_at
         FROM users WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `AddressBook.available(user_ids)`: registered/pre_registered users sorted by sortable_name, id.
pub async fn available_users_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<UserBrief>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, short_name, sortable_name, uuid, pronouns, \
                avatar_image_url, avatar_image_source, avatar_state, workflow_state, updated_at \
         FROM users \
         WHERE id = ANY($1) AND workflow_state IN ('registered', 'pre_registered') \
         ORDER BY (sortable_name COLLATE public.\"und-u-kn-true\"), id",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// Resolve `uuid:<uuid>` strings to `(uuid, user_id)`.
pub async fn users_by_uuids(pool: &PgPool, uuids: &[String]) -> Result<Vec<(String, i64)>, Error> {
    if uuids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as("SELECT uuid, id FROM users WHERE uuid = ANY($1) AND uuid IS NOT NULL")
        .bind(uuids)
        .fetch_all(pool)
        .await
}

/// Resolve `sis_user_id:<sis>` to a `user_id` (`api_find(User, "sis_user_id:...")`).
pub async fn find_user_by_sis_id(
    pool: &PgPool,
    root_account_id: i64,
    sis_user_id: &str,
) -> Result<Option<i64>, Error> {
    sqlx::query_scalar(
        "SELECT p.user_id FROM pseudonyms p \
         JOIN users u ON u.id = p.user_id \
         WHERE p.account_id = $1 AND p.sis_user_id = $2 \
           AND p.workflow_state <> 'deleted' AND u.workflow_state <> 'deleted' \
         ORDER BY p.id LIMIT 1",
    )
    .bind(root_account_id)
    .bind(sis_user_id)
    .fetch_optional(pool)
    .await
}

/// `Context.names_by_context_types_and_ids` for Course, Group, Account.
pub async fn course_names(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, String)>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, COALESCE(name, '') FROM courses WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn group_names(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, String)>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, COALESCE(name, '') FROM groups WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn account_names(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, String)>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, COALESCE(name, '') FROM accounts WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// Active enrollments of `user_id` in `course_ids` (`contexts_for`).
pub async fn user_active_enrollment_types_in_courses(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
) -> Result<Vec<(i64, String)>, Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT course_id, type FROM enrollments \
         WHERE user_id = $1 AND course_id = ANY($2) AND workflow_state = 'active' \
         ORDER BY id",
    )
    .bind(user_id)
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// Accepted group memberships of `user_id` in `group_ids` (`contexts_for`).
pub async fn user_accepted_group_ids(
    pool: &PgPool,
    user_id: i64,
    group_ids: &[i64],
) -> Result<Vec<i64>, Error> {
    if group_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT group_id FROM group_memberships \
         WHERE user_id = $1 AND group_id = ANY($2) AND workflow_state = 'accepted'",
    )
    .bind(user_id)
    .bind(group_ids)
    .fetch_all(pool)
    .await
}

/// `Conversation#mark_all_as_read!`.
pub async fn mark_all_as_read(pool: &PgPool, user_id: i64) -> Result<u64, Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let res = sqlx::query(
        "UPDATE conversation_participants SET workflow_state = 'read' \
         WHERE user_id = $1 AND last_message_at IS NOT NULL AND workflow_state = 'unread'",
    )
    .bind(scope.stored(user_id)?)
    .execute(&mut *scope.tx)
    .await?;
    if res.rows_affected() > 0 {
        sqlx::query("UPDATE users SET unread_conversations_count = 0 WHERE id = $1")
            .bind(scope.stored(user_id)?)
            .execute(&mut *scope.tx)
            .await?;
    }
    let __res = res.rows_affected();
    scope.tx.commit().await?;
    Ok(__res)
}

/// `Conversation#delete_for_all`.
pub async fn delete_conversation_for_all(pool: &PgPool, conversation_id: i64) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, conversation_id).await?;
    sqlx::query(
        "DELETE FROM stream_item_instances \
         WHERE stream_item_id IN ( \
           SELECT id FROM stream_items \
           WHERE asset_type = 'Conversation' AND asset_id = $1 \
         )",
    )
    .bind(scope.stored(conversation_id)?)
    .execute(&mut *scope.tx)
    .await?;
    sqlx::query(
        "DELETE FROM conversation_message_participants \
         WHERE conversation_message_id IN ( \
           SELECT id FROM conversation_messages WHERE conversation_id = $1 \
         )",
    )
    .bind(scope.stored(conversation_id)?)
    .execute(&mut *scope.tx)
    .await?;
    sqlx::query("DELETE FROM conversation_participants WHERE conversation_id = $1")
        .bind(scope.stored(conversation_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await
}

/// `ConversationMessageParticipant.query_deleted(user_id, options)`.
/// `deleted_before` is the cast param (`Some(None)`, a param that casts to
/// nil, matches no row); `deleted_after` is bound as the raw string, which
/// Postgres parses as Rails' quoted `?` is.
pub async fn query_deleted_messages(
    pool: &PgPool,
    user_ids: &[i64],
    conversation_id: Option<i64>,
    deleted_before: Option<Option<crate::civil_date::WideTime>>,
    deleted_after: Option<&str>,
) -> Result<Vec<DeletedMessageRow>, Error> {
    sqlx::query_as(
        "SELECT cmp.id AS cmp_id, cmp.user_id, cmp.deleted_at, \
                cm.id AS message_id, cm.conversation_id, cm.author_id, cm.created_at, \
                cm.generated, cm.body, cm.forwarded_message_ids, cm.media_comment_id, \
                cm.media_comment_type, cm.attachment_ids, cm.has_attachments, cm.has_media_objects, \
                cm.root_account_ids \
         FROM conversation_message_participants cmp \
         JOIN conversation_messages cm ON cm.id = cmp.conversation_message_id \
         WHERE cmp.workflow_state = 'deleted' \
           AND cmp.user_id = ANY($1) \
           AND ($2::int8 IS NULL OR cm.conversation_id = $2) \
           AND (NOT $3 OR cmp.deleted_at < $4::text::timestamp) \
           AND ($5::text IS NULL OR cmp.deleted_at > $5::text::timestamp) \
         ORDER BY cmp.deleted_at DESC, cmp.id DESC",
    )
    .bind(user_ids)
    .bind(conversation_id)
    .bind(deleted_before.is_some())
    .bind(deleted_before.flatten().map(|t| t.pg_literal()))
    .bind(deleted_after)
    .fetch_all(pool)
    .await
}

/// `ConversationsController#restore_message`.
pub async fn restore_message_participant(
    pool: &PgPool,
    user_id: i64,
    conversation_id: i64,
    message_id: i64,
    now: NaiveDateTime,
) -> Result<Vec<i64>, Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let restored_msg_ids: Vec<i64> = sqlx::query_scalar(
        "UPDATE conversation_message_participants \
         SET workflow_state = 'active', deleted_at = NULL, updated_at = $3 \
         WHERE user_id = $1 AND conversation_message_id = $2 \
         RETURNING conversation_message_id",
    )
    .bind(scope.stored(user_id)?)
    .bind(scope.stored(message_id)?)
    .bind(now)
    .fetch_all(&mut *scope.tx)
    .await?;

    let (count, latest): (i64, Option<NaiveDateTime>) = sqlx::query_as(
        "SELECT COUNT(cm.id), MAX(cm.created_at) \
         FROM conversation_messages cm \
         JOIN conversation_message_participants cmp ON cmp.conversation_message_id = cm.id \
         WHERE cm.conversation_id = $1 AND cmp.user_id = $2 \
           AND (cmp.workflow_state <> 'deleted' OR cmp.workflow_state IS NULL)",
    )
    .bind(scope.stored(conversation_id)?)
    .bind(scope.stored(user_id)?)
    .fetch_one(&mut *scope.tx)
    .await?;

    sqlx::query(
        "UPDATE conversation_participants \
         SET message_count = $3, last_message_at = $4, updated_at = $5 \
         WHERE conversation_id = $1 AND user_id = $2",
    )
    .bind(scope.stored(conversation_id)?)
    .bind(scope.stored(user_id)?)
    .bind(count as i32)
    .bind(latest)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;

    let __res = scope.returned_slice(restored_msg_ids)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `ConversationBatch.in_progress.order(:id)` for `user_id`.
pub async fn in_progress_batches(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<ConversationBatchRow>, Error> {
    sqlx::query_as(
        "SELECT id, workflow_state, user_id, recipient_ids, root_conversation_message_id, \
                conversation_message_ids, tags, created_at, updated_at, \
                context_type, context_id, subject, \"group\" \
         FROM conversation_batches \
         WHERE user_id = $1 AND workflow_state IN ('created', 'sending') \
         ORDER BY id ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Soft-delete message participants for `(conversation_id, user_id)`.
/// If `message_ids` is None, soft-deletes all messages in the conversation.
pub async fn soft_delete_message_participants(
    pool: &PgPool,
    conversation_id: i64,
    user_id: i64,
    message_ids: Option<&[i64]>,
    now: NaiveDateTime,
) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    match message_ids {
        None => {
            sqlx::query(
                "UPDATE conversation_message_participants \
                 SET workflow_state = 'deleted', deleted_at = $3 \
                 WHERE user_id = $2 AND conversation_message_id IN ( \
                   SELECT id FROM conversation_messages WHERE conversation_id = $1 \
                 )",
            )
            .bind(scope.stored(conversation_id)?)
            .bind(scope.stored(user_id)?)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
        }
        Some(ids) => {
            if !ids.is_empty() {
                sqlx::query(
                    "UPDATE conversation_message_participants \
                     SET workflow_state = 'deleted', deleted_at = $4 \
                     WHERE user_id = $2 AND conversation_message_id = ANY($3) \
                       AND conversation_message_id IN ( \
                         SELECT id FROM conversation_messages WHERE conversation_id = $1 \
                       )",
                )
                .bind(scope.stored(conversation_id)?)
                .bind(scope.stored(user_id)?)
                .bind(ids)
                .bind(now)
                .execute(&mut *scope.tx)
                .await?;
            }
            // If only generated messages remain, soft-delete all too
            let has_human: bool = sqlx::query_scalar(
                "SELECT EXISTS( \
                   SELECT 1 FROM conversation_messages cm \
                   JOIN conversation_message_participants cmp ON cmp.conversation_message_id = cm.id \
                   WHERE cm.conversation_id = $1 AND cmp.user_id = $2 \
                     AND NOT COALESCE(cm.generated, false) \
                     AND (cmp.workflow_state <> 'deleted' OR cmp.workflow_state IS NULL) \
                 )",
            )
            .bind(scope.stored(conversation_id)?)
            .bind(scope.stored(user_id)?)
            .fetch_one(&mut *scope.tx)
            .await?;
            if !has_human {
                sqlx::query(
                    "UPDATE conversation_message_participants \
                     SET workflow_state = 'deleted', deleted_at = $3 \
                     WHERE user_id = $2 AND conversation_message_id IN ( \
                       SELECT id FROM conversation_messages WHERE conversation_id = $1 \
                     )",
                )
                .bind(scope.stored(conversation_id)?)
                .bind(scope.stored(user_id)?)
                .bind(now)
                .execute(&mut *scope.tx)
                .await?;
            }
        }
    }
    scope.tx.commit().await?;
    Ok(())
}

/// Update `conversation_participants` row after `update` / `remove_messages` / `destroy`.
#[allow(clippy::too_many_arguments)]
pub async fn save_participant(
    pool: &PgPool,
    cp: &ConversationParticipantRow,
    now: NaiveDateTime,
) -> Result<ConversationParticipantRow, Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, cp.id).await?;
    let mut __res: ConversationParticipantRow = {
    sqlx::query_as(&format!(
        "UPDATE conversation_participants \
         SET workflow_state = $2, subscribed = $3, label = $4, tags = $5, \
             message_count = $6, last_message_at = $7, has_attachments = $8, \
             has_media_objects = $9, visible_last_authored_at = $10, updated_at = $11 \
         WHERE id = $1 RETURNING {CP_COLS}"
    ))
    .bind(scope.stored(cp.id)?)
    .bind(&cp.workflow_state)
    .bind(cp.subscribed)
    .bind(&cp.label)
    .bind(&cp.tags)
    .bind(cp.message_count)
    .bind(cp.last_message_at)
    .bind(cp.has_attachments)
    .bind(cp.has_media_objects)
    .bind(cp.visible_last_authored_at)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.conversation_id = scope.returned(__res.conversation_id)?;
    __res.user_id = scope.returned(__res.user_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Find existing private conversation by `private_hash` for `user_id`.
pub async fn find_private_conversation_by_hash(
    pool: &PgPool,
    user_id: i64,
    private_hash: &str,
) -> Result<Option<ConversationRow>, Error> {
    let mut row: Option<ConversationRow> = sqlx::query_as(&format!(
        "SELECT c.id, c.private_hash, c.has_attachments, c.has_media_objects, c.tags, \
                c.root_account_ids, c.subject, c.context_type, c.context_id, c.updated_at \
         FROM conversation_participants cp \
         JOIN conversations c ON c.id = cp.conversation_id \
         WHERE cp.user_id = $1 AND cp.private_hash = $2 \
           AND cp.id / 10000000000000 = cp.user_id / 10000000000000 LIMIT 1"
    ))
    .bind(user_id)
    .bind(private_hash)
    .fetch_optional(pool)
    .await?;
    login_relative_tags(pool, row.as_mut_slice()).await?;
    Ok(row)
}

/// Find existing private conversation by legacy contextless `private_hash` matching `(context_type, context_id)`.
pub async fn find_legacy_private_conversation(
    pool: &PgPool,
    user_id: i64,
    legacy_hash: &str,
    context_type: &str,
    context_id: i64,
) -> Result<Option<ConversationRow>, Error> {
    let mut row: Option<ConversationRow> = sqlx::query_as(
        "SELECT c.id, c.private_hash, c.has_attachments, c.has_media_objects, c.tags, \
                c.root_account_ids, c.subject, c.context_type, c.context_id, c.updated_at \
         FROM conversation_participants cp \
         JOIN conversations c ON c.id = cp.conversation_id \
         WHERE cp.user_id = $1 AND cp.private_hash = $2 \
           AND cp.id / 10000000000000 = cp.user_id / 10000000000000 \
           AND c.context_type = $3 AND c.context_id = $4 LIMIT 1",
    )
    .bind(user_id)
    .bind(legacy_hash)
    .bind(context_type)
    .bind(context_id)
    .fetch_optional(pool)
    .await?;
    login_relative_tags(pool, row.as_mut_slice()).await?;
    Ok(row)
}

/// Create a new `conversations` row and its `conversation_participants` rows.
#[allow(clippy::too_many_arguments)]
pub async fn create_conversation_with_participants(
    pool: &PgPool,
    private_hash: Option<&str>,
    subject: Option<&str>,
    context_type: Option<&str>,
    context_id: Option<i64>,
    tags: &str,
    root_account_ids: &str,
    user_ids: &[i64],
    now: NaiveDateTime,
) -> Result<ConversationRow, Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id.unwrap_or(0)).await?;
    let stored_tags = map_tag_ids(tags, |id| scope.stored(id))?;
    let mut conv: ConversationRow = sqlx::query_as(&format!(
        "INSERT INTO conversations \
         (private_hash, has_attachments, has_media_objects, tags, root_account_ids, \
          subject, context_type, context_id, updated_at) \
         VALUES ($1, false, false, $2, $3, $4, $5, $6, $7) RETURNING {CONV_COLS}"
    ))
    .bind(private_hash)
    .bind(&stored_tags)
    .bind(root_account_ids)
    .bind(subject)
    .bind(context_type)
    .bind(scope.stored_opt(context_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?;

    for &uid in user_ids {
        sqlx::query(
            "INSERT INTO conversation_participants \
             (conversation_id, user_id, workflow_state, subscribed, has_attachments, \
              has_media_objects, message_count, tags, root_account_ids, private_hash, updated_at) \
             VALUES ($1, $2, 'read', true, false, false, 0, '', $3, $4, NULL)",
        )
        .bind(conv.id)
        .bind(scope.stored(uid)?)
        .bind(root_account_ids)
        .bind(private_hash)
        .execute(&mut *scope.tx)
        .await?;
    }

    conv.tags = Some(tags.to_string());
    let mut __res = conv;
    __res.id = scope.returned(__res.id)?;
    __res.context_id = scope.returned_opt(__res.context_id)?;
    scope.tx.commit().await?;

    // `Conversation.initiate` replicates participant stubs onto each foreign user's shard.
    let conv_shard = canvas_core::id::GlobalId(__res.id).shard();
    for (u_shard, shard_uids) in crate::shards::group_by_shard(user_ids) {
        if u_shard == conv_shard {
            continue;
        }
        let mut rscope = crate::shards::WriteScope::for_shard(pool, u_shard).await?;
        for uid in shard_uids {
            sqlx::query(
                "INSERT INTO conversation_participants \
                 (conversation_id, user_id, workflow_state, subscribed, has_attachments, \
                  has_media_objects, message_count, tags, root_account_ids, private_hash, updated_at) \
                 VALUES ($1, $2, 'read', true, false, false, 0, '', $3, $4, NULL)",
            )
            .bind(rscope.stored(__res.id)?)
            .bind(rscope.stored(uid)?)
            .bind(root_account_ids)
            .bind(private_hash)
            .execute(&mut *rscope.tx)
            .await?;
        }
        rscope.tx.commit().await?;
    }
    Ok(__res)
}

/// Update `conversations` tags, root_account_ids, has_attachments, has_media_objects, updated_at.
pub async fn update_conversation_meta(
    pool: &PgPool,
    id: i64,
    tags: &str,
    root_account_ids: &str,
    has_attachments: bool,
    has_media_objects: bool,
    now: NaiveDateTime,
) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let stored_tags = map_tag_ids(tags, |t| scope.stored(t))?;
    sqlx::query(
        "UPDATE conversations \
         SET tags = $2, root_account_ids = $3, has_attachments = $4, \
             has_media_objects = $5, updated_at = $6 \
         WHERE id = $1",
    )
    .bind(scope.stored(id)?)
    .bind(&stored_tags)
    .bind(root_account_ids)
    .bind(has_attachments)
    .bind(has_media_objects)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `Conversation#update_root_account_ids` (`before_save`, when the ids
/// changed): `update_all` of the conversation's participants, messages and
/// message participants whose ids differ, leaving `updated_at` alone.
pub async fn cascade_root_account_ids(pool: &PgPool, conversation_id: i64, root_account_ids: &str) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, conversation_id).await?;
    for sql in [
        "UPDATE conversation_participants SET root_account_ids = $2 \
         WHERE conversation_id = $1 AND root_account_ids IS DISTINCT FROM $2",
        "UPDATE conversation_messages SET root_account_ids = $2 \
         WHERE conversation_id = $1 AND root_account_ids IS DISTINCT FROM $2",
        "UPDATE conversation_message_participants cmp SET root_account_ids = $2 \
         FROM conversation_messages cm \
         WHERE cm.id = cmp.conversation_message_id AND cm.conversation_id = $1 \
           AND cmp.root_account_ids IS DISTINCT FROM $2",
    ] {
        sqlx::query(sql).bind(scope.stored(conversation_id)?).bind(root_account_ids).execute(&mut *scope.tx).await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

pub async fn touch_conversation(pool: &PgPool, id: i64, now: NaiveDateTime) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE conversations SET updated_at = $2 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Insert a `conversation_messages` row.
#[allow(clippy::too_many_arguments)]
pub async fn insert_conversation_message(
    pool: &PgPool,
    conversation_id: Option<i64>,
    author_id: i64,
    body: &str,
    generated: bool,
    automated: bool,
    context_type: Option<&str>,
    context_id: Option<i64>,
    forwarded_message_ids: Option<&str>,
    attachment_ids: Option<&str>,
    media_comment_id: Option<&str>,
    media_comment_type: Option<&str>,
    has_attachments: bool,
    has_media_objects: bool,
    root_account_ids: Option<&str>,
    ooo_hash: Option<&str>,
    now: NaiveDateTime,
) -> Result<ConversationMessageRow, Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, conversation_id.unwrap_or(0)).await?;
    let mut __res: ConversationMessageRow = {
    sqlx::query_as(&format!(
        "INSERT INTO conversation_messages \
         (conversation_id, author_id, created_at, generated, body, forwarded_message_ids, \
          attachment_ids, media_comment_id, media_comment_type, \
          context_id, context_type, has_attachments, has_media_objects, root_account_ids, \
          automated, updated_at, inbox_settings_ooo_hash) \
         VALUES ($1, $2, $16, $3, $4, $5, $6, $7, $8, $10, $9, $11, $12, $13, $14, $15, $17) \
         RETURNING {MSG_COLS}"
    ))
    .bind(scope.stored_opt(conversation_id)?)
    .bind(scope.stored(author_id)?)
    .bind(generated)
    .bind(body)
    .bind(forwarded_message_ids)
    .bind(attachment_ids)
    .bind(media_comment_id)
    .bind(media_comment_type)
    .bind(context_type)
    .bind(scope.stored_opt(context_id)?)
    .bind(has_attachments)
    .bind(has_media_objects)
    .bind(root_account_ids)
    .bind(automated)
    .bind(now)
    .bind(now)
    .bind(ooo_hash)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.conversation_id = scope.returned_opt(__res.conversation_id)?;
    __res.author_id = scope.returned_opt(__res.author_id)?;
    __res.context_id = scope.returned_opt(__res.context_id)?;
    __res.asset_id = scope.returned_opt(__res.asset_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// All `conversation_participants` for a conversation.
pub async fn participants_for_conversation(
    pool: &PgPool,
    conversation_id: i64,
) -> Result<Vec<ConversationParticipantRow>, Error> {
    sqlx::query_as(&format!(
        "SELECT {CP_COLS} FROM conversation_participants \
         WHERE conversation_id = $1 AND id / 10000000000000 = conversation_id / 10000000000000 ORDER BY id"
    ))
    .bind(conversation_id)
    .fetch_all(pool)
    .await
}

/// `conversation_participants.shard(self)`: Switchman expands the
/// conversation to `Conversation#associated_shards`, `[Shard.default]` in
/// OSS, so only the login shard's participant rows (the users' own copies).
pub async fn participants_on_default_shard(
    pool: &PgPool,
    conversation_id: i64,
) -> Result<Vec<ConversationParticipantRow>, Error> {
    sqlx::query_as(&format!(
        "SELECT {CP_COLS} FROM conversation_participants \
         WHERE conversation_id = $1 AND id < 10000000000000 ORDER BY id"
    ))
    .bind(conversation_id)
    .fetch_all(pool)
    .await
}

/// [`participants_on_default_shard`] ids with no ORDER BY, as `cps.each` reads them.
pub async fn participant_ids_on_default_shard_unordered(pool: &PgPool, conversation_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT id FROM conversation_participants \
         WHERE conversation_id = $1 AND id < 10000000000000",
    )
    .bind(conversation_id)
    .fetch_all(pool)
    .await
}

/// A conversation's participant ids in the order `cps.each` reads them:
/// the same query with no ORDER BY, after the caller's `update_all`s.
pub async fn participant_ids_unordered(pool: &PgPool, conversation_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT id FROM conversation_participants \
         WHERE conversation_id = $1 AND id / 10000000000000 = conversation_id / 10000000000000",
    )
        .bind(conversation_id)
        .fetch_all(pool)
        .await
}

/// Insert/replace `conversation_message_participants` rows and increment `message_count`
/// and update `conversation_participants.tags`/`root_account_ids`.
pub struct MessageParticipantInsert {
    pub conversation_message_id: i64,
    pub conversation_participant_id: i64,
    pub user_id: i64,
    pub tags: Option<String>,
    pub root_account_ids: String,
}

// Rails bulk_insert omits both timestamps, using the database defaults.
pub async fn upsert_message_participants(
    pool: &PgPool,
    message_id: i64,
    rows: &[MessageParticipantInsert],
) -> Result<(), Error> {
    if rows.is_empty() {
        return Ok(());
    }
    let user_ids: Vec<i64> = rows.iter().map(|r| r.user_id).collect();
    let mut scope = crate::shards::WriteScope::for_parent(pool, message_id).await?;
    sqlx::query(
        "DELETE FROM conversation_message_participants \
         WHERE conversation_message_id = $1 AND user_id = ANY($2)",
    )
    .bind(scope.stored(message_id)?)
    .bind(scope.stored_slice(&user_ids)?)
    .execute(&mut *scope.tx)
    .await?;

    for r in rows {
        sqlx::query(
            "INSERT INTO conversation_message_participants \
             (conversation_message_id, conversation_participant_id, user_id, tags, \
              workflow_state, root_account_ids) \
             VALUES ($1, $2, $3, $4, 'active', $5)",
        )
        .bind(scope.stored(r.conversation_message_id)?)
        .bind(scope.stored(r.conversation_participant_id)?)
        .bind(scope.stored(r.user_id)?)
        .bind(r.tags.as_deref())
        .bind(&r.root_account_ids)
        .execute(&mut *scope.tx)
        .await?;
    }
    scope.tx.commit().await
}

/// Increment `message_count` on `conversation_participants` by participant IDs.
pub async fn increment_participant_message_counts(
    pool: &PgPool,
    cp_ids: &[i64],
    root_account_ids: &str,
) -> Result<(), Error> {
    if cp_ids.is_empty() {
        return Ok(());
    }

    let mut scope = crate::shards::WriteScope::for_any(pool, cp_ids).await?;    sqlx::query(
        "UPDATE conversation_participants \
         SET message_count = COALESCE(message_count, 0) + 1, root_account_ids = $2 \
         WHERE id = ANY($1)",
    )
    .bind(scope.stored_slice(cp_ids)?)
    .bind(root_account_ids)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn update_participant_tags(
    pool: &PgPool,
    cp_id: i64,
    tags: &str,
    root_account_ids: &str,
    now: NaiveDateTime,
) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, cp_id).await?;
    let updated: Option<(i64, i64)> = sqlx::query_as(
        "UPDATE conversation_participants \
         SET tags = $2, root_account_ids = $3, updated_at = $4 WHERE id = $1 \
         RETURNING conversation_id, user_id",
    )
    .bind(scope.stored(cp_id)?)
    .bind(tags)
    .bind(root_account_ids)
    .bind(now)
    .fetch_optional(&mut *scope.tx)
    .await?;
    let updated = match updated {
        Some((cid, uid)) => Some((scope.returned(cid)?, scope.returned(uid)?)),
        None => None,
    };
    scope.tx.commit().await?;
    if let Some((conv_id, user_id)) = updated {
        let user_shard = canvas_core::id::GlobalId(user_id).shard();
        let cp_shard = canvas_core::id::GlobalId(cp_id).shard();
        if user_shard != cp_shard {
            let mut rscope = crate::shards::WriteScope::for_shard(pool, user_shard).await?;
            sqlx::query(
                "UPDATE conversation_participants \
                 SET tags = $3, root_account_ids = $4 \
                 WHERE conversation_id = $1 AND user_id = $2",
            )
            .bind(rscope.stored(conv_id)?)
            .bind(rscope.stored(user_id)?)
            .bind(tags)
            .bind(root_account_ids)
            .execute(&mut *rscope.tx)
            .await?;
            rscope.tx.commit().await?;
        }
    }
    Ok(())
}

/// `Conversation#update_participants` SQL updates.
#[allow(clippy::too_many_arguments)]
pub async fn update_participants_after_message(
    pool: &PgPool,
    conversation_id: i64,
    author_id: i64,
    message_created_at: NaiveDateTime,
    only_user_ids: Option<&[i64]>,
    skip_user_ids: &[i64],
    update_for_skips: bool,
    has_attachments: bool,
    has_media_objects: bool,
) -> Result<(), Error> {
    // `conversation_participants.shard(self)`: the login shard's rows (see
    // `participants_on_default_shard`)
    let mut scope = crate::shards::WriteScope::for_shard(pool, crate::default_shard_id(pool).await?).await?;
    let stored_only = only_user_ids.map(|s| scope.stored_slice(s)).transpose()?;
    // 1. Non-skipped participants who have NULL last_message_at or subscribed = true
    match &stored_only {
        Some(only) => {
            sqlx::query(
                "UPDATE conversation_participants \
                 SET last_message_at = $2, workflow_state = 'unread' \
                 WHERE conversation_id = $1 AND user_id = ANY($3) \
                   AND NOT (user_id = ANY($4)) \
                   AND (last_message_at IS NULL OR COALESCE(subscribed, true))",
            )
            .bind(scope.stored(conversation_id)?)
            .bind(message_created_at)
            .bind(only)
            .bind(scope.stored_slice(skip_user_ids)?)
            .execute(&mut *scope.tx)
            .await?;
        }
        None => {
            sqlx::query(
                "UPDATE conversation_participants \
                 SET last_message_at = $2, workflow_state = 'unread' \
                 WHERE conversation_id = $1 \
                   AND NOT (user_id = ANY($3)) \
                   AND (last_message_at IS NULL OR COALESCE(subscribed, true))",
            )
            .bind(scope.stored(conversation_id)?)
            .bind(message_created_at)
            .bind(scope.stored_slice(skip_user_ids)?)
            .execute(&mut *scope.tx)
            .await?;
        }
    }

    // 2. Skipped participants (typically the sender)
    let lma_expr = if update_for_skips {
        "last_message_at = CASE WHEN last_message_at IS NULL OR last_message_at < $2 THEN $2 ELSE last_message_at END"
    } else {
        // When update_for_skips is false, Rails builds:
        // (last_message_at IS NULL OR last_message_at < val) AND last_message_at IS NOT NULL AND user_id NOT IN (skip_ids)
        // which is always false for rows in `where(user_id: skip_ids)` -> leaves last_message_at unchanged!
        "last_message_at = last_message_at"
    };
    let ws_expr = if update_for_skips {
        ", workflow_state = CASE WHEN workflow_state = 'archived' THEN 'read' ELSE workflow_state END"
    } else {
        ""
    };
    let only_clause = if stored_only.is_some() {
        " AND user_id = ANY($5)"
    } else {
        ""
    };
    let sql = format!(
        "UPDATE conversation_participants \
         SET {lma_expr}, \
             last_authored_at = CASE WHEN (last_authored_at IS NULL OR last_authored_at < $2) AND user_id = $3 THEN $2 ELSE last_authored_at END, \
             visible_last_authored_at = CASE WHEN (visible_last_authored_at IS NULL OR visible_last_authored_at < $2) AND user_id = $3 THEN $2 ELSE visible_last_authored_at END \
             {ws_expr} \
         WHERE conversation_id = $1 AND user_id = ANY($4){only_clause}"
    );
    let mut q = sqlx::query(&sql)
        .bind(scope.stored(conversation_id)?)
        .bind(message_created_at)
        .bind(scope.stored(author_id)?)
        .bind(scope.stored_slice(skip_user_ids)?);
    if let Some(only) = &stored_only {
        q = q.bind(only);
    }
    q.execute(&mut *scope.tx).await?;

    if has_attachments {
        sqlx::query(
            "UPDATE conversation_participants SET has_attachments = true \
             WHERE conversation_id = $1 AND has_attachments = false \
             AND ($2::bigint[] IS NULL OR user_id = ANY($2))",
        )
        .bind(scope.stored(conversation_id)?)
        .bind(stored_only.as_deref())
        .execute(&mut *scope.tx)
        .await?;
    }
    if has_media_objects {
        sqlx::query(
            "UPDATE conversation_participants SET has_media_objects = true \
             WHERE conversation_id = $1 AND has_media_objects = false \
             AND ($2::bigint[] IS NULL OR user_id = ANY($2))",
        )
        .bind(scope.stored(conversation_id)?)
        .bind(stored_only.as_deref())
        .execute(&mut *scope.tx)
        .await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

/// Add new participants to a group conversation (`Conversation#add_participants`).
#[allow(clippy::too_many_arguments)]
pub async fn add_group_participants(
    pool: &PgPool,
    conversation_id: i64,
    current_user_id: i64,
    new_user_ids: &[i64],
    no_messages: bool,
    has_attachments: bool,
    has_media_objects: bool,
    root_account_ids: &str,
    now: NaiveDateTime,
) -> Result<bool, Error> {
    if new_user_ids.is_empty() {
        return Ok(false);
    }
    let mut scope = crate::shards::WriteScope::for_parent(pool, conversation_id).await?;
    let (last_message_at, message_count): (Option<NaiveDateTime>, i32) = if no_messages {
        (None, 0)
    } else {
        let (lma, cnt): (Option<NaiveDateTime>, i64) = sqlx::query_as(
            "SELECT MAX(created_at), COUNT(*) FROM conversation_messages \
             WHERE conversation_id = $1 AND NOT COALESCE(generated, false)",
        )
        .bind(scope.stored(conversation_id)?)
        .fetch_one(&mut *scope.tx)
        .await?;
        let Some(lma) = lma else {
            return Ok(false);
        };
        (Some(lma), cnt as i32)
    };

    // Increment unread_conversations_count for added users
    sqlx::query(
        "UPDATE users \
         SET unread_conversations_count = COALESCE(unread_conversations_count, 0) + 1, \
             updated_at = $2 \
         WHERE id = ANY($1)",
    )
    .bind(scope.stored_slice(new_user_ids)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;

    for &uid in new_user_ids {
        sqlx::query(
            "INSERT INTO conversation_participants \
             (conversation_id, user_id, workflow_state, last_message_at, subscribed, \
              has_attachments, has_media_objects, message_count, root_account_ids, updated_at) \
             VALUES ($1, $2, 'unread', $3, true, $4, $5, $6, $7, $8)",
        )
        .bind(scope.stored(conversation_id)?)
        .bind(uid)
        .bind(last_message_at)
        .bind(has_attachments)
        .bind(has_media_objects)
        .bind(message_count)
        .bind(root_account_ids)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    }

    if !no_messages {
        sqlx::query(
            "INSERT INTO conversation_message_participants \
             (conversation_message_id, conversation_participant_id, user_id, workflow_state, \
              root_account_ids, created_at, updated_at) \
             SELECT cm.id, cp.id, cp.user_id, 'active', $4, $5, $5 \
             FROM conversation_messages cm \
             JOIN conversation_participants cp ON cp.conversation_id = cm.conversation_id \
             JOIN conversation_message_participants cmp ON cmp.conversation_message_id = cm.id \
             WHERE cm.conversation_id = $1 AND cmp.user_id = $2 AND cp.user_id = ANY($3)",
        )
        .bind(scope.stored(conversation_id)?)
        .bind(scope.stored(current_user_id)?)
        .bind(scope.stored_slice(new_user_ids)?)
        .bind(root_account_ids)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    }

    scope.tx.commit().await?;
    Ok(true)
}

/// Active `user_id`s already participating in `message_id`.
pub async fn active_message_participant_user_ids(
    pool: &PgPool,
    message_id: i64,
) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT user_id FROM conversation_message_participants \
         WHERE conversation_message_id = $1 AND user_id IS NOT NULL \
           AND (workflow_state <> 'deleted' OR workflow_state IS NULL)",
    )
    .bind(message_id)
    .fetch_all(pool)
    .await
}

/// Count how many of `message_ids` belong to `conversation_id`.
pub async fn count_messages_in_conversation(
    pool: &PgPool,
    conversation_id: i64,
    message_ids: &[i64],
) -> Result<i64, Error> {
    if message_ids.is_empty() {
        return Ok(0);
    }
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM conversation_messages \
         WHERE conversation_id = $1 AND id = ANY($2)",
    )
    .bind(conversation_id)
    .bind(message_ids)
    .fetch_one(pool)
    .await
}

/// Count how many of `message_ids` the user is a `conversation_message_participants` row for.
pub async fn count_user_message_participants(
    pool: &PgPool,
    user_id: i64,
    message_ids: &[i64],
) -> Result<i64, Error> {
    if message_ids.is_empty() {
        return Ok(0);
    }
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM conversation_message_participants \
         WHERE user_id = $1 AND conversation_message_id = ANY($2)",
    )
    .bind(user_id)
    .bind(message_ids)
    .fetch_one(pool)
    .await
}

/// Insert a `conversation_batches` row.
#[allow(clippy::too_many_arguments)]
pub async fn create_conversation_batch(
    pool: &PgPool,
    user_id: i64,
    root_message_id: i64,
    recipient_ids: &str,
    tags: &str,
    context_type: Option<&str>,
    context_id: Option<i64>,
    subject: Option<&str>,
    is_group: bool,
    workflow_state: &str,
    now: NaiveDateTime,
) -> Result<ConversationBatchRow, Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let mut __res: ConversationBatchRow = {
    sqlx::query_as(
        "INSERT INTO conversation_batches \
         (workflow_state, user_id, recipient_ids, root_conversation_message_id, \
          conversation_message_ids, tags, created_at, updated_at, context_type, \
          context_id, subject, \"group\") \
         VALUES ($1, $2, $3, $4, '', $5, $10, $10, $6, $7, $8, $9) \
         RETURNING id, workflow_state, user_id, recipient_ids, root_conversation_message_id, \
                   conversation_message_ids, tags, created_at, updated_at, \
                   context_type, context_id, subject, \"group\"",
    )
    .bind(workflow_state)
    .bind(scope.stored(user_id)?)
    .bind(recipient_ids)
    .bind(scope.stored(root_message_id)?)
    .bind(tags)
    .bind(context_type)
    .bind(scope.stored_opt(context_id)?)
    .bind(subject)
    .bind(is_group)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.user_id = scope.returned(__res.user_id)?;
    __res.root_conversation_message_id = scope.returned(__res.root_conversation_message_id)?;
    __res.context_id = scope.returned_opt(__res.context_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn finish_conversation_batch(
    pool: &PgPool,
    batch_id: i64,
    workflow_state: &str,
    conversation_message_ids: &str,
    now: NaiveDateTime,
) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, batch_id).await?;
    sqlx::query(
        "UPDATE conversation_batches \
         SET workflow_state = $2, conversation_message_ids = $3, updated_at = $4 \
         WHERE id = $1",
    )
    .bind(scope.stored(batch_id)?)
    .bind(workflow_state)
    .bind(conversation_message_ids)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Context, Enrollment, Group, Section, and AddressBook queries
// ---------------------------------------------------------------------------

pub async fn find_course(pool: &PgPool, id: i64) -> Result<Option<CourseBrief>, Error> {
    sqlx::query_as(
        "SELECT id, name, account_id, root_account_id, workflow_state, conclude_at, \
                restrict_enrollments_to_course_dates, enrollment_term_id \
         FROM courses WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_courses(pool: &PgPool, ids: &[i64]) -> Result<Vec<CourseBrief>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, account_id, root_account_id, workflow_state, conclude_at, \
                restrict_enrollments_to_course_dates, enrollment_term_id \
         FROM courses WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn find_section(pool: &PgPool, id: i64) -> Result<Option<SectionBrief>, Error> {
    sqlx::query_as(
        "SELECT id, name, course_id, workflow_state, default_section, \
                start_at, end_at, restrict_enrollments_to_section_dates \
         FROM course_sections WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn sections_for_courses(pool: &PgPool, course_ids: &[i64]) -> Result<Vec<SectionBrief>, Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, course_id, workflow_state, default_section, \
                start_at, end_at, restrict_enrollments_to_section_dates \
         FROM course_sections \
         WHERE course_id = ANY($1) AND workflow_state <> 'deleted' \
         ORDER BY (name COLLATE public.\"und-u-kn-true\"), id",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

pub async fn find_group(pool: &PgPool, id: i64) -> Result<Option<GroupBrief>, Error> {
    sqlx::query_as(
        "SELECT g.id, g.name, g.context_type, g.context_id, g.workflow_state, \
                g.non_collaborative, g.group_category_id, gc.name AS category_name \
         FROM groups g \
         LEFT JOIN group_categories gc ON gc.id = g.group_category_id \
         WHERE g.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_groups(pool: &PgPool, ids: &[i64]) -> Result<Vec<GroupBrief>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT g.id, g.name, g.context_type, g.context_id, g.workflow_state, \
                g.non_collaborative, g.group_category_id, gc.name AS category_name \
         FROM groups g \
         LEFT JOIN group_categories gc ON gc.id = g.group_category_id \
         WHERE g.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn active_groups_in_courses(
    pool: &PgPool,
    course_ids: &[i64],
    non_collaborative: Option<bool>,
) -> Result<Vec<GroupBrief>, Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    let nc_clause = match non_collaborative {
        Some(true) => " AND g.non_collaborative = true",
        Some(false) => " AND g.non_collaborative = false",
        None => "",
    };
    sqlx::query_as(&format!(
        "SELECT g.id, g.name, g.context_type, g.context_id, g.workflow_state, \
                g.non_collaborative, g.group_category_id, gc.name AS category_name \
         FROM groups g \
         LEFT JOIN group_categories gc ON gc.id = g.group_category_id \
         WHERE g.context_type = 'Course' AND g.context_id = ANY($1) \
           AND g.workflow_state <> 'deleted'{nc_clause}"
    ))
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

pub async fn find_account(pool: &PgPool, id: i64) -> Result<Option<AccountBrief>, Error> {
    sqlx::query_as(
        "SELECT id, name, parent_account_id, root_account_id, workflow_state, \
                settings, allowed_services, default_locale \
         FROM accounts WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_accounts(pool: &PgPool, ids: &[i64]) -> Result<Vec<AccountBrief>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, parent_account_id, root_account_id, workflow_state, \
                settings, allowed_services, default_locale \
         FROM accounts WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn find_enrollment_terms(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<EnrollmentTermBrief>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, end_at, sis_source_id, workflow_state, \
                (sis_source_id IS NULL AND name = 'Default Term') AS default_term \
         FROM enrollment_terms WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn term_date_overrides(
    pool: &PgPool,
    term_ids: &[i64],
) -> Result<Vec<TermOverrideRow>, Error> {
    if term_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT enrollment_term_id, enrollment_type, end_at \
         FROM enrollment_dates_overrides \
         WHERE context_type = 'EnrollmentTerm' AND enrollment_term_id = ANY($1)",
    )
    .bind(term_ids)
    .fetch_all(pool)
    .await
}

/// All live enrollments of `user_id` (plus `enrollment_states.state` and `courses.workflow_state`),
/// used for `User#conversation_context_codes`, `MessageableUser::Calculator`, and `load_all_contexts`.
pub async fn user_enrollments_with_course_state(
    pool: &PgPool,
    user_ids: &[i64],
) -> Result<Vec<UserEnrollmentContextRow>, Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT e.user_id, e.course_id, e.course_section_id, e.type, e.workflow_state, \
                e.associated_user_id, COALESCE(e.limit_privileges_to_course_section, false) AS limit_privileges_to_course_section, \
                e.temporary_enrollment_source_user_id, st.state AS date_state, \
                c.workflow_state AS course_workflow_state \
         FROM enrollments e \
         JOIN courses c ON c.id = e.course_id \
         LEFT JOIN enrollment_states st ON st.enrollment_id = e.id \
         WHERE e.user_id = ANY($1) AND e.workflow_state <> 'deleted' AND c.workflow_state <> 'deleted' \
           AND e.id < 10000000000000",
    )
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// User's accepted collaborative group memberships (with group + course workflow state).
#[derive(Clone, Debug, FromRow)]
pub struct UserGroupRow {
    pub user_id: i64,
    pub group_id: i64,
    pub group_workflow_state: String,
    pub non_collaborative: bool,
    pub context_type: String,
    pub context_id: i64,
    pub course_workflow_state: Option<String>,
}

pub async fn user_group_memberships(
    pool: &PgPool,
    user_ids: &[i64],
) -> Result<Vec<UserGroupRow>, Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT gm.user_id, gm.group_id, g.workflow_state AS group_workflow_state, \
                g.non_collaborative, g.context_type, g.context_id, \
                c.workflow_state AS course_workflow_state \
         FROM group_memberships gm \
         JOIN groups g ON g.id = gm.group_id \
         LEFT JOIN courses c ON g.context_type = 'Course' AND c.id = g.context_id \
         WHERE gm.user_id = ANY($1) AND gm.workflow_state = 'accepted' \
           AND g.workflow_state <> 'deleted' AND gm.id < 10000000000000",
    )
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// `user.observee_enrollments.pluck(:user_id)` — observers observing `user_id`.
pub async fn linked_observer_ids(pool: &PgPool, user_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM enrollments \
         WHERE type = 'ObserverEnrollment' AND associated_user_id = $1 \
           AND workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `user.observer_enrollments.active.where(course_id:).pluck(:associated_user_id)`.
pub async fn observed_student_ids_in_course(
    pool: &PgPool,
    user_id: i64,
    course_id: i64,
) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT associated_user_id FROM enrollments \
         WHERE type = 'ObserverEnrollment' AND user_id = $1 AND course_id = $2 \
           AND workflow_state = 'active' AND associated_user_id IS NOT NULL",
    )
    .bind(user_id)
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `user.enrollments.where(type: 'ObserverEnrollment').distinct.pluck(:associated_user_id)`.
pub async fn all_observed_student_ids(pool: &PgPool, user_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT associated_user_id FROM enrollments \
         WHERE type = 'ObserverEnrollment' AND user_id = $1 \
           AND workflow_state <> 'deleted' AND associated_user_id IS NOT NULL",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `user.associated_accounts` ids (from `user_account_associations`).
pub async fn user_associated_account_ids(pool: &PgPool, user_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT account_id FROM user_account_associations WHERE user_id = $1",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Active admin enrollments (Teacher/TA/Designer) user_ids in a course.
pub async fn course_active_admin_user_ids(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM enrollments \
         WHERE course_id = $1 AND workflow_state = 'active' \
           AND type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Active/invited current users in a course (`course.current_users.pluck(:id, :name)`).
pub async fn course_current_user_ids(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.user_id FROM enrollments e \
         JOIN courses c ON c.id = e.course_id \
         WHERE e.course_id = $1 \
           AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
           AND c.workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Course enrollments for all users in `course_ids` (used by `MessageableUser` calculator).
#[derive(Clone, Debug, FromRow)]
pub struct CourseEnrollmentRow {
    pub user_id: i64,
    pub course_id: i64,
    pub course_section_id: i64,
    #[sqlx(rename = "type")]
    pub kind: String,
    pub workflow_state: String,
    pub course_workflow_state: String,
    pub user_name: Option<String>,
    pub user_short_name: Option<String>,
    pub user_sortable_name: Option<String>,
    pub user_uuid: Option<String>,
    pub user_pronouns: Option<String>,
    pub user_avatar_image_url: Option<String>,
    pub user_avatar_image_source: Option<String>,
    pub user_avatar_state: Option<String>,
    pub user_workflow_state: String,
    pub user_updated_at: NaiveDateTime,
}

pub async fn enrollments_in_courses(
    pool: &PgPool,
    course_ids: &[i64],
    only_user_ids: Option<&[i64]>,
    strict_checks: bool,
    exclude_pending_temporary: bool,
) -> Result<Vec<CourseEnrollmentRow>, Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    let user_filter = if strict_checks {
        "u.workflow_state IN ('registered', 'pre_registered')"
    } else {
        "TRUE"
    };
    // Enrollment.pending_temporary_enrollment_exclusion_sql. Filter each
    // enrollment, since the same user may have a regular enrollment too.
    let temporary_filter = if exclude_pending_temporary {
        " AND (e.temporary_enrollment_source_user_id IS NULL OR EXISTS (
            SELECT 1 FROM enrollment_states es
            WHERE es.enrollment_id = e.id AND es.state = 'active'
        ))"
    } else {
        ""
    };
    let only_clause = if only_user_ids.is_some() {
        " AND e.user_id = ANY($2)"
    } else {
        ""
    };
    let sql = format!(
        "SELECT e.user_id, e.course_id, e.course_section_id, e.type, e.workflow_state, \
                c.workflow_state AS course_workflow_state, \
                u.name AS user_name, u.short_name AS user_short_name, \
                u.sortable_name AS user_sortable_name, u.uuid AS user_uuid, \
                u.pronouns AS user_pronouns, u.avatar_image_url AS user_avatar_image_url, \
                u.avatar_image_source AS user_avatar_image_source, \
                u.avatar_state AS user_avatar_state, u.workflow_state AS user_workflow_state, \
                u.updated_at AS user_updated_at \
         FROM enrollments e \
         JOIN courses c ON c.id = e.course_id \
         JOIN users u ON u.id = e.user_id \
         WHERE e.course_id = ANY($1) AND e.type <> 'StudentViewEnrollment' \
           AND e.workflow_state IN ('active', 'invited', 'creation_pending', 'completed') \
           AND c.workflow_state <> 'deleted' AND {user_filter}{only_clause}{temporary_filter} \
         ORDER BY (u.sortable_name COLLATE public.\"und-u-kn-true\"), u.id, e.id"
    );
    let mut q = sqlx::query_as::<_, CourseEnrollmentRow>(&sql).bind(course_ids);
    if let Some(uids) = only_user_ids {
        q = q.bind(uids);
    }
    q.fetch_all(pool).await
}

/// Group memberships for all users in `group_ids`.
#[derive(Clone, Debug, FromRow)]
pub struct GroupMemberRow {
    pub user_id: i64,
    pub group_id: i64,
    pub user_name: Option<String>,
    pub user_short_name: Option<String>,
    pub user_sortable_name: Option<String>,
    pub user_uuid: Option<String>,
    pub user_pronouns: Option<String>,
    pub user_avatar_image_url: Option<String>,
    pub user_avatar_image_source: Option<String>,
    pub user_avatar_state: Option<String>,
    pub user_workflow_state: String,
    pub user_updated_at: NaiveDateTime,
}

pub async fn members_in_groups(
    pool: &PgPool,
    group_ids: &[i64],
    only_user_ids: Option<&[i64]>,
    strict_checks: bool,
) -> Result<Vec<GroupMemberRow>, Error> {
    if group_ids.is_empty() {
        return Ok(vec![]);
    }
    let user_filter = if strict_checks {
        "u.workflow_state IN ('registered', 'pre_registered')"
    } else {
        "TRUE"
    };
    let only_clause = if only_user_ids.is_some() {
        " AND gm.user_id = ANY($2)"
    } else {
        ""
    };
    let sql = format!(
        "SELECT gm.user_id, gm.group_id, \
                u.name AS user_name, u.short_name AS user_short_name, \
                u.sortable_name AS user_sortable_name, u.uuid AS user_uuid, \
                u.pronouns AS user_pronouns, u.avatar_image_url AS user_avatar_image_url, \
                u.avatar_image_source AS user_avatar_image_source, \
                u.avatar_state AS user_avatar_state, u.workflow_state AS user_workflow_state, \
                u.updated_at AS user_updated_at \
         FROM group_memberships gm \
         JOIN users u ON u.id = gm.user_id \
         WHERE gm.group_id = ANY($1) AND gm.workflow_state = 'accepted' \
           AND {user_filter}{only_clause} \
         ORDER BY (u.sortable_name COLLATE public.\"und-u-kn-true\"), u.id"
    );
    let mut q = sqlx::query_as::<_, GroupMemberRow>(&sql).bind(group_ids);
    if let Some(uids) = only_user_ids {
        q = q.bind(uids);
    }
    q.fetch_all(pool).await
}

/// Users associated with `account_ids` (`visible_account_user_scope`).
pub async fn users_in_accounts(
    pool: &PgPool,
    account_ids: &[i64],
    only_user_ids: Option<&[i64]>,
    strict_checks: bool,
) -> Result<Vec<UserBrief>, Error> {
    if account_ids.is_empty() {
        return Ok(vec![]);
    }
    let user_filter = if strict_checks {
        "u.workflow_state IN ('registered', 'pre_registered')"
    } else {
        "TRUE"
    };
    let only_clause = if only_user_ids.is_some() {
        " AND u.id = ANY($2)"
    } else {
        ""
    };
    let sql = format!(
        "SELECT u.id, u.name, u.short_name, u.sortable_name, u.uuid, u.pronouns, \
                u.avatar_image_url, u.avatar_image_source, u.avatar_state, \
                u.workflow_state, u.updated_at \
         FROM users u \
         WHERE EXISTS ( \
           SELECT 1 FROM user_account_associations uaa \
           WHERE uaa.user_id = u.id AND uaa.account_id = ANY($1) \
         ) AND {user_filter}{only_clause} \
         ORDER BY (u.sortable_name COLLATE public.\"und-u-kn-true\"), u.id"
    );
    let mut q = sqlx::query_as::<_, UserBrief>(&sql).bind(account_ids);
    if let Some(uids) = only_user_ids {
        q = q.bind(uids);
    }
    q.fetch_all(pool).await
}

/// Active/pending-by-date user IDs in a course (`group.participating_users_in_context`).
pub async fn course_active_or_pending_user_ids(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<Vec<i64>, Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT e.user_id FROM enrollments e \
         JOIN enrollment_states st ON st.enrollment_id = e.id \
         WHERE e.course_id = $1 AND e.user_id = ANY($2) \
           AND e.workflow_state <> 'deleted' \
           AND st.restricted_access = false \
           AND st.state IN ('active', 'invited', 'pending_invited', 'pending_active')",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// Sort `(key_str, id)` pairs using Postgres's root ICU collation `public."und-u-kn-true"`.
/// Returns the original indices in sorted order.
pub async fn icu_sort_order(pool: &PgPool, keys: &[String]) -> Result<Vec<usize>, Error> {
    if keys.len() <= 1 {
        return Ok((0..keys.len()).collect());
    }
    let idxs: Vec<i64> = sqlx::query_scalar(
        "SELECT ord - 1 FROM unnest($1::text[]) WITH ORDINALITY AS t(val, ord) \
         ORDER BY (val COLLATE public.\"und-u-kn-true\"), ord",
    )
    .bind(keys)
    .fetch_all(pool)
    .await?;
    Ok(idxs.into_iter().map(|i| i as usize).collect())
}

/// Compare two strings with Postgres's `public."und-u-kn-true"` collation?
/// Better: sort `(sortable_name, id)` directly in SQL or compare via `icu_sort_order`.
/// `SearchController#all_courses` query.
pub async fn catalog_courses(
    pool: &PgPool,
    root_account_id: i64,
    search: Option<&str>,
    public_only: bool,
    open_enrollment_only: bool,
) -> Result<Vec<CatalogCourseRow>, Error> {
    let mut wheres = vec![
        "root_account_id = $1".to_string(),
        "indexed = true".to_string(),
        "workflow_state = 'available'".to_string(),
    ];
    if public_only {
        wheres.push("is_public = true".into());
    }
    if open_enrollment_only {
        wheres.push("open_enrollment = true".into());
    }
    let search_like = search.filter(|s| !s.trim().is_empty()).map(|s| {
        format!("%{}%", escape_like(&s.to_lowercase()))
    });
    let search_id: Option<i64> = search.and_then(|s| s.trim().parse::<i64>().ok());
    if search_like.is_some() {
        wheres.push(
            "(LOWER(COALESCE(name, '') || ' ' || COALESCE(sis_source_id, '') || ' ' || COALESCE(course_code, '')) LIKE $2 \
              OR ($3::int8 IS NOT NULL AND id = $3))"
                .into(),
        );
    }
    let sql = format!(
        "SELECT id, name, public_description, open_enrollment, self_enrollment, \
                self_enrollment_code, course_code, account_id, root_account_id, \
                enrollment_term_id, workflow_state, created_at, updated_at \
         FROM courses WHERE {} ORDER BY created_at ASC",
        wheres.join(" AND ")
    );
    let mut q = sqlx::query_as::<_, CatalogCourseRow>(&sql).bind(root_account_id);
    if let Some(pat) = search_like {
        q = q.bind(pat).bind(search_id);
    }
    q.fetch_all(pool).await
}

fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out
}

pub async fn update_progress_completion_and_job(
    conn: &mut PgConnection,
    id: i64,
    completion: f64,
    delayed_job_id: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), Error> {
    sqlx::query(
        "UPDATE progresses \
         SET completion = $2, delayed_job_id = COALESCE($3, delayed_job_id), updated_at = $4 \
         WHERE id = $1",
    )
    .bind(id)
    .bind(completion)
    .bind(delayed_job_id)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

/// One of `StreamItem#prepare_conversation`'s `latest_messages`.
#[derive(Clone, Debug, FromRow)]
pub struct StreamMessageRow {
    pub id: i64,
    pub created_at: Option<NaiveDateTime>,
    pub author_id: Option<i64>,
    pub body: Option<String>,
}

/// `conversation.conversation_messages.human.order(created_at: :desc).limit(n)`.
pub async fn latest_human_messages(pool: &PgPool, conversation_id: i64, limit: i64) -> Result<Vec<StreamMessageRow>, Error> {
    sqlx::query_as(
        "SELECT id, created_at, author_id, body FROM conversation_messages \
         WHERE conversation_id = $1 AND NOT generated ORDER BY created_at DESC, id DESC LIMIT $2",
    )
    .bind(conversation_id)
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// `conversation_message_participants.active.pluck(:user_id).sort`.
pub async fn active_message_participant_ids_sorted(pool: &PgPool, message_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT user_id FROM conversation_message_participants \
         WHERE conversation_message_id = $1 AND user_id IS NOT NULL \
           AND (workflow_state = 'active' OR workflow_state IS NULL) ORDER BY user_id",
    )
    .bind(message_id)
    .fetch_all(pool)
    .await
}

pub async fn conversation_by_id(pool: &PgPool, id: i64) -> Result<Option<ConversationRow>, Error> {
    sqlx::query_as(
        "SELECT id, private_hash, has_attachments, has_media_objects, tags, root_account_ids, subject, \
                context_type, context_id, updated_at FROM conversations WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `context.short_name`: a course's `course_code`, a group's or account's
/// `name`, a user's `short_name || name`.
pub async fn context_short_name(pool: &PgPool, context_type: &str, context_id: i64) -> Result<Option<String>, Error> {
    let sql = match context_type {
        "Course" => "SELECT course_code FROM courses WHERE id = $1",
        "Account" => "SELECT name FROM accounts WHERE id = $1",
        "User" => "SELECT COALESCE(short_name, name) FROM users WHERE id = $1",
        _ => "SELECT name FROM groups WHERE id = $1",
    };
    let v: Option<Option<String>> = sqlx::query_scalar(sql).bind(context_id).fetch_optional(pool).await?;
    Ok(v.flatten())
}

/// `ConversationMessage#exclude_pending_temporary_enrollment_recipients`:
/// user ids whose ONLY enrollments in `course_ids` are pending temporary enrollments.
pub async fn pending_only_temporary_enrollment_user_ids(
    pool: &PgPool,
    course_ids: &[i64],
    user_ids: &[i64],
) -> Result<Vec<i64>, Error> {
    if course_ids.is_empty() || user_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar(
        "SELECT DISTINCT e.user_id
         FROM enrollments e
         WHERE e.course_id = ANY($1)
           AND e.user_id = ANY($2)
           AND e.temporary_enrollment_source_user_id IS NOT NULL
           AND e.user_id NOT IN (
             SELECT e2.user_id
             FROM enrollments e2
             WHERE e2.course_id = ANY($1)
               AND e2.user_id = ANY($2)
               AND (
                 e2.temporary_enrollment_source_user_id IS NULL
                 OR EXISTS (
                   SELECT 1 FROM enrollment_states es
                   WHERE es.enrollment_id = e2.id AND es.state = 'active'
                 )
               )
           )",
    )
    .bind(course_ids)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// `StreamItem.generate_all(conversation, user_ids)`: upserts the item and
/// replaces the users' instances (`workflow_state` nil for conversations),
/// then `touch_all_skip_locked`s the users.
/// A conversation's stream item `data`, if it has one.
pub async fn conversation_stream_item_data(pool: &PgPool, conversation_id: i64) -> Result<Option<String>, Error> {
    sqlx::query_scalar("SELECT data FROM stream_items WHERE asset_type = 'Conversation' AND asset_id = $1")
        .bind(conversation_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

pub async fn upsert_conversation_stream_item(
    pool: &PgPool,
    conversation_id: i64,
    context: Option<(&str, i64)>,
    data_yaml: &str,
    user_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, conversation_id).await?;
    let local_yaml = scope.localize_yaml_ids(data_yaml);
    let (ct, cid) = context.map_or((None, None), |(t, i)| (Some(t), Some(i)));
    // `generate_or_update` regenerates an existing item before inserting, so
    // an update does not take a value from the id sequence.
    let updated: Option<i64> = sqlx::query_scalar(
        "UPDATE stream_items SET data = $2, updated_at = $3 \
         WHERE asset_type = 'Conversation' AND asset_id = $1 RETURNING id",
    )
    .bind(scope.stored(conversation_id)?)
    .bind(&local_yaml)
    .bind(now)
    .fetch_optional(&mut *scope.tx)
    .await?;
    let raw_stream_item_id: i64 = match updated {
        Some(id) => id,
        None => sqlx::query_scalar(
            "INSERT INTO stream_items \
             (asset_type, asset_id, context_type, context_id, data, created_at, updated_at) \
             VALUES ('Conversation', $1, $2, $3, $4, $5, $5) \
             ON CONFLICT (asset_type, asset_id) \
             DO UPDATE SET data = EXCLUDED.data, updated_at = EXCLUDED.updated_at \
             RETURNING id",
        )
        .bind(scope.stored(conversation_id)?)
        .bind(ct)
        .bind(scope.stored_opt(cid)?)
        .bind(&local_yaml)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await?,
    };
    let stream_item_id = scope.returned(raw_stream_item_id)?;
    scope.tx.commit().await?;

    let mut ids = user_ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    for (_, group) in crate::shards::group_by_shard(&ids) {
        let mut uscope = crate::shards::WriteScope::for_parent(pool, group[0]).await?;
        let local_stream_item_id = uscope.stored(stream_item_id)?;
        let local_cid = uscope.stored_opt(cid)?;
        let local_users = uscope.stored_slice(&group)?;
        sqlx::query("DELETE FROM stream_item_instances WHERE stream_item_id = $1 AND user_id = ANY($2)")
            .bind(local_stream_item_id)
            .bind(&local_users)
            .execute(&mut *uscope.tx)
            .await?;
        sqlx::query(
            "INSERT INTO stream_item_instances \
             (stream_item_id, user_id, hidden, workflow_state, context_type, context_id) \
             SELECT $1, u, false, NULL, $2, $3 FROM UNNEST($4::bigint[]) AS u",
        )
        .bind(local_stream_item_id)
        .bind(ct)
        .bind(local_cid)
        .bind(&local_users)
        .execute(&mut *uscope.tx)
        .await?;
        sqlx::query("UPDATE users SET updated_at = $2 WHERE id = ANY($1)")
            .bind(&local_users)
            .bind(now)
            .execute(&mut *uscope.tx)
            .await?;
        uscope.tx.commit().await?;
    }
    Ok(())
}

/// Whether `set_time_zone` leaves `Time.zone` at UTC: neither the user's
/// `time_zone` nor the root account's `default_time_zone` is set.
pub async fn request_zone_name(pool: &PgPool, user_id: i64, root_account_id: i64) -> Result<Option<String>, Error> {
    sqlx::query_scalar(
        "SELECT COALESCE((SELECT NULLIF(time_zone, '') FROM users WHERE id = $1), \
                         (SELECT NULLIF(default_time_zone, '') FROM accounts WHERE id = $2))",
    )
    .bind(user_id)
    .bind(root_account_id)
    .fetch_one(pool)
    .await
}

/// `conversation.update(context:)` after initiating a private response
/// without a context (so its private hash remains unscoped).
pub async fn change_reply_course(
    pool: &PgPool, id: i64, course: i64, now: NaiveDateTime,
) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE conversations SET context_type = 'Course', context_id = $2, updated_at = $3
                 WHERE id = $1 AND (context_type IS DISTINCT FROM 'Course' OR context_id IS DISTINCT FROM $2)")
        .bind(scope.stored(id)?).bind(scope.stored(course)?).bind(now).execute(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    Ok(())
}

#[derive(FromRow)]
pub struct InboxSettings {
    pub user_id: String,
    pub use_signature: Option<bool>,
    pub signature: Option<String>,
    pub out_of_office_first_date: Option<NaiveDateTime>,
    pub out_of_office_last_date: Option<NaiveDateTime>,
    pub out_of_office_subject: Option<String>,
    pub out_of_office_message: Option<String>,
}

/// InboxSettingsRepository uses string user IDs. A date selects just
/// participants whose out-of-office period includes the new message.
pub async fn inbox_settings(
    pool: &PgPool,
    root: i64,
    users: &[i64],
    date: Option<NaiveDateTime>,
) -> Result<Vec<InboxSettings>, Error> {
    let ids: Vec<_> = users.iter().map(ToString::to_string).collect();
    sqlx::query_as(
        "SELECT user_id, use_signature, signature, out_of_office_first_date,
                out_of_office_last_date, out_of_office_subject, out_of_office_message
         FROM inbox_settings WHERE root_account_id = $1 AND user_id = ANY($2)
           AND ($3::timestamp IS NULL OR (use_out_of_office AND $3 BETWEEN
                out_of_office_first_date AND out_of_office_last_date))"
    ).bind(root).bind(ids).bind(date).fetch_all(pool).await
}

/// The most recent automated response since the absence began.
pub async fn last_auto_response(
    pool: &PgPool, author: i64, recipient: i64, roots: &str, since: NaiveDateTime,
) -> Result<Option<(Option<String>,)>, Error> {
    sqlx::query_as(
        "SELECT cm.inbox_settings_ooo_hash FROM conversation_messages cm
         JOIN conversation_participants cp ON cp.conversation_id = cm.conversation_id
         WHERE cm.automated AND cm.author_id = $1 AND cp.user_id = $2
           AND cm.root_account_ids = $3 AND cm.created_at >= $4
         ORDER BY cm.created_at DESC LIMIT 1"
    ).bind(author).bind(recipient).bind(roots).bind(since).fetch_optional(pool).await
}
