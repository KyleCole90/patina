//! `ConferencesController#create` and `#close` (JSON, from `ui/features/conferences`).
//!
//! Ported for the Wimba and BigBlueButton plugins: creating a conference makes no plugin
//! API call (BigBlueButton fetches recordings only once a meeting key exists). A course
//! conference created with `calendar_event` also saves its calendar event. Anything that
//! would notify invitees or enqueue invites stays with Rails.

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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Course,
    Group,
}

/// An `ActiveSupport::TimeWithZone` in UTC, its zone given (an alias to one
/// already in the document, or the zone object itself).
fn twz_in_utc(t: NaiveDateTime, zone: RubyValue) -> RubyValue {
    let s = |v: &str| RubyValue::Str(v.to_string());
    let time = canvas_jobs::ruby::naive_utc_to_yaml_time(t);
    RubyValue::Object {
        class: "ActiveSupport::TimeWithZone".into(),
        ivars: vec![(s("utc"), RubyValue::Time(time)), (s("zone"), zone), (s("time"), RubyValue::Time(time))],
    }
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
    let headers = req.headers().clone();
    let path = req.uri().path().to_string();
    let xhr = headers.get("x-requested-with").is_some_and(|v| v == "XMLHttpRequest");
    api::serve_json(app, req, move |call| async move {
        let web = !call.ctx.api;
        let res = create_action(call, kind, ctx, lang, headers, path, html).await?;
        // `after_action :cache_buster` outside `/api`
        let res = if web { crate::routes::auth::login_redirect::cache_buster(xhr, res) } else { res };
        // `format.html` answers only the success redirect here; Rails' HTML
        // refusals and pages differ from the JSON ones the action returns
        if html && res.status() != axum::http::StatusCode::FOUND {
            // write-safety: as HTML, create_action answers every write with a 302
            return Err(Fallback("conferences web create refusal HTML"));
        }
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

/// `require_config` and `reject_student_view_student`, plus the LTI conference placement
/// the port doesn't model.
/// `require_config` and `reject_student_view_student` (the JSON 401).
async fn prologue(call: &Call, ctx_path: &str) -> Result<Result<Vec<String>, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(call).expect("require_user");
    let plugins: Vec<String> = gdb::enabled_conference_plugins(pool)
        .await?
        .into_iter()
        .map(|p| p.name)
        .collect();
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    if super::feature_enabled(call, canvas_db::feature_flags::ContextRef::Account(site_admin), "conference_selection_lti_placement")
        .await?
    {
        return Err(Fallback("conference_selection_lti_placement enabled"));
    }
    if plugins.is_empty() {
        return super::before::conferences_not_configured(call, ctx_path).await.map(Err);
    }
    if gdb::user_has_student_view_enrollment(pool, me).await? {
        return Ok(Err(crate::routes::modules::web_unauthorized(call, true)?));
    }
    Ok(Ok(plugins))
}

fn param_text<'a>(call: &'a Call, name: &str) -> Result<Option<&'a str>, Fallback> {
    match call.params.value(name) {
        None | Some(Param::Null) => Ok(None),
        Some(p @ (Param::Str(_) | Param::Num(_) | Param::Bool(_))) => Ok(p.text()),
        Some(_) => Err(Fallback("web_conference param shape")),
    }
}

