//! `EpubExport` and `WebZipExport` offline content export pipeline:
//! - `EpubExport#export`, `EpubExport#mark_exported`, `EpubExport#generate`, `EpubExport#convert_to_epub`
//! - `WebZipExport#export`, `WebZipExport#mark_exported`, `WebZipExport#generate`, `WebZipExport#convert_to_offline_web_zip`
//! - `CC::Exporter::Epub` (EPUB 3.0 book + unsupported files zip)
//! - `CC::Exporter::WebZip` (offline HTML viewer bundle + `window.COURSE_DATA`)

use super::key_on_shard;
use super::links::ExportLinkContext;
use super::manifest::child;
use canvas_core::yaml::{RubyValue as R, encode_ruby};
use canvas_db::{files_store as files, modules_rows as mdb};
use canvas_jobs::{
    queue::priority,
    ruby::{PerformableMethod, RubyJob, RubyOptions, Sender, enqueue, shard_id_from_default},
    worker::{Env, JobError},
};
use canvas_web_core::{
    file_store as fs,
    redirect::html_escape,
    routes::{calendar::tz::CalTz, migrations as settings},
};
use chrono::{Datelike, NaiveDate, NaiveDateTime};
use regex::Regex;
use roxmltree::{Document, Node};
use serde_json::{Map, Value, json};
use sqlx::{PgPool, Row};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::io::{Cursor, Read, Write as _};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

const EPUB_CSS: &str = r#"  * {
    font-family: helvetica, arial, sans-serif !important;
    color: #333;
  }
  h1 {
    text-align: center;
    color: white;
    background-color: #0081bd;
    font-weight: 300;
    padding: 10px;
    margin-bottom: 0px;
  }
  h2 {
    font-weight: 300;
  }
  h4 {
    margin-bottom: 0px;
  }
  ul {
    list-style-type: none;
    padding: 0px;
  }
  a{
    color: #33802a;
    text-decoration: none;
  }
  img{
    max-width: 90%;
    width: auto;
    max-height: 90%;
    height: auto;
  }
  video{
    max-width: 90%;
    width: auto;
    max-height: 90%;
    height: auto;
  }
  .item_details {
    border: 1px solid #ccc;
    background-color: #eee;
    padding: 0px 1em;
  }"#;

#[derive(Clone, Debug)]
struct EpubExportRow {
    id: i64,
    kind: Option<String>,
    course_id: i64,
    user_id: i64,
    content_export_id: Option<i64>,
    workflow_state: String,
    created_at: NaiveDateTime,
}

impl EpubExportRow {
    fn is_web_zip(&self) -> bool {
        self.kind.as_deref() == Some("WebZipExport")
    }

    fn class_name(&self) -> &'static str {
        if self.is_web_zip() {
            "WebZipExport"
        } else {
            "EpubExport"
        }
    }
}

async fn load_epub_export(pool: &PgPool, id: i64) -> Result<Option<EpubExportRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT id, type, course_id, user_id, content_export_id,
                COALESCE(workflow_state, 'created') AS workflow_state, created_at
         FROM epub_exports WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| EpubExportRow {
        id: r.get("id"),
        kind: r.get("type"),
        course_id: r.get("course_id"),
        user_id: r.get("user_id"),
        content_export_id: r.get("content_export_id"),
        workflow_state: r.get("workflow_state"),
        created_at: r.get("created_at"),
    }))
}

async fn resolve_shard_id(pool: &PgPool, shard_id: Option<i64>) -> Result<Option<i64>, sqlx::Error> {
    if shard_id.is_some() {
        return Ok(shard_id);
    }
    let default_shard = canvas_db::default_shard_id(pool).await?;
    Ok(shard_id_from_default(default_shard))
}

fn global_id_for(id: i64, shard_id: Option<i64>) -> i64 {
    match shard_id {
        Some(s) if s > 0 => s * canvas_core::id::IDS_PER_SHARD + id,
        _ => id,
    }
}

/// Called from `ContentExport#export` `ensure` block (both success & failure).
pub async fn enqueue_mark_exported_for_content_export(
    env: &Env<'_>,
    content_export_id: i64,
    shard_id: Option<i64>,
) -> Result<(), sqlx::Error> {
    let row: Option<(i64, Option<String>)> = sqlx::query_as(
        "SELECT id, type FROM epub_exports WHERE content_export_id = $1 ORDER BY id DESC LIMIT 1",
    )
    .bind(content_export_id)
    .fetch_optional(env.pool)
    .await?;
    let Some((epub_id, kind)) = row else {
        return Ok(());
    };
    let class = if kind.as_deref() == Some("WebZipExport") {
        "WebZipExport"
    } else {
        "EpubExport"
    };
    let shard = resolve_shard_id(env.pool, shard_id).await?;
    let pm = PerformableMethod::on_record(class, epub_id, "mark_exported")
        .sender(Sender::SelfObject);
    let opts = RubyOptions {
        priority: priority::LOW,
        shard_id: shard,
        ..Default::default()
    };
    let mut conn = env.pool.acquire().await?;
    enqueue(&mut *conn, &RubyJob::PerformableMethod(pm), &opts, env.now())
        .await
        .map_err(|e| sqlx::Error::Protocol(format!("{e:?}")))?;
    Ok(())
}

/// Update `epub_export.job_progress` scaled to 80% when `ContentExport` advances progress.
pub async fn update_progress_from_content_export(
    pool: &PgPool,
    content_export_id: i64,
    val: i32,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let epub_id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM epub_exports WHERE content_export_id = $1 ORDER BY id DESC LIMIT 1",
    )
    .bind(content_export_id)
    .fetch_optional(pool)
    .await?;
    let Some(eid) = epub_id else {
        return Ok(());
    };
    let scaled = ((val as f64) * 0.8).trunc() as f64;
    sqlx::query(
        "UPDATE progresses SET completion = $2, updated_at = $3
         WHERE context_type = 'EpubExport' AND context_id = $1",
    )
    .bind(eid)
    .bind(scaled)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

/// `EpubExport#export` and `WebZipExport#export`.
pub async fn run_epub_export(
    env: &Env<'_>,
    id: i64,
    is_web_zip_tag: bool,
    shard_id: Option<i64>,
) -> Result<(), JobError> {
    let row = load_epub_export(env.pool, id)
        .await?
        .ok_or_else(|| JobError::not_found("EpubExport"))?;
    let shard = resolve_shard_id(env.pool, shard_id).await?;
    let is_web_zip = is_web_zip_tag || row.is_web_zip();

    if is_web_zip {
        let progress = compute_and_advance_module_progress(env, row.course_id, row.user_id, true).await?;
        let cache_key = format!("web_zip_export_user_progress_rust_{}", global_id_for(row.id, shard));
        cache_write_json(&cache_key, &progress).await;
    }

    // `ContentExport#can_use_global_identifiers?`
    let has_local: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM content_exports
            WHERE context_type = 'Course' AND context_id = $1
              AND export_type IN ('common_cartridge','course_copy','master_course_copy','qti','quizzes2')
              AND global_identifiers = false
        )",
    )
    .bind(row.course_id)
    .fetch_one(env.pool)
    .await?;
    let global_identifiers = !has_local;

    let selected_content = R::HashWithIndifferentAccess(vec![(R::Str("everything".into()), R::Bool(true))]);
    let ce_settings = encode_ruby(&R::HashWithIndifferentAccess(vec![(
        R::Str("selected_content".into()),
        selected_content,
    )]));

    let ce_id: i64 = sqlx::query_scalar(
        "INSERT INTO content_exports (
            context_type, context_id, user_id, export_type, settings, progress,
            workflow_state, global_identifiers, created_at, updated_at
         ) VALUES ('Course', $1, $2, 'common_cartridge', $3, 0, 'created', $4, $5, $5)
         RETURNING id",
    )
    .bind(row.course_id)
    .bind(row.user_id)
    .bind(&ce_settings)
    .bind(global_identifiers)
    .bind(env.now())
    .fetch_one(env.pool)
    .await?;

    sqlx::query(
        "UPDATE epub_exports SET content_export_id = $2, workflow_state = 'exporting', updated_at = $3
         WHERE id = $1",
    )
    .bind(row.id)
    .bind(ce_id)
    .bind(env.now())
    .execute(env.pool)
    .await?;

    // Start job_progress
    sqlx::query(
        "UPDATE progresses SET workflow_state = 'running', updated_at = $2
         WHERE context_type = 'EpubExport' AND context_id = $1 AND workflow_state = 'queued'",
    )
    .bind(row.id)
    .bind(env.now())
    .execute(env.pool)
    .await?;

    let pm = PerformableMethod::on_record("ContentExport", ce_id, "export")
        .permanent_fail_cb("fail_with_error!")
        .sender(Sender::SelfObject);
    let opts = RubyOptions {
        priority: priority::LOW,
        max_attempts: 1,
        shard_id: shard,
        ..Default::default()
    };
    let mut conn = env.pool.acquire().await?;
    enqueue(&mut *conn, &RubyJob::PerformableMethod(pm), &opts, env.now())
        .await
        .map_err(|e| JobError::new(format!("{e:?}")))?;
    Ok(())
}

/// `EpubExport#mark_exported` and `WebZipExport#mark_exported`.
pub async fn run_mark_exported(
    env: &Env<'_>,
    id: i64,
    shard_id: Option<i64>,
) -> Result<(), JobError> {
    let row = load_epub_export(env.pool, id)
        .await?
        .ok_or_else(|| JobError::not_found("EpubExport"))?;
    let ce_state: Option<String> = match row.content_export_id {
        Some(ce_id) => sqlx::query_scalar("SELECT workflow_state FROM content_exports WHERE id = $1")
            .bind(ce_id)
            .fetch_optional(env.pool)
            .await?,
        None => None,
    };
    if ce_state.as_deref() == Some("failed") {
        mark_as_failed(env, row.id).await?;
        return Ok(());
    }
    sqlx::query("UPDATE epub_exports SET workflow_state = 'exported', updated_at = $2 WHERE id = $1")
        .bind(row.id)
        .bind(env.now())
        .execute(env.pool)
        .await?;
    sqlx::query(
        "UPDATE progresses SET completion = 80, updated_at = $2
         WHERE context_type = 'EpubExport' AND context_id = $1",
    )
    .bind(row.id)
    .bind(env.now())
    .execute(env.pool)
    .await?;

    let shard = resolve_shard_id(env.pool, shard_id).await?;
    let mut pm = PerformableMethod::on_record(row.class_name(), row.id, "generate")
        .sender(Sender::SelfObject);
    if !row.is_web_zip() {
        pm = pm.permanent_fail_cb("mark_as_failed");
    }
    let opts = RubyOptions {
        priority: priority::LOW,
        shard_id: shard,
        ..Default::default()
    };
    let mut conn = env.pool.acquire().await?;
    enqueue(&mut *conn, &RubyJob::PerformableMethod(pm), &opts, env.now())
        .await
        .map_err(|e| JobError::new(format!("{e:?}")))?;
    Ok(())
}

/// `EpubExport#generate` and `WebZipExport#generate`.
pub async fn run_generate(
    env: &Env<'_>,
    id: i64,
    is_web_zip_tag: bool,
    shard_id: Option<i64>,
) -> Result<(), JobError> {
    let row = load_epub_export(env.pool, id)
        .await?
        .ok_or_else(|| JobError::not_found("EpubExport"))?;
    sqlx::query(
        "UPDATE progresses SET completion = 90, updated_at = $2
         WHERE context_type = 'EpubExport' AND context_id = $1",
    )
    .bind(row.id)
    .bind(env.now())
    .execute(env.pool)
    .await?;
    sqlx::query("UPDATE epub_exports SET workflow_state = 'generating', updated_at = $2 WHERE id = $1")
        .bind(row.id)
        .bind(env.now())
        .execute(env.pool)
        .await?;

    let shard = resolve_shard_id(env.pool, shard_id).await?;
    let is_web_zip = is_web_zip_tag || row.is_web_zip();
    let (class, method) = if is_web_zip {
        ("WebZipExport", "convert_to_offline_web_zip")
    } else {
        ("EpubExport", "convert_to_epub")
    };
    let pm = PerformableMethod::on_record(class, row.id, method).sender(Sender::SelfObject);
    let opts = RubyOptions {
        priority: priority::LOW,
        shard_id: shard,
        ..Default::default()
    };
    let mut conn = env.pool.acquire().await?;
    enqueue(&mut *conn, &RubyJob::PerformableMethod(pm), &opts, env.now())
        .await
        .map_err(|e| JobError::new(format!("{e:?}")))?;
    Ok(())
}

pub async fn mark_as_generated(env: &Env<'_>, id: i64) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE progresses SET workflow_state = 'completed', completion = 100, updated_at = $2
         WHERE context_type = 'EpubExport' AND context_id = $1 AND workflow_state = 'running'",
    )
    .bind(id)
    .bind(env.now())
    .execute(env.pool)
    .await?;
    sqlx::query("UPDATE epub_exports SET workflow_state = 'generated', updated_at = $2 WHERE id = $1")
        .bind(id)
        .bind(env.now())
        .execute(env.pool)
        .await?;
    Ok(())
}

pub async fn mark_as_failed(env: &Env<'_>, id: i64) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE progresses SET workflow_state = 'failed', updated_at = $2
         WHERE context_type = 'EpubExport' AND context_id = $1
           AND workflow_state IN ('queued', 'running')",
    )
    .bind(id)
    .bind(env.now())
    .execute(env.pool)
    .await?;
    sqlx::query("UPDATE epub_exports SET workflow_state = 'failed', updated_at = $2 WHERE id = $1")
        .bind(id)
        .bind(env.now())
        .execute(env.pool)
        .await?;
    Ok(())
}

async fn store_epub_attachment(
    env: &Env<'_>,
    store: &fs::LocalStore,
    epub_export_id: i64,
    root_account_id: i64,
    filename: &str,
    content_type: &str,
    bytes: &[u8],
) -> Result<i64, JobError> {
    let md5 = fs::md5_hex(bytes);
    let att_root = crate::job_handlers::attachment_root(env.pool, root_account_id).await?;
    let row = files::insert_attachment_at_position(
        env.pool,
        &files::NewAttachment {
            context_type: "EpubExport",
            context_id: epub_export_id,
            root_account_id: att_root,
            folder_id: None,
            user_id: None,
            filename,
            display_name: filename,
            content_type,
            uuid: &fs::generate_uuid(),
            locked: false,
            file_state: "available",
            workflow_state: "processed",
            category: "uncategorized",
            namespace: Some(&format!("account_{att_root}")),
            size: Some(bytes.len() as i64),
            md5: Some(&md5),
            now: env.now(),
        },
        None,
    )
    .await?;
    if let Err(e) = store.store_attachment(env.pool, &row, bytes, env.now()).await {
        let _ = sqlx::query("DELETE FROM attachments WHERE id = $1")
            .bind(row.id)
            .execute(env.pool)
            .await;
        return Err(JobError::new(e.to_string()));
    }
    Ok(row.id)
}

async fn load_cartridge_bytes(
    pool: &PgPool,
    store: &fs::LocalStore,
    content_export_id: i64,
    now: NaiveDateTime,
) -> Result<(Vec<u8>, bool), JobError> {
    let ce: (Option<i64>, bool) = sqlx::query_as(
        "SELECT attachment_id, COALESCE(global_identifiers, false) FROM content_exports WHERE id = $1",
    )
    .bind(content_export_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| JobError::not_found("ContentExport"))?;
    let att_id = ce
        .0
        .ok_or_else(|| JobError::new("ContentExport has no attachment"))?;
    let att = sqlx::query_as::<_, files::AttachmentRow>("SELECT * FROM attachments WHERE id = $1")
        .bind(att_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| JobError::not_found("Attachment"))?;
    let bytes = store
        .read_attachment(pool, &att, now)
        .await
        .map_err(|e| JobError::new(format!("Failed to read cartridge attachment: {e}")))?;
    Ok((bytes, ce.1))
}

