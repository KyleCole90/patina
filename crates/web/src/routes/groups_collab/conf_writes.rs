//! `ConferencesController#create` and `#close` (JSON, from `ui/features/conferences`).
//!
//! Ported for the Wimba and BigBlueButton plugins: creating a conference makes no plugin
//! API call (BigBlueButton fetches recordings only once a meeting key exists). Anything
//! that would create a calendar event, notify invitees, enqueue invites, or ask the
//! plugin whether a meeting is running stays with Rails.

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::yaml::{self, RubyValue};
use canvas_db::groups_collab_store::{self as gdb, ConferenceRow, NewConference};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::UserId;
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::{ContextObj, Outcome, api_prologue, find_course, find_group, local_id, proxy_with_reason, viewer_id};
use crate::AppState;
use crate::api::{self, Call, Fallback, Param};
use crate::routes::courses::{Perm, accept_language, unauthorized};

/// `WebConference::MAX_DURATION` (minutes).
const MAX_DURATION: f64 = 99_999_999.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Course,
    Group,
}

/// A conference plugin the port models.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Plugin {
    Wimba,
    BigBlueButton,
}

impl Plugin {
    fn from_type(t: &str) -> Option<Plugin> {
        match t {
            "Wimba" => Some(Plugin::Wimba),
            "BigBlueButton" => Some(Plugin::BigBlueButton),
            _ => None,
        }
    }
    fn plugin_name(self) -> &'static str {
        match self {
            Plugin::Wimba => "wimba",
            Plugin::BigBlueButton => "big_blue_button",
        }
    }
    fn class_name(self) -> &'static str {
        match self {
            Plugin::Wimba => "WimbaConference",
            Plugin::BigBlueButton => "BigBlueButtonConference",
        }
    }
    /// `has_advanced_settings`: `respond_to?(:admin_settings_url)`.
    fn has_advanced_settings(self) -> i64 {
        match self {
            Plugin::Wimba => 1,
            Plugin::BigBlueButton => 0,
        }
    }
    /// `user_setting_fields`, in declaration order, with `type: :boolean` or not.
    fn user_setting_fields(self) -> &'static [(&'static str, bool)] {
        match self {
            Plugin::Wimba => &[],
            Plugin::BigBlueButton => &[
                ("record", true),
                ("scheduled_date", false),
                ("create_time", false),
                ("share_webcam", true),
                ("share_microphone", true),
                ("send_public_chat", true),
                ("send_private_chat", true),
                ("enable_waiting_room", true),
                ("share_other_webcams", true),
            ],
        }
    }
}

/// One `settings` value the port writes.
#[derive(Clone, Debug, PartialEq)]
enum Setting {
    Str(String),
    Bool(bool),
    Nil,
}

impl Setting {
    fn ruby(&self) -> RubyValue {
        match self {
            Setting::Str(s) => RubyValue::Str(s.clone()),
            Setting::Bool(b) => RubyValue::Bool(*b),
            Setting::Nil => RubyValue::Nil,
        }
    }
    fn json(&self) -> Value {
        match self {
            Setting::Str(s) => json!(s),
            Setting::Bool(b) => json!(b),
            Setting::Nil => Value::Null,
        }
    }
}

fn settings_ruby(settings: &[(&str, Setting)]) -> RubyValue {
    RubyValue::Hash(settings.iter().map(|(k, v)| (RubyValue::Symbol((*k).to_string()), v.ruby())).collect())
}

fn wants_json(req: &Request) -> bool {
    req.uri().path().ends_with(".json")
        || req
            .headers()
            .get(axum::http::header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|a| a.contains("application/json"))
}

pub async fn course_create(State(app): State<AppState>, Path(ctx): Path<String>, req: Request) -> Response {
    serve_create(app, req, Kind::Course, ctx).await
}

pub async fn group_create(State(app): State<AppState>, Path(ctx): Path<String>, req: Request) -> Response {
    serve_create(app, req, Kind::Group, ctx).await
}

pub async fn course_close(
    State(app): State<AppState>,
    Path((ctx, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    if !wants_json(&req) {
        return proxy_with_reason(app, req, "conferences web write / BBB plugin").await;
    }
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| close_action(call, ctx, id, lang)).await
}

async fn serve_create(app: AppState, req: Request, kind: Kind, ctx: String) -> Response {
    if !wants_json(&req) {
        return proxy_with_reason(app, req, "conferences web write / BBB plugin").await;
    }
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| create_action(call, kind, ctx, lang)).await
}

