//! Full content migration runtime for:
//! - `ContentMigration#import_content` (Course, Account, QuizzesNext, Blueprint/Master Course, Course Template)
//! - `CC::Importer::CCWorker#perform`
//! - `Canvas::Migration::Worker::CourseCopyWorker#perform`
//! - `Canvas::Migration::Worker::QtiWorker#perform` (enabled QTI conversion + import)

pub(super) mod mastery_paths;
use mastery_paths::Owner;

use super::{
    Version,
    convert::{self, ArchiveContents, ConvertOptions, PackageType},
    export,
    links::{DateShiftOptions, ImportLinkResolver},
};
use canvas_core::yaml::{RubyValue as R, encode_ruby};
use canvas_db::{
    assignment_versions, assignments_store, files_store as files,
    migrations_rows::{self as mdb, ContentMigrationRow as Migration},
    pages_store,
};
use canvas_jobs::{
    progress::{self, Event},
    worker::{Env, JobError},
};
use canvas_web_core::{
    canvas_http,
    file_store as fs,
    routes::{calendar::tz::CalTz, migrations as yaml_settings, pages::json::page_version_yaml},
};
use chrono::{NaiveDate, NaiveDateTime};
use serde_json::{Map, Value as V, json};
use sqlx::PgPool;
use std::collections::{BTreeMap, HashMap};
use std::io::{Cursor, Read};
use zip::ZipArchive;

pub const IMPORT_CONTENT_TAG: &str = "ContentMigration#import_content";
/// `Canvas::Migration::MigratorHelper::OVERVIEW_JSON`
pub const OVERVIEW_JSON: &str = "overview.json";
pub const COURSE_COPY_TAG: &str = "Canvas::Migration::Worker::CourseCopyWorker#perform";

// =========================================================================
// YAML Settings Helpers
// =========================================================================

fn yaml_hash_entries_lenient(raw: Option<&str>) -> Vec<(R, R)> {
    let entries = yaml_settings::yaml_hash_entries(raw);
    if !entries.is_empty() {
        return entries;
    }
    let Some(raw) = raw.filter(|s| !s.trim().is_empty()) else {
        return Vec::new();
    };
    match canvas_core::yaml::decode_job(raw) {
        Ok(R::Hash(e) | R::HashWithIndifferentAccess(e)) => e,
        _ => Vec::new(),
    }
}

fn parse_settings_json(raw: Option<&str>) -> V {
    let entries = yaml_hash_entries_lenient(raw);
    ruby_entries_to_json(&entries)
}

fn ruby_entries_to_json(entries: &[(R, R)]) -> V {
    let mut m = Map::new();
    for (k, v) in entries {
        let key = match k {
            R::Symbol(s) | R::Str(s) => s.clone(),
            R::Int(i) => i.to_string(),
            _ => continue,
        };
        m.insert(key, ruby_to_json(v));
    }
    V::Object(m)
}

pub fn ruby_to_json(v: &R) -> V {
    match v {
        R::Nil => V::Null,
        R::Bool(b) => json!(b),
        R::Int(i) => json!(i),
        R::Float(f) => json!(f),
        R::Str(s) | R::Symbol(s) | R::Class(s) | R::Module(s) => json!(s),
        R::Array(arr) => V::Array(arr.iter().map(ruby_to_json).collect()),
        R::Hash(entries) | R::HashWithIndifferentAccess(entries) => ruby_entries_to_json(entries),
        R::Object { class, ivars } => {
            if class == "ActiveSupport::TimeWithZone" || class == "Time" {
                for (k, val) in ivars {
                    if matches!(k, R::Str(s) | R::Symbol(s) if s == "utc" || s == "time") {
                        return ruby_to_json(val);
                    }
                }
            }
            ruby_entries_to_json(ivars)
        }
        R::ActiveRecord { id, .. } => json!(id),
        _ => V::Null,
    }
}

pub fn json_to_ruby(v: &V) -> R {
    match v {
        V::Null => R::Nil,
        V::Bool(b) => R::Bool(*b),
        V::Number(n) => {
            if let Some(i) = n.as_i64() {
                R::Int(i)
            } else {
                R::Float(n.as_f64().unwrap_or(0.0))
            }
        }
        V::String(s) => R::Str(s.clone()),
        V::Array(arr) => R::Array(arr.iter().map(json_to_ruby).collect()),
        V::Object(map) => R::Hash(
            map.iter()
                .map(|(k, val)| (R::Str(k.clone()), json_to_ruby(val)))
                .collect(),
        ),
    }
}

fn update_yaml_settings(raw: Option<&str>, updates: &[(&str, R)]) -> String {
    let mut entries = yaml_hash_entries_lenient(raw);
    let hwia = raw.is_some_and(|s| {
        s.starts_with("--- !ruby/hash:ActiveSupport::HashWithIndifferentAccess")
    });
    for (k, v) in updates {
        if hwia {
            yaml_settings::hash_set_str(&mut entries, k, indifferent(v.clone()));
        } else if yaml_settings::hash_get(&entries, k).is_some() {
            yaml_settings::hash_set_str(&mut entries, k, v.clone());
        } else {
            entries.push((R::Symbol((*k).into()), v.clone()));
        }
    }
    if hwia {
        yaml_settings::encode_settings(entries)
    } else {
        encode_ruby(&R::Hash(entries))
    }
}

/// `migration_settings[:migration_ids_to_import]` with the importers'
/// `[:copy][category][mig_id] = value` writes applied (None when unchanged).
/// New keys are strings; a hash added under an indifferent hash is indifferent.
fn copy_with_additions(raw: Option<&str>, added: &[(String, Option<(String, R)>)]) -> Option<R> {
    if added.is_empty() {
        return None;
    }
    let entries = yaml_hash_entries_lenient(raw);
    let (ids_hwia, mut ids) = match yaml_settings::hash_get(&entries, "migration_ids_to_import") {
        Some(R::Hash(e)) => (false, e.clone()),
        Some(R::HashWithIndifferentAccess(e)) => (true, e.clone()),
        _ => return None,
    };
    let (copy_hwia, mut copy) = match yaml_settings::hash_get(&ids, "copy") {
        Some(R::Hash(e)) => (false, e.clone()),
        Some(R::HashWithIndifferentAccess(e)) => (true, e.clone()),
        _ => return None,
    };
    let wrap = |hwia: bool, e: Vec<(R, R)>| if hwia { R::HashWithIndifferentAccess(e) } else { R::Hash(e) };
    for (category, item) in added {
        let (cat_hwia, mut cat) = match yaml_settings::hash_get(&copy, category) {
            Some(R::Hash(e)) => (false, e.clone()),
            Some(R::HashWithIndifferentAccess(e)) => (true, e.clone()),
            _ => (copy_hwia, Vec::new()),
        };
        if let Some((mig_id, value)) = item {
            yaml_settings::hash_set_str(&mut cat, mig_id, value.clone());
        }
        yaml_settings::hash_set_str(&mut copy, category, wrap(cat_hwia, cat));
    }
    yaml_settings::hash_set_str(&mut ids, "copy", wrap(copy_hwia, copy));
    Some(wrap(ids_hwia, ids))
}

fn capture_cm_job_id(raw: Option<&str>, job_id: i64) -> String {
    let entries = yaml_hash_entries_lenient(raw);
    let mut ids = match yaml_settings::hash_get(&entries, "job_ids") {
        Some(R::Array(ids)) => ids.clone(),
        _ => vec![],
    };
    if !ids.iter().any(|id| matches!(id, R::Int(v) if *v == job_id)) {
        ids.push(R::Int(job_id));
    }
    update_yaml_settings(raw, &[("job_ids", R::Array(ids))])
}

fn is_truthy(v: Option<&V>) -> bool {
    match v {
        Some(V::Bool(b)) => *b,
        Some(V::String(s)) => matches!(s.as_str(), "true" | "1" | "yes" | "on"),
        Some(V::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        _ => false,
    }
}

/// Canvas cartridge dates are epoch milliseconds. Older and external
/// packages also supply ISO strings.
fn migration_time(value: Option<&V>) -> Option<NaiveDateTime> {
    match value? {
        V::Number(n) => chrono::DateTime::from_timestamp_millis(n.as_i64()?).map(|dt| dt.naive_utc()),
        v => parse_ts(v.as_str()),
    }
}

pub(super) fn parse_ts(s: Option<&str>) -> Option<NaiveDateTime> {
    let s = s?.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
        return Some(dt.naive_utc());
    }
    for fmt in [
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d",
    ] {
        if let Ok(ndt) = NaiveDateTime::parse_from_str(s, fmt) {
            return Some(ndt);
        }
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return d.and_hms_opt(0, 0, 0);
    }
    None
}

// =========================================================================
// Progress, Attachments, Issues & Lifecycle Helpers
// =========================================================================

async fn ensure_cm_progress(
    pool: &PgPool,
    cm: &Migration,
    now: NaiveDateTime,
) -> Result<i64, JobError> {
    if let Some(p) = mdb::find_progress_by_contexts(pool, "ContentMigration", &[cm.id])
        .await?
        .remove(&cm.id)
    {
        Ok(p.id)
    } else {
        Ok(mdb::reset_or_create_progress(
            pool,
            "ContentMigration",
            cm.id,
            "content_migration",
            cm.user_id,
            "queued",
            now,
        )
        .await?
        .id)
    }
}

async fn set_cm_progress(
    pool: &PgPool,
    cm_id: i64,
    pid: i64,
    pct: f64,
    now: NaiveDateTime,
) -> Result<(), JobError> {
    sqlx::query("UPDATE content_migrations SET progress=$2, updated_at=$3 WHERE id=$1")
        .bind(cm_id)
        .bind(pct)
        .bind(now)
        .execute(pool)
        .await?;
    sqlx::query("UPDATE progresses SET completion=$2, updated_at=$3 WHERE id=$1")
        .bind(pid)
        .bind(pct)
        .bind(now)
        .execute(pool)
        .await?;
    Ok(())
}

async fn add_migration_issue(
    pool: &PgPool,
    cm_id: i64,
    description: &str,
    issue_type: &str,
    error_message: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), JobError> {
    sqlx::query(
        "INSERT INTO migration_issues
         (content_migration_id, description, workflow_state, issue_type, error_message, created_at, updated_at)
         VALUES ($1, $2, 'active', $3, $4, $5, $5)",
    )
    .bind(cm_id)
    .bind(description)
    .bind(issue_type)
    .bind(error_message)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

/// `ContentMigration#for_course_template?`: `initiated_source == :course_template`
/// (`Course#copy_from_course_template`). `for_course_template` and the
/// `course_template_copy` type are the pipeline tests' older markers.
fn is_course_template(settings: &V, cm: &Migration) -> bool {
    settings.get("initiated_source").and_then(V::as_str) == Some("course_template")
        || is_truthy(settings.get("for_course_template"))
        || cm.migration_type.as_deref() == Some("course_template_copy")
}

/// `t(:unexpected_error)`, `fail_with_error!`'s issue without an `error_message:`.
const UNEXPECTED_ERROR: &str = "There was an unexpected error, please contact support.";

fn date_shift_errors(settings: &V) -> Vec<&'static str> {
    let Some(ds) = settings.get("date_shift_options") else {
        return Vec::new();
    };
    let enabled = |v: Option<&V>| match v {
        Some(V::String(s)) => yaml_settings::value_to_boolean(Some(s)),
        other => is_truthy(other),
    };
    yaml_settings::date_shift_errors(
        enabled(ds.get("shift_dates")),
        enabled(ds.get("remove_dates")),
        enabled(settings.get("send_item_notifications")),
    )
}

fn cm_valid(settings: &V) -> bool {
    date_shift_errors(settings).is_empty()
}

fn cm_record_invalid(settings: &V) -> JobError {
    let errors = date_shift_errors(settings).into_iter()
        .map(|message| format!("Date shift options {message}"))
        .collect::<Vec<_>>();
    JobError::raised("ActiveRecord::RecordInvalid", format!("Validation failed: {}", errors.join(", ")))
}

/// `Canvas::Errors.capture_exception(:content_migration, error)` inside the job.
async fn capture_content_migration(env: &Env<'_>, error: &JobError) -> Result<Option<i64>, JobError> {
    capture_exception(env, "content_migration", error).await
}

/// `Canvas::Errors.capture_exception(category, error)` inside the job.
pub(super) async fn capture_exception(
    env: &Env<'_>,
    category: &str,
    error: &JobError,
) -> Result<Option<i64>, JobError> {
    use canvas_core::yaml::Value as Y;
    let fields =
        canvas_jobs::error_report::with_job_context(vec![(Y::Str("type".into()), Y::Str(category.into()))]);
    Ok(canvas_jobs::error_report::log_exception(env.pool, category, error, fields, env.now()).await?)
}

/// `ContentMigration#fail_with_error!(error, error_message:, issue_level:)`:
/// the issue (an `:error` one captures the exception), the progress, and a
/// `save` as `failed` with its callbacks.
pub async fn fail_with_error(
    env: &Env<'_>,
    cm_id: i64,
    error: &JobError,
    error_message: Option<&str>,
    issue_type: &str,
) -> Result<(), JobError> {
    let now = env.now();
    let Some(cm) = mdb::content_migration_by_id(env.pool, cm_id).await? else {
        return Ok(());
    };
    // add_issue: ISSUE_TYPE_TO_ERROR_LEVEL_MAP; only :error writes a report.
    let report = if issue_type == "error" { capture_content_migration(env, error).await? } else { None };
    let description = error_message.unwrap_or(UNEXPECTED_ERROR);
    sqlx::query(
        "INSERT INTO migration_issues
         (content_migration_id, description, workflow_state, issue_type, error_report_id, created_at, updated_at)
         SELECT $1, $2, 'active', $3, $4, $5, $5
         WHERE NOT EXISTS (SELECT 1 FROM migration_issues WHERE content_migration_id=$1 AND issue_type=$3
           AND description=$2 AND error_message IS NULL AND fix_issue_html_url IS NULL)",
    )
    .bind(cm_id)
    .bind(description)
    .bind(issue_type)
    .bind(report)
    .bind(now)
    .execute(env.pool)
    .await?;
    let settings = parse_settings_json(cm.migration_settings.as_deref());
    if !is_truthy(settings.get("skip_job_progress"))
        && let Some(p) = mdb::find_progress_by_contexts(env.pool, "ContentMigration", &[cm_id])
            .await?
            .remove(&cm_id)
    {
        let _ = progress::fire(&mut *env.pool.acquire().await?, p.id, Event::Fail, now).await;
    }
    save_failed(env, &cm, &settings).await
}

/// `self.workflow_state = :failed; save` and its callbacks, then
/// `update_master_migration("failed")` for a blueprint import.
async fn save_failed(env: &Env<'_>, cm: &Migration, settings: &V) -> Result<(), JobError> {
    let now = env.now();
    if cm_valid(settings) && cm.workflow_state != "failed" {
        // set_started_at_and_finished_at, then check_for_blocked_migration
        sqlx::query(
            "UPDATE content_migrations SET workflow_state='failed', finished_at=COALESCE(finished_at,$2), updated_at=$2
             WHERE id=$1",
        )
        .bind(cm.id)
        .bind(now)
        .execute(env.pool)
        .await?;
        if let Some(ct) = cm.context_type.as_deref() {
            mdb::unblock_next_queued_migration(env.pool, ct, cm.context_id, now).await?;
        }
    }
    if cm.migration_type.as_deref() == Some("master_course_import")
        && let Some(mm_id) = settings.get("master_migration_id").and_then(V::as_i64)
    {
        let _ = super::blueprint::update_import_state(
            env,
            cm.id,
            cm.context_id,
            mm_id,
            "failed",
            &std::collections::BTreeSet::new(),
            None,
            now,
        )
        .await;
    }
    Ok(())
}

/// `ContentMigration#import_content`'s `rescue => e`: `failed`, the
/// captured report's id in `last_error`, `save`, and the master migration.
async fn import_failed(env: &Env<'_>, cm_id: i64, error: &JobError) -> Result<(), JobError> {
    let Some(mut cm) = mdb::content_migration_by_id(env.pool, cm_id).await? else {
        return Ok(());
    };
    let report = capture_content_migration(env, error).await?;
    let settings_yaml = update_yaml_settings(
        cm.migration_settings.as_deref(),
        &[("last_error", R::Str(format!("ErrorReport:{}", report.map_or(String::new(), |id| id.to_string()))))],
    );
    let settings = parse_settings_json(Some(&settings_yaml));
    if cm_valid(&settings) {
        sqlx::query("UPDATE content_migrations SET migration_settings=$2, updated_at=$3 WHERE id=$1")
            .bind(cm.id)
            .bind(&settings_yaml)
            .bind(env.now())
            .execute(env.pool)
            .await?;
    }
    cm.migration_settings = Some(settings_yaml);
    save_failed(env, &cm, &settings).await
}

/// `Canvas::Migration::Worker.upload_overview_file` / `upload_exported_data`:
/// `Attachment.new(context: cm)`, so no user, and `processed` once stored.
async fn upload_cm_file(
    pool: &PgPool,
    store: &fs::LocalStore,
    cm: &Migration,
    filename: &str,
    content_type: &str,
    bytes: &[u8],
    now: NaiveDateTime,
) -> Result<i64, JobError> {
    let path = filename.rsplit_once('/').map(|_| filename);
    let name = filename.rsplit('/').next().unwrap_or(filename);
    insert_cm_attachment(pool, store, cm, name, content_type, bytes, None, "processed", path, now).await
}

async fn store_cm_attachment(
    pool: &PgPool,
    store: &fs::LocalStore,
    cm: &Migration,
    filename: &str,
    content_type: &str,
    bytes: &[u8],
    now: NaiveDateTime,
) -> Result<i64, JobError> {
    insert_cm_attachment(pool, store, cm, filename, content_type, bytes, cm.user_id, "unattached", None, now).await
}

#[allow(clippy::too_many_arguments)]
async fn insert_cm_attachment(
    pool: &PgPool,
    store: &fs::LocalStore,
    cm: &Migration,
    filename: &str,
    content_type: &str,
    bytes: &[u8],
    user_id: Option<i64>,
    workflow_state: &str,
    upload_path: Option<&str>,
    now: NaiveDateTime,
) -> Result<i64, JobError> {
    let root = cm.root_account_id.unwrap_or_default();
    let safe_name = fs::sanitize_filename(filename);
    let md5 = fs::md5_hex(bytes);
    let att_root = crate::job_handlers::attachment_root(pool, root).await?;
    let row = files::insert_attachment_at_position(
        pool,
        &files::NewAttachment {
            context_type: "ContentMigration",
            context_id: cm.id,
            root_account_id: att_root,
            folder_id: None,
            user_id,
            filename: &safe_name,
            display_name: filename,
            content_type,
            uuid: &fs::generate_uuid(),
            locked: false,
            file_state: "available",
            workflow_state,
            category: "uncategorized",
            namespace: Some(&format!("account_{att_root}")),
            size: Some(bytes.len() as i64),
            md5: Some(&md5),
            now,
        },
        None,
    )
    .await?;
    let multipart = upload_path.map(|path| (path, if filename == OVERVIEW_JSON { "application/json" } else { content_type }));
    store
        .store_attachment_with_upload(pool, &row, bytes, now, multipart)
        .await
        .map_err(|e| JobError::new(e.to_string()))?;
    Ok(row.id)
}

/// Ruby's `Errno` message for an `io::Error`.
fn ruby_errno_message(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::NotFound => "No such file or directory".into(),
        std::io::ErrorKind::PermissionDenied => "Permission denied".into(),
        _ => e.to_string(),
    }
}

async fn load_cm_archive_bytes(
    env: &Env<'_>,
    store: &fs::LocalStore,
    cm: &mut Migration,
    settings: &V,
) -> Result<(Vec<u8>, String), JobError> {
    if let Some(att_id) = cm.attachment_id {
        let (att_pool, att_local, _) = record_home(env, att_id).await?;
        let mut att = files::attachment_by_id(&att_pool, att_local)
            .await?
            .ok_or_else(|| JobError::not_found("Attachment"))?;
        if att_local != att_id {
            // Another shard's attachment: attachment_fu builds its local path
            // from `id` under this shard, the global id, not where it was written.
            att.id = att_id;
            if att.instfs_uuid.is_none() && att.root_attachment_id.is_none() {
                let name = att.filename.clone().unwrap_or_default();
                return match store.read(att_id, &name) {
                    Ok(bytes) => Ok((bytes, name)),
                    Err(e) => Err(JobError::new(format!(
                        "Error identifying package type: {} @ rb_sysopen - {}",
                        ruby_errno_message(&e),
                        store.full_filename(att_id, &name).display()
                    ))),
                };
            }
        }
        let bytes = store
            .read_attachment(&att_pool, &att, env.now())
            .await
            .map_err(|e| JobError::new(e.to_string()))?;
        return Ok((bytes, att.filename.unwrap_or_default()));
    }
    if let Some(url) = settings.get("file_url").and_then(V::as_str).filter(|s| !s.is_empty()) {
        let resp = canvas_http::get(url, 5, env.local)
            .await
            .map_err(|e| JobError::new(format!("{e:?}")))?;
        if !(200..300).contains(&resp.status) {
            return Err(JobError::new(format!("HTTP {}", resp.status)));
        }
        let name = fs::infer_filename_from_url(url)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "migration.imscc".to_string());
        let att_id = store_cm_attachment(
            env.pool,
            store,
            cm,
            &name,
            fs::mimetype(&name),
            &resp.body,
            env.now(),
        )
        .await?;
        cm.attachment_id = Some(att_id);
        sqlx::query("UPDATE content_migrations SET attachment_id=$2, updated_at=$3 WHERE id=$1")
            .bind(cm.id)
            .bind(att_id)
            .bind(env.now())
            .execute(env.pool)
            .await?;
        return Ok((resp.body, name));
    }
    Err(JobError::new("File required for content migration."))
}

// =========================================================================
// 1. `CC::Importer::CCWorker#perform`
// =========================================================================

pub async fn perform_cc_worker(env: &Env<'_>, migration_id: i64, job_id: i64) -> Result<(), JobError> {
    let now = env.now();
    let mut cm = mdb::content_migration_by_id(env.pool, migration_id)
        .await?
        .ok_or_else(|| JobError::not_found("ContentMigration"))?;
    let store = fs::LocalStore::from_env(env.local).map_err(|e| JobError::new(e.0))?;
    let captured = capture_cm_job_id(cm.migration_settings.as_deref(), job_id);
    // `cm.save if cm.capture_job_id`: an invalid migration's save writes nothing.
    if cm_valid(&parse_settings_json(Some(&captured))) {
        sqlx::query("UPDATE content_migrations SET migration_settings=$2, updated_at=$3 WHERE id=$1")
            .bind(cm.id)
            .bind(&captured)
            .bind(now)
            .execute(env.pool)
            .await?;
    }
    cm.migration_settings = Some(captured);

    let settings = parse_settings_json(cm.migration_settings.as_deref());
    let skip_progress = is_truthy(settings.get("skip_job_progress"));
    let pid = ensure_cm_progress(env.pool, &cm, now).await?;
    if !skip_progress {
        let _ = progress::fire(&mut *env.pool.acquire().await?, pid, Event::Start, now).await;
    }

    let run = run_cc_worker_inner(env, &store, &mut cm, &settings, pid, job_id).await;
    if let Err(err) = &run {
        let msg = err.message.clone();
        let issue_type = if msg.contains("Unsupported content package")
            || msg.contains("File required")
            || msg.contains("Error identifying package")
            || msg.contains("User isn't allowed to edit global outcomes")
            || msg.contains("A partner ID is required")
            || msg.contains("A partner key is required")
            || msg.contains("partner_id & partner_key are required")
            || msg.contains("No outcome file or guid given")
        {
            "warning"
        } else {
            "error"
        };
        // `rescue Canvas::Migration::Error => e` passes `error_message: e.message`.
        let message = (issue_type == "warning").then_some(msg.as_str());
        let _ = fail_with_error(env, cm.id, err, message, issue_type).await;
    }
    run
}

async fn discussion_checkpoints_enabled(env: &Env<'_>, cm: &Migration) -> Result<bool, JobError> {
    let account_id: Option<i64> = match cm.context_type.as_deref() {
        Some("Account") => Some(cm.context_id),
        Some("Course") => {
            sqlx::query_scalar("SELECT account_id FROM courses WHERE id=$1")
                .bind(cm.context_id)
                .fetch_optional(env.pool)
                .await?
        }
        Some("Group") => {
            sqlx::query_scalar("SELECT account_id FROM groups WHERE id=$1")
                .bind(cm.context_id)
                .fetch_optional(env.pool)
                .await?
        }
        _ => cm.root_account_id,
    };
    let Some(acct_id) = account_id.or(cm.root_account_id) else {
        return Ok(false);
    };
    let root = cm.root_account_id.unwrap_or(acct_id);
    let flags = canvas_flags::Env {
        pool: env.pool,
        registry: env.flags,
        local: env.local,
        site_admin_id: canvas_db::accounts::special(env.pool, "site_admin")
            .await?
            .map(|a| a.id),
        domain_root_account_id: Some(root),
    };
    let target = match canvas_flags::Target::load(
        &flags,
        canvas_db::feature_flags::ContextRef::Account(acct_id),
    )
    .await?
    {
        Some(t) => t,
        None => return Ok(false),
    };
    Ok(flags
        .feature_enabled(&target, "discussion_checkpoints")
        .await?)
}

async fn run_cc_worker_inner(
    env: &Env<'_>,
    store: &fs::LocalStore,
    cm: &mut Migration,
    settings: &V,
    pid: i64,
    job_id: i64,
) -> Result<(), JobError> {
    let now = env.now();
    let for_course_copy = cm.migration_type.as_deref() == Some("course_copy_importer");
    let import_immediately = is_truthy(settings.get("import_immediately"))
        || cm.migration_type.as_deref() == Some("course_copy_importer");
    let no_archive_file = is_truthy(settings.get("no_archive_file"));
    let explicit_converter = settings.get("converter_class").and_then(V::as_str);
    // `update_conversion_progress`: halved when `import_immediately?`
    let halve = is_truthy(settings.get("import_immediately"));
    let conversion = |p: f64| if halve { p * 0.5 } else { p };

    set_cm_progress(env.pool, cm.id, pid, conversion(1.0), now).await?;

    let disc_checkpoints = discussion_checkpoints_enabled(env, cm).await.unwrap_or(false);
    let conv_opts = ConvertOptions {
        is_discussion_checkpoints_enabled: disc_checkpoints,
        convert_html_to_pages: false,
        qti_enabled: !super::convert::qti_converter_absent(),
        deletions: settings.get("deletions").cloned(),
        export_folder_path: convert::export_folder(now, cm.user_id.map(|user| (cm.id, user)))?,
        selectable_outcomes: true,
    };

    let has_file_source = cm.attachment_id.is_some()
        || settings
            .get("file_url")
            .and_then(V::as_str)
            .map(|s| !s.is_empty())
            .unwrap_or(false);

    let result = if explicit_converter == Some("AcademicBenchmark::Converter")
        || (no_archive_file && cm.migration_type.as_deref() == Some("academic_benchmark_importer"))
    {
        let archive_bytes = if has_file_source {
            let (bytes, _filename) = load_cm_archive_bytes(env, store, cm, settings).await?;
            Some(bytes)
        } else if !no_archive_file {
            return Err(JobError::new("File required for content migration."));
        } else {
            None
        };
        super::academic_benchmark::convert_academic_benchmark_async(
            env,
            cm.user_id,
            settings,
            archive_bytes.as_deref(),
            &conv_opts,
        )
        .await?
    } else if no_archive_file && !has_file_source {
        if explicit_converter.is_none() {
            return Err(JobError::new(
                "converter_class required for content migration with no file",
            ));
        }
        return Err(JobError::new("File required for content migration."));
    } else {
        let (bytes, filename) = load_cm_archive_bytes(env, store, cm, settings).await?;
        let archive = ArchiveContents::from_bytes(&bytes, &filename).map_err(JobError::new)?;

        let pkg_type = if let Some(cls) = explicit_converter {
            match cls {
                "CC::Importer::Canvas::Converter" => PackageType::CanvasCartridge,
                "CC::Importer::Standard::Converter" => PackageType::CommonCartridge13,
                "Qti::Converter" => PackageType::Qti,
                "MoodleImporter::Converter" => {
                    if archive.has("moodle_backup.xml") {
                        PackageType::Moodle2
                    } else {
                        PackageType::Moodle19
                    }
                }
                "AcademicBenchmark::Converter" => PackageType::AcademicBenchmark,
                _ => convert::identify_package(&archive).map_err(JobError::new)?,
            }
        } else {
            convert::identify_package(&archive).map_err(JobError::new)?
        };

        convert::convert_archive(&archive, &pkg_type, &conv_opts).map_err(JobError::new)?
    };
    for w in &result.warnings {
        add_migration_issue(env.pool, cm.id, w, "warning", None, now).await?;
    }

    // Upload overview attachment
    let ov_bytes = canvas_web_core::page::layout::json_for_html(&result.overview_json).into_bytes();
    let ov_att_id = upload_cm_file(
        env.pool,
        store,
        cm,
        // `Attachment.mimetype("overview.json")`: json isn't in mime_types.yml
        &format!("{}/{}", conv_opts.export_folder_path, OVERVIEW_JSON),
        "unknown/unknown",
        &ov_bytes,
        now,
    )
    .await?;
    set_cm_progress(env.pool, cm.id, pid, conversion(95.0), now).await?;

    // Upload exported_data_cm_<id>.zip attachment
    let exp_zip = convert::build_exported_data_zip(&result).map_err(JobError::new)?;
    let exp_att_id = upload_cm_file(
        env.pool,
        store,
        cm,
        &format!("{}/exported_data_cm_{}.zip", conv_opts.export_folder_path, cm.id),
        "application/zip",
        &exp_zip,
        now,
    )
    .await?;

    // Update migration_settings with worker_class and default migration_ids_to_import
    let mut updates = vec![("worker_class", R::Str(result.worker_class.to_string()))];
    let has_copy = settings
        .get("migration_ids_to_import")
        .and_then(|m| m.get("copy"))
        .is_some();
    if !has_copy {
        updates.push((
            "migration_ids_to_import",
            R::Hash(vec![(
                R::Symbol("copy".into()),
                R::Hash(vec![(R::Symbol("everything".into()), R::Bool(true))]),
            )]),
        ));
    }
    let updated_settings = update_yaml_settings(cm.migration_settings.as_deref(), &updates);

    if cm_valid(settings) {
        sqlx::query(
            "UPDATE content_migrations
             SET overview_attachment_id=$2, exported_attachment_id=$3, migration_settings=$4,
                 workflow_state='exported', progress=100, updated_at=$5
             WHERE id=$1",
        )
        .bind(cm.id)
        .bind(ov_att_id)
        .bind(exp_att_id)
        .bind(&updated_settings)
        .bind(now)
        .execute(env.pool)
        .await?;
    }

    if import_immediately && !for_course_copy {
        perform_import_content(env, cm.id, job_id).await?;
        progress::fire(&mut *env.pool.acquire().await?, pid, Event::Complete, now).await?;
        set_cm_progress(env.pool, cm.id, pid, 100.0, now).await?;
    } else if !for_course_copy {
        set_cm_progress(env.pool, cm.id, pid, 100.0, now).await?;
    }
    Ok(())
}

// =========================================================================
// 2. `Canvas::Migration::Worker::QtiWorker#perform` (Enabled Path)
// =========================================================================

pub async fn perform_qti_worker_enabled(
    env: &Env<'_>,
    migration_id: i64,
    job_id: i64,
) -> Result<(), JobError> {
    let now = env.now();
    let mut cm = mdb::content_migration_by_id(env.pool, migration_id)
        .await?
        .ok_or_else(|| JobError::not_found("ContentMigration"))?;
    let store = fs::LocalStore::from_env(env.local).map_err(|e| JobError::new(e.0))?;
    let pid = ensure_cm_progress(env.pool, &cm, now).await?;
    let _ = progress::fire(&mut *env.pool.acquire().await?, pid, Event::Start, now).await;
    set_cm_progress(env.pool, cm.id, pid, 1.0, now).await?;

    let settings = parse_settings_json(cm.migration_settings.as_deref());
    let run = async {
        let (bytes, filename) = load_cm_archive_bytes(env, &store, &mut cm, &settings).await?;
        let archive = ArchiveContents::from_bytes(&bytes, &filename).map_err(JobError::new)?;
        let conv_opts = ConvertOptions {
            qti_enabled: true,
            export_folder_path: format!("/tmp/canvas_qti_{}", cm.id),
            selectable_outcomes: true,
            ..Default::default()
        };
        let result = convert::convert_archive(&archive, &PackageType::Qti, &conv_opts)
            .map_err(JobError::new)?;
        set_cm_progress(env.pool, cm.id, pid, 50.0, now).await?;

        let ov_bytes =
            serde_json::to_vec(&result.overview_json).map_err(|e| JobError::new(e.to_string()))?;
        let ov_att_id = upload_cm_file(
            env.pool,
            &store,
            &cm,
            OVERVIEW_JSON,
            "unknown/unknown",
            &ov_bytes,
            now,
        )
        .await?;
        let exp_zip = convert::build_exported_data_zip(&result).map_err(JobError::new)?;
        let exp_att_id = upload_cm_file(
            env.pool,
            &store,
            &cm,
            &format!("exported_data_cm_{}.zip", cm.id),
            "application/zip",
            &exp_zip,
            now,
        )
        .await?;

        let mut updates = vec![(
            "migration_ids_to_import",
            R::Hash(vec![(
                R::Symbol("copy".into()),
                R::Hash(vec![(R::Symbol("everything".into()), R::Bool(true))]),
            )]),
        )];
        if let Some(root_path) = result
            .course_json
            .get("files_import_root_path")
            .and_then(V::as_str)
        {
            updates.push(("files_import_root_path", R::Str(root_path.to_string())));
        }
        let updated_settings = update_yaml_settings(cm.migration_settings.as_deref(), &updates);
        if cm_valid(&settings) {
            sqlx::query(
                "UPDATE content_migrations
                 SET overview_attachment_id=$2, exported_attachment_id=$3, migration_settings=$4,
                     progress=100, updated_at=$5
                 WHERE id=$1",
            )
            .bind(cm.id)
            .bind(ov_att_id)
            .bind(exp_att_id)
            .bind(&updated_settings)
            .bind(now)
            .execute(env.pool)
            .await?;
        }

        perform_import_content(env, cm.id, job_id).await?;
        Ok::<(), JobError>(())
    }
    .await;

    if let Err(err) = &run {
        let _ = fail_with_error(env, cm.id, err, None, "error").await;
    }
    run
}

// =========================================================================
// 3. `Canvas::Migration::Worker::CourseCopyWorker#perform`
// =========================================================================

pub async fn perform_course_copy_worker(
    env: &Env<'_>,
    migration_id: i64,
    job_id: i64,
) -> Result<(), JobError> {
    convert::COPY_TMPDIR
        .scope(convert::job_tmpdir(env.now())?, run_course_copy(env, migration_id, job_id))
        .await
}

