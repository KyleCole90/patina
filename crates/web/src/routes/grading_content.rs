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

/// A negotiated `Accept` (an XHR's, or a non-browser one) whose list
/// starts with JSON: `respond_to` picks `format.json`.
fn json_accept(headers: &axum::http::HeaderMap) -> bool {
    crate::api::format::negotiated_accept(headers)
        .is_some_and(|a| a.split(',').next().is_some_and(|t| t.trim().starts_with("application/json")))
}

/// A non-API route uses the session, HTML errors and cache_buster.
pub(crate) async fn serve_web<F, Fut>(app: AppState, mut req: Request, json_body: bool, handler: F) -> Response
where
    F: FnOnce(Call) -> Fut + Send + 'static,
    Fut: Future<Output = Result<Response, Fallback>> + Send,
{
    req.headers_mut().remove(header::AUTHORIZATION);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let json = json_accept(req.headers());
    let run = move |call: Call| async move {
        if !call.ctx.login.as_ref().is_some_and(|l| matches!(l.source, Source::Session)) {
            return Err(Fallback::LOGIN_REQUIRED);
        }
        let res = handler(call).await?;
        if json && res.status() == axum::http::StatusCode::FORBIDDEN {
            // Preserve the controller's localized authorization error.
            return Ok(page::error_pages::json_unauthorized_headers(res));
        }
        let res = web_response(res).await?;
        if res.status() == axum::http::StatusCode::NOT_ACCEPTABLE {
            return Ok(res);
        }
        Ok(crate::routes::auth::login_redirect::cache_buster(xhr, res))
    };
    if json_body { api::serve_json(app, req, run).await } else { api::serve(app, req, run).await }
}

/// A web route to an API action. Keep the original body for the
/// error-page renderer, which needs the same params as the action.
pub(crate) async fn web_alias<F, Fut>(app: AppState, mut req: Request, inner: F) -> Response
where
    F: FnOnce(AppState, Request) -> Fut,
    Fut: Future<Output = Response>,
{
    req.headers_mut().remove(header::AUTHORIZATION);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let (parts, body) = req.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 1 << 20).await else {
        use axum::response::IntoResponse;
        return axum::http::StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let res = inner(
        app.clone(),
        Request::from_parts(parts.clone(), axum::body::Body::from(bytes.clone())),
    )
    .await;
    // A rendered exception has already gone through rescue_action.
    // It bypasses the controller's normal cache_buster after_action.
    if res.extensions().get::<crate::proxy::Proxied>().is_some() || res.status().is_server_error() {
        return res;
    }
    if matches!(res.status().as_u16(), 401 | 403) && crate::after_write::who_user() == Some(None) {
        return page::error_pages::rescue(&app, parts, axum::body::Body::from(bytes), Fallback::LOGIN_REQUIRED.0).await;
    }
    match web_response(res).await {
        Ok(res) => crate::routes::auth::login_redirect::cache_buster(xhr, res),
        Err(why) => {
            // require_context runs before the quiz action. The API response
            // has no course shell, so restore that context for the web error.
            let path = parts.uri.path();
            if let Some((raw, rest)) = path.strip_prefix("/courses/").and_then(|p| p.split_once('/'))
                && let Ok(Some(id)) = api::find::find_id(raw)
            {
                crate::after_write::note_error_at(page::error_pages::ErrorAt {
                    ctx: Some(("Course", id)),
                    js_env_from_view: true,
                    tab: (rest.starts_with("quizzes/") && rest.matches('/').count() == 1).then_some("quizzes"),
                    ..Default::default()
                });
            }
            page::error_pages::rescue(&app, parts, axum::body::Body::from(bytes), why.0).await
        }
    }
}

/// Convert the standard API refusal and RecordNotFound only. An action's
/// own 404 JSON stays intact.
async fn web_response(res: Response) -> Result<Response, Fallback> {
    match res.status().as_u16() {
        401 | 403 => Err(Fallback::UNAUTHORIZED),
        404 => {
            let (parts, body) = res.into_parts();
            let bytes = axum::body::to_bytes(body, 1 << 16).await.unwrap_or_default();
            if bytes.as_ref() == br#"{"errors":[{"message":"The specified resource does not exist."}]}"# {
                Err(Fallback::NOT_FOUND)
            } else {
                Ok(Response::from_parts(parts, axum::body::Body::from(bytes)))
            }
        }
        _ => Ok(res),
    }
}

/// `gradebooks#blank_submission`: `require_context`, then the view with
/// `@headers = false`. No authorization.
async fn blank_submission(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    page::serve(app, req, move |req| blank_submission_page(req, course)).await
}

async fn blank_submission_page(mut req: Req, raw_course: String) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    // logged out, Rails redirects to the login page before the lookup
    if req.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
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
        active_tab: Some("grades".into()),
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