/// The conference's context, with what the policy and serializers need.
struct Ctx {
    kind: Kind,
    id: i64,
    root_account_id: i64,
    /// The course a group belongs to (or the course itself).
    course_id: Option<i64>,
    short_name: Option<String>,
}

impl Ctx {
    fn type_name(&self) -> &'static str {
        match self.kind {
            Kind::Course => "Course",
            Kind::Group => "Group",
        }
    }
    fn path(&self) -> String {
        match self.kind {
            Kind::Course => format!("/courses/{}", self.id),
            Kind::Group => format!("/groups/{}", self.id),
        }
    }
    fn code(&self) -> String {
        match self.kind {
            Kind::Course => format!("course_{}", self.id),
            Kind::Group => format!("group_{}", self.id),
        }
    }
}

/// Context rights the conference policy reads.
struct Rights {
    read: bool,
    create_conferences: bool,
    content_add: bool,
    content_edit: bool,
    content_delete: bool,
}

async fn load_ctx(call: &Call, kind: Kind, raw: &str) -> Result<(Ctx, Rights), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(call).expect("require_user");
    let names = [
        "read",
        "create_conferences",
        "manage_course_content_add",
        "manage_course_content_edit",
        "manage_course_content_delete",
    ];
    match kind {
        Kind::Course => {
            let course = find_course(call, raw)
                .await?
                .map_err(|_| Fallback("conferences web context not found"))?;
            let short_name = gdb::course_code(pool, course.id).await?;
            let ctx = ContextObj::Course(course.clone());
            let mut perm = Perm::load(call, &ctx.scope(Some(me))).await?;
            let r = perm
                .ask(|p| names.map(|n| ctx.grants(p, Some(UserId(me)), n)))
                .await?;
            Ok((
                Ctx {
                    kind,
                    id: course.id,
                    root_account_id: course.root_account_id,
                    course_id: Some(course.id),
                    short_name,
                },
                rights(r),
            ))
        }
        Kind::Group => {
            let group = find_group(call, raw)
                .await?
                .map_err(|_| Fallback("conferences web context not found"))?;
            let scope = GroupScope {
                users: vec![UserId(me)],
                groups: vec![group.id],
                ..Default::default()
            };
            let mut perm = Perm::load(call, &scope).await?;
            let r = perm
                .ask(|p| {
                    let pg = &p.facts.group_facts.groups[&group.id];
                    names.map(|n| p.grants(pg, Some(UserId(me)), n))
                })
                .await?;
            Ok((
                Ctx {
                    kind,
                    id: group.id,
                    root_account_id: group.root_account_id,
                    course_id: (group.context_type == "Course").then_some(group.context_id),
                    short_name: group.name.clone(),
                },
                rights(r),
            ))
        }
    }
}

fn rights(r: [bool; 5]) -> Rights {
    Rights {
        read: r[0],
        create_conferences: r[1],
        content_add: r[2],
        content_edit: r[3],
        content_delete: r[4],
    }
}

/// `require_config` and `reject_student_view_student`, plus the LTI conference placement
/// the port doesn't model.
async fn prologue(call: &Call) -> Result<Vec<String>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(call).expect("require_user");
    let plugins: Vec<String> = gdb::enabled_conference_plugins(pool)
        .await?
        .into_iter()
        .map(|p| p.name)
        .collect();
    if plugins.is_empty() {
        return Err(Fallback("conferences require_config redirect"));
    }
    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .ok_or(Fallback("no site admin"))?
        .id;
    if super::feature_enabled(call, canvas_db::feature_flags::ContextRef::Account(site_admin), "conference_selection_lti_placement")
        .await?
    {
        return Err(Fallback("conference_selection_lti_placement enabled"));
    }
    if gdb::user_has_student_view_enrollment(pool, me).await? {
        return Err(Fallback("conferences student view"));
    }
    Ok(plugins)
}

fn param_text<'a>(call: &'a Call, name: &str) -> Result<Option<&'a str>, Fallback> {
    match call.params.value(name) {
        None | Some(Param::Null) => Ok(None),
        Some(p @ (Param::Str(_) | Param::Num(_) | Param::Bool(_))) => Ok(p.text()),
        Some(_) => Err(Fallback("web_conference param shape")),
    }
}

