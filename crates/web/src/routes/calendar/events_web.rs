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
    let (parts, body) = req.into_parts();
    api::serve_json(app, Request::from_parts(parts.clone(), body), move |call| {
        create_action(call, kind, raw_ctx, json_fmt, xhr, lang, parts)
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
    let (parts, body) = req.into_parts();
    api::serve_json(app, Request::from_parts(parts.clone(), body), move |call| {
        update_action(call, kind, raw_ctx, raw_id, json_fmt, xhr, lang, parts)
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
    let (parts, body) = req.into_parts();
    // Keep the submitted form for rescue_action_in_public if the
    // appointment notification raises after the deletion commits.
    let Ok(bytes) = axum::body::to_bytes(body, 1 << 20).await else {
        return crate::proxy::forward_parts(&app, parts, axum::body::Body::empty(), "body too large").await;
    };
    let req = Request::from_parts(parts.clone(), axum::body::Body::from(bytes.clone()));
    api::serve_json(app, req, move |call| {
        destroy_action(call, kind, raw_ctx, raw_id, json_fmt, xhr, lang, parts, bytes)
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

    fn before_format(&self) -> crate::page::error_pages::ErrorAt {
        crate::page::error_pages::ErrorAt { before_format: true, ..self.error_at() }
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
            // `get_context`: `api_find(...)` here and below
            let cid = crate::api::find::course_id(call, raw_ctx).await?.unwrap_or(crate::api::find::NO_ROW);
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
            let gid = crate::api::find::group_id(&call.ctx, raw_ctx).await?.unwrap_or(crate::api::find::NO_ROW);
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
            let uid = crate::api::find::user_id(pool, call.ctx.domain_root_account.id, Some(viewer_id), raw_ctx)
                .await?
                .unwrap_or(crate::api::find::NO_ROW);
            let Some(_u) = cdb::users_by_ids(pool, &[uid]).await?.pop() else {
                return Ok(None);
            };
            Ok(Some(ResolvedCtx {
                ctx_ref: ContextRef::User(uid),
                asset_string: format!("user_{uid}"),
                root_account_id: call.ctx.domain_root_account.id,
                deleted_course: false,
            }))
        }
        CtxKind::Account => {
            let aid = crate::api::find::account_id(&call.ctx, raw_ctx).await?.unwrap_or(crate::api::find::NO_ROW);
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
    perms: Option<EventPermissions>,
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
    let capacity = if e.override_participants_per_appointment == Some(true) {
        e.participants_per_appointment
    } else {
        perms.as_ref().and_then(|p| p.capacity)
    };
    m.insert("participants_per_appointment".into(), json!(capacity));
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
        m.insert("permissions".into(), json!(p));
    }
    json!({ "calendar_event": Value::Object(m) })
}

#[derive(serde::Serialize)]
pub(super) struct EventPermissions {
    pub read: bool,
    read_child_events: bool,
    delete: bool,
    manage: bool,
    reserve: bool,
    create: bool,
    pub update: bool,
    pub update_content: bool,
    #[serde(skip)]
    pub effective: Option<ContextRef>,
    #[serde(skip)]
    capacity: Option<i32>,
}

/// CalendarEventsController looks up the event independently of the URL
/// context. Its rights come from its own context and parent appointment.
pub(super) async fn compute_permissions(
    call: &Call,
    event: &CalendarEventRow,
    viewer_id: i64,
) -> Result<EventPermissions, Fallback> {
    let (data, mut perm) = load_render_data(call, std::slice::from_ref(event), &[], Some(viewer_id), &[]).await?;
    let parent = event.parent_calendar_event_id.and_then(|id| data.parent_events.get(&id));
    let owner = parent.unwrap_or(event);
    let ag = (owner.context_type == "AppointmentGroup")
        .then(|| data.ag_rights.get(&owner.context_id)).flatten();
    let children = data.child_events.get(&event.id).is_some_and(|v| !v.is_empty());
    let user = Some(UserId(viewer_id));
    perm.ask(|p| {
        let g = |r| calendar_event_grants(p, event, parent, children, user, r, ag);
        // A reservation inherits the parent's read/delete rights. Its
        // manage right, however, belongs to its own participant context.
        let manages_reservation = parent.is_some() && ag.is_some()
            && ContextRef::from_type_id(&event.context_type, event.context_id)
                .is_some_and(|ctx| super::context_grants(p, ctx, user, "manage", None));
        EventPermissions {
            capacity: (event.context_type == "AppointmentGroup")
                .then(|| data.ags.get(&event.context_id).and_then(|a| a.participants_per_appointment))
                .flatten(),
            read: g("read"),
            read_child_events: g("read_child_events"),
            delete: g("delete"),
            manage: if parent.is_some() { manages_reservation } else { g("manage") },
            reserve: manages_reservation || g("reserve"),
            create: g("create"),
            update: g("update"),
            update_content: g("update_content"),
            effective: data.effective_context(event),
        }
    }).await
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

pub(super) struct SectionEvents {
    callbacks: super::events_api::ChildCallbacks,
    specs: Vec<super::events_api::ChildEventSpec>,
    sections: std::collections::HashMap<String, cdb::SectionCalRow>,
}

impl SectionEvents {
    async fn plan(
        call: &Call,
        viewer: i64,
        context: ContextRef,
        existing: &[CalendarEventRow],
        parent: &CalendarEventRow,
        zone: &CalTz,
    ) -> Result<Result<Option<Self>, Value>, Fallback> {
        let Some(specs) = super::events_api::parse_child_event_specs(
            &call.params, zone, call.ctx.clock.now_naive(), existing,
        )? else { return Ok(Ok(None)) };
        Self::from_specs(call, viewer, context, existing, parent, specs).await
    }

    pub(super) async fn from_specs(
        call: &Call,
        viewer: i64,
        context: ContextRef,
        existing: &[CalendarEventRow],
        parent: &CalendarEventRow,
        specs: Vec<super::events_api::ChildEventSpec>,
    ) -> Result<Result<Option<Self>, Value>, Fallback> {
        let pool = call.ctx.app.db.default_pool();
        match super::events_api::validate_child_event_specs(
            call, pool, viewer, context, existing, &specs,
        ).await? {
            Ok(sections) => {
                let callbacks = super::events_api::ChildCallbacks::plan(
                    call, viewer, &specs, &sections, existing, parent.description.as_deref(), parent.root_account_id,
                ).await?;
                Ok(Ok(Some(Self { specs, sections, callbacks })))
            }
            Err(errors) => Ok(Err(json!({ "errors": errors }))),
        }
    }

    pub(super) async fn apply(
        self,
        call: &Call,
        event: &CalendarEventRow,
        viewer: i64,
        zone: &CalTz,
    ) -> Result<CalendarEventRow, Fallback> {
        let (event, inserted, updated) = super::events_api::replace_child_events(
            call.ctx.app.db.default_pool(), event, viewer, zone, &self.specs, &self.sections,
            call.ctx.clock.now_naive(),
        ).await?;
        self.callbacks.apply(call, &inserted, &updated).await?;
        Ok(event)
    }
}

async fn invalid_form(
    call: &Call,
    parts: &axum::http::request::Parts,
    resolved: &ResolvedCtx,
    created: Option<&CalendarEventRow>,
) -> Outcome {
    let mut req = crate::page::Req::from_parts(call.ctx.clone(), parts);
    if let Some(event) = created {
        let key = format!("{}_id", resolved.ctx_ref.context_type().to_lowercase());
        let path = std::collections::HashMap::from([(key, resolved.ctx_ref.id().to_string())]);
        Box::pin(super::pages::calendar_event_form_page(
            req, parts.headers.clone(), path, false, Some(event),
        )).await
    } else {
        // update renders :edit on error, but only the :new template exists.
        Box::pin(crate::page::error_pages::render_missing_template_at(
            &mut req, &parts.headers, resolved.error_at(),
        )).await
    }
}

/// AssetUserAccess looks up the asset through the request context.
pub(super) fn access_title<'a>(event: &'a CalendarEventRow, kind: &str, id: i64) -> Option<&'a str> {
    if event.context_type == kind && event.context_id == id { event.title.as_deref() } else { None }
}

fn set_capacity(
    event: &mut CalendarEventRow,
    params: &indexmap::IndexMap<String, Param>,
    group_limit: Option<i32>,
    resolved: &ResolvedCtx,
) -> Result<(), Fallback> {
    let Some(limit) = params.get("participants_per_appointment") else { return Ok(()) };
    if matches!(limit, Param::List(_) | Param::Hash(_)) {
        return Ok(());
    }
    if event.context_type != "AppointmentGroup" {
        // create assigns the submitted attributes before setting context.
        crate::after_write::note_error_at(resolved.before_format());
        let receiver = if event.id == 0 { "nil".into() } else { format!("an instance of {}", event.context_type) };
        return Err(Fallback::raised(
            "NoMethodError",
            format!("undefined method 'participants_per_appointment' for {receiver}"),
        ));
    }
    let parsed = limit.text().filter(|s| !s.trim().is_empty()).map(|s| s.trim().parse::<i32>().unwrap_or(0));
    let reset = event.override_participants_per_appointment == Some(true)
        && !matches!(limit, Param::Str(_)) && parsed == group_limit;
    event.override_participants_per_appointment = Some(!reset);
    event.participants_per_appointment = if reset { None } else { parsed };
    Ok(())
}

const CONF_KEY: &str = "calendar_event[web_conference]";

type ConferenceErrors = Option<(Vec<(&'static str, &'static str, &'static str)>, Option<&'static str>)>;

/// The save's errors: the autosaved conference's, the event's own, then
/// `validate_conference_visibility`'s.
fn web_save_errors(title: Option<&str>, comments: Option<&str>, conference: ConferenceErrors) -> Option<Value> {
    let event = match web_validation_errors(title, comments) {
        Some(Value::Object(mut m)) => match m.remove("errors") {
            Some(Value::Object(e)) => e,
            _ => Map::new(),
        },
        _ => Map::new(),
    };
    match conference {
        Some((errors, visibility)) => Some(super::events_api::merge_conference_errors(&errors, event, visibility)),
        None if event.is_empty() => None,
        None => Some(json!({ "errors": event })),
    }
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
    parts: axum::http::request::Parts,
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
    let pool = call.ctx.app.db.default_pool();
    use crate::routes::groups_collab::conf_writes::{self as cw, EventConference};
    // `calendar_event_params` runs `find_or_initialize_conference(@context, ...)`
    // before the event's authorization
    let conf_ectx = if super::events_api::has_nonempty_web_conference(&call.params) {
        let ec = cw::event_ctx(&call, resolved.ctx_ref.context_type(), resolved.ctx_ref.id()).await?;
        cw::event_conference_pre_auth(&call, ec, CONF_KEY, false, json_fmt).await?;
        Some(ec)
    } else {
        None
    };


    let now = call.ctx.clock.now_naive();
    let mut temp = CalendarEventRow {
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
        rrule: cal_param_str(ce_pairs, "rrule").map(str::to_owned),
        series_uuid: cal_param_str(ce_pairs, "series_uuid").filter(|v| !v.is_empty()).map(str::to_owned),
        series_head: None,
        blackout_date: cal_param_bool(ce_pairs, "blackout_date"),
    };
    set_capacity(&mut temp, ce_pairs, None, &resolved)?;
    let (_data, mut perm) = load_render_data(&call, std::slice::from_ref(&temp), &[], Some(viewer_id), &[]).await?;
    let can_create = perm
        .ask(|p| calendar_event_grants(p, &temp, None, false, Some(UserId(viewer_id)), "create", None))
        .await?;
    if !can_create {
        return web_unauth(&call, &resolved, json_fmt, xhr);
    }
    let mut conference_errors = None;
    let conference = match conf_ectx {
        None => None,
        Some(ec) => match cw::prepare_event_conference(&call, ec, CONF_KEY, None, None, None, None).await? {
            EventConference::Detach => None,
            EventConference::Respond(_) => return web_unauth(&call, &resolved, json_fmt, xhr),
            EventConference::Invalid(errors) => {
                conference_errors = Some((errors, None));
                None
            }
            EventConference::Plan(plan) if plan.visibility_error.is_some() => {
                conference_errors = Some((Vec::new(), plan.visibility_error));
                None
            }
            EventConference::Plan(plan) => {
                cw::event_conference_precheck(&call, plan.conference_ctx()).await?;
                Some(plan)
            }
        },
    };

    // `LinkedAttachmentHandler` after the save
    let associations = super::plan_event_associations(
        &call,
        temp.description.as_deref(),
        None,
        (resolved.ctx_ref.context_type(), resolved.ctx_ref.id()),
        Some(resolved.root_account_id),
    )
    .await?;
    if let Some(errs) = web_save_errors(temp.title.as_deref(), temp.comments.as_deref(), conference_errors) {
        if json_fmt {
            return Ok(finish_web(
                call.error(crate::api::ApiError::Json(StatusCode::BAD_REQUEST, errs)),
                xhr,
            ));
        }
        return invalid_form(&call, &parts, &resolved, Some(&temp)).await;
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

    let sections = match SectionEvents::plan(&call, viewer_id, resolved.ctx_ref, &[], &temp, &req_tz).await? {
        Ok(plan) => plan,
        Err(errors) if json_fmt => return Ok(finish_web(call.enc.render(StatusCode::BAD_REQUEST, errors), xhr)),
        Err(_) => return invalid_form(&call, &parts, &resolved, Some(&temp)).await,
    };
    let new_event = if temp.series_uuid.is_some() || sections.as_ref().is_some_and(|plan| !plan.specs.is_empty()) {
        None
    } else {
        super::events_api::plan_new_event_created(&call, resolved.ctx_ref, viewer_id).await?
    };
    // `belongs_to :web_conference, autosave: true` saves it before the event
    let conf_id = match &conference {
        Some(plan) => Some(cw::save_event_conference(&call, plan).await?),
        None => None,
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
            rrule: temp.rrule.as_deref(),
            series_uuid: temp.series_uuid.as_deref(),
            series_head: None,
            blackout_date: temp.blackout_date,
            now,
        },
    )
    .await
    .map_err(|e| if conf_id.is_some() { Fallback::after_write(e) } else { e.into() })?;
    let mut created = created;
    if let Some(id) = conf_id {
        cdb::set_calendar_event_web_conference(pool, created.id, Some(id)).await.map_err(Fallback::after_write)?;
        created.web_conference_id = Some(id);
    }
    associations.apply(&crate::user_content::Req::from(&call), created.id).await.map_err(Fallback::after_write)?;
    let created = match sections {
        Some(plan) => plan.apply(&call, &created, viewer_id, &req_tz).await.map_err(Fallback::after_write)?,
        None => created,
    };
    // each section event copies the conference and syncs it, then the event's own
    // `sync_conference` (a new event's title and start count as changed)
    if let (Some(id), Some(plan)) = (conf_id, &conference) {
        let children = cdb::calendar_events_by_parent_ids(pool, &[created.id]).await.map_err(Fallback::after_write)?;
        for row in &children {
            cdb::set_calendar_event_web_conference(pool, row.id, Some(id)).await.map_err(Fallback::after_write)?;
            let title = row.title.clone().unwrap_or_default();
            let start = row.start_at.is_some().then_some(row.start_at);
            cw::sync_event_conference_in(&call, id, plan.loaded(), plan.moved_to(), Some(&title), start).await.map_err(Fallback::after_write)?;
        }
        if children.is_empty() {
            let title = created.title.clone().unwrap_or_default();
            let start = created.start_at.is_some().then_some(created.start_at);
            cw::sync_event_conference_in(&call, id, plan.loaded(), plan.moved_to(), Some(&title), start).await.map_err(Fallback::after_write)?;
        } else {
            // `cache_child_event_ranges!` reloaded the event: no saved changes,
            // and the conference as its row loads
            let (_, loaded) = cw::attached_conference(&call, id).await.map_err(Fallback::after_write)?;
            cw::sync_event_conference(&call, id, loaded, None, None).await.map_err(Fallback::after_write)?;
        }
    }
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
    parts: axum::http::request::Parts,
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
    let rights = compute_permissions(&call, &event, viewer_id).await?;
    if !rights.update {
        return web_unauth(&call, &resolved, json_fmt, xhr);
    }

    let old_description = event.description.clone();
    let previous = event.clone();
    let existing = cdb::calendar_events_by_parent_ids(pool, &[event.id]).await?;
    let ce_pairs = match call.params.value("calendar_event") {
        Some(Param::Hash(h)) => h,
        None | Some(Param::Null) => return Err(Fallback::parameter_missing_at(resolved.error_at())),
        Some(other) => return Err(Fallback::no_method_on("permit", other)),
    };
    // `calendar_event_params`: `find_or_initialize_conference(@context, ...)`,
    // then `authorize_user_for_conference`
    use crate::routes::groups_collab::conf_writes::{self as cw, EventConference};
    let mut conference_errors: ConferenceErrors = None;
    let conference = match ce_pairs.get("web_conference") {
        None => None,
        Some(_) => {
            let ec = cw::event_ctx(&call, resolved.ctx_ref.context_type(), resolved.ctx_ref.id()).await?;
            match cw::prepare_event_conference(&call, ec, CONF_KEY, None, None, event.web_conference_id, Some(raw_id)).await? {
                EventConference::Respond(_) => return web_unauth(&call, &resolved, json_fmt, xhr),
                EventConference::Invalid(errors) => {
                    conference_errors = Some((errors, None));
                    None
                }
                EventConference::Plan(plan) if plan.visibility_error.is_some() => {
                    conference_errors = Some((Vec::new(), plan.visibility_error));
                    None
                }
                other => Some(other),
            }
        }
    };
    let date_changed = super::events_api::plan_event_date_changed(&call, raw_id).await?;

    let user_row = cdb::users_by_ids(pool, &[viewer_id]).await?.pop();
    let root_tz = canvas_db::accounts::layout(pool, call.ctx.domain_root_account.id).await?;
    let req_tz = CalTz::for_request(
        user_row.as_ref().and_then(|u| u.time_zone.as_deref()),
        root_tz.as_ref().and_then(|r| r.default_time_zone.as_deref()),
    )?;

    if ce_pairs.contains_key("participants_per_appointment") {
        let group_limit = if event.context_type == "AppointmentGroup" {
            cdb::appointment_group_by_id(pool, event.context_id).await?.and_then(|a| a.participants_per_appointment)
        } else {
            None
        };
        set_capacity(&mut event, ce_pairs, group_limit, &resolved)?;
    }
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
    // a child event's `populate_with_parent_event` (before_save, after the
    // conference's autosave) assigns the parent's conference
    let parent = match event.parent_calendar_event_id {
        Some(id) => cdb::calendar_event_by_id(pool, id).await?,
        None => None,
    };
    if let Some(errs) = web_save_errors(event.title.as_deref(), event.comments.as_deref(), conference_errors) {
        if json_fmt {
            return Ok(finish_web(
                call.error(crate::api::ApiError::Json(StatusCode::BAD_REQUEST, errs)),
                xhr,
            ));
        }
        return invalid_form(&call, &parts, &resolved, None).await;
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

    if cal_param_has(ce_pairs, "rrule") {
        event.rrule = cal_param_str(ce_pairs, "rrule").map(str::to_owned);
    }
    if cal_param_has(ce_pairs, "series_uuid") {
        event.series_uuid = cal_param_str(ce_pairs, "series_uuid").filter(|v| !v.is_empty()).map(str::to_owned);
    }
    let context = ContextRef::from_type_id(event.context_type.as_str(), event.context_id)
        .ok_or(Fallback::NOT_FOUND)?;
    let sections = match SectionEvents::plan(&call, viewer_id, context, &existing, &event, &req_tz).await? {
        Ok(plan) => plan,
        Err(errors) if json_fmt => return Ok(finish_web(call.enc.render(StatusCode::BAD_REQUEST, errors), xhr)),
        Err(_) => return invalid_form(&call, &parts, &resolved, None).await,
    };
    // CalendarEvent#default_values restricts inherited fields on children
    // and preserves the appointment group's title and locations on slots.
    if let Some(parent) = &parent {
        event.title.clone_from(&parent.title);
        event.description.clone_from(&parent.description);
        event.location_name.clone_from(&parent.location_name);
        event.location_address.clone_from(&parent.location_address);
        event.important_dates = parent.important_dates;
        if event.workflow_state == "locked" {
            event.start_at = parent.start_at;
            event.end_at = parent.end_at;
        }
    } else if event.context_type == "AppointmentGroup" {
        event.title.clone_from(&previous.title);
        event.location_name.clone_from(&previous.location_name);
        event.location_address.clone_from(&previous.location_address);
    }
    let now = call.ctx.clock.now_naive();
    event.user_id.get_or_insert(viewer_id);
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
    // the conference `sync_conference` saves: its context and loaded class
    let parent_conf = parent.as_ref().map(|p| p.web_conference_id);
    let attached = match parent_conf {
        Some(Some(id)) => Some(cw::attached_conference(&call, id).await?),
        Some(None) => None,
        None => match &conference {
            Some(EventConference::Plan(plan)) => Some((plan.conference_ctx(), plan.loaded())),
            Some(_) => None,
            None => match event.web_conference_id {
                Some(id) => Some(cw::attached_conference(&call, id).await?),
                None => None,
            },
        },
    };
    if let Some((ec, _)) = attached {
        cw::event_conference_precheck(&call, ec).await?;
    }
    // the autosave, then the event's save
    let conf_id = match &conference {
        Some(EventConference::Plan(plan)) => Some(cw::save_event_conference(&call, plan).await?),
        Some(_) => None,
        None => event.web_conference_id,
    };
    let conf_id = parent_conf.unwrap_or(conf_id);
    let moved_to = match (&conference, parent_conf) {
        (Some(EventConference::Plan(plan)), None) => plan.moved_to(),
        _ => None,
    };
    let mut updated = cdb::update_calendar_event_row(pool, &event, now).await.map_err(Fallback::after_write)?;
    if conf_id != previous.web_conference_id {
        cdb::set_calendar_event_web_conference(pool, updated.id, conf_id).await.map_err(Fallback::after_write)?;
        updated.web_conference_id = conf_id;
    }
    if let Some(a) = &associations {
        a.apply(&crate::user_content::Req::from(&call), updated.id).await.map_err(Fallback::after_write)?;
    }
    // `after_update :sync_child_events` runs before the after_saves
    if !existing.is_empty() {
        cdb::sync_child_events_from_parent(pool, &updated).await.map_err(Fallback::after_write)?;
    }
    let prior_children: std::collections::HashMap<i64, CalendarEventRow> =
        cdb::calendar_events_by_parent_ids(pool, &[updated.id]).await.map_err(Fallback::after_write)?.into_iter().map(|c| (c.id, c)).collect();
    let applied_sections = sections.is_some();
    let updated = match sections {
        Some(plan) => plan.apply(&call, &updated, viewer_id, &req_tz).await.map_err(Fallback::after_write)?,
        None => updated,
    };
    // `replace_child_events` (each child copies the conference and syncs it),
    // the event's own `sync_conference`, then `sync_child_events`
    if let (Some(id), Some((_, loaded))) = (updated.web_conference_id, attached) {
        let children = if applied_sections {
            cdb::calendar_events_by_parent_ids(pool, &[updated.id]).await.map_err(Fallback::after_write)?
        } else {
            Vec::new()
        };
        let (mut loaded, mut moved_to) = (loaded, moved_to);
        for child in &children {
            let before = prior_children.get(&child.id);
            if before.and_then(|b| b.web_conference_id) != Some(id) {
                cdb::set_calendar_event_web_conference(pool, child.id, Some(id)).await.map_err(Fallback::after_write)?;
            }
            let title = (before.is_none_or(|b| b.title != child.title)).then(|| child.title.as_deref().unwrap_or_default());
            let start = before.is_none_or(|b| b.start_at != child.start_at).then_some(child.start_at);
            cw::sync_event_conference_in(&call, id, loaded, moved_to, title, start).await.map_err(Fallback::after_write)?;
            // an updated child's `sync_parent_event` reloads the event
            if before.is_some_and(|b| b.start_at != child.start_at || b.end_at != child.end_at) {
                loaded = cw::attached_conference(&call, id).await.map_err(Fallback::after_write)?.1;
                moved_to = None;
            }
        }
        if children.is_empty() {
            let title = (updated.title != previous.title).then(|| updated.title.as_deref().unwrap_or_default());
            let start = (updated.start_at != previous.start_at).then_some(updated.start_at);
            cw::sync_event_conference_in(&call, id, loaded, moved_to, title, start).await.map_err(Fallback::after_write)?;
        } else {
            // `cache_child_event_ranges!` reloaded the event
            let (_, loaded) = cw::attached_conference(&call, id).await.map_err(Fallback::after_write)?;
            cw::sync_event_conference(&call, id, loaded, None, None).await.map_err(Fallback::after_write)?;
        }
    }
    if dates_touched && let Some(parent) = &parent && parent.context_type != "AppointmentGroup" {
        cdb::cache_child_event_ranges(pool, parent.id).await.map_err(Fallback::after_write)?;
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
        access_title(&updated, resolved.ctx_ref.context_type(), resolved.ctx_ref.id()),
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
    parts: axum::http::request::Parts,
    body: axum::body::Bytes,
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
    if !compute_permissions(&call, &event, viewer_id).await?.delete {
        return web_unauth(&call, &resolved, json_fmt, xhr);
    }
    let parent = match event.parent_calendar_event_id {
        Some(id) => cdb::calendar_event_by_id(pool, id).await?,
        None => None,
    };
    let owner = parent.as_ref().unwrap_or(&event);
    let ag = (owner.context_type == "AppointmentGroup").then_some(owner.context_id);
    let children = cdb::calendar_events_by_parent_ids(pool, &[event.id]).await?;
    let (deleted, _) = super::events_api::delete_event_tree(
        pool, &event, &children, parent.as_ref(), ag, None, call.ctx.clock.now_naive(),
    ).await?;

    // The after-commit appointment_deleted_for_user broadcast accesses
    // @updating_user.name. Only the API controller sets that user.
    if ag.is_some() && (parent.is_some() || !children.is_empty()) {
        let err = crate::after_write::RubyError {
            class: "NoMethodError",
            message: "undefined method 'name' for nil".into(),
        };
        crate::after_write::note_error(&err, &err);
        crate::after_write::note_error_at(resolved.before_format());
        return Ok(crate::page::error_pages::raised(
            &call.ctx.app, parts, axum::body::Body::from(body), true,
        ).await);
    }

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