async fn run_course_copy(
    env: &Env<'_>,
    migration_id: i64,
    job_id: i64,
) -> Result<(), JobError> {
    let now = env.now();
    let cm = mdb::content_migration_by_id(env.pool, migration_id)
        .await?
        .ok_or_else(|| JobError::not_found("ContentMigration"))?;
    let store = fs::LocalStore::from_env(env.local).map_err(|e| JobError::new(e.0))?;

    let updated_settings = update_yaml_settings(
        Some(&capture_cm_job_id(cm.migration_settings.as_deref(), job_id)),
        &[
            ("skip_import_notification", R::Bool(true)),
            ("import_immediately", R::Bool(true)),
        ],
    );
    let pid = ensure_cm_progress(env.pool, &cm, now).await?;
    let _ = progress::fire(&mut *env.pool.acquire().await?, pid, Event::Start, now).await;
    // An invalid migration's `cm.save` calls write nothing.
    let valid = cm_valid(&parse_settings_json(cm.migration_settings.as_deref()));
    if valid {
    sqlx::query(
        "UPDATE content_migrations
         SET workflow_state='pre_processing', migration_settings=$2, started_at=COALESCE(started_at, $3), updated_at=$3
         WHERE id=$1",
    )
    .bind(cm.id)
    .bind(&updated_settings)
    .bind(now)
    .execute(env.pool)
    .await?;
    }

    let settings = parse_settings_json(Some(&updated_settings));
    let for_template = is_course_template(&settings, &cm);
    let source_course_id = cm
        .source_course_id
        .or_else(|| settings.get("source_course_id").and_then(V::as_i64))
        .or_else(|| {
            settings
                .get("source_course_id")
                .and_then(V::as_str)
                .and_then(|s| s.parse::<i64>().ok())
        })
        .ok_or_else(|| JobError::new("Missing source_course_id for CourseCopyWorker"))?;

    let run = async {
        // `cm.source_course || Course.find(source_course_id)`, on its shard
        let (src_pool, src_local, _) = record_home(env, source_course_id).await?;
        let source: Option<i64> = sqlx::query_scalar("SELECT id FROM courses WHERE id=$1")
            .bind(src_local)
            .fetch_optional(&src_pool)
            .await?;
        if source.is_none() {
            return Err(JobError::raised(
                "ActiveRecord::RecordNotFound",
                format!("Couldn't find Course with 'id'={source_course_id}"),
            ));
        }
        // 1. Find cached template export or create synchronous ContentExport
        let ce_id = if for_template {
            find_suitable_template_export(env.pool, source_course_id).await?
        } else {
            None
        };
        let (ce_id, referenced_file_ids) = match ce_id {
            Some(id) => {
                // `cm.content_export = ce` saves the has_one side
                sqlx::query("UPDATE content_exports SET content_migration_id=$2, updated_at=$3 WHERE id=$1")
                    .bind(id)
                    .bind(cm.id)
                    .bind(now)
                    .execute(env.pool)
                    .await?;
                (id, Vec::new())
            }
            None => {
                let out = create_and_run_course_copy_export(
                    env,
                    &store,
                    source_course_id,
                    &cm,
                    &settings,
                    for_template,
                    job_id,
                )
                .await?;
                // the exporter's last set_progress(93), through
                // update_conversion_progress (import_immediately halves it)
                set_cm_progress(env.pool, cm.id, pid, 46.5, now).await?;
                out
            }
        };

        let (ce_pool, ce_local, ce_shard) = record_home(env, ce_id).await?;
        let (ce_state, ce_att_id): (String, Option<i64>) = sqlx::query_as(
            "SELECT workflow_state, attachment_id FROM content_exports WHERE id=$1",
        )
        .bind(ce_local)
        .fetch_one(&ce_pool)
        .await?;
        let cur = env.current_shard_id().await?;
        let ce_att_id = ce_att_id.map(|a| canvas_db::shards::relative_to(a, ce_shard, cur)).transpose()?;

        if ce_state != "exported_for_course_copy" {
            let err_settings = update_yaml_settings(
                Some(&updated_settings),
                &[("last_error", R::Str("ContentExport failed to export course.".into()))],
            );
            // `cm.save`, with `set_started_at_and_finished_at`
            if valid {
                sqlx::query(
                    "UPDATE content_migrations SET workflow_state='failed', migration_settings=$2,
                     finished_at=COALESCE(finished_at, $3), updated_at=$3 WHERE id=$1",
                )
                .bind(cm.id)
                .bind(&err_settings)
                .bind(now)
                .execute(env.pool)
                .await?;
            }
            return Ok(());
        }

        if for_template {
            // `cm.save!`
            if !valid {
                return Err(cm_record_invalid(&settings));
            }
            // Template export already stores converted JSON directly on ce.attachment_id
            let tpl_settings = update_yaml_settings(
                Some(&updated_settings),
                &[
                    ("worker_class", R::Str("CC::Importer::Canvas::Converter".into())),
                ],
            );
            sqlx::query(
                "UPDATE content_migrations
                 SET attachment_id=$2, exported_attachment_id=$2, workflow_state='exported',
                     migration_settings=$3, updated_at=$4
                 WHERE id=$1",
            )
            .bind(cm.id)
            .bind(ce_att_id)
            .bind(&tpl_settings)
            .bind(now)
            .execute(env.pool)
            .await?;
        } else {
            let cc_settings = update_yaml_settings(
                Some(&updated_settings),
                &[(
                    // `{copy: {everything: true}}`: indifferent only when the
                    // settings are (update_yaml_settings converts it)
                    "migration_ids_to_import",
                    R::Hash(vec![(
                        R::Symbol("copy".into()),
                        R::Hash(vec![(R::Symbol("everything".into()), R::Bool(true))]),
                    )]),
                )],
            );
            // `cm.save`: when it fails the CC worker reloads a migration
            // without the attachment ("File required").
            if valid {
                sqlx::query(
                    "UPDATE content_migrations
                     SET attachment_id=$2, migration_settings=$3, updated_at=$4
                     WHERE id=$1",
                )
                .bind(cm.id)
                .bind(ce_att_id)
                .bind(&cc_settings)
                .bind(now)
                .execute(env.pool)
                .await?;
            }
            // `CCWorker#perform` rescues everything into `fail_with_error!`.
            let _ = perform_cc_worker(env, cm.id, job_id).await;
        }

        let current_state: String =
            sqlx::query_scalar("SELECT workflow_state FROM content_migrations WHERE id=$1")
                .bind(cm.id)
                .fetch_one(env.pool)
                .await?;
        if valid && current_state == "exported" {
            sqlx::query(
                "UPDATE content_migrations SET workflow_state='pre_processed', updated_at=$2 WHERE id=$1",
            )
            .bind(cm.id)
            .bind(now)
            .execute(env.pool)
            .await?;
            // `update_import_progress`: 50 + p/2 when `import_immediately?` (always set here)
            set_cm_progress(env.pool, cm.id, pid, 55.0, now).await?;

            // Copy course attachments directly between source & destination courses
            let global_keys: bool =
                sqlx::query_scalar("SELECT COALESCE(global_identifiers, false) FROM content_exports WHERE id=$1")
                    .bind(ce_id)
                    .fetch_one(env.pool)
                    .await?;
            let copied = copy_course_attachments(
                env,
                &store,
                source_course_id,
                cm.context_id,
                cm.root_account_id.unwrap_or_default(),
                &referenced_file_ids,
                &settings,
                global_keys,
                now,
            )
            .await?;
            set_cm_progress(env.pool, cm.id, pid, 60.0, now).await?;

            import_content_after_copy(env, cm.id, job_id, copied).await?;
            copy_smart_search_embeddings(env, cm.id).await?;

            sqlx::query(
                "UPDATE content_migrations
                 SET workflow_state='imported', progress=100, finished_at=$2, updated_at=$2
                 WHERE id=$1",
            )
            .bind(cm.id)
            .bind(now)
            .execute(env.pool)
            .await?;
            let _ = progress::fire(&mut *env.pool.acquire().await?, pid, Event::Complete, now).await;
            set_cm_progress(env.pool, cm.id, pid, 100.0, now).await?;
        }
        Ok::<(), JobError>(())
    }
    .await;

    if let Err(err) = &run {
        let _ = fail_with_error(env, cm.id, err, None, "error").await;
        // `rescue InstFS::ServiceError, ActiveRecord::RecordInvalid` retries
        // the copy (its :warn capture writes no report); every other error
        // is re-raised.
        if matches!(&*err.class, "InstFS::ServiceError" | "ActiveRecord::RecordInvalid") {
            return Err(JobError::retriable(err.message.clone()).caused_by(err));
        }
    }
    run
}

