//! Extended `ConferencesController` actions: `recording_ready` (course + group),
//! `settings`, `recording`, `delete_recording`, `destroy`, `update`, and `close`
//! (course + group, BBB + Wimba, GET + POST).

pub use canvas_web_core::routes::groups_collab::conf_extra::*;
use crate::page::error_pages::ErrorAt;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use canvas_db::conference_extra_rows::{self as edb, ConferenceFullRow};
use canvas_db::groups_collab_store as gdb;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::UserId;
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::bbb::{self, Bbb};
use super::collab_conf_html::{bbb_user_settings_json_pub, yaml_get_bool_pub, yaml_get_str_pub};
use super::{ContextObj, Outcome, api_prologue, find_course, find_group, local_id, viewer_id};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::page::{self, CourseShell, GroupShell, Req, Shell};
use crate::routes::courses::{Perm, accept_language, unauthorized};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CtxKind {
    Course,
    Group,
}

impl CtxKind {
    pub(super) fn type_name(self) -> &'static str {
        match self {
            CtxKind::Course => "Course",
            CtxKind::Group => "Group",
        }
    }
    pub(super) fn path(self, id: i64) -> String {
        match self {
            CtxKind::Course => format!("/courses/{id}"),
            CtxKind::Group => format!("/groups/{id}"),
        }
    }
}

fn wants_json(req: &Request) -> bool {
    let p = req.uri().path();
    p.ends_with(".json")
        || p.starts_with("/api/")
        || req
            .headers()
            .get(axum::http::header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|a| a.contains("application/json"))
}

struct Rights {
    read: bool,
    create_conferences: bool,
    content_add: bool,
    content_edit: bool,
    content_delete: bool,
    manage_calendar: bool,
}

async fn load_rights(call: &Call, kind: CtxKind, raw: &str) -> Result<Result<(i64, i64, Rights), Response>, Fallback> {
    let me = viewer_id(call).expect("require_user");
    let names = [
        "read",
        "create_conferences",
        "manage_course_content_add",
        "manage_course_content_edit",
        "manage_course_content_delete",
        "manage_calendar",
    ];
    match kind {
        CtxKind::Course => {
            let course = match find_course(call, raw).await? {
                Ok(c) => c,
                Err(res) => return Ok(Err(res)),
            };
            let ctx = ContextObj::Course(course.clone());
            let mut perm = Perm::load(call, &ctx.scope(Some(me))).await?;
            let r = perm.ask(|p| names.map(|n| ctx.grants(p, Some(UserId(me)), n))).await?;
            Ok(Ok((course.id, course.root_account_id, to_rights(r))))
        }
        CtxKind::Group => {
            let group = match find_group(call, raw).await? {
                Ok(g) => g,
                Err(res) => return Ok(Err(res)),
            };
            let scope = GroupScope { users: vec![UserId(me)], groups: vec![group.id], ..Default::default() };
            let mut perm = Perm::load(call, &scope).await?;
            let r = perm
                .ask(|p| {
                    let pg = &p.facts.group_facts.groups[&group.id];
                    names.map(|n| p.grants(pg, Some(UserId(me)), n))
                })
                .await?;
            Ok(Ok((group.id, group.root_account_id, to_rights(r))))
        }
    }
}

fn to_rights(r: [bool; 6]) -> Rights {
    Rights {
        read: r[0],
        create_conferences: r[1],
        content_add: r[2],
        content_edit: r[3],
        content_delete: r[4],
        manage_calendar: r[5],
    }
}

/// `require_config` and `reject_student_view_student` for conference actions.
pub(super) async fn check_conf_config(call: &Call, json: bool, kind: CtxKind, ctx_id: i64) -> Result<Result<Vec<String>, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let plugins: Vec<String> = gdb::enabled_conference_plugins(pool, &call.ctx.app.encryption_keys)
        .await?
        .into_iter()
        .map(|p| p.name)
        .collect();
    if plugins.is_empty() && !super::before::conference_tool_configured(&call.ctx, kind.type_name(), ctx_id).await? {
        let path = match kind {
            CtxKind::Course => format!("/courses/{ctx_id}"),
            CtxKind::Group => format!("/groups/{ctx_id}"),
        };
        return super::before::conferences_not_configured(call, &path).await.map(Err);
    }
    if let Some(me) = viewer_id(call) {
        if gdb::user_has_student_view_enrollment(pool, me).await? {
            if !json {
                return Err(Fallback::unauthorized_at(ErrorAt {
                    reject_student_view: true,
                    ..ErrorAt::new(kind.type_name(), ctx_id, Some("conferences"))
                }));
            }
            return Ok(Err(crate::routes::modules::web_unauthorized(call, true)?));
        }
    }
    Ok(Ok(plugins))
}

/// `active?` on an object that may already hold `@conference_active`: the
/// dates decide first, then the remembered status, then a new check.
async fn active_memoized(ctx: &crate::ctx::Ctx, c: &ConferenceFullRow, memo: &mut Option<bool>) -> Result<bool, Fallback> {
    if let Some(a) = active_by_dates(ctx.clock.now_naive(), c.start_at, c.end_at, c.ended_at).or(*memo) {
        return Ok(a);
    }
    let a = active_for_policy(ctx, c).await?;
    *memo = Some(a);
    Ok(a)
}

/// `BigBlueButtonConference#end_meeting`.
async fn bbb_end_meeting(
    ctx: &crate::ctx::Ctx,
    c: &ConferenceFullRow,
) -> Result<(), Fallback> {
    if c.kind.as_deref() != Some("BigBlueButtonConference") {
        return Ok(());
    }
    let Some(ref key) = c.conference_key else { return Ok(()) };
    let pw = yaml_get_str_pub(c.settings.as_deref(), "admin_key").unwrap_or_default();
    let bbb = Bbb::load(ctx).await?;
    let fb = bbb.uses_fallback(c.settings.as_deref());
    let _ = bbb.request(ctx.app.db.default_pool(), ctx.app.test_mode, "end", &[("meetingID", key), ("password", &pw)], fb).await?;
    Ok(())
}

/// `fetch_recordings` for one loaded conference: none unless it's a
/// BigBlueButton conference with a key and `settings[:record]`.
async fn fetch_bbb_recordings(
    ctx: &crate::ctx::Ctx,
    c: &ConferenceFullRow,
) -> Result<Vec<Value>, Fallback> {
    if c.kind.as_deref() != Some("BigBlueButtonConference") {
        return Ok(vec![]);
    }
    let Some(ref key) = c.conference_key else { return Ok(vec![]) };
    if !yaml_get_bool_pub(c.settings.as_deref(), "record") {
        return Ok(vec![]);
    }
    let recorded = bbb::Recorded { id: c.id, key, settings: c.settings.as_deref() };
    Bbb::load(ctx).await?.fetch_recordings(ctx.app.db.default_pool(), ctx.app.test_mode, &recorded).await
}

