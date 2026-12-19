//! Full `ContentExport#export` implementation covering all export types:
//! `common_cartridge`, `course_copy`, `master_course_copy`, `course_template_copy`,
//! `qti`, `zip`, `user_data`, and `quizzes2`.
use super::links::ExportLinkContext;
use super::{Manifest, Resource, Version, key_on_shard};
use canvas_core::yaml::{RubyValue as R, encode_ruby};
use canvas_db::files_store as files;
use canvas_flags::{Env as FlagEnv, Registry as FlagRegistry, policy::PolicyFlags};
use canvas_jobs::{
    progress::{self, Event},
    worker::{Env, JobError},
};
use canvas_policy::{
    Policy,
    files_facts::{FileContext, FilesScope, load_files},
    ids::{AccountId, CourseId, UserId},
};
use canvas_web_core::{
    file_store as fs,
    redirect::html_escape,
    routes::{calendar::tz::CalTz, migrations as settings},
    stringex::to_url,
};
use chrono::{Datelike, NaiveDate, NaiveDateTime, Timelike};
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::io::{Cursor, Write as _};
use zip::{ZipWriter, write::SimpleFileOptions};

const CANVAS_NS: &str = "http://canvas.instructure.com/xsd/cccv1p0";
const XSD_URI: &str = "https://canvas.instructure.com/xsd/cccv1p0.xsd";
const LOR: &str = "associatedcontent/imscc_xmlv1p1/learning-application-resource";
const DISCUSSION_TOPIC: &str = "imsdt_xmlv1p1";
const WEB_LINK: &str = "imswl_xmlv1p1";
const BASIC_LTI: &str = "imsbasiclti_xmlv1p0";
const ASSESSMENT_TYPE: &str = "imsqti_xmlv1p2/imscc_xmlv1p1/assessment";
const QTI_ASSESSMENT_TYPE: &str = "imsqti_xmlv1p2";

const PANDA_JOKE: &str = "Q: What did the panda say when he was forced out of his natural habitat?\nA: This is un-BEAR-able\n";

#[derive(Clone, Debug)]
pub struct ExportRow {
    pub id: i64,
    pub user_id: Option<i64>,
    pub attachment_id: Option<i64>,
    pub export_type: String,
    pub settings: Option<String>,
    pub progress: Option<f64>,
    pub workflow_state: String,
    pub content_migration_id: Option<i64>,
    pub context_type: String,
    pub context_id: i64,
    pub global_identifiers: bool,
}

pub struct ExportResult {
    pub workflow_state: String,
    pub attachment_id: Option<i64>,
    pub referenced_file_ids: Vec<i64>,
}

pub async fn load_content_export(pool: &PgPool, id: i64) -> Result<Option<ExportRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT id, user_id, attachment_id, export_type, settings, progress, workflow_state,
                content_migration_id, context_type, context_id, COALESCE(global_identifiers, false) AS global_identifiers
         FROM content_exports WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| ExportRow {
        id: r.get("id"),
        user_id: r.get("user_id"),
        attachment_id: r.get("attachment_id"),
        export_type: r.get::<Option<String>, _>("export_type").unwrap_or_default(),
        settings: r.get("settings"),
        progress: r.get("progress"),
        workflow_state: r.get("workflow_state"),
        content_migration_id: r.get("content_migration_id"),
        context_type: r.get::<Option<String>, _>("context_type").unwrap_or_default(),
        context_id: r.get("context_id"),
        global_identifiers: r.get("global_identifiers"),
    }))
}

fn capture_export_job_id(raw: Option<&str>, job_id: i64) -> String {
    let mut entries = settings::yaml_hash_entries(raw);
    let hwia = raw
        .is_some_and(|s| s.starts_with("--- !ruby/hash:ActiveSupport::HashWithIndifferentAccess"));
    if hwia || settings::hash_get(&entries, "job_id").is_some() {
        settings::hash_set_str(&mut entries, "job_id", R::Int(job_id));
    } else {
        entries.push((R::Symbol("job_id".into()), R::Int(job_id)));
    }
    if hwia {
        settings::encode_settings(entries)
    } else {
        encode_ruby(&R::Hash(entries))
    }
}

/// `settings[:errors] ||= []`, or `None` when it is already there.
fn with_empty_errors(raw: Option<&str>) -> Option<String> {
    let mut entries = settings::yaml_hash_entries(raw);
    if settings::hash_get(&entries, "errors").is_some() {
        return None;
    }
    let hwia = raw
        .is_some_and(|s| s.starts_with("--- !ruby/hash:ActiveSupport::HashWithIndifferentAccess"));
    if hwia {
        settings::hash_set_str(&mut entries, "errors", R::Array(Vec::new()));
        Some(settings::encode_settings(entries))
    } else {
        entries.push((R::Symbol("errors".into()), R::Array(Vec::new())));
        Some(encode_ruby(&R::Hash(entries)))
    }
}

fn add_export_error_to_settings(raw: Option<&str>, message: &str, err: &str) -> String {
    let mut entries = settings::yaml_hash_entries(raw);
    let hwia = raw
        .is_some_and(|s| s.starts_with("--- !ruby/hash:ActiveSupport::HashWithIndifferentAccess"));
    let mut errors = match settings::hash_get(&entries, "errors") {
        Some(R::Array(a)) => a.clone(),
        _ => Vec::new(),
    };
    errors.push(R::Array(vec![R::Str(message.into()), R::Str(err.into())]));
    settings::hash_set_str(&mut entries, "errors", R::Array(errors));
    if hwia {
        settings::encode_settings(entries)
    } else {
        encode_ruby(&R::Hash(entries))
    }
}

fn ruby_val_to_bool(val: Option<&R>) -> bool {
    match val {
        Some(R::Bool(b)) => *b,
        Some(R::Int(n)) => *n != 0,
        Some(R::Str(s)) | Some(R::Symbol(s)) => {
            let low = s.trim().to_ascii_lowercase();
            if matches!(low.as_str(), "yes" | "y" | "true" | "t" | "on" | "1") {
                true
            } else if matches!(low.as_str(), "no" | "n" | "false" | "f" | "off" | "0" | "") {
                false
            } else {
                low.parse::<i64>().is_ok_and(|n| n != 0)
            }
        }
        _ => false,
    }
}

fn parse_asset_string_id(tag: &str, expected_prefix: &str) -> Option<i64> {
    if let Ok(id) = tag.parse::<i64>() {
        return Some(id);
    }
    tag.strip_prefix(expected_prefix)
        .and_then(|s| s.strip_prefix('_'))
        .and_then(|s| s.parse::<i64>().ok())
}

struct ExportSelection {
    is_selective: bool,
    /// `selected_content.empty?`
    content_empty: bool,
    selected: HashMap<String, HashSet<String>>,
    all_flags: HashSet<String>,
}

impl ExportSelection {
    fn from_export(ce: &ExportRow) -> Self {
        let entries = settings::yaml_hash_entries(ce.settings.as_deref());
        let mut selected: HashMap<String, HashSet<String>> = HashMap::new();
        let mut all_flags: HashSet<String> = HashSet::new();
        let sc_entries = match settings::hash_get(&entries, "selected_content") {
            Some(R::Hash(h) | R::HashWithIndifferentAccess(h)) => h.as_slice(),
            _ => &[],
        };
        for (k, v) in sc_entries {
            let Some(kstr) = (match k {
                R::Str(s) | R::Symbol(s) => Some(s.as_str()),
                _ => None,
            }) else {
                continue;
            };
            let cname = settings::collection_name(kstr);
            match v {
                R::Hash(sub) | R::HashWithIndifferentAccess(sub) => {
                    let entry = selected.entry(cname).or_default();
                    for (sk, sv) in sub {
                        if ruby_val_to_bool(Some(sv)) {
                            if let R::Str(s) | R::Symbol(s) = sk {
                                entry.insert(s.clone());
                            }
                        }
                    }
                }
                _ => {
                    if ruby_val_to_bool(Some(v)) {
                        all_flags.insert(cname);
                    }
                }
            }
        }
        let is_selective = if ce.export_type == "master_course_copy" {
            matches!(
                settings::hash_get(&entries, "master_migration_type"),
                Some(R::Symbol(s) | R::Str(s)) if s == "selective"
            )
        } else {
            !(sc_entries.is_empty() || all_flags.contains("everything"))
        };
        Self {
            is_selective,
            content_empty: sc_entries.is_empty(),
            selected,
            all_flags,
        }
    }

    fn export_symbol(&self, sym: &str) -> bool {
        self.content_empty || self.all_flags.contains(sym) || self.all_flags.contains("everything")
    }

    fn export_object(&self, table: &str, mig_key: &str, is_announcement: bool) -> bool {
        if !self.is_selective {
            return true;
        }
        let eff_table = if is_announcement {
            if self
                .selected
                .get("discussion_topics")
                .is_some_and(|s| s.contains(mig_key))
            {
                return true;
            }
            "announcements"
        } else {
            table
        };
        if self.all_flags.contains(&format!("all_{eff_table}")) {
            return true;
        }
        if eff_table == "assignment_groups" && self.all_flags.contains("all_assignments") {
            return true;
        }
        self.selected
            .get(eff_table)
            .is_some_and(|s| s.contains(mig_key))
    }

    fn add_item(&mut self, table: &str, mig_key: String) {
        if !self.is_selective {
            return;
        }
        self.selected
            .entry(table.to_string())
            .or_default()
            .insert(mig_key);
    }

    fn add_content_type_item(&mut self, content_type: &str, content_id: i64, global: bool, shard_id: i64) {
        if !self.is_selective {
            return;
        }
        let (table, prefix) = match content_type {
            "WikiPage" => ("wiki_pages", "wiki_page"),
            "Assignment" => ("assignments", "assignment"),
            "DiscussionTopic" => ("discussion_topics", "discussion_topic"),
            "Announcement" => ("announcements", "discussion_topic"),
            "Attachment" => ("attachments", "attachment"),
            "Quizzes::Quiz" => ("quizzes", "quizzes:quiz"),
            "ContextExternalTool" => ("context_external_tools", "context_external_tool"),
            _ => return,
        };
        let mig_key = key_on_shard(&format!("{prefix}_{content_id}"), "", global, shard_id);
        self.add_item(table, mig_key);
    }
}

async fn ensure_export_progress(
    pool: &PgPool,
    export_id: i64,
    user_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<Option<i64>, sqlx::Error> {
    let pid: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM progresses WHERE context_type='ContentExport' AND context_id=$1 ORDER BY id DESC LIMIT 1",
    )
    .bind(export_id)
    .fetch_optional(pool)
    .await?;
    let _ = (user_id, now);
    Ok(pid)
}

pub async fn run_content_export(
    env: &Env<'_>,
    export_id: i64,
    job_id: Option<i64>,
    version: Version,
    deletions: Option<&Value>,
) -> Result<ExportResult, JobError> {
    run_content_export_with_master(env, export_id, job_id, version, deletions, None).await
}

pub async fn run_content_export_with_master(
    env: &Env<'_>,
    export_id: i64,
    job_id: Option<i64>,
    version: Version,
    deletions: Option<&Value>,
    master: Option<&mut super::blueprint::MasterExportContext>,
) -> Result<ExportResult, JobError> {
    let mut ce = load_content_export(env.pool, export_id)
        .await?
        .ok_or_else(|| JobError::not_found("ContentExport"))?;
    if ce.workflow_state == "waiting_for_external_tool" {
        return Err(JobError::new(
            "ContentExport::ExternalExportNotCompletedError",
        ));
    }
    if let Some(jid) = job_id {
        let updated = capture_export_job_id(ce.settings.as_deref(), jid);
        sqlx::query("UPDATE content_exports SET settings=$2, updated_at=$3 WHERE id=$1")
            .bind(ce.id)
            .bind(&updated)
            .bind(env.now())
            .execute(env.pool)
            .await?;
        ce.settings = Some(updated);
    }

    let pid = ensure_export_progress(env.pool, ce.id, ce.user_id, env.now()).await?;

    // mark_exporting
    sqlx::query("UPDATE content_exports SET workflow_state='exporting', updated_at=$2 WHERE id=$1")
        .bind(ce.id)
        .bind(env.now())
        .execute(env.pool)
        .await?;
    if let Some(p) = pid {
        let mut conn = env.pool.acquire().await?;
        let _ = progress::fire(&mut conn, p, Event::Start, env.now()).await;
    }

    let store = fs::LocalStore::from_env(env.local).map_err(|e| JobError::new(e.0))?;
    let outcome = match ce.export_type.as_str() {
        "zip" => export_zip(env, &mut ce, &store).await,
        "user_data" => export_user_data(env, &ce, &store).await,
        "quizzes2" => export_quizzes2(env, &ce, &store).await,
        _ => export_course(env, &ce, &store, version, deletions, master).await,
    };

    let is_course_export = !matches!(ce.export_type.as_str(), "zip" | "user_data" | "quizzes2");
    match outcome {
        Ok(res) => {
            if let Some(p) = pid {
                let mut conn = env.pool.acquire().await?;
                sqlx::query("UPDATE progresses SET completion=100, workflow_state='completed', updated_at=$2 WHERE id=$1")
                    .bind(p)
                    .bind(env.now())
                    .execute(&mut *conn)
                    .await?;
            }
            sqlx::query(
                "UPDATE content_exports SET workflow_state=$2, progress=100, attachment_id=COALESCE($3, attachment_id), updated_at=$4 WHERE id=$1",
            )
            .bind(ce.id)
            .bind(&res.workflow_state)
            .bind(res.attachment_id)
            .bind(env.now())
            .execute(env.pool)
            .await?;
            if is_course_export {
                // the manifest reads `error_messages` (`settings[:errors] ||= []`)
                let current: Option<String> = sqlx::query_scalar("SELECT settings FROM content_exports WHERE id=$1")
                    .bind(ce.id)
                    .fetch_one(env.pool)
                    .await?;
                if let Some(updated) = with_empty_errors(current.as_deref()) {
                    sqlx::query("UPDATE content_exports SET settings=$2 WHERE id=$1")
                        .bind(ce.id)
                        .bind(&updated)
                        .execute(env.pool)
                        .await?;
                }
            }
            if is_course_export {
                let _ = super::epub::enqueue_mark_exported_for_content_export(env, ce.id, None).await;
            }
            Ok(res)
        }
        Err(err) => {
            let new_settings =
                add_export_error_to_settings(ce.settings.as_deref(), "Error running course export.", &err.message);
            sqlx::query(
                "UPDATE content_exports SET workflow_state='failed', settings=$2, updated_at=$3 WHERE id=$1",
            )
            .bind(ce.id)
            .bind(&new_settings)
            .bind(env.now())
            .execute(env.pool)
            .await?;
            if let Some(p) = pid {
                let mut conn = env.pool.acquire().await?;
                let _ = progress::fire(&mut conn, p, Event::Fail, env.now()).await;
            }
            if is_course_export {
                let _ = super::epub::enqueue_mark_exported_for_content_export(env, ce.id, None).await;
            }
            Ok(ExportResult {
                workflow_state: "failed".into(),
                attachment_id: None,
                referenced_file_ids: Vec::new(),
            })
        }
    }
}

pub async fn fail_content_export(
    env: &Env<'_>,
    export_id: i64,
    err: &JobError,
) -> Result<(), sqlx::Error> {
    if let Some(ce) = load_content_export(env.pool, export_id).await? {
        let new_settings = add_export_error_to_settings(
            ce.settings.as_deref(),
            "Unexpected error while performing export",
            &err.message,
        );
        sqlx::query(
            "UPDATE content_exports SET workflow_state='failed', settings=$2, updated_at=$3 WHERE id=$1",
        )
        .bind(ce.id)
        .bind(&new_settings)
        .bind(env.now())
        .execute(env.pool)
        .await?;
        if let Some(p) = ensure_export_progress(env.pool, ce.id, ce.user_id, env.now()).await? {
            let mut conn = env.pool.acquire().await?;
            let _ = progress::fire(&mut conn, p, Event::Fail, env.now()).await;
        }
    }
    Ok(())
}

async fn save_export_attachment(
    env: &Env<'_>,
    store: &fs::LocalStore,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    folder_id: Option<i64>,
    user_id: Option<i64>,
    display_name: &str,
    content_type: &str,
    workflow_state: &str,
    bytes: &[u8],
) -> Result<i64, JobError> {
    let (root_account_id, namespace) = job_root_account(env, root_account_id).await?;
    let filename = fs::sanitize_filename(display_name);
    let md5 = fs::md5_hex(bytes);
    let row = files::insert_attachment_at_position(
        env.pool,
        &files::NewAttachment {
            context_type,
            context_id,
            root_account_id,
            folder_id,
            user_id,
            filename: &filename,
            display_name,
            content_type,
            uuid: &fs::generate_uuid(),
            locked: false,
            file_state: "available",
            workflow_state,
            category: "uncategorized",
            namespace: Some(&namespace),
            size: Some(bytes.len() as i64),
            md5: Some(&md5),
            now: env.now(),
        },
        None,
    )
    .await?;
    if let Err(e) = store.store_attachment(env.pool, &row, bytes, env.now()).await {
        let _ = sqlx::query("DELETE FROM attachments WHERE id=$1")
            .bind(row.id)
            .execute(env.pool)
            .await;
        return Err(JobError::new(e.to_string()));
    }
    Ok(row.id)
}

/// `Attachment.current_root_account`, which a job sets to `job.account`
/// (`Account.default` here), and its `file_namespace` on the shard the
/// export runs on: `account_<local id>` on the default shard, the global
/// asset string elsewhere. Without a default account, the context's.
async fn job_root_account(env: &Env<'_>, context_root: i64) -> Result<(i64, String), JobError> {
    let login = env.login_pool();
    let Some(default) = canvas_db::accounts::special(&login, "default").await? else {
        return Ok((context_root, format!("account_{context_root}")));
    };
    let login_shard = canvas_db::default_shard_id(&login).await?;
    let id = if env.current_shard_id().await? == login_shard {
        default.id
    } else {
        canvas_db::shards::relative_to(default.id, login_shard, 0)?
    };
    Ok((id, format!("account_{id}")))
}

async fn context_root_account_id(pool: &PgPool, ctx_type: &str, ctx_id: i64) -> Result<i64, sqlx::Error> {
    match ctx_type {
        "Course" => Ok(sqlx::query_scalar("SELECT root_account_id FROM courses WHERE id=$1")
            .bind(ctx_id)
            .fetch_optional(pool)
            .await?
            .unwrap_or(1)),
        "Group" => Ok(sqlx::query_scalar("SELECT root_account_id FROM groups WHERE id=$1")
            .bind(ctx_id)
            .fetch_optional(pool)
            .await?
            .unwrap_or(1)),
        "User" => Ok(sqlx::query_scalar(
            "SELECT COALESCE((SELECT root_account_id FROM user_account_associations WHERE user_id=$1 ORDER BY id LIMIT 1), 1)",
        )
        .bind(ctx_id)
        .fetch_one(pool)
        .await?),
        _ => Ok(1),
    }
}

