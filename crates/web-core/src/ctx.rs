//! The per-request context a Rust-handled route takes: clock, domain root
//! account, session, login, and CSRF state. Built only when a handler asks for
//! it, so proxied requests never pay for it.

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_core::cookie::rack_unescape;
use canvas_core::csrf;
use canvas_db::accounts::{self, Account};
use canvas_db::recent_activity::ContextEnrollment;
use chrono::{DateTime, NaiveDateTime, Utc};

use crate::AppState;
use crate::activity::{self, ActivitySlot, PendingActivity};
use crate::auth::{self, Login, Source};
use crate::session::{self, Session};

#[derive(Clone)]
pub struct Ctx {
    pub app: AppState,
    pub clock: Clock,
    /// The path starts with `/api/` (`api_request?`).
    pub api: bool,
    pub domain_root_account: Account,
    pub session: Option<Session>,
    pub session_expire_after: i64,
    pub login: Option<Login>,
    pub csrf: Csrf,
    /// `@context_enrollment` from `ApplicationController#get_context` for
    /// course-context requests (used by `activity::layer` after response).
    pub context_enrollment: Option<ContextEnrollment>,
    /// The request's pending `update_enrollment_last_activity_at`.
    activity: Option<ActivitySlot>,
    /// `X-Canvas-Test-Rcs-Host` (`stub_rcs_config`), only set in test mode.
    pub rcs_host: Option<String>,
    /// `X-Canvas-Test-Host` (`HostUrl.default_host`), only set in test mode.
    pub test_host: Option<String>,
    /// `request.format.html?` ([`crate::page::request_format_html`]):
    /// `get_context` adds its crumbs and sets `@set_badge_counts` only then.
    pub format_html: bool,
    /// A non-XHR GET (or HEAD): the only requests `set_page_view` writes a
    /// page view for when no asset access is logged.
    pub page_view_request: bool,
    /// `native_app?`: a Canvas mobile app's user agent.
    pub native_app: bool,
    /// The request's page view (`page_view::layer`); `None` outside it.
    pub page_view: Option<crate::page_view::Slot>,
    /// Session keys the response writes (`session_sync::layer`).
    pub session_writes: Option<crate::session_sync::UserIdSlot>,
    /// The `unsupported_browser_dismissed` cookie is set.
    pub unsupported_browser_dismissed: bool,
    /// A `k5_observed_user_for_<id>` cookie (the observer picker) is set.
    pub observed_user_cookie: bool,
    /// `k5_observed_user_for_<id>=<val>` cookie pairs joined with `"; "`, when any are sent.
    pub observed_user_cookie_header: Option<String>,
    /// The page handler renders its own strings in the page's locale
    /// (through [`crate::i18n`]), so [`crate::page::Shell`] may load in a
    /// locale other than `en`. Set before the shell loads; any other page
    /// in another locale goes to Rails.
    pub localized: bool,
    /// The session was void ([`CtxError::VoidedSession`]) and the handler
    /// asked for it ([`AllowVoidedSession`]): `login` is `None`, and the
    /// handler starts a fresh session (`destroy_session`).
    pub voided_session: bool,
    /// `request.headers["Accept-Language"]`, for `infer_locale`.
    pub accept_language: Option<String>,
    /// The raw `_normandy_session` cookie, for handlers that rewrite the
    /// whole session ([`crate::routes::auth::session_cookie::SessionHash::from_ctx`]).
    pub session_cookie: Option<String>,
    /// The request's `RequestContext`: the session id `log_session_id` sends.
    pub request_context: Option<crate::request_context::RequestContext>,
}

/// The request's clock. Real outside test mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clock {
    Real,
    /// `X-Canvas-Test-Now`: runs forward from that instant.
    Travel {
        offset: chrono::TimeDelta,
    },
    /// `X-Canvas-Test-Now` with `X-Canvas-Test-Time-Frozen: 1`.
    Frozen(DateTime<Utc>),
}

impl Clock {
    pub fn now(&self) -> DateTime<Utc> {
        match *self {
            Clock::Real => Utc::now(),
            Clock::Travel { offset } => Utc::now() + offset,
            Clock::Frozen(t) => t,
        }
    }

    /// For `timestamp without time zone` columns, which Canvas keeps in UTC.
    pub fn now_naive(&self) -> NaiveDateTime {
        self.now().naive_utc()
    }
}

