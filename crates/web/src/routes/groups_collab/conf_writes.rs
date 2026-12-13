//! `ConferencesController#create` and `#close` (JSON, from `ui/features/conferences`).
//!
//! Ported for the Wimba and BigBlueButton plugins: creating a conference makes no plugin
//! API call (BigBlueButton fetches recordings only once a meeting key exists). A course
//! conference created with `calendar_event` also saves its calendar event.

use crate::page::error_pages::ErrorAt;
use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::yaml::{self, RubyValue};
use canvas_db::groups_collab_store::{self as gdb, ConferenceRow, NewConference};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::UserId;
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::{ContextObj, Outcome, api_prologue, find_course, find_group, viewer_id};
use crate::AppState;
use crate::api::{self, Call, Fallback, Param};
use crate::routes::courses::{Perm, accept_language, unauthorized};

/// `WebConference::MAX_DURATION` (minutes).
const MAX_DURATION: f64 = 99_999_999.0;

use super::conf_extra::{CtxKind as Kind, check_conf_config};
use crate::routes::calendar::tz::CalTz;

/// An `ActiveSupport::TimeWithZone`, its zone given (an alias to one
/// already in the document, or the zone object itself).
fn twz(t: NaiveDateTime, zone: RubyValue, tz: &CalTz) -> RubyValue {
    let s = |v: &str| RubyValue::Str(v.to_string());
    let time = canvas_jobs::ruby::naive_utc_to_yaml_time(t);
    let local = canvas_jobs::ruby::naive_utc_to_yaml_time(tz.utc_to_local(t));
    RubyValue::Object {
        class: "ActiveSupport::TimeWithZone".into(),
        ivars: vec![(s("utc"), RubyValue::Time(time)), (s("zone"), zone), (s("time"), RubyValue::Time(local))],
    }
}

/// A conference plugin the port models.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Plugin {
    Wimba,
    BigBlueButton,
    /// `conference_type = "LtiConference"` sets the class with or without a
    /// configured tool; `lti_tool_valid` checks the tool.
    Lti,
}