async fn create_action(call: Call, kind: Kind, raw_ctx: String, lang: Option<String>) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    if call.params.has("become_user_id") {
        return Err(Fallback("become_user_id masquerade confirmation"));
    }
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");
    let (ctx, r) = load_ctx(&call, kind, &raw_ctx).await?;
    let plugins = prologue(&call).await?;
    if !r.create_conferences {
        return Ok(unauthorized(&call));
    }

    // `params[:web_conference]`
    if !matches!(call.params.value("web_conference"), Some(Param::Hash(_))) {
        return Err(Fallback("web_conference param shape"));
    }
    let calendar_event = param_text(&call, "web_conference[calendar_event]")?;
    if crate::routes::submissions::value_to_boolean(calendar_event) {
        return Err(Fallback("web_conference create calendar_event"));
    }
    for unported in ["start_at", "end_at", "sync_attendees", "lti_settings"] {
        let name = format!("web_conference[{unported}]");
        // the UI posts `URLSearchParams({start_at: null})`, i.e. "null", which casts to nil
        if call.params.value(&name).is_some_and(|p| !matches!(p.text(), Some("" | "null"))) {
            return Err(Fallback("web_conference start_at/end_at or sync_attendees"));
        }
    }
    let plugin = param_text(&call, "web_conference[conference_type]")?
        .and_then(Plugin::from_type)
        .filter(|p| plugins.iter().any(|n| n == p.plugin_name()))
        .ok_or(Fallback("web_conference type without a modeled plugin"))?;
    let conference_type = match plugin {
        Plugin::Wimba => "Wimba",
        Plugin::BigBlueButton => "BigBlueButton",
    };

    let title = match param_text(&call, "web_conference[title]")?.filter(|t| !t.trim().is_empty()) {
        Some(t) => t.to_string(),
        None => match kind {
            Kind::Course => "Course Web Conference".to_string(),
            Kind::Group => "Group Web Conference".to_string(),
        },
    };
    if title.chars().count() > 255 {
        return Err(Fallback("web_conference validation error"));
    }
    let description = param_text(&call, "web_conference[description]")?.map(str::to_string);
    if description.as_ref().is_some_and(|d| d.len() > 64 * 1024) {
        return Err(Fallback("web_conference validation error"));
    }
    let duration = match param_text(&call, "web_conference[duration]")? {
        None | Some("") => None,
        Some(raw) => {
            let d: f64 = raw.trim().parse().map_err(|_| Fallback("web_conference validation error"))?;
            if !(0.0..=MAX_DURATION).contains(&d) {
                return Err(Fallback("web_conference validation error"));
            }
            Some(d)
        }
    };
    // `long_running?` makes `:resume` ask the plugin whether the meeting is active
    if duration.is_none() {
        return Err(Fallback("web_conference long_running active? check"));
    }

    // `settings`: `default_return_url`, then `merge_user_settings` on the first save
    let mut settings: Vec<(&str, Setting)> =
        vec![("default_return_url", Setting::Str(format!("{}{}", call.origin, ctx.path())))];
    // `merge_user_settings` runs only when `user_settings=` was assigned: without it the
    // getter reads `WebConference.user_setting_fields` (the built base class), which is empty
    let has_user_settings = matches!(call.params.value("web_conference[user_settings]"), Some(Param::Hash(_)));
    for (name, boolean) in plugin.user_setting_fields().iter().filter(|_| has_user_settings) {
        let raw = match call.params.value(&format!("web_conference[user_settings][{name}]")) {
            None | Some(Param::Null) => None,
            Some(p) => Some(p.text().ok_or(Fallback("web_conference param shape"))?),
        };
        let v = if *boolean {
            Setting::Bool(raw.is_some_and(|s| matches!(s, "1" | "on" | "true")))
        } else if raw.is_some() {
            return Err(Fallback("web_conference user setting with a raw value"));
        } else {
            Setting::Nil
        };
        settings.push((name, v));
    }

    // `member_ids`
    let remove_observers = param_text(&call, "observers[remove]")? == Some("1");
    let user_param = call.params.value("user");
    let member_ids: Vec<i64> = if remove_observers {
        let Some(course_id) = ctx.course_id.filter(|_| kind == Kind::Course) else {
            return Err(Fallback("web_conference remove observers outside a course"));
        };
        let observers = gdb::course_observer_ids(pool, course_id).await?;
        gdb::course_user_ids(pool, course_id)
            .await?
            .into_iter()
            .filter(|u| !observers.contains(u))
            .chain(std::iter::once(me))
            .collect()
    } else if let Some(Param::Hash(h)) = user_param.filter(|_| param_text(&call, "user[all]").ok().flatten() != Some("1")) {
        h.iter()
            .filter(|(_, v)| v.text() == Some("1"))
            .map(|(k, _)| api::paginate::ruby_to_i(k))
            .collect()
    } else if user_param.is_some_and(|p| !matches!(p, Param::Hash(_) | Param::Null)) {
        return Err(Fallback("web_conference param shape"));
    } else {
        match kind {
            Kind::Course => gdb::course_user_ids(pool, ctx.id).await?,
            Kind::Group => gdb::group_user_ids(pool, ctx.id).await?,
        }
    };
    // `invite_all = !params[:user] || params[:user][:all] || remove_observers`
    let invite_all = user_param.is_none()
        || crate::routes::submissions::value_to_boolean(param_text(&call, "user[all]")?)
        || remove_observers;

    // `invite_users_from_context(member_ids)`: participating members, minus existing invitees
    let invitees: Vec<i64> = match (kind, ctx.course_id) {
        (Kind::Course, _) => gdb::course_participating_user_ids(pool, ctx.id, &member_ids).await?,
        (Kind::Group, Some(course_id)) => {
            gdb::group_participating_user_ids_in_course(pool, ctx.id, course_id, &member_ids).await?
        }
        (Kind::Group, None) => return Err(Fallback("account group conference")),
    };
    if invitees.len() as i64 > 100 {
        return Err(Fallback("web_conference invite_users_from_context delayed"));
    }
    let new_invitees = invitees.iter().any(|u| *u != me);
    if new_invitees && gdb::notification_exists(pool, "Web Conference Invitation").await? {
        return Err(Fallback("web_conference invitation notification"));
    }

    let now = call.ctx.clock.now_naive();
    let uuid = securish_uuid();
    let context_code = ctx.code();
    let first_settings = yaml::encode_ruby(&settings_ruby(&settings));
    let mut tx = pool.begin().await?;
    let conf_id = gdb::insert_web_conference(
        &mut tx,
        &NewConference {
            title: &title,
            conference_type,
            class_name: plugin.class_name(),
            context_type: ctx.type_name(),
            context_id: ctx.id,
            user_id: me,
            description: description.as_deref(),
            duration,
            uuid: &uuid,
            context_code: &context_code,
            settings: &first_settings,
            root_account_id: ctx.root_account_id,
            now,
        },
    )
    .await?;

    // `on_create_send_to_streams { [user_id] }` (no participants yet)
    let data = StreamData {
        id: conf_id,
        title: &title,
        conference_type,
        ctx: &ctx,
        user_id: me,
        description: description.as_deref(),
        duration,
        now,
        uuid: &uuid,
        context_code: &context_code,
        settings: &settings,
        user_short_name: gdb::user_short_name(pool, me).await?,
    }
    .yaml();
    gdb::insert_conference_stream_item(&mut tx, conf_id, ctx.type_name(), ctx.id, &data, me, now).await?;

    // `add_initiator(@current_user)`, then the invitees (`add_user` keeps the row, changes its type)
    gdb::upsert_conference_participant(&mut tx, conf_id, me, "initiator", ctx.root_account_id, now).await?;
    for uid in &invitees {
        gdb::upsert_conference_participant(&mut tx, conf_id, *uid, "invitee", ctx.root_account_id, now).await?;
    }
    settings.push(("invite_all", Setting::Bool(invite_all)));
    if remove_observers {
        settings.push(("remove_observers", Setting::Bool(true)));
    }
    let second_settings = yaml::encode_ruby(&settings_ruby(&settings));
    gdb::update_conference_settings(&mut tx, conf_id, &second_settings, ctx.type_name(), ctx.id, now).await?;
    tx.commit().await?;

    let conf = gdb::find_context_conference(pool, ctx.type_name(), ctx.id, conf_id)
        .await?
        .ok_or(Fallback("conference vanished"))?;
    let body = conference_json(&call, &ctx, &r, &conf, plugin, &settings, false).await?;
    Ok(call.json(body))
}