async fn infer_locale(pool: &PgPool, course_id: i64, user_id: i64, account_id: i64) -> String {
    let course_loc: Option<String> = sqlx::query_scalar("SELECT locale FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .flatten();
    if let Some(l) = course_loc.filter(|s| !s.is_empty()) {
        return l;
    }
    let user_loc: Option<String> = sqlx::query_scalar("SELECT locale FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .flatten();
    if let Some(l) = user_loc.filter(|s| !s.is_empty()) {
        return l;
    }
    let mut cur = Some(account_id);
    while let Some(aid) = cur {
        let row: Option<(Option<String>, Option<i64>)> =
            sqlx::query_as("SELECT default_locale, parent_account_id FROM accounts WHERE id = $1")
                .bind(aid)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten();
        match row {
            Some((Some(l), _)) if !l.is_empty() => return l,
            Some((_, parent)) => cur = parent,
            None => break,
        }
    }
    "en".to_string()
}

/// `EpubExport#convert_to_epub`.
pub async fn run_convert_to_epub(env: &Env<'_>, id: i64) -> Result<(), JobError> {
    let row = load_epub_export(env.pool, id)
        .await?
        .ok_or_else(|| JobError::not_found("EpubExport"))?;
    let res = convert_to_epub_inner(env, &row).await;
    match res {
        Ok(()) => {
            mark_as_generated(env, row.id).await?;
            Ok(())
        }
        Err(e) => {
            let _ = mark_as_failed(env, row.id).await;
            Err(e)
        }
    }
}

async fn convert_to_epub_inner(env: &Env<'_>, row: &EpubExportRow) -> Result<(), JobError> {
    let ce_id = row
        .content_export_id
        .ok_or_else(|| JobError::new("EpubExport has no content_export"))?;
    let course_row: (i64, i64, Option<String>) = sqlx::query_as(
        "SELECT account_id, root_account_id, settings FROM courses WHERE id = $1",
    )
    .bind(row.course_id)
    .fetch_optional(env.pool)
    .await?
    .ok_or_else(|| JobError::not_found("Course"))?;
    let c_entries = settings::yaml_hash_entries(course_row.2.as_deref());
    let sort_by_content = match settings::hash_get(&c_entries, "organize_epub_by_content_type") {
        Some(R::Bool(true)) => true,
        Some(R::Str(s)) => matches!(s.as_str(), "true" | "1"),
        _ => false,
    };
    let locale = infer_locale(env.pool, row.course_id, row.user_id, course_row.0).await;
    let store = fs::LocalStore::from_env(env.local).map_err(|e| JobError::new(e.0))?;
    let (imscc_bytes, _) = load_cartridge_bytes(env.pool, &store, ce_id, env.now()).await?;

    let built = build_epub_and_files_zip(&imscc_bytes, sort_by_content, &locale, env.now())?;
    store_epub_attachment(
        env,
        &store,
        row.id,
        course_row.1,
        &built.epub_filename,
        "application/epub+zip",
        &built.epub_bytes,
    )
    .await?;
    if let Some((zip_name, zip_bytes)) = built.unsupported_zip {
        store_epub_attachment(
            env,
            &store,
            row.id,
            course_row.1,
            &zip_name,
            "application/zip",
            &zip_bytes,
        )
        .await?;
    }
    Ok(())
}

/// `WebZipExport#convert_to_offline_web_zip`.
pub async fn run_convert_to_offline_web_zip(
    env: &Env<'_>,
    id: i64,
    shard_id: Option<i64>,
) -> Result<(), JobError> {
    let row = load_epub_export(env.pool, id)
        .await?
        .ok_or_else(|| JobError::not_found("EpubExport"))?;
    let res = convert_to_web_zip_inner(env, &row, shard_id).await;
    match res {
        Ok(()) => {
            mark_as_generated(env, row.id).await?;
            Ok(())
        }
        Err(e) => {
            let _ = mark_as_failed(env, row.id).await;
            Err(e)
        }
    }
}

// ---------------------------------------------------------------------------
// Redis cache helpers for WebZipExport user progress
// ---------------------------------------------------------------------------

async fn cache_write_json(key: &str, val: &HashMap<i64, ModuleProgress>) {
    let Some(app) = crate::job_handlers::try_app() else {
        return;
    };
    if let Ok(json_str) = serde_json::to_string(val) {
        let _ = canvas_web_core::throttle::redis(app, &["SET", key, &json_str, "EX", "14400"]).await;
    }
}

async fn cache_read_json(key: &str) -> Option<HashMap<i64, ModuleProgress>> {
    let app = crate::job_handlers::try_app()?;
    let resp = canvas_web_core::throttle::redis(app, &["GET", key]).await?;
    let raw = resp.first()?;
    if raw.is_empty() {
        return None;
    }
    serde_json::from_str(raw).ok()
}

// ---------------------------------------------------------------------------
// MustViewModuleProgressor
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct ModuleProgress {
    status: String,
    items: HashMap<i64, bool>,
}

async fn compute_and_advance_module_progress(
    env: &Env<'_>,
    course_id: i64,
    user_id: i64,
    advance: bool,
) -> Result<HashMap<i64, ModuleProgress>, JobError> {
    let mods = mdb::course_modules(env.pool, course_id, false).await?;
    let mut out: HashMap<i64, ModuleProgress> = HashMap::new();
    if mods.is_empty() {
        return Ok(out);
    }

    // Check whether user has an active student enrollment in the course.
    let is_student: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM enrollments
            WHERE course_id = $1 AND user_id = $2
              AND type = 'StudentEnrollment'
              AND workflow_state IN ('active', 'invited', 'creation_pending', 'completed')
        )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(env.pool)
    .await?;

    let mod_ids: Vec<i64> = mods.iter().map(|m| m.id).collect();
    let tags = mdb::context_module_tags_for_modules(env.pool, &mod_ids, false).await?;

    // Load existing progressions
    let prog_rows: Vec<(i64, i64, String, Option<String>)> = sqlx::query_as(
        "SELECT id, context_module_id, COALESCE(workflow_state, 'unlocked'), requirements_met
         FROM context_module_progressions
         WHERE context_module_id = ANY($1) AND user_id = $2",
    )
    .bind(&mod_ids)
    .bind(user_id)
    .fetch_all(env.pool)
    .await?;
    let mut prog_by_mod: HashMap<i64, (i64, String, Option<String>)> = prog_rows
        .into_iter()
        .map(|(id, mid, ws, rm)| (mid, (id, ws, rm)))
        .collect();

    // First pass: capture current_progress (creating/evaluating progressions for enrolled students).
    for cm in &mods {
        let cm_tags: Vec<&mdb::ContentTagRow> = tags
            .iter()
            .filter(|t| t.context_module_id == Some(cm.id))
            .collect();
        let reqs = mdb::parse_completion_requirements(cm.completion_requirements.as_deref())
            .unwrap_or_default();
        let prereqs = mdb::parse_prerequisites(cm.prerequisites.as_deref()).unwrap_or_default();

        let (status, met_ids) = if is_student {
            let (pid, _old_ws, old_rm) = if let Some(existing) = prog_by_mod.get(&cm.id).cloned() {
                existing
            } else {
                let id: i64 = sqlx::query_scalar(
                    "INSERT INTO context_module_progressions
                        (context_module_id, user_id, workflow_state, current, created_at, updated_at)
                     VALUES ($1, $2, 'unlocked', false, $3, $3)
                     RETURNING id",
                )
                .bind(cm.id)
                .bind(user_id)
                .bind(env.now())
                .fetch_one(env.pool)
                .await?;
                let tup = (id, "unlocked".to_string(), None);
                prog_by_mod.insert(cm.id, tup.clone());
                tup
            };
            let met = mdb::parse_requirements_met(old_rm.as_deref()).unwrap_or_default();
            let met_set: HashSet<i64> = met.iter().map(|r| r.id).collect();
            let time_locked = cm.unlock_at.is_some_and(|u| u > env.now().into());
            let prereq_locked = prereqs.iter().any(|p| {
                out.get(&p.id)
                    .map(|mp| mp.status != "completed")
                    .unwrap_or(false)
            });
            let eval_state = if time_locked || prereq_locked {
                "locked"
            } else if reqs.is_empty() {
                "completed"
            } else {
                let needed = cm.requirement_count.unwrap_or(reqs.len() as i32) as usize;
                let satisfied = reqs.iter().filter(|r| met_set.contains(&r.id)).count();
                if satisfied >= needed {
                    "completed"
                } else if satisfied > 0 {
                    "started"
                } else {
                    "unlocked"
                }
            };
            sqlx::query(
                "UPDATE context_module_progressions
                 SET workflow_state = $2,
                     completed_at = CASE WHEN $2 = 'completed' THEN COALESCE(completed_at, $3) ELSE completed_at END,
                     evaluated_at = $3, updated_at = $3
                 WHERE id = $1",
            )
            .bind(pid)
            .bind(eval_state)
            .bind(env.now())
            .execute(env.pool)
            .await?;
            (eval_state.to_string(), met_set)
        } else {
            let time_locked = cm.unlock_at.is_some_and(|u| u > env.now().into());
            let state = if time_locked { "locked" } else { "unlocked" };
            (state.to_string(), HashSet::new())
        };

        let mut item_map = HashMap::new();
        for t in &cm_tags {
            item_map.insert(t.id, met_ids.contains(&t.id));
        }
        out.insert(
            cm.id,
            ModuleProgress {
                status,
                items: item_map,
            },
        );
    }

    // Second pass: `make_progress` marks `must_view` items as read for students.
    if advance && is_student {
        for cm in &mods {
            let Some((pid, _, old_rm)) = prog_by_mod.get(&cm.id).cloned() else {
                continue;
            };
            let reqs = mdb::parse_completion_requirements(cm.completion_requirements.as_deref())
                .unwrap_or_default();
            let mut met = mdb::parse_requirements_met(old_rm.as_deref()).unwrap_or_default();
            let mut changed = false;
            let cm_tags: Vec<&mdb::ContentTagRow> = tags
                .iter()
                .filter(|t| t.context_module_id == Some(cm.id))
                .collect();
            for t in cm_tags {
                if t.workflow_state != "active" {
                    continue;
                }
                if met.iter().any(|r| r.id == t.id) {
                    continue;
                }
                let is_must_view = reqs.iter().any(|r| r.id == t.id && r.kind == "must_view");
                if !is_must_view {
                    if cm.require_sequential_progress == Some(true) {
                        break;
                    }
                    continue;
                }
                met.push(mdb::RequirementMet {
                    id: t.id,
                    kind: "must_view".to_string(),
                    min_score: None,
                    min_percentage: None,
                });
                changed = true;
            }
            if changed {
                let yaml = mdb::dump_requirements_met(&met);
                let met_set: HashSet<i64> = met.iter().map(|r| r.id).collect();
                let needed = cm.requirement_count.unwrap_or(reqs.len() as i32) as usize;
                let satisfied = reqs.iter().filter(|r| met_set.contains(&r.id)).count();
                let new_state = if satisfied >= needed {
                    "completed"
                } else {
                    "started"
                };
                sqlx::query(
                    "UPDATE context_module_progressions
                     SET requirements_met = $2, workflow_state = $3,
                         completed_at = CASE WHEN $3 = 'completed' THEN COALESCE(completed_at, $4) ELSE completed_at END,
                         evaluated_at = $4, updated_at = $4
                     WHERE id = $1",
                )
                .bind(pid)
                .bind(&yaml)
                .bind(new_state)
                .bind(env.now())
                .execute(env.pool)
                .await?;
            }
        }
    }

    Ok(out)
}

// ---------------------------------------------------------------------------
// CC -> Intermediate JSON (`CartridgeConverter`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct CartridgeFile {
    identifier: String,
    local_path: String,
    file_name: String,
    zip_path: String,
    media_type: Option<String>,
    bytes: Vec<u8>,
}

#[derive(Clone, Debug)]
struct CartridgePage {
    identifier: String,
    title: String,
    front_page: bool,
    text: String,
    href: String,
}

#[derive(Clone, Debug)]
struct CartridgeAssignment {
    identifier: String,
    title: String,
    description: String,
    due_at: Option<String>,
    lock_at: Option<String>,
    unlock_at: Option<String>,
    points_possible: Option<f64>,
    grading_type: Option<String>,
    submission_types: Vec<String>,
    href: String,
}

#[derive(Clone, Debug)]
struct CartridgeTopic {
    identifier: String,
    title: String,
    description: String,
    href: String,
    assignment: Option<CartridgeAssignment>,
}

#[derive(Clone, Debug)]
struct CartridgeAnnouncement {
    identifier: String,
    title: String,
    description: String,
}

#[derive(Clone, Debug)]
struct CartridgeQuiz {
    identifier: String,
    title: String,
    description: String,
    due_at: Option<String>,
    lock_at: Option<String>,
    unlock_at: Option<String>,
    points_possible: Option<f64>,
    href: String,
}

#[derive(Clone, Debug)]
struct CartridgeModuleItem {
    identifier: String,
    linked_resource_id: String,
    linked_resource_type: String,
    title: String,
    href: Option<String>,
    text: Option<String>,
    description: Option<String>,
    due_at: Option<String>,
    lock_at: Option<String>,
    unlock_at: Option<String>,
    points_possible: Option<f64>,
    grading_type: Option<String>,
    submission_types: Vec<String>,
    assignment: Option<CartridgeAssignment>,
    local_path: Option<String>,
    file_name: Option<String>,
}

#[derive(Clone, Debug)]
struct CartridgeModulePrereq {
    title: String,
}

#[derive(Clone, Debug)]
struct CartridgeModule {
    identifier: String,
    title: String,
    locked: bool,
    unlock_at: Option<i64>,
    time_lock: bool,
    prerequisites: Vec<CartridgeModulePrereq>,
    items: Vec<CartridgeModuleItem>,
}

#[derive(Clone, Debug)]
struct SyllabusItem {
    title: String,
    identifier: String,
    due_at: Option<String>,
    href: Option<String>,
}

#[derive(Clone, Debug)]
struct ConvertedCartridge {
    title: String,
    files: Vec<CartridgeFile>,
    unsupported_files: Vec<CartridgeFile>,
    pages: Vec<CartridgePage>,
    assignments: Vec<CartridgeAssignment>,
    topics: Vec<CartridgeTopic>,
    announcements: Vec<CartridgeAnnouncement>,
    quizzes: Vec<CartridgeQuiz>,
    modules: Vec<CartridgeModule>,
    syllabus: Vec<SyllabusItem>,
}

fn node_text<'a>(node: Node<'a, '_>, name: &str) -> Option<String> {
    node.descendants()
        .find(|n| n.is_element() && n.tag_name().name() == name)
        .map(|n| n.text().unwrap_or("").to_string())
        .filter(|s| !s.is_empty())
}

fn child_text(node: Node<'_, '_>, name: &str) -> Option<String> {
    child(node, name)
        .map(|n| n.text().unwrap_or("").to_string())
        .filter(|s| !s.is_empty())
}

