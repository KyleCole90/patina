//! DB queries for `MediaObjectsController` and `MediaTracksController`.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

#[derive(Debug, Clone, FromRow)]
pub struct MediaObjectRow {
    pub id: i64,
    pub user_id: Option<i64>,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub workflow_state: String,
    pub user_type: Option<String>,
    pub title: Option<String>,
    pub user_entered_title: Option<String>,
    pub media_id: String,
    pub media_type: Option<String>,
    pub duration: Option<i32>,
    pub max_size: Option<i32>,
    pub root_account_id: Option<i64>,
    pub data: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub attachment_id: Option<i64>,
    pub total_size: Option<i32>,
    pub old_media_id: Option<String>,
    pub auto_caption_status: Option<String>,
    pub auto_caption_media_id: Option<String>,
    pub viewer_restrictions_json: String,
}

#[derive(Debug, Clone, FromRow)]
pub struct MediaTrackRow {
    pub id: i64,
    pub user_id: Option<i64>,
    pub media_object_id: i64,
    pub kind: Option<String>,
    pub locale: Option<String>,
    pub content: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub webvtt_content: Option<String>,
    pub attachment_id: Option<i64>,
    pub external_id: Option<String>,
    pub workflow_state: String,
    pub inherited: bool,
}

const MO_COLS: &str = "id, user_id, context_id, context_type, workflow_state, user_type, title, \
     user_entered_title, media_id, media_type, duration, max_size, root_account_id, data, \
     created_at, updated_at, attachment_id, total_size, old_media_id, auto_caption_status, \
     auto_caption_media_id, viewer_restrictions::text AS viewer_restrictions_json";

pub async fn find_media_object_by_media_id(
    pool: &PgPool,
    media_id: &str,
) -> Result<Option<MediaObjectRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {MO_COLS} FROM media_objects \
         WHERE media_id = $1 OR (old_media_id = $1 AND old_media_id IS NOT NULL) \
         ORDER BY id ASC LIMIT 1"
    );
    sqlx::query_as(&sql).bind(media_id).fetch_optional(pool).await
}

pub async fn find_media_object_by_id(
    pool: &PgPool,
    id: i64,
) -> Result<Option<MediaObjectRow>, sqlx::Error> {
    let sql = format!("SELECT {MO_COLS} FROM media_objects WHERE id = $1");
    sqlx::query_as(&sql).bind(id).fetch_optional(pool).await
}

pub async fn list_context_media_attachments(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
) -> Result<Vec<crate::files_store::AttachmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_id, context_type, size, folder_id, content_type, filename, uuid, \
         display_name, created_at, updated_at, workflow_state, user_id, locked, file_state, \
         deleted_at, position, lock_at, unlock_at, could_be_locked, root_attachment_id, \
         cloned_item_id, migration_id, namespace, media_entry_id, md5, encoding, \
         replacement_attachment_id, usage_rights_id, modified_at, instfs_uuid, root_account_id, \
         category, visibility_level, only_visible_to_overrides \
         FROM attachments \
         WHERE context_type = $1 AND context_id = $2 \
           AND file_state <> 'deleted' \
           AND media_entry_id IS NOT NULL AND media_entry_id <> 'maybe' \
         ORDER BY id ASC",
    )
    .bind(context_type)
    .bind(context_id)
    .fetch_all(pool)
    .await
}

/// Whether `name` is a `media_objects` column (`MediaObject.column_names`).
pub async fn media_object_column(pool: &PgPool, name: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM information_schema.columns \
         WHERE table_schema = 'public' AND table_name = 'media_objects' AND column_name = $1)",
    )
    .bind(name)
    .fetch_one(pool)
    .await
}

