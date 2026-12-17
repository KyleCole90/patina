//! `AnnouncementsController#public_feed`: the enrollment behind a feed code
//! and the course's latest published announcements.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

#[derive(Debug, Clone, FromRow)]
pub struct FeedEnrollment {
    pub user_id: i64,
    pub course_id: i64,
    pub course_name: Option<String>,
    pub course_workflow_state: String,
}

/// `Enrollment.where(uuid:).first` with its course.
pub async fn enrollment_by_uuid(pool: &PgPool, uuid: &str) -> Result<Option<FeedEnrollment>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.user_id, e.course_id, c.name AS course_name, c.workflow_state AS course_workflow_state
         FROM public.enrollments e JOIN public.courses c ON c.id = e.course_id
         WHERE e.uuid = $1 LIMIT 1",
    )
    .bind(uuid)
    .fetch_optional(pool)
    .await
}

#[derive(Debug, Clone, FromRow)]
pub struct FeedAnnouncement {
    pub id: i64,
    pub title: Option<String>,
    pub message: Option<String>,
    pub user_id: Option<i64>,
    pub author_name: Option<String>,
    pub author_exists: bool,
    pub is_section_specific: Option<bool>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

/// `@context.announcements.published.by_posted_at.limit(15)`.
pub async fn latest_announcements(pool: &PgPool, kind: &str, id: i64) -> Result<Vec<FeedAnnouncement>, sqlx::Error> {
    sqlx::query_as(
        "SELECT t.id, t.title, t.message, t.user_id, u.name AS author_name, (u.id IS NOT NULL) AS author_exists,
                t.is_section_specific, t.unlock_at, t.lock_at, t.created_at, t.updated_at
         FROM public.discussion_topics t LEFT JOIN public.users u ON u.id = t.user_id
         WHERE t.context_type = $2 AND t.context_id = $1 AND t.type = 'Announcement'
           AND t.workflow_state = 'active'
         ORDER BY COALESCE(t.unlock_at, t.delayed_post_at, t.posted_at, t.created_at) DESC, t.created_at DESC, t.id DESC
         LIMIT 15",
    )
    .bind(id)
    .bind(kind)
    .fetch_all(pool)
    .await
}

/// `PluginSetting.find_by_name(name)`: `(id, settings, disabled)`.
pub async fn plugin_setting_row(
    pool: &PgPool,
    name: &str,
) -> Result<Option<(i64, Option<String>, Option<bool>)>, sqlx::Error> {
    sqlx::query_as("SELECT id, settings, disabled FROM public.plugin_settings WHERE name = $1 LIMIT 1")
        .bind(name)
        .fetch_optional(pool)
        .await
}

#[derive(Debug, Clone, FromRow)]
pub struct PluginSettingFullRow {
    pub id: i64,
    pub name: Option<String>,
    pub settings: Option<String>,
    pub disabled: Option<bool>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
}

pub async fn plugin_setting_full(
    pool: &PgPool,
    name: &str,
) -> Result<Option<PluginSettingFullRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, settings, disabled, created_at, updated_at
         FROM public.plugin_settings WHERE name = $1 LIMIT 1",
    )
    .bind(name)
    .fetch_optional(pool)
    .await
}

pub async fn upsert_plugin_setting(
    pool: &PgPool,
    existing_id: Option<i64>,
    name: &str,
    settings: Option<&str>,
    disabled: bool,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    if let Some(id) = existing_id {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, existing_id.unwrap_or(0)).await?; let __r = sqlx::query(
            "UPDATE plugin_settings
             SET settings = $2, disabled = $3, updated_at = $4
             WHERE id = $1",
        )
        .bind(id)
        .bind(settings)
        .bind(disabled)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
        Ok(id)
    } else {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, existing_id.unwrap_or(0)).await?; let __r = sqlx::query_scalar(
            "INSERT INTO plugin_settings (name, settings, disabled, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $4)
             RETURNING id",
        )
        .bind(name)
        .bind(settings)
        .bind(disabled)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await?; scope.tx.commit().await?; Ok(__r) }
    }
}

