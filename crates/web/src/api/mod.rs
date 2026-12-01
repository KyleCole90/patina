//! The shared API layer every ported JSON route uses: JSON encoding, error
//! bodies, params, pagination, and [`serve`], which runs a handler and hands
//! the request to Rails when the handler can't decide it.

pub mod error;
pub mod error_report;
pub mod outgoing_mail;
pub mod find;
pub mod locale;
pub mod json;
pub mod paginate;
pub mod params;

use std::future::Future;

use axum::body::{Body, to_bytes};
use axum::extract::Request;
use axum::http::request::Parts;
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};

pub use error::ApiError;
pub use json::Encoding;
pub use paginate::Page;
pub use params::{Param, Params};

use crate::ctx::{Ctx, CtxError};
use crate::{AppState, proxy};

/// What a ported handler gets.
pub struct Call {
    pub ctx: Ctx,
    pub params: Params,
    pub enc: Encoding,
    /// `request.protocol + request.host_with_port`, for absolute URLs.
    pub origin: String,
}

impl Call {
    pub fn json(&self, value: serde_json::Value) -> Response {
        self.enc.render(axum::http::StatusCode::OK, value)
    }

    pub fn error(&self, e: ApiError) -> Response {
        e.render(self.enc)
    }
}

/// The handler met a case the port doesn't cover. Rails answers it instead.
#[derive(Debug)]
pub struct Fallback(pub &'static str);

impl From<CtxError> for Fallback {
    fn from(e: CtxError) -> Fallback {
        match e {
            CtxError::Unsupported(what) => Fallback(what),
            _ => Fallback("ctx error"),
        }
    }
}

/// Bodies the API reads are small; larger ones go to Rails untouched.
const MAX_BODY: usize = 1 << 20;

/// Builds the [`Call`] and runs `handler`. A [`Fallback`] from the handler
/// (or a context the port can't build) forwards the original request to Rails.
pub async fn serve<F, Fut>(app: AppState, req: Request, handler: F) -> Response
where
    F: FnOnce(Call) -> Fut,
    Fut: Future<Output = Result<Response, Fallback>>,
{
    run(app, req, false, true, handler).await
}

/// [`serve`] for a handler that also takes an `application/json` body. Rails
/// merges it into `params` with its types, so the handler reads typed
/// values through [`Params::value`] where Ruby code would tell `true` from
/// `"true"`.
pub async fn serve_json<F, Fut>(app: AppState, req: Request, handler: F) -> Response
where
    F: FnOnce(Call) -> Fut,
    Fut: Future<Output = Result<Response, Fallback>>,
{
    run(app, req, true, true, handler).await
}

/// [`serve_json`] for controllers whose Rails `protect_from_forgery except:`
/// skips `verify_authenticity_token` (e.g. `quizzes#backup`, `external_content#selection_test`).
pub async fn serve_json_no_csrf<F, Fut>(app: AppState, req: Request, handler: F) -> Response
where
    F: FnOnce(Call) -> Fut,
    Fut: Future<Output = Result<Response, Fallback>>,
{
    run(app, req, true, false, handler).await
}

async fn run<F, Fut>(app: AppState, req: Request, json: bool, check_csrf: bool, handler: F) -> Response
where
    F: FnOnce(Call) -> Fut,
    Fut: Future<Output = Result<Response, Fallback>>,
{
    let (parts, body) = req.into_parts();
    let started = std::time::Instant::now();
    let Ok(bytes) = to_bytes(body, MAX_BODY).await else {
        return crate::proxy::forward_parts(&app, parts, Body::empty(), "body too large").await;
    };
    let is_xhr = parts
        .headers
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let outcome = match parse_params(&parts, &bytes, json) {
        Ok(params) => {
            if params.get("session_token").is_some() {
                Err(Fallback("initiate_session_from_token"))
            } else {
                match Ctx::build_with_params(&app, &parts, Some(&params)).await {
                    Ok(ctx) => {
                        let pv_update_req = (is_xhr || parts.method == axum::http::Method::PUT)
                            && params.get("page_view_token").is_some()
                            && params.get("interaction_seconds").is_some();
                        let pv_get_req = parts.method == axum::http::Method::GET
                            && !is_xhr
                            && ctx.login.is_some();
                        let pv_mode = if pv_update_req || pv_get_req {
                            canvas_db::page_views::mode(ctx.app.db.default_pool())
                                .await
                                .map_err(|_| Fallback("page views"))
                        } else {
                            Ok(canvas_db::page_views::PageViewMode::Disabled)
                        };
                        match pv_mode {
                            Err(f) => Err(f),
                            Ok(m)
                                if pv_update_req
                                    && m != canvas_db::page_views::PageViewMode::Disabled =>
                            {
                                Err(Fallback("page_view interaction_seconds"))
                            }
                            Ok(canvas_db::page_views::PageViewMode::Unsupported) if pv_get_req => {
                                Err(Fallback("page views"))
                            }
                            Ok(m) => {
                                let pv_meta = (pv_get_req
                                    && m == canvas_db::page_views::PageViewMode::Db)
                                    .then(|| {
                                        let login = ctx.login.as_ref().expect("checked");
                                        let dev_key_id = match &login.source {
                                            crate::auth::Source::Token(t) => Some(t.developer_key_id),
                                            crate::auth::Source::Session => None,
                                        };
                                        (
                                            login.user.id,
                                            login.real.as_ref().map(|r| r.user.id),
                                            ctx.domain_root_account.id,
                                            dev_key_id,
                                            ctx.api,
                                            ctx.clock.now_naive(),
                                        )
                                    });
                                match call(ctx, &parts, params, check_csrf) {
                                    Ok(Ok(c)) => {
                                        let origin = c.origin.clone();
                                        let res = handler(c).await;
                                        if let (
                                            Ok(resp),
                                            Some((
                                                user_id,
                                                real_user_id,
                                                account_id,
                                                developer_key_id,
                                                is_api,
                                                now,
                                            )),
                                        ) = (&res, pv_meta)
                                        {
                                            let is_html = resp
                                                .headers()
                                                .get(header::CONTENT_TYPE)
                                                .and_then(|v| v.to_str().ok())
                                                .is_some_and(|ct| ct.contains("html"));
                                            if is_api || is_html {
                                                let pq = parts
                                                    .uri
                                                    .path_and_query()
                                                    .map(|p| p.as_str())
                                                    .unwrap_or_else(|| parts.uri.path());
                                                let url = canvas_db::page_views::filter_uri(
                                                    &format!("{origin}{pq}"),
                                                );
                                                let request_id = crate::page::uuid_v4();
                                                let user_agent = parts
                                                    .headers
                                                    .get(header::USER_AGENT)
                                                    .and_then(|v| v.to_str().ok());
                                                let remote_ip = parts
                                                    .headers
                                                    .get("x-forwarded-for")
                                                    .and_then(|v| v.to_str().ok())
                                                    .and_then(|s| s.split(',').next())
                                                    .map(str::trim);
                                                let pv = canvas_db::page_views::NewPageView {
                                                    request_id: &request_id,
                                                    session_id: None,
                                                    user_id,
                                                    real_user_id,
                                                    account_id,
                                                    developer_key_id,
                                                    url: &url,
                                                    context_type: None,
                                                    context_id: None,
                                                    controller: None,
                                                    action: None,
                                                    user_request: true,
                                                    render_time: started.elapsed().as_secs_f64(),
                                                    user_agent,
                                                    http_method: "get",
                                                    remote_ip,
                                                    now,
                                                };
                                                if let Err(e) = canvas_db::page_views::insert(
                                                    app.db.default_pool(),
                                                    &pv,
                                                )
                                                .await
                                                {
                                                    tracing::warn!("page_view insert failed: {e}");
                                                }
                                            }
                                        }
                                        res
                                    }
                                    Ok(Err(resp)) => Ok(resp),
                                    Err(f) => Err(f),
                                }
                            }
                        }
                    }
                    Err(CtxError::Unsupported(what)) => Err(Fallback(what)),
                    Err(e) => return e.into_response(),
                }
            }
        }
        Err(f) => Err(f),
    };
    match outcome {
        Ok(res) => res,
        Err(Fallback(why)) => proxy::forward_parts(&app, parts, Body::from(bytes), why).await,
    }
}

fn parse_params(parts: &Parts, body: &[u8], json: bool) -> Result<Params, Fallback> {
    let mut params = Params::from_query(parts.uri.query().unwrap_or(""));
    let h = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok());
    if !body.is_empty() {
        let content_type = h("content-type").unwrap_or("");
        if content_type.starts_with("application/x-www-form-urlencoded") {
            params = params.with_form(body);
        } else if json && content_type.starts_with("application/json") {
            match serde_json::from_slice(body) {
                Ok(serde_json::Value::Object(map)) => params = params.with_json(map),
                _ => return Err(Fallback("JSON body that isn't an object")),
            }
        } else if content_type.starts_with("multipart/form-data") {
            params = params.with_multipart(content_type, body).ok_or(Fallback("non-form request body"))?;
        } else {
            return Err(Fallback("non-form request body"));
        }
    }
    if params.malformed() {
        return Err(Fallback("param shape Rack refuses"));
    }
    Ok(params)
}

