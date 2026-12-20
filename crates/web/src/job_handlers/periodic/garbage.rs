//! Attachments::GarbageCollector deletes stored content but retains the rows.
use super::{Env, JobError};
use canvas_core::yaml::Value as Y;
use canvas_db::files_store::{self as db, AttachmentRow};
use canvas_web_core::{
    canvas_http,
    file_store::{self, LocalStore},
    routes::files::purge::InstFs,
};
use chrono::{NaiveDateTime, TimeDelta};

const EXPORT_KINDS: [&str; 2] = ["ContentMigration", "ContentExport"];

/// Where the root's bytes live: `instfs_hosted?`, else `Attachment.s3_storage?`, else local.
enum Store {
    InstFs(InstFs),
    Files(LocalStore),
}

pub(super) async fn collect(env: &Env<'_>, migration: bool) -> Result<(), JobError> {
    let (setting, kinds) = if migration {
        (
            "content_migrations_expire_after_days",
            vec!["ContentExport", "ContentMigration"],
        )
    } else {
        ("content_exports_expire_after_days", vec!["ContentExport"])
    };
    let days = canvas_db::settings::get(env.pool, setting)
        .await?
        .map_or(30, |s| s.trim().parse().unwrap_or(0));
    let cutoff = TimeDelta::try_days(days)
        .and_then(|d| env.now().checked_sub_signed(d))
        .ok_or_else(|| JobError::new("Invalid attachment retention"))?;
    loop {
        let ids: Vec<i64> = sqlx::query_scalar(
            "SELECT a.id FROM attachments a WHERE a.root_attachment_id IS NULL AND a.context_type=ANY($1)
 AND a.file_state NOT IN ('deleted','broken') AND a.created_at<$2 AND NOT EXISTS
 (SELECT 1 FROM content_exports e JOIN content_shares s ON s.content_export_id=e.id WHERE e.attachment_id=a.id)
 ORDER BY a.created_at LIMIT 500",
        )
        .bind(&kinds)
        .bind(cutoff)
        .fetch_all(env.pool)
        .await?;
        if ids.is_empty() {
            return Ok(());
        }
        let (mut to_delete, mut to_break) = (Vec::new(), Vec::new());
        for id in ids {
            let Some(row) = db::attachment_by_id(env.pool, id).await? else {
                continue;
            };
            // non_type_children (by id), then the younger same-type children;
            // the older same-type children are marked deleted with the root.
            let children: Vec<(i64, bool)> = sqlx::query_as(
                "SELECT id,context_type=ANY($2) AND COALESCE(created_at<$3,true)
 FROM attachments WHERE root_attachment_id=$1 AND workflow_state<>'deleted' AND context_type IS NOT NULL
 ORDER BY context_type=ANY($2),id",
            )
            .bind(id)
            .bind(&kinds)
            .bind(cutoff)
            .fetch_all(env.pool)
            .await?;
            let orphan: Vec<i64> = children
                .iter()
                .filter_map(|&(child, expired)| (!expired).then_some(child))
                .collect();
            match collect_one(env, &row, &orphan).await {
                Ok(()) => {
                    to_delete.push(id);
                    to_delete.extend(children.iter().filter_map(|&(c, expired)| expired.then_some(c)));
                }
                Err(err) => {
                    // Canvas::Errors.capture_exception(:attachment_garbage_collector, e),
                    // from a `Parallel.each(in_threads:)` thread
                    let fields = vec![
                        (Y::Str("inst.team".into()), Y::Str("unknown".into())),
                        (Y::Str("type".into()), Y::Str("attachment_garbage_collector".into())),
                    ];
                    let _ = crate::job_handlers::grading::capture::capture_in_thread(
                        env,
                        "attachment_garbage_collector",
                        &err.message,
                        fields,
                    )
                    .await;
                    to_break.push(id);
                }
            }
        }
        for (ids, state) in [(to_delete, "deleted"), (to_break, "broken")] {
            if !ids.is_empty() {
                sqlx::query(
                    "UPDATE attachments SET workflow_state='deleted',file_state=$2,deleted_at=$3 WHERE id=ANY($1)",
                )
                .bind(ids)
                .bind(state)
                .bind(env.now())
                .execute(env.pool)
                .await?;
            }
        }
    }
}