fn bool_text(node: Node<'_, '_>, name: &str) -> bool {
    node_text(node, name)
        .map(|s| s.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

fn grading_type_label(raw: &str) -> Option<String> {
    let s = match raw {
        "pass_fail" => "Pass/Fail",
        "percent" => "Percentage",
        "letter_grade" => "Letter Grade",
        "gpa_scale" => "GPA Scale",
        "points" => "Points",
        "not_graded" => "Not Graded",
        _ => return None,
    };
    Some(s.to_string())
}

fn submission_type_label(raw: &str) -> Option<String> {
    let s = match raw {
        "online_quiz" => "Quiz",
        "online_upload" => "Online Upload",
        "online_text_entry" => "Online Text Entry",
        "online_url" => "Online URL",
        "discussion_topic" => "Discussion Topic",
        "media_recording" => "Media Recording",
        "on_paper" => "On Paper",
        "external_tool" => "External Tool",
        _ => return None,
    };
    Some(s.to_string())
}

fn cgi_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => out.push(b as char),
            b' ' => out.push('+'),
            _ => {
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    out
}

fn cgi_unescape(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
                && let Ok(v) = u8::from_str_radix(hex, 16)
            {
                out.push(v);
                i += 3;
                continue;
            }
            out.push(bytes[i]);
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parameterize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_dash = true;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

fn path_safe(s: &str) -> String {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^a-zA-Z0-9\-_]+").unwrap());
    RE.replace_all(s, "-").into_owned()
}

fn filename_prefix(title: &str, now: NaiveDateTime) -> String {
    let safe = path_safe(title);
    let truncated: String = safe.chars().take(200).collect();
    let ts = now.format("%Y-%b-%d_%H-%M-%S-%3f");
    format!("{truncated}-{ts}")
}

fn epub_media_type(path: &str) -> Option<String> {
    let ext = Path::new(path).extension().and_then(|e| e.to_str())?;
    match ext {
        "mp3" => Some("audio/basic".to_string()),
        "m4v" | "mp4" => Some("video/mpg".to_string()),
        "jpg" | "png" | "gif" | "jpeg" => Some(format!("image/{ext}")),
        _ => None,
    }
}

fn extract_html_title_body_meta(html: &str) -> (String, String, HashMap<String, String>) {
    let mut title = String::new();
    let mut meta = HashMap::new();
    let mut body = String::new();

    if let Ok(doc) = Document::parse(html) {
        let root = doc.root_element();
        if let Some(head) = child(root, "head") {
            if let Some(t) = child(head, "title") {
                title = t.text().unwrap_or("").to_string();
            }
            for m in head.children().filter(|n| n.is_element() && n.tag_name().name() == "meta") {
                if let (Some(k), Some(v)) = (m.attribute("name"), m.attribute("content")) {
                    meta.insert(k.to_string(), v.to_string());
                }
            }
        }
        if let Some(b) = child(root, "body") {
            if let (Some(first), Some(last)) = (b.first_child(), b.last_child()) {
                body = html[first.range().start..last.range().end].to_string();
            }
        }
        return (title, body, meta);
    }

    // Regex fallback for non-strict HTML
    static TITLE_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?is)<title[^>]*>(.*?)</title>").unwrap());
    static META_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)<meta[^>]*name=["']([^"']+)["'][^>]*content=["']([^"']*)["'][^>]*/?>"#)
            .unwrap()
    });
    static BODY_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?is)<body[^>]*>(.*?)</body>").unwrap());
    if let Some(c) = TITLE_RE.captures(html) {
        title = html_unescape(&c[1]);
    }
    for c in META_RE.captures_iter(html) {
        meta.insert(c[1].to_string(), html_unescape(&c[2]));
    }
    if let Some(c) = BODY_RE.captures(html) {
        body = c[1].to_string();
    }
    (title, body, meta)
}

fn html_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn parse_assignment_meta(
    meta_node: Node<'_, '_>,
    description: String,
    syllabus: &mut Vec<SyllabusItem>,
) -> CartridgeAssignment {
    let identifier = meta_node
        .attribute("identifier")
        .unwrap_or_default()
        .to_string();
    let title = child_text(meta_node, "title").unwrap_or_default();
    let due_at = child_text(meta_node, "due_at");
    let lock_at = child_text(meta_node, "lock_at");
    let unlock_at = child_text(meta_node, "unlock_at");
    let points_possible = child_text(meta_node, "points_possible").and_then(|s| s.parse::<f64>().ok());
    let grading_type = child_text(meta_node, "grading_type").and_then(|s| grading_type_label(&s));
    let submission_types = child_text(meta_node, "submission_types")
        .map(|s| {
            s.split(',')
                .filter_map(|t| submission_type_label(t.trim()))
                .collect()
        })
        .unwrap_or_default();
    let href = format!("assignments.xhtml#{identifier}");
    if !identifier.is_empty() {
        syllabus.push(SyllabusItem {
            title: title.clone(),
            identifier: identifier.clone(),
            due_at: due_at.clone(),
            href: Some(href.clone()),
        });
    }
    CartridgeAssignment {
        identifier,
        title,
        description,
        due_at,
        lock_at,
        unlock_at,
        points_possible,
        grading_type,
        submission_types,
        href,
    }
}

fn convert_cartridge(
    imscc_bytes: &[u8],
    is_web_zip: bool,
    now: NaiveDateTime,
) -> Result<ConvertedCartridge, JobError> {
    let mut archive = ZipArchive::new(Cursor::new(imscc_bytes))
        .map_err(|e| JobError::new(format!("Invalid imscc archive: {e}")))?;
    let mut zip_entries: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for i in 0..archive.len() {
        let mut f = archive
            .by_index(i)
            .map_err(|e| JobError::new(format!("zip entry error: {e}")))?;
        if f.is_dir() {
            continue;
        }
        let mut buf = Vec::new();
        f.read_to_end(&mut buf)
            .map_err(|e| JobError::new(format!("zip read error: {e}")))?;
        let entry_name = f
            .name()
            .map_err(|e| JobError::new(format!("zip name error: {e}")))?
            .into_owned();
        zip_entries.insert(entry_name, buf);
    }

    let manifest_bytes = zip_entries
        .get("imsmanifest.xml")
        .ok_or_else(|| JobError::new("imsmanifest.xml missing from cartridge"))?;
    let manifest_str = String::from_utf8_lossy(manifest_bytes);
    let manifest = Document::parse(&manifest_str)
        .map_err(|e| JobError::new(format!("imsmanifest.xml parse error: {e}")))?;

    let title = manifest
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "string")
        .and_then(|n| n.text())
        .unwrap_or("")
        .to_string();

    // Collect resources by identifier
    let mut res_nodes: Vec<Node<'_, '_>> = Vec::new();
    let mut res_by_id: HashMap<String, Node<'_, '_>> = HashMap::new();
    for n in manifest
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "resource")
    {
        res_nodes.push(n);
        if let Some(id) = n.attribute("identifier") {
            res_by_id.insert(id.to_string(), n);
        }
    }

    // 1. Files (`webcontent` with `href` starting with `web_resources`)
    let mut files = Vec::new();
    let mut unsupported_files = Vec::new();
    for res in &res_nodes {
        if res.attribute("type") != Some("webcontent") {
            continue;
        }
        let Some(href) = res.attribute("href") else {
            continue;
        };
        if !href.starts_with("web_resources/") {
            continue;
        }
        let decoded_href = cgi_unescape(href);
        let (zip_path, bytes_opt) = if let Some(b) = zip_entries.get(href) {
            (href.to_string(), Some(b.clone()))
        } else if let Some(b) = zip_entries.get(&decoded_href) {
            (decoded_href.clone(), Some(b.clone()))
        } else {
            (decoded_href.clone(), None)
        };
        let rel = zip_path
            .strip_prefix("web_resources/")
            .unwrap_or(&zip_path);
        let rel_path = Path::new(rel);
        let basename = rel_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(rel);
        let dir = rel_path
            .parent()
            .and_then(|p| p.to_str())
            .unwrap_or("");
        let encoded_base = if is_web_zip {
            basename.to_string()
        } else {
            cgi_escape(basename)
        };
        let local_path = if dir.is_empty() || dir == "." {
            format!("media/{encoded_base}")
        } else {
            format!("media/{dir}/{encoded_base}")
        };
        let media_type = epub_media_type(&zip_path);
        let exists = bytes_opt.is_some();
        let cf = CartridgeFile {
            identifier: res.attribute("identifier").unwrap_or("").to_string(),
            local_path: local_path.clone(),
            file_name: encoded_base,
            zip_path,
            media_type: media_type.clone(),
            bytes: bytes_opt.unwrap_or_default(),
        };
        if media_type.is_some() && exists {
            files.push(cf);
        } else {
            unsupported_files.push(cf);
        }
    }

    // 2. Wikis (`wiki_content/*.html`)
    let mut pages = Vec::new();
    let mut page_content_by_id: HashMap<String, String> = HashMap::new();
    for (path, bytes) in &zip_entries {
        if !path.starts_with("wiki_content/") || !path.ends_with(".html") {
            continue;
        }
        let html = String::from_utf8_lossy(bytes);
        let (w_title, w_body, meta) = extract_html_title_body_meta(&html);
        if let Some(id) = meta.get("identifier") {
            page_content_by_id.insert(id.clone(), w_body.clone());
        }
        let wf = meta.get("workflow_state").map(String::as_str).unwrap_or("");
        let locked = meta
            .get("module_locked")
            .is_some_and(|v| v.eq_ignore_ascii_case("true"));
        if wf != "active" || locked {
            continue;
        }
        let stem = Path::new(path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let identifier = meta.get("identifier").cloned().unwrap_or(stem);
        let href = format!("pages.xhtml#{identifier}");
        pages.push(CartridgePage {
            identifier,
            title: w_title,
            front_page: meta.get("front_page").is_some_and(|v| v == "true"),
            text: w_body,
            href,
        });
    }

    let mut syllabus: Vec<SyllabusItem> = Vec::new();

    // 3. Assignments
    let mut assignments = Vec::new();
    for res in &res_nodes {
        let rtype = res.attribute("type").unwrap_or("");
        if !rtype.ends_with("learning-application-resource") {
            continue;
        }
        let meta_href = res
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "file")
            .filter_map(|n| n.attribute("href"))
            .find(|h| h.ends_with("assignment_settings.xml"));
        let Some(meta_href) = meta_href else {
            continue;
        };
        let html_href = res
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "file")
            .filter_map(|n| n.attribute("href"))
            .find(|h| h.ends_with(".html"));
        let Some(meta_bytes) = zip_entries.get(meta_href) else {
            continue;
        };
        let meta_str = String::from_utf8_lossy(meta_bytes);
        let Ok(meta_doc) = Document::parse(&meta_str) else {
            continue;
        };
        let root = meta_doc.root_element();
        let desc = html_href
            .and_then(|h| zip_entries.get(h))
            .map(|b| extract_html_title_body_meta(&String::from_utf8_lossy(b)).1)
            .unwrap_or_default();
        let wf = child_text(root, "workflow_state").unwrap_or_default();
        let locked = bool_text(root, "module_locked");
        let a = parse_assignment_meta(root, desc, &mut syllabus);
        if wf != "published" || locked {
            continue;
        }
        assignments.push(a);
    }

    // 4. Topics & Announcements (`imsdt_xmlv1p1`)
    let mut topics = Vec::new();
    let mut announcements = Vec::new();
    for res in &res_nodes {
        if res.attribute("type") != Some("imsdt_xmlv1p1") {
            continue;
        }
        let Some(cc_href) = res
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "file")
            .and_then(|n| n.attribute("href"))
        else {
            continue;
        };
        let Some(cc_bytes) = zip_entries.get(cc_href) else {
            continue;
        };
        let cc_str = String::from_utf8_lossy(cc_bytes);
        let Ok(cc_doc) = Document::parse(&cc_str) else {
            continue;
        };
        let dep_id = res
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "dependency")
            .and_then(|n| n.attribute("identifierref"));
        let meta_str_opt = dep_id
            .and_then(|id| res_by_id.get(id))
            .and_then(|mres| {
                mres.children()
                    .find(|n| n.is_element() && n.tag_name().name() == "file")
                    .and_then(|n| n.attribute("href"))
            })
            .and_then(|h| zip_entries.get(h))
            .map(|b| String::from_utf8_lossy(b).into_owned());
        let meta_doc_opt = meta_str_opt
            .as_deref()
            .and_then(|s| Document::parse(s).ok());
        let Some(meta_doc) = meta_doc_opt else {
            continue;
        };
        let mroot = meta_doc.root_element();
        if child_text(mroot, "workflow_state").as_deref() != Some("active")
            || bool_text(mroot, "module_locked")
        {
            continue;
        }
        let cc_root = cc_doc.root_element();
        let text = child_text(cc_root, "text").unwrap_or_default();
        let cc_title = child_text(cc_root, "title").unwrap_or_default();
        let ident = child_text(mroot, "topic_id").unwrap_or_default();
        if child_text(mroot, "type").as_deref() == Some("announcement") {
            announcements.push(CartridgeAnnouncement {
                identifier: ident,
                title: cc_title,
                description: text,
            });
        } else {
            let t_title = child_text(mroot, "title").unwrap_or(cc_title);
            let asgn = child(mroot, "assignment")
                .map(|anode| parse_assignment_meta(anode, String::new(), &mut syllabus));
            let href = format!("topics.xhtml#{ident}");
            topics.push(CartridgeTopic {
                identifier: ident,
                title: t_title,
                description: text,
                href,
                assignment: asgn,
            });
        }
    }

    // 5. Quizzes (`*assessment`)
    let mut quizzes = Vec::new();
    for res in &res_nodes {
        let rtype = res.attribute("type").unwrap_or("");
        if !rtype.ends_with("assessment") {
            continue;
        }
        let Some(xml_href) = res
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "file")
            .filter_map(|n| n.attribute("href"))
            .find(|h| h.ends_with(".xml"))
        else {
            continue;
        };
        let Some(xml_bytes) = zip_entries.get(xml_href) else {
            continue;
        };
        let xml_str = String::from_utf8_lossy(xml_bytes);
        let Ok(qti_doc) = Document::parse(&xml_str) else {
            continue;
        };
        let Some(ident) = qti_doc
            .descendants()
            .find(|n| n.is_element() && n.tag_name().name() == "assessment")
            .and_then(|n| n.attribute("ident"))
        else {
            continue;
        };
        let meta_path = format!("{ident}/assessment_meta.xml");
        let Some(qm_bytes) = zip_entries.get(&meta_path) else {
            continue;
        };
        let qm_str = String::from_utf8_lossy(qm_bytes);
        let Ok(qm_doc) = Document::parse(&qm_str) else {
            continue;
        };
        let qroot = qm_doc.root_element();
        let qid = qroot.attribute("identifier").unwrap_or(ident).to_string();
        let qtitle = child_text(qroot, "title").unwrap_or_default();
        let qdesc = child_text(qroot, "description").unwrap_or_default();
        let qdue = child_text(qroot, "due_at");
        let qlock = child_text(qroot, "lock_at");
        let qunlock = child_text(qroot, "unlock_at");
        let qpts = child_text(qroot, "points_possible").and_then(|s| s.parse::<f64>().ok());
        let href = format!("quizzes.xhtml#{qid}");
        if child(qroot, "assignment").is_some() && !qid.is_empty() {
            syllabus.push(SyllabusItem {
                title: qtitle.clone(),
                identifier: qid.clone(),
                due_at: qdue.clone(),
                href: Some(href.clone()),
            });
        }
        if !bool_text(qroot, "available") || bool_text(qroot, "module_locked") {
            continue;
        }
        quizzes.push(CartridgeQuiz {
            identifier: qid,
            title: qtitle,
            description: qdesc,
            due_at: qdue,
            lock_at: qlock,
            unlock_at: qunlock,
            points_possible: qpts,
            href,
        });
    }

    // 6. Modules (`course_settings/module_meta.xml`)
    let mut modules = Vec::new();
    if let Some(mm_bytes) = zip_entries.get("course_settings/module_meta.xml") {
        let mm_str = String::from_utf8_lossy(mm_bytes);
        if let Ok(mm_doc) = Document::parse(&mm_str) {
            let now_ts = now.and_utc().timestamp();
            for mnode in mm_doc
                .descendants()
                .filter(|n| n.is_element() && n.tag_name().name() == "module")
            {
                if child_text(mnode, "workflow_state").as_deref() != Some("active") {
                    continue;
                }
                let mid = mnode.attribute("identifier").unwrap_or("").to_string();
                let mtitle = child_text(mnode, "title").unwrap_or_default();
                let mlocked = bool_text(mnode, "locked");
                let unlock_ts = child_text(mnode, "unlock_at").and_then(|s| parse_iso_timestamp(&s));
                let time_lock = unlock_ts.is_some_and(|u| u > now_ts);

                let mut items = Vec::new();
                for inode in mnode
                    .descendants()
                    .filter(|n| n.is_element() && n.tag_name().name() == "item")
                {
                    if child_text(inode, "workflow_state").as_deref() != Some("active") {
                        continue;
                    }
                    let ctype = child_text(inode, "content_type").unwrap_or_default();
                    let ititle = child_text(inode, "title").unwrap_or_default();
                    let idref = child_text(inode, "identifierref").unwrap_or_default();
                    let linked_id = if ctype == "WikiPage" {
                        parameterize(&ititle)
                    } else {
                        idref.clone()
                    };
                    let text = if ctype == "WikiPage" {
                        page_content_by_id.get(&idref).cloned()
                    } else {
                        None
                    };
                    let href = Some(format!("{mid}.xhtml#{linked_id}"));
                    items.push(CartridgeModuleItem {
                        identifier: linked_id.clone(),
                        linked_resource_id: linked_id,
                        linked_resource_type: ctype,
                        title: ititle,
                        href,
                        text,
                        description: None,
                        due_at: None,
                        lock_at: None,
                        unlock_at: None,
                        points_possible: None,
                        grading_type: None,
                        submission_types: Vec::new(),
                        assignment: None,
                        local_path: None,
                        file_name: None,
                    });
                }

                let mut prereqs = Vec::new();
                for pnode in mnode
                    .descendants()
                    .filter(|n| n.is_element() && n.tag_name().name() == "prerequisite")
                {
                    if let Some(pt) = child_text(pnode, "title") {
                        prereqs.push(CartridgeModulePrereq { title: pt });
                    }
                }

                modules.push(CartridgeModule {
                    identifier: mid,
                    title: mtitle,
                    locked: mlocked,
                    unlock_at: unlock_ts,
                    time_lock,
                    prerequisites: prereqs,
                    items,
                });
            }
        }
    }

    // `organize_syllabus`: items with due_at sorted ascending, then items without due_at
    let (mut has_due, no_due): (Vec<_>, Vec<_>) =
        syllabus.into_iter().partition(|s| s.due_at.is_some());
    has_due.sort_by(|a, b| a.due_at.cmp(&b.due_at));
    has_due.extend(no_due);

    Ok(ConvertedCartridge {
        title,
        files,
        unsupported_files,
        pages,
        assignments,
        topics,
        announcements,
        quizzes,
        modules,
        syllabus: has_due,
    })
}