async fn export_zip(
    env: &Env<'_>,
    ce: &mut ExportRow,
    store: &fs::LocalStore,
) -> Result<ExportResult, JobError> {
    let root_account_id = context_root_account_id(env.pool, &ce.context_type, ce.context_id).await?;
    let folders: Vec<(i64, String, String, Option<i64>)> = sqlx::query_as(
        "SELECT id, name, full_name, parent_folder_id FROM folders
         WHERE context_type=$1 AND context_id=$2 AND workflow_state<>'deleted' ORDER BY id",
    )
    .bind(&ce.context_type)
    .bind(ce.context_id)
    .fetch_all(env.pool)
    .await?;
    let atts = sqlx::query_as::<_, files::AttachmentRow>(
        "SELECT * FROM attachments WHERE context_type=$1 AND context_id=$2 AND file_state<>'deleted' ORDER BY id",
    )
    .bind(&ce.context_type)
    .bind(ce.context_id)
    .fetch_all(env.pool)
    .await?;

    let folder_by_id: HashMap<i64, &(i64, String, String, Option<i64>)> =
        folders.iter().map(|f| (f.0, f)).collect();
    let mut sub_folders_by_parent: HashMap<i64, Vec<i64>> = HashMap::new();
    for f in &folders {
        if let Some(pid) = f.3 {
            sub_folders_by_parent.entry(pid).or_default().push(f.0);
        }
    }
    let att_by_id: HashMap<i64, &files::AttachmentRow> = atts.iter().map(|a| (a.id, a)).collect();
    let mut atts_by_folder: HashMap<i64, Vec<i64>> = HashMap::new();
    for a in &atts {
        if let Some(fid) = a.folder_id {
            atts_by_folder.entry(fid).or_default().push(a.id);
        }
    }

    // Parse selected_content (`ZipExporter.parse_selected_content`)
    let s_entries = settings::yaml_hash_entries(ce.settings.as_deref());
    let sc_entries = match settings::hash_get(&s_entries, "selected_content") {
        Some(R::Hash(h) | R::HashWithIndifferentAccess(h)) => h.as_slice(),
        _ => &[],
    };
    let all_atts_or_empty = sc_entries.is_empty()
        || ruby_val_to_bool(settings::hash_get(sc_entries, "all_attachments"))
        || ruby_val_to_bool(settings::hash_get(sc_entries, "everything"));

    let mut selected_folder_ids: Vec<i64> = Vec::new();
    let mut selected_file_ids: Vec<i64> = Vec::new();
    if all_atts_or_empty {
        for f in &folders {
            if f.3.is_none() {
                selected_folder_ids.push(f.0);
            }
        }
    } else {
        if let Some(R::Hash(fh) | R::HashWithIndifferentAccess(fh)) =
            settings::hash_get(sc_entries, "folders")
        {
            for (k, v) in fh {
                if !ruby_val_to_bool(Some(v)) {
                    continue;
                }
                if let R::Str(tag) | R::Symbol(tag) = k {
                    if let Some(fid) = parse_asset_string_id(tag, "folder") {
                        if folder_by_id.contains_key(&fid) {
                            selected_folder_ids.push(fid);
                        }
                    }
                }
            }
        }
        for key_name in ["attachments", "files"] {
            if let Some(R::Hash(ah) | R::HashWithIndifferentAccess(ah)) =
                settings::hash_get(sc_entries, key_name)
            {
                for (k, v) in ah {
                    if !ruby_val_to_bool(Some(v)) {
                        continue;
                    }
                    if let R::Str(tag) | R::Symbol(tag) = k {
                        if let Some(aid) = parse_asset_string_id(tag, "attachment") {
                            if att_by_id.contains_key(&aid) && !selected_file_ids.contains(&aid) {
                                selected_file_ids.push(aid);
                            }
                        }
                    }
                }
            }
        }
    }

    // Compute common folder (`ZipExporter#compute_common_folder`)
    let (common_folder_name, common_prefix) =
        if let Some(root) = selected_folder_ids
            .iter()
            .filter_map(|id| folder_by_id.get(id).copied())
            .find(|f| f.3.is_none())
        {
            (root.1.clone(), format!("{}/", root.2))
        } else {
            let mut elem_lists: Vec<Vec<&str>> = Vec::new();
            for fid in &selected_folder_ids {
                if let Some(f) = folder_by_id.get(fid) {
                    if let Some(parent) = f.3.and_then(|pid| folder_by_id.get(&pid)) {
                        elem_lists.push(parent.2.split('/').collect());
                    }
                }
            }
            for aid in &selected_file_ids {
                if let Some(att) = att_by_id.get(aid) {
                    if let Some(folder) = att.folder_id.and_then(|fid| folder_by_id.get(&fid)) {
                        elem_lists.push(folder.2.split('/').collect());
                    }
                }
            }
            if let Some(first) = elem_lists.first().cloned() {
                let common = elem_lists.iter().skip(1).fold(first, |acc, cur| {
                    let n = acc
                        .iter()
                        .zip(cur.iter())
                        .take_while(|(a, b)| a == b)
                        .count();
                    acc[..n].to_vec()
                });
                let name = common.last().copied().unwrap_or("files").to_string();
                let prefix = format!("{}/", common.join("/"));
                (name, prefix)
            } else {
                let root = folders
                    .iter()
                    .find(|f| f.3.is_none())
                    .ok_or_else(|| JobError::not_found("Root folder"))?;
                (root.1.clone(), format!("{}/", root.2))
            }
        };

    let sanitized_root: String = common_folder_name
        .chars()
        .map(|c| {
            if c <= ' ' || c.is_whitespace() || matches!(c, '/' | '\\' | '?' | ':' | '*' | '"' | '`')
            {
                '_'
            } else {
                c
            }
        })
        .collect();
    let archive_name = format!("{sanitized_root}_export.zip");

    // Load file/folder policy facts matching `ZipExporter#process_folder` / `#process_file`
    let site_admin_id = canvas_db::accounts::special(env.pool, "site_admin")
        .await?
        .map(|a| a.id);
    let mut scope = FilesScope {
        folders: folders.iter().map(|f| f.0).collect(),
        attachments: atts.iter().map(|a| a.id).collect(),
        ..FilesScope::default()
    };
    if let Some(uid) = ce.user_id {
        scope.users.push(UserId(uid));
    }
    if ce.context_type == "User" && ce.user_id != Some(ce.context_id) {
        scope.users.push(UserId(ce.context_id));
    }
    if ce.context_type == "Course" {
        scope.courses.push(CourseId(ce.context_id));
    } else if ce.context_type == "Group" {
        scope.groups.push(ce.context_id);
    }
    scope.accounts.push(AccountId(root_account_id));
    if let Some(sa) = site_admin_id {
        scope.accounts.push(AccountId(sa));
    }
    let facts = load_files(env.pool, &scope)
        .await
        .map_err(|e| JobError::new(format!("{e:?}")))?;
    let empty_registry;
    let (registry, local_flags) = if let Some(app) = crate::job_handlers::try_app() {
        (&app.flags, app.test_mode)
    } else {
        empty_registry = FlagRegistry::default();
        (&empty_registry, env.local)
    };
    let flag_env = FlagEnv {
        pool: env.pool,
        registry,
        site_admin_id,
        domain_root_account_id: Some(root_account_id),
        local: local_flags,
    };
    let mut flags = PolicyFlags::new(registry);
    let now = env.now();
    let viewer = ce.user_id.map(UserId);
    let file_ctx = FileContext::parse(Some(&ce.context_type), Some(ce.context_id));

    let (folder_list, file_list): (Vec<i64>, Vec<i64>) = flags
        .settle(&flag_env, |features| {
            let policy = Policy::new(&facts, features, now);
            let mut folder_list: Vec<i64> = Vec::new();
            let mut file_list: Vec<i64> = Vec::new();
            let can_manage_files = policy.file_context_grants_any(
                file_ctx,
                viewer,
                &[
                    "manage_files_add",
                    "manage_files_delete",
                    "manage_files_edit",
                ],
            );

            fn visit_folder(
                fid: i64,
                policy: &Policy<'_>,
                facts: &canvas_policy::facts::Facts,
                viewer: Option<UserId>,
                can_manage_files: bool,
                now: NaiveDateTime,
                folder_by_id: &HashMap<i64, &(i64, String, String, Option<i64>)>,
                sub_folders_by_parent: &HashMap<i64, Vec<i64>>,
                atts_by_folder: &HashMap<i64, Vec<i64>>,
                att_by_id: &HashMap<i64, &files::AttachmentRow>,
                folder_list: &mut Vec<i64>,
                file_list: &mut Vec<i64>,
            ) {
                let Some(f_fact) = facts.files.folders.get(&fid) else {
                    return;
                };
                if !policy.grants(f_fact, viewer, "read_contents") {
                    return;
                }
                if let Some(row) = folder_by_id.get(&fid) {
                    if row.3.is_some() {
                        folder_list.push(fid);
                    }
                }
                if let Some(subs) = sub_folders_by_parent.get(&fid) {
                    for &sub_id in subs {
                        visit_folder(
                            sub_id,
                            policy,
                            facts,
                            viewer,
                            can_manage_files,
                            now,
                            folder_by_id,
                            sub_folders_by_parent,
                            atts_by_folder,
                            att_by_id,
                            folder_list,
                            file_list,
                        );
                    }
                }
                let can_see_all =
                    can_manage_files || policy.grants(f_fact, viewer, "read_as_admin");
                if let Some(aids) = atts_by_folder.get(&fid) {
                    for &aid in aids {
                        let Some(att) = att_by_id.get(&aid) else {
                            continue;
                        };
                        if !can_see_all {
                            let visible_state = matches!(
                                att.file_state.as_deref(),
                                Some("available") | Some("public")
                            );
                            let not_locked = !att.locked.unwrap_or(false)
                                && att.unlock_at.is_none_or(|t| t <= now.into())
                                && att.lock_at.is_none_or(|t| t >= now.into());
                            if !visible_state || !not_locked {
                                continue;
                            }
                        }
                        if facts
                            .files
                            .attachments
                            .get(&aid)
                            .is_some_and(|a_fact| policy.grants(a_fact, viewer, "download"))
                        {
                            file_list.push(aid);
                        }
                    }
                }
            }

            for &fid in &selected_folder_ids {
                visit_folder(
                    fid,
                    &policy,
                    &facts,
                    viewer,
                    can_manage_files,
                    now,
                    &folder_by_id,
                    &sub_folders_by_parent,
                    &atts_by_folder,
                    &att_by_id,
                    &mut folder_list,
                    &mut file_list,
                );
            }
            for &aid in &selected_file_ids {
                if facts
                    .files
                    .attachments
                    .get(&aid)
                    .is_some_and(|a_fact| policy.grants(a_fact, viewer, "download"))
                {
                    file_list.push(aid);
                }
            }
            (folder_list, file_list)
        })
        .await
        .map_err(|e| JobError::new(format!("{e:?}")))?;

    let tz_name = match settings::hash_get(&s_entries, "user_time_zone") {
        Some(R::Str(s)) if !s.trim().is_empty() => Some(s.as_str()),
        _ => None,
    };
    let local_dt = CalTz::known_or_utc(tz_name).utc_to_local(now);
    let mut opts = SimpleFileOptions::default();
    if let Ok(zdt) = zip::DateTime::from_date_and_time(
        local_dt.year().clamp(1980, 2107) as u16,
        local_dt.month() as u8,
        local_dt.day() as u8,
        local_dt.hour() as u8,
        local_dt.minute() as u8,
        local_dt.second() as u8,
    ) {
        opts = opts.last_modified_time(zdt);
    }

    let mut had_errors = false;
    let mut buf = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut buf);
        for fid in &folder_list {
            let Some(f) = folder_by_id.get(fid) else {
                continue;
            };
            let rel = f.2.strip_prefix(&common_prefix).unwrap_or(&f.2);
            let _ = zip.add_directory(format!("{rel}/"), opts);
        }
        for aid in &file_list {
            let Some(att) = att_by_id.get(aid) else {
                continue;
            };
            let Some(fid) = att.folder_id else { continue };
            let Some(folder) = folder_by_id.get(&fid) else {
                continue;
            };
            let dn = att
                .display_name
                .as_deref()
                .or(att.filename.as_deref())
                .unwrap_or("file");
            let full = format!("{}/{dn}", folder.2);
            let rel = full.strip_prefix(&common_prefix).unwrap_or(&full);
            let read_res = if att.instfs_uuid.is_none()
                && att.root_attachment_id.is_some()
                && att.filename.as_deref().is_some_and(|s| !s.is_empty())
            {
                // Rails Attachment#filename prefers self.filename over root_attachment.filename
                store.read(att.root_attachment_id.unwrap(), att.filename.as_deref().unwrap())
            } else {
                store.read_attachment(env.pool, att, now).await
            };
            match read_res {
                Ok(bytes) => {
                    let _ = zip.start_file(rel, opts);
                    let _ = zip.write_all(&bytes);
                }
                Err(e) => {
                    let msg = format!("Skipped file {dn} due to error");
                    let updated =
                        add_export_error_to_settings(ce.settings.as_deref(), &msg, &e.to_string());
                    ce.settings = Some(updated);
                    had_errors = true;
                }
            }
        }
        zip.finish().map_err(|e| JobError::new(e.to_string()))?;
    }
    if had_errors {
        if let Some(updated) = &ce.settings {
            sqlx::query("UPDATE content_exports SET settings=$2, updated_at=$3 WHERE id=$1")
                .bind(ce.id)
                .bind(updated)
                .bind(now)
                .execute(env.pool)
                .await?;
        }
    }
    let zip_bytes = buf.into_inner();
    let zip_md5 = fs::md5_hex(&zip_bytes);
    let (_, zip_ns) = job_root_account(env, root_account_id).await?;
    let dedup_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM attachments WHERE md5=$1 AND namespace=$2 AND workflow_state<>'deleted')",
    )
    .bind(&zip_md5)
    .bind(&zip_ns)
    .fetch_one(env.pool)
    .await?;
    let att_id = save_export_attachment(
        env,
        store,
        "ContentExport",
        ce.id,
        root_account_id,
        None,
        ce.user_id,
        &archive_name,
        "application/zip",
        if dedup_exists { "processed" } else { "zipped" },
        &zip_bytes,
    )
    .await?;
    Ok(ExportResult {
        workflow_state: "exported".into(),
        attachment_id: Some(att_id),
        referenced_file_ids: Vec::new(),
    })
}

async fn export_user_data(
    env: &Env<'_>,
    ce: &ExportRow,
    store: &fs::LocalStore,
) -> Result<ExportResult, JobError> {
    let user_id = ce.context_id;
    let root_account_id = context_root_account_id(env.pool, "User", user_id).await?;
    let root_folder = files::assert_folder_path(
        env.pool,
        "User",
        user_id,
        root_account_id,
        "my files/data exports",
        env.now(),
    )
    .await?;
    let folder_name = format!("{} data export", env.now().format("%Y-%m-%d"));
    let filename = format!("{folder_name}.zip");

    // Gather submission attachments for user
    let sub_atts: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT s.id, COALESCE(c.name, 'Course'), COALESCE(a.title, 'Assignment')
         FROM submissions s
         JOIN assignments a ON a.id = s.assignment_id
         JOIN courses c ON c.id = a.context_id AND a.context_type = 'Course'
         WHERE s.user_id = $1 AND s.workflow_state <> 'deleted' AND s.attachment_ids IS NOT NULL AND s.attachment_ids <> ''",
    )
    .bind(user_id)
    .fetch_all(env.pool)
    .await?;

    let mut buf = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut buf);
        let opts = SimpleFileOptions::default();
        let mut seen = HashSet::new();
        for (sub_id, cname, aname) in sub_atts {
            let att_ids_raw: Option<String> = sqlx::query_scalar("SELECT attachment_ids FROM submissions WHERE id=$1")
                .bind(sub_id)
                .fetch_optional(env.pool)
                .await?
                .flatten();
            for tok in att_ids_raw.unwrap_or_default().split(',') {
                let Ok(aid) = tok.trim().parse::<i64>() else { continue };
                if let Some(att) = files::attachment_by_id(env.pool, aid).await? {
                    if let Ok(bytes) = store.read_attachment(env.pool, &att, env.now()).await {
                        let dn = att.display_name.as_deref().unwrap_or("submission");
                        let entry = format!("{folder_name}/{cname}/{aname}/{dn}");
                        if seen.insert(entry.clone()) {
                            let _ = zip.start_file(entry, opts);
                            let _ = zip.write_all(&bytes);
                        }
                    }
                }
            }
        }
        zip.finish().map_err(|e| JobError::new(e.to_string()))?;
    }
    let att_id = save_export_attachment(
        env,
        store,
        "User",
        user_id,
        root_account_id,
        Some(root_folder.id),
        Some(user_id),
        &filename,
        "application/zip",
        "zipped",
        &buf.into_inner(),
    )
    .await?;
    Ok(ExportResult {
        workflow_state: "exported".into(),
        attachment_id: Some(att_id),
        referenced_file_ids: Vec::new(),
    })
}