async fn close_action(call: Call, raw_ctx: String, raw_id: String, lang: Option<String>) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    if call.params.has("become_user_id") {
        return Err(Fallback("become_user_id masquerade confirmation"));
    }
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");
    let conf_id = local_id(&raw_id)?;
    let (ctx, r) = load_ctx(&call, Kind::Course, &raw_ctx).await?;
    prologue(&call).await?;
    let Some(conf) = gdb::find_context_conference(pool, "Course", ctx.id, conf_id).await? else {
        return Err(Fallback("conference not found"));
    };
    let plugin = conf
        .conference_type
        .as_deref()
        .and_then(Plugin::from_type)
        .filter(|p| *p == Plugin::Wimba)
        .ok_or(Fallback("conference close plugin API call"))?;
    // `:close`
    let can_close = r.create_conferences && (conf.user_id == Some(me) || r.content_delete);
    if !can_close {
        return Ok(unauthorized(&call));
    }
    let now = call.ctx.clock.now_naive();
    // `active?` without asking the plugin
    let active = if conf.ended_at.is_some_and(|e| now > e) {
        false
    } else if conf.start_at.is_some() && conf.end_at.is_none_or(|e| conf.start_at.is_some_and(|s| now > s) && now < e) {
        true
    } else if conf.ended_at.is_some_and(|e| now < e) {
        true
    } else {
        return Err(Fallback("conference active? plugin check"));
    };
    if !active {
        return Ok(call.json(json!({ "message": "conference is not active", "status": "bad_request" })));
    }
    if conf.duration.is_none() {
        return Err(Fallback("web_conference long_running active? check"));
    }
    gdb::close_conference(pool, conf.id, "Course", ctx.id, now).await?;
    let mut closed = conf;
    closed.ended_at = Some(now);
    closed.start_at = closed.start_at.or(closed.started_at);
    closed.end_at = closed.end_at.or(Some(now));
    // `finished?` (`started_at && !active?`): closing ends it
    let finished = closed.started_at.is_some();
    let settings = Vec::new();
    let body = conference_json(&call, &ctx, &r, &closed, plugin, &settings, finished).await?;
    Ok(call.json(body))
}