async fn create_action(
    call: Call,
    kind: Kind,
    raw_ctx: String,
    lang: Option<String>,
    headers: axum::http::HeaderMap,
    path: String,
    html: bool,
) -> Outcome {
    if let Some(res) = crate::routes::users::become_user_redirect(&call, &headers, &path).await? {
        return Ok(res);
    }
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");
    let (ctx, r) = load_ctx(&call, kind, &raw_ctx).await?;
    let ctx_path = match ctx.kind {
        Kind::Course => format!("/courses/{}", ctx.id),
        Kind::Group => format!("/groups/{}", ctx.id),
    };
    let plugins = match prologue(&call, &ctx_path).await? {
        Ok(p) => p,
        Err(res) => return Ok(res),
    };
    if !r.create_conferences {
        return Ok(unauthorized(&call));
    }

    // `params[:web_conference]`
    if !matches!(call.params.value("web_conference"), Some(Param::Hash(_))) {
        return Err(Fallback("web_conference param shape"));
    }
    // `create_or_update_calendar_event_for_conference` is nil outside a course
    let calendar_event = kind == Kind::Course
        && crate::routes::submissions::value_to_boolean(param_text(&call, "web_conference[calendar_event]")?);
    // `start_at=`/`end_at=`: an ISO time with its offset; "null" (the UI's
    // `URLSearchParams({start_at: null})`) casts to nil
    let time_param = |name: &str| -> Result<Option<NaiveDateTime>, Fallback> {
        match param_text(&call, name)? {
            None | Some("" | "null") => Ok(None),
            Some(raw) => chrono::DateTime::parse_from_rfc3339(raw.trim())
                .map(|t| Some(t.naive_utc()))
                .map_err(|_| Fallback("web_conference start_at/end_at format")),
        }
    };
    let param_start_at = time_param("web_conference[start_at]")?;
    let param_end_at = time_param("web_conference[end_at]")?;
    for unported in ["sync_attendees", "lti_settings"] {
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
    let mut val_errs: Vec<(&'static str, &'static str, &'static str)> = Vec::new();
    if title.chars().count() > 255 {
        val_errs.push(("title", "is too long (maximum is 255 characters)", "too_long"));
    }
    let description = param_text(&call, "web_conference[description]")?.map(str::to_string);
    if description.as_ref().is_some_and(|d| d.len() > 64 * 1024) {
        val_errs.push(("description", "is too long (maximum is 65535 characters)", "too_long"));
    }
    let duration = match param_text(&call, "web_conference[duration]")? {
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
    if !val_errs.is_empty() {
        return Ok(call.enc.render(axum::http::StatusCode::BAD_REQUEST, crate::api::error::record_errors(&val_errs)));
    }
    // `long_running?` makes `:resume` ask the plugin whether the meeting is
    // active: for BigBlueButton, `isMeetingRunning` with the conference's key,
    // which is nil until it starts. The request doesn't depend on the writes,
    // so it's made first; a call Rails gets `nil` from leaves it inactive.
    if duration.is_none() {
        if plugin != Plugin::BigBlueButton {
            return Err(Fallback("web_conference long_running active? check"));
        }
        let bbb = super::bbb::Bbb::load(pool, &call.ctx.app.encryption_keys).await?;
        let fallback = bbb.uses_fallback(None);
        bbb.send_request(pool, call.ctx.app.test_mode, "isMeetingRunning", &[("meetingID", "")], fallback).await?;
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
    let start_at = param_start_at;
    let end_at = param_end_at.or_else(|| start_at.zip(duration).map(|(s, d)| s + chrono::Duration::nanoseconds((d * 60e9) as i64)));
    let event = match calendar_event {
        true => Some(plan_conference_event(&call, ctx.id, start_at, end_at).await?),
        false => None,
    };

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
    .yaml();
    gdb::insert_conference_stream_item(&mut tx, conf_id, ctx.type_name(), ctx.id, &data, me, now).await?;
    settings.push(("invite_all", Setting::Bool(invite_all)));
    if remove_observers {
        settings.push(("remove_observers", Setting::Bool(true)));
    }
    let second_settings = yaml::encode_ruby(&settings_ruby(&settings));
    if let Some(plan) = &event {
        // the event's save autosaves the conference (its settings changed) first
        gdb::update_conference_settings(&mut tx, conf_id, &second_settings, ctx.type_name(), ctx.id, now).await?;
        tx.commit().await?;
        save_conference_event(&call, plan, ctx.id, ctx.root_account_id, conf_id, &title, now).await?;
        tx = pool.begin().await?;
    }

    // `add_initiator(@current_user)`, then the invitees (`add_user` keeps the row, changes its type)
    gdb::upsert_conference_participant(&mut tx, conf_id, me, "initiator", ctx.root_account_id, now).await?;
    for uid in &invitees {
        gdb::upsert_conference_participant(&mut tx, conf_id, *uid, "invitee", ctx.root_account_id, now).await?;
    }
    gdb::update_conference_settings(&mut tx, conf_id, &second_settings, ctx.type_name(), ctx.id, now).await?;
    tx.commit().await?;

    if let Some((n, plan)) = invitation {
        let tbl = match ctx.kind {
            Kind::Course => "courses",
            Kind::Group => "groups",
        };
        let ctx_name = canvas_db::notify_store::names(pool, tbl, &[ctx.id]).await?.pop().unwrap_or_default();
        let base = crate::notifications::base_url(&call.ctx);
        let r = render_conference_invitation(&base, &ctx.path(), &ctx_name, &title);
        let rendered = vec![r; plan.deliveries.len()];
        canvas_db::notify_store::write(pool, &n, &plan, "WebConference", conf_id, Some(ctx.root_account_id), &rendered, now)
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
struct ConferenceEvent {
    start_at: NaiveDateTime,
    end_at: NaiveDateTime,
    all_day: bool,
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
) -> Result<ConferenceEvent, Fallback> {
    use canvas_db::notify_store as ns;
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(call).expect("require_user");
    // `populate_missing_dates`
    let (Some(start), Some(end)) = (start_at.or(end_at), end_at.or(start_at)) else {
        return Err(Fallback("conference calendar event without dates"));
    };
    let end = end.max(start);
    // `all_day` and the dates' zone are the request's (`Time.zone`)
    let zone = match canvas_db::users::profile(pool, me).await?.and_then(|u| u.time_zone) {
        Some(z) => Some(z),
        None => canvas_db::accounts::layout(pool, call.ctx.domain_root_account.id).await?.and_then(|r| r.default_time_zone),
    };
    if zone.as_deref().is_some_and(|z| !matches!(z, "UTC" | "Etc/UTC")) {
        return Err(Fallback("conference calendar event non-UTC zone"));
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
    // `zoned_start_at.strftime("%H:%M") == "00:00"`, then `beginning_of_day`
    let midnight = |t: NaiveDateTime| t.date().and_time(chrono::NaiveTime::MIN);
    let all_day = start == end && start.format("%H:%M").to_string() == "00:00";
    let (start, end) = if all_day { (midnight(start), midnight(end)) } else { (start, end) };
    // `new_event_created` to `participants(include_observers: true)` (no `@updating_user`)
    let mut broadcast = None;
    if ns::course_available(pool, course_id).await? {
        let users = ns::course_participants_with_observers_by_date(pool, course_id).await?;
        let root = ns::course_root_account_id(pool, course_id).await?;
        if let Some((n, plan)) = crate::notifications::plan(pool, "New Event Created", &users, root).await? {
            let recipients: Vec<i64> = plan.deliveries.iter().map(|d| d.user_id).collect();
            let zones = crate::notifications::Zones::load(pool, &recipients, root).await?;
            let course_name = ns::names(pool, "courses", &[course_id]).await?.pop().unwrap_or_default();
            broadcast = Some((n, plan, course_name, root, zones));
        }
    }
    Ok(ConferenceEvent { start_at: start, end_at: end, all_day, broadcast })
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
            start_at: Some(plan.start_at),
            end_at: Some(plan.end_at),
            context_id: course_id,
            context_type: "Course",
            workflow_state: "active",
            user_id: None,
            all_day: Some(plan.all_day),
            all_day_date: plan.all_day.then(|| plan.start_at.date()),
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
    sync_event_conference(call, conf_id, true, Some(title), Some(Some(plan.start_at)))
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
                Some(plan.start_at),
                Some(plan.end_at),
                now,
            )
        });
        canvas_db::notify_store::write(pool, n, p, "CalendarEvent", row.id, Some(*root), &rendered, now).await?;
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
    settings: &'a [(&'a str, Setting)],
    user_short_name: Option<String>,
    /// The calendar event's dates a conference built through it starts with.
    start_at: Option<NaiveDateTime>,
    end_at: Option<NaiveDateTime>,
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
            ("start_at", self.start_at.map_or(RubyValue::Nil, |t| twz_in_utc(t, RubyValue::Alias(2)))),
            ("end_at", self.end_at.map_or(RubyValue::Nil, |t| twz_in_utc(t, RubyValue::Alias(2)))),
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
        user_settings: Option<Vec<(String, Option<String>)>>,
    },
    /// `WebConference.find(id)`, with `assign_attributes` when the user may update it.
    Existing { id: i64, assign: Option<Assign> },
}

struct Assign {
    title: Option<String>,
    description: Option<Option<String>>,
    start_at: Option<NaiveDateTime>,
    end_at: Option<NaiveDateTime>,
    user_settings: Option<Vec<(String, Option<String>)>>,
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

fn web_conference_text<'a>(h: &'a indexmap::IndexMap<String, Param>, key: &str) -> Result<Option<&'a str>, Fallback> {
    match h.get(key) {
        None | Some(Param::Null) => Ok(None),
        Some(p @ (Param::Str(_) | Param::Num(_) | Param::Bool(_))) => Ok(p.text()),
        Some(_) => Err(Fallback("calendar web_conference param shape")),
    }
}

