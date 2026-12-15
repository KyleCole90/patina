//! Batch 2 Wave 16 route-coverage ports for `courses`:
//! - `GET /courses/:course_id/locks` (`courses#locks`)
//! - `POST /courses/:course_id/unconclude` (`courses#unconclude`)
//! - `GET /courses/:course_id/details/sis_publish` (`courses#sis_publish_status`)
//! - `POST /courses/:course_id/details/sis_publish` (`courses#publish_to_sis`)
//! - `GET /courses/:course_id/observer_pairing_codes.csv` (`courses#observer_pairing_codes_csv`)
//! - `POST /courses/:course_id/limit_user_grading/:id` (`courses#limit_user`)
//! - `POST /courses/:course_id/link_enrollment` (`courses#link_enrollment`)
//! - `POST /courses/:course_id/move_enrollment/:id` (`courses#move_enrollment`)
//! - `GET /courses/:course_id/offline_web_exports` (`courses#offline_web_exports`)
//! - `GET/POST /courses/:course_id/start_offline_web_export` (`courses#start_offline_web_export`)
//! - `GET /courses/:course_id/youtube_migration` (`courses#youtube_migration`)
//! - `GET/POST /api/v1/courses/:course_id/youtube_migration/scan`
//! - `PUT /api/v1/courses/:course_id/youtube_migration/scan/:scan_id`
//! - `POST /api/v1/courses/:course_id/youtube_migration/convert`
//! - `GET /api/v1/courses/:course_id/youtube_migration/conversion_status`

#[path = "grade_export.rs"]
mod grade_export;

use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{IntoResponse, Response};
use canvas_db::courses_rows as cdb;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};

use super::{Outcome, Perm, accept_language, english, find_course_full, require_user};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::page::{self, CourseShell, Crumb, Page, Req, Shell};

/// `cache_buster`: `no-store` on every answer but an XHR's.
pub(super) fn apply_cache_buster(res: &mut Response, xhr: bool) {
    if !xhr {
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res.headers_mut()
            .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    }
}

/// `GET /courses/:course_id/details/sis_publish` (`courses#sis_publish_status`).
pub async fn sis_publish_status(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let lang = accept_language(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    api::serve(app, req, move |call| {
        sis_publish_action(call, course_id, xhr, lang, wants_json, None)
    })
    .await
}

/// `POST /courses/:course_id/details/sis_publish` (`courses#publish_to_sis`):
/// `sis_publish_status(publish_grades: true)`. `publish_final_grades` raises
/// "final grade publishing disabled" unless the `grade_export` plugin is on,
/// and `rescue_action_in_public` answers that with an ErrorReport and a 500.
/// The enabled plugin exports grades and returns the updated statuses.
pub async fn publish_to_sis(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let lang = accept_language(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    let (parts, body) = req.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 1 << 20).await else {
        return axum::http::StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let facts = crate::rescue::RequestFacts::with_body(&parts, &bytes);
    let kept = parts.clone();
    let req = Request::from_parts(parts, axum::body::Body::from(bytes));
    api::serve(app, req, move |call| {
        sis_publish_action(call, course_id, xhr, lang, wants_json, Some((kept, facts)))
    })
    .await
}

fn grade_publishing_status_label(status: Option<&str>, message: Option<&str>) -> String {
    let st = match status {
        Some(s) if !s.is_empty() => s,
        _ => "unpublished",
    };
    let msg = message.filter(|m| !m.is_empty());
    match (st, msg) {
        ("error", Some(m)) => format!("Error: {m}"),
        ("unpublished", Some(m)) => format!("Not Synced: {m}"),
        ("pending", Some(m)) => format!("Pending: {m}"),
        ("publishing", Some(m)) => format!("Syncing: {m}"),
        ("published", Some(m)) => format!("Synced: {m}"),
        ("unpublishable", Some(m)) => format!("Unsyncable: {m}"),
        (other, Some(m)) => format!("Unknown status, {other}: {m}"),
        ("error", None) => "Error".into(),
        ("unpublished", None) => "Not Synced".into(),
        ("pending", None) => "Pending".into(),
        ("publishing", None) => "Syncing".into(),
        ("published", None) => "Synced".into(),
        ("unpublishable", None) => "Unsyncable".into(),
        (other, None) => format!("Unknown status, {other}"),
    }
}

async fn sis_publish_action(
    call: Call,
    raw_course: String,
    xhr: bool,
    lang: Option<String>,
    wants_json: bool,
    publish: Option<(axum::http::request::Parts, crate::rescue::RequestFacts)>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let Some(me) = call.ctx.user_id() else {
        return crate::routes::courses::web_require_user(&call, wants_json);
    };
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(_) => return Err(Fallback::NOT_FOUND),
    };
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(me)), "manage_grades"))
        .await?;
    if !allowed {
        return crate::routes::courses::web_refuse_at(&call, wants_json, crate::page::error_pages::ErrorAt::new("Course", course.id, None));
    }
    if let Some((parts, facts)) = publish {
        let Some((class, message)) = grade_export::publish(&call, &course, me).await? else {
            return grade_statuses(&call, course.id, xhr).await.map_err(Fallback::after_write);
        };
        return grade_publication_error(call, parts, facts, raw_course, course.id, xhr, class, &message)
            .await.map_err(Fallback::after_write);
    }
    grade_statuses(&call, course.id, xhr).await
}