/// `MediaObject.by_media_id(ids)` ordered by `title` (coalesced with `user_entered_title`,
/// using Canvas's `collkey` when present or `LOWER(...)` fallback) or another model column, plus optional
/// `search_by_attribute(:title, search_term)` (`LOWER(title) LIKE ...`).
pub async fn list_media_objects_by_media_ids(
    pool: &PgPool,
    media_ids: &[String],
    search_term: Option<&str>,
    sort: &str,
    desc: bool,
) -> Result<Vec<MediaObjectRow>, sqlx::Error> {
    if media_ids.is_empty() {
        return Ok(Vec::new());
    }
    let dir = if desc { "DESC" } else { "ASC" };
    let order = if sort == "title" {
        format!("LOWER(COALESCE(user_entered_title, title, '')) {dir}, id ASC")
    } else {
        // ActiveRecord quotes the hash key as one column identifier.
        let column = sort.replace('"', "\"\"");
        format!("media_objects.\"{column}\" {dir}, id ASC")
    };
    let like_pat = search_term
        .filter(|s| !s.trim().is_empty())
        .map(|s| format!("%{}%", s.to_lowercase().replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")));
    if let Some(pat) = like_pat {
        let sql = format!(
            "SELECT {MO_COLS} FROM media_objects \
             WHERE (media_id = ANY($1) OR (old_media_id = ANY($1) AND old_media_id IS NOT NULL)) \
               AND LOWER(COALESCE(title, '')) LIKE $2 ESCAPE '\\' \
             ORDER BY {order}"
        );
        sqlx::query_as(&sql).bind(media_ids).bind(pat).fetch_all(pool).await
    } else {
        let sql = format!(
            "SELECT {MO_COLS} FROM media_objects \
             WHERE media_id = ANY($1) OR (old_media_id = ANY($1) AND old_media_id IS NOT NULL) \
             ORDER BY {order}"
        );
        sqlx::query_as(&sql).bind(media_ids).fetch_all(pool).await
    }
}

pub async fn update_media_object_title_and_restrictions(
    pool: &PgPool,
    id: i64,
    user_entered_title: &str,
    viewer_restrictions_json: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE media_objects \
         SET user_entered_title = $2, viewer_restrictions = $3::jsonb, updated_at = $4 \
         WHERE id = $1",
    )
    .bind(id)
    .bind(user_entered_title)
    .bind(viewer_restrictions_json)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn find_or_check_existing_media_object(
    pool: &PgPool,
    media_id: &str,
    media_type: &str,
    context_type: &str,
    context_id: i64,
) -> Result<Option<MediaObjectRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {MO_COLS} FROM media_objects \
         WHERE media_id = $1 AND media_type = $2 AND context_type = $3 AND context_id = $4 \
         ORDER BY id ASC LIMIT 1"
    );
    sqlx::query_as(&sql)
        .bind(media_id)
        .bind(media_type)
        .bind(context_type)
        .bind(context_id)
        .fetch_optional(pool)
        .await
}

pub async fn media_object_exists_for_context(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    media_id: &str,
) -> Result<bool, sqlx::Error> {
    let row: (bool,) = sqlx::query_as(
        "SELECT EXISTS(SELECT 1 FROM media_objects WHERE media_id = $1) \
         OR EXISTS(SELECT 1 FROM attachments WHERE context_type = $2 AND context_id = $3 AND media_entry_id = $1) \
         OR EXISTS(SELECT 1 FROM folders WHERE context_type = $2 AND context_id = $3 AND full_name = 'course files/Uploaded Media' AND workflow_state <> 'deleted')",
    )
    .bind(media_id)
    .bind(context_type)
    .bind(context_id)
    .fetch_one(pool)
    .await?;
    Ok(row.0)
}

pub async fn find_root_folder_id(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    let row: Option<(i64,)> = sqlx::query_as(
        "SELECT id FROM folders \
         WHERE context_type = $1 AND context_id = $2 AND parent_folder_id IS NULL \
           AND workflow_state <> 'deleted' \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(context_type)
    .bind(context_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| r.0))
}

