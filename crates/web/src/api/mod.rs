//! The shared API layer every ported JSON route uses: JSON encoding, error
//! bodies, params, pagination, and [`serve`], which runs a handler and hands
//! the request to Rails when the handler can't decide it.

pub mod error;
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
    run(app, req, false, handler).await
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
    run(app, req, true, handler).await
}

async fn run<F, Fut>(app: AppState, req: Request, json: bool, handler: F) -> Response
where
    F: FnOnce(Call) -> Fut,
    Fut: Future<Output = Result<Response, Fallback>>,
{
    let (parts, body) = req.into_parts();
    let Ok(bytes) = to_bytes(body, MAX_BODY).await else {
        return crate::proxy::forward_parts(&app, parts, Body::empty(), "body too large").await;
    };
    let outcome = match parse_params(&parts, &bytes, json) {
        Ok(params) => {
            if params.get("session_token").is_some() {
                Err(Fallback("initiate_session_from_token"))
            } else {
                match Ctx::build_with_params(&app, &parts, Some(&params)).await {
                    Ok(ctx) => match call(ctx, &parts, params) {
                        Ok(c) => handler(c).await,
                        Err(f) => Err(f),
                    },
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

fn call(ctx: Ctx, parts: &Parts, params: Params) -> Result<Call, Fallback> {
    // before_actions every API action runs that the port doesn't
    if ctx.session.as_ref().is_some_and(|s| s.pending_otp) {
        return Err(Fallback("check_pending_otp"));
    }
    let h = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok());
    // `verify_authenticity_token`: either token may match; Rails answers a bad one
    let submitted = [params.get("authenticity_token"), h("x-csrf-token")];
    if !submitted.iter().any(|t| ctx.csrf.accepts(*t)) {
        return Err(Fallback("CSRF token"));
    }
    let scheme = h("x-forwarded-proto").unwrap_or("http");
    let host = h("host").unwrap_or("localhost");
    Ok(Call {
        enc: Encoding::from_headers(&parts.headers),
        origin: format!("{scheme}://{host}"),
        ctx,
        params,
    })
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