async fn export_quizzes2(
    env: &Env<'_>,
    ce: &ExportRow,
    store: &fs::LocalStore,
) -> Result<ExportResult, JobError> {
    let course_id = ce.context_id;
    let now = env.now();
    let root_account_id = context_root_account_id(env.pool, &ce.context_type, course_id).await?;
    // Selected quiz ID from settings[:selected_content]
    let entries = settings::yaml_hash_entries(ce.settings.as_deref());
    let quiz_id = match settings::hash_get(&entries, "selected_content") {
        Some(R::Int(id)) => Some(*id),
        Some(R::Str(s)) => s.parse::<i64>().ok(),
        _ => None,
    };
    if let Some(qid) = quiz_id {
        let quiz_row: Option<(String, Option<f64>, Option<NaiveDateTime>, Option<NaiveDateTime>, Option<NaiveDateTime>, Option<String>)> =
            sqlx::query_as(
                "SELECT title, points_possible, due_at, unlock_at, lock_at, quiz_type
                 FROM quizzes WHERE id=$1 AND context_type='Course' AND context_id=$2",
            )
            .bind(qid)
            .bind(course_id)
            .fetch_optional(env.pool)
            .await?;
        if let Some((title, pts, due_at, unlock_at, lock_at, _qtype)) = quiz_row {
            let ag_id: i64 = match sqlx::query_scalar::<_, i64>(
                "SELECT id FROM assignment_groups
                 WHERE context_type='Course' AND context_id=$1 AND name='Migrated Quizzes' AND workflow_state='available'
                 LIMIT 1",
            )
            .bind(course_id)
            .fetch_optional(env.pool)
            .await?
            {
                Some(id) => id,
                None => {
                    sqlx::query_scalar(
                        "INSERT INTO assignment_groups
                         (context_type, context_id, context_code, root_account_id, name,
                          default_assignment_name, workflow_state, created_at, updated_at)
                         VALUES ('Course', $1, $2, $3, 'Migrated Quizzes', 'Assignment', 'available', $4, $4)
                         RETURNING id",
                    )
                    .bind(course_id)
                    .bind(format!("course_{course_id}"))
                    .bind(root_account_id)
                    .bind(now)
                    .fetch_one(env.pool)
                    .await?
                }
            };
            let uuid = canvas_web_core::routes::assignments::random_uuid_v4()
                .map_err(|e| JobError::new(e.0))?;
            let asgn_id: i64 = sqlx::query_scalar(
                "INSERT INTO assignments
                 (context_type, context_id, root_account_id, assignment_group_id, title,
                  points_possible, grading_type, submission_types, workflow_state,
                  due_at, unlock_at, lock_at, lti_context_id, migrate_from_id,
                  duplication_started_at, created_at, updated_at)
                 VALUES ('Course', $1, $2, $3, $4, $5, 'points', 'external_tool', 'unpublished',
                         $6, $7, $8, $9, $10, $11, $11, $11)
                 RETURNING id",
            )
            .bind(course_id)
            .bind(root_account_id)
            .bind(ag_id)
            .bind(&title)
            .bind(pts)
            .bind(due_at)
            .bind(unlock_at)
            .bind(lock_at)
            .bind(&uuid)
            .bind(qid)
            .bind(now)
            .fetch_one(env.pool)
            .await?;
            let mut s_entries = entries;
            let q2_payload = R::Hash(vec![(
                R::Symbol("assignment".into()),
                R::Hash(vec![
                    (R::Symbol("assignment_id".into()), R::Int(asgn_id)),
                    (R::Symbol("title".into()), R::Str(title)),
                    (
                        R::Symbol("points_possible".into()),
                        pts.map(R::Float).unwrap_or(R::Nil),
                    ),
                ]),
            )]);
            settings::hash_set_str(&mut s_entries, "quizzes2", q2_payload);
            let encoded = encode_ruby(&R::Hash(s_entries));
            sqlx::query("UPDATE content_exports SET settings=$2, updated_at=$3 WHERE id=$1")
                .bind(ce.id)
                .bind(&encoded)
                .bind(now)
                .execute(env.pool)
                .await?;
        }
    }
    let mut ce_qti = ce.clone();
    ce_qti.export_type = "qti".into();
    export_course(env, &ce_qti, store, Version::V11, None, None).await
}

fn ims_dt(dt: Option<NaiveDateTime>) -> String {
    dt.map(|d| d.format("%Y-%m-%dT%H:%M:%S").to_string())
        .unwrap_or_default()
}

