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
    if call.params.get("new_quizzes_scan_status").is_none_or(|v| v.trim().is_empty()) {
        return Err(Fallback("youtube scan update missing new_quizzes_scan_status"));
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
        Err(_) => return Err(Fallback("courses#locks course not found")),
    };
    let me = match &call.ctx.login {
        None => None,
        Some(l) if matches!(l.source, crate::Source::Session) => Some(l.user.id),
        Some(_) => return Err(Fallback("non-api route bearer token")),
    };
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
        return crate::routes::files::web_refuse_no_store(&call, wants_json, "courses#locks unauthorized HTML");
    }
    let Some(assets) = call.params.get("assets") else {
        return Err(Fallback("courses#locks without assets"));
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
    for (kind, ids) in types {
        if !matches!(kind.as_str(), "assignment" | "quiz" | "discussion_topic") {
            continue;
        }
        let Some(me) = me else {
            return Err(Fallback("courses#locks logged out"));
        };
        // `where(id: ids)`: an id `where` can't cast matches no row
        let ids: Vec<i64> = ids.iter().filter_map(|i| crate::api::find::where_id(i)).collect();
        let pool = call.ctx.app.db.default_pool();
        match kind.as_str() {
            "assignment" => {
                let rows = canvas_db::courses_rows::course_active_assignments_by_created(pool, course.id, &ids).await?;
                if rows.windows(2).any(|w| w[0].1 == w[1].1) {
                    return Err(Fallback("courses#locks created_at ties"));
                }
                let ids: Vec<i64> = rows.iter().map(|r| r.0).collect();
                for (id, info) in super::locks::assignment_locks(&call, course.id, me, &ids).await? {
                    out.insert(format!("assignment_{id}"), super::locks::lock_value(info));
                }
            }
            "quiz" => {
                for (key, value) in super::locks::quiz_locks(&call, course.id, me, &ids, &mut perm).await? {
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
    Ok(call.json(serde_json::Value::Object(out)))
}

/// `render status: :not_found, template: "shared/errors/404_message"` in
/// the course layout, from inside an action.
pub(super) async fn render_404_message(
    req: &crate::page::Req,
    shell: &crate::page::Shell,
    ctx: crate::page::CourseShell,
    referer: bool,
) -> Result<Response, Fallback> {
    // `send_broken_content!` reads the referer
    if referer {
        return Err(Fallback("404_message referer send_broken_content"));
    }
    let l = shell.locale.as_str();
    let heading = crate::redirect::html_escape(&crate::i18n::t(l, "shared.errors.404_message.headings.page", "Page Not Found", &[]));
    let page = ctx.page(crate::page::Page {
        title: Some(crate::i18n::t(l, "shared.errors.404_message.title", "Page Not Found", &[])),
        js_bundles: vec!["not_found_index"],
        css_bundles: vec!["not_found_index"],
        // the action renders before any `js_env`
        js_env_from_view: true,
        content: format!(
            "<div>\n  <div id=\"not_found_root\"></div>\n\n<div class=\"ic-Error-page\">\n  <h1>{heading}</h1>\n</div>\n</div>"
        ),
        ..crate::page::Page::default()
    });
    let mut res = crate::page::render(req, shell, page).await?;
    *res.status_mut() = axum::http::StatusCode::NOT_FOUND;
    Ok(res)
}

pub async fn start_offline_web_export(State(app): State<AppState>, Path(course_id): Path<String>, req: Request) -> Response {
    let headers = req.headers().clone();
    crate::page::serve(app, req, move |req| start_offline_web_export_page(req, course_id, headers)).await
}

/// `courses#start_offline_web_export`: the 404 page unless
/// `allow_web_export_download?`; creating the export stays in Rails.
async fn start_offline_web_export_page(
    req: crate::page::Req,
    raw_course: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    let referer = headers.contains_key(axum::http::header::REFERER);
    // require_user (a logged-out viewer falls back here), then require_context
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
        .ok_or(Fallback("courses#start_offline_web_export course missing"))?;
    let cset = canvas_policy::facts::Settings::parse(course_full.settings.as_deref());
    let course_enabled = if cset.get("enable_offline_web_export").is_some() {
        cset.truthy("enable_offline_web_export")
    } else {
        acct_enabled
    };
    let allow_user = ctx.can("participate_as_student") || ctx.can("read_as_admin");
    if acct_enabled && course_enabled && allow_user {
        return Err(Fallback("courses#start_offline_web_export create"));
    }
    render_404_message(&req, &shell, ctx, referer).await
}