async fn find_suitable_template_export(
    pool: &PgPool,
    source_course_id: i64,
) -> Result<Option<i64>, JobError> {
    let rows: Vec<(i64, Option<String>)> = sqlx::query_as(
        "SELECT ce.id, ce.settings
         FROM content_exports ce
         JOIN courses c ON c.id = ce.context_id
         WHERE ce.context_type='Course' AND ce.context_id=$1
           AND ce.export_type='course_template_copy'
           AND ce.workflow_state='exported_for_course_copy'
           AND ce.user_id IS NULL
           AND ce.created_at >= c.updated_at
         ORDER BY ce.id DESC LIMIT 5",
    )
    .bind(source_course_id)
    .fetch_all(pool)
    .await?;
    for (id, raw) in rows {
        let s = parse_settings_json(raw.as_deref());
        if s.get("selected_content")
            .and_then(|sc| sc.get("attachments"))
            .is_some()
        {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

async fn create_and_run_course_copy_export(
    env: &Env<'_>,
    _store: &fs::LocalStore,
    source_course_id: i64,
    cm: &Migration,
    settings: &V,
    for_template: bool,
    job_id: i64,
) -> Result<(i64, Vec<i64>), JobError> {
    let now = env.now();
    let export_type = if for_template {
        "course_template_copy"
    } else {
        "course_copy"
    };
    // `ce.selected_content = cm.copy_options` on the export's indifferent-access settings
    let mut ce_settings_entries = Vec::new();
    if let Some(copy_opts) = settings.get("copy_options") {
        ce_settings_entries.push((R::Str("selected_content".into()), indifferent(json_to_ruby(copy_opts))));
    }
    let ce_settings_yaml = yaml_settings::encode_settings(ce_settings_entries);
    // `ce.shard = source.shard`, then `source.shard.activate { ce.export }`:
    // the export lives and runs on the source course's shard.
    let cur = env.current_shard_id().await?;
    let src = match canvas_core::id::GlobalId(source_course_id).shard() {
        0 => cur,
        s => s,
    };
    let src_pool = if src == cur { env.pool.clone() } else { record_shard_pool(env, src).await? };
    let rel = |id: i64| canvas_db::shards::relative_to(id, cur, src);
    let ce_id: i64 = sqlx::query_scalar(
        "INSERT INTO content_exports
         (context_type, context_id, user_id, content_migration_id, export_type,
          settings, workflow_state, global_identifiers, created_at, updated_at)
         VALUES ('Course', $1, $2, $3, $4, $5, 'created',
           -- set_global_identifiers: only CC_EXPORT_TYPES, and only while no
           -- earlier one from this course used local identifiers
           $4 = 'course_copy' AND NOT EXISTS (SELECT 1 FROM content_exports
             WHERE context_type='Course' AND context_id=$1 AND global_identifiers=false
               AND export_type IN ('common_cartridge','course_copy','master_course_copy','qti','quizzes2')),
           $6, $6)
         RETURNING id",
    )
    .bind(rel(source_course_id)?)
    .bind(cm.user_id.map(rel).transpose()?)
    .bind(rel(cm.id)?)
    .bind(export_type)
    .bind(&ce_settings_yaml)
    .bind(now)
    .fetch_one(&src_pool)
    .await?;

    let exp_out = if src == cur {
        export::run_content_export(env, ce_id, Some(job_id), Version::V11, None).await?
    } else {
        let src_env = Env { pool: &src_pool, flags: env.flags, local: env.local, now: env.now };
        canvas_jobs::worker::on_shard(
            env.login_pool(),
            src,
            export::run_content_export(&src_env, ce_id, Some(job_id), Version::V11, None),
        )
        .await?
    };
    // `ce.referenced_files.each_value { |att| ... att.export_id }`
    let referenced_keys = exp_out.referenced_file_keys;
    // `ce.selected_content["attachments"] ||= {}` with each referenced file's export id
    let (ce_state, ce_raw): (String, Option<String>) =
        sqlx::query_as("SELECT workflow_state, settings FROM content_exports WHERE id=$1")
            .bind(ce_id)
            .fetch_one(&src_pool)
            .await?;
    if ce_state == "exported_for_course_copy" {
        let mut entries = yaml_settings::yaml_hash_entries(ce_raw.as_deref());
        let mut selected = match yaml_settings::hash_get(&entries, "selected_content") {
            Some(R::HashWithIndifferentAccess(e) | R::Hash(e)) => e.clone(),
            _ => Vec::new(),
        };
        let mut atts = match yaml_settings::hash_get(&selected, "attachments") {
            Some(R::HashWithIndifferentAccess(e) | R::Hash(e)) => e.clone(),
            _ => Vec::new(),
        };
        for key in &referenced_keys {
            yaml_settings::hash_set_str(&mut atts, key, R::Bool(true));
        }
        yaml_settings::hash_set_str(&mut selected, "attachments", R::HashWithIndifferentAccess(atts));
        yaml_settings::hash_set_str(&mut entries, "selected_content", R::HashWithIndifferentAccess(selected));
        sqlx::query("UPDATE content_exports SET settings=$2 WHERE id=$1")
            .bind(ce_id)
            .bind(yaml_settings::encode_settings(entries))
            .execute(&src_pool)
            .await?;
    }
    Ok((canvas_db::shards::relative_to(ce_id, src, cur)?, exp_out.referenced_file_ids))
}

/// A Hash stored into a HashWithIndifferentAccess: nested hashes convert too,
/// with string keys.
fn indifferent(v: R) -> R {
    match v {
        R::Hash(entries) | R::HashWithIndifferentAccess(entries) => R::HashWithIndifferentAccess(
            entries
                .into_iter()
                .map(|(k, v)| (if let R::Symbol(s) = k { R::Str(s) } else { k }, indifferent(v)))
                .collect(),
        ),
        R::Array(items) => R::Array(items.into_iter().map(indifferent).collect()),
        other => other,
    }
}

/// The pool for another shard's records while a job runs on this one.
async fn record_shard_pool(env: &Env<'_>, shard: i64) -> Result<PgPool, JobError> {
    let login = env.login_pool();
    Ok(canvas_db::shards::shard_pool(&login, shard).await?.unwrap_or(login))
}

/// `(pool, local id, shard)` for a key stored on the current shard: another
/// shard's record is global there.
async fn record_home(env: &Env<'_>, id: i64) -> Result<(PgPool, i64, i64), JobError> {
    let cur = env.current_shard_id().await?;
    match canvas_core::id::GlobalId(id).shard() {
        0 => Ok((env.pool.clone(), id, cur)),
        s if s == cur => Ok((env.pool.clone(), canvas_core::id::GlobalId(id).local(), cur)),
        s => Ok((record_shard_pool(env, s).await?, canvas_core::id::GlobalId(id).local(), s)),
    }
}

#[allow(clippy::too_many_arguments)]
async fn copy_course_attachments(
    env: &Env<'_>,
    store: &fs::LocalStore,
    source_course_id: i64,
    dest_course_id: i64,
    root_account_id: i64,
    referenced_ids: &[i64],
    settings: &V,
    global_keys: bool,
    now: NaiveDateTime,
) -> Result<CopiedFiles, JobError> {
    let pool = env.pool;
    let mut copied = CopiedFiles::default();
    let touch_source = !super::blueprint::site_admin_feature_enabled(
        env, root_account_id, "fix_bp_folder_unsynced_issue",
    ).await?;
    let shard_id = canvas_db::default_shard_id(pool).await?;
    let copy_opts = settings.get("copy_options");
    let copy_all = copy_opts.is_none()
        || is_truthy(copy_opts.and_then(|c| c.get("everything")))
        || is_truthy(copy_opts.and_then(|c| c.get("all_attachments")));
    let selected_atts = copy_opts
        .and_then(|c| c.get("attachments"))
        .and_then(V::as_object);
    // `copy_attachments_from_course` starts from the destination root folder
    let dest_root_folder_id = ensure_course_root_folder(pool, dest_course_id, root_account_id, now).await?;

    // Map source folder_id -> full_name
    let src_folders: Vec<(i64, String, Option<String>)> = sqlx::query_as(
        "SELECT id, full_name, workflow_state FROM folders
         WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'",
    )
    .bind(source_course_id)
    .fetch_all(pool)
    .await?;
    let src_folder_map: HashMap<i64, (String, String)> = src_folders
        .into_iter()
        .map(|(id, name, wf)| (id, (name, wf.unwrap_or_else(|| "visible".into()))))
        .collect();

    // Rails materializes the unordered association before updating clone ids.
    let src_atts: Vec<files::AttachmentRow> = sqlx::query_as(
        "SELECT * FROM attachments
         WHERE context_type='Course' AND context_id=$1 AND file_state<>'deleted'",
    )
    .bind(source_course_id)
    .fetch_all(pool)
    .await?;

    for att in src_atts {
        // `source_export.create_key(file)`
        let mig_key = super::manifest::key_on_shard(&format!("attachment_{}", att.id), "", global_keys, shard_id);
        let selected = copy_all
            || referenced_ids.contains(&att.id)
            || selected_atts.is_some_and(|m| is_truthy(m.get(&mig_key)));
        if !selected {
            continue;
        }
        // `file.full_display_path.delete_prefix(root_folder_name)`
        let display = att.display_name.as_deref().unwrap_or_default();
        let export_path = match att.folder_id.and_then(|f| src_folder_map.get(&f)) {
            Some((full_name, _)) => format!("{full_name}/{display}"),
            None => display.to_string(),
        };
        let export_path = export_path.strip_prefix("course files/").map_or(export_path.clone(), str::to_string);
        let target_folder_id = if let Some(fid) = att.folder_id {
            if let Some((full_name, _)) = src_folder_map.get(&fid) {
                let rel = full_name
                    .strip_prefix("course files/")
                    .unwrap_or(full_name.strip_prefix("course files").unwrap_or(""));
                if rel.is_empty() {
                    dest_root_folder_id
                } else {
                    clone_folder_chain(pool, fid, dest_course_id, root_account_id, dest_root_folder_id, touch_source, now).await?
                }
            } else {
                dest_root_folder_id
            }
        } else {
            dest_root_folder_id
        };

        // Clone attachment referencing root_attachment_id (fast dedup, same as Rails `att.clone_for_context`)
        let root_att_id = att.root_attachment_id.unwrap_or(att.id);
        // `clone_for`: the source's ClonedItem, created once
        let cloned_item_id = match att.cloned_item_id {
            Some(id) => id,
            None => {
                let id: i64 = sqlx::query_scalar(
                    "INSERT INTO cloned_items (original_item_id, original_item_type, created_at, updated_at)
                     VALUES ($1, 'Attachment', $2, $2) RETURNING id",
                )
                .bind(att.id)
                .bind(now)
                .fetch_one(pool)
                .await?;
                sqlx::query("UPDATE attachments SET cloned_item_id=$2 WHERE id=$1")
                    .bind(att.id)
                    .bind(id)
                    .execute(pool)
                    .await?;
                id
            }
        };
        let existing: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM attachments
             WHERE context_type='Course' AND context_id=$1 AND migration_id=$2 AND file_state<>'deleted'
             LIMIT 1",
        )
        .bind(dest_course_id)
        .bind(&mig_key)
        .fetch_optional(pool)
        .await?;
        let new_id = if let Some(eid) = existing {
            sqlx::query(
                "UPDATE attachments
                 SET folder_id=$2, display_name=$3, locked=$4, lock_at=$5, unlock_at=$6,
                     instfs_uuid=COALESCE($7, instfs_uuid), updated_at=$8,
                     root_account_id=COALESCE(root_account_id,$9)
                 WHERE id=$1",
            )
            .bind(eid)
            .bind(target_folder_id)
            .bind(&att.display_name)
            .bind(att.locked)
            .bind(att.lock_at)
            .bind(att.unlock_at)
            .bind(&att.instfs_uuid)
            .bind(now)
            .bind(crate::job_handlers::attachment_root(pool, root_account_id).await?)
            .execute(pool)
            .await?;
            eid
        } else {
            let fname = att.filename.as_deref().unwrap_or("file");
            let position = att.position;
            let att_root = crate::job_handlers::attachment_root(pool, root_account_id).await?;
            let mut new_row = files::insert_attachment_at_position(
                pool,
                &files::NewAttachment {
                    context_type: "Course",
                    context_id: dest_course_id,
                    root_account_id: att_root,
                    folder_id: Some(target_folder_id),
                    // `EXCLUDED_COPY_ATTRIBUTES` drops the user
                    user_id: None,
                    filename: fname,
                    display_name: att.display_name.as_deref().unwrap_or(fname),
                    content_type: att.content_type.as_deref().unwrap_or("application/octet-stream"),
                    uuid: &fs::generate_uuid(),
                    locked: att.locked.unwrap_or(false),
                    file_state: att.file_state.as_deref().unwrap_or("available"),
                    workflow_state: "processed",
                    category: att.category.as_str(),
                    namespace: Some(att.namespace.as_deref().unwrap_or(&format!("account_{att_root}"))),
                    size: att.size,
                    md5: att.md5.as_deref(),
                    now,
                },
                position,
            )
            .await?;
            sqlx::query(
                "UPDATE attachments
                 SET root_attachment_id=$2, migration_id=$3, instfs_uuid=$4,
                     lock_at=$5, unlock_at=$6, updated_at=$7, cloned_item_id=$8, need_notify=false,
                     media_entry_id=$9, encoding=$10, modified_at=$11, usage_rights_id=$12
                 WHERE id=$1",
            )
            .bind(new_row.id)
            .bind(root_att_id)
            .bind(&mig_key)
            .bind(&att.instfs_uuid)
            .bind(att.lock_at)
            .bind(att.unlock_at)
            .bind(now)
            .bind(cloned_item_id)
            .bind(&att.media_entry_id)
            .bind(&att.encoding)
            .bind(att.modified_at)
            .bind(att.usage_rights_id)
            .execute(pool)
            .await?;
            new_row.root_attachment_id = Some(root_att_id);
            new_row.instfs_uuid = att.instfs_uuid.clone();
            // Ensure bytes exist if not deduped via root_attachment_id / instfs_uuid
            if new_row.instfs_uuid.is_none()
                && store.read_attachment(pool, &new_row, now).await.is_err()
            {
                if let Ok(bytes) = store.read_attachment(pool, &att, now).await {
                    let _ = store.store_attachment(pool, &new_row, &bytes, now).await;
                }
            }
            new_row.id
        };
        // `copy_attachment_to_destination_course`
        copied.paths.push((export_path, mig_key));
        copied.imported.push(("Attachment", new_id));
        copied.imported.push(("Folder", target_folder_id));
    }
    // `copy_attachments_for_migration`: `Folder.media_folder(context)`, the
    // home of referenced user files
    files::get_or_create_unique_folder(pool, "Course", dest_course_id, root_account_id, "media", "Uploaded Media", now)
        .await?;
    Ok(copied)
}

// =========================================================================
// 4. `ContentMigration#import_content`
// =========================================================================

pub async fn perform_import_content(
    env: &Env<'_>,
    migration_id: i64,
    job_id: i64,
) -> Result<(), JobError> {
    import_content_after_copy(env, migration_id, job_id, CopiedFiles::default()).await
}

/// What `copy_attachments_from_course` recorded on the migration object
/// (`add_imported_item`, `add_attachment_path`) before `import_content`.
#[derive(Default)]
struct CopiedFiles {
    imported: Vec<(&'static str, i64)>,
    paths: Vec<(String, String)>,
}

async fn import_content_after_copy(
    env: &Env<'_>,
    migration_id: i64,
    job_id: i64,
    copied: CopiedFiles,
) -> Result<(), JobError> {
    let now = env.now();
    let mut cm = mdb::content_migration_by_id(env.pool, migration_id)
        .await?
        .ok_or_else(|| JobError::not_found("ContentMigration"))?;
    let store = fs::LocalStore::from_env(env.local).map_err(|e| JobError::new(e.0))?;

    let settings = parse_settings_json(cm.migration_settings.as_deref());
    let import_immediately = is_truthy(settings.get("import_immediately"));
    let for_master_course = cm.child_subscription_id.is_some();
    let for_template = is_course_template(&settings, &cm);
    let pid = ensure_cm_progress(env.pool, &cm, now).await?;
    if !import_immediately {
        let _ = progress::fire(&mut *env.pool.acquire().await?, pid, Event::Start, now).await;
    }

    let captured = capture_cm_job_id(cm.migration_settings.as_deref(), job_id);
    if cm_valid(&settings) {
        sqlx::query(
            "UPDATE content_migrations
             SET workflow_state='importing', migration_settings=$2, started_at=COALESCE(started_at, $3), updated_at=$3
             WHERE id=$1",
        )
        .bind(cm.id)
        .bind(&captured)
        .bind(now)
        .execute(env.pool)
        .await?;
    }
    cm.migration_settings = Some(captured);

    let run = run_import_content_inner(
        env,
        &store,
        &cm,
        &settings,
        pid,
        for_master_course,
        for_template,
        import_immediately,
        copied,
    )
    .await;

    if let Err(err) = &run {
        let _ = import_failed(env, cm.id, err).await;
    }
    run
}

#[allow(clippy::too_many_arguments)]
async fn run_import_content_inner(
    env: &Env<'_>,
    store: &fs::LocalStore,
    cm: &Migration,
    settings: &V,
    pid: i64,
    for_master_course: bool,
    for_template: bool,
    import_immediately: bool,
    copied: CopiedFiles,
) -> Result<(), JobError> {
    let now = env.now();
    // `import_content` -> `Lti::V1p1::Asset.opaque_identifier_for(context)`:
    // a course without an lti_context_id gets its global one and is saved
    if cm.context_type.as_deref() == Some("Course") {
        if let Some(app) = crate::job_handlers::try_app() {
            let course_id = cm.context_id;
            let shard = env.current_shard_id().await?;
            let key = app.encryption_keys.current();
            let opaque = canvas_web_core::routes::lti::crypto::hmac_sha1_hex(
                &format!("course_{}", canvas_db::shards::global_id(shard, course_id)),
                key,
            );
            canvas_db::lti_rows::set_course_lti_context_id(env.pool, course_id, &opaque, now).await?;
        }
    }
    let exp_att_id = cm
        .exported_attachment_id
        .ok_or_else(|| JobError::new("Missing exported_attachment_id on ContentMigration"))?;
    let exp_att = files::attachment_by_id(env.pool, exp_att_id)
        .await?
        .ok_or_else(|| JobError::not_found("Attachment"))?;
    let exp_bytes = store
        .read_attachment(env.pool, &exp_att, now)
        .await
        .map_err(|e| JobError::new(e.to_string()))?;

    let (mut data, all_files_zip_bytes): (V, Option<Vec<u8>>) =
        if for_master_course || for_template {
            let v: V = serde_json::from_slice(&exp_bytes).map_err(|e| JobError::new(e.to_string()))?;
            (v, None)
        } else if exp_bytes.starts_with(b"PK\x03\x04") {
            let mut zip = ZipArchive::new(Cursor::new(exp_bytes))
                .map_err(|e| JobError::new(e.to_string()))?;
            let mut json_buf = Vec::new();
            zip.by_name("course_export.json")
                .map_err(|e| JobError::new(format!("missing course_export.json: {e}")))?
                .read_to_end(&mut json_buf)
                .map_err(|e| JobError::new(e.to_string()))?;
            let v: V = serde_json::from_slice(&json_buf)
                .map_err(|e| JobError::new(e.to_string()))?;
            let afz = match zip.by_name("all_files.zip") {
                Ok(mut entry) => {
                    let mut b = Vec::new();
                    entry.read_to_end(&mut b).map_err(|e| JobError::new(e.to_string()))?;
                    Some(b)
                }
                Err(_) => None,
            };
            (v, afz)
        } else {
            let v: V = serde_json::from_slice(&exp_bytes).map_err(|e| JobError::new(e.to_string()))?;
            (v, None)
        };

    // ContentMigration#find_source_course_for_import accepts a Canvas
    // cartridge's course id only when its account identity matches.
    let mut imported_cm;
    let cm = if cm.source_course_id.is_none() && cm.context_type.as_deref() == Some("Course")
        && let Some(info) = data.get("context_info")
        && let Some(src) = info.get("course_id").and_then(V::as_str).and_then(|s| s.parse::<i64>().ok())
        && let Some(account) = info.get("root_account_id").and_then(V::as_str).and_then(|s| s.parse::<i64>().ok())
        && let Some(uuid) = info.get("root_account_uuid").and_then(V::as_str)
        && let Some(local) = canvas_db::shards::relative_id(env.pool, account).await?
        && sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM accounts WHERE id=$1 AND uuid=$2)")
            .bind(local).bind(uuid).fetch_one(env.pool).await?
    {
        imported_cm = cm.clone();
        imported_cm.source_course_id = Some(src);
        sqlx::query("UPDATE content_migrations SET source_course_id=$2 WHERE id=$1")
            .bind(cm.id).bind(src).execute(env.pool).await?;
        &imported_cm
    } else {
        cm
    };

    let context_type = cm.context_type.as_deref().unwrap_or("Course");
    let mut state = ImportState::new(cm, settings, now);
    state.wiki_page_no_group = super::blueprint::site_admin_feature_enabled(
        env,
        state.root_account_id,
        "wiki_page_mastery_path_no_assignment_group",
    )
    .await?;
    state.shard_id = env.current_shard_id().await?;
    for (class, id) in copied.imported {
        state.record_imported(class, id);
    }
    state.attachment_path_id_lookup.extend(copied.paths);

    // Handle blueprint/master course preload, deletions (non-LearningOutcome / non-AssignmentGroup), and attachments
    let deletions = if for_master_course {
        if let (Some(sub_id), Some(mm_id)) = (
            cm.child_subscription_id,
            settings.get("master_migration_id").and_then(V::as_i64),
        ) {
            state.master_ctx = Some(
                super::blueprint::MasterImportContext::load(
                    env,
                    sub_id,
                    mm_id,
                    cm.root_account_id.unwrap_or_default(),
                )
                .await?,
            );
        }
        data.get("deletions").cloned()
    } else {
        None
    };
    if for_master_course {
        if let Some(mctx) = state.master_ctx.as_mut() {
            if let Some(dels) = &deletions {
                mctx.process_deletions(env, cm.context_id, dels, false, now)
                    .await?;
            }
            if let Some(src_ce_id) = settings.get("master_course_export_id").and_then(V::as_i64) {
                let mut att_paths = HashMap::new();
                let mut att_map = HashMap::new();
                let mut imported_atts = Vec::new();
                mctx.copy_master_attachments(
                    env,
                    store,
                    src_ce_id,
                    cm.context_id,
                    &mut att_paths,
                    &mut att_map,
                    &mut imported_atts,
                    now,
                )
                .await?;
                for (k, v) in att_paths {
                    state.attachment_path_id_lookup.insert(k, v);
                }
                for (k, v) in att_map {
                    state.attachments.insert(k, v);
                }
                for aid in imported_atts {
                    state.record_imported("Attachment", aid);
                }
            }
        }
    }

    if context_type == "Course" {
        if let Some(ds_val) = settings.get("date_shift_options") {
            let (dest_start, dest_end): (Option<NaiveDateTime>, Option<NaiveDateTime>) =
                sqlx::query_as("SELECT start_at, conclude_at FROM courses WHERE id=$1")
                    .bind(cm.context_id)
                    .fetch_optional(env.pool)
                    .await?
                    .unwrap_or((None, None));
            let (data_min, data_max) = collect_data_date_bounds(&data);
            let src_start = data
                .get("course")
                .and_then(|c| c.get("start_at"))
                .and_then(|v| migration_time(Some(v)))
                .map(|dt| dt.date());
            let src_end = data
                .get("course")
                .and_then(|c| c.get("conclude_at"))
                .and_then(|v| migration_time(Some(v)))
                .map(|dt| dt.date());
            let course_start = dest_start.map(|d| d.date()).or(data_min).or(src_start);
            let course_end = dest_end.map(|d| d.date()).or(data_max).or(src_end);
            state.date_shift = DateShiftOptions::from_settings(ds_val, course_start, course_end);
            // Unlike the bounds used to scale due dates, course defaults only
            // come from explicit dates, interpreted in the migration zone.
            if state.date_shift.as_ref().is_some_and(|opts| !opts.remove_dates) {
                use canvas_web_core::time_parse::{account_zone, chrono_zone_parse, known_zone};
                let root_zone = canvas_db::modules_rows::account_default_time_zone(env.pool, state.root_account_id).await?;
                let zone = ds_val.get("time_zone").and_then(V::as_str).and_then(known_zone)
                    .unwrap_or_else(|| account_zone(Some(root_zone.as_deref().unwrap_or("America/Denver"))));
                let parse = |key: &str| ds_val.get(key).and_then(V::as_str).filter(|s| !s.is_empty())
                    .and_then(|raw| chrono_zone_parse(&zone, raw, now).ok().flatten());
                state.course_dates = (parse("new_start_date"), parse("new_end_date"));
            }
        }
    }

    if context_type == "Account" {
        import_account_content(env.pool, &mut state, &data).await?;
    } else {
        import_course_content(
            env,
            store,
            &mut state,
            &mut data,
            all_files_zip_bytes.as_deref(),
            pid,
        )
        .await?;
        if is_truthy(settings.get("import_quizzes_next")) {
            let lti_pairs = migrate_quizzes_to_lti(env.pool, &mut state).await?;
            if !lti_pairs.is_empty() {
                state.lti_assignment_quiz_set = lti_pairs;
            }
        }
    }

    // Handle deferred master course deletions (LearningOutcome & AssignmentGroup)
    if for_master_course {
        if let (Some(mctx), Some(dels)) = (state.master_ctx.as_mut(), &deletions) {
            mctx.process_deletions(env, cm.context_id, dels, true, now)
                .await?;
        }
    }

    // Persist imported_assets & attachment_path_id_lookup on content_migration
    let mut imported_entries: Vec<(R, R)> = state
        .imported_order
        .iter()
        .filter_map(|k| Some((k, state.imported_assets.get(k)?)))
        .filter(|(_, ids)| !ids.is_empty())
        .map(|(k, ids)| {
            let joined = ids.iter().map(|i| if *i == 0 { String::new() } else { i.to_string() }).collect::<Vec<_>>().join(",");
            (R::Str(k.clone()), R::Str(joined))
        })
        .collect();
    if !state.lti_assignment_quiz_set.is_empty() {
        let pairs = state
            .lti_assignment_quiz_set
            .iter()
            .map(|(aid, qid)| R::Array(vec![R::Int(*aid), R::Int(*qid)]))
            .collect();
        imported_entries.push((R::Symbol("lti_assignment_quiz_set".into()), R::Array(pairs)));
    }
    let imported_assets_ruby = R::Hash(imported_entries);
    // `attachment_path_id_lookup` stays nil until `add_attachment_path`
    let path_lookup_ruby = if state.attachment_path_id_lookup.is_empty() {
        R::Nil
    } else {
        R::Hash(
            state
                .attachment_path_id_lookup
                .iter()
                .map(|(k, v)| (R::Str(k.clone()), R::Str(v.clone())))
                .collect(),
        )
    };
    let mut updates = Vec::new();
    if let Some(ids) = copy_with_additions(cm.migration_settings.as_deref(), &state.copy_added) {
        updates.push(("migration_ids_to_import", ids));
    } else if for_master_course && settings.get("migration_ids_to_import").is_none() {
        updates.push(("migration_ids_to_import", R::Hash(vec![(R::Symbol("copy".into()), R::Hash(vec![]))])));
    }
    updates.push(("imported_assets", imported_assets_ruby));
    updates.push(("attachment_path_id_lookup", path_lookup_ruby));
    let updated_settings = update_yaml_settings(cm.migration_settings.as_deref(), &updates);

    if cm_valid(settings) {
        sqlx::query(
            "UPDATE content_migrations
             SET workflow_state='imported', progress=100, migration_settings=$2,
                 finished_at=COALESCE(finished_at, $3), updated_at=$3
             WHERE id=$1",
        )
        .bind(cm.id)
        .bind(&updated_settings)
        .bind(now)
        .execute(env.pool)
        .await?;
    }

    if cm.context_type.as_deref() == Some("Course") && cm.asset_map_attachment_id.is_none() {
        generate_asset_map(env, store, cm, settings, &state).await?;
    }

    for w in &state.warnings {
        add_migration_issue(env.pool, cm.id, w, "warning", None, now).await?;
    }

    if !import_immediately {
        let _ = progress::fire(&mut *env.pool.acquire().await?, pid, Event::Complete, now).await;
        set_cm_progress(env.pool, cm.id, pid, 100.0, now).await?;
    }

    if for_master_course {
        copy_smart_search_embeddings(env, cm.id).await?;
        if is_truthy(settings.get("publish_after_completion")) {
            // course.update_one({ event: "offer" }, user, :blueprint_sync) when unpublished?
            let offered: Option<i64> = sqlx::query_scalar(
                "UPDATE courses SET workflow_state='available', updated_at=$2
                 WHERE id=$1 AND workflow_state IN ('created','claimed')
                 RETURNING account_id",
            )
            .bind(cm.context_id)
            .bind(now)
            .fetch_optional(env.pool)
            .await?;
            if let Some(account_id) = offered {
                let mut conn = env.pool.acquire().await?;
                canvas_db::courses_rows::insert_course_audit_record(
                    &mut conn,
                    &canvas_db::courses_rows::CourseAuditRecord {
                        uuid: &fs::generate_uuid(),
                        account_id,
                        course_id: cm.context_id,
                        data_json: "{}",
                        event_source: "blueprint_sync",
                        event_type: "published",
                        request_id: "MISSING",
                        user_id: cm.user_id,
                        created_at: now,
                    },
                )
                .await?;
            }
        }
        if let Some(mm_id) = settings.get("master_migration_id").and_then(V::as_i64) {
            let skipped = state
                .master_ctx
                .as_ref()
                .map(|m| m.skipped_items.clone())
                .unwrap_or_default();
            super::blueprint::update_import_state(
                env,
                cm.id,
                cm.context_id,
                mm_id,
                "completed",
                &skipped,
                None,
                now,
            )
            .await?;
        }
    }

    if context_type == "Course" {
        enqueue_smart_search_embeddings_if_needed(env, &cm, &state).await?;
        sqlx::query("UPDATE courses SET updated_at=$2 WHERE id=$1")
            .bind(cm.context_id)
            .bind(now)
            .execute(env.pool)
            .await?;
    }
    mdb::unblock_next_queued_migration(env.pool, context_type, cm.context_id, now).await?;
    Ok(())
}

/// Mirrors `QuizzesNext::Importers::CourseContentImporter#migration_lti!`.
async fn migrate_quizzes_to_lti(
    pool: &PgPool,
    state: &mut ImportState,
) -> Result<Vec<(i64, i64)>, JobError> {
    use sqlx::Row as _;
    let Some(quiz_ids) = state.imported_assets.get("Quizzes::Quiz").cloned() else {
        return Ok(Vec::new());
    };
    let mut pairs = Vec::new();
    for qid in quiz_ids {
        let row = sqlx::query(
            "SELECT id, title, quiz_type, assignment_id, assignment_group_id, due_at
             FROM quizzes WHERE id=$1 AND workflow_state<>'deleted'",
        )
        .bind(qid)
        .fetch_optional(pool)
        .await?;
        let Some(row) = row else { continue };
        let qtype: String = row.get::<Option<String>, _>("quiz_type").unwrap_or_default();
        let existing_aid: Option<i64> = row.get("assignment_id");
        let aid = if let Some(aid) = existing_aid {
            aid
        } else if matches!(qtype.as_str(), "assignment" | "graded_survey" | "practice_quiz") {
            let title: String = row.get::<Option<String>, _>("title").unwrap_or_else(|| "Quiz".into());
            let ag_id: Option<i64> = row.get("assignment_group_id");
            let due_at: Option<NaiveDateTime> = row.get("due_at");
            let omit = qtype == "practice_quiz";
            let pts: Option<f64> = if omit { Some(0.0) } else { None };
            sqlx::query_scalar(
                "INSERT INTO assignments
                   (context_id, context_type, root_account_id, title, assignment_group_id,
                    due_at, points_possible, omit_from_final_grade, workflow_state,
                    submission_types, created_at, updated_at)
                 VALUES ($1, 'Course', $2, $3, $4, $5, $6, $7, 'importing', 'external_tool', $8, $8)
                 RETURNING id",
            )
            .bind(state.context_id)
            .bind(state.root_account_id)
            .bind(&title)
            .bind(ag_id)
            .bind(due_at)
            .bind(pts)
            .bind(omit)
            .bind(state.now)
            .fetch_one(pool)
            .await?
        } else {
            continue;
        };

        sqlx::query(
            "UPDATE assignments
             SET workflow_state='importing', submission_types='external_tool',
                 updated_at=$2
             WHERE id=$1",
        )
        .bind(aid)
        .bind(state.now)
        .execute(pool)
        .await?;

        sqlx::query(
            "UPDATE content_tags
             SET content_type='Assignment', content_id=$2, updated_at=$3
             WHERE content_type='Quizzes::Quiz' AND content_id=$1 AND workflow_state<>'deleted'",
        )
        .bind(qid)
        .bind(aid)
        .bind(state.now)
        .execute(pool)
        .await?;

        sqlx::query(
            "UPDATE quizzes
             SET workflow_state='deleted', assignment_id=NULL, updated_at=$2
             WHERE id=$1",
        )
        .bind(qid)
        .bind(state.now)
        .execute(pool)
        .await?;

        pairs.push((aid, qid));
    }
    Ok(pairs)
}

// =========================================================================
// Import State & Selective Import Filter
// =========================================================================

struct ImportState {
    cm_id: i64,
    context_type: String,
    context_id: i64,
    root_account_id: i64,
    user_id: Option<i64>,
    for_course_copy: bool,
    canvas_import: bool,
    #[allow(dead_code)]
    for_master_course: bool,
    master_ctx: Option<super::blueprint::MasterImportContext>,
    /// `wiki_page_mastery_path_no_assignment_group` (site admin)
    wiki_page_no_group: bool,
    /// `context.conditional_release?`, after the importer copies the
    /// package's `course.conditional_release` onto the course
    conditional_release: bool,
    preserve_group_categories: bool,
    shard_id: i64,
    copy_options: V,
    explicit_copy_options: Option<V>,
    date_shift: Option<DateShiftOptions>,
    course_dates: (Option<NaiveDateTime>, Option<NaiveDateTime>),
    insert_into_module_id: Option<i64>,
    move_to_assignment_group_id: Option<i64>,
    files_import_root_path: Option<String>,
    now: NaiveDateTime,
    lti_assignment_quiz_set: Vec<(i64, i64)>,
    // Migration ID -> newly created/updated DB ID maps
    attachments: HashMap<String, i64>,
    attachment_path_id_lookup: indexmap::IndexMap<String, String>,
    question_banks: HashMap<String, i64>,
    assessment_questions: HashMap<String, i64>,
    learning_outcomes: HashMap<String, i64>,
    rubrics: HashMap<String, i64>,
    assignment_groups: HashMap<String, i64>,
    external_feeds: HashMap<String, i64>,
    grading_standards: HashMap<String, i64>,
    external_tools: HashMap<String, i64>,
    nav_menu_links: HashMap<String, i64>,
    quizzes: HashMap<String, i64>,
    discussion_topics: HashMap<String, i64>,
    announcements: HashMap<String, i64>,
    wiki_pages: HashMap<String, (i64, String)>, // mig_id -> (id, url)
    assignments: HashMap<String, i64>,
    modules: HashMap<String, i64>,
    module_items: HashMap<String, i64>,
    calendar_events: HashMap<String, i64>,
    // Track (content_type, id) -> (title, workflow_state) for ContentTag asset syncing
    asset_meta: HashMap<(&'static str, i64), (String, String)>,
    // Track imported assets by Ruby class name
    imported_assets: BTreeMap<String, Vec<i64>>,
    // `imported_migration_items_hash` keeps the order classes were first imported
    imported_order: Vec<String>,
    // `migration_ids_to_import[:copy]` additions Rails saves with the migration:
    // (category, migration id; None only creates the category hash)
    copy_added: Vec<(String, Option<(String, R)>)>,
    // `migration_ids_to_import[:copy]` is present and not empty
    copy_ids_present: bool,
    // Track HTML fields to resolve links on after all objects exist
    html_targets: Vec<HtmlTarget>,
    warnings: Vec<String>,
}

struct HtmlTarget {
    table: &'static str,
    column: &'static str,
    id: i64,
    html: String,
    context_type: &'static str,
}

fn collect_data_date_bounds(data: &V) -> (Option<NaiveDate>, Option<NaiveDate>) {
    let mut min_d: Option<NaiveDate> = None;
    let mut max_d: Option<NaiveDate> = None;
    let mut push = |raw: Option<&V>| {
        if let Some(dt) = migration_time(raw) {
            let d = dt.date();
            min_d = Some(min_d.map_or(d, |cur| cur.min(d)));
            max_d = Some(max_d.map_or(d, |cur| cur.max(d)));
        }
    };
    for e in data.get("calendar_events").and_then(V::as_array).into_iter().flatten() {
        push(e.get("start_at"));
        push(e.get("end_at"));
        push(e.get("all_day_date"));
    }
    for a in data.get("assignments").and_then(V::as_array).into_iter().flatten() {
        push(a.get("due_at"));
    }
    for m in data.get("modules").and_then(V::as_array).into_iter().flatten() {
        push(m.get("unlock_at"));
    }
    for q in data
        .get("assessments")
        .and_then(|a| a.get("assessments"))
        .and_then(V::as_array)
        .into_iter()
        .flatten()
    {
        push(q.get("due_at"));
    }
    (min_d, max_d)
}

impl ImportState {
    fn new(cm: &Migration, settings: &V, now: NaiveDateTime) -> Self {
        let explicit_copy_options = settings.get("copy_options").cloned();
        let copy_options = settings
            .get("migration_ids_to_import")
            .and_then(|m| m.get("copy"))
            .or_else(|| settings.get("copy_options"))
            .cloned()
            .unwrap_or_else(|| json!({ "everything": true }));
        let date_shift = settings
            .get("date_shift_options")
            .and_then(|v| DateShiftOptions::from_settings(v, None, None));
        // ContentMigration#for_course_copy?
        let for_course_copy = matches!(
            cm.migration_type.as_deref(),
            Some("course_copy_importer" | "master_course_import")
        );
        let canvas_import = settings.get("worker_class").and_then(V::as_str)
            == Some("CC::Importer::Canvas::Converter")
            || matches!(
                cm.migration_type.as_deref(),
                Some("course_copy_importer" | "course_template_copy" | "master_course_import")
            );
        Self {
            cm_id: cm.id,
            context_type: cm.context_type.clone().unwrap_or_else(|| "Course".into()),
            context_id: cm.context_id,
            root_account_id: cm.root_account_id.unwrap_or_default(),
            user_id: cm.user_id,
            for_course_copy,
            canvas_import,
            for_master_course: cm.child_subscription_id.is_some(),
            master_ctx: None,
            wiki_page_no_group: false,
            conditional_release: false,
            preserve_group_categories: false,
            shard_id: 0,
            copy_options,
            explicit_copy_options,
            date_shift,
            course_dates: (None, None),
            insert_into_module_id: settings.get("insert_into_module_id").and_then(V::as_i64),
            move_to_assignment_group_id: settings
                .get("move_to_assignment_group_id")
                .and_then(V::as_i64),
            files_import_root_path: settings
                .get("files_import_root_path")
                .and_then(V::as_str)
                .map(String::from),
            now,
            lti_assignment_quiz_set: Vec::new(),
            attachments: HashMap::new(),
            attachment_path_id_lookup: indexmap::IndexMap::new(),
            question_banks: HashMap::new(),
            assessment_questions: HashMap::new(),
            learning_outcomes: HashMap::new(),
            rubrics: HashMap::new(),
            assignment_groups: HashMap::new(),
            external_feeds: HashMap::new(),
            grading_standards: HashMap::new(),
            external_tools: HashMap::new(),
            nav_menu_links: HashMap::new(),
            quizzes: HashMap::new(),
            discussion_topics: HashMap::new(),
            announcements: HashMap::new(),
            wiki_pages: HashMap::new(),
            assignments: HashMap::new(),
            modules: HashMap::new(),
            module_items: HashMap::new(),
            calendar_events: HashMap::new(),
            asset_meta: HashMap::new(),
            imported_assets: BTreeMap::new(),
            imported_order: Vec::new(),
            copy_added: Vec::new(),
            copy_ids_present: settings
                .get("migration_ids_to_import")
                .and_then(|m| m.get("copy"))
                .and_then(V::as_object)
                .is_some_and(|m| !m.is_empty()),
            html_targets: Vec::new(),
            warnings: Vec::new(),
        }
    }

    fn import_everything(&self) -> bool {
        self.copy_options.is_null()
            || self.copy_options.as_object().is_some_and(|m| m.is_empty())
            || is_truthy(self.copy_options.get("everything"))
    }

    fn should_import_course_settings(&self) -> bool {
        let opts = self.explicit_copy_options.as_ref().unwrap_or(&self.copy_options);
        let everything = opts.is_null()
            || opts.as_object().is_some_and(|m| m.is_empty())
            || is_truthy(opts.get("everything"));
        everything || is_truthy(opts.get("all_course_settings"))
    }

    fn should_import_syllabus(&self) -> bool {
        let opts = self.explicit_copy_options.as_ref().unwrap_or(&self.copy_options);
        let everything = opts.is_null()
            || opts.as_object().is_some_and(|m| m.is_empty())
            || is_truthy(opts.get("everything"));
        everything
            || is_truthy(opts.get("syllabus_body"))
            || is_truthy(opts.get("all_syllabus_body"))
    }

    fn import_object(&self, category: &str, mig_id: &str) -> bool {
        if self.import_everything() {
            return true;
        }
        let all_key = format!("all_{category}");
        if is_truthy(self.copy_options.get(&all_key)) {
            return true;
        }
        self.copy_options
            .get(category)
            .and_then(|c| c.get(mig_id))
            .is_some_and(|v| is_truthy(Some(v)))
    }

    fn select_object(&mut self, category: &str, mig_id: &str) {
        if self.import_everything() || mig_id.is_empty() {
            return;
        }
        if !self.copy_options.is_object() {
            self.copy_options = json!({});
        }
        let root = self.copy_options.as_object_mut().unwrap();
        let bucket = root
            .entry(category.to_string())
            .or_insert_with(|| json!({}));
        if let Some(m) = bucket.as_object_mut() {
            m.insert(mig_id.to_string(), json!("1"));
        }
        if self.copy_ids_present {
            self.copy_added
                .push((category.to_string(), Some((mig_id.to_string(), R::Str("1".into())))));
        }
    }

    fn record_imported(&mut self, class_name: &str, id: i64) {
        if !self.imported_order.iter().any(|name| name == class_name) {
            self.imported_order.push(class_name.to_string());
        }
        let entry = self
            .imported_assets
            .entry(class_name.to_string())
            .or_default();
        if !entry.contains(&id) {
            entry.push(id);
        }
    }

    fn shift(&self, ts: Option<NaiveDateTime>) -> Option<NaiveDateTime> {
        match &self.date_shift {
            Some(opts) => opts.shift(ts),
            None => ts,
        }
    }

    fn shift_date(&self, d: Option<NaiveDate>) -> Option<NaiveDate> {
        let d = d?;
        let Some(opts) = &self.date_shift else {
            return Some(d);
        };
        opts.shift(d.and_hms_opt(0, 0, 0)).map(|dt| dt.date())
    }
}

fn select_all_linked_module_items(data: &V, state: &mut ImportState) {
    if state.import_everything() {
        return;
    }
    let mods = data
        .get("modules")
        .and_then(V::as_array)
        .cloned()
        .unwrap_or_default();
    for m in &mods {
        select_linked_module_items_rec(m, state, false);
    }
}

fn select_linked_module_items_rec(m: &V, state: &mut ImportState, select_all: bool) {
    let mig_id = m.get("migration_id").and_then(V::as_str).unwrap_or_default();
    let is_selected = select_all
        || (!mig_id.is_empty()
            && (state.import_object("context_modules", mig_id)
                || state.import_object("modules", mig_id)));
    for item in m.get("items").and_then(V::as_array).into_iter().flatten() {
        if item.get("type").and_then(V::as_str) == Some("submodule") {
            select_linked_module_items_rec(item, state, is_selected);
        } else if is_selected {
            let raw_type = item
                .get("linked_resource_type")
                .or_else(|| item.get("type"))
                .and_then(V::as_str)
                .unwrap_or_default();
            let link_id = item
                .get("linked_resource_id")
                .and_then(V::as_str)
                .unwrap_or_default();
            if link_id.is_empty() {
                continue;
            }
            let table = match raw_type.to_ascii_uppercase().as_str() {
                "WIKI_TYPE" | "WIKIPAGE" => Some("wiki_pages"),
                "PAGE_TYPE" | "FILE_TYPE" | "ATTACHMENT" => Some("attachments"),
                "ASSIGNMENT" | "PROJECT" => Some("assignments"),
                "DISCUSSION" | "DISCUSSIONTOPIC" | "TOPIC" => Some("discussion_topics"),
                "ASSESSMENT" | "QUIZ" | "QUIZZES::QUIZ" => Some("quizzes"),
                "CONTEXTEXTERNALTOOL" => Some("context_external_tools"),
                _ => None,
            };
            if let Some(tbl) = table {
                state.select_object(tbl, link_id);
            }
        }
    }
}

// =========================================================================
// AccountContentImporter
// =========================================================================

async fn import_account_content(
    pool: &PgPool,
    state: &mut ImportState,
    data: &V,
) -> Result<(), JobError> {
    import_assessment_questions(pool, state, data).await?;
    import_learning_outcomes(pool, state, data).await?;
    Ok(())
}

// =========================================================================
// CourseContentImporter (Full Resource Pipeline in Rails Order)
// =========================================================================

async fn import_course_content(
    env: &Env<'_>,
    store: &fs::LocalStore,
    state: &mut ImportState,
    data: &mut V,
    all_files_zip: Option<&[u8]>,
    pid: i64,
) -> Result<(), JobError> {
    let pool = env.pool;
    let course_id = state.context_id;
    let now = state.now;

    // Ensure course has a wiki
    let wiki_id = ensure_course_wiki(pool, course_id, state.root_account_id, now).await?;

    // 1. Files (`all_files.zip` + `file_map` metadata + hidden/locked folders)
    if !state.for_course_copy {
        select_all_linked_module_items(data, state);
        import_files(env, store, state, data, all_files_zip).await?;
        set_cm_progress(pool, state.cm_id, pid, 20.0, now).await?;
    } else {
        // Preload existing course attachments into state.attachments for link resolution
        let existing_atts: Vec<(i64, Option<String>)> = sqlx::query_as(
            "SELECT id, migration_id FROM attachments
             WHERE context_type='Course' AND context_id=$1 AND file_state<>'deleted'",
        )
        .bind(course_id)
        .fetch_all(pool)
        .await?;
        for (id, mid) in existing_atts {
            if let Some(m) = mid {
                state.attachments.insert(m, id);
            }
        }
    }

    import_media_tracks(pool, state, data).await?;
    // CourseContentImporter enables Mastery Paths before importing any
    // assignments, including when course settings were not selected.
    if data.pointer("/course/conditional_release").and_then(V::as_bool) == Some(true) {
        let raw: Option<String> = sqlx::query_scalar("SELECT settings FROM courses WHERE id=$1")
            .bind(course_id).fetch_one(pool).await?;
        let settings = update_yaml_settings(raw.as_deref(), &[("conditional_release", R::Bool(true))]);
        sqlx::query("UPDATE courses SET settings=$2, updated_at=$3 WHERE id=$1 AND settings IS DISTINCT FROM $2")
            .bind(course_id).bind(settings).bind(now).execute(pool).await?;
    }
    state.conditional_release = super::cc_course::conditional_release(pool, course_id).await?;
    set_cm_progress(pool, state.cm_id, pid, 30.0, now).await?;

    // 2. Assessment question banks & assessment questions
    import_assessment_questions(pool, state, data).await?;
    set_cm_progress(pool, state.cm_id, pid, 45.0, now).await?;

    // 3. Learning outcomes & groups
    import_learning_outcomes(pool, state, data).await?;
    set_cm_progress(pool, state.cm_id, pid, 50.0, now).await?;

    // 4. Rubrics
    import_rubrics(pool, state, data).await?;
    set_cm_progress(pool, state.cm_id, pid, 52.0, now).await?;

    // 5. Assignment groups
    import_assignment_groups(pool, state, data).await?;
    set_cm_progress(pool, state.cm_id, pid, 54.0, now).await?;

    // 6. External feeds
    import_external_feeds(pool, state, data).await?;
    set_cm_progress(pool, state.cm_id, pid, 56.0, now).await?;

    // 7. Grading standards
    import_grading_standards(pool, state, data).await?;
    set_cm_progress(pool, state.cm_id, pid, 58.0, now).await?;

    // 8. Context external tools & LTI context controls
    import_external_tools(pool, state, data).await?;
    import_lti_context_controls(pool, state, data).await?;
    set_cm_progress(pool, state.cm_id, pid, 60.0, now).await?;

    // 9. Quizzes, quiz groups & quiz questions
    import_quizzes(pool, state, data).await?;
    set_cm_progress(pool, state.cm_id, pid, 65.0, now).await?;

    // 10. Discussion topics & announcements
    import_discussions_and_announcements(pool, state, data).await?;
    set_cm_progress(pool, state.cm_id, pid, 70.0, now).await?;

    // 11. Wiki pages (create & update by migration_id, front page, lookups, versions)
    import_wiki_pages(pool, state, data, wiki_id).await?;
    set_cm_progress(pool, state.cm_id, pid, 75.0, now).await?;

    // 12. Assignments (create & update by migration_id, overrides, rubric assoc, post_policy, versions)
    if data.get("assignments").and_then(V::as_array).is_some_and(|items| {
        items.iter().any(|a| is_truthy(a.get("has_group_category")))
    }) {
        state.preserve_group_categories = super::blueprint::feature_enabled(
            env, canvas_db::feature_flags::ContextRef::Course(course_id),
            state.root_account_id, "migrate_assignment_group_categories",
        ).await?;
    }
    import_assignments(pool, state, data).await?;
    set_cm_progress(pool, state.cm_id, pid, 80.0, now).await?;

    // 13. Context modules & content tags (unless insert_into_module_id is set)
    if state.insert_into_module_id.is_none() {
        import_context_modules(pool, state, data).await?;
    }
    set_cm_progress(pool, state.cm_id, pid, 85.0, now).await?;

    // 14. Calendar events
    import_calendar_events(pool, state, data).await?;

    // 15. Course paces & nav menu links
    import_course_paces(pool, state, data).await?;
    import_nav_menu_links(pool, state, data).await?;

    // 16. Course settings & late policy & syllabus
    if state.should_import_course_settings() {
        import_course_settings(pool, state, data, wiki_id).await?;
        import_late_policy(pool, state, data).await?;
    }
    set_cm_progress(pool, state.cm_id, pid, 90.0, now).await?;

    if state.should_import_syllabus() {
        if let Some(syl) = data
            .get("course")
            .and_then(|c| c.get("syllabus_body"))
            .and_then(V::as_str)
        {
            let syl = sanitize_html(syl);
            let syl = syl.as_str();
            if let Some(mctx) = state.master_ctx.as_mut() {
                if mctx
                    .import_master_syllabus(env, course_id, syl, state.user_id, now)
                    .await?
                {
                    state.html_targets.push(HtmlTarget {
                        table: "courses",
                        column: "syllabus_body",
                        id: course_id,
                        html: syl.to_string(),
                        context_type: "Course",
                    });
                }
            } else {
                let (cur_body, cur_settings, account_id): (Option<String>, Option<String>, i64) =
                    sqlx::query_as("SELECT syllabus_body, settings, account_id FROM courses WHERE id=$1")
                        .bind(course_id)
                        .fetch_one(pool)
                        .await?;
                // `update_syllabus_timestamp`: a changed body stamps
                // `syllabus_updated_at` (`Time#to_s`) into settings
                let new_settings = (cur_body.as_deref() != Some(syl)).then(|| {
                    let mut entries = yaml_hash_entries_lenient(cur_settings.as_deref());
                    let stamp = R::Str(now.format("%Y-%m-%d %H:%M:%S UTC").to_string());
                    match entries
                        .iter_mut()
                        .find(|(k, _)| matches!(k, R::Symbol(s) | R::Str(s) if s == "syllabus_updated_at"))
                    {
                        Some((_, v)) => *v = stamp,
                        None => entries.push((R::Symbol("syllabus_updated_at".into()), stamp)),
                    }
                    encode_ruby(&R::Hash(entries))
                });
                let version = new_settings.is_some() && super::blueprint::feature_enabled(
                    env, canvas_db::feature_flags::ContextRef::Account(account_id),
                    state.root_account_id, "syllabus_versioning",
                ).await?;
                let mut tx = pool.begin().await?;
                sqlx::query(
                    "UPDATE courses SET syllabus_body=$2, updated_at=$3, settings=COALESCE($4, settings) WHERE id=$1",
                )
                .bind(course_id)
                .bind(syl)
                .bind(now)
                .bind(new_settings)
                .execute(&mut *tx)
                .await?;
                if version {
                    canvas_web_core::routes::courses::writes::save_syllabus_versions_in(
                        &mut tx, course_id, cur_body.as_deref(), None,
                        &["group_weighting_scheme", "allow_student_wiki_edits", "default_view", "template", "locale"],
                        now, &canvas_web_core::routes::calendar::tz::CalTz::utc(),
                    ).await.map_err(|e| JobError::new(e.0))?;
                }
                tx.commit().await?;
                state.html_targets.push(HtmlTarget {
                    table: "courses",
                    column: "syllabus_body",
                    id: course_id,
                    html: syl.to_string(),
                    context_type: "Course",
                });
            }
        }
    }

    // CourseContentImporter.adjust_dates saves copied files even when
    // both dates are nil. Package imports already shift dates on insert.
    if state.for_course_copy {
        if let (Some(opts), Some(ids)) = (&state.date_shift, state.imported_assets.get("Attachment")) {
            use canvas_db::civil_date::WideTime;
            let shift = |time: Option<WideTime>| match time.and_then(WideTime::naive) {
                Some(dt) => opts.shift(Some(dt)).map(WideTime::from),
                None if opts.remove_dates => None,
                None => time,
            };
            for file in files::attachments_by_ids(pool, ids).await? {
                let dates = (shift(file.lock_at), shift(file.unlock_at));
                if dates != (file.lock_at, file.unlock_at) {
                    sqlx::query("UPDATE attachments SET lock_at=$2, unlock_at=$3, updated_at=$4 WHERE id=$1")
                        .bind(file.id)
                        .bind(dates.0)
                        .bind(dates.1)
                        .bind(now)
                        .execute(pool)
                        .await?;
                }
                if file.encoding.is_none() && file.content_type.as_deref().is_some_and(|s| s.contains("text")) {
                    fs::enqueue_infer_encoding(&mut *pool.acquire().await?, file.id, state.shard_id, now)
                        .await.map_err(|e| JobError::new(e.0))?;
                }
            }
        }
    }

    let (start, end) = state.course_dates;
    if start.is_some() || end.is_some() {
        sqlx::query(
            "UPDATE courses SET start_at=COALESCE(start_at,$2), conclude_at=COALESCE(conclude_at,$3),
               stuck_sis_fields=(SELECT string_agg(DISTINCT field, ',' ORDER BY field)
                 FROM unnest(string_to_array(stuck_sis_fields, ',') || ARRAY[
                   CASE WHEN start_at IS NULL AND $2 IS NOT NULL THEN 'start_at' END,
                   CASE WHEN conclude_at IS NULL AND $3 IS NOT NULL THEN 'conclude_at' END]) AS field),
               updated_at=$4 WHERE id=$1 AND ((start_at IS NULL AND $2 IS NOT NULL)
                 OR (conclude_at IS NULL AND $3 IS NOT NULL))",
        )
        .bind(course_id)
        .bind(start)
        .bind(end)
        .bind(now)
        .execute(pool)
        .await?;
    }

    // 17. Resolve content links & create attachment_associations
    resolve_all_content_links(pool, state).await?;
    set_cm_progress(pool, state.cm_id, pid, 95.0, now).await?;

    mastery_paths::import_rules(pool, state, data).await?;

    // 18. Post-import helpers: insert_into_module & move_to_assignment_group
    if let Some(mod_id) = state.insert_into_module_id {
        insert_imported_into_module(pool, state, mod_id).await?;
    }
    if let Some(ag_id) = state.move_to_assignment_group_id {
        move_imported_to_assignment_group(pool, state, ag_id).await?;
    }

    Ok(())
}

// =========================================================================
// Individual Resource Importers (Create & Update by migration_id)
// =========================================================================

async fn ensure_course_wiki(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<i64, JobError> {
    let existing: Option<Option<i64>> =
        sqlx::query_scalar("SELECT wiki_id FROM courses WHERE id=$1")
            .bind(course_id)
            .fetch_optional(pool)
            .await?;
    if let Some(Some(wid)) = existing {
        return Ok(wid);
    }
    // `Wiki.wiki_for_context`: "#{name} Wiki", the name cut to 200 chars
    let name: Option<String> = sqlx::query_scalar("SELECT name FROM courses WHERE id=$1")
        .bind(course_id)
        .fetch_one(pool)
        .await?;
    let title = format!("{} Wiki", name.unwrap_or_default().chars().take(200).collect::<String>());
    let wid: i64 = sqlx::query_scalar(
        "INSERT INTO wikis (title, has_no_front_page, root_account_id, created_at, updated_at)
         VALUES ($1, true, $2, $3, $3) RETURNING id",
    )
    .bind(&title)
    .bind(root_account_id)
    .bind(now)
    .fetch_one(pool)
    .await?;
    sqlx::query("UPDATE courses SET wiki_id=$2, updated_at=$3 WHERE id=$1")
        .bind(course_id)
        .bind(wid)
        .bind(now)
        .execute(pool)
        .await?;
    Ok(wid)
}

/// `Folder.root_folders(course).first`
async fn ensure_course_root_folder(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<i64, JobError> {
    Ok(files::get_or_create_root_folder(pool, "Course", course_id, root_account_id, now).await?.id)
}

/// `copy_attachments_from_course` for a file below the root: `Folder#clone_for`
/// on each folder of its chain gives the source a ClonedItem (once); a
/// same-named destination folder is reused, otherwise the clone is saved
/// carrying it.
async fn clone_folder_chain(
    pool: &PgPool,
    src_folder_id: i64,
    course_id: i64,
    root_account_id: i64,
    root_folder_id: i64,
    touch_source: bool,
    now: NaiveDateTime,
) -> Result<i64, JobError> {
    let chain: Vec<(i64, String, Option<i64>)> = sqlx::query_as(
        "WITH RECURSIVE up AS (
           SELECT id, name, cloned_item_id, parent_folder_id, 0 AS depth FROM folders WHERE id=$1
           UNION ALL
           SELECT f.id, f.name, f.cloned_item_id, f.parent_folder_id, up.depth + 1
             FROM folders f JOIN up ON f.id = up.parent_folder_id
         )
         SELECT id, name, cloned_item_id FROM up WHERE parent_folder_id IS NOT NULL ORDER BY depth DESC",
    )
    .bind(src_folder_id)
    .fetch_all(pool)
    .await?;
    let mut parent_id = root_folder_id;
    let mut full_name = "course files".to_string();
    for (src_id, name, cloned) in chain {
        let cloned_item_id = match cloned {
            Some(id) => id,
            None => {
                let id: i64 = sqlx::query_scalar(
                    "INSERT INTO cloned_items (original_item_id, original_item_type, created_at, updated_at)
                     VALUES ($1, 'Folder', $2, $2) RETURNING id",
                )
                .bind(src_id)
                .bind(now)
                .fetch_one(pool)
                .await?;
                sqlx::query("UPDATE folders SET cloned_item_id=$2,
                             updated_at=CASE WHEN $3 THEN $4 ELSE updated_at END WHERE id=$1")
                    .bind(src_id)
                    .bind(id)
                    .bind(touch_source)
                    .bind(now)
                    .execute(pool)
                    .await?;
                if touch_source {
                    sqlx::query("UPDATE courses SET updated_at=$2 FROM folders f
                                 WHERE f.id=$1 AND f.context_type='Course' AND courses.id=f.context_id")
                        .bind(src_id).bind(now).execute(pool).await?;
                }
                id
            }
        };
        full_name = format!("{full_name}/{name}");
        let existing: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM folders
             WHERE context_type='Course' AND context_id=$1 AND parent_folder_id=$2 AND name=$3 AND workflow_state<>'deleted'
             ORDER BY id LIMIT 1",
        )
        .bind(course_id)
        .bind(parent_id)
        .bind(&name)
        .fetch_optional(pool)
        .await?;
        parent_id = match existing {
            Some(id) => id,
            None => sqlx::query_scalar(
                "INSERT INTO folders
                 (name, full_name, context_type, context_id, parent_folder_id, root_account_id,
                  workflow_state, position, cloned_item_id, created_at, updated_at,
                  locked, lock_at, unlock_at, unique_type)
                 SELECT $1, $2, 'Course', $3, $4, $5, f.workflow_state, f.position, $6, f.created_at, $7,
                        f.locked, f.lock_at, f.unlock_at,
                        CASE WHEN NOT EXISTS (SELECT 1 FROM folders dest WHERE dest.context_type='Course'
                            AND dest.context_id=$3 AND dest.unique_type=f.unique_type AND dest.workflow_state<>'deleted')
                            THEN f.unique_type END
                 FROM folders f WHERE f.id=$8
                 RETURNING id",
            )
            .bind(&name)
            .bind(&full_name)
            .bind(course_id)
            .bind(parent_id)
            .bind(root_account_id)
            .bind(cloned_item_id)
            .bind(now)
            .bind(src_id)
            .fetch_one(pool)
            .await?,
        };
    }
    Ok(parent_id)
}

async fn ensure_course_folder_path(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    root_folder_id: i64,
    rel_dir: &str,
    now: NaiveDateTime,
) -> Result<i64, JobError> {
    let mut parent_id = root_folder_id;
    let mut full_name = "course files".to_string();
    for segment in rel_dir.split('/').filter(|s| !s.is_empty()) {
        full_name = format!("{full_name}/{segment}");
        if let Some(fid) = sqlx::query_scalar::<_, i64>(
            "SELECT id FROM folders
             WHERE context_type='Course' AND context_id=$1 AND parent_folder_id=$2 AND name=$3 AND workflow_state<>'deleted'
             LIMIT 1",
        )
        .bind(course_id)
        .bind(parent_id)
        .bind(segment)
        .fetch_optional(pool)
        .await?
        {
            parent_id = fid;
        } else {
            parent_id = sqlx::query_scalar(
                "INSERT INTO folders
                 (name, full_name, context_type, context_id, parent_folder_id, root_account_id,
                  workflow_state, position, created_at, updated_at)
                 VALUES ($1, $2, 'Course', $3, $4, $5, 'visible', $7, $6, $6)
                 RETURNING id",
            )
            .bind(segment)
            .bind(&full_name)
            .bind(course_id)
            .bind(parent_id)
            .bind(root_account_id)
            .bind(now)
            .bind(files::next_folder_position(pool, parent_id).await?)
            .fetch_one(pool)
            .await?;
        }
    }
    Ok(parent_id)
}

/// Canvas::LiveEvents.content_migration_data requests this attachment
/// when New Quizzes needs to rewrite links in the copied course.
async fn generate_asset_map(
    env: &Env<'_>, store: &fs::LocalStore, cm: &Migration, settings: &V, state: &ImportState,
) -> Result<(), JobError> {
    if cm.asset_map_attachment_id.is_some() || cm.context_type.as_deref() != Some("Course") {
        return Ok(());
    }
    let (source_pool, source, source_shard) = match cm.source_course_id {
        Some(id) => {
            let (pool, local, shard) = record_home(env, id).await?;
            (pool, Some(local), shard)
        }
        None => (env.pool.clone(), None, state.shard_id),
    };
    let pool = env.pool;
    if !is_truthy(settings.get("import_quizzes_next")) && !is_truthy(settings.get("quiz_next_imported"))
        && !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM assignments a JOIN content_tags t
               ON t.context_type='Assignment' AND t.context_id=a.id AND t.content_type='ContextExternalTool'
             JOIN context_external_tools tool ON tool.id=t.content_id
             WHERE a.context_type='Course' AND a.context_id=$1 AND a.workflow_state<>'deleted'
               AND a.submission_types='external_tool' AND tool.tool_id='Quizzes 2')",
        ).bind(source).fetch_one(&source_pool).await?
    {
        return Ok(());
    }
    let root = state.root_account_id;
    let verifiers = super::blueprint::feature_enabled(
        env, canvas_db::feature_flags::ContextRef::Account(root), root, "file_verifiers_for_quiz_links",
    ).await?;
    let mapping = canvas_web_accounts::routes::migrations::asset_mapping(
        pool, cm, verifiers, &source_pool, source_shard,
    ).await?;
    let user_uuid = sqlx::query_scalar::<_, Option<String>>("SELECT uuid FROM users WHERE id=$1")
        .bind(cm.user_id).fetch_optional(pool).await?.flatten();
    let src_root: Option<i64> = sqlx::query_scalar("SELECT root_account_id FROM courses WHERE id=$1")
        .bind(source).fetch_optional(&source_pool).await?;
    let host = crate::job_handlers::reports::resolve_host(pool, root).await;
    let source_host = match src_root {
        Some(id) => Some(crate::job_handlers::reports::resolve_host(&source_pool, id).await),
        None => None,
    };
    let folder = files::get_or_create_root_folder(pool, "Course", cm.context_id, root, state.now).await?;
    let payload = json!({
        "source_host": source_host, "source_course": cm.source_course_id.map(|id| id.to_string()), "resource_mapping": mapping,
        "migration_user_uuid": user_uuid, "destination_course": cm.context_id.to_string(),
        "destination_hosts": [host.split(':').next()], "attachment_path_id_lookup": state.attachment_path_id_lookup,
        "destination_root_folder": format!("{}/", folder.name.as_deref().unwrap_or("course files")),
    });
    let bytes = canvas_web_core::page::layout::json_for_html(&payload).into_bytes();
    let id = upload_cm_file(pool, store, cm, "asset_map.json", "unknown/unknown", &bytes, state.now).await?;
    sqlx::query("UPDATE content_migrations SET asset_map_attachment_id=$2 WHERE id=$1")
        .bind(cm.id).bind(id).execute(pool).await?;
    Ok(())
}

/// MediaTrackImporter resolves the destination attachment by migration id,
/// then looks up the associated MediaObject by its Kaltura media id.
async fn import_media_tracks(pool: &PgPool, state: &ImportState, data: &V) -> Result<(), JobError> {
    let Some(media) = data.get("media_tracks").and_then(V::as_object) else {
        return Ok(());
    };
    for (key, tracks) in media {
        let Some(att) = state.attachments.get(key) else { continue };
        let Some(object) = sqlx::query_scalar::<_, i64>(
            "SELECT m.id FROM media_objects m JOIN attachments a ON a.media_entry_id=m.media_id
             WHERE a.id=$1 LIMIT 1",
        ).bind(att).fetch_optional(pool).await? else { continue };
        for track in tracks.as_array().into_iter().flatten() {
            let Some(locale) = track.get("locale").and_then(V::as_str) else { continue };
            let Some(content) = track.get("content").and_then(V::as_str).filter(|c| !c.trim().is_empty()) else { continue };
            sqlx::query(
                "WITH updated AS (
                   UPDATE media_tracks SET media_object_id=$2, kind=$4, content=$5, updated_at=$6
                   WHERE attachment_id=$1 AND locale=$3 RETURNING id
                 )
                 INSERT INTO media_tracks (attachment_id, media_object_id, locale, kind, content, created_at, updated_at)
                 SELECT $1, $2, $3, $4, $5, $6, $6 WHERE NOT EXISTS (SELECT 1 FROM updated)",
            ).bind(att).bind(object).bind(locale).bind(track.get("kind").and_then(V::as_str))
                .bind(content).bind(state.now).execute(pool).await?;
            sqlx::query("UPDATE media_objects SET updated_at=$2 WHERE id=$1")
                .bind(object).bind(state.now).execute(pool).await?;
        }
    }
    Ok(())
}

async fn import_files(
    env: &Env<'_>,
    store: &fs::LocalStore,
    state: &mut ImportState,
    data: &V,
    all_files_zip: Option<&[u8]>,
) -> Result<(), JobError> {
    let pool = env.pool;
    let Some(file_map) = data.get("file_map").and_then(V::as_object) else {
        return Ok(());
    };
    let root_folder_id =
        ensure_course_root_folder(pool, state.context_id, state.root_account_id, state.now).await?;
    let base_folder_id = match &state.files_import_root_path {
        Some(rp) if !rp.is_empty() => {
            ensure_course_folder_path(
                pool,
                state.context_id,
                state.root_account_id,
                root_folder_id,
                rp,
                state.now,
            )
            .await?
        }
        _ => root_folder_id,
    };

    let mut zip_entries = indexmap::IndexMap::new();
    if let Some(afz) = all_files_zip {
        if let Ok(mut zip) = ZipArchive::new(Cursor::new(afz)) {
            for i in 0..zip.len() {
                if let Ok(mut e) = zip.by_index(i) {
                    if !e.is_dir() {
                        let name = match e.name() {
                            Ok(n) => n.trim_start_matches('/').to_string(),
                            Err(_) => continue,
                        };
                        let mut buf = Vec::new();
                        if e.read_to_end(&mut buf).is_ok() {
                            zip_entries.insert(name, buf);
                        }
                    }
                }
            }
        }
    }

    // UnzipAttachment creates files in archive entry order and assigns
    // zero-based positions across the entire archive, including subfolders.
    let mut paths: Vec<_> = zip_entries.keys().map(String::as_str).collect();
    paths.sort_unstable();
    let base: i32 = sqlx::query_scalar(
        "SELECT COALESCE((SELECT position FROM attachments WHERE context_type='Course' AND context_id=$1
         AND file_state<>'deleted' AND position IS NOT NULL ORDER BY id DESC LIMIT 1), 0)",
    ).bind(state.context_id).fetch_one(pool).await?;
    let mut entries: Vec<_> = file_map.iter().collect();
    for (key, meta) in &entries {
        let mig_id = meta.get("migration_id").and_then(V::as_str).unwrap_or(key);
        if let Some(path) = meta.get("path_name").and_then(V::as_str) {
            state.attachment_path_id_lookup.insert(path.trim_start_matches('/').to_owned(), mig_id.to_owned());
        }
    }
    entries.sort_by_key(|(_, meta)| {
        meta.get("path_name").and_then(V::as_str)
            .and_then(|path| zip_entries.get_index_of(path.trim_start_matches('/')))
    });
    for (key, meta) in entries {
        let mig_id = meta
            .get("migration_id")
            .and_then(V::as_str)
            .unwrap_or(key.as_str());
        let raw_path = meta
            .get("path_name")
            .and_then(V::as_str)
            .unwrap_or_default()
            .trim_start_matches('/');
        if !state.import_object("attachments", mig_id) && !state.import_object("files", mig_id) {
            continue;
        }
        if is_truthy(meta.get("errored")) {
            let fname = raw_path.rsplit('/').next().unwrap_or(raw_path);
            state
                .warnings
                .push(format!("File {fname} could not be found"));
            continue;
        }
        let Some(bytes) = zip_entries.get(raw_path) else {
            continue;
        };
        let (dir_part, file_part) = match raw_path.rsplit_once('/') {
            Some((d, f)) => (d, f),
            None => ("", raw_path),
        };
        let folder_id = if dir_part.is_empty() {
            base_folder_id
        } else {
            ensure_course_folder_path(
                pool,
                state.context_id,
                state.root_account_id,
                base_folder_id,
                dir_part,
                state.now,
            )
            .await?
        };
        let display_name = meta
            .get("display_name")
            .and_then(V::as_str)
            .unwrap_or(file_part);
        let safe_name = fs::sanitize_filename(file_part);
        let locked = is_truthy(meta.get("locked"));
        let hidden = is_truthy(meta.get("hidden"));
        let file_state = if hidden { "hidden" } else { "available" };
        let lock_at = state.shift(migration_time(meta.get("lock_at")));
        let unlock_at = state.shift(migration_time(meta.get("unlock_at")));
        let category = meta
            .get("category")
            .and_then(V::as_str)
            .unwrap_or("uncategorized");

        let existing: Option<i64> = match sqlx::query_scalar(
            "SELECT id FROM attachments
             WHERE context_type='Course' AND context_id=$1 AND migration_id=$2 AND file_state<>'deleted'
             LIMIT 1",
        )
        .bind(state.context_id)
        .bind(mig_id)
        .fetch_optional(pool)
        .await?
        {
            Some(id) => Some(id),
            None => {
                // Match Rails `Attachment.find_from_path(hash[:path_name], context)`
                sqlx::query_scalar(
                    "SELECT id FROM attachments
                     WHERE context_type='Course' AND context_id=$1 AND folder_id=$2
                       AND display_name=$3 AND file_state<>'deleted'
                     LIMIT 1",
                )
                .bind(state.context_id)
                .bind(folder_id)
                .bind(display_name)
                .fetch_optional(pool)
                .await?
            }
        };

        let att_id = if let Some(eid) = existing {
            let md5 = fs::md5_hex(bytes);
            sqlx::query(
                "UPDATE attachments
                 SET folder_id=$2, display_name=$3, locked=$4, file_state=$5,
                     lock_at=$6, unlock_at=$7, category=$8, size=$9, md5=$10,
                     migration_id=$11, updated_at=$12,
                     root_account_id=COALESCE(root_account_id,$13)
                 WHERE id=$1",
            )
            .bind(eid)
            .bind(folder_id)
            .bind(display_name)
            .bind(locked)
            .bind(file_state)
            .bind(lock_at)
            .bind(unlock_at)
            .bind(category)
            .bind(bytes.len() as i64)
            .bind(&md5)
            .bind(mig_id)
            .bind(state.now)
            .bind(crate::job_handlers::attachment_root(pool, state.root_account_id).await?)
            .execute(pool)
            .await?;
            // Previous migration_id pointing to this attachment is superseded (matches Rails DB lookup)
            state.attachments.retain(|_, v| *v != eid);
            if let Some(row) = files::attachment_by_id(pool, eid).await? {
                store
                    .store_attachment(pool, &row, bytes, state.now)
                    .await
                    .map_err(|e| JobError::new(e.to_string()))?;
            }
            eid
        } else {
            let md5 = fs::md5_hex(bytes);
            let att_root = crate::job_handlers::attachment_root(pool, state.root_account_id).await?;
            let mut row = files::insert_attachment_at_position(
                pool,
                &files::NewAttachment {
                    context_type: "Course",
                    context_id: state.context_id,
                    root_account_id: att_root,
                    folder_id: Some(folder_id),
                    user_id: None,
                    filename: &safe_name,
                    display_name,
                    content_type: fs::mimetype(&safe_name),
                    uuid: &fs::generate_uuid(),
                    locked,
                    file_state,
                    workflow_state: "processed",
                    category,
                    namespace: Some(&format!("account_{att_root}")),
                    size: Some(bytes.len() as i64),
                    md5: Some(&md5),
                    now: state.now,
                },
                Some(base + paths.binary_search(&raw_path).expect("entry came from this archive") as i32),
            )
            .await?;
            let mime = row.content_type.as_deref().unwrap_or_default();
            row.root_attachment_id = crate::job_handlers::find_existing_md5_root(
                pool, store, &row, &md5, row.namespace.as_deref().unwrap_or_default(), mime,
            ).await;
            let media = mime.starts_with("video") || mime.starts_with("audio") || mime == "application/x-flash-video";
            sqlx::query(
                "UPDATE attachments SET migration_id=$2, lock_at=$3, unlock_at=$4,
                    root_attachment_id=$5, need_notify=true, media_entry_id=$6 WHERE id=$1",
            )
            .bind(row.id)
            .bind(mig_id)
            .bind(lock_at)
            .bind(unlock_at)
            .bind(row.root_attachment_id)
            .bind(media.then_some("maybe"))
            .execute(pool)
            .await?;
            if row.root_attachment_id.is_none() {
                store.store_attachment(pool, &row, bytes, state.now).await
                    .map_err(|e| JobError::new(e.to_string()))?;
            }
            crate::job_handlers::run_after_attachment_saved(env, &row, store, bytes, state.now).await;
            row.id
        };
        state.attachments.insert(mig_id.to_string(), att_id);
    }
    // The metadata pass records successfully unpacked files in manifest order.
    for (key, meta) in file_map {
        let mig_id = meta.get("migration_id").and_then(V::as_str).unwrap_or(key);
        if let Some(&id) = state.attachments.get(mig_id) {
            state.record_imported("Attachment", id);
        }
    }

    // Apply hidden_folders & locked_folders metadata
    for path in data
        .get("hidden_folders")
        .and_then(V::as_array)
        .into_iter()
        .flatten()
        .filter_map(V::as_str)
    {
        let full = format!("course files/{}", path.trim_start_matches('/'));
        sqlx::query(
            "UPDATE folders SET workflow_state='hidden', updated_at=$3
             WHERE context_type='Course' AND context_id=$1 AND full_name=$2",
        )
        .bind(state.context_id)
        .bind(&full)
        .bind(state.now)
        .execute(pool)
        .await?;
    }
    for path in data
        .get("locked_folders")
        .and_then(V::as_array)
        .into_iter()
        .flatten()
        .filter_map(V::as_str)
    {
        let full = format!("course files/{}", path.trim_start_matches('/'));
        sqlx::query(
            "UPDATE folders SET locked=true, updated_at=$3
             WHERE context_type='Course' AND context_id=$1 AND full_name=$2",
        )
        .bind(state.context_id)
        .bind(&full)
        .bind(state.now)
        .execute(pool)
        .await?;
    }
    Ok(())
}

