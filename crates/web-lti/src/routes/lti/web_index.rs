//! `external_tools#index`, `#update` and `#destroy` outside `/api/v1`: the
//! actions only `respond_to` JSON, so a JSON request gets the API action
//! (which renders the model's `as_json` off the API path), and anything else
//! Rails' 406 page. `#create` renders JSON for any format.

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, header};
use axum::response::Response;

use super::external_tools;
use crate::AppState;
use crate::api::{self, Fallback};
use crate::page::error_pages::{self, ErrorAt};
use canvas_db::lti_rows as db;
use super::{Env, ContextKind, path_id};

/// Whether Rails resolves this request's format to JSON: an Accept header
/// naming JSON and not HTML.
fn wants_json(req: &Request) -> bool {
    let accept = req.headers().get(header::ACCEPT).and_then(|v| v.to_str().ok()).unwrap_or("");
    accept.contains("application/json") && !accept.contains("text/html") && !accept.contains("*/*")
}

/// `after_action :cache_buster`: an action that ran (not one halted by
/// `require_user`, whose 401 says `no-cache`) gets `no-store` unless the
/// request is an XHR.
pub(super) fn cache_buster(xhr: bool, mut res: Response) -> Response {
    let halted = !res.status().is_redirection() && res.headers().get(header::CACHE_CONTROL).is_some_and(|v| v == "no-cache");
    if !xhr && !halted {
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res.headers_mut().insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    }
    res
}

pub(super) fn is_xhr(req: &Request) -> bool {
    req.headers().get("x-requested-with").is_some_and(|v| v == "XMLHttpRequest")
}

/// `respond_to` runs the action's block before negotiating the response
/// format. In particular a PUT or DELETE can save changes and then render
/// the 406 page. Render it locally so nothing can replay that write.
async fn not_json(app: AppState, req: Request, kind: &'static str, raw: String, tool: Option<String>) -> Response {
    use external_tools::{IndexContext, index_action};
    let xhr = is_xhr(&req);
    let (parts, body) = req.into_parts();
    let req = Request::from_parts(parts.clone(), body);
    let res = api::serve_json(app, req, move |call| async move {
        if call.ctx.login.is_none() {
            return Err(if tool.is_some() || kind == "Account" {
                Fallback::LOGIN_REQUIRED
            } else {
                Fallback::unauthorized_at(ErrorAt { page_no_cache: true, ..ErrorAt::default() })
            });
        }
        let e = Env::new(&call).await?;
        let raw = path_id(&raw)?;
        let ctx = match kind {
            "Course" => ContextKind::Course(db::find_course(e.pool, e.local_id(raw)?).await?
                .filter(|c| c.workflow_state != "deleted").ok_or(Fallback::NOT_FOUND)?),
            "Account" => ContextKind::Account(e.find_account(raw).await?.ok_or(Fallback::NOT_FOUND)?),
            _ => {
                let g = db::find_group(e.pool, e.local_id(raw)?).await?
                    .filter(|g| g.workflow_state != "deleted").ok_or(Fallback::NOT_FOUND)?;
                let at = ErrorAt::new(kind, g.id, None);
                return index_action(&e, IndexContext::Group(g), Some((&parts, at))).await;
            }
        };
        let at = ErrorAt::new(kind, ctx.id(), None);
        let Some(raw) = tool else {
            let index = match ctx {
                ContextKind::Course(c) => IndexContext::Course(c),
                ContextKind::Account(a) => IndexContext::Account(a),
            };
            return index_action(&e, index, Some((&parts, at))).await;
        };
        let tid = e.local_id(path_id(&raw)?)?;
        let action = if parts.method == axum::http::Method::DELETE {
            external_tools::destroy_action(&e, ctx, tid).await?
        } else {
            external_tools::update_action(&e, ctx, tid).await?
        };
        if action.status() == axum::http::StatusCode::UNAUTHORIZED {
            return Err(Fallback::unauthorized_at(at));
        }
        let mut r = crate::page::Req::from_parts(call.ctx, &parts);
        error_pages::render_not_acceptable_at(&mut r, &parts.headers, at).await.map_err(Fallback::after_write)
    }).await;
    if res.status().is_redirection() { cache_buster(xhr, res) } else { res }
}

pub async fn course_index(State(app): State<AppState>, path: Path<String>, req: Request) -> Response {
    if !wants_json(&req) {
        return not_json(app, req, "Course", path.0, None).await;
    }
    let xhr = is_xhr(&req);
    cache_buster(xhr, external_tools::course_index(State(app), path, req).await)
}

pub async fn account_index(State(app): State<AppState>, path: Path<String>, req: Request) -> Response {
    if !wants_json(&req) {
        return not_json(app, req, "Account", path.0, None).await;
    }
    let xhr = is_xhr(&req);
    cache_buster(xhr, external_tools::account_index(State(app), path, req).await)
}

pub async fn group_index(State(app): State<AppState>, path: Path<String>, req: Request) -> Response {
    if !wants_json(&req) {
        return not_json(app, req, "Group", path.0, None).await;
    }
    let xhr = is_xhr(&req);
    cache_buster(xhr, external_tools::group_index(State(app), path, req).await)
}

pub async fn course_update(State(app): State<AppState>, path: Path<(String, String)>, req: Request) -> Response {
    if !wants_json(&req) {
        return not_json(app, req, "Course", path.0.0, Some(path.0.1)).await;
    }
    let xhr = is_xhr(&req);
    cache_buster(xhr, external_tools::course_update(State(app), path, req).await)
}

pub async fn account_update(State(app): State<AppState>, path: Path<(String, String)>, req: Request) -> Response {
    if !wants_json(&req) {
        return not_json(app, req, "Account", path.0.0, Some(path.0.1)).await;
    }
    let xhr = is_xhr(&req);
    cache_buster(xhr, external_tools::account_update(State(app), path, req).await)
}

pub async fn course_destroy(State(app): State<AppState>, path: Path<(String, String)>, req: Request) -> Response {
    if !wants_json(&req) {
        return not_json(app, req, "Course", path.0.0, Some(path.0.1)).await;
    }
    let xhr = is_xhr(&req);
    cache_buster(xhr, external_tools::course_destroy(State(app), path, req).await)
}

pub async fn account_destroy(State(app): State<AppState>, path: Path<(String, String)>, req: Request) -> Response {
    if !wants_json(&req) {
        return not_json(app, req, "Account", path.0.0, Some(path.0.1)).await;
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