fn ims_date(d: Option<NaiveDate>) -> String {
    d.map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

fn xml_tag(out: &mut String, indent: usize, name: &str, val: &str) {
    for _ in 0..indent {
        out.push(' ');
    }
    if val.is_empty() {
        let _ = writeln!(out, "<{name}/>");
    } else {
        let _ = writeln!(out, "<{name}>{}</{name}>", html_escape(val));
    }
}

fn html_page(body: &str, title: &str, meta: &[(&str, String)]) -> String {
    let mut out = String::new();
    out.push_str("<html>\n<head>\n<meta http-equiv=\"Content-Type\" content=\"text/html; charset=utf-8\"/>\n");
    let _ = writeln!(out, "<title>{}</title>", html_escape(title));
    for (k, v) in meta {
        let _ = writeln!(
            out,
            "<meta name=\"{}\" content=\"{}\"/>",
            html_escape(k),
            html_escape(v)
        );
    }
    out.push_str("</head>\n<body>\n");
    out.push_str(body);
    out.push_str("\n</body>\n</html>");
    out
}

async fn export_course(
    env: &Env<'_>,
    ce: &ExportRow,
    store: &fs::LocalStore,
    version: Version,
    deletions: Option<&Value>,
    mut master: Option<&mut super::blueprint::MasterExportContext>,
) -> Result<ExportResult, JobError> {
    if ce.context_type != "Course" {
        return Err(JobError::new("CCExporter supports only Courses"));
    }
    let course_id = ce.context_id;
    let for_course_copy = matches!(
        ce.export_type.as_str(),
        "course_copy" | "master_course_copy" | "course_template_copy"
    );
    let for_master_or_template = matches!(
        ce.export_type.as_str(),
        "master_course_copy" | "course_template_copy"
    );
    let qti_only = ce.export_type == "qti";
    let global = ce.global_identifiers;
    // Global keys use the shard the export runs on (`shard.activate`).
    let shard_id = env.current_shard_id().await?;
    let master_key_cfg: Option<(i64, String, i64)> = master
        .as_deref()
        .map(|m| (m.shard_id, m.shard_label.clone(), m.master_template_id));
    let mk_key = |asset: &str, prefix: &str| match &master_key_cfg {
        // MasterTemplate#migration_id_for: md5 of the global asset string.
        Some((m_shard, label, tpl_id)) => format!(
            "mastercourse_{label}_{tpl_id}_{}",
            &key_on_shard(asset, prefix, true, *m_shard)[1..]
        ),
        None => key_on_shard(asset, prefix, global, shard_id),
    };

    let course_row = sqlx::query(
        "SELECT id, name, course_code, root_account_id, account_id, syllabus_body, start_at, conclude_at,
                default_view, license, locale, group_weighting_scheme, storage_quota, grading_standard_id,
                is_public, indexed, allow_student_wiki_edits, allow_student_forum_attachments,
                allow_student_organized_groups, open_enrollment, allow_wiki_comments,
                self_enrollment, restrict_enrollments_to_course_dates, time_zone,
                show_public_context_messages, default_wiki_editing_roles, turnitin_comments,
                show_announcements_on_home_page, home_page_announcement_limit,
                settings, tab_configuration, wiki_id, homeroom_course
         FROM courses WHERE id = $1",
    )
    .bind(course_id)
    .fetch_optional(env.pool)
    .await?
    .ok_or_else(|| JobError::not_found("Course"))?;

    let root_account_id: i64 = course_row.get("root_account_id");
    let course_name: String = course_row
        .get::<Option<String>, _>("name")
        .unwrap_or_default();
    let course_code: String = course_row
        .get::<Option<String>, _>("course_code")
        .unwrap_or_default();
    let syllabus_body: Option<String> = course_row.get("syllabus_body");

    let mut link_ctx = ExportLinkContext {
        course_id,
        global,
        ..Default::default()
    };

    // Preload folder paths and attachment keys for link rewriting
    let folders: Vec<(i64, String, String, Option<i64>, String, Option<bool>)> = sqlx::query_as(
        "SELECT id, name, full_name, parent_folder_id, workflow_state, locked
         FROM folders WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(env.pool)
    .await?;
    let folder_map: HashMap<i64, &str> = folders.iter().map(|f| (f.0, f.2.as_str())).collect();

    let atts = sqlx::query_as::<_, files::AttachmentRow>(
        "SELECT * FROM attachments WHERE context_type='Course' AND context_id=$1 AND file_state<>'deleted' ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(env.pool)
    .await?;
    for a in &atts {
        let mid = mk_key(&format!("attachment_{}", a.id), "");
        link_ctx.attachment_mig_ids.insert(a.id, mid);
        if let Some(fid) = a.folder_id {
            if let Some(&fp) = folder_map.get(&fid) {
                let rel_dir = fp
                    .strip_prefix("course files/")
                    .or_else(|| fp.strip_prefix("course files"))
                    .unwrap_or(fp);
                let dn = a.display_name.as_deref().or(a.filename.as_deref()).unwrap_or("");
                let rel = if rel_dir.is_empty() {
                    dn.to_string()
                } else {
                    format!("{rel_dir}/{dn}")
                };
                link_ctx.attachment_paths.insert(a.id, rel);
            }
        }
    }

    let mut selection = ExportSelection::from_export(ce);
    if master.is_some() {
        // ContentExport#export_object? for blueprint syncs: the
        // MasterMigration cutoff (MasterExportContext::should_export) decides.
        selection.is_selective = false;
    }

    // Load active resources
    let groups: Vec<(i64, String, Option<i32>, Option<f64>, Option<String>, Option<NaiveDateTime>, Option<NaiveDateTime>)> = sqlx::query_as(
        "SELECT id, name, position, group_weight, rules, created_at, updated_at FROM assignment_groups
         WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' ORDER BY position NULLS LAST, id",
    )
    .bind(course_id)
    .fetch_all(env.pool)
    .await?;
    let group_keys: HashMap<i64, String> = groups
        .iter()
        .map(|g| (g.0, mk_key(&format!("assignment_group_{}", g.0), "")))
        .collect();

    let all_asgns = sqlx::query(
        "SELECT id, title, description, assignment_group_id, points_possible, grading_type, submission_types,
                workflow_state, due_at, lock_at, unlock_at, position, allowed_extensions, allowed_attempts,
                peer_reviews, automatic_peer_reviews, anonymous_peer_reviews, peer_review_count, peer_reviews_due_at,
                freeze_on_copy, grade_group_students_individually, omit_from_final_grade, hide_in_gradebook,
                intra_group_peer_reviews, only_visible_to_overrides, post_to_sis, moderated_grading,
                anonymous_grading, time_zone_edited, grading_standard_id, created_at, updated_at
         FROM assignments WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'
           AND COALESCE(type, 'Assignment') = 'Assignment'
         ORDER BY position NULLS LAST, id",
    )
    .bind(course_id)
    .fetch_all(env.pool)
    .await?;
    let mut asgn_idx_by_id: HashMap<i64, usize> = HashMap::new();
    for (idx, a) in all_asgns.iter().enumerate() {
        let aid: i64 = a.get("id");
        asgn_idx_by_id.insert(aid, idx);
        link_ctx
            .assignment_mig_ids
            .insert(aid, mk_key(&format!("assignment_{aid}"), ""));
    }

    let pages = sqlx::query(
        "SELECT id, title, url, body, workflow_state, editing_roles, todo_date, publish_at, unlock_at, lock_at,
                assignment_id, created_at, updated_at
         FROM wiki_pages WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(env.pool)
    .await?;
    let front_page_url: Option<String> = sqlx::query_scalar(
        "SELECT w.front_page_url FROM wikis w JOIN courses c ON c.wiki_id = w.id WHERE c.id = $1",
    )
    .bind(course_id)
    .fetch_optional(env.pool)
    .await?
    .flatten();

    let topics = sqlx::query(
        "SELECT id, title, message, type, discussion_type, workflow_state, position, delayed_post_at, lock_at,
                pinned, require_initial_post, allow_rating, only_graders_can_rate, sort_by_rating, sort_order,
                sort_order_locked, expanded, expanded_locked, todo_date, locked, assignment_id, external_feed_id,
                attachment_id, reply_to_entry_required_count, created_at, updated_at
         FROM discussion_topics WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'
         ORDER BY position DESC, created_at DESC, id DESC",
    )
    .bind(course_id)
    .fetch_all(env.pool)
    .await?;
    let mut topic_by_asgn: HashMap<i64, (i64, bool)> = HashMap::new();
    for t in &topics {
        let tid: i64 = t.get("id");
        let is_ann = t.get::<Option<String>, _>("type").as_deref() == Some("Announcement");
        link_ctx
            .topic_mig_ids
            .insert(tid, mk_key(&format!("discussion_topic_{tid}"), ""));
        if let Some(aid) = t.get::<Option<i64>, _>("assignment_id") {
            topic_by_asgn.insert(aid, (tid, is_ann));
        }
    }

    let quizzes = sqlx::query(
        "SELECT id, title, description, quiz_type, points_possible, time_limit, allowed_attempts,
                shuffle_answers, show_correct_answers, scoring_policy, hide_results, access_code, ip_filter,
                workflow_state, due_at, lock_at, unlock_at, assignment_group_id, assignment_id,
                one_question_at_a_time, cant_go_back, created_at, updated_at
         FROM quizzes WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(env.pool)
    .await?;
    let mut quiz_by_asgn: HashMap<i64, i64> = HashMap::new();
    for q in &quizzes {
        let qid: i64 = q.get("id");
        link_ctx
            .quiz_mig_ids
            .insert(qid, mk_key(&format!("quizzes:quiz_{qid}"), ""));
        if let Some(aid) = q.get::<Option<i64>, _>("assignment_id") {
            quiz_by_asgn.insert(aid, qid);
        }
    }
    let mut page_by_asgn: HashMap<i64, i64> = HashMap::new();
    for p in &pages {
        if let Some(aid) = p.get::<Option<i64>, _>("assignment_id") {
            page_by_asgn.insert(aid, p.get("id"));
        }
    }
    if master.is_some() {
        // MasterTemplate#migration_id_for keys an assignment by its submittable
        // (topic, quiz or page), so both share one migration_id.
        for (aid, mig) in link_ctx.assignment_mig_ids.iter_mut() {
            if let Some(&(tid, _)) = topic_by_asgn.get(aid) {
                *mig = link_ctx.topic_mig_ids[&tid].clone();
            } else if let Some(qid) = quiz_by_asgn.get(aid) {
                *mig = link_ctx.quiz_mig_ids[qid].clone();
            } else if let Some(&pid) = page_by_asgn.get(aid) {
                *mig = mk_key(&format!("wiki_page_{pid}"), "");
            }
        }
    }

    let modules: Vec<(i64, String, String, Option<i32>, Option<NaiveDateTime>, Option<bool>, Option<i32>, Option<NaiveDateTime>, Option<NaiveDateTime>)> = sqlx::query_as(
        "SELECT id, name, workflow_state, position, unlock_at, require_sequential_progress, requirement_count,
                created_at, updated_at
         FROM context_modules WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' ORDER BY position NULLS LAST, id",
    )
    .bind(course_id)
    .fetch_all(env.pool)
    .await?;
    for m in &modules {
        link_ctx
            .module_mig_ids
            .insert(m.0, mk_key(&format!("context_module_{}", m.0), ""));
    }

    let events: Vec<(
        i64,
        Option<String>,
        Option<String>,
        Option<NaiveDateTime>,
        Option<NaiveDateTime>,
        Option<String>,
        Option<String>,
        Option<bool>,
        Option<NaiveDate>,
        Option<String>,
        Option<String>,
        Option<bool>,
        Option<bool>,
        Option<NaiveDateTime>,
        Option<NaiveDateTime>,
    )> = sqlx::query_as(
        "SELECT id, title, description, start_at, end_at, location_name, location_address, all_day,
                all_day_date, rrule, series_uuid::text, series_head, blackout_date,
                created_at, updated_at
         FROM calendar_events WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(env.pool)
    .await?;

    let feeds: Vec<(i64, Option<String>, String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT id, title, url, verbosity, header_match FROM external_feeds
         WHERE context_type='Course' AND context_id=$1 ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(env.pool)
    .await?;

    let gstds: Vec<(i64, String, Option<String>, Option<i32>, Option<bool>)> = sqlx::query_as(
        "SELECT id, title, data, version, points_based FROM grading_standards
         WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(env.pool)
    .await?;

    // Load active rubric associations for the course (both grading associations and bookmarks)
    let rubric_assocs = sqlx::query(
        "SELECT ra.id AS ra_id, ra.rubric_id, ra.association_type, ra.association_id,
                ra.use_for_grading, ra.hide_points, ra.hide_outcome_results, ra.hide_score_total,
                ra.summary_data,
                r.context_type AS r_ctx_type, r.context_id AS r_ctx_id, r.title, r.description,
                r.data, r.points_possible, r.read_only, r.reusable, r.public,
                r.hide_score_total AS r_hide_score_total,
                r.free_form_criterion_comments, r.rating_order,
                r.created_at AS r_created_at, r.updated_at AS r_updated_at
         FROM rubric_associations ra
         JOIN rubrics r ON r.id = ra.rubric_id
         WHERE ra.context_type='Course' AND ra.context_id=$1
           AND ra.workflow_state<>'deleted' AND r.workflow_state<>'deleted'
         ORDER BY ra.id",
    )
    .bind(course_id)
    .fetch_all(env.pool)
    .await?;
    let mut asgn_rubric_assoc: HashMap<i64, usize> = HashMap::new();
    for (idx, ra) in rubric_assocs.iter().enumerate() {
        if ra.get::<Option<String>, _>("association_type").as_deref() == Some("Assignment") {
            if let Some(aid) = ra.get::<Option<i64>, _>("association_id") {
                asgn_rubric_assoc.entry(aid).or_insert(idx);
            }
        }
    }

    let late_policy: Option<(i64, bool, Option<f64>, bool, Option<f64>, Option<String>, bool, Option<f64>)> = sqlx::query_as(
        "SELECT id, COALESCE(missing_submission_deduction_enabled,false), missing_submission_deduction::float8,
                COALESCE(late_submission_deduction_enabled,false), late_submission_deduction::float8,
                late_submission_interval, COALESCE(late_submission_minimum_percent_enabled,false),
                late_submission_minimum_percent::float8
         FROM late_policies WHERE course_id=$1 LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(env.pool)
    .await?;

    let tools: Vec<(
        i64,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        String,
        String,
        Option<String>,
        bool,
        Option<String>,
        String,
        Option<i64>,
        Option<NaiveDateTime>,
        Option<NaiveDateTime>,
    )> = sqlx::query_as(
        "SELECT id, name, description, url, domain, workflow_state,
                consumer_key, shared_secret, settings, COALESCE(not_selectable, false),
                tool_id, COALESCE(lti_version, '1.1'), developer_key_id,
                created_at, updated_at
         FROM context_external_tools WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(env.pool)
    .await?;

    let paces: Vec<(i64, String, Option<chrono::NaiveDate>, Option<NaiveDateTime>, bool, bool, Vec<String>, Option<i32>, Option<NaiveDateTime>, Option<NaiveDateTime>)> = sqlx::query_as(
        "SELECT id, workflow_state, end_date, published_at, exclude_weekends, hard_end_dates,
                selected_days_to_skip, time_to_complete_calendar_days, created_at, updated_at
         FROM course_paces
         WHERE course_id=$1 AND course_section_id IS NULL AND user_id IS NULL AND workflow_state<>'deleted'
         ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(env.pool)
    .await?;

    let mut text_files: BTreeMap<String, String> = BTreeMap::new();
    let mut bin_files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut resources: Vec<Resource> = Vec::new();
    let mut settings_files: Vec<String> = Vec::new();
    let course_mig_id = mk_key(&format!("course_{course_id}"), "");

    if !qti_only {
        // 1. course_settings/course_settings.xml (only if export_symbol?(:all_course_settings))
        if selection.export_symbol("all_course_settings") {
            let mut cs_xml = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<course identifier=\"{}\" xmlns=\"{CANVAS_NS}\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" xsi:schemaLocation=\"{CANVAS_NS} {XSD_URI}\">\n",
                html_escape(&course_mig_id)
            );
            xml_tag(&mut cs_xml, 2, "title", &course_name);
            xml_tag(&mut cs_xml, 2, "course_code", &course_code);
            xml_tag(&mut cs_xml, 2, "start_at", &ims_dt(course_row.get("start_at")));
            xml_tag(&mut cs_xml, 2, "conclude_at", &ims_dt(course_row.get("conclude_at")));
            if let Some(tc_raw) = course_row.get::<Option<String>, _>("tab_configuration") {
                if let Ok(R::Array(tabs)) = canvas_core::yaml::decode_ruby(&tc_raw) {
                    let mut tab_objs = Vec::new();
                    for tab in tabs {
                        if let Value::Object(mut obj) = super::importer::ruby_to_json(&tab) {
                            if let Some(id_val) = obj.get("id").and_then(Value::as_str).map(String::from) {
                                if let Some(rest) = id_val.strip_prefix("nav_menu_link_") {
                                    if rest.parse::<i64>().is_ok() {
                                        obj.insert(
                                            "id".into(),
                                            Value::String(format!(
                                                "nav_menu_link_{}",
                                                mk_key(&format!("nav_menu_link_{rest}"), "")
                                            )),
                                        );
                                    }
                                } else {
                                    let tid = id_val.strip_prefix("context_external_tool_").unwrap_or(&id_val);
                                    if tid.parse::<i64>().is_ok() {
                                        obj.insert(
                                            "id".into(),
                                            Value::String(format!(
                                                "context_external_tool_{}",
                                                mk_key(&format!("context_external_tool_{tid}"), "")
                                            )),
                                        );
                                    }
                                }
                            }
                            if obj.contains_key("id") {
                                tab_objs.push(Value::Object(obj));
                            }
                        }
                    }
                    if !tab_objs.is_empty() {
                        if let Ok(tc_json) = serde_json::to_string(&tab_objs) {
                            xml_tag(&mut cs_xml, 2, "tab_configuration", &tc_json);
                        }
                    }
                }
            }
            for col in [
                "default_view",
                "license",
                "locale",
                "group_weighting_scheme",
                "default_wiki_editing_roles",
                "turnitin_comments",
                "time_zone",
            ] {
                if let Some(v) = course_row.get::<Option<String>, _>(col).filter(|s| !s.is_empty()) {
                    xml_tag(&mut cs_xml, 2, col, &v);
                }
            }
            if let Some(sq) = course_row.get::<Option<i64>, _>("storage_quota") {
                xml_tag(&mut cs_xml, 2, "storage_quota", &sq.to_string());
            }
            if let Some(lim) = course_row.get::<Option<i32>, _>("home_page_announcement_limit") {
                xml_tag(&mut cs_xml, 2, "home_page_announcement_limit", &lim.to_string());
            }
            for col in [
                "is_public",
                "indexed",
                "allow_student_wiki_edits",
                "allow_student_forum_attachments",
                "allow_student_organized_groups",
                "open_enrollment",
                "allow_wiki_comments",
                "self_enrollment",
                "restrict_enrollments_to_course_dates",
                "show_public_context_messages",
                "show_announcements_on_home_page",
                "homeroom_course",
            ] {
                if let Some(b) = course_row.get::<Option<bool>, _>(col) {
                    xml_tag(&mut cs_xml, 2, col, if b { "true" } else { "false" });
                }
            }
            if let Some(raw_settings) = course_row.get::<Option<String>, _>("settings") {
                let entries = settings::yaml_hash_entries(Some(&raw_settings));
                let course_settings_json = super::importer::ruby_to_json(&R::Hash(entries));
                if let Some(obj) = course_settings_json.as_object() {
                    for k in [
                        "is_public_to_auth_users",
                        "public_syllabus",
                        "public_syllabus_to_auth",
                        "syllabus_course_summary",
                        "allow_student_assignment_edits",
                        "lock_all_announcements",
                        "hide_final_grade",
                        "filter_speed_grader_by_student_group",
                        "hide_distribution_graphs",
                        "allow_student_discussion_topics",
                        "allow_student_discussion_editing",
                        "allow_student_discussion_reporting",
                        "allow_student_anonymous_discussion_topics",
                        "usage_rights_required",
                        "restrict_student_future_view",
                        "restrict_student_past_view",
                        "restrict_quantitative_data",
                        "show_total_grade_as_points",
                        "organize_epub_by_content_type",
                        "enable_offline_web_export",
                        "allow_final_grade_override",
                        "enable_course_paces",
                        "conditional_release",
                        "hide_sections_on_course_users_page",
                    ] {
                        if let Some(Value::Bool(b)) = obj.get(k) {
                            xml_tag(&mut cs_xml, 2, k, if *b { "true" } else { "false" });
                        }
                    }
                    for k in [
                        "course_color",
                        "alt_name",
                        "default_due_time",
                        "image_url",
                        "banner_image_url",
                        "overridden_course_visibility",
                    ] {
                        if let Some(Value::String(s)) = obj.get(k) {
                            if !s.is_empty() {
                                xml_tag(&mut cs_xml, 2, k, s);
                            }
                        }
                    }
                }
            }
            if let Some(gsid) = course_row.get::<Option<i64>, _>("grading_standard_id") {
                let gs_mig = mk_key(&format!("grading_standard_{gsid}"), "");
                xml_tag(&mut cs_xml, 2, "grading_standard_identifier_ref", &gs_mig);
                xml_tag(&mut cs_xml, 2, "grading_standard_enabled", "true");
                selection.add_item("grading_standards", gs_mig);
            }
            let cs_settings_raw: Option<String> = course_row.get("settings");
            let cs_entries = settings::yaml_hash_entries(cs_settings_raw.as_deref());
            if let Some(R::Bool(true)) = settings::hash_get(&cs_entries, "enable_course_paces") {
                xml_tag(&mut cs_xml, 2, "enable_course_paces", "true");
            }
            let default_pp: Option<bool> = sqlx::query_scalar(
                "SELECT post_manually FROM post_policies WHERE course_id=$1 AND assignment_id IS NULL LIMIT 1",
            )
            .bind(course_id)
            .fetch_optional(env.pool)
            .await?;
            if let Some(pp) = default_pp {
                let _ = writeln!(
                    cs_xml,
                    "  <default_post_policy>\n    <post_manually>{pp}</post_manually>\n  </default_post_policy>"
                );
            }
            cs_xml.push_str("</course>\n");
            text_files.insert("course_settings/course_settings.xml".into(), cs_xml);
            settings_files.push("course_settings.xml".into());
        }

        // 2. module_meta.xml (runs early so selected modules & content_tags expand into selection)
        if !modules.is_empty() {
            let mut mm_xml = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<modules xmlns=\"{CANVAS_NS}\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" xsi:schemaLocation=\"{CANVAS_NS} {XSD_URI}\">\n"
            );
            for (mid, mname, mws, mpos, unlock_at, seq_prog, req_cnt, m_created, m_updated) in &modules {
                if let Some(m) = master.as_deref_mut() {
                    if !m.should_export(*m_updated, false) {
                        continue;
                    }
                    let _ = m
                        .record_exported(
                            env.pool,
                            "ContextModule",
                            "ContextModule",
                            *mid,
                            "context_module",
                            *m_created,
                            env.now(),
                        )
                        .await?;
                }
                let m_mig = &link_ctx.module_mig_ids[mid];
                let tags: Vec<(i64, Option<i64>, String, Option<String>, Option<String>, String, Option<i32>, Option<bool>, Option<i32>)> = sqlx::query_as(
                    "SELECT id, content_id, content_type, title, url, workflow_state, position, new_tab, indent
                     FROM content_tags WHERE context_module_id=$1 AND workflow_state<>'deleted' ORDER BY position NULLS LAST, id",
                )
                .bind(mid)
                .fetch_all(env.pool)
                .await?;
                if !selection.export_object("context_modules", m_mig, false) {
                    // Module not selected; check if individual module items (content_tags) are selected
                    for (tid, cid, ctype, _, _, _, _, _, _) in &tags {
                        let t_mig = mk_key(&format!("content_tag_{tid}"), "");
                        if selection.export_object("content_tags", &t_mig, false)
                            && !matches!(ctype.as_str(), "ContextModuleSubHeader" | "ExternalUrl")
                        {
                            if let Some(id) = cid {
                                selection.add_content_type_item(ctype, *id, global, shard_id);
                            }
                        }
                    }
                    continue;
                }
                let _ = writeln!(mm_xml, "  <module identifier=\"{}\">", html_escape(m_mig));
                xml_tag(&mut mm_xml, 4, "title", mname);
                xml_tag(&mut mm_xml, 4, "workflow_state", mws);
                if let Some(p) = mpos {
                    xml_tag(&mut mm_xml, 4, "position", &p.to_string());
                }
                if let Some(ua) = unlock_at {
                    xml_tag(&mut mm_xml, 4, "unlock_at", &ims_dt(Some(*ua)));
                }
                if let Some(sp) = seq_prog {
                    xml_tag(&mut mm_xml, 4, "require_sequential_progress", if *sp { "true" } else { "false" });
                }
                if let Some(rc) = req_cnt {
                    xml_tag(&mut mm_xml, 4, "requirement_count", &rc.to_string());
                }
                mm_xml.push_str("    <items>\n");
                for (tid, cid, ctype, title, url, ws, pos, new_tab, indent) in &tags {
                    let t_mig = mk_key(&format!("content_tag_{tid}"), "");
                    if !matches!(ctype.as_str(), "ContextModuleSubHeader" | "ExternalUrl") {
                        if let Some(id) = cid {
                            selection.add_content_type_item(ctype, *id, global, shard_id);
                        }
                    }
                    let _ = writeln!(mm_xml, "      <item identifier=\"{}\">", html_escape(&t_mig));
                    xml_tag(&mut mm_xml, 8, "content_type", ctype);
                    xml_tag(&mut mm_xml, 8, "workflow_state", ws);
                    xml_tag(&mut mm_xml, 8, "title", title.as_deref().unwrap_or(""));
                    if ctype != "ContextModuleSubHeader" {
                        let ref_id = match (ctype.as_str(), cid) {
                            ("ExternalUrl", _) => mk_key(&format!("content_tag_{tid}"), "weblink"),
                            ("WikiPage", Some(id)) => mk_key(&format!("wiki_page_{id}"), ""),
                            ("Assignment", Some(id)) => link_ctx
                                .assignment_mig_ids
                                .get(&id)
                                .cloned()
                                .unwrap_or_else(|| mk_key(&format!("assignment_{id}"), "")),
                            ("DiscussionTopic", Some(id)) => mk_key(&format!("discussion_topic_{id}"), ""),
                            ("Attachment", Some(id)) => mk_key(&format!("attachment_{id}"), ""),
                            ("Quizzes::Quiz", Some(id)) => mk_key(&format!("quizzes:quiz_{id}"), ""),
                            ("ContextExternalTool", Some(id)) => mk_key(&format!("context_external_tool_{id}"), ""),
                            _ => t_mig.clone(),
                        };
                        xml_tag(&mut mm_xml, 8, "identifierref", &ref_id);
                    }
                    if let Some(u) = url.as_deref().filter(|_| matches!(ctype.as_str(), "ExternalUrl" | "ContextExternalTool")) {
                        xml_tag(&mut mm_xml, 8, "url", u);
                        if ctype == "ExternalUrl" {
                            let wl_id = mk_key(&format!("content_tag_{tid}"), "weblink");
                            let wl_path = format!("{wl_id}.xml");
                            let wl_xml = format!(
                                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<webLink xmlns=\"http://www.imsglobal.org/xsd/imsccv1p1/imswl_v1p1\">\n  <title>{}</title>\n  <url href=\"{}\"/>\n</webLink>\n",
                                html_escape(title.as_deref().unwrap_or("")),
                                html_escape(u)
                            );
                            text_files.insert(wl_path.clone(), wl_xml);
                            resources.push(Resource {
                                id: wl_id,
                                kind: WEB_LINK.into(),
                                href: wl_path.clone(),
                                files: vec![wl_path],
                                dependencies: vec![],
                                variant: None,
                            });
                        }
                    }
                    if let Some(p) = pos {
                        xml_tag(&mut mm_xml, 8, "position", &p.to_string());
                    }
                    xml_tag(&mut mm_xml, 8, "new_tab", if new_tab.unwrap_or(false) { "true" } else { "" });
                    xml_tag(&mut mm_xml, 8, "indent", &indent.unwrap_or(0).to_string());
                    mm_xml.push_str("      </item>\n");
                }
                mm_xml.push_str("    </items>\n  </module>\n");
            }
            mm_xml.push_str("</modules>\n");
            text_files.insert("course_settings/module_meta.xml".into(), mm_xml);
            settings_files.push("module_meta.xml".into());
        }

        // 4b. course_paces.xml
        if !paces.is_empty() {
            let mut cp_xml = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<course_paces xmlns=\"{CANVAS_NS}\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" xsi:schemaLocation=\"{CANVAS_NS} {XSD_URI}\">\n"
            );
            let mut any_pace = false;
            for (cpid, cp_ws, end_date, published_at, excl_wknd, hard_end, skip_days, ttc_days, cp_created, cp_updated) in &paces {
                if let Some(m) = master.as_deref_mut() {
                    if !m.should_export(*cp_updated, false) {
                        continue;
                    }
                    let _ = m
                        .record_exported(
                            env.pool,
                            "CoursePace",
                            "CoursePace",
                            *cpid,
                            "course_pace",
                            *cp_created,
                            env.now(),
                        )
                        .await?;
                }
                let cp_mig = mk_key(&format!("course_pace_{cpid}"), "");
                if !selection.export_object("course_paces", &cp_mig, false) {
                    continue;
                }
                any_pace = true;
                let _ = writeln!(cp_xml, "  <course_pace identifier=\"{}\">", html_escape(&cp_mig));
                xml_tag(&mut cp_xml, 4, "workflow_state", cp_ws);
                if let Some(ed) = end_date {
                    xml_tag(&mut cp_xml, 4, "end_date", &ed.format("%Y-%m-%d").to_string());
                }
                if let Some(pa) = published_at {
                    xml_tag(&mut cp_xml, 4, "published_at", &ims_dt(Some(*pa)));
                }
                xml_tag(&mut cp_xml, 4, "exclude_weekends", if *excl_wknd { "true" } else { "false" });
                cp_xml.push_str("    <selected_days_to_skip>\n");
                for d in skip_days {
                    xml_tag(&mut cp_xml, 6, "day_of_week", d);
                }
                cp_xml.push_str("    </selected_days_to_skip>\n");
                if let Some(ttc) = ttc_days {
                    xml_tag(&mut cp_xml, 4, "time_to_complete_calendar_days", &ttc.to_string());
                }
                xml_tag(&mut cp_xml, 4, "hard_end_dates", if *hard_end { "true" } else { "false" });
                let cpmis: Vec<(i64, i32, Option<i64>)> = sqlx::query_as(
                    "SELECT id, duration, module_item_id FROM course_pace_module_items
                     WHERE course_pace_id=$1 ORDER BY id",
                )
                .bind(cpid)
                .fetch_all(env.pool)
                .await?;
                cp_xml.push_str("    <module_items>\n");
                for (cpmi_id, dur, mod_item_id) in cpmis {
                    let Some(mi_id) = mod_item_id else { continue };
                    cp_xml.push_str("      <module_item>\n");
                    xml_tag(&mut cp_xml, 8, "duration", &dur.to_string());
                    xml_tag(&mut cp_xml, 8, "module_item_identifierref", &mk_key(&format!("content_tag_{mi_id}"), ""));
                    xml_tag(&mut cp_xml, 8, "pace_item_identifier", &mk_key(&format!("course_pace_module_item_{cpmi_id}"), ""));
                    cp_xml.push_str("      </module_item>\n");
                }
                cp_xml.push_str("    </module_items>\n  </course_pace>\n");
            }
            if any_pace {
                cp_xml.push_str("</course_paces>\n");
                text_files.insert("course_settings/course_paces.xml".into(), cp_xml);
                settings_files.push("course_paces.xml".into());
            }
        }

        // 3. external_feeds.xml
        if !feeds.is_empty() {
            let mut ef_xml = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<externalFeeds xmlns=\"{CANVAS_NS}\">\n");
            let mut any_feed = false;
            for (fid, title, url, verb, hm) in &feeds {
                let fmid = mk_key(&format!("external_feed_{fid}"), "");
                if !selection.export_object("external_feeds", &fmid, false) {
                    continue;
                }
                any_feed = true;
                let _ = writeln!(ef_xml, "  <externalFeed identifier=\"{}\">", html_escape(&fmid));
                xml_tag(&mut ef_xml, 4, "title", title.as_deref().unwrap_or(""));
                xml_tag(&mut ef_xml, 4, "url", url);
                if let Some(v) = verb {
                    xml_tag(&mut ef_xml, 4, "verbosity", v);
                }
                if let Some(h) = hm.as_deref().filter(|s| !s.is_empty()) {
                    xml_tag(&mut ef_xml, 4, "header_match", h);
                }
                ef_xml.push_str("  </externalFeed>\n");
            }
            if any_feed || !selection.is_selective {
                ef_xml.push_str("</externalFeeds>\n");
                text_files.insert("course_settings/external_feeds.xml".into(), ef_xml);
                settings_files.push("external_feeds.xml".into());
            }
        }

        // 4. assignment_groups.xml
        {
            let mut ag_xml = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<assignmentGroups xmlns=\"{CANVAS_NS}\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" xsi:schemaLocation=\"{CANVAS_NS} {XSD_URI}\">\n"
            );
            for (gid, gname, pos, weight, rules, g_created, g_updated) in &groups {
                let gmid = &group_keys[gid];
                if !selection.export_object("assignment_groups", gmid, false) {
                    continue;
                }
                if let Some(m) = master.as_deref_mut() {
                    if !m.should_export(*g_updated, false) {
                        continue;
                    }
                    let _ = m
                        .record_exported(
                            env.pool,
                            "AssignmentGroup",
                            "AssignmentGroup",
                            *gid,
                            "assignment_group",
                            *g_created,
                            env.now(),
                        )
                        .await?;
                }
                let _ = writeln!(ag_xml, "  <assignmentGroup identifier=\"{}\">", html_escape(gmid));
                xml_tag(&mut ag_xml, 4, "title", gname);
                if let Some(p) = pos {
                    xml_tag(&mut ag_xml, 4, "position", &p.to_string());
                }
                if let Some(w) = weight {
                    xml_tag(&mut ag_xml, 4, "group_weight", &format!("{w:.1}"));
                }
                if let Some(rraw) = rules.as_deref().filter(|s| !s.trim().is_empty()) {
                    ag_xml.push_str("    <rules>\n");
                    for line in rraw.lines() {
                        if let Some((k, v)) = line.split_once(':') {
                            let k = k.trim();
                            let v = v.trim();
                            if !k.is_empty() && !v.is_empty() {
                                ag_xml.push_str("      <rule>\n");
                                xml_tag(&mut ag_xml, 8, "drop_type", k);
                                xml_tag(&mut ag_xml, 8, "drop_count", v);
                                ag_xml.push_str("      </rule>\n");
                            }
                        }
                    }
                    ag_xml.push_str("    </rules>\n");
                }
                ag_xml.push_str("  </assignmentGroup>\n");
            }
            ag_xml.push_str("</assignmentGroups>\n");
            text_files.insert("course_settings/assignment_groups.xml".into(), ag_xml);
            settings_files.push("assignment_groups.xml".into());
        }

        // 5. grading_standards.xml
        if !gstds.is_empty() {
            let mut gs_xml = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<gradingStandards xmlns=\"{CANVAS_NS}\">\n");
            let mut any_gs = false;
            for (gsid, title, data, ver, pb) in &gstds {
                let gsmid = mk_key(&format!("grading_standard_{gsid}"), "");
                if !selection.export_object("grading_standards", &gsmid, false) {
                    continue;
                }
                any_gs = true;
                let _ = writeln!(
                    gs_xml,
                    "  <gradingStandard identifier=\"{}\" version=\"{}\">",
                    html_escape(&gsmid),
                    ver.unwrap_or(2)
                );
                xml_tag(&mut gs_xml, 4, "title", title);
                let data_json = yaml_grading_data_to_json(data.as_deref().unwrap_or(""));
                xml_tag(&mut gs_xml, 4, "data", &data_json);
                xml_tag(&mut gs_xml, 4, "points_based", if pb.unwrap_or(false) { "true" } else { "false" });
                xml_tag(&mut gs_xml, 4, "scaling_factor", "1.0");
                gs_xml.push_str("  </gradingStandard>\n");
            }
            if any_gs || !selection.is_selective {
                gs_xml.push_str("</gradingStandards>\n");
                text_files.insert("course_settings/grading_standards.xml".into(), gs_xml);
                settings_files.push("grading_standards.xml".into());
            }
        }

        // 6. rubrics.xml (matches `CC::Rubrics#create_rubrics`; runs BEFORE `learning_outcomes.xml`)
        if !rubric_assocs.is_empty() {
            let mut rb_xml = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rubrics xmlns=\"{CANVAS_NS}\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" xsi:schemaLocation=\"{CANVAS_NS} {XSD_URI}\">\n"
            );
            let mut exported_rubric_ids: HashSet<i64> = HashSet::new();
            for ra in &rubric_assocs {
                let rid: i64 = ra.get("rubric_id");
                if exported_rubric_ids.contains(&rid) {
                    continue;
                }
                let rmid = mk_key(&format!("rubric_{rid}"), "");
                let mut should_export = selection.export_object("rubrics", &rmid, false);
                if !should_export
                    && ra.get::<Option<String>, _>("association_type").as_deref()
                        == Some("Assignment")
                {
                    if let Some(aid) = ra.get::<Option<i64>, _>("association_id") {
                        let a_mig = mk_key(&format!("assignment_{aid}"), "");
                        if selection.export_object("assignments", &a_mig, false) {
                            should_export = true;
                        } else if let Some(&(tid, is_ann)) = topic_by_asgn.get(&aid) {
                            let t_mig = mk_key(&format!("discussion_topic_{tid}"), "");
                            if selection.export_object("discussion_topics", &t_mig, is_ann) {
                                should_export = true;
                            }
                        } else if let Some(&qid) = quiz_by_asgn.get(&aid) {
                            let q_mig = mk_key(&format!("quizzes:quiz_{qid}"), "");
                            if selection.export_object("quizzes", &q_mig, false) {
                                should_export = true;
                            }
                        } else if let Some(&pid) = page_by_asgn.get(&aid) {
                            let p_mig = mk_key(&format!("wiki_page_{pid}"), "");
                            if selection.export_object("wiki_pages", &p_mig, false) {
                                should_export = true;
                            }
                        }
                    }
                }
                if !should_export {
                    continue;
                }
                if let Some(m) = master.as_deref_mut() {
                    if !m.should_export(ra.get("r_updated_at"), false) {
                        continue;
                    }
                    let _ = m
                        .record_exported(
                            env.pool,
                            "Rubric",
                            "Rubric",
                            rid,
                            "rubric",
                            ra.get("r_created_at"),
                            env.now(),
                        )
                        .await?;
                }
                exported_rubric_ids.insert(rid);

                // Implicitly add all aligned learning outcomes to selection
                let aligned_los: Vec<i64> = sqlx::query_scalar(
                    "SELECT DISTINCT learning_outcome_id FROM content_tags
                     WHERE content_type='Rubric' AND content_id=$1 AND tag_type='learning_outcome'
                       AND workflow_state<>'deleted' AND learning_outcome_id IS NOT NULL",
                )
                .bind(rid)
                .fetch_all(env.pool)
                .await?;
                for lo_id in aligned_los {
                    selection.add_item(
                        "learning_outcomes",
                        mk_key(&format!("learning_outcome_{lo_id}"), ""),
                    );
                }

                let r_ctx_type: Option<String> = ra.get("r_ctx_type");
                let r_ctx_id: Option<i64> = ra.get("r_ctx_id");
                let title: String = ra.get::<Option<String>, _>("title").unwrap_or_default();
                let desc: Option<String> = ra.get("description");
                let data: Option<String> = ra.get("data");
                let pts: Option<f64> = ra.get("points_possible");
                let ro: Option<bool> = ra.get("read_only");
                let reuse: Option<bool> = ra.get("reusable");
                let pub_flag: Option<bool> = ra.get("public");
                let hide_tot: Option<bool> = ra.get("r_hide_score_total");
                let ff_comments: Option<bool> = ra.get("free_form_criterion_comments");
                let order: Option<String> = ra.get("rating_order");

                let _ = writeln!(rb_xml, "  <rubric identifier=\"{}\">", html_escape(&rmid));
                if r_ctx_type.as_deref() != Some("Course") || r_ctx_id != Some(course_id) {
                    xml_tag(&mut rb_xml, 4, "external_identifier", &rid.to_string());
                }
                if let Some(b) = ro {
                    xml_tag(&mut rb_xml, 4, "read_only", if b { "true" } else { "false" });
                }
                if !title.is_empty() {
                    xml_tag(&mut rb_xml, 4, "title", &title);
                }
                if let Some(b) = reuse {
                    xml_tag(&mut rb_xml, 4, "reusable", if b { "true" } else { "false" });
                }
                if let Some(b) = pub_flag {
                    xml_tag(&mut rb_xml, 4, "public", if b { "true" } else { "false" });
                }
                if let Some(p) = pts {
                    xml_tag(&mut rb_xml, 4, "points_possible", &format!("{p}"));
                }
                if let Some(b) = hide_tot {
                    xml_tag(&mut rb_xml, 4, "hide_score_total", if b { "true" } else { "false" });
                }
                if let Some(b) = ff_comments {
                    xml_tag(
                        &mut rb_xml,
                        4,
                        "free_form_criterion_comments",
                        if b { "true" } else { "false" },
                    );
                }
                if let Some(o) = order.as_deref().filter(|s| !s.is_empty()) {
                    xml_tag(&mut rb_xml, 4, "rating_order", o);
                }
                if let Some(d) = desc.as_deref() {
                    xml_tag(&mut rb_xml, 4, "description", d);
                }
                rb_xml.push_str("    <criteria>\n");
                if let Some(raw_yaml) = data.as_deref() {
                    if let Ok(R::Array(criteria)) = canvas_core::yaml::decode_ruby(raw_yaml) {
                        for crit in criteria {
                            let get_val = |k: &str| -> Option<&R> {
                                match &crit {
                                    R::Hash(h) | R::HashWithIndifferentAccess(h) => h
                                        .iter()
                                        .find(|(hk, _)| matches!(hk, R::Symbol(s) | R::Str(s) if s == k))
                                        .map(|(_, v)| v),
                                    _ => None,
                                }
                            };
                            let val_to_str = |v: &R| -> String {
                                match v {
                                    R::Str(s) | R::Symbol(s) => s.clone(),
                                    R::Int(n) => n.to_string(),
                                    R::Float(f) => f.to_string(),
                                    R::Bool(b) => if *b { "true".into() } else { "false".into() },
                                    _ => String::new(),
                                }
                            };
                            rb_xml.push_str("      <criterion>\n");
                            xml_tag(
                                &mut rb_xml,
                                8,
                                "criterion_id",
                                &get_val("id").map(&val_to_str).unwrap_or_default(),
                            );
                            xml_tag(
                                &mut rb_xml,
                                8,
                                "points",
                                &get_val("points").map(&val_to_str).unwrap_or_default(),
                            );
                            if let Some(mp) = get_val("mastery_points").filter(|v| !matches!(v, R::Nil)) {
                                xml_tag(&mut rb_xml, 8, "mastery_points", &val_to_str(mp));
                            }
                            if let Some(ifs) = get_val("ignore_for_scoring").filter(|v| !matches!(v, R::Nil)) {
                                xml_tag(&mut rb_xml, 8, "ignore_for_scoring", &val_to_str(ifs));
                            }
                            xml_tag(
                                &mut rb_xml,
                                8,
                                "description",
                                &get_val("description").map(&val_to_str).unwrap_or_default(),
                            );
                            if let Some(ld) = get_val("long_description")
                                .map(&val_to_str)
                                .filter(|s| !s.is_empty())
                            {
                                xml_tag(&mut rb_xml, 8, "long_description", &ld);
                            }
                            if let Some(cur) = get_val("criterion_use_range")
                                .map(&val_to_str)
                                .filter(|s| !s.is_empty())
                            {
                                xml_tag(&mut rb_xml, 8, "criterion_use_range", &cur);
                            }
                            if let Some(lo_id) = get_val("learning_outcome_id").and_then(|v| match v {
                                R::Int(n) => Some(*n),
                                R::Str(s) => s.parse::<i64>().ok(),
                                _ => None,
                            }) {
                                let lo_ctx: Option<(Option<String>, Option<i64>)> = sqlx::query_as(
                                    "SELECT context_type, context_id FROM learning_outcomes
                                     WHERE id=$1 AND workflow_state<>'deleted' LIMIT 1",
                                )
                                .bind(lo_id)
                                .fetch_optional(env.pool)
                                .await?;
                                if let Some((lct, lcid)) = lo_ctx {
                                    if lct.as_deref() == Some("Course") && lcid == Some(course_id) {
                                        xml_tag(
                                            &mut rb_xml,
                                            8,
                                            "learning_outcome_identifierref",
                                            &mk_key(&format!("learning_outcome_{lo_id}"), ""),
                                        );
                                    } else {
                                        xml_tag(
                                            &mut rb_xml,
                                            8,
                                            "learning_outcome_external_identifier",
                                            &lo_id.to_string(),
                                        );
                                    }
                                }
                            }
                            if let Some(R::Array(ratings)) = get_val("ratings") {
                                if !ratings.is_empty() {
                                    rb_xml.push_str("        <ratings>\n");
                                    for rat in ratings {
                                        let rget = |k: &str| -> String {
                                            match rat {
                                                R::Hash(h) | R::HashWithIndifferentAccess(h) => h
                                                    .iter()
                                                    .find(|(hk, _)| {
                                                        matches!(hk, R::Symbol(s) | R::Str(s) if s == k)
                                                    })
                                                    .map(|(_, v)| val_to_str(v))
                                                    .unwrap_or_default(),
                                                _ => String::new(),
                                            }
                                        };
                                        rb_xml.push_str("          <rating>\n");
                                        xml_tag(&mut rb_xml, 12, "description", &rget("description"));
                                        xml_tag(&mut rb_xml, 12, "points", &rget("points"));
                                        xml_tag(&mut rb_xml, 12, "criterion_id", &rget("criterion_id"));
                                        let rld = rget("long_description");
                                        if !rld.is_empty() {
                                            xml_tag(&mut rb_xml, 12, "long_description", &rld);
                                        }
                                        xml_tag(&mut rb_xml, 12, "id", &rget("id"));
                                        rb_xml.push_str("          </rating>\n");
                                    }
                                    rb_xml.push_str("        </ratings>\n");
                                }
                            }
                            rb_xml.push_str("      </criterion>\n");
                        }
                    }
                }
                rb_xml.push_str("    </criteria>\n  </rubric>\n");
            }
            rb_xml.push_str("</rubrics>\n");
            text_files.insert("course_settings/rubrics.xml".into(), rb_xml);
            settings_files.push("rubrics.xml".into());
        }

        // 7. learning_outcomes.xml (matches `CC::LearningOutcomes#create_learning_outcomes`)
        if let Some(lo_xml) = build_learning_outcomes_xml(
            env.pool,
            course_id,
            global,
            shard_id,
            &selection,
            &mut link_ctx,
        )
        .await?
        {
            text_files.insert("course_settings/learning_outcomes.xml".into(), lo_xml);
            settings_files.push("learning_outcomes.xml".into());
        }

        // 7b. lti_context_controls.xml
        let lti_controls: Vec<(i64, i64, bool)> = sqlx::query_as(
            "SELECT c.id, c.deployment_id, COALESCE(c.available, false)
             FROM lti_context_controls c
             JOIN context_external_tools cet ON cet.id = c.deployment_id
             WHERE c.course_id=$1
               AND c.workflow_state NOT IN ('deleted', 'deleted_with_context')
               AND cet.workflow_state<>'deleted'
             ORDER BY c.id",
        )
        .bind(course_id)
        .fetch_all(env.pool)
        .await?;
        let selected_controls: Vec<_> = lti_controls
            .into_iter()
            .filter(|(_, dep_id, _)| {
                let dep_mig = mk_key(&format!("context_external_tool_{dep_id}"), "");
                selection.export_object("context_external_tools", &dep_mig, false)
            })
            .collect();
        if !selected_controls.is_empty() {
            let mut lcc_xml = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<lti_context_controls xmlns=\"{CANVAS_NS}\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" xsi:schemaLocation=\"{CANVAS_NS} {XSD_URI}\">\n"
            );
            for (cid, dep_id, avail) in &selected_controls {
                let cmig = mk_key(&format!("lti:context_control_{cid}"), "");
                let dep_mig = mk_key(&format!("context_external_tool_{dep_id}"), "");
                let _ = writeln!(
                    lcc_xml,
                    "  <lti_context_control identifier=\"{}\">",
                    html_escape(&cmig)
                );
                xml_tag(&mut lcc_xml, 4, "available", if *avail { "true" } else { "false" });
                xml_tag(&mut lcc_xml, 4, "deployment_migration_id", &dep_mig);
                lcc_xml.push_str("  </lti_context_control>\n");
            }
            lcc_xml.push_str("</lti_context_controls>\n");
            text_files.insert("course_settings/lti_context_controls.xml".into(), lcc_xml);
            settings_files.push("lti_context_controls.xml".into());
        }

        // 8. events.xml
        if !events.is_empty() {
            let mut ev_xml = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<events xmlns=\"{CANVAS_NS}\">\n");
            let mut any_ev = false;
            for (
                eid,
                title,
                desc,
                sa,
                ea,
                loc,
                addr,
                all_day,
                all_day_date,
                rrule,
                series_uuid,
                series_head,
                blackout_date,
                e_created,
                e_updated,
            ) in &events
            {
                let emid = mk_key(&format!("calendar_event_{eid}"), "");
                if !selection.export_object("calendar_events", &emid, false) {
                    continue;
                }
                if let Some(m) = master.as_deref_mut() {
                    if !m.should_export(*e_updated, false) {
                        continue;
                    }
                    let _ = m
                        .record_exported(
                            env.pool,
                            "CalendarEvent",
                            "CalendarEvent",
                            *eid,
                            "calendar_event",
                            *e_created,
                            env.now(),
                        )
                        .await?;
                }
                any_ev = true;
                let _ = writeln!(ev_xml, "  <event identifier=\"{}\">", html_escape(&emid));
                xml_tag(&mut ev_xml, 4, "title", title.as_deref().unwrap_or(""));
                if let Some(d) = desc {
                    let rw = link_ctx.rewrite_html(d);
                    xml_tag(&mut ev_xml, 4, "description", &rw);
                }
                if sa.is_some() {
                    xml_tag(&mut ev_xml, 4, "start_at", &ims_dt(*sa));
                }
                if ea.is_some() {
                    xml_tag(&mut ev_xml, 4, "end_at", &ims_dt(*ea));
                }
                if let Some(l) = loc.as_deref().filter(|s| !s.is_empty()) {
                    xml_tag(&mut ev_xml, 4, "location_name", l);
                }
                if let Some(a) = addr.as_deref().filter(|s| !s.is_empty()) {
                    xml_tag(&mut ev_xml, 4, "location_address", a);
                }
                if all_day.unwrap_or(false) {
                    xml_tag(&mut ev_xml, 4, "all_day", "true");
                    if all_day_date.is_some() {
                        xml_tag(&mut ev_xml, 4, "all_day_date", &ims_date(*all_day_date));
                    }
                }
                if let Some(rr) = rrule.as_deref().filter(|s| !s.is_empty()) {
                    xml_tag(&mut ev_xml, 4, "rrule", rr);
                }
                if let Some(su) = series_uuid.as_deref().filter(|s| !s.is_empty()) {
                    xml_tag(&mut ev_xml, 4, "series_uuid", su);
                }
                if series_head.unwrap_or(false) {
                    xml_tag(&mut ev_xml, 4, "series_head", "true");
                }
                if blackout_date.unwrap_or(false) {
                    xml_tag(&mut ev_xml, 4, "blackout_date", "true");
                }
                ev_xml.push_str("  </event>\n");
            }
            if any_ev || !selection.is_selective {
                ev_xml.push_str("</events>\n");
                text_files.insert("course_settings/events.xml".into(), ev_xml);
                settings_files.push("events.xml".into());
            }
        }

        // 9. late_policy.xml (only if export_symbol?(:all_course_settings))
        if selection.export_symbol("all_course_settings") {
            if let Some((lpid, m_en, m_ded, l_en, l_ded, l_int, min_en, min_pct)) = &late_policy {
                let lpmid = mk_key(&format!("late_policy_{lpid}"), "");
                let mut lp_xml = format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<late_policy identifier=\"{}\" xmlns=\"{CANVAS_NS}\">\n",
                    html_escape(&lpmid)
                );
                xml_tag(&mut lp_xml, 2, "missing_submission_deduction_enabled", if *m_en { "true" } else { "false" });
                if let Some(v) = m_ded {
                    xml_tag(&mut lp_xml, 2, "missing_submission_deduction", &format!("{v}"));
                }
                xml_tag(&mut lp_xml, 2, "late_submission_deduction_enabled", if *l_en { "true" } else { "false" });
                if let Some(v) = l_ded {
                    xml_tag(&mut lp_xml, 2, "late_submission_deduction", &format!("{v}"));
                }
                if let Some(v) = l_int {
                    xml_tag(&mut lp_xml, 2, "late_submission_interval", v);
                }
                xml_tag(&mut lp_xml, 2, "late_submission_minimum_percent_enabled", if *min_en { "true" } else { "false" });
                if let Some(v) = min_pct {
                    xml_tag(&mut lp_xml, 2, "late_submission_minimum_percent", &format!("{v}"));
                }
                lp_xml.push_str("</late_policy>\n");
                text_files.insert("course_settings/late_policy.xml".into(), lp_xml);
                settings_files.push("late_policy.xml".into());
            }
        }

        // 10. context.xml (omitted when for_course_copy)
        if !for_course_copy {
            let acc: Option<(String, Option<String>)> = sqlx::query_as(
                "SELECT name, uuid FROM accounts WHERE id=$1",
            )
            .bind(root_account_id)
            .fetch_optional(env.pool)
            .await?;
            let (aname, auuid) = acc.unwrap_or_default();
            let mut ctx_xml = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<context_info xmlns=\"{CANVAS_NS}\">\n");
            xml_tag(&mut ctx_xml, 2, "course_id", &course_id.to_string());
            xml_tag(&mut ctx_xml, 2, "course_name", &course_name);
            xml_tag(&mut ctx_xml, 2, "root_account_id", &root_account_id.to_string());
            xml_tag(&mut ctx_xml, 2, "root_account_name", &aname);
            xml_tag(&mut ctx_xml, 2, "root_account_uuid", auuid.as_deref().unwrap_or(""));
            xml_tag(&mut ctx_xml, 2, "canvas_domain", "");
            ctx_xml.push_str("</context_info>\n");
            text_files.insert("course_settings/context.xml".into(), ctx_xml);
            settings_files.push("context.xml".into());
        }

        // 11. syllabus.html
        if selection.export_symbol("syllabus_body") || selection.export_symbol("all_syllabus_body") {
            if let Some(syl) = syllabus_body.as_deref().filter(|s| !s.is_empty()) {
                let rw = link_ctx.rewrite_html(syl);
                text_files.insert(
                    "course_settings/syllabus.html".into(),
                    html_page(&rw, "Syllabus", &[]),
                );
                resources.push(Resource {
                    id: format!("{course_mig_id}_syllabus"),
                    kind: LOR.into(),
                    href: "course_settings/syllabus.html".into(),
                    files: vec!["course_settings/syllabus.html".into()],
                    dependencies: vec![],
                    variant: None,
                });
            }
        }

        // 12. Wiki pages
        for p in &pages {
            let pid: i64 = p.get("id");
            let pmid = mk_key(&format!("wiki_page_{pid}"), "");
            if !selection.export_object("wiki_pages", &pmid, false) {
                continue;
            }
            let p_created: Option<NaiveDateTime> = p.get("created_at");
            let p_updated: Option<NaiveDateTime> = p.get("updated_at");
            if let Some(m) = master.as_deref_mut() {
                if !m.should_export(p_updated, false) {
                    continue;
                }
                let _ = m
                    .record_exported(
                        env.pool,
                        "WikiPage",
                        "WikiPage",
                        pid,
                        "wiki_page",
                        p_created,
                        env.now(),
                    )
                    .await?;
            }
            let title: String = p.get::<Option<String>, _>("title").unwrap_or_default();
            let url: String = p.get::<Option<String>, _>("url").unwrap_or_default();
            let body: String = p.get::<Option<String>, _>("body").unwrap_or_default();
            let ws: String = p.get::<Option<String>, _>("workflow_state").unwrap_or_else(|| "active".into());
            let er: String = p.get::<Option<String>, _>("editing_roles").unwrap_or_default();
            let notify = false;
            let is_front = front_page_url.as_deref() == Some(url.as_str());
            let rw = link_ctx.rewrite_html(&body);
            let mut meta = vec![
                ("identifier", pmid.clone()),
                ("editing_roles", er),
                ("workflow_state", ws),
            ];
            if notify {
                meta.push(("notify_of_update", "true".into()));
            }
            if is_front {
                meta.push(("front_page", "true".into()));
            }
            if let Some(td) = p.get::<Option<NaiveDateTime>, _>("todo_date") {
                meta.push(("todo_date", ims_dt(Some(td))));
            }
            if let Some(pa) = p.get::<Option<NaiveDateTime>, _>("publish_at") {
                meta.push(("publish_at", ims_dt(Some(pa))));
            }
            if let Some(ua) = p.get::<Option<NaiveDateTime>, _>("unlock_at") {
                meta.push(("unlock_at", ims_dt(Some(ua))));
            }
            if let Some(la) = p.get::<Option<NaiveDateTime>, _>("lock_at") {
                meta.push(("lock_at", ims_dt(Some(la))));
            }
            let rel = format!("wiki_content/{url}.html");
            text_files.insert(rel, html_page(&rw, &title, &meta));
            resources.push(Resource::page(pmid, &url, false));
        }

        // 13. Assignments (CC 1.1 and CC 1.3) — excluding discussion/quiz submittables
        for a in &all_asgns {
            let st = a
                .get::<Option<String>, _>("submission_types")
                .unwrap_or_default();
            if st.contains("discussion_topic") || st.contains("online_quiz") {
                continue;
            }
            let aid: i64 = a.get("id");
            let amid = link_ctx.assignment_mig_ids[&aid].clone();
            if !selection.export_object("assignments", &amid, false) {
                continue;
            }
            let a_created: Option<NaiveDateTime> = a.get("created_at");
            let a_updated: Option<NaiveDateTime> = a.get("updated_at");
            if let Some(m) = master.as_deref_mut() {
                if !m.should_export(a_updated, false) {
                    continue;
                }
                let _ = m
                    .record_exported(
                        env.pool,
                        "Assignment",
                        "Assignment",
                        aid,
                        "assignment",
                        a_created,
                        env.now(),
                    )
                    .await?;
            }
            let title: String = a.get::<Option<String>, _>("title").unwrap_or_default();
            let desc: String = a.get::<Option<String>, _>("description").unwrap_or_default();
            let rw_desc = link_ctx.rewrite_html(&desc);
            let slug = to_url(&title);
            let html_path = format!("{amid}/{slug}.html");
            text_files.insert(
                html_path.clone(),
                html_page(&rw_desc, &format!("Assignment: {title}"), &[]),
            );
            let ra = asgn_rubric_assoc.get(&aid).map(|&idx| &rubric_assocs[idx]);
            let inner = build_canvas_assignment_inner(
                env.pool,
                a,
                course_id,
                global,
                shard_id,
                &group_keys,
                &selection,
                ra,
                2,
            )
            .await?;

            if version == Version::V13 {
                let mut xml = format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<assignment identifier=\"{}\" xmlns=\"http://www.imsglobal.org/xsd/imscc_extensions/assignment\">\n",
                    html_escape(&amid)
                );
                xml_tag(&mut xml, 2, "title", &title);
                let _ = writeln!(xml, "  <text texttype=\"text/html\">{}</text>", html_escape(&rw_desc));
                xml.push_str("  <gradable>true</gradable>\n  <extensions>\n");
                let _ = writeln!(xml, "    <assignment identifier=\"{}_canvas\" xmlns=\"{CANVAS_NS}\">", html_escape(&amid));
                xml.push_str(&inner);
                xml.push_str("    </assignment>\n  </extensions>\n</assignment>\n");
                text_files.insert(format!("{amid}/assignment.xml"), xml);
            } else {
                let xml = format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<assignment identifier=\"{}\" xmlns=\"{CANVAS_NS}\">\n{inner}</assignment>\n",
                    html_escape(&amid)
                );
                text_files.insert(format!("{amid}/assignment_settings.xml"), xml);
            }
            resources.extend(Resource::assignment(version, amid, &title));
        }

        // 14. Discussion Topics & Announcements
        for t in &topics {
            let tid: i64 = t.get("id");
            let is_ann = t.get::<Option<String>, _>("type").as_deref() == Some("Announcement");
            let tmid = link_ctx.topic_mig_ids[&tid].clone();
            let topic_asgn_id: Option<i64> = t.get("assignment_id");
            let asgn_selected = topic_asgn_id.is_some_and(|aid| {
                let am = mk_key(&format!("assignment_{aid}"), "");
                selection.export_object("assignments", &am, false)
            });
            if !selection.export_object("discussion_topics", &tmid, is_ann) && !asgn_selected {
                continue;
            }
            if let Some(att_id) = t.get::<Option<i64>, _>("attachment_id") {
                selection.add_item("attachments", mk_key(&format!("attachment_{att_id}"), ""));
            }
            if let Some(m) = master.as_deref_mut() {
                // TopicResources: export_object?(topic) || export_object?(topic.assignment)
                let asgn_updated = topic_asgn_id
                    .and_then(|aid| asgn_idx_by_id.get(&aid))
                    .and_then(|&i| all_asgns[i].get::<Option<NaiveDateTime>, _>("updated_at"));
                if !m.should_export(t.get("updated_at"), false)
                    && !asgn_updated.is_some_and(|u| m.should_export(Some(u), false))
                {
                    continue;
                }
                let _ = m
                    .record_exported(
                        env.pool,
                        "DiscussionTopic",
                        if is_ann { "Announcement" } else { "DiscussionTopic" },
                        tid,
                        "discussion_topic",
                        t.get("created_at"),
                        env.now(),
                    )
                    .await?;
            }
            let title: String = t.get::<Option<String>, _>("title").unwrap_or_default();
            let msg: String = t.get::<Option<String>, _>("message").unwrap_or_default();
            let rw_msg = link_ctx.rewrite_html(&msg);
            let mmid = mk_key(&format!("discussion_topic_{tid}"), "meta");
            let txml = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<topic xmlns=\"http://www.imsglobal.org/xsd/imsccv1p1/imsdt_v1p1\">\n  <title>{}</title>\n  <text texttype=\"text/html\">{}</text>\n</topic>\n",
                html_escape(&title),
                html_escape(&rw_msg)
            );
            text_files.insert(format!("{tmid}.xml"), txml);
            let mut mxml = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<topicMeta identifier=\"{}\" xmlns=\"{CANVAS_NS}\">\n",
                html_escape(&mmid)
            );
            xml_tag(&mut mxml, 2, "topic_id", &tmid);
            xml_tag(&mut mxml, 2, "title", &title);
            if let Some(dp) = t.get::<Option<NaiveDateTime>, _>("delayed_post_at") {
                xml_tag(&mut mxml, 2, "delayed_post_at", &ims_dt(Some(dp)));
            }
            if let Some(la) = t.get::<Option<NaiveDateTime>, _>("lock_at") {
                xml_tag(&mut mxml, 2, "lock_at", &ims_dt(Some(la)));
            }
            if let Some(p) = t.get::<Option<i32>, _>("position") {
                xml_tag(&mut mxml, 2, "position", &p.to_string());
            }
            if let Some(efid) = t.get::<Option<i64>, _>("external_feed_id") {
                xml_tag(
                    &mut mxml,
                    2,
                    "external_feed_identifierref",
                    &mk_key(&format!("external_feed_{efid}"), ""),
                );
            }
            if let Some(att_id) = t.get::<Option<i64>, _>("attachment_id") {
                xml_tag(
                    &mut mxml,
                    2,
                    "attachment_identifierref",
                    &mk_key(&format!("attachment_{att_id}"), ""),
                );
            }
            xml_tag(&mut mxml, 2, "type", if is_ann { "announcement" } else { "topic" });
            xml_tag(&mut mxml, 2, "discussion_type", t.get::<Option<String>, _>("discussion_type").as_deref().unwrap_or("threaded"));
            if t.get::<Option<bool>, _>("pinned").unwrap_or(false) {
                xml_tag(&mut mxml, 2, "pinned", "true");
            }
            if t.get::<Option<bool>, _>("require_initial_post").unwrap_or(false) {
                xml_tag(&mut mxml, 2, "require_initial_post", "true");
            }
            xml_tag(&mut mxml, 2, "workflow_state", t.get::<Option<String>, _>("workflow_state").as_deref().unwrap_or("active"));
            for flag in [
                "allow_rating",
                "only_graders_can_rate",
                "sort_by_rating",
                "sort_order_locked",
                "expanded",
                "expanded_locked",
            ] {
                if let Some(b) = t.get::<Option<bool>, _>(flag) {
                    xml_tag(&mut mxml, 2, flag, if b { "true" } else { "false" });
                }
            }
            if let Some(so) = t.get::<Option<String>, _>("sort_order").filter(|s| !s.is_empty()) {
                xml_tag(&mut mxml, 2, "sort_order", &so);
            }
            if let Some(td) = t.get::<Option<NaiveDateTime>, _>("todo_date") {
                xml_tag(&mut mxml, 2, "todo_date", &ims_dt(Some(td)));
            }
            if t.get::<Option<bool>, _>("locked").unwrap_or(false) {
                xml_tag(&mut mxml, 2, "locked", "true");
            }
            if let Some(rc) = t.get::<Option<i32>, _>("reply_to_entry_required_count") {
                if rc > 0 {
                    xml_tag(&mut mxml, 2, "reply_to_entry_required_count", &rc.to_string());
                }
            }
            if let Some(aid) = topic_asgn_id {
                if let Some(&aidx) = asgn_idx_by_id.get(&aid) {
                    let a_row = &all_asgns[aidx];
                    let amid = link_ctx.assignment_mig_ids[&aid].clone();
                    let ra = asgn_rubric_assoc.get(&aid).map(|&idx| &rubric_assocs[idx]);
                    let a_inner = build_canvas_assignment_inner(
                        env.pool,
                        a_row,
                        course_id,
                        global,
                        shard_id,
                        &group_keys,
                        &selection,
                        ra,
                        4,
                    )
                    .await?;
                    let _ = writeln!(mxml, "  <assignment identifier=\"{}\">", html_escape(&amid));
                    mxml.push_str(&a_inner);
                    let subs = sqlx::query(
                        "SELECT id, title, sub_assignment_tag, points_possible, grading_type, workflow_state,
                                due_at, lock_at, unlock_at, created_at
                         FROM assignments
                         WHERE parent_assignment_id=$1 AND type='SubAssignment' AND workflow_state<>'deleted'
                         ORDER BY id",
                    )
                    .bind(aid)
                    .fetch_all(env.pool)
                    .await?;
                    if !subs.is_empty() {
                        mxml.push_str("    <sub_assignments>\n");
                        for sa in &subs {
                            let sa_id: i64 = sa.get("id");
                            let sa_tag: String = sa.get::<Option<String>, _>("sub_assignment_tag").unwrap_or_default();
                            let sa_created: Option<NaiveDateTime> = sa.get("created_at");
                            let sa_mid = if let Some(m) = master.as_deref_mut() {
                                m.record_exported(
                                    env.pool,
                                    "Assignment",
                                    "SubAssignment",
                                    sa_id,
                                    "sub_assignment",
                                    sa_created,
                                    env.now(),
                                )
                                .await?
                            } else {
                                mk_key(&format!("sub_assignment_{sa_id}"), "")
                            };
                            let _ = writeln!(
                                mxml,
                                "      <sub_assignment identifier=\"{}\" tag=\"{}\">",
                                html_escape(&sa_mid),
                                html_escape(&sa_tag)
                            );
                            xml_tag(&mut mxml, 8, "title", sa.get::<Option<String>, _>("title").as_deref().unwrap_or(&title));
                            xml_tag(&mut mxml, 8, "due_at", &ims_dt(sa.get("due_at")));
                            xml_tag(&mut mxml, 8, "lock_at", &ims_dt(sa.get("lock_at")));
                            xml_tag(&mut mxml, 8, "unlock_at", &ims_dt(sa.get("unlock_at")));
                            xml_tag(&mut mxml, 8, "workflow_state", sa.get::<Option<String>, _>("workflow_state").as_deref().unwrap_or("published"));
                            if let Some(pts) = sa.get::<Option<f64>, _>("points_possible") {
                                xml_tag(&mut mxml, 8, "points_possible", &format!("{pts}"));
                            }
                            xml_tag(&mut mxml, 8, "grading_type", sa.get::<Option<String>, _>("grading_type").as_deref().unwrap_or("points"));
                            xml_tag(&mut mxml, 8, "submission_types", "discussion_topic");
                            mxml.push_str("      </sub_assignment>\n");
                        }
                        mxml.push_str("    </sub_assignments>\n");
                    }
                    mxml.push_str("  </assignment>\n");
                }
            }
            mxml.push_str("</topicMeta>\n");
            text_files.insert(format!("{mmid}.xml"), mxml);
            resources.push(Resource {
                id: tmid.clone(),
                kind: DISCUSSION_TOPIC.into(),
                href: String::new(),
                files: vec![format!("{tmid}.xml")],
                dependencies: vec![mmid.clone()],
                variant: None,
            });
            resources.push(Resource {
                id: mmid.clone(),
                kind: LOR.into(),
                href: format!("{mmid}.xml"),
                files: vec![format!("{mmid}.xml")],
                dependencies: vec![],
                variant: None,
            });
        }
    }

    // 15. Classic Quizzes (QTI 1.2 XML + assessment_meta.xml)
    for q in &quizzes {
        let qid: i64 = q.get("id");
        let qmid = mk_key(&format!("quizzes:quiz_{qid}"), "");
        let q_asgn_selected = q.get::<Option<i64>, _>("assignment_id").is_some_and(|aid| {
            let am = mk_key(&format!("assignment_{aid}"), "");
            selection.export_object("assignments", &am, false)
        });
        if !selection.export_object("quizzes", &qmid, false) && !q_asgn_selected {
            continue;
        }
        let q_created: Option<NaiveDateTime> = q.get("created_at");
        let q_updated: Option<NaiveDateTime> = q.get("updated_at");
        if let Some(m) = master.as_deref_mut() {
            if !m.should_export(q_updated, false) {
                continue;
            }
            let _ = m
                .record_exported(
                    env.pool,
                    "Quizzes::Quiz",
                    "Quizzes::Quiz",
                    qid,
                    "quizzes:quiz",
                    q_created,
                    env.now(),
                )
                .await?;
        }
        let qtitle: String = q.get::<Option<String>, _>("title").unwrap_or_default();
        let qdesc: String = q.get::<Option<String>, _>("description").unwrap_or_default();
        let alt_mid = mk_key(&format!("quizzes:quiz_{qid}"), "canvas_");
        let qti_xml = build_quiz_qti_12_xml(env.pool, qid, &qmid, &qtitle, global, shard_id).await?;
        let cc_qti_path = if qti_only {
            format!("{qmid}/{qmid}.xml")
        } else {
            format!("{qmid}/assessment_qti.xml")
        };
        text_files.insert(cc_qti_path.clone(), qti_xml.clone());
        let non_cc_path = format!("non_cc_assessments/{qmid}.xml.qti");
        if !qti_only {
            text_files.insert(non_cc_path.clone(), qti_xml);
        }
        let mut meta_xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<quiz identifier=\"{}\" xmlns=\"{CANVAS_NS}\">\n",
            html_escape(&qmid)
        );
        xml_tag(&mut meta_xml, 2, "title", &qtitle);
        xml_tag(&mut meta_xml, 2, "description", &link_ctx.rewrite_html(&qdesc));
        xml_tag(&mut meta_xml, 2, "quiz_type", q.get::<Option<String>, _>("quiz_type").as_deref().unwrap_or("assignment"));
        if let Some(pts) = q.get::<Option<f64>, _>("points_possible") {
            xml_tag(&mut meta_xml, 2, "points_possible", &format!("{pts}"));
        }
        if let Some(tl) = q.get::<Option<i32>, _>("time_limit") {
            xml_tag(&mut meta_xml, 2, "time_limit", &tl.to_string());
        }
        if let Some(aa) = q.get::<Option<i32>, _>("allowed_attempts") {
            xml_tag(&mut meta_xml, 2, "allowed_attempts", &aa.to_string());
        }
        xml_tag(&mut meta_xml, 2, "due_at", &ims_dt(q.get("due_at")));
        xml_tag(&mut meta_xml, 2, "lock_at", &ims_dt(q.get("lock_at")));
        xml_tag(&mut meta_xml, 2, "unlock_at", &ims_dt(q.get("unlock_at")));
        if let Some(sp) = q.get::<Option<String>, _>("scoring_policy") {
            xml_tag(&mut meta_xml, 2, "scoring_policy", &sp);
        }
        if let Some(b) = q.get::<Option<bool>, _>("shuffle_answers") {
            xml_tag(&mut meta_xml, 2, "shuffle_answers", if b { "true" } else { "false" });
        }
        if let Some(b) = q.get::<Option<bool>, _>("show_correct_answers") {
            xml_tag(&mut meta_xml, 2, "show_correct_answers", if b { "true" } else { "false" });
        }
        if let Some(hr) = q.get::<Option<String>, _>("hide_results") {
            xml_tag(&mut meta_xml, 2, "hide_results", &hr);
        }
        if let Some(ac) = q.get::<Option<String>, _>("access_code").filter(|s| !s.is_empty()) {
            xml_tag(&mut meta_xml, 2, "access_code", &ac);
        }
        if let Some(ip) = q.get::<Option<String>, _>("ip_filter").filter(|s| !s.is_empty()) {
            xml_tag(&mut meta_xml, 2, "ip_filter", &ip);
        }
        if let Some(b) = q.get::<Option<bool>, _>("one_question_at_a_time") {
            xml_tag(&mut meta_xml, 2, "one_question_at_a_time", if b { "true" } else { "false" });
        }
        if let Some(b) = q.get::<Option<bool>, _>("cant_go_back") {
            xml_tag(&mut meta_xml, 2, "cant_go_back", if b { "true" } else { "false" });
        }
        xml_tag(&mut meta_xml, 2, "available", if q.get::<Option<String>, _>("workflow_state").as_deref() == Some("available") { "true" } else { "false" });
        if let Some(agid) = q.get::<Option<i64>, _>("assignment_group_id") {
            if let Some(agm) = group_keys.get(&agid) {
                if selection.export_object("assignment_groups", agm, false) {
                    xml_tag(&mut meta_xml, 2, "assignment_group_identifierref", agm);
                }
            }
        }
        if let Some(aid) = q.get::<Option<i64>, _>("assignment_id") {
            if let Some(&aidx) = asgn_idx_by_id.get(&aid) {
                let a_row = &all_asgns[aidx];
                let amid = link_ctx.assignment_mig_ids[&aid].clone();
                let ra = asgn_rubric_assoc.get(&aid).map(|&idx| &rubric_assocs[idx]);
                let a_inner = build_canvas_assignment_inner(
                    env.pool,
                    a_row,
                    course_id,
                    global,
                    shard_id,
                    &group_keys,
                    &selection,
                    ra,
                    4,
                )
                .await?;
                let _ = writeln!(meta_xml, "  <assignment identifier=\"{}\">", html_escape(&amid));
                meta_xml.push_str(&a_inner);
                meta_xml.push_str("  </assignment>\n");
            }
        }
        meta_xml.push_str("</quiz>\n");
        let meta_path = format!("{qmid}/assessment_meta.xml");
        text_files.insert(meta_path.clone(), meta_xml);
        resources.push(Resource {
            id: qmid.clone(),
            kind: if qti_only { QTI_ASSESSMENT_TYPE } else { ASSESSMENT_TYPE }.into(),
            href: String::new(),
            files: vec![cc_qti_path],
            dependencies: vec![alt_mid.clone()],
            variant: None,
        });
        let mut meta_files = vec![meta_path.clone()];
        if !qti_only {
            meta_files.push(non_cc_path);
        }
        resources.push(Resource {
            id: alt_mid,
            kind: LOR.into(),
            href: meta_path,
            files: meta_files,
            dependencies: vec![],
            variant: None,
        });
    }

    if !qti_only {
        // 16. Course files (web_resources/ + files_meta.xml) — runs AFTER all HTML rewriting
        // `Folder.media_folder` (add_course_files, not for course copy) and
        // `Folder.root_folders` (add_media_tracks) create the course's
        // folders, touching the course.
        let course_ra = context_root_account_id(env.pool, "Course", course_id).await?;
        if for_course_copy {
            files::get_or_create_root_folder(env.pool, "Course", course_id, course_ra, env.now())
                .await?;
        } else {
            files::get_or_create_unique_folder(
                env.pool, "Course", course_id, course_ra, "media", "Uploaded Media", env.now(),
            )
            .await?;
        }
        // Add every file referenced in exported HTML to selection
        for &ref_id in &link_ctx.referenced_file_ids {
            selection.add_item("attachments", mk_key(&format!("attachment_{ref_id}"), ""));
        }
        let mut fm_xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<fileMeta xmlns=\"{CANVAS_NS}\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" xsi:schemaLocation=\"{CANVAS_NS} {XSD_URI}\">\n  <folders>\n"
        );
        if !selection.is_selective {
            for (_, _, full, parent, ws, locked) in &folders {
                if parent.is_none() {
                    continue;
                }
                let rel = full.strip_prefix("course files/").unwrap_or(full);
                let is_hidden = ws == "hidden";
                let is_locked = locked.unwrap_or(false);
                if is_hidden || is_locked {
                    let _ = writeln!(fm_xml, "    <folder path=\"{}\">", html_escape(rel));
                    if is_hidden {
                        fm_xml.push_str("      <hidden>true</hidden>\n");
                    }
                    if is_locked {
                        fm_xml.push_str("      <locked>true</locked>\n");
                    }
                    fm_xml.push_str("    </folder>\n");
                }
            }
        }
        fm_xml.push_str("  </folders>\n</fileMeta>\n");
        text_files.insert("course_settings/files_meta.xml".into(), fm_xml);
        settings_files.push("files_meta.xml".into());

        if !for_course_copy {
            for att in &atts {
                let amid = &link_ctx.attachment_mig_ids[&att.id];
                if !selection.export_object("attachments", amid, false) {
                    continue;
                }
                if let Some(rel) = link_ctx.attachment_paths.get(&att.id) {
                    let href = format!("web_resources/{rel}");
                    if let Ok(bytes) = store.read_attachment(env.pool, att, env.now()).await {
                        bin_files.insert(href.clone(), bytes);
                        resources.push(Resource {
                            id: amid.clone(),
                            kind: "webcontent".into(),
                            href: href.clone(),
                            files: vec![href],
                            dependencies: vec![],
                            variant: None,
                        });
                    }
                }
            }
        }

        // 17. External tools (BLTI)
        for (
            tool_id_pk,
            name,
            desc,
            url,
            domain,
            ws,
            consumer_key,
            shared_secret,
            tool_settings_raw,
            not_selectable,
            tool_id,
            lti_version,
            developer_key_id,
            tl_created,
            tl_updated,
        ) in &tools
        {
            let bmid = mk_key(&format!("context_external_tool_{tool_id_pk}"), "");
            if !selection.export_object("context_external_tools", &bmid, false) {
                continue;
            }
            if let Some(m) = master.as_deref_mut() {
                if !m.should_export(*tl_updated, false) {
                    continue;
                }
                let _ = m
                    .record_exported(
                        env.pool,
                        "ContextExternalTool",
                        "ContextExternalTool",
                        *tool_id_pk,
                        "context_external_tool",
                        *tl_created,
                        env.now(),
                    )
                    .await?;
            }
            let mut bxml = String::from(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<cartridge_basiclti_link xmlns=\"http://www.imsglobal.org/xsd/imslticc_v1p0\" xmlns:blti=\"http://www.imsglobal.org/xsd/imsbasiclti_v1p0\" xmlns:lticm=\"http://www.imsglobal.org/xsd/imslticm_v1p0\">\n",
            );
            let _ = writeln!(bxml, "  <blti:title>{}</blti:title>", html_escape(name));
            let _ = writeln!(
                bxml,
                "  <blti:description>{}</blti:description>",
                html_escape(desc.as_deref().unwrap_or(""))
            );
            if let Some(u) = url.as_deref().filter(|s| !s.is_empty()) {
                if u.contains("https://") {
                    let _ = writeln!(
                        bxml,
                        "  <blti:secure_launch_url>{}</blti:secure_launch_url>",
                        html_escape(u)
                    );
                } else {
                    let _ = writeln!(bxml, "  <blti:launch_url>{}</blti:launch_url>", html_escape(u));
                }
            }
            let settings_json = tool_settings_raw
                .as_deref()
                .map(|raw| super::importer::ruby_to_json(&R::Hash(settings::yaml_hash_entries(Some(raw)))));
            if let Some(cf) = settings_json
                .as_ref()
                .and_then(|s| s.get("custom_fields"))
                .and_then(Value::as_object)
            {
                if !cf.is_empty() {
                    bxml.push_str("  <blti:custom>\n");
                    for (k, v) in cf {
                        let vs = match v {
                            Value::String(s) => s.clone(),
                            Value::Bool(b) => b.to_string(),
                            Value::Number(n) => n.to_string(),
                            _ => continue,
                        };
                        let _ = writeln!(
                            bxml,
                            "    <lticm:property name=\"{}\">{}</lticm:property>",
                            html_escape(k),
                            html_escape(&vs)
                        );
                    }
                    bxml.push_str("  </blti:custom>\n");
                }
            }
            bxml.push_str("  <blti:extensions platform=\"canvas.instructure.com\">\n");
            if let Some(tid) = tool_id.as_deref().filter(|s| !s.is_empty()) {
                let _ = writeln!(
                    bxml,
                    "    <lticm:property name=\"tool_id\">{}</lticm:property>",
                    html_escape(tid)
                );
            }
            let _ = writeln!(
                bxml,
                "    <lticm:property name=\"privacy_level\">{}</lticm:property>",
                html_escape(ws.as_deref().unwrap_or("anonymous"))
            );
            if let Some(d) = domain.as_deref().filter(|s| !s.is_empty()) {
                let _ = writeln!(
                    bxml,
                    "    <lticm:property name=\"domain\">{}</lticm:property>",
                    html_escape(d)
                );
            }
            let _ = writeln!(
                bxml,
                "    <lticm:property name=\"lti_version\">{}</lticm:property>",
                html_escape(lti_version)
            );
            if let Some(dk_id) = developer_key_id {
                let _ = writeln!(
                    bxml,
                    "    <lticm:property name=\"client_id\">{dk_id}</lticm:property>"
                );
            }
            if *not_selectable {
                bxml.push_str("    <lticm:property name=\"not_selectable\">true</lticm:property>\n");
            }
            if for_course_copy {
                let _ = writeln!(
                    bxml,
                    "    <lticm:property name=\"consumer_key\">{}</lticm:property>",
                    html_escape(consumer_key)
                );
                let _ = writeln!(
                    bxml,
                    "    <lticm:property name=\"shared_secret\">{}</lticm:property>",
                    html_escape(shared_secret)
                );
            }
            if let Some(obj) = settings_json.as_ref().and_then(Value::as_object) {
                for (k, v) in obj {
                    if matches!(
                        k.as_str(),
                        "custom_fields" | "vendor_extensions" | "icon_url" | "client_id"
                    ) {
                        continue;
                    }
                    match v {
                        Value::String(s) if !s.is_empty() => {
                            let _ = writeln!(
                                bxml,
                                "    <lticm:property name=\"{}\">{}</lticm:property>",
                                html_escape(k),
                                html_escape(s)
                            );
                        }
                        Value::Bool(b) => {
                            let _ = writeln!(
                                bxml,
                                "    <lticm:property name=\"{}\">{b}</lticm:property>",
                                html_escape(k)
                            );
                        }
                        Value::Number(n) => {
                            let _ = writeln!(
                                bxml,
                                "    <lticm:property name=\"{}\">{n}</lticm:property>",
                                html_escape(k)
                            );
                        }
                        _ => {}
                    }
                }
            }
            bxml.push_str("  </blti:extensions>\n</cartridge_basiclti_link>\n");
            let path = format!("{bmid}.xml");
            text_files.insert(path.clone(), bxml);
            resources.push(Resource {
                id: bmid,
                kind: BASIC_LTI.into(),
                href: path.clone(),
                files: vec![path],
                dependencies: vec![],
                variant: None,
            });
        }

        text_files.insert("course_settings/canvas_export.txt".into(), PANDA_JOKE.into());
        let settings_refs: Vec<&str> = settings_files.iter().map(String::as_str).collect();
        resources.insert(0, Resource::course_settings(course_mig_id, &settings_refs));
    }

    let manifest = Manifest {
        version,
        id: mk_key(&format!("course_{course_id}"), "common_cartridge_"),
        title: course_name.clone(),
        date: env.now().format("%Y-%m-%d").to_string(),
        rights: "Private (Copyrighted) - http://en.wikipedia.org/wiki/Copyright".into(),
        resources,
    };
    text_files.insert("imsmanifest.xml".into(), manifest.xml());

    let (export_bytes, export_name, export_ct) = if for_master_or_template {
        let folder = format!("/tmp/ce_{}_cc", ce.id);
        let mut raw_files: BTreeMap<String, Vec<u8>> = text_files
            .iter()
            .map(|(k, v)| (k.clone(), v.as_bytes().to_vec()))
            .collect();
        for (k, v) in &bin_files {
            raw_files.insert(k.clone(), v.clone());
        }
        let archive = super::convert::ArchiveContents {
            files: raw_files,
            filename: "course_export.imscc".to_string(),
            warnings: Vec::new(),
        };
        let conv_opts = super::convert::ConvertOptions {
            is_discussion_checkpoints_enabled: true,
            convert_html_to_pages: false,
            qti_enabled: !super::convert::qti_converter_absent(),
            deletions: deletions.cloned(),
            export_folder_path: folder,
            selectable_outcomes: true,
        };
        let conv_res = super::convert::convert_archive(
            &archive,
            &super::convert::PackageType::CanvasCartridge,
            &conv_opts,
        )
        .map_err(JobError::new)?;
        let json_bytes =
            serde_json::to_vec(&conv_res.course_json).map_err(|e| JobError::new(e.to_string()))?;
        (json_bytes, "course_export.json".to_string(), "application/json")
    } else {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zip = ZipWriter::new(&mut buf);
            let opts = SimpleFileOptions::default();
            for (name, content) in &text_files {
                zip.start_file(name, opts).map_err(|e| JobError::new(e.to_string()))?;
                zip.write_all(content.as_bytes()).map_err(|e| JobError::new(e.to_string()))?;
            }
            for (name, bytes) in &bin_files {
                zip.start_file(name, opts).map_err(|e| JobError::new(e.to_string()))?;
                zip.write_all(bytes).map_err(|e| JobError::new(e.to_string()))?;
            }
            zip.finish().map_err(|e| JobError::new(e.to_string()))?;
        }
        let slug = to_url(&course_name);
        let name = if qti_only {
            format!("{slug}-quiz-export.zip")
        } else {
            format!("{slug}-export.imscc")
        };
        (buf.into_inner(), name, "application/zip")
    };

    let att_id = save_export_attachment(
        env,
        store,
        "ContentExport",
        ce.id,
        root_account_id,
        None,
        ce.user_id,
        &export_name,
        export_ct,
        "processed",
        &export_bytes,
    )
    .await?;

    let final_state = if for_course_copy {
        "exported_for_course_copy"
    } else {
        "exported"
    };
    let mut ref_ids: Vec<i64> = link_ctx.referenced_file_ids.into_iter().collect();
    ref_ids.sort_unstable();
    Ok(ExportResult {
        workflow_state: final_state.into(),
        attachment_id: Some(att_id),
        referenced_file_ids: ref_ids,
    })
}