// ===========================================================================
// 1. recording_ready (Course + Group)
// ===========================================================================

pub async fn course_recording_ready(
    State(app): State<AppState>,
    Path((course_id, conf_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    serve_recording_ready(app, req, CtxKind::Course, course_id, conf_id).await
}

pub async fn group_recording_ready(
    State(app): State<AppState>,
    Path((group_id, conf_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    serve_recording_ready(app, req, CtxKind::Group, group_id, conf_id).await
}

async fn serve_recording_ready(
    app: AppState,
    req: Request,
    kind: CtxKind,
    raw_ctx: String,
    raw_conf: String,
) -> Response {
    let (mut parts, body) = req.into_parts();
    let bytes = axum::body::to_bytes(body, 2 * 1024 * 1024).await.unwrap_or_default();
    let facts = crate::rescue::RequestFacts::with_body(&parts, &bytes);
    parts.headers.remove(axum::http::header::AUTHORIZATION);
    parts.headers.remove("x-canvas-test-pseudonym");
    let req = Request::from_parts(parts, axum::body::Body::from(bytes));
    api::serve(app, req, move |mut call| async move {
        call.ctx.login = None;
        let pool = call.ctx.app.db.default_pool();
        let ctx_id = match kind {
            CtxKind::Course => match find_course(&call, &raw_ctx).await? {
                Ok(c) => c.id,
                Err(res) => return Ok(res),
            },
            CtxKind::Group => match find_group(&call, &raw_ctx).await? {
                Ok(g) => g.id,
                Err(res) => return Ok(res),
            },
        };
        let plugins = match check_conf_config(&call, true, kind, ctx_id).await? {
            Ok(p) => p,
            Err(res) => return Ok(res),
        };
        let conf_id = local_id(&raw_conf)?;
        let Some(conf) = edb::find_conference_full(pool, kind.type_name(), ctx_id, conf_id).await? else {
            return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new(kind.type_name(), ctx_id, Some("conferences"))));
        };
        // `@conference.config[:secret_dec]`: only BigBlueButton's config has a
        // secret; a type with no config raises
        let has_config = match conf.kind.as_deref() {
            Some("BigBlueButtonConference") => plugins.iter().any(|p| p == "big_blue_button"),
            Some("WimbaConference") => plugins.iter().any(|p| p == "wimba"),
            Some("LtiConference") => super::before::conference_tool_configured(&call.ctx, kind.type_name(), ctx_id).await?,
            _ => false,
        };
        if !has_config {
            let path_key = if kind == CtxKind::Course { "course_id" } else { "group_id" };
            let act = crate::rescue::Action {
                controller: "conferences",
                action: "recording_ready",
                path_params: &[(path_key, &raw_ctx), ("conference_id", &raw_conf)],
                format_json: true,
                context: Some((kind.type_name(), ctx_id)),
            };
            let raised = crate::rescue::Raised { class: "NoMethodError", message: "undefined method '[]' for nil" };
            return crate::rescue::api_error(&call, &facts, &act, &raised).await;
        }
        let secret = match conf.kind.as_deref() {
            Some("BigBlueButtonConference") => Bbb::load(&call.ctx).await?.secret(false).map(str::to_string),
            _ => None,
        };
        // `decode_jwt(token, [secret])` adds the JWT keys; a nil secret never verifies
        let keys: Vec<String> = secret.into_iter().chain(crate::security_yml::jwt_encryption_keys()?.iter().cloned()).collect();
        let signed = call.params.get("signed_parameters").unwrap_or("");
        let now_ts = call.ctx.clock.now_naive().and_utc().timestamp();
        let Some(claims) = crate::file_store::decode_jwt(signed, &keys, now_ts) else {
            return Ok(call.error(ApiError::Json(
                StatusCode::UNAUTHORIZED,
                json!({ "status": "unauthorized", "errors": [{ "message": "JWT signature invalid" }] }),
            )));
        };
        let meeting_id = claims.get("meeting_id").and_then(|v| v.as_str());
        if meeting_id.is_some() && meeting_id == conf.conference_key.as_deref() {
            let recording_notif = if conf.recording_ready != Some(true)
                && gdb::notification_exists(pool, "Web Conference Recording Ready").await?
            {
                if let Some(uid) = conf.user_id {
                    crate::notifications::plan(
                        pool,
                        "Web Conference Recording Ready",
                        &[uid],
                        conf.root_account_id,
                    )
                    .await?
                } else {
                    None
                }
            } else {
                None
            };
            let now = call.ctx.clock.now_naive();
            edb::mark_recording_ready(pool, conf.id, kind.type_name(), ctx_id, now).await?;
            if let Some((n, plan)) = recording_notif {
                let table = if kind.type_name() == "Group" { "groups" } else { "courses" };
                let ctx_name = canvas_db::notify_store::names(pool, table, &[ctx_id])
                    .await?
                    .pop()
                    .unwrap_or_default();
                let base = crate::notifications::base_url(&call.ctx);
                let r = crate::notifications_w21::web_conference_recording_ready(
                        &base,
                        kind.type_name(),
                        ctx_id,
                        &ctx_name,
                        conf.title.as_deref().unwrap_or(""),
                    );
                crate::notifications::conference_notice(pool, &n, &plan, conf.id, conf.root_account_id, r, conf.title.as_deref().unwrap_or(""), now, ("Etc/UTC", now)).await?;
            }
            let mut res = (StatusCode::ACCEPTED, "[]").into_response();
            res.headers_mut().insert(
                axum::http::header::CONTENT_TYPE,
                axum::http::HeaderValue::from_static("application/json; charset=utf-8"),
            );
            res.headers_mut().insert(
                axum::http::header::CACHE_CONTROL,
                axum::http::HeaderValue::from_static("no-cache"),
            );
            Ok(res)
        } else {
            Ok(call.error(ApiError::Json(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "status": "unprocessable entity", "errors": [{ "message": "Signed meeting id invalid" }] }),
            )))
        }
    })
    .await
}

// ===========================================================================
// 2. settings (Course + Group)
// ===========================================================================