async fn import_assessment_questions(
    pool: &PgPool,
    state: &mut ImportState,
    data: &V,
) -> Result<(), JobError> {
    // 1. Question banks
    for bank in data
        .get("assessment_question_banks")
        .and_then(V::as_array)
        .into_iter()
        .flatten()
    {
        let Some(mig_id) = bank.get("migration_id").and_then(V::as_str) else {
            continue;
        };
        if !state.import_object("assessment_question_banks", mig_id) {
            continue;
        }
        let title = bank
            .get("title")
            .and_then(V::as_str)
            .unwrap_or("Unfiled Questions");
        let existing: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM assessment_question_banks
             WHERE context_type=$1 AND context_id=$2 AND migration_id=$3 AND workflow_state<>'deleted'
             LIMIT 1",
        )
        .bind(&state.context_type)
        .bind(state.context_id)
        .bind(mig_id)
        .fetch_optional(pool)
        .await?;
        let bid = if let Some(id) = existing {
            sqlx::query(
                "UPDATE assessment_question_banks SET title=$2, updated_at=$3 WHERE id=$1",
            )
            .bind(id)
            .bind(title)
            .bind(state.now)
            .execute(pool)
            .await?;
            id
        } else {
            sqlx::query_scalar(
                "INSERT INTO assessment_question_banks
                 (context_type, context_id, title, workflow_state, migration_id, root_account_id, created_at, updated_at)
                 VALUES ($1, $2, $3, 'active', $4, $5, $6, $6) RETURNING id",
            )
            .bind(&state.context_type)
            .bind(state.context_id)
            .bind(title)
            .bind(mig_id)
            .bind(state.root_account_id)
            .bind(state.now)
            .fetch_one(pool)
            .await?
        };
        state.question_banks.insert(mig_id.to_string(), bid);
        state.record_imported("AssessmentQuestionBank", bid);
    }

    // 2. Assessment questions
    let questions = data
        .get("assessment_questions")
        .and_then(|aq| aq.get("assessment_questions"))
        .and_then(V::as_array);
    let mut default_bank_id: Option<i64> = None;
    for (idx, q) in questions.into_iter().flatten().enumerate() {
        let Some(mig_id) = q.get("migration_id").and_then(V::as_str) else {
            continue;
        };
        let bank_mig = q
            .get("question_bank_id")
            .or_else(|| q.get("question_bank_migration_id"))
            .and_then(V::as_str);
        let bank_id = if let Some(bm) = bank_mig {
            if let Some(&id) = state.question_banks.get(bm) {
                id
            } else {
                let title = q
                    .get("question_bank_name")
                    .and_then(V::as_str)
                    .unwrap_or("Unfiled Questions");
                let id: i64 = sqlx::query_scalar(
                    "INSERT INTO assessment_question_banks
                     (context_type, context_id, title, workflow_state, migration_id, root_account_id, created_at, updated_at)
                     VALUES ($1, $2, $3, 'active', $4, $5, $6, $6) RETURNING id",
                )
                .bind(&state.context_type)
                .bind(state.context_id)
                .bind(title)
                .bind(bm)
                .bind(state.root_account_id)
                .bind(state.now)
                .fetch_one(pool)
                .await?;
                state.question_banks.insert(bm.to_string(), id);
                id
            }
        } else {
            if default_bank_id.is_none() {
                let id: i64 = sqlx::query_scalar(
                    "INSERT INTO assessment_question_banks
                     (context_type, context_id, title, workflow_state, root_account_id, created_at, updated_at)
                     VALUES ($1, $2, 'Unfiled Questions', 'active', $3, $4, $4) RETURNING id",
                )
                .bind(&state.context_type)
                .bind(state.context_id)
                .bind(state.root_account_id)
                .bind(state.now)
                .fetch_one(pool)
                .await?;
                default_bank_id = Some(id);
            }
            default_bank_id.unwrap()
        };
        let name = q
            .get("question_name")
            .and_then(V::as_str)
            .unwrap_or("Question");
        let mut q_clean = q.clone();
        let mut import_warnings: Vec<String> = Vec::new();
        if let Some(obj) = q_clean.as_object_mut() {
            if let Some(V::Array(ws)) = obj.remove("import_warnings") {
                for w in ws {
                    if let Some(s) = w.as_str() {
                        import_warnings.push(s.to_string());
                    }
                }
            }
            for err_key in ["import_error", "qti_error"] {
                if let Some(V::String(s)) = obj.remove(err_key) {
                    if !s.is_empty() {
                        import_warnings.push(s);
                    }
                }
            }
        }
        let qdata_yaml = encode_ruby(&json_to_ruby(&q_clean));
        let existing: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM assessment_questions
             WHERE assessment_question_bank_id=$1 AND migration_id=$2 AND workflow_state<>'deleted'
             LIMIT 1",
        )
        .bind(bank_id)
        .bind(mig_id)
        .fetch_optional(pool)
        .await?;
        let qid = if let Some(id) = existing {
            sqlx::query(
                "UPDATE assessment_questions
                 SET name=$2, question_data=$3, assessment_question_bank_id=$4, updated_at=$5
                 WHERE id=$1",
            )
            .bind(id)
            .bind(name)
            .bind(&qdata_yaml)
            .bind(bank_id)
            .bind(state.now)
            .execute(pool)
            .await?;
            id
        } else {
            sqlx::query_scalar(
                "INSERT INTO assessment_questions
                 (name, question_data, context_type, context_id, workflow_state,
                  assessment_question_bank_id, migration_id, position, root_account_id, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, 'active', $5, $6, $7, $8, $9, $9) RETURNING id",
            )
            .bind(name)
            .bind(&qdata_yaml)
            .bind(&state.context_type)
            .bind(state.context_id)
            .bind(bank_id)
            .bind(mig_id)
            .bind((idx + 1) as i32)
            .bind(state.root_account_id)
            .bind(state.now)
            .fetch_one(pool)
            .await?
        };
        state.assessment_questions.insert(mig_id.to_string(), qid);
        state.record_imported("AssessmentQuestion", qid);
        for w in import_warnings {
            add_migration_issue(pool, state.cm_id, &w, "warning", None, state.now).await?;
        }
    }
    Ok(())
}

async fn import_learning_outcomes(
    pool: &PgPool,
    state: &mut ImportState,
    data: &V,
) -> Result<(), JobError> {
    let Some(items) = data.get("learning_outcomes").and_then(V::as_array) else {
        return Ok(());
    };
    if items.is_empty() {
        return Ok(());
    }
    let has_global = items
        .iter()
        .any(|i| i.get("is_global_standard").and_then(V::as_bool) == Some(true));
    let can_manage_global = if has_global {
        super::academic_benchmark::user_can_manage_global_outcomes(pool, state.user_id, state.now)
            .await?
    } else {
        false
    };
    let mut context_root_group: Option<i64> = None;
    let mut global_root_group: Option<i64> = None;
    for item in items {
        let is_global = item.get("is_global_standard").and_then(V::as_bool) == Some(true);
        let root_group_id = if is_global {
            if !can_manage_global {
                let title = item.get("title").and_then(V::as_str).unwrap_or("");
                state.warnings.push(format!(
                    "You're not allowed to manage global outcomes, can't add \"{title}\""
                ));
                continue;
            }
            if let Some(id) = global_root_group {
                id
            } else {
                let id = ensure_global_root_outcome_group(pool, state.now).await?;
                global_root_group = Some(id);
                id
            }
        } else if let Some(id) = context_root_group {
            id
        } else {
            let id = ensure_root_outcome_group(pool, state).await?;
            context_root_group = Some(id);
            id
        };
        import_outcome_node(pool, state, item, root_group_id, root_group_id, is_global, can_manage_global).await?;
    }
    Ok(())
}

async fn ensure_global_root_outcome_group(
    pool: &PgPool,
    now: NaiveDateTime,
) -> Result<i64, JobError> {
    if let Some(id) = sqlx::query_scalar::<_, i64>(
        "SELECT id FROM learning_outcome_groups
         WHERE context_id IS NULL AND learning_outcome_group_id IS NULL AND workflow_state = 'active'
         LIMIT 1",
    )
    .fetch_optional(pool)
    .await?
    {
        return Ok(id);
    }
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO learning_outcome_groups
         (context_type, context_id, title, workflow_state, root_account_id, created_at, updated_at)
         VALUES (NULL, NULL, 'ROOT', 'active', 0, $1, $1) RETURNING id",
    )
    .bind(now)
    .fetch_one(pool)
    .await?;
    sqlx::query(
        "UPDATE learning_outcome_groups SET root_learning_outcome_group_id=$1 WHERE id=$1",
    )
    .bind(id)
    .execute(pool)
    .await?;
    Ok(id)
}

async fn ensure_root_outcome_group(pool: &PgPool, state: &ImportState) -> Result<i64, JobError> {
    if let Some(id) = sqlx::query_scalar::<_, i64>(
        "SELECT id FROM learning_outcome_groups
         WHERE context_type=$1 AND context_id=$2 AND learning_outcome_group_id IS NULL AND workflow_state<>'deleted'
         LIMIT 1",
    )
    .bind(&state.context_type)
    .bind(state.context_id)
    .fetch_optional(pool)
    .await?
    {
        return Ok(id);
    }
    // `LearningOutcomeGroup.find_or_create_root`: titled after the context,
    // with no root_learning_outcome_group_id
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO learning_outcome_groups
         (context_type, context_id, title, workflow_state, root_account_id, created_at, updated_at)
         VALUES ($1, $2, COALESCE(CASE $1
                   WHEN 'Course' THEN (SELECT name FROM courses WHERE id=$2)
                   WHEN 'Account' THEN (SELECT name FROM accounts WHERE id=$2)
                 END, 'ROOT'), 'active', $3, $4, $4) RETURNING id",
    )
    .bind(&state.context_type)
    .bind(state.context_id)
    .bind(state.root_account_id)
    .bind(state.now)
    .fetch_one(pool)
    .await?;
    Ok(id)
}

fn import_outcome_node<'a>(
    pool: &'a PgPool,
    state: &'a mut ImportState,
    node: &'a V,
    parent_group_id: i64,
    root_group_id: i64,
    parent_global: bool,
    can_manage_global: bool,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), JobError>> + Send + 'a>> {
    Box::pin(async move {
    let mig_id = node
        .get("migration_id")
        .and_then(V::as_str)
        .unwrap_or_default();
    let is_global = node
        .get("is_global_standard")
        .and_then(V::as_bool)
        .unwrap_or(parent_global);
    if is_global && !can_manage_global {
        let title = node.get("title").and_then(V::as_str).unwrap_or("");
        state.warnings.push(format!(
            "You're not allowed to manage global outcomes, can't add \"{title}\""
        ));
        return Ok(());
    }
    let low_grade = node.get("low_grade").and_then(V::as_str);
    let high_grade = node.get("high_grade").and_then(V::as_str);

    if node.get("type").and_then(V::as_str) == Some("learning_outcome_group") {
        let vendor_guid = node.get("vendor_guid").and_then(V::as_str);
        let raw_title = node.get("title").and_then(V::as_str);
        let raw_desc = node.get("description").and_then(V::as_str);
        // UK "ENG" authority fallback matching LearningOutcomeGroupImporter#import_from_migration
        let (title, desc) = if raw_title.map(|t| t.is_empty()).unwrap_or(true)
            && vendor_guid == Some("ENG")
        {
            ("United Kingdom", Some("United Kingdom Authority"))
        } else {
            (raw_title.unwrap_or("Outcomes"), raw_desc)
        };
        let existing: Option<i64> = if is_global {
            let mut found = None;
            if !mig_id.is_empty() {
                found = sqlx::query_scalar(
                    "SELECT id FROM learning_outcome_groups
                     WHERE context_id IS NULL AND migration_id=$1
                     LIMIT 1",
                )
                .bind(mig_id)
                .fetch_optional(pool)
                .await?;
            }
            if found.is_none() {
                if let Some(vg) = vendor_guid.filter(|s| !s.is_empty()) {
                    found = sqlx::query_scalar(
                        "SELECT id FROM learning_outcome_groups
                         WHERE context_id IS NULL AND vendor_guid=$1
                         LIMIT 1",
                    )
                    .bind(vg)
                    .fetch_optional(pool)
                    .await?;
                }
            }
            found
        } else {
            sqlx::query_scalar(
                "SELECT id FROM learning_outcome_groups
                 WHERE context_type=$1 AND context_id=$2 AND migration_id=$3 AND workflow_state<>'deleted'
                 LIMIT 1",
            )
            .bind(&state.context_type)
            .bind(state.context_id)
            .bind(mig_id)
            .fetch_optional(pool)
            .await?
        };
        let gid = if let Some(id) = existing {
            sqlx::query(
                "UPDATE learning_outcome_groups
                 SET title=$2, description=$3, vendor_guid=$4, low_grade=$5, high_grade=$6,
                     learning_outcome_group_id=$7, root_learning_outcome_group_id=$8,
                     workflow_state='active', updated_at=$9
                 WHERE id=$1",
            )
            .bind(id)
            .bind(title)
            .bind(desc)
            .bind(vendor_guid)
            .bind(low_grade)
            .bind(high_grade)
            .bind(parent_group_id)
            .bind(is_global.then_some(root_group_id))
            .bind(state.now)
            .execute(pool)
            .await?;
            id
        } else if is_global {
            sqlx::query_scalar(
                "INSERT INTO learning_outcome_groups
                 (context_type, context_id, title, description, learning_outcome_group_id,
                  root_learning_outcome_group_id, workflow_state, migration_id, vendor_guid,
                  low_grade, high_grade, root_account_id, created_at, updated_at)
                 VALUES (NULL, NULL, $1, $2, $3, $4, 'active', $5, $6, $7, $8, 0, $9, $9) RETURNING id",
            )
            .bind(title)
            .bind(desc)
            .bind(parent_group_id)
            .bind(is_global.then_some(root_group_id))
            .bind(mig_id)
            .bind(vendor_guid)
            .bind(low_grade)
            .bind(high_grade)
            .bind(state.now)
            .fetch_one(pool)
            .await?
        } else {
            sqlx::query_scalar(
                "INSERT INTO learning_outcome_groups
                 (context_type, context_id, title, description, learning_outcome_group_id,
                  root_learning_outcome_group_id, workflow_state, migration_id, vendor_guid,
                  low_grade, high_grade, root_account_id, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, $5, $6, 'active', $7, $8, $9, $10, $11, $12, $12) RETURNING id",
            )
            .bind(&state.context_type)
            .bind(state.context_id)
            .bind(title)
            .bind(desc)
            .bind(parent_group_id)
            .bind(is_global.then_some(root_group_id))
            .bind(mig_id)
            .bind(vendor_guid)
            .bind(low_grade)
            .bind(high_grade)
            .bind(state.root_account_id)
            .bind(state.now)
            .fetch_one(pool)
            .await?
        };
        state.record_imported("LearningOutcomeGroup", gid);
        for child_node in node
            .get("outcomes")
            .and_then(V::as_array)
            .into_iter()
            .flatten()
        {
            import_outcome_node(
                pool,
                state,
                child_node,
                gid,
                root_group_id,
                is_global,
                can_manage_global,
            )
            .await?;
        }
    } else {
        if !state.import_object("learning_outcomes", mig_id) {
            return Ok(());
        }
        let title = node.get("title").and_then(V::as_str).unwrap_or("Outcome");
        let desc = node.get("description").and_then(V::as_str);
        let calc_method = node
            .get("calculation_method")
            .and_then(V::as_str)
            .unwrap_or("decaying_average");
        let calc_int = node.get("calculation_int").and_then(V::as_i64).map(|v| v as i16);
        let vendor_guid = node.get("vendor_guid").and_then(V::as_str);
        let friendly = node.get("friendly_description").and_then(V::as_str);
        let ratings = node["ratings"].as_array().into_iter().flatten()
            .filter_map(V::as_object)
            .map(|r| R::Hash(r.iter().map(|(k, v)| (R::Symbol(k.clone()), json_to_ruby(v))).collect()))
            .collect();
        let criterion = R::Hash(vec![
            (R::Symbol("ratings".into()), R::Array(ratings)),
            (R::Symbol("mastery_points".into()), json_to_ruby(&node["mastery_points"])),
            (R::Symbol("points_possible".into()), json_to_ruby(&node["points_possible"])),
            (R::Symbol("description".into()), R::Str(title.into())),
        ]);
        let ratings_yaml = encode_ruby(&R::Hash(vec![(R::Symbol("rubric_criterion".into()), criterion)]));
        let copied_from = if state.for_course_copy {
            let id = &node["copied_from_outcome_id"];
            id.as_i64().or_else(|| id.as_str()?.parse().ok())
                .map(|id| canvas_db::shards::relative_to(id, state.shard_id, state.shard_id))
                .transpose()?
        } else {
            None
        };
        let existing: Option<i64> = if is_global {
            let mut found = None;
            if !mig_id.is_empty() {
                found = sqlx::query_scalar(
                    "SELECT id FROM learning_outcomes
                     WHERE context_id IS NULL AND migration_id=$1
                     LIMIT 1",
                )
                .bind(mig_id)
                .fetch_optional(pool)
                .await?;
            }
            if found.is_none() {
                if let Some(vg) = vendor_guid.filter(|s| !s.is_empty()) {
                    found = sqlx::query_scalar(
                        "SELECT id FROM learning_outcomes
                         WHERE context_id IS NULL AND vendor_guid=$1
                         LIMIT 1",
                    )
                    .bind(vg)
                    .fetch_optional(pool)
                    .await?;
                }
            }
            found
        } else {
            sqlx::query_scalar(
                "SELECT id FROM learning_outcomes
                 WHERE context_type=$1 AND context_id=$2 AND migration_id=$3 AND workflow_state<>'deleted'
                 LIMIT 1",
            )
            .bind(&state.context_type)
            .bind(state.context_id)
            .bind(mig_id)
            .fetch_optional(pool)
            .await?
        };
        let oid = if let Some(id) = existing {
            sqlx::query(
                "UPDATE learning_outcomes
                 SET short_description=$2, description=$3, data=$4, calculation_method=$5,
                     calculation_int=$6, display_name=$7, vendor_guid=$8, low_grade=$9, high_grade=$10,
                     workflow_state='active', updated_at=$11, copied_from_outcome_id=$12
                 WHERE id=$1",
            )
            .bind(id)
            .bind(title)
            .bind(desc)
            .bind(&ratings_yaml)
            .bind(calc_method)
            .bind(calc_int)
            .bind(friendly)
            .bind(vendor_guid)
            .bind(low_grade)
            .bind(high_grade)
            .bind(state.now)
            .bind(copied_from)
            .execute(pool)
            .await?;
            id
        } else if is_global {
            sqlx::query_scalar(
                "INSERT INTO learning_outcomes
                 (context_type, context_id, context_code, short_description, description, data,
                  workflow_state, migration_id, vendor_guid, low_grade, high_grade, display_name,
                  calculation_method, calculation_int, root_account_ids, created_at, updated_at)
                 VALUES (NULL, NULL, NULL, $1, $2, $3, 'active', $4, $5, $6, $7, $8, $9, $10, ARRAY[]::bigint[], $11, $11)
                 RETURNING id",
            )
            .bind(title)
            .bind(desc)
            .bind(&ratings_yaml)
            .bind(mig_id)
            .bind(vendor_guid)
            .bind(low_grade)
            .bind(high_grade)
            .bind(friendly)
            .bind(calc_method)
            .bind(calc_int)
            .bind(state.now)
            .fetch_one(pool)
            .await?
        } else {
            let ctx_code = format!(
                "{}_{}",
                state.context_type.to_ascii_lowercase(),
                state.context_id
            );
            sqlx::query_scalar(
                "INSERT INTO learning_outcomes
                 (context_type, context_id, context_code, short_description, description, data,
                  workflow_state, migration_id, vendor_guid, low_grade, high_grade, display_name,
                  calculation_method, calculation_int, root_account_ids, created_at, updated_at, copied_from_outcome_id)
                 VALUES ($1, $2, $3, $4, $5, $6, 'active', $7, $8, $9, $10, $11, $12, $13, ARRAY[$14]::bigint[], $15, $15, $16)
                 RETURNING id",
            )
            .bind(&state.context_type)
            .bind(state.context_id)
            .bind(&ctx_code)
            .bind(title)
            .bind(desc)
            .bind(&ratings_yaml)
            .bind(mig_id)
            .bind(vendor_guid)
            .bind(low_grade)
            .bind(high_grade)
            .bind(friendly)
            .bind(calc_method)
            .bind(calc_int)
            .bind(state.root_account_id)
            .bind(state.now)
            .bind(copied_from)
            .fetch_one(pool)
            .await?
        };
        // Link outcome to its group via content_tags
        let (tag_ctx_type, tag_ctx_id, tag_ctx_code, tag_root_account_id) = if is_global {
            (
                "LearningOutcomeGroup".to_string(),
                parent_group_id,
                format!("learning_outcome_group_{parent_group_id}"),
                0i64,
            )
        } else {
            (
                state.context_type.clone(),
                state.context_id,
                format!(
                    "{}_{}",
                    state.context_type.to_ascii_lowercase(),
                    state.context_id
                ),
                state.root_account_id,
            )
        };
        let tag_exists: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM content_tags
             WHERE context_type=$1 AND context_id=$2 AND content_type='LearningOutcome'
               AND content_id=$3 AND associated_asset_type='LearningOutcomeGroup' AND associated_asset_id=$4
               AND workflow_state<>'deleted'
             LIMIT 1",
        )
        .bind(&tag_ctx_type)
        .bind(tag_ctx_id)
        .bind(oid)
        .bind(parent_group_id)
        .fetch_optional(pool)
        .await?;
        let tag_id = if let Some(tid) = tag_exists {
            tid
        } else {
            sqlx::query_scalar(
                "INSERT INTO content_tags
                 (content_type, content_id, context_type, context_id, context_code, title,
                  tag_type, workflow_state, associated_asset_type, associated_asset_id,
                  comments, migration_id, root_account_id, created_at, updated_at)
                 VALUES ('LearningOutcome', $1, $2, $3, $4, $5, 'learning_outcome_association', 'active',
                         -- `add_outcome`'s link: `comments ||= ''`, no learning_outcome_id
                         'LearningOutcomeGroup', $6, '', $7, $8, $9, $9)
                 RETURNING id",
            )
            .bind(oid)
            .bind(&tag_ctx_type)
            .bind(tag_ctx_id)
            .bind(&tag_ctx_code)
            .bind(title)
            .bind(parent_group_id)
            .bind(mig_id)
            .bind(tag_root_account_id)
            .bind(state.now)
            .fetch_one(pool)
            .await?
        };
        state.learning_outcomes.insert(mig_id.to_string(), oid);
        state.record_imported("LearningOutcome", oid);
        state.record_imported("ContentTag", tag_id);
    }
    Ok(())
    })
}

async fn import_rubrics(pool: &PgPool, state: &mut ImportState, data: &V) -> Result<(), JobError> {
    let ctx_code = format!("course_{}", state.context_id);
    for r in data
        .get("rubrics")
        .and_then(V::as_array)
        .into_iter()
        .flatten()
    {
        let Some(mig_id) = r.get("migration_id").and_then(V::as_str) else {
            continue;
        };
        if !state.import_object("rubrics", mig_id) {
            continue;
        }
        let title = r.get("title").and_then(V::as_str).unwrap_or("Rubric");
        let desc = r.get("description").and_then(V::as_str);
        let pts = r.get("points_possible").and_then(V::as_f64);
        let raw_criteria = r
            .get("data")
            .and_then(V::as_array)
            .cloned()
            .unwrap_or_default();
        let mut resolved_criteria: Vec<R> = Vec::with_capacity(raw_criteria.len());
        let mut aligned_outcome_ids: Vec<i64> = Vec::new();
        for mut crit in raw_criteria {
            if let Some(obj) = crit.as_object_mut() {
                let mut resolved_lo: Option<i64> = None;
                if let Some(lo_mig) = obj
                    .get("learning_outcome_migration_id")
                    .and_then(V::as_str)
                    .filter(|s| !s.is_empty())
                {
                    if let Some(&oid) = state.learning_outcomes.get(lo_mig) {
                        resolved_lo = Some(oid);
                    } else {
                        resolved_lo = sqlx::query_scalar(
                            "SELECT id FROM learning_outcomes
                             WHERE context_type='Course' AND context_id=$1 AND migration_id=$2 AND workflow_state<>'deleted'
                             LIMIT 1",
                        )
                        .bind(state.context_id)
                        .bind(lo_mig)
                        .fetch_optional(pool)
                        .await?;
                    }
                } else if let Some(ext_id) = obj
                    .get("learning_outcome_external_identifier")
                    .and_then(V::as_str)
                    .and_then(|s| s.parse::<i64>().ok())
                {
                    let exists: Option<i64> = sqlx::query_scalar(
                        "SELECT id FROM learning_outcomes WHERE id=$1 AND workflow_state<>'deleted' LIMIT 1",
                    )
                    .bind(ext_id)
                    .fetch_optional(pool)
                    .await?;
                    resolved_lo = exists;
                }
                obj.shift_remove("learning_outcome_migration_id");
                obj.shift_remove("learning_outcome_external_identifier");
                if let Some(oid) = resolved_lo {
                    obj.insert("learning_outcome_id".into(), json!(oid));
                    if !aligned_outcome_ids.contains(&oid) {
                        aligned_outcome_ids.push(oid);
                    }
                }
            }
            // `item.data = hash[:data]`: the HWIA criteria from `with_indifferent_access`
            resolved_criteria.push(indifferent(json_to_ruby(&crit)));
        }
        let data_yaml = encode_ruby(&R::Array(resolved_criteria));
        let existing: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM rubrics
             WHERE context_type='Course' AND context_id=$1 AND migration_id=$2 AND workflow_state<>'deleted'
             LIMIT 1",
        )
        .bind(state.context_id)
        .bind(mig_id)
        .fetch_optional(pool)
        .await?;
        let rid = if let Some(id) = existing {
            sqlx::query(
                "UPDATE rubrics
                 SET title=$2, description=$3, data=$4, points_possible=$5,
                     read_only=$6, reusable=$7, public=$8, hide_score_total=$9,
                     free_form_criterion_comments=$10, rating_order=$11, updated_at=$12
                 WHERE id=$1",
            )
            .bind(id)
            .bind(title)
            .bind(desc)
            .bind(&data_yaml)
            .bind(pts)
            .bind(r.get("read_only").and_then(V::as_bool))
            .bind(r.get("reusable").and_then(V::as_bool))
            .bind(r.get("public").and_then(V::as_bool))
            .bind(r.get("hide_score_total").and_then(V::as_bool))
            .bind(r.get("free_form_criterion_comments").and_then(V::as_bool))
            .bind(r.get("rating_order").and_then(V::as_str))
            .bind(state.now)
            .execute(pool)
            .await?;
            id
        } else {
            sqlx::query_scalar(
                "INSERT INTO rubrics
                 (context_type, context_id, context_code, user_id, title, description, data,
                  points_possible, read_only, reusable, public, hide_score_total,
                  free_form_criterion_comments, rating_order, workflow_state, migration_id,
                  root_account_id, created_at, updated_at)
                 VALUES ('Course', $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13,
                         'active', $14, $15, $16, $16) RETURNING id",
            )
            .bind(state.context_id)
            .bind(&ctx_code)
            .bind(None::<i64>) // `Rubric.new(context:)` sets no user
            .bind(title)
            .bind(desc)
            .bind(&data_yaml)
            .bind(pts)
            .bind(r.get("read_only").and_then(V::as_bool))
            .bind(r.get("reusable").and_then(V::as_bool))
            .bind(r.get("public").and_then(V::as_bool))
            .bind(r.get("hide_score_total").and_then(V::as_bool))
            .bind(r.get("free_form_criterion_comments").and_then(V::as_bool))
            .bind(r.get("rating_order").and_then(V::as_str))
            .bind(mig_id)
            .bind(state.root_account_id)
            .bind(state.now)
            .fetch_one(pool)
            .await?
        };
        if existing.is_none() {
            let mut tx = pool.begin().await?;
            let attrs = assignment_versions::load_row_attrs(&mut tx, "rubrics", rid)
                .await.map_err(|e| JobError::new(format!("{e:?}")))?;
            assignment_versions::insert_typed_version(
                &mut tx, "Rubric", rid, &attrs.new_record_version_yaml(), i32::MAX, state.now,
            ).await.map_err(|e| JobError::new(format!("{e:?}")))?;
            tx.commit().await?;
        }
        canvas_db::outcomes_rubrics_writes::sync_content_outcome_alignments(
            pool, "Rubric", rid, "Course", state.context_id, state.root_account_id,
            &aligned_outcome_ids, state.now,
        ).await?;
        // Bookmark rubric in destination course (`RubricImporter.process_rubric_association`)
        let course_ra_exists: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM rubric_associations
             WHERE rubric_id=$1 AND context_type='Course' AND context_id=$2
               AND workflow_state<>'deleted'
             LIMIT 1",
        )
        .bind(rid)
        .bind(state.context_id)
        .fetch_optional(pool)
        .await?;
        if course_ra_exists.is_none() {
            sqlx::query(
                "INSERT INTO rubric_associations
                 (rubric_id, association_type, association_id, use_for_grading, title,
                  purpose, bookmarked, context_type, context_id, context_code,
                  root_account_id, workflow_state, created_at, updated_at)
                 VALUES ($1, 'Course', $2, false, (SELECT name FROM courses WHERE id=$2), 'unknown', true,
                         'Course', $2, $3, $4, 'active', $5, $5)",
            )
            // `associate_with(course, course)`: purpose "unknown", the title
            // from the course name, bookmarked because it starts nil
            .bind(rid)
            .bind(state.context_id)
            .bind(&ctx_code)
            .bind(state.root_account_id)
            .bind(state.now)
            .execute(pool)
            .await?;
        }
        state.rubrics.insert(mig_id.to_string(), rid);
        state.record_imported("Rubric", rid);
    }
    Ok(())
}

async fn associate_assignment_rubric(
    pool: &PgPool,
    state: &ImportState,
    asgn_id: i64,
    title: &str,
    a: &V,
) -> Result<(), JobError> {
    let rid = if let Some(rmig) = a.get("rubric_migration_id").and_then(V::as_str) {
        state.rubrics.get(rmig).copied()
    } else {
        None
    }
    .or_else(|| {
        a.get("rubric_id")
            .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
    });
    let Some(rid) = rid else {
        return Ok(());
    };
    let flag = |k: &str| a.get(k).and_then(V::as_bool).unwrap_or(false);
    let ra_exists: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM rubric_associations
         WHERE rubric_id=$1 AND association_type='Assignment' AND association_id=$2 AND workflow_state<>'deleted'
         LIMIT 1",
    )
    .bind(rid)
    .bind(asgn_id)
    .fetch_optional(pool)
    .await?;
    if ra_exists.is_none() {
        sqlx::query(
            "INSERT INTO rubric_associations
             (rubric_id, association_type, association_id, use_for_grading, title,
              purpose, context_type, context_id, context_code, hide_score_total,
              hide_points, hide_outcome_results, root_account_id, workflow_state,
              created_at, updated_at)
             VALUES ($1, 'Assignment', $2, $3, $4, 'grading', 'Course', $5, $6,
                     $7, $8, $9, $10, 'active', $11, $11)",
        )
        .bind(rid)
        .bind(asgn_id)
        .bind(flag("rubric_use_for_grading"))
        .bind(title)
        .bind(state.context_id)
        .bind(format!("course_{}", state.context_id))
        .bind(flag("rubric_hide_score_total"))
        .bind(flag("rubric_hide_points"))
        .bind(flag("rubric_hide_outcome_results"))
        .bind(state.root_account_id)
        .bind(state.now)
        .execute(pool)
        .await?;
        // `after_create :update_rubric` -> `Rubric#update_association_count`
        sqlx::query(
            "WITH n AS (SELECT COUNT(*)::int AS cnt FROM rubric_associations
                        WHERE rubric_id=$1 AND workflow_state='active' AND purpose='grading')
             UPDATE rubrics SET association_count=n.cnt, read_only=(n.cnt > 1), updated_at=$2
             FROM n WHERE rubrics.id=$1",
        )
        .bind(rid)
        .bind(state.now)
        .execute(pool)
        .await?;
    }
    let outcomes: Vec<i64> = sqlx::query_scalar(
        "SELECT learning_outcome_id FROM content_tags WHERE content_type='Rubric'
         AND content_id=$1 AND tag_type='learning_outcome' AND workflow_state='active'
         AND learning_outcome_id IS NOT NULL ORDER BY id",
    ).bind(rid).fetch_all(pool).await?;
    canvas_db::outcomes_rubrics_writes::sync_content_outcome_alignments(
        pool, "Assignment", asgn_id, "Course", state.context_id, state.root_account_id,
        &outcomes, state.now,
    ).await?;
    Ok(())
}

