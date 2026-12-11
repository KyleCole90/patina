//! `CalendarEventsController` web-path writes (`create`, `update`, `destroy`)
//! for course, group, user, and account contexts.

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::calendar_rows::{self as cdb, CalendarEventRow, NewCalendarEvent};
use canvas_db::calendar_web_rows as cwdb;
use canvas_policy::ids::UserId;
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::events_api::{apply_date_defaults, load_render_data};
use super::tz::CalTz;
use super::{
    ContextRef, Outcome, calendar_event_grants, ensure_single_shard, parse_id, require_user,
    unauthorized,
};
use crate::AppState;
use crate::api::{self, Call, Fallback, Param};
use crate::routes::auth::login_redirect::no_cache;
use crate::routes::courses::{accept_language, english};

#[derive(Clone, Copy)]
enum CtxKind {
    Course,
    Group,
    User,
    Account,
}

fn wants_json(req: &Request) -> bool {
    let p = req.uri().path();
    let fmt_json = p.ends_with(".json");
    let accept_json = req
        .headers()
        .get(axum::http::header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains("application/json"));
    fmt_json || accept_json || is_xhr(req)
}

fn is_xhr(req: &Request) -> bool {
    req.headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"))
}

pub async fn course_create(State(a): State<AppState>, Path(c): Path<String>, r: Request) -> Response {
    serve_create(a, r, CtxKind::Course, c).await
}
pub async fn group_create(State(a): State<AppState>, Path(c): Path<String>, r: Request) -> Response {
    serve_create(a, r, CtxKind::Group, c).await
}
pub async fn user_create(State(a): State<AppState>, Path(c): Path<String>, r: Request) -> Response {
    serve_create(a, r, CtxKind::User, c).await
}
pub async fn account_create(State(a): State<AppState>, Path(c): Path<String>, r: Request) -> Response {
    serve_create(a, r, CtxKind::Account, c).await
}

pub async fn course_update(State(a): State<AppState>, Path((c, id)): Path<(String, String)>, r: Request) -> Response {
    serve_update(a, r, CtxKind::Course, c, id).await
}
pub async fn group_update(State(a): State<AppState>, Path((c, id)): Path<(String, String)>, r: Request) -> Response {
    serve_update(a, r, CtxKind::Group, c, id).await
}
pub async fn user_update(State(a): State<AppState>, Path((c, id)): Path<(String, String)>, r: Request) -> Response {
    serve_update(a, r, CtxKind::User, c, id).await
}
pub async fn account_update(State(a): State<AppState>, Path((c, id)): Path<(String, String)>, r: Request) -> Response {
    serve_update(a, r, CtxKind::Account, c, id).await
}

pub async fn course_destroy(State(a): State<AppState>, Path((c, id)): Path<(String, String)>, r: Request) -> Response {
    serve_destroy(a, r, CtxKind::Course, c, id).await
}
pub async fn group_destroy(State(a): State<AppState>, Path((c, id)): Path<(String, String)>, r: Request) -> Response {
    serve_destroy(a, r, CtxKind::Group, c, id).await
}
pub async fn user_destroy(State(a): State<AppState>, Path((c, id)): Path<(String, String)>, r: Request) -> Response {
    serve_destroy(a, r, CtxKind::User, c, id).await
}
pub async fn account_destroy(State(a): State<AppState>, Path((c, id)): Path<(String, String)>, r: Request) -> Response {
    serve_destroy(a, r, CtxKind::Account, c, id).await
}

async fn serve_create(app: AppState, req: Request, kind: CtxKind, raw_ctx: String) -> Response {
    let json_fmt = wants_json(&req);
    let xhr = is_xhr(&req);
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        create_action(call, kind, raw_ctx, json_fmt, xhr, lang)
    })
    .await
}

