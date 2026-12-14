//! `EpubExportsController` API routes:
//! - `GET /api/v1/epub_exports` (`index`)
//! - `POST /api/v1/courses/:course_id/epub_exports` (`create`)
//! - `GET /api/v1/courses/:course_id/epub_exports/:id` (`show`)

use std::collections::HashMap;

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post};
use canvas_db::feature_flags::ContextRef;
use canvas_db::migrations_rows::{self as db, EpubExportRow, ProgressRow};
use canvas_jobs::queue::priority;
use canvas_jobs::ruby::{self as ruby_jobs, PerformableMethod, RubyJob, RubyOptions, shard_id_from_default};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::facts::Settings;
use canvas_policy::files_facts::load_files;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::attachment::{
    AttachmentNeed, AttachmentOpts, AttachmentRows, AttachmentUrlOpts, attachment_json,
};
use chrono::TimeDelta;
use serde_json::{Map, Value, json};

use super::{
    Outcome, Perm, iso8601, not_found, find_param, where_param, require_user, resolve_course, unauthorized,
    uniq_i64,
};
use crate::AppState;
use crate::api::{self, Call, Fallback};
use crate::policy_flags::PolicyFlags;
use crate::routes::ported;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/epub_exports", ported(get(index_html)))
        .route("/api/v1/epub_exports", ported(get(index)))
        .route("/api/v1/epub_exports.json", ported(get(index)))
        .route("/api/v1/courses/{course_id}/epub_exports", ported(post(create)))
        .route("/api/v1/courses/{course_id}/epub_exports.json", ported(post(create)))
        .route("/api/v1/courses/{course_id}/epub_exports/{id}", ported(get(show)))
}

async fn index(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, index_action).await
}

async fn create(State(app): State<AppState>, Path(course_id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| create_action(call, course_id)).await
}

async fn show(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| show_action(call, course_id, id)).await
}

/// `check_feature_enabled`: its `format.json { render status: :not_found }`
/// has no template, so Rails answers a MissingTemplate 500 (and it runs before
/// `require_user` and the course lookup).
async fn check_epub_feature(call: &Call, perm: &Perm<'_>) -> Result<Option<Response>, Fallback> {
    if epub_feature_on(call, perm).await? {
        return Ok(None);
    }
    Ok(Some(super::missing_template_api(call)))
}

async fn epub_feature_on(call: &Call, perm: &Perm<'_>) -> Result<bool, Fallback> {
    let root_id = call.ctx.domain_root_account.id;
    let allowed = perm
        .feature_allowed(ContextRef::Account(root_id), "epub_export")
        .await?;
    if !allowed {
        return Ok(false);
    }
    let pool = call.ctx.app.db.default_pool();
    let root_settings = db::account_by_id(pool, root_id)
        .await?
        .map(|a| Settings::parse(a.settings.as_deref()))
        .unwrap_or_else(|| Settings::parse(None));
    if root_settings.truthy("enable_offline_web_export") {
        return Ok(false);
    }
    Ok(true)
}

// write-safety: fails stuck exports; Rails' rerun finds them failed
async fn fail_stuck_epub_exports(
    pool: &canvas_db::PgPool,
    exports: &mut [EpubExportRow],
    progresses: &mut HashMap<i64, ProgressRow>,
    now: chrono::NaiveDateTime,
) -> Result<(), canvas_db::Error> {
    let cutoff = now - TimeDelta::hours(2);
    for e in exports.iter_mut() {
        let wf = e.workflow_state.as_deref().unwrap_or("");
        if matches!(wf, "generating" | "exporting") {
            if let Some(p) = progresses.get_mut(&e.id) {
                if p.updated_at < cutoff {
                    db::fail_progress(pool, p.id, now).await?;
                    p.workflow_state = "failed".into();
                    // write-safety: stuck export failed; Rails' rerun finds it failed
                    db::mark_epub_export_failed(pool, e.id, now).await?;
                    e.workflow_state = Some("failed".into());
                }
            }
        }
    }
    Ok(())
}