fn call(ctx: Ctx, parts: &Parts, params: Params, check_csrf: bool) -> Result<Result<Call, Response>, Fallback> {
    // before_actions every API action runs that the port doesn't
    if ctx.session.as_ref().is_some_and(|s| s.pending_otp) {
        return Err(Fallback("check_pending_otp"));
    }
    let enc = Encoding::from_headers(&parts.headers);
    let h = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok());
    // `verify_authenticity_token`: either token may match; for `/api/*`, Rails'
    // `rescue_action_in_api` returns 422 JSON (ErrorReport ignores InvalidAuthenticityToken).
    if check_csrf {
        let submitted = [params.get("authenticity_token"), h("x-csrf-token")];
        if !submitted.iter().any(|t| ctx.csrf.accepts(*t)) {
            if ctx.api {
                let body = serde_json::json!({
                    "errors": [{ "message": "An error occurred.", "error_code": "unprocessable_content" }]
                });
                return Ok(Err(enc.render(axum::http::StatusCode::UNPROCESSABLE_ENTITY, body)));
            }
            return Err(Fallback("CSRF token"));
        }
    }
    let scheme = h("x-forwarded-proto").unwrap_or("http");
    let host = h("host").unwrap_or("localhost");
    Ok(Ok(Call {
        enc,
        origin: format!("{scheme}://{host}"),
        ctx,
        params,
    }))
}

/// Sets `Link` on a paginated response.
pub fn with_link(mut res: Response, link: &str) -> Response {
    if !link.is_empty() {
        if let Ok(v) = HeaderValue::from_str(link) {
            res.headers_mut().insert(header::LINK, v);
        }
    }
    res
}