#[allow(clippy::too_many_arguments)]
async fn grade_publication_error(
    call: Call, parts: axum::http::request::Parts, facts: crate::rescue::RequestFacts,
    raw_course: String, course_id: i64, xhr: bool, class: &str, message: &str,
) -> Outcome {
    let params = call.params;
    let mut req = Req::from_parts(call.ctx, &parts);
    req.params = params;
    let shell = Shell::load(&req).await?;
    let course_param = raw_course.clone();
    let act = crate::rescue::Action {
        controller: "courses",
        action: "publish_to_sis",
        path_params: &[("course_id", course_param.as_str())],
        format_json: false,
        context: Some(("Course", course_id)),
    };
    let raised = crate::rescue::Raised { class, message };
    let p = if xhr {
        Page::default()
    } else {
        // `render_rescue_action`: `request.format = :html`
        let cs = CourseShell::load(&req, &shell, course_id, &[]).await?;
        let mut p = cs.page(Page::default());
        // a JSON request reached the action with a nil `@js_env`
        p.js_env_from_view = !req.html_format;
        req.html_format = true;
        p.crumbs.clear();
        p.crumb_ids.clear();
        p.context_crumbs = 0;
        p
    };
    crate::rescue::server_error(&req, &shell, &facts, &act, &raised, p).await
}

async fn grade_statuses(call: &Call, course_id: i64, xhr: bool) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let rows = cdb::course_student_grade_publishing_rows(pool, course_id).await?;
    let mut found = std::collections::HashSet::<String>::new();
    let mut grouped: indexmap::IndexMap<String, Vec<Value>> = indexmap::IndexMap::new();
    for r in rows {
        let st = r.grade_publishing_status.as_deref().unwrap_or("");
        found.insert(st.to_string());
        let label = grade_publishing_status_label(
            r.grade_publishing_status.as_deref(),
            r.grade_publishing_message.as_deref(),
        );
        grouped.entry(label).or_default().push(json!({
            "id": r.user_id,
            "name": r.user_name,
            "sortable_name": r.user_sortable_name,
            "url": format!("{}/courses/{}/users/{}", call.origin, course_id, r.user_id),
        }));
    }
    let overall = if found.is_empty() {
        "unpublished"
    } else {
        ["error", "unpublished", "pending", "publishing", "published", "unpublishable"]
            .into_iter()
            .find(|s| found.contains(*s))
            .unwrap_or("error")
    };
    let statuses_map: Map<String, Value> = grouped
        .into_iter()
        .map(|(k, v)| (k, Value::Array(v)))
        .collect();
    let mut res = call.json(json!({
        "sis_publish_overall_status": overall,
        "sis_publish_statuses": statuses_map,
    }));
    apply_cache_buster(&mut res, xhr);
    Ok(res)
}

use crate::rescue::DOUBLE_RENDER;

