//! `ApplicationController#rescue_action_in_public` for an exception an
//! action raises in a non-API request: `Canvas::Errors.capture` writes an
//! `ErrorReport`, then `render_rescue_action` answers an XHR with the JSON
//! error and anything else with `shared/errors/500_message` in the layout.
//!
//! A handler that reaches the same raise as Rails calls [`server_error`]
//! with the exception Rails raises there.

use std::cell::RefCell;

use axum::body::{Body, Bytes, to_bytes};
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::api::Fallback;
use crate::page::{self, Page, Req, Shell};

/// The exception the Rails action raises.
pub struct Raised<'a> {
    /// `exception.class.name`: the report's category.
    pub class: &'a str,
    /// `exception.to_s`.
    pub message: &'a str,
}

/// The routed action: `meta_headers` and `path_parameters`.
pub struct Action<'a> {
    pub controller: &'a str,
    pub action: &'a str,
    pub path_params: &'a [(&'a str, &'a str)],
    /// The route's `defaults: { format: :json }` (the API routes).
    pub format_json: bool,
    /// `@context` when `set_response_headers` ran (`store_context_meta`):
    /// its class name and id.
    pub context: Option<(&'a str, i64)>,
}

tokio::task_local! {
    static REQUEST_BODY: RefCell<Body>;
    static BUFFERED_BODY: Bytes;
}

/// A handler may have collected RequestFacts before API or page dispatch.
/// Keep the original body available to a rescue, without reading a page's
/// stream on successful requests. The dispatcher still owns it on return.
pub async fn with_request_body<F: Future>(body: Body, action: F) -> (F::Output, Body) {
    let mut scoped = std::pin::pin!(REQUEST_BODY.scope(RefCell::new(body), action));
    let outcome = scoped.as_mut().await;
    let body = scoped.take_value().expect("request body scope").into_inner();
    (outcome, body)
}

/// The route already enforced its own upload limit. Preserve these bytes
/// without collecting a second stream or imposing the page reader's limit.
pub(crate) async fn with_buffered_body<F: Future>(body: Bytes, action: F) -> F::Output {
    BUFFERED_BODY.scope(body, action).await
}

#[derive(Clone, Copy)]
pub(crate) struct BufferedLength(pub usize);

pub(crate) fn body_limit(parts: &Parts) -> usize {
    parts.extensions.get::<BufferedLength>().map_or(1 << 20, |len| len.0)
}

async fn request_body() -> Bytes {
    if let Ok(bytes) = BUFFERED_BODY.try_with(Bytes::clone) {
        return bytes;
    }
    let Ok(body) = REQUEST_BODY.try_with(RefCell::take) else { return Bytes::new() };
    let bytes = to_bytes(body, 1 << 20).await.unwrap_or_default();
    REQUEST_BODY.with(|slot| *slot.borrow_mut() = Body::from(bytes.clone()));
    bytes
}

/// The request as `Canvas::Errors::Info` reads it, kept before the handler
/// consumes it.
pub struct RequestFacts {
    parts: Parts,
    has_body: bool,
    /// The body, when the handler read it ([`RequestFacts::with_body`]).
    body: Option<Vec<u8>>,
}

impl RequestFacts {
    pub fn new(parts: &Parts) -> RequestFacts {
        let mut copy = axum::http::Request::builder()
            .method(parts.method.clone())
            .uri(parts.uri.clone())
            .body(())
            .expect("request parts")
            .into_parts()
            .0;
        copy.headers = parts.headers.clone();
        if let Some(c) = parts.extensions.get::<axum::extract::ConnectInfo<std::net::SocketAddr>>() {
            copy.extensions.insert(*c);
        }
        let has_body = parts
            .headers
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.trim() != "0")
            || parts.headers.contains_key(header::TRANSFER_ENCODING);
        RequestFacts { parts: copy, has_body, body: None }
    }

    /// [`RequestFacts::new`] for a handler that read the body first.
    pub fn with_body(parts: &Parts, body: &[u8]) -> RequestFacts {
        let mut f = RequestFacts::new(parts);
        f.has_body = !body.is_empty();
        f.body = Some(body.to_vec());
        f
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.parts.headers.get(name).and_then(|v| v.to_str().ok())
    }

    fn xhr(&self) -> bool {
        self.header("x-requested-with").is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"))
    }

    fn path(&self) -> &str {
        self.parts.uri.path()
    }

    fn query(&self) -> &str {
        self.parts.uri.query().unwrap_or("")
    }
}