/// `AssignmentGroupImporter.add_groups_for_imported_assignments`: select the
/// group of every assignment (top-level, or nested in a topic or quiz) being
/// imported, and save the selection with the migration.
fn add_groups_for_imported_assignments(state: &mut ImportState, data: &V) {
    if !state.copy_ids_present {
        return;
    }
    state.copy_added.push(("assignment_groups".into(), None));
    let mut groups = Vec::new();
    for a in data.get("assignments").and_then(V::as_array).into_iter().flatten() {
        let mig = a.get("migration_id").and_then(V::as_str).unwrap_or_default();
        if let Some(g) = a.get("assignment_group_migration_id").and_then(V::as_str) {
            if state.import_object("assignments", mig) {
                groups.push(g.to_string());
            }
        }
    }
    let nested = [
        ("discussion_topics", data.get("discussion_topics")),
        ("quizzes", data.get("assessments").and_then(|a| a.get("assessments"))),
    ];
    for (key, objs) in nested {
        for o in objs.and_then(V::as_array).into_iter().flatten() {
            let mig = o.get("migration_id").and_then(V::as_str).unwrap_or_default();
            if let Some(g) = o
                .get("assignment")
                .and_then(|a| a.get("assignment_group_migration_id"))
                .and_then(V::as_str)
            {
                if state.import_object(key, mig) {
                    groups.push(g.to_string());
                }
            }
        }
    }
    for g in groups {
        if let Some(m) = state.copy_options.as_object_mut() {
            if let Some(bucket) = m
                .entry("assignment_groups".to_string())
                .or_insert_with(|| json!({}))
                .as_object_mut()
            {
                bucket.insert(g.clone(), json!(true));
            }
        }
        state.copy_added.push(("assignment_groups".into(), Some((g, R::Bool(true)))));
    }
}

async fn import_assignment_groups(
    pool: &PgPool,
    state: &mut ImportState,
    data: &V,
) -> Result<(), JobError> {
    add_groups_for_imported_assignments(state, data);
    let mut last_new_group = None;
    let ctx_code = format!("course_{}", state.context_id);
    for g in data
        .get("assignment_groups")
        .and_then(V::as_array)
        .into_iter()
        .flatten()
    {
        let Some(mig_id) = g.get("migration_id").and_then(V::as_str) else {
            continue;
        };
        if !state.import_object("assignment_groups", mig_id) {
            continue;
        }
        let title = g.get("title").and_then(V::as_str).unwrap_or("Assignments");
        let position = g.get("position").and_then(V::as_i64).map(|p| p as i32);
        let weight = g.get("group_weight").and_then(V::as_f64);
        let mut rules_str = String::new();
        for rule in g.get("rules").and_then(V::as_array).into_iter().flatten() {
            if let Some(dt) = rule.get("drop_type").and_then(V::as_str) {
                if matches!(dt, "drop_lowest" | "drop_highest") {
                    if let Some(cnt) = rule.get("drop_count").and_then(V::as_i64) {
                        rules_str.push_str(&format!("{dt}:{cnt}\n"));
                    }
                }
            }
        }
        // `generate_default_values`: `name.singularize`
        let default_name = canvas_web_core::routes::assignments::singularize_en(title);
        let existing: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM assignment_groups
             WHERE context_type='Course' AND context_id=$1 AND migration_id=$2 AND workflow_state<>'deleted'
             LIMIT 1",
        )
        .bind(state.context_id)
        .bind(mig_id)
        .fetch_optional(pool)
        .await?;
        let gid = if let Some(id) = existing {
            sqlx::query(
                "UPDATE assignment_groups
                 SET name=$2, position=COALESCE($3, position), group_weight=$4,
                     rules=NULLIF($5, ''), updated_at=$6, default_assignment_name=$7
                 WHERE id=$1",
            )
            .bind(id)
            .bind(title)
            .bind(position)
            .bind(weight)
            .bind(&rules_str)
            .bind(state.now)
            .bind(&default_name)
            .execute(pool)
            .await?;
            id
        } else {
            sqlx::query_scalar(
                "INSERT INTO assignment_groups
                 (context_type, context_id, context_code, root_account_id, name,
                  default_assignment_name, migration_id, position, group_weight, rules,
                  workflow_state, created_at, updated_at)
                 VALUES ('Course', $1, $2, $3, $4, $10, $5, $6, $7, NULLIF($8, ''),
                         'available', $9, $9) RETURNING id",
            )
            .bind(state.context_id)
            .bind(&ctx_code)
            .bind(state.root_account_id)
            .bind(title)
            .bind(mig_id)
            .bind(position)
            .bind(weight)
            .bind(&rules_str)
            .bind(state.now)
            .bind(&default_name)
            .fetch_one(pool)
            .await?
        };
        state.assignment_groups.insert(mig_id.to_string(), gid);
        if let Some(mctx) = state.master_ctx.as_mut() {
            mctx.ensure_child_tag(pool, "AssignmentGroup", gid, Some(mig_id), state.now)
                .await?;
        }
        // add_imported_item runs before the new group receives its
        // migration id. Unsaved groups therefore share a nil hash key.
        if existing.is_none() {
            if let Some(previous) = last_new_group.replace(gid)
                && let Some(ids) = state.imported_assets.get_mut("AssignmentGroup")
                && let Some(slot) = ids.iter_mut().find(|id| **id == previous)
            {
                *slot = gid;
            }
        }
        state.record_imported("AssignmentGroup", gid);
    }
    Ok(())
}

async fn ensure_default_assignment_group(pool: &PgPool, state: &mut ImportState) -> Result<i64, JobError> {
    if let Some(&gid) = state.assignment_groups.values().next() {
        return Ok(gid);
    }
    if let Some(id) = sqlx::query_scalar::<_, i64>(
        "SELECT id FROM assignment_groups
         WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'
         ORDER BY position NULLS LAST, id LIMIT 1",
    )
    .bind(state.context_id)
    .fetch_optional(pool)
    .await?
    {
        return Ok(id);
    }
    Ok(sqlx::query_scalar(
        "INSERT INTO assignment_groups
         (context_type, context_id, context_code, root_account_id, name,
          default_assignment_name, position, workflow_state, created_at, updated_at)
         VALUES ('Course', $1, $2, $3, 'Imported Assignments', 'Imported Assignment', 1, 'available', $4, $4)
         RETURNING id",
    )
    .bind(state.context_id)
    .bind(format!("course_{}", state.context_id))
    .bind(state.root_account_id)
    .bind(state.now)
    .fetch_one(pool)
    .await?)
}

async fn import_external_feeds(
    pool: &PgPool,
    state: &mut ImportState,
    data: &V,
) -> Result<(), JobError> {
    for f in data
        .get("external_feeds")
        .and_then(V::as_array)
        .into_iter()
        .flatten()
    {
        let Some(mig_id) = f.get("migration_id").and_then(V::as_str) else {
            continue;
        };
        let Some(url) = f.get("url").and_then(V::as_str).filter(|s| !s.is_empty()) else {
            continue;
        };
        let title = f.get("title").and_then(V::as_str);
        // `infer_defaults`: an unknown verbosity becomes "full"
        let verbosity = f
            .get("verbosity")
            .and_then(V::as_str)
            .filter(|v| matches!(*v, "full" | "truncate" | "link_only"))
            .unwrap_or("full");
        // set only `unless hash[:header_match].blank?`
        let header_match = f.get("header_match").and_then(V::as_str).filter(|s| !s.trim().is_empty());
        let existing: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM external_feeds
             WHERE context_type='Course' AND context_id=$1 AND migration_id=$2 LIMIT 1",
        )
        .bind(state.context_id)
        .bind(mig_id)
        .fetch_optional(pool)
        .await?;
        let fid = if let Some(id) = existing {
            sqlx::query(
                "UPDATE external_feeds SET title=$2, url=$3, verbosity=$4, header_match=COALESCE($5, header_match),
                     consecutive_failures=COALESCE(consecutive_failures, 0), refresh_at=COALESCE(refresh_at, $6),
                     updated_at=$6 WHERE id=$1",
            )
            .bind(id)
            .bind(title)
            .bind(url)
            .bind(verbosity)
            .bind(header_match)
            .bind(state.now)
            .execute(pool)
            .await?;
            id
        } else {
            sqlx::query_scalar(
                "INSERT INTO external_feeds
                 (context_type, context_id, user_id, title, url, verbosity, header_match,
                  migration_id, consecutive_failures, refresh_at, created_at, updated_at)
                 VALUES ('Course', $1, $2, $3, $4, $5, $6, $7, 0, $8, $8, $8) RETURNING id",
            )
            .bind(state.context_id)
            .bind(None::<i64>)
            .bind(title)
            .bind(url)
            .bind(verbosity)
            .bind(header_match)
            .bind(mig_id)
            .bind(state.now)
            .fetch_one(pool)
            .await?
        };
        state.external_feeds.insert(mig_id.to_string(), fid);
        state.record_imported("ExternalFeed", fid);
    }
    Ok(())
}

async fn import_grading_standards(
    pool: &PgPool,
    state: &mut ImportState,
    data: &V,
) -> Result<(), JobError> {
    let ctx_code = format!("course_{}", state.context_id);
    for gs in data
        .get("grading_standards")
        .and_then(V::as_array)
        .into_iter()
        .flatten()
    {
        let Some(mig_id) = gs.get("migration_id").and_then(V::as_str) else {
            continue;
        };
        let title = gs
            .get("title")
            .and_then(V::as_str)
            .unwrap_or("Grading Standard");
        let src_version = gs
            .get("version")
            .and_then(V::as_str)
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(1);
        // `item.data = GradingStandard.upgrade_data(JSON.parse(data), version)`;
        // a parse failure is rescued and leaves data unset.
        let data_yaml = gs
            .get("data")
            .and_then(V::as_str)
            .and_then(|d| grading_standard_data_yaml(d, src_version));
        let (data_str, version) = match &data_yaml {
            Some(y) => (Some(y.as_str()), Some(2)),
            None => (None, None),
        };
        let points_based = gs.get("points_based").and_then(V::as_bool).unwrap_or(false);
        let scaling = gs
            .get("scaling_factor")
            .and_then(V::as_str)
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(1.0);
        let existing: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM grading_standards
             WHERE context_type='Course' AND context_id=$1 AND migration_id=$2 AND workflow_state<>'deleted'
             LIMIT 1",
        )
        .bind(state.context_id)
        .bind(mig_id)
        .fetch_optional(pool)
        .await?;
        let gsid = if let Some(id) = existing {
            sqlx::query(
                "UPDATE grading_standards
                 SET title=$2, data=COALESCE($3, data), version=COALESCE($4, version), points_based=$5, scaling_factor=$6, updated_at=$7
                 WHERE id=$1",
            )
            .bind(id)
            .bind(title)
            .bind(data_str)
            .bind(version)
            .bind(points_based)
            .bind(scaling)
            .bind(state.now)
            .execute(pool)
            .await?;
            id
        } else {
            sqlx::query_scalar(
                "INSERT INTO grading_standards
                 (context_type, context_id, context_code, user_id, title, data, version,
                  points_based, scaling_factor, workflow_state, migration_id, root_account_id,
                  created_at, updated_at, usage_count)
                 VALUES ('Course', $1, $2, $3, $4, $5, $6, $7, $8, 'active', $9, $10, $11, $11, 0)
                 RETURNING id",
            )
            .bind(state.context_id)
            .bind(&ctx_code)
            .bind(None::<i64>)
            .bind(title)
            .bind(data_str)
            .bind(version)
            .bind(points_based)
            .bind(scaling)
            .bind(mig_id)
            .bind(state.root_account_id)
            .bind(state.now)
            .fetch_one(pool)
            .await?
        };
        state.grading_standards.insert(mig_id.to_string(), gsid);
        state.record_imported("GradingStandard", gsid);
    }
    Ok(())
}

/// `GradingStandard.upgrade_data` to version 2, then `data=` rounds each
/// bound to 4 places; serialized as YAML.
fn grading_standard_data_yaml(json: &str, version: i32) -> Option<String> {
    use canvas_core::yaml::Value as Y;
    let rows: Vec<(String, V)> = serde_json::from_str::<Vec<(String, V)>>(json).ok()?;
    let mut rows: Vec<(String, Y)> = rows
        .into_iter()
        .map(|(n, v)| {
            let y = match v.as_i64() {
                Some(i) if !v.is_f64() => Y::Int(i),
                _ => Y::Float(v.as_f64().unwrap_or(0.0)),
            };
            (n, y)
        })
        .collect();
    let num = |y: &Y| match y {
        Y::Int(i) => *i as f64,
        Y::Float(f) => *f,
        _ => 0.0,
    };
    match version {
        2 => {}
        1 if !rows.is_empty() => {
            for i in 0..rows.len() - 1 {
                rows[i].1 = Y::Float(num(&rows[i + 1].1) + 0.01);
            }
            let last = rows.len() - 1;
            rows[last].1 = Y::Int(0);
        }
        1 => {}
        _ => return None,
    }
    let out = rows
        .into_iter()
        .map(|(n, y)| {
            let y = match y {
                Y::Float(f) => Y::Float((f * 10000.0).round() / 10000.0),
                other => other,
            };
            Y::Array(vec![Y::Str(n), y])
        })
        .collect();
    Some(canvas_core::yaml::encode(&Y::Array(out)))
}

mod tools;
use tools::{import_external_tools, import_lti_context_controls};

async fn import_quizzes(pool: &PgPool, state: &mut ImportState, data: &V) -> Result<(), JobError> {
    let Some(list) = data
        .get("assessments")
        .and_then(|a| a.get("assessments"))
        .and_then(V::as_array)
        .filter(|arr| !arr.is_empty())
    else {
        return Ok(());
    };
    let default_ag_id = ensure_default_assignment_group(pool, state).await?;

    for q in list {
        let Some(mig_id) = q.get("migration_id").and_then(V::as_str) else {
            continue;
        };
        if !state.import_object("quizzes", mig_id) && !state.import_object("assessments", mig_id) {
            continue;
        }
        let title = q
            .get("title")
            .or_else(|| q.get("quiz_name"))
            .and_then(V::as_str)
            .unwrap_or("Unnamed Quiz");
        let desc = q.get("description").and_then(V::as_str).map(sanitize_html);
        let desc = desc.as_deref();
        let quiz_type = q
            .get("quiz_type")
            .and_then(V::as_str)
            .unwrap_or("assignment");
        let scoring_policy = q
            .get("scoring_policy")
            .and_then(V::as_str)
            .unwrap_or("keep_highest");
        let available = q.get("available").and_then(V::as_bool).unwrap_or(false);
        let wf = if available { "available" } else { "unpublished" };
        let ag_id = q
            .get("assignment_group_migration_id")
            .and_then(V::as_str)
            .and_then(|m| state.assignment_groups.get(m).copied())
            .unwrap_or(default_ag_id);
        let due_at = state.shift(migration_time(q.get("due_at")));
        let lock_at = state.shift(migration_time(q.get("lock_at")));
        let unlock_at = state.shift(migration_time(q.get("unlock_at")));
        let show_at = state.shift(migration_time(q.get("show_correct_answers_at")));
        let hide_at = state.shift(migration_time(q.get("hide_correct_answers_at")));
        let time_limit = q.get("time_limit").and_then(V::as_i64).map(|v| v as i32);
        let allowed_attempts = q
            .get("allowed_attempts")
            .and_then(V::as_i64)
            .map(|v| v as i32)
            .unwrap_or(1);
        let pts = q.get("points_possible").and_then(V::as_f64);

        let existing: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM quizzes
             WHERE context_type='Course' AND context_id=$1 AND migration_id=$2 AND workflow_state<>'deleted'
             LIMIT 1",
        )
        .bind(state.context_id)
        .bind(mig_id)
        .fetch_optional(pool)
        .await?;

        let quiz_id = if let Some(id) = existing {
            let mut u_title = title.to_string();
            let mut u_desc = desc.map(str::to_string);
            let mut u_pts = pts;
            let mut u_wf = wf.to_string();
            let mut u_quiz_type = quiz_type.to_string();
            let mut u_scoring = scoring_policy.to_string();
            let mut u_time_limit = time_limit;
            let mut u_allowed_attempts = allowed_attempts;
            let mut u_shuffle = q.get("shuffle_answers").and_then(V::as_bool).unwrap_or(false);
            let mut u_show_correct = q.get("show_correct_answers").and_then(V::as_bool).unwrap_or(true);
            let mut u_due_at = due_at;
            let mut u_lock_at = lock_at;
            let mut u_unlock_at = unlock_at;
            let mut u_show_at = show_at;
            let mut u_hide_at = hide_at;
            let mut u_access_code = q.get("access_code").and_then(V::as_str).map(str::to_string);
            let mut u_ip_filter = q.get("ip_filter").and_then(V::as_str).map(str::to_string);
            let mut u_hide_results = q.get("hide_results").and_then(V::as_str).map(str::to_string);
            let mut u_ag_id = ag_id;
            let mut u_one_q = q.get("one_question_at_a_time").and_then(V::as_bool).unwrap_or(false);
            let mut u_cant_back = q.get("cant_go_back").and_then(V::as_bool).unwrap_or(false);

            if let Some(mctx) = state.master_ctx.as_mut() {
                use sqlx::Row as _;
                let cur = sqlx::query(
                    "SELECT title, description, points_possible, workflow_state, quiz_type,
                            scoring_policy, time_limit, allowed_attempts, shuffle_answers,
                            show_correct_answers, due_at, lock_at, unlock_at,
                            show_correct_answers_at, hide_correct_answers_at, access_code,
                            ip_filter, hide_results, assignment_group_id,
                            one_question_at_a_time, cant_go_back
                     FROM quizzes WHERE id = $1",
                )
                .bind(id)
                .fetch_one(pool)
                .await?;
                let c_title: Option<String> = cur.get("title");
                let c_desc: Option<String> = cur.get("description");
                let c_pts: Option<f64> = cur.get("points_possible");
                let c_wf: String = cur.get("workflow_state");
                let c_qt: Option<String> = cur.get("quiz_type");
                let c_sp: Option<String> = cur.get("scoring_policy");
                let c_tl: Option<i32> = cur.get("time_limit");
                let c_aa: Option<i32> = cur.get("allowed_attempts");
                let c_sh: Option<bool> = cur.get("shuffle_answers");
                let c_sc: Option<bool> = cur.get("show_correct_answers");
                let c_due: Option<NaiveDateTime> = cur.get("due_at");
                let c_lock: Option<NaiveDateTime> = cur.get("lock_at");
                let c_unlock: Option<NaiveDateTime> = cur.get("unlock_at");
                let c_show_at: Option<NaiveDateTime> = cur.get("show_correct_answers_at");
                let c_hide_at: Option<NaiveDateTime> = cur.get("hide_correct_answers_at");
                let c_ac: Option<String> = cur.get("access_code");
                let c_ip: Option<String> = cur.get("ip_filter");
                let c_hr: Option<String> = cur.get("hide_results");
                let c_ag: Option<i64> = cur.get("assignment_group_id");
                let c_oq: Option<bool> = cur.get("one_question_at_a_time");
                let c_cb: Option<bool> = cur.get("cant_go_back");

                let mut changed = Vec::new();
                if c_title.as_deref() != Some(u_title.as_str()) { changed.push("title"); }
                if c_desc.as_deref() != u_desc.as_deref() { changed.push("description"); }
                if c_pts != u_pts { changed.push("points_possible"); }
                if c_wf != u_wf { changed.push("workflow_state"); }
                if c_qt.as_deref() != Some(u_quiz_type.as_str()) { changed.push("quiz_type"); }
                if c_sp.as_deref() != Some(u_scoring.as_str()) { changed.push("scoring_policy"); }
                if c_tl != u_time_limit { changed.push("time_limit"); }
                if c_aa != Some(u_allowed_attempts) { changed.push("allowed_attempts"); }
                if c_sh != Some(u_shuffle) { changed.push("shuffle_answers"); }
                if c_sc != Some(u_show_correct) { changed.push("show_correct_answers"); }
                if c_due != u_due_at { changed.push("due_at"); }
                if c_lock != u_lock_at { changed.push("lock_at"); }
                if c_unlock != u_unlock_at { changed.push("unlock_at"); }
                if c_show_at != u_show_at { changed.push("show_correct_answers_at"); }
                if c_hide_at != u_hide_at { changed.push("hide_correct_answers_at"); }
                if c_ac != u_access_code { changed.push("access_code"); }
                if c_ip != u_ip_filter { changed.push("ip_filter"); }
                if c_hr != u_hide_results { changed.push("hide_results"); }
                if c_ag != Some(u_ag_id) { changed.push("assignment_group_id"); }
                if c_oq != Some(u_one_q) { changed.push("one_question_at_a_time"); }
                if c_cb != Some(u_cant_back) { changed.push("cant_go_back"); }

                let prot = mctx
                    .protected_columns_on_update(
                        pool,
                        canvas_db::master_courses::RestrictedModel::Quiz,
                        "Quizzes::Quiz",
                        id,
                        mig_id,
                        &changed,
                        false,
                        state.now,
                    )
                    .await?;
                if prot.contains("title") { u_title = c_title.unwrap_or_default(); }
                if prot.contains("description") { u_desc = c_desc; }
                if prot.contains("points_possible") { u_pts = c_pts; }
                if prot.contains("workflow_state") { u_wf = c_wf; }
                if prot.contains("quiz_type") { u_quiz_type = c_qt.unwrap_or(u_quiz_type); }
                if prot.contains("scoring_policy") { u_scoring = c_sp.unwrap_or(u_scoring); }
                if prot.contains("time_limit") { u_time_limit = c_tl; }
                if prot.contains("allowed_attempts") { u_allowed_attempts = c_aa.unwrap_or(u_allowed_attempts); }
                if prot.contains("shuffle_answers") { u_shuffle = c_sh.unwrap_or(u_shuffle); }
                if prot.contains("show_correct_answers") { u_show_correct = c_sc.unwrap_or(u_show_correct); }
                if prot.contains("due_at") { u_due_at = c_due; }
                if prot.contains("lock_at") { u_lock_at = c_lock; }
                if prot.contains("unlock_at") { u_unlock_at = c_unlock; }
                if prot.contains("show_correct_answers_at") { u_show_at = c_show_at; }
                if prot.contains("hide_correct_answers_at") { u_hide_at = c_hide_at; }
                if prot.contains("access_code") { u_access_code = c_ac; }
                if prot.contains("ip_filter") { u_ip_filter = c_ip; }
                if prot.contains("hide_results") { u_hide_results = c_hr; }
                if prot.contains("assignment_group_id") { u_ag_id = c_ag.unwrap_or(u_ag_id); }
                if prot.contains("one_question_at_a_time") { u_one_q = c_oq.unwrap_or(u_one_q); }
                if prot.contains("cant_go_back") { u_cant_back = c_cb.unwrap_or(u_cant_back); }
            }

            sqlx::query(
                "UPDATE quizzes
                 SET title=$2, description=$3, points_possible=$4, workflow_state=$5,
                     quiz_type=$6, scoring_policy=$7, time_limit=$8, allowed_attempts=$9,
                     shuffle_answers=$10, show_correct_answers=$11, due_at=$12, lock_at=$13,
                     unlock_at=$14, show_correct_answers_at=$15, hide_correct_answers_at=$16,
                     access_code=$17, ip_filter=$18, hide_results=$19, assignment_group_id=$20,
                     one_question_at_a_time=$21, cant_go_back=$22, updated_at=$23
                 WHERE id=$1",
            )
            .bind(id)
            .bind(&u_title)
            .bind(u_desc.as_deref())
            .bind(u_pts)
            .bind(&u_wf)
            .bind(&u_quiz_type)
            .bind(&u_scoring)
            .bind(u_time_limit)
            .bind(u_allowed_attempts)
            .bind(u_shuffle)
            .bind(u_show_correct)
            .bind(u_due_at)
            .bind(u_lock_at)
            .bind(u_unlock_at)
            .bind(u_show_at)
            .bind(u_hide_at)
            .bind(u_access_code.as_deref())
            .bind(u_ip_filter.as_deref())
            .bind(u_hide_results.as_deref())
            .bind(u_ag_id)
            .bind(u_one_q)
            .bind(u_cant_back)
            .bind(state.now)
            .execute(pool)
            .await?;
            id
        } else {
            let new_qid: i64 = sqlx::query_scalar(
                "INSERT INTO quizzes
                 (title, description, points_possible, context_type, context_id, workflow_state,
                  shuffle_answers, show_correct_answers, time_limit, allowed_attempts,
                  scoring_policy, quiz_type, due_at, lock_at, unlock_at,
                  show_correct_answers_at, hide_correct_answers_at, access_code, ip_filter,
                  hide_results, assignment_group_id, one_question_at_a_time, cant_go_back,
                  migration_id, root_account_id, created_at, updated_at)
                 VALUES ($1, $2, $3, 'Course', $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14,
                         $15, $16, $17, $18, $19, $20, $21, $22, $23, $24, $25, $25)
                 RETURNING id",
            )
            .bind(title)
            .bind(desc)
            .bind(pts)
            .bind(state.context_id)
            .bind(wf)
            .bind(q.get("shuffle_answers").and_then(V::as_bool).unwrap_or(false))
            .bind(q.get("show_correct_answers").and_then(V::as_bool).unwrap_or(true))
            .bind(time_limit)
            .bind(allowed_attempts)
            .bind(scoring_policy)
            .bind(quiz_type)
            .bind(due_at)
            .bind(lock_at)
            .bind(unlock_at)
            .bind(show_at)
            .bind(hide_at)
            .bind(q.get("access_code").and_then(V::as_str))
            .bind(q.get("ip_filter").and_then(V::as_str))
            .bind(q.get("hide_results").and_then(V::as_str))
            .bind(ag_id)
            .bind(q.get("one_question_at_a_time").and_then(V::as_bool).unwrap_or(false))
            .bind(q.get("cant_go_back").and_then(V::as_bool).unwrap_or(false))
            .bind(mig_id)
            .bind(state.root_account_id)
            .bind(state.now)
            .fetch_one(pool)
            .await?;
            if let Some(mctx) = state.master_ctx.as_mut() {
                mctx.ensure_child_tag(pool, "Quizzes::Quiz", new_qid, Some(mig_id), state.now)
                    .await?;
            }
            new_qid
        };

        // Import quiz questions & quiz groups
        let mut q_count = 0i32;
        let mut total_pts = 0.0f64;
        for (idx, item) in q
            .get("questions")
            .and_then(V::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            let qtype = item.get("question_type").and_then(V::as_str).unwrap_or_default();
            if qtype == "question_group" {
                let gmig = item.get("migration_id").and_then(V::as_str).unwrap_or("");
                let gname = item.get("name").and_then(V::as_str).unwrap_or("Question Group");
                let pick = item.get("pick_count").and_then(V::as_i64).unwrap_or(1) as i32;
                let qpts = item.get("question_points").and_then(V::as_f64).unwrap_or(1.0);
                let bank_id = item
                    .get("question_bank_migration_id")
                    .and_then(V::as_str)
                    .and_then(|bm| state.question_banks.get(bm).copied());
                let qgid: i64 = sqlx::query_scalar(
                    "INSERT INTO quiz_groups
                     (quiz_id, name, pick_count, question_points, position, migration_id,
                      assessment_question_bank_id, root_account_id, created_at, updated_at)
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $9) RETURNING id",
                )
                .bind(quiz_id)
                .bind(gname)
                .bind(pick)
                .bind(qpts)
                .bind((idx + 1) as i32)
                .bind(gmig)
                .bind(bank_id)
                .bind(state.root_account_id)
                .bind(state.now)
                .fetch_one(pool)
                .await?;
                q_count += pick;
                total_pts += (pick as f64) * qpts;
                for (gidx, gq) in item
                    .get("questions")
                    .and_then(V::as_array)
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    let qmig = gq.get("migration_id").and_then(V::as_str).unwrap_or("");
                    let gq_type = gq.get("question_type").and_then(V::as_str).unwrap_or("");
                    let aq_id = state.assessment_questions.get(qmig).copied();
                    let gq_val = if gq_type == "question_reference" {
                        data.get("assessment_questions")
                            .and_then(|aq| aq.get("assessment_questions"))
                            .and_then(V::as_array)
                            .and_then(|arr| {
                                arr.iter()
                                    .find(|x| x.get("migration_id").and_then(V::as_str) == Some(qmig))
                            })
                            .unwrap_or(gq)
                    } else {
                        gq
                    };
                    let qdata = encode_ruby(&json_to_ruby(gq_val));
                    sqlx::query(
                        "INSERT INTO quiz_questions
                         (quiz_id, quiz_group_id, assessment_question_id, question_data,
                          position, migration_id, workflow_state, root_account_id, created_at, updated_at)
                         VALUES ($1, $2, $3, $4, $5, $6, 'active', $7, $8, $8)",
                    )
                    .bind(quiz_id)
                    .bind(qgid)
                    .bind(aq_id)
                    .bind(&qdata)
                    .bind((gidx + 1) as i32)
                    .bind(qmig)
                    .bind(state.root_account_id)
                    .bind(state.now)
                    .execute(pool)
                    .await?;
                }
            } else {
                let qmig = item.get("migration_id").and_then(V::as_str).unwrap_or("");
                let aq_id = state.assessment_questions.get(qmig).copied();
                let qdata_val = if qtype == "question_reference" {
                    // Resolve from assessment_questions if present
                    data.get("assessment_questions")
                        .and_then(|aq| aq.get("assessment_questions"))
                        .and_then(V::as_array)
                        .and_then(|arr| {
                            arr.iter()
                                .find(|x| x.get("migration_id").and_then(V::as_str) == Some(qmig))
                        })
                        .unwrap_or(item)
                } else {
                    item
                };
                let qpts = qdata_val
                    .get("points_possible")
                    .and_then(V::as_f64)
                    .unwrap_or(0.0);
                let qdata = encode_ruby(&json_to_ruby(qdata_val));
                sqlx::query(
                    "INSERT INTO quiz_questions
                     (quiz_id, assessment_question_id, question_data, position, migration_id,
                      workflow_state, root_account_id, created_at, updated_at)
                     VALUES ($1, $2, $3, $4, $5, 'active', $6, $7, $7)",
                )
                .bind(quiz_id)
                .bind(aq_id)
                .bind(&qdata)
                .bind((idx + 1) as i32)
                .bind(qmig)
                .bind(state.root_account_id)
                .bind(state.now)
                .execute(pool)
                .await?;
                q_count += 1;
                total_pts += qpts;
            }
        }
        sqlx::query(
            "UPDATE quizzes
             SET question_count=$2, points_possible=COALESCE(points_possible, $3), updated_at=$4
             WHERE id=$1",
        )
        .bind(quiz_id)
        .bind(q_count)
        .bind(total_pts)
        .bind(state.now)
        .execute(pool)
        .await?;

        // Create backing Assignment for graded quizzes matching `Importers::QuizImporter` (lines 249, 301):
        // always when `q["assignment"]` is embedded; otherwise only for non-Canvas imports when
        // `quiz_type == "assignment"` and no top-level quiz assignment or `assignment_migration_id` exists.
        let has_top_level_quiz_asgn = data
            .get("assignments")
            .and_then(V::as_array)
            .is_some_and(|arr| {
                arr.iter()
                    .any(|a| a.get("quiz_migration_id").and_then(V::as_str) == Some(mig_id))
            });
        let has_embedded_asgn = q.get("assignment").is_some_and(V::is_object);
        let has_asgn_mig_ref = q
            .get("assignment_migration_id")
            .and_then(V::as_str)
            .is_some_and(|s| !s.is_empty());
        if has_embedded_asgn
            || (quiz_type == "assignment"
                && !has_top_level_quiz_asgn
                && !state.canvas_import
                && !has_asgn_mig_ref)
        {
            let qa = q.get("assignment");
            let a_title = qa
                .and_then(|a| a.get("title"))
                .and_then(V::as_str)
                .unwrap_or(title);
            let a_desc = qa
                .and_then(|a| a.get("description"))
                .and_then(V::as_str)
                .or(desc);
            let a_pts = qa
                .and_then(|a| a.get("points_possible"))
                .and_then(V::as_f64)
                .or(pts)
                .unwrap_or(total_pts);
            let a_wf = if available { "published" } else { "unpublished" };
            let a_ag_id = qa
                .and_then(|a| a.get("assignment_group_migration_id"))
                .and_then(V::as_str)
                .and_then(|m| state.assignment_groups.get(m).copied())
                .unwrap_or(ag_id);
            let a_mig = qa.and_then(|a| a.get("migration_id")).and_then(V::as_str);
            let existing_aid: Option<i64> = sqlx::query_scalar(
                "SELECT assignment_id FROM quizzes WHERE id=$1",
            )
            .bind(quiz_id)
            .fetch_one(pool)
            .await?;
            let asgn_id = if let Some(aid) = existing_aid {
                sqlx::query(
                    "UPDATE assignments
                     SET title=$2, description=$3, points_possible=$4, workflow_state=$5,
                         assignment_group_id=$6, updated_at=$7
                     WHERE id=$1",
                )
                .bind(aid)
                .bind(a_title)
                .bind(a_desc)
                .bind(a_pts)
                .bind(a_wf)
                .bind(a_ag_id)
                .bind(state.now)
                .execute(pool)
                .await?;
                aid
            } else {
            let uuid = canvas_web_core::routes::assignments::random_uuid_v4()
                    .map_err(|e| JobError::new(e.0))?;
                let mut tx = pool.begin().await?;
                let created_id = assignments_store::create_assignment_in(
                    &mut tx,
                    &assignments_store::NewAssignmentRow {
                        course_id: state.context_id,
                        root_account_id: Some(state.root_account_id),
                        assignment_group_id: a_ag_id,
                        title: a_title,
                        description: a_desc,
                        position: None,
                        points_possible: Some(a_pts),
                        grading_type: "points",
                        grading_standard_id: None,
                        submission_types: "online_quiz",
                        workflow_state: a_wf,
                        due_at: due_at.map(Into::into),
                        unlock_at: unlock_at.map(Into::into),
                        lock_at: lock_at.map(Into::into),
                        // `infer_all_day` (UTC)
                        all_day: canvas_web_core::routes::assignments::all_day_interpretation(due_at, None, false, None).0,
                        all_day_date: due_at.map(|d| d.date().into()),
                        only_visible_to_overrides: false,
                        omit_from_final_grade: false,
                        hide_in_gradebook: false,
                        post_to_sis: false,
                        peer_reviews: false,
                        automatic_peer_reviews: false,
                        peer_review_count: 0,
                        peer_reviews_due_at: None,
                        intra_group_peer_reviews: false,
                        anonymous_peer_reviews: false,
                        group_category_id: None,
                        grade_group_students_individually: false,
                        allowed_attempts: None,
                        allowed_extensions: None,
                        important_dates: false,
                        sis_source_id: None,
                        integration_id: None,
                        integration_data: None,
                        lti_context_id: &uuid,
                        time_zone_edited: None,
                        muted: true,
                        now: state.now,
                    },
                )
                .await?;
                if let Some(m) = a_mig {
                    sqlx::query("UPDATE assignments SET migration_id=$2 WHERE id=$1")
                        .bind(created_id)
                        .bind(m)
                        .execute(&mut *tx)
                        .await?;
                }
                sqlx::query("UPDATE quizzes SET assignment_id=$2, updated_at=$3 WHERE id=$1")
                    .bind(quiz_id)
                    .bind(created_id)
                    .bind(state.now)
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await?;
                created_id
            };
            if let Some(a) = qa {
                mastery_paths::overrides(pool, state, a, Owner::Assignment(asgn_id)).await?;
            }
            state.record_imported("Assignment", asgn_id);
        }
        mastery_paths::overrides(pool, state, q, Owner::Quiz(quiz_id)).await?;

        if let Some(d) = desc {
            state.html_targets.push(HtmlTarget {
                table: "quizzes",
                column: "description",
                id: quiz_id,
                html: d.to_string(),
                context_type: "Quizzes::Quiz",
            });
        }
        state.quizzes.insert(mig_id.to_string(), quiz_id);
        state.asset_meta.insert(
            ("Quizzes::Quiz", quiz_id),
            (title.to_string(), if available { "active".into() } else { "unpublished".into() }),
        );
        state.record_imported("Quizzes::Quiz", quiz_id);
    }
    Ok(())
}

mod discussions;

