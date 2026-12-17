//! The shared API layer every ported JSON route uses: JSON encoding, error
//! bodies, params, pagination, and [`serve`], which runs controller filters and rescue.

pub mod error;
pub mod error_report;
pub mod outgoing_mail;
pub mod find;
pub mod format;
pub mod locale;
pub mod json;
pub mod oj;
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
    /// ApplicationController#in_app? checks for a pseudonym session,
    /// which neither an API token nor a verified JWT creates.
    pub fn token_request(&self) -> bool {
        self.ctx.login.as_ref().is_some_and(|l| !matches!(l.source, crate::Source::Session))
    }

    /// log_api_asset_access([category, @context], category, "other").
    pub async fn log_index_access(
        &self, category: &str, kind: &str, id: i64, root: i64,
    ) -> Result<(), Fallback> {
        use canvas_db::discussions_store as db;
        if !self.token_request() || self.params.get("page").is_some_and(|p| paginate::ruby_to_i(p) > 1) {
            return Ok(());
        }
        let Some(me) = self.ctx.user_id() else { return Ok(()) };
        let pool = self.ctx.app.db.default_pool();
        let membership = if kind == "Group" {
            db::user_group_membership_uuid(pool, id, me).await?.map(|_| "GroupMembership".to_owned())
        } else {
            db::user_course_enrollment_feed(pool, id, me).await?.map(|(_, t)| t)
        };
        let code = format!("{category}:{}_{id}", kind.to_ascii_lowercase());
        db::log_asset_access(
            pool, me, kind, id, root, &code, category, "other", Some(category),
            membership.as_deref(), self.ctx.clock.now_naive(),
        ).await.map_err(Fallback::after_write)
    }

    pub fn json(&self, value: serde_json::Value) -> Response {
        self.enc.render(axum::http::StatusCode::OK, value)
    }

    pub fn error(&self, e: ApiError) -> Response {
        e.render(self.enc)
    }
}

/// A controller exit handled by the rescue dispatcher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fallback(pub &'static str);

impl Fallback {
    /// An error after the handler already wrote rows. Proxying would make
    /// Rails redo those writes, so `proxy::forward_parts` answers 500
    /// instead, as Rails does when the same statement raises.
    pub const AFTER_WRITE: Self = Self("error after a write");

    /// `RecordNotFound` before any write: [`crate::proxy::forward_parts`]
    /// renders Rails' 404 itself (`page::error_pages::rescue`).
    pub const NOT_FOUND: Self = Self("RecordNotFound");

    /// `render_unauthorized_action` before any write, rendered like
    /// [`Fallback::NOT_FOUND`].
    pub const UNAUTHORIZED: Self = Self("render_unauthorized_action");

    /// `Folio::InvalidPage` (a `page` param that isn't a positive number):
    /// Rails' 404, rendered like [`Fallback::NOT_FOUND`] but with the API's
    /// generic `not_found` body.
    pub const INVALID_PAGE: Self = Self("Folio::InvalidPage");

    /// `require_user`'s `redirect_to_login` before any write: the login
    /// redirect (with its warning flash) for HTML, `render_json_unauthorized`
    /// for JSON, rendered like [`Fallback::NOT_FOUND`].
    pub const LOGIN_REQUIRED: Self = Self("redirect_to_login");

    /// A request no Rails route matches (`ActionController::RoutingError`
    /// through `ExceptionsApp`), such as a `POST` whose `_method` override
    /// is missing: the router's 404 page, before any controller runs.
    pub const NO_ROUTE: Self = Self("ActionController::RoutingError");

    /// `respond_to` with no block for the request's format
    /// (`ActionController::UnknownFormat`, or `MissingExactTemplate` for an
    /// action with no HTML view) before any write: Rails' 406 page, rendered
    /// like [`Fallback::NOT_FOUND`].
    pub const UNKNOWN_FORMAT: Self = Self("ActionController::UnknownFormat");