pub async fn find_folder_by_full_name(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    full_name: &str,
) -> Result<Option<i64>, sqlx::Error> {
    let row: Option<(i64,)> = sqlx::query_as(
        "SELECT id FROM folders \
         WHERE context_type = $1 AND context_id = $2 AND full_name = $3 \
           AND workflow_state <> 'deleted' \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(full_name)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| r.0))
}

pub struct NewContextMediaObject<'a> {
    pub user_id: i64,
    pub context_type: &'a str,
    pub context_id: i64,
    pub root_account_id: i64,
    pub media_id: &'a str,
    pub media_type: &'a str,
    pub title: Option<&'a str>,
    pub user_entered_title: Option<&'a str>,
    pub attachment_uuid: &'a str,
    pub viewer_restrictions: &'a str,
    pub now: NaiveDateTime,
}

/// The record found by first_or_initialize already owns its attachment.
/// Rails only changes updated_at if an attribute actually changed.
pub async fn save_context_media_object(
    pool: &PgPool,
    id: i64,
    n: &NewContextMediaObject<'_>,
) -> Result<Option<NaiveDateTime>, sqlx::Error> {
    sqlx::query_scalar(
        "UPDATE media_objects SET user_id = $2, root_account_id = $3, title = COALESCE($4, title), \
         user_entered_title = COALESCE($5, user_entered_title), viewer_restrictions = $6::jsonb, updated_at = $7 \
         WHERE id = $1 AND (user_id, root_account_id, title, user_entered_title, viewer_restrictions) \
         IS DISTINCT FROM ($2, $3, COALESCE($4, title), COALESCE($5, user_entered_title), $6::jsonb) \
         RETURNING updated_at",
    )
    .bind(id)
    .bind(n.user_id)
    .bind(n.root_account_id)
    .bind(n.title)
    .bind(n.user_entered_title)
    .bind(n.viewer_restrictions)
    .bind(n.now)
    .fetch_optional(pool)
    .await
}

/// Inserts a `MediaObject` and its `Uploaded Media` attachment (creating the
/// root folder + `Uploaded Media` subfolder if missing), matching
/// `MediaObject#create_attachment` for User, Course, or Group contexts.
pub async fn create_context_media_object(
    pool: &PgPool,
    n: &NewContextMediaObject<'_>,
) -> Result<(i64, i64), sqlx::Error> {
    let mut tx = pool.begin().await?;
    let att_id = create_media_attachment(&mut tx, n).await?;
    let mo_id = insert_media_object(&mut tx, n, Some(att_id)).await?;
    tx.commit().await?;
    Ok((mo_id, att_id))
}

