//! Canvas::Migration::Worker::ZipFileWorker and UnzipAttachment.
use super::{Call, Env, JobError, R};
use canvas_core::yaml::encode_ruby;
use canvas_db::{
    files_store as files,
    migrations_rows::{self as db, ContentMigrationRow as Migration},
};
use canvas_jobs::progress::{self, Event};
use canvas_web_core::{canvas_http, file_store as fs, routes::migrations as settings};
use sha2::{Digest, Sha512};
use std::io::{Cursor, Read};
use zip::ZipArchive;

pub(super) const TAG: &str = "Canvas::Migration::Worker::ZipFileWorker#perform";

fn file_error(error: impl std::fmt::Display) -> JobError {
    JobError::new(error.to_string())
}

fn capture(cm: &Migration, job: i64) -> String {
    let mut entries = settings::yaml_hash_entries(cm.migration_settings.as_deref());
    let hwia = cm
        .migration_settings
        .as_deref()
        .is_some_and(|s| s.starts_with("--- !ruby/hash:ActiveSupport::HashWithIndifferentAccess"));
    let mut ids = match settings::hash_get(&entries, "job_ids") {
        Some(R::Array(ids)) => ids.clone(),
        _ => vec![],
    };
    if !ids.iter().any(|id| matches!(id, R::Int(v) if *v == job)) {
        ids.push(R::Int(job));
    }
    for (name, value) in [
        ("job_ids", R::Array(ids)),
        ("skip_import_notification", R::Bool(true)),
    ] {
        if hwia || settings::hash_get(&entries, name).is_some() {
            settings::hash_set_str(&mut entries, name, value);
        } else {
            entries.push((R::Symbol(name.into()), value));
        }
    }
    if hwia {
        settings::encode_settings(entries)
    } else {
        encode_ruby(&R::Hash(entries))
    }
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    perform_with_download(env, call, |url| async move {
        canvas_http::get(&url, 5, env.local).await
    })
    .await
}

pub(super) async fn perform_with_download<F>(
    env: &Env<'_>,
    call: &Call,
    download: impl FnOnce(String) -> F,
) -> Result<(), JobError>
where
    F: Future<Output = Result<canvas_http::HttpResponse, canvas_http::HttpError>>,
{
    let Some(R::Int(id)) = call.field("migration_id") else {
        return Err(JobError::new("Expected migration_id"));
    };
    let mut cm = db::content_migration_by_id(env.pool, *id)
        .await?
        .ok_or_else(|| JobError::not_found("ContentMigration"))?;
    let settings = capture(&cm, call.job_id);
    let pid = match db::find_progress_by_contexts(env.pool, "ContentMigration", &[*id])
        .await?
        .remove(id)
    {
        Some(p) => p.id,
        None => {
            db::reset_or_create_progress(
                env.pool,
                "ContentMigration",
                *id,
                "content_migration",
                cm.user_id,
                "queued",
                env.now(),
            )
            .await?
            .id
        }
    };
    progress::fire(
        &mut *env.pool.acquire().await?,
        pid,
        Event::Start,
        env.now(),
    )
    .await?;
    cm = db::update_content_migration(
        env.pool,
        *id,
        "importing",
        Some(&settings),
        cm.started_at.or(Some(env.now())),
        cm.finished_at,
        cm.source_course_id,
        cm.attachment_id,
        cm.progress,
        env.now(),
    )
    .await?;
    let result = import(env, &mut cm, pid, download).await;
    if let Err(error) = &result {
        // `rescue => e; cm.fail_with_error!(e); raise e`
        crate::cartridge::importer::fail_with_error(env, *id, error, None, "error").await?;
        return result;
    }
    cm.progress = Some(100.);
    progress::fire(&mut *env.pool.acquire().await?, pid, Event::Complete, env.now()).await?;
    db::update_content_migration(
        env.pool,
        *id,
        "imported",
        Some(&settings),
        cm.started_at,
        Some(env.now()),
        cm.source_course_id,
        cm.attachment_id,
        cm.progress,
        env.now(),
    )
    .await?;
    if let Some(ct) = cm.context_type.as_deref() {
        db::unblock_next_queued_migration(env.pool, ct, cm.context_id, env.now()).await?;
    }
    result
}

