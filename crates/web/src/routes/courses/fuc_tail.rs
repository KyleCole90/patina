//! Wave 16 fuc-tail ports for `courses`:
//! - `POST /api/v1/courses/:course_id/youtube_migration/scan` (`courses#start_youtube_migration_scan`)
//! - `PUT /api/v1/courses/:course_id/youtube_migration/scan/:scan_id`: refusals and a missing scan
//! - `POST /api/v1/courses/:course_id/youtube_migration/convert`: refusals
//! - `GET /courses/:course_id/start_offline_web_export`: the 404 page when
//!   web exports are off for the viewer
//! - `GET /courses/:course_id/locks` (`courses#locks`): assignments

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_jobs::queue::Strand;
use serde_json::json;

use super::{Outcome, accept_language};
use crate::AppState;
use crate::api::{self, Call, Fallback};

const SCAN_TAG: &str = "youtube_embed_scan";

pub async fn start_youtube_migration_scan(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| start_scan_action(call, course_id, lang)).await
}

/// `YoutubeMigrationService.queue_scan_course_for_embeds`.
async fn start_scan_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    let course_id = match super::w16_b2::check_youtube_migration_api(&call, &raw_course, lang.as_deref()).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let render = |id: i64, state: &str| {
        call.json(json!({ "id": id, "workflow_state": state, "resources": [], "total_count": 0 }))
    };
    let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
    let last = canvas_jobs::progress::last(&mut conn, SCAN_TAG, "Course", course_id).await?;
    drop(conn);
    // `progress.pending? || progress.running?`
    if let Some(p) = last.filter(|p| matches!(p.workflow_state.as_str(), "queued" | "running")) {
        return Ok(render(p.id, &p.workflow_state));
    }
    let now = call.ctx.clock.now_naive();
    let shard = canvas_db::default_shard_id(pool).await?;
    let global = shard * 10_000_000_000_000 + course_id;
    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    let progress = canvas_jobs::progress::create(&mut tx, SCAN_TAG, "Course", course_id, None, now).await?;
    let mut opts = canvas_jobs::ruby::progress_job_options(canvas_jobs::ruby::shard_id_from_default(shard));
    opts.strand = Strand::N(format!("{SCAN_TAG}_{global}"), None);
    canvas_jobs::ruby::progress_process_job(
        &mut tx,
        &progress,
        canvas_jobs::ruby::Target::Class("YoutubeMigrationService".into()),
        "scan",
        vec![],
        vec![],
        opts,
        false,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    tx.commit().await?;
    Ok(render(progress.id, &progress.workflow_state))
}

pub async fn update_youtube_migration_scan(
    State(app): State<AppState>,
    Path((course_id, scan_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| update_scan_action(call, course_id, scan_id, lang)).await
}

/// `courses#update_youtube_migration_scan`. A found scan merges New
/// Quizzes results into its YAML `results`; that write stays in Rails.
async fn update_scan_action(call: Call, raw_course: String, raw_scan: String, lang: Option<String>) -> Outcome {
    let course_id = match super::w16_b2::check_youtube_migration_api(&call, &raw_course, lang.as_deref()).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    if let Err(e) = call.params.require("new_quizzes_scan_status") {
        return Ok(call.error(e));
    }
    let pool = call.ctx.app.db.default_pool();
    let (found, stuck) = canvas_db::courses_rows::youtube_scan_state(pool, course_id, ruby_to_i(&raw_scan)).await?;
    if found {
        return Err(Fallback("youtube scan update results YAML"));
    }
    if stuck {
        return Err(Fallback("youtube scan update resets a stuck scan"));
    }
    Ok(call.enc.render(axum::http::StatusCode::NOT_FOUND, json!({ "error": "Youtube Scan not found" })))
}

pub async fn start_youtube_migration_convert(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| async move {
        match super::w16_b2::check_youtube_migration_api(&call, &course_id, lang.as_deref()).await? {
            Ok(_) => Err(Fallback("youtube convert embed")),
            Err(res) => Ok(res),
        }
    })
    .await
}

/// Ruby `String#to_i`: leading sign and digits, else 0.
fn ruby_to_i(s: &str) -> i64 {
    let t = s.trim_start();
    let (neg, rest) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let v = digits.parse::<i64>().unwrap_or(0);
    if neg { -v } else { v }
}

