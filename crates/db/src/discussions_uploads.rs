//! Rows a discussion entry's uploaded `attachment` writes: the user's
//! `my files/unfiled` folder, the `Attachment` (linked to an existing root
//! with the same md5, as `attachment_fu` does), and the entry pointing at it.

use chrono::NaiveDateTime;
use sqlx::PgPool;

use crate::files_store::{FolderRow, next_folder_position};

const FOLDER_COLS: &str = "id, name, full_name, context_id, context_type, parent_folder_id,
    workflow_state, created_at, updated_at, deleted_at, locked, lock_at, unlock_at, position,
    submission_context_code, unique_type, root_account_id, cloned_item_id";

/// `Folder.unfiled_folder(user)`: `Folder.root_folders(user).first` (a raw
/// `insert` of `my files`), then the first visible `unfiled` child, built and
/// saved when missing. A user's folders take root account 0.
pub async fn user_unfiled_folder(pool: &PgPool, user_id: i64, now: NaiveDateTime) -> Result<(FolderRow, bool), sqlx::Error> {
    let find_root = format!(
        "SELECT {FOLDER_COLS} FROM folders WHERE context_id = $1 AND context_type = 'User'
           AND workflow_state <> 'deleted' AND parent_folder_id IS NULL AND name = 'my files' ORDER BY id LIMIT 1"
    );
    let mut created = false;
    let root = match sqlx::query_as::<_, FolderRow>(&find_root).bind(user_id).fetch_optional(pool).await? {
        Some(f) => f,
        None => {
            let ins = { let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?; let __raw = sqlx::query_as::<_, FolderRow>(&format!(
                "INSERT INTO folders (name, full_name, workflow_state, context_id, context_type, root_account_id, created_at, updated_at)
                 VALUES ('my files', 'my files', 'visible', $1, 'User', 0, $2, $2)
                 ON CONFLICT DO NOTHING RETURNING {FOLDER_COLS}"
            ))
            .bind(scope.stored(user_id)?)
            .bind(now)
            .fetch_optional(&mut *scope.tx)
            .await?; let __r = __raw.map(|f| crate::files_store::returned_folder(&scope, f)).transpose()?; scope.tx.commit().await?; __r };
            match ins {
                Some(f) => {
                    created = true;
                    f
                }
                None => sqlx::query_as::<_, FolderRow>(&find_root).bind(user_id).fetch_one(pool).await?,
            }
        }
    };
    let found = sqlx::query_as::<_, FolderRow>(&format!(
        "SELECT {FOLDER_COLS} FROM folders WHERE context_id = $1 AND context_type = 'User'
           AND parent_folder_id = $2 AND workflow_state = 'visible' AND (name SIMILAR TO 'unfiled(\\s\\d+)?')
         ORDER BY id LIMIT 1"
    ))
    .bind(user_id)
    .bind(root.id)
    .fetch_optional(pool)
    .await?;
    if let Some(f) = found {
        return Ok((f, created));
    }
    let pos = next_folder_position(pool, root.id).await?;
    let f = { let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?; let __raw = sqlx::query_as::<_, FolderRow>(&format!(
        "INSERT INTO folders (name, full_name, workflow_state, context_id, context_type, parent_folder_id,
            position, root_account_id, created_at, updated_at)
         VALUES ('unfiled', $1, 'visible', $2, 'User', $3, $4, 0, $5, $5) RETURNING {FOLDER_COLS}"
    ))
    .bind(format!("{}/unfiled", root.full_name.as_deref().unwrap_or("my files")))
    .bind(scope.stored(user_id)?)
    .bind(scope.stored(root.id)?)
    .bind(pos)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?; let __r = crate::files_store::returned_folder(&scope, __raw)?; scope.tx.commit().await?; __r };
    Ok((f, true))
}

/// `find_existing_attachment_for_md5`'s candidates, in the order Postgres
/// returns them (Rails has no `ORDER BY`): `(id, filename)`.
pub async fn md5_root_candidates(
    pool: &PgPool,
    md5: &str,
    namespace: &str,
    content_type: &str,
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, filename FROM attachments WHERE md5 = $1 AND namespace = $2 AND root_attachment_id IS NULL
           AND content_type = $3 AND instfs_uuid IS NULL AND filename IS NOT NULL AND workflow_state <> 'pending_upload'",
    )
    .bind(md5)
    .bind(namespace)
    .bind(content_type)
    .fetch_all(pool)
    .await
}

pub async fn set_root_attachment(pool: &PgPool, id: i64, root_id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE attachments SET root_attachment_id = $2 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(scope.stored(root_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// The second `@entry.save` (`attachment_id` changed): `update_discussion`
/// touches the topic and its root topic.
pub async fn attach_to_entry(
    pool: &PgPool,
    entry_id: i64,
    attachment_id: i64,
    topic_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, attachment_id).await?;
    sqlx::query("UPDATE discussion_entries SET attachment_id = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(entry_id)?)
        .bind(scope.stored(attachment_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    sqlx::query("UPDATE discussion_topics SET updated_at = $2 WHERE id = ANY($1)")
        .bind(scope.stored_slice(topic_ids)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `touch_context` for a user's folder or file.
// write-safety: `user.touch`; Rails' rerun touches it again
pub async fn touch_user(pool: &PgPool, user_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    sqlx::query("UPDATE users SET updated_at = $2 WHERE id = $1")
        .bind(scope.stored(user_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Attachment#default_values marks a newly uploaded previewable media file.
pub async fn mark_previewable_media(pool: &PgPool, id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE attachments SET media_entry_id = 'maybe' WHERE id = $1")
        .bind(scope.stored(id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// AttachmentFu#create_or_update_thumbnail for a new local attachment.
#[allow(clippy::too_many_arguments)]
pub async fn save_thumbnail(
    pool: &PgPool,
    att: &crate::files_store::AttachmentRow,
    filename: &str,
    width: i32,
    height: i32,
    size: i64,
    uuid: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, att.id).await?;
    let __res = {
    sqlx::query(
        "INSERT INTO thumbnails
         (parent_id, content_type, filename, thumbnail, size, width, height, created_at, updated_at, uuid, namespace)
         VALUES ($1, $2, $3, 'thumb', $4, $5, $6, $7, $7, $8, $9)",
    )
    .bind(scope.stored(att.id)?)
    .bind(att.content_type.as_deref())
    .bind(filename)
    .bind(size)
    .bind(width)
    .bind(height)
    .bind(now)
    .bind(uuid)
    .bind(att.namespace.as_deref())
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}