fn parse_iso_timestamp(s: &str) -> Option<i64> {
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
        return Some(dt.timestamp());
    }
    if let Ok(ndt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S") {
        return Some(ndt.and_utc().timestamp());
    }
    if let Ok(d) = NaiveDate::parse_from_str(s.get(..10).unwrap_or(s), "%Y-%m-%d") {
        return d.and_hms_opt(0, 0, 0).map(|ndt| ndt.and_utc().timestamp());
    }
    None
}

// ---------------------------------------------------------------------------
// EPUB 3.0 XHTML + OPF + NCX + NAV + Unsupported Files Zip Builder
// ---------------------------------------------------------------------------

struct BuiltEpub {
    epub_filename: String,
    epub_bytes: Vec<u8>,
    unsupported_zip: Option<(String, Vec<u8>)>,
}

fn friendly_date(date_str: &str, now: NaiveDateTime) -> String {
    let prefix = date_str.get(..10).unwrap_or(date_str);
    let Ok(d) = NaiveDate::parse_from_str(prefix, "%Y-%m-%d") else {
        return date_str.to_string();
    };
    let month = d.format("%b");
    let day = d.day();
    if d.year() == now.year() {
        format!("{month} {day} at 12am")
    } else {
        format!("{month} {day}, {} at 12am", d.year())
    }
}

fn format_ruby_float(f: f64) -> String {
    if f.fract() == 0.0 {
        format!("{f:.1}")
    } else {
        format!("{f}")
    }
}

fn convert_epub_html(
    html: &str,
    sort_by_content: bool,
    cart: &ConvertedCartridge,
) -> String {
    if html.is_empty() {
        return String::new();
    }
    // 1. Convert media paths (`$IMS-CC-FILEBASE$` / `%24IMS-CC-FILEBASE%24`) in <a> and <img>
    static IMG_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?is)<img\b[^>]*\bsrc=["']([^"']*IMS-CC-FILEBASE[^"']*)["'][^>]*/?>"#).unwrap());
    static A_FILE_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)<a\b[^>]*\bhref=["']([^"']*IMS-CC-FILEBASE[^"']*)["'][^>]*>(.*?)</a>"#).unwrap()
    });
    static A_OBJ_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)<a\b[^>]*\bhref=["']([^"']*(?:CANVAS_OBJECT_REFERENCE|WIKI_REFERENCE)[^"']*)["'][^>]*>(.*?)</a>"#).unwrap()
    });
    static A_FLV_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?is)(<a\b[^>]*\bhref=["'][^"']*)\.flv([^"']*["'])"#).unwrap());
    static A_AUDIO_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)<a\b([^>]*\b(?:class=["'][^"']*(?:instructure_audio_link|audio_comment)[^"']*["']|href=["'][^"']*\.mp3["'])[^>]*)>.*?</a>"#).unwrap()
    });
    static A_VIDEO_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)<a\b([^>]*\b(?:class=["'][^"']*(?:instructure_video_link|video_comment)[^"']*["']|href=["'][^"']*\.(?:mp4|m4v)["'])[^>]*)>.*?</a>"#).unwrap()
    });
    static HREF_ATTR_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?is)\bhref=["']([^"']*)["']"#).unwrap());
    static EMPTY_ID_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?is)(<a\b[^>]*)\s+id=["']["']"#).unwrap());
    static OBJ_MATCH_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"([a-z]+)/(.+)").unwrap());

    let should_convert = |unescaped: &str| -> bool {
        let base = Path::new(unescaped)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(unescaped);
        let stem = Path::new(base)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(base);
        !cart
            .unsupported_files
            .iter()
            .any(|uf| cgi_unescape(&uf.file_name).contains(stem))
    };

    let convert_media_url = |unescaped: &str| -> String {
        let base = Path::new(unescaped)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(unescaped);
        let dir = Path::new(unescaped)
            .parent()
            .and_then(|p| p.to_str())
            .unwrap_or("")
            .replace("$IMS-CC-FILEBASE$", "media");
        format!("{dir}/{}", cgi_escape(base))
    };

    let mut out = IMG_RE
        .replace_all(html, |caps: &regex::Captures<'_>| {
            let full = &caps[0];
            let raw_src = &caps[1];
            let unescaped = cgi_unescape(raw_src);
            let stripped = unescaped.split('?').next().unwrap_or(&unescaped);
            if should_convert(stripped) {
                let new_src = convert_media_url(stripped);
                full.replacen(raw_src, &new_src, 1)
            } else {
                let base = Path::new(stripped)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(stripped);
                let msg = format!(
                    "File {base} could not be included in the ePub document. Please see separate zip file for access."
                );
                format!("<span>{}</span>", html_escape(&msg))
            }
        })
        .into_owned();

    out = A_FILE_RE
        .replace_all(&out, |caps: &regex::Captures<'_>| {
            let full = &caps[0];
            let raw_href = &caps[1];
            let unescaped = cgi_unescape(raw_href);
            let stripped = unescaped.split('?').next().unwrap_or(&unescaped);
            if should_convert(stripped) {
                let new_href = convert_media_url(stripped);
                full.replacen(raw_href, &new_href, 1)
            } else {
                let base = Path::new(stripped)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(stripped);
                let msg = format!(
                    "File {base} could not be included in the ePub document. Please see separate zip file for access."
                );
                format!("<span>{}</span>", html_escape(&msg))
            }
        })
        .into_owned();

    out = A_FLV_RE.replace_all(&out, "${1}.mp4${2}").into_owned();

    out = A_AUDIO_RE
        .replace_all(&out, |caps: &regex::Captures<'_>| {
            let href = HREF_ATTR_RE
                .captures(&caps[1])
                .map(|c| c[1].to_string())
                .unwrap_or_default();
            format!(
                "<audio src=\"{href}\" controls=\"controls\">Audio content is not supported by your device or app.</audio>"
            )
        })
        .into_owned();

    out = A_VIDEO_RE
        .replace_all(&out, |caps: &regex::Captures<'_>| {
            let href = HREF_ATTR_RE
                .captures(&caps[1])
                .map(|c| c[1].to_string())
                .unwrap_or_default();
            format!(
                "<video src=\"{href}\" controls=\"controls\">Video content is not supported by your device or app.</video>"
            )
        })
        .into_owned();

    // Object paths (`$CANVAS_OBJECT_REFERENCE$` / `$WIKI_REFERENCE$`)
    out = A_OBJ_RE
        .replace_all(&out, |caps: &regex::Captures<'_>| {
            let full = &caps[0];
            let raw_href = &caps[1];
            let inner = &caps[2];
            let resolved = OBJ_MATCH_RE.captures(raw_href).and_then(|m| {
                let kind = &m[1];
                let ident = &m[2];
                if sort_by_content {
                    if kind.contains("module") {
                        None
                    } else {
                        Some(format!("{kind}.xhtml#{ident}"))
                    }
                } else {
                    lookup_item_href(cart, kind, ident)
                }
            });
            match resolved {
                Some(new_href) if !new_href.is_empty() => full.replacen(raw_href, &new_href, 1),
                _ => format!(
                    "<span>{inner} (Link has been removed because content is not present or cannot be resolved.)</span>"
                ),
            }
        })
        .into_owned();

    out = EMPTY_ID_RE.replace_all(&out, "$1").into_owned();
    ensure_xhtml_void_tags(&out)
}

fn ensure_xhtml_void_tags(html: &str) -> String {
    static VOID_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?is)<(img|br|hr|input|meta|link|source|area|base|col|embed|param|track|wbr)(\b[^>]*?)(/?)>").unwrap()
    });
    VOID_RE
        .replace_all(html, |caps: &regex::Captures<'_>| {
            let tag = &caps[1];
            let attrs = caps[2].trim_end();
            format!("<{tag}{attrs}/>")
        })
        .into_owned()
}

fn lookup_item_href(cart: &ConvertedCartridge, kind: &str, ident: &str) -> Option<String> {
    match kind {
        "assignments" => cart
            .assignments
            .iter()
            .find(|a| a.identifier == ident)
            .map(|a| a.href.clone()),
        "topics" | "discussion_topics" => cart
            .topics
            .iter()
            .find(|t| t.identifier == ident)
            .map(|t| t.href.clone()),
        "quizzes" => cart
            .quizzes
            .iter()
            .find(|q| q.identifier == ident)
            .map(|q| q.href.clone()),
        "pages" => cart
            .pages
            .iter()
            .find(|p| p.identifier == ident || parameterize(&p.title) == ident)
            .map(|p| p.href.clone()),
        _ => None,
    }
}

fn xhtml_page(title: &str, body: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\">\n  <head>\n    <title>{}</title>\n    <style><![CDATA[\n{}\n]]></style>\n  </head>\n  <body>\n{}\n  </body>\n</html>",
        html_escape(title),
        EPUB_CSS,
        body
    )
}

fn render_item_details(
    due_at: Option<&str>,
    unlock_at: Option<&str>,
    lock_at: Option<&str>,
    grading_type: Option<&str>,
    points_possible: Option<f64>,
    submission_types: &[String],
    include_grading_and_sub: bool,
    now: NaiveDateTime,
) -> String {
    let any = due_at.is_some()
        || unlock_at.is_some()
        || lock_at.is_some()
        || (include_grading_and_sub && grading_type.is_some())
        || points_possible.is_some()
        || (include_grading_and_sub && !submission_types.is_empty());
    if !any {
        return String::new();
    }
    let mut s = String::from("  <div class=\"item_details\">\n");
    if let Some(d) = due_at {
        let _ = writeln!(s, "    <p>Due at: {}</p>", html_escape(&friendly_date(d, now)));
    } else {
        s.push_str("    <p/>\n");
    }
    if let Some(u) = unlock_at {
        let _ = writeln!(s, "    <p>Unlock at: {}</p>", html_escape(&friendly_date(u, now)));
    } else {
        s.push_str("    <p/>\n");
    }
    if let Some(l) = lock_at {
        let _ = writeln!(s, "    <p>Lock at: {}</p>", html_escape(&friendly_date(l, now)));
    } else {
        s.push_str("    <p/>\n");
    }
    if include_grading_and_sub {
        if let Some(gt) = grading_type {
            let _ = writeln!(s, "    <p>Grading Type: {}</p>", html_escape(gt));
        } else {
            s.push_str("    <p/>\n");
        }
    }
    if let Some(pts) = points_possible {
        let _ = writeln!(s, "    <p>Points: {}</p>", format_ruby_float(pts));
    } else {
        s.push_str("    <p/>\n");
    }
    if include_grading_and_sub && !submission_types.is_empty() {
        let _ = writeln!(
            s,
            "    <p>Submitting: {}</p>",
            html_escape(&submission_types.join(", "))
        );
    }
    s.push_str("  </div>\n");
    s
}

