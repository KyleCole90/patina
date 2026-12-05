//! Small routes of the wave 16 routes-grading-content group:
//! - `GET /courses/:course_id/gradebook/blank_submission` (`gradebooks#blank_submission`)
//! - the pv5 page views query API (`page_views#query`, `#poll_query`, `#query_results`,
//!   `#batch_query`, `#poll_batch_query`, `#batch_query_results`)
//! - `GET /xsd/:version.xsd` (`content_exports#xml_schema`)

use std::future::Future;

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, header};
use axum::response::Response;
use axum::routing::{get, post};
use serde_json::json;

use super::ported;
use crate::api::{self, Call, Fallback};
use crate::{AppState, Source};
use crate::page::{self, CourseShell, Crumb, Page, Req, Shell};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/courses/{course_id}/gradebook/blank_submission", ported(get(blank_submission)))
        .route("/api/v1/users/{user_id}/page_views/query", ported(post(pv5_query)))
        .route("/api/v1/users/{user_id}/page_views/query/{query_id}", ported(get(pv5_query)))
        .route("/api/v1/users/{user_id}/page_views/query/{query_id}/results", ported(get(pv5_query)))
        .route("/api/v1/users/page_views/query", ported(post(pv5_query)))
        .route("/api/v1/users/page_views/query/{query_id}", ported(get(pv5_query)))
        .route("/api/v1/users/page_views/query/{query_id}/results", ported(get(pv5_query)))
        .route("/xsd/{file}", ported(get(xml_schema)))
}

/// The pv5 query actions: `require_user`, then `require_pv5_configured!`,
/// which answers 404 unless `config/pv5.yml` exists. With it, Rails runs the
/// query.
async fn pv5_query(State(app): State<AppState>, req: Request) -> Response {
    let lang = super::courses::accept_language(&req);
    api::serve(app, req, move |call| async move {
        if call.ctx.login.is_none() {
            return Ok(call.error(crate::api::ApiError::Unauthenticated));
        }
        super::courses::english(&call, lang.as_deref()).await?;
        let root = std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into());
        if std::path::Path::new(&root).join("config/pv5.yml").exists() {
            return Err(Fallback("pv5 configured"));
        }
        Ok(call.error(crate::api::ApiError::Json(
            axum::http::StatusCode::NOT_FOUND,
            json!({ "error": "Page views history is not available in this environment." }),
        )))
    })
    .await
}