/// Whether `media_objects#create_media_object` would find an existing
/// object or attachment for this media id (the port only creates new ones),
/// or the user's media folder holds attachments (`handle_duplicates`, positions).
pub async fn media_object_blocked(pool: &PgPool, user_id: i64, media_id: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.media_objects WHERE media_id = $2)
             OR EXISTS (SELECT 1 FROM public.attachments WHERE media_entry_id = $2)
             OR EXISTS (SELECT 1 FROM public.attachments a JOIN public.folders f ON f.id = a.folder_id
                        WHERE f.context_type = 'User' AND f.context_id = $1 AND f.unique_type = 'media')
             OR EXISTS (SELECT 1 FROM public.folders WHERE context_type = 'User' AND context_id = $1
                        AND parent_folder_id IS NULL AND (name <> 'my files' OR workflow_state = 'deleted'))
             OR EXISTS (SELECT 1 FROM public.folders f JOIN public.folders p ON p.id = f.parent_folder_id
                        WHERE f.context_type = 'User' AND f.context_id = $1 AND p.parent_folder_id IS NULL
                          AND f.name = 'Uploaded Media' AND f.unique_type IS DISTINCT FROM 'media')",
    )
    .bind(user_id)
    .bind(media_id)
    .fetch_one(pool)
    .await
}

pub struct NewMediaObject<'a> {
    pub user_id: i64,
    pub root_account_id: i64,
    pub media_id: &'a str,
    pub media_type: &'a str,
    pub title: &'a str,
    pub attachment_uuid: &'a str,
    pub viewer_restrictions: &'a str,
    pub now: NaiveDateTime,
}

/// `MediaObject.create` in a user's context with its `create_attachment`:
/// the user's root folder and `Folder.media_folder` when missing, the hidden
/// pending attachment, and the object. Returns `(media_object_id, attachment_id)`.
pub async fn create_user_media_object(pool: &PgPool, m: &NewMediaObject<'_>) -> Result<(i64, i64), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, m.user_id).await?;
    let local_user_id = scope.stored(m.user_id)?;
    let local_root_account_id = scope.stored(m.root_account_id)?;
    let root: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM folders WHERE context_type = 'User' AND context_id = $1 AND parent_folder_id IS NULL
           AND workflow_state <> 'deleted' ORDER BY id LIMIT 1",
    )
    .bind(local_user_id)
    .fetch_optional(&mut *scope.tx)
    .await?;
    let root = match root {
        Some(id) => id,
        None => {
            sqlx::query_scalar(
                "INSERT INTO folders (name, full_name, context_type, context_id, workflow_state, root_account_id, created_at, updated_at)
                 VALUES ('my files', 'my files', 'User', $1, 'visible', $2, $3, $3) RETURNING id",
            )
            .bind(local_user_id)
            .bind(local_root_account_id)
            .bind(m.now)
            .fetch_one(&mut *scope.tx)
            .await?
        }
    };
    let media: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM folders WHERE context_type = 'User' AND context_id = $1 AND unique_type = 'media'
           AND workflow_state <> 'deleted' ORDER BY id LIMIT 1",
    )
    .bind(local_user_id)
    .fetch_optional(&mut *scope.tx)
    .await?;
    let media = match media {
        Some(id) => id,
        None => {
            sqlx::query_scalar(
                "INSERT INTO folders (name, full_name, context_type, context_id, parent_folder_id, workflow_state,
                                             position, unique_type, root_account_id, created_at, updated_at)
                 VALUES ('Uploaded Media', 'my files/Uploaded Media', 'User', $1, $2, 'hidden',
                         (SELECT COALESCE(MAX(position), 0) + 1 FROM folders WHERE parent_folder_id = $2),
                         'media', $3, $4, $4) RETURNING id",
            )
            .bind(local_user_id)
            .bind(root)
            .bind(local_root_account_id)
            .bind(m.now)
            .fetch_one(&mut *scope.tx)
            .await?
        }
    };
    let attachment_id: i64 = sqlx::query_scalar(
        "INSERT INTO attachments (context_type, context_id, folder_id, content_type, filename, uuid, display_name,
                                         workflow_state, locked, file_state, position, namespace, media_entry_id,
                                         modified_at, root_account_id, category, visibility_level,
                                         only_visible_to_overrides, created_at, updated_at)
         VALUES ('User', $1, $2, $3, $4, $5, $4, 'pending_upload', false, 'hidden', 1, $6, $7, $8, $9, 'uncategorized',
                 'inherit', false, $8, $8) RETURNING id",
    )
    .bind(local_user_id)
    .bind(media)
    .bind(m.media_type)
    .bind(m.title)
    .bind(m.attachment_uuid)
    .bind(format!("account_{}", m.root_account_id))
    .bind(m.media_id)
    .bind(m.now)
    .bind(local_root_account_id)
    .fetch_one(&mut *scope.tx)
    .await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO media_objects (user_id, context_id, context_type, workflow_state, title, media_id, media_type,
                                           root_account_id, created_at, updated_at, attachment_id, viewer_restrictions)
         VALUES ($1, $1, 'User', 'active', $2, $3, $4, $5, $6, $6, $7, $8::jsonb) RETURNING id",
    )
    .bind(local_user_id)
    .bind(m.title)
    .bind(m.media_id)
    .bind(m.media_type)
    .bind(local_root_account_id)
    .bind(m.now)
    .bind(attachment_id)
    .bind(m.viewer_restrictions)
    .fetch_one(&mut *scope.tx)
    .await?;
    let ret_id = scope.returned(id)?;
    let ret_att_id = scope.returned(attachment_id)?;
    scope.tx.commit().await?;
    Ok((ret_id, ret_att_id))
}