async fn serve_update(
    app: AppState,
    req: Request,
    kind: CtxKind,
    raw_ctx: String,
    raw_id: String,
) -> Response {
    let json_fmt = wants_json(&req);
    let xhr = is_xhr(&req);
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        update_action(call, kind, raw_ctx, raw_id, json_fmt, xhr, lang)
    })
    .await
}

async fn serve_destroy(
    app: AppState,
    req: Request,
    kind: CtxKind,
    raw_ctx: String,
    raw_id: String,
) -> Response {
    let json_fmt = wants_json(&req);
    let xhr = is_xhr(&req);
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        destroy_action(call, kind, raw_ctx, raw_id, json_fmt, xhr, lang)
    })
    .await
}

struct ResolvedCtx {
    ctx_ref: ContextRef,
    asset_string: String,
    root_account_id: i64,
    deleted_course: bool,
}

impl ResolvedCtx {
    fn error_at(&self) -> crate::page::error_pages::ErrorAt {
        use crate::page::error_pages::ErrorAt;
        match self.ctx_ref {
            ContextRef::Course(id) => ErrorAt::new("Course", id, None),
            ContextRef::Group(id) => ErrorAt::new("Group", id, None),
            ContextRef::Account(id) => ErrorAt::new("Account", id, None),
            ContextRef::User(id) => ErrorAt::new("User", id, None),
            _ => ErrorAt::default(),
        }
    }

    /// `CalendarEvent.find` raising inside `@context` (no tab, and no
    /// `rce_js_env` outside `new` and `edit`).
    fn event_nf(&self) -> Fallback {
        Fallback::not_found_at(self.error_at())
    }
}

async fn resolve_context(
    call: &Call,
    kind: CtxKind,
    raw_ctx: &str,
    viewer_id: i64,
) -> Result<Option<ResolvedCtx>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    match kind {
        CtxKind::Course => {
            let cid = parse_id(raw_ctx)?;
            let Some(c) = cdb::courses_by_ids(pool, &[cid]).await?.pop() else {
                return Ok(None);
            };
            Ok(Some(ResolvedCtx {
                ctx_ref: ContextRef::Course(cid),
                asset_string: format!("course_{cid}"),
                root_account_id: c.root_account_id,
                deleted_course: c.workflow_state == "deleted",
            }))
        }
        CtxKind::Group => {
            let gid = parse_id(raw_ctx)?;
            let Some(g) = cdb::groups_by_ids(pool, &[gid]).await?.pop() else {
                return Ok(None);
            };
            Ok(Some(ResolvedCtx {
                ctx_ref: ContextRef::Group(gid),
                asset_string: format!("group_{gid}"),
                root_account_id: g.root_account_id,
                deleted_course: false,
            }))
        }
        CtxKind::User => {
            let uid = if raw_ctx == "self" {
                viewer_id
            } else {
                parse_id(raw_ctx)?
            };
            let Some(_u) = cdb::users_by_ids(pool, &[uid]).await?.pop() else {
                return Ok(None);
            };
            Ok(Some(ResolvedCtx {
                ctx_ref: ContextRef::User(uid),
                asset_string: format!("user_{uid}"),
                root_account_id: 0,
                deleted_course: false,
            }))
        }
        CtxKind::Account => {
            let aid = if raw_ctx == "self" {
                call.ctx.domain_root_account.id
            } else {
                parse_id(raw_ctx)?
            };
            let Some(a) = cdb::account_cal_by_id(pool, aid).await? else {
                return Ok(None);
            };
            Ok(Some(ResolvedCtx {
                ctx_ref: ContextRef::Account(aid),
                asset_string: format!("account_{aid}"),
                root_account_id: if a.root_account_id == 0 { a.id } else { a.root_account_id },
                deleted_course: false,
            }))
        }
    }
}