impl Plugin {
    fn from_type(t: &str) -> Option<Plugin> {
        match t {
            "Wimba" => Some(Plugin::Wimba),
            "BigBlueButton" => Some(Plugin::BigBlueButton),
            "LtiConference" => Some(Plugin::Lti),
            _ => None,
        }
    }
    fn conference_type(self) -> &'static str {
        match self {
            Self::Wimba => "Wimba",
            Self::BigBlueButton => "BigBlueButton",
            Self::Lti => "LtiConference",
        }
    }
    /// `conference_type=` finds the type: LtiConference always, a plugin's
    /// type only while the plugin is enabled.
    fn assignable(self, enabled: &[String]) -> bool {
        match self {
            Plugin::Lti => true,
            p => enabled.iter().any(|n| n == p.plugin_name()),
        }
    }
    fn plugin_name(self) -> &'static str {
        match self {
            Plugin::Wimba => "wimba",
            Plugin::BigBlueButton => "big_blue_button",
            Plugin::Lti => "",
        }
    }
    fn class_name(self) -> &'static str {
        match self {
            Plugin::Wimba => "WimbaConference",
            Plugin::BigBlueButton => "BigBlueButtonConference",
            Plugin::Lti => "LtiConference",
        }
    }
    /// `has_advanced_settings`: `respond_to?(:admin_settings_url)`.
    fn has_advanced_settings(self) -> i64 {
        match self {
            Plugin::Wimba => 1,
            Plugin::BigBlueButton | Plugin::Lti => 0,
        }
    }
    /// `user_setting_fields`, in declaration order, with `type: :boolean` or not.
    fn user_setting_fields(self) -> &'static [(&'static str, bool)] {
        match self {
            Plugin::Wimba | Plugin::Lti => &[],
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

/// `WebConference#user_settings=` calls symbolize_keys and retains the
/// original values until the plugin casts its boolean settings.
fn user_settings(raw: Option<&Param>) -> Result<Option<indexmap::IndexMap<String, Param>>, Fallback> {
    match raw {
        None => Ok(None),
        Some(Param::Hash(fields)) => Ok(Some(fields.clone())),
        Some(other) => Err(Fallback::no_method_on("symbolize_keys", other)),
    }
}

fn initial_settings(
    url: String,
    plugin: Plugin,
    given: Option<&indexmap::IndexMap<String, Param>>,
) -> Vec<(&'static str, Param)> {
    let mut settings = vec![("default_return_url", Param::Str(url))];
    // The built base class has no user settings unless assigned.
    if let Some(fields) = given.filter(|h| !h.is_empty()) {
        for &(name, boolean) in plugin.user_setting_fields() {
            let value = fields.get(name).cloned().unwrap_or(Param::Null);
            let value = if boolean {
                Param::Bool(matches!(value.text(), Some("1" | "on" | "true")))
            } else {
                value
            };
            settings.push((name, value));
        }
    }
    settings
}

fn settings_ruby(settings: &[(&str, Param)]) -> RubyValue {
    RubyValue::Hash(settings.iter().map(|(k, v)| {
        let v = if *k == "lti_settings" { strong_anything_ruby(v) } else { crate::routes::migrations::param_to_ruby_value(v) };
        (RubyValue::Symbol((*k).to_string()), v)
    }).collect())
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

pub async fn course_create(State(app): State<AppState>, Path(ctx): Path<String>, req: Request) -> Response {
    serve_create(app, req, Kind::Course, ctx).await
}

pub async fn group_create(State(app): State<AppState>, Path(ctx): Path<String>, req: Request) -> Response {
    serve_create(app, req, Kind::Group, ctx).await
}

async fn serve_create(app: AppState, req: Request, kind: Kind, ctx: String) -> Response {
    let html = !wants_json(&req);
    let lang = accept_language(&req);
    let (parts, body) = req.into_parts();
    let req = Request::from_parts(parts.clone(), body);
    let xhr = parts.headers.get("x-requested-with").is_some_and(|v| v == "XMLHttpRequest");
    api::serve_json(app, req, move |call| async move {
        let web = !call.ctx.api;
        let res = create_action(call, kind, ctx, lang, parts, html).await?;
        // `after_action :cache_buster` outside `/api`
        let res = if web { crate::routes::auth::login_redirect::cache_buster(xhr, res) } else { res };
        Ok(res)
    })
    .await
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
        self.kind.type_name()
    }
    fn path(&self) -> String {
        self.kind.path(self.id)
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
                .map_err(|_| Fallback::not_found_at(ErrorAt::default()))?;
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
                .map_err(|_| Fallback::not_found_at(ErrorAt::default()))?;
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

/// `conference_params` permits only scalar attributes, and Rails casts
/// date strings in the viewer's zone. An absent attribute retains its value.
pub(super) async fn conference_dates(
    call: &Call,
    current: Option<&canvas_db::conference_extra_rows::ConferenceFullRow>,
    duration: Option<f64>,
) -> Result<(Option<NaiveDateTime>, Option<NaiveDateTime>), Fallback> {
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let now = call.ctx.clock.now_naive();
    let date = |name, old| match call.params.value(name) {
        None | Some(Param::List(_) | Param::Hash(_)) => old,
        Some(p) => p.text().and_then(|s| crate::time_parse::ar_cast(&zone, s, now)),
    };
    let start = date("web_conference[start_at]", current.and_then(|c| c.start_at))
        .or_else(|| current.and_then(|c| c.started_at));
    let end = date("web_conference[end_at]", current.and_then(|c| c.end_at))
        .or_else(|| current.and_then(|c| c.ended_at))
        .or_else(|| start.zip(duration).map(|(s, d)| s + chrono::Duration::nanoseconds((d * 60e9) as i64)));
    Ok((start, end))
}

/// ConferencesController checks the raw selection size before filtering
/// against participating users. The delayed job receives that same selection.
pub(super) async fn delayed_invite_options(
    call: &Call,
    count: usize,
) -> Result<Option<canvas_jobs::ruby::RubyOptions>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let limit = canvas_db::settings::get(pool, "max_invitees_sync_size")
        .await?
        .as_deref()
        .map_or(100, api::paginate::ruby_to_i);
    if count as i64 <= limit {
        return Ok(None);
    }
    let shard = canvas_db::default_shard_id(pool).await?;
    Ok(Some(canvas_jobs::ruby::RubyOptions {
        shard_id: canvas_jobs::ruby::shard_id_from_default(shard),
        ..Default::default()
    }))
}

pub(super) async fn enqueue_invitations(
    tx: &mut canvas_db::PgConnection,
    class: &str,
    id: i64,
    members: &[i64],
    opts: &canvas_jobs::ruby::RubyOptions,
    call: &Call,
) -> Result<(), Fallback> {
    use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, Sender};
    let sender = if call.ctx.app.test_mode { Sender::Other } else { Sender::Bypass };
    let ids = RubyValue::Array(members.iter().copied().map(RubyValue::Int).collect());
    let method = PerformableMethod::on_record(class, id, "invite_users_from_context")
        .args(vec![ids])
        .sender(sender);
    ruby::enqueue(tx, &RubyJob::PerformableMethod(method), opts, call.ctx.clock.now_naive())
        .await
        .map_err(Fallback::after_write)?;
    Ok(())
}

pub(super) async fn course_non_observers(
    pool: &canvas_db::PgPool, course_id: i64, me: i64,
) -> Result<Vec<i64>, Fallback> {
    let observers = gdb::course_observer_ids(pool, course_id).await?;
    Ok(std::iter::once(me).chain(gdb::course_user_ids(pool, course_id).await?
        .into_iter().filter(|u| !observers.contains(u))).collect())
}

/// The controller calls `member_ids` only after saving the conference.
/// Determine errors now and deliver them after the successful save.
pub(super) fn member_params_error(
    call: &Call,
    kind: Kind,
    create: bool,
) -> Option<crate::after_write::RubyError> {
    use crate::after_write::RubyError;
    if call.params.get("observers[remove]") == Some("1") && kind == Kind::Group {
        return Some(RubyError {
            class: "NoMethodError",
            message: "undefined method 'observers' for an instance of Group".into(),
        });
    }
    let raw = call.params.value("user")?;
    let message = match raw {
        Param::Hash(_) | Param::Null | Param::Bool(false) => return None,
        Param::List(_) => "no implicit conversion of Symbol into Integer",
        Param::Str(_) if create => "String does not have #dig method",
        Param::Num(_) if create => "Integer does not have #dig method",
        Param::Bool(true) if create => "TrueClass does not have #dig method",
        _ => "no implicit conversion of Symbol into Integer",
    };
    Some(RubyError { class: "TypeError", message: message.into() })
}

pub(super) fn member_params_failure(kind: Kind, id: i64, error: crate::after_write::RubyError) -> Response {
    crate::after_write::note_context(kind.type_name(), id);
    crate::after_write::note_error_at(ErrorAt::new(kind.type_name(), id, Some("conferences")));
    api::committed_exception(error, None)
}

async fn create_action(
    call: Call,
    kind: Kind,
    raw_ctx: String,
    lang: Option<String>,
    parts: axum::http::request::Parts,
    html: bool,
) -> Outcome {
    if let Some(res) = crate::routes::users::become_user_redirect(&call, &parts.headers, parts.uri.path()).await? {
        return Ok(res);
    }
    if html && call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");
    let (ctx, r) = load_ctx(&call, kind, &raw_ctx).await?;
    let plugins = match check_conf_config(&call, !html, kind, ctx.id).await? {
        Ok(p) => p,
        Err(res) => return Ok(res),
    };
    if !r.create_conferences {
        if html {
            return Err(Fallback::unauthorized_at(ErrorAt::new(ctx.type_name(), ctx.id, Some("conferences"))));
        }
        return Ok(unauthorized(&call));
    }

    // `params[:web_conference]`
    match call.params.value("web_conference") {
        Some(Param::Hash(h)) if h.keys().any(|k| k != "calendar_event") => {}
        Some(p @ (Param::Str(_) | Param::List(_) | Param::Num(_) | Param::Bool(_))) => {
            return Err(Fallback::no_method_on("permit", p));
        }
        _ => return Err(Fallback::parameter_missing_at(ErrorAt::new(ctx.type_name(), ctx.id, None))),
    }
    // `create_or_update_calendar_event_for_conference` is nil outside a course
    let calendar_event = kind == Kind::Course
        && crate::routes::submissions::value_to_boolean(call.params.get("web_conference[calendar_event]"));
    if call.params.has("web_conference[sync_attendees]") {
        return Err(Fallback::raised("ActiveModel::UnknownAttributeError",
            "unknown attribute 'sync_attendees' for WebConference. caused by undefined method 'sync_attendees=' for an instance of WebConference".into()));
    }
    let lti_param = lti_settings_param(&call);
    let raw_type = call.params.get("web_conference[conference_type]");
    let plugin = raw_type.and_then(Plugin::from_type).filter(|p| p.assignable(&plugins));
    let title = match call.params.get("web_conference[title]").filter(|t| !t.trim().is_empty()) {
        Some(t) => t.to_string(),
        None => match kind {
            Kind::Course => "Course Web Conference".to_string(),
            Kind::Group => "Group Web Conference".to_string(),
        },
    };
    let mut val_errs: Vec<(&'static str, &'static str, &'static str)> = Vec::new();
    if plugin.is_none() {
        val_errs.push(("conference_type", "can't be blank", "blank"));
    }
    if title.chars().count() > 255 {
        val_errs.push(("title", "is too long (maximum is 255 characters)", "too_long"));
    }
    let description = call.params.get("web_conference[description]").map(str::to_string);
    if description.as_ref().is_some_and(|d| d.len() > 64 * 1024) {
        val_errs.push(("description", "is too long (maximum is 65535 characters)", "too_long"));
    }
    if plugin == Some(Plugin::Lti) {
        let lti = lti_param.map(strong_anything_ruby);
        if let Some(msg) = super::before::lti_tool_error(&call.ctx, ctx.type_name(), ctx.id, lti.as_ref()).await? {
            val_errs.push(("settings", msg, msg));
        }
    }
    let duration = match call.params.get("web_conference[duration]") {
        None | Some("") => None,
        Some(raw) => match raw.trim().parse::<f64>() {
            Ok(d) if d.is_finite() && d <= MAX_DURATION => Some(d),
            Ok(d) if d.is_finite() => {
                val_errs.push(("duration", "must be less than or equal to 99,999,999", "less_than_or_equal_to"));
                None
            }
            _ => {
                val_errs.push(("duration", "is not a number", "not_a_number"));
                None
            }
        },
    };
    sort_errors(&mut val_errs);
    if !val_errs.is_empty() {
        if html {
            let req = crate::page::Req::from_parts(call.ctx.clone(), &parts);
            return super::collab_conf_html::conference_create_failed(req, kind, ctx.id).await;
        }
        return Ok(call.enc.render(axum::http::StatusCode::BAD_REQUEST, crate::api::error::record_errors(&val_errs)));
    }
    let plugin = plugin.expect("conference type validated");
    let conference_type = plugin.conference_type();
    let given = user_settings(call.params.value("web_conference[user_settings]"))?;
    let mut settings = initial_settings(format!("{}{}", call.origin, ctx.path()), plugin, given.as_ref());
    // `lti_settings=` writes `settings` while the conference is built, before
    // the controller sets `default_return_url`
    if let Some(p) = lti_param {
        settings.insert(0, ("lti_settings", p.clone()));
    }

    // `member_ids`
    let remove_observers = call.params.get("observers[remove]") == Some("1");
    let user_param = call.params.value("user");
    let member_error = member_params_error(&call, kind, true);
    let member_ids: Vec<i64> = if member_error.is_some() {
        Vec::new()
    } else if remove_observers {
        course_non_observers(pool, ctx.id, me).await?
    } else if let Some(Param::Hash(h)) = user_param.filter(|_| call.params.get("user[all]") != Some("1")) {
        h.iter()
            .filter(|(_, v)| v.text() == Some("1"))
            .map(|(k, _)| api::paginate::ruby_to_i(k))
            .collect()
    } else {
        match kind {
            Kind::Course => gdb::course_user_ids(pool, ctx.id).await?,
            Kind::Group => gdb::group_user_ids(pool, ctx.id).await?,
        }
    };
    // `invite_all = !params[:user] || params[:user][:all] || remove_observers`
    let invite_all = user_param.is_none()
        || crate::routes::submissions::value_to_boolean(call.params.get("user[all]"))
        || remove_observers;

    // `invite_users_from_context(member_ids)`: participating members, minus existing invitees
    let delayed = delayed_invite_options(&call, member_ids.len()).await?;
    let invitees: Vec<i64> = match (kind, ctx.course_id) {
        _ if delayed.is_some() => Vec::new(),
        (Kind::Course, _) => gdb::course_participating_user_ids(pool, ctx.id, &member_ids).await?,
        (Kind::Group, Some(course_id)) => {
            gdb::group_participating_user_ids_in_course(pool, ctx.id, course_id, &member_ids).await?
        }
        (Kind::Group, None) => gdb::group_participating_user_ids_in_context(pool, ctx.id, None).await?
            .into_iter().filter(|id| member_ids.contains(id)).collect(),
    };
    // `web_conference_invitation` on `invite_users_from_context`'s save: the
    // initiator, then the new invitees, each with an active membership, when
    // the context is available
    let new_participants: Vec<i64> =
        std::iter::once(me).chain(invitees.iter().copied().filter(|u| *u != me)).collect();
    let now_for_avail = call.ctx.clock.now_naive();
    let invitation = match ctx.kind {
        Kind::Course if canvas_db::notify_store::course_available(pool, ctx.id).await? => {
            let active = gdb::course_active_member_ids(pool, ctx.id, &new_participants).await?;
            let users: Vec<i64> = new_participants.iter().copied().filter(|u| active.contains(u)).collect();
            crate::notifications::plan(pool, "Web Conference Invitation", &users, ctx.root_account_id).await?
        }
        Kind::Course => None,
        Kind::Group => {
            let avail = match ctx.course_id {
                Some(cid) => gdb::course_available_and_not_concluded(pool, cid, now_for_avail).await?,
                None => true,
            };
            if avail {
                let active = gdb::group_active_member_ids(pool, ctx.id, &new_participants).await?;
                let users: Vec<i64> = new_participants.iter().copied().filter(|u| active.contains(u)).collect();
                crate::notifications::plan(pool, "Web Conference Invitation", &users, ctx.root_account_id).await?
            } else {
                None
            }
        }
    };
    // `infer_conference_details`: `end_at ||= start_at + duration.minutes`
    let (start_at, end_at) = conference_dates(&call, None, duration).await?;
    let event = match calendar_event {
        true => Some(plan_conference_event(&call, ctx.id, start_at, end_at, true).await?),
        false => None,
    };

    let tz = crate::time_parse::request_zone(&call.ctx).await?;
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
    if start_at.is_some() || end_at.is_some() {
        gdb::set_web_conference_dates(&mut tx, conf_id, start_at, end_at).await?;
    }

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
        start_at,
        end_at,
    }
    .yaml(&tz);
    gdb::insert_conference_stream_item(&mut tx, conf_id, ctx.type_name(), ctx.id, &data, me, now).await?;
    if let Some(error) = member_error {
        tx.commit().await?;
        return Ok(member_params_failure(kind, ctx.id, error));
    }
    settings.push(("invite_all", Param::Bool(invite_all)));
    if remove_observers {
        settings.push(("remove_observers", Param::Bool(true)));
    }
    let second_settings = yaml::encode_ruby(&settings_ruby(&settings));
    if let Some(plan) = &event {
        // the event's save autosaves the conference (its settings changed) first
        gdb::update_conference_settings(&mut tx, conf_id, &second_settings, ctx.type_name(), ctx.id, now).await?;
        tx.commit().await?;
        save_conference_event(&call, plan, ctx.id, ctx.root_account_id, conf_id, &title, now, true).await?;
        tx = pool.begin().await?;
    }

    // `add_initiator(@current_user)`, then the invitees (`add_user` keeps the row, changes its type)
    gdb::upsert_conference_participant(&mut tx, conf_id, me, "initiator", ctx.root_account_id, now).await?;
    if let Some(opts) = &delayed {
        enqueue_invitations(&mut tx, "WebConference", conf_id, &member_ids, opts, &call).await?;
    }
    for uid in &invitees {
        gdb::upsert_conference_participant(&mut tx, conf_id, *uid, "invitee", ctx.root_account_id, now).await?;
    }
    gdb::update_conference_settings(&mut tx, conf_id, &second_settings, ctx.type_name(), ctx.id, now).await?;
    tx.commit().await?;

    // Saving a calendar event already invited the course participants.
    // add_initiator and invite_users_from_context update their existing rows.
    if let Some((n, plan)) = invitation.filter(|_| event.is_none()) {
        let tbl = match ctx.kind {
            Kind::Course => "courses",
            Kind::Group => "groups",
        };
        let ctx_name = canvas_db::notify_store::names(pool, tbl, &[ctx.id]).await?.pop().unwrap_or_default();
        let base = crate::notifications::base_url(&call.ctx);
        let r = render_conference_invitation(&base, &ctx.path(), &ctx_name, &title);
        let rendered = vec![r; plan.deliveries.len()];
        canvas_db::notify_store::write_in_zone(pool, &n, &plan, "WebConference", conf_id, Some(ctx.root_account_id), &rendered, now, &tz.iana, tz.utc_to_local(now))
            .await?;
    }
    if html {
        // `redirect_to named_context_url(@context, :context_conference_url, @conference.id)`
        return Ok(crate::redirect::found(&format!("{}{}/conferences/{conf_id}", call.origin, ctx.path())));
    }
    let conf = gdb::find_context_conference(pool, ctx.type_name(), ctx.id, conf_id)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let body = conference_json(&call, &ctx, &r, &conf, plugin, &settings, false).await?;
    Ok(call.json(body))
}

/// The calendar event `create` saves for its conference, planned before any write.
pub(super) struct ConferenceEvent {
    start_at: Option<NaiveDateTime>,
    end_at: Option<NaiveDateTime>,
    all_day_date: Option<chrono::NaiveDate>,
    broadcast: Option<(canvas_db::notify_store::Notification, canvas_db::notify_store::Plan, String, i64, crate::notifications::Zones)>,
}

/// `create_or_update_calendar_event_for_conference`: an event built with the
/// conference's title and dates, whose save runs `sync_conference`
/// (`invite_users_from_context` over the whole course) and broadcasts.
async fn plan_conference_event(
    call: &Call,
    course_id: i64,
    start_at: Option<NaiveDateTime>,
    end_at: Option<NaiveDateTime>,
    new_event: bool,
) -> Result<ConferenceEvent, Fallback> {
    use canvas_db::notify_store as ns;
    let pool = call.ctx.app.db.default_pool();
    // `populate_missing_dates` and `populate_all_day_flag`
    let mut start = start_at.or(end_at);
    let mut end = end_at.max(start);
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let all_day_date = start.filter(|_| start == end)
        .map(|t| zone.utc_to_local(t))
        .filter(|t| t.format("%H:%M").to_string() == "00:00")
        .map(|t| t.date());
    if let Some(day) = all_day_date {
        start = Some(zone.beginning_of_day_utc(day));
        end = start;
    }
    // `sync_conference` invites every participating member; pre-check the broadcast plan here
    if gdb::notification_exists(pool, "Web Conference Invitation").await?
        && ns::course_available(pool, course_id).await?
    {
        let members = gdb::course_participating_user_ids(pool, course_id, &gdb::course_user_ids(pool, course_id).await?).await?;
        let users = gdb::course_active_member_ids(pool, course_id, &members).await?;
        let root = ns::course_root_account_id(pool, course_id).await?;
        crate::notifications::plan(pool, "Web Conference Invitation", &users, root).await?;
    }
    // `new_event_created` to `participants(include_observers: true)` (no `@updating_user`)
    let mut broadcast = None;
    if new_event && ns::course_available(pool, course_id).await? {
        let users = ns::course_participants_with_observers_by_date(pool, course_id).await?;
        let root = ns::course_root_account_id(pool, course_id).await?;
        if let Some((n, plan)) = crate::notifications::plan(pool, "New Event Created", &users, root).await? {
            let recipients: Vec<i64> = plan.deliveries.iter().map(|d| d.user_id).collect();
            let zones = crate::notifications::Zones::load(pool, &recipients, root).await?;
            let course_name = ns::names(pool, "courses", &[course_id]).await?.pop().unwrap_or_default();
            broadcast = Some((n, plan, course_name, root, zones));
        }
    }
    Ok(ConferenceEvent { start_at: start, end_at: end, all_day_date, broadcast })
}

/// `calendar_event.save`: the row (no user), `touch_context`, `sync_conference`, and `new_event_created`.
async fn save_conference_event(
    call: &Call,
    plan: &ConferenceEvent,
    course_id: i64,
    root_account_id: i64,
    conf_id: i64,
    title: &str,
    now: NaiveDateTime,
    built_here: bool,
) -> Result<(), Fallback> {
    use canvas_db::calendar_rows as cdb;
    let pool = call.ctx.app.db.default_pool();
    let context_code = format!("course_{course_id}");
    let row = cdb::insert_calendar_event(
        pool,
        &cdb::NewCalendarEvent {
            title: Some(title),
            description: None,
            location_name: None,
            location_address: None,
            start_at: plan.start_at,
            end_at: plan.end_at,
            context_id: course_id,
            context_type: "Course",
            workflow_state: "active",
            user_id: None,
            all_day: plan.start_at.map(|_| plan.all_day_date.is_some()),
            all_day_date: plan.all_day_date,
            context_code: &context_code,
            time_zone_edited: None,
            parent_calendar_event_id: None,
            effective_context_code: None,
            participants_per_appointment: None,
            override_participants_per_appointment: None,
            comments: None,
            root_account_id: Some(root_account_id),
            important_dates: false,
            rrule: None,
            series_uuid: None,
            series_head: None,
            blackout_date: false,
            now,
        },
    )
    .await?;
    cdb::set_calendar_event_web_conference(pool, row.id, Some(conf_id)).await?;
    cdb::touch_context(pool, "Course", course_id, now).await?;
    sync_event_conference(call, conf_id, built_here, Some(title), Some(plan.start_at))
        .await
        .map_err(crate::api::Fallback::after_write)?;
    if let Some((n, p, course_name, root, zones)) = &plan.broadcast {
        let base = crate::notifications::base_url(&call.ctx);
        let rendered = zones.render(p, || {
            crate::notifications::new_event_created(
                &base,
                &format!("/courses/{course_id}"),
                course_name,
                row.id,
                title,
                plan.start_at,
                plan.end_at,
                now,
            )
        });
        canvas_db::notify_store::write(pool, n, p, "CalendarEvent", row.id, Some(*root), &rendered, now).await?;
    }
    Ok(())
}

pub(super) enum CalendarChange {
    Create(ConferenceEvent),
    Update {
        previous: canvas_db::calendar_rows::CalendarEventRow,
        assign: Option<ConferenceEvent>,
        broadcast: Option<crate::routes::calendar::events_api::DateChangedBroadcast>,
    },
    Delete(Vec<i64>),
}

/// Conference updates invite the selected users before saving the linked
/// event. Plan its policy and notifications before changing either record.
pub(super) async fn plan_calendar_change(
    call: &Call,
    conf: &canvas_db::conference_extra_rows::ConferenceFullRow,
    manage_calendar: bool,
    start: Option<NaiveDateTime>,
    end: Option<NaiveDateTime>,
) -> Result<Option<CalendarChange>, Fallback> {
    use canvas_db::calendar_rows as cdb;
    let pool = call.ctx.app.db.default_pool();
    let keep = crate::routes::submissions::value_to_boolean(call.params.get("web_conference[calendar_event]"));
    if !keep && !conf.has_calendar_event {
        return Ok(None);
    }
    let existing = cdb::calendar_event_for_conference(pool, conf.id).await?;
    if !keep {
        let Some(e) = existing else { return Ok(None) };
        let children = cdb::calendar_events_by_parent_ids(pool, &[e.id]).await?;
        return Ok(Some(CalendarChange::Delete(
            std::iter::once(e.id).chain(children.iter().map(|e| e.id)).collect(),
        )));
    }
    if conf.context_type != "Course" {
        return Ok(None);
    }
    let Some(e) = existing else {
        let plan = plan_conference_event(call, conf.context_id, start, end, true).await?;
        return Ok(Some(CalendarChange::Create(plan)));
    };
    // The helper assigns attributes only when the user can update the
    // event. Even an unchanged record still runs after_save.
    let assign = if manage_calendar && !matches!(e.workflow_state.as_str(), "locked" | "deleted") {
        Some(plan_conference_event(call, conf.context_id, start, end, false).await?)
    } else {
        None
    };
    let broadcast = if e.series_uuid.is_none() && assign.as_ref().is_some_and(|a| {
        (a.start_at, a.end_at) != (e.start_at, e.end_at)
    }) {
        crate::routes::calendar::events_api::plan_date_changed_for_event(call, &e, None).await?
    } else {
        None
    };
    Ok(Some(CalendarChange::Update { previous: e, assign, broadcast }))
}

pub(super) async fn apply_calendar_change(
    call: &Call,
    conf: &canvas_db::conference_extra_rows::ConferenceFullRow,
    title: &str,
    change: CalendarChange,
) -> Result<(), Fallback> {
    use canvas_db::calendar_rows as cdb;
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    match change {
        CalendarChange::Create(plan) => {
            save_conference_event(call, &plan, conf.context_id, conf.root_account_id, conf.id, title, now, false).await?;
        }
        CalendarChange::Delete(ids) => {
            for id in ids {
                let e = cdb::soft_delete_calendar_event(pool, id, now).await?;
                cdb::touch_context(pool, &e.context_type, e.context_id, now).await?;
            }
        }
        CalendarChange::Update { previous, assign, broadcast } => {
            let mut row = previous.clone();
            if let Some(a) = assign {
                row.title = Some(title.to_string());
                row.start_at = a.start_at;
                row.end_at = a.end_at;
                row.all_day = a.start_at.map(|_| a.all_day_date.is_some());
                row.all_day_date = a.all_day_date;
                row.context_type = "Course".into();
                row.context_id = conf.context_id;
                row.context_code = Some(format!("course_{}", conf.context_id));
            }
            if row != previous {
                row = cdb::update_calendar_event_row(pool, &row, now).await?;
                cdb::touch_context(pool, &row.context_type, row.context_id, now).await?;
                cdb::sync_child_events_from_parent(pool, &row).await?;
            }
            let title_change = (previous.title != row.title).then_some(title);
            let start_change = (previous.start_at != row.start_at).then_some(row.start_at);
            sync_event_conference(call, conf.id, false, title_change, start_change).await.map_err(Fallback::after_write)?;
            if let Some(b) = broadcast {
                b.send(&call.ctx).await?;
            }
        }
    }
    Ok(())
}

/// `WebConference#as_json(permissions:, url:)`.
async fn conference_json(
    call: &Call,
    ctx: &Ctx,
    r: &Rights,
    c: &ConferenceRow,
    plugin: Plugin,
    settings: &[(&str, Param)],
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
        let v = settings.iter().find(|(k, _)| k == name).map_or(Value::Null, |(_, v)| v.to_json());
        us.insert((*name).to_string(), v);
    }
    m.insert("user_settings".into(), Value::Object(us));
    m.insert("recordings".into(), json!([]));

    // the policy's rights, in declaration order
    let participant = user_ids.contains(&me);
    let cc = r.create_conferences;
    let read = (participant && r.read) || (cc && (r.content_add || r.content_delete || r.content_edit));
    let author = c.user_id == Some(me);
    // `:resume` asks the plugin whether a long-running conference is active
    let resume = participant && r.read && c.duration.is_none() && {
        let row = canvas_db::calendar_rows::web_conferences_by_ids(pool, &[c.id]).await?.pop().ok_or(Fallback::AFTER_WRITE)?;
        super::conf_extra::active_for_policy(&call.ctx, &row).await.map_err(Fallback::after_write)?
    };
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
    m.insert("url".into(), json!(format!("{}/conferences/{}", ctx.path(), c.id)));
    m.insert("join_url".into(), Value::Null);
    Ok(Value::Object(m))
}

/// `CanvasSlug.generate_securish_uuid`: 40 characters of `[A-Za-z0-9]`.
pub(super) fn securish_uuid() -> String {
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
    settings: &'a [(&'a str, Param)],
    user_short_name: Option<String>,
    /// The calendar event's dates a conference built through it starts with.
    start_at: Option<NaiveDateTime>,
    end_at: Option<NaiveDateTime>,
}