async fn build_quiz_qti_12_xml(
    pool: &PgPool,
    quiz_id: i64,
    quiz_mig_id: &str,
    title: &str,
    global: bool,
    shard_id: i64,
) -> Result<String, sqlx::Error> {
    let qs: Vec<(i64, Option<String>)> = sqlx::query_as(
        "SELECT id, question_data FROM quiz_questions WHERE quiz_id=$1 AND workflow_state<>'deleted' ORDER BY position NULLS LAST, id",
    )
    .bind(quiz_id)
    .fetch_all(pool)
    .await?;
    let mut xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<questestinterop xmlns=\"http://www.imsglobal.org/xsd/ims_qtiasiv1p2\">\n  <assessment ident=\"{}\" title=\"{}\">\n    <section ident=\"root_section\">\n",
        html_escape(quiz_mig_id),
        html_escape(title)
    );
    for (qq_id, raw_data) in qs {
        let qmid = key_on_shard(&format!("quizzes:quiz_question_{qq_id}"), "", global, shard_id);
        let parsed = raw_data
            .as_deref()
            .and_then(|s| canvas_core::yaml::decode_ruby(s).ok());
        let get_str = |k: &str| -> String {
            match &parsed {
                Some(R::Hash(h) | R::HashWithIndifferentAccess(h)) => h
                    .iter()
                    .find(|(hk, _)| matches!(hk, R::Symbol(s) | R::Str(s) if s == k))
                    .map(|(_, v)| match v {
                        R::Str(s) => s.clone(),
                        R::Int(n) => n.to_string(),
                        R::Float(f) => f.to_string(),
                        _ => String::new(),
                    })
                    .unwrap_or_default(),
                _ => String::new(),
            }
        };
        let qname = get_str("question_name");
        let qtype = get_str("question_type");
        let qtext = get_str("question_text");
        let pts = get_str("points_possible");
        let _ = writeln!(
            xml,
            "      <item ident=\"{}\" title=\"{}\">\n        <itemmetadata>\n          <qtimetadata>\n            <qtimetadatafield><fieldlabel>question_type</fieldlabel><fieldentry>{}</fieldentry></qtimetadatafield>\n            <qtimetadatafield><fieldlabel>points_possible</fieldlabel><fieldentry>{}</fieldentry></qtimetadatafield>\n          </qtimetadata>\n        </itemmetadata>\n        <presentation>\n          <material><mattext texttype=\"text/html\">{}</mattext></material>\n        </presentation>\n      </item>",
            html_escape(&qmid),
            html_escape(&qname),
            html_escape(if qtype.is_empty() { "essay_question" } else { &qtype }),
            html_escape(if pts.is_empty() { "1" } else { &pts }),
            html_escape(&qtext)
        );
    }
    xml.push_str("    </section>\n  </assessment>\n</questestinterop>\n");
    Ok(xml)
}