    /// `params.require` on a missing or blank param
    /// (`ActionController::ParameterMissing`) before any write: no
    /// `ErrorReport`, and Rails' 400 page, rendered like
    /// [`Fallback::UNKNOWN_FORMAT`] (`render_xhr_exception` for an XHR).
    pub const PARAMETER_MISSING: Self = Self("ActionController::ParameterMissing");

    /// `ActiveRecord::RecordInvalid` raised before any write outside the
    /// API: no `ErrorReport`, and Rails' 422 page (the unreported
    /// `500_message`), rendered like [`Fallback::UNKNOWN_FORMAT`]
    /// (`render_xhr_exception` for an XHR).
    pub const RECORD_INVALID: Self = Self("ActiveRecord::RecordInvalid");

    /// `require_registered_user` refusing a user who isn't registered, on an
    /// HTML request: `shared/registration_incomplete` with a 401, rendered
    /// like [`Fallback::NOT_FOUND`].
    pub const REGISTRATION_INCOMPLETE: Self = Self("render registration_incomplete");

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

    /// `ActionController::InvalidAuthenticityToken` raised by the handler
    /// itself (a failed nonce check) before any write: the login wrappers
    /// answer Rails' AUT page (`page::error_pages::invalid_authenticity`).
    pub const INVALID_AUTHENTICITY: Self = Self("CSRF token");

    /// A `POST` that `Rack::MethodOverride` turns into another verb before
    /// routing, which this handler doesn't serve: [`method_override`]
    /// routes it again as that verb.
    pub const METHOD_OVERRIDE: Self = Self("POST with an unhandled _method");

    /// A `POST` this route doesn't take: [`method_override`] reads
    /// `Rack::MethodOverride`'s verb from the request itself (`_method` or
    /// `X-HTTP-Method-Override`) and re-routes, else answers Rails' 404.
    pub fn method_override_or_no_route(_method: Option<&str>) -> Fallback {
        Fallback::METHOD_OVERRIDE
    }

    /// `render status: :not_found, template: "shared/errors/404_message"`
    /// before any write: the 404 page in the action's layout, crumbs kept.
    pub const NOT_FOUND_MESSAGE: Self = Self("render 404_message");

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
    pub const RAISED: Self = Self("raised before a write");