fn has_complex_cal_params(ce: &indexmap::IndexMap<String, Param>) -> Option<&'static str> {
    for (k, v) in ce {
        let nonempty = match v {
            Param::Null => false,
            Param::Str(s) => !s.trim().is_empty(),
            Param::Hash(h) => !h.is_empty(),
            Param::List(l) => !l.is_empty(),
            _ => true,
        };
        if !nonempty {
            continue;
        }
        match k.as_str() {
            "web_conference" => return Some("calendar_events web web_conference"),
            "child_event_data" | "remove_child_events" => {
                return Some("calendar_events web child_event_data");
            }
            "rrule" | "series_uuid" => return Some("calendar_events web series/rrule"),
            "participants_per_appointment" => return Some("calendar_events web appointment"),
            "context_code" => return Some("calendar_events web context_code override"),
            _ => {}
        }
    }
    None
}

fn cal_param_str<'a>(ce: &'a indexmap::IndexMap<String, Param>, key: &str) -> Option<&'a str> {
    ce.get(key).and_then(Param::text)
}

fn cal_param_has(ce: &indexmap::IndexMap<String, Param>, key: &str) -> bool {
    ce.contains_key(key)
}

fn cal_param_bool(ce: &indexmap::IndexMap<String, Param>, key: &str) -> bool {
    match ce.get(key) {
        Some(Param::Bool(b)) => *b,
        Some(Param::Str(s)) | Some(Param::Num(s)) => {
            matches!(s.to_ascii_lowercase().as_str(), "1" | "true" | "t" | "yes" | "on")
        }
        _ => false,
    }
}

/// `sanitize_field :description, CanvasSanitize::SANITIZE` (the web controller
/// doesn't run `process_incoming_html_content`).
fn sanitize_description(desc: Option<String>) -> Result<Option<String>, Fallback> {
    match desc {
        Some(d) if !d.is_empty() => crate::user_content::sanitize(&d).map(Some),
        other => Ok(other),
    }
}

fn fmt_ts(dt: NaiveDateTime) -> String {
    dt.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn fmt_ts_opt(dt: Option<NaiveDateTime>) -> Value {
    dt.map_or(Value::Null, |d| json!(fmt_ts(d)))
}

pub(super) fn cal_event_as_json(
    e: &CalendarEventRow,
    cloned_item_id: Option<i64>,
    migration_id: Option<&str>,
    perms: Option<Value>,
) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), json!(e.id));
    m.insert("title".into(), json!(e.title));
    m.insert("description".into(), json!(e.description));
    m.insert("location_name".into(), json!(e.location_name));
    m.insert("location_address".into(), json!(e.location_address));
    m.insert("start_at".into(), fmt_ts_opt(e.start_at));
    m.insert("end_at".into(), fmt_ts_opt(e.end_at));
    m.insert("context_id".into(), json!(e.context_id));
    m.insert("context_type".into(), json!(e.context_type));
    m.insert("workflow_state".into(), json!(e.workflow_state));
    m.insert("created_at".into(), json!(fmt_ts(e.created_at)));
    m.insert("updated_at".into(), json!(fmt_ts(e.updated_at)));
    m.insert("user_id".into(), json!(e.user_id));
    m.insert("all_day".into(), json!(e.all_day.unwrap_or(false)));
    m.insert(
        "all_day_date".into(),
        e.all_day_date.map_or(Value::Null, |d| json!(d.format("%Y-%m-%d").to_string())),
    );
    m.insert("deleted_at".into(), fmt_ts_opt(e.deleted_at));
    m.insert("cloned_item_id".into(), json!(cloned_item_id));
    m.insert("context_code".into(), json!(e.context_code));
    m.insert("migration_id".into(), json!(migration_id));
    m.insert("time_zone_edited".into(), json!(e.time_zone_edited.as_deref().unwrap_or("")));
    m.insert("parent_calendar_event_id".into(), json!(e.parent_calendar_event_id));
    m.insert("effective_context_code".into(), json!(e.effective_context_code));
    m.insert("participants_per_appointment".into(), json!(e.participants_per_appointment));
    m.insert(
        "override_participants_per_appointment".into(),
        json!(e.override_participants_per_appointment),
    );
    m.insert("comments".into(), json!(e.comments));
    m.insert("timetable_code".into(), json!(e.timetable_code));
    m.insert("web_conference_id".into(), json!(e.web_conference_id));
    m.insert("root_account_id".into(), json!(e.root_account_id));
    m.insert("important_dates".into(), json!(e.important_dates));
    m.insert("rrule".into(), json!(e.rrule));
    m.insert("series_uuid".into(), json!(e.series_uuid));
    m.insert("series_head".into(), json!(e.series_head));
    m.insert("blackout_date".into(), json!(e.blackout_date));
    if let Some(p) = perms {
        m.insert("permissions".into(), p);
    }
    json!({ "calendar_event": Value::Object(m) })
}