/// `to_orphan.each { |c| att.make_childless(c) }` then `destroy_att_with_retries(att)`.
async fn collect_one(env: &Env<'_>, row: &AttachmentRow, orphan: &[i64]) -> Result<(), JobError> {
    let store = if row.instfs_uuid.is_some() {
        Store::InstFs(
            InstFs::configured(env.local, env.now().and_utc().timestamp())
                .map_err(|_| JobError::new("InstFS configuration"))?,
        )
    } else {
        Store::Files(LocalStore::from_env(env.local).map_err(|e| JobError::new(e.0))?)
    };
    for &child in orphan {
        make_childless(env, &store, row, Some(child)).await?;
    }
    destroy_content(env, &store, row).await
}

/// `Attachment#make_childless(preferred_child)` for a root that is not broken
/// and not deleted (the collector's scope excludes both).
async fn make_childless(
    env: &Env<'_>,
    store: &Store,
    row: &AttachmentRow,
    mut preferred: Option<i64>,
) -> Result<(), JobError> {
    let now = env.now();
    let in_export = row
        .context_type
        .as_deref()
        .is_some_and(|k| EXPORT_KINDS.contains(&k));
    loop {
        // `preferred_child || children.take`; the preferred child is the
        // collector's preloaded copy, so its stale `root_attachment_id` still
        // passes "must be a child" after an earlier sibling took the others.
        let child = match preferred.take() {
            Some(c) => c,
            None => {
                let Some(c) = sqlx::query_scalar::<_, i64>(
                    "SELECT id FROM attachments WHERE root_attachment_id=$1 ORDER BY id LIMIT 1",
                )
                .bind(row.id)
                .fetch_optional(env.pool)
                .await?
                else {
                    return Ok(());
                };
                c
            }
        };
        if in_export
            && let Store::Files(files) = store
            && let Some((bucket, key)) = files.s3_object(row)
            && !s3_exists(bucket, &key, now).await?
        {
            sqlx::query(
                "UPDATE attachments SET workflow_state='deleted',file_state='deleted',root_attachment_id=NULL,
                 deleted_at=COALESCE(deleted_at,$2),updated_at=$2,root_account_id=COALESCE(root_account_id,$3)
                 WHERE id=$1",
            )
            .bind(child)
            .bind(now)
            .bind(canvas_jobs::worker::job_root_account(env.pool).await?)
            .execute(env.pool)
            .await?;
            // after_save ContentTag.update_for(child): Attachment tags keep
            // their titles, follow the deleted state and touch their modules.
            sqlx::query(
                "WITH tags AS (
                   UPDATE content_tags SET workflow_state='deleted', updated_at=$2
                   WHERE content_type='Attachment' AND content_id=$1 AND workflow_state<>'deleted'
                   RETURNING context_module_id
                 )
                 UPDATE context_modules SET updated_at=$2 WHERE id IN (SELECT context_module_id FROM tags)",
            )
            .bind(child)
            .bind(now)
            .execute(env.pool)
            .await?;
            continue;
        }
        return copy_to_child(env, store, row, child).await;
    }
}