impl StreamData<'_> {
    fn yaml(&self, tz: &CalTz) -> String {
        let s = |v: &str| RubyValue::Str(v.to_string());
        let opt = |v: Option<&str>| v.map_or(RubyValue::Nil, |v| RubyValue::Str(v.to_string()));
        let time = canvas_jobs::ruby::naive_utc_to_yaml_time(self.now);
        let local = canvas_jobs::ruby::naive_utc_to_yaml_time(tz.utc_to_local(self.now));
        let zone = RubyValue::Object {
            class: "ActiveSupport::TimeZone".into(),
            ivars: vec![(s("name"), s(&tz.iana))],
        };
        let created = RubyValue::Object {
            class: "ActiveSupport::TimeWithZone".into(),
            ivars: vec![
                (s("utc"), RubyValue::Anchor(1, Box::new(RubyValue::Time(time)))),
                (s("zone"), RubyValue::Anchor(2, Box::new(zone))),
                (s("time"), RubyValue::Time(local)),
            ],
        };
        let updated = RubyValue::Object {
            class: "ActiveSupport::TimeWithZone".into(),
            ivars: vec![
                (s("utc"), RubyValue::Alias(1)),
                (s("zone"), RubyValue::Alias(2)),
                (s("time"), RubyValue::Time(local)),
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
            ("start_at", self.start_at.map_or(RubyValue::Nil, |t| twz(t, RubyValue::Alias(2), tz))),
            ("end_at", self.end_at.map_or(RubyValue::Nil, |t| twz(t, RubyValue::Alias(2), tz))),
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

// ============================================================================
// Conferences saved through a calendar event: `CalendarConferencesHelper
// #find_or_initialize_conference`, the event's `belongs_to :web_conference,
// autosave: true`, and `CalendarEvent#sync_conference`. Course events only.
// ============================================================================

/// What `find_or_initialize_conference` makes of `calendar_event[web_conference]`.
pub(crate) enum EventConference {
    /// Blank params: the event's `web_conference` becomes `nil`.
    Detach,
    /// Rails answers before saving: 401 (`authorize_user_for_conference`) or
    /// 400 (the autosaved conference's validation errors).
    Respond(Response),
    Plan(ConferencePlan),
}

/// A conference the event will point at, not yet written.
pub(crate) struct ConferencePlan {
    course_id: i64,
    kind: PlanKind,
}

enum PlanKind {
    /// `context.web_conferences.build(valid_params)`: a `WebConference` (the
    /// base class), so later saves in this request merge no user settings.
    New {
        plugin: Plugin,
        title: Option<String>,
        description: Option<String>,
        start_at: Option<NaiveDateTime>,
        end_at: Option<NaiveDateTime>,
        user_settings: Option<indexmap::IndexMap<String, Param>>,
    },
    /// `WebConference.find(id)`, with `assign_attributes` when the user may update it.
    Existing { id: i64, assign: Option<Assign> },
}

struct Assign {
    new_plugin: Option<Plugin>,
    title: Option<String>,
    description: Option<Option<String>>,
    start_at: Option<NaiveDateTime>,
    end_at: Option<NaiveDateTime>,
    user_settings: Option<indexmap::IndexMap<String, Param>>,
}

/// The response's `web_conference` for the conference object this request
/// holds: `invitees` as loaded before `invite_users_from_context`, and a built
/// `WebConference`'s `user_settings` (the base class has no fields).
pub(crate) fn patch_event_conference_json(body: &mut Value, built_here: bool, invitees_before: &[i64]) {
    if let Some(Value::Object(wc)) = body.get_mut("web_conference") {
        wc.insert("invitees".into(), json!(invitees_before));
        if built_here {
            wc.insert("user_settings".into(), json!({}));
        }
    }
}

impl ConferencePlan {
    /// The conference object is the one built in this request.
    pub(crate) fn is_new(&self) -> bool {
        matches!(self.kind, PlanKind::New { .. })
    }
}

/// `find_or_initialize_conference(@context, calendar_event[web_conference])` and
/// `authorize_user_for_conference`, before anything is written. `start_at` and
/// `end_at` are the event params the controller copies into a non-empty hash.
pub(crate) async fn prepare_event_conference(
    call: &Call,
    course_id: i64,
    start_at: Option<NaiveDateTime>,
    end_at: Option<NaiveDateTime>,
) -> Result<EventConference, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(call).expect("require_user");
    let h = match call.params.value("calendar_event[web_conference]") {
        Some(Param::Hash(h)) if !h.is_empty() => h,
        // `return nil if conference_params.blank?` / `unless respond_to?(:merge)`
        _ => return Ok(EventConference::Detach),
    };
    if h.contains_key("lti_settings") || h.get("conference_type").and_then(Param::text) == Some("LtiConference") {
        return Err(Fallback("calendar web_conference lti_settings"));
    }
    let (ctx, r) = load_ctx(call, Kind::Course, &course_id.to_string()).await?;
    let text = |key: &str| h.get(key).filter(|v| !matches!(v, Param::Null)).map(Param::ruby_to_s);
    let title = text("title");
    let description = text("description");
    if let Some(conf) = crate::routes::calendar::events_api::find_event_conference(call).await? {
        let id = conf.id;
        if conf.context_type != "Course" || conf.context_id != course_id {
            return Err(Fallback("calendar web_conference from another context"));
        }
        let finished = conf.started_at.is_some() && !super::conf_extra::active_for_policy(&call.ctx, &conf).await?;
        let can_update = !finished && r.create_conferences && r.content_edit;
        let requested = text("conference_type").filter(|t| can_update && Some(t) != conf.conference_type.as_ref());
        let new_plugin = match requested.as_deref().and_then(Plugin::from_type) {
            Some(plugin) => gdb::enabled_conference_plugins(pool, &call.ctx.app.encryption_keys).await?.iter()
                .any(|p| p.name == plugin.plugin_name()).then_some(plugin),
            None => None,
        };
        if !matches!(conf.kind.as_deref(), Some("BigBlueButtonConference" | "WimbaConference")) {
            return Err(Fallback("calendar web_conference plugin"));
        }
        // Rails keeps the loaded class's settings while saving the new type's.
        if new_plugin.is_some() {
            return Err(Fallback("calendar web_conference type change"));
        }
        let user_settings = if can_update { user_settings(h.get("user_settings"))? } else { None };
        let assign = can_update.then(|| Assign {
            new_plugin,
            title: title.clone(),
            description: h.contains_key("description").then(|| description.clone()),
            start_at,
            end_at,
            user_settings: user_settings.clone(),
        });
        let changed = assign.as_ref().is_some_and(|a| {
            a.new_plugin.is_some()
                || a.title.as_ref().is_some_and(|t| Some(t.as_str()) != conf.title.as_deref())
                || a.description.as_ref().is_some_and(|d| d.as_deref() != conf.description.as_deref())
                || a.start_at != conf.start_at
                || a.end_at != conf.end_at
                || a.user_settings.is_some()
        });
        // `authorize_user_for_conference`: :update when changed, else :read
        if !changed {
            let participants = gdb::conference_participants(pool, id).await?;
            let participant = participants.iter().any(|(u, _)| *u == me);
            let read = (participant && r.read) || (r.create_conferences && (r.content_add || r.content_delete || r.content_edit));
            if !read {
                return Ok(EventConference::Respond(unauthorized(call)));
            }
        }
        return Ok(EventConference::Plan(ConferencePlan { course_id: ctx.id, kind: PlanKind::Existing { id, assign } }));
    }
    let user_settings = user_settings(h.get("user_settings"))?;
    // `valid_params.values.any?(&:present?)`, start_at/end_at included
    let present = |v: &Option<String>| v.as_deref().is_some_and(|s| !s.trim().is_empty());
    let raw_type = text("conference_type");
    if !(present(&title) || present(&description) || present(&raw_type) || start_at.is_some() || end_at.is_some()
        || user_settings.as_ref().is_some_and(|u| !u.is_empty()))
    {
        return Ok(EventConference::Detach);
    }
    // `authorized_action(conference, user, :create)`
    if !r.create_conferences {
        return Ok(EventConference::Respond(unauthorized(call)));
    }
    let enabled: Vec<String> = gdb::enabled_conference_plugins(pool, &call.ctx.app.encryption_keys).await?.into_iter().map(|p| p.name).collect();
    let plugin = raw_type
        .as_deref()
        .and_then(Plugin::from_type)
        .filter(|p| enabled.iter().any(|n| n == p.plugin_name()));
    let Some(plugin) = plugin else {
        return Ok(EventConference::Respond(call.error(crate::api::ApiError::Json(
            axum::http::StatusCode::BAD_REQUEST,
            crate::api::error::record_errors(&[("web_conference.conference_type", "can't be blank", "blank")]),
        ))));
    };
    let mut errors = Vec::new();
    if description.as_ref().is_some_and(|d| d.len() > 64 * 1024) {
        errors.push(("web_conference.description", "is too long (maximum is 65535 characters)", "too_long"));
    }
    if title.as_ref().is_some_and(|t| t.chars().count() > 255) {
        errors.push(("web_conference.title", "is too long (maximum is 255 characters)", "too_long"));
    }
    if !errors.is_empty() {
        return Ok(EventConference::Respond(call.error(crate::api::ApiError::Json(
            axum::http::StatusCode::BAD_REQUEST,
            crate::api::error::record_errors(&errors),
        ))));
    }
    Ok(EventConference::Plan(ConferencePlan {
        course_id: ctx.id,
        kind: PlanKind::New { plugin, title, description, start_at, end_at, user_settings },
    }))
}

/// Writes nothing; refuses what `sync_conference`'s saves would broadcast.
pub(crate) async fn event_conference_precheck(call: &Call) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    // `web_conference_invitation` goes to the invitees `invite_users_from_context` adds,
    // unless the course's root account suppresses notifications
    if gdb::notification_exists(pool, "Web Conference Invitation").await? {
        if let Some(cid) = call
            .params
            .get("calendar_event[context_code]")
            .and_then(|c| c.strip_prefix("course_"))
            .and_then(|c| c.parse::<i64>().ok())
        {
            // every member `invite_users_from_context` could add must be one the writer
            // can plan for (the real recipients, planned again after the event saves,
            // are a subset)
            let members = gdb::course_participating_user_ids(pool, cid, &gdb::course_user_ids(pool, cid).await?).await?;
            let users = gdb::course_active_member_ids(pool, cid, &members).await?;
            let root = canvas_db::notify_store::course_root_account_id(pool, cid).await?;
            crate::notifications::plan(pool, "Web Conference Invitation", &users, root).await?;
        }
    }
    crate::time_parse::request_zone(&call.ctx).await?;
    Ok(())
}

/// `cast_setting(value, type)` for one user setting field.
fn cast_user_setting(value: RubyValue, boolean: bool) -> RubyValue {
    if !boolean {
        return value;
    }
    let text = match &value {
        RubyValue::Str(s) | RubyValue::Symbol(s) => s.clone(),
        RubyValue::Bool(b) => b.to_string(),
        RubyValue::Int(n) => n.to_string(),
        RubyValue::Nil => String::new(),
        _ => "x".into(),
    };
    RubyValue::Bool(matches!(text.as_str(), "1" | "on" | "true"))
}

/// `merge_user_settings` on a `settings` hash: each field of `plugin` set to the
/// cast of `user`'s value (the given user settings, else the stored ones).
fn merge_user_settings(settings: &mut Vec<(RubyValue, RubyValue)>, plugin: Plugin, user: Option<&[(String, RubyValue)]>) {
    for (name, boolean) in plugin.user_setting_fields() {
        let key = RubyValue::Symbol((*name).to_string());
        let current = match user {
            Some(u) => u.iter().find(|(k, _)| k == name).map_or(RubyValue::Nil, |(_, v)| v.clone()),
            None => settings.iter().find(|(k, _)| *k == key).map_or(RubyValue::Nil, |(_, v)| v.clone()),
        };
        let v = cast_user_setting(current, *boolean);
        match settings.iter_mut().find(|(k, _)| *k == key) {
            Some(entry) => entry.1 = v,
            None => settings.push((key, v)),
        }
    }
}

pub(super) fn merge_bbb_settings(
    entries: &mut Vec<(RubyValue, RubyValue)>,
    given: Option<&[(String, RubyValue)]>,
) {
    merge_user_settings(entries, Plugin::BigBlueButton, given);
}

pub(super) fn merge_bbb_settings_yaml(
    raw: Option<&str>,
    given: Option<&[(String, RubyValue)]>,
) -> Result<String, Fallback> {
    let mut entries = decode_settings(raw)?;
    merge_bbb_settings(&mut entries, given);
    Ok(yaml::encode_ruby(&RubyValue::Hash(entries)))
}

/// The Ruby class of a decoded YAML scalar or object.
fn ruby_class(v: &yaml::Value) -> String {
    match v {
        yaml::Value::Float(_) => "Float".into(),
        yaml::Value::BigDecimal(_) => "BigDecimal".into(),
        yaml::Value::Date(_) => "Date".into(),
        yaml::Value::Time(_) => "Time".into(),
        yaml::Value::DateTime(_) => "DateTime".into(),
        yaml::Value::Object { class, .. } => class.clone(),
        _ => "Object".into(),
    }
}

/// `web_conference[lti_settings]` as `strong_anything` keeps it: `None`
/// when absent, nil or false (never assigned).
pub(super) fn lti_settings_param(call: &Call) -> Option<&Param> {
    call.params.value("web_conference[lti_settings]").filter(|p| !matches!(p, Param::Null | Param::Bool(false)))
}

/// A `strong_anything` value once stored in the params' indifferent hash:
/// its hashes indifferent, JSON numbers kept.
pub(super) fn strong_anything_ruby(p: &Param) -> RubyValue {
    match p {
        Param::Null => RubyValue::Nil,
        Param::Bool(b) => RubyValue::Bool(*b),
        Param::Str(s) => RubyValue::Str(s.clone()),
        Param::Num(n) => n.parse().map(RubyValue::Int).unwrap_or_else(|_| RubyValue::Float(n.parse().unwrap_or_default())),
        Param::List(items) => RubyValue::Array(items.iter().map(strong_anything_ruby).collect()),
        Param::Hash(h) => {
            RubyValue::HashWithIndifferentAccess(h.iter().map(|(k, v)| (RubyValue::Str(k.clone()), strong_anything_ruby(v))).collect())
        }
    }
}

/// `settings[:lti_settings]`.
pub(super) fn lti_settings_of(settings: &[(RubyValue, RubyValue)]) -> Option<&RubyValue> {
    let key = RubyValue::Symbol("lti_settings".into());
    settings.iter().find(|(k, _)| *k == key).map(|(_, v)| v)
}

/// Rails adds validation errors in validator order: `description`, the
/// presence checks, `title`'s length, `lti_tool_valid`, then `duration`.
pub(super) fn sort_errors(errs: &mut [(&'static str, &'static str, &'static str)]) {
    let rank = |a: &str| ["description", "conference_type", "title", "settings", "duration"].iter().position(|x| *x == a).unwrap_or(5);
    errs.sort_by_key(|(a, _, _)| rank(a));
}

pub(super) fn decode_settings(raw: Option<&str>) -> Result<Vec<(RubyValue, RubyValue)>, Fallback> {
    let Some(raw) = raw.filter(|r| !r.trim().is_empty()) else { return Ok(vec![]) };
    match crate::api::raised::yaml(raw)? {
        yaml::Value::Hash(entries) => Ok(entries.into_iter().map(|(k, v)| (k.into(), v.into())).collect()),
        // indifferent access: its string keys answer the symbol lookups
        yaml::Value::HashWithIndifferentAccess(entries) => Ok(entries
            .into_iter()
            .map(|(k, v)| match k {
                yaml::Value::Str(k) => (RubyValue::Symbol(k), v.into()),
                k => (k.into(), v.into()),
            })
            .collect()),
        yaml::Value::Nil => Ok(vec![]),
        // `settings[key]` on what the column holds
        yaml::Value::Str(_) | yaml::Value::Binary(_) | yaml::Value::Symbol(_) | yaml::Value::Array(_) | yaml::Value::Int(_) => {
            Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()))
        }
        yaml::Value::Bool(b) => Err(Fallback::raised("NoMethodError", format!("undefined method '[]' for {b}"))),
        other => Err(Fallback::raised("NoMethodError", format!("undefined method '[]' for an instance of {}", ruby_class(&other)))),
    }
}

fn plugin_of_kind(kind: Option<&str>) -> Option<Plugin> {
    match kind {
        Some("BigBlueButtonConference") => Some(Plugin::BigBlueButton),
        Some("WimbaConference") => Some(Plugin::Wimba),
        Some("LtiConference") => Some(Plugin::Lti),
        _ => None,
    }
}

/// The autosave: a built conference's first save (row, stream item for its
/// author, `touch_context`), or an assigned existing one's save. Returns its id.
pub(crate) async fn save_event_conference(call: &Call, plan: &ConferencePlan) -> Result<i64, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(call).expect("require_user");
    let tz = crate::time_parse::request_zone(&call.ctx).await?;
    let now = call.ctx.clock.now_naive();
    let (ctx, _) = load_ctx(call, Kind::Course, &plan.course_id.to_string()).await?;
    match &plan.kind {
        PlanKind::New { plugin, title, description, start_at, end_at, user_settings } => {
            let title = match title.as_deref().filter(|t| !t.trim().is_empty()) {
                Some(t) => t.to_string(),
                None => "Course Web Conference".to_string(),
            };
            let conference_type = plugin.conference_type();
            let settings = initial_settings(format!("{}{}", call.origin, ctx.path()), *plugin, user_settings.as_ref());
            let uuid = securish_uuid();
            let context_code = ctx.code();
            let encoded = yaml::encode_ruby(&settings_ruby(&settings));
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
                    duration: None,
                    uuid: &uuid,
                    context_code: &context_code,
                    settings: &encoded,
                    root_account_id: ctx.root_account_id,
                    now,
                },
            )
            .await?;
            gdb::set_web_conference_dates(&mut tx, conf_id, *start_at, *end_at).await?;
            let data = StreamData {
                id: conf_id,
                title: &title,
                conference_type,
                ctx: &ctx,
                user_id: me,
                description: description.as_deref(),
                duration: None,
                now,
                uuid: &uuid,
                context_code: &context_code,
                settings: &settings,
                user_short_name: gdb::user_short_name(pool, me).await?,
                start_at: *start_at,
                end_at: *end_at,
            }
            .yaml(&tz);
            gdb::insert_conference_stream_item(&mut tx, conf_id, ctx.type_name(), ctx.id, &data, me, now).await?;
            tx.commit().await?;
            Ok(conf_id)
        }
        // write-safety-reset: the insert above is the New arm
        PlanKind::Existing { id, assign } => {
            let Some(a) = assign else { return Ok(*id) };
            let conf = canvas_db::calendar_rows::web_conferences_by_ids(pool, &[*id])
                .await?
                .pop()
                .ok_or(crate::api::Fallback::AFTER_WRITE)?;
            let plugin = plugin_of_kind(conf.kind.as_deref()).ok_or(crate::api::Fallback::AFTER_WRITE)?;
            let title = a.title.clone().or(conf.title.clone()).unwrap_or_default();
            let title = if title.trim().is_empty() { "Course Web Conference".to_string() } else { title };
            let description = a.description.clone().unwrap_or(conf.description.clone());
            let mut settings = decode_settings(conf.settings.as_deref())?;
            let given: Option<Vec<(String, RubyValue)>> = a.user_settings.as_ref().map(|u| {
                u.iter().map(|(k, v)| (k.clone(), crate::routes::migrations::param_to_ruby_value(v))).collect()
            });
            merge_user_settings(&mut settings, plugin, given.as_deref());
            let encoded = yaml::encode_ruby(&RubyValue::Hash(settings));
            let mut tx = pool.begin().await?;
            gdb::update_web_conference_fields(
                &mut tx, *id, &title, description.as_deref(), a.start_at, a.end_at, &encoded, "Course", conf.context_id, now,
                a.new_plugin.map(|p| (p.class_name(), p.conference_type())),
            )
            .await?;
            tx.commit().await?;
            Ok(*id)
        }
    }
}