async fn import_discussions_and_announcements(
    pool: &PgPool,
    state: &mut ImportState,
    data: &V,
) -> Result<(), JobError> {
    let ctx_code = format!("course_{}", state.context_id);
    // `process_announcements_migration` runs before the topics
    for (is_ann, key) in [(true, "announcements"), (false, "discussion_topics")] {
        for t in data
            .get(key)
            .and_then(V::as_array)
            .into_iter()
            .flatten()
        {
            let Some(mig_id) = t.get("migration_id").and_then(V::as_str) else {
                continue;
            };
            if !state.import_object(key, mig_id) {
                continue;
            }
            let title = t.get("title").and_then(V::as_str).unwrap_or("Topic");
            // `options.message`: description, else text, each only if present
            let present = |k: &str| t.get(k).and_then(V::as_str).filter(|s| !s.trim().is_empty());
            let msg_present = present("description").or_else(|| present("text")).is_some();
            let message = sanitize_html(present("description").or_else(|| present("text")).unwrap_or_default());
            let message = message.as_str();
            let topic_type = if is_ann { Some("Announcement") } else { None };
            let wf = t
                .get("workflow_state")
                .and_then(V::as_str)
                .unwrap_or("active");
            let discussion_type = t
                .get("discussion_type")
                .and_then(V::as_str)
                .unwrap_or("side_comment");
            let delayed_post_at = state.shift(migration_time(t.get("delayed_post_at")));
            let lock_at = state.shift(migration_time(t.get("lock_at")));
            let todo_date = state.shift(migration_time(t.get("todo_date")));
            // `initialize_last_reply_at` skips `saved_by :migration`
            let posted_at = migration_time(t.get("posted_at"));
            let att_id = t
                .get("attachment_migration_id")
                .and_then(V::as_str)
                .and_then(|m| state.attachments.get(m).copied());
            let feed_id = t
                .get("external_feed_migration_id")
                .and_then(V::as_str)
                .and_then(|m| state.external_feeds.get(m).copied());

            let existing: Option<(i64, Option<i64>, Option<String>, Option<String>, String)> = sqlx::query_as(
                "SELECT id, assignment_id, title, message, workflow_state FROM discussion_topics
                 WHERE context_type='Course' AND context_id=$1 AND migration_id=$2 AND workflow_state<>'deleted'
                 LIMIT 1",
            )
            .bind(state.context_id)
            .bind(mig_id)
            .fetch_optional(pool)
            .await?;

            let pinned_in = t.get("pinned").and_then(V::as_bool).unwrap_or(false);
            let req_init_in = t.get("require_initial_post").and_then(V::as_bool).unwrap_or(false);
            let allow_rating_in = t.get("allow_rating").and_then(V::as_bool).unwrap_or(false);
            let only_graders_in = t.get("only_graders_can_rate").and_then(V::as_bool).unwrap_or(false);
            let sort_by_rating_in = t.get("sort_by_rating").and_then(V::as_bool).unwrap_or(false);
            // Importers::DiscussionTopicImporter: locked only applies to announcements
            let locked_given = is_ann && t.get("locked").and_then(V::as_bool).is_some();
            let locked_in = locked_given && t.get("locked").and_then(V::as_bool).unwrap_or(false);
            let sort_order = match t.get("sort_order").and_then(V::as_str) {
                Some(s @ ("asc" | "desc")) => s,
                _ => "desc",
            };
            let sort_order_locked = t.get("sort_order_locked").and_then(V::as_bool).unwrap_or(false);
            let expanded = t.get("expanded").and_then(V::as_bool).unwrap_or(false);
            let expanded_locked = t.get("expanded_locked").and_then(V::as_bool).unwrap_or(false);
            let reply_req_in = t.get("reply_to_entry_required_count").and_then(V::as_i64).map(|v| v as i32).unwrap_or(0);

            let mut final_msg = message.to_string();
            let mut final_title = title.to_string();
            let mut final_wf = wf.to_string();
            let (tid, existing_asgn_id) = if let Some((id, ex_asgn, ..)) = existing.as_ref() {
                let (id, ex_asgn) = (*id, *ex_asgn);
                let mut u_dt = discussion_type.to_string();
                let mut u_pinned = pinned_in;
                let mut u_req_init = req_init_in;
                let mut u_allow_rating = allow_rating_in;
                let mut u_only_graders = only_graders_in;
                let mut u_sort_by_rating = sort_by_rating_in;
                let mut u_locked = locked_in;
                let mut u_delayed_post = delayed_post_at;
                let mut u_lock_at = lock_at;

                if let Some(mctx) = state.master_ctx.as_mut() {
                    use sqlx::Row as _;
                    let cur = sqlx::query(
                        "SELECT title, message, workflow_state, discussion_type, pinned,
                                require_initial_post, allow_rating, only_graders_can_rate,
                                sort_by_rating, locked, delayed_post_at, lock_at
                         FROM discussion_topics WHERE id = $1",
                    )
                    .bind(id)
                    .fetch_one(pool)
                    .await?;
                    let c_title: Option<String> = cur.get("title");
                    let c_msg: Option<String> = cur.get("message");
                    let c_wf: String = cur.get("workflow_state");
                    let c_dt: Option<String> = cur.get("discussion_type");
                    let c_pinned: Option<bool> = cur.get("pinned");
                    let c_req: Option<bool> = cur.get("require_initial_post");
                    let c_ar: Option<bool> = cur.get("allow_rating");
                    let c_og: Option<bool> = cur.get("only_graders_can_rate");
                    let c_sr: Option<bool> = cur.get("sort_by_rating");
                    let c_lk: Option<bool> = cur.get("locked");
                    let c_dp: Option<NaiveDateTime> = cur.get("delayed_post_at");
                    let c_la: Option<NaiveDateTime> = cur.get("lock_at");

                    let mut changed = Vec::new();
                    if c_title.as_deref() != Some(final_title.as_str()) { changed.push("title"); }
                    if c_msg.as_deref().unwrap_or("") != final_msg.as_str() { changed.push("message"); }
                    if c_wf != final_wf { changed.push("workflow_state"); }
                    if c_dt.as_deref() != Some(u_dt.as_str()) { changed.push("discussion_type"); }
                    if c_pinned.unwrap_or(false) != u_pinned { changed.push("pinned"); }
                    if c_req.unwrap_or(false) != u_req_init { changed.push("require_initial_post"); }
                    if c_ar.unwrap_or(false) != u_allow_rating { changed.push("allow_rating"); }
                    if c_og.unwrap_or(false) != u_only_graders { changed.push("only_graders_can_rate"); }
                    if c_sr.unwrap_or(false) != u_sort_by_rating { changed.push("sort_by_rating"); }
                    if locked_given && c_lk.unwrap_or(false) != u_locked { changed.push("locked"); }
                    if c_dp != u_delayed_post { changed.push("delayed_post_at"); }
                    if c_la != u_lock_at { changed.push("lock_at"); }

                    let prot = mctx
                        .protected_columns_on_update(
                            pool,
                            canvas_db::master_courses::RestrictedModel::DiscussionTopic,
                            "DiscussionTopic",
                            id,
                            mig_id,
                            &changed,
                            false,
                            state.now,
                        )
                        .await?;
                    if prot.contains("title") { final_title = c_title.unwrap_or_default(); }
                    if prot.contains("message") { final_msg = c_msg.unwrap_or_default(); }
                    if prot.contains("workflow_state") { final_wf = c_wf; }
                    if prot.contains("discussion_type") { u_dt = c_dt.unwrap_or(u_dt); }
                    if prot.contains("pinned") { u_pinned = c_pinned.unwrap_or(false); }
                    if prot.contains("require_initial_post") { u_req_init = c_req.unwrap_or(false); }
                    if prot.contains("allow_rating") { u_allow_rating = c_ar.unwrap_or(false); }
                    if prot.contains("only_graders_can_rate") { u_only_graders = c_og.unwrap_or(false); }
                    if prot.contains("sort_by_rating") { u_sort_by_rating = c_sr.unwrap_or(false); }
                    if prot.contains("locked") { u_locked = c_lk.unwrap_or(false); }
                    if prot.contains("delayed_post_at") { u_delayed_post = c_dp; }
                    if prot.contains("lock_at") { u_lock_at = c_la; }
                }

                sqlx::query(
                    "UPDATE discussion_topics
                     SET title=$2, message=$3, workflow_state=$4, discussion_type=$5,
                         pinned=$6, require_initial_post=$7, allow_rating=$8,
                         only_graders_can_rate=$9, sort_by_rating=$10,
                         locked=CASE WHEN $19 THEN $11 ELSE locked END,
                         delayed_post_at=$12, lock_at=$13, todo_date=$14,
                         reply_to_entry_required_count=$15,
                         attachment_id=COALESCE($16, attachment_id),
                         external_feed_id=COALESCE($17, external_feed_id), updated_at=$18,
                         sort_order=$20, sort_order_locked=$21, expanded=$22, expanded_locked=$23
                     WHERE id=$1",
                )
                .bind(id)
                .bind(&final_title)
                .bind(&final_msg)
                .bind(&final_wf)
                .bind(&u_dt)
                .bind(u_pinned)
                .bind(u_req_init)
                .bind(u_allow_rating)
                .bind(u_only_graders)
                .bind(u_sort_by_rating)
                .bind(u_locked)
                .bind(u_delayed_post)
                .bind(u_lock_at)
                .bind(todo_date)
                .bind(reply_req_in)
                .bind(att_id)
                .bind(feed_id)
                .bind(state.now)
                .bind(locked_given)
                .bind(sort_order)
                .bind(sort_order_locked)
                .bind(expanded)
                .bind(expanded_locked)
                .execute(pool)
                .await?;
                (id, ex_asgn)
            } else {
                let new_tid: i64 = sqlx::query_scalar(
                    "INSERT INTO discussion_topics
                     (title, message, context_type, context_id, context_code, user_id,
                      type, workflow_state, discussion_type, pinned, require_initial_post,
                      allow_rating, only_graders_can_rate, sort_by_rating, locked,
                      reply_to_entry_required_count,
                      posted_at, delayed_post_at, lock_at, todo_date, position,
                      attachment_id, external_feed_id, migration_id, root_account_id,
                      created_at, updated_at,
                      sort_order, sort_order_locked, expanded, expanded_locked)
                     VALUES ($1, $2, 'Course', $3, $4, $5, $6, $7, $8, $9, $10,
                             $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21, $22, $23, $24, $25, $25,
                             $26, $27, $28, $29)
                     RETURNING id",
                )
                .bind(&final_title)
                .bind(msg_present.then_some(&final_msg))
                .bind(state.context_id)
                .bind(&ctx_code)
                .bind(None::<i64>) // the importer sets no user
                .bind(topic_type)
                .bind(&final_wf)
                .bind(discussion_type)
                .bind(pinned_in)
                .bind(req_init_in)
                .bind(allow_rating_in)
                .bind(only_graders_in)
                .bind(sort_by_rating_in)
                .bind(locked_in)
                .bind(reply_req_in)
                .bind(posted_at)
                .bind(delayed_post_at)
                .bind(lock_at)
                .bind(todo_date)
                .bind(t.get("position").and_then(V::as_i64).map(|v| v as i32))
                .bind(att_id)
                .bind(feed_id)
                .bind(mig_id)
                .bind(state.root_account_id)
                .bind(state.now)
                .bind(sort_order)
                .bind(sort_order_locked)
                .bind(expanded)
                .bind(expanded_locked)
                .fetch_one(pool)
                .await?;
                (new_tid, None)
            };

            // Create or update backing Assignment for graded discussions (`topic["assignment"]`)
            if let Some(da) = t.get("assignment").filter(|v| v.is_object()) {
                let default_ag_id = ensure_default_assignment_group(pool, state).await?;
                let mut a_ag_id = da
                    .get("assignment_group_migration_id")
                    .and_then(V::as_str)
                    .and_then(|m| state.assignment_groups.get(m).copied());
                if a_ag_id.is_none() {
                    if let Some(agm) = da.get("assignment_group_migration_id").and_then(V::as_str) {
                        a_ag_id = sqlx::query_scalar(
                            "SELECT id FROM assignment_groups
                             WHERE context_type='Course' AND context_id=$1 AND migration_id=$2
                               AND workflow_state<>'deleted' LIMIT 1",
                        )
                        .bind(state.context_id)
                        .bind(agm)
                        .fetch_optional(pool)
                        .await?;
                    }
                }
                let a_ag_id = a_ag_id.unwrap_or(default_ag_id);
                let a_title = da
                    .get("title")
                    .and_then(V::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&final_title);
                let a_pts = da.get("points_possible").and_then(V::as_f64);
                let a_gt = da
                    .get("grading_type")
                    .and_then(V::as_str)
                    .unwrap_or("points");
                let a_wf = match da.get("workflow_state").and_then(V::as_str) {
                    Some("active") | None => {
                        if final_wf == "unpublished" {
                            "unpublished"
                        } else {
                            "published"
                        }
                    }
                    Some(s) => s,
                };
                let sub_arr = da
                    .get("sub_assignments")
                    .and_then(V::as_array)
                    .filter(|a| !a.is_empty());
                let has_subs = sub_arr.is_some();
                let a_due = if has_subs {
                    None
                } else {
                    state.shift(migration_time(da.get("due_at")))
                };
                let a_unlock = state.shift(migration_time(da.get("unlock_at")));
                let a_lock = state.shift(migration_time(da.get("lock_at")));
                let a_mig = da.get("migration_id").and_then(V::as_str);
                // `AssignmentImporter` finds the assignment by migration_id
                // first, so two topics on one assignment share it
                let existing_asgn_id = match (existing_asgn_id, a_mig) {
                    (Some(id), _) => Some(id),
                    (None, Some(m)) => sqlx::query_scalar(
                        "SELECT id FROM assignments
                         WHERE context_type='Course' AND context_id=$1 AND migration_id=$2
                         ORDER BY id LIMIT 1",
                    )
                    .bind(state.context_id)
                    .bind(m)
                    .fetch_optional(pool)
                    .await?,
                    (None, None) => None,
                };

                let position = da.get("position").and_then(V::as_i64).and_then(|p| i32::try_from(p).ok());
                let parent_aid = if let Some(eid) = existing_asgn_id {
                    // AssignmentImporter saves its own description before the
                    // linked topic synchronizes the message on its final save.
                    let reset = sqlx::query(
                        "UPDATE assignments SET description='' WHERE id=$1 AND description IS DISTINCT FROM ''",
                    )
                    .bind(eid)
                    .execute(pool)
                    .await?;
                    if reset.rows_affected() > 0 {
                        discussions::version_changes(pool, state, eid, &[
                            "title", "migration_id", "description", "submission_types", "grading_type",
                            "points_possible", "assignment_group_id", "due_at", "workflow_state",
                            "only_visible_to_overrides", "moderated_grading", "anonymous_grading",
                            "final_grader_id", "grader_count", "grader_names_visible_to_final_grader",
                            "grader_comments_visible_to_graders", "graders_anonymous_to_graders",
                            "group_category_id", "turnitin_enabled", "vericite_enabled", "lti_context_id",
                            "peer_review_count", "peer_reviews", "context_type",
                        ]).await?;
                    }
                    sqlx::query(
                        "UPDATE assignments
                         SET title=$2, assignment_group_id=$3, points_possible=$4, grading_type=$5,
                             workflow_state=$6, due_at=$7, unlock_at=$8, lock_at=$9,
                             has_sub_assignments=$10, updated_at=$11
                         WHERE id=$1",
                    )
                    .bind(eid)
                    .bind(a_title)
                    .bind(a_ag_id)
                    .bind(a_pts)
                    .bind(a_gt)
                    .bind(a_wf)
                    .bind(a_due)
                    .bind(a_unlock)
                    .bind(a_lock)
                    .bind(has_subs)
                    .bind(state.now)
                    .execute(pool)
                    .await?;
                    eid
                } else {
                    let uuid = canvas_web_core::routes::assignments::random_uuid_v4()
                        .map_err(|e| JobError::new(e.0))?;
                    let initial_position = assignments_store::next_assignment_position(pool, a_ag_id).await?;
                    let mut tx = pool.begin().await?;
                    let created_id = assignments_store::create_assignment_in(
                        &mut tx,
                        &assignments_store::NewAssignmentRow {
                            course_id: state.context_id,
                            root_account_id: Some(state.root_account_id),
                            assignment_group_id: a_ag_id,
                            title: a_title,
                            description: Some(""),
                            position: Some(initial_position),
                            points_possible: a_pts,
                            grading_type: a_gt,
                            grading_standard_id: None,
                            submission_types: "discussion_topic",
                            workflow_state: a_wf,
                            due_at: a_due.map(Into::into),
                            unlock_at: a_unlock.map(Into::into),
                            lock_at: a_lock.map(Into::into),
                            // `infer_all_day` (UTC)
                            all_day: canvas_web_core::routes::assignments::all_day_interpretation(a_due, None, false, None).0,
                            all_day_date: a_due.map(|d| d.date().into()),
                            only_visible_to_overrides: false,
                            omit_from_final_grade: false,
                            hide_in_gradebook: false,
                            post_to_sis: false,
                            peer_reviews: false,
                            automatic_peer_reviews: false,
                            peer_review_count: 0,
                            peer_reviews_due_at: None,
                            intra_group_peer_reviews: false,
                            anonymous_peer_reviews: false,
                            group_category_id: None,
                            grade_group_students_individually: false,
                            allowed_attempts: None,
                            allowed_extensions: None,
                            important_dates: false,
                            sis_source_id: None,
                            integration_id: None,
                            integration_data: None,
                            lti_context_id: &uuid,
                            time_zone_edited: None,
                            muted: true,
                            now: state.now,
                        },
                    )
                    .await?;
                    sqlx::query(
                        "UPDATE assignments SET migration_id=COALESCE($2, migration_id), has_sub_assignments=$3 WHERE id=$1",
                    )
                    .bind(created_id)
                    .bind(a_mig)
                    .bind(false)
                    .execute(&mut *tx)
                    .await?;
                    sqlx::query(
                        "UPDATE discussion_topics SET assignment_id=$2, updated_at=$3 WHERE id=$1",
                    )
                    .bind(tid)
                    .bind(created_id)
                    .bind(state.now)
                    .execute(&mut *tx)
                    .await?;
                    tx.commit().await?;
                    discussions::assignment_created(pool, state, created_id, da).await?;
                    created_id
                };
                // `Submittable#default_submission_values`: the topic points at
                // its assignment and `old_assignment_id` follows
                sqlx::query(
                    "UPDATE discussion_topics SET assignment_id=$2, old_assignment_id=$2, updated_at=$3
                     WHERE id=$1 AND (assignment_id IS DISTINCT FROM $2 OR old_assignment_id IS DISTINCT FROM $2)",
                )
                .bind(tid)
                .bind(parent_aid)
                .bind(state.now)
                .execute(pool)
                .await?;

                let position = match position {
                    Some(value) => Some(value),
                    None => sqlx::query_scalar("SELECT position FROM assignments WHERE id=$1")
                        .bind(parent_aid).fetch_one(pool).await?,
                };
                // Upsert SubAssignments (discussion checkpoints) & create student submissions
                let mut sub_ids = Vec::new();
                if let Some(subs) = sub_arr {
                    for sa in subs {
                        let Some(tag) = sa.get("tag").and_then(V::as_str) else { continue };
                        let sa_mig = sa.get("migration_id").and_then(V::as_str);
                        let sa_title = sa.get("title").and_then(V::as_str).unwrap_or(a_title);
                        let sa_pts = sa.get("points_possible").and_then(V::as_f64);
                        let sa_gt = sa.get("grading_type").and_then(V::as_str).unwrap_or(a_gt);
                        let sa_wf = match sa.get("workflow_state").and_then(V::as_str) {
                            Some("active") | None => a_wf,
                            Some(s) => s,
                        };
                        let sa_due = state.shift(migration_time(sa.get("due_at")));
                        let sa_lock = state.shift(migration_time(sa.get("lock_at")));
                        let sa_unlock = state.shift(migration_time(sa.get("unlock_at")));
                        let ex_sub: Option<i64> = sqlx::query_scalar(
                            "SELECT id FROM assignments
                             WHERE parent_assignment_id=$1 AND type='SubAssignment'
                               AND sub_assignment_tag=$2 AND workflow_state<>'deleted'
                             LIMIT 1",
                        )
                        .bind(parent_aid)
                        .bind(tag)
                        .fetch_optional(pool)
                        .await?;
                        let sid = if let Some(sid) = ex_sub {
                            sid
                        } else {
                            let uuid = canvas_web_core::routes::assignments::random_uuid_v4()
                                .map_err(|e| JobError::new(e.0))?;
                            let initial_position = assignments_store::next_assignment_position(pool, a_ag_id).await?;
                            let sid: i64 = sqlx::query_scalar(
                                "INSERT INTO assignments
                                 (context_type, context_id, root_account_id, assignment_group_id,
                                  title, description, points_possible, grading_type, submission_types,
                                  workflow_state, lti_context_id,
                                  type, parent_assignment_id, sub_assignment_tag, has_sub_assignments,
                                  migration_id, muted, created_at, updated_at, position)
                                 VALUES ('Course', $1, $2, $3, $4, $5, $6, $7, 'discussion_topic',
                                         $8, $9, 'SubAssignment', $10, $11, false,
                                         $12, true, $13, $13, $14)
                                 RETURNING id",
                            )
                            .bind(state.context_id)
                            .bind(state.root_account_id)
                            .bind(a_ag_id)
                            .bind(sa_title)
                            .bind(&final_msg)
                            .bind(sa_pts)
                            .bind(sa_gt)
                            .bind(sa_wf)
                            .bind(&uuid)
                            .bind(parent_aid)
                            .bind(tag)
                            .bind(sa_mig)
                            .bind(state.now)
                            .bind(initial_position)
                            .fetch_one(pool)
                            .await?;
                            if let Some(mctx) = state.master_ctx.as_mut() {
                                mctx.ensure_child_tag(
                                    pool,
                                    "Assignment",
                                    sid,
                                    sa_mig,
                                    state.now,
                                )
                                .await?;
                            }
                            sid
                        };
                        if ex_sub.is_none() {
                            discussions::assignment_created(pool, state, sid, sa).await?;
                        }
                        sqlx::query(
                            "UPDATE assignments
                             SET title=$2, points_possible=$3, grading_type=$4, workflow_state=$5,
                                 due_at=$6, lock_at=$7, unlock_at=$8,
                                 migration_id=COALESCE($9, migration_id), updated_at=$10,
                                 position=COALESCE($11, position), all_day_date=$6::timestamp::date,
                                 all_day=$12
                             WHERE id=$1",
                        )
                        .bind(sid)
                        .bind(sa_title)
                        .bind(sa_pts)
                        .bind(sa_gt)
                        .bind(sa_wf)
                        .bind(sa_due)
                        .bind(sa_lock)
                        .bind(sa_unlock)
                        .bind(sa_mig)
                        .bind(state.now)
                        .bind(position)
                        .bind(canvas_web_core::routes::assignments::all_day_interpretation(sa_due, None, false, None).0)
                        .execute(pool)
                        .await?;
                        if ex_sub.is_none() {
                            discussions::version_changes(pool, state, sid, &checkpoint_save_fields(false)).await?;
                        }
                        assignments_store::sync_due_date_smart_alert_for_type(
                            pool, "SubAssignment", sid, state.root_account_id,
                            sa_due.filter(|_| sa_wf == "published"), state.now,
                        ).await?;
                        state.record_imported("SubAssignment", sid);
                        sub_ids.push(sid);
                    }
                    if a_wf == "published" {
                        super::blueprint::ensure_checkpoint_submissions(
                            pool,
                            state.context_id,
                            state.root_account_id,
                            parent_aid,
                            &sub_ids,
                            state.now,
                        )
                        .await?;
                    }
                }
                let mut leading = if has_subs && existing_asgn_id.is_none() {
                    checkpoint_save_fields(true)
                } else {
                    ASSIGNMENT_SAVE_FIELDS.to_vec()
                };
                if existing_asgn_id.is_none() {
                    sqlx::query("UPDATE assignments SET has_sub_assignments=$2, position=$3 WHERE id=$1")
                        .bind(parent_aid).bind(has_subs).bind(position).execute(pool).await?;
                    discussions::version_changes(pool, state, parent_aid, &leading).await?;
                }
                // Saving the linked topic synchronizes the assignment description.
                let changed = sqlx::query("UPDATE assignments SET description=$2 WHERE id=$1 AND description IS DISTINCT FROM $2")
                    .bind(parent_aid).bind(msg_present.then_some(&final_msg)).execute(pool).await?;
                if changed.rows_affected() > 0 {
                    // The second import of a linked assignment touches its
                    // visibility and grading settings before the topic save.
                    if existing_asgn_id.is_some() {
                        leading.truncate(leading.iter().position(|&k| k == "post_to_sis").unwrap());
                        leading.extend([
                            "due_at", "workflow_state", "only_visible_to_overrides", "moderated_grading",
                            "anonymous_grading", "final_grader_id", "group_category_id", "turnitin_enabled",
                            "vericite_enabled", "lti_context_id", "title", "context_type", "points_possible",
                        ]);
                    }
                    discussions::version_changes(pool, state, parent_aid, &leading).await?;
                }
                associate_assignment_rubric(pool, state, parent_aid, a_title, da).await?;
                mastery_paths::overrides(pool, state, da, Owner::Assignment(parent_aid)).await?;
                state.record_imported("Assignment", parent_aid);
            }

            // Rails saves the checkpoint assignments before tagging their topic.
            if existing.is_none() {
                if let Some(mctx) = state.master_ctx.as_mut() {
                    mctx.ensure_child_tag(pool, "DiscussionTopic", tid, Some(mig_id), state.now)
                        .await?;
                }
            }
            let send_to_stream = existing.as_ref().is_none_or(|(_, _, title, message, workflow)| {
                title.as_deref() != Some(&final_title)
                    || message.as_deref().unwrap_or_default() != final_msg
                    || workflow != &final_wf
            });
            if send_to_stream {
                discussions::saved_topic(pool, state, tid, existing.is_none()).await?;
            }
            state.html_targets.push(HtmlTarget {
                table: "discussion_topics",
                column: "message",
                id: tid,
                html: final_msg,
                context_type: "DiscussionTopic",
            });
            if is_ann {
                state.announcements.insert(mig_id.to_string(), tid);
                state.record_imported("Announcement", tid);
            } else {
                state.discussion_topics.insert(mig_id.to_string(), tid);
                state.asset_meta.insert(
                    ("DiscussionTopic", tid),
                    (final_title, final_wf),
                );
                state.record_imported("DiscussionTopic", tid);
            }
        }
    }
    Ok(())
}

async fn import_wiki_pages(
    pool: &PgPool,
    state: &mut ImportState,
    data: &V,
    wiki_id: i64,
) -> Result<(), JobError> {
    let wikis = data.get("wikis").and_then(V::as_array);
    // A blueprint sync tags the child wiki even when it has no pages.
    if let Some(mctx) = state.master_ctx.as_mut() {
        mctx.ensure_child_tag(pool, "Wiki", wiki_id, None, state.now)
            .await?;
    }
    for w in wikis.into_iter().flatten() {
        if w.is_null() {
            continue;
        }
        let Some(mig_id) = w.get("migration_id").and_then(V::as_str) else {
            continue;
        };
        if !state.import_object("wiki_pages", mig_id) && !state.import_object("wikis", mig_id) {
            continue;
        }
        let title = w.get("title").and_then(V::as_str).unwrap_or("Page");
        let url_name = w
            .get("url_name")
            .and_then(V::as_str)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .unwrap_or_else(|| slugify_url(title));
        let body = w.get("text").and_then(V::as_str).map(sanitize_html);
        let body = body.as_deref();
        let wf = w
            .get("workflow_state")
            .and_then(V::as_str)
            .unwrap_or("active");
        // `item.editing_roles = hash[:editing_roles] if hash[:editing_roles].present?`
        let editing_roles = w.get("editing_roles").and_then(V::as_str).filter(|s| !s.is_empty());
        let todo_date = state.shift(migration_time(w.get("todo_date")));
        let publish_at = state.shift(migration_time(w.get("publish_at")));
        let lock_at = state.shift(migration_time(w.get("lock_at")));
        let unlock_at = state.shift(migration_time(w.get("unlock_at")));
        let front_page = w.get("front_page").and_then(V::as_bool).unwrap_or(false);

        // A Mastery Paths page brings its assignment along
        // (`item.assignment = AssignmentImporter.import_from_migration(...)`).
        let mut page_assignment = None;
        if let Some(a) = w.get("assignment").filter(|a| a.as_object().is_some_and(|m| !m.is_empty())) {
            if let (true, Some(a_mig)) = (state.conditional_release, a.get("migration_id").and_then(V::as_str)) {
                let mut a = a.clone();
                if a.get("title").is_none_or(V::is_null) {
                    a["title"] = json!(title);
                }
                // `description = ""` before the converted parts are appended
                if a.get("description").is_none_or(V::is_null) {
                    a["description"] = json!("");
                }
                // WikiPageImporter registers the page before its assignment.
                if !state.imported_order.iter().any(|name| name == "WikiPage") {
                    state.imported_order.push("WikiPage".into());
                }
                state.select_object("assignments", a_mig);
                import_assignments(pool, state, &json!({ "assignments": [a] })).await?;
                page_assignment = state.assignments.get(a_mig).copied();
            }
        }

        let existing: Option<(i64, String)> = sqlx::query_as(
            "SELECT id, url FROM wiki_pages
             WHERE wiki_id=$1 AND migration_id=$2 AND workflow_state<>'deleted'
             LIMIT 1",
        )
        .bind(wiki_id)
        .bind(mig_id)
        .fetch_optional(pool)
        .await?;

        let mut final_title = title.to_string();
        let mut final_body = body.map(str::to_string);
        let mut final_wf = wf.to_string();
        let (page_id, final_url) = if let Some((eid, eurl)) = existing {
            let mut u_editing_roles = editing_roles.map(str::to_string);
            let mut u_publish_at = publish_at;
            let mut u_lock_at = lock_at;
            let mut u_unlock_at = unlock_at;

            if let Some(mctx) = state.master_ctx.as_mut() {
                use sqlx::Row as _;
                let cur = sqlx::query(
                    "SELECT title, body, workflow_state, editing_roles, publish_at, lock_at, unlock_at
                     FROM wiki_pages WHERE id = $1",
                )
                .bind(eid)
                .fetch_one(pool)
                .await?;
                let c_title: Option<String> = cur.get("title");
                let c_body: Option<String> = cur.get("body");
                let c_wf: String = cur.get("workflow_state");
                let c_er: Option<String> = cur.get("editing_roles");
                let c_pa: Option<NaiveDateTime> = cur.get("publish_at");
                let c_la: Option<NaiveDateTime> = cur.get("lock_at");
                let c_ua: Option<NaiveDateTime> = cur.get("unlock_at");

                let mut changed = Vec::new();
                if c_title.as_deref() != Some(final_title.as_str()) { changed.push("title"); }
                if c_body.as_deref().unwrap_or("") != final_body.as_deref().unwrap_or("") { changed.push("body"); }
                if c_wf != final_wf { changed.push("workflow_state"); }
                if u_editing_roles.is_some() && c_er != u_editing_roles { changed.push("editing_roles"); }
                if c_pa != u_publish_at { changed.push("publish_at"); }
                if c_la != u_lock_at { changed.push("lock_at"); }
                if c_ua != u_unlock_at { changed.push("unlock_at"); }

                let prot = mctx
                    .protected_columns_on_update(
                        pool,
                        canvas_db::master_courses::RestrictedModel::WikiPage,
                        "WikiPage",
                        eid,
                        mig_id,
                        &changed,
                        false,
                        state.now,
                    )
                    .await?;
                if prot.contains("title") { final_title = c_title.unwrap_or_default(); }
                if prot.contains("body") { final_body = c_body; }
                if prot.contains("workflow_state") { final_wf = c_wf; }
                if prot.contains("editing_roles") { u_editing_roles = c_er; }
                if prot.contains("publish_at") { u_publish_at = c_pa; }
                if prot.contains("lock_at") { u_lock_at = c_la; }
                if prot.contains("unlock_at") { u_unlock_at = c_ua; }
            }

            sqlx::query(
                "UPDATE wiki_pages
                 SET title=$2, body=$3, workflow_state=$4, editing_roles=COALESCE($5, editing_roles),
                     todo_date=$6, publish_at=$7, lock_at=$8, unlock_at=$9, updated_at=$10
                 WHERE id=$1",
            )
            .bind(eid)
            .bind(&final_title)
            .bind(final_body.as_deref())
            .bind(&final_wf)
            .bind(u_editing_roles.as_deref())
            .bind(todo_date)
            .bind(u_publish_at)
            .bind(u_lock_at)
            .bind(u_unlock_at)
            .bind(state.now)
            .execute(pool)
            .await?;
            (eid, eurl)
        } else {
            // Ensure unique URL in this wiki
            let mut candidate = url_name.clone();
            let mut suffix = 2u32;
            while sqlx::query_scalar::<_, i64>(
                "SELECT id FROM wiki_pages WHERE wiki_id=$1 AND url=$2 AND workflow_state<>'deleted' LIMIT 1",
            )
            .bind(wiki_id)
            .bind(&candidate)
            .fetch_optional(pool)
            .await?
            .is_some()
            {
                candidate = format!("{url_name}-{suffix}");
                suffix += 1;
            }
            let mut tx = pool.begin().await?;
            let mut page = pages_store::insert_wiki_page(
                &mut tx,
                &pages_store::NewWikiPage {
                    wiki_id,
                    context_type: "Course",
                    context_id: state.context_id,
                    root_account_id: state.root_account_id,
                    title: &final_title,
                    url: &candidate,
                    body: final_body.as_deref(),
                    workflow_state: &final_wf,
                    user_id: None, // `item.user = nil if item.changed?`
                    editing_roles,
                    protected_editing: false,
                    todo_date: todo_date.map(Into::into),
                    publish_at: publish_at.map(Into::into),
                    now: state.now,
                },
            )
            .await?;
            page.migration_id = Some(mig_id.to_string());
            page.assignment_id = page_assignment;
            page.old_assignment_id = page_assignment;
            sqlx::query(
                "UPDATE wiki_pages
                 SET migration_id=$2, lock_at=$3, unlock_at=$4
                 WHERE id=$1",
            )
            .bind(page.id)
            .bind(mig_id)
            .bind(lock_at)
            .bind(unlock_at)
            .execute(&mut *tx)
            .await?;
            page.current_lookup_id = Some(
                pages_store::create_lookup(
                    &mut tx,
                    page.id,
                    "Course",
                    state.context_id,
                    state.root_account_id,
                    &candidate,
                    state.now,
                )
                .await?,
            );
            let yaml = page_version_yaml(&mut tx, &page, true, &[], &CalTz::utc())
                .await
                .map_err(|e| JobError::new(e.0))?;
            pages_store::insert_version(&mut tx, page.id, &yaml, state.now).await?;
            tx.commit().await?;
            if let Some(mctx) = state.master_ctx.as_mut() {
                mctx.ensure_child_tag(pool, "WikiPage", page.id, Some(mig_id), state.now)
                    .await?;
            }
            (page.id, candidate)
        };

        if let Some(aid) = page_assignment {
            // `Submittable#default_submission_values`: old_assignment_id follows
            sqlx::query(
                "UPDATE wiki_pages SET assignment_id=$2, old_assignment_id=$2
                 WHERE id=$1 AND (assignment_id IS DISTINCT FROM $2 OR old_assignment_id IS DISTINCT FROM $2)",
            )
            .bind(page_id)
            .bind(aid)
            .execute(pool)
            .await?;
        }
        if front_page {
            sqlx::query(
                "UPDATE wikis SET front_page_url=$2, has_no_front_page=false, updated_at=$3 WHERE id=$1",
            )
            .bind(wiki_id)
            .bind(&final_url)
            .bind(state.now)
            .execute(pool)
            .await?;
        }
        if let Some(b) = final_body {
            state.html_targets.push(HtmlTarget {
                table: "wiki_pages",
                column: "body",
                id: page_id,
                html: b,
                context_type: "WikiPage",
            });
        }
        state
            .wiki_pages
            .insert(mig_id.to_string(), (page_id, final_url));
        state.asset_meta.insert(
            ("WikiPage", page_id),
            (final_title, final_wf),
        );
        state.record_imported("WikiPage", page_id);
    }
    Ok(())
}

/// `Assignment#allowed_extensions=` from an imported string: split on
/// commas and whitespace, drop a leading dot, downcase, serialize as an
/// Array. The importer skips the setter only when the value is nil.
/// `sanitize_field ..., CanvasSanitize::SANITIZE`: the model cleans the
/// HTML on its first save, before link placeholders are resolved.
fn sanitize_html(html: &str) -> String {
    canvas_web_core::user_content::sanitize(html).unwrap_or_else(|_| html.to_string())
}

pub(super) fn allowed_extensions_yaml(raw: Option<&V>) -> Option<String> {
    use canvas_core::yaml::Value as Y;
    let s = raw.and_then(V::as_str)?;
    let exts = s
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|t| !t.is_empty())
        .map(|t| Y::Str(t.trim().trim_start_matches('.').to_lowercase()))
        .collect::<Vec<_>>();
    // an empty Array dumps as NULL
    (!exts.is_empty()).then(|| canvas_core::yaml::encode(&Y::Array(exts)))
}

const ASSIGNMENT_SAVE_FIELDS: &[&str] = &[
    "peer_reviews", "automatic_peer_reviews", "anonymous_peer_reviews",
    "grade_group_students_individually", "allowed_extensions", "position",
    "peer_review_count", "omit_from_final_grade", "hide_in_gradebook",
    "intra_group_peer_reviews", "grader_count", "grader_comments_visible_to_graders",
    "graders_anonymous_to_graders", "grader_names_visible_to_final_grader",
    "anonymous_instructor_annotations", "post_to_sis", "workflow_state", "final_grader_id",
    "group_category_id", "turnitin_enabled", "vericite_enabled", "anonymous_grading",
    "moderated_grading", "lti_context_id", "title", "context_type", "points_possible",
];

/// Checkpoint imports access the parent to aggregate points before
/// applying dates and the remaining assignment settings on each record.
fn checkpoint_save_fields(parent: bool) -> Vec<&'static str> {
    let mut fields = Vec::new();
    if parent {
        fields.extend(["has_sub_assignments", "parent_assignment_id", "id", "points_possible", "updated_at"]);
    }
    fields.extend(["due_at", "lock_at", "unlock_at", "peer_reviews_due_at"]);
    fields.extend(ASSIGNMENT_SAVE_FIELDS);
    fields
}

/// AssignmentImporter saves the assignment before applying the grading
/// standard, dates, list position and peer review options to the reloaded row.
async fn save_assignment_versions(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    attrs: &assignment_versions::RowAttrs,
    initial_position: Option<i32>,
    defer_final: bool,
    has_rubric: bool,
    now: NaiveDateTime,
) -> Result<(), JobError> {
    use canvas_core::yaml::Value as Y;
    let mut initial = attrs.clone();
    for name in ["grading_standard_id", "due_at", "unlock_at", "lock_at", "all_day_date", "peer_reviews_due_at"] {
        initial.set(name, Y::Nil);
    }
    for name in ["peer_reviews", "automatic_peer_reviews", "anonymous_peer_reviews",
        "grade_group_students_individually", "omit_from_final_grade", "hide_in_gradebook",
        "intra_group_peer_reviews", "post_to_sis", "all_day"] {
        initial.set(name, Y::Bool(false));
    }
    initial.set("peer_review_count", Y::Int(0));
    initial.set("allowed_extensions", Y::Array(Vec::new()));
    if let Some(position) = initial_position {
        initial.set("position", Y::Int(position.into()));
    }
    let needs_final = !defer_final && !initial.same_except_updated_at(attrs);
    if let Some(Y::Str(html)) = attrs.get("description") {
        initial.set("description", Y::Str(super::links::placeholder_html(html)));
    }
    assignment_versions::insert_version(tx, attrs.id, &initial.new_record_version_yaml(), now).await?;
    if needs_final {
        let mut leading = Vec::new();
        for name in ["grading_standard_id", "due_at", "lock_at", "unlock_at", "peer_reviews_due_at"] {
            if attrs.get(name) != initial.get(name) {
                leading.push(name);
            }
        }
        leading.extend(ASSIGNMENT_SAVE_FIELDS);
        // Rubric#associate_with loads these attributes before the
        // importer sets the remaining fields on the reloaded assignment.
        let order = if has_rubric { &["id", "title", "updated_at"][..] } else { &leading };
        assignment_versions::insert_version(tx, attrs.id, &attrs.version_yaml(order), now).await?;
    }
    Ok(())
}