/// MediaObject#create_attachment also runs when a details refresh finds
/// a media object that predates its attachment.
pub async fn create_media_attachment(
    tx: &mut sqlx::PgConnection,
    n: &NewContextMediaObject<'_>,
) -> Result<i64, sqlx::Error> {
    let root_name = match n.context_type {
        "User" => "my files",
        _ => "course files",
    };
    let uploaded_full = format!("{root_name}/Uploaded Media");
    let root_id: i64 = match sqlx::query_scalar(
        "SELECT id FROM public.folders WHERE context_type = $1 AND context_id = $2 \
         AND parent_folder_id IS NULL AND workflow_state <> 'deleted' ORDER BY id ASC LIMIT 1",
    )
    .bind(n.context_type)
    .bind(n.context_id)
    .fetch_optional(&mut *tx)
    .await?
    {
        Some(id) => id,
        None => {
            sqlx::query_scalar(
                "INSERT INTO public.folders (name, full_name, context_id, context_type, workflow_state, \
                 created_at, updated_at, root_account_id) \
                 VALUES ($1, $1, $2, $3, 'visible', $4, $4, $5) RETURNING id",
            )
            .bind(root_name)
            .bind(n.context_id)
            .bind(n.context_type)
            .bind(n.now)
            .bind(n.root_account_id)
            .fetch_one(&mut *tx)
            .await?
        }
    };
    let folder_id: i64 = match sqlx::query_scalar(
        "SELECT id FROM public.folders WHERE context_type = $1 AND context_id = $2 \
         AND unique_type = 'media' AND workflow_state <> 'deleted' ORDER BY id ASC LIMIT 1",
    )
    .bind(n.context_type)
    .bind(n.context_id)
    .fetch_optional(&mut *tx)
    .await?
    {
        Some(id) => id,
        None => {
            sqlx::query_scalar(
                "INSERT INTO public.folders (name, full_name, context_id, context_type, parent_folder_id, \
                 workflow_state, position, unique_type, root_account_id, created_at, updated_at) \
                 VALUES ('Uploaded Media', $1, $2, $3, $4, 'hidden', \
                         (SELECT COALESCE(MAX(position), 0) + 1 FROM public.folders WHERE parent_folder_id = $4), \
                         'media', $5, $6, $6) RETURNING id",
            )
            .bind(&uploaded_full)
            .bind(n.context_id)
            .bind(n.context_type)
            .bind(root_id)
            .bind(n.root_account_id)
            .bind(n.now)
            .fetch_one(&mut *tx)
            .await?
        }
    };
    let namespace = format!("account_{}", n.root_account_id);
    let att_id: i64 = sqlx::query_scalar(
        "INSERT INTO public.attachments (context_type, context_id, folder_id, content_type, filename, \
         uuid, display_name, workflow_state, locked, file_state, position, namespace, media_entry_id, \
         modified_at, root_account_id, category, visibility_level, only_visible_to_overrides, \
         created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $5, 'pending_upload', false, 'hidden', \
                 (SELECT COALESCE(MAX(position), 0) + 1 FROM public.attachments WHERE folder_id = $3), \
                 $7, $8, $9, $10, 'uncategorized', 'inherit', false, $9, $9) \
         RETURNING id",
    )
    .bind(n.context_type)
    .bind(n.context_id)
    .bind(folder_id)
    .bind(n.media_type)
    .bind(n.user_entered_title.or(n.title).filter(|v| !v.trim().is_empty()).unwrap_or("Untitled"))
    .bind(n.attachment_uuid)
    .bind(&namespace)
    .bind(n.media_id)
    .bind(n.now)
    .bind(n.root_account_id)
    .fetch_one(&mut *tx)
    .await?;

    Ok(att_id)
}

/// A media entry first discovered in a player has no user, context or attachment.
pub async fn create_discovered_media_object(
    pool: &PgPool,
    media_id: &str,
    now: NaiveDateTime,
) -> Result<MediaObjectRow, sqlx::Error> {
    sqlx::query_as(&format!(
        "INSERT INTO media_objects (media_id, workflow_state, created_at, updated_at)
         VALUES ($1, 'active', $2, $2) RETURNING {MO_COLS}"
    ))
    .bind(media_id)
    .bind(now)
    .fetch_one(pool)
    .await
}

pub async fn insert_media_object(
    conn: &mut sqlx::PgConnection,
    n: &NewContextMediaObject<'_>,
    att_id: Option<i64>,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO public.media_objects (user_id, context_id, context_type, workflow_state, title, \
         user_entered_title, media_id, media_type, root_account_id, created_at, updated_at, \
         attachment_id, viewer_restrictions) \
         VALUES ($1, $2, $3, 'active', $4, $5, $6, $7, $8, $9, $9, $10, $11::jsonb) \
         RETURNING id",
    )
    .bind(n.user_id)
    .bind(n.context_id)
    .bind(n.context_type)
    .bind(n.title)
    .bind(n.user_entered_title)
    .bind(n.media_id)
    .bind(n.media_type)
    .bind(n.root_account_id)
    .bind(n.now)
    .bind(att_id)
    .bind(n.viewer_restrictions)
    .fetch_one(conn)
    .await

}