/// `CalendarEvent#sync_conference` after the event saved: a changed event title,
/// a changed start as `scheduled_date` (on a conference loaded from the
/// database), `invite_users_from_context`, and its saves. Returns the invitees
/// before the invitations: the `invitees` association the response reads was
/// loaded then.
pub(crate) async fn sync_event_conference(
    call: &Call,
    conf_id: i64,
    built_here: bool,
    title_change: Option<&str>,
    start_change: Option<Option<NaiveDateTime>>,
) -> Result<Vec<i64>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let tz = crate::time_parse::request_zone(&call.ctx).await?;
    let now = call.ctx.clock.now_naive();
    let conf = canvas_db::calendar_rows::web_conferences_by_ids(pool, &[conf_id])
        .await?
        .pop()
        .ok_or(Fallback::AFTER_WRITE)?;
    if conf.context_type != "Course" {
        return Err(Fallback("calendar web_conference non-course context"));
    }
    let course_id = conf.context_id;
    let root = conf.root_account_id;
    let mut title = title_change.map(str::to_string).or(conf.title.clone()).unwrap_or_default();
    if title.trim().is_empty() {
        title = "Course Web Conference".to_string();
    }
    let mut settings = decode_settings(conf.settings.as_deref())?;
    // a conference loaded from the database merges its type's fields on every save
    let loaded_plugin = if built_here { None } else { plugin_of_kind(conf.kind.as_deref()) };
    if let Some(plugin) = loaded_plugin {
        let mut user: Vec<(String, RubyValue)> = plugin
            .user_setting_fields()
            .iter()
            .map(|(n, _)| {
                let key = RubyValue::Symbol((*n).to_string());
                (n.to_string(), settings.iter().find(|(k, _)| *k == key).map_or(RubyValue::Nil, |(_, v)| v.clone()))
            })
            .collect();
        if let Some(start) = start_change {
            if let Some(slot) = user.iter_mut().find(|(k, _)| k == "scheduled_date") {
                let zone = RubyValue::Object {
                    class: "ActiveSupport::TimeZone".into(),
                    ivars: vec![(RubyValue::Str("name".into()), RubyValue::Str(tz.iana.clone()))],
                };
                slot.1 = start.map_or(RubyValue::Nil, |t| twz(t, zone, &tz));
            }
        }
        merge_user_settings(&mut settings, plugin, Some(&user));
    }
    // `invite_users_from_context`: participating members who aren't invitees yet
    let members = gdb::course_participating_user_ids(pool, course_id, &gdb::course_user_ids(pool, course_id).await?).await?;
    let invitees: Vec<i64> = gdb::conference_participants(pool, conf_id)
        .await?
        .into_iter()
        .filter(|(_, t)| t.as_deref() == Some("invitee"))
        .map(|(u, _)| u)
        .collect();
    // `web_conference_invitation`: the new participants with an active membership,
    // when the course is available
    let participants: Vec<i64> = gdb::conference_participants(pool, conf_id).await?.into_iter().map(|(u, _)| u).collect();
    let new_participants: Vec<i64> = members.iter().copied().filter(|u| !participants.contains(u)).collect();
    let invitation = if !new_participants.is_empty() && canvas_db::notify_store::course_available(pool, course_id).await? {
        let users = gdb::course_active_member_ids(pool, course_id, &new_participants).await?;
        let users: Vec<i64> = new_participants.iter().copied().filter(|u| users.contains(u)).collect();
        crate::notifications::plan(pool, "Web Conference Invitation", &users, root).await?
    } else {
        None
    };
    let mut tx = pool.begin().await?;
    for uid in members.iter().filter(|u| !invitees.contains(u)) {
        gdb::upsert_conference_participant(&mut tx, conf_id, *uid, "invitee", root, now).await?;
    }
    let encoded = yaml::encode_ruby(&RubyValue::Hash(settings));
    gdb::update_web_conference_fields(
        &mut tx, conf_id, &title, conf.description.as_deref(), conf.start_at, conf.end_at, &encoded, "Course", course_id, now, None,
    )
    .await?;
    tx.commit().await?;
    if let Some((n, plan)) = invitation {
        let course_name = canvas_db::notify_store::names(pool, "courses", &[course_id]).await?.pop().unwrap_or_default();
        let base = crate::notifications::base_url(&call.ctx);
        let r = crate::notifications::web_conference_invitation(&base, course_id, &course_name, &title);
        let rendered = vec![r; plan.deliveries.len()];
        canvas_db::notify_store::write_in_zone(pool, &n, &plan, "WebConference", conf_id, Some(root), &rendered, now, &tz.iana, tz.utc_to_local(now)).await?;
    }
    Ok(invitees)
}