#[derive(Clone)]
pub struct Csrf {
    /// The unmasked `_csrf_token` cookie, or a fresh token when it is missing or bad.
    pub token: csrf::Raw,
    /// Whether this request must carry a matching token.
    pub checked: bool,
    /// Whether forgery protection is on, so `form_tag` emits a token.
    pub protect: bool,
}

impl Csrf {
    /// `submitted` is the `authenticity_token` param or `X-CSRF-Token` header.
    pub fn accepts(&self, submitted: Option<&str>) -> bool {
        !self.checked || submitted.and_then(csrf::unmask) == Some(self.token)
    }
}

#[derive(Debug)]
pub enum CtxError {
    /// `rescue_action_in_public` for invalid credentials outside the API.
    WebToken(Box<Response>),
    /// A 401 Rails renders as JSON.
    Unauthorized {
        body: serde_json::Value,
        www_authenticate: bool,
    },
    /// Rails would decide this with code the port doesn't have yet.
    Unsupported(&'static str),
    /// `AccessTokenScopeError` from `validate_scopes`: [`Ctx::build`] writes
    /// its `ErrorReport` and answers [`CtxError::Unauthorized`].
    ScopeRefused { user_id: i64 },
    /// `load_user` found the session void (refreshed before the user's
    /// logout or invalidated via single logout).
    VoidedSession,
    Db(canvas_db::Error),
}

/// A request extension for the handlers that port `invalidate_session`
/// (the login pages' `new` actions, `file_session/clear`): [`Ctx::build`]
/// answers a void session with no login and [`Ctx::voided_session`] set.
#[derive(Clone, Copy)]
pub struct AllowVoidedSession;

impl From<canvas_db::Error> for CtxError {
    fn from(e: canvas_db::Error) -> CtxError {
        CtxError::Db(e)
    }
}

impl IntoResponse for CtxError {
    fn into_response(self) -> Response {
        match self {
            CtxError::WebToken(res) => *res,
            CtxError::Unauthorized {
                body,
                www_authenticate,
            } => {
                let mut res = crate::api::Encoding::default().render(StatusCode::UNAUTHORIZED, body);
                if www_authenticate {
                    res.headers_mut().insert(
                        header::WWW_AUTHENTICATE,
                        header::HeaderValue::from_static("Bearer realm=\"canvas-lms\""),
                    );
                }
                res
            }
            CtxError::ScopeRefused { .. } => crate::api::Encoding::default().render(
                StatusCode::UNAUTHORIZED,
                serde_json::json!({ "errors": [{ "message": "Insufficient scopes on access token." }] }),
            ),
            CtxError::Unsupported(what) => {
                (StatusCode::NOT_IMPLEMENTED, format!("not ported: {what}\n")).into_response()
            }
            CtxError::VoidedSession => {
                (StatusCode::NOT_IMPLEMENTED, "not ported: voided session\n").into_response()
            }
            CtxError::Db(e) => {
                tracing::error!("ctx: {e}");
                StatusCode::INTERNAL_SERVER_ERROR.into_response()
            }
        }
    }
}

impl FromRequestParts<AppState> for Ctx {
    type Rejection = CtxError;

    async fn from_request_parts(parts: &mut Parts, app: &AppState) -> Result<Ctx, CtxError> {
        Ctx::build(app, parts).await
    }
}

/// The `X-Canvas-Test-*` headers, read only in test mode.
#[derive(Default)]
struct TestHeaders<'a> {
    pseudonym: Option<i64>,
    forgery: Option<bool>,
    domain_root_account: Option<i64>,
    now: Option<&'a str>,
    frozen: bool,
    rcs_host: Option<&'a str>,
    test_host: Option<&'a str>,
}