async fn import_assignments(
    pool: &PgPool,
    state: &mut ImportState,
    data: &V,
) -> Result<(), JobError> {
    let Some(list) = data
        .get("assignments")
        .and_then(V::as_array)
        .filter(|arr| !arr.is_empty())
    else {
        return Ok(());
    };
    for a in list {
        let Some(mig_id) = a.get("migration_id").and_then(V::as_str) else {
            continue;
        };
        if !state.import_object("assignments", mig_id) {
            continue;
        }
        let title = a.get("title").and_then(V::as_str).unwrap_or("Assignment");
        let desc = a.get("description").and_then(V::as_str).map(sanitize_html);
        let desc = desc.as_deref();
        let mut ag_id_opt = a
            .get("assignment_group_migration_id")
            .and_then(V::as_str)
            .and_then(|m| state.assignment_groups.get(m).copied());
        if ag_id_opt.is_none() {
            if let Some(agm) = a.get("assignment_group_migration_id").and_then(V::as_str) {
                ag_id_opt = sqlx::query_scalar(
                    "SELECT id FROM assignment_groups
                     WHERE context_type='Course' AND context_id=$1 AND migration_id=$2
                       AND workflow_state<>'deleted' LIMIT 1",
                )
                .bind(state.context_id)
                .bind(agm)
                .fetch_optional(pool)
                .await?;
            }
        }
        let sub_types = a
            .get("submission_types")
            .or_else(|| a.get("submission_format"))
            .and_then(V::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("none");
        // `skip_assignment_group_for_wiki_page?`
        let ag_id = if sub_types == "wiki_page" && state.wiki_page_no_group && state.conditional_release {
            None
        } else if ag_id_opt.is_some() {
            ag_id_opt
        } else {
            Some(ensure_default_assignment_group(pool, state).await?)
        };
        let gs_id = a
            .get("grading_standard_migration_id")
            .and_then(V::as_str)
            .and_then(|m| state.grading_standards.get(m).copied());
        // `self.grading_type = "not_graded" if submission_types == "wiki_page"`
        let grading_type = if sub_types == "wiki_page" {
            "not_graded"
        } else {
            a.get("grading_type").and_then(V::as_str).unwrap_or("points")
        };
        let wf = match a.get("workflow_state").and_then(V::as_str) {
            Some("active") | None => "published",
            Some(s) => s,
        };
        let due_at = state.shift(migration_time(a.get("due_at")));
        let lock_at = state.shift(migration_time(a.get("lock_at")));
        let unlock_at = state.shift(migration_time(a.get("unlock_at")));
        let peer_due = state.shift(migration_time(a.get("peer_reviews_due_at")));
        let flag = |k: &str| a.get(k).and_then(V::as_bool).unwrap_or(false);
        let num = |k: &str| a.get(k).and_then(V::as_i64).and_then(|v| i32::try_from(v).ok());

        let existing: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM assignments
             WHERE context_type='Course' AND context_id=$1 AND migration_id=$2 AND workflow_state<>'deleted'
             LIMIT 1",
        )
        .bind(state.context_id)
        .bind(mig_id)
        .fetch_optional(pool)
        .await?;

        let mut final_title = title.to_string();
        let mut final_desc = desc.map(str::to_string);
        let mut final_wf = wf.to_string();
        let prior = if let Some(id) = existing.filter(|_| a.get("assignment_overrides").is_some()) {
            Some(assignment_versions::load_attrs(pool, id).await.map_err(|e| JobError::new(format!("{e:?}")))?)
        } else {
            None
        };
        let asgn_id = if let Some(eid) = existing {
            let mut u_ag_id = ag_id;
            let mut u_pts = a.get("points_possible").and_then(V::as_f64);
            let mut u_gt = grading_type.to_string();
            let mut u_sub_types = sub_types.to_string();
            let mut u_due_at = due_at;
            let mut u_lock_at = lock_at;
            let mut u_unlock_at = unlock_at;
            let mut u_omit = flag("omit_from_final_grade");

            if let Some(mctx) = state.master_ctx.as_mut() {
                use sqlx::Row as _;
                let cur = sqlx::query(
                    "SELECT title, description, assignment_group_id, points_possible,
                            grading_type, submission_types, workflow_state,
                            due_at, lock_at, unlock_at, omit_from_final_grade
                     FROM assignments WHERE id = $1",
                )
                .bind(eid)
                .fetch_one(pool)
                .await?;
                let c_title: Option<String> = cur.get("title");
                let c_desc: Option<String> = cur.get("description");
                let c_ag: Option<i64> = cur.get("assignment_group_id");
                let c_pts: Option<f64> = cur.get("points_possible");
                let c_gt: Option<String> = cur.get("grading_type");
                let c_st: Option<String> = cur.get("submission_types");
                let c_wf: String = cur.get("workflow_state");
                let c_due: Option<NaiveDateTime> = cur.get("due_at");
                let c_lock: Option<NaiveDateTime> = cur.get("lock_at");
                let c_unlock: Option<NaiveDateTime> = cur.get("unlock_at");
                let c_omit: Option<bool> = cur.get("omit_from_final_grade");

                let mut changed = Vec::new();
                if c_title.as_deref() != Some(final_title.as_str()) { changed.push("title"); }
                if c_desc.as_deref().unwrap_or("") != final_desc.as_deref().unwrap_or("") { changed.push("description"); }
                if c_ag != u_ag_id { changed.push("assignment_group_id"); }
                if c_pts != u_pts { changed.push("points_possible"); }
                if c_gt.as_deref() != Some(u_gt.as_str()) { changed.push("grading_type"); }
                if c_st.as_deref() != Some(u_sub_types.as_str()) { changed.push("submission_types"); }
                if c_wf != final_wf { changed.push("workflow_state"); }
                if c_due != u_due_at { changed.push("due_at"); }
                if c_lock != u_lock_at { changed.push("lock_at"); }
                if c_unlock != u_unlock_at { changed.push("unlock_at"); }
                if c_omit.unwrap_or(false) != u_omit { changed.push("omit_from_final_grade"); }

                let prot = mctx
                    .protected_columns_on_update(
                        pool,
                        canvas_db::master_courses::RestrictedModel::Assignment,
                        "Assignment",
                        eid,
                        mig_id,
                        &changed,
                        false,
                        state.now,
                    )
                    .await?;
                if prot.contains("title") { final_title = c_title.unwrap_or_default(); }
                if prot.contains("description") { final_desc = c_desc; }
                if prot.contains("assignment_group_id") { u_ag_id = c_ag.or(u_ag_id); }
                if prot.contains("points_possible") { u_pts = c_pts; }
                if prot.contains("grading_type") { u_gt = c_gt.unwrap_or(u_gt); }
                if prot.contains("submission_types") { u_sub_types = c_st.unwrap_or(u_sub_types); }
                if prot.contains("workflow_state") { final_wf = c_wf; }
                if prot.contains("due_at") { u_due_at = c_due; }
                if prot.contains("lock_at") { u_lock_at = c_lock; }
                if prot.contains("unlock_at") { u_unlock_at = c_unlock; }
                if prot.contains("omit_from_final_grade") { u_omit = c_omit.unwrap_or(false); }
            }

            sqlx::query(
                "UPDATE assignments
                 SET title=$2, description=$3, assignment_group_id=$4, points_possible=$5,
                     grading_type=$6, grading_standard_id=COALESCE($7, grading_standard_id),
                     submission_types=$8, workflow_state=$9, due_at=$10, lock_at=$11, unlock_at=$12,
                     position=COALESCE($13, position), omit_from_final_grade=$14,
                     hide_in_gradebook=$15, post_to_sis=$16, updated_at=$17
                 WHERE id=$1",
            )
            .bind(eid)
            .bind(&final_title)
            .bind(final_desc.as_deref())
            .bind(u_ag_id)
            .bind(u_pts)
            .bind(&u_gt)
            .bind(gs_id)
            .bind(&u_sub_types)
            .bind(&final_wf)
            .bind(u_due_at)
            .bind(u_lock_at)
            .bind(u_unlock_at)
            .bind(num("position"))
            .bind(u_omit)
            .bind(flag("hide_in_gradebook"))
            .bind(flag("post_to_sis"))
            .bind(state.now)
            .execute(pool)
            .await?;
            eid
        } else {
            let allowed_exts = allowed_extensions_yaml(a.get("allowed_extensions"));
            let uuid = canvas_web_core::routes::assignments::random_uuid_v4()
                .map_err(|e| JobError::new(e.0))?;
            let initial_position = match ag_id {
                Some(group) => Some(assignments_store::next_assignment_position(pool, group).await?),
                None => None,
            };
            let mut tx = pool.begin().await?;
            let id = assignments_store::create_assignment_in(
                &mut tx,
                &assignments_store::NewAssignmentRow {
                    course_id: state.context_id,
                    root_account_id: Some(state.root_account_id),
                    assignment_group_id: ag_id,
                    title: &final_title,
                    description: final_desc.as_deref(),
                    position: num("position"),
                    points_possible: a.get("points_possible").and_then(V::as_f64),
                    grading_type,
                    grading_standard_id: gs_id,
                    submission_types: sub_types,
                    workflow_state: &final_wf,
                    due_at: due_at.map(Into::into),
                    unlock_at: unlock_at.map(Into::into),
                    lock_at: lock_at.map(Into::into),
                    // `infer_all_day` (UTC)
                    all_day: canvas_web_core::routes::assignments::all_day_interpretation(due_at, None, false, None).0,
                    all_day_date: due_at.map(|d| d.date().into()),
                    only_visible_to_overrides: false,
                    omit_from_final_grade: flag("omit_from_final_grade"),
                    hide_in_gradebook: flag("hide_in_gradebook"),
                    post_to_sis: flag("post_to_sis"),
                    peer_reviews: flag("peer_reviews"),
                    automatic_peer_reviews: flag("automatic_peer_reviews"),
                    peer_review_count: num("peer_review_count").unwrap_or(0),
                    peer_reviews_due_at: peer_due.map(Into::into),
                    intra_group_peer_reviews: flag("intra_group_peer_reviews"),
                    anonymous_peer_reviews: flag("anonymous_peer_reviews"),
                    group_category_id: None,
                    grade_group_students_individually: flag("grade_group_students_individually"),
                    allowed_attempts: num("allowed_attempts"),
                    allowed_extensions: allowed_exts.as_deref(),
                    important_dates: false,
                    sis_source_id: None,
                    integration_id: None,
                    integration_data: None,
                    lti_context_id: &uuid,
                    time_zone_edited: a.get("time_zone_edited").and_then(V::as_str),
                    muted: true,
                    now: state.now,
                },
            )
            .await?;
            sqlx::query(
                "UPDATE assignments SET migration_id=$2, freeze_on_copy=$3 WHERE id=$1",
            )
            .bind(id)
            .bind(mig_id)
            .bind(flag("freeze_on_copy"))
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "INSERT INTO post_policies
                 (course_id, assignment_id, post_manually, root_account_id, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, $5, $5)",
            )
            .bind(state.context_id)
            .bind(id)
            .bind(
                a.get("post_policy")
                    .and_then(|p| p.get("post_manually"))
                    .and_then(V::as_bool)
                    .unwrap_or(false),
            )
            .bind(state.root_account_id)
            .bind(state.now)
            .execute(&mut *tx)
            .await?;
            let attrs = assignment_versions::load_row_attrs(&mut tx, "assignments", id)
                .await
                .map_err(|e| JobError::new(format!("{e:?}")))?;
            // Overrides refer to version one. The second save follows the
            // override callbacks and includes the new visibility and group set.
            let defer_final = mastery_paths::has_overrides(a, state.conditional_release)
                || is_truthy(a.get("has_group_category"));
            let has_rubric = a.get("rubric_migration_id").and_then(V::as_str)
                .is_some_and(|key| state.rubrics.contains_key(key));
            save_assignment_versions(&mut tx, &attrs, initial_position, defer_final, has_rubric, state.now).await?;
            // AbstractAssignment starts published. A workflow transition and
            // a change to not_graded each fire a participation callback.
            let refreshes = usize::from(final_wf == "unpublished") + usize::from(sub_types == "not_graded");
            if refreshes > 0 {
                canvas_web_core::routes::assignments::refresh_participation_counts_in(
                    &mut tx, state.shard_id, state.context_id, refreshes, state.now,
                ).await.map_err(|e| JobError::new(format!("{e:?}")))?;
            }
            tx.commit().await?;
            // `after_save :update_grading_standard`
            if let Some(g) = gs_id {
                assignments_store::save_grading_standard_usage(pool, g, state.now).await?;
            }
            if let Some(mctx) = state.master_ctx.as_mut() {
                mctx.ensure_child_tag(pool, "Assignment", id, Some(mig_id), state.now)
                    .await?;
                if final_wf == "published" {
                    super::blueprint::ensure_checkpoint_submissions(
                        pool,
                        state.context_id,
                        state.root_account_id,
                        id,
                        &[],
                        state.now,
                    )
                    .await?;
                }
            }
            id
        };

        // External tool tag on external_tool assignments
        if let Some(ext_url) = a.get("external_tool_url").and_then(V::as_str).filter(|s| !s.is_empty()) {
            let tool_id = a.get("external_tool_migration_id").and_then(V::as_str)
                .and_then(|key| state.external_tools.get(key)).copied();
            let ex_tag: Option<i64> = sqlx::query_scalar(
                "SELECT id FROM content_tags
                 WHERE context_type='Assignment' AND context_id=$1
                   AND content_type='ContextExternalTool' AND workflow_state<>'deleted'
                 LIMIT 1",
            )
            .bind(asgn_id)
            .fetch_optional(pool)
            .await?;
            let ct_id: i64 = if let Some(tid) = ex_tag {
                sqlx::query(
                    "UPDATE content_tags SET url=$2, new_tab=$3, updated_at=$4, content_id=COALESCE($5,content_id) WHERE id=$1",
                )
                .bind(tid)
                .bind(ext_url)
                .bind(flag("external_tool_new_tab"))
                .bind(state.now)
                .bind(tool_id)
                .execute(pool)
                .await?;
                tid
            } else {
                sqlx::query_scalar(
                    "INSERT INTO content_tags
                     (context_type, context_id, context_code, content_type, tag_type, content_id, title, comments,
                      url, new_tab, migration_id, workflow_state, root_account_id, created_at, updated_at)
                     VALUES ('Assignment', $1, $2, 'ContextExternalTool', 'default', $8, 'No title', '',
                             $3, $4, $5, 'active', $6, $7, $7)
                     RETURNING id",
                )
                .bind(asgn_id)
                .bind(format!("assignment_{asgn_id}"))
                .bind(ext_url)
                .bind(flag("external_tool_new_tab"))
                .bind(mig_id)
                .bind(state.root_account_id)
                .bind(state.now)
                .bind(tool_id)
                .fetch_one(pool)
                .await?
            };
            if let Some(mctx) = state.master_ctx.as_mut() {
                mctx.ensure_child_tag(pool, "ContentTag", ct_id, Some(mig_id), state.now)
                    .await?;
            }
        }

        // Associate rubric if referenced
        associate_assignment_rubric(pool, state, asgn_id, title, a).await?;

        // Link to quiz if quiz_migration_id is present
        if let Some(qmig) = a.get("quiz_migration_id").and_then(V::as_str) {
            if let Some(&qid) = state.quizzes.get(qmig) {
                sqlx::query("UPDATE quizzes SET assignment_id=$2, updated_at=$3 WHERE id=$1")
                    .bind(qid)
                    .bind(asgn_id)
                    .bind(state.now)
                    .execute(pool)
                    .await?;
            }
        }

        if let Some(d) = final_desc {
            state.html_targets.push(HtmlTarget {
                table: "assignments",
                column: "description",
                id: asgn_id,
                html: d,
                context_type: "Assignment",
            });
        }
        if let Some(prior) = prior {
            let saved = assignment_versions::load_attrs(pool, asgn_id).await.map_err(|e| JobError::new(format!("{e:?}")))?;
            if !prior.same_except_updated_at(&saved) {
                let yaml = saved.version_yaml(&["title", "migration_id", "description", "submission_types"]);
                assignment_versions::insert_version_now(pool, asgn_id, &yaml, state.now).await?;
            }
        }
        if !mastery_paths::overrides(pool, state, a, Owner::Assignment(asgn_id)).await? {
            continue;
        }
        state.assignments.insert(mig_id.to_string(), asgn_id);
        state.asset_meta.insert(
            ("Assignment", asgn_id),
            (
                final_title,
                if final_wf == "published" { "active".into() } else { final_wf },
            ),
        );
        state.record_imported("Assignment", asgn_id);
    }
    Ok(())
}

fn collect_modules_to_import(mods: &[V], state: &ImportState, out: &mut Vec<V>) {
    for m in mods {
        let mig_id = m.get("migration_id").and_then(V::as_str).unwrap_or_default();
        if mig_id.is_empty()
            || state.import_object("context_modules", mig_id)
            || state.import_object("modules", mig_id)
        {
            out.push(m.clone());
        } else if let Some(items) = m.get("items").and_then(V::as_array) {
            let subs: Vec<V> = items
                .iter()
                .filter(|it| it.get("type").and_then(V::as_str) == Some("submodule"))
                .cloned()
                .collect();
            if !subs.is_empty() {
                collect_modules_to_import(&subs, state, out);
            }
        }
    }
}

fn flatten_module_items(items: &[V], base_indent: i64, out: &mut Vec<V>) {
    for it in items {
        if it.get("type").and_then(V::as_str) == Some("submodule") {
            let title = it.get("title").and_then(V::as_str).unwrap_or("Submodule");
            let mig = it.get("migration_id").and_then(V::as_str).unwrap_or_default();
            out.push(json!({
                "type": "heading",
                "title": title,
                "indent": base_indent,
                "item_migration_id": mig,
            }));
            if let Some(sub_items) = it.get("items").and_then(V::as_array) {
                flatten_module_items(sub_items, base_indent + 1, out);
            }
        } else {
            let mut cloned = it.clone();
            if let Some(obj) = cloned.as_object_mut() {
                let cur = obj.get("indent").and_then(V::as_i64).unwrap_or(0);
                obj.insert("indent".into(), json!(cur + base_indent));
            }
            out.push(cloned);
        }
    }
}

async fn import_context_modules(
    pool: &PgPool,
    state: &mut ImportState,
    data: &V,
) -> Result<(), JobError> {
    let ctx_code = format!("course_{}", state.context_id);
    let raw_mods = data
        .get("modules")
        .and_then(V::as_array)
        .cloned()
        .unwrap_or_default();
    let mut mods = Vec::new();
    collect_modules_to_import(&raw_mods, state, &mut mods);
    for (idx, m) in mods.iter().enumerate() {
        let mig_id = m
            .get("migration_id")
            .and_then(V::as_str)
            .unwrap_or_default();
        let name = m.get("title").and_then(V::as_str).unwrap_or("Module");
        let position = m
            .get("position")
            .and_then(V::as_i64)
            .map(|p| p as i32)
            .unwrap_or((idx + 1) as i32);
        let wf = m
            .get("workflow_state")
            .and_then(V::as_str)
            .unwrap_or("active");
        let unlock_at = state.shift(migration_time(m.get("unlock_at")));
        // assigned only `if hash.key?(:require_sequential_progress)`
        // (a nil value is assigned too)
        let req_seq_present = m.get("require_sequential_progress").is_some();
        let req_seq = m.get("require_sequential_progress").and_then(V::as_bool);
        let req_cnt = m
            .get("requirement_count")
            .and_then(V::as_i64)
            .map(|v| v as i32);

        let existing: Option<i64> = if !mig_id.is_empty() {
            sqlx::query_scalar(
                "SELECT id FROM context_modules
                 WHERE context_type='Course' AND context_id=$1 AND migration_id=$2 AND workflow_state<>'deleted'
                 LIMIT 1",
            )
            .bind(state.context_id)
            .bind(mig_id)
            .fetch_optional(pool)
            .await?
        } else {
            None
        };

        let mid = if let Some(id) = existing {
            sqlx::query(
                "UPDATE context_modules
                 SET name=$2, position=$3, workflow_state=$4, unlock_at=$5,
                     require_sequential_progress=CASE WHEN $9 THEN $6 ELSE require_sequential_progress END,
                     requirement_count=$7, updated_at=$8,
                     prerequisites=COALESCE(prerequisites, E'--- []\n'),
                     completion_requirements=COALESCE(completion_requirements, E'--- []\n')
                 WHERE id=$1",
            )
            .bind(id)
            .bind(name)
            .bind(position)
            .bind(wf)
            .bind(unlock_at)
            .bind(req_seq)
            .bind(req_cnt)
            .bind(state.now)
            .bind(req_seq_present)
            .execute(pool)
            .await?;
            id
        } else {
            sqlx::query_scalar(
                "INSERT INTO context_modules
                 (context_type, context_id, name, position, workflow_state, unlock_at,
                  migration_id, require_sequential_progress, requirement_count,
                  root_account_id, created_at, updated_at, prerequisites, completion_requirements)
                 VALUES ('Course', $1, $2, $3, $4, $5, NULLIF($6, ''), $7, $8, $9, $10, $10,
                         E'--- []\n', E'--- []\n')
                 RETURNING id",
            )
            .bind(state.context_id)
            .bind(name)
            .bind(position)
            .bind(wf)
            .bind(unlock_at)
            .bind(mig_id)
            .bind(req_seq)
            .bind(req_cnt)
            .bind(state.root_account_id)
            .bind(state.now)
            .fetch_one(pool)
            .await?
        };
        if !mig_id.is_empty() {
            state.modules.insert(mig_id.to_string(), mid);
            if let Some(mctx) = state.master_ctx.as_mut() {
                mctx.ensure_child_tag(pool, "ContextModule", mid, Some(mig_id), state.now)
                    .await?;
            }
        }
        state.record_imported("ContextModule", mid);

        // Import module items -> content_tags (flattening any nested submodules as headings)
        let mut flat_items = Vec::new();
        if let Some(raw_items) = m.get("items").and_then(V::as_array) {
            flatten_module_items(raw_items, 0, &mut flat_items);
        }
        // ContextModuleImporter appends successfully resolved items after
        // manually created ones. Missing targets consume no position.
        let mut pos: i32 = sqlx::query_scalar(
            "SELECT GREATEST(COALESCE(MAX(position), 0), COUNT(*)::int)
             FROM content_tags WHERE context_module_id=$1 AND workflow_state<>'deleted'
               AND migration_id IS NULL AND position IS NOT NULL",
        ).bind(mid).fetch_one(pool).await?;
        for it in &flat_items {
            let item_mig = it
                .get("item_migration_id")
                .and_then(V::as_str)
                .unwrap_or_default();
            let raw_type = it
                .get("linked_resource_type")
                .or_else(|| it.get("type"))
                .and_then(V::as_str)
                .unwrap_or_default();
            let link_id = it.get("linked_resource_id").and_then(V::as_str).unwrap_or("");
            let title = it
                .get("title")
                .or_else(|| it.get("linked_resource_title"))
                .and_then(V::as_str)
                .unwrap_or("Item");
            let url = it.get("url").and_then(V::as_str);
            let indent = it.get("indent").and_then(V::as_i64).unwrap_or(0) as i32;
            let raw_item_wf = it.get("workflow_state").and_then(V::as_str);
            let new_tab = it.get("new_tab").and_then(V::as_bool).unwrap_or(false);

            let (content_type, content_id): (&str, Option<i64>) = match raw_type.to_ascii_uppercase().as_str() {
                "ASSIGNMENT" => ("Assignment", state.assignments.get(link_id).copied()),
                "WIKIPAGE" => ("WikiPage", state.wiki_pages.get(link_id).map(|(id, _)| *id)),
                "DISCUSSIONTOPIC" | "DISCUSSION" => {
                    if state.announcements.contains_key(link_id) {
                        let msg = format!(
                            "The announcement \"{title}\" could not be linked to the module \"{name}\""
                        );
                        add_migration_issue(pool, state.cm_id, &msg, "warning", None, state.now)
                            .await?;
                        continue;
                    }
                    ("DiscussionTopic", state.discussion_topics.get(link_id).copied())
                }
                "QUIZ" | "QUIZZES::QUIZ" | "ASSESSMENT" => {
                    ("Quizzes::Quiz", state.quizzes.get(link_id).copied())
                }
                "ATTACHMENT" | "FILE_TYPE" => ("Attachment", state.attachments.get(link_id).copied()),
                "CONTEXTEXTERNALTOOL" => {
                    ("ContextExternalTool", state.external_tools.get(link_id).copied())
                }
                "EXTERNALURL" | "URL" => ("ExternalUrl", None),
                "CONTEXTMODULESUBHEADER" | "HEADING" => ("ContextModuleSubHeader", None),
                _ => continue,
            };
            if !matches!(content_type, "ExternalUrl" | "ContextModuleSubHeader") && content_id.is_none() {
                // ContextModuleImporter registers the unsaved item before
                // resolving its target. Its nil id joins as an empty field.
                state.record_imported("ContentTag", 0);
                continue;
            }
            pos += 1;
            // Match `ContentTag#sync_title_to_asset_title?` and `#sync_workflow_state_to_asset?`
            let (title, item_wf): (String, String) = if let Some(cid) = content_id {
                if let Some((asset_title, asset_wf)) = state.asset_meta.get(&(content_type, cid)) {
                    let synced_title = if !asset_title.is_empty()
                        && !matches!(content_type, "ContextExternalTool" | "Attachment")
                    {
                        asset_title.clone()
                    } else {
                        title.to_string()
                    };
                    (synced_title, asset_wf.clone())
                } else {
                    (title.to_string(), raw_item_wf.unwrap_or("active").to_string())
                }
            } else if content_type == "ContextModuleSubHeader" {
                (title.to_string(), raw_item_wf.unwrap_or("unpublished").to_string())
            } else {
                (title.to_string(), raw_item_wf.unwrap_or("active").to_string())
            };
            let title = title.as_str();
            let item_wf = item_wf.as_str();
            let existing_tag: Option<i64> = if !item_mig.is_empty() {
                sqlx::query_scalar(
                    "SELECT id FROM content_tags
                     WHERE context_module_id=$1 AND migration_id=$2 AND workflow_state<>'deleted'
                     LIMIT 1",
                )
                .bind(mid)
                .bind(item_mig)
                .fetch_optional(pool)
                .await?
            } else if let Some(cid) = content_id {
                sqlx::query_scalar(
                    "SELECT id FROM content_tags
                     WHERE context_module_id=$1 AND content_type=$2 AND content_id=$3 AND workflow_state<>'deleted'
                     LIMIT 1",
                )
                .bind(mid)
                .bind(content_type)
                .bind(cid)
                .fetch_optional(pool)
                .await?
            } else {
                None
            };
            let tag_id: i64 = if let Some(eid) = existing_tag {
                sqlx::query(
                    "UPDATE content_tags
                     SET content_type=$2, content_id=COALESCE($3,0), title=$4, url=$5, comments=COALESCE(comments,''),
                         position=$6, indent=$7, workflow_state=$8, new_tab=$9, updated_at=$10
                     WHERE id=$1",
                )
                .bind(eid)
                .bind(content_type)
                .bind(content_id)
                .bind(title)
                .bind(url)
                .bind(pos)
                .bind(indent)
                .bind(item_wf)
                .bind(new_tab)
                .bind(state.now)
                .execute(pool)
                .await?;
                eid
            } else {
                sqlx::query_scalar(
                    "INSERT INTO content_tags
                     (content_type, content_id, context_type, context_id, context_code,
                      title, url, comments, tag_type, context_module_id, position, indent,
                      migration_id, workflow_state, new_tab, root_account_id, created_at, updated_at)
                     VALUES ($1, COALESCE($2,0), 'Course', $3, $4, $5, $6, '', 'context_module', $7, $8, $9,
                             NULLIF($10, ''), $11, $12, $13, $14, $14) RETURNING id",
                )
                .bind(content_type)
                .bind(content_id)
                .bind(state.context_id)
                .bind(&ctx_code)
                .bind(title)
                .bind(url)
                .bind(mid)
                .bind(pos)
                .bind(indent)
                .bind(item_mig)
                .bind(item_wf)
                .bind(new_tab)
                .bind(state.root_account_id)
                .bind(state.now)
                .fetch_one(pool)
                .await?
            };
            mark_could_be_locked(pool, content_type, content_id).await?;
            if !item_mig.is_empty() {
                state.module_items.insert(item_mig.to_string(), tag_id);
                if let Some(mctx) = state.master_ctx.as_mut() {
                    mctx.ensure_child_tag(pool, "ContentTag", tag_id, Some(item_mig), state.now)
                        .await?;
                }
            }
            state.record_imported("ContentTag", tag_id);
        }

        // Persist completion_requirements YAML
        if let Some(crs) = m.get("completion_requirements").and_then(V::as_array) {
            if !crs.is_empty() {
                let mut req_rows = Vec::new();
                for cr in crs {
                    let item_mig = cr.get("item_migration_id").and_then(V::as_str).unwrap_or("");
                    if let Some(&tid) = state.module_items.get(item_mig) {
                        let mut entry = vec![
                            (R::Symbol("id".into()), R::Int(tid)),
                            (
                                R::Symbol("type".into()),
                                R::Str(cr.get("type").and_then(V::as_str).unwrap_or("must_view").into()),
                            ),
                        ];
                        if let Some(ms) = cr.get("min_score").and_then(V::as_f64) {
                            entry.push((R::Symbol("min_score".into()), R::Float(ms)));
                        }
                        req_rows.push(R::Hash(entry));
                    }
                }
                if !req_rows.is_empty() {
                    let yaml = encode_ruby(&R::Array(req_rows));
                    sqlx::query("UPDATE context_modules SET completion_requirements=$2 WHERE id=$1")
                        .bind(mid)
                        .bind(&yaml)
                        .execute(pool)
                        .await?;
                }
            }
        }
    }

    // Second pass: resolve module prerequisites
    for m in &mods {
        let Some(mig_id) = m.get("migration_id").and_then(V::as_str) else {
            continue;
        };
        let Some(&mid) = state.modules.get(mig_id) else {
            continue;
        };
        if let Some(prereqs) = m.get("prerequisites").and_then(V::as_array) {
            let mut rows = Vec::new();
            for p in prereqs {
                if let Some(pmid) = p
                    .get("module_migration_id")
                    .and_then(V::as_str)
                    .and_then(|pm| state.modules.get(pm).copied())
                {
                    // `{ type: "context_module", name: ref_mod.name, id: ref_mod.id }`
                    let name: Option<String> =
                        sqlx::query_scalar("SELECT name FROM context_modules WHERE id=$1")
                            .bind(pmid)
                            .fetch_one(pool)
                            .await?;
                    rows.push(R::Hash(vec![
                        (R::Symbol("type".into()), R::Str("context_module".into())),
                        (R::Symbol("name".into()), name.map_or(R::Nil, R::Str)),
                        (R::Symbol("id".into()), R::Int(pmid)),
                    ]));
                }
            }
            if !rows.is_empty() {
                let yaml = encode_ruby(&R::Array(rows));
                sqlx::query("UPDATE context_modules SET prerequisites=$2 WHERE id=$1")
                    .bind(mid)
                    .bind(&yaml)
                    .execute(pool)
                    .await?;
            }
        }
    }
    Ok(())
}

async fn import_calendar_events(
    pool: &PgPool,
    state: &mut ImportState,
    data: &V,
) -> Result<(), JobError> {
    let ctx_code = format!("course_{}", state.context_id);
    for e in data
        .get("calendar_events")
        .and_then(V::as_array)
        .into_iter()
        .flatten()
    {
        let Some(mig_id) = e.get("migration_id").and_then(V::as_str) else {
            continue;
        };
        if !state.import_object("calendar_events", mig_id) {
            continue;
        }
        let title = e.get("title").and_then(V::as_str).unwrap_or("Event");
        let desc = e.get("description").and_then(V::as_str).map(sanitize_html);
        let desc = desc.as_deref();
        let raw_start = migration_time(e.get("start_at"));
        let start_at = state.shift(raw_start);
        let end_at = state.shift(migration_time(e.get("end_at")));
        let all_day = e.get("all_day").and_then(V::as_bool).unwrap_or(false);
        let raw_all_day_date = migration_time(e.get("all_day_date"))
            .map(|dt| dt.date())
            .or_else(|| if all_day { raw_start.map(|dt| dt.date()) } else { None });
        let all_day_date = state.shift_date(raw_all_day_date);
        let blackout = e.get("blackout_date").and_then(V::as_bool).unwrap_or(false);
        let rrule = e.get("rrule").and_then(V::as_str).filter(|s| !s.is_empty());
        let series_head = e.get("series_head").and_then(V::as_bool);
        let existing: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM calendar_events
             WHERE context_type='Course' AND context_id=$1 AND migration_id=$2 AND workflow_state<>'deleted'
             LIMIT 1",
        )
        .bind(state.context_id)
        .bind(mig_id)
        .fetch_optional(pool)
        .await?;
        let eid = if let Some(id) = existing {
            sqlx::query(
                "UPDATE calendar_events
                 SET title=$2, description=$3, start_at=$4, end_at=$5,
                     all_day=CASE WHEN $6 THEN true ELSE all_day END,
                     all_day_date=$7, blackout_date=$8, rrule=COALESCE($9, rrule),
                     series_head=COALESCE($10, series_head), updated_at=$11
                 WHERE id=$1",
            )
            .bind(id)
            .bind(title)
            .bind(desc.unwrap_or_default())
            .bind(start_at)
            .bind(end_at)
            .bind(all_day)
            .bind(all_day_date)
            .bind(blackout)
            .bind(rrule)
            .bind(series_head)
            .bind(state.now)
            .execute(pool)
            .await?;
            id
        } else {
            sqlx::query_scalar(
                "INSERT INTO calendar_events
                 (title, description, start_at, end_at, context_type, context_id, context_code,
                  effective_context_code, user_id, all_day, all_day_date, blackout_date,
                  rrule, series_head, workflow_state, migration_id, root_account_id,
                  created_at, updated_at)
                 VALUES ($1, $2, $3, $4, 'Course', $5, $6, NULL, $7, $8, $9, $10, $11, $12,
                         'active', $13, $14, $15, $15)
                 RETURNING id",
            )
            // `convert_html(hash[:description] || "")`; the importer sets no
            // user, and only appointment and section events get an
            // effective context
            .bind(title)
            .bind(desc.unwrap_or_default())
            .bind(start_at)
            .bind(end_at)
            .bind(state.context_id)
            .bind(&ctx_code)
            // imported course events: no user, no effective context, and
            // `all_day` set only when the hash says so
            .bind(None::<i64>)
            .bind(all_day.then_some(true))
            .bind(all_day_date)
            .bind(blackout)
            .bind(rrule)
            .bind(series_head)
            .bind(mig_id)
            .bind(state.root_account_id)
            .bind(state.now)
            .fetch_one(pool)
            .await?
        };
        if let Some(d) = desc {
            state.html_targets.push(HtmlTarget {
                table: "calendar_events",
                column: "description",
                id: eid,
                html: d.to_string(),
                context_type: "CalendarEvent",
            });
        }
        state.calendar_events.insert(mig_id.to_string(), eid);
        state.record_imported("CalendarEvent", eid);
    }
    Ok(())
}

async fn import_course_paces(
    pool: &PgPool,
    state: &mut ImportState,
    data: &V,
) -> Result<(), JobError> {
    let paces = data
        .get("course_paces")
        .and_then(V::as_array)
        .cloned()
        .unwrap_or_default();
    if paces.is_empty() {
        return Ok(());
    }
    // Preload module items by migration_id for pace item linking
    let mod_item_rows: Vec<(i64, Option<String>)> = sqlx::query_as(
        "SELECT id, migration_id FROM content_tags
         WHERE context_type='Course' AND context_id=$1
           AND tag_type='context_module' AND workflow_state<>'deleted'
           AND migration_id IS NOT NULL",
    )
    .bind(state.context_id)
    .fetch_all(pool)
    .await?;
    let mod_items_by_mig: HashMap<String, i64> = mod_item_rows
        .into_iter()
        .filter_map(|(id, m)| Some((m?, id)))
        .collect();

    for cp in &paces {
        let Some(mig_id) = cp.get("migration_id").and_then(V::as_str) else {
            continue;
        };
        let end_date = migration_time(cp.get("end_date"))
            .map(|d| d.date())
            .or_else(|| {
                cp.get("end_date")
                    .and_then(V::as_str)
                    .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
            });
        let published_at = migration_time(cp.get("published_at"));
        let wf = cp
            .get("workflow_state")
            .and_then(V::as_str)
            .unwrap_or("active");
        let skip_days: Vec<String> = cp
            .get("selected_days_to_skip")
            .and_then(V::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_else(|| vec!["sat".into(), "sun".into()]);
        let excl_wknd = cp
            .get("exclude_weekends")
            .and_then(V::as_bool)
            .unwrap_or(true);
        let hard_end = cp
            .get("hard_end_dates")
            .and_then(V::as_bool)
            .unwrap_or(false);
        let ttc = cp
            .get("time_to_complete_calendar_days")
            .and_then(V::as_i64)
            .map(|v| v as i32);

        let existing: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM course_paces
             WHERE course_id=$1 AND course_section_id IS NULL AND user_id IS NULL
               AND (migration_id=$2 OR workflow_state=$3)
               AND workflow_state<>'deleted'
             ORDER BY CASE WHEN migration_id=$2 THEN 0 ELSE 1 END, id ASC
             LIMIT 1",
        )
        .bind(state.context_id)
        .bind(mig_id)
        .bind(wf)
        .fetch_optional(pool)
        .await?;

        let cpid = if let Some(id) = existing {
            sqlx::query(
                "UPDATE course_paces
                 SET workflow_state=$2, end_date=$3, published_at=$4, exclude_weekends=$5,
                     hard_end_dates=$6, selected_days_to_skip=$7,
                     time_to_complete_calendar_days=$8, migration_id=$9, updated_at=$10
                 WHERE id=$1",
            )
            .bind(id)
            .bind(wf)
            .bind(end_date)
            .bind(published_at)
            .bind(excl_wknd)
            .bind(hard_end)
            .bind(&skip_days)
            .bind(ttc)
            .bind(mig_id)
            .bind(state.now)
            .execute(pool)
            .await?;
            id
        } else {
            sqlx::query_scalar(
                "INSERT INTO course_paces
                 (course_id, workflow_state, end_date, published_at, exclude_weekends,
                  hard_end_dates, selected_days_to_skip, time_to_complete_calendar_days,
                  migration_id, root_account_id, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $11) RETURNING id",
            )
            .bind(state.context_id)
            .bind(wf)
            .bind(end_date)
            .bind(published_at)
            .bind(excl_wknd)
            .bind(hard_end)
            .bind(&skip_days)
            .bind(ttc)
            .bind(mig_id)
            .bind(state.root_account_id)
            .bind(state.now)
            .fetch_one(pool)
            .await?
        };
        if let Some(mctx) = state.master_ctx.as_mut() {
            mctx.ensure_child_tag(pool, "CoursePace", cpid, Some(mig_id), state.now)
                .await?;
        }
        let skip_items = if let Some(mctx) = state.master_ctx.as_mut() {
            mctx.is_course_pace_duration_skipped(pool, cpid, mig_id, state.now)
                .await?
        } else {
            false
        };
        if !skip_items {
            for mi in cp
                .get("module_items")
                .and_then(V::as_array)
                .into_iter()
                .flatten()
            {
                let Some(mi_mig) = mi.get("module_item_migration_id").and_then(V::as_str) else {
                    continue;
                };
                let Some(&mod_item_id) = mod_items_by_mig
                    .get(mi_mig)
                    .or_else(|| state.module_items.get(mi_mig))
                else {
                    continue;
                };
                let dur = mi.get("duration").and_then(V::as_i64).unwrap_or(0) as i32;
                let pace_item_mig = mi.get("pace_item_migration_id").and_then(V::as_str);
                let ex_cpmi: Option<i64> = sqlx::query_scalar(
                    "SELECT id FROM course_pace_module_items
                     WHERE course_pace_id=$1 AND module_item_id=$2 LIMIT 1",
                )
                .bind(cpid)
                .bind(mod_item_id)
                .fetch_optional(pool)
                .await?;
                let cpmi_id = if let Some(id) = ex_cpmi {
                    sqlx::query(
                        "UPDATE course_pace_module_items
                         SET duration=$2, migration_id=COALESCE($3, migration_id), updated_at=$4
                         WHERE id=$1",
                    )
                    .bind(id)
                    .bind(dur)
                    .bind(pace_item_mig)
                    .bind(state.now)
                    .execute(pool)
                    .await?;
                    id
                } else {
                    sqlx::query_scalar(
                        "INSERT INTO course_pace_module_items
                         (course_pace_id, module_item_id, duration, migration_id,
                          root_account_id, created_at, updated_at)
                         VALUES ($1, $2, $3, $4, $5, $6, $6) RETURNING id",
                    )
                    .bind(cpid)
                    .bind(mod_item_id)
                    .bind(dur)
                    .bind(pace_item_mig)
                    .bind(state.root_account_id)
                    .bind(state.now)
                    .fetch_one(pool)
                    .await?
                };
                state.record_imported("CoursePaceModuleItem", cpmi_id);
            }
        }
        state.record_imported("CoursePace", cpid);
    }
    Ok(())
}

