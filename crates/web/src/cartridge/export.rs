//! Full `ContentExport#export` implementation covering all export types:
//! `common_cartridge`, `course_copy`, `master_course_copy`, `course_template_copy`,
//! `qti`, `zip`, `user_data`, and `quizzes2`.
use super::links::ExportLinkContext;
use super::{Manifest, Resource, Version, key};
use canvas_core::yaml::{RubyValue as R, encode_ruby};
use canvas_db::files_store as files;
use canvas_jobs::{
    progress::{self, Event},
    worker::{Env, JobError},
};
use canvas_web_core::{
    file_store as fs,
    redirect::html_escape,
    routes::migrations as settings,
    stringex::to_url,
};
use chrono::NaiveDateTime;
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
         FROM public.content_exports WHERE id = $1",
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

fn add_export_error_to_settings(raw: Option<&str>, message: &str, err: &str) -> String {
    let mut entries = settings::yaml_hash_entries(raw);
    let mut errors = match settings::hash_get(&entries, "errors") {
        Some(R::Array(a)) => a.clone(),
        _ => Vec::new(),
    };
    errors.push(R::Array(vec![R::Str(message.into()), R::Str(err.into())]));
    settings::hash_set_str(&mut entries, "errors", R::Array(errors));
    encode_ruby(&R::Hash(entries))
}

async fn ensure_export_progress(
    pool: &PgPool,
    export_id: i64,
    user_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<Option<i64>, sqlx::Error> {
    let pid: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM public.progresses WHERE context_type='ContentExport' AND context_id=$1 ORDER BY id DESC LIMIT 1",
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
        sqlx::query("UPDATE public.content_exports SET settings=$2, updated_at=$3 WHERE id=$1")
            .bind(ce.id)
            .bind(&updated)
            .bind(env.now())
            .execute(env.pool)
            .await?;
        ce.settings = Some(updated);
    }

    let pid = ensure_export_progress(env.pool, ce.id, ce.user_id, env.now()).await?;

    // mark_exporting
    sqlx::query("UPDATE public.content_exports SET workflow_state='exporting', updated_at=$2 WHERE id=$1")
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
        "zip" => export_zip(env, &ce, &store).await,
        "user_data" => export_user_data(env, &ce, &store).await,
        "quizzes2" => export_quizzes2(env, &ce, &store).await,
        _ => export_course(env, &ce, &store, version, deletions).await,
    };

    match outcome {
        Ok(res) => {
            if let Some(p) = pid {
                let mut conn = env.pool.acquire().await?;
                sqlx::query("UPDATE public.progresses SET completion=100, workflow_state='completed', updated_at=$2 WHERE id=$1")
                    .bind(p)
                    .bind(env.now())
                    .execute(&mut *conn)
                    .await?;
            }
            sqlx::query(
                "UPDATE public.content_exports SET workflow_state=$2, progress=100, attachment_id=COALESCE($3, attachment_id), updated_at=$4 WHERE id=$1",
            )
            .bind(ce.id)
            .bind(&res.workflow_state)
            .bind(res.attachment_id)
            .bind(env.now())
            .execute(env.pool)
            .await?;
            // epub_export.try(:mark_exported)
            sqlx::query("UPDATE public.epub_exports SET workflow_state='exported', updated_at=$2 WHERE content_export_id=$1 AND workflow_state<>'exported'")
                .bind(ce.id)
                .bind(env.now())
                .execute(env.pool)
                .await?;
            Ok(res)
        }
        Err(err) => {
            let new_settings =
                add_export_error_to_settings(ce.settings.as_deref(), "Error running course export.", &err.message);
            sqlx::query(
                "UPDATE public.content_exports SET workflow_state='failed', settings=$2, updated_at=$3 WHERE id=$1",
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
            "UPDATE public.content_exports SET workflow_state='failed', settings=$2, updated_at=$3 WHERE id=$1",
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
            namespace: Some(&format!("account_{root_account_id}")),
            size: Some(bytes.len() as i64),
            md5: Some(&md5),
            now: env.now(),
        },
        None,
    )
    .await?;
    if let Err(e) = store.write_attachment(&row, bytes, env.now()).await {
        let _ = sqlx::query("DELETE FROM public.attachments WHERE id=$1")
            .bind(row.id)
            .execute(env.pool)
            .await;
        return Err(JobError::new(e.to_string()));
    }
    Ok(row.id)
}