pub async fn course_settings(
    State(app): State<AppState>,
    Path((course_id, conf_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| settings_action(req, CtxKind::Course, course_id, conf_id, headers)).await
}

pub async fn group_settings(
    State(app): State<AppState>,
    Path((group_id, conf_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| settings_action(req, CtxKind::Group, group_id, conf_id, headers)).await
}

async fn settings_action(
    req: Req,
    kind: CtxKind,
    raw_ctx: String,
    raw_conf: String,
    headers: HeaderMap,
) -> Result<Response, Fallback> {
    let before_kind = match kind {
        CtxKind::Course => super::before::Kind::Course,
        CtxKind::Group => super::before::Kind::Group,
    };
    let ctx_id = match super::before::page_context(&req, before_kind, &raw_ctx, &headers).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let shell = Shell::load(&req).await?;
    if let Some(res) = super::before::conferences_require_config(&req, &headers, &shell.locale, kind.type_name(), ctx_id).await? {
        return Ok(res);
    }
    let pool = req.ctx.app.db.default_pool();
    let extra = &["read", "create_conferences", "manage_course_content_edit"];
    let (can_create, can_edit, unauth_page) = match kind {
        CtxKind::Course => {
            let ctx = CourseShell::load(&req, &shell, ctx_id, extra).await?;
            let cc = ctx.can("create_conferences");
            let ce = ctx.can("manage_course_content_edit");
            let public = None;
            (cc, ce, (public, Box::new(move |p| ctx.page(p)) as Box<dyn FnOnce(page::Page) -> page::Page + Send>))
        }
        CtxKind::Group => {
            let ctx = GroupShell::load(&req, &shell, ctx_id, extra).await?;
            let cc = ctx.can("create_conferences");
            let ce = ctx.can("manage_course_content_edit");
            let public = ctx.group.is_public.unwrap_or(false).then(|| ctx.group.name.clone().unwrap_or_default());
            (cc, ce, (public, Box::new(move |p| ctx.page(p)) as Box<dyn FnOnce(page::Page) -> page::Page + Send>))
        }
    };
    if shell.fake_student() {
        if !req.html_format {
            return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new(kind.type_name(), ctx_id, Some("conferences"))));
        }
        return super::pages::reject_student_view_in(&req, &shell, &headers, unauth_page.1, Some("conferences")).await;
    }
    let conf = match super::before::find_id(&raw_conf)? {
        Some(id) => edb::find_conference_full(pool, kind.type_name(), ctx_id, id).await?,
        None => None,
    };
    let Some(conf) = conf else {
        return super::before::context_not_found(&req, &shell, &headers, unauth_page.1, Some("conferences")).await;
    };
    let finished = conf.started_at.is_some() && !active_for_policy(&req.ctx, &conf).await?;
    if !(can_create && can_edit && !finished) {
        if !req.html_format {
            return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new(kind.type_name(), ctx_id, Some("conferences"))));
        }
        return super::pages::render_unauthorized_page(
            &req,
            &shell,
            &headers,
            unauth_page.1,
            unauth_page.0.as_deref(),
            Some("conferences"),
            false,
        )
        .await;
    }
    // `has_advanced_settings?`: only Wimba answers `admin_settings_url`
    if conf.kind.as_deref() == Some("WimbaConference") {
        // `active?` may have saved new dates
        let conf = edb::find_conference_full(pool, kind.type_name(), ctx_id, conf.id).await?.ok_or(Fallback::AFTER_WRITE)?;
        // the Page Error the nil redirect raises keeps the controller's tab
        crate::after_write::note_error_at(crate::page::error_pages::ErrorAt {
            ctx: Some((kind.type_name(), ctx_id)),
            tab: Some("conferences"),
            ..Default::default()
        });
        return wimba_admin_settings_redirect(&req, &shell, &conf).await;
    }
    let target = format!("{}{}/conferences/{}", shell.base_url, kind.path(ctx_id), conf.id);
    super::before::flash_redirect(&req, &headers, &target, "error", "The conference does not have an advanced settings page")
}

/// `redirect_to @conference.admin_settings_url(@current_user)` for Wimba:
/// create the room (saving its key) and touch the conference, make the user
/// its admin, then send them to the room's settings with an auth token.
/// Rails raises on redirecting to the nil a failed call returns.
async fn wimba_admin_settings_redirect(req: &Req, shell: &Shell, conf: &ConferenceFullRow) -> Result<Response, Fallback> {
    use super::wimba::{Wimba, WimbaUser, wimba_id};
    let nil_redirect = || Fallback::raised("ActionController::ActionControllerError", "Cannot redirect to nil!".into());
    let nil_redirect_after_write = || Fallback::after_write(crate::after_write::RubyError {
        class: "ActionController::ActionControllerError",
        message: "Cannot redirect to nil!".into(),
    });
    let pool = req.ctx.app.db.default_pool();
    let test_mode = req.ctx.app.test_mode;
    let now = req.ctx.clock.now_naive();
    let wimba = Wimba::load(&req.ctx).await?;
    let room = wimba_id(&super::wimba::conference_uuid(pool, conf.id).await?);
    let user = WimbaUser::load(pool, &shell.user).await?;
    // `initiate_conference`
    if conf.conference_key.is_none() {
        let title: String = conf.title.as_deref().unwrap_or_default().chars().take(50).collect();
        let opts = [("target", room.as_str()), ("longname", &title), ("preview", "0"), ("auto_open_new_archives", "1")];
        if wimba.send_request(pool, test_mode, "createClass", &opts).await?.is_none() {
            return Err(nil_redirect());
        }
        let mut c = super::conf_join::Conf::from_ref(&conf.into())?;
        c.set_conference_key(conf.uuid.clone().unwrap_or_default());
        let mut tx = canvas_db::shards::begin_translated(pool, conf.id).await?;
        c.save(&mut tx, &conf.context_type, conf.context_id, now).await?;
        tx.commit().await?;
    }
    // `touch`
    canvas_db::conference_join_rows::touch_conference(pool, conf.id, now).await.map_err(Fallback::after_write)?;
    let after = |r: Result<bool, Fallback>| r.map_err(Fallback::after_write);
    if !after(wimba.add_user_to_conference(pool, test_mode, &room, &user, "ClassAdmin").await)? {
        return Err(nil_redirect_after_write());
    }
    let token = wimba.auth_token(pool, test_mode, &user).await.map_err(Fallback::after_write)?;
    let Some(token) = token else { return Err(nil_redirect_after_write()) };
    let url = format!(
        "http://{}/admin/class/create_manage_frameset.html.epl?hzA={}&class_id={}",
        wimba.server(),
        crate::api::params::cgi_escape(&token),
        crate::api::params::cgi_escape(&room),
    );
    Ok(crate::redirect::found(&url))
}

// ===========================================================================
// 3. recording (GET) & delete_recording (DELETE)
// ===========================================================================