#[derive(Debug, Clone, FromRow)]
pub struct FeedGroup {
    pub id: i64,
    pub name: Option<String>,
    pub context_type: String,
    pub context_id: i64,
    pub workflow_state: String,
    pub non_collaborative: bool,
    pub wiki_id: Option<i64>,
    pub parent_label: Option<String>,
}

/// `Group.where(uuid:).first` with parent context label (`course_code || name` or account `name`).
pub async fn group_by_uuid(pool: &PgPool, uuid: &str) -> Result<Option<FeedGroup>, sqlx::Error> {
    sqlx::query_as(
        "SELECT g.id, g.name, g.context_type, g.context_id, g.workflow_state, g.non_collaborative, g.wiki_id,
                CASE
                    WHEN g.context_type = 'Course' THEN COALESCE(NULLIF(c.course_code, ''), c.name)
                    WHEN g.context_type = 'Account' THEN a.name
                    ELSE NULL
                END AS parent_label
         FROM public.groups g
         LEFT JOIN public.courses c ON g.context_type = 'Course' AND c.id = g.context_id
         LEFT JOIN public.accounts a ON g.context_type = 'Account' AND a.id = g.context_id
         WHERE g.uuid = $1 LIMIT 1",
    )
    .bind(uuid)
    .fetch_optional(pool)
    .await
}

/// `GroupMembership.active.where(uuid:).first` with its group and user_id.
pub async fn group_by_membership_uuid(
    pool: &PgPool,
    uuid: &str,
) -> Result<Option<(FeedGroup, i64)>, sqlx::Error> {
    let row: Option<(i64, Option<String>, String, i64, String, bool, Option<i64>, Option<String>, i64)> =
        sqlx::query_as(
            "SELECT g.id, g.name, g.context_type, g.context_id, g.workflow_state, g.non_collaborative, g.wiki_id,
                    CASE
                        WHEN g.context_type = 'Course' THEN COALESCE(NULLIF(c.course_code, ''), c.name)
                        WHEN g.context_type = 'Account' THEN a.name
                        ELSE NULL
                    END AS parent_label,
                    gm.user_id
             FROM public.group_memberships gm
             JOIN public.groups g ON g.id = gm.group_id
             LEFT JOIN public.courses c ON g.context_type = 'Course' AND c.id = g.context_id
             LEFT JOIN public.accounts a ON g.context_type = 'Account' AND a.id = g.context_id
             WHERE gm.uuid = $1 AND gm.workflow_state <> 'deleted' LIMIT 1",
        )
        .bind(uuid)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|(id, name, context_type, context_id, workflow_state, non_collaborative, wiki_id, parent_label, uid)| {
        (
            FeedGroup {
                id,
                name,
                context_type,
                context_id,
                workflow_state,
                non_collaborative,
                wiki_id,
                parent_label,
            },
            uid,
        )
    }))
}

#[derive(Debug, Clone, FromRow)]
pub struct FeedCalEvent {
    pub id: i64,
    pub title: Option<String>,
    pub description: Option<String>,
    pub start_at: Option<NaiveDateTime>,
    pub end_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

pub async fn feed_calendar_events(
    pool: &PgPool,
    kind: &str,
    context_id: i64,
) -> Result<Vec<FeedCalEvent>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, title, description, start_at, end_at, created_at, updated_at
         FROM public.calendar_events
         WHERE context_type = $2 AND context_id = $1 AND workflow_state = 'active'
         ORDER BY id ASC",
    )
    .bind(context_id)
    .bind(kind)
    .fetch_all(pool)
    .await
}

