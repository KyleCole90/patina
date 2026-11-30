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
pub async fn latest_announcements(pool: &PgPool, course_id: i64) -> Result<Vec<FeedAnnouncement>, sqlx::Error> {
    sqlx::query_as(
        "SELECT t.id, t.title, t.message, t.user_id, u.name AS author_name, (u.id IS NOT NULL) AS author_exists,
                t.is_section_specific, t.unlock_at, t.lock_at, t.created_at, t.updated_at
         FROM public.discussion_topics t LEFT JOIN public.users u ON u.id = t.user_id
         WHERE t.context_type = 'Course' AND t.context_id = $1 AND t.type = 'Announcement'
           AND t.workflow_state = 'active'
         ORDER BY COALESCE(t.unlock_at, t.delayed_post_at, t.posted_at, t.created_at) DESC, t.created_at DESC, t.id DESC
         LIMIT 15",
    )
    .bind(course_id)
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
    let mut tx = pool.begin().await?;
    let root: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM public.folders WHERE context_type = 'User' AND context_id = $1 AND parent_folder_id IS NULL
           AND workflow_state <> 'deleted' ORDER BY id LIMIT 1",
    )
    .bind(m.user_id)
    .fetch_optional(&mut *tx)
    .await?;
    let root = match root {
        Some(id) => id,
        None => {
            sqlx::query_scalar(
                "INSERT INTO public.folders (name, full_name, context_type, context_id, workflow_state, root_account_id, created_at, updated_at)
                 VALUES ('my files', 'my files', 'User', $1, 'visible', $2, $3, $3) RETURNING id",
            )
            .bind(m.user_id)
            .bind(m.root_account_id)
            .bind(m.now)
            .fetch_one(&mut *tx)
            .await?
        }
    };
    let media: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM public.folders WHERE context_type = 'User' AND context_id = $1 AND unique_type = 'media'
           AND workflow_state <> 'deleted' ORDER BY id LIMIT 1",
    )
    .bind(m.user_id)
    .fetch_optional(&mut *tx)
    .await?;
    let media = match media {
        Some(id) => id,
        None => {
            sqlx::query_scalar(
                "INSERT INTO public.folders (name, full_name, context_type, context_id, parent_folder_id, workflow_state,
                                             position, unique_type, root_account_id, created_at, updated_at)
                 VALUES ('Uploaded Media', 'my files/Uploaded Media', 'User', $1, $2, 'hidden',
                         (SELECT COALESCE(MAX(position), 0) + 1 FROM public.folders WHERE parent_folder_id = $2),
                         'media', $3, $4, $4) RETURNING id",
            )
            .bind(m.user_id)
            .bind(root)
            .bind(m.root_account_id)
            .bind(m.now)
            .fetch_one(&mut *tx)
            .await?
        }
    };
    let attachment_id: i64 = sqlx::query_scalar(
        "INSERT INTO public.attachments (context_type, context_id, folder_id, content_type, filename, uuid, display_name,
                                         workflow_state, locked, file_state, position, namespace, media_entry_id,
                                         modified_at, root_account_id, category, visibility_level,
                                         only_visible_to_overrides, created_at, updated_at)
         VALUES ('User', $1, $2, $3, $4, $5, $4, 'pending_upload', false, 'hidden', 1, $6, $7, $8, $9, 'uncategorized',
                 'inherit', false, $8, $8) RETURNING id",
    )
    .bind(m.user_id)
    .bind(media)
    .bind(m.media_type)
    .bind(m.title)
    .bind(m.attachment_uuid)
    .bind(format!("account_{}", m.root_account_id))
    .bind(m.media_id)
    .bind(m.now)
    .bind(m.root_account_id)
    .fetch_one(&mut *tx)
    .await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO public.media_objects (user_id, context_id, context_type, workflow_state, title, media_id, media_type,
                                           root_account_id, created_at, updated_at, attachment_id, viewer_restrictions)
         VALUES ($1, $1, 'User', 'active', $2, $3, $4, $5, $6, $6, $7, $8::jsonb) RETURNING id",
    )
    .bind(m.user_id)
    .bind(m.title)
    .bind(m.media_id)
    .bind(m.media_type)
    .bind(m.root_account_id)
    .bind(m.now)
    .bind(attachment_id)
    .bind(m.viewer_restrictions)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok((id, attachment_id))
}