fn build_epub_and_files_zip(
    imscc_bytes: &[u8],
    sort_by_content_opt: bool,
    locale: &str,
    now: NaiveDateTime,
) -> Result<BuiltEpub, JobError> {
    let mut cart = convert_cartridge(imscc_bytes, false, now)?;
    let sort_by_content = sort_by_content_opt || cart.modules.is_empty();
    let prefix = filename_prefix(&cart.title, now);

    // `remove_hidden_content_from_syllabus!`
    if sort_by_content {
        let mut all_ids: HashSet<String> = HashSet::new();
        for a in &cart.assignments {
            all_ids.insert(a.identifier.clone());
        }
        for t in &cart.topics {
            all_ids.insert(t.identifier.clone());
        }
        for q in &cart.quizzes {
            all_ids.insert(q.identifier.clone());
        }
        for p in &cart.pages {
            all_ids.insert(p.identifier.clone());
        }
        for f in &cart.files {
            all_ids.insert(f.identifier.clone());
        }
        cart.syllabus.retain(|s| all_ids.contains(&s.identifier));
    } else {
        let mut mod_item_ids: HashSet<String> = HashSet::new();
        for m in &cart.modules {
            for item in &m.items {
                mod_item_ids.insert(item.linked_resource_id.clone());
            }
        }
        cart.syllabus.retain(|s| mod_item_ids.contains(&s.identifier));
    }

    // If module-sorted, merge module items with original item data and update hrefs
    if !sort_by_content {
        for m in &mut cart.modules {
            let locked = m.locked;
            for item in &mut m.items {
                let mod_href = item.href.clone();
                match item.linked_resource_type.as_str() {
                    "Assignment" => {
                        if let Some(a) = cart
                            .assignments
                            .iter_mut()
                            .find(|a| a.identifier == item.linked_resource_id)
                        {
                            item.description = Some(a.description.clone());
                            item.due_at = a.due_at.clone();
                            item.lock_at = a.lock_at.clone();
                            item.unlock_at = a.unlock_at.clone();
                            item.points_possible = a.points_possible;
                            item.grading_type = a.grading_type.clone();
                            item.submission_types = a.submission_types.clone();
                            if let Some(ref h) = mod_href {
                                a.href = h.clone();
                            }
                        }
                    }
                    "DiscussionTopic" => {
                        if let Some(t) = cart
                            .topics
                            .iter_mut()
                            .find(|t| t.identifier == item.linked_resource_id)
                        {
                            item.description = Some(t.description.clone());
                            item.assignment = t.assignment.clone();
                            if let Some(ref h) = mod_href {
                                t.href = h.clone();
                            }
                        }
                    }
                    "Quizzes::Quiz" => {
                        if let Some(q) = cart
                            .quizzes
                            .iter_mut()
                            .find(|q| q.identifier == item.linked_resource_id)
                        {
                            item.description = Some(q.description.clone());
                            item.due_at = q.due_at.clone();
                            item.lock_at = q.lock_at.clone();
                            item.unlock_at = q.unlock_at.clone();
                            item.points_possible = q.points_possible;
                            if let Some(ref h) = mod_href {
                                q.href = h.clone();
                            }
                        }
                    }
                    "WikiPage" => {
                        if let Some(p) = cart
                            .pages
                            .iter_mut()
                            .find(|p| p.identifier == item.linked_resource_id)
                        {
                            if item.text.is_none() {
                                item.text = Some(p.text.clone());
                            }
                            if let Some(ref h) = mod_href {
                                p.href = h.clone();
                            }
                        }
                    }
                    "Attachment" => {
                        if let Some(f) = cart
                            .files
                            .iter()
                            .find(|f| f.identifier == item.linked_resource_id)
                        {
                            item.local_path = Some(f.local_path.clone());
                            item.file_name = Some(f.file_name.clone());
                        }
                    }
                    _ => {}
                }
                if locked {
                    item.href = None;
                    for s in &mut cart.syllabus {
                        if s.identifier == item.linked_resource_id {
                            s.href = None;
                        }
                    }
                } else {
                    for s in &mut cart.syllabus {
                        if s.identifier == item.linked_resource_id {
                            s.href = item.href.clone();
                        }
                    }
                }
            }
        }
    }

    // Build ordered XHTML sections: (key, nav_title, xhtml_string)
    struct TocSection {
        reference: String,
        title: String,
        items: Vec<(String, Option<String>)>, // (title, href)
    }
    let mut toc_sections: Vec<TocSection> = Vec::new();
    let mut content_pages: Vec<(String, String, String)> = Vec::new();

    if sort_by_content {
        // Assignments
        toc_sections.push(TocSection {
            reference: "assignments".into(),
            title: "Assignments".into(),
            items: cart
                .assignments
                .iter()
                .map(|a| (a.title.clone(), Some(a.href.clone())))
                .collect(),
        });
        let mut body = String::from("    <h1 id=\"Assignments_TOC\">Assignments</h1>\n    <ol>");
        for a in &cart.assignments {
            let _ = write!(
                body,
                "<li><a href=\"#{}\">{}</a></li>\n",
                html_escape(&a.identifier),
                html_escape(&a.title)
            );
        }
        body.push_str("</ol><hr/><a href=\"toc.xhtml\">Back to Table of Contents</a>\n    <div style=\"page-break-before:always;\"/>\n");
        for a in &cart.assignments {
            let _ = writeln!(
                body,
                "    <h2 id=\"{}\">{}</h2>",
                html_escape(&a.identifier),
                html_escape(&a.title)
            );
            let _ = writeln!(
                body,
                "    <p/>{}",
                convert_epub_html(&a.description, true, &cart)
            );
            body.push_str(&render_item_details(
                a.due_at.as_deref(),
                a.unlock_at.as_deref(),
                a.lock_at.as_deref(),
                a.grading_type.as_deref(),
                a.points_possible,
                &a.submission_types,
                true,
                now,
            ));
            body.push_str("    <hr/><p><a href=\"#assignments.xhtml\">Back to Assignments</a></p>\n    <p><a href=\"toc.xhtml\">Back to Table of Contents</a></p>\n    <div style=\"page-break-before:always;\"/>\n");
        }
        content_pages.push((
            "assignments".into(),
            "Assignments".into(),
            xhtml_page("Assignments", &body),
        ));

        // Topics
        toc_sections.push(TocSection {
            reference: "topics".into(),
            title: "Discussion Topics".into(),
            items: cart
                .topics
                .iter()
                .map(|t| (t.title.clone(), Some(t.href.clone())))
                .collect(),
        });
        let mut body = String::from("    <h1 id=\"Discussion Topics_TOC\">Discussion Topics</h1>\n    <ol>");
        for t in &cart.topics {
            let _ = write!(
                body,
                "<li><a href=\"#{}\">{}</a></li>\n",
                html_escape(&t.identifier),
                html_escape(&t.title)
            );
        }
        body.push_str("</ol><hr/><a href=\"toc.xhtml\">Back to Table of Contents</a>\n    <div style=\"page-break-before:always;\"/>\n");
        for t in &cart.topics {
            let _ = writeln!(
                body,
                "    <h2 id=\"{}\">{}</h2>",
                html_escape(&t.identifier),
                html_escape(&t.title)
            );
            let _ = writeln!(
                body,
                "    <p/>{}",
                convert_epub_html(&t.description, true, &cart)
            );
            if let Some(ref a) = t.assignment {
                body.push_str(&render_item_details(
                    a.due_at.as_deref(),
                    a.unlock_at.as_deref(),
                    a.lock_at.as_deref(),
                    a.grading_type.as_deref(),
                    a.points_possible,
                    &[],
                    true,
                    now,
                ));
            }
            body.push_str("    <hr/><p><a href=\"#topics.xhtml\">Back to Discussion Topics</a></p>\n    <p><a href=\"toc.xhtml\">Back to Table of Contents</a></p>\n    <div style=\"page-break-before:always;\"/>\n");
        }
        content_pages.push((
            "topics".into(),
            "Discussion Topics".into(),
            xhtml_page("Discussion Topics", &body),
        ));

        // Quizzes
        toc_sections.push(TocSection {
            reference: "quizzes".into(),
            title: "Quizzes".into(),
            items: cart
                .quizzes
                .iter()
                .map(|q| (q.title.clone(), Some(q.href.clone())))
                .collect(),
        });
        let mut body = String::from("    <h1 id=\"Quizzes_TOC\">Quizzes</h1>\n    <ol>");
        for q in &cart.quizzes {
            let _ = write!(
                body,
                "<li><a href=\"#{}\">{}</a></li>\n",
                html_escape(&q.identifier),
                html_escape(&q.title)
            );
        }
        body.push_str("</ol><hr/><a href=\"toc.xhtml\">Back to Table of Contents</a>\n    <div style=\"page-break-before:always;\"/>\n");
        for q in &cart.quizzes {
            let _ = writeln!(
                body,
                "    <h2 id=\"{}\">{}</h2>",
                html_escape(&q.identifier),
                html_escape(&q.title)
            );
            let _ = writeln!(
                body,
                "    <p/>{}",
                convert_epub_html(&q.description, true, &cart)
            );
            body.push_str(&render_item_details(
                q.due_at.as_deref(),
                q.unlock_at.as_deref(),
                q.lock_at.as_deref(),
                None,
                q.points_possible,
                &[],
                false,
                now,
            ));
            body.push_str("    <hr/><p><a href=\"#quizzes.xhtml\">Back to Quizzes</a></p>\n    <p><a href=\"toc.xhtml\">Back to Table of Contents</a></p>\n    <div style=\"page-break-before:always;\"/>\n");
        }
        content_pages.push((
            "quizzes".into(),
            "Quizzes".into(),
            xhtml_page("Quizzes", &body),
        ));

        // Pages
        toc_sections.push(TocSection {
            reference: "pages".into(),
            title: "Pages".into(),
            items: cart
                .pages
                .iter()
                .map(|p| (p.title.clone(), Some(p.href.clone())))
                .collect(),
        });
        let mut body = String::from("    <h1 id=\"Pages_TOC\">Pages</h1>\n    <ol>");
        for p in &cart.pages {
            let _ = write!(
                body,
                "<li><a href=\"#{}\">{}</a></li>\n",
                html_escape(&p.identifier),
                html_escape(&p.title)
            );
        }
        body.push_str("</ol><hr/><a href=\"toc.xhtml\">Back to Table of Contents</a>\n    <div style=\"page-break-before:always;\"/>\n");
        for p in &cart.pages {
            let _ = writeln!(
                body,
                "    <h2 id=\"{}\">{}</h2>",
                html_escape(&p.identifier),
                html_escape(&p.title)
            );
            let _ = writeln!(body, "{}", convert_epub_html(&p.text, true, &cart));
            body.push_str("    <hr/><p><a href=\"#pages.xhtml\">Back to Pages</a></p>\n    <p><a href=\"toc.xhtml\">Back to Table of Contents</a></p>\n    <div style=\"page-break-before:always;\"/>\n");
        }
        content_pages.push((
            "pages".into(),
            "Pages".into(),
            xhtml_page("Pages", &body),
        ));
    } else {
        for m in &cart.modules {
            toc_sections.push(TocSection {
                reference: m.identifier.clone(),
                title: m.title.clone(),
                items: m
                    .items
                    .iter()
                    .map(|i| (i.title.clone(), i.href.clone()))
                    .collect(),
            });
            let mut body = format!(
                "    <h1 id=\"{}\">{}</h1>\n    <ol>",
                html_escape(&m.identifier),
                html_escape(&m.title)
            );
            for item in &m.items {
                if item.href.is_some() {
                    let _ = write!(
                        body,
                        "<li><a href=\"#{}\">{}</a></li>\n",
                        html_escape(&item.linked_resource_id),
                        html_escape(&item.title)
                    );
                } else {
                    let _ = write!(body, "<li><p>{}</p></li>\n", html_escape(&item.title));
                }
            }
            body.push_str("</ol><hr/><a href=\"toc.xhtml\">Back to Table of Contents</a>\n    <div style=\"page-break-before:always;\"/>\n");
            if m.locked {
                if m.time_lock
                    && let Some(ts) = m.unlock_at
                    && let Some(dt) = chrono::DateTime::from_timestamp(ts, 0)
                {
                    let d = friendly_date(&dt.format("%Y-%m-%d").to_string(), now);
                    let _ = writeln!(
                        body,
                        "    <p>This module is locked until {}</p>",
                        html_escape(&d)
                    );
                }
                if !m.prerequisites.is_empty() {
                    let names: Vec<&str> =
                        m.prerequisites.iter().map(|p| p.title.as_str()).collect();
                    let _ = writeln!(
                        body,
                        "    <p>This module is locked until completing all of the requirements for the following modules: {}</p>",
                        html_escape(&names.join(", "))
                    );
                }
            } else {
                body.push_str("    <div style=\"page-break-before:always;\"/>\n");
                for item in &m.items {
                    match item.linked_resource_type.as_str() {
                        "WikiPage" => {
                            let _ = writeln!(
                                body,
                                "    <h2 id=\"{}\">{}</h2>",
                                html_escape(&item.identifier),
                                html_escape(&item.title)
                            );
                            let _ = writeln!(
                                body,
                                "{}",
                                convert_epub_html(item.text.as_deref().unwrap_or(""), false, &cart)
                            );
                        }
                        "Assignment" => {
                            let _ = writeln!(
                                body,
                                "    <h2 id=\"{}\">{}</h2>",
                                html_escape(&item.identifier),
                                html_escape(&item.title)
                            );
                            let _ = writeln!(
                                body,
                                "    <p/>{}",
                                convert_epub_html(
                                    item.description.as_deref().unwrap_or(""),
                                    false,
                                    &cart
                                )
                            );
                            body.push_str(&render_item_details(
                                item.due_at.as_deref(),
                                item.unlock_at.as_deref(),
                                item.lock_at.as_deref(),
                                item.grading_type.as_deref(),
                                item.points_possible,
                                &item.submission_types,
                                true,
                                now,
                            ));
                        }
                        "DiscussionTopic" => {
                            let _ = writeln!(
                                body,
                                "    <h2 id=\"{}\">{}</h2>",
                                html_escape(&item.identifier),
                                html_escape(&item.title)
                            );
                            let _ = writeln!(
                                body,
                                "    <p/>{}",
                                convert_epub_html(
                                    item.description.as_deref().unwrap_or(""),
                                    false,
                                    &cart
                                )
                            );
                            if let Some(ref a) = item.assignment {
                                body.push_str(&render_item_details(
                                    a.due_at.as_deref(),
                                    a.unlock_at.as_deref(),
                                    a.lock_at.as_deref(),
                                    a.grading_type.as_deref(),
                                    a.points_possible,
                                    &[],
                                    true,
                                    now,
                                ));
                            }
                        }
                        "Quizzes::Quiz" => {
                            let _ = writeln!(
                                body,
                                "    <h2 id=\"{}\">{}</h2>",
                                html_escape(&item.identifier),
                                html_escape(&item.title)
                            );
                            let _ = writeln!(
                                body,
                                "    <p/>{}",
                                convert_epub_html(
                                    item.description.as_deref().unwrap_or(""),
                                    false,
                                    &cart
                                )
                            );
                            body.push_str(&render_item_details(
                                item.due_at.as_deref(),
                                item.unlock_at.as_deref(),
                                item.lock_at.as_deref(),
                                None,
                                item.points_possible,
                                &[],
                                false,
                                now,
                            ));
                        }
                        "Attachment" => {
                            if let (Some(lp), Some(fname)) = (&item.local_path, &item.file_name) {
                                let _ = writeln!(
                                    body,
                                    "    <h2 id=\"{}\">{}</h2>",
                                    html_escape(&item.identifier),
                                    html_escape(fname)
                                );
                                let raw_link = format!(
                                    "<a href=\"{}\">Click here to see the file.</a>",
                                    html_escape(lp)
                                );
                                let _ = writeln!(
                                    body,
                                    "    {}",
                                    convert_epub_html(&raw_link, false, &cart)
                                );
                            } else {
                                let _ = writeln!(
                                    body,
                                    "    <h2 id=\"{}\">{}</h2>",
                                    html_escape(&item.linked_resource_id),
                                    html_escape(&item.title)
                                );
                                let _ = writeln!(
                                    body,
                                    "    File {} could not be included in the ePub document. Please see separate zip file for access.",
                                    html_escape(&item.title)
                                );
                            }
                        }
                        _ => {
                            let _ = writeln!(
                                body,
                                "    <div>{} is not currently supported</div>",
                                html_escape(&item.title)
                            );
                        }
                    }
                    let _ = writeln!(
                        body,
                        "    <hr/><p><a href=\"#{}.xhtml\">Back to {}</a></p>",
                        html_escape(&m.identifier),
                        html_escape(&m.title)
                    );
                    body.push_str("    <p><a href=\"toc.xhtml\">Back to Table of Contents</a></p>\n    <div style=\"page-break-before:always;\"/>\n");
                }
            }
            content_pages.push((
                m.identifier.clone(),
                m.title.clone(),
                xhtml_page(&m.title, &body),
            ));
        }
    }

    // Build universal templates: `toc`, `syllabus`, `announcements`
    let mut toc_body = String::from(
        "    <h1 id=\"#main_nav\">Table of Contents</h1>\n    <h3><a href=\"syllabus.xhtml\">Syllabus</a></h3>\n    <h3><a href=\"announcements.xhtml\">Announcements</a></h3>\n",
    );
    let _ = writeln!(
        toc_body,
        "    <h4>{}</h4>\n    <hr/>",
        if sort_by_content {
            "Course Content"
        } else {
            "Course Modules"
        }
    );
    for sec in &toc_sections {
        let _ = writeln!(
            toc_body,
            "    <h3><a href=\"{}.xhtml\">{}</a></h3>\n    <ol>",
            html_escape(&sec.reference),
            html_escape(&sec.title)
        );
        for (ititle, ihref) in &sec.items {
            if let Some(h) = ihref {
                let _ = writeln!(
                    toc_body,
                    "      <li><a href=\"{}\">{}</a></li>",
                    html_escape(h),
                    html_escape(ititle)
                );
            } else {
                let _ = writeln!(toc_body, "      <li>{}</li>", html_escape(ititle));
            }
        }
        toc_body.push_str("    </ol>\n");
    }
    toc_body.push_str("    <div style=\"page-break-before:always;\"/>");
    let toc_xhtml = xhtml_page("Table of Contents", &toc_body);

    // Syllabus
    let mut syl_body = String::from("    <h1>Syllabus</h1>\n    <ul>");
    // Group by due_at preserving order
    let mut syl_groups: Vec<(Option<String>, Vec<&SyllabusItem>)> = Vec::new();
    for s in &cart.syllabus {
        if let Some(last) = syl_groups.last_mut().filter(|(d, _)| *d == s.due_at) {
            last.1.push(s);
        } else {
            syl_groups.push((s.due_at.clone(), vec![s]));
        }
    }
    for (due, items) in syl_groups {
        if let Some(d) = due {
            let _ = writeln!(
                syl_body,
                "<h4>Due {}</h4>",
                html_escape(&friendly_date(&d, now))
            );
        } else {
            syl_body.push_str("<h4>No due date</h4>\n");
        }
        for it in items {
            if let Some(ref h) = it.href {
                let _ = writeln!(
                    syl_body,
                    "      <li><a href=\"{}\">{}</a></li>",
                    html_escape(h),
                    html_escape(&it.title)
                );
            } else {
                let _ = writeln!(syl_body, "      <li>{}</li>", html_escape(&it.title));
            }
        }
    }
    syl_body.push_str("    </ul><hr/><p><a href=\"toc.xhtml\">Back to Table of Contents</a></p>\n    <div style=\"page-break-before:always;\"/>");
    let syllabus_xhtml = xhtml_page("Syllabus", &syl_body);

    // Announcements
    let mut ann_body = String::from("    <h1>Announcements</h1>\n    <ol>");
    if cart.announcements.is_empty() {
        ann_body.push_str("<p>There are no announcements for this course.</p></ol>");
    } else {
        for a in &cart.announcements {
            let _ = writeln!(
                ann_body,
                "<li><a href=\"#{}\">{}</a></li>",
                html_escape(&a.identifier),
                html_escape(&a.title)
            );
        }
        ann_body.push_str("</ol><hr/><p><a href=\"toc.xhtml\">Back to Table of Contents</a></p>\n    <div style=\"page-break-before:always;\"/>\n");
        for a in &cart.announcements {
            let _ = writeln!(
                ann_body,
                "    <h2 id=\"{}\">{}</h2>",
                html_escape(&a.identifier),
                html_escape(&a.title)
            );
            let _ = writeln!(
                ann_body,
                "    <p/>{}",
                convert_epub_html(&a.description, sort_by_content, &cart)
            );
            ann_body.push_str("    <hr/><a href=\"announcements.xhtml\">Back to Announcements</a>\n    <p><a href=\"toc.xhtml\">Back to Table of Contents</a></p>\n    <div style=\"page-break-before:always;\"/>\n");
        }
    }
    let announcements_xhtml = xhtml_page("Announcements", &ann_body);

    let mut ordered_pages: Vec<(String, String, String)> = vec![
        ("toc".into(), "Table Of Contents".into(), toc_xhtml),
        ("syllabus".into(), "Syllabus".into(), syllabus_xhtml),
        (
            "announcements".into(),
            "Announcements".into(),
            announcements_xhtml,
        ),
    ];
    ordered_pages.extend(content_pages);

    // Build EPUB 3.0 package files (`package.opf`, `toc.ncx`, `nav.xhtml`, `container.xml`)
    let pub_id = fs::generate_uuid_v4_like();
    let modified = now.format("%Y-%m-%dT%H:%M:%SZ");

    let mut opf = String::new();
    let _ = writeln!(opf, "<?xml version=\"1.0\" encoding=\"utf-8\"?>");
    let _ = writeln!(
        opf,
        "<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" unique-identifier=\"BookId\">"
    );
    let _ = writeln!(opf, "  <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">");
    let _ = writeln!(opf, "    <dc:identifier id=\"BookId\">{pub_id}</dc:identifier>");
    let _ = writeln!(opf, "    <dc:language>{}</dc:language>", html_escape(locale));
    let _ = writeln!(
        opf,
        "    <dc:title id=\"title1\">{}</dc:title>",
        html_escape(&cart.title)
    );
    let _ = writeln!(opf, "    <meta property=\"title-type\" refines=\"#title1\">main</meta>");
    let _ = writeln!(
        opf,
        "    <meta property=\"file-as\" refines=\"#title1\">{} ePub</meta>",
        html_escape(&cart.title)
    );
    let _ = writeln!(opf, "    <meta property=\"display-seq\" refines=\"#title1\">1</meta>");
    let _ = writeln!(opf, "    <dc:creator id=\"creator1\">Canvas by Instructure</dc:creator>");
    let _ = writeln!(opf, "    <meta property=\"role\" refines=\"#creator1\">aut</meta>");
    let _ = writeln!(opf, "    <meta property=\"display-seq\" refines=\"#creator1\">1</meta>");
    let _ = writeln!(opf, "    <meta property=\"dcterms:modified\">{modified}</meta>");
    let _ = writeln!(opf, "  </metadata>");
    let _ = writeln!(opf, "  <manifest>");
    for f in &cart.files {
        let mt = f.media_type.as_deref().unwrap_or("application/octet-stream");
        let _ = writeln!(
            opf,
            "    <item id=\"{}\" href=\"{}\" media-type=\"{}\"/>",
            html_escape(&f.identifier),
            html_escape(&f.local_path),
            html_escape(mt)
        );
    }
    for (k, _, _) in &ordered_pages {
        let _ = writeln!(
            opf,
            "    <item id=\"item_{}\" href=\"{}.xhtml\" media-type=\"application/xhtml+xml\"/>",
            html_escape(k),
            html_escape(k)
        );
    }
    let _ = writeln!(
        opf,
        "    <item id=\"ncx\" href=\"toc.ncx\" media-type=\"application/x-dtbncx+xml\"/>"
    );
    let _ = writeln!(
        opf,
        "    <item id=\"nav\" href=\"nav.xhtml\" media-type=\"application/xhtml+xml\" properties=\"nav\"/>"
    );
    let _ = writeln!(opf, "  </manifest>");
    let _ = writeln!(opf, "  <spine toc=\"ncx\">");
    for (k, _, _) in &ordered_pages {
        let _ = writeln!(opf, "    <itemref idref=\"item_{}\"/>", html_escape(k));
    }
    let _ = writeln!(opf, "  </spine>");
    let _ = writeln!(opf, "</package>");

    let mut ncx = String::new();
    let _ = writeln!(ncx, "<?xml version=\"1.0\" encoding=\"utf-8\"?>");
    let _ = writeln!(
        ncx,
        "<ncx xmlns=\"http://www.daisy.org/z3986/2005/ncx/\" version=\"2005-1\">"
    );
    let _ = writeln!(ncx, "  <head>");
    let _ = writeln!(ncx, "    <meta name=\"dtb:uid\" content=\"{pub_id}\"/>");
    let _ = writeln!(ncx, "    <meta name=\"dtb:depth\" content=\"1\"/>");
    let _ = writeln!(ncx, "    <meta name=\"dtb:totalPageCount\" content=\"0\"/>");
    let _ = writeln!(ncx, "    <meta name=\"dtb:maxPageNumber\" content=\"0\"/>");
    let _ = writeln!(ncx, "  </head>");
    let _ = writeln!(
        ncx,
        "  <docTitle>\n    <text>{}</text>\n  </docTitle>",
        html_escape(&cart.title)
    );
    let _ = writeln!(ncx, "  <navMap>");
    for (idx, (k, t, _)) in ordered_pages.iter().enumerate() {
        let order = idx + 1;
        let _ = writeln!(
            ncx,
            "    <navPoint id=\"item_{}_\" playOrder=\"{order}\">\n      <navLabel>\n        <text>{}</text>\n      </navLabel>\n      <content src=\"{}.xhtml\"/>\n    </navPoint>",
            html_escape(k),
            html_escape(t),
            html_escape(k)
        );
    }
    let _ = writeln!(ncx, "  </navMap>");
    let _ = writeln!(ncx, "</ncx>");

    let mut nav = String::new();
    let _ = writeln!(nav, "<?xml version=\"1.0\" encoding=\"utf-8\"?>");
    let _ = writeln!(nav, "<!DOCTYPE html>");
    let _ = writeln!(
        nav,
        "<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\">"
    );
    let _ = writeln!(nav, "  <head>\n    <title>Table of Contents</title>\n  </head>");
    let _ = writeln!(nav, "  <body>\n    <nav epub:type=\"toc\" id=\"toc\">\n      <h1>Table of Contents</h1>\n      <ol>");
    for (k, t, _) in &ordered_pages {
        let _ = writeln!(
            nav,
            "        <li>\n          <a href=\"{}.xhtml\">{}</a>\n        </li>",
            html_escape(k),
            html_escape(t)
        );
    }
    let _ = writeln!(nav, "      </ol>\n    </nav>\n  </body>\n</html>");

    let container_xml = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<container version=\"1.0\" xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\">\n  <rootfiles>\n    <rootfile full-path=\"OEBPS/package.opf\" media-type=\"application/oebps-package+xml\"/>\n  </rootfiles>\n</container>\n";

    // Assemble EPUB zip (mimetype MUST be first entry, stored uncompressed)
    let mut epub_buf = Cursor::new(Vec::new());
    {
        let mut zw = ZipWriter::new(&mut epub_buf);
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        zw.start_file("mimetype", stored)
            .map_err(|e| JobError::new(format!("{e:?}")))?;
        zw.write_all(b"application/epub+zip")
            .map_err(|e| JobError::new(format!("{e:?}")))?;

        zw.start_file("META-INF/container.xml", deflated)
            .map_err(|e| JobError::new(format!("{e:?}")))?;
        zw.write_all(container_xml.as_bytes())
            .map_err(|e| JobError::new(format!("{e:?}")))?;

        // Sort OEBPS entries alphabetically like GEPUB does
        let mut oebps: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for f in &cart.files {
            oebps.insert(format!("OEBPS/{}", f.local_path), f.bytes.clone());
        }
        for (k, _, xhtml) in &ordered_pages {
            oebps.insert(format!("OEBPS/{k}.xhtml"), xhtml.as_bytes().to_vec());
        }
        oebps.insert("OEBPS/nav.xhtml".into(), nav.into_bytes());
        oebps.insert("OEBPS/package.opf".into(), opf.into_bytes());
        oebps.insert("OEBPS/toc.ncx".into(), ncx.into_bytes());

        for (name, data) in oebps {
            zw.start_file(name, deflated)
                .map_err(|e| JobError::new(format!("{e:?}")))?;
            zw.write_all(&data)
                .map_err(|e| JobError::new(format!("{e:?}")))?;
        }
        zw.finish().map_err(|e| JobError::new(e.to_string()))?;
    }

    // Build unsupported files zip (if any)
    let unsupported_zip = if cart.unsupported_files.is_empty() {
        None
    } else {
        let mut zbuf = Cursor::new(Vec::new());
        {
            let mut zw = ZipWriter::new(&mut zbuf);
            let deflated =
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            let mut used_names: HashSet<String> = HashSet::new();
            for uf in &cart.unsupported_files {
                if uf.bytes.is_empty() && uf.zip_path.is_empty() {
                    continue;
                }
                let mut name = uf.local_path.clone();
                let mut count = 0usize;
                while !used_names.insert(name.clone()) {
                    count += 1;
                    name = format!("{} ({count})", uf.local_path);
                }
                zw.start_file(name, deflated)
                    .map_err(|e| JobError::new(format!("{e:?}")))?;
                zw.write_all(&uf.bytes)
                    .map_err(|e| JobError::new(format!("{e:?}")))?;
            }
            zw.finish().map_err(|e| JobError::new(e.to_string()))?;
        }
        Some((format!("{prefix}.zip"), zbuf.into_inner()))
    };

    Ok(BuiltEpub {
        epub_filename: format!("{prefix}.epub"),
        epub_bytes: epub_buf.into_inner(),
        unsupported_zip,
    })
}

// ---------------------------------------------------------------------------
// WebZipExport (`CC::Exporter::WebZip::ZipPackage`)
// ---------------------------------------------------------------------------

fn readable_submission_types(raw: Option<&str>) -> Option<String> {
    let s = raw?.trim();
    if s.is_empty() || matches!(s, "none" | "not_graded" | "wiki_page") {
        return None;
    }
    let parts: Vec<&str> = s
        .split(',')
        .filter_map(|t| match t.trim() {
            "online_quiz" => Some("a quiz"),
            "online_upload" => Some("a file upload"),
            "online_text_entry" => Some("a text entry box"),
            "online_url" => Some("a website url"),
            "student_annotation" => Some("a student annotation"),
            "discussion_topic" => Some("a discussion post"),
            "wiki_page" => Some("a content page"),
            "media_recording" => Some("a media recording"),
            "on_paper" => Some("on paper"),
            "external_tool" => Some("an external tool"),
            "peer_review" => Some("a peer review"),
            _ => None,
        })
        .collect();
    match parts.len() {
        0 => None,
        1 => Some(parts[0].to_string()),
        2 => Some(format!("{} or {}", parts[0], parts[1])),
        _ => {
            let last = parts.last().unwrap();
            let head = &parts[..parts.len() - 1];
            Some(format!("{}, or {last}", head.join(", ")))
        }
    }
}

fn format_in_tz(dt: Option<NaiveDateTime>, tz: &CalTz) -> Value {
    let Some(ndt) = dt else {
        return Value::Null;
    };
    let off_secs = tz.offset_at_utc(ndt);
    let local = tz.utc_to_local(ndt);
    let iso = if off_secs == 0 {
        format!("{}Z", local.format("%Y-%m-%dT%H:%M:%S"))
    } else {
        let sign = if off_secs >= 0 { '+' } else { '-' };
        let abs = off_secs.unsigned_abs();
        let h = abs / 3600;
        let m = (abs % 3600) / 60;
        format!("{}{sign}{h:02}:{m:02}", local.format("%Y-%m-%dT%H:%M:%S"))
    };
    Value::String(iso)
}

fn convert_web_zip_html(html: &str, link_ctx: &mut ExportLinkContext) -> String {
    static IMG_LAZY_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?is)<img\b([^>]*?)(/?)>"#).unwrap());
    let mut s = link_ctx.rewrite_html(html);
    for (pat, rep) in [
        ("$IMS-CC-FILEBASE$", "viewer/files"),
        ("%24IMS-CC-FILEBASE%24", "viewer/files"),
        ("$CANVAS_OBJECT_REFERENCE$/", ""),
        ("%24CANVAS_OBJECT_REFERENCE%24/", ""),
        ("$CANVAS_COURSE_REFERENCE$/", ""),
        ("%24CANVAS_COURSE_REFERENCE%24/", ""),
        ("$WIKI_REFERENCE$/", ""),
        ("%24WIKI_REFERENCE%24/", ""),
    ] {
        s = s.replace(pat, rep);
    }
    s = IMG_LAZY_RE
        .replace_all(&s, |caps: &regex::Captures<'_>| {
            let attrs = caps[1].trim_end();
            if attrs.to_ascii_lowercase().contains("loading=") {
                format!("<img{attrs}>")
            } else {
                format!("<img{attrs} loading=\"lazy\">")
            }
        })
        .into_owned();
    s
}