#[derive(Debug, Clone, FromRow)]
pub struct FeedGroupTopic {
    pub id: i64,
    pub title: Option<String>,
    pub message: Option<String>,
    pub kind: Option<String>,
    pub author_name: Option<String>,
    pub author_exists: bool,
    pub root_topic_id: Option<i64>,
    pub locked: Option<bool>,
    pub lock_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub delayed_post_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

pub async fn group_feed_discussion_topics(
    pool: &PgPool,
    group_id: i64,
) -> Result<Vec<FeedGroupTopic>, sqlx::Error> {
    sqlx::query_as(
        "SELECT t.id, t.title, t.message, t.type AS kind, u.name AS author_name,
                (u.id IS NOT NULL) AS author_exists, t.root_topic_id, t.locked,
                t.lock_at, t.unlock_at, t.delayed_post_at, t.created_at, t.updated_at
         FROM public.discussion_topics t
         LEFT JOIN public.users u ON u.id = t.user_id
         WHERE t.context_type = 'Group' AND t.context_id = $1 AND t.workflow_state = 'active'
         ORDER BY t.id ASC",
    )
    .bind(group_id)
    .fetch_all(pool)
    .await
}

#[derive(Debug, Clone, FromRow)]
pub struct FeedWikiPage {
    pub assignment_id: Option<i64>,
    pub only_visible_to_overrides: bool,
    pub id: i64,
    pub title: Option<String>,
    pub body: Option<String>,
    pub url: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

pub async fn feed_wiki_pages(
    pool: &PgPool,
    wiki_id: i64,
) -> Result<Vec<FeedWikiPage>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, title, body, url, created_at, updated_at, assignment_id, COALESCE(only_visible_to_overrides, false) AS only_visible_to_overrides
         FROM public.wiki_pages
         WHERE wiki_id = $1 AND workflow_state = 'active'
         ORDER BY id ASC",
    )
    .bind(wiki_id)
    .fetch_all(pool)
    .await
}

#[derive(Debug, Clone, FromRow)]
pub struct FeedUser {
    pub id: i64,
    pub time_zone: Option<String>,
}

pub async fn user_by_uuid(pool: &PgPool, uuid: &str) -> Result<Option<FeedUser>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, time_zone FROM public.users
         WHERE uuid = $1 AND workflow_state <> 'deleted' LIMIT 1",
    )
    .bind(uuid)
    .fetch_optional(pool)
    .await
}

#[derive(Debug, Clone, FromRow)]
pub struct FeedConvParticipant {
    pub conversation_id: i64,
    pub tags: Option<String>,
}