fn web_conference_user_settings(h: &indexmap::IndexMap<String, Param>) -> Result<Option<Vec<(String, Option<String>)>>, Fallback> {
    match h.get("user_settings") {
        None => Ok(None),
        Some(Param::Hash(us)) => us
            .iter()
            .map(|(k, v)| match v {
                Param::Null => Ok((k.clone(), None)),
                Param::Str(_) | Param::Num(_) | Param::Bool(_) => Ok((k.clone(), v.text().map(str::to_string))),
                _ => Err(Fallback("calendar web_conference user_settings shape")),
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        Some(_) => Err(Fallback("calendar web_conference user_settings shape")),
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
    if h.contains_key("lti_settings") {
        return Err(Fallback("calendar web_conference lti_settings"));
    }
    let (ctx, r) = load_ctx(call, Kind::Course, &course_id.to_string()).await?;
    let title = web_conference_text(h, "title")?.map(str::to_string);
    let description = web_conference_text(h, "description")?.map(str::to_string);
    let user_settings = web_conference_user_settings(h)?;
    if let Some(raw_id) = h.get("id").filter(|p| !matches!(p, Param::Null)) {
        let id = raw_id.text().and_then(|t| t.trim().parse::<i64>().ok()).ok_or(Fallback("calendar web_conference id"))?;
        let Some(conf) = canvas_db::calendar_rows::web_conferences_by_ids(pool, &[id]).await?.pop() else {
            return Err(Fallback("calendar web_conference not found"));
        };
        if conf.context_type != "Course" || conf.context_id != course_id {
            return Err(Fallback("calendar web_conference from another context"));
        }
        // `finished?` asks the plugin once a conference has started
        if conf.started_at.is_some() {
            return Err(Fallback("calendar web_conference started"));
        }
        if let Some(t) = web_conference_text(h, "conference_type")? {
            if Some(t) != conf.conference_type.as_deref() {
                return Err(Fallback("calendar web_conference type change"));
            }
        }
        if !matches!(conf.kind.as_deref(), Some("BigBlueButtonConference" | "WimbaConference")) {
            return Err(Fallback("calendar web_conference plugin"));
        }
        let can_update = r.create_conferences && r.content_edit;
        let assign = can_update.then(|| Assign {
            title: title.clone(),
            description: h.contains_key("description").then(|| description.clone()),
            start_at,
            end_at,
            user_settings: user_settings.clone(),
        });
        let changed = assign.as_ref().is_some_and(|a| {
            a.title.as_ref().is_some_and(|t| Some(t.as_str()) != conf.title.as_deref())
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
    // `valid_params.values.any?(&:present?)`, start_at/end_at included
    let present = |v: &Option<String>| v.as_deref().is_some_and(|s| !s.trim().is_empty());
    let raw_type = web_conference_text(h, "conference_type")?.map(str::to_string);
    if !(present(&title) || present(&description) || present(&raw_type) || start_at.is_some() || end_at.is_some()
        || user_settings.as_ref().is_some_and(|u| !u.is_empty()))
    {
        return Ok(EventConference::Detach);
    }
    // `authorized_action(conference, user, :create)`
    if !r.create_conferences {
        return Ok(EventConference::Respond(unauthorized(call)));
    }
    if raw_type.as_deref() == Some("LtiConference") {
        return Err(Fallback("calendar web_conference LTI"));
    }
    let enabled: Vec<String> = gdb::enabled_conference_plugins(pool).await?.into_iter().map(|p| p.name).collect();
    let plugin = raw_type
        .as_deref()
        .and_then(Plugin::from_type)
        .filter(|p| enabled.iter().any(|n| n == p.plugin_name()));
    let Some(plugin) = plugin else {
        if raw_type.as_deref().is_some_and(|t| !t.is_empty()) && Plugin::from_type(raw_type.as_deref().unwrap()).is_none() {
            return Err(Fallback("calendar web_conference unmodeled plugin"));
        }
        // conference_type= found no such type: the autosave validation fails
        return Ok(EventConference::Respond(call.error(crate::api::ApiError::Json(
            axum::http::StatusCode::BAD_REQUEST,
            json!({ "errors": { "web_conference.conference_type": [{
                "attribute": "web_conference.conference_type", "message": "can't be blank", "type": "blank"
            }] } }),
        ))));
    };
    if title.as_ref().is_some_and(|t| t.chars().count() > 255)
        || description.as_ref().is_some_and(|d| d.len() > 64 * 1024)
    {
        return Err(Fallback("calendar web_conference validation error"));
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
    // `scheduled_date` is written as a TimeWithZone in the request's zone
    let me = viewer_id(call).expect("require_user");
    let zone = canvas_db::users::profile(pool, me).await?.and_then(|u| u.time_zone);
    if zone.as_deref().is_some_and(|z| !matches!(z, "UTC" | "Etc/UTC")) {
        return Err(Fallback("calendar web_conference non-UTC zone"));
    }
    Ok(())
}

/// `cast_setting(value, type)` for one user setting field.
fn cast_user_setting(value: RubyValue, boolean: bool) -> RubyValue {
    if !boolean {
        return value;
    }
    let text = match &value {
        RubyValue::Str(s) => s.clone(),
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

fn decode_settings(raw: Option<&str>) -> Result<Vec<(RubyValue, RubyValue)>, Fallback> {
    let Some(raw) = raw.filter(|r| !r.trim().is_empty()) else { return Ok(vec![]) };
    match crate::api::raised::yaml(raw)? {
        yaml::Value::Hash(entries) => Ok(entries.into_iter().map(|(k, v)| (k.into(), v.into())).collect()),
        yaml::Value::Nil => Ok(vec![]),
        _ => Err(Fallback("web_conference settings shape")),
    }
}

fn plugin_of_kind(kind: Option<&str>) -> Option<Plugin> {
    match kind {
        Some("BigBlueButtonConference") => Some(Plugin::BigBlueButton),
        Some("WimbaConference") => Some(Plugin::Wimba),
        _ => None,
    }
}

/// The autosave: a built conference's first save (row, stream item for its
/// author, `touch_context`), or an assigned existing one's save. Returns its id.
pub(crate) async fn save_event_conference(call: &Call, plan: &ConferencePlan) -> Result<i64, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(call).expect("require_user");
    let now = call.ctx.clock.now_naive();
    let (ctx, _) = load_ctx(call, Kind::Course, &plan.course_id.to_string()).await?;
    match &plan.kind {
        PlanKind::New { plugin, title, description, start_at, end_at, user_settings } => {
            let title = match title.as_deref().filter(|t| !t.trim().is_empty()) {
                Some(t) => t.to_string(),
                None => "Course Web Conference".to_string(),
            };
            let conference_type = match plugin {
                Plugin::Wimba => "Wimba",
                Plugin::BigBlueButton => "BigBlueButton",
            };
            // `settings[:default_return_url] = named_context_url(context, :context_url, include_host: true)`
            let mut settings: Vec<(&str, Setting)> =
                vec![("default_return_url", Setting::Str(format!("{}{}", call.origin, ctx.path())))];
            // `user_settings=` then `merge_user_settings` (the built type's fields)
            if let Some(us) = user_settings.as_ref().filter(|u| !u.is_empty()) {
                for (name, boolean) in plugin.user_setting_fields() {
                    let raw = us.iter().find(|(k, _)| k == name).and_then(|(_, v)| v.clone());
                    let v = if *boolean {
                        Setting::Bool(raw.as_deref().is_some_and(|s| matches!(s, "1" | "on" | "true")))
                    } else {
                        raw.map_or(Setting::Nil, Setting::Str)
                    };
                    settings.push((name, v));
                }
            }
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
            .yaml();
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
                u.iter().map(|(k, v)| (k.clone(), v.clone().map_or(RubyValue::Nil, RubyValue::Str))).collect()
            });
            merge_user_settings(&mut settings, plugin, given.as_deref());
            let encoded = yaml::encode_ruby(&RubyValue::Hash(settings));
            let mut tx = pool.begin().await?;
            gdb::update_web_conference_fields(
                &mut tx, *id, &title, description.as_deref(), a.start_at, a.end_at, &encoded, "Course", conf.context_id, now,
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
    let now = call.ctx.clock.now_naive();
    let conf = canvas_db::calendar_rows::web_conferences_by_ids(pool, &[conf_id])
        .await?
        .pop()
        .ok_or(Fallback("conference vanished"))?;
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
                    ivars: vec![(RubyValue::Str("name".into()), RubyValue::Str("Etc/UTC".into()))],
                };
                slot.1 = start.map_or(RubyValue::Nil, |t| twz_in_utc(t, zone));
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
        &mut tx, conf_id, &title, conf.description.as_deref(), conf.start_at, conf.end_at, &encoded, "Course", course_id, now,
    )
    .await?;
    tx.commit().await?;
    if let Some((n, plan)) = invitation {
        let course_name = canvas_db::notify_store::names(pool, "courses", &[course_id]).await?.pop().unwrap_or_default();
        let base = crate::notifications::base_url(&call.ctx);
        let r = crate::notifications::web_conference_invitation(&base, course_id, &course_name, &title);
        let rendered = vec![r; plan.deliveries.len()];
        canvas_db::notify_store::write(pool, &n, &plan, "WebConference", conf_id, Some(root), &rendered, now).await?;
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