pub async fn media_tracks_for_object_all(
    pool: &PgPool,
    media_object_id: i64,
) -> Result<Vec<MediaTrackRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, media_object_id, kind, locale, content, created_at, updated_at, \
         webvtt_content, attachment_id, external_id, workflow_state, false AS inherited \
         FROM media_tracks \
         WHERE media_object_id = $1 \
         ORDER BY locale ASC",
    )
    .bind(media_object_id)
    .fetch_all(pool)
    .await
}

pub async fn media_tracks_for_object_user(
    pool: &PgPool,
    media_object_id: i64,
    user_id: i64,
) -> Result<Vec<MediaTrackRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, media_object_id, kind, locale, content, created_at, updated_at, \
         webvtt_content, attachment_id, external_id, workflow_state, false AS inherited \
         FROM media_tracks \
         WHERE media_object_id = $1 AND user_id = $2 \
         ORDER BY locale ASC",
    )
    .bind(media_object_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `Attachment#media_tracks_include_originals`: direct tracks on `attachment_id`
/// (priority 0, `inherited = false`) unioned with tracks on the original
/// `media_object.attachment_id` (priority 1, `inherited = true`), deduplicated
/// by `(locale, media_object_id)`.
pub async fn media_tracks_include_originals(
    pool: &PgPool,
    attachment_id: i64,
    media_object_id: Option<i64>,
    original_attachment_id: Option<i64>,
) -> Result<Vec<MediaTrackRow>, sqlx::Error> {
    let Some(mo_id) = media_object_id else {
        return sqlx::query_as(
            "SELECT id, user_id, media_object_id, kind, locale, content, created_at, updated_at, \
             webvtt_content, attachment_id, external_id, workflow_state, false AS inherited \
             FROM media_tracks WHERE attachment_id = $1 ORDER BY id ASC",
        )
        .bind(attachment_id)
        .fetch_all(pool)
        .await;
    };
    sqlx::query_as(
        "WITH combined AS ( \
           SELECT id, user_id, media_object_id, kind, locale, content, created_at, updated_at, \
                  webvtt_content, attachment_id, external_id, workflow_state, \
                  false AS inherited, 0 AS prio \
           FROM media_tracks WHERE attachment_id = $1 \
           UNION ALL \
           SELECT id, user_id, media_object_id, kind, locale, content, created_at, updated_at, \
                  webvtt_content, attachment_id, external_id, workflow_state, \
                  true AS inherited, 1 AS prio \
           FROM media_tracks \
           WHERE media_object_id = $2 \
             AND (attachment_id IS NULL OR attachment_id = $3) \
             AND ($3 IS NULL OR $3 <> $1 OR attachment_id IS NULL) \
         ), ranked AS ( \
           SELECT *, ROW_NUMBER() OVER (PARTITION BY locale, media_object_id ORDER BY prio ASC, id ASC) AS rn \
           FROM combined \
         ) \
         SELECT id, user_id, media_object_id, kind, locale, content, created_at, updated_at, \
                webvtt_content, attachment_id, external_id, workflow_state, inherited \
         FROM ranked WHERE rn = 1",
    )
    .bind(attachment_id)
    .bind(mo_id)
    .bind(original_attachment_id)
    .fetch_all(pool)
    .await
}

pub async fn find_track_for_attachment(
    pool: &PgPool,
    attachment_id: i64,
    media_object_id: i64,
    locale: &str,
) -> Result<Option<MediaTrackRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, media_object_id, kind, locale, content, created_at, updated_at, \
         webvtt_content, attachment_id, external_id, workflow_state, false AS inherited \
         FROM media_tracks \
         WHERE attachment_id = $1 AND media_object_id = $2 AND locale = $3 \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(attachment_id)
    .bind(media_object_id)
    .bind(locale)
    .fetch_optional(pool)
    .await
}