pub async fn user_feed_conversations(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<FeedConvParticipant>, sqlx::Error> {
    sqlx::query_as(
        "SELECT conversation_id, tags
         FROM public.conversation_participants
         WHERE user_id = $1
         ORDER BY id ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

#[derive(Debug, Clone, FromRow)]
pub struct FeedConvMessage {
    pub id: i64,
    pub conversation_id: i64,
    pub body: Option<String>,
    pub author_name: Option<String>,
    pub has_attachments: bool,
    pub created_at: NaiveDateTime,
}

pub async fn user_feed_conversation_messages(
    pool: &PgPool,
    user_id: i64,
    conversation_ids: &[i64],
) -> Result<Vec<FeedConvMessage>, sqlx::Error> {
    if conversation_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT cm.id, cm.conversation_id, cm.body, u.name AS author_name,
                COALESCE(cm.has_attachments, false) AS has_attachments, cm.created_at
         FROM public.conversation_messages cm
         JOIN public.conversation_message_participants cmp
           ON cmp.conversation_message_id = cm.id AND cmp.user_id = $1
         LEFT JOIN public.users u ON u.id = cm.author_id
         WHERE cm.conversation_id = ANY($2)
           AND NOT COALESCE(cm.generated, false)
           AND (cmp.workflow_state <> 'deleted' OR cmp.workflow_state IS NULL)
         ORDER BY cm.created_at DESC, cm.id DESC",
    )
    .bind(user_id)
    .bind(conversation_ids)
    .fetch_all(pool)
    .await
}

/// Other participants' names per conversation_id (excluding `user_id`).
pub async fn conversation_other_participant_names(
    pool: &PgPool,
    user_id: i64,
    conversation_ids: &[i64],
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if conversation_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT cp.conversation_id, u.name
         FROM public.conversation_participants cp
         JOIN public.users u ON u.id = cp.user_id
         WHERE cp.conversation_id = ANY($2) AND cp.user_id <> $1
         ORDER BY cp.conversation_id ASC, cp.id ASC",
    )
    .bind(user_id)
    .bind(conversation_ids)
    .fetch_all(pool)
    .await
}

/// Course and group names accessible to `user_id` for `feed_context_content`.
pub async fn user_feed_context_names(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    group_ids: &[i64],
) -> Result<(Vec<(i64, String)>, Vec<(i64, String)>), sqlx::Error> {
    let courses: Vec<(i64, String)> = if course_ids.is_empty() {
        Vec::new()
    } else {
        sqlx::query_as(
            "SELECT DISTINCT c.id, COALESCE(c.name, '')
             FROM public.courses c
             JOIN public.enrollments e ON e.course_id = c.id
             WHERE e.user_id = $1 AND c.id = ANY($2)
               AND e.workflow_state IN ('active', 'invited', 'creation_pending', 'completed')
               AND c.workflow_state <> 'deleted'",
        )
        .bind(user_id)
        .bind(course_ids)
        .fetch_all(pool)
        .await?
    };
    let groups: Vec<(i64, String)> = if group_ids.is_empty() {
        Vec::new()
    } else {
        sqlx::query_as(
            "SELECT DISTINCT g.id, COALESCE(g.name, '')
             FROM public.groups g
             JOIN public.group_memberships gm ON gm.group_id = g.id
             WHERE gm.user_id = $1 AND g.id = ANY($2)
               AND gm.workflow_state = 'accepted'
               AND g.workflow_state = 'available'",
        )
        .bind(user_id)
        .bind(group_ids)
        .fetch_all(pool)
        .await?
    };
    Ok((courses, groups))
}

// --- Wave 16 Batch 3: courses, forums, topics, and users Atom public feeds ---

#[derive(Debug, Clone, FromRow)]
pub struct FeedGroupMembership {
    pub user_id: i64,
    pub group_id: i64,
    pub group_name: Option<String>,
    pub group_workflow_state: String,
}

pub async fn group_membership_by_uuid(
    pool: &PgPool,
    uuid: &str,
) -> Result<Option<FeedGroupMembership>, sqlx::Error> {
    sqlx::query_as(
        "SELECT gm.user_id, gm.group_id, g.name AS group_name, g.workflow_state AS group_workflow_state
         FROM public.group_memberships gm
         JOIN public.groups g ON g.id = gm.group_id
         WHERE gm.uuid = $1 AND gm.workflow_state = 'accepted' LIMIT 1",
    )
    .bind(uuid)
    .fetch_optional(pool)
    .await
}

#[derive(Debug, Clone, FromRow)]
pub struct FeedUserRow {
    pub id: i64,
    pub name: Option<String>,
}

pub async fn user_by_feed_uuid(pool: &PgPool, uuid: &str) -> Result<Option<FeedUserRow>, sqlx::Error> {
    sqlx::query_as("SELECT u.id, u.name FROM public.users u WHERE u.uuid = $1 LIMIT 1")
        .bind(uuid)
        .fetch_optional(pool)
        .await
}

#[derive(Debug, Clone, FromRow)]
pub struct FeedTopicRow {
    pub id: i64,
    pub title: Option<String>,
    pub message: Option<String>,
    pub author_name: Option<String>,
    pub author_exists: bool,
    pub is_announcement: bool,
    pub is_section_specific: Option<bool>,
    pub assignment_id: Option<i64>,
    pub require_initial_post: Option<bool>,
    pub podcast_enabled: Option<bool>,
    pub podcast_has_student_posts: Option<bool>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    /// `Course#discussion_topics` orders by `position DESC, created_at DESC`.
    pub position: Option<i32>,
}

/// DiscussionTopic.visible_to_students_in_course_with_da takes the
/// graded and ungraded IDs through `ActiveRecord::Relation#union`:
/// `unscoped.where("id IN (... UNION ALL ...)")`. The user feed iterates
/// that relation directly, so rows come in the outer scan's order.
pub async fn student_topic_order(pool: &PgPool, visible_ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT discussion_topics.id FROM public.discussion_topics WHERE discussion_topics.id IN (
           (SELECT id FROM public.discussion_topics WHERE id = ANY($1) AND assignment_id IS NOT NULL)
           UNION ALL
           (SELECT id FROM public.discussion_topics WHERE id = ANY($1) AND assignment_id IS NULL))"
    )
    .bind(visible_ids)
    .fetch_all(pool)
    .await
}