pub(super) async fn compute_permissions(
    call: &Call,
    event: &CalendarEventRow,
    viewer_id: i64,
) -> Result<Value, Fallback> {
    let (_data, mut perm) = load_render_data(call, std::slice::from_ref(event), &[], Some(viewer_id), &[]).await?;
    let u = Some(UserId(viewer_id));
    let rights = perm
        .ask(|p| {
            let g = |r| calendar_event_grants(p, event, None, false, u, r, None);
            json!({
                "read": g("read"),
                "read_child_events": g("read_child_events"),
                "delete": g("delete"),
                "manage": g("manage"),
                "reserve": g("reserve"),
                "create": g("create"),
                "update": g("update"),
                "update_content": g("update_content"),
            })
        })
        .await?;
    Ok(rights)
}

fn finish_web(res: Response, xhr: bool) -> Response {
    if xhr { res } else { no_cache(res) }
}

fn web_unauth(call: &Call, resolved: &ResolvedCtx, json_fmt: bool, xhr: bool) -> Outcome {
    if !json_fmt && !xhr {
        return Err(Fallback::unauthorized_at(resolved.error_at()));
    }
    Ok(finish_web(unauthorized(call), xhr))
}

fn web_validation_errors(title: Option<&str>, comments: Option<&str>) -> Option<Value> {
    let mut errors = Map::new();
    if title.is_some_and(|t| t.chars().count() > 255) {
        errors.insert(
            "title".into(),
            json!([{
                "attribute": "title",
                "message": "is too long (maximum is 255 characters)",
                "type": "too_long",
            }]),
        );
    }
    if comments.is_some_and(|c| c.chars().count() > 255) {
        errors.insert(
            "comments".into(),
            json!([{
                "attribute": "comments",
                "message": "is too long (maximum is 255 characters)",
                "type": "too_long",
            }]),
        );
    }
    (!errors.is_empty()).then(|| json!({ "errors": errors }))
}