async fn import_nav_menu_links(
    pool: &PgPool,
    state: &mut ImportState,
    data: &V,
) -> Result<(), JobError> {
    for link in data
        .get("nav_menu_links")
        .and_then(V::as_array)
        .into_iter()
        .flatten()
    {
        let Some(mig_id) = link.get("migration_id").and_then(V::as_str) else {
            continue;
        };
        let label = link.get("label").and_then(V::as_str).unwrap_or_default();
        let url = link.get("url").and_then(V::as_str).unwrap_or_default();
        if label.is_empty() || url.is_empty() {
            continue;
        }
        let existing: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM nav_menu_links WHERE course_id=$1 AND migration_id=$2 LIMIT 1",
        )
        .bind(state.context_id)
        .bind(mig_id)
        .fetch_optional(pool)
        .await?;
        let lid = if let Some(id) = existing {
            sqlx::query("UPDATE nav_menu_links SET label=$2, url=$3, updated_at=$4 WHERE id=$1")
                .bind(id)
                .bind(label)
                .bind(url)
                .bind(state.now)
                .execute(pool)
                .await?;
            id
        } else {
            sqlx::query_scalar(
                "INSERT INTO nav_menu_links
                 (course_id, label, url, workflow_state, course_nav, migration_id,
                  root_account_id, created_at, updated_at)
                 VALUES ($1, $2, $3, 'active', true, $4, $5, $6, $6) RETURNING id",
            )
            .bind(state.context_id)
            .bind(label)
            .bind(url)
            .bind(mig_id)
            .bind(state.root_account_id)
            .bind(state.now)
            .fetch_one(pool)
            .await?
        };
        state.nav_menu_links.insert(mig_id.to_string(), lid);
        state.record_imported("NavMenuLink", lid);
    }
    Ok(())
}

async fn import_course_settings(
    pool: &PgPool,
    state: &mut ImportState,
    data: &V,
    wiki_id: i64,
) -> Result<(), JobError> {
    let Some(cs) = data.get("course").and_then(V::as_object) else {
        return Ok(());
    };
    if cs.is_empty() || (cs.len() == 1 && cs.contains_key("syllabus_body")) {
        return Ok(());
    }
    let gs_id = cs
        .get("grading_standard_identifier_ref")
        .and_then(V::as_str)
        .and_then(|m| state.grading_standards.get(m).copied());

    // Build `tab_configuration` YAML matching `CourseContentImporter.build_tab_config`
    let tab_config_yaml: Option<String> = if let Some(tabs) =
        cs.get("tab_configuration").and_then(V::as_array)
    {
        let mut out_tabs: Vec<R> = Vec::new();
        for tab in tabs {
            let Some(obj) = tab.as_object() else {
                continue;
            };
            let Some(raw_id) = obj.get("id") else {
                continue;
            };
            let resolved_id: Option<R> = match raw_id {
                V::Number(n) => n.as_i64().map(R::Int),
                V::String(s) => {
                    if let Some(mig) = s.strip_prefix("context_external_tool_") {
                        let mapped = state.external_tools.get(mig).copied();
                        let mapped = match mapped {
                            Some(id) => Some(id),
                            None => sqlx::query_scalar::<_, i64>(
                                "SELECT id FROM context_external_tools
                                 WHERE context_type='Course' AND context_id=$1 AND migration_id=$2
                                   AND workflow_state<>'deleted'
                                 LIMIT 1",
                            )
                            .bind(state.context_id)
                            .bind(mig)
                            .fetch_optional(pool)
                            .await?,
                        };
                        mapped.map(|id| R::Str(format!("context_external_tool_{id}")))
                    } else if let Some(mig) = s.strip_prefix("nav_menu_link_") {
                        state
                            .nav_menu_links
                            .get(mig)
                            .copied()
                            .map(|id| R::Str(format!("nav_menu_link_{id}")))
                    } else {
                        Some(R::Str(s.clone()))
                    }
                }
                _ => None,
            };
            let Some(id_ruby) = resolved_id else {
                continue;
            };
            let mut entries = Vec::new();
            for (k, v) in obj {
                if k == "id" {
                    entries.push((R::Str("id".into()), id_ruby.clone()));
                } else {
                    entries.push((R::Str(k.clone()), json_to_ruby(v)));
                }
            }
            // migration data is indifferent, and `tab.merge` keeps it so
            out_tabs.push(R::HashWithIndifferentAccess(entries));
        }
        Some(encode_ruby(&R::Array(out_tabs)))
    } else {
        None
    };

    // Merge clonable `courses.settings` YAML entries (symbol keys)
    let cur_settings_raw: Option<String> =
        sqlx::query_scalar::<_, Option<String>>("SELECT settings FROM courses WHERE id=$1")
            .bind(state.context_id)
            .fetch_optional(pool)
            .await?
            .flatten();
    let mut settings_entries = yaml_hash_entries_lenient(cur_settings_raw.as_deref());
    let mut settings_changed = false;
    let set_sym = |entries: &mut Vec<(R, R)>, key: &str, val: R| {
        if let Some((_, existing)) = entries
            .iter_mut()
            .find(|(k, _)| matches!(k, R::Symbol(s) | R::Str(s) if s == key))
        {
            *existing = val;
        } else {
            entries.push((R::Symbol(key.to_string()), val));
        }
    };
    // `Course.clonable_attributes` order (`settings.slice(*atts)`); the
    // last three are set outside that list
    for key in [
        "is_public_to_auth_users",
        "public_syllabus",
        "public_syllabus_to_auth",
        "syllabus_course_summary",
        "lock_all_announcements",
        "show_total_grade_as_points",
        "allow_final_grade_override",
        "filter_speed_grader_by_student_group",
        "hide_final_grade",
        "hide_distribution_graphs",
        "allow_student_anonymous_discussion_topics",
        "allow_student_discussion_topics",
        "allow_student_discussion_editing",
        "allow_student_discussion_reporting",
        "organize_epub_by_content_type",
        "enable_offline_web_export",
        "usage_rights_required",
        "restrict_student_future_view",
        "restrict_student_past_view",
        "restrict_quantitative_data",
        "conditional_release",
        "allow_student_assignment_edits",
        "enable_course_paces",
        "hide_sections_on_course_users_page",
    ] {
        if let Some(b) = cs.get(key).and_then(V::as_bool) {
            set_sym(&mut settings_entries, key, R::Bool(b));
            settings_changed = true;
        }
    }
    for key in [
        "course_color",
        "alt_name",
        "default_due_time",
        "image_url",
        "banner_image_url",
        "overridden_course_visibility",
    ] {
        if let Some(s) = cs.get(key).and_then(V::as_str).filter(|s| !s.is_empty()) {
            set_sym(&mut settings_entries, key, R::Str(s.to_string()));
            settings_changed = true;
        }
    }
    let new_settings_yaml = if settings_changed {
        Some(encode_ruby(&R::Hash(settings_entries)))
    } else {
        None
    };

    sqlx::query(
        "UPDATE courses
         SET default_view = COALESCE($2, default_view),
             group_weighting_scheme = COALESCE($3, group_weighting_scheme),
             grading_standard_id = COALESCE($4, grading_standard_id),
             is_public = COALESCE($5, is_public),
             allow_student_wiki_edits = COALESCE($6, allow_student_wiki_edits),
             allow_wiki_comments = COALESCE($7, allow_wiki_comments),
             allow_student_forum_attachments = COALESCE($8, allow_student_forum_attachments),
             open_enrollment = COALESCE($9, open_enrollment),
             self_enrollment = COALESCE($10, self_enrollment),
             restrict_enrollments_to_course_dates = COALESCE($11, restrict_enrollments_to_course_dates),
             license = COALESCE($12, license),
             locale = COALESCE($13, locale),
             time_zone = COALESCE($14, time_zone),
             tab_configuration = COALESCE($15, tab_configuration),
             settings = COALESCE($16, settings),
             allow_student_organized_groups = COALESCE($17, allow_student_organized_groups),
             indexed = COALESCE($18, indexed),
             show_public_context_messages = COALESCE($19, show_public_context_messages),
             default_wiki_editing_roles = COALESCE($20, default_wiki_editing_roles),
             show_announcements_on_home_page = COALESCE($21, show_announcements_on_home_page),
             home_page_announcement_limit = COALESCE($22, home_page_announcement_limit),
             updated_at = $23
         WHERE id = $1",
    )
    .bind(state.context_id)
    .bind(cs.get("default_view").and_then(V::as_str))
    .bind(cs.get("group_weighting_scheme").and_then(V::as_str))
    .bind(gs_id)
    .bind(cs.get("is_public").and_then(V::as_bool))
    .bind(cs.get("allow_student_wiki_edits").and_then(V::as_bool))
    .bind(cs.get("allow_wiki_comments").and_then(V::as_bool))
    .bind(cs.get("allow_student_forum_attachments").and_then(V::as_bool))
    .bind(cs.get("open_enrollment").and_then(V::as_bool))
    .bind(cs.get("self_enrollment").and_then(V::as_bool))
    .bind(cs.get("restrict_enrollments_to_course_dates").and_then(V::as_bool))
    .bind(cs.get("license").and_then(V::as_str))
    .bind(cs.get("locale").and_then(V::as_str))
    .bind(cs.get("time_zone").and_then(V::as_str))
    .bind(tab_config_yaml.as_deref())
    .bind(new_settings_yaml.as_deref())
    .bind(cs.get("allow_student_organized_groups").and_then(V::as_bool))
    .bind(cs.get("indexed").and_then(V::as_bool))
    .bind(cs.get("show_public_context_messages").and_then(V::as_bool))
    .bind(cs.get("default_wiki_editing_roles").and_then(V::as_str))
    .bind(cs.get("show_announcements_on_home_page").and_then(V::as_bool))
    .bind(cs.get("home_page_announcement_limit").and_then(V::as_i64).map(|v| v as i32))
    .bind(state.now)
    .execute(pool)
    .await?;

    if cs.get("lock_all_announcements").and_then(V::as_bool) == Some(true) {
        sqlx::query(
            "UPDATE discussion_topics
             SET locked = true
             WHERE context_type='Course' AND context_id=$1
               AND type='Announcement' AND workflow_state='active'",
        )
        .bind(state.context_id)
        .execute(pool)
        .await?;
    }

    if let Some(dpp) = cs.get("default_post_policy") {
        let pm = dpp
            .get("post_manually")
            .and_then(V::as_bool)
            .unwrap_or(false);
        let existing: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM post_policies WHERE course_id=$1 AND assignment_id IS NULL LIMIT 1",
        )
        .bind(state.context_id)
        .fetch_optional(pool)
        .await?;
        if let Some(id) = existing {
            sqlx::query("UPDATE post_policies SET post_manually=$2, updated_at=$3 WHERE id=$1 AND post_manually IS DISTINCT FROM $2")
                .bind(id)
                .bind(pm)
                .bind(state.now)
                .execute(pool)
                .await?;
        } else {
            sqlx::query(
                "INSERT INTO post_policies
                 (course_id, assignment_id, post_manually, root_account_id, created_at, updated_at)
                 VALUES ($1, NULL, $2, $3, $4, $4)",
            )
            .bind(state.context_id)
            .bind(pm)
            .bind(state.root_account_id)
            .bind(state.now)
            .execute(pool)
            .await?;
        }
    }

    // Update front page if master course or default_view set
    if cs.get("default_view").is_some() {
        if let Some(wikis) = data.get("wikis").and_then(V::as_array) {
            if let Some(fp) = wikis.iter().find(|w| w.get("front_page").and_then(V::as_bool) == Some(true)) {
                if let Some(mig) = fp.get("migration_id").and_then(V::as_str) {
                    if let Some((_, url)) = state.wiki_pages.get(mig) {
                        sqlx::query(
                            "UPDATE wikis SET front_page_url=$2, has_no_front_page=false, updated_at=$3 WHERE id=$1",
                        )
                        .bind(wiki_id)
                        .bind(url)
                        .bind(state.now)
                        .execute(pool)
                        .await?;
                    }
                }
            }
        }
    }
    Ok(())
}

async fn import_late_policy(pool: &PgPool, state: &mut ImportState, data: &V) -> Result<(), JobError> {
    let Some(lp) = data.get("late_policy").and_then(V::as_object) else {
        return Ok(());
    };
    if lp.is_empty() {
        // `{}` is truthy: `build_late_policy` with the column defaults, then `save!`
        sqlx::query(
            "INSERT INTO late_policies (course_id, root_account_id, created_at, updated_at)
             SELECT $1, $2, $3, $3 WHERE NOT EXISTS (SELECT 1 FROM late_policies WHERE course_id=$1)",
        )
        .bind(state.context_id)
        .bind(state.root_account_id)
        .bind(state.now)
        .execute(pool)
        .await?;
        return Ok(());
    }
    let m_en = lp.get("missing_submission_deduction_enabled").and_then(V::as_bool).unwrap_or(false);
    let m_ded = lp.get("missing_submission_deduction").and_then(V::as_str).and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
    let l_en = lp.get("late_submission_deduction_enabled").and_then(V::as_bool).unwrap_or(false);
    let l_ded = lp.get("late_submission_deduction").and_then(V::as_str).and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
    let l_int = lp.get("late_submission_interval").and_then(V::as_str).unwrap_or("day");
    let min_en = lp.get("late_submission_minimum_percent_enabled").and_then(V::as_bool).unwrap_or(false);
    let min_pct = lp.get("late_submission_minimum_percent").and_then(V::as_str).and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);

    let existing: Option<i64> =
        sqlx::query_scalar("SELECT id FROM late_policies WHERE course_id=$1 LIMIT 1")
            .bind(state.context_id)
            .fetch_optional(pool)
            .await?;
    if let Some(id) = existing {
        sqlx::query(
            "UPDATE late_policies
             SET missing_submission_deduction_enabled=$2, missing_submission_deduction=$3,
                 late_submission_deduction_enabled=$4, late_submission_deduction=$5,
                 late_submission_interval=$6, late_submission_minimum_percent_enabled=$7,
                 late_submission_minimum_percent=$8, updated_at=$9
             WHERE id=$1",
        )
        .bind(id)
        .bind(m_en)
        .bind(m_ded)
        .bind(l_en)
        .bind(l_ded)
        .bind(l_int)
        .bind(min_en)
        .bind(min_pct)
        .bind(state.now)
        .execute(pool)
        .await?;
    } else {
        sqlx::query(
            "INSERT INTO late_policies
             (course_id, missing_submission_deduction_enabled, missing_submission_deduction,
              late_submission_deduction_enabled, late_submission_deduction, late_submission_interval,
              late_submission_minimum_percent_enabled, late_submission_minimum_percent,
              root_account_id, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $10)",
        )
        .bind(state.context_id)
        .bind(m_en)
        .bind(m_ded)
        .bind(l_en)
        .bind(l_ded)
        .bind(l_int)
        .bind(min_en)
        .bind(min_pct)
        .bind(state.root_account_id)
        .bind(state.now)
        .execute(pool)
        .await?;
    }
    Ok(())
}

// =========================================================================
// Content Link Resolution & Attachment Associations
// =========================================================================

/// CanvasImportedHtmlConverter#rewrite_item_version! replaces the current
/// model after update_columns. Reload after module locks, before associations.
async fn rewrite_item_version(
    conn: &mut canvas_db::PgConnection,
    table: &'static str,
    kind: &str,
    id: i64,
) -> Result<(), JobError> {
    let version: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM versions WHERE versionable_type=$1 AND versionable_id=$2
         ORDER BY number DESC LIMIT 1 FOR UPDATE",
    ).bind(kind).bind(id).fetch_optional(&mut *conn).await?;
    let Some(version) = version else { return Ok(()) };
    let attrs = if table == "wiki_pages" {
        let page = sqlx::query_as("SELECT * FROM wiki_pages WHERE id=$1")
            .bind(id).fetch_one(&mut *conn).await?;
        canvas_web_core::routes::pages::json::page_version_attrs(&page, None)
    } else {
        assignment_versions::load_row_attrs(conn, table, id)
            .await.map_err(|e| JobError::new(format!("{e:?}")))?
    };
    sqlx::query("UPDATE versions SET yaml=$2 WHERE id=$1 AND versionable_type=$3 AND versionable_id=$4")
        .bind(version).bind(attrs.reloaded_version_yaml()).bind(kind).bind(id)
        .execute(conn).await?;
    Ok(())
}

async fn resolve_all_content_links(pool: &PgPool, state: &mut ImportState) -> Result<(), JobError> {
    if state.html_targets.is_empty() {
        return Ok(());
    }
    let mut resolver = ImportLinkResolver::load_from_course(pool, state.context_id).await?;
    let targets = std::mem::take(&mut state.html_targets);
    for target in targets {
        let (resolved, changed) = resolver.resolve_html(
            &target.html,
            target.context_type,
            target.id,
            target.column,
        );
        if changed {
            let mut tx = pool.begin().await?;
            let sql = format!("UPDATE {} SET {}=$2 WHERE id=$1", target.table, target.column);
            sqlx::query(&sql).bind(target.id).bind(&resolved).execute(&mut *tx).await?;
            if matches!(target.table, "assignments" | "quizzes" | "wiki_pages") {
                rewrite_item_version(&mut tx, target.table, target.context_type, target.id).await?;
            }
            // Graded topics and quizzes also store their HTML on the assignment.
            if matches!(target.table, "discussion_topics" | "quizzes") {
                let sql = format!(
                    "UPDATE assignments SET description=$2
                     WHERE id=(SELECT assignment_id FROM {} WHERE id=$1)
                       AND description=$3 RETURNING id", target.table
                );
                if let Some(id) = sqlx::query_scalar(&sql).bind(target.id).bind(&resolved)
                    .bind(&target.html).fetch_optional(&mut *tx).await?
                {
                    rewrite_item_version(&mut tx, "assignments", "Assignment", id).await?;
                }
            }
            tx.commit().await?;
        }
    }
    // CanvasImportedHtmlConverter visits the syllabus first, then groups
    // imported items by class in insertion order.
    resolver.linked_attachments.sort_by_key(|(kind, _, _)| {
        if kind == "Course" { 0 } else {
            1 + state.imported_order.iter().position(|k| k == kind).unwrap_or(state.imported_order.len())
        }
    });
    for (owner_type, owner_id, att_id) in resolver.linked_attachments {
        let exists: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM attachment_associations
             WHERE attachment_id=$1 AND context_type=$2 AND context_id=$3 LIMIT 1",
        )
        .bind(att_id)
        .bind(&owner_type)
        .bind(owner_id)
        .fetch_optional(pool)
        .await?;
        if exists.is_none() {
            sqlx::query(
                "INSERT INTO attachment_associations
                 (attachment_id, context_type, context_id, root_account_id, created_at, updated_at, user_id)
                 VALUES ($1, $2, $3, $4, NOW(), NOW(), $5)",
            )
            .bind(att_id)
            .bind(&owner_type)
            .bind(owner_id)
            .bind(state.root_account_id)
            .bind(state.user_id.filter(|_| owner_type == "Assignment"))
            .execute(pool)
            .await?;
        }
    }
    if !resolver.missing_links.is_empty() {
        state
            .warnings
            .push("Missing links found in imported content".to_string());
    }
    Ok(())
}

// =========================================================================
// Post-Import Helpers (Blueprint helpers live in cartridge::blueprint)
// =========================================================================

async fn insert_imported_into_module(
    pool: &PgPool,
    state: &ImportState,
    module_id: i64,
) -> Result<(), JobError> {
    let ctx_code = format!("course_{}", state.context_id);
    let mut pos: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(position), 0) FROM content_tags WHERE context_module_id=$1 AND workflow_state<>'deleted'",
    )
    .bind(module_id)
    .fetch_one(pool)
    .await?;
    for (ctype, ids) in [
        ("Assignment", state.imported_assets.get("Assignment")),
        ("WikiPage", state.imported_assets.get("WikiPage")),
        ("DiscussionTopic", state.imported_assets.get("DiscussionTopic")),
        ("Quizzes::Quiz", state.imported_assets.get("Quizzes::Quiz")),
    ] {
        for &cid in ids.into_iter().flatten() {
            pos += 1;
            sqlx::query(
                "INSERT INTO content_tags
                 (content_type, content_id, context_type, context_id, context_code,
                  tag_type, context_module_id, position, workflow_state, root_account_id,
                  created_at, updated_at)
                 VALUES ($1, $2, 'Course', $3, $4, 'context_module', $5, $6, 'active', $7, $8, $8)",
            )
            .bind(ctype)
            .bind(cid)
            .bind(state.context_id)
            .bind(&ctx_code)
            .bind(module_id)
            .bind(pos)
            .bind(state.root_account_id)
            .bind(state.now)
            .execute(pool)
            .await?;
        }
    }
    Ok(())
}

async fn move_imported_to_assignment_group(
    pool: &PgPool,
    state: &ImportState,
    ag_id: i64,
) -> Result<(), JobError> {
    if let Some(asgn_ids) = state.imported_assets.get("Assignment") {
        sqlx::query(
            "UPDATE assignments SET assignment_group_id=$2, updated_at=$3 WHERE id = ANY($1)",
        )
        .bind(asgn_ids)
        .bind(ag_id)
        .bind(state.now)
        .execute(pool)
        .await?;
    }
    if let Some(quiz_ids) = state.imported_assets.get("Quizzes::Quiz") {
        sqlx::query(
            "UPDATE quizzes SET assignment_group_id=$2, updated_at=$3 WHERE id = ANY($1)",
        )
        .bind(quiz_ids)
        .bind(ag_id)
        .bind(state.now)
        .execute(pool)
        .await?;
    }
    Ok(())
}

/// `ContentTag#update_could_be_locked` (before_save): the tag's content
/// gets `could_be_locked = true` through `update_all`, with no touch.
async fn mark_could_be_locked(pool: &PgPool, content_type: &str, content_id: Option<i64>) -> Result<(), JobError> {
    let table = match content_type {
        "Assignment" => "assignments",
        "Attachment" => "attachments",
        "DiscussionTopic" => "discussion_topics",
        "Quizzes::Quiz" => "quizzes",
        "WikiPage" => "wiki_pages",
        _ => return Ok(()),
    };
    let Some(id) = content_id else { return Ok(()) };
    sqlx::query(&format!("UPDATE {table} SET could_be_locked = true WHERE id = $1"))
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

fn slugify_url(title: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_end_matches('-');
    if trimmed.is_empty() {
        "page".to_string()
    } else {
        trimmed.to_string()
    }
}

// =========================================================================
// 6. `SmartSearch.copy_embeddings` + `SmartSearchable` post-import hooks
// =========================================================================

const SMART_SEARCH_EMBEDDING_VERSION: i32 = 2;

async fn course_search_embedding_version(pool: &PgPool, course_id: i64) -> Result<Option<i32>, JobError> {
    let settings_raw: Option<String> = sqlx::query_scalar(
        "SELECT settings FROM courses WHERE id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?
    .flatten();
    let Some(raw) = settings_raw.as_deref().filter(|s| !s.trim().is_empty()) else {
        return Ok(None);
    };
    let Ok(val) = canvas_core::yaml::decode(raw) else {
        return Ok(None);
    };
    let pairs = match val {
        canvas_core::yaml::Value::Hash(p)
        | canvas_core::yaml::Value::HashWithIndifferentAccess(p) => p,
        _ => return Ok(None),
    };
    for (k, v) in pairs {
        if matches!(k, canvas_core::yaml::Value::Symbol(ref s) | canvas_core::yaml::Value::Str(ref s) if s == "search_embedding_version")
        {
            if let canvas_core::yaml::Value::Int(n) = v {
                return Ok(Some(n as i32));
            }
        }
    }
    Ok(None)
}

async fn smart_search_available_for_course(
    env: &Env<'_>,
    course_id: i64,
    root_account_id: Option<i64>,
) -> Result<bool, JobError> {
    let flags = canvas_flags::Env {
        pool: env.pool,
        registry: env.flags,
        local: env.local,
        site_admin_id: canvas_db::accounts::special(env.pool, "site_admin")
            .await?
            .map(|a| a.id),
        domain_root_account_id: root_account_id,
    };
    let Some(target) = canvas_flags::Target::load(
        &flags,
        canvas_db::feature_flags::ContextRef::Course(course_id),
    )
    .await?
    else {
        return Ok(false);
    };
    if !flags.feature_enabled(&target, "smart_search").await? {
        return Ok(false);
    }
    match canvas_web_core::routes::discussions::llm_summary::load_bedrock_creds(env.local).await {
        Ok(canvas_web_core::routes::discussions::llm_summary::CredsLookup::Present(c)) => Ok(c.set),
        _ => Ok(false),
    }
}

async fn migration_use_global_identifiers(
    pool: &PgPool,
    cm_id: i64,
    source_course_id: Option<i64>,
) -> Result<bool, JobError> {
    let ce_global: Option<bool> = sqlx::query_scalar(
        "SELECT global_identifiers FROM content_exports
         WHERE content_migration_id = $1
         ORDER BY id DESC LIMIT 1",
    )
    .bind(cm_id)
    .fetch_optional(pool)
    .await?
    .flatten();
    if let Some(g) = ce_global {
        return Ok(g);
    }
    let Some(src_id) = source_course_id else {
        return Ok(false);
    };
    let has_local: bool = sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM content_exports
            WHERE context_type = 'Course' AND context_id = $1
              AND export_type IN ('common_cartridge', 'course_copy', 'master_course_copy', 'qti', 'quizzes2')
              AND global_identifiers = false
        )",
    )
    .bind(src_id)
    .fetch_one(pool)
    .await?;
    Ok(!has_local)
}

fn parse_imported_id_list(val: &V) -> Vec<i64> {
    match val {
        V::String(s) => s
            .split(',')
            .filter_map(|p| p.trim().parse::<i64>().ok())
            .filter(|id| *id > 0)
            .collect(),
        V::Array(arr) => arr.iter().filter_map(V::as_i64).filter(|id| *id > 0).collect(),
        V::Number(n) => n.as_i64().filter(|id| *id > 0).into_iter().collect(),
        _ => Vec::new(),
    }
}

/// Exact port of `SmartSearch.copy_embeddings(content_migration)` (`lib/smart_search.rb:237-275`)
/// and `ContentMigration#imported_asset_id_map` (`app/models/content_migration.rb:1601-1644`).
pub async fn copy_smart_search_embeddings(env: &Env<'_>, cm_id: i64) -> Result<(), JobError> {
    let Some(cm) = mdb::content_migration_by_id(env.pool, cm_id).await? else {
        return Ok(());
    };
    let for_course_copy = matches!(
        cm.migration_type.as_deref(),
        Some("course_copy_importer" | "master_course_import")
    );
    if cm.workflow_state != "imported"
        || !for_course_copy
        || cm.context_type.as_deref() != Some("Course")
    {
        return Ok(());
    }
    let Some(source_course_id) = cm.source_course_id else {
        return Ok(());
    };
    if course_search_embedding_version(env.pool, source_course_id).await?
        != Some(SMART_SEARCH_EMBEDDING_VERSION)
    {
        return Ok(());
    }
    let dest_root_account_id: i64 = sqlx::query_scalar(
        "SELECT root_account_id FROM courses WHERE id = $1",
    )
    .bind(cm.context_id)
    .fetch_optional(env.pool)
    .await?
    .or(cm.root_account_id)
    .unwrap_or(1);
    if !smart_search_available_for_course(env, cm.context_id, Some(dest_root_account_id)).await? {
        return Ok(());
    }

    let settings = parse_settings_json(cm.migration_settings.as_deref());
    let Some(imported_assets) = settings.get("imported_assets").and_then(V::as_object) else {
        return Ok(());
    };

    let master_template_id: Option<i64> =
        if cm.migration_type.as_deref() == Some("master_course_import") {
            if let Some(sub_id) = cm.child_subscription_id {
                sqlx::query_scalar(
                    "SELECT master_template_id FROM master_courses_child_subscriptions WHERE id = $1",
                )
                .bind(sub_id)
                .fetch_optional(env.pool)
                .await?
            } else {
                None
            }
        } else {
            None
        };
    let global_ids = master_template_id.is_some()
        || migration_use_global_identifiers(env.pool, cm.id, Some(source_course_id)).await?;
    let global_base = canvas_web_core::session_sync::global_base(env.pool)
        .await
        .unwrap_or(0);
    let now = env.now();

    let specs: &[(&str, &str, &str, &str, &str, &str)] = &[
        (
            "Assignment",
            "assignments",
            "",
            "assignment",
            "assignment_embeddings",
            "assignment_id",
        ),
        (
            "DiscussionTopic",
            "discussion_topics",
            "AND type IS NULL",
            "discussion_topic",
            "discussion_topic_embeddings",
            "discussion_topic_id",
        ),
        (
            "Announcement",
            "discussion_topics",
            "AND type = 'Announcement'",
            "discussion_topic",
            "discussion_topic_embeddings",
            "discussion_topic_id",
        ),
        (
            "WikiPage",
            "wiki_pages",
            "",
            "wiki_page",
            "wiki_page_embeddings",
            "wiki_page_id",
        ),
    ];

    for &(asset_type, table, extra_where, prefix, emb_table, fk) in specs {
        let Some(raw_ids) = imported_assets.get(asset_type) else {
            continue;
        };
        let dest_ids = parse_imported_id_list(raw_ids);
        if dest_ids.is_empty() {
            continue;
        }
        let table_exists: bool =
            sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
                .bind(emb_table)
                .fetch_one(env.pool)
                .await?;
        if !table_exists {
            continue;
        }

        let dest_sql = format!(
            "SELECT migration_id, id FROM {table}
             WHERE context_type = 'Course' AND context_id = $1
               AND id = ANY($2) AND migration_id IS NOT NULL {extra_where}"
        );
        let dest_rows: Vec<(String, i64)> = sqlx::query_as(&dest_sql)
            .bind(cm.context_id)
            .bind(&dest_ids)
            .fetch_all(env.pool)
            .await?;
        if dest_rows.is_empty() {
            continue;
        }
        let mig_to_dest: HashMap<String, i64> = dest_rows.into_iter().collect();

        let mut src_to_dest: Vec<(i64, i64)> = Vec::new();
        if let Some(tmpl_id) = master_template_id {
            let mig_keys: Vec<String> = mig_to_dest.keys().cloned().collect();
            let tag_rows: Vec<(i64, String)> = sqlx::query_as(
                "SELECT content_id, migration_id FROM master_courses_master_content_tags
                 WHERE master_template_id = $1 AND migration_id = ANY($2)",
            )
            .bind(tmpl_id)
            .bind(&mig_keys)
            .fetch_all(env.pool)
            .await?;
            for (src_id, mig_id) in tag_rows {
                if let Some(&dest_id) = mig_to_dest.get(&mig_id) {
                    src_to_dest.push((src_id, dest_id));
                }
            }
        } else {
            let src_sql = format!(
                "SELECT id FROM {table}
                 WHERE context_type = 'Course' AND context_id = $1 {extra_where}"
            );
            let src_ids: Vec<i64> = sqlx::query_scalar(&src_sql)
                .bind(source_course_id)
                .fetch_all(env.pool)
                .await?;
            for src_id in src_ids {
                let local_key = super::manifest::key(&format!("{prefix}_{src_id}"), "", global_ids);
                let dest_id = mig_to_dest.get(&local_key).copied().or_else(|| {
                    if global_ids && global_base > 0 {
                        let global_key = super::manifest::key(
                            &format!("{prefix}_{}", global_base + src_id),
                            "",
                            true,
                        );
                        mig_to_dest.get(&global_key).copied()
                    } else {
                        None
                    }
                });
                if let Some(did) = dest_id {
                    src_to_dest.push((src_id, did));
                }
            }
        }

        if src_to_dest.is_empty() {
            continue;
        }

        let mapped_dest_ids: Vec<i64> = src_to_dest.iter().map(|(_, d)| *d).collect();
        let del_sql = format!(
            "DELETE FROM {emb_table} WHERE version = $1 AND {fk} = ANY($2)"
        );
        sqlx::query(&del_sql)
            .bind(SMART_SEARCH_EMBEDDING_VERSION)
            .bind(&mapped_dest_ids)
            .execute(env.pool)
            .await?;

        let ins_sql = format!(
            "INSERT INTO {emb_table} (embedding, {fk}, version, root_account_id, created_at, updated_at)
             SELECT embedding, $2, $3, $4, $5, $5
             FROM {emb_table}
             WHERE version = $3 AND {fk} = $1
             ORDER BY id ASC"
        );
        for (src_id, dest_id) in src_to_dest {
            sqlx::query(&ins_sql)
                .bind(src_id)
                .bind(dest_id)
                .bind(SMART_SEARCH_EMBEDDING_VERSION)
                .bind(dest_root_account_id)
                .bind(now)
                .execute(env.pool)
                .await?;
        }
    }

    Ok(())
}

/// Mirrors `SmartSearchable#after_save :generate_embeddings` (`lib/smart_searchable.rb:47,68-86`)
/// when importing into a course with `smart_search` enabled and no up-to-date source embeddings
/// to copy (`MasterCourses::Restrictor#mark_as_importing!` sets `skip_embeddings = true` only
/// when `cm.for_course_copy? && SmartSearch.up_to_date?(cm.source_course)`).
async fn enqueue_smart_search_embeddings_if_needed(
    env: &Env<'_>,
    cm: &Migration,
    state: &ImportState,
) -> Result<(), JobError> {
    let for_course_copy = matches!(
        cm.migration_type.as_deref(),
        Some("course_copy_importer" | "master_course_import")
    );
    if for_course_copy {
        if let Some(src_id) = cm.source_course_id {
            if course_search_embedding_version(env.pool, src_id).await?
                == Some(SMART_SEARCH_EMBEDDING_VERSION)
                && smart_search_available_for_course(env, src_id, Some(state.root_account_id))
                    .await?
            {
                return Ok(());
            }
        }
    }
    if !smart_search_available_for_course(env, cm.context_id, Some(state.root_account_id)).await? {
        return Ok(());
    }

    let shard_id = canvas_jobs::ruby::shard_id_from_default(
        canvas_db::default_shard_id(env.pool).await.unwrap_or(0),
    );
    let opts = canvas_jobs::ruby::RubyOptions {
        priority: canvas_jobs::queue::priority::LOW,
        shard_id,
        ..Default::default()
    };
    let mut conn = env.pool.acquire().await?;
    let now = env.now();

    for (class_name, table) in [
        ("Assignment", "assignments"),
        ("DiscussionTopic", "discussion_topics"),
        ("Announcement", "discussion_topics"),
        ("WikiPage", "wiki_pages"),
    ] {
        let Some(ids) = state.imported_assets.get(class_name) else {
            continue;
        };
        if ids.is_empty() {
            continue;
        }
        let active_sql = format!(
            "SELECT id FROM {table} WHERE id = ANY($1) AND workflow_state <> 'deleted' ORDER BY id ASC"
        );
        let active_ids: Vec<i64> = sqlx::query_scalar(&active_sql)
            .bind(ids)
            .fetch_all(env.pool)
            .await?;
        for id in active_ids {
            let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
                canvas_jobs::ruby::PerformableMethod::on_record(
                    class_name,
                    id,
                    "generate_embeddings",
                )
                .sender(canvas_jobs::ruby::Sender::Bypass),
            );
            canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
                .await
                .map_err(|e| JobError::new(format!("enqueue generate_embeddings: {e:?}")))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod date_shift_tests {
    use super::*;

    #[test]
    fn copy_rejects_conflicting_plugin_boolean_options() {
        for option in ["shift_dates", "remove_dates"] {
            assert!(!cm_valid(&serde_json::json!({
                "date_shift_options": { (option): "Y" }, "send_item_notifications": "True"
            })));
        }
        assert!(!cm_valid(&serde_json::json!({
            "date_shift_options": {"shift_dates": "t", "remove_dates": 1}
        })));
        assert!(cm_valid(&serde_json::json!({
            "date_shift_options": {"shift_dates": true, "remove_dates": "off"},
            "send_item_notifications": "0"
        })));
    }
}
