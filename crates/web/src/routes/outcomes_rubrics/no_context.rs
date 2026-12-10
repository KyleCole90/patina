//! `RubricsController` and `RubricAssessmentsController` under `/rubrics`:
//! `require_user` runs first (302 `/login` for HTML, 401 JSON for JSON/XHR),
//! then `require_context` raises `RecordNotFound` ("Context is required"),
//! rendering `shared/errors/404_message` (HTML for non-XHR, JSON for XHR).

use axum::body::to_bytes;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::AppState;
use crate::api::{self, ApiError};
use crate::page::{self, Page, Shell};
use crate::routes::auth::login_redirect::redirect_to_login;

/// `AbstractController::ActionNotFound`: routing 404 raised before controller
/// filters run, so no session or CSRF cookies are set.
pub(super) async fn action_not_found(state: State<AppState>, mut req: Request) -> Response {
    req.extensions_mut().remove::<crate::session_sync::UserIdSlot>();
    let rc = req.extensions().get::<crate::request_context::RequestContext>().cloned();
    let mut res = crate::routes::chrome::routing_not_found_route(state, req).await;
    if res.extensions().get::<crate::proxy::Proxied>().is_none() {
        res.headers_mut().remove(header::SET_COOKIE);
        if let Some(r) = rc {
            r.forget_session_id();
        }
    }
    res
}

pub(super) async fn context_required(State(app): State<AppState>, req: Request) -> Response {
    let req_headers = req.headers().clone();
    let rc = req.extensions().get::<crate::request_context::RequestContext>().cloned();
    let headers = req.headers();
    let xhr = headers
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let accept = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("*/*");
    let html = accept.contains("text/html") || accept.contains("*/*");
    let is_get = req.method() == Method::GET;
    let cookie = headers
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    if xhr {
        return api::serve(app, req, move |call| async move {
            let mut res = if call.ctx.login.as_ref().is_none_or(|l| l.pseudonym.is_none()) {
                if !crate::routes::misc::has_session_cookie(&req_headers)
                    && let Some(rc) = &rc
                {
                    rc.forget_session_id();
                }
                call.error(ApiError::Unauthenticated)
            } else {
                call.error(ApiError::Json(
                    StatusCode::NOT_FOUND,
                    json!({ "errors": { "base": "Unexpected error, ID: unknown" }, "status": "404 Not Found" }),
                ))
            };
            let h = res.headers_mut();
            h.remove(header::WWW_AUTHENTICATE);
            h.remove(header::PRAGMA);
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
            h.insert(header::VARY, HeaderValue::from_static("Accept"));
            crate::routes::misc::ensure_web_session_cookie(&call.ctx, &req_headers, rc.as_ref(), &mut res).await;
            Ok(res)
        })
        .await;
    }

    let (parts, body) = req.into_parts();
    let Ok(bytes) = to_bytes(body, 1 << 20).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    page::serve_error_page(app, parts, bytes, move |mut r| async move {
        if r.ctx.login.as_ref().is_none_or(|l| l.pseudonym.is_none()) {
            if !html {
                if !crate::routes::misc::has_session_cookie(&req_headers)
                    && let Some(rc) = &rc
                {
                    rc.forget_session_id();
                }
                let mut res = api::Encoding::default().render(
                    StatusCode::UNAUTHORIZED,
                    json!({ "status": "unauthenticated", "errors": [{ "message": "user authorization required" }] }),
                );
                let h = res.headers_mut();
                h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
                h.insert(header::VARY, HeaderValue::from_static("Accept"));
                return Ok(res);
            }
            if is_get {
                let mut res = redirect_to_login(&r, cookie.as_deref())?;
                res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
                return Ok(res);
            }
            // Non-GET `require_user`: redirect to /login without storing return_to.
            let mut res = redirect_to_login(&r, cookie.as_deref())?;
            res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
            return Ok(res);
        }
        let json_request = !html;
        r.html_format = true;
        let shell = Shell::load(&r).await?;
        let mut p = Page {
            title: Some("Page Not Found".into()),
            js_bundles: vec!["not_found_index"],
            css_bundles: vec!["not_found_index"],
            content: "<div>\n  <div id=\"not_found_root\"></div>\n\n<div class=\"ic-Error-page\">\n  <h1>Page Not Found</h1>\n</div>\n</div>".into(),
            js_env_from_view: json_request,
            ..Default::default()
        };
        if !json_request {
            p.env.insert("SENTRY_BOOT_MESSAGE".into(), json!("Invalid authenticity token on post"));
        }
        let mut res = page::render(&r, &shell, p).await?;
        *res.status_mut() = StatusCode::NOT_FOUND;
        let h = res.headers_mut();
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        h.remove(header::PRAGMA);
        Ok(res)
    })
    .await
}