fn course_tab_hidden(tab_config: Option<&str>, tab_id: &str) -> bool {
    let Some(raw) = tab_config else {
        return false;
    };
    let Ok(val) = canvas_core::yaml::decode_ruby(raw) else {
        return false;
    };
    if let R::Array(items) = val {
        for item in items {
            if let R::Hash(h) | R::HashWithIndifferentAccess(h) = item {
                let id_match = settings::hash_get(&h, "id").is_some_and(|v| {
                    matches!(v, R::Str(s) | R::Symbol(s) if s == tab_id)
                });
                if id_match {
                    return matches!(settings::hash_get(&h, "hidden"), Some(R::Bool(true)));
                }
            }
        }
    }
    false
}

fn resolve_viewer_dist_dir(app_root: Option<&Path>) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(root) = app_root {
        let cfg = root.join("config/offline_web.yml");
        if let Ok(raw) = std::fs::read_to_string(&cfg)
            && let Ok(R::Hash(h) | R::HashWithIndifferentAccess(h)) = canvas_core::yaml::decode_ruby(&raw)
        {
            let env_entries = settings::hash_get(&h, "test")
                .or_else(|| settings::hash_get(&h, "development"))
                .or_else(|| settings::hash_get(&h, "production"));
            if let Some(R::Hash(eh) | R::HashWithIndifferentAccess(eh)) = env_entries
                && matches!(settings::hash_get(eh, "local"), Some(R::Bool(true)))
                && let Some(R::Str(p)) = settings::hash_get(eh, "path_to_dist")
            {
                candidates.push(PathBuf::from(p));
            }
        }
        candidates.push(root.join("node_modules/canvas_offline_course_viewer/dist"));
    }
    candidates.push(PathBuf::from("/usr/src/app/node_modules/canvas_offline_course_viewer/dist"));
    candidates.push(PathBuf::from("node_modules/canvas_offline_course_viewer/dist"));
    candidates.into_iter().find(|p| p.is_dir())
}

fn build_file_tree(rel_paths: &[(String, usize)]) -> Option<Value> {
    if rel_paths.is_empty() {
        return None;
    }
    #[derive(Default)]
    struct DirNode {
        dirs: BTreeMap<String, DirNode>,
        files: BTreeMap<String, usize>,
    }
    impl DirNode {
        fn insert(&mut self, parts: &[&str], size: usize) {
            if parts.len() == 1 {
                self.files.insert(parts[0].to_string(), size);
            } else if parts.len() > 1 {
                self.dirs
                    .entry(parts[0].to_string())
                    .or_default()
                    .insert(&parts[1..], size);
            }
        }
        fn to_json(&self) -> Vec<Value> {
            let mut out = Vec::new();
            for (name, sub) in &self.dirs {
                out.push(json!({
                    "type": "folder",
                    "name": name,
                    "size": Value::Null,
                    "files": sub.to_json(),
                }));
            }
            for (name, size) in &self.files {
                out.push(json!({
                    "type": "file",
                    "name": name,
                    "size": size,
                    "files": Value::Null,
                }));
            }
            out
        }
    }
    let mut root = DirNode::default();
    for (p, sz) in rel_paths {
        let trimmed = p.trim_start_matches('/');
        let parts: Vec<&str> = trimmed.split('/').filter(|s| !s.is_empty()).collect();
        root.insert(&parts, *sz);
    }
    Some(Value::Array(root.to_json()))
}