async fn context_root_account_id(pool: &PgPool, ctx_type: &str, ctx_id: i64) -> Result<i64, sqlx::Error> {
    match ctx_type {
        "Course" => Ok(sqlx::query_scalar("SELECT root_account_id FROM public.courses WHERE id=$1")
            .bind(ctx_id)
            .fetch_optional(pool)
            .await?
            .unwrap_or(1)),
        "Group" => Ok(sqlx::query_scalar("SELECT root_account_id FROM public.groups WHERE id=$1")
            .bind(ctx_id)
            .fetch_optional(pool)
            .await?
            .unwrap_or(1)),
        "User" => Ok(sqlx::query_scalar(
            "SELECT COALESCE((SELECT root_account_id FROM public.user_account_associations WHERE user_id=$1 ORDER BY id LIMIT 1), 1)",
        )
        .bind(ctx_id)
        .fetch_one(pool)
        .await?),
        _ => Ok(1),
    }
}

async fn export_zip(
    env: &Env<'_>,
    ce: &ExportRow,
    store: &fs::LocalStore,
) -> Result<ExportResult, JobError> {
    let root_account_id = context_root_account_id(env.pool, &ce.context_type, ce.context_id).await?;
    let folders: Vec<(i64, String, String, Option<i64>)> = sqlx::query_as(
        "SELECT id, name, full_name, parent_folder_id FROM public.folders
         WHERE context_type=$1 AND context_id=$2 AND workflow_state<>'deleted' ORDER BY id",
    )
    .bind(&ce.context_type)
    .bind(ce.context_id)
    .fetch_all(env.pool)
    .await?;
    let root = folders
        .iter()
        .find(|f| f.3.is_none())
        .ok_or_else(|| JobError::not_found("Root folder"))?;
    let common_prefix = format!("{}/", root.2);
    let sanitized_root: String = root
        .1
        .chars()
        .map(|c| {
            if c <= ' ' || matches!(c, '/' | '\\' | '?' | ':' | '*' | '"' | '`') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let archive_name = format!("{sanitized_root}_export.zip");

    let atts = sqlx::query_as::<_, files::AttachmentRow>(
        "SELECT * FROM public.attachments WHERE context_type=$1 AND context_id=$2 AND file_state='available' ORDER BY id",
    )
    .bind(&ce.context_type)
    .bind(ce.context_id)
    .fetch_all(env.pool)
    .await?;
    let folder_map: HashMap<i64, &str> = folders.iter().map(|f| (f.0, f.2.as_str())).collect();

    let mut buf = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut buf);
        let opts = SimpleFileOptions::default();
        for f in &folders {
            if f.3.is_none() {
                continue;
            }
            let rel = f.2.strip_prefix(&common_prefix).unwrap_or(&f.2);
            let _ = zip.add_directory(format!("{rel}/"), opts);
        }
        for att in &atts {
            let Some(fid) = att.folder_id else { continue };
            let Some(&fpath) = folder_map.get(&fid) else {
                continue;
            };
            let dn = att.display_name.as_deref().or(att.filename.as_deref()).unwrap_or("file");
            let full = format!("{fpath}/{dn}");
            let rel = full.strip_prefix(&common_prefix).unwrap_or(&full);
            if let Ok(bytes) = store.read_attachment(env.pool, att, env.now()).await {
                let _ = zip.start_file(rel, opts);
                let _ = zip.write_all(&bytes);
            }
        }
        zip.finish().map_err(|e| JobError::new(e.to_string()))?;
    }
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
         FROM public.submissions s
         JOIN public.assignments a ON a.id = s.assignment_id
         JOIN public.courses c ON c.id = a.context_id AND a.context_type = 'Course'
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
            let att_ids_raw: Option<String> = sqlx::query_scalar("SELECT attachment_ids FROM public.submissions WHERE id=$1")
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
                 FROM public.quizzes WHERE id=$1 AND context_type='Course' AND context_id=$2",
            )
            .bind(qid)
            .bind(course_id)
            .fetch_optional(env.pool)
            .await?;
        if let Some((title, pts, due_at, unlock_at, lock_at, _qtype)) = quiz_row {
            let ag_id: i64 = match sqlx::query_scalar::<_, i64>(
                "SELECT id FROM public.assignment_groups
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
                        "INSERT INTO public.assignment_groups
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
                "INSERT INTO public.assignments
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
            sqlx::query("UPDATE public.content_exports SET settings=$2, updated_at=$3 WHERE id=$1")
                .bind(ce.id)
                .bind(&encoded)
                .bind(now)
                .execute(env.pool)
                .await?;
        }
    }
    let mut ce_qti = ce.clone();
    ce_qti.export_type = "qti".into();
    export_course(env, &ce_qti, store, Version::V11, None).await
}