impl<'a> TestHeaders<'a> {
    fn read(headers: &'a HeaderMap) -> TestHeaders<'a> {
        let h = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
        TestHeaders {
            pseudonym: h("x-canvas-test-pseudonym").and_then(|v| v.parse().ok()),
            forgery: h("x-canvas-test-forgery").map(|v| v == "1"),
            domain_root_account: h("x-canvas-test-domain-root-account")
                .and_then(|v| v.parse().ok()),
            now: h("x-canvas-test-now"),
            frozen: h("x-canvas-test-time-frozen") == Some("1"),
            rcs_host: h("x-canvas-test-rcs-host"),
            test_host: h("x-canvas-test-host"),
        }
    }

    fn clock(&self) -> Clock {
        let Some(now) = self.now.and_then(|v| DateTime::parse_from_rfc3339(v).ok()) else {
            return Clock::Real;
        };
        let now = now.with_timezone(&Utc);
        if self.frozen {
            Clock::Frozen(now)
        } else {
            Clock::Travel {
                offset: now - Utc::now(),
            }
        }
    }
}

/// The request's clock (the test headers' in test mode), for layers that run
/// before a handler builds its [`Ctx`].
pub fn request_clock(app: &AppState, headers: &HeaderMap) -> Clock {
    if app.test_mode { TestHeaders::read(headers).clock() } else { Clock::Real }
}

/// The clock and `env["canvas.domain_root_account"]` a Rack middleware sees,
/// for handlers that port a middleware: no controller runs, so no login,
/// session or `Account.site_admin` read.
pub async fn middleware_root(app: &AppState, headers: &HeaderMap) -> Result<(Clock, Account), CtxError> {
    let test = if app.test_mode { TestHeaders::read(headers) } else { TestHeaders::default() };
    let clock = test.clock();
    let root = match test.domain_root_account {
        Some(id) => test_domain_root(app, id).await?,
        None => crate::site_admin::default_at(app, clock.now_naive())
            .await
            .map_err(|f| CtxError::Unsupported(f.0))?,
    };
    Ok((clock, root))
}

/// `Account.find(id)` for the test harness's domain root account header. A
/// global id finds a root account on another shard (Switchman), without
/// activating that shard.
async fn test_domain_root(app: &AppState, id: i64) -> Result<Account, CtxError> {
    let shard = canvas_core::id::GlobalId(id).shard();
    let remote = if shard > 0 { app.db.including(&[shard]).await? } else { None };
    let pool = remote.as_ref().unwrap_or(&app.db).default_pool();
    let found = accounts::find(pool, id).await?;
    found.ok_or(CtxError::Unsupported("test domain root account missing"))
}

impl Ctx {
    /// `@current_user`'s id. A web (non-`/api/`) route's login is always the
    /// session's: Rails reads an access token only for `api_request?` (or a
    /// controller's `token_auth_allowed?`, behind a site admin flag), and
    /// [`Ctx::build`] does the same, so a bearer token there is ignored.
    /// The action loads its context without `get_context`, so it never sets
    /// `@context_enrollment` and records no enrollment activity.
    pub fn skip_context_enrollment(&self) {
        if let Some(slot) = &self.activity {
            slot.clear();
        }
    }

    /// A course selected by get_context via a query parameter is
    /// resolved after Ctx::build has inspected the route path.
    pub async fn note_course_activity(&self, course_id: i64) -> Result<(), canvas_db::Error> {
        if let Some(view) = &self.page_view {
            view.default_context("Course", course_id);
        }
        if let (Some(slot), Some(user_id)) = (&self.activity, self.user_id())
            && let Some(enrollment) = canvas_db::recent_activity::find_context_enrollment(
                self.app.db.default_pool(), course_id, user_id,
            ).await?
        {
            slot.set(PendingActivity { enrollment, clock: self.clock });
        }
        Ok(())
    }

    /// Model callbacks from an authenticated service have a domain and
    /// request clock, but no browser session or acting Canvas user.
    pub fn for_service(app: &AppState, clock: Clock, domain_root_account: Account) -> Self {
        Self {
            app: app.clone(),
            clock,
            api: true,
            domain_root_account,
            login: None,
            session: None,
            session_expire_after: 0,
            csrf: Csrf { token: csrf::fresh(random()), checked: false, protect: false },
            context_enrollment: None,
            activity: None,
            rcs_host: None,
            test_host: None,
            format_html: false,
            page_view_request: false,
            native_app: false,
            page_view: None,
            session_writes: None,
            unsupported_browser_dismissed: false,
            observed_user_cookie: false,
            observed_user_cookie_header: None,
            localized: false,
            voided_session: false,
            accept_language: None,
            session_cookie: None,
            request_context: None,
        }
    }

    pub fn user_id(&self) -> Option<i64> {
        self.login.as_ref().map(|l| l.user.id)
    }

    /// `RequestContextGenerator.request_id` (this request's page view id),
    /// the way auditor records store it; "MISSING" outside the page view layer.
    pub fn request_id(&self) -> String {
        self.page_view.as_ref().map(|s| s.request_id()).unwrap_or_else(|| "MISSING".to_string())
    }

    pub async fn build(app: &AppState, parts: &Parts) -> Result<Ctx, CtxError> {
        Ctx::build_with_params(app, parts, None).await
    }