fn add_dir_to_zip<W: std::io::Write + std::io::Seek>(
    zw: &mut ZipWriter<W>,
    dir: &Path,
    base: &Path,
    prefix: &str,
    opts: SimpleFileOptions,
) -> Result<(), JobError> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| JobError::new(format!("read_dir {}: {e}", dir.display())))?
        .filter_map(|e| e.ok().map(|de| de.path()))
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            add_dir_to_zip(zw, &path, base, prefix, opts)?;
        } else if path.is_file() {
            let rel = path
                .strip_prefix(base)
                .map_err(|e| JobError::new(format!("{e:?}")))?;
            let zip_name = format!("{prefix}/{}", rel.to_string_lossy().replace('\\', "/"));
            let data = std::fs::read(&path)
                .map_err(|e| JobError::new(format!("read {}: {e}", path.display())))?;
            zw.start_file(zip_name, opts)
                .map_err(|e| JobError::new(format!("{e:?}")))?;
            zw.write_all(&data)
                .map_err(|e| JobError::new(format!("{e:?}")))?;
        }
    }
    Ok(())
}

async fn convert_to_web_zip_inner(
    env: &Env<'_>,
    row: &EpubExportRow,
    shard_id: Option<i64>,
) -> Result<(), JobError> {
    let ce_id = row
        .content_export_id
        .ok_or_else(|| JobError::new("WebZipExport has no content_export"))?;
    let shard = resolve_shard_id(env.pool, shard_id).await?;
    let store = fs::LocalStore::from_env(env.local).map_err(|e| JobError::new(e.0))?;
    let (imscc_bytes, global) = load_cartridge_bytes(env.pool, &store, ce_id, env.now()).await?;
    let def_shard = shard.unwrap_or(0);
    let mk_key = |asset: &str| key_on_shard(asset, "", global, def_shard);

    let cart = convert_cartridge(&imscc_bytes, true, env.now())?;
    let prefix = filename_prefix(&cart.title, env.now());
    let viewer_prefix = format!("{prefix}/viewer");
    let files_prefix = format!("{viewer_prefix}/files");

    let course_row: (String, i64, i64, Option<String>) = sqlx::query_as(
        "SELECT COALESCE(name, ''), account_id, root_account_id, tab_configuration FROM courses WHERE id = $1",
    )
    .bind(row.course_id)
    .fetch_optional(env.pool)
    .await?
    .ok_or_else(|| JobError::not_found("Course"))?;
    let (course_name, account_id, root_account_id, tab_config) = course_row;

    let user_tz_str: Option<String> = sqlx::query_scalar("SELECT time_zone FROM users WHERE id = $1")
        .bind(row.user_id)
        .fetch_optional(env.pool)
        .await?
        .flatten();
    let tz = CalTz::known_or_utc(user_tz_str.as_deref());
    let language = infer_locale(env.pool, row.course_id, row.user_id, account_id).await;

    let last_download: Option<NaiveDateTime> = sqlx::query_scalar(
        "SELECT created_at FROM epub_exports
         WHERE type = 'WebZipExport' AND course_id = $1 AND user_id = $2
         ORDER BY id DESC LIMIT 1",
    )
    .bind(row.course_id)
    .bind(row.user_id)
    .fetch_optional(env.pool)
    .await?;

    // Load cached progress or compute directly
    let cache_key = format!("web_zip_export_user_progress_rust_{}", global_id_for(row.id, shard));
    let current_progress = match cache_read_json(&cache_key).await {
        Some(p) => p,
        None => compute_and_advance_module_progress(env, row.course_id, row.user_id, false).await?,
    };

    let mut link_ctx = ExportLinkContext {
        course_id: row.course_id,
        global,
        ..Default::default()
    };

    // Load course objects to build Canvas -> exportId maps and item details
    #[derive(Clone)]
    struct AsgnInfo {
        id: i64,
        description: Option<String>,
        submission_types: Option<String>,
        grading_type: Option<String>,
        points_possible: Option<f64>,
        due_at: Option<NaiveDateTime>,
        lock_at: Option<NaiveDateTime>,
        unlock_at: Option<NaiveDateTime>,
        workflow_state: String,
    }
    let asgn_rows: Vec<(
        i64,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<f64>,
        Option<NaiveDateTime>,
        Option<NaiveDateTime>,
        Option<NaiveDateTime>,
        String,
    )> = sqlx::query_as(
        "SELECT id, description, submission_types, grading_type, points_possible,
                due_at, lock_at, unlock_at, COALESCE(workflow_state, 'published')
         FROM assignments WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(row.course_id)
    .fetch_all(env.pool)
    .await?;
    let mut asgn_by_id: HashMap<i64, AsgnInfo> = HashMap::new();
    let mut asgn_by_key: HashMap<String, i64> = HashMap::new();
    for r in asgn_rows {
        let info = AsgnInfo {
            id: r.0,
            description: r.1,
            submission_types: r.2,
            grading_type: r.3,
            points_possible: r.4,
            due_at: r.5,
            lock_at: r.6,
            unlock_at: r.7,
            workflow_state: r.8,
        };
        let k = mk_key(&format!("assignment_{}", r.0));
        link_ctx.assignment_mig_ids.insert(r.0, k.clone());
        asgn_by_key.insert(k, r.0);
        asgn_by_id.insert(r.0, info);
    }

    #[derive(Clone)]
    struct PageInfo {
        id: i64,
        body: Option<String>,
        workflow_state: String,
    }
    let page_rows: Vec<(i64, Option<String>, String, Option<String>)> = sqlx::query_as(
        "SELECT id, body, COALESCE(workflow_state, 'active'), url
         FROM wiki_pages WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(row.course_id)
    .fetch_all(env.pool)
    .await?;
    let mut page_by_id: HashMap<i64, PageInfo> = HashMap::new();
    let mut page_by_key: HashMap<String, i64> = HashMap::new();
    for r in page_rows {
        let k = mk_key(&format!("wiki_page_{}", r.0));
        if let Some(u) = r.3 {
            link_ctx.page_urls.insert(r.0, u);
        }
        page_by_key.insert(k, r.0);
        page_by_id.insert(
            r.0,
            PageInfo {
                id: r.0,
                body: r.1,
                workflow_state: r.2,
            },
        );
    }

    #[derive(Clone)]
    struct TopicInfo {
        id: i64,
        message: Option<String>,
        lock_at: Option<NaiveDateTime>,
        delayed_post_at: Option<NaiveDateTime>,
        assignment_id: Option<i64>,
        workflow_state: String,
    }
    let topic_rows: Vec<(
        i64,
        Option<String>,
        Option<NaiveDateTime>,
        Option<NaiveDateTime>,
        Option<i64>,
        String,
    )> = sqlx::query_as(
        "SELECT id, message, lock_at, delayed_post_at, assignment_id, COALESCE(workflow_state, 'active')
         FROM discussion_topics WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(row.course_id)
    .fetch_all(env.pool)
    .await?;
    let mut topic_by_id: HashMap<i64, TopicInfo> = HashMap::new();
    let mut topic_by_key: HashMap<String, i64> = HashMap::new();
    let mut asgn_key_to_topic_key: HashMap<String, String> = HashMap::new();
    for r in topic_rows {
        let k = mk_key(&format!("discussion_topic_{}", r.0));
        link_ctx.topic_mig_ids.insert(r.0, k.clone());
        if let Some(aid) = r.4 {
            asgn_key_to_topic_key.insert(mk_key(&format!("assignment_{aid}")), k.clone());
        }
        topic_by_key.insert(k, r.0);
        topic_by_id.insert(
            r.0,
            TopicInfo {
                id: r.0,
                message: r.1,
                lock_at: r.2,
                delayed_post_at: r.3,
                assignment_id: r.4,
                workflow_state: r.5,
            },
        );
    }

    #[derive(Clone)]
    struct QuizInfo {
        id: i64,
        description: Option<String>,
        question_count: i64,
        time_limit: Option<i32>,
        allowed_attempts: i32,
        quiz_type: String,
        assignment_id: Option<i64>,
        points_possible: Option<f64>,
        due_at: Option<NaiveDateTime>,
        lock_at: Option<NaiveDateTime>,
        unlock_at: Option<NaiveDateTime>,
        workflow_state: String,
    }
    let quiz_rows: Vec<(
        i64,
        Option<String>,
        Option<i32>,
        Option<i32>,
        Option<i32>,
        Option<String>,
        Option<i64>,
        Option<f64>,
        Option<NaiveDateTime>,
        Option<NaiveDateTime>,
        Option<NaiveDateTime>,
        String,
    )> = sqlx::query_as(
        "SELECT id, description, question_count, time_limit, allowed_attempts, quiz_type,
                assignment_id, points_possible, due_at, lock_at, unlock_at,
                COALESCE(workflow_state, 'available')
         FROM quizzes WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(row.course_id)
    .fetch_all(env.pool)
    .await?;
    let mut quiz_by_id: HashMap<i64, QuizInfo> = HashMap::new();
    let mut quiz_by_key: HashMap<String, i64> = HashMap::new();
    let mut asgn_key_to_quiz_key: HashMap<String, String> = HashMap::new();
    for r in quiz_rows {
        let k = mk_key(&format!("quizzes:quiz_{}", r.0));
        link_ctx.quiz_mig_ids.insert(r.0, k.clone());
        if let Some(aid) = r.6 {
            asgn_key_to_quiz_key.insert(mk_key(&format!("assignment_{aid}")), k.clone());
        }
        quiz_by_key.insert(k, r.0);
        quiz_by_id.insert(
            r.0,
            QuizInfo {
                id: r.0,
                description: r.1,
                question_count: r.2.unwrap_or(0) as i64,
                time_limit: r.3,
                allowed_attempts: r.4.unwrap_or(1),
                quiz_type: r.5.unwrap_or_else(|| "assignment".into()),
                assignment_id: r.6,
                points_possible: r.7,
                due_at: r.8,
                lock_at: r.9,
                unlock_at: r.10,
                workflow_state: r.11,
            },
        );
    }

    // Attachments with folder full_name
    let att_rows: Vec<(i64, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT a.id, a.display_name, f.full_name
         FROM attachments a
         LEFT JOIN folders f ON f.id = a.folder_id
         WHERE a.context_type = 'Course' AND a.context_id = $1 AND a.file_state <> 'deleted'",
    )
    .bind(row.course_id)
    .fetch_all(env.pool)
    .await?;
    let att_by_id: HashMap<i64, (String, String)> = att_rows
        .into_iter()
        .map(|(id, dn, fnm)| {
            let dn_s = dn.unwrap_or_default();
            let fnm_s = fnm.unwrap_or_default();
            let stripped = fnm_s
                .trim_start_matches('/')
                .strip_prefix("course files")
                .unwrap_or(&fnm_s)
                .trim_matches('/');
            let rel = if stripped.is_empty() {
                dn_s.clone()
            } else {
                format!("{stripped}/{dn_s}")
            };
            link_ctx.attachment_paths.insert(id, rel);
            link_ctx
                .attachment_mig_ids
                .insert(id, mk_key(&format!("attachment_{id}")));
            (id, (dn_s, fnm_s))
        })
        .collect();

    let add_assignment_details = |obj: &mut Map<String, Value>, ctype: &str, cid: i64| {
        let mut backing_asgn: Option<&AsgnInfo> = None;
        match ctype {
            "Assignment" => {
                if let Some(a) = asgn_by_id.get(&cid) {
                    obj.insert(
                        "submissionTypes".into(),
                        match readable_submission_types(a.submission_types.as_deref()) {
                            Some(s) => Value::String(s),
                            None => Value::Null,
                        },
                    );
                    let graded = a.grading_type.as_deref() != Some("not_graded");
                    obj.insert("graded".into(), Value::Bool(graded));
                    backing_asgn = Some(a);
                }
            }
            "Quizzes::Quiz" => {
                if let Some(q) = quiz_by_id.get(&cid) {
                    // create_key(nil) keys the empty string.
                    let a_asset = q.assignment_id.map(|aid| format!("assignment_{aid}")).unwrap_or_default();
                    let a_key = Value::String(mk_key(&a_asset));
                    obj.insert("assignmentExportId".into(), a_key);
                    obj.insert("questionCount".into(), json!(q.question_count));
                    obj.insert("timeLimit".into(), json!(q.time_limit));
                    obj.insert("attempts".into(), json!(q.allowed_attempts));
                    let graded = q.quiz_type != "survey";
                    obj.insert("graded".into(), Value::Bool(graded));
                    if let Some(aid) = q.assignment_id
                        && let Some(a) = asgn_by_id.get(&aid)
                    {
                        backing_asgn = Some(a);
                    } else {
                        if graded {
                            obj.insert("pointsPossible".into(), json!(q.points_possible));
                        }
                        obj.insert("dueAt".into(), format_in_tz(q.due_at, &tz));
                        obj.insert("lockAt".into(), format_in_tz(q.lock_at, &tz));
                        obj.insert("unlockAt".into(), format_in_tz(q.unlock_at, &tz));
                    }
                }
            }
            "DiscussionTopic" => {
                if let Some(t) = topic_by_id.get(&cid) {
                    obj.insert("lockAt".into(), format_in_tz(t.lock_at, &tz));
                    obj.insert("unlockAt".into(), format_in_tz(t.delayed_post_at, &tz));
                    if let Some(aid) = t.assignment_id
                        && let Some(a) = asgn_by_id.get(&aid)
                    {
                        obj.insert(
                            "assignmentExportId".into(),
                            Value::String(mk_key(&format!("assignment_{aid}"))),
                        );
                        obj.insert("graded".into(), Value::Bool(true));
                        backing_asgn = Some(a);
                    } else {
                        obj.insert("graded".into(), Value::Bool(false));
                    }
                }
            }
            _ => {}
        }
        if let Some(a) = backing_asgn {
            if obj.get("graded").and_then(|v| v.as_bool()) == Some(true) {
                obj.insert("pointsPossible".into(), json!(a.points_possible));
            }
            obj.insert("dueAt".into(), format_in_tz(a.due_at, &tz));
            obj.insert("lockAt".into(), format_in_tz(a.lock_at, &tz));
            obj.insert("unlockAt".into(), format_in_tz(a.unlock_at, &tz));
        }
    };

    // Build modules JSON
    let db_mods = mdb::course_modules(env.pool, row.course_id, false).await?;
    let active_mods: Vec<&mdb::ContextModuleRow> = db_mods.iter().filter(|m| m.active()).collect();
    let active_mod_ids: HashSet<i64> = active_mods.iter().map(|m| m.id).collect();
    let active_mod_id_vec: Vec<i64> = active_mods.iter().map(|m| m.id).collect();
    let all_tags = mdb::context_module_tags_for_modules(env.pool, &active_mod_id_vec, false).await?;

    let mut modules_json: Vec<Value> = Vec::new();
    let mut linked_items: HashSet<String> = HashSet::new();

    for cm in &active_mods {
        let unlock_date = cm
            .unlock_at
            .filter(|u| *u > env.now().into())
            .map(|u| format_in_tz(Some(u.representative), &tz))
            .unwrap_or(Value::Null);
        let prereqs: Vec<i64> = mdb::parse_prerequisites(cm.prerequisites.as_deref())
            .unwrap_or_default()
            .into_iter()
            .map(|p| p.id)
            .filter(|id| active_mod_ids.contains(id))
            .collect();
        let comp_reqs = mdb::parse_completion_requirements(cm.completion_requirements.as_deref())
            .unwrap_or_default();
        let req_type = if cm.requirement_count == Some(1) {
            json!("one")
        } else if !comp_reqs.is_empty() {
            json!("all")
        } else {
            Value::Null
        };
        let mod_prog = current_progress.get(&cm.id);
        let mod_locked = cm.unlock_at.is_some_and(|u| u > env.now().into())
            || mod_prog.is_some_and(|mp| mp.status == "locked");
        let mod_status = if mod_locked {
            "locked".to_string()
        } else {
            let s = mod_prog.map(|mp| mp.status.as_str()).unwrap_or("unlocked");
            if s == "locked" {
                "unlocked".to_string()
            } else {
                s.to_string()
            }
        };

        let mut items_json = Vec::new();
        for tag in all_tags
            .iter()
            .filter(|t| t.context_module_id == Some(cm.id) && t.workflow_state == "active")
        {
            let ctype = tag.content_type_str();
            let mut item_obj = Map::new();
            item_obj.insert("id".into(), json!(tag.id));
            item_obj.insert("title".into(), json!(tag.title.clone().unwrap_or_default()));
            item_obj.insert("type".into(), json!(ctype));
            item_obj.insert("indent".into(), json!(tag.indent.unwrap_or(0)));
            let item_locked = mod_locked;
            item_obj.insert("locked".into(), json!(item_locked));

            if ctype != "ContextModuleSubHeader" {
                if let Some(cid) = tag.content_id {
                    if matches!(ctype, "Assignment" | "Quizzes::Quiz" | "DiscussionTopic") {
                        add_assignment_details(&mut item_obj, ctype, cid);
                    }
                }
                let req_for_item = comp_reqs.iter().find(|r| r.id == tag.id);
                if let Some(r) = req_for_item {
                    item_obj.insert("requirement".into(), json!(r.kind));
                    if let Some(ms) = r.min_score {
                        item_obj.insert("requiredPoints".into(), json!(ms));
                    }
                } else {
                    item_obj.insert("requirement".into(), Value::Null);
                }
                let completed = mod_prog
                    .and_then(|mp| mp.items.get(&tag.id).copied())
                    .unwrap_or(false);
                item_obj.insert("completed".into(), json!(completed));

                if !item_locked {
                    let content_val = match (ctype, tag.content_id) {
                        ("ExternalUrl", _) => json!(tag.url.clone().unwrap_or_default()),
                        ("Assignment", Some(cid)) => {
                            let html = asgn_by_id
                                .get(&cid)
                                .and_then(|a| a.description.as_deref())
                                .unwrap_or("");
                            json!(convert_web_zip_html(html, &mut link_ctx))
                        }
                        ("Quizzes::Quiz", Some(cid)) => {
                            let html = quiz_by_id
                                .get(&cid)
                                .and_then(|q| q.description.as_deref())
                                .unwrap_or("");
                            json!(convert_web_zip_html(html, &mut link_ctx))
                        }
                        ("DiscussionTopic", Some(cid)) => {
                            let html = topic_by_id
                                .get(&cid)
                                .and_then(|t| t.message.as_deref())
                                .unwrap_or("");
                            json!(convert_web_zip_html(html, &mut link_ctx))
                        }
                        ("WikiPage", Some(cid)) => {
                            let html = page_by_id
                                .get(&cid)
                                .and_then(|p| p.body.as_deref())
                                .unwrap_or("");
                            json!(convert_web_zip_html(html, &mut link_ctx))
                        }
                        ("Attachment", Some(cid)) => {
                            if let Some((dn, full_name)) = att_by_id.get(&cid) {
                                let stripped = full_name
                                    .trim_start_matches('/')
                                    .strip_prefix("course files")
                                    .unwrap_or(full_name)
                                    .trim_matches('/');
                                let rel = if stripped.is_empty() {
                                    format!("/{dn}")
                                } else {
                                    format!("/{stripped}/{dn}")
                                };
                                linked_items.insert(rel.clone());
                                json!(format!("viewer/files{rel}"))
                            } else {
                                Value::Null
                            }
                        }
                        _ => Value::Null,
                    };
                    item_obj.insert("content".into(), content_val);
                }

                if matches!(
                    ctype,
                    "Assignment" | "Quizzes::Quiz" | "DiscussionTopic" | "WikiPage"
                ) && let Some(cid) = tag.content_id
                {
                    let prefix_str = match ctype {
                        "Assignment" => "assignment",
                        "Quizzes::Quiz" => "quizzes:quiz",
                        "DiscussionTopic" => "discussion_topic",
                        "WikiPage" => "wiki_page",
                        _ => "",
                    };
                    let exp_id = mk_key(&format!("{prefix_str}_{cid}"));
                    if !item_locked {
                        linked_items.insert(exp_id.clone());
                    }
                    item_obj.insert("exportId".into(), json!(exp_id));
                }
            }
            items_json.push(Value::Object(item_obj));
        }

        modules_json.push(json!({
            "id": cm.id,
            "name": cm.name,
            "status": mod_status,
            "unlockDate": unlock_date,
            "prereqs": prereqs,
            "requirement": req_type,
            "sequential": cm.require_sequential_progress.unwrap_or(false),
            "exportId": mk_key(&format!("context_module_{}", cm.id)),
            "items": items_json,
        }));
    }

    // Also include referenced linked items from HTML content if any tab is hidden
    let hidden_pages = course_tab_hidden(tab_config.as_deref(), "wiki");
    let hidden_asgns = course_tab_hidden(tab_config.as_deref(), "assignments");
    let hidden_topics = course_tab_hidden(tab_config.as_deref(), "discussions");
    let hidden_quizzes = course_tab_hidden(tab_config.as_deref(), "quizzes");
    let hidden_files = course_tab_hidden(tab_config.as_deref(), "files");

    if hidden_pages || hidden_asgns || hidden_topics || hidden_quizzes || hidden_files {
        static LINK_SCAN_RE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r#"(?:assignments|quizzes|discussion_topics|pages|viewer/files)/([^"'?#\s<>]+)"#)
                .unwrap()
        });
        for m in &modules_json {
            if let Some(items) = m.get("items").and_then(|v| v.as_array()) {
                for it in items {
                    if let Some(content) = it.get("content").and_then(|v| v.as_str()) {
                        for cap in LINK_SCAN_RE.captures_iter(content) {
                            let full = &cap[0];
                            let id = &cap[1];
                            if full.starts_with("viewer/files/") {
                                linked_items.insert(format!("/{id}"));
                            } else {
                                linked_items.insert(id.to_string());
                                if let Some(tk) = asgn_key_to_topic_key.get(id) {
                                    linked_items.insert(tk.clone());
                                }
                                if let Some(qk) = asgn_key_to_quiz_key.get(id) {
                                    linked_items.insert(qk.clone());
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Build non-module arrays (`pages`, `assignments`, `discussion_topics`, `quizzes`)
    let mut pages_json = Vec::new();
    for p in &cart.pages {
        if hidden_pages && !linked_items.contains(&p.identifier) {
            continue;
        }
        let content = page_by_key
            .get(&p.identifier)
            .and_then(|id| page_by_id.get(id))
            .and_then(|pi| pi.body.as_deref())
            .map(|h| convert_web_zip_html(h, &mut link_ctx))
            .unwrap_or_else(|| p.text.clone());
        pages_json.push(json!({
            "exportId": p.identifier,
            "title": p.title,
            "type": "WikiPage",
            "content": content,
            "frontPage": p.front_page,
        }));
    }

    let mut asgns_json = Vec::new();
    for a in &cart.assignments {
        if hidden_asgns && !linked_items.contains(&a.identifier) {
            continue;
        }
        let Some(&aid) = asgn_by_key.get(&a.identifier) else {
            continue;
        };
        let content = asgn_by_id
            .get(&aid)
            .and_then(|ai| ai.description.as_deref())
            .map(|h| convert_web_zip_html(h, &mut link_ctx))
            .unwrap_or_default();
        let mut obj = Map::new();
        obj.insert("exportId".into(), json!(a.identifier));
        obj.insert("title".into(), json!(a.title));
        obj.insert("type".into(), json!("Assignment"));
        obj.insert("content".into(), json!(content));
        add_assignment_details(&mut obj, "Assignment", aid);
        asgns_json.push(Value::Object(obj));
    }

    let mut topics_json = Vec::new();
    for t in &cart.topics {
        let Some(&tid) = topic_by_key.get(&t.identifier) else {
            continue;
        };
        if hidden_topics
            && !linked_items.contains(&t.identifier)
            && !(!hidden_asgns && topic_by_id.get(&tid).and_then(|ti| ti.assignment_id).is_some())
        {
            continue;
        }
        let content = topic_by_id
            .get(&tid)
            .and_then(|ti| ti.message.as_deref())
            .map(|h| convert_web_zip_html(h, &mut link_ctx))
            .unwrap_or_default();
        let mut obj = Map::new();
        obj.insert("exportId".into(), json!(t.identifier));
        obj.insert("title".into(), json!(t.title));
        obj.insert("type".into(), json!("DiscussionTopic"));
        obj.insert("content".into(), json!(content));
        add_assignment_details(&mut obj, "DiscussionTopic", tid);
        topics_json.push(Value::Object(obj));
    }

    let mut quizzes_json = Vec::new();
    for q in &cart.quizzes {
        let Some(&qid) = quiz_by_key.get(&q.identifier) else {
            continue;
        };
        if hidden_quizzes
            && !linked_items.contains(&q.identifier)
            && !(!hidden_asgns && quiz_by_id.get(&qid).and_then(|qi| qi.assignment_id).is_some())
        {
            continue;
        }
        let content = quiz_by_id
            .get(&qid)
            .and_then(|qi| qi.description.as_deref())
            .map(|h| convert_web_zip_html(h, &mut link_ctx))
            .unwrap_or_default();
        let mut obj = Map::new();
        obj.insert("exportId".into(), json!(q.identifier));
        obj.insert("title".into(), json!(q.title));
        obj.insert("type".into(), json!("Quizzes::Quiz"));
        obj.insert("content".into(), json!(content));
        add_assignment_details(&mut obj, "Quizzes::Quiz", qid);
        quizzes_json.push(Value::Object(obj));
    }

    // All files (unsupported + supported, matching `exporter.unsupported_files + exporter.cartridge_json[:files]`)
    let mut all_files: Vec<&CartridgeFile> = Vec::new();
    for f in &cart.unsupported_files {
        all_files.push(f);
    }
    for f in &cart.files {
        all_files.push(f);
    }
    if hidden_files {
        all_files.retain(|f| {
            let ident = f.local_path.strip_prefix("media").unwrap_or(&f.local_path);
            linked_items.contains(ident)
        });
    }

    let mut tree_entries: Vec<(String, usize)> = Vec::new();
    let mut zip_buf = Cursor::new(Vec::new());
    {
        let mut zw = ZipWriter::new(&mut zip_buf);
        let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let mut used_names: HashSet<String> = HashSet::new();

        for f in &all_files {
            if f.bytes.is_empty() && f.zip_path.is_empty() {
                continue;
            }
            let rel_under_files = f.local_path.strip_prefix("media/").unwrap_or(&f.local_path);
            let mut full_zip_path = format!("{files_prefix}/{rel_under_files}");
            let mut count = 0usize;
            while !used_names.insert(full_zip_path.clone()) {
                count += 1;
                full_zip_path = format!("{files_prefix}/{rel_under_files} ({count})");
            }
            zw.start_file(&full_zip_path, deflated)
                .map_err(|e| JobError::new(format!("{e:?}")))?;
            zw.write_all(&f.bytes)
                .map_err(|e| JobError::new(format!("{e:?}")))?;
            tree_entries.push((rel_under_files.to_string(), f.bytes.len()));
        }

        let course_data = json!({
            "language": language,
            "lastDownload": format_in_tz(last_download, &tz),
            "title": course_name,
            "modules": modules_json,
            "pages": pages_json,
            "assignments": asgns_json,
            "discussion_topics": topics_json,
            "quizzes": quizzes_json,
            "files": build_file_tree(&tree_entries),
        });
        let js_payload = format!("window.COURSE_DATA = {}", serde_json::to_string(&course_data).unwrap());
        zw.start_file(format!("{viewer_prefix}/course-data.js"), deflated)
            .map_err(|e| JobError::new(format!("{e:?}")))?;
        zw.write_all(js_payload.as_bytes())
            .map_err(|e| JobError::new(format!("{e:?}")))?;

        // Bundle `node_modules/canvas_offline_course_viewer/dist`
        let app_root = std::env::var_os("CANVAS_ROOT").map(PathBuf::from);
        if let Some(dist_dir) = resolve_viewer_dist_dir(app_root.as_deref()) {
            add_dir_to_zip(&mut zw, &dist_dir, &dist_dir, &prefix, deflated)?;
        }
        zw.finish().map_err(|e| JobError::new(e.to_string()))?;
    }

    let zip_filename = format!("{prefix}.zip");
    store_epub_attachment(
        env,
        &store,
        row.id,
        root_account_id,
        &zip_filename,
        "application/zip",
        &zip_buf.into_inner(),
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_imscc() -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zw = ZipWriter::new(&mut buf);
            let opts = SimpleFileOptions::default();
            let manifest = r#"<?xml version="1.0" encoding="UTF-8"?>
<manifest identifier="m1" xmlns="http://www.imsglobal.org/xsd/imsccv1p1/imscp_v1p1" xmlns:imsmd="http://ltsc.ieee.org/xsd/LOM">
  <metadata><imsmd:lom><imsmd:general><imsmd:title><imsmd:string>Test Course</imsmd:string></imsmd:title></imsmd:general></imsmd:lom></metadata>
  <resources>
    <resource identifier="r_img" type="webcontent" href="web_resources/photo.jpg"><file href="web_resources/photo.jpg"/></resource>
    <resource identifier="r_pdf" type="webcontent" href="web_resources/notes.pdf"><file href="web_resources/notes.pdf"/></resource>
    <resource identifier="r_asgn" type="associatedcontent/imscc_xmlv1p1/learning-application-resource" href="r_asgn/a.html">
      <file href="r_asgn/a.html"/>
      <file href="r_asgn/assignment_settings.xml"/>
    </resource>
  </resources>
</manifest>"#;
            zw.start_file("imsmanifest.xml", opts).unwrap();
            zw.write_all(manifest.as_bytes()).unwrap();
            zw.start_file("web_resources/photo.jpg", opts).unwrap();
            zw.write_all(b"JPGDATA").unwrap();
            zw.start_file("web_resources/notes.pdf", opts).unwrap();
            zw.write_all(b"PDFDATA").unwrap();
            zw.start_file("r_asgn/a.html", opts).unwrap();
            zw.write_all(br#"<html><head><title>A1</title></head><body><p><img src="$IMS-CC-FILEBASE$/photo.jpg"/> <a href="$IMS-CC-FILEBASE$/notes.pdf">PDF</a></p></body></html>"#).unwrap();
            zw.start_file("r_asgn/assignment_settings.xml", opts).unwrap();
            zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><assignment identifier="r_asgn"><title>A1</title><workflow_state>published</workflow_state><due_at>2026-12-25T12:00:00</due_at><grading_type>points</grading_type><points_possible>10.0</points_possible><submission_types>online_text_entry,online_upload</submission_types></assignment>"#).unwrap();
            zw.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn builds_valid_epub3_and_unsupported_zip() {
        let now = NaiveDate::from_ymd_opt(2026, 12, 17)
            .unwrap()
            .and_hms_opt(12, 0, 0)
            .unwrap();
        let built = build_epub_and_files_zip(&sample_imscc(), true, "en", now).unwrap();
        assert!(built.epub_filename.starts_with("Test-Course-"));
        assert!(built.epub_filename.ends_with(".epub"));

        let mut z = ZipArchive::new(Cursor::new(&built.epub_bytes)).unwrap();
        {
            let mut first = z.by_index(0).unwrap();
            assert_eq!(first.name().unwrap(), "mimetype");
            assert_eq!(first.compression(), CompressionMethod::Stored);
            let mut s = String::new();
            first.read_to_string(&mut s).unwrap();
            assert_eq!(s, "application/epub+zip");
        }
        let mut asgn_xhtml = String::new();
        z.by_name("OEBPS/assignments.xhtml")
            .unwrap()
            .read_to_string(&mut asgn_xhtml)
            .unwrap();
        assert!(asgn_xhtml.contains(r#"src="media/photo.jpg""#));
        assert!(asgn_xhtml.contains("File notes.pdf could not be included in the ePub document."));
        assert!(asgn_xhtml.contains("Due at: Dec 25 at 12am"));
        assert!(asgn_xhtml.contains("Submitting: Online Text Entry, Online Upload"));

        let (uz_name, uz_bytes) = built.unsupported_zip.expect("unsupported zip");
        assert!(uz_name.ends_with(".zip"));
        let mut uz = ZipArchive::new(Cursor::new(&uz_bytes)).unwrap();
        let mut pdf = Vec::new();
        uz.by_name("media/notes.pdf").unwrap().read_to_end(&mut pdf).unwrap();
        assert_eq!(pdf, b"PDFDATA");
    }

    #[test]
    fn readable_submission_types_matches_rails() {
        assert_eq!(
            readable_submission_types(Some("online_text_entry,online_upload")).as_deref(),
            Some("a text entry box or a file upload")
        );
        assert_eq!(readable_submission_types(Some("none")), None);
        assert_eq!(
            readable_submission_types(Some("online_text_entry,online_url,online_upload")).as_deref(),
            Some("a text entry box, a website url, or a file upload")
        );
    }
}
