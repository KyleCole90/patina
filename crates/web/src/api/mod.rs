//! The shared API layer every ported JSON route uses: JSON encoding, error
//! bodies, params, pagination, and [`serve`], which runs a handler and hands
//! the request to Rails when the handler can't decide it.

pub mod error;
pub mod error_report;
pub mod outgoing_mail;
pub mod find;
pub mod format;
pub mod locale;
pub mod json;
pub mod paginate;
pub mod params;
pub mod raised;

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
#[derive(Clone, Debug)]
pub struct Fallback(pub &'static str);

impl Fallback {
    /// An error after the handler already wrote rows. Proxying would make
    /// Rails redo those writes, so `proxy::forward_parts` answers 500
    /// instead, as Rails does when the same statement raises.
    pub const AFTER_WRITE: Fallback = Fallback("error after a write");

    /// `RecordNotFound` before any write: [`crate::proxy::forward_parts`]
    /// renders Rails' 404 itself (`page::error_pages::rescue`).
    pub const NOT_FOUND: Fallback = Fallback("RecordNotFound");

    /// `render_unauthorized_action` before any write, rendered like
    /// [`Fallback::NOT_FOUND`].
    pub const UNAUTHORIZED: Fallback = Fallback("render_unauthorized_action");

    /// `Folio::InvalidPage` (a `page` param that isn't a positive number):
    /// Rails' 404, rendered like [`Fallback::NOT_FOUND`] but with the API's
    /// generic `not_found` body.
    pub const INVALID_PAGE: Fallback = Fallback("Folio::InvalidPage");

    /// `require_user`'s `redirect_to_login` before any write: the login
    /// redirect (with its warning flash) for HTML, `render_json_unauthorized`
    /// for JSON, rendered like [`Fallback::NOT_FOUND`].
    pub const LOGIN_REQUIRED: Fallback = Fallback("redirect_to_login");

    /// A request no Rails route matches (`ActionController::RoutingError`
    /// through `ExceptionsApp`), such as a `POST` whose `_method` override
    /// is missing: the router's 404 page, before any controller runs.
    pub const NO_ROUTE: Fallback = Fallback("ActionController::RoutingError");

    /// `respond_to` with no block for the request's format
    /// (`ActionController::UnknownFormat`, or `MissingExactTemplate` for an
    /// action with no HTML view) before any write: Rails' 406 page, rendered
    /// like [`Fallback::NOT_FOUND`].
    pub const UNKNOWN_FORMAT: Fallback = Fallback("ActionController::UnknownFormat");

    /// `params.require` on a missing or blank param
    /// (`ActionController::ParameterMissing`) before any write: no
    /// `ErrorReport`, and Rails' 400 page, rendered like
    /// [`Fallback::UNKNOWN_FORMAT`] (`render_xhr_exception` for an XHR).
    pub const PARAMETER_MISSING: Fallback = Fallback("ActionController::ParameterMissing");

    /// `ActiveRecord::RecordInvalid` raised before any write outside the
    /// API: no `ErrorReport`, and Rails' 422 page (the unreported
    /// `500_message`), rendered like [`Fallback::UNKNOWN_FORMAT`]
    /// (`render_xhr_exception` for an XHR).
    pub const RECORD_INVALID: Fallback = Fallback("ActiveRecord::RecordInvalid");

    /// `require_registered_user` refusing a user who isn't registered, on an
    /// HTML request: `shared/registration_incomplete` with a 401, rendered
    /// like [`Fallback::NOT_FOUND`].
    pub const REGISTRATION_INCOMPLETE: Fallback = Fallback("render registration_incomplete");

    /// [`Fallback::PARAMETER_MISSING`] in `at`'s context.
    pub fn parameter_missing_at(at: crate::page::error_pages::ErrorAt) -> Fallback {
        crate::after_write::note_error_at(at);
        Fallback::PARAMETER_MISSING
    }

    /// [`Fallback::UNKNOWN_FORMAT`] in `at`'s context.
    pub fn unknown_format_at(at: crate::page::error_pages::ErrorAt) -> Fallback {
        crate::after_write::note_error_at(at);
        Fallback::UNKNOWN_FORMAT
    }

    /// `Rack::MethodOverride`'s verbs: a `POST` with any other `_method`
    /// (or none) stays a `POST`.
    pub fn method_override_or_no_route(method: Option<&str>) -> Fallback {
        match method.map(str::to_ascii_uppercase).as_deref() {
            None => Fallback::NO_ROUTE,
            Some("GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" | "OPTIONS" | "LINK" | "UNLINK") => {
                Fallback("POST with an unhandled _method")
            }
            Some(_) => Fallback::NO_ROUTE,
        }
    }

    /// `render status: :not_found, template: "shared/errors/404_message"`
    /// before any write: the 404 page in the action's layout, crumbs kept.
    pub const NOT_FOUND_MESSAGE: Fallback = Fallback("render 404_message");

    /// [`Fallback::NOT_FOUND_MESSAGE`] in `at`'s context, under its tab and crumb.
    pub fn not_found_message_at(at: crate::page::error_pages::ErrorAt) -> Fallback {
        crate::after_write::note_error_at(at);
        Fallback::NOT_FOUND_MESSAGE
    }

    /// [`Fallback::NOT_FOUND`] in `at`'s context: `.ok_or_else(|| Fallback::not_found_at(..))`.
    pub fn not_found_at(at: crate::page::error_pages::ErrorAt) -> Fallback {
        crate::after_write::note_error_at(at);
        Fallback::NOT_FOUND
    }

    /// A `RecordNotFound` behind the hoisted `require_user`: without a
    /// pseudonym that filter's login redirect comes first.
    pub fn not_found_for(login: Option<&crate::auth::Login>) -> Fallback {
        if login.is_some_and(|l| l.pseudonym.is_some()) {
            Fallback::NOT_FOUND
        } else {
            Fallback::LOGIN_REQUIRED
        }
    }

    /// [`Fallback::UNAUTHORIZED`] in `at`'s context.
    pub fn unauthorized_at(at: crate::page::error_pages::ErrorAt) -> Fallback {
        crate::after_write::note_error_at(at);
        Fallback::UNAUTHORIZED
    }

    /// Rails raises here before any write ([`Fallback::raised`]).
    pub const RAISED: Fallback = Fallback("raised before a write");

    /// A Rust page template failed to render ([`Fallback::template_error`]).
    pub const TEMPLATE_ERROR: Fallback = Fallback("page template error");

    /// An exception Rails raises on the same input, before any write:
    /// `rescue_action_in_public`'s `ErrorReport` and 500, answered by Rust
    /// (`rescue_action_in_api` on /api/, else `render_rescue_action`).
    pub fn raised(class: &'static str, message: String) -> Fallback {
        tracing::info!(class, message, "raised before a write");
        let e = crate::after_write::RubyError { class, message };
        crate::after_write::note_error(&e, &e);
        Fallback::RAISED
    }

    /// A compiled-in page template that failed to render. Rails' own
    /// template would not, so this is a Rust bug: Rust answers Rails' 500
    /// page (`ActionView::Template::Error`) and its `ErrorReport` itself,
    /// in or out of a context, rather than redo the request in Rails.
    pub fn template_error(template: &str, e: &minijinja::Error) -> Fallback {
        tracing::error!(template, error = %format!("{e:#}"), "page template error");
        let e = crate::after_write::RubyError {
            class: "ActionView::Template::Error",
            message: e.to_string(),
        };
        crate::after_write::note_error(&e, &e);
        Fallback::TEMPLATE_ERROR
    }

    /// Ruby calling `method` on `nil` (a missing param), before any write.
    pub fn nil_method(method: &str) -> Fallback {
        Fallback::raised("NoMethodError", format!("undefined method '{method}' for nil"))
    }

    /// Ruby calling `method` on a param that isn't a hash (`params.require(:x).permit`
    /// on `x=1` or `x[]=1`), before any write.
    pub fn no_method_on(method: &str, receiver: &crate::api::params::Param) -> Fallback {
        let error = crate::after_write::RubyError::no_method_on(method, receiver);
        Fallback::raised(error.class, error.message)
    }

    /// Logs `e` and gives [`Fallback::AFTER_WRITE`]: `.map_err(Fallback::after_write)`.
    pub fn after_write(e: impl std::fmt::Debug + 'static) -> Fallback {
        tracing::error!(error = ?e, "error after a write");
        crate::after_write::note_error(&e, &e);
        Fallback::AFTER_WRITE
    }
}

impl crate::after_write::RubyError {
    /// The same receiver description is used before a write and when a
    /// Rails callback raises after the record was saved.
    pub(crate) fn no_method_on(method: &str, receiver: &crate::api::params::Param) -> Self {
        use crate::api::params::Param;
        let on = match receiver {
            Param::Str(_) => "an instance of String",
            Param::Num(n) if n.contains(['.', 'e', 'E']) => "an instance of Float",
            Param::Num(_) => "an instance of Integer",
            Param::Bool(true) => "true",
            Param::Bool(false) => "false",
            Param::Null => "nil",
            Param::List(_) => "an instance of Array",
            Param::Hash(_) => "an instance of ActionController::Parameters",
        };
        Self { class: "NoMethodError", message: format!("undefined method '{method}' for {on}") }
    }
}

impl From<CtxError> for Fallback {
    fn from(e: CtxError) -> Fallback {
        match e {
            CtxError::Unsupported(what) => Fallback(what),
            _ => Fallback("ctx error"),
        }
    }
}

/// An action committed changes before Rails would raise. Hand the
/// exception to the controller rescue with the original request body.
#[derive(Clone)]
struct CommittedException {
    class: &'static str,
    message: String,
    method: Option<axum::http::Method>,
}

pub(crate) fn committed_exception(
    error: crate::after_write::RubyError,
    method: Option<axum::http::Method>,
) -> Response {
    let mut response = axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response();
    response.extensions_mut().insert(CommittedException { class: error.class, message: error.message, method });
    response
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
    run(app, req, BodyKind::Form, true, None, handler).await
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
    run(app, req, BodyKind::Json, true, None, handler).await
}

/// [`serve_json`] for an action that also takes a JSON body that isn't an
/// object (a bulk array): Rails' params parser files it under `_json`.
pub async fn serve_json_any<F, Fut>(app: AppState, req: Request, handler: F) -> Response
where
    F: FnOnce(Call) -> Fut,
    Fut: Future<Output = Result<Response, Fallback>>,
{
    run(app, req, BodyKind::JsonAny, true, None, handler).await
}

/// [`serve_json`] for controllers whose Rails `protect_from_forgery except:`
/// skips `verify_authenticity_token` (e.g. `quizzes#backup`, `external_content#selection_test`).
pub async fn serve_json_no_csrf<F, Fut>(app: AppState, req: Request, handler: F) -> Response
where
    F: FnOnce(Call) -> Fut,
    Fut: Future<Output = Result<Response, Fallback>>,
{
    run(app, req, BodyKind::Json, false, None, handler).await
}

/// [`serve_json`] for an action that reads one uploaded file as
/// `params[field]` (Rack's `UploadedFile`). A multipart body with exactly one
/// file part, named `field`, hands the file to the handler apart from
/// `params`; any other body runs as [`serve_json`] would. A [`Fallback`]
/// forwards the original body.
pub async fn serve_json_upload<F, Fut>(app: AppState, req: Request, field: &'static str, handler: F) -> Response
where
    F: FnOnce(Call, Option<crate::file_store::UploadedFile>) -> Fut,
    Fut: Future<Output = Result<Response, Fallback>>,
{
    serve_json_upload_matching(app, req, move |name| name == field, handler).await
}

/// [`serve_json_upload`] for a file part whose name `field` accepts (e.g. any
/// index of `attachments[n][uploaded_data]`).
pub async fn serve_json_upload_matching<F, Fut>(
    app: AppState,
    req: Request,
    field: impl Fn(&str) -> bool,
    handler: F,
) -> Response
where
    F: FnOnce(Call, Option<crate::file_store::UploadedFile>) -> Fut,
    Fut: Future<Output = Result<Response, Fallback>>,
{
    let (parts, body) = req.into_parts();
    let Ok(bytes) = to_bytes(body, MAX_BODY).await else {
        return crate::proxy::forward_parts(&app, parts, Body::empty(), "body too large").await;
    };
    let ct = parts.headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
    match split_upload(ct, &bytes, &field) {
        Some((text, file)) => {
            run(app, Request::from_parts(parts, Body::from(text)), BodyKind::Json, true, Some(bytes), move |c| handler(c, Some(file))).await
        }
        None => run(app, Request::from_parts(parts, Body::from(bytes)), BodyKind::Json, true, None, move |c| handler(c, None)).await,
    }
}

/// Actions that also read `request.body` (a CSV or a raw JSON array).
/// Preserve the complete body for the action and any pre-write handoff.
/// Rails still parses form fields and JSON parameters for its filters.
pub(crate) async fn serve_body<F, Fut>(
    app: AppState,
    req: Request,
    limit: usize,
    field: Option<&'static str>,
    handler: F,
) -> Response
where
    F: FnOnce(Call, axum::body::Bytes, Option<crate::file_store::UploadedFile>) -> Fut,
    Fut: Future<Output = Result<Response, Fallback>>,
{
    let (parts, body) = req.into_parts();
    let Ok(bytes) = to_bytes(body, limit).await else {
        return axum::http::StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let ct = parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let (form, file) = match field.and_then(|name| split_upload(ct, &bytes, &|k| k == name)) {
        Some((text, file)) => (Body::from(text), Some(file)),
        None if ct.starts_with("multipart/form-data") || ct.starts_with("application/x-www-form-urlencoded")
            || ct.starts_with("application/json") => (Body::from(bytes.clone()), None),
        None => (Body::empty(), None),
    };
    run(app, Request::from_parts(parts, form), BodyKind::JsonAny, true, Some(bytes.clone()), move |call| {
        handler(call, bytes, file)
    }).await
}

/// The body without its one file part (named `field`, with a filename), and
/// the file. `None` when anything else could be a file to Rack: another
/// `filename=` or a second typed part.
fn split_upload(ct: &str, body: &[u8], field: &dyn Fn(&str) -> bool) -> Option<(Vec<u8>, crate::file_store::UploadedFile)> {
    if !ct.to_ascii_lowercase().starts_with("multipart/form-data") {
        return None;
    }
    let count = |needle: &[u8]| body.windows(needle.len()).filter(|w| w.eq_ignore_ascii_case(needle)).count();
    if count(b"filename=") != 1 || count(b"\ncontent-type:") != 1 {
        return None;
    }
    let form = crate::file_store::parse_multipart(ct, body)?;
    let file = form.file.filter(|f| field(&f.field_name) && f.filename.is_some())?;
    let boundary = ct.split(';').skip(1).find_map(|p| {
        let (k, v) = p.trim().split_once('=')?;
        k.trim().eq_ignore_ascii_case("boundary").then(|| v.trim().trim_matches('"').to_string())
    })?;
    let mut text = Vec::new();
    for (k, v) in &form.fields {
        text.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").as_bytes());
    }
    text.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    Some((text, file))
}

/// Which request bodies [`run`] reads into `params`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BodyKind {
    /// Forms only.
    Form,
    /// Forms and a JSON object.
    Json,
    /// Forms and any JSON value (a non-object under `_json`).
    JsonAny,
}

async fn run<F, Fut>(
    app: AppState,
    req: Request,
    json: BodyKind,
    check_csrf: bool,
    original: Option<axum::body::Bytes>,
    handler: F,
) -> Response
where
    F: FnOnce(Call) -> Fut,
    Fut: Future<Output = Result<Response, Fallback>>,
{
    let (parts, body) = req.into_parts();
    // An upload's original body has already passed its route's size limit.
    let limit = original.as_ref().map_or(MAX_BODY, |b| MAX_BODY.max(b.len()));
    let Ok(bytes) = to_bytes(body, limit).await else {
        return crate::proxy::forward_parts(&app, parts, Body::empty(), "body too large").await;
    };
    let params = parse_params(&parts, &bytes, json);
    run_parsed(app, parts, bytes, original, params, check_csrf, handler).await
}

/// Run the API filters after an action-specific upload parser has
/// separated a raw stream or file parts from the Rack parameters.
pub(crate) async fn run_parsed<F, Fut>(
    app: AppState,
    parts: Parts,
    bytes: axum::body::Bytes,
    original: Option<axum::body::Bytes>,
    params: Result<Params, Fallback>,
    check_csrf: bool,
    handler: F,
) -> Response
where
    F: FnOnce(Call) -> Fut,
    Fut: Future<Output = Result<Response, Fallback>>,
{
    let outcome = match params {
        Ok(params) => {
            if params.get("session_token").is_some() {
                Err(Fallback("initiate_session_from_token"))
            } else {
                match Ctx::build_with_params(&app, &parts, Some(&params)).await {
                    Ok(ctx) => {
                        // `add_interaction_seconds` reads these after the action
                        if let Some(slot) = parts.extensions.get::<crate::page_view::Slot>() {
                            slot.note_interaction(params.get("page_view_token"), params.get("interaction_seconds"));
                        }
                        let anonymous = ctx.login.is_none().then(|| ctx.clone());
                        match call(ctx, &parts, params, check_csrf) {
                            Ok(Ok(c)) => {
                                // `check_pending_otp` runs right after `verify_authenticity_token`
                                // on every HTTP method (GET, POST, PUT, PATCH, DELETE).
                                if c.ctx.session.as_ref().is_some_and(|s| s.pending_otp) {
                                    crate::routes::auth::otp::pending_otp(&c.ctx, &parts).await
                                } else {
                                    match (handler(c).await, anonymous) {
                                        (Ok(res), Some(ctx)) => locale::anonymous_401(&ctx, parts.uri.path(), res).await,
                                        (other, _) => other,
                                    }
                                }
                            }
                            Ok(Err(resp)) => Ok(resp),
                            Err(f) => Err(f),
                        }
                    }
                    Err(CtxError::Unsupported(what)) => Err(Fallback(what)),
                    Err(e) => return e.into_response(),
                }
            }
        }
        Err(f) => Err(f),
    };
    // `InvalidAuthenticityToken` outside the API: the `AUT` answer
    let outcome = match outcome {
        Err(Fallback("CSRF token")) => {
            return crate::page::error_pages::invalid_authenticity(app, parts, bytes).await;
        }
        other => other,
    };
    match outcome {
        Ok(res) => finish_committed(&app, parts, original.unwrap_or(bytes), res).await,
        Err(Fallback(why)) => proxy::forward_parts(&app, parts, Body::from(original.unwrap_or(bytes)), why).await,
    }
}

pub(crate) async fn finish_committed(
    app: &AppState,
    mut parts: Parts,
    bytes: axum::body::Bytes,
    mut response: Response,
) -> Response {
    let Some(error) = response.extensions_mut().remove::<CommittedException>() else { return response };
    if let Some(method) = error.method {
        parts.method = method;
    }
    // Rack resolves a form's method override before the controller records
    // its name. A POST on a member URL can have no route of its own.
    if let Some(rc) = parts.extensions.get::<crate::request_context::RequestContext>()
        && rc.meta().is_empty()
        && let Some((controller, action)) = crate::route_actions::find(parts.method.as_str(), parts.uri.path())
    {
        rc.add_meta("o", controller);
        rc.add_meta("n", action);
    }
    if let Some(slot) = parts.extensions.get::<crate::activity::ActivitySlot>() {
        slot.clear();
    }
    let raised = crate::after_write::RubyError { class: error.class, message: error.message };
    proxy::raised_after_write(app, parts, Body::from(bytes), raised).await
}

fn parse_params(parts: &Parts, body: &[u8], json: BodyKind) -> Result<Params, Fallback> {
    let mut params = Params::from_query(parts.uri.query().unwrap_or(""));
    let h = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok());
    if !body.is_empty() {
        let content_type = h("content-type").unwrap_or("");
        if content_type.starts_with("application/x-www-form-urlencoded") {
            params = params.with_form(body);
        } else if json != BodyKind::Form && content_type.starts_with("application/json") {
            match serde_json::from_slice(body) {
                Ok(serde_json::Value::Object(map)) => params = params.with_json(map),
                // `{ _json: data }` (`ActionDispatch::Request#parse_formatted_parameters`)
                Ok(other) if json == BodyKind::JsonAny => {
                    params = params.with_json(serde_json::Map::from_iter([("_json".to_string(), other)]))
                }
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

/// Both the header and the form token are accepted for a protected write.
/// The caller renders the appropriate HTML or API authenticity error.
pub(crate) fn verify_authenticity_token(ctx: &Ctx, params: &Params, header: Option<&str>) -> Result<(), Fallback> {
    if [params.get("authenticity_token"), header].iter().any(|t| ctx.csrf.accepts(*t)) {
        Ok(())
    } else {
        Err(Fallback("CSRF token"))
    }
}

fn call(ctx: Ctx, parts: &Parts, params: Params, check_csrf: bool) -> Result<Result<Call, Response>, Fallback> {
    let enc = Encoding::from_headers(&parts.headers);
    let h = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok());
    // `verify_authenticity_token`: either token may match; for `/api/*`, Rails'
    // `rescue_action_in_api` returns 422 JSON (ErrorReport ignores InvalidAuthenticityToken).
    if check_csrf {
        if let Err(invalid) = verify_authenticity_token(&ctx, &params, h("x-csrf-token")) {
            if ctx.api {
                let body = serde_json::json!({
                    "errors": [{ "message": "An error occurred.", "error_code": "unprocessable_content" }]
                });
                return Ok(Err(enc.render(axum::http::StatusCode::UNPROCESSABLE_ENTITY, body)));
            }
            return Err(invalid);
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