/// `POST /courses/:course_id/limit_user_grading/:id` (`courses#limit_user`).
pub async fn limit_user(
    State(app): State<AppState>,
    Path((course_id, user_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    let (parts, body) = req.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 1 << 20).await else {
        return axum::http::StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let facts = crate::rescue::RequestFacts::with_body(&parts, &bytes);
    let parts_clone = parts.clone();
    let req = Request::from_parts(parts, axum::body::Body::from(bytes));
    api::serve_json(app, req, move |call| {
        limit_user_action(call, course_id, user_id, xhr, wants_json, parts_clone, facts)
    })
    .await
}

async fn limit_user_action(
    call: Call,
    raw_course: String,
    raw_user: String,
    xhr: bool,
    wants_json: bool,
    parts: axum::http::request::Parts,
    facts: crate::rescue::RequestFacts,
) -> Outcome {
    let Some(me) = call.ctx.user_id() else {
        return crate::routes::courses::web_require_user(&call, wants_json);
    };
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(_) => return Err(Fallback::NOT_FOUND),
    };
    // `@context.users.find(params[:id])`
    let Some(uid) = crate::api::find::find_id(&raw_user)? else {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", course.id, None)));
    };
    let pool = call.ctx.app.db.default_pool();
    if !cdb::course_has_user_enrollment(pool, course.id, uid).await? {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", course.id, None)));
    }
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course.id)],
                Some(UserId(me)),
                "allow_course_admin_actions",
            )
        })
        .await?;
    if !allowed {
        // the `else` branch's second `authorized_action` renders again:
        // `DoubleRenderError`, reported after the first refusal goes out
        let act = crate::rescue::Action {
            controller: "courses",
            action: "limit_user",
            path_params: &[("course_id", raw_course.as_str()), ("id", raw_user.as_str())],
            format_json: false,
            context: Some(("Course", course.id)),
        };
        let raised = crate::rescue::Raised {
            class: "AbstractController::DoubleRenderError",
            message: DOUBLE_RENDER,
        };
        if wants_json {
            let mut res = call.error(ApiError::Unauthorized);
            res.headers_mut().remove(axum::http::header::WWW_AUTHENTICATE);
            crate::rescue::log_only(&call.ctx, &facts, &act, &raised).await?;
            return Ok(res);
        }
        let params = call.params;
        let mut req = Req::from_parts(call.ctx, &parts);
        req.params = params;
        req.ctx.localized = true;
        let shell = Shell::load(&req).await?;
        let cs = CourseShell::load(&req, &shell, course.id, &[]).await?;
        let opts = crate::routes::discussions::pages::CourseUnauthOpts {
            js_env_from_view: true,
            ..Default::default()
        };
        let mut res = crate::routes::discussions::pages::render_course_unauthorized(
            &req,
            &shell,
            cs,
            &parts.headers,
            opts,
        )
        .await?;
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        res.headers_mut().remove(header::PRAGMA);
        crate::rescue::log_only(&req.ctx, &facts, &act, &raised).await?;
        return Ok(res);
    }
    let limited = call.params.get("limit") == Some("1");
    cdb::set_user_enrollments_section_limit(pool, course.id, uid, limited, call.ctx.clock.now_naive()).await?;
    let mut res = call.json(json!({ "limited": limited }));
    apply_cache_buster(&mut res, xhr);
    Ok(res)
}

/// `GET /courses/:course_id/offline_web_exports` (`courses#offline_web_exports`).
pub async fn offline_web_exports(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| offline_web_exports_page(r, course_id, headers)).await
}

pub(super) async fn account_offline_web_export_enabled(
    pool: &canvas_db::PgPool,
    account_id: i64,
) -> Result<bool, Fallback> {
    let chain = canvas_db::files_store::account_chain(pool, account_id).await?;
    let mut found = false;
    for acc in chain.iter().rev() {
        let s = canvas_policy::facts::Settings::parse(acc.settings.as_deref());
        if let Some((val, locked)) = s.inheritable("enable_offline_web_export") {
            if locked {
                return Ok(val);
            }
            found = val;
        }
    }
    Ok(found)
}

