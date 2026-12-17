//! Requests no ported route matches, and the controller rescues a
//! ported handler's exit resumes in.

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::Response;

use crate::AppState;

pub mod static_files;

/// Marks the routing 404 [`unmatched`] renders: `ShowExceptions` sits
/// outside Rails' cookie and session middleware, so no cookie reaches it.
#[derive(Clone, Copy, Debug)]
pub struct RoutingError;

/// ExceptionsApp handles unknown paths for every verb. Static files and
/// middleware routes are outside the Rails controller route table.
pub async fn unmatched(State(app): State<AppState>, req: Request) -> Response {
    let path = req.uri().path();
    // RespondusSoapEndpoint::Middleware matches a prefix even if the
    // remainder is not a Rails route.
    if path.starts_with("/api/respondus/soap") {
        return crate::routes::respondus::soap_endpoint(State(app), req).await;
    }
    // Journey squeezes repeated slashes and removes the trailing slash.
    if path.len() > 1 && (path.ends_with('/') || path.contains("//")) {
        let mut normalized = format!("/{}", path.split('/').filter(|s| !s.is_empty()).collect::<Vec<_>>().join("/"));
        if let Some(query) = req.uri().query() {
            normalized.push('?');
            normalized.push_str(query);
        }
        if let Ok(uri) = normalized.parse() {
            let mut req = req;
            *req.uri_mut() = uri;
            return crate::api::dispatch(&app, req).await;
        }
    }
    // The sole redirect in config/routes.rb has no controller action.
    if matches!(*req.method(), axum::http::Method::GET | axum::http::Method::HEAD)
        && let Some(course) = path.strip_prefix("/courses/").and_then(|p| p.strip_suffix("/gradebook2"))
        && !course.is_empty() && !course.contains(['/', '.'])
    {
        let scheme = req.headers().get("x-forwarded-proto").and_then(|h| h.to_str().ok()).unwrap_or("http");
        let host = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("localhost");
        let mut res = crate::redirect::found(&format!("{scheme}://{host}/courses/{course}/gradebook"));
        *res.status_mut() = StatusCode::MOVED_PERMANENTLY;
        return res;
    }
    crate::api::format::no_route(&app, req).await
}

/// A rescue page may itself encounter an unported context or layout.
#[derive(Clone)]
struct Committed;

/// Rails can fail while building a redirect after saving the record.
/// An error rendering its rescue page must never replay the write.
pub async fn raised_after_write(
    app: &AppState,
    mut parts: Parts,
    body: Body,
    error: crate::after_write::RubyError,
) -> Response {
    crate::after_write::note_error(&error, &error);
    parts.extensions.insert(Committed);
    Box::pin(crate::page::error_pages::raised(app, parts, body, true)).await
}

/// Known exceptions resume in the corresponding controller rescue. Any
/// other exit returns the untouched request: the caller answers 500.
pub(crate) async fn rescue_controller(
    app: &AppState, mut parts: Parts, body: Body, why: &str,
) -> Result<Response, (Parts, Body)> {
    if parts.extensions.get::<Committed>().is_some() {
        tracing::error!(fallback = why, "the rescue page fell back after a write");
        return Ok(crate::after_write::respond(app, &parts, body).await);
    }
    if why == crate::api::Fallback::AFTER_WRITE.0 {
        if let Some(error) = crate::after_write::take_rescue() {
            parts.extensions.insert(Committed);
            if error.0 == crate::api::Fallback::RAISED.0 {
                return Ok(Box::pin(crate::page::error_pages::raised(app, parts, body, true)).await);
            }
            if error.0 == crate::api::Fallback::RECORD_INVALID.0 {
                return Ok(Box::pin(crate::page::error_pages::rescue(app, parts, body, error.0)).await);
            }
        }
        return Ok(crate::after_write::respond(app, &parts, body).await);
    }
    // write-safety: a raise is noted before any write (check.py flags `Fallback::raised` after one)
    if why == crate::api::Fallback::RAISED.0 {
        return Ok(Box::pin(crate::page::error_pages::raised(app, parts, body, true)).await);
    }
    if why == crate::api::Fallback::TEMPLATE_ERROR.0 {
        return Ok(Box::pin(crate::page::error_pages::raised(app, parts, body, false)).await);
    }
    if why == crate::api::Fallback::METHOD_OVERRIDE.0 {
        return Ok(crate::api::method_override(app, parts, body).await);
    }
    if let Some(why) = crate::page::error_pages::rescued(why) {
        return Ok(Box::pin(crate::page::error_pages::rescue(app, parts, body, why)).await);
    }
    Err((parts, body))
}
