//! Attachment batch deletion and thumbnail generation jobs.
use crate::job_handlers::Call;
use canvas_db::master_courses;
use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions, RubyValue as R};
use canvas_jobs::worker::{Env, JobError};
use canvas_web_core::file_store::{self, LocalStore};
use canvas_web_core::routes::files::thumbnail::dimensions_of;

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    match call.tag.as_str() {
        "Attachment.destroy_files" => destroy_files(env, call).await,
        "Attachment#create_thumbnail_size" => create_thumbnail_size(env, call).await,
        _ => Err(JobError::new(format!("Unhandled files job: {}", call.tag))),
    }
}

async fn destroy_files(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let Some(R::Array(raw_ids)) = call.args.first() else {
        return Err(JobError::new("Expected attachment ID array"));
    };
    let ids: Vec<i64> = raw_ids
        .iter()
        .filter_map(|v| match v {
            R::Int(id) => Some(*id),
            R::Str(s) => s.parse().ok(),
            _ => None,
        })
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    let pool = env.pool;
    let now = env.now();
    let active_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM public.attachments
         WHERE id = ANY($1) AND file_state <> 'deleted'",
    )
    .bind(&ids)
    .fetch_all(pool)
    .await?;
    if active_ids.is_empty() {
        return Ok(());
    }

    // 1. Soft-delete non-deleted ContentTags pointing at or owned by these attachments,
    //    and touch any affected ContextModules (matching ContentTag#destroy).
    let module_ids: Vec<i64> = sqlx::query_scalar::<_, Option<i64>>(
        "UPDATE public.content_tags
         SET workflow_state = 'deleted', updated_at = $2
         WHERE workflow_state <> 'deleted'
           AND ((content_type = 'Attachment' AND content_id = ANY($1))
                OR (context_type = 'Attachment' AND context_id = ANY($1)))
         RETURNING context_module_id",
    )
    .bind(&active_ids)
    .bind(now)
    .fetch_all(pool)
    .await?
    .into_iter()
    .flatten()
    .collect();
    if !module_ids.is_empty() {
        sqlx::query("UPDATE public.context_modules SET updated_at = $2 WHERE id = ANY($1)")
            .bind(&module_ids)
            .bind(now)
            .execute(pool)
            .await?;
    }

    // 2. Detach MediaObjects.
    sqlx::query(
        "UPDATE public.media_objects SET attachment_id = NULL, updated_at = $2
         WHERE attachment_id = ANY($1)",
    )
    .bind(&active_ids)
    .bind(now)
    .execute(pool)
    .await?;

    // 3. Soft-delete Lti::Asset rows and their dependent Lti::AssetReport rows.
    let asset_ids: Vec<i64> = sqlx::query_scalar(
        "UPDATE public.lti_assets
         SET workflow_state = 'deleted', updated_at = $2
         WHERE attachment_id = ANY($1) AND workflow_state <> 'deleted'
         RETURNING id",
    )
    .bind(&active_ids)
    .bind(now)
    .fetch_all(pool)
    .await?;
    if !asset_ids.is_empty() {
        sqlx::query("DELETE FROM public.lti_asset_reports WHERE lti_asset_id = ANY($1)")
            .bind(&asset_ids)
            .execute(pool)
            .await?;
    }

    // 4. Clear avatar_image_url on users whose avatar matches a deleted user attachment's uuid.
    let user_ids: Vec<i64> = sqlx::query_scalar(
        "UPDATE public.users u
         SET avatar_image_url = NULL
         FROM public.attachments a
         WHERE a.id = ANY($1)
           AND a.context_type = 'User'
           AND a.context_id = u.id
           AND a.uuid IS NOT NULL
           AND u.avatar_image_url LIKE '%' || a.uuid || '%'
         RETURNING u.id",
    )
    .bind(&active_ids)
    .fetch_all(pool)
    .await?;
    let shard = canvas_db::default_shard_id(pool).await?;
    if !user_ids.is_empty() && !env.local {
        let job = RubyJob::PerformableMethod(
            PerformableMethod::on_module("Canvas::LiveEvents", "users_bulk_updated")
                .arg(R::Array(user_ids.into_iter().map(R::Int).collect())),
        );
        let opts = RubyOptions {
            shard_id: ruby::shard_id_from_default(shard),
            ..Default::default()
        };
        let mut conn = pool.acquire().await?;
        ruby::enqueue(&mut conn, &job, &opts, now)
            .await
            .map_err(|e| JobError::new(format!("{e:?}")))?;
    }

    // 5. Delete submission_draft_attachments.
    sqlx::query("DELETE FROM public.submission_draft_attachments WHERE attachment_id = ANY($1)")
        .bind(&active_ids)
        .execute(pool)
        .await?;

    // 6. Mark attachments deleted, record master course downstream changes, and enqueue live event.
    let deleted_ids: Vec<i64> = sqlx::query_scalar(
        "UPDATE public.attachments
         SET file_state = 'deleted', deleted_at = $2, updated_at = $2, modified_at = $2
         WHERE id = ANY($1)
         RETURNING id",
    )
    .bind(&active_ids)
    .bind(now)
    .fetch_all(pool)
    .await?;

    for att_id in &deleted_ids {
        master_courses::mark_downstream_raw(
            pool,
            "Attachment",
            *att_id,
            &["manually_deleted", "deleted_at", "updated_at", "modified_at"],
            now,
        )
        .await?;
    }
    if !deleted_ids.is_empty() && !env.local {
        let job = RubyJob::PerformableMethod(
            PerformableMethod::on_module("Canvas::LiveEvents", "attachments_bulk_deleted")
                .arg(R::Array(deleted_ids.into_iter().map(R::Int).collect())),
        );
        let opts = RubyOptions {
            shard_id: ruby::shard_id_from_default(shard),
            ..Default::default()
        };
        let mut conn = pool.acquire().await?;
        ruby::enqueue(&mut conn, &job, &opts, now)
            .await
            .map_err(|e| JobError::new(format!("{e:?}")))?;
    }
    Ok(())
}

