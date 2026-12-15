//! The part of `routes::grading_content` other areas use; the rest is in
//! rust/crates/web-assignments/src/routes/grading_content.rs.

use std::future::Future;
use axum::extract::Request;
use axum::http::header;
use axum::response::Response;
use crate::api::{self, Call, Fallback};
use crate::{AppState, Source};
use crate::page;

pub mod pv5;

/// A negotiated `Accept` (an XHR's, or a non-browser one) whose list
/// starts with JSON: `respond_to` picks `format.json`.
pub fn json_accept(headers: &axum::http::HeaderMap) -> bool {
    crate::api::format::negotiated_accept(headers)
        .is_some_and(|a| a.split(',').next().is_some_and(|t| t.trim().starts_with("application/json")))
}

/// A non-API route uses the session, HTML errors and cache_buster.
pub async fn serve_web<F, Fut>(app: AppState, mut req: Request, json_body: bool, handler: F) -> Response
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
pub async fn web_alias<F, Fut>(app: AppState, mut req: Request, inner: F) -> Response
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
pub async fn web_response(res: Response) -> Result<Response, Fallback> {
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
