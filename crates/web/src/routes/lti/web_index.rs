//! `external_tools#index`, `#update` and `#destroy` outside `/api/v1`: the
//! actions only `respond_to` JSON, so a JSON request gets the API action
//! (which renders the model's `as_json` off the API path), and anything else
//! Rails' 406 page. `#create` renders JSON for any format.

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, header};
use axum::response::Response;

use super::external_tools;
use crate::{AppState, proxy};

/// Whether Rails resolves this request's format to JSON: an Accept header
/// naming JSON and not HTML.
fn wants_json(req: &Request) -> bool {
    let accept = req.headers().get(header::ACCEPT).and_then(|v| v.to_str().ok()).unwrap_or("");
    accept.contains("application/json") && !accept.contains("text/html") && !accept.contains("*/*")
}

/// `after_action :cache_buster`: an action that ran (not one halted by
/// `require_user`, whose 401 says `no-cache`) gets `no-store` unless the
/// request is an XHR.
fn cache_buster(xhr: bool, mut res: Response) -> Response {
    let halted = res.headers().get(header::CACHE_CONTROL).is_some_and(|v| v == "no-cache");
    if !xhr && !halted {
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res.headers_mut().insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    }
    res
}

fn is_xhr(req: &Request) -> bool {
    req.headers().get("x-requested-with").is_some_and(|v| v == "XMLHttpRequest")
}

async fn not_json(app: AppState, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    proxy::forward_parts(&app, parts, body, "external_tools non-JSON format (406)").await
}

pub async fn course_index(State(app): State<AppState>, path: Path<String>, req: Request) -> Response {
    if !wants_json(&req) {
        return not_json(app, req).await;
    }
    let xhr = is_xhr(&req);
    cache_buster(xhr, external_tools::course_index(State(app), path, req).await)
}

pub async fn account_index(State(app): State<AppState>, path: Path<String>, req: Request) -> Response {
    if !wants_json(&req) {
        return not_json(app, req).await;
    }
    let xhr = is_xhr(&req);
    cache_buster(xhr, external_tools::account_index(State(app), path, req).await)
}

pub async fn group_index(State(app): State<AppState>, path: Path<String>, req: Request) -> Response {
    if !wants_json(&req) {
        return not_json(app, req).await;
    }
    let xhr = is_xhr(&req);
    cache_buster(xhr, external_tools::group_index(State(app), path, req).await)
}

pub async fn course_update(State(app): State<AppState>, path: Path<(String, String)>, req: Request) -> Response {
    if !wants_json(&req) {
        return not_json(app, req).await;
    }
    let xhr = is_xhr(&req);
    cache_buster(xhr, external_tools::course_update(State(app), path, req).await)
}

pub async fn account_update(State(app): State<AppState>, path: Path<(String, String)>, req: Request) -> Response {
    if !wants_json(&req) {
        return not_json(app, req).await;
    }
    let xhr = is_xhr(&req);
    cache_buster(xhr, external_tools::account_update(State(app), path, req).await)
}

pub async fn course_destroy(State(app): State<AppState>, path: Path<(String, String)>, req: Request) -> Response {
    if !wants_json(&req) {
        return not_json(app, req).await;
    }
    let xhr = is_xhr(&req);
    cache_buster(xhr, external_tools::course_destroy(State(app), path, req).await)
}

pub async fn account_destroy(State(app): State<AppState>, path: Path<(String, String)>, req: Request) -> Response {
    if !wants_json(&req) {
        return not_json(app, req).await;
    }
    let xhr = is_xhr(&req);
    cache_buster(xhr, external_tools::account_destroy(State(app), path, req).await)
}

pub async fn course_create(State(app): State<AppState>, path: Path<String>, req: Request) -> Response {
    let xhr = is_xhr(&req);
    cache_buster(xhr, external_tools::course_create(State(app), path, req).await)
}

pub async fn account_create(State(app): State<AppState>, path: Path<String>, req: Request) -> Response {
    let xhr = is_xhr(&req);
    cache_buster(xhr, external_tools::account_create(State(app), path, req).await)
}