/// `WebZipExportHelper#course_allow_web_export_download?`'s two halves:
/// `@context.account.enable_offline_web_export?` and the course's own
/// setting, which defaults to the account's.
pub(crate) async fn offline_web_export_enabled(
    pool: &canvas_db::PgPool,
    course_id: i64,
    account_id: i64,
) -> Result<(bool, bool), Fallback> {
    let acct_enabled = account_offline_web_export_enabled(pool, account_id).await?;
    let course_full = cdb::course_by_id(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let cset = canvas_policy::facts::Settings::parse(course_full.settings.as_deref());
    let course_enabled = if cset.get("enable_offline_web_export").is_some() {
        cset.truthy("enable_offline_web_export")
    } else {
        acct_enabled
    };
    Ok((acct_enabled, course_enabled))
}

async fn offline_web_exports_page(req: Req, raw_course: String, headers: HeaderMap) -> Result<Response, Fallback> {
    // require_user (a logged-out viewer falls back here), then require_context
    let shell = Shell::load(&req).await?;
    let cid = match super::page_course_id(&req, &raw_course, &headers, None).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let ctx = CourseShell::load(&req, &shell, cid, &["participate_as_student", "read_as_admin"]).await?;
    let pool = req.ctx.app.db.default_pool();
    let (acct_enabled, course_enabled) = offline_web_export_enabled(pool, cid, ctx.course.account_id).await?;
    let allow_user = ctx.can("participate_as_student") || ctx.can("read_as_admin");
    if !(acct_enabled && course_enabled && allow_user) {
        return super::fuc_tail::render_404_message(&req, &shell, ctx, &headers).await;
    }
    let title = "Exported Package History";
    let page = ctx.page(Page {
        title: Some(title.into()),
        js_bundles: vec!["webzip_export"],
        css_bundles: vec!["webzip_export"],
        crumbs: vec![Crumb::text(title)],
        instui_topnav: true,
        js_env_from_view: true,
        content: r#"<div id="course-webzip-export-app"></div>"#.into(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

/// `GET /courses/:course_id/youtube_migration` (`courses#youtube_migration`).
pub async fn youtube_migration_page_handler(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| youtube_migration_page(r, course_id, headers)).await
}

async fn course_flag_enabled(
    pool: &canvas_db::PgPool,
    flags: &canvas_flags::Registry,
    domain_root_id: i64,
    test_mode: bool,
    course_id: i64,
    name: &str,
) -> Result<bool, Fallback> {
    let site_admin_id = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let fenv = canvas_flags::Env {
        pool,
        registry: flags,
        site_admin_id,
        domain_root_account_id: Some(domain_root_id),
        local: test_mode,
    };
    let target = canvas_flags::Target::load(&fenv, canvas_db::feature_flags::ContextRef::Course(course_id))
        .await
        .map_err(crate::routes::courses::flag_error)?
        .ok_or_else(|| Fallback::after_write("feature flag target missing"))?;
    fenv.feature_enabled(&target, name)
        .await
        .map_err(crate::routes::courses::flag_error)
}

async fn youtube_migration_page(req: Req, raw_course: String, headers: HeaderMap) -> Result<Response, Fallback> {
    // require_user (a logged-out viewer falls back here), then get_context
    let shell = Shell::load(&req).await?;
    let cid = match super::page_course_id(&req, &raw_course, &headers, None).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let ctx = CourseShell::load(
        &req,
        &shell,
        cid,
        &[
            "manage_course_content_add",
            "manage_course_content_edit",
            "manage_course_content_delete",
        ],
    )
    .await?;
    if !course_flag_enabled(
        req.ctx.app.db.default_pool(),
        &req.ctx.app.flags,
        shell.root.id,
        req.ctx.app.test_mode,
        cid,
        "youtube_migration",
    )
    .await?
    {
        return super::fuc_tail::render_404_message(&req, &shell, ctx, &headers).await;
    }
    let allowed = ctx.can("manage_course_content_add")
        || ctx.can("manage_course_content_edit")
        || ctx.can("manage_course_content_delete");
    if !allowed {
        return Err(match req.ctx.login { None => Fallback::LOGIN_REQUIRED, Some(_) => Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", cid, None)) });
    }
    let mut env = Map::new();
    env.insert("COURSE_ID".into(), json!(cid.to_string()));
    let page = ctx.page(Page {
        js_bundles: vec!["youtube_migration"],
        env,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

/// `GET /api/v1/courses/:course_id/youtube_migration/scan` (`courses#youtube_migration_scan`).
pub async fn youtube_migration_scan(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        youtube_migration_scan_action(call, course_id, lang)
    })
    .await
}

pub(super) async fn check_youtube_migration_api(
    call: &Call,
    raw_course: &str,
    lang: Option<&str>,
) -> Result<Result<i64, Response>, Fallback> {
    english(call, lang).await?;
    if let Some(res) = require_user(call)? {
        return Ok(Err(res));
    }
    let course = match find_course_full(call, raw_course, true).await? {
        Ok(c) => c,
        Err(res) => return Ok(Err(res)),
    };
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    let enabled = course_flag_enabled(
        call.ctx.app.db.default_pool(),
        &call.ctx.app.flags,
        call.ctx.domain_root_account.id,
        call.ctx.app.test_mode,
        course.id,
        "youtube_migration",
    )
    .await?;
    if !enabled {
        return Ok(Err(call.error(ApiError::Json(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "errors": [{ "message": "An error occurred.", "error_code": "internal_server_error" }] }),
        ))));
    }
    let allowed = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            p.grants(c, Some(UserId(me)), "manage_course_content_add")
                || p.grants(c, Some(UserId(me)), "manage_course_content_edit")
                || p.grants(c, Some(UserId(me)), "manage_course_content_delete")
        })
        .await?;
    if !allowed {
        return Ok(Err(super::unauthorized(call)));
    }
    Ok(Ok(course.id))
}

async fn youtube_migration_scan_action(
    call: Call,
    raw_course: String,
    lang: Option<String>,
) -> Outcome {
    let course_id = match check_youtube_migration_api(&call, &raw_course, lang.as_deref()).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(prog) = cdb::last_youtube_migration_scan_progress(pool, course_id).await? else {
        return Ok(call.json(json!({
            "id": null,
            "workflow_state": null,
            "resources": [],
            "total_count": 0,
            "page": 1,
            "per_page": 25,
            "total_pages": 0,
        })));
    };
    let page = call.params.get("page").map(crate::api::paginate::ruby_to_i).unwrap_or(1).max(1);
    let per_page = call.params.get("per_page").map(crate::api::paginate::ruby_to_i).unwrap_or(25).clamp(1, 100);
    let (all_resources, total_count): (Vec<Value>, i64) = match prog.results.as_deref().filter(|s| !s.trim().is_empty()) {
        None => (vec![], 0),
        Some(raw) => {
            let doc = crate::api::raised::yaml(raw)?;
            let res = match doc.get("resources") {
                Some(canvas_core::yaml::Value::Hash(entries) | canvas_core::yaml::Value::HashWithIndifferentAccess(entries)) => {
                    entries.iter().map(|(_, v)| super::settings::yaml_to_json(Some(v))).collect()
                }
                _ => vec![],
            };
            let tc = match doc.get("total_count") {
                Some(canvas_core::yaml::Value::Int(n)) => *n,
                Some(canvas_core::yaml::Value::Str(s)) => crate::api::paginate::ruby_to_i(s),
                _ => 0,
            };
            (res, tc)
        }
    };
    let len = all_resources.len() as i64;
    let total_pages = if len == 0 { 0 } else { (len + per_page - 1) / per_page };
    let start = ((page - 1).saturating_mul(per_page)) as usize;
    let end = start.saturating_add(per_page as usize).min(all_resources.len());
    let paginated = if start < all_resources.len() {
        all_resources[start..end].to_vec()
    } else {
        vec![]
    };
    Ok(call.json(json!({
        "id": prog.id,
        "workflow_state": prog.workflow_state,
        "resources": paginated,
        "total_count": total_count,
        "page": page,
        "per_page": per_page,
        "total_pages": total_pages,
    })))
}

/// `GET /api/v1/courses/:course_id/youtube_migration/conversion_status`
pub async fn youtube_migration_conversion_status(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        youtube_migration_conversion_status_action(call, course_id, lang)
    })
    .await
}