/// The route's `(.:format)` suffix on the last segment, unless a routed
/// param holds that segment whole (a page slug may contain a dot).
fn path_suffix<'a>(f: &'a RequestFacts, act: &Action<'_>) -> Option<&'a str> {
    let last = f.path().rsplit('/').next()?;
    (last.contains('.') && !act.path_params.iter().any(|(_, v)| *v == last)).then_some(last)
}

fn request_format(f: &RequestFacts, act: &Action<'_>) -> Result<&'static str, Fallback> {
    use crate::api::format::{self, Format};
    // a nil `format` path parameter leaves the format to Accept
    let path = if let Some((_, ext)) = act.path_params.iter().find(|(k, v)| *k == "format" && *v != crate::api::error_report::NIL) {
        Format::Other(ext)
    } else if act.format_json {
        Format::Other("json")
    } else if let Some(last) = path_suffix(f, act) {
        format::split(last)?.1
    } else if f.header("accept") == Some("application/json+canvas-string-ids") {
        Format::Other("json")
    } else {
        Format::None
    };
    Ok(format::request_formats(&f.parts.headers, path).first().copied().unwrap_or(""))
}

/// `Canvas::Errors.capture` through `ErrorReport.log_exception_from_canvas_errors`
/// ([`crate::api::error_report`]): the report's id.
async fn log_exception(
    ctx: &crate::ctx::Ctx,
    f: &RequestFacts,
    act: &Action<'_>,
    raised: &Raised<'_>,
    request_context_id: &str,
    team: &str,
    html_xhr: bool,
) -> Result<i64, Fallback> {
    let request_parameters = if f.has_body {
        let buffered;
        let body = match f.body.as_deref() {
            Some(body) => body,
            None => {
                buffered = request_body().await;
                &buffered
            }
        };
        crate::api::error_report::inspect_body(f.header("content-type"), body).unwrap_or_else(|| "{}".into())
    } else {
        "{}".into()
    };
    let mut meta = format!("{}o={};n={};", token_meta(ctx).await?, act.controller, act.action);
    if let Some((t, i)) = act.context {
        meta.push_str(&format!("t={t};i={i};"));
    }
    let mut path_params: Vec<(&str, &str)> = Vec::new();
    // a `format` in `act.path_params` replaces the API default in place
    let format_override = act.path_params.iter().find(|(k, _)| *k == "format").map(|(_, v)| *v);
    if act.format_json {
        path_params.push(("format", format_override.unwrap_or("json")));
    }
    path_params.extend([("controller", act.controller), ("action", act.action)]);
    path_params.extend(act.path_params.iter().copied().filter(|(k, _)| !(act.format_json && *k == "format")));
    if let Some(last) = path_suffix(f, act)
        && let Some((_, ext)) = last.rsplit_once('.')
        && !path_params.iter().any(|(k, _)| *k == "format")
    {
        path_params.push(("format", ext));
    }
    let fmt = request_format(f, act)?;
    // `fix_xhr_requests`: `request.format = :js if request.xhr? && request.format == :html && !params[:html_xhr]`
    let fmt = if f.xhr() && fmt == "html" && !html_xhr { "js" } else { fmt };
    let r = crate::api::error_report::Raised {
        class: raised.class,
        message: raised.message,
        response_code: 500,
        meta_headers: &meta,
        path_parameters: &path_params,
        request_parameters: &request_parameters,
        json: fmt == "json",
    };
    // `CodeOwnership.for_backtrace` names the quizzes team for its controllers
    let team = if act.controller.starts_with("quizzes/") { "quizzes" } else { team };
    crate::api::error_report::log_with_format(ctx, &f.parts, &r, request_context_id, fmt, team).await
}

/// `load_pseudonym_from_access_token`'s meta headers for a token login.
async fn token_meta(ctx: &crate::ctx::Ctx) -> Result<String, Fallback> {
    let Some(crate::auth::Source::Token(t)) = ctx.login.as_ref().map(|l| &l.source) else {
        return Ok(String::new());
    };
    let pool = ctx.app.db.default_pool();
    let mut meta = format!("at={};dk={};", t.id, t.developer_key_id);
    if let Some(id) = canvas_db::media_services_rows::developer_key_unified_tool_id(pool, t.developer_key_id).await? {
        meta.push_str(&format!("utid={id};"));
    }
    Ok(meta)
}

/// `ApplicationController`'s `rescue_from ..., with: :rescue_expected_error_type`.
const EXPECTED: &[&str] = &[
    "ActionController::InvalidCrossOriginRequest",
    "ActionController::ParameterMissing",
    "ActionController::UnknownFormat",
    "ActiveRecord::RecordInvalid",
    "ActionView::MissingTemplate",
    "ActiveRecord::StaleObjectError",
    "RequestError",
    "Canvas::Security::TokenExpired",
    "SearchTermHelper::SearchTermTooShortError",
    "CanvasHttp::CircuitBreakerError",
    "InstFS::ServiceError",
    "InstFS::BadRequestError",
    "BookmarkedCollection::InvalidPage",
];

/// Logs `raised` and renders Rails' answer to it. `page` carries what the
/// action set before it raised (`@page_title`, body classes); the 500
/// view's own title, bundles and content are added here.
pub async fn server_error(
    req: &Req,
    shell: &Shell,
    f: &RequestFacts,
    act: &Action<'_>,
    raised: &Raised<'_>,
    page: Page,
) -> Result<Response, Fallback> {
    server_error_for_team(req, shell, f, act, raised, page, "unknown").await
}

/// A template's owning team is recorded in the error report metadata.
pub async fn server_error_for_team(
    req: &Req,
    shell: &Shell,
    f: &RequestFacts,
    act: &Action<'_>,
    raised: &Raised<'_>,
    page: Page,
    team: &str,
) -> Result<Response, Fallback> {
    let format = request_format(f, act)?;
    let request_context_id = crate::api::error_report::request_context_id();
    let html_xhr = req.params.get("html_xhr").is_some_and(|v| !v.is_empty());
    // Finish all fallible rendering before writing the report. An XHR
    // embeds its id in JSON, while the HTML form gets it from the session.
    let xhr = f.xhr() || format == "text";
    let mut res = if xhr {
        let mut res = StatusCode::INTERNAL_SERVER_ERROR.into_response();
        let hd = res.headers_mut();
        hd.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json; charset=utf-8"));
        hd.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        // as `page::frame_ancestors`: a host no header can carry gets none
        if let Ok(csp) = HeaderValue::from_str(&format!("frame-ancestors 'self' {};", shell.default_host)) {
            hd.insert(header::CONTENT_SECURITY_POLICY, csp);
        }
        for (k, v) in [
            ("x-content-type-options", "nosniff"),
            ("x-xss-protection", "1; mode=block"),
            ("x-download-options", "noopen"),
            ("x-permitted-cross-domain-policies", "none"),
            ("referrer-policy", "no-referrer-when-downgrade"),
        ] {
            hd.insert(k, HeaderValue::from_static(v));
        }
        if !shell.anonymous {
            hd.insert("x-canvas-user-id", HeaderValue::from(shell.global_id(shell.user.id)));
        }
        res
    } else {
        let mut p = page;
        p.header_title = Some("Page Error".into());
        if p.title.is_none() {
            p.title = Some("Page Error".into());
        }
        p.body_classes.push("full-width");
        // `js_env(SENTRY_BOOT_MESSAGE: ...) if ActionController::InvalidAuthenticityToken` (always true)
        // (before `request.format = :html`, so a JSON request's `js_env` drops it)
        if format == "mp4" {
            // Rails switches to HTML only after the first js_env call.
            p.js_env_from_view = true;
            p.force_html_format = true;
        } else if format != "json" {
            p.env.insert("SENTRY_BOOT_MESSAGE".into(), json!("Invalid authenticity token on post"));
        }
        p.js_bundles.push("error_form");
        p.content = error_page_content(req, shell, f).await?;
        let mut res = page::render(req, shell, p).await?;
        *res.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
        let hd = res.headers_mut();
        hd.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        hd.remove(header::PRAGMA);
        res
    };
    // `rescue_expected_error_type` captures at :info, which writes no report
    let id = if EXPECTED.contains(&raised.class) {
        None
    } else {
        Some(log_exception(&req.ctx, f, act, raised, &request_context_id, team, html_xhr).await?)
    };
    if xhr {
        let id = id.map_or_else(|| "unknown".to_string(), |i| i.to_string());
        let body = json!({
            "errors": { "base": format!("Unexpected error, ID: {id}") },
            "status": "500 Internal Server Error",
        });
        *res.body_mut() = axum::body::Body::from(body.to_string());
    }
    page::error_pages::finish_error_session(&req.ctx, &mut res, id);
    Ok(res)
}

/// `shared/errors/500_message` with its `_error_form` partial (category 500).
async fn error_page_content(req: &Req, shell: &Shell, f: &RequestFacts) -> Result<String, Fallback> {
    let url = format!(
        "{}://{}{}{}",
        req.scheme,
        req.host,
        f.path(),
        if f.query().is_empty() { String::new() } else { format!("?{}", f.query()) }
    );
    let (roles, email) = match &req.ctx.login {
        Some(l) => {
            let pool = req.ctx.app.db.default_pool();
            let email = canvas_db::chrome_counts::user_email(pool, l.user.id).await?;
            (Some(shell.roles().join(",")), email)
        }
        // `@current_user.email rescue ""`
        None => (None, Some(String::new())),
    };
    let form = crate::page::error_pages::error_form("500", &url, roles.as_deref(), email.as_deref());
    // the template's leading ERB lines leave two newlines before the div
    Ok(format!(
        r##"

<div class="ic-Error-page">
  <img class="ic-Error-img" role="presentation" alt="" aria-hidden="true" src="/images/500_pageerror.svg">
  <h1>Page Error</h1>
  <p>Something broke unexpectedly.
  <br>If you have a moment, <a href="#" class="submit_error_link">click here to tell us what happened</a>.</p>
  <div class="ic-Error-form">

{form}

  </div>
</div>
"##
    ))
}

/// [`server_error`] for an API request: `rescue_action_in_api` renders
/// `api_error_json` (500) with the report's id.
pub async fn api_error(
    call: &crate::api::Call,
    f: &RequestFacts,
    act: &Action<'_>,
    raised: &Raised<'_>,
) -> Result<Response, Fallback> {
    let id = log_exception(&call.ctx, f, act, raised, &crate::api::error_report::request_context_id(), "unknown", false).await?;
    let body = json!({
        "errors": [{ "message": "An error occurred.", "error_code": "internal_server_error" }],
        "error_report_id": id,
    });
    Ok(call.error(crate::api::ApiError::Json(StatusCode::INTERNAL_SERVER_ERROR, body)))
}

/// `AbstractController::DoubleRenderError::DEFAULT_MESSAGE`.
pub const DOUBLE_RENDER: &str = "Render and/or redirect were called multiple times in this action. Please note that you may only call render OR redirect, and at most once per action. Also note that neither redirect nor render terminate execution of the action, so if you want to exit an action after redirecting, you need to do something like \"redirect_to(...); return\".";

/// `Canvas::Errors.capture` alone, for an exception raised after the action
/// already rendered (`AbstractController::DoubleRenderError`): the report is
/// written and the first render stays the answer.
pub async fn log_only(
    ctx: &crate::ctx::Ctx,
    f: &RequestFacts,
    act: &Action<'_>,
    raised: &Raised<'_>,
) -> Result<i64, Fallback> {
    log_only_for_team(ctx, f, act, raised, "unknown").await
}

pub async fn log_only_for_team(
    ctx: &crate::ctx::Ctx,
    f: &RequestFacts,
    act: &Action<'_>,
    raised: &Raised<'_>,
    team: &str,
) -> Result<i64, Fallback> {
    log_exception(ctx, f, act, raised, &crate::api::error_report::request_context_id(), team, false).await
}