fn ims_dt(dt: Option<NaiveDateTime>) -> String {
    dt.map(|d| d.format("%Y-%m-%dT%H:%M:%S").to_string())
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
    let mk_key = |asset: &str, prefix: &str| key(asset, prefix, global);

    let course_row = sqlx::query(
        "SELECT id, name, course_code, root_account_id, account_id, syllabus_body, start_at, conclude_at,
                default_view, license, locale, group_weighting_scheme, storage_quota, grading_standard_id,
                is_public, indexed, allow_student_wiki_edits, allow_student_forum_attachments,
                allow_student_organized_groups, open_enrollment, allow_wiki_comments,
                self_enrollment, restrict_enrollments_to_course_dates, time_zone,
                settings, tab_configuration, wiki_id, homeroom_course
         FROM public.courses WHERE id = $1",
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
         FROM public.folders WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(env.pool)
    .await?;
    let folder_map: HashMap<i64, &str> = folders.iter().map(|f| (f.0, f.2.as_str())).collect();

    let atts = sqlx::query_as::<_, files::AttachmentRow>(
        "SELECT * FROM public.attachments WHERE context_type='Course' AND context_id=$1 AND file_state<>'deleted' ORDER BY id",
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

    // Load active resources
    let groups: Vec<(i64, String, Option<i32>, Option<f64>, Option<String>)> = sqlx::query_as(
        "SELECT id, name, position, group_weight, rules FROM public.assignment_groups
         WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' ORDER BY position NULLS LAST, id",
    )
    .bind(course_id)
    .fetch_all(env.pool)
    .await?;
    let group_keys: HashMap<i64, String> = groups
        .iter()
        .map(|g| (g.0, mk_key(&format!("assignment_group_{}", g.0), "")))
        .collect();

    let asgns = sqlx::query(
        "SELECT id, title, description, assignment_group_id, points_possible, grading_type, submission_types,
                workflow_state, due_at, lock_at, unlock_at, position, allowed_extensions, allowed_attempts,
                peer_reviews, automatic_peer_reviews, anonymous_peer_reviews, peer_review_count, peer_reviews_due_at,
                freeze_on_copy, grade_group_students_individually, omit_from_final_grade, hide_in_gradebook,
                intra_group_peer_reviews, only_visible_to_overrides, post_to_sis, moderated_grading,
                anonymous_grading, time_zone_edited, grading_standard_id
         FROM public.assignments WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'
           AND COALESCE(submission_types,'') NOT LIKE '%discussion_topic%' AND COALESCE(submission_types,'') NOT LIKE '%online_quiz%'
         ORDER BY position NULLS LAST, id",
    )
    .bind(course_id)
    .fetch_all(env.pool)
    .await?;
    for a in &asgns {
        let aid: i64 = a.get("id");
        link_ctx
            .assignment_mig_ids
            .insert(aid, mk_key(&format!("assignment_{aid}"), ""));
    }

    let pages = sqlx::query(
        "SELECT id, title, url, body, workflow_state, editing_roles, todo_date, publish_at, unlock_at, lock_at
         FROM public.wiki_pages WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(env.pool)
    .await?;
    let front_page_url: Option<String> = sqlx::query_scalar(
        "SELECT w.front_page_url FROM public.wikis w JOIN public.courses c ON c.wiki_id = w.id WHERE c.id = $1",
    )
    .bind(course_id)
    .fetch_optional(env.pool)
    .await?
    .flatten();

    let topics = sqlx::query(
        "SELECT id, title, message, type, discussion_type, workflow_state, position, delayed_post_at, lock_at,
                pinned, require_initial_post, allow_rating, only_graders_can_rate, sort_by_rating, sort_order,
                sort_order_locked, expanded, expanded_locked, todo_date, locked, assignment_id, external_feed_id, attachment_id
         FROM public.discussion_topics WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(env.pool)
    .await?;
    for t in &topics {
        let tid: i64 = t.get("id");
        link_ctx
            .topic_mig_ids
            .insert(tid, mk_key(&format!("discussion_topic_{tid}"), ""));
    }

    let modules: Vec<(i64, String, String, Option<i32>, Option<NaiveDateTime>, Option<bool>, Option<i32>)> = sqlx::query_as(
        "SELECT id, name, workflow_state, position, unlock_at, require_sequential_progress, requirement_count
         FROM public.context_modules WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' ORDER BY position NULLS LAST, id",
    )
    .bind(course_id)
    .fetch_all(env.pool)
    .await?;
    for m in &modules {
        link_ctx
            .module_mig_ids
            .insert(m.0, mk_key(&format!("context_module_{}", m.0), ""));
    }

    let events: Vec<(i64, Option<String>, Option<String>, Option<NaiveDateTime>, Option<NaiveDateTime>, Option<String>, Option<String>, Option<bool>)> = sqlx::query_as(
        "SELECT id, title, description, start_at, end_at, location_name, location_address, all_day
         FROM public.calendar_events WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(env.pool)
    .await?;

    let feeds: Vec<(i64, Option<String>, String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT id, title, url, verbosity, header_match FROM public.external_feeds
         WHERE context_type='Course' AND context_id=$1 ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(env.pool)
    .await?;

    let gstds: Vec<(i64, String, Option<String>, Option<i32>, Option<bool>)> = sqlx::query_as(
        "SELECT id, title, data, version, points_based FROM public.grading_standards
         WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(env.pool)
    .await?;

    let rubrics: Vec<(i64, String, Option<String>, Option<f64>, Option<bool>, Option<bool>, Option<bool>, Option<String>)> = sqlx::query_as(
        "SELECT id, title, data, points_possible, read_only, reusable, public, rating_order
         FROM public.rubrics WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(env.pool)
    .await?;

    let late_policy: Option<(i64, bool, Option<f64>, bool, Option<f64>, Option<String>, bool, Option<f64>)> = sqlx::query_as(
        "SELECT id, COALESCE(missing_submission_deduction_enabled,false), missing_submission_deduction::float8,
                COALESCE(late_submission_deduction_enabled,false), late_submission_deduction::float8,
                late_submission_interval, COALESCE(late_submission_minimum_percent_enabled,false),
                late_submission_minimum_percent::float8
         FROM public.late_policies WHERE course_id=$1 LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(env.pool)
    .await?;

    let tools: Vec<(i64, String, Option<String>, Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT id, name, description, url, domain, workflow_state
         FROM public.context_external_tools WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(env.pool)
    .await?;

    let mut text_files: BTreeMap<String, String> = BTreeMap::new();
    let mut bin_files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut resources: Vec<Resource> = Vec::new();
    let mut settings_files: Vec<String> = Vec::new();

    if !qti_only {
        // 1. course_settings/course_settings.xml
        let course_mig_id = mk_key(&format!("course_{course_id}"), "");
        let mut cs_xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<course identifier=\"{}\" xmlns=\"{CANVAS_NS}\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" xsi:schemaLocation=\"{CANVAS_NS} {XSD_URI}\">\n",
            html_escape(&course_mig_id)
        );
        xml_tag(&mut cs_xml, 2, "title", &course_name);
        xml_tag(&mut cs_xml, 2, "course_code", &course_code);
        xml_tag(&mut cs_xml, 2, "start_at", &ims_dt(course_row.get("start_at")));
        xml_tag(&mut cs_xml, 2, "conclude_at", &ims_dt(course_row.get("conclude_at")));
        if let Some(dv) = course_row.get::<Option<String>, _>("default_view") {
            xml_tag(&mut cs_xml, 2, "default_view", &dv);
        }
        if let Some(lic) = course_row.get::<Option<String>, _>("license") {
            xml_tag(&mut cs_xml, 2, "license", &lic);
        }
        if let Some(gsid) = course_row.get::<Option<i64>, _>("grading_standard_id") {
            xml_tag(
                &mut cs_xml,
                2,
                "grading_standard_identifier_ref",
                &mk_key(&format!("grading_standard_{gsid}"), ""),
            );
            xml_tag(&mut cs_xml, 2, "grading_standard_enabled", "true");
        }
        let default_pp: Option<bool> = sqlx::query_scalar(
            "SELECT post_manually FROM public.post_policies WHERE course_id=$1 AND assignment_id IS NULL LIMIT 1",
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

        // 2. assignment_groups.xml
        let mut ag_xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<assignmentGroups xmlns=\"{CANVAS_NS}\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" xsi:schemaLocation=\"{CANVAS_NS} {XSD_URI}\">\n"
        );
        for (gid, gname, pos, weight, rules) in &groups {
            let gmid = &group_keys[gid];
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

        // 3. files_meta.xml
        let mut fm_xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<fileMeta xmlns=\"{CANVAS_NS}\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" xsi:schemaLocation=\"{CANVAS_NS} {XSD_URI}\">\n  <folders>\n"
        );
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
        fm_xml.push_str("  </folders>\n</fileMeta>\n");
        text_files.insert("course_settings/files_meta.xml".into(), fm_xml);
        settings_files.push("files_meta.xml".into());

        // 4. module_meta.xml
        if !modules.is_empty() {
            let mut mm_xml = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<modules xmlns=\"{CANVAS_NS}\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" xsi:schemaLocation=\"{CANVAS_NS} {XSD_URI}\">\n"
            );
            for (mid, mname, mws, mpos, unlock_at, seq_prog, req_cnt) in &modules {
                let m_mig = &link_ctx.module_mig_ids[mid];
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
                let tags: Vec<(i64, Option<i64>, String, Option<String>, Option<String>, String, Option<i32>, Option<bool>, Option<i32>)> = sqlx::query_as(
                    "SELECT id, content_id, content_type, title, url, workflow_state, position, new_tab, indent
                     FROM public.content_tags WHERE context_module_id=$1 AND workflow_state<>'deleted' ORDER BY position NULLS LAST, id",
                )
                .bind(mid)
                .fetch_all(env.pool)
                .await?;
                mm_xml.push_str("    <items>\n");
                for (tid, cid, ctype, title, url, ws, pos, new_tab, indent) in &tags {
                    let t_mig = mk_key(&format!("content_tag_{tid}"), "");
                    let _ = writeln!(mm_xml, "      <item identifier=\"{}\">", html_escape(&t_mig));
                    xml_tag(&mut mm_xml, 8, "content_type", ctype);
                    xml_tag(&mut mm_xml, 8, "workflow_state", ws);
                    xml_tag(&mut mm_xml, 8, "title", title.as_deref().unwrap_or(""));
                    if ctype != "ContextModuleSubHeader" {
                        let ref_id = match (ctype.as_str(), cid) {
                            ("ExternalUrl", _) => mk_key(&format!("content_tag_{tid}"), "weblink"),
                            ("WikiPage", Some(id)) => mk_key(&format!("wiki_page_{id}"), ""),
                            ("Assignment", Some(id)) => mk_key(&format!("assignment_{id}"), ""),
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

        // 5. events.xml
        if !events.is_empty() {
            let mut ev_xml = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<events xmlns=\"{CANVAS_NS}\">\n");
            for (eid, title, desc, sa, ea, loc, addr, all_day) in &events {
                let emid = mk_key(&format!("calendar_event_{eid}"), "");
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
                }
                ev_xml.push_str("  </event>\n");
            }
            ev_xml.push_str("</events>\n");
            text_files.insert("course_settings/events.xml".into(), ev_xml);
            settings_files.push("events.xml".into());
        }

        // 6. external_feeds.xml
        if !feeds.is_empty() {
            let mut ef_xml = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<externalFeeds xmlns=\"{CANVAS_NS}\">\n");
            for (fid, title, url, verb, hm) in &feeds {
                let fmid = mk_key(&format!("external_feed_{fid}"), "");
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
            ef_xml.push_str("</externalFeeds>\n");
            text_files.insert("course_settings/external_feeds.xml".into(), ef_xml);
            settings_files.push("external_feeds.xml".into());
        }

        // 7. grading_standards.xml
        if !gstds.is_empty() {
            let mut gs_xml = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<gradingStandards xmlns=\"{CANVAS_NS}\">\n");
            for (gsid, title, data, ver, pb) in &gstds {
                let gsmid = mk_key(&format!("grading_standard_{gsid}"), "");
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
            gs_xml.push_str("</gradingStandards>\n");
            text_files.insert("course_settings/grading_standards.xml".into(), gs_xml);
            settings_files.push("grading_standards.xml".into());
        }

        // 8. late_policy.xml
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

        // 9. rubrics.xml
        if !rubrics.is_empty() {
            let mut rb_xml = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rubrics xmlns=\"{CANVAS_NS}\">\n");
            for (rid, title, data, pts, ro, reuse, pub_flag, order) in &rubrics {
                let rmid = mk_key(&format!("rubric_{rid}"), "");
                let _ = writeln!(rb_xml, "  <rubric identifier=\"{}\">", html_escape(&rmid));
                xml_tag(&mut rb_xml, 4, "read_only", if ro.unwrap_or(false) { "true" } else { "false" });
                xml_tag(&mut rb_xml, 4, "title", title);
                xml_tag(&mut rb_xml, 4, "reusable", if reuse.unwrap_or(false) { "true" } else { "false" });
                xml_tag(&mut rb_xml, 4, "public", if pub_flag.unwrap_or(false) { "true" } else { "false" });
                if let Some(p) = pts {
                    xml_tag(&mut rb_xml, 4, "points_possible", &format!("{p}"));
                }
                if let Some(o) = order {
                    xml_tag(&mut rb_xml, 4, "rating_order", o);
                }
                if let Some(raw_yaml) = data.as_deref() {
                    if let Ok(parsed) = canvas_core::yaml::decode_ruby(raw_yaml) {
                        if let R::Array(criteria) = parsed {
                            rb_xml.push_str("    <criteria>\n");
                            for crit in criteria {
                                let get_s = |k: &str| -> String {
                                    match &crit {
                                        R::Hash(h) | R::HashWithIndifferentAccess(h) => h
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
                                rb_xml.push_str("      <criterion>\n");
                                xml_tag(&mut rb_xml, 8, "criterion_id", &get_s("id"));
                                xml_tag(&mut rb_xml, 8, "points", &get_s("points"));
                                xml_tag(&mut rb_xml, 8, "description", &get_s("description"));
                                xml_tag(&mut rb_xml, 8, "long_description", &get_s("long_description"));
                                rb_xml.push_str("      </criterion>\n");
                            }
                            rb_xml.push_str("    </criteria>\n");
                        }
                    }
                }
                rb_xml.push_str("  </rubric>\n");
            }
            rb_xml.push_str("</rubrics>\n");
            text_files.insert("course_settings/rubrics.xml".into(), rb_xml);
            settings_files.push("rubrics.xml".into());
        }

        // 10. context.xml (omitted when for_course_copy)
        if !for_course_copy {
            let acc: Option<(String, Option<String>)> = sqlx::query_as(
                "SELECT name, uuid FROM public.accounts WHERE id=$1",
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

        text_files.insert("course_settings/canvas_export.txt".into(), PANDA_JOKE.into());
        let settings_refs: Vec<&str> = settings_files.iter().map(String::as_str).collect();
        resources.insert(0, Resource::course_settings(course_mig_id, &settings_refs));

        // 12. Wiki pages
        for p in &pages {
            let pid: i64 = p.get("id");
            let title: String = p.get::<Option<String>, _>("title").unwrap_or_default();
            let url: String = p.get::<Option<String>, _>("url").unwrap_or_default();
            let body: String = p.get::<Option<String>, _>("body").unwrap_or_default();
            let ws: String = p.get::<Option<String>, _>("workflow_state").unwrap_or_else(|| "active".into());
            let er: String = p.get::<Option<String>, _>("editing_roles").unwrap_or_default();
            let notify = false;
            let is_front = front_page_url.as_deref() == Some(url.as_str());
            let pmid = mk_key(&format!("wiki_page_{pid}"), "");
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

        // 13. Assignments (CC 1.1 and CC 1.3)
        for a in &asgns {
            let aid: i64 = a.get("id");
            let title: String = a.get::<Option<String>, _>("title").unwrap_or_default();
            let desc: String = a.get::<Option<String>, _>("description").unwrap_or_default();
            let rw_desc = link_ctx.rewrite_html(&desc);
            let amid = link_ctx.assignment_mig_ids[&aid].clone();
            let slug = to_url(&title);
            let html_path = format!("{amid}/{slug}.html");
            text_files.insert(
                html_path.clone(),
                html_page(&rw_desc, &format!("Assignment: {title}"), &[]),
            );
            let mut inner = String::new();
            xml_tag(&mut inner, 2, "title", &title);
            xml_tag(&mut inner, 2, "due_at", &ims_dt(a.get("due_at")));
            xml_tag(&mut inner, 2, "lock_at", &ims_dt(a.get("lock_at")));
            xml_tag(&mut inner, 2, "unlock_at", &ims_dt(a.get("unlock_at")));
            if let Some(agid) = a.get::<Option<i64>, _>("assignment_group_id") {
                if let Some(agm) = group_keys.get(&agid) {
                    xml_tag(&mut inner, 2, "assignment_group_identifierref", agm);
                }
            }
            xml_tag(&mut inner, 2, "workflow_state", a.get::<Option<String>, _>("workflow_state").as_deref().unwrap_or("unpublished"));
            if let Some(pts) = a.get::<Option<f64>, _>("points_possible") {
                xml_tag(&mut inner, 2, "points_possible", &format!("{pts}"));
            }
            xml_tag(&mut inner, 2, "grading_type", a.get::<Option<String>, _>("grading_type").as_deref().unwrap_or("points"));
            xml_tag(&mut inner, 2, "submission_types", a.get::<Option<String>, _>("submission_types").as_deref().unwrap_or("none"));
            if let Some(pos) = a.get::<Option<i32>, _>("position") {
                xml_tag(&mut inner, 2, "position", &pos.to_string());
            }
            if let Some(ext) = a.get::<Option<String>, _>("allowed_extensions").filter(|s| !s.is_empty()) {
                xml_tag(&mut inner, 2, "allowed_extensions", &ext);
            }
            if let Some(att) = a.get::<Option<i32>, _>("allowed_attempts") {
                xml_tag(&mut inner, 2, "allowed_attempts", &att.to_string());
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
                    xml_tag(&mut inner, 2, flag, if b { "true" } else { "false" });
                }
            }
            let asgn_pp: Option<bool> = sqlx::query_scalar(
                "SELECT post_manually FROM public.post_policies WHERE assignment_id=$1 LIMIT 1",
            )
            .bind(aid)
            .fetch_optional(env.pool)
            .await?;
            if let Some(pp) = asgn_pp {
                let _ = writeln!(inner, "  <post_policy>\n    <post_manually>{pp}</post_manually>\n  </post_policy>");
            }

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
            let title: String = t.get::<Option<String>, _>("title").unwrap_or_default();
            let msg: String = t.get::<Option<String>, _>("message").unwrap_or_default();
            let rw_msg = link_ctx.rewrite_html(&msg);
            let tmid = link_ctx.topic_mig_ids[&tid].clone();
            let mmid = mk_key(&format!("discussion_topic_{tid}"), "meta");
            let txml = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<topic xmlns=\"http://www.imsglobal.org/xsd/imsccv1p1/imsdt_v1p1\">\n  <title>{}</title>\n  <text texttype=\"text/html\">{}</text>\n</topic>\n",
                html_escape(&title),
                html_escape(&rw_msg)
            );
            text_files.insert(format!("{tmid}.xml"), txml);
            let is_ann = t.get::<Option<String>, _>("type").as_deref() == Some("Announcement");
            let mut mxml = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<topicMeta identifier=\"{}\" xmlns=\"{CANVAS_NS}\">\n",
                html_escape(&mmid)
            );
            xml_tag(&mut mxml, 2, "topic_id", &tmid);
            xml_tag(&mut mxml, 2, "title", &title);
            xml_tag(&mut mxml, 2, "type", if is_ann { "announcement" } else { "topic" });
            xml_tag(&mut mxml, 2, "discussion_type", t.get::<Option<String>, _>("discussion_type").as_deref().unwrap_or("threaded"));
            xml_tag(&mut mxml, 2, "workflow_state", t.get::<Option<String>, _>("workflow_state").as_deref().unwrap_or("active"));
            if let Some(p) = t.get::<Option<i32>, _>("position") {
                xml_tag(&mut mxml, 2, "position", &p.to_string());
            }
            if t.get::<Option<bool>, _>("pinned").unwrap_or(false) {
                xml_tag(&mut mxml, 2, "pinned", "true");
            }
            if t.get::<Option<bool>, _>("require_initial_post").unwrap_or(false) {
                xml_tag(&mut mxml, 2, "require_initial_post", "true");
            }
            if t.get::<Option<bool>, _>("locked").unwrap_or(false) {
                xml_tag(&mut mxml, 2, "locked", "true");
            }
            if let Some(dp) = t.get::<Option<NaiveDateTime>, _>("delayed_post_at") {
                xml_tag(&mut mxml, 2, "delayed_post_at", &ims_dt(Some(dp)));
            }
            if let Some(la) = t.get::<Option<NaiveDateTime>, _>("lock_at") {
                xml_tag(&mut mxml, 2, "lock_at", &ims_dt(Some(la)));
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

        // 15. External tools (BLTI)
        for (tool_id, name, desc, url, domain, ws) in &tools {
            let bmid = mk_key(&format!("context_external_tool_{tool_id}"), "");
            let bxml = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<cartridge_basiclti_link xmlns=\"http://www.imsglobal.org/xsd/imslticc_v1p0\" xmlns:blti=\"http://www.imsglobal.org/xsd/imsbasiclti_v1p0\" xmlns:lticm=\"http://www.imsglobal.org/xsd/imslticm_v1p0\">\n  <blti:title>{}</blti:title>\n  <blti:description>{}</blti:description>\n  <blti:launch_url>{}</blti:launch_url>\n  <blti:extensions platform=\"canvas.instructure.com\">\n    <lticm:property name=\"domain\">{}</lticm:property>\n    <lticm:property name=\"privacy_level\">{}</lticm:property>\n  </blti:extensions>\n</cartridge_basiclti_link>\n",
                html_escape(name),
                html_escape(desc.as_deref().unwrap_or("")),
                html_escape(url.as_deref().unwrap_or("")),
                html_escape(domain.as_deref().unwrap_or("")),
                html_escape(ws.as_deref().unwrap_or("anonymous"))
            );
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

        // 16. Course files (web_resources/) — skipped when for_course_copy (CourseCopyWorker copies directly)
        if !for_course_copy {
            for att in &atts {
                if let Some(rel) = link_ctx.attachment_paths.get(&att.id) {
                    let href = format!("web_resources/{rel}");
                    if let Ok(bytes) = store.read_attachment(env.pool, att, env.now()).await {
                        bin_files.insert(href.clone(), bytes);
                        resources.push(Resource {
                            id: link_ctx.attachment_mig_ids[&att.id].clone(),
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
    }

    // 17. Classic Quizzes (QTI 1.2 XML + assessment_meta.xml)
    let quizzes = sqlx::query(
        "SELECT id, title, description, quiz_type, points_possible, time_limit, allowed_attempts,
                shuffle_answers, show_correct_answers, scoring_policy, hide_results, access_code, ip_filter,
                workflow_state, due_at, lock_at, unlock_at, assignment_group_id, one_question_at_a_time, cant_go_back
         FROM public.quizzes WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(env.pool)
    .await?;
    for q in &quizzes {
        let qid: i64 = q.get("id");
        let qtitle: String = q.get::<Option<String>, _>("title").unwrap_or_default();
        let qdesc: String = q.get::<Option<String>, _>("description").unwrap_or_default();
        let qmid = mk_key(&format!("quizzes:quiz_{qid}"), "");
        let alt_mid = mk_key(&format!("quizzes:quiz_{qid}"), "canvas_");
        let qti_xml = build_quiz_qti_12_xml(env.pool, qid, &qmid, &qtitle, global).await?;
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
        xml_tag(&mut meta_xml, 2, "available", if q.get::<Option<String>, _>("workflow_state").as_deref() == Some("available") { "true" } else { "false" });
        if let Some(agid) = q.get::<Option<i64>, _>("assignment_group_id") {
            if let Some(agm) = group_keys.get(&agid) {
                xml_tag(&mut meta_xml, 2, "assignment_group_identifierref", agm);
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
            qti_enabled: true,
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
) -> Result<String, sqlx::Error> {
    let qs: Vec<(i64, Option<String>)> = sqlx::query_as(
        "SELECT id, question_data FROM public.quiz_questions WHERE quiz_id=$1 AND workflow_state<>'deleted' ORDER BY position NULLS LAST, id",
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
        let qmid = key(&format!("quizzes:quiz_question_{qq_id}"), "", global);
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