    pub fn build_with_params<'a>(
        app: &'a AppState,
        parts: &'a Parts,
        params: Option<&'a crate::api::Params>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Ctx, CtxError>> + Send + 'a>> {
        Box::pin(Self::load(app, parts, params, None))
    }

    pub(crate) fn build_for_api<'a>(
        app: &'a AppState,
        parts: &'a Parts,
        params: &'a crate::api::Params,
        body: &'a [u8],
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Ctx, CtxError>> + Send + 'a>> {
        Box::pin(Self::load(app, parts, Some(params), Some(body)))
    }

    async fn load(
        app: &AppState,
        parts: &Parts,
        params: Option<&crate::api::Params>,
        body: Option<&[u8]>,
    ) -> Result<Ctx, CtxError> {
        let ctx = Self::build_with_params_inner(app, parts, params, body).await;
        // `load_user` is prepended: refusing the token halts the chain
        // before `set_pre_response_headers` stores the controller and action
        if let Err(CtxError::Unauthorized { .. }) = &ctx
            && let Some(rc) = parts.extensions.get::<crate::request_context::RequestContext>()
        {
            rc.skip_action_meta();
        }
        ctx
    }

    async fn build_with_params_inner(
        app: &AppState,
        parts: &Parts,
        params: Option<&crate::api::Params>,
        body: Option<&[u8]>,
    ) -> Result<Ctx, CtxError> {
        let test = if app.test_mode {
            TestHeaders::read(&parts.headers)
        } else {
            TestHeaders::default()
        };
        let clock = test.clock();
        let api = parts.uri.path().starts_with("/api/");
        let pool = app.db.default_pool();

        let domain_root_account = match test.domain_root_account {
            // `Account.find(id)` in the harness's `default_domain_root_account`
            Some(id) => test_domain_root(app, id).await?,
            None => crate::site_admin::default_at(app, clock.now_naive())
                .await
                .map_err(|f| CtxError::Unsupported(f.0))?,
        };
        // Every Rails action reads `Account.site_admin` before its own
        // before_actions, so a missing Site Admin exists once any request ran.
        if app.test_mode {
            crate::site_admin::account_at(app, clock.now_naive())
                .await
                .map_err(|f| CtxError::Unsupported(f.0))?;
            // `load_account`: `request.host_with_port != HostUrl.context_host`
            // asks `HostUrl.is_file_host?`, which reads `Account.default`
            let default_host = test.test_host.unwrap_or("localhost");
            if host_with_port(parts) != default_host {
                crate::site_admin::default_at(app, clock.now_naive())
                    .await
                    .map_err(|f| CtxError::Unsupported(f.0))?;
            }
        }

        // `load_user` starts with `masked_authenticity_token`, which re-sets
        // the `_csrf_token` cookie on every response, errors included
        let csrf_token = request_csrf_token(parts);

        let raw_session_cookie = cookie(&parts.headers, session::COOKIE);
        let session_expire_after = if raw_session_cookie.is_some() {
            let row = canvas_db::settings::plugin_setting(pool, "sessions").await?;
            session::expire_after_from_plugin(row)
        } else {
            session::expire_after()
        };
        let mut session = raw_session_cookie
            .and_then(|raw| session::read_with_expiry(&app.cookie_key, raw, clock.now().timestamp(), session_expire_after));

        let request = auth::Request {
            api,
            method: parts.method.as_str(),
            path: parts.uri.path(),
            authorization: parts
                .headers
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok()),
            query: parts.uri.query().unwrap_or(""),
            params,
            test_pseudonym: test.pseudonym,
            allow_voided: parts.extensions.get::<AllowVoidedSession>().is_some(),
            rcs_host: test.rcs_host.is_some(),
        };
        let mut voided_session = false;
        let login = auth::load_user(
            app,
            &clock,
            &domain_root_account,
            session.as_ref(),
            &request,
        )
        .await;
        // authlogic's `persist_by_cookie`: with no session login, a
        // remember-me `pseudonym_credentials` cookie logs in and rotates its
        // SessionPersistenceToken
        let login = match login {
            Ok(None)
                if test.pseudonym.is_none()
                    && cookie(&parts.headers, "pseudonym_credentials").is_some_and(|v| !v.is_empty()) =>
            {
                // write-safety: `proxy::forward_parts` hands Rails the established
                // `_normandy_session` cookie (and strips `pseudonym_credentials`)
                // if a downstream handler falls back after token rotation
                persist_by_cookie(app, &clock, &domain_root_account, parts, &mut session, &request).await
            }
            other => other,
        };
        let mut invalid_media_token = false;
        let login = match login {
            Err(CtxError::Unauthorized { .. }) if request.media_token_allowed() => {
                invalid_media_token = true;
                None
            }
            Err(CtxError::ScopeRefused { user_id }) => {
                // `rescue_action_in_public`: a 401 with its `ErrorReport`
                let rcid = crate::api::error_report::request_context_id();
                let who = crate::api::error_report::Who {
                    user_id: Some(user_id),
                    account_id: domain_root_account.id,
                };
                let content_type = parts.headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok());
                let request_parameters = body.and_then(|b| crate::api::error_report::inspect_body(content_type, b));
                let raised = crate::api::error_report::Raised {
                    class: "AuthenticationMethods::AccessTokenScopeError",
                    message: "AuthenticationMethods::AccessTokenScopeError",
                    response_code: 401,
                    meta_headers: "",
                    path_parameters: &[],
                    request_parameters: request_parameters.as_deref().unwrap_or("{}"),
                    json: true,
                };
                let path_params = crate::api::error_report::route_path_parameters(parts);
                let raised = crate::api::error_report::Raised { path_parameters: &path_params.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect::<Vec<_>>(), ..raised };
                // write-safety: the 401 below answers; nothing runs after this write
                let id = crate::api::error_report::log_for(pool, clock.now_naive(), &who, parts, &raised, &rcid).await?;
                return Err(CtxError::Unauthorized {
                    body: serde_json::json!({
                        "errors": [{ "message": "Insufficient scopes on access token." }],
                        "error_report_id": id,
                    }),
                    www_authenticate: false,
                });
            }
            Err(CtxError::VoidedSession) => {
                voided_session = true;
                None
            }
            other => other?,
        };
        // `destroy_session`: the handler starts from an empty session
        if voided_session {
            session = None;
            if !request.allow_voided {
                crate::after_write::note_who(None, domain_root_account.id);
                crate::after_write::note_no_context();
                let mut ctx = Self::for_service(app, clock, domain_root_account);
                ctx.api = api;
                ctx.voided_session = true;
                ctx.test_host = test.test_host.map(str::to_string);
                let res = Box::pin(crate::page::error_pages::invalidate_session(ctx, parts, body.unwrap_or_default())).await;
                return Err(CtxError::WebToken(Box::new(res)));
            }
        }

        let in_app = match &login {
            Some(l) => matches!(l.source, Source::Session),
            None => session.as_ref().is_some_and(|s| s.session_id.is_some()),
        };
        // the test env turns forgery protection off unless the spec turns it on
        let forgery = test.forgery.unwrap_or(!app.test_mode);
        let csrf = Csrf {
            token: csrf_token,
            checked: forgery
                && !matches!(parts.method, Method::GET | Method::HEAD)
                && !(api && !in_app),
            protect: forgery,
        };

        let is_xhr = parts
            .headers
            .get("x-requested-with")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.eq_ignore_ascii_case("XMLHttpRequest"));
        // `load_pseudonym_from_access_token` then `set_pre_response_headers`
        let rc = parts.extensions.get::<crate::request_context::RequestContext>();
        if let Some(rc) = rc {
            if let Some(Login { source: Source::Token(t), .. }) = &login {
                let base = crate::session_sync::global_base(pool).await?;
                let to_gid = |id: i64| if canvas_core::id::GlobalId(id).shard() == 0 { base + id } else { id };
                rc.add_meta("at", to_gid(t.id));
                rc.add_meta("dk", to_gid(t.developer_key_id));
                if let Some(utid) = canvas_db::page_views::unified_tool_id(pool, t.developer_key_id).await? {
                    rc.add_meta("utid", utid);
                }
            }
            rc.store_request_meta(parts.method.as_str(), parts.uri.path());
        }
        // `request.session_options[:id]`: the cookie's, or the fresh one the
        // store makes when the request reads the session (any page, and a
        // logged-in API request; an anonymous API request never does)
        let session_id = session.as_ref().and_then(|s| s.session_id.clone()).or_else(|| {
            (!api || login.is_some()).then(|| {
                let mut b = [0u8; 16];
                let _ = getrandom::fill(&mut b);
                b.iter().map(|x| format!("{x:02x}")).collect::<String>()
            })
        });
        if let (Some(rc), Some(sid)) = (rc, &session_id) {
            rc.load_session_id(sid);
        }
        crate::after_write::note_who(
            login.as_ref().map(|l| l.user.id),
            domain_root_account.id,
        );
        let scoped = crate::shard::for_principals(app, &parts.uri, params, login.as_ref()).await?;
        let app = &scoped;
        let pool = app.db.default_pool();
        // `get_context`'s course
        let context_course =
            activity::resolve_course_id(app, &parts.method, parts.uri.path(), is_xhr, domain_root_account.id).await?;
        // `@context_enrollment`
        let context_enrollment = match (&login, context_course) {
            (Some(l), Some(course_id)) => {
                canvas_db::recent_activity::find_context_enrollment(pool, course_id, l.user.id).await?
            }
            _ => None,
        };
        if let (Some(enrollment), Some(slot)) = (
            context_enrollment.as_ref(),
            parts.extensions.get::<ActivitySlot>(),
        ) {
            slot.set(PendingActivity {
                enrollment: enrollment.clone(),
                clock,
            });
        }

        if let Some(slot) = parts.extensions.get::<crate::session_sync::UserIdSlot>() {
            if let Some(params) = params {
                slot.set_preferences(params);
            } else if let Some(query) = parts.uri.query() {
                slot.set_preferences(&crate::api::Params::from_query(query));
            }
        }
        // `load_user`: `session[:user_id] = @current_user.global_id` runs before
        // masquerading, so the cookie keeps the real user's id while headers
        // report both `@current_user` and `@real_current_user`.
        if let (Some(l), Some(slot)) = (&login, parts.extensions.get::<crate::session_sync::UserIdSlot>()) {
            let base = crate::session_sync::global_base(pool).await?;
            let to_gid = |id: i64| if canvas_core::id::GlobalId(id).shard() == 0 { base + id } else { id };
            let gid = to_gid(l.user.id);
            let real_gid = l.real.as_ref().map(|r| to_gid(r.user.id));
            let session_gid = real_gid.unwrap_or(gid);
            // with no session cookie (a token, or the test pseudonym header)
            // the write starts a new session, which the store commits
            let store = (raw_session_cookie.is_none()
                || (matches!(l.source, Source::Session)
                    && session.as_ref().is_some_and(|s| s.user_id.as_deref() != Some(session_gid.to_string().as_str()))))
            .then_some(session_gid);
            slot.set(store, gid, real_gid);
        }

        // `set_page_view` reads the user `load_user` found
        if let (Some(l), Some(slot)) = (&login, parts.extensions.get::<crate::page_view::Slot>()) {
            let base = crate::session_sync::global_base(pool).await?;
            let global_user_id = if canvas_core::id::GlobalId(l.user.id).shard() == 0 {
                base + l.user.id
            } else {
                l.user.id
            };
            slot.set_user(crate::page_view::User {
                config: canvas_db::page_views::config(pool).await?,
                user_id: l.user.id,
                global_user_id,
                real_user_id: l.real.as_ref().map(|r| r.user.id),
                account_id: domain_root_account.id,
                developer_key_id: match &l.source {
                    Source::Token(t) => Some(t.developer_key_id),
                    Source::Session | Source::InstAccess | Source::ServicesJwt => None,
                },
                session_id: session_id.clone().unwrap_or_default(),
                api,
                clock,
                created_at: clock.now(),
            });
        }
        if let (Some(course_id), Some(slot)) = (context_course, parts.extensions.get::<crate::page_view::Slot>()) {
            slot.default_context("Course", course_id);
        }

        let activity = parts.extensions.get::<ActivitySlot>().cloned();
        let ctx = Ctx {
            activity,
            app: app.clone(),
            clock,
            api,
            domain_root_account,
            session,
            session_expire_after,
            login,
            csrf,
            context_enrollment,
            rcs_host: test.rcs_host.map(str::to_string),
            test_host: test.test_host.map(str::to_string),
            format_html: crate::page::request_format_html(parts),
            page_view_request: matches!(parts.method, Method::GET | Method::HEAD) && !is_xhr,
            page_view: parts.extensions.get::<crate::page_view::Slot>().cloned(),
            session_writes: parts.extensions.get::<crate::session_sync::UserIdSlot>().cloned(),
            unsupported_browser_dismissed: cookie(&parts.headers, "unsupported_browser_dismissed").is_some_and(|v| !v.is_empty()),
            observed_user_cookie: parts
                .headers
                .get_all(header::COOKIE)
                .iter()
                .filter_map(|v| v.to_str().ok())
                .flat_map(|v| v.split(';'))
                .any(|pair| pair.trim().starts_with("k5_observed_user_for_")),
            observed_user_cookie_header: {
                let pairs: Vec<&str> = parts
                    .headers
                    .get_all(header::COOKIE)
                    .iter()
                    .filter_map(|v| v.to_str().ok())
                    .flat_map(|v| v.split(';'))
                    .map(str::trim)
                    .filter(|pair| pair.starts_with("k5_observed_user_for_"))
                    .collect();
                (!pairs.is_empty()).then(|| pairs.join("; "))
            },
            native_app: parts
                .headers
                .get(axum::http::header::USER_AGENT)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|ua| {
                    let ua = ua.to_ascii_lowercase();
                    ["iosteacher", "iosparent", "icanvas", "candroid", "androidparent", "androidteacher"]
                        .iter()
                        .any(|a| ua.contains(a))
                }),
            localized: false,
            voided_session,
            accept_language: parts.headers.get(header::ACCEPT_LANGUAGE).and_then(|v| v.to_str().ok()).map(str::to_string),
            session_cookie: raw_session_cookie.map(str::to_string),
            request_context: rc.cloned(),
        };
        if invalid_media_token {
            let mut req = crate::page::Req::from_parts(ctx, parts);
            // write-safety: terminal 401 with no report, never dispatches the action
            let res = crate::page::error_pages::render_unreported(
                &mut req, None, &parts.headers, Default::default(), StatusCode::UNAUTHORIZED,
            ).await.map_err(|f| CtxError::Unsupported(f.0))?;
            return Err(CtxError::WebToken(Box::new(res)));
        }
        Ok(ctx)
    }
}