pub async fn find_track_for_media_object(
    pool: &PgPool,
    media_object_id: i64,
    user_id: i64,
    locale: &str,
    original_attachment_id: Option<i64>,
) -> Result<Option<MediaTrackRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, media_object_id, kind, locale, content, created_at, updated_at, \
         webvtt_content, attachment_id, external_id, workflow_state, false AS inherited \
         FROM media_tracks \
         WHERE media_object_id = $1 AND user_id = $2 AND locale = $3 \
           AND (attachment_id IS NULL OR attachment_id = $4) \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(media_object_id)
    .bind(user_id)
    .bind(locale)
    .bind(original_attachment_id)
    .fetch_optional(pool)
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn upsert_media_track(
    pool: &PgPool,
    existing_id: Option<i64>,
    user_id: i64,
    media_object_id: i64,
    attachment_id: Option<i64>,
    kind: &str,
    locale: &str,
    content: &str,
    // `None`: `convert_srt_to_wvtt` leaves the column as it is
    webvtt_content: Option<&str>,
    now: NaiveDateTime,
) -> Result<MediaTrackRow, sqlx::Error> {
    save_media_track(pool, existing_id, user_id, media_object_id, attachment_id, kind, locale,
                     content, webvtt_content, now, None, "ready").await
}

#[allow(clippy::too_many_arguments)]
pub async fn save_media_track(
    pool: &PgPool,
    existing_id: Option<i64>,
    user_id: i64,
    media_object_id: i64,
    attachment_id: Option<i64>,
    kind: &str,
    locale: &str,
    content: &str,
    // `None`: `convert_srt_to_wvtt` leaves the column as it is
    webvtt_content: Option<&str>,
    now: NaiveDateTime,
    external_id: Option<&str>,
    state: &str,
) -> Result<MediaTrackRow, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let row: MediaTrackRow = if let Some(id) = existing_id {
        sqlx::query_as(
            "UPDATE media_tracks \
             SET attachment_id = $2, kind = $3, locale = $4, content = $5, \
                 webvtt_content = COALESCE($6, webvtt_content), updated_at = $7 \
             WHERE id = $1 \
             RETURNING id, user_id, media_object_id, kind, locale, content, created_at, updated_at, \
                       webvtt_content, attachment_id, external_id, workflow_state, false AS inherited",
        )
        .bind(id)
        .bind(attachment_id)
        .bind(kind)
        .bind(locale)
        .bind(content)
        .bind(webvtt_content)
        .bind(now)
        .fetch_one(&mut *tx)
        .await?
    } else {
        sqlx::query_as(
            "INSERT INTO media_tracks (user_id, media_object_id, attachment_id, kind, locale, \
             content, webvtt_content, workflow_state, created_at, updated_at, external_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $10, $8, $8, $9) \
             RETURNING id, user_id, media_object_id, kind, locale, content, created_at, updated_at, \
                       webvtt_content, attachment_id, external_id, workflow_state, false AS inherited",
        )
        .bind(user_id)
        .bind(media_object_id)
        .bind(attachment_id)
        .bind(kind)
        .bind(locale)
        .bind(content)
        .bind(webvtt_content)
        .bind(now)
        .bind(external_id)
        .bind(state)
        .fetch_one(&mut *tx)
        .await?
    };
    sqlx::query("UPDATE media_objects SET updated_at = $2 WHERE id = $1")
        .bind(media_object_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(row)
}

pub async fn delete_media_track(
    pool: &PgPool,
    id: i64,
    media_object_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM media_tracks WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE media_objects SET updated_at = $2 WHERE id = $1")
        .bind(media_object_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn is_master_course_child_attachment(
    pool: &PgPool,
    attachment_id: i64,
) -> Result<bool, sqlx::Error> {
    let row: (bool,) = sqlx::query_as(
        "SELECT EXISTS(SELECT 1 FROM master_courses_child_content_tags \
         WHERE content_type = 'Attachment' AND content_id = $1)",
    )
    .bind(attachment_id)
    .fetch_one(pool)
    .await?;
    Ok(row.0)
}