pub(super) async fn serialize_epub_export(
    call: &Call,
    export: &EpubExportRow,
    progress: Option<&ProgressRow>,
    att_ids: (Option<i64>, Option<i64>),
    can_read: bool,
    can_create: bool,
) -> Result<Value, Fallback> {
    let wf = export.workflow_state.as_deref().unwrap_or("created");
    let can_download = can_read && wf == "generated";
    let can_regenerate = matches!(wf, "generated" | "failed") && can_create;

    let mut obj = Map::new();
    obj.insert("id".into(), json!(export.id));
    obj.insert("content_export_id".into(), json!(export.content_export_id));
    obj.insert("course_id".into(), json!(export.course_id));
    obj.insert("user_id".into(), json!(export.user_id));
    obj.insert("workflow_state".into(), json!(wf));
    obj.insert("created_at".into(), json!(iso8601(export.created_at)));
    obj.insert("updated_at".into(), json!(iso8601(export.updated_at)));
    obj.insert(
        "permissions".into(),
        json!({ "download": can_download, "regenerate": can_regenerate }),
    );

    if let Some(p) = progress {
        obj.insert("progress_id".into(), json!(p.id));
        obj.insert(
            "progress_url".into(),
            json!(format!("{}/api/v1/progress/{}", call.origin, p.id)),
        );
    } else {
        // `epub_export.job_progress.id`; index may already have failed stuck
        // exports, so this is the after-write rescue
        // `EpubExportsController` never sets `@context`
        crate::after_write::note_no_context();
        return Err(crate::after_write::page_exception(
            crate::after_write::RubyError { class: "NoMethodError", message: "undefined method 'id' for nil".into() },
            Default::default(),
        ));
    }

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let ids: Vec<i64> = [att_ids.0, att_ids.1].into_iter().flatten().collect();
    if !ids.is_empty() {
        let need = AttachmentNeed {
            attachments: ids.clone(),
            now: Some(call.ctx.clock.now_naive()),
            ..AttachmentNeed::default()
        };
        let arows = AttachmentRows::load(pool, &need, call.ctx.domain_root_account.id).await?;
        let fscope = arows.policy_scope(me, call.ctx.domain_root_account.id);
        let facts = load_files(pool, &fscope).await?;
        let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
        let env = canvas_flags::Env {
            pool,
            registry: &call.ctx.app.flags,
            site_admin_id: site_admin,
            domain_root_account_id: Some(call.ctx.domain_root_account.id),
            local: call.ctx.app.test_mode,
        };
        let mut pf = PolicyFlags::new(&call.ctx.app.flags);
        let now = call.ctx.clock.now_naive();
        let url_opts = AttachmentUrlOpts::default();
        let opts = AttachmentOpts {
            can_view_hidden_files: Some(true),
            ..AttachmentOpts::default()
        };
        for (key, maybe_id) in [("epub_attachment", att_ids.0), ("zip_attachment", att_ids.1)] {
            if let Some(aid) = maybe_id {
                let att_val = pf
                    .settle(&env, |features| {
                        let p = Policy::new(&facts, features, now);
                        attachment_json(
                            &p,
                            &arows,
                            me,
                            call.ctx.domain_root_account.id,
                            &call.origin,
                            aid,
                            &url_opts,
                            &opts,
                        )
                    })
                    .await?;
                let att_val = super::export_attachment_json(att_val);
                obj.insert(key.into(), Value::Object(att_val));
            }
        }
    }

    Ok(Value::Object(obj))
}