    /// A Rust page template failed to render ([`Fallback::template_error`]).
    pub const TEMPLATE_ERROR: Self = Self("page template error");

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
    pub fn no_method_on(method: &str, receiver: &crate::api::params::Param) -> Self {
        use crate::api::params::Param;
        let on = match receiver {
            Param::Str(_) => "an instance of String",
            Param::Num(n) if params::is_float(n) => "an instance of Float",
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
            CtxError::Db(error) => raised::db_err(error),
            CtxError::Unauthorized { .. } | CtxError::ScopeRefused { .. } | CtxError::WebToken(_) => Self::UNAUTHORIZED,
            CtxError::VoidedSession => Self::LOGIN_REQUIRED,
            CtxError::Unsupported(what) => Self(what),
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

pub fn committed_exception(
    error: crate::after_write::RubyError,
    method: Option<axum::http::Method>,
) -> Response {
    let mut response = axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response();
    response.extensions_mut().insert(CommittedException { class: error.class, message: error.message, method });
    response
}

/// `Rack::MethodOverride::HTTP_METHODS`.
const RACK_METHODS: [&str; 9] = ["GET", "HEAD", "PUT", "POST", "DELETE", "OPTIONS", "PATCH", "LINK", "UNLINK"];

/// `Rack::MethodOverride#method_override` on a `POST`: the form body's
/// `_method` (`req.POST`, read only for form and multipart bodies, or a
/// `POST` without a content type), else `X-HTTP-Method-Override`, if it
/// names one of [`RACK_METHODS`].
fn rack_method_override(parts: &Parts, body: &[u8]) -> Option<axum::http::Method> {
    if parts.method != axum::http::Method::POST {
        return None;
    }
    let ct = parts.headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok());
    let media = ct.map(|c| c.split([';', ',']).next().unwrap_or("").trim().to_ascii_lowercase());
    let form = Params::from_query("");
    let param = match media.as_deref() {
        None | Some("application/x-www-form-urlencoded") => form.with_form(body).get("_method").map(str::to_string),
        // a body Rack can't parse (`EOFError`) reads as no `_method`
        Some("multipart/form-data" | "multipart/related" | "multipart/mixed") => {
            form.with_multipart(ct.unwrap_or(""), body).and_then(|p| p.get("_method").map(str::to_string))
        }
        Some(_) => None,
    };
    let verb = param
        .or_else(|| parts.headers.get("x-http-method-override").and_then(|v| v.to_str().ok()).map(str::to_string))?
        .to_ascii_uppercase();
    RACK_METHODS.contains(&verb.as_str()).then(|| verb.parse().ok()).flatten()
}

/// Marks a request [`method_override`] routed again, so it isn't twice.
#[derive(Clone)]
struct Rerouted;

/// [`Fallback::METHOD_OVERRIDE`]: the request as `Rack::MethodOverride`
/// hands it to the router, under its new verb. A verb no Rails route
/// takes at this path is the router's 404.
pub fn method_override(
    app: &AppState, parts: Parts, body: Body,
) -> std::pin::Pin<Box<dyn Future<Output = Response> + Send + '_>> {
    // The router's fallback may itself handle an override.
    Box::pin(method_override_inner(app, parts, body))
}

async fn method_override_inner(app: &AppState, mut parts: Parts, body: Body) -> Response {
    let Ok(bytes) = to_bytes(body, usize::MAX).await else {
        return axum::http::StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let verb = rack_method_override(&parts, &bytes).filter(|_| parts.extensions.get::<Rerouted>().is_none());
    // Rack's verbs Rails' `HTTP_METHODS` lacks: `UnknownHttpMethod`, a 405 page
    if let Some(method) = verb.as_ref().filter(|v| matches!(v.as_str(), "LINK" | "UNLINK")) {
        let message = format!(
            "{method}, accepted HTTP methods are OPTIONS, GET, HEAD, POST, PUT, DELETE, TRACE, CONNECT, \
             PROPFIND, PROPPATCH, MKCOL, COPY, MOVE, LOCK, UNLOCK, VERSION-CONTROL, REPORT, CHECKOUT, \
             CHECKIN, UNCHECKOUT, MKWORKSPACE, UPDATE, LABEL, MERGE, BASELINE-CONTROL, MKACTIVITY, \
             ORDERPATCH, ACL, SEARCH, MKCALENDAR, and PATCH"
        );
        return Box::pin(crate::page::error_pages::dispatch_exception(
            app.clone(), parts, bytes, "ActionController::UnknownHttpMethod", &message, false,
        )).await;
    }
    let verb = verb
        .filter(|v| crate::route_actions::find(v.as_str(), parts.uri.path()).is_some());
    let Some(verb) = verb else {
        return Box::pin(crate::page::error_pages::routing_error(app, parts, Body::from(bytes))).await;
    };
    parts.method = verb;
    // a fresh match: axum appends a second route's path params to the first's
    let mut fresh = axum::http::Extensions::new();
    fn keep<T: Clone + Send + Sync + 'static>(from: &axum::http::Extensions, to: &mut axum::http::Extensions) {
        if let Some(v) = from.get::<T>() {
            to.insert(v.clone());
        }
    }
    let from = &parts.extensions;
    keep::<crate::request_context::RequestContext>(from, &mut fresh);
    keep::<crate::activity::ActivitySlot>(from, &mut fresh);
    keep::<crate::session_sync::UserIdSlot>(from, &mut fresh);
    keep::<crate::throttle::Reservation>(from, &mut fresh);
    keep::<axum::extract::ConnectInfo<std::net::SocketAddr>>(from, &mut fresh);
    fresh.insert(Rerouted);
    parts.extensions = fresh;
    dispatch(app, Request::from_parts(parts, Body::from(bytes))).await
}

pub(crate) fn dispatch(app: &AppState, req: Request) -> std::pin::Pin<Box<dyn Future<Output = Response> + Send>> {
    static TABLE: std::sync::OnceLock<axum::Router> = std::sync::OnceLock::new();
    let router = TABLE.get_or_init(|| (crate::routes::TABLE.get().expect("canvas_web::app sets the route table"))().fallback(proxy::unmatched).with_state(app.clone()));
    Box::pin(call_service(router.clone(), req))
}

async fn call_service<S>(mut svc: S, req: Request) -> Response
where
    S: axum::ServiceExt<Request, Response = Response, Error = std::convert::Infallible>,
{
    if let Err(never) = std::future::poll_fn(|cx| svc.poll_ready(cx)).await {
        match never {}
    }
    match svc.call(req).await {
        Ok(res) => res,
        Err(never) => match never {},
    }
}

/// Build the [`Call`] and run `handler` with controller rescue enabled.
pub async fn serve<F, Fut>(app: AppState, req: Request, handler: F) -> Response
where
    F: FnOnce(Call) -> Fut,
    Fut: Future<Output = Result<Response, Fallback>>,
{
    run(app, req, true, None, handler).await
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
    run(app, req, true, None, handler).await
}

/// [`serve_json`] for an action that also takes a JSON body that isn't an
/// object (a bulk array): Rails' params parser files it under `_json`.
pub async fn serve_json_any<F, Fut>(app: AppState, req: Request, handler: F) -> Response
where
    F: FnOnce(Call) -> Fut,
    Fut: Future<Output = Result<Response, Fallback>>,
{
    run(app, req, true, None, handler).await
}

/// [`serve_json`] for controllers whose Rails `protect_from_forgery except:`
/// skips `verify_authenticity_token` (e.g. `quizzes#backup`, `external_content#selection_test`).
pub async fn serve_json_no_csrf<F, Fut>(app: AppState, req: Request, handler: F) -> Response
where
    F: FnOnce(Call) -> Fut,
    Fut: Future<Output = Result<Response, Fallback>>,
{
    run(app, req, false, None, handler).await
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
    let Ok(bytes) = to_bytes(body, usize::MAX).await else {
        return failsafe();
    };
    let ct = parts.headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
    match split_upload(ct, &bytes, &field) {
        Some((text, file)) => {
            run(app, Request::from_parts(parts, Body::from(text)), true, Some(bytes), move |c| handler(c, Some(file))).await
        }
        None => run(app, Request::from_parts(parts, Body::from(bytes)), true, None, move |c| handler(c, None)).await,
    }
}

/// Actions that also read `request.body` (a CSV or a raw JSON array).
/// Preserve the complete body for the action and any pre-write handoff.
/// Rails still parses form fields and JSON parameters for its filters.
pub async fn serve_body<F, Fut>(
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
    run(app, Request::from_parts(parts, form), true, Some(bytes.clone()), move |call| {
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

/// Read a request body according to how Rack/Rails parses its `Content-Type`:
/// - `application/x-www-form-urlencoded` (or `POST` without `Content-Type`):
///   enforce Rack's 4 MiB `BYTESIZE_LIMIT` and return `failsafe()` (500) if exceeded.
/// - JSON media types: drain leading ASCII whitespace incrementally and read
///   the JSON payload without an artificial 16/32 MiB 413 cap.
/// - `multipart/*`: read without an artificial 16/32 MiB 413 cap (`multipart_fields`
///   enforces Rack's 16 MiB non-file retained limit while skipping file parts).
/// - All other media types: drain frames without buffering (Rails ignores the body).
pub async fn read_param_body(parts: &Parts, body: Body) -> Result<axum::body::Bytes, Response> {
    use axum::body::HttpBody;
    let content_type = parts.headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok());
    let media = content_type.map(|c| c.split([';', ',']).next().unwrap_or("").trim().to_ascii_lowercase());
    let mut body = std::pin::pin!(body);
    match media.as_deref() {
        Some("application/x-www-form-urlencoded") => {
            read_form_bounded(&mut body, params::FORM_BYTESIZE_LIMIT).await
        }
        None if parts.method == axum::http::Method::POST => {
            read_form_bounded(&mut body, params::FORM_BYTESIZE_LIMIT).await
        }
        Some(m) if JSON_MEDIA.contains(&m) => {
            let mut bytes = Vec::new();
            while let Some(frame) = std::future::poll_fn(|cx| body.as_mut().poll_frame(cx)).await {
                let Ok(chunk) = frame.map_err(|_| failsafe())?.into_data() else { continue };
                let mut data = chunk.as_ref();
                if bytes.is_empty() {
                    while matches!(data.first(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
                        data = &data[1..];
                    }
                }
                bytes.extend_from_slice(data);
            }
            Ok(bytes.into())
        }
        Some("multipart/form-data" | "multipart/related" | "multipart/mixed") => {
            let mut bytes = Vec::new();
            while let Some(frame) = std::future::poll_fn(|cx| body.as_mut().poll_frame(cx)).await {
                let Ok(chunk) = frame.map_err(|_| failsafe())?.into_data() else { continue };
                bytes.extend_from_slice(&chunk);
            }
            Ok(bytes.into())
        }
        _ => {
            while let Some(frame) = std::future::poll_fn(|cx| body.as_mut().poll_frame(cx)).await {
                if frame.is_err() {
                    return Err(axum::http::StatusCode::BAD_REQUEST.into_response());
                }
            }
            Ok(axum::body::Bytes::new())
        }
    }
}

async fn read_form_bounded(
    body: &mut std::pin::Pin<&mut Body>,
    limit: usize,
) -> Result<axum::body::Bytes, Response> {
    use axum::body::HttpBody;
    let mut bytes = Vec::new();
    let mut overflow = false;
    while let Some(frame) = std::future::poll_fn(|cx| body.as_mut().poll_frame(cx)).await {
        let Ok(chunk) = frame.map_err(|_| failsafe())?.into_data() else { continue };
        if overflow {
            continue;
        }
        if chunk.len() > limit.saturating_sub(bytes.len()) {
            overflow = true;
            bytes.clear();
        } else {
            bytes.extend_from_slice(&chunk);
        }
    }
    if overflow { Err(failsafe()) } else { Ok(bytes.into()) }
}

async fn run<F, Fut>(
    app: AppState,
    req: Request,
    check_csrf: bool,
    original: Option<axum::body::Bytes>,
    handler: F,
) -> Response
where
    F: FnOnce(Call) -> Fut,
    Fut: Future<Output = Result<Response, Fallback>>,
{
    let (parts, body) = req.into_parts();
    let bytes = match read_param_body(&parts, body).await {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };
    let mut params = match request_params(&app, &parts, &bytes).await {
        Ok(params) => params,
        Err(response) => return response,
    };
    params.rack_override = parts.extensions.get::<Rerouted>().is_none()
        && rack_method_override(&parts, original.as_ref().unwrap_or(&bytes))
            .is_some_and(|v| v != axum::http::Method::POST);
    run_parsed(app, parts, bytes, original, Ok(params), check_csrf, handler).await
}

/// Run the API filters after an action-specific upload parser has
/// separated a raw stream or file parts from the Rack parameters.
pub async fn run_parsed<F, Fut>(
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
            {
                match Ctx::build_for_api(&app, &parts, &params, &bytes).await {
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
                                } else if let Some(res) = session_from_token(&c, &parts).await {
                                    res
                                } else {
                                    // write-safety-reset: a token session returned above. A login refusal precedes action writes.
                                    // API actions such as course settings also list LTI placements.
                                    let tools = crate::page::rce::DisplayTools::new(&c.ctx);
                                    let action = crate::page::rce::DISPLAY_TOOLS.scope(tools, locale::with_locale(anonymous.is_some(), handler(c)));
                                    let body = original.as_ref().unwrap_or(&bytes);
                                    let outcome = if body.is_empty() {
                                        action.await
                                    } else {
                                        crate::rescue::with_buffered_body(body.clone(), action).await
                                    };
                                    match (outcome, anonymous) {
                                        (Ok(res), Some(ctx)) => locale::anonymous_401(&ctx, &parts, res).await,
                                        (Err(Fallback::LOGIN_REQUIRED), Some(ctx)) if parts.uri.path().starts_with("/api/") => {
                                            let res = ApiError::Unauthenticated.render(Encoding::from_headers(&parts.headers));
                                            locale::anonymous_401(&ctx, &parts, res).await
                                        }
                                        (other, _) => other,
                                    }
                                }
                            }
                            Ok(Err(resp)) => Ok(resp),
                            Err(f) => Err(f),
                        }
                    }
                    Err(e @ CtxError::Unsupported(_)) => Err(e.into()),
                    Err(e) => return e.into_response(),
                }
            }
        }
        Err(f) => Err(f),
    };
    match outcome {
        Ok(res) => finish_committed(&app, parts, original.unwrap_or(bytes), res).await,
        Err(Fallback::INVALID_AUTHENTICITY) => crate::page::error_pages::invalid_authenticity(app, parts, bytes).await,
        Err(exit) => {
            let body = original.unwrap_or(bytes);
            let mut parts = parts;
            parts.extensions.insert(crate::rescue::BufferedLength(body.len()));
            Box::pin(crate::page::finish(app, parts, Body::from(body), Err(exit))).await
        }
    }
}