/// `child.root_attachment_id = nil; copy_attachment_content(child,
/// split_root_attachment: true); child.save!` and the reparenting `update_all`.
async fn copy_to_child(env: &Env<'_>, store: &Store, row: &AttachmentRow, child: i64) -> Result<(), JobError> {
    let now = env.now();
    let mut uuid = None;
    let mut filename = row.filename.clone();
    // Set when the content was downloaded and stored instead of cloned:
    // `store_for_attachment` digests the data (SHA-512) and keeps its size.
    let mut stored: Option<(String, i64)> = None;
    match store {
        Store::InstFs(inst) => {
            let src = row.instfs_uuid.as_deref().unwrap_or_default();
            uuid = Some(match inst.duplicate_file(src, env.local).await {
                Ok(id) => id,
                // service_side_clone rescues InstFS::DuplicationError (:warn);
                // copy_attachment_content then stores `open`'s download.
                Err(("InstFS::DuplicationError", _)) => {
                    let bytes = instfs_download(env, inst, row).await?;
                    let (host, secret) = (inst.host.as_str(), inst.secret.as_slice());
                    let name = row.display_name.as_deref().filter(|n| !n.is_empty()).or(row.filename.as_deref()).unwrap_or("attachment");
                    let content_type = row.content_type.as_deref().unwrap_or("application/octet-stream");
                    let id = file_store::instfs_direct_upload(host, secret, name, content_type, &bytes, now, env.local)
                        .await
                        .map_err(|e| JobError::new(e.to_string()))?;
                    use sha2::Digest;
                    stored = Some((format!("{:x}", sha2::Sha512::digest(&bytes)), bytes.len() as i64));
                    id
                }
                Err((class, message)) => return Err(JobError::raised(class, message)),
            });
        }
        Store::Files(files) => {
            if let Some((bucket, key)) = files.s3_object(row) {
                // service_side_clone: `s3object.exists?`, then
                // `s3object.copy_to(destination.s3object) unless destination.s3object.exists?`
                if !s3_exists(bucket, &key, now).await? {
                    return Err(JobError::new("No source file to duplicate"));
                }
                let mut dest = db::attachment_by_id(env.pool, child)
                    .await?
                    .ok_or_else(|| JobError::not_found("Attachment"))?;
                dest.filename = row.filename.clone();
                let (_, target) = files.s3_object(&dest).unwrap();
                if !s3_exists(bucket, &target, now).await? {
                    let (url, src) = bucket.maintenance_url(&target, now, Some(&key));
                    let response =
                        canvas_http::service_request("PUT", &url, &[("x-amz-copy-source", src.as_deref().unwrap())], &[])
                            .await
                            .map_err(|_| JobError::new("S3 copy failed"))?;
                    if response.status != 200
                        || !std::str::from_utf8(&response.body).is_ok_and(|s| s.contains("<CopyObjectResult"))
                    {
                        return Err(JobError::new("S3 copy failed"));
                    }
                }
            } else {
                let name = local_name(row)?;
                let bytes = files
                    .read(row.id, name)
                    .map_err(|_| JobError::new("Cannot read source file"))?;
                let fresh = file_store::replacement_filename(name, now);
                files
                    .write(child, &fresh, &bytes)
                    .map_err(|_| JobError::new("Cannot write copy"))?;
                filename = Some(fresh);
            }
        }
    }
    let (kind, context, infer): (Option<String>, Option<i64>, bool) = sqlx::query_as(
        "UPDATE attachments a SET root_attachment_id=NULL, filename=COALESCE($3,a.filename),
             size=CASE WHEN $6::text IS NULL THEN src.size ELSE COALESCE(a.size,$7) END, md5=COALESCE($6,src.md5),
             content_type=COALESCE(a.content_type,src.content_type),
             instfs_uuid=COALESCE($4,a.instfs_uuid), workflow_state='processed', updated_at=$5,
             root_account_id=COALESCE(a.root_account_id,$8)
         FROM attachments src WHERE src.id=$1 AND a.id=$2
         RETURNING a.context_type, a.context_id, COALESCE(a.encoding IS NULL AND a.content_type LIKE '%text%'
           AND a.context_type<>'SisBatch',false)",
    )
    .bind(row.id)
    .bind(child)
    .bind(filename)
    .bind(uuid.as_deref())
    .bind(now)
    .bind(stored.as_ref().map(|(md5, _)| md5.as_str()))
    .bind(stored.as_ref().map(|(_, size)| *size))
    .bind(canvas_jobs::worker::job_root_account(env.pool).await?)
    .fetch_one(env.pool)
    .await?;
    sqlx::query("UPDATE attachments SET root_attachment_id=$2 WHERE root_attachment_id=$1 AND id<>$2")
        .bind(row.id)
        .bind(child)
        .execute(env.pool)
        .await?;
    if let (Some(kind), Some(context)) = (kind, context) {
        db::touch_context(env.pool, &kind, context, now).await?;
    }
    // run_after_attachment_saved runs for stored copies, not InstFS duplicates.
    if infer && uuid.is_none() {
        let shard = env.current_shard_id().await?;
        file_store::enqueue_infer_encoding(&mut *env.pool.acquire().await?, child, shard, now)
            .await
            .map_err(|e| JobError::new(e.0))?;
    }
    Ok(())
}