async fn index_action(call: Call) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let me_id = call.ctx.login.as_ref().unwrap().user.id;
    let me = Some(UserId(me_id));
    let pool = call.ctx.app.db.default_pool();

    let raw_courses = db::user_epub_courses(pool, me_id).await?;
    let mut scope = GroupScope {
        users: vec![UserId(me_id)],
        ..Default::default()
    };
    for c in &raw_courses {
        scope.courses.push(CourseId(c.id));
        scope.accounts.push(AccountId(c.account_id));
        scope.accounts.push(AccountId(c.root_account_id));
    }
    let mut perm = Perm::load(&call, &scope).await?;
    if let Some(res) = check_epub_feature(&call, &perm).await? {
        return Ok(res);
    }

    let mut courses = Vec::new();
    for c in raw_courses {
        if perm.feature_enabled(ContextRef::Course(c.id), "epub_export").await? {
            courses.push(c);
        }
    }

    let cids: Vec<i64> = uniq_i64(courses.iter().map(|c| c.id));
    let mut exports = db::latest_epub_exports_for_courses(pool, &cids, me_id).await?;
    let eids: Vec<i64> = exports.iter().map(|e| e.id).collect();
    let mut progresses = db::find_progress_by_contexts(pool, "EpubExport", &eids).await?;
    let now = call.ctx.clock.now_naive();
    fail_stuck_epub_exports(pool, &mut exports, &mut progresses, now).await?;
    let att_map = db::epub_attachment_ids(pool, &eids).await?;

    let export_by_course: HashMap<i64, &EpubExportRow> = exports
        .iter()
        .filter_map(|e| e.course_id.map(|cid| (cid, e)))
        .collect();

    let mut out = Vec::with_capacity(courses.len());
    for c in &courses {
        let mut cobj = Map::new();
        cobj.insert("id".into(), json!(c.id));
        cobj.insert("name".into(), json!(c.name));
        if let Some(exp) = export_by_course.get(&c.id) {
            let (can_read, can_create) = perm
                .ask(|p| {
                    let Some(crow) = p.facts.courses.get(&CourseId(c.id)) else {
                        return (false, false);
                    };
                    let admin = p.grants(crow, me, "read_as_admin");
                    let student = p.grants(crow, me, "participate_as_student");
                    let r = exp.user_id == Some(me_id) || admin;
                    let cr = admin || student;
                    (r, cr)
                })
                .await?;
            let att_pair = att_map.get(&exp.id).copied().unwrap_or((None, None));
            let ej = serialize_epub_export(&call, exp, progresses.get(&exp.id), att_pair, can_read, can_create).await?;
            cobj.insert("epub_export".into(), ej);
        }
        out.push(Value::Object(cobj));
    }

    Ok(call.json(json!({ "courses": out })))
}