async fn create_action(
    call: Call,
    kind: CtxKind,
    raw_ctx: String,
    json_fmt: bool,
    xhr: bool,
    lang: Option<String>,
) -> Outcome {
    if call.ctx.login.is_none() && !xhr && !json_fmt {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    english(&call, lang.as_deref()).await?;
    let viewer_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    ensure_single_shard(&call).await?;
    let Some(resolved) = resolve_context(&call, kind, &raw_ctx, viewer_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    // `get_context`: `course_scope = @token ? Course : Course.active`
    if resolved.deleted_course
        && call
            .ctx
            .login
            .as_ref()
            .is_none_or(|l| !matches!(l.source, crate::auth::Source::Token(_)))
    {
        return Err(Fallback::NOT_FOUND);
    }

    let ce_pairs = match call.params.value("calendar_event") {
        Some(Param::Hash(h)) => h,
        None | Some(Param::Null) => return Err(Fallback::parameter_missing_at(resolved.error_at())),
        Some(other) => return Err(Fallback::no_method_on("permit", other)),
    };
    if let Some(why) = has_complex_cal_params(ce_pairs) {
        return Err(Fallback(why));
    }

    let pool = call.ctx.app.db.default_pool();
    let new_event = super::events_api::plan_new_event_created(&call, resolved.ctx_ref, viewer_id).await?;

    let now = call.ctx.clock.now_naive();
    let temp = CalendarEventRow {
        id: 0,
        title: cal_param_str(ce_pairs, "title").map(str::to_string),
        description: sanitize_description(cal_param_str(ce_pairs, "description").map(str::to_string))?,
        location_name: cal_param_str(ce_pairs, "location_name").map(str::to_string),
        location_address: cal_param_str(ce_pairs, "location_address").map(str::to_string),
        start_at: None,
        end_at: None,
        context_id: resolved.ctx_ref.id(),
        context_type: resolved.ctx_ref.context_type().to_string(),
        workflow_state: "active".into(),
        created_at: now,
        updated_at: now,
        user_id: Some(viewer_id),
        all_day: Some(false),
        all_day_date: None,
        deleted_at: None,
        context_code: Some(resolved.asset_string.clone()),
        time_zone_edited: None,
        parent_calendar_event_id: None,
        effective_context_code: None,
        participants_per_appointment: None,
        override_participants_per_appointment: None,
        comments: cal_param_str(ce_pairs, "comments").map(str::to_string),
        timetable_code: None,
        web_conference_id: None,
        root_account_id: Some(resolved.root_account_id),
        important_dates: cal_param_bool(ce_pairs, "important_dates"),
        rrule: None,
        series_uuid: None,
        series_head: None,
        blackout_date: cal_param_bool(ce_pairs, "blackout_date"),
    };
    let (_data, mut perm) = load_render_data(&call, std::slice::from_ref(&temp), &[], Some(viewer_id), &[]).await?;
    let can_create = perm
        .ask(|p| calendar_event_grants(p, &temp, None, false, Some(UserId(viewer_id)), "create", None))
        .await?;
    if !can_create {
        return web_unauth(&call, &resolved, json_fmt, xhr);
    }

    // `LinkedAttachmentHandler` after the save
    let associations = super::plan_event_associations(
        &call,
        temp.description.as_deref(),
        None,
        (resolved.ctx_ref.context_type(), resolved.ctx_ref.id()),
        Some(resolved.root_account_id),
    )
    .await?;
    if let Some(errs) = web_validation_errors(temp.title.as_deref(), temp.comments.as_deref()) {
        if json_fmt {
            return Ok(finish_web(
                call.error(crate::api::ApiError::Json(StatusCode::BAD_REQUEST, errs)),
                xhr,
            ));
        }
        return Err(Fallback("calendar_events web validation error"));
    }

    let user_row = cdb::users_by_ids(pool, &[viewer_id]).await?.pop();
    let root_tz = canvas_db::accounts::layout(pool, call.ctx.domain_root_account.id).await?;
    let req_tz = CalTz::for_request(
        user_row.as_ref().and_then(|u| u.time_zone.as_deref()),
        root_tz.as_ref().and_then(|r| r.default_time_zone.as_deref()),
    )?;
    let parse_ts = |k: &str| -> Result<Option<NaiveDateTime>, Fallback> {
        Ok(cal_param_str(ce_pairs, k).and_then(|s| crate::time_parse::ar_cast(&req_tz, s, call.ctx.clock.now_naive())))
    };
    let base_start = parse_ts("start_at")?;
    let base_end = parse_ts("end_at")?;
    let explicit_all_day = cal_param_has(ce_pairs, "all_day").then(|| cal_param_bool(ce_pairs, "all_day"));
    let (start_at, end_at, all_day, all_day_date) =
        apply_date_defaults(base_start, base_end, explicit_all_day, true, &req_tz);
    let title_str = temp
        .title
        .clone()
        .unwrap_or_else(|| format!("{} Event", resolved.ctx_ref.context_type()));
    let tz_edited = if req_tz.is_utc() {
        "UTC".to_string()
    } else {
        req_tz.iana.clone()
    };

    let created = cdb::insert_calendar_event(
        pool,
        &NewCalendarEvent {
            title: Some(&title_str),
            description: temp.description.as_deref(),
            location_name: temp.location_name.as_deref(),
            location_address: temp.location_address.as_deref(),
            start_at,
            end_at,
            context_id: resolved.ctx_ref.id(),
            context_type: resolved.ctx_ref.context_type(),
            workflow_state: "active",
            user_id: (resolved.ctx_ref.context_type() != "User").then_some(viewer_id),
            all_day,
            all_day_date,
            context_code: &resolved.asset_string,
            time_zone_edited: Some(&tz_edited),
            parent_calendar_event_id: None,
            effective_context_code: None,
            participants_per_appointment: None,
            override_participants_per_appointment: None,
            comments: temp.comments.as_deref(),
            root_account_id: Some(resolved.root_account_id),
            important_dates: temp.important_dates,
            rrule: None,
            series_uuid: None,
            series_head: None,
            blackout_date: temp.blackout_date,
            now,
        },
    )
    .await?;
    associations.apply(&crate::user_content::Req::from(&call), created.id).await.map_err(Fallback::after_write)?;
    if let Some(b) = &new_event {
        b.send(&call, &created, now).await.map_err(Fallback::after_write)?;
    }
    let _ = cdb::touch_context(pool, resolved.ctx_ref.context_type(), resolved.ctx_ref.id(), now).await;

    if json_fmt {
        let perms = compute_permissions(&call, &created, viewer_id).await.map_err(Fallback::after_write)?;
        let res = call
            .enc
            .render(StatusCode::CREATED, cal_event_as_json(&created, None, None, Some(perms)));
        Ok(finish_web(res, xhr))
    } else {
        let loc = format!("{}/calendar?include_contexts={}", call.origin, resolved.asset_string);
        Ok(no_cache(crate::redirect::found(&loc)))
    }
}

async fn update_action(
    call: Call,
    kind: CtxKind,
    raw_ctx: String,
    raw_id: String,
    json_fmt: bool,
    xhr: bool,
    lang: Option<String>,
) -> Outcome {
    if call.ctx.login.is_none() && !xhr && !json_fmt {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    english(&call, lang.as_deref()).await?;
    let viewer_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    ensure_single_shard(&call).await?;
    let Some(resolved) = resolve_context(&call, kind, &raw_ctx, viewer_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };

    let pool = call.ctx.app.db.default_pool();
    let raw_id = raw_id.strip_suffix(".json").unwrap_or(&raw_id);
    let id = parse_id(raw_id)?;
    let Some(mut event) = cdb::calendar_event_by_id(pool, id).await? else {
        // Rails' rescue: the 404 page, or `render_xhr_exception`'s JSON
        return Err(resolved.event_nf());
    };
    if event.series_uuid.is_some()
        || event.parent_calendar_event_id.is_some()
        || event.context_type == "AppointmentGroup"
        || event.web_conference_id.is_some()
        || event.blackout_date
    {
        return Err(Fallback("calendar_events web complex event update"));
    }
    if !cdb::calendar_events_by_parent_ids(pool, &[event.id]).await?.is_empty() {
        return Err(Fallback("calendar_events web event with children"));
    }

    let old_description = event.description.clone();
    let (_data, mut perm) = load_render_data(&call, std::slice::from_ref(&event), &[], Some(viewer_id), &[]).await?;
    let can_update = perm
        .ask(|p| calendar_event_grants(p, &event, None, false, Some(UserId(viewer_id)), "update", None))
        .await?;
    if !can_update {
        return web_unauth(&call, &resolved, json_fmt, xhr);
    }

    let ce_pairs = match call.params.value("calendar_event") {
        Some(Param::Hash(h)) => h,
        None | Some(Param::Null) => return Err(Fallback::parameter_missing_at(resolved.error_at())),
        Some(other) => return Err(Fallback::no_method_on("permit", other)),
    };
    if let Some(why) = has_complex_cal_params(ce_pairs) {
        return Err(Fallback(why));
    }
    let date_changed = super::events_api::plan_event_date_changed(&call, raw_id).await?;

    let user_row = cdb::users_by_ids(pool, &[viewer_id]).await?.pop();
    let root_tz = canvas_db::accounts::layout(pool, call.ctx.domain_root_account.id).await?;
    let req_tz = CalTz::for_request(
        user_row.as_ref().and_then(|u| u.time_zone.as_deref()),
        root_tz.as_ref().and_then(|r| r.default_time_zone.as_deref()),
    )?;

    if cal_param_has(ce_pairs, "title") {
        event.title = cal_param_str(ce_pairs, "title").map(str::to_string);
    }
    if cal_param_has(ce_pairs, "description") {
        event.description = sanitize_description(cal_param_str(ce_pairs, "description").map(str::to_string))?;
    }
    if cal_param_has(ce_pairs, "location_name") {
        event.location_name = cal_param_str(ce_pairs, "location_name").map(str::to_string);
    }
    if cal_param_has(ce_pairs, "location_address") {
        event.location_address = cal_param_str(ce_pairs, "location_address").map(str::to_string);
    }
    if cal_param_has(ce_pairs, "comments") {
        event.comments = cal_param_str(ce_pairs, "comments").map(str::to_string);
    }
    if cal_param_has(ce_pairs, "time_zone_edited") {
        event.time_zone_edited = cal_param_str(ce_pairs, "time_zone_edited").map(str::to_string);
    }
    if cal_param_has(ce_pairs, "important_dates") {
        event.important_dates = cal_param_bool(ce_pairs, "important_dates");
    }
    if cal_param_has(ce_pairs, "blackout_date") {
        event.blackout_date = cal_param_bool(ce_pairs, "blackout_date");
    }
    if let Some(errs) = web_validation_errors(event.title.as_deref(), event.comments.as_deref()) {
        if json_fmt {
            return Ok(finish_web(
                call.error(crate::api::ApiError::Json(StatusCode::BAD_REQUEST, errs)),
                xhr,
            ));
        }
        return Err(Fallback("calendar_events web validation error"));
    }

    let dates_touched = cal_param_has(ce_pairs, "start_at")
        || cal_param_has(ce_pairs, "end_at")
        || cal_param_has(ce_pairs, "all_day");
    if dates_touched {
        let s0 = if cal_param_has(ce_pairs, "start_at") {
            cal_param_str(ce_pairs, "start_at").and_then(|s| crate::time_parse::ar_cast(&req_tz, s, call.ctx.clock.now_naive()))
        } else {
            event.start_at
        };
        let e0 = if cal_param_has(ce_pairs, "end_at") {
            cal_param_str(ce_pairs, "end_at").and_then(|s| crate::time_parse::ar_cast(&req_tz, s, call.ctx.clock.now_naive()))
        } else {
            event.end_at
        };
        let explicit_all_day = cal_param_has(ce_pairs, "all_day")
            .then(|| cal_param_bool(ce_pairs, "all_day"))
            .or(event.all_day);
        let (sa, ea, ad, add) = apply_date_defaults(s0, e0, explicit_all_day, false, &req_tz);
        event.start_at = sa;
        event.end_at = ea;
        event.all_day = ad;
        event.all_day_date = add;
    }

    let now = call.ctx.clock.now_naive();
    if event.context_type != "User" {
        event.user_id = Some(viewer_id);
    }
    // `LinkedAttachmentHandler`: only when the description changed
    let associations = if event.description != old_description {
        Some(
            super::plan_event_associations(
                &call,
                event.description.as_deref(),
                Some(event.id),
                (event.context_type.as_str(), event.context_id),
                event.root_account_id,
            )
            .await?,
        )
    } else {
        None
    };
    let updated = cdb::update_calendar_event_row(pool, &event, now).await?;
    if let Some(a) = &associations {
        a.apply(&crate::user_content::Req::from(&call), updated.id).await.map_err(Fallback::after_write)?;
    }
    if let Some(b) = &date_changed {
        b.send(&call.ctx).await.map_err(Fallback::after_write)?;
    }
    let _ = cdb::touch_context(pool, &updated.context_type, updated.context_id, now).await;

    let mem_type = cwdb::context_membership_type(
        pool,
        resolved.ctx_ref.context_type(),
        resolved.ctx_ref.id(),
        viewer_id,
    )
    .await?;
    let _ = cwdb::log_asset_access_participate(
        pool,
        viewer_id,
        resolved.ctx_ref.context_type(),
        resolved.ctx_ref.id(),
        resolved.root_account_id,
        &format!("calendar_event_{}", updated.id),
        "calendar",
        "calendar",
        mem_type.as_deref(),
        updated.title.as_deref(),
        now,
    )
    .await;

    if json_fmt {
        let (cloned_item_id, migration_id) = cwdb::calendar_event_extra_cols(pool, updated.id).await?;
        let perms = compute_permissions(&call, &updated, viewer_id).await.map_err(Fallback::after_write)?;
        let res = call.json(cal_event_as_json(
            &updated,
            cloned_item_id,
            migration_id.as_deref(),
            Some(perms),
        ));
        Ok(finish_web(res, xhr))
    } else {
        let loc = format!("{}/calendar?include_contexts={}", call.origin, resolved.asset_string);
        Ok(no_cache(crate::redirect::found(&loc)))
    }
}

async fn destroy_action(
    call: Call,
    kind: CtxKind,
    raw_ctx: String,
    raw_id: String,
    json_fmt: bool,
    xhr: bool,
    lang: Option<String>,
) -> Outcome {
    if call.ctx.login.is_none() && !xhr && !json_fmt {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    english(&call, lang.as_deref()).await?;
    let viewer_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    ensure_single_shard(&call).await?;
    let Some(resolved) = resolve_context(&call, kind, &raw_ctx, viewer_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };

    let pool = call.ctx.app.db.default_pool();
    let raw_id = raw_id.strip_suffix(".json").unwrap_or(&raw_id);
    let id = parse_id(raw_id)?;
    let Some(event) = cdb::calendar_event_by_id(pool, id).await? else {
        // Rails' rescue: the 404 page, or `render_xhr_exception`'s JSON
        return Err(resolved.event_nf());
    };
    if event.series_uuid.is_some()
        || event.parent_calendar_event_id.is_some()
        || event.context_type == "AppointmentGroup"
        || event.web_conference_id.is_some()
    {
        return Err(Fallback("calendar_events web complex event destroy"));
    }
    if !cdb::calendar_events_by_parent_ids(pool, &[event.id]).await?.is_empty() {
        return Err(Fallback("calendar_events web event with children"));
    }

    let (_data, mut perm) = load_render_data(&call, std::slice::from_ref(&event), &[], Some(viewer_id), &[]).await?;
    let can_delete = perm
        .ask(|p| calendar_event_grants(p, &event, None, false, Some(UserId(viewer_id)), "delete", None))
        .await?;
    if !can_delete {
        return web_unauth(&call, &resolved, json_fmt, xhr);
    }

    let now = call.ctx.clock.now_naive();
    let deleted = cdb::soft_delete_calendar_event(pool, event.id, now).await?;
    let _ = cdb::touch_context(pool, &deleted.context_type, deleted.context_id, now).await;

    if json_fmt {
        let (cloned_item_id, migration_id) = cwdb::calendar_event_extra_cols(pool, deleted.id).await?;
        let res = call.json(cal_event_as_json(
            &deleted,
            cloned_item_id,
            migration_id.as_deref(),
            None,
        ));
        Ok(finish_web(res, xhr))
    } else {
        let loc = format!("{}/calendar?include_contexts={}", call.origin, resolved.asset_string);
        Ok(no_cache(crate::redirect::found(&loc)))
    }
}