/// `initiate_session_from_token`, which runs for every action: a valid
/// `session_token` param logs its pseudonym in and redirects. `None`: no
/// token, or one Rails only reports, and the action runs.
async fn session_from_token(c: &Call, parts: &Parts) -> Option<Result<Response, Fallback>> {
    c.params.get("session_token")?;
    let mut req = crate::page::Req::from_parts(c.ctx.clone(), parts);
    req.params = c.params.clone();
    crate::session::initiate_session_from_token(&req, parts).await.transpose()
}

pub async fn finish_committed(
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

/// Decode Rack and Rails parameters before running controller filters.
/// Web controllers share the API parser and its pre-dispatch error responses.
pub async fn request_params(
    app: &AppState,
    parts: &Parts,
    bytes: &axum::body::Bytes,
) -> Result<Params, Response> {
    match parse_params(parts, bytes) {
        Ok(params) => Ok(params),
        Err(BodyFault::StackOverflow) => {
            Err(crate::page::error_pages::stack_overflow(app.clone(), parts.clone(), bytes.clone()).await)
        }
        Err(BodyFault::ParseError(message)) => Err(parse_error(app, parts.clone(), message).await),
        Err(BodyFault::Failsafe) => Err(failsafe()),
    }
}

/// Why [`parse_params`] stopped.
enum BodyFault {
    StackOverflow,
    /// `ActionDispatch::Http::Parameters::ParseError` with this message.
    ParseError(String),
    /// Rack raised in a middleware that reads `params`, before Rails'
    /// exception handling: `ShowExceptions`' failsafe answer.
    Failsafe,
}

/// Rails' failsafe response, for an error raised outside the app's rescue.
pub fn failsafe() -> Response {
    let mut res = (
        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        concat!(
            "500 Internal Server Error\nIf you are the administrator of this website, then please read ",
            "this web application's log file and/or the web server's log file to find out what went wrong."
        ),
    )
        .into_response();
    // raised above `Rack::ETag`, so no Cache-Control
    res.extensions_mut().insert(crate::conditional::OutsideEtag);
    res
}

/// The media types Rails' parameter parsers read as JSON: `Mime[:json]`
/// and its synonyms, and the two LTI types `config/initializers/mime_types.rb`
/// gives the JSON parser.
const JSON_MEDIA: [&str; 5] = [
    "application/json",
    "text/x-json",
    "application/jsonrequest",
    "application/vnd.ims.lis.v2.lineitem+json",
    "application/vnd.ims.lis.v1.score+json",
];

fn parse_params(parts: &Parts, body: &[u8]) -> Result<Params, BodyFault> {
    let mut params = Params::from_query(parts.uri.query().unwrap_or(""));
    let content_type = parts.headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok());
    // `request.content_mime_type` and Rack's `media_type`
    let media = content_type.map(|c| c.split([';', ',']).next().unwrap_or("").trim().to_ascii_lowercase());
    let mut data = None;
    if !body.is_empty() {
        match media.as_deref() {
            Some(m) if JSON_MEDIA.contains(&m) => data = Some(()),
            // `form_data?` also takes a POST without a content type
            None if parts.method == axum::http::Method::POST => params = params.with_form(body),
            Some("application/x-www-form-urlencoded") => params = params.with_form(body),
            Some("multipart/form-data" | "multipart/related" | "multipart/mixed") => {
                let ct = content_type.unwrap_or("");
                params = params.with_multipart(ct, body).ok_or(BodyFault::Failsafe)?;
            }
            // no parameter parser reads any other body
            _ => {}
        }
    }
    // middleware reads `request.params` (query and form) before Rails runs
    if params.malformed() {
        return Err(BodyFault::Failsafe);
    }
    if data.is_some() {
        // `ActiveSupport::JSON.decode`; anything but a hash is `{ _json: data }`.
        let parsed = crate::api::oj::parse(body).map_err(|e| {
            let detail = format!("Error occurred while parsing request parameters caused by {}", e.message);
            BodyFault::ParseError(format!("{detail} caused by {detail}"))
        })?;
        if parsed.report_overflow {
            return Err(BodyFault::StackOverflow);
        }
        if parsed.too_deep || parsed.invalid_utf8 {
            return Err(BodyFault::Failsafe);
        }
        params = params.with_parsed_json(parsed.value);
    }
    Ok(params)
}