/// `web_conference_invitation.email.erb` and `.email.html.erb` for a course or group conference.
pub(super) fn render_conference_invitation(
    base: &str,
    ctx_path: &str,
    ctx_name: &str,
    title: &str,
) -> canvas_db::notify_store::Rendered {
    let link = format!("{base}{ctx_path}/conferences");
    let body = format!(
        "\nYou've been invited to participate in a web conference, {title} for {ctx_name}.\n\nYou can see the details here: {link}\n\n\n\n\n\n\n________________________________________\n\nYou received this email because you are participating in one or more classes using Canvas.  To change or turn off email notifications, visit:\n{base}/profile/communication\n\n"
    );
    let sentence = format!("You've been invited to participate in a web conference, {title} for {ctx_name}.");
    let inner = format!("\n<p>{}</p>\n", crate::redirect::html_escape(&sentence));
    let footer = format!(
        "<a href=\"{}\">\n    Click here to see the details\n  </a>",
        crate::redirect::html_escape(&link)
    );
    canvas_db::notify_store::Rendered {
        subject: format!("Web Conference Invitation: {ctx_name}"),
        body,
        html_body: crate::notifications::layout(base, &inner, Some(&footer)),
        url: Some(link),
        from_name: Some(ctx_name.to_string()),
        reply_to_name: None,
    }
}