fn yaml_grading_data_to_json(raw: &str) -> String {
    let Ok(val) = canvas_core::yaml::decode_ruby(raw) else {
        return "[]".into();
    };
    fn to_json(v: &R) -> Value {
        match v {
            R::Str(s) => json!(s),
            R::Int(n) => json!(n),
            R::Float(f) => json!(f),
            R::Bool(b) => json!(b),
            R::Array(a) => Value::Array(a.iter().map(to_json).collect()),
            _ => Value::Null,
        }
    }
    serde_json::to_string(&to_json(&val)).unwrap_or_else(|_| "[]".into())
}

#[allow(clippy::too_many_arguments)]
async fn build_canvas_assignment_inner(
    pool: &PgPool,
    a: &sqlx::postgres::PgRow,
    course_id: i64,
    global: bool,
    shard_id: i64,
    group_keys: &HashMap<i64, String>,
    selection: &ExportSelection,
    rubric_assoc: Option<&sqlx::postgres::PgRow>,
    indent: usize,
) -> Result<String, JobError> {
    let aid: i64 = a.get("id");
    let title: String = a.get::<Option<String>, _>("title").unwrap_or_default();
    let mut inner = String::new();
    xml_tag(&mut inner, indent, "title", &title);
    if let Some(tze) = a
        .get::<Option<String>, _>("time_zone_edited")
        .filter(|s| !s.is_empty())
    {
        xml_tag(&mut inner, indent, "time_zone_edited", &tze);
    }
    xml_tag(&mut inner, indent, "due_at", &ims_dt(a.get("due_at")));
    xml_tag(&mut inner, indent, "lock_at", &ims_dt(a.get("lock_at")));
    xml_tag(&mut inner, indent, "unlock_at", &ims_dt(a.get("unlock_at")));
    if let Some(pr_due) = a.get::<Option<NaiveDateTime>, _>("peer_reviews_due_at") {
        xml_tag(&mut inner, indent, "peer_reviews_due_at", &ims_dt(Some(pr_due)));
    }
    if let Some(agid) = a.get::<Option<i64>, _>("assignment_group_id") {
        if let Some(agm) = group_keys.get(&agid) {
            if selection.export_object("assignment_groups", agm, false) {
                xml_tag(&mut inner, indent, "assignment_group_identifierref", agm);
            }
        }
    }
    if let Some(gsid) = a.get::<Option<i64>, _>("grading_standard_id") {
        let gsm = key_on_shard(&format!("grading_standard_{gsid}"), "", global, shard_id);
        if selection.export_object("grading_standards", &gsm, false) {
            xml_tag(&mut inner, indent, "grading_standard_identifierref", &gsm);
        }
    }
    xml_tag(
        &mut inner,
        indent,
        "workflow_state",
        a.get::<Option<String>, _>("workflow_state")
            .as_deref()
            .unwrap_or("unpublished"),
    );
    if let Some(ra) = rubric_assoc {
        let rid: i64 = ra.get("rubric_id");
        let rmid = key_on_shard(&format!("rubric_{rid}"), "", global, shard_id);
        xml_tag(&mut inner, indent, "rubric_identifierref", &rmid);
        let r_ctx_type: Option<String> = ra.get("r_ctx_type");
        let r_ctx_id: Option<i64> = ra.get("r_ctx_id");
        if r_ctx_type.as_deref() != Some("Course") || r_ctx_id != Some(course_id) {
            xml_tag(&mut inner, indent, "rubric_external_identifier", &rid.to_string());
        }
        let ufg = ra.get::<Option<bool>, _>("use_for_grading").unwrap_or(false);
        let hp = ra.get::<Option<bool>, _>("hide_points").unwrap_or(false);
        let hor = ra
            .get::<Option<bool>, _>("hide_outcome_results")
            .unwrap_or(false);
        let hst = ra
            .get::<Option<bool>, _>("hide_score_total")
            .unwrap_or(false);
        xml_tag(&mut inner, indent, "rubric_use_for_grading", if ufg { "true" } else { "false" });
        xml_tag(&mut inner, indent, "rubric_hide_points", if hp { "true" } else { "false" });
        xml_tag(&mut inner, indent, "rubric_hide_outcome_results", if hor { "true" } else { "false" });
        xml_tag(&mut inner, indent, "rubric_hide_score_total", if hst { "true" } else { "false" });
    }
    if let Some(pts) = a.get::<Option<f64>, _>("points_possible") {
        xml_tag(&mut inner, indent, "points_possible", &format!("{pts}"));
    }
    xml_tag(
        &mut inner,
        indent,
        "grading_type",
        a.get::<Option<String>, _>("grading_type")
            .as_deref()
            .unwrap_or("points"),
    );
    xml_tag(
        &mut inner,
        indent,
        "submission_types",
        a.get::<Option<String>, _>("submission_types")
            .as_deref()
            .unwrap_or("none"),
    );
    if let Some(pos) = a.get::<Option<i32>, _>("position") {
        xml_tag(&mut inner, indent, "position", &pos.to_string());
    }
    if let Some(ext) = a
        .get::<Option<String>, _>("allowed_extensions")
        .filter(|s| !s.is_empty())
    {
        xml_tag(&mut inner, indent, "allowed_extensions", &ext);
    }
    if let Some(att) = a.get::<Option<i32>, _>("allowed_attempts") {
        xml_tag(&mut inner, indent, "allowed_attempts", &att.to_string());
    }
    if let Some(prc) = a.get::<Option<i32>, _>("peer_review_count") {
        xml_tag(&mut inner, indent, "peer_review_count", &prc.to_string());
    }
    for flag in [
        "peer_reviews",
        "automatic_peer_reviews",
        "anonymous_peer_reviews",
        "freeze_on_copy",
        "grade_group_students_individually",
        "omit_from_final_grade",
        "hide_in_gradebook",
        "intra_group_peer_reviews",
        "only_visible_to_overrides",
        "post_to_sis",
        "moderated_grading",
        "anonymous_grading",
    ] {
        if let Some(b) = a.get::<Option<bool>, _>(flag) {
            xml_tag(&mut inner, indent, flag, if b { "true" } else { "false" });
        }
    }
    let ext_tag: Option<(Option<String>, Option<bool>)> = sqlx::query_as(
        // has_one :external_tool_tag (any tag whose context is the assignment)
        "SELECT url, new_tab FROM content_tags
         WHERE context_type='Assignment' AND context_id=$1
         ORDER BY id LIMIT 1",
    )
    .bind(aid)
    .fetch_optional(pool)
    .await?;
    if let Some((Some(url), new_tab)) = ext_tag.filter(|(u, _)| u.as_deref().is_some_and(|s| !s.is_empty())) {
        xml_tag(&mut inner, indent, "external_tool_url", &url);
        if new_tab.unwrap_or(false) {
            xml_tag(&mut inner, indent, "external_tool_new_tab", "true");
        }
    }
    let asgn_pp: Option<bool> = sqlx::query_scalar(
        "SELECT post_manually FROM post_policies WHERE assignment_id=$1 LIMIT 1",
    )
    .bind(aid)
    .fetch_optional(pool)
    .await?;
    if let Some(pp) = asgn_pp {
        let pad = " ".repeat(indent);
        let _ = writeln!(
            inner,
            "{pad}<post_policy>\n{pad}  <post_manually>{pp}</post_manually>\n{pad}</post_policy>"
        );
    }
    Ok(inner)
}