async fn source<F>(
    env: &Env<'_>,
    cm: &mut Migration,
    store: &fs::LocalStore,
    url: Option<&R>,
    available: u64,
    download: impl FnOnce(String) -> F,
) -> Result<Vec<u8>, JobError>
where
    F: Future<Output = Result<canvas_http::HttpResponse, canvas_http::HttpError>>,
{
    if let Some(id) = cm.attachment_id {
        let att = files::attachment_by_id(env.pool, id)
            .await?
            .ok_or_else(|| JobError::not_found("Attachment"))?;
        return store
            .read_attachment(env.pool, &att, env.now())
            .await
            .map_err(file_error);
    }
    let Some(R::Str(url)) = url else {
        // Rails reaches `!settings[:no_archive_file]`, and ZipFileWorker has no `settings`
        return Err(JobError::raised(
            "NameError",
            "undefined local variable or method 'settings' for an instance of Canvas::Migration::Worker::ZipFileWorker",
        ));
    };
    let response = download(url.clone())
        .await
        .map_err(|e| JobError::new(format!("{e:?}")))?;
    if !(200..300).contains(&response.status) {
        return Err(JobError::new(format!("HTTP {}", response.status)));
    }
    if response.body.len() as u64 > available {
        return Err(JobError::new("Zip file would exceed quota limit"));
    }
    let name = fs::infer_filename_from_url(url)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "archive.zip".into());
    let id = save(env, store, cm, None, &name, &response.body, None).await?;
    cm.attachment_id = Some(id);
    sqlx::query("UPDATE content_migrations SET attachment_id=$2,updated_at=$3 WHERE id=$1")
        .bind(cm.id)
        .bind(id)
        .bind(env.now())
        .execute(env.pool)
        .await?;
    Ok(response.body)
}

async fn find_existing_for_md5(
    env: &Env<'_>,
    store: &fs::LocalStore,
    row: &files::AttachmentRow,
) -> Result<Option<i64>, JobError> {
    let (Some(md5), Some(ns), Some(ct)) = (
        row.md5.as_deref().filter(|s| !s.is_empty()),
        row.namespace.as_deref().filter(|s| !s.is_empty()),
        row.content_type.as_deref().filter(|s| !s.is_empty()),
    ) else {
        return Ok(None);
    };
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM attachments
         WHERE md5 = $1 AND namespace = $2 AND root_attachment_id IS NULL
           AND content_type = $3 AND instfs_uuid IS NULL
           AND filename IS NOT NULL AND workflow_state <> 'pending_upload'
           AND id <> $4
         ORDER BY id",
    )
    .bind(md5)
    .bind(ns)
    .bind(ct)
    .bind(row.id)
    .fetch_all(env.pool)
    .await?;
    for cid in ids {
        let Some(cand) = files::attachment_by_id(env.pool, cid).await? else {
            continue;
        };
        let exists = if let Some((bucket, key)) = store.s3_object(&cand) {
            bucket.exists(&key, env.now()).await.unwrap_or(false)
        } else {
            cand.filename
                .as_deref()
                .is_some_and(|fname| store.exists(cand.id, fname))
        };
        if exists {
            return Ok(Some(cand.id));
        }
    }
    Ok(None)
}