/// `Attachment#streaming_download` from `public_url(internal: true)`: up to
/// `STREAMING_DOWNLOAD_RETRIES` (5) tries, then `FailedResponse`.
async fn instfs_download(env: &Env<'_>, inst: &InstFs, row: &AttachmentRow) -> Result<Vec<u8>, JobError> {
    let uuid = row.instfs_uuid.as_deref().unwrap_or_default();
    let name = row.display_name.as_deref().or(row.filename.as_deref());
    let mut last = None;
    for _ in 0..5 {
        let url = inst.access_url(uuid, name);
        let response = canvas_http::request_full("GET", &url, 3, env.local)
            .await
            .map_err(|e| {
                let (class, message) = canvas_http::ruby_error(&e, &url);
                JobError::raised(class, message)
            })?;
        if response.status == 200 {
            return Ok(response.body);
        }
        last = Some(format!(
            "Expected 200, got {}: {}",
            response.status,
            String::from_utf8_lossy(&response.body)
        ));
    }
    Err(JobError::raised("Attachment::FailedResponse", last.unwrap_or_default()))
}

/// `destroy_att_with_retries(att)`: `destroy_content`, retrying S3 internal errors.
async fn destroy_content(env: &Env<'_>, store: &Store, row: &AttachmentRow) -> Result<(), JobError> {
    if row.filename.is_none() {
        return Ok(());
    }
    match store {
        Store::InstFs(inst) => {
            let uuid = row.instfs_uuid.as_deref().unwrap_or_default();
            inst.delete(uuid, env.local).await.map_err(|e| JobError::new(e.0))?;
        }
        Store::Files(files) => {
            if let Some((bucket, key)) = files.s3_object(row) {
                let (url, _) = bucket.maintenance_url(&key, env.now(), None);
                for attempt in 1..=3 {
                    let response = canvas_http::service_request("DELETE", &url, &[], &[])
                        .await
                        .map_err(|_| JobError::new("S3 delete failed"))?;
                    if (200..300).contains(&response.status) {
                        return Ok(());
                    }
                    if response.status != 500 || attempt == 3 {
                        return Err(JobError::new("S3 delete failed"));
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(10)).await;
                }
            } else {
                let _ = std::fs::remove_file(files.full_filename(row.id, local_name(row)?));
            }
        }
    }
    Ok(())
}

fn local_name(row: &AttachmentRow) -> Result<&str, JobError> {
    let name = row.filename.as_deref().unwrap_or_default();
    if std::path::Path::new(name).file_name().and_then(|v| v.to_str()) != Some(name) {
        return Err(JobError::new("Invalid attachment name"));
    }
    Ok(name)
}

async fn s3_exists(
    bucket: &file_store::s3::Bucket,
    key: &str,
    now: NaiveDateTime,
) -> Result<bool, JobError> {
    bucket
        .exists(key, now)
        .await
        .map_err(|e| JobError::new(e.to_string()))
}