async fn create_thumbnail_size(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let R::ActiveRecord { id, .. } = &call.receiver else {
        return Err(JobError::new("Expected Attachment receiver"));
    };
    let target_size = match call.args.first() {
        Some(R::Symbol(s) | R::Str(s)) => s.as_str(),
        _ => return Err(JobError::new("Expected thumbnail size argument")),
    };
    // Attachment.attachment_options[:thumbnails] == { thumb: "128x128" }
    let geometry = match target_size {
        "thumb" => "128x128",
        other => {
            return Err(JobError::new(format!(
                "this class doesn't have a thubnail size for {other}"
            )));
        }
    };
    let pool = env.pool;
    let att_row: Option<(i64, Option<String>, Option<String>, Option<String>, Option<i64>)> =
        sqlx::query_as(
            "SELECT id, content_type, filename, namespace, root_attachment_id
             FROM public.attachments WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(pool)
        .await?;
    let Some((att_id, att_content_type, att_filename, att_namespace, att_root_id)) = att_row else {
        return Err(JobError::not_found("Attachment"));
    };
    let mime = att_content_type.as_deref().unwrap_or_default();
    let (input, output) = match mime {
        "image/png" | "image/x-png" | "application/png" | "application/x-png" => ("png", "png"),
        "image/gif" | "image/gi_" => ("gif", "png"),
        "image/webp" => ("webp", "webp"),
        "image/jpeg"
        | "image/pjpeg"
        | "image/jpg"
        | "image/jp_"
        | "application/jpg"
        | "application/x-jpg"
        | "image/pipeg"
        | "image/vnd.swiftview-jpeg"
        | "image/x-citrix-pjpeg" => ("jpeg", "jpeg"),
        "image/x-ms-bmp"
        | "image/bmp"
        | "image/x-bmp"
        | "image/x-bitmap"
        | "image/x-xbitmap"
        | "image/x-win-bitmap"
        | "image/x-windows-bmp"
        | "image/ms-bmp"
        | "application/bmp"
        | "application/x-bmp"
        | "application/x-win-bitmap"
        | "application/preview" => ("bmp", "bmp"),
        // AttachmentFu#create_thumbnail_size rescues ThumbnailError on non-images and returns nil.
        _ => return Ok(()),
    };
    let Some(filename) = att_filename.as_deref() else {
        return Ok(());
    };
    let store = LocalStore::from_env(env.local).map_err(|e| JobError::new(e.0))?;
    let source_id = att_root_id.unwrap_or(att_id);
    let source_filename = if let Some(root_id) = att_root_id {
        sqlx::query_scalar::<_, Option<String>>(
            "SELECT filename FROM public.attachments WHERE id = $1",
        )
        .bind(root_id)
        .fetch_optional(pool)
        .await?
        .flatten()
        .unwrap_or_else(|| filename.to_string())
    } else {
        filename.to_string()
    };
    let path = store.full_filename(source_id, &source_filename);
    if !path.exists() {
        tracing::warn!(attachment_id = att_id, path = %path.display(), "Missing attachment file for thumbnail");
        return Ok(());
    }
    let limit = canvas_db::settings::get(pool, "thumbnail_max_image_size_pixels")
        .await?
        .and_then(|s| s.parse().ok())
        .unwrap_or(100_000_000i64);
    let geom = geometry.to_string();
    let result = tokio::task::spawn_blocking(move || {
        use std::process::{Command, Stdio};
        let source = format!("{input}:{}[0]", path.display());
        let dimensions = Command::new("identify")
            .args(["-ping", "-format", "%w %h", &source])
            .stdin(Stdio::null())
            .output()
            .ok()?;
        let (w, h) = dimensions_of(&dimensions.stdout)?;
        if i64::from(w) * i64::from(h) > limit {
            return None;
        }
        let resized = Command::new("convert")
            .args([
                "-limit",
                "area",
                "100MB",
                "-limit",
                "disk",
                "1000MB",
                &source,
                "-resize",
                &geom,
                "-write",
                &format!("{output}:-"),
                "-format",
                r"\n%w %h",
                "info:",
            ])
            .stdin(Stdio::null())
            .output()
            .ok()?;
        if !resized.status.success() {
            return None;
        }
        let mut bytes = resized.stdout;
        let n = bytes.iter().rposition(|b| *b == b'\n')?;
        let (w, h) = dimensions_of(&bytes[n + 1..])?;
        bytes.truncate(n);
        Some((w, h, bytes))
    })
    .await
    .map_err(|e| JobError::new(e.to_string()))?;

    let Some((width, height, bytes)) = result else {
        return Ok(());
    };
    let (stem, suffix) = filename
        .rsplit_once('.')
        .filter(|(_, ext)| {
            !ext.is_empty() && ext.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
        .map_or((filename, ""), |(base, _)| (base, &filename[base.len()..]));
    let name = file_store::truncate_filename(&format!("{stem}_{target_size}{suffix}"), 255);
    let now = env.now();

    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM public.thumbnails WHERE parent_id = $1 AND thumbnail = $2 ORDER BY id ASC LIMIT 1",
    )
    .bind(att_id)
    .bind(target_size)
    .fetch_optional(pool)
    .await?;

    if let Some(thumb_id) = existing {
        store
            .write(att_id, &name, &bytes)
            .map_err(|e| JobError::new(e.to_string()))?;
        sqlx::query(
            "UPDATE public.thumbnails
             SET content_type = $2, filename = $3, size = $4, width = $5, height = $6, updated_at = $7
             WHERE id = $1",
        )
        .bind(thumb_id)
        .bind(att_content_type.as_deref())
        .bind(&name)
        .bind(bytes.len() as i64)
        .bind(width)
        .bind(height)
        .bind(now)
        .execute(pool)
        .await?;
    } else {
        let _thumb_id: i64 = sqlx::query_scalar(
            "INSERT INTO public.thumbnails
             (parent_id, content_type, filename, thumbnail, size, width, height, created_at, updated_at, uuid, namespace)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $8, $9, $10)
             RETURNING id",
        )
        .bind(att_id)
        .bind(att_content_type.as_deref())
        .bind(&name)
        .bind(target_size)
        .bind(bytes.len() as i64)
        .bind(width)
        .bind(height)
        .bind(now)
        .bind(file_store::generate_uuid())
        .bind(att_namespace.as_deref())
        .fetch_one(pool)
        .await?;
        store
            .write(att_id, &name, &bytes)
            .map_err(|e| JobError::new(e.to_string()))?;
    }
    Ok(())
}
