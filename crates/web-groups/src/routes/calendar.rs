//! Route group `calendar` (`rust/docs/route-groups.md`):
//! - `CalendarEventsApiController`
//! - `AppointmentGroupsController`
//! - `AccountCalendarsApiController`
//! - `CalendarsController#show` (`/calendar`, `/calendar2`)
//! - `AppointmentGroupsController#edit`
//! - `CalendarEventsController` HTML actions (named fallbacks)

pub use canvas_web_core::routes::calendar::*;
mod account_calendars;
mod ag_web;
mod appointment_groups;
pub(crate) mod assignments_cal;
pub(crate) mod events_api;
mod events_web;
mod feed;
pub(crate) mod json;
mod pages;
mod rrule;
pub(crate) mod tz;

use std::collections::HashMap;

use axum::Router;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post};
use canvas_core::yaml::{self as ryaml, Value as YVal};
use canvas_db::calendar_rows as cdb;
use canvas_db::calendar_rows::{CourseCalRow, TermDatesRow, UserCalRow};
use canvas_policy::Policy;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, UserId};
use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Utc};

use super::ported;
use crate::AppState;
use crate::api::{ApiError, Call, Fallback, Params};

pub fn routes() -> Router<AppState> {
    Router::new()
        // CalendarEventsApiController
        .route(
            "/api/v1/calendar_events",
            ported(get(events_api::index).post(events_api::create)),
        )
        .route(
            "/api/v1/calendar_events/",
            ported(get(events_api::index).post(events_api::create)),
        )
        .route(
            "/api/v1/calendar_events.json",
            ported(get(events_api::index).post(events_api::create)),
        )
        .route(
            "/api/v1/users/{user_id}/calendar_events",
            ported(get(events_api::user_index)),
        )
        .route(
            "/api/v1/calendar_events/visible_contexts",
            ported(get(events_api::visible_contexts)),
        )
        .route(
            "/api/v1/calendar_events/save_selected_contexts",
            ported(post(events_api::save_selected_contexts)),
        )
        .route(
            "/api/v1/calendar_events/save_enabled_account_calendars",
            ported(post(events_api::save_enabled_account_calendars)),
        )
        .route(
            "/api/v1/calendar_events/{id}",
            ported(
                get(events_api::show)
                    .put(events_api::update)
                    .delete(events_api::destroy)
                    .post(events_api::method_override),
            ),
        )
        .route(
            "/api/v1/calendar_events/{id}/reservations",
            ported(post(events_api::reserve_self)),
        )
        .route(
            "/api/v1/calendar_events/{id}/reservations/{participant_id}",
            ported(post(events_api::reserve_participant)),
        )
        .route(
            "/api/v1/calendar_events/{id}/participants",
            ported(get(events_api::participants)),
        )
        .route(
            "/api/v1/courses/{course_id}/calendar_events/timetable",
            ported(
                get(events_api::get_course_timetable)
                    .post(events_api::set_course_timetable),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/calendar_events/timetable_events",
            ported(post(events_api::set_course_timetable_events)),
        )
        .route("/feeds/calendars/{feed_code}", ported(get(feed::public_feed)))
        // AppointmentGroupsController
        .route(
            "/api/v1/appointment_groups",
            ported(get(appointment_groups::index).post(appointment_groups::create)),
        )
        .route(
            "/api/v1/appointment_groups/next_appointment",
            ported(get(appointment_groups::next_appointment)),
        )
        .route(
            "/api/v1/appointment_groups/{id}",
            ported(
                get(appointment_groups::show)
                    .put(appointment_groups::update)
                    .delete(appointment_groups::destroy),
            ),
        )
        .route(
            "/api/v1/appointment_groups/{id}/users",
            ported(get(appointment_groups::users)),
        )
        .route(
            "/api/v1/appointment_groups/{id}/groups",
            ported(get(appointment_groups::groups)),
        )
        // AccountCalendarsApiController
        .route(
            "/api/v1/account_calendars",
            ported(get(account_calendars::index)),
        )
        .route(
            "/api/v1/account_calendars/{account_id}",
            ported(get(account_calendars::show).put(account_calendars::update)),
        )
        .route(
            "/api/v1/accounts/{account_id}/account_calendars",
            ported(
                get(account_calendars::all_calendars)
                    .put(account_calendars::bulk_update),
            ),
        )
        .route(
            "/api/v1/accounts/{account_id}/visible_calendars_count",
            ported(get(account_calendars::visible_calendars_count)),
        )
        // HTML pages
        .route("/calendar", ported(get(pages::calendars_show)))
        .route("/calendar2", ported(get(pages::calendars_show)))
        .route("/courses/{course_id}/calendar", ported(get(pages::context_calendars_show)))
        .route("/groups/{group_id}/calendar", ported(get(pages::context_calendars_show)))
        .route(
            "/course_sections/{course_section_id}/calendar_events/{id}",
            ported(get(pages::section_calendar_event_show)),
        )
        .route("/appointment_groups", ported(get(ag_web::web_index)))
        .route("/appointment_groups/{id}", ported(get(ag_web::web_show)))
        .route(
            "/appointment_groups/{id}/edit",
            ported(get(pages::appointment_group_edit)),
        )
        .route(
            "/courses/{course_id}/calendar_events/new",
            ported(get(pages::calendar_event_new_html)),
        )
        .route(
            "/groups/{group_id}/calendar_events/new",
            ported(get(pages::calendar_event_new_html)),
        )
        .route(
            "/users/{user_id}/calendar_events/new",
            ported(get(pages::calendar_event_new_html)),
        )
        .route(
            "/accounts/{account_id}/calendar_events/new",
            ported(get(pages::calendar_event_new_html)),
        )
        .route(
            "/courses/{course_id}/calendar_events/{id}/edit",
            ported(get(pages::calendar_event_edit_html)),
        )
        .route(
            "/groups/{group_id}/calendar_events/{id}/edit",
            ported(get(pages::calendar_event_edit_html)),
        )
        .route(
            "/users/{user_id}/calendar_events/{id}/edit",
            ported(get(pages::calendar_event_edit_html)),
        )
        .route(
            "/accounts/{account_id}/calendar_events/{id}/edit",
            ported(get(pages::calendar_event_edit_html)),
        )
        .route(
            "/courses/{course_id}/calendar_events",
            ported(post(events_web::course_create)),
        )
        .route(
            "/courses/{course_id}/calendar_events.json",
            ported(post(events_web::course_create)),
        )
        .route(
            "/groups/{group_id}/calendar_events",
            ported(post(events_web::group_create)),
        )
        .route(
            "/groups/{group_id}/calendar_events.json",
            ported(post(events_web::group_create)),
        )
        .route(
            "/users/{user_id}/calendar_events",
            ported(post(events_web::user_create)),
        )
        .route(
            "/users/{user_id}/calendar_events.json",
            ported(post(events_web::user_create)),
        )
        .route(
            "/accounts/{account_id}/calendar_events",
            ported(post(events_web::account_create)),
        )
        .route(
            "/accounts/{account_id}/calendar_events.json",
            ported(post(events_web::account_create)),
        )
        .route(
            "/courses/{course_id}/calendar_events/{id}",
            ported(
                get(pages::calendar_event_show_html)
                    .put(events_web::course_update)
                    .patch(events_web::course_update)
                    .delete(events_web::course_destroy),
            ),
        )
        .route(
            "/groups/{group_id}/calendar_events/{id}",
            ported(
                get(pages::calendar_event_show_html)
                    .put(events_web::group_update)
                    .patch(events_web::group_update)
                    .delete(events_web::group_destroy),
            ),
        )
        .route(
            "/users/{user_id}/calendar_events/{id}",
            ported(
                get(pages::calendar_event_show_html)
                    .put(events_web::user_update)
                    .patch(events_web::user_update)
                    .delete(events_web::user_destroy),
            ),
        )
        .route(
            "/accounts/{account_id}/calendar_events/{id}",
            ported(
                get(pages::calendar_event_show_html)
                    .put(events_web::account_update)
                    .patch(events_web::account_update)
                    .delete(events_web::account_destroy),
            ),
        )
}

pub(crate) type Outcome = Result<Response, Fallback>;

/// `Model.find(raw)`'s id ([`crate::api::find::find_id`]), or
/// [`crate::api::find::NO_ROW`] for the `RecordNotFound` of a form `find`
/// can't read (`"abc"`, `"12abc"`): the caller's lookup then misses.
pub(crate) fn parse_id(raw: &str) -> Result<i64, Fallback> {
    Ok(crate::api::find::find_id(raw)?.unwrap_or(crate::api::find::NO_ROW))
}

/// `api_find(CourseSection, raw)` (or, with `active` = the course and its
/// active section ids, `api_find(course.active_course_sections, raw)`):
/// `None` is the `RecordNotFound`. A plain id is checked by the caller's
/// lookup ([`crate::api::find::NO_ROW`] when no row can have it).
pub(crate) async fn api_find_section(
    ctx: &crate::ctx::Ctx,
    active: Option<(i64, &[i64])>,
    raw: &str,
) -> Result<Option<i64>, Fallback> {
    use crate::api::find::SisKey;
    Ok(match crate::api::find::sis_key(raw)? {
        None => None,
        Some(SisKey::Id(id)) => match active {
            Some((_, ids)) => ids.contains(&id).then_some(id),
            None => Some(id),
        },
        Some(SisKey::Column(name, value)) => match name.as_str() {
            "sis_section_id" | "sis_integration_id" => {
                let pool = ctx.app.db.default_pool();
                let root = ctx.domain_root_account.id;
                let integration = name == "sis_integration_id";
                cdb::section_id_by_sis(pool, active.map(|a| a.0), integration, &value, root).await?
            }
            _ => None,
        },
    })
}

/// `where(id: raw).first` / `find_by(id: raw)`'s id
/// ([`crate::api::find::where_id`]: `"12abc"` is 12), or
/// [`crate::api::find::NO_ROW`] when no row can match.
pub(crate) fn where_id(raw: &str) -> i64 {
    crate::api::find::where_id(raw).unwrap_or(crate::api::find::NO_ROW)
}

/// `require_user` before_action.
pub(crate) fn require_user(call: &Call) -> Result<Result<i64, Response>, Fallback> {
    match &call.ctx.login {
        None => Ok(Err(call.error(ApiError::Unauthenticated))),
        Some(l) if l.pseudonym.is_none() => Err(Fallback::LOGIN_REQUIRED),
        Some(l) => Ok(Ok(l.user.id)),
    }
}

/// Checks if a `CourseCalRow` is concluded (`Course#concluded?`).
pub(crate) fn course_concluded(
    c: &CourseCalRow,
    term: Option<&TermDatesRow>,
    now: NaiveDateTime,
) -> bool {
    if c.workflow_state == "completed" {
        return true;
    }
    if c.restrict_enrollments_to_course_dates.unwrap_or(false) {
        c.conclude_at.is_some_and(|t| t < now)
    } else {
        term.and_then(|t| t.end_at).is_some_and(|t| t < now)
    }
}

/// Course settings helpers (`friendly_name`, `course_color`, `public_syllabus`, etc.).
pub(crate) fn course_settings(c: &CourseCalRow) -> Settings {
    Settings::parse(c.settings.as_deref())
}

pub(crate) fn course_is_public_for_calendar(c: &CourseCalRow, has_user: bool) -> bool {
    let s = course_settings(c);
    let is_public = c.is_public.unwrap_or(false);
    let is_public_to_auth = s.truthy("is_public_to_auth_users");
    let public_syllabus = s.truthy("public_syllabus");
    let public_syllabus_to_auth = match s.get("public_syllabus_to_auth") {
        Some(_) => s.truthy("public_syllabus_to_auth"),
        None => is_public_to_auth,
    };
    is_public
        || public_syllabus
        || (has_user && (public_syllabus_to_auth || is_public_to_auth))
}

/// Writes `User#set_preference(key, value)` (no sub_key), matching `UserPreferenceValue::UserMethods#set_preference`.
pub(crate) async fn set_user_pref(
    pool: &canvas_db::PgPool,
    user: &UserCalRow,
    key: &str,
    value: YVal,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let is_present = match &value {
        YVal::Nil => false,
        YVal::Bool(b) => *b,
        YVal::Str(s) => !s.trim().is_empty(),
        YVal::Array(a) => !a.is_empty(),
        YVal::Hash(h) | YVal::HashWithIndifferentAccess(h) => !h.is_empty(),
        _ => true,
    };

    let mut entries: Vec<(YVal, YVal)> = match user.preferences.as_deref() {
        Some(raw) if !raw.trim().is_empty() => match crate::api::raised::yaml(raw)? {
            YVal::Hash(e) | YVal::HashWithIndifferentAccess(e) => e,
            YVal::Nil => vec![],
            _ => {
                return Err(Fallback::raised(
                    "NoMethodError",
                    "undefined method '[]=' for non-Hash preferences".to_string(),
                ));
            }
        },
        _ => vec![],
    };

    let new_pref_val = if is_present {
        let encoded_ext = ryaml::encode(&value);
        cdb::upsert_user_preference_value(pool, user.id, key, &encoded_ext).await?;
        YVal::Symbol("external".into())
    } else {
        value
    };

    let mut replaced = false;
    for (k, v) in &mut entries {
        if matches!(k, YVal::Symbol(s) | YVal::Str(s) if s == key) {
            *v = new_pref_val.clone();
            replaced = true;
            break;
        }
    }
    if !replaced {
        entries.push((YVal::Symbol(key.into()), new_pref_val));
    }
    let encoded_prefs = ryaml::encode(&YVal::Hash(entries));
    cdb::update_user_preferences_column(pool, user.id, &encoded_prefs, now).await?;
    Ok(())
}

/// Reads `user.get_preference(:selected_calendar_contexts)` as `Option<Vec<String>>`.
pub(crate) async fn get_selected_calendar_contexts(
    pool: &canvas_db::PgPool,
    user: &UserCalRow,
) -> Result<Option<Vec<String>>, Fallback> {
    let Some(val) = get_user_pref(pool, user, "selected_calendar_contexts").await? else {
        return Ok(None);
    };
    match val {
        YVal::Nil => Ok(None),
        YVal::Array(items) => Ok(Some(
            items
                .into_iter()
                .filter_map(|v| match v {
                    YVal::Str(s) => Some(s),
                    YVal::Int(n) => Some(n.to_string()),
                    _ => None,
                })
                .collect(),
        )),
        YVal::Str(s) => Ok(Some(if s.is_empty() { vec![] } else { vec![s] })),
        _ => Ok(None),
    }
}

/// Reads `user.custom_colors` (returns fallback if user prefers high contrast with custom colors).
pub(crate) async fn get_user_custom_colors(
    pool: &canvas_db::PgPool,
    user: &UserCalRow,
    high_contrast: bool,
) -> Result<HashMap<String, String>, Fallback> {
    let Some(val) = get_user_pref(pool, user, "custom_colors").await? else {
        return Ok(HashMap::new());
    };
    let mut map = HashMap::new();
    if let Some(entries) = val.as_hash() {
        for (k, v) in entries {
            if let (Some(ks), Some(vs)) = (
                match k {
                    YVal::Str(s) | YVal::Symbol(s) => Some(s.as_str()),
                    _ => None,
                },
                v.as_str(),
            ) {
                map.insert(ks.to_string(), vs.to_string());
            }
        }
    }
    if high_contrast {
        for color in map.values_mut() {
            if let Some(darkened) = apply_high_contrast(color) {
                *color = darkened;
            }
        }
    }
    Ok(map)
}

/// `User#apply_contrast` for one hex color against `"ffffff"` (`WCAGColorContrast.ratio >= 4.5`).
fn apply_high_contrast(raw: &str) -> Option<String> {
    fn wcag_white_ratio(hex_no_hash: &str) -> Option<f64> {
        if !matches!(hex_no_hash.len(), 3 | 6) || !hex_no_hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        // The gem doubles a 3-digit color as a string: "abc" reads as "abcabc".
        let rgb = if hex_no_hash.len() == 3 {
            hex_no_hash.repeat(2)
        } else {
            hex_no_hash.to_string()
        };
        let chan = |i: usize| {
            let c = u8::from_str_radix(&rgb[i..i + 2], 16).ok()? as f64 / 255.0;
            Some(if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) })
        };
        let lum = 0.2126 * chan(0)? + 0.7152 * chan(2)? + 0.0722 * chan(4)?;
        Some(1.05 / (lum + 0.05))
    }

    let mut color = raw.to_string();
    loop {
        let stripped: String = color.chars().filter(|&c| c != '#').collect();
        if wcag_white_ratio(&stripped)? >= 4.5 {
            return Some(color);
        }
        if color.len() == 4 {
            let expanded: String = stripped.chars().flat_map(|c| [c, c]).collect();
            color = format!("#{expanded}");
        }
        let hex = color.strip_prefix('#')?;
        if hex.len() != 6 {
            return None;
        }
        let mut out = String::with_capacity(7);
        out.push('#');
        for i in [0, 2, 4] {
            let v = u8::from_str_radix(&hex[i..i + 2], 16).ok()?;
            let d = (f64::from(v) * 0.85).round().clamp(0.0, 255.0) as u8;
            out.push_str(&format!("{d:02x}"));
        }
        color = out;
    }
}

