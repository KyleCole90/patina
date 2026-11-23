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
pub use params::Params;

use crate::ctx::{Ctx, CtxError};
use crate::{AppState, proxy};

/// What a ported handler gets.
pub struct Call {
    pub ctx: Ctx,
    pub params: Params,
    pub enc: Encoding,
    /// `request.protocol + request.host_with_port`, for absolute URLs.
    pub origin: String,
    /// The JSON object body, for a handler run through [`serve_json`].
    pub json: Option<serde_json::Map<String, serde_json::Value>>,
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

/// [`serve`] for a handler that also reads an `application/json` body, which
/// it finds in [`Call::json`] (Rails merges it into `params`).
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
    let outcome = match Ctx::build(&app, &parts).await {
        Ok(ctx) => match call(ctx, &parts, &bytes, json) {
            Ok(c) => handler(c).await,
            Err(f) => Err(f),
        },
        Err(CtxError::Unsupported(what)) => Err(Fallback(what)),
        Err(e) => return e.into_response(),
    };
    match outcome {
        Ok(res) => res,
        Err(Fallback(why)) => proxy::forward_parts(&app, parts, Body::from(bytes), why).await,
    }
}

fn call(ctx: Ctx, parts: &Parts, body: &[u8], json: bool) -> Result<Call, Fallback> {
    // before_actions every API action runs that the port doesn't
    if ctx.session.as_ref().is_some_and(|s| s.pending_otp) {
        return Err(Fallback("check_pending_otp"));
    }
    let mut params = Params::from_query(parts.uri.query().unwrap_or(""));
    if params.get("session_token").is_some() {
        return Err(Fallback("initiate_session_from_token"));
    }
    let h = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok());
    let mut object = None;
    if !body.is_empty() {
        let content_type = h("content-type").unwrap_or("");
        if content_type.starts_with("application/x-www-form-urlencoded") {
            params = params.with_form(body);
        } else if json && content_type.starts_with("application/json") {
            match serde_json::from_slice(body) {
                Ok(serde_json::Value::Object(map)) => object = Some(map),
                _ => return Err(Fallback("JSON body that isn't an object")),
            }
        } else {
            return Err(Fallback("non-form request body"));
        }
    }
    // `verify_authenticity_token`: either token may match; Rails answers a bad one
    let in_json = object.as_ref().and_then(|o| o.get("authenticity_token")?.as_str());
    let submitted = [params.get("authenticity_token").or(in_json), h("x-csrf-token")];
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
        json: object,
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