pub async fn context_feed_topics(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    only_published: bool,
) -> Result<Vec<FeedTopicRow>, sqlx::Error> {
    let ws = if only_published { "t.workflow_state = 'active'" } else { "t.workflow_state <> 'deleted'" };
    sqlx::query_as(&format!(
        "SELECT t.id, t.title, t.message, u.name AS author_name, (u.id IS NOT NULL) AS author_exists,
                COALESCE(t.type = 'Announcement', false) AS is_announcement, t.is_section_specific,
                t.assignment_id, t.require_initial_post, t.podcast_enabled, t.podcast_has_student_posts, t.unlock_at, t.lock_at, t.created_at, t.updated_at, t.position
         FROM public.discussion_topics t LEFT JOIN public.users u ON u.id = t.user_id
         WHERE t.context_type = $1 AND t.context_id = $2 AND {ws}
         ORDER BY t.updated_at ASC, t.id ASC"
    ))
    .bind(context_type)
    .bind(context_id)
    .fetch_all(pool)
    .await
}

#[derive(Debug, Clone, FromRow)]
pub struct FeedEntryRow {
    pub course_admin: bool,
    pub id: i64,
    pub discussion_topic_id: i64,
    pub user_id: Option<i64>,
    pub topic_title: Option<String>,
    pub parent_id: Option<i64>,
    pub message: Option<String>,
    pub author_name: Option<String>,
    pub author_exists: bool,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

pub async fn context_feed_entries(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    topic_id: Option<i64>,
) -> Result<Vec<FeedEntryRow>, sqlx::Error> {
    if let Some(tid) = topic_id {
        sqlx::query_as(
            "SELECT de.id, de.discussion_topic_id, de.user_id,
                    EXISTS (SELECT 1 FROM public.enrollments e WHERE e.user_id = de.user_id AND e.course_id = dt.context_id
                            AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')) AS course_admin, dt.title AS topic_title, de.parent_id, de.message,
                    u.name AS author_name, (u.id IS NOT NULL) AS author_exists, de.created_at, de.updated_at
             FROM public.discussion_entries de
             JOIN public.discussion_topics dt ON dt.id = de.discussion_topic_id
             LEFT JOIN public.users u ON u.id = de.user_id
             WHERE dt.context_type = $1 AND dt.context_id = $2 AND de.discussion_topic_id = $3
               AND de.workflow_state = 'active'
             ORDER BY de.updated_at ASC, de.id ASC",
        )
        .bind(context_type)
        .bind(context_id)
        .bind(tid)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT de.id, de.discussion_topic_id, de.user_id,
                    EXISTS (SELECT 1 FROM public.enrollments e WHERE e.user_id = de.user_id AND e.course_id = dt.context_id
                            AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')) AS course_admin, dt.title AS topic_title, de.parent_id, de.message,
                    u.name AS author_name, (u.id IS NOT NULL) AS author_exists, de.created_at, de.updated_at
             FROM public.discussion_entries de
             JOIN public.discussion_topics dt ON dt.id = de.discussion_topic_id
             LEFT JOIN public.users u ON u.id = de.user_id
             WHERE dt.context_type = $1 AND dt.context_id = $2
               AND de.workflow_state = 'active'
             ORDER BY de.updated_at ASC, de.id ASC",
        )
        .bind(context_type)
        .bind(context_id)
        .fetch_all(pool)
        .await
    }
}

#[derive(Debug, Clone, FromRow)]
pub struct FeedAssignment {
    pub id: i64,
    pub title: Option<String>,
    pub description: Option<String>,
    pub due_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

pub async fn feed_assignments(pool: &PgPool, course_id: i64) -> Result<Vec<FeedAssignment>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, title, description, due_at, created_at, updated_at FROM public.assignments
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state = 'published'
         ORDER BY created_at, id",
    ).bind(course_id).fetch_all(pool).await
}

pub async fn user_feed_courses(pool: &PgPool, user_id: i64) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT DISTINCT c.id, COALESCE(c.name, '')
         FROM public.courses c
         JOIN public.enrollments e ON e.course_id = c.id
         WHERE e.user_id = $1 AND e.workflow_state = 'active' AND c.workflow_state = 'available'
         ORDER BY c.id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn feed_context_by_uuid(pool: &PgPool, course: bool, uuid: &str) -> Result<Option<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(if course {
        "SELECT id, name FROM public.courses WHERE uuid = $1 ORDER BY id LIMIT 1"
    } else {
        "SELECT id, name FROM public.accounts WHERE uuid = $1 ORDER BY id LIMIT 1"
    }).bind(uuid).fetch_optional(pool).await
}
