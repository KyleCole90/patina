//! Attachment lookups for `UserContent::FilesHandler` (`api_user_content`).

use sqlx::{FromRow, PgPool};

#[derive(Clone, Debug, FromRow)]
pub struct FileRow {
    pub id: i64,
    pub uuid: Option<String>,
    pub context_type: String,
    pub context_id: i64,
    pub file_state: String,
    pub content_type: Option<String>,
    pub replacement_attachment_id: Option<i64>,
    pub root_account_id: Option<i64>,
    pub folder_id: Option<i64>,
    pub display_name: Option<String>,
    pub filename: Option<String>,
}

const COLS: &str = "id, uuid, context_type, context_id, file_state, content_type, \
    replacement_attachment_id, root_account_id, folder_id, display_name, filename";

/// `Attachment.find_by(id:)`.
pub async fn find(pool: &PgPool, id: i64) -> Result<Option<FileRow>, sqlx::Error> {
    sqlx::query_as::<_, FileRow>(&format!("SELECT {COLS} FROM public.attachments WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `context.attachments.where(id:, file_state: %w[available hidden]).first`.
pub async fn find_live_in_context(
    pool: &PgPool,
    ctx_type: &str,
    ctx_id: i64,
    id: i64,
) -> Result<Option<FileRow>, sqlx::Error> {
    sqlx::query_as::<_, FileRow>(&format!(
        "SELECT {COLS} FROM public.attachments
         WHERE id = $1 AND context_type = $2 AND context_id = $3
           AND file_state IN ('available', 'hidden')"
    ))
    .bind(id)
    .bind(ctx_type)
    .bind(ctx_id)
    .fetch_optional(pool)
    .await
}

/// `folder.full_name` for an attachment's folder.
pub async fn folder_full_name(pool: &PgPool, folder_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar::<_, Option<String>>("SELECT full_name FROM public.folders WHERE id = $1")
        .bind(folder_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

/// Active folders named `name` under `parent` (`None` = the context's root folders).
pub async fn active_folders_named(
    pool: &PgPool,
    ctx_type: &str,
    ctx_id: i64,
    parent: Option<i64>,
    name: &str,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar::<_, i64>(
        "SELECT id FROM public.folders
         WHERE context_type = $1 AND context_id = $2 AND workflow_state <> 'deleted'
           AND parent_folder_id IS NOT DISTINCT FROM $3 AND name = $4",
    )
    .bind(ctx_type)
    .bind(ctx_id)
    .bind(parent)
    .bind(name)
    .fetch_all(pool)
    .await
}

/// `folder.visible_file_attachments`.
pub async fn visible_files_in_folder(pool: &PgPool, folder_id: i64) -> Result<Vec<FileRow>, sqlx::Error> {
    sqlx::query_as::<_, FileRow>(&format!(
        "SELECT {COLS} FROM public.attachments
         WHERE folder_id = $1 AND file_state IN ('available', 'public')"
    ))
    .bind(folder_id)
    .fetch_all(pool)
    .await
}

/// `Course#is_public_to_auth_users?` (a boolean `add_setting`, stored in the
/// YAML `settings` column as `:is_public_to_auth_users: true`).
pub async fn course_public_to_auth_users(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar::<_, Option<String>>("SELECT settings FROM public.courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
        .map(|v| {
            v.flatten()
                .is_some_and(|s| s.lines().any(|l| l.trim() == ":is_public_to_auth_users: true"))
        })
}

/// `context_type.classify.constantize.find_by(id:)` for `Course`, `Group`,
/// `Account` or `User`.
pub async fn context_exists(pool: &PgPool, class: &str, id: i64) -> Result<bool, sqlx::Error> {
    let sql = match class {
        "Course" => "SELECT EXISTS (SELECT 1 FROM public.courses WHERE id = $1)",
        "Group" => "SELECT EXISTS (SELECT 1 FROM public.groups WHERE id = $1)",
        "Account" => "SELECT EXISTS (SELECT 1 FROM public.accounts WHERE id = $1)",
        _ => "SELECT EXISTS (SELECT 1 FROM public.users WHERE id = $1)",
    };
    sqlx::query_scalar::<_, bool>(sql).bind(id).fetch_one(pool).await
}

/// `attachment_associations` attachment ids for a model and `context_concern`.
pub async fn associated_attachment_ids(
    pool: &PgPool,
    ctx_type: &str,
    ctx_id: i64,
    concern: Option<&str>,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar::<_, Option<i64>>(
        "SELECT attachment_id FROM public.attachment_associations
         WHERE context_type = $1 AND context_id = $2 AND context_concern IS NOT DISTINCT FROM $3",
    )
    .bind(ctx_type)
    .bind(ctx_id)
    .bind(concern)
    .fetch_all(pool)
    .await
    .map(|v| v.into_iter().flatten().collect())
}

/// One `AttachmentAssociation.insert_all` row.
pub struct NewAssociation<'a> {
    pub ctx_type: &'a str,
    pub ctx_id: i64,
    pub attachment_id: i64,
    pub user_id: Option<i64>,
    pub concern: Option<&'a str>,
    pub root_account_id: Option<i64>,
}

/// `AttachmentAssociation.insert_all(rows)`, which stamps the database's
/// clock, not the app's.
pub async fn insert_associations(pool: &PgPool, rows: &[NewAssociation<'_>]) -> Result<(), sqlx::Error> {
    for r in rows {
        sqlx::query(
            "INSERT INTO public.attachment_associations
               (attachment_id, context_id, context_type, root_account_id, created_at, updated_at, user_id, context_concern)
             VALUES ($1, $2, $3, $4, now() AT TIME ZONE 'UTC', now() AT TIME ZONE 'UTC', $5, $6)",
        )
        .bind(r.attachment_id)
        .bind(r.ctx_id)
        .bind(r.ctx_type)
        .bind(r.root_account_id)
        .bind(r.user_id)
        .bind(r.concern)
        .execute(pool)
        .await?;
    }
    Ok(())
}

/// `attachment_associations.where(context_concern:, attachment_id: ids).destroy_all`.
pub async fn delete_associations(
    pool: &PgPool,
    ctx_type: &str,
    ctx_id: i64,
    concern: Option<&str>,
    attachment_ids: &[i64],
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM public.attachment_associations
         WHERE context_type = $1 AND context_id = $2 AND context_concern IS NOT DISTINCT FROM $3
           AND attachment_id = ANY($4)",
    )
    .bind(ctx_type)
    .bind(ctx_id)
    .bind(concern)
    .bind(attachment_ids)
    .execute(pool)
    .await?;
    Ok(())
}

/// Active `MediaObject` metadata needed by `Api::Html::MediaTag`.
#[derive(Clone, Debug, FromRow)]
pub struct MediaObjectInfo {
    pub id: i64,
    pub media_id: String,
    pub media_type: Option<String>,
    pub attachment_id: Option<i64>,
}

/// `MediaObject.active.by_media_id(media_id).first`.
pub async fn find_active_media_object(
    pool: &PgPool,
    media_id: &str,
) -> Result<Option<MediaObjectInfo>, sqlx::Error> {
    sqlx::query_as::<_, MediaObjectInfo>(
        "SELECT id, media_id, media_type, attachment_id
         FROM public.media_objects
         WHERE workflow_state <> 'deleted'
           AND (media_id = $1 OR (old_media_id = $1 AND old_media_id IS NOT NULL))
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(media_id)
    .fetch_optional(pool)
    .await
}

/// One `MediaTrack` row for `Api::Html::TrackTag#to_node`.
#[derive(Clone, Debug, FromRow)]
pub struct MediaTrackInfo {
    pub id: i64,
    pub media_object_id: i64,
    pub kind: Option<String>,
    pub locale: Option<String>,
}

/// `media_object.media_tracks`: `where(attachment_id: [nil, mo.attachment_id]).order(:locale)`.
pub async fn media_tracks_for_object(
    pool: &PgPool,
    media_object_id: i64,
    attachment_id: Option<i64>,
) -> Result<Vec<MediaTrackInfo>, sqlx::Error> {
    sqlx::query_as::<_, MediaTrackInfo>(
        "SELECT id, media_object_id, kind, locale
         FROM public.media_tracks
         WHERE media_object_id = $1
           AND (attachment_id IS NULL OR ($2::bigint IS NOT NULL AND attachment_id = $2))
         ORDER BY locale ASC, id ASC",
    )
    .bind(media_object_id)
    .bind(attachment_id)
    .fetch_all(pool)
    .await
}