pub async fn locks(State(app): State<AppState>, Path(course_id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let (parts, body) = req.into_parts();
    let again = parts.clone();
    let res = api::serve(app.clone(), Request::from_parts(parts, body), move |call| async move {
        let mut res = locks_action(call, course_id, wants_json, lang).await?;
        // `cache_buster`
        if !xhr && res.status().is_success() {
            let h = res.headers_mut();
            h.insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
            h.insert(axum::http::header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
        }
        Ok(res)
    })
    .await;
    crate::routes::files::render_unauthorized_marker(app, again, res).await
}

/// `courses#locks`: `locked_for?` per requested asset (no `check_policies`,
/// so teachers see locks too). Quizzes and topics stay in Rails.
async fn locks_action(call: Call, raw_course: String, wants_json: bool, lang: Option<String>) -> Outcome {
    use canvas_policy::enrollment_facts::GroupScope;
    use canvas_policy::ids::{AccountId, CourseId, UserId};

    super::english(&call, lang.as_deref()).await?;
    let course = match super::find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(_) => return Err(Fallback::NOT_FOUND),
    };
    let me = call.ctx.user_id();
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = super::Perm::load(&call, &scope).await?;
    let read = perm.ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], me.map(UserId), "read")).await?;
    if !read {
        if !wants_json {
            return Ok(crate::routes::files::unauthorized_page_marker_tab(Some(("Course", course.id)), None, true));
        }
        return crate::routes::files::web_refuse_no_store(&call, wants_json, Default::default());
    }
    let assets = match call.params.value("assets") {
        None | Some(api::Param::Null) => return Err(Fallback::nil_method("split")),
        Some(_) => call.params.get("assets").ok_or_else(|| {
            Fallback::raised("NoMethodError", "undefined method 'split'".into())
        })?,
    };

    // `asset.split("_")`, the last part the id, the rest the type
    let mut types: indexmap::IndexMap<String, Vec<String>> = indexmap::IndexMap::new();
    for asset in assets.split(',').filter(|a| !a.is_empty()) {
        let mut parts: Vec<&str> = asset.split('_').collect();
        while parts.last() == Some(&"") {
            parts.pop();
        }
        let id = parts.pop().unwrap_or_default();
        types.entry(parts.join("_")).or_default().push(id.to_string());
    }
    let mut out = serde_json::Map::new();
    let mut touches = Vec::new();
    let mut missing = Vec::new();
    for (kind, ids) in types {
        if !matches!(kind.as_str(), "assignment" | "quiz" | "discussion_topic") {
            continue;
        }
        // `where(id: ids)`: an id `where` can't cast matches no row
        let ids: Vec<i64> = ids.iter().filter_map(|i| crate::api::find::where_id(i)).collect();
        let pool = call.ctx.app.db.default_pool();
        match kind.as_str() {
            "assignment" => {
                let rows = canvas_db::courses_rows::course_active_assignments_by_created(pool, course.id, &ids).await?;
                let ids: Vec<i64> = rows.iter().map(|r| r.0).collect();
                for (id, info) in super::locks::assignment_locks(&call, course.id, me, &ids, &mut touches).await? {
                    out.insert(format!("assignment_{id}"), super::locks::lock_value(info));
                }
            }
            "quiz" => {
                for (key, value) in super::locks::quiz_locks(&call, course.id, me, &ids, &mut perm, &mut missing, &mut touches).await? {
                    out.insert(key, value);
                }
            }
            _ => {
                for (id, info) in super::locks::topic_locks(&call, course.id, me, &ids).await? {
                    out.insert(format!("discussion_topic_{id}"), super::locks::lock_value(info));
                }
            }
        }
    }
    // available_for? creates missing progressions. Defer these writes until
    // all the requested asset types have been evaluated.
    if let Some(uid) = me.filter(|_| !missing.is_empty()) {
        let pool = call.ctx.app.db.default_pool();
        let row = canvas_db::modules_rows::find_course(pool, course.id).await?.ok_or(Fallback::NOT_FOUND)?;
        let mods = canvas_db::modules_rows::course_modules(pool, course.id, true).await?;
        let mut mp = crate::routes::modules::ModPerm::load(&call, scope, None, &[], &[]).await?;
        for m in missing.iter().filter_map(|id| mods.iter().find(|m| m.id == *id)) {
            crate::routes::modules::progression::find_or_create_progression(pool, &mut mp, &row, m, uid)
                .await.map_err(Fallback::after_write)?;
        }
    }
    crate::routes::modules::redirect_lock::enqueue_touch_on_unlock(&call, &touches).await.map_err(Fallback::after_write)?;
    Ok(call.json(serde_json::Value::Object(out)))
}