async fn save(
    env: &Env<'_>,
    store: &fs::LocalStore,
    cm: &Migration,
    folder: Option<i64>,
    name: &str,
    bytes: &[u8],
    position: Option<i32>,
) -> Result<i64, JobError> {
    let root = cm.root_account_id.unwrap_or_default();
    let filename = fs::sanitize_filename(name);
    let md5 = fs::md5_hex(bytes);
    let (ct, cid, state, workflow) = if let Some(fid) = folder {
        let ct = cm.context_type.as_deref().unwrap_or_default();
        let candidates: Vec<(i64,Option<String>)> = sqlx::query_as("SELECT id,md5 FROM attachments
            WHERE context_type=$1 AND context_id=$2 AND folder_id=$3 AND display_name=$4 AND file_state<>'deleted' ORDER BY id")
            .bind(ct).bind(cm.context_id).bind(fid).bind(name).fetch_all(env.pool).await?;
        if !candidates.is_empty() {
            let sha = format!("{:x}", Sha512::digest(bytes));
            if let Some((id, _)) = candidates
                .iter()
                .find(|(_, hash)| hash.as_ref().is_some_and(|s| s == &md5 || s == &sha))
            {
                sqlx::query("UPDATE attachments SET position=$2 WHERE id=$1")
                    .bind(id)
                    .bind(position)
                    .execute(env.pool)
                    .await?;
                return Ok(*id);
            }
        }
        (ct, cm.context_id, "available", "processed")
    } else {
        ("ContentMigration", cm.id, "available", "unattached")
    };
    let att_root = crate::job_handlers::attachment_root(env.pool, root).await?;
    let row = files::insert_attachment_at_position(
        env.pool,
        &files::NewAttachment {
            context_type: ct,
            context_id: cid,
            root_account_id: att_root,
            folder_id: folder,
            user_id: None,
            filename: &filename,
            display_name: name,
            content_type: fs::mimetype(&filename),
            uuid: &fs::generate_uuid(),
            locked: false,
            file_state: state,
            workflow_state: workflow,
            category: "uncategorized",
            namespace: Some(&format!("account_{att_root}")),
            size: Some(bytes.len() as i64),
            md5: Some(&md5),
            now: env.now(),
        },
        position,
    )
    .await?;
    if let Some(root_id) = find_existing_for_md5(env, store, &row).await? {
        sqlx::query(
            "UPDATE attachments a
             SET root_attachment_id=$2, instfs_uuid=COALESCE(a.instfs_uuid, r.instfs_uuid)
             FROM attachments r
             WHERE a.id=$1 AND r.id=$2",
        )
            .bind(row.id)
            .bind(root_id)
            .execute(env.pool)
            .await?;
    } else if let Err(error) = store.store_attachment(env.pool, &row, bytes, env.now()).await {
        sqlx::query("DELETE FROM attachments WHERE id=$1")
            .bind(row.id)
            .execute(env.pool)
            .await?;
        return Err(file_error(error));
    }
    if ct == "Course" {
        sqlx::query("UPDATE attachments a SET need_notify=true FROM courses c,folders f
           WHERE a.id=$1 AND c.id=a.context_id AND f.id=a.folder_id AND c.workflow_state='available' AND f.workflow_state='visible'")
           .bind(row.id).execute(env.pool).await?;
    }
    if folder.is_some() {
        fs::handle_duplicates(env.pool, &row, "overwrite", None, env.now()).await?;
    }
    // Attachment after_save: `delay.infer_encoding` for text content
    if fs::mimetype(&filename).contains("text") {
        let shard = env.current_shard_id().await?;
        let mut tx = env.pool.begin().await?;
        fs::enqueue_infer_encoding(&mut tx, row.id, shard, env.now())
            .await
            .map_err(|e| JobError::new(e.0))?;
        tx.commit().await?;
    }
    Ok(row.id)
}

type Archive = ZipArchive<Cursor<Vec<u8>>>;

// Check the directory before creating anything. Directory and ignored entries
// still count for quota, file ordering and progress in ZipFileStats.
fn positions(zip: &mut Archive, available: u64, base: i32) -> Result<Vec<i32>, JobError> {
    if zip.len() > 250_000 {
        return Err(JobError::new(
            "Zip File cannot have more than 250000 entries",
        ));
    }
    let mut entries = Vec::with_capacity(zip.len());
    let mut remaining = available;
    for index in 0..zip.len() {
        let entry = zip.by_index_raw(index).map_err(file_error)?;
        remaining = remaining
            .checked_sub(entry.size().max(512))
            .ok_or_else(|| JobError::new("Zip file would exceed quota limit"))?;
        entries.push((entry.name().map_err(file_error)?.into_owned(), index));
    }
    entries.sort_unstable();
    let mut positions = vec![0; entries.len()];
    for (offset, (_, index)) in entries.into_iter().enumerate() {
        positions[index] = base
            .checked_add(offset as i32)
            .ok_or_else(|| JobError::new("Attachment position overflow"))?;
    }
    Ok(positions)
}

fn extract(
    zip: &mut Archive,
    index: usize,
    remaining: &mut u64,
) -> Result<Option<(String, Vec<u8>)>, JobError> {
    let Ok(entry) = zip.by_index(index) else {
        return Ok(None);
    };
    let name = entry.name().map_err(file_error)?.into_owned();
    if entry.is_dir()
        || entry.is_symlink()
        || entry.enclosed_name().is_none()
        || name.contains('\\')
        || name
            .split('/')
            .any(|s| matches!(s, ".." | "." | "" | "__MACOSX" | "thumbs.db" | ".DS_Store"))
    {
        return Ok(None);
    }
    // Never pass the entry path to the filesystem. Even a lying directory
    // cannot force inflation past the remaining allowance.
    let size = entry.size();
    let mut bytes = vec![];
    if entry
        .take(size.min(*remaining).saturating_add(1))
        .read_to_end(&mut bytes)
        .is_err()
    {
        return Ok(None);
    }
    *remaining = remaining
        .checked_sub(bytes.len() as u64)
        .ok_or_else(|| JobError::new("Zip contents exceed course quota limit"))?;
    if bytes.len() as u64 != size {
        return Ok(None);
    }
    Ok(Some((name, bytes)))
}

async fn import<F>(
    env: &Env<'_>,
    cm: &mut Migration,
    pid: i64,
    download: impl FnOnce(String) -> F,
) -> Result<(), JobError>
where
    F: Future<Output = Result<canvas_http::HttpResponse, canvas_http::HttpError>>,
{
    let store = fs::LocalStore::from_env(env.local).map_err(|e| JobError::new(e.0))?;
    let ms = settings::yaml_hash_entries(cm.migration_settings.as_deref());
    let ct = cm
        .context_type
        .clone()
        .ok_or_else(|| JobError::not_found("Context"))?;
    let (quota, used) = files::get_quota(env.pool, &ct, cm.context_id, None).await?;
    let mut remaining = if quota > 0 {
        quota.saturating_sub(used).max(0) as u64
    } else {
        u64::MAX
    };
    let bytes = source(
        env,
        cm,
        &store,
        settings::hash_get(&ms, "file_url"),
        remaining,
        download,
    )
    .await?;
    let fid = match settings::hash_get(&ms, "folder_id") {
        Some(R::Int(id)) => *id,
        Some(R::Str(id)) => id.parse().map_err(file_error)?,
        _ => return Err(JobError::not_found("Folder")),
    };
    let root = files::folder_by_id(env.pool, fid)
        .await?
        .filter(|f| f.context_id == cm.context_id && f.context_type == ct)
        .ok_or_else(|| JobError::not_found("Folder"))?;
    let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(file_error)?;
    let base: Option<i32> = sqlx::query_scalar(
        "SELECT position FROM attachments WHERE context_type=$1 AND context_id=$2
        AND file_state='available' AND position IS NOT NULL ORDER BY id DESC LIMIT 1",
    )
    .bind(&ct)
    .bind(cm.context_id)
    .fetch_optional(env.pool)
    .await?;
    let positions = positions(&mut zip, remaining, base.unwrap_or(0))?;
    let immediate = matches!(
        settings::hash_get(&ms, "import_immediately"),
        Some(R::Bool(true))
    );
    for (index, position) in positions.into_iter().enumerate() {
        let Some((name, bytes)) = extract(&mut zip, index, &mut remaining)? else {
            continue;
        };
        let (folder, display) = if let Some((path, display)) = name.rsplit_once('/') {
            let full = format!("{}/{path}", root.full_name.as_deref().unwrap_or_default());
            let folder = files::assert_folder_path(
                env.pool,
                &ct,
                cm.context_id,
                cm.root_account_id.unwrap_or_default(),
                &full,
                env.now(),
            )
            .await?;
            (folder.id, display)
        } else {
            (fid, name.as_str())
        };
        let percent = 100. * (index + 1) as f64 / zip.len() as f64;
        let scaled = if immediate {
            50. + percent / 2.
        } else {
            percent
        };
        if scaled - cm.progress.unwrap_or_default() >= 1. {
            sqlx::query("UPDATE content_migrations SET progress=$2 WHERE id=$1")
                .bind(cm.id)
                .bind(scaled)
                .execute(env.pool)
                .await?;
            sqlx::query("UPDATE progresses SET completion=$2, updated_at=$3 WHERE id=$1")
                .bind(pid)
                .bind(scaled)
                .bind(env.now())
                .execute(env.pool)
                .await?;
            cm.progress = Some(scaled);
        }
        save(
            env,
            &store,
            cm,
            Some(folder),
            display,
            &bytes,
            Some(position),
        )
        .await?;
    }
    files::touch_context(env.pool, &ct, cm.context_id, env.now()).await?;
    Ok(())
}

async fn migration_error(
    env: &Env<'_>,
    call: &Call,
    id: i64,
    error: &JobError,
) -> Result<(), JobError> {
    let data = encode_ruby(&R::Hash(vec![
        (R::Str("inst.team".into()), R::Str("unknown".into())),
        (
            R::Str("process_type".into()),
            R::Str("BackgroundJob".into()),
        ),
        (
            R::Str("hostname".into()),
            R::Str(canvas_web_core::api::error_report::hostname()),
        ),
        (R::Str("pid".into()), R::Int(std::process::id().into())),
        (R::Str("job_tag".into()), R::Str(call.tag.clone())),
        (R::Str("id".into()), R::Int(call.job_id)),
        (R::Str("type".into()), R::Str("content_migration".into())),
        (
            R::Str("exception_message".into()),
            R::Str(error.message.clone()),
        ),
    ]));
    let report = canvas_db::llm_rows::insert_captured_error_report(
        env.pool,
        "content_migration",
        &error.message,
        &canvas_web_core::api::error_report::unknown_email(),
        &data,
        env.now(),
    )
    .await?;
    sqlx::query("INSERT INTO migration_issues (content_migration_id, issue_type, description, workflow_state, error_report_id, created_at, updated_at)
            VALUES ($1,'error','There was an unexpected error, please contact support.','active',$2,$3,$3)")
            .bind(id).bind(report).bind(env.now()).execute(env.pool).await?;
    Ok(())
}

pub(crate) const QTI: &str = "Canvas::Migration::Worker::QtiWorker#perform";

pub(super) async fn disabled_qti(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let Some(R::Int(id)) = call.field("migration_id") else {
        return Err(JobError::new("Expected migration_id"));
    };
    let Some(cm) = db::content_migration_by_id(env.pool, *id).await? else {
        return Ok(());
    };
    let pid = db::reset_or_create_progress(
        env.pool,
        "ContentMigration",
        *id,
        "content_migration",
        cm.user_id,
        "queued",
        env.now(),
    )
    .await?
    .id;
    progress::fire(
        &mut *env.pool.acquire().await?,
        pid,
        Event::Start,
        env.now(),
    )
    .await?;
    let ms = settings::yaml_hash_entries(cm.migration_settings.as_deref());
    let initial = if matches!(
        settings::hash_get(&ms, "import_immediately"),
        Some(R::Bool(true))
    ) {
        0.5
    } else {
        1.0
    };
    super::db::set_progress_completion(&mut *env.pool.acquire().await?, pid, initial).await?;
    let error = JobError::new("Can't export QTI without the python converter tool installed.");
    migration_error(env, call, *id, &error).await?;
    progress::fire(&mut *env.pool.acquire().await?, pid, Event::Fail, env.now()).await?;
    db::update_content_migration(
        env.pool,
        *id,
        "failed",
        cm.migration_settings.as_deref(),
        cm.started_at,
        Some(env.now()),
        cm.source_course_id,
        cm.attachment_id,
        Some(initial),
        env.now(),
    )
    .await?;
    if let Some(ct) = cm.context_type.as_deref() {
        db::unblock_next_queued_migration(env.pool, ct, cm.context_id, env.now()).await?;
    }
    // QtiWorker rescues conversion exceptions after fail_with_error!.
    Ok(())
}
