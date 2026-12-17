//! Route group `polls-ai` (`rust/docs/route-groups.md`):
//! - `Polling::PollsController`, `Polling::PollChoicesController`,
//!   `Polling::PollSessionsController`, `Polling::PollSubmissionsController`
//! - `AiExperiencesController` (HTML pages + JSON API)
//! - `AiConversationsController` (`active_conversation`, `create`)
//! - `SmartSearchController` (`search`)

pub use canvas_web_core::routes::polls_ai::*;
mod ai_experiences;
mod conversation;
pub use conversation::provision_account;
mod polling;
mod smart_search;
mod search_results;

use axum::Router;
use axum::extract::Request;
use axum::http::{HeaderValue, header};
use axum::response::Response;

use crate::AppState;
use crate::api::Fallback;

pub fn routes() -> Router<AppState> {
    Router::new()
        .merge(polling::routes())
        .merge(ai_experiences::routes())
        .merge(smart_search::routes())
}

pub(super) type Outcome = Result<Response, Fallback>;

/// `Model.find(raw)` (`require_poll`, `poll_sessions.find`, ...): a raw id
/// no row can have reads as [`crate::api::find::NO_ROW`], the 404.
pub(super) fn parse_id(raw: &str) -> Result<i64, Fallback> {
    Ok(crate::api::find::find_id(raw)?.unwrap_or(crate::api::find::NO_ROW))
}

pub(super) fn accepts_jsonapi(req: &Request) -> bool {
    req.headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("application/vnd.api+json"))
}

pub(super) fn wants_json(req: &Request) -> bool {
    if req.uri().path().ends_with(".json") {
        return true;
    }
    let accept = crate::api::format::negotiated_accept(req.headers()).unwrap_or("");
    let json_pos = accept.match_indices("application/json").find_map(|(i, m)| {
        let next = accept.as_bytes().get(i + m.len()).copied();
        (next != Some(b'+')).then_some(i)
    });
    if let Some(jp) = json_pos {
        match accept.find("text/html") {
            Some(hp) => jp < hp,
            None => true,
        }
    } else {
        false
    }
}

pub(super) fn is_xhr(req: &Request) -> bool {
    req.headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"))
}

/// `ApplicationController#cache_buster`: sets `Pragma: no-cache` and
/// `Cache-Control: no-store` on non-API, non-XHR responses.
pub(super) fn apply_cache_buster(mut res: Response, xhr: bool, api: bool) -> Response {
    if !xhr && !api {
        let h = res.headers_mut();
        h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    res
}

/// Returns `true` if `llm_conversation_base_url` is configured in `settings`.
pub(super) fn format_time(dt: chrono::NaiveDateTime) -> String {
    crate::api::json::time(chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(
        dt,
        chrono::Utc,
    ))
}

pub(super) fn parse_bool_param(p: &crate::api::Param) -> bool {
    match p {
        crate::api::Param::Bool(b) => *b,
        other => match other.text().map(str::to_ascii_lowercase).as_deref() {
            None => false,
            Some("yes" | "y" | "true" | "t" | "on" | "1") => true,
            Some("no" | "n" | "false" | "f" | "off" | "0" | "") => false,
            Some(s) => crate::api::paginate::ruby_to_i(s) != 0,
        },
    }
}

pub(super) fn is_blank_param(p: Option<&crate::api::Param>) -> bool {
    match p {
        None | Some(crate::api::Param::Null) => true,
        Some(crate::api::Param::Str(s)) => s.trim().is_empty(),
        Some(crate::api::Param::Bool(false)) => true,
        Some(crate::api::Param::List(v)) => v.is_empty(),
        Some(crate::api::Param::Hash(h)) => h.is_empty(),
        _ => false,
    }
}
