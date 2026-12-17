//! Attachments::GarbageCollector deletes stored content but retains the rows.
use super::{Env, JobError};
use canvas_db::files_store::{self as db, AttachmentRow};
use canvas_web_core::{
    canvas_http,
    file_store::{self, LocalStore},
    routes::files::purge::InstFs,
};
use chrono::TimeDelta;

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
        for id in ids {
            let Some(row) = db::attachment_by_id(env.pool, id).await? else {
                continue;
            };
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
            let keep: Vec<i64> = children
                .iter()
                .filter_map(|&(child, expired)| (!expired).then_some(child))
                .collect();
            let mut remove = vec![id];
            let state = match destroy(env, &row, &keep).await {
                Ok(()) => {
                    remove.extend(children.iter().filter_map(|&(child, expired)| expired.then_some(child)));
                    "deleted"
                }
                Err(err) => {
                    tracing::warn!(id, error = err.message, "Unable to collect attachment");
                    "broken"
                }
            };
            sqlx::query("UPDATE attachments SET workflow_state='deleted',file_state=$2,deleted_at=$3 WHERE id=ANY($1)")
                .bind(remove)
                .bind(state)
                .bind(env.now())
                .execute(env.pool)
                .await?;
        }
    }
}

async fn destroy(env: &Env<'_>, row: &AttachmentRow, keep: &[i64]) -> Result<(), JobError> {
    let Some(name) = row.filename.as_deref() else {
        return if keep.is_empty() {
            Ok(())
        } else {
            Err(JobError::new("No source file to duplicate"))
        };
    };
    if std::path::Path::new(name).file_name().and_then(|v| v.to_str()) != Some(name) {
        return Err(JobError::new("Invalid attachment name"));
    }
    let mut store = None;
    let mut inst = None;
    if let Some(uuid) = &row.instfs_uuid {
        let (host, secret) =
            super::safe_domain::instfs_config(env.local).map_err(|_| JobError::new("InstFS configuration"))?;
        if host.is_empty() || secret.is_empty() {
            return Err(JobError::new("InstFS not configured"));
        }
        inst = Some((
            InstFs {
                host,
                secret,
                now: env.now().and_utc().timestamp(),
            },
            uuid,
        ));
    } else {
        store = Some(LocalStore::from_env(env.local).map_err(|e| JobError::new(e.0))?);
    }
    for &id in keep {
        let mut copied = None;
        let mut new_name = None;
        if let Some((inst, uuid)) = &inst {
            copied = Some(inst.duplicate(uuid, env.local).await.map_err(|e| JobError::new(e.0))?);
        } else if let Some(store) = &store {
            if let Some((bucket, key)) = store.s3_object(row) {
                let mut child = db::attachment_by_id(env.pool, id)
                    .await?
                    .ok_or_else(|| JobError::not_found("Attachment"))?;
                child.filename = row.filename.clone();
                let (_, target) = store.s3_object(&child).unwrap();
                let (url, src) = bucket.maintenance_url(&target, env.now(), Some(&key));
                let response =
                    canvas_http::service_request("PUT", &url, &[("x-amz-copy-source", src.as_deref().unwrap())], &[])
                        .await
                        .map_err(|_| JobError::new("S3 copy failed"))?;
                if response.status != 200
                    || !std::str::from_utf8(&response.body).is_ok_and(|s| s.contains("<CopyObjectResult"))
                {
                    return Err(JobError::new("S3 copy failed"));
                }
            } else {
                let bytes = store
                    .read(row.id, name)
                    .map_err(|_| JobError::new("Cannot read source file"))?;
                let fresh = file_store::replacement_filename(name, env.now());
                store
                    .write(id, &fresh, &bytes)
                    .map_err(|_| JobError::new("Cannot write copy"))?;
                new_name = Some(fresh);
            }
        }
        let mut tx = env.pool.begin().await?;
        let (_, kind, context, infer) =
            db::promote_attachment(&mut tx, row.id, id, copied.as_deref(), new_name.as_deref(), env.now()).await?;
        tx.commit().await?;
        if let (Some(kind), Some(context)) = (kind, context) {
            db::touch_context(env.pool, &kind, context, env.now()).await?;
        }
        if infer {
            let shard = canvas_db::default_shard_id(env.pool).await?;
            file_store::enqueue_infer_encoding(&mut *env.pool.acquire().await?, id, shard, env.now())
                .await
                .map_err(|e| JobError::new(e.0))?;
        }
    }
    if let Some((inst, uuid)) = inst {
        inst.delete(uuid, env.local).await.map_err(|e| JobError::new(e.0))?;
    } else if let Some(store) = store {
        if let Some((bucket, key)) = store.s3_object(row) {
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
            let _ = std::fs::remove_file(store.full_filename(row.id, name));
        }
    }
    Ok(())
}