/// `PseudonymSession#persist_by_cookie`: validates the one-time
/// `pseudonym_credentials` cookie (`<token_id>::<persistence_token>::<uuid>`),
/// deletes the used `SessionPersistenceToken`, updates magic login columns,
/// mints a replacement token and records it in `UserIdSlot` so `session_sync`
/// (or `proxy::forward_parts` on a fallback) persists the session and cookie.
// write-safety: `proxy::forward_parts` forwards the established `_normandy_session`
// and strips the consumed `pseudonym_credentials` cookie on any downstream fallback
async fn persist_by_cookie(
    app: &crate::App,
    clock: &Clock,
    root: &Account,
    parts: &Parts,
    session: &mut Option<Session>,
    request: &auth::Request<'_>,
) -> Result<Option<Login>, CtxError> {
    let pool = app.db.default_pool();
    let slot = parts.extensions.get::<crate::session_sync::UserIdSlot>();
    // If an earlier `Ctx::build` in this same request already rotated the
    // remember-me token, reuse its result without rotating a second time.
    if let Some(rem) = slot.and_then(|s| s.remember_snapshot()) {
        let Some(ps) = canvas_db::pseudonyms::find(pool, rem.pseudonym_id).await? else {
            return Ok(None);
        };
        let Some(user) = canvas_db::users::find(pool, ps.user_id).await? else {
            return Ok(None);
        };
        apply_remember_to_session(session, ps.id, &rem.persistence_token, clock.now().timestamp());
        let login = Some(Login {
            user,
            pseudonym: Some(ps),
            source: Source::Session,
            real: None,
        });
        return auth::finish_session_login(app, clock, root, session.as_ref(), request, login).await;
    }
    let Some(raw) = cookie(&parts.headers, "pseudonym_credentials").and_then(rack_unescape) else {
        return Ok(None);
    };
    let mut split = raw.split("::");
    let (Some(tid_str), Some(pt), Some(uuid)) = (split.next(), split.next(), split.next()) else {
        return Ok(None);
    };
    if tid_str.is_empty() || pt.is_empty() || uuid.is_empty() {
        return Ok(None);
    }
    let Ok(token_id) = tid_str.parse::<i64>() else {
        return Ok(None);
    };
    let Some(row) = canvas_db::auth_remember::find_token_with_pseudonym(pool, token_id).await? else {
        return Ok(None);
    };
    if row.persistence_token != pt
        || !bcrypt::verify(format!("{}{}", row.token_salt, uuid), &row.crypted_token).unwrap_or(false)
    {
        return Ok(None);
    }
    // `token.use!`: always consume a valid token, even if the pseudonym is no longer active
    canvas_db::auth_remember::delete_session_persistence_token(pool, row.id).await?;
    if row.workflow_state != "active" {
        return Ok(None);
    }
    let peer = parts
        .extensions
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|c| c.0.ip());
    let remote_ip = crate::remote_ip::remote_ip(&parts.headers, peer).map(|ip| ip.to_string());
    let now_dt = clock.now();
    let now = now_dt.naive_utc();
    let update_lra = row
        .last_request_at
        .is_none_or(|t| now.signed_duration_since(t) >= chrono::Duration::minutes(10));
    canvas_db::auth_remember::record_remember_me_login(
        pool,
        row.pseudonym_id,
        row.current_login_at,
        row.current_login_ip.as_deref(),
        remote_ip.as_deref(),
        update_lra,
        now,
    )
    .await?;
    let salt = crate::routes::auth::crypto::random_hex(8);
    let token = crate::routes::auth::crypto::random_hex(32);
    let crypted = bcrypt::hash_with_result(format!("{salt}{token}"), 10)
        .map_err(|_| CtxError::Unsupported("bcrypt hash"))?
        .format_for_version(bcrypt::Version::TwoA);
    let new_token_id =
        canvas_db::auth_remember::insert_session_persistence_token(pool, row.pseudonym_id, &crypted, &salt, now)
            .await?;
    let is_https = parts
        .headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|p| p.eq_ignore_ascii_case("https"));
    let set_cookie = is_https.then(|| {
        let value = format!("{new_token_id}::{}::{token}", row.persistence_token);
        let expires = (now_dt + chrono::Duration::weeks(2)).format("%a, %d %b %Y %H:%M:%S GMT");
        let enc: String = form_urlencoded::byte_serialize(value.as_bytes()).collect();
        format!("pseudonym_credentials={enc}; path=/; expires={expires}; secure; httponly")
    });
    if let Some(slot) = slot {
        slot.set_remember(crate::session_sync::RememberSession {
            persistence_token: row.persistence_token.clone(),
            pseudonym_id: row.pseudonym_id,
            new_token_id,
            set_cookie,
        });
    }
    apply_remember_to_session(session, row.pseudonym_id, &row.persistence_token, now_dt.timestamp());
    let Some(ps) = canvas_db::pseudonyms::find(pool, row.pseudonym_id).await? else {
        return Ok(None);
    };
    let Some(user) = canvas_db::users::find(pool, ps.user_id).await? else {
        return Ok(None);
    };
    let login = Some(Login {
        user,
        pseudonym: Some(ps),
        source: Source::Session,
        real: None,
    });
    auth::finish_session_login(app, clock, root, session.as_ref(), request, login).await
}