/// `render status: :not_found, template: "shared/errors/404_message"` in
/// the course layout, from inside an action that set no `js_env`.
pub(super) async fn render_404_message(
    req: &crate::page::Req,
    shell: &crate::page::Shell,
    ctx: crate::page::CourseShell,
    headers: &axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    let p = ctx.page(crate::page::Page { js_env_from_view: true, ..crate::page::Page::default() });
    crate::page::error_pages::render_404_message(req, shell, headers, p).await
}

pub async fn start_offline_web_export(State(app): State<AppState>, Path(course_id): Path<String>, req: Request) -> Response {
    if req.method() == axum::http::Method::GET || req.method() == axum::http::Method::HEAD {
        let headers = req.headers().clone();
        return crate::page::serve(app, req, move |req| start_offline_web_export_page(req, course_id, headers)).await;
    }
    let (parts, body) = req.into_parts();
    let parts_clone = parts.clone();
    let req = Request::from_parts(parts, body);
    api::serve_json(app, req, move |call| async move {
        let headers = parts_clone.headers.clone();
        let mut page_req = crate::page::Req::from_parts(call.ctx, &parts_clone);
        page_req.params = call.params;
        start_offline_web_export_page(page_req, course_id, headers).await
    })
    .await
}

/// `courses#start_offline_web_export`: 404 unless `allow_web_export_download?`,
/// else creates a `WebZipExport` + `Progress` (unless one is already running)
/// and enqueues `WebZipExport#export`, redirecting to `offline_web_exports`.
async fn start_offline_web_export_page(
    req: crate::page::Req,
    raw_course: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    // require_user (a logged-out viewer gets redirect_to_login), then require_context
    let shell = crate::page::Shell::load(&req).await?;
    let cid = match super::page_course_id(&req, &raw_course, &headers, None).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let ctx = crate::page::CourseShell::load(&req, &shell, cid, &["participate_as_student", "read_as_admin"]).await?;
    let pool = req.ctx.app.db.default_pool();
    let acct_enabled = super::w16_b2::account_offline_web_export_enabled(pool, ctx.course.account_id).await?;
    let course_full = canvas_db::courses_rows::course_by_id(pool, cid)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let cset = canvas_policy::facts::Settings::parse(course_full.settings.as_deref());
    let course_enabled = if cset.get("enable_offline_web_export").is_some() {
        cset.truthy("enable_offline_web_export")
    } else {
        acct_enabled
    };
    let allow_user = ctx.can("participate_as_student") || ctx.can("read_as_admin");
    if !(acct_enabled && course_enabled && allow_user) {
        return render_404_message(&req, &shell, ctx, &headers).await;
    }

    // `WebZipExport#export` runs `MustViewModuleProgressor` synchronously before enqueueing.
    if canvas_db::courses_rows::course_has_active_modules(pool, cid).await? {
        return Err(Fallback("courses#start_offline_web_export active modules"));
    }

    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();
    let cutoff = now - chrono::Duration::hours(2);
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = canvas_jobs::ruby::shard_id_from_default(default_shard);

    let existing = canvas_db::courses_rows::running_web_zip_export(pool, cid, me).await?;
    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    let mut already_running = false;
    if let Some(existing) = existing {
        let stuck = existing.progress_updated_at.is_some_and(|u| u < cutoff);
        if stuck {
            canvas_db::courses_rows::fail_stuck_web_zip_export(&mut *tx, existing.id, existing.progress_id, now)
                .await
                .map_err(Fallback::after_write)?;
        } else {
            already_running = true;
        }
    }
    if !already_running {
        let (export_id, _progress_id) =
            canvas_db::courses_rows::create_web_zip_export(&mut *tx, cid, me, now)
                .await
                .map_err(Fallback::after_write)?;
        let pm = canvas_jobs::ruby::PerformableMethod::on_record("WebZipExport", export_id, "export")
            .kwarg("synchronous", canvas_jobs::ruby::RubyValue::Bool(true))
            .permanent_fail_cb("mark_as_failed")
            .sender(canvas_jobs::ruby::Sender::SelfObject);
        let job = canvas_jobs::ruby::RubyJob::PerformableMethod(pm);
        let opts = canvas_jobs::ruby::RubyOptions {
            priority: canvas_jobs::queue::priority::LOW,
            shard_id,
            ..Default::default()
        };
        canvas_jobs::ruby::enqueue(&mut *tx, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    tx.commit().await.map_err(Fallback::after_write)?;

    let loc = format!("{}/courses/{cid}/offline_web_exports", req.base_url());
    crate::routes::modules::redirect_302(&loc, true).map_err(|_| Fallback::AFTER_WRITE)
}