/// `content_exports#xml_schema`: no login needed; a schema in `lib/cc/xsd`
/// is sent inline with no cache buster. An unknown version renders the 404
/// page, which Rails does.
async fn xml_schema(State(app): State<AppState>, Path(file): Path<String>, req: Request) -> Response {
    let version = file.strip_suffix(".xsd").filter(|v| !v.is_empty() && !v.contains(['.', '/', '\\']));
    let body = version.and_then(|v| {
        let root = std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into());
        std::fs::read(std::path::Path::new(&root).join("lib/cc/xsd").join(format!("{v}.xsd"))).ok()
    });
    let (Some(version), Some(body)) = (version, body) else {
        return crate::proxy::forward(State(app), req).await;
    };
    let mut res = Response::new(axum::body::Body::from(body));
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/xml"));
    if let Ok(v) = HeaderValue::from_str(&format!(
        "inline; filename=\"{version}.xsd\"; filename*=UTF-8''{version}.xsd"
    )) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    h.insert("content-transfer-encoding", HeaderValue::from_static("binary"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    res
}

/// [`api::serve`] for a JSON action of a non-API controller. Only a session
/// login is served: Rails ignores a token off the API and sends the request
/// to `/login`, writing the session. A refusal goes to Rails too, and a
/// non-XHR response gets `cache_buster`.
pub(crate) async fn serve_web<F, Fut>(app: AppState, req: Request, json_body: bool, handler: F) -> Response
where
    F: FnOnce(Call) -> Fut + Send + 'static,
    Fut: Future<Output = Result<Response, Fallback>> + Send,
{
    let xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let run = move |call: Call| async move {
        if !call.ctx.login.as_ref().is_some_and(|l| matches!(l.source, Source::Session)) {
            return Err(Fallback("web JSON action without a session login"));
        }
        let res = handler(call).await?;
        let (rails_page, mut res) = renders_rails_page(res).await;
        if rails_page {
            // Rails renders its refusal or 404 page off the API; both come before writes
            return Err(Fallback("refusal or not found off the API"));
        }
        if !xhr {
            res.headers_mut().insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
            res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        }
        Ok(res)
    };
    if json_body { api::serve_json(app, req, run).await } else { api::serve(app, req, run).await }
}

/// A non-API route to the same action as a ported API handler (`inner`).
/// Off the API Rails ignores a token and answers a refusal with its HTML
/// page, so a token request and a refusal Rust renders (401 or 403, always
/// before any write) go to Rails with the original body. A non-XHR answer
/// Rust renders gets `cache_buster`.
pub(crate) async fn web_alias<F, Fut>(app: AppState, req: Request, inner: F) -> Response
where
    F: FnOnce(AppState, Request) -> Fut,
    Fut: Future<Output = Response>,
{
    if req.headers().contains_key(header::AUTHORIZATION) {
        return crate::proxy::forward(State(app), req).await;
    }
    let xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let (parts, body) = req.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 1 << 20).await else {
        return crate::proxy::forward_parts(&app, parts, axum::body::Body::empty(), "body too large").await;
    };
    let mut copy = Request::builder().method(parts.method.clone()).uri(parts.uri.clone()).version(parts.version);
    if let Some(h) = copy.headers_mut() {
        *h = parts.headers.clone();
    }
    let res = inner(app.clone(), Request::from_parts(parts, axum::body::Body::from(bytes.clone()))).await;
    if res.extensions().get::<crate::proxy::Proxied>().is_some() {
        return res;
    }
    let (rails_page, mut res) = renders_rails_page(res).await;
    if rails_page {
        let Ok(again) = copy.body(axum::body::Body::from(bytes)) else {
            return res;
        };
        let (p, b) = again.into_parts();
        return crate::proxy::forward_parts(&app, p, b, "refusal or not found off the API").await;
    }
    if !xhr {
        res.headers_mut().insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    res
}

/// Whether Rails answers this off the API with an HTML page instead: a
/// refusal (401, 403) or `ActiveRecord::RecordNotFound` (the API layer's
/// standard 404 body). An action's own 404 JSON stays.
async fn renders_rails_page(res: Response) -> (bool, Response) {
    match res.status().as_u16() {
        401 | 403 => (true, res),
        404 => {
            let (parts, body) = res.into_parts();
            let bytes = axum::body::to_bytes(body, 1 << 16).await.unwrap_or_default();
            let not_found = bytes.as_ref() == br#"{"errors":[{"message":"The specified resource does not exist."}]}"#;
            (not_found, Response::from_parts(parts, axum::body::Body::from(bytes)))
        }
        _ => (false, res),
    }
}

/// `gradebooks#blank_submission`: `require_context`, then the view with
/// `@headers = false`. No authorization.
async fn blank_submission(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    page::serve(app, req, move |req| blank_submission_page(req, course)).await
}

async fn blank_submission_page(mut req: Req, raw_course: String) -> Result<Response, Fallback> {
    if raw_course.contains('.') {
        return Err(Fallback("blank_submission format suffix"));
    }
    // logged out, Rails redirects to the login page before the lookup
    if req.ctx.login.is_none() {
        return Err(Fallback("page without a login"));
    }
    // `require_context`: `api_find(Course.active, ..)`, `RecordNotFound` the 404 page
    let course_id = crate::api::find::course_id_in(&req.ctx, &raw_course).await?.ok_or(Fallback::NOT_FOUND)?;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let l = shell.locale.as_str();
    let ctx = CourseShell::load_any_root(&req, &shell, course_id, &[]).await?;
    let no_sub = crate::redirect::html_escape(&crate::i18n::t(
        l,
        "gradebooks.blank_submission.no_submission",
        "No Submission",
        &[],
    ));
    let content = format!(
        "\n<div style=\"margin: 20px auto; width: 200px; height: 50px; font-size: 1.5em;  font-weight: bold;\">\n  {no_sub}\n</div>\n"
    );
    let mut page = ctx.page(Page {
        no_headers: true,
        content,
        active_tab: Some("grades"),
        crumbs: vec![Crumb::link(
            crate::i18n::t(l, "crumbs.grades", "Grades", &[]),
            format!("/courses/{course_id}/grades"),
        )],
        // the action calls no `js_env`, so the view sees a nil `@js_env`
        js_env_from_view: true,
        ..Page::default()
    });
    page.tabs = None;
    page::render(&req, &shell, page).await
}