async fn build_learning_outcomes_xml(
    pool: &PgPool,
    course_id: i64,
    global: bool,
    shard_id: i64,
    selection: &ExportSelection,
    link_ctx: &mut ExportLinkContext,
) -> Result<Option<String>, JobError> {
    let linked_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT content_id FROM content_tags
         WHERE context_type='Course' AND context_id=$1 AND content_type='LearningOutcome'
           AND tag_type='learning_outcome_link' AND workflow_state<>'deleted' AND content_id IS NOT NULL
         ORDER BY content_id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    let root_group_id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM learning_outcome_groups
         WHERE context_type='Course' AND context_id=$1 AND learning_outcome_group_id IS NULL
           AND workflow_state<>'deleted'
         ORDER BY id LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    let course_outcome_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM learning_outcomes
         WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'
         ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;

    let has_group_assoc: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM content_tags
            WHERE context_type='Course' AND context_id=$1
              AND tag_type='learning_outcome_association' AND content_type='LearningOutcome'
              AND workflow_state<>'deleted'
         ) OR EXISTS(
            SELECT 1 FROM learning_outcome_groups
            WHERE context_type='Course' AND context_id=$1
              AND learning_outcome_group_id IS NOT NULL AND workflow_state='active'
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;

    if linked_ids.is_empty() && course_outcome_ids.is_empty() && !has_group_assoc {
        return Ok(None);
    }
    let Some(root_gid) = root_group_id else {
        return Ok(None);
    };

    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<learningOutcomes xmlns=\"{CANVAS_NS}\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" xsi:schemaLocation=\"{CANVAS_NS} {XSD_URI}\">\n"
    );
    let mut exported_ids: HashSet<i64> = HashSet::new();

    async fn emit_outcome(
        pool: &PgPool,
        course_id: i64,
        global: bool,
        shard_id: i64,
        lo_id: i64,
        indent: usize,
        link_ctx: &mut ExportLinkContext,
        out: &mut String,
        exported_ids: &mut HashSet<i64>,
    ) -> Result<(), JobError> {
        if !exported_ids.insert(lo_id) {
            return Ok(());
        }
        let row = sqlx::query(
            "SELECT id, context_type, context_id, short_description, description, data,
                    calculation_method, calculation_int, vendor_guid
             FROM learning_outcomes WHERE id=$1 AND workflow_state<>'deleted' LIMIT 1",
        )
        .bind(lo_id)
        .fetch_optional(pool)
        .await?;
        let Some(r) = row else {
            return Ok(());
        };
        let mig = key_on_shard(&format!("learning_outcome_{lo_id}"), "", global, shard_id);
        let pad = " ".repeat(indent);
        let _ = writeln!(out, "{pad}<learningOutcome identifier=\"{}\">", html_escape(&mig));
        let title: String = r.get::<Option<String>, _>("short_description").unwrap_or_default();
        if !title.is_empty() {
            xml_tag(out, indent + 2, "title", &title);
        }
        if let Some(desc) = r.get::<Option<String>, _>("description").filter(|s| !s.is_empty()) {
            let rw = link_ctx.rewrite_html(&desc);
            xml_tag(out, indent + 2, "description", &rw);
        }
        if let Some(cm) = r.get::<Option<String>, _>("calculation_method").filter(|s| !s.is_empty()) {
            xml_tag(out, indent + 2, "calculation_method", &cm);
        }
        if let Some(ci) = r.get::<Option<i16>, _>("calculation_int") {
            xml_tag(out, indent + 2, "calculation_int", &ci.to_string());
        }
        if let Some(vg) = r.get::<Option<String>, _>("vendor_guid").filter(|s| !s.is_empty()) {
            xml_tag(out, indent + 2, "vendor_guid", &vg);
        }
        xml_tag(out, indent + 2, "copied_from_outcome_id", &lo_id.to_string());

        let lct: Option<String> = r.get("context_type");
        let lcid: Option<i64> = r.get("context_id");
        if lct.as_deref() != Some("Course") || lcid != Some(course_id) {
            let is_global_out = lcid.is_none();
            xml_tag(
                out,
                indent + 2,
                "is_global_outcome",
                if is_global_out { "true" } else { "false" },
            );
            xml_tag(out, indent + 2, "external_identifier", &lo_id.to_string());
        }

        if let Some(raw_yaml) = r.get::<Option<String>, _>("data") {
            if let Ok(R::Hash(h) | R::HashWithIndifferentAccess(h)) =
                canvas_core::yaml::decode_ruby(&raw_yaml)
            {
                let rc = h
                    .iter()
                    .find(|(k, _)| matches!(k, R::Symbol(s) | R::Str(s) if s == "rubric_criterion"))
                    .map(|(_, v)| v);
                if let Some(R::Hash(crit) | R::HashWithIndifferentAccess(crit)) = rc {
                    let cget = |k: &str| {
                        crit.iter()
                            .find(|(hk, _)| matches!(hk, R::Symbol(s) | R::Str(s) if s == k))
                            .map(|(_, v)| v)
                    };
                    let val_s = |v: &R| match v {
                        R::Str(s) | R::Symbol(s) => s.clone(),
                        R::Int(n) => n.to_string(),
                        R::Float(f) => f.to_string(),
                        _ => String::new(),
                    };
                    if let Some(pp) = cget("points_possible").filter(|v| !matches!(v, R::Nil)) {
                        xml_tag(out, indent + 2, "points_possible", &val_s(pp));
                    }
                    if let Some(mp) = cget("mastery_points").filter(|v| !matches!(v, R::Nil)) {
                        xml_tag(out, indent + 2, "mastery_points", &val_s(mp));
                    }
                    if let Some(R::Array(ratings)) = cget("ratings") {
                        if !ratings.is_empty() {
                            let rpad = " ".repeat(indent + 2);
                            let _ = writeln!(out, "{rpad}<ratings>");
                            for rat in ratings {
                                if let R::Hash(rh) | R::HashWithIndifferentAccess(rh) = rat {
                                    let rget = |k: &str| {
                                        rh.iter()
                                            .find(|(hk, _)| {
                                                matches!(hk, R::Symbol(s) | R::Str(s) if s == k)
                                            })
                                            .map(|(_, v)| val_s(v))
                                            .unwrap_or_default()
                                    };
                                    let _ = writeln!(out, "{rpad}  <rating>");
                                    xml_tag(out, indent + 6, "description", &rget("description"));
                                    xml_tag(out, indent + 6, "points", &rget("points"));
                                    let _ = writeln!(out, "{rpad}  </rating>");
                                }
                            }
                            let _ = writeln!(out, "{rpad}</ratings>");
                        }
                    }
                }
            }
        }
        let _ = writeln!(out, "{pad}</learningOutcome>");
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_group<'a>(
        pool: &'a PgPool,
        course_id: i64,
        global: bool,
        shard_id: i64,
        group_id: i64,
        indent: usize,
        force_export: bool,
        selection: &'a ExportSelection,
        link_ctx: &'a mut ExportLinkContext,
        out: &'a mut String,
        exported_ids: &'a mut HashSet<i64>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), JobError>> + Send + 'a>>
    {
        Box::pin(async move {
            let child_groups: Vec<(i64, Option<String>, Option<String>, Option<String>, Option<i64>)> =
                sqlx::query_as(
                    "SELECT id, title, description, vendor_guid, source_outcome_group_id
                     FROM learning_outcome_groups
                     WHERE learning_outcome_group_id=$1 AND workflow_state<>'deleted'
                     ORDER BY id",
                )
                .bind(group_id)
                .fetch_all(pool)
                .await?;
            for (cgid, title, desc, vg, src_id) in child_groups {
                let gmig = key_on_shard(&format!("learning_outcome_group_{cgid}"), "", global, shard_id);
                let exp_g = force_export
                    || selection.export_object("learning_outcomes", &gmig, false)
                    || selection.export_object("learning_outcome_groups", &gmig, false);
                if exp_g {
                    let pad = " ".repeat(indent);
                    let _ = writeln!(
                        out,
                        "{pad}<learningOutcomeGroup identifier=\"{}\">",
                        html_escape(&gmig)
                    );
                    if let Some(t) = title.as_deref().filter(|s| !s.is_empty()) {
                        xml_tag(out, indent + 2, "title", t);
                    }
                    if let Some(d) = desc.as_deref().filter(|s| !s.is_empty()) {
                        let rw = link_ctx.rewrite_html(d);
                        xml_tag(out, indent + 2, "description", &rw);
                    }
                    if let Some(v) = vg.as_deref().filter(|s| !s.is_empty()) {
                        xml_tag(out, indent + 2, "vendor_guid", v);
                    }
                    if let Some(sid) = src_id {
                        xml_tag(out, indent + 2, "source_outcome_group_id", &sid.to_string());
                    }
                    let _ = writeln!(out, "{pad}  <learningOutcomes>");
                    walk_group(
                        pool,
                        course_id,
                        global,
                        shard_id,
                        cgid,
                        indent + 4,
                        true,
                        selection,
                        link_ctx,
                        out,
                        exported_ids,
                    )
                    .await?;
                    let _ = writeln!(out, "{pad}  </learningOutcomes>");
                    let _ = writeln!(out, "{pad}</learningOutcomeGroup>");
                } else {
                    walk_group(
                        pool,
                        course_id,
                        global,
                        shard_id,
                        cgid,
                        indent,
                        force_export,
                        selection,
                        link_ctx,
                        out,
                        exported_ids,
                    )
                    .await?;
                }
            }
            let child_links: Vec<i64> = sqlx::query_scalar(
                "SELECT content_id FROM content_tags
                 WHERE context_type='LearningOutcomeGroup' AND context_id=$1
                   AND tag_type='learning_outcome_association' AND content_type='LearningOutcome'
                   AND workflow_state<>'deleted' AND content_id IS NOT NULL
                 ORDER BY position NULLS LAST, id",
            )
            .bind(group_id)
            .fetch_all(pool)
            .await?;
            for lo_id in child_links {
                let mig = key_on_shard(&format!("learning_outcome_{lo_id}"), "", global, shard_id);
                if force_export || selection.export_object("learning_outcomes", &mig, false) {
                    emit_outcome(
                        pool,
                        course_id,
                        global,
                        shard_id,
                        lo_id,
                        indent,
                        link_ctx,
                        out,
                        exported_ids,
                    )
                    .await?;
                }
            }
            Ok(())
        })
    }

    walk_group(
        pool,
        course_id,
        global,
        shard_id,
        root_gid,
        2,
        false,
        selection,
        link_ctx,
        &mut out,
        &mut exported_ids,
    )
    .await?;

    // Straggler outcomes (brought in implicitly e.g. via rubrics)
    for &lo_id in linked_ids.iter().chain(course_outcome_ids.iter()) {
        if exported_ids.contains(&lo_id) {
            continue;
        }
        let mig = key_on_shard(&format!("learning_outcome_{lo_id}"), "", global, shard_id);
        if selection.export_object("learning_outcomes", &mig, false) {
            emit_outcome(
                pool,
                course_id,
                global,
                shard_id,
                lo_id,
                2,
                link_ctx,
                &mut out,
                &mut exported_ids,
            )
            .await?;
        }
    }

    out.push_str("</learningOutcomes>\n");
    Ok(Some(out))
}