fn apply_remember_to_session(
    session: &mut Option<Session>,
    pseudonym_id: i64,
    persistence_token: &str,
    refreshed_at: i64,
) {
    let creds = Some((canvas_core::id::GlobalId(pseudonym_id), persistence_token.to_string()));
    match session {
        Some(s) => {
            s.credentials = creds;
            s.used_remember_me_token = true;
        }
        None => {
            *session = Some(Session {
                refreshed_at,
                credentials: creds,
                used_remember_me_token: true,
                ..Session::default()
            });
        }
    }
}

/// The raw (still Rack-escaped) value of the first cookie named `name`.
fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|pair| {
            let (k, v) = pair.trim().split_once('=')?;
            (k == name).then_some(v)
        })
}

/// The request's unmasked CSRF token, recorded for the response's
/// `_csrf_token` cookie: the cookie's, or a fresh one.
pub fn request_csrf_token(parts: &Parts) -> csrf::Raw {
    let token = cookie(&parts.headers, "_csrf_token")
        .and_then(rack_unescape)
        .and_then(|c| csrf::unmask(&c))
        .unwrap_or_else(|| csrf::fresh(random()));
    match parts.extensions.get::<crate::session_sync::UserIdSlot>() {
        Some(slot) => slot.csrf_token(token),
        None => token,
    }
}

fn random() -> [u8; csrf::TOKEN_LEN] {
    let mut b = [0; csrf::TOKEN_LEN];
    getrandom::fill(&mut b).expect("OS randomness");
    b
}

/// `request.host_with_port`: the Host header without the scheme's default port.
pub fn host_with_port(parts: &Parts) -> &str {
    let host = parts.headers.get(axum::http::header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
    let https = parts.headers.get("x-forwarded-proto").and_then(|v| v.to_str().ok()) == Some("https");
    let default_port = if https { ":443" } else { ":80" };
    host.strip_suffix(default_port).unwrap_or(host)
}

pub fn random_alnum(len: usize) -> String {
    const CHARS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut bytes = vec![0u8; len];
    getrandom::fill(&mut bytes).expect("OS randomness");
    bytes
        .into_iter()
        .map(|b| CHARS[(b as usize) % CHARS.len()] as char)
        .collect()
}