async fn create_action(call: Call, course_id_raw: String) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let me_id = call.ctx.login.as_ref().unwrap().user.id;
    let me = Some(UserId(me_id));
    let Some(course) = resolve_course(&call, &course_id_raw).await? else {
        return Ok(not_found(&call));
    };
    if course.workflow_state == "deleted" {
        return Ok(not_found(&call));
    }

    let scope = GroupScope {
        users: vec![UserId(me_id)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    if let Some(res) = check_epub_feature(&call, &perm).await? {
        return Ok(res);
    }

    let (can_create, read_as_admin) = perm
        .ask(|p| {
            let Some(crow) = p.facts.courses.get(&CourseId(course.id)) else {
                return (false, false);
            };
            let admin = p.grants(crow, me, "read_as_admin");
            let student = p.grants(crow, me, "participate_as_student");
            (admin || student, admin)
        })
        .await?;
    if !can_create {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    // `EpubExports::CreateService`
    let mut running = db::find_running_epub_export(pool, course.id, me_id).await?;
    let mut progresses = if let Some(ref r) = running {
        db::find_progress_by_contexts(pool, "EpubExport", &[r.id]).await?
    } else {
        HashMap::new()
    };
    if let Some(ref mut r) = running {
        let mut slice = [r.clone()];
        fail_stuck_epub_exports(pool, &mut slice, &mut progresses, now).await?;
        *r = slice.into_iter().next().unwrap();
        if r.workflow_state.as_deref() == Some("failed") {
            running = None;
        }
    }

    let (export, status) = if let Some(existing) = running {
        (existing, StatusCode::UNPROCESSABLE_ENTITY)
    } else {
        let created = db::insert_epub_export(pool, course.id, me_id, now).await?;
        let p = db::reset_or_create_progress(
            pool,
            "EpubExport",
            created.id,
            "epub_export",
            None,
            "queued",
            now,
        )
        .await?;
        progresses.insert(created.id, p);

        let default_shard = canvas_db::default_shard_id(pool).await?;
        let shard_id = shard_id_from_default(default_shard);
        let job = RubyJob::PerformableMethod(
            PerformableMethod::on_record("EpubExport", created.id, "export")
                .kwarg("synchronous", ruby_jobs::RubyValue::Bool(true))
                .permanent_fail_cb("mark_as_failed"),
        );
        let opts = RubyOptions {
            priority: priority::LOW,
            max_attempts: 1,
            shard_id,
            ..RubyOptions::default()
        };
        let mut conn = pool.acquire().await?;
        ruby_jobs::enqueue(&mut conn, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
        (created, StatusCode::CREATED)
    };

    let att_map = db::epub_attachment_ids(pool, &[export.id]).await?;
    let att_pair = att_map.get(&export.id).copied().unwrap_or((None, None));
    let can_read = export.user_id == Some(me_id) || read_as_admin;
    let ej = serialize_epub_export(&call, &export, progresses.get(&export.id), att_pair, can_read, can_create).await.map_err(crate::api::Fallback::after_write)?;
    let body = json!({
        "id": course.id,
        "name": course.name,
        "epub_export": ej,
    });
    Ok(call.enc.render(status, body))
}

async fn show_action(call: Call, course_id_raw: String, id_raw: String) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let me_id = call.ctx.login.as_ref().unwrap().user.id;
    let me = Some(UserId(me_id));
    // `Course.find(params[:course_id])`
    let pool = call.ctx.app.db.default_pool();
    let Some(course) = db::course_by_id(pool, find_param(&course_id_raw)?).await? else {
        return Ok(not_found(&call));
    };
    if course.workflow_state == "deleted" {
        return Ok(not_found(&call));
    }

    let scope = GroupScope {
        users: vec![UserId(me_id)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    if let Some(res) = check_epub_feature(&call, &perm).await? {
        return Ok(res);
    }

    let id = where_param(&id_raw);
    let pool = call.ctx.app.db.default_pool();
    let Some(export) = db::find_epub_export(pool, course.id, id).await? else {
        return Ok(unauthorized(&call));
    };

    let (can_read, can_create) = perm
        .ask(|p| {
            let Some(crow) = p.facts.courses.get(&CourseId(course.id)) else {
                return (false, false);
            };
            let admin = p.grants(crow, me, "read_as_admin");
            let student = p.grants(crow, me, "participate_as_student");
            (export.user_id == Some(me_id) || admin, admin || student)
        })
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let progresses = db::find_progress_by_contexts(pool, "EpubExport", &[export.id]).await?;
    let att_map = db::epub_attachment_ids(pool, &[export.id]).await?;
    let att_pair = att_map.get(&export.id).copied().unwrap_or((None, None));
    let ej = serialize_epub_export(&call, &export, progresses.get(&export.id), att_pair, can_read, can_create).await?;
    Ok(call.json(json!({
        "id": course.id,
        "name": course.name,
        "epub_export": ej,
    })))
}

/// `GET /epub_exports` (`epub_exports#index`, HTML): a static page the
/// `epub_exports` bundle fills from the JSON API.
async fn index_html(State(app): State<AppState>, req: Request) -> Response {
    crate::page::serve(app, req, index_html_page).await
}

async fn index_html_page(mut req: crate::page::Req) -> Result<Response, Fallback> {
    use crate::page::{Crumb, Page, Shell};
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    let fenv = canvas_flags::Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let root = canvas_flags::Target::existing(&fenv, ContextRef::Account(shell.root.id))
        .await
        .map_err(crate::api::raised::db_err)?;
    let allowed = fenv
        .feature_allowed(&root, "epub_export")
        .await
        .map_err(crate::api::raised::db_err)?;
    if !allowed || shell.root_settings.truthy("enable_offline_web_export") {
        // `check_feature_enabled`'s `format.html { render status: :not_found,
        // template: "shared/errors/404_message" }`, in a before_action
        let at = crate::page::error_pages::ErrorAt { js_env_from_view: true, page_no_cache: true, ..Default::default() };
        return Err(Fallback::not_found_message_at(at));
    }
    let l = shell.locale.as_str();
    let title = crate::i18n::t_inferred(l, "Download Course Content", &[]);
    let title_esc = crate::redirect::html_escape(&title);
    let intro = crate::redirect::html_escape(&crate::i18n::t_inferred(
        l,
        "Downloading course content allows access to content while offline. Content may include files, pages, assignments, discussion topics or quizzes. Click \"Generate ePub\" for each course and open with any eReader software to view.",
        &[],
    ));
    let current = crate::redirect::html_escape(&crate::i18n::t_inferred(l, "Current Courses", &[]));
    let body = format!(
        "\n<div>\n  <h1>{title_esc}</h1>\n  <p>\n  {intro}\n  </p>\n\n  <div class=\"item-group-container\">\n    <div class=\"item-group-condensed\">\n      <div class=\"ig-header\">\n        <h2 class=\"ig-header-title\">\n          {current}\n        </h2>\n      </div>\n\n      <div class=\"course-epub-exports-app\"></div>\n    </div>\n  </div>\n</div>\n"
    );
    let page = Page {
        title: Some(title.clone()),
        css_bundles: vec!["epub_exports"],
        js_bundles: vec!["epub_exports"],
        crumbs: vec![Crumb::text(title)],
        content: body,
        js_env_from_view: true,
        ..Page::default()
    };
    crate::page::render(&req, &shell, page).await
}