/// Checks `user.roles(@domain_root_account).include?("admin")`.
pub(crate) fn user_is_root_account_admin(p: &Policy, user: UserId, domain_root: AccountId) -> bool {
    let chain = [domain_root, p.site_admin()];
    p.facts.account_users.iter().any(|au| {
        au.active && au.user == user && {
            let a = p.account(au.account);
            chain.contains(&au.account) || a.root.is_some_and(|r| chain.contains(&r))
        }
    })
}

/// Parses `Api::ISO8601_REGEX` (`YYYY-MM-DDTHH:MM:SS(.frac)?(Z|[+-]HH:MM)?`) in UTC.
pub(crate) fn parse_api_iso8601(raw: &str) -> Option<NaiveDateTime> {
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        return Some(dt.with_timezone(&Utc).naive_utc());
    }
    // Without timezone suffix -> treat as UTC (Time.zone in test env is UTC)
    if let Ok(ndt) = NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S%.f") {
        return Some(ndt);
    }
    if let Ok(ndt) = NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S") {
        return Some(ndt);
    }
    None
}

/// Parses a `start_at`/`end_at` parameter on writes (ISO8601 or YYYY-MM-DD or space-separated UTC).
pub(crate) fn parse_write_timestamp(raw: &str) -> Option<NaiveDateTime> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(dt) = parse_api_iso8601(s) {
        return Some(dt);
    }
    if let Some(d) = parse_api_date(s) {
        return d.and_hms_opt(0, 0, 0);
    }
    if let Ok(ndt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S") {
        return Some(ndt);
    }
    if let Ok(ndt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S UTC") {
        return Some(ndt);
    }
    None
}