/// `WebConference#as_json(permissions:, url:)`.
async fn conference_json(
    call: &Call,
    ctx: &Ctx,
    r: &Rights,
    c: &ConferenceRow,
    plugin: Plugin,
    settings: &[(&str, Setting)],
    finished: bool,
) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(call).expect("require_user");
    let parts = gdb::conference_participants(pool, c.id).await?;
    let user_ids: Vec<i64> = parts.iter().map(|(u, _)| *u).collect();
    let invitees: Vec<i64> =
        parts.iter().filter(|(_, t)| t.as_deref() == Some("invitee")).map(|(u, _)| *u).collect();
    let attendees: Vec<i64> =
        parts.iter().filter(|(_, t)| t.as_deref() == Some("attendee")).map(|(u, _)| *u).collect();
    let t = |v: Option<NaiveDateTime>| canvas_serializers::time(v);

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
    m.insert("start_at".into(), t(c.start_at));
    m.insert("end_at".into(), t(c.end_at));
    m.insert("has_advanced_settings".into(), json!(plugin.has_advanced_settings()));
    m.insert("invitees_ids".into(), json!(invitees));
    m.insert("attendees_ids".into(), json!(attendees));
    m.insert("has_calendar_event".into(), json!(i64::from(c.has_calendar_event)));
    m.insert("long_running".into(), json!(i64::from(c.duration.is_none())));
    let mut us = Map::new();
    for (name, _) in plugin.user_setting_fields() {
        let v = settings.iter().find(|(k, _)| k == name).map_or(Value::Null, |(_, v)| v.json());
        us.insert((*name).to_string(), v);
    }
    m.insert("user_settings".into(), Value::Object(us));
    m.insert("recordings".into(), json!([]));

    // the policy's rights, in declaration order
    let participant = user_ids.contains(&me);
    let cc = r.create_conferences;
    let read = (participant && r.read) || (cc && (r.content_add || r.content_delete || r.content_edit));
    let author = c.user_id == Some(me);
    m.insert(
        "permissions".into(),
        json!({
            "read": read,
            "join": read,
            "resume": false,
            "create": cc,
            "initiate": cc && (author || r.content_add),
            "close": cc && (author || r.content_delete),
            "delete": cc && r.content_delete,
            "manage_recordings": cc && r.content_edit,
            "update": cc && r.content_edit && !finished,
        }),
    );
    m.insert("url".into(), json!(format!("{}/conferences/{}", ctx.path(), c.id)));
    m.insert("join_url".into(), Value::Null);
    Ok(Value::Object(m))
}