pub async fn course_recording(
    State(app): State<AppState>,
    Path((ctx, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    serve_recording(app, req, CtxKind::Course, ctx, id).await
}

pub async fn group_recording(
    State(app): State<AppState>,
    Path((ctx, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    serve_recording(app, req, CtxKind::Group, ctx, id).await
}

async fn serve_recording(app: AppState, req: Request, kind: CtxKind, ctx: String, id: String) -> Response {
    let json_req = wants_json(&req);
    let lang = accept_language(&req);
    api::serve(app, req, move |call| recording_action(call, kind, ctx, id, lang, json_req)).await
}

async fn recording_action(
    call: Call,
    kind: CtxKind,
    raw_ctx: String,
    raw_id: String,
    lang: Option<String>,
    json_req: bool,
) -> Outcome {
    if !json_req && call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");
    let (ctx_id, _root, r) = match load_rights(&call, kind, &raw_ctx).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    if let Err(res) = check_conf_config(&call, json_req, kind, ctx_id).await? {
        return Ok(res);
    }
    let conf_id = local_id(&raw_id)?;
    let Some(conf) = edb::find_conference_full(pool, kind.type_name(), ctx_id, conf_id).await? else {
        return Err(Fallback::not_found_at(ErrorAt::new(kind.type_name(), ctx_id, Some("conferences"))));
    };
    let is_part = gdb::is_conference_participant(pool, conf.id, me).await?;
    let can_read = (is_part && r.read)
        || (r.create_conferences && (r.content_add || r.content_edit || r.content_delete));
    if !can_read {
        if !json_req {
            return Err(Fallback::unauthorized_at(ErrorAt::new(kind.type_name(), ctx_id, Some("conferences"))));
        }
        return Ok(unauthorized(&call));
    }
    let body = if let Some(rec_id) = call.params.get("recording_id") {
        // `recording(recording_id)`: the first fetched one with that id
        let mut found = None;
        for r in fetch_bbb_recordings(&call.ctx, &conf).await? {
            if bbb::recording_get(&r, "recordID")?.and_then(Value::as_str) == Some(rec_id) {
                found = Some(r);
                break;
            }
        }
        match found {
            Some(r) => bbb::recording_formats(&r)?,
            None => json!({}),
        }
    } else {
        json!({})
    };
    if json_req {
        Ok(call.json(body))
    } else {
        Ok(crate::redirect::found(&format!("{}{}/conferences", call.origin, kind.path(ctx_id))))
    }
}

pub async fn course_delete_recording(
    State(app): State<AppState>,
    Path((ctx, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    serve_delete_recording(app, req, CtxKind::Course, ctx, id).await
}

pub async fn group_delete_recording(
    State(app): State<AppState>,
    Path((ctx, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    serve_delete_recording(app, req, CtxKind::Group, ctx, id).await
}

async fn serve_delete_recording(app: AppState, req: Request, kind: CtxKind, ctx: String, id: String) -> Response {
    let json_req = wants_json(&req);
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| delete_recording_action(call, kind, ctx, id, lang, json_req)).await
}

async fn delete_recording_action(
    call: Call,
    kind: CtxKind,
    raw_ctx: String,
    raw_id: String,
    lang: Option<String>,
    json_req: bool,
) -> Outcome {
    if !json_req && call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let (ctx_id, _root, r) = match load_rights(&call, kind, &raw_ctx).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    if let Err(res) = check_conf_config(&call, json_req, kind, ctx_id).await? {
        return Ok(res);
    }
    let conf_id = local_id(&raw_id)?;
    let Some(conf) = edb::find_conference_full(pool, kind.type_name(), ctx_id, conf_id).await? else {
        return Err(Fallback::not_found_at(ErrorAt::new(kind.type_name(), ctx_id, Some("conferences"))));
    };
    if !(r.create_conferences && r.content_delete) {
        if !json_req {
            return Err(Fallback::unauthorized_at(ErrorAt::new(kind.type_name(), ctx_id, Some("conferences"))));
        }
        return Ok(unauthorized(&call));
    }
    let deleted = if conf.kind.as_deref() == Some("BigBlueButtonConference") {
        if let Some(rec_id) = call.params.get("recording_id") {
            let bbb = Bbb::load(&call.ctx).await?;
            let fb = bbb.uses_fallback(conf.settings.as_deref());
            let xml = bbb
                .request(pool, call.ctx.app.test_mode, "deleteRecordings", &[("recordID", rec_id)], fb)
                .await?;
            xml.as_ref()
                .and_then(|r| r.get("deleted"))
                .and_then(|v| v.as_str())
                .is_some_and(|v| v.eq_ignore_ascii_case("true"))
        } else {
            false
        }
    } else {
        false
    };
    if json_req {
        Ok(call.json(json!({ "deleted": deleted })))
    } else {
        Ok(crate::redirect::found(&format!("{}{}/conferences", call.origin, kind.path(ctx_id))))
    }
}

// ===========================================================================
// 4. destroy (DELETE)
// ===========================================================================

pub async fn course_destroy(
    State(app): State<AppState>,
    Path((ctx, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    serve_destroy(app, req, CtxKind::Course, ctx, id).await
}

pub async fn group_destroy(
    State(app): State<AppState>,
    Path((ctx, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    serve_destroy(app, req, CtxKind::Group, ctx, id).await
}

async fn serve_destroy(app: AppState, req: Request, kind: CtxKind, ctx: String, id: String) -> Response {
    let json_req = wants_json(&req);
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| destroy_action(call, kind, ctx, id, lang, json_req)).await
}

async fn destroy_action(
    call: Call,
    kind: CtxKind,
    raw_ctx: String,
    raw_id: String,
    lang: Option<String>,
    json_req: bool,
) -> Outcome {
    if !json_req && call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let (ctx_id, _root, r) = match load_rights(&call, kind, &raw_ctx).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    if let Err(res) = check_conf_config(&call, json_req, kind, ctx_id).await? {
        return Ok(res);
    }
    let conf_id = local_id(&raw_id)?;
    let Some(conf) = edb::find_conference_full(pool, kind.type_name(), ctx_id, conf_id).await? else {
        return Err(Fallback::not_found_at(ErrorAt::new(kind.type_name(), ctx_id, Some("conferences"))));
    };
    if !(r.create_conferences && r.content_delete) {
        if !json_req {
            return Err(Fallback::unauthorized_at(ErrorAt::new(kind.type_name(), ctx_id, Some("conferences"))));
        }
        return Ok(unauthorized(&call));
    }
    // `after_destroy :end_meeting` & `after_destroy :delete_all_recordings`
    let recs = fetch_bbb_recordings(&call.ctx, &conf).await?;
    edb::destroy_conference(pool, conf.id).await?;
    let _ = bbb_end_meeting(&call.ctx, &conf).await;
    if conf.kind.as_deref() == Some("BigBlueButtonConference") && !recs.is_empty() {
        if let Ok(bbb) = Bbb::load(&call.ctx).await {
            let fb = bbb.uses_fallback(conf.settings.as_deref());
            for rec in &recs {
                if let Some(rid) = bbb::recording_get(rec, "recordID").map_err(Fallback::after_write)?.and_then(Value::as_str) {
                    let _ = bbb
                        .request(pool, call.ctx.app.test_mode, "deleteRecordings", &[("recordID", rid)], fb)
                        .await;
                }
            }
        }
    }
    if json_req {
        let mut destroyed = conf;
        destroyed.has_calendar_event = false;
        let recs_out = bbb::live_recordings(&recs).map_err(Fallback::after_write)?;
        Ok(call.json(conference_as_json_plain(&destroyed, recs_out)))
    } else {
        Ok(crate::redirect::found(&format!("{}{}/conferences", call.origin, kind.path(ctx_id))))
    }
}

/// `WebConference#as_json` with no `permissions:` or `url:` (used by `destroy`).
fn conference_as_json_plain(c: &ConferenceFullRow, recordings: Vec<Value>) -> Value {
    let t = |v: Option<NaiveDateTime>| canvas_serializers::time(v);
    let has_adv = i64::from(c.kind.as_deref() == Some("WimbaConference"));
    let user_settings = if c.kind.as_deref() == Some("BigBlueButtonConference") {
        bbb_user_settings_json_pub(c.settings.as_deref())
    } else {
        json!({})
    };
    let mut m = Map::new();
    m.insert("id".into(), json!(c.id));
    m.insert("title".into(), json!(c.title));
    m.insert("description".into(), json!(c.description));
    m.insert("conference_type".into(), json!(c.conference_type));
    m.insert("duration".into(), json!(c.duration));
    m.insert("started_at".into(), t(c.started_at));
    m.insert("ended_at".into(), t(c.ended_at));
    m.insert("user_ids".into(), json!([]));
    m.insert("context_id".into(), json!(c.context_id));
    m.insert("context_type".into(), json!(c.context_type));
    m.insert("context_code".into(), json!(c.context_code));
    m.insert("start_at".into(), canvas_serializers::time(c.start_at));
    m.insert("end_at".into(), canvas_serializers::time(c.end_at));
    m.insert("has_advanced_settings".into(), json!(has_adv));
    m.insert("invitees_ids".into(), json!([]));
    m.insert("attendees_ids".into(), json!([]));
    m.insert("has_calendar_event".into(), json!(i64::from(c.has_calendar_event)));
    m.insert("long_running".into(), json!(i64::from(c.duration.is_none())));
    m.insert("user_settings".into(), user_settings);
    m.insert("recordings".into(), Value::Array(recordings));
    m.insert("url".into(), Value::Null);
    m.insert("join_url".into(), Value::Null);
    Value::Object(m)
}

// ===========================================================================
// 5. close (Course + Group, GET + POST, BBB + Wimba)
// ===========================================================================

pub async fn course_close(
    State(app): State<AppState>,
    Path((ctx, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    serve_close(app, req, CtxKind::Course, ctx, id).await
}

pub async fn group_close(
    State(app): State<AppState>,
    Path((ctx, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    serve_close(app, req, CtxKind::Group, ctx, id).await
}

async fn serve_close(app: AppState, req: Request, kind: CtxKind, ctx: String, id: String) -> Response {
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    let path = req.uri().path().to_string();
    api::serve_json(app, req, move |call| close_action(call, kind, ctx, id, lang, headers, path)).await
}

async fn close_action(
    call: Call,
    kind: CtxKind,
    raw_ctx: String,
    raw_id: String,
    lang: Option<String>,
    headers: axum::http::HeaderMap,
    path: String,
) -> Outcome {
    if let Some(res) = crate::routes::users::become_user_redirect(&call, &headers, &path).await? {
        return Ok(res);
    }
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");
    let (ctx_id, _root, r) = match load_rights(&call, kind, &raw_ctx).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    if let Err(res) = check_conf_config(&call, crate::routes::modules::wants_json(crate::api::format::negotiated_accept(&headers)), kind, ctx_id).await? {
        return Ok(res);
    }
    let conf_id = local_id(&raw_id)?;
    let Some(conf) = edb::find_conference_full(pool, kind.type_name(), ctx_id, conf_id).await? else {
        return Err(Fallback::not_found_at(ErrorAt::new(kind.type_name(), ctx_id, Some("conferences"))));
    };
    let can_close = r.create_conferences && (conf.user_id == Some(me) || r.content_delete);
    if !can_close {
        return Ok(unauthorized(&call));
    }
    let now = call.ctx.clock.now_naive();
    let active = active_for_policy(&call.ctx, &conf).await?;
    // `active?` remembers a status it asked the plugin for
    let memo = active_by_dates(now, conf.start_at, conf.end_at, conf.ended_at).is_none().then_some(active);
    // and may have saved new dates
    let conf = edb::find_conference_full(pool, kind.type_name(), ctx_id, conf.id).await?.ok_or(Fallback::AFTER_WRITE)?;
    if !active {
        return Ok(call.json(json!({ "message": "conference is not active", "status": "bad_request" })));
    }
    // `BigBlueButtonConference#close` calls `end_meeting` then `super` (`ended_at = Time.now; save`)
    let _ = bbb_end_meeting(&call.ctx, &conf).await;
    let merged_settings = if conf.kind.as_deref() == Some("BigBlueButtonConference") {
        Some(super::conf_writes::merge_bbb_settings_yaml(conf.settings.as_deref(), None)?)
    } else {
        None
    };
    edb::close_conference_ctx(pool, conf.id, kind.type_name(), ctx_id, merged_settings.as_deref(), now).await?;

    let mut closed = conf;
    closed.ended_at = Some(now);
    closed.start_at = closed.start_at.or(closed.started_at.map(Into::into));
    closed.end_at = closed.end_at.or(Some(now.into()));
    if let Some(s) = merged_settings {
        closed.settings = Some(s);
    }
    let recs = fetch_bbb_recordings(&call.ctx, &closed).await.map_err(Fallback::after_write)?;
    let recs_out = bbb::live_recordings(&recs).map_err(Fallback::after_write)?;
    let body = conference_with_perms_json(&call, kind, ctx_id, &r, &closed, recs_out, memo).await.map_err(Fallback::after_write)?;
    Ok(call.json(body))
}

// ===========================================================================
// 6. update (PUT / PATCH, Course + Group)
// ===========================================================================

pub async fn course_update(
    State(app): State<AppState>,
    Path((ctx, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    serve_update(app, req, CtxKind::Course, ctx, id).await
}

pub async fn group_update(
    State(app): State<AppState>,
    Path((ctx, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    serve_update(app, req, CtxKind::Group, ctx, id).await
}

async fn serve_update(app: AppState, req: Request, kind: CtxKind, ctx: String, id: String) -> Response {
    let json_req = wants_json(&req);
    let lang = accept_language(&req);
    let xhr = req
        .headers()
        .get("x-requested-with")
        .is_some_and(|v| v == "XMLHttpRequest");
    api::serve_json(app, req, move |call| update_action(call, kind, ctx, id, lang, json_req, xhr)).await
}

async fn update_action(
    call: Call,
    kind: CtxKind,
    raw_ctx: String,
    raw_id: String,
    lang: Option<String>,
    json_req: bool,
    xhr: bool,
) -> Outcome {
    if !json_req && call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");
    let (ctx_id, root_account_id, r) = match load_rights(&call, kind, &raw_ctx).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    if let Err(res) = check_conf_config(&call, json_req, kind, ctx_id).await? {
        return Ok(res);
    }
    let conf_id = local_id(&raw_id)?;
    let Some(conf) = edb::find_conference_full(pool, kind.type_name(), ctx_id, conf_id).await? else {
        return Err(Fallback::not_found_at(ErrorAt::new(kind.type_name(), ctx_id, Some("conferences"))));
    };
    super::before::web_conference_class(conf.kind.as_deref())?;
    let now = call.ctx.clock.now_naive();
    // the `:update` policy's `finished?`
    let active = match conf.started_at {
        Some(_) => Some(active_for_policy(&call.ctx, &conf).await?),
        None => None,
    };
    let memo = active.filter(|_| active_by_dates(now, conf.start_at, conf.end_at, conf.ended_at).is_none());
    let finished = active == Some(false);
    let conf = edb::find_conference_full(pool, kind.type_name(), ctx_id, conf.id).await?.ok_or(Fallback::AFTER_WRITE)?;
    if !(r.create_conferences && r.content_edit && !finished) {
        if !json_req {
            return Err(Fallback::unauthorized_at(ErrorAt::new(kind.type_name(), ctx_id, Some("conferences"))));
        }
        return Ok(unauthorized(&call));
    }
    match call.params.value("web_conference") {
        Some(Param::Hash(h)) if h.keys().any(|k| !matches!(k.as_str(), "long_running" | "conference_type" | "calendar_event")) => {}
        Some(p @ (Param::Str(_) | Param::List(_) | Param::Num(_) | Param::Bool(_))) => {
            return Err(Fallback::no_method_on("permit", p));
        }
        _ => return Err(Fallback::parameter_missing_at(crate::page::error_pages::ErrorAt::new(kind.type_name(), ctx_id, None))),
    }
    if call.params.has("web_conference[sync_attendees]") {
        let class = conf.kind.as_deref().unwrap_or("WebConference");
        return Err(Fallback::raised("ActiveModel::UnknownAttributeError",
            format!("unknown attribute 'sync_attendees' for {class}. caused by undefined method 'sync_attendees=' for an instance of {class}")));
    }
    let lti_param = super::conf_writes::lti_settings_param(&call).map(super::conf_writes::strong_anything_ruby);
    let mut val_errs: Vec<(&'static str, &'static str, &'static str)> = Vec::new();
    let title = match call.params.get("web_conference[title]") {
        Some(t) => {
            if t.chars().count() > 255 {
                val_errs.push(("title", "is too long (maximum is 255 characters)", "too_long"));
            }
            if t.trim().is_empty() {
                if kind == CtxKind::Course { "Course Web Conference".to_string() } else { "Group Web Conference".to_string() }
            } else {
                t.to_string()
            }
        }
        None => conf.title.clone().unwrap_or_else(|| {
            if kind == CtxKind::Course { "Course Web Conference".to_string() } else { "Group Web Conference".to_string() }
        }),
    };
    let description = match call.params.value("web_conference[description]") {
        Some(Param::Null) => None,
        Some(Param::List(_) | Param::Hash(_)) | None => conf.description.clone(),
        Some(p) => {
            let s = p.text().expect("permitted scalar");
            if s.len() > 64 * 1024 {
                val_errs.push(("description", "is too long (maximum is 65535 characters)", "too_long"));
            }
            Some(s.to_string())
        }
    };
    let duration = match call.params.value("web_conference[duration]") {
        None => conf.duration,
        Some(Param::Null) => None,
        Some(p) => match p.text().map(str::trim) {
            Some("") | None => None,
            Some(s) => match s.parse::<f64>() {
                Ok(d) if d.is_finite() && d <= 99_999_999.0 => Some(d),
                Ok(d) if d.is_finite() => {
                    val_errs.push(("duration", "must be less than or equal to 99,999,999", "less_than_or_equal_to"));
                    None
                }
                _ => {
                    val_errs.push(("duration", "is not a number", "not_a_number"));
                    None
                }
            },
        },
    };
    // `validate :lti_tool_valid, if: -> { conference_type == "LtiConference" }`
    // `settings` is read only by BigBlueButton's `user_settings`, the
    // `lti_settings=` writer, and `lti_tool_valid`
    let is_lti = conf.conference_type.as_deref() == Some("LtiConference");
    let reads_settings = conf.kind.as_deref() == Some("BigBlueButtonConference") || lti_param.is_some() || is_lti;
    let mut settings = if reads_settings { super::conf_writes::decode_settings(conf.settings.as_deref())? } else { vec![] };
    if let Some(v) = &lti_param {
        let key = canvas_core::yaml::RubyValue::Symbol("lti_settings".into());
        match settings.iter_mut().find(|(k, _)| *k == key) {
            Some(e) => e.1 = v.clone(),
            None => settings.push((key, v.clone())),
        }
    }
    if is_lti {
        let lti = super::conf_writes::lti_settings_of(&settings);
        if let Some(msg) = super::before::lti_tool_error(&call.ctx, kind.type_name(), ctx_id, lti).await? {
            val_errs.push(("settings", msg, msg));
        }
    }
    super::conf_writes::sort_errors(&mut val_errs);
    if !val_errs.is_empty() {
        let res = call.enc.render(StatusCode::BAD_REQUEST, crate::api::error::record_errors(&val_errs));
        let res = if !call.ctx.api {
            crate::routes::auth::login_redirect::cache_buster(xhr, res)
        } else {
            res
        };
        return Ok(res);
    }
    let given_us = match call.params.value("web_conference[user_settings]") {
        None => None,
        Some(Param::Hash(h)) => Some(
            h.iter()
                .map(|(k, v)| (k.clone(), crate::routes::migrations::param_to_ruby_value(v)))
                .collect::<Vec<_>>(),
        ),
        Some(other) => {
            crate::after_write::note_context(kind.type_name(), ctx_id);
            return Err(Fallback::no_method_on("symbolize_keys", other));
        }
    };
    let new_settings = if conf.kind.as_deref() == Some("BigBlueButtonConference") {
        super::conf_writes::merge_bbb_settings(&mut settings, given_us.as_deref());
        canvas_core::yaml::encode_ruby(&canvas_core::yaml::RubyValue::Hash(settings))
    } else if lti_param.is_some() {
        canvas_core::yaml::encode_ruby(&canvas_core::yaml::RubyValue::Hash(settings))
    } else {
        conf.settings.clone().unwrap_or_else(|| "--- {}\n".to_string())
    };
    // `member_ids` invitees
    let remove_obs = call.params.get("observers[remove]") == Some("1");
    let invite_all = !call.params.has("user") || call.params.get("user[all]") == Some("1");
    let member_error = super::conf_writes::member_params_error(&call, kind, false);
    let raw_member_ids: Vec<i64> = if member_error.is_some() {
        Vec::new()
    } else if remove_obs {
        super::conf_writes::course_non_observers(pool, ctx_id, me).await?
    } else if invite_all {
        match kind {
            CtxKind::Course => gdb::course_user_ids(pool, ctx_id).await?,
            CtxKind::Group => gdb::group_user_ids(pool, ctx_id).await?,
        }
    } else if let Some(Param::Hash(h)) = call.params.value("user") {
        h.iter()
            .filter_map(|(k, v)| (v.text() == Some("1")).then(|| k.parse::<i64>().ok()).flatten())
            .collect()
    } else {
        vec![]
    };
    let delayed = super::conf_writes::delayed_invite_options(&call, raw_member_ids.len()).await?;
    let Invitation { existing_parts, existing_invitees, to_invite, invitation } =
        plan_invites(&call, conf.id, kind, ctx_id, root_account_id, &raw_member_ids, delayed.is_some()).await?;
    let tz = crate::time_parse::request_zone(&call.ctx).await?;
    let (start_at, end_at) = super::conf_writes::conference_dates(&call, Some(&conf), duration).await?;
    let event = super::conf_writes::plan_calendar_change(
        &call, &conf, r.manage_calendar, start_at, end_at,
    ).await?;
    let user_id = conf.user_id.or(Some(me));
    let mut tx = canvas_db::shards::begin_translated(pool, conf.id).await?;
    edb::update_conference_row(
        &mut tx,
        conf.id,
        &title,
        description.as_deref(),
        duration,
        start_at,
        end_at,
        &new_settings,
        user_id,
        kind.type_name(),
        ctx_id,
        now,
    )
    .await?;
    if let Some(error) = member_error {
        tx.commit().await?;
        return Ok(super::conf_writes::member_params_failure(kind, ctx_id, error));
    }
    if let Some(opts) = &delayed {
        super::conf_writes::enqueue_invitations(
            &mut tx,
            conf.kind.as_deref().unwrap_or("WebConference"),
            conf.id,
            &raw_member_ids,
            opts,
            &call,
        ).await?;
    }
    for uid in &to_invite {
        gdb::upsert_conference_participant(&mut tx, conf.id, *uid, "invitee", root_account_id, now).await?;
    }
    tx.commit().await?;
    send_invites(&call, conf.id, kind, ctx_id, root_account_id, &title, &tz, invitation).await?;
    if let Some(change) = event {
        super::conf_writes::apply_calendar_change(&call, &conf, &title, change)
            .await
            .map_err(Fallback::after_write)?;
    }

    if json_req {
        let updated = edb::find_conference_full(pool, kind.type_name(), ctx_id, conf.id)
            .await?
            .ok_or(crate::api::Fallback::AFTER_WRITE)?;
        let recs = fetch_bbb_recordings(&call.ctx, &updated).await.map_err(Fallback::after_write)?;
        let recs_out = bbb::live_recordings(&recs).map_err(Fallback::after_write)?;
        let mut body = conference_with_perms_json(&call, kind, ctx_id, &r, &updated, recs_out, memo)
            .await
            .map_err(Fallback::after_write)?;
        // WebConference#invite_users_from_context has loaded the invitees association
        // before adding users. The separate user_ids lookup sees the new members.
        body["invitees_ids"] = json!(existing_invitees);
        // `user_ids` reads the participants association, whose built (new)
        // records come before the persisted ones
        let built: Vec<i64> = to_invite.iter().copied().filter(|u| !existing_parts.iter().any(|(id, _)| id == u)).collect();
        if !built.is_empty() {
            let persisted = body["user_ids"].as_array().cloned().unwrap_or_default();
            let mut ids: Vec<Value> = built.iter().map(|u| json!(u)).collect();
            ids.extend(persisted.into_iter().filter(|v| v.as_i64().is_none_or(|u| !built.contains(&u))));
            body["user_ids"] = Value::Array(ids);
        }
        // A newly created event does not replace the cached nil association.
        body["has_calendar_event"] = json!(i64::from(conf.has_calendar_event && updated.has_calendar_event));
        Ok(call.json(body))
    } else {
        Ok(crate::redirect::found(&format!("{}{}/conferences/{}", call.origin, kind.path(ctx_id), conf.id)))
    }
}

async fn conference_with_perms_json(
    call: &Call,
    kind: CtxKind,
    ctx_id: i64,
    r: &Rights,
    c: &ConferenceFullRow,
    recordings: Vec<Value>,
    memo: Option<bool>,
) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(call).expect("require_user");
    let parts = gdb::conference_participants(pool, c.id).await?;
    let user_ids: Vec<i64> = parts.iter().map(|(u, _)| *u).collect();
    let invitees: Vec<i64> = parts.iter().filter(|(_, t)| t.as_deref() == Some("invitee")).map(|(u, _)| *u).collect();
    let attendees: Vec<i64> = parts.iter().filter(|(_, t)| t.as_deref() == Some("attendee")).map(|(u, _)| *u).collect();
    let t = |v: Option<NaiveDateTime>| canvas_serializers::time(v);
    let has_adv = i64::from(c.kind.as_deref() == Some("WimbaConference"));
    let user_settings = if c.kind.as_deref() == Some("BigBlueButtonConference") {
        bbb_user_settings_json_pub(c.settings.as_deref())
    } else {
        json!({})
    };

    let mut m = Map::new();
    m.insert("id".into(), json!(c.id));
    m.insert("title".into(), json!(c.title));
    m.insert("description".into(), json!(c.description));
    m.insert("conference_type".into(), json!(c.conference_type));
    m.insert("duration".into(), json!(c.duration));
    m.insert("started_at".into(), t(c.started_at));
    m.insert("ended_at".into(), t(c.ended_at));
    m.insert("user_ids".into(), json!(user_ids));
    m.insert("context_id".into(), json!(c.context_id));
    m.insert("context_type".into(), json!(c.context_type));
    m.insert("context_code".into(), json!(c.context_code));
    m.insert("start_at".into(), canvas_serializers::time(c.start_at));
    m.insert("end_at".into(), canvas_serializers::time(c.end_at));
    m.insert("has_advanced_settings".into(), json!(has_adv));
    m.insert("invitees_ids".into(), json!(invitees));
    m.insert("attendees_ids".into(), json!(attendees));
    m.insert("has_calendar_event".into(), json!(i64::from(c.has_calendar_event)));
    m.insert("long_running".into(), json!(i64::from(c.duration.is_none())));
    m.insert("user_settings".into(), user_settings);
    m.insert("recordings".into(), Value::Array(recordings));

    let participant = user_ids.contains(&me);
    let cc = r.create_conferences;
    let read = (participant && r.read) || (cc && (r.content_add || r.content_delete || r.content_edit));
    let author = c.user_id == Some(me);
    let mut memo = memo;
    let resume = participant && r.read && c.duration.is_none() && active_memoized(&call.ctx, c, &mut memo).await?;
    let finished = c.started_at.is_some() && !active_memoized(&call.ctx, c, &mut memo).await?;
    m.insert(
        "permissions".into(),
        json!({
            "read": read,
            "join": read,
            "resume": resume,
            "create": cc,
            "initiate": cc && (author || r.content_add),
            "close": cc && (author || r.content_delete),
            "delete": cc && r.content_delete,
            "manage_recordings": cc && r.content_edit,
            "update": cc && r.content_edit && !finished,
        }),
    );
    m.insert("url".into(), json!(format!("{}/conferences/{}", kind.path(ctx_id), c.id)));
    m.insert("join_url".into(), Value::Null);
    Ok(Value::Object(m))
}

type Broadcast = Option<(
    canvas_db::notify_store::Notification,
    canvas_db::notify_store::Plan,
)>;

struct Invitation {
    existing_parts: Vec<(i64, Option<String>)>,
    existing_invitees: Vec<i64>,
    to_invite: Vec<i64>,
    invitation: Broadcast,
}

async fn plan_invites(
    call: &Call,
    id: i64,
    kind: CtxKind,
    ctx_id: i64,
    root_account_id: i64,
    raw_member_ids: &[i64],
    delayed: bool,
) -> Result<Invitation, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let existing_parts = gdb::conference_participants(pool, id).await?;
    let existing_invitees: Vec<i64> = existing_parts
        .iter()
        .filter(|(_, t)| t.as_deref() == Some("invitee"))
        .map(|(u, _)| *u)
        .collect();
    let eligible = match kind {
        _ if delayed => Vec::new(),
        CtxKind::Course => gdb::course_participating_user_ids(pool, ctx_id, raw_member_ids).await?,
        CtxKind::Group => {
            if let Some(grp) = gdb::find_active_group(pool, ctx_id).await? {
                if grp.context_type == "Course" {
                    gdb::group_participating_user_ids_in_course(
                        pool,
                        ctx_id,
                        grp.context_id,
                        raw_member_ids,
                    )
                    .await?
                } else {
                    raw_member_ids.to_vec()
                }
            } else {
                vec![]
            }
        }
    };
    let to_invite: Vec<i64> = eligible
        .into_iter()
        .filter(|u| !existing_invitees.contains(u))
        .collect();
    let invitation = if !to_invite.is_empty() {
        let avail = match kind {
            CtxKind::Course => canvas_db::notify_store::course_available(pool, ctx_id).await?,
            CtxKind::Group => match gdb::find_active_group(pool, ctx_id).await? {
                Some(grp) if grp.context_type == "Course" => {
                    gdb::course_available_and_not_concluded(pool, grp.context_id, now).await?
                }
                _ => true,
            },
        };
        if avail {
            let active = match kind {
                CtxKind::Course => gdb::course_active_member_ids(pool, ctx_id, &to_invite).await?,
                CtxKind::Group => gdb::group_active_member_ids(pool, ctx_id, &to_invite).await?,
            };
            let users: Vec<i64> = to_invite
                .iter()
                .copied()
                .filter(|u| active.contains(u) && !existing_parts.iter().any(|(id, _)| id == u))
                .collect();
            crate::notifications::plan(pool, "Web Conference Invitation", &users, root_account_id)
                .await?
        } else {
            None
        }
    } else {
        None
    };
    Ok(Invitation {
        existing_parts,
        existing_invitees,
        to_invite,
        invitation,
    })
}

async fn send_invites(
    call: &Call,
    id: i64,
    kind: CtxKind,
    ctx_id: i64,
    root_account_id: i64,
    title: &str,
    tz: &crate::routes::calendar::tz::CalTz,
    invitation: Broadcast,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    if let Some((n, plan)) = invitation {
        let tbl = match kind {
            CtxKind::Course => "courses",
            CtxKind::Group => "groups",
        };
        let ctx_name = canvas_db::notify_store::names(pool, tbl, &[ctx_id])
            .await?
            .pop()
            .unwrap_or_default();
        let base = crate::notifications::base_url(&call.ctx);
        let r_inv = super::conf_writes::render_conference_invitation(
            &base,
            &kind.path(ctx_id),
            &ctx_name,
            title,
        );
        crate::notifications::conference_notice(
            pool,
            &n,
            &plan,
            id,
            root_account_id,
            r_inv,
            title,
            now,
            (&tz.iana, tz.utc_to_local(now)),
        )
        .await
        .map_err(Fallback::after_write)?;
    }

    Ok(())
}

pub async fn invite_queued(
    call: &Call,
    id: i64,
    context: &str,
    ctx_id: i64,
    title: &str,
    root_account_id: i64,
    ids: Option<Vec<i64>>,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let kind = if context == "Course" {
        CtxKind::Course
    } else {
        CtxKind::Group
    };
    let members = match ids {
        Some(ids) => ids,
        None if kind == CtxKind::Course => gdb::course_user_ids(pool, ctx_id).await?,
        None => gdb::group_user_ids(pool, ctx_id).await?,
    };
    let Invitation {
        to_invite,
        invitation,
        ..
    } = plan_invites(call, id, kind, ctx_id, root_account_id, &members, false).await?;
    let tz = crate::time_parse::request_zone(&call.ctx).await?;
    let (conference_type, settings) = gdb::conference_settings(pool, id).await?;
    let valid = if conference_type == "LtiConference" {
        let settings = super::conf_writes::decode_settings(settings.as_deref())?;
        let lti = super::conf_writes::lti_settings_of(&settings);
        super::before::lti_tool_error(&call.ctx, kind.type_name(), ctx_id, lti)
            .await?
            .is_none()
    } else {
        true
    };
    let mut tx = canvas_db::shards::begin_translated(pool, ctx_id).await?;
    for uid in &to_invite {
        gdb::upsert_conference_participant(&mut tx, id, *uid, "invitee", root_account_id, now)
            .await?;
    }
    // WebConference#save fills in defaults only after validation.
    // A missing LTI tool prevents that save, even after adding invitees.
    if valid {
        gdb::fill_conference_defaults(&mut tx, id, now).await?;
    }
    edb::touch_ctx(&mut tx, context, ctx_id, now).await?;
    tx.commit().await?;
    send_invites(
        call,
        id,
        kind,
        ctx_id,
        root_account_id,
        title,
        &tz,
        invitation,
    )
    .await
}