async fn youtube_migration_conversion_status_action(
    call: Call,
    raw_course: String,
    lang: Option<String>,
) -> Outcome {
    let course_id = match check_youtube_migration_api(&call, &raw_course, lang.as_deref()).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let rt = call.params.get("resource_type").filter(|s| !s.is_empty());
    let rid = call.params.get("resource_id").filter(|s| !s.is_empty());
    let (Some(rt), Some(rid)) = (rt, rid) else {
        return Ok(call.json(json!({ "conversions": [] })));
    };
    let key = format!("{rt}|{rid}");
    let pool = call.ctx.app.db.default_pool();
    let rows = cdb::pending_youtube_convert_progresses(pool, course_id, &key).await?;
    let mut list: Vec<Value> = Vec::with_capacity(rows.len());
    for r in rows {
        let original_embed = match r.results.as_deref().filter(|s| !s.trim().is_empty()) {
            None => Value::Null,
            Some(raw) => {
                let doc = crate::api::raised::yaml(raw)?;
                super::settings::yaml_to_json(doc.get("original_embed"))
            }
        };
        list.push(json!({
            "id": r.id,
            "workflow_state": r.workflow_state,
            "original_embed": original_embed,
        }));
    }
    Ok(call.json(json!({ "conversions": list })))
}