/// `CanvasSlug.generate_securish_uuid`: 40 characters of `[A-Za-z0-9]`.
fn securish_uuid() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut bytes = [0u8; 40];
    let _ = getrandom::fill(&mut bytes);
    bytes.iter().map(|b| ALPHABET[(*b as usize) % ALPHABET.len()] as char).collect()
}

/// `StreamItem#generate_data` for a new conference: its attributes, `users`,
/// `context_short_name`, `user_short_name`, and `type` (the built class, `WebConference`).
struct StreamData<'a> {
    id: i64,
    title: &'a str,
    conference_type: &'a str,
    ctx: &'a Ctx,
    user_id: i64,
    description: Option<&'a str>,
    duration: Option<f64>,
    now: NaiveDateTime,
    uuid: &'a str,
    context_code: &'a str,
    settings: &'a [(&'a str, Setting)],
    user_short_name: Option<String>,
}

impl StreamData<'_> {
    fn yaml(&self) -> String {
        let s = |v: &str| RubyValue::Str(v.to_string());
        let opt = |v: Option<&str>| v.map_or(RubyValue::Nil, |v| RubyValue::Str(v.to_string()));
        let time = canvas_jobs::ruby::naive_utc_to_yaml_time(self.now);
        let zone = RubyValue::Object {
            class: "ActiveSupport::TimeZone".into(),
            ivars: vec![(s("name"), s("Etc/UTC"))],
        };
        let created = RubyValue::Object {
            class: "ActiveSupport::TimeWithZone".into(),
            ivars: vec![
                (s("utc"), RubyValue::Anchor(1, Box::new(RubyValue::Time(time)))),
                (s("zone"), RubyValue::Anchor(2, Box::new(zone))),
                (s("time"), RubyValue::Time(time)),
            ],
        };
        let updated = RubyValue::Object {
            class: "ActiveSupport::TimeWithZone".into(),
            ivars: vec![
                (s("utc"), RubyValue::Alias(1)),
                (s("zone"), RubyValue::Alias(2)),
                (s("time"), RubyValue::Time(time)),
            ],
        };
        let entries = vec![
            ("id", RubyValue::Int(self.id)),
            ("title", s(self.title)),
            ("conference_type", s(self.conference_type)),
            ("conference_key", RubyValue::Nil),
            ("context_id", RubyValue::Int(self.ctx.id)),
            ("context_type", s(self.ctx.type_name())),
            ("user_ids", RubyValue::Nil),
            ("added_user_ids", s("")),
            ("user_id", RubyValue::Int(self.user_id)),
            ("started_at", RubyValue::Nil),
            ("description", opt(self.description)),
            ("duration", self.duration.map_or(RubyValue::Nil, RubyValue::Float)),
            ("created_at", created),
            ("updated_at", updated),
            ("uuid", s(self.uuid)),
            ("invited_user_ids", RubyValue::Nil),
            ("ended_at", RubyValue::Nil),
            ("start_at", RubyValue::Nil),
            ("end_at", RubyValue::Nil),
            ("context_code", s(self.context_code)),
            ("type", s("WebConference")),
            ("settings", settings_ruby(self.settings)),
            ("recording_ready", RubyValue::Nil),
            ("root_account_id", RubyValue::Int(self.ctx.root_account_id)),
            ("users", RubyValue::Array(vec![])),
            ("context_short_name", opt(self.ctx.short_name.as_deref())),
            ("user_short_name", opt(self.user_short_name.as_deref())),
        ];
        yaml::encode_ruby(&RubyValue::Hash(entries.into_iter().map(|(k, v)| (s(k), v)).collect()))
    }
}