pub(crate) fn beginning_of_day(d: NaiveDate) -> NaiveDateTime {
    d.and_time(NaiveTime::from_hms_opt(0, 0, 0).unwrap())
}

pub(crate) fn end_of_day(d: NaiveDate) -> NaiveDateTime {
    d.and_time(NaiveTime::from_hms_nano_opt(23, 59, 59, 999_999_000).unwrap())
}

/// Sanitize incoming HTML for `process_incoming_html_content` + `CanvasSanitize::SANITIZE`.
pub(crate) async fn sanitize_incoming_html(call: &Call, raw: &str) -> Result<String, Fallback> {
    if raw.is_empty() {
        return Ok(String::new());
    }
    let req = crate::user_content::Req::from(call);
    let html = crate::user_content::process_incoming(&req, raw).await?;
    crate::user_content::sanitize(&html)
}

/// The response's `api_user_content(description)`, run before an event write
/// so a fallback can't follow it.
pub(crate) async fn check_description_renders(
    call: &Call,
    description: Option<&str>,
    ctx_type: &str,
    ctx_id: i64,
) -> Result<(), Fallback> {
    let Some(d) = description.filter(|d| !d.trim().is_empty()) else {
        return Ok(());
    };
    let media_ctx = match ctx_type {
        "Course" => Some(("courses", ctx_id)),
        "User" => Some(("users", ctx_id)),
        "Account" => Some(("accounts", ctx_id)),
        _ => None,
    };
    let viewer = call.ctx.login.as_ref().map(|l| l.user.id);
    rewrite_api_user_content(call, d, ctx_type, ctx_id, media_ctx, Some("calendar_event_0"), viewer, false)
        .await
        .map(|_| ())
}