/// `ActionDispatch::Http::Parameters::ParseError` through `ExceptionsApp`:
/// an `ErrorReport`, then an empty 400 (`head :bad_request` as `text/html`).
async fn parse_error(app: &AppState, parts: Parts, message: String) -> Response {
    let clock = crate::ctx::request_clock(app, &parts.headers);
    let pool = app.db.default_pool();
    if let Err(error) = crate::api::error_report::capture_at(
        pool,
        clock.now_naive(),
        &parts,
        "ActionDispatch::Http::Parameters::ParseError",
        &message,
        vec![],
        None,
        Some(String::new()),
    )
    .await
    {
        return Box::pin(crate::page::finish(app.clone(), parts, Body::empty(), Err(error))).await;
    }
    // `load_user` ran first and set the `_csrf_token` cookie
    crate::ctx::request_csrf_token(&parts);
    let mut res = (axum::http::StatusCode::BAD_REQUEST, [(header::CONTENT_TYPE, "text/html")], "").into_response();
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    res
}

/// Both the header and the form token are accepted for a protected write.
/// The caller renders the appropriate HTML or API authenticity error.
pub fn verify_authenticity_token(ctx: &Ctx, params: &Params, header: Option<&str>) -> Result<(), Fallback> {
    if [params.get("authenticity_token"), header].iter().any(|t| ctx.csrf.accepts(*t)) {
        Ok(())
    } else {
        Err(Fallback::INVALID_AUTHENTICITY)
    }
}

fn call(ctx: Ctx, parts: &Parts, mut params: Params, check_csrf: bool) -> Result<Result<Call, Response>, Fallback> {
    params.filter_includes(ctx.login.as_ref());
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