/// `LinkedAttachmentHandler` for a calendar event's `description`.
pub(crate) async fn plan_event_associations(
    call: &Call,
    description: Option<&str>,
    event_id: Option<i64>,
    context: (&str, i64),
    root_account_id: Option<i64>,
) -> Result<crate::user_content::Associations, Fallback> {
    let owner = crate::user_content::Owner {
        class: "CalendarEvent",
        id: event_id,
        context: Some(context),
        root_account_id,
        concern: None,
    };
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    crate::user_content::plan_associations(&crate::user_content::Req::from(call), description, &owner, me).await
}

/// [`rewrite_api_user_content`] with absolute URLs on `origin` instead of the
/// request's, as models do (`HostUrl`) when they render without a request.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn rewrite_api_user_content_at(
    call: &Call,
    origin: &str,
    html: &str,
    ctx_type: &str,
    ctx_id: i64,
    media_ctx: Option<(&str, i64)>,
    location: Option<&str>,
    viewer: Option<i64>,
    is_public: bool,
) -> Result<String, Fallback> {
    let req = crate::user_content::Req {
        ctx: &call.ctx,
        origin,
        no_verifiers: call.params.get("no_verifiers").is_some(),
    };
    let c = crate::user_content::Content {
        ctx_type,
        ctx_id,
        media_ctx,
        location,
        viewer,
        is_public,
    };
    crate::user_content::rewrite_in(&req, html, &c).await
}

/// `Array(params[name])` (scalar or list).
pub(crate) fn param_strings(params: &Params, name: &str) -> Vec<String> {
    let list = params.list(name);
    if !list.is_empty() {
        return list.into_iter().map(str::to_string).collect();
    }
    match params.get(name) {
        Some(s) => vec![s.to_string()],
        None => vec![],
    }
}

/// `Api.paginate` invalid page response (`404` status).
pub(crate) fn invalid_page(call: &Call) -> Response {
    call.error(ApiError::Status(StatusCode::NOT_FOUND))
}

/// Checks if a user has a non-UTC time zone set (which affects date boundaries / all_day).
pub(crate) fn user_has_non_utc_tz(user: Option<&UserCalRow>, root_tz: Option<&str>) -> bool {
    if let Some(u) = user {
        if let Some(tz) = u.time_zone.as_deref() {
            if !tz.is_empty() && tz != "UTC" && tz != "Etc/UTC" {
                return true;
            }
        }
    }
    if let Some(tz) = root_tz {
        if !tz.is_empty() && tz != "UTC" && tz != "Etc/UTC" {
            return true;
        }
    }
    false
}
