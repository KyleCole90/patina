//! HTML pages: Canvas's application layout (`layouts/application.html.erb`,
//! `_head`, `_foot`, `shared/_new_nav_header`) and the global `ENV`
//! (`ApplicationController#js_env`), rendered around what one action
//! supplies in a [`Page`].
//!
//! A page handler runs through [`serve`]. It loads the [`Shell`], builds its
//! `Page`, and returns [`render`]'s response. Anything either can't render
//! exactly as Rails would is a [`Fallback`], and Rails answers instead.

pub mod assets;
pub mod brand;
pub mod context;
mod env;
pub mod env_helpers;
pub mod error_pages;
pub mod feed_problem;
pub(crate) mod layout;
pub(crate) mod locale;
pub mod nav;
pub mod csp;
pub mod rce;
pub mod services_jwt;
mod shell;
pub mod wiki_env;
pub mod will_paginate;

use std::future::Future;

use axum::extract::Request;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value};

pub use context::{AccountShell, CourseShell, GroupShell, LoadOpts, sis_grade_export_enabled};
pub use env::stringify_ids;
pub use nav::{Crumb, Tab};
pub use shell::{Owner, Shell};
pub(crate) use shell::resolve_brand_account;
pub(crate) use shell::{english_only, root_service_enabled};

use crate::api::{Fallback, Params};
use crate::ctx::{Ctx, CtxError};
use crate::{AppState, proxy};

/// What a page handler gets: the request context plus the request facts the
/// layout prints (host, path, the test-mode host headers).
pub struct Req {
    pub ctx: Ctx,
    pub params: Params,
    /// `request.host_with_port`.
    pub host: String,
    /// `request.scheme`.
    pub scheme: String,
    pub path: String,
    /// `request.fullpath`.
    pub fullpath: String,
    pub accept_language: Option<String>,
    pub user_agent: Option<String>,
    /// `X-Canvas-Test-Host`: `HostUrl.default_host` and `file_host`.
    pub test_host: Option<String>,
    /// `X-Canvas-Test-Cdn-Host`: `HostUrl.cdn_host`.
    pub cdn_host: Option<String>,
    /// `request.format.html?` (or `*/*`). An XHR whose Accept list starts
    /// with JSON is JSON: `js_env` stays empty and the layout skips what
    /// reads it.
    pub html_format: bool,
}

impl Req {
    fn new(ctx: Ctx, parts: &Parts) -> Req {
        let h = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
        let test = ctx.app.test_mode;
        Req {
            params: Params::from_query(parts.uri.query().unwrap_or("")),
            host: h("host").unwrap_or_else(|| "localhost".into()),
            scheme: h("x-forwarded-proto").unwrap_or_else(|| "http".into()),
            path: parts.uri.path().to_string(),
            fullpath: match parts.uri.query() {
                Some(q) if !q.is_empty() => format!("{}?{q}", parts.uri.path()),
                _ => parts.uri.path().to_string(),
            },
            accept_language: h("accept-language"),
            user_agent: h("user-agent"),
            test_host: h("x-canvas-test-host").filter(|_| test),
            cdn_host: h("x-canvas-test-cdn-host").filter(|_| test),
            html_format: format_of(parts) != Format::Other,
            ctx,
        }
    }

    /// [`serve`]'s request for a handler that runs its own filters first.
    pub(crate) fn from_parts(ctx: Ctx, parts: &Parts) -> Req {
        Req::new(ctx, parts)
    }

    pub fn base_url(&self) -> String {
        format!("{}://{}", self.scheme, self.host)
    }
}

/// What one action adds to the layout.
#[derive(Default)]
pub struct Page {
    /// `@page_title` or `provide :page_title`; the layout defaults it.
    pub title: Option<String>,
    /// `provide :page_title` when `@page_title` is set too: the mobile
    /// header shows it, the `<title>` shows `@page_title`. `None` uses `title`.
    pub header_title: Option<String>,
    /// `provide :meta_description` (`<meta name="description">` in `_head`).
    pub meta_description: Option<String>,
    /// `@allow_robot_indexing` omits the default noindex tag in `_head`.
    pub allow_robot_indexing: bool,
    /// `@include_recaptcha` loads the localized registration script.
    pub include_recaptcha: bool,
    /// `add_meta_tag`'s tags, HTML (`include_custom_meta_tags` in `_head`).
    pub meta_tags: String,
    /// The action's `js_bundle` calls, in order.
    pub js_bundles: Vec<&'static str>,
    /// The action's `deferred_js_bundle` calls, in order (`window.deferredBundles`).
    pub deferred_js_bundles: Vec<&'static str>,
    /// The action's `css_bundle` calls, in order.
    pub css_bundles: Vec<&'static str>,
    /// The action's `js_env` keys, after the base keys.
    pub env: Map<String, Value>,
    /// A before_action initialized js_env before get_feed_context changed the viewer.
    pub initial_env_shell: Option<Box<Shell>>,
    /// Extra entries merged into `ENV.FEATURES` before `new_math_equation_handling`.
    pub extra_features: Vec<(&'static str, Value)>,
    /// FEATURES added by an action after the course before_action ran.
    pub action_features: Vec<(&'static str, Value)>,
    /// `use_new_math_equation_handling?` is false (`quizzes#edit`, the
    /// `question_banks` and `eportfolio_entries` controllers).
    pub legacy_math: bool,
    /// A user as `@context` (no [`ContextEnv`]): its `current_context`, and
    /// `@context.feature_enabled?` false for the context flags.
    pub user_current_context: Option<Value>,
    /// `FEATURES.canvas_k6_theme` and `lti_asset_processor_course` for a
    /// user or account `@context` without a [`ContextEnv`].
    pub context_features: Option<[bool; 2]>,
    /// Extra classes added via `add_body_class` in the view (before layout classes).
    pub body_classes: Vec<&'static str>,
    /// `provide :keyboard_navigation, ...`.
    pub keyboard_navigation: Option<String>,
    /// `add_crumb` calls after the home crumb.
    pub crumbs: Vec<Crumb>,
    /// Optional `id` attribute for each entry in `crumbs` (e.g. `crumb_account_42`).
    pub crumb_ids: Vec<Option<String>>,
    /// The left side's section tabs; `None` renders no left side.
    pub tabs: Option<Vec<Tab>>,
    /// Course enrollment term subtitle above `#section-tabs` when not the default term.
    pub term_subtitle: Option<String>,
    /// `set_active_tab`: a fixed tab name, or a tool's asset string.
    pub active_tab: Option<std::borrow::Cow<'static, str>>,
    /// `@context.asset_string`, for the body class.
    pub context_asset: Option<String>,
    /// The action set `@context` before its first `js_env` call, so
    /// `ENV.context_asset_string` names it too.
    pub context_in_env: bool,
    /// The view's HTML (`yield`).
    pub content: String,
    /// `provide :right_side`.
    pub right_side: Option<String>,
    /// `provide :left_side`: HTML in place of the section tabs (eportfolios).
    /// Shows the left side, without the `list-view` class.
    pub left_side: Option<String>,
    /// `provide :wizard_box`, rendered in `#wizard_box` after the footer.
    pub wizard_box: Option<String>,
    /// `<script>` tags emitted by `prefetch_xhr` in `<head>`.
    pub prefetches: String,
    /// `@show_footer`.
    pub show_footer: bool,
    /// The course or account `@context`, set by [`CourseShell::page`] or
    /// [`AccountShell::page`].
    pub context: Option<env::ContextEnv>,
    /// The action calls `page_has_instui_topnav`: with `instui_nav` on, the
    /// crumbs move into `ENV.breadcrumbs` and a React top nav.
    pub instui_topnav: bool,
    /// Extra `<head>` HTML from `content_for_head` (e.g. Atom feed link).
    pub head_extra: String,
    /// The bare layout's `yield :head`, just before the CSS bundles
    /// (`provide :head, include_common_stylesheets`).
    pub head_before_css: String,
    /// `@padless`: adds `padless-content` to `<body>` after `with-right-side`.
    pub padless: bool,
    /// `INST.editorButtons`, set by [`CourseShell::page`] / [`AccountShell::page`]
    /// or directly by a handler.
    pub editor_buttons: Vec<Value>,
    /// `show_student_view_button?`: when `Some(href)` (e.g. `/courses/:id/student_view/1`),
    /// renders the mobile and desktop "View as Student" buttons.
    pub student_view_button: Option<String>,
    /// `@collapse_course_menu`: starts with the course nav collapsed (omits
    /// `course-menu-expanded`, hides `#left-side`, switches toggle label to "Show ...").
    pub collapse_course_menu: bool,
    /// `flash.now[key] = message`: shown in `ENV.notices` for this response only.
    pub flash_now: Vec<(&'static str, String)>,
    /// Structured flash contents (including HTML and timeout) prepared by the controller.
    pub notices: Option<Vec<Value>>,
    /// `flash[key] = nil`: keys of the session's flash this response doesn't show.
    pub flash_cleared: Vec<&'static str>,
    /// The action is one of `show_immersive_reader?`'s pages (`assignments#show`,
    /// `assignments#syllabus`, ...): the layout adds `#immersive_reader_mount_point`
    /// when the root account or user turned immersive reader on.
    pub immersive_reader_page: bool,
    /// `@context.root_account`'s `immersive_reader_wiki_pages` when the
    /// context's root account isn't the domain's (`None`: the shell's root).
    pub immersive_reader_context_root: Option<bool>,
    /// The action's first `js_env` call is in its view: the view copied a nil
    /// `@js_env`, so `_head` omits its cookie consent script and `_foot` its
    /// `Object.assign(ENV, ...)`.
    pub js_env_from_view: bool,
    /// `render_rescue_action` sets `request.format = :html` before rendering,
    /// even when the incoming request was non-HTML.
    pub force_html_format: bool,
    /// The template clears `@content_for_*` (`404_message`, `500_message`,
    /// `AUT_message`), dropping `<link rel="preload">` for the locale JSON
    /// while keeping the controller's `js_env` and cookie consent script.
    pub skip_translation_preload: bool,
    /// How many leading `crumbs` `get_context` added, which it adds only for
    /// an HTML request.
    pub context_crumbs: usize,
    /// `ENV.csp` when CSP is enforced (see [`csp::course_policy`]).
    pub csp: Option<csp::Policy>,
    /// `@headers = false`: omits global nav (`nav_header.html`), `navigation_header`
    /// JS bundle, and `.ic-Layout-watermark`, and adds `no-headers` to `<body>`.
    pub no_headers: bool,
    /// `@outer_frame = true`: keeps `#fixed_bottom` (masquerade / student view bar)
    /// visible even when `no_headers` is true (e.g. SpeedGrader).
    pub outer_frame: bool,
    /// `remote_env(...)`: printed as `REMOTES = ...;` in `<head>` (defaults to `{}`).
    pub remotes: Option<Value>,
    /// K-5 subject course subpage header: replaces `#breadcrumbs` with
    /// `#back_to_subject` and `.k5-heading-course-name`.
    pub k5_subject_header: Option<(i64, String)>,
    /// Horizon course subpage header (`horizon_back_to_units_enabled?`): replaces
    /// `#breadcrumbs` with `#back_to_units` and `.horizon-heading-course-name`.
    pub horizon_header: Option<(i64, String)>,
    /// `layout: "borderless_lti"`: renders `layouts/borderless_lti.html.erb`
    /// (`_head`, `yield`, `_foot` — no `<body>` or `#application` chrome).
    pub borderless_lti: bool,
    /// `render template: "lti/in_rce_launch", layout: false`: renders
    /// `in_rce_lti.html` (`_head`, `<body>`, launch iframe, `_foot`, forwarding script).
    pub in_rce_lti: bool,
    /// Extra `frame-ancestors` entries added via `set_extra_csp_frame_ancestor!`.
    pub extra_frame_ancestors: Vec<String>,
    /// `active_path?` is false for every global nav link: the
    /// `external_tools` controller with an account `@context`.
    pub account_external_tool: bool,
    /// `layout: "mobile_embed"`: renders `layouts/mobile_embed.html.erb`
    /// (`_head`, notices, minimal `<body>` with `#content`, `_foot`).
    pub mobile_embed: bool,
    /// `ENV` keys whose values skip `stringify_ids` (`ENV.ALERTS`); a dotted key names a
    /// nested value (`DISCUSSION_TOPIC.ATTRIBUTES.ungraded_discussion_overrides`).
    pub raw_env_keys: Vec<&'static str>,
    /// [`Page::raw_env_keys`] built at runtime (`MODULE_FILE_DETAILS.<tag id>.x`).
    pub raw_env_paths: Vec<String>,
    /// `layout: "layouts/bare"`: `_head`, `<body class="bare-layout">`, the
    /// content, `_foot`.
    pub bare: bool,
    /// A `layout: false` view that renders `_head`, its own `<body>` start
    /// tag and `_foot` (`file_previews/media_preview`): with [`Page::bare`],
    /// this tag replaces the bare layout's `<body>`, and the layout's
    /// `react-router-portals` div is left out.
    pub bare_body: Option<String>,
}

/// Runs a page handler. A [`Fallback`] from it, or a context the port can't
/// build, sends the original request to Rails.
pub async fn serve<F, Fut>(app: AppState, req: Request, handler: F) -> Response
where
    F: FnOnce(Req) -> Fut,
    Fut: Future<Output = Result<Response, Fallback>>,
{
    let (parts, body) = req.into_parts();
    serve_parts(app, parts, body, None, false, handler).await
}

/// [`serve`] for an action that skips `verify_authenticity_token`: a POST
/// with a form body (or none) runs the handler with the body's params.
pub async fn serve_csrf_exempt<F, Fut>(app: AppState, req: Request, handler: F) -> Response
where
    F: FnOnce(Req) -> Fut,
    Fut: Future<Output = Result<Response, Fallback>>,
{
    let (parts, body) = req.into_parts();
    if !matches!(parts.method, axum::http::Method::POST | axum::http::Method::PUT | axum::http::Method::PATCH) {
        return serve_parts(app, parts, body, None, false, handler).await;
    }
    let Ok(bytes) = axum::body::to_bytes(body, 1 << 20).await else {
        return axum::http::StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let content_type = parts.headers.get(axum::http::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
    if !bytes.is_empty() && !content_type.starts_with("application/x-www-form-urlencoded") {
        return proxy::forward_parts(&app, parts, axum::body::Body::from(bytes), "non-form request body").await;
    }
    let form = bytes.clone();
    serve_parts(app, parts, axum::body::Body::from(bytes), Some(form), false, handler).await
}

/// [`serve_csrf_exempt`] for an error page `rescue_action_in_public`
/// renders whatever the request's format (`formats: [:html]`).
pub async fn serve_error_page<F, Fut>(app: AppState, parts: Parts, body: axum::body::Bytes, handler: F) -> Response
where
    F: FnOnce(Req) -> Fut,
    Fut: Future<Output = Result<Response, Fallback>>,
{
    let content_type = parts.headers.get(axum::http::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
    let form = (!body.is_empty() && content_type.starts_with("application/x-www-form-urlencoded")).then(|| body.clone());
    serve_parts(app, parts, axum::body::Body::from(body), form.or(Some(axum::body::Bytes::new())), true, handler).await
}

/// [`serve_error_page`] for an exception raised inside an action that
/// skips `check_pending_otp` (`Login::OtpController`).
pub async fn serve_exception_page<F, Fut>(app: AppState, parts: Parts, body: axum::body::Bytes, handler: F) -> Response
where
    F: FnOnce(Req) -> Fut,
    Fut: Future<Output = Result<Response, Fallback>>,
{
    // the 500 page renders the same layout: a template error there answers
    // the plain 500 instead of raising the page again
    let handler = move |req| async move {
        handler(req).await.map_err(|f| if f.0 == Fallback::TEMPLATE_ERROR.0 { Fallback::AFTER_WRITE } else { f })
    };
    serve_parts(app, parts, axum::body::Body::from(body), Some(axum::body::Bytes::new()), true, handler).await
}

async fn serve_parts<F, Fut>(
    app: AppState,
    parts: Parts,
    body: axum::body::Body,
    form: Option<axum::body::Bytes>,
    any_format: bool,
    handler: F,
) -> Response
where
    F: FnOnce(Req) -> Fut,
    Fut: Future<Output = Result<Response, Fallback>>,
{
    let outcome = match Ctx::build(&app, &parts).await {
        Ok(ctx) if pending_otp_halts(&ctx, &parts, any_format) => {
            return match crate::routes::auth::otp::pending_otp(&ctx, &parts).await {
                Ok(res) => res,
                Err(Fallback(why)) => proxy::forward_parts(&app, parts, body, why).await,
            };
        }
        Ok(ctx) => before_actions(&ctx, &parts, form.is_some(), any_format).map(|()| {
            let mut r = Req::new(ctx, &parts);
            if let Some(form) = &form {
                r.params = std::mem::replace(&mut r.params, Params::from_query("")).with_form(form);
            }
            if let Some(slot) = &r.ctx.page_view {
                slot.note_interaction(r.params.get("page_view_token"), r.params.get("interaction_seconds"));
            }
            r
        }),
        Err(CtxError::Unsupported(what)) => Err(Fallback(what)),
        Err(e) => return e.into_response(),
    };
    let flash_now = match &outcome {
        Ok(r) if r.ctx.session.as_ref().is_some_and(|s| s.flash.is_some()) => Some(r.ctx.clock.now().timestamp()),
        _ => None,
    };
    let outcome = match outcome {
        // `require_reacceptance_of_terms` runs before the action's own filters
        Ok(r) if r.ctx.session.as_ref().is_some_and(|s| s.require_terms) => crate::session::terms_required(r).await,
        // `initiate_session_from_token` runs next
        Ok(r) if r.params.get("session_token").is_some() => {
            let raw = parts
                .headers
                .get_all(axum::http::header::COOKIE)
                .iter()
                .filter_map(|v| v.to_str().ok())
                .flat_map(|v| v.split(';'))
                .find_map(|pair| pair.trim().strip_prefix(&format!("{}=", crate::session::COOKIE)).map(str::to_string));
            match crate::session::initiate_session_from_token(&r, raw.as_deref()).await {
                Ok(Some(res)) => Ok(res),
                Ok(None) => handler(r).await,
                Err(f) => Err(f),
            }
        }
        Ok(r) => handler(r).await,
        Err(f) => Err(f),
    };
    let outcome = match (outcome, flash_now) {
        (Ok(res), Some(now)) => sweep_flash(&app, &parts, res, now),
        (other, _) => other,
    };
    match outcome {
        Ok(res) => res,
        // `InvalidAuthenticityToken` from the handler's own check: the `AUT` answer
        Err(Fallback("CSRF token")) => match axum::body::to_bytes(body, 1 << 20).await {
            Ok(bytes) => Box::pin(crate::page::error_pages::invalid_authenticity(app, parts, bytes)).await,
            Err(_) => axum::http::StatusCode::PAYLOAD_TOO_LARGE.into_response(),
        },
        Err(Fallback(why)) => proxy::forward_parts(&app, parts, body, why).await,
    }
}

/// `after_action :set_response_headers`' CSP on responses that skip the
/// layout (redirects, `layout: false` pages): `frame-ancestors` for the
/// default host.
pub(crate) fn frame_ancestors(mut res: Response, default_host: &str) -> Response {
    if let Ok(v) = axum::http::HeaderValue::from_str(&format!("frame-ancestors 'self' {default_host};")) {
        res.headers_mut().insert("content-security-policy", v);
    }
    res
}

/// Response extension indicating the handler already rewrote `_normandy_session`
/// (sweeping or replacing `flash`), so [`sweep_flash`] should not run again.
#[derive(Clone, Copy)]
pub(crate) struct FlashSwept;

/// The flash Rails loads is discarded when the request ends: the response
/// rewrites the session without it. A handler that wrote the session itself
/// goes to Rails instead (no `flash.keep` or second cookie), unless it marks
/// the response with [`FlashSwept`].
fn sweep_flash(app: &AppState, parts: &Parts, mut res: Response, now: i64) -> Result<Response, Fallback> {
    if res.extensions().get::<FlashSwept>().is_some() {
        return Ok(res);
    }
    use axum::http::header::SET_COOKIE;
    let prefix = format!("{}=", crate::session::COOKIE);
    if res.headers().get_all(SET_COOKIE).iter().any(|v| v.to_str().is_ok_and(|c| c.starts_with(&prefix))) {
        return Err(Fallback("flash with a session write"));
    }
    // Canvas's `redirect_to` runs `flash.keep`: the stored flash stays as is
    if res.status().is_redirection() {
        return Ok(res);
    }
    let key = &app.cookie_key;
    let raw = parts
        .headers
        .get_all(axum::http::header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|pair| pair.trim().strip_prefix(prefix.as_str()))
        .ok_or(Fallback("flash session reread"))?;
    // the keys the request wrote go in the same cookie
    let writes = parts.extensions.get::<crate::session_sync::UserIdSlot>();
    let cookie = crate::session::rewritten(key, raw, now, |entries| {
        entries.retain(|(k, _)| !matches!(k, canvas_core::marshal::Value::Str(s) if s.bytes == b"flash"));
        if let Some(w) = writes {
            w.apply(entries);
        }
        true
    })
    .ok_or(Fallback("flash session reread"))?;
    res.headers_mut().append(SET_COOKIE, axum::http::HeaderValue::from_str(&cookie).map_err(|_| Fallback("flash cookie"))?);
    Ok(res)
}

/// `check_pending_otp` answers a GET before the action (an exception page
/// skips it); other methods stop at [`before_actions`].
fn pending_otp_halts(ctx: &Ctx, parts: &Parts, any_format: bool) -> bool {
    ctx.session.as_ref().is_some_and(|s| s.pending_otp) && !any_format && parts.method == axum::http::Method::GET
}

/// `ApplicationController` filters an HTML GET can trip that the port
/// doesn't run.
fn before_actions(ctx: &Ctx, parts: &Parts, csrf_exempt_post: bool, any_format: bool) -> Result<(), Fallback> {
    if parts.method != axum::http::Method::GET && !csrf_exempt_post {
        return Err(Fallback("page method"));
    }
    // an exception page's action ran (it skips `check_pending_otp` or the
    // exception came first)
    if ctx.session.as_ref().is_some_and(|s| s.pending_otp) && !(any_format && parts.method == axum::http::Method::GET) {
        return Err(Fallback("check_pending_otp"));
    }

    // a JSON or JS request to a page action renders something else, except
    // where the action has no `respond_to`
    let format = format_of(parts);
    if any_format || answers_json_itself(parts.uri.path()) {
        return Ok(());
    }
    if parts.uri.path().ends_with(".json")
        || (format == Format::Other
            && !(format_of_xhr_json(parts) && renders_html_for_any_format(parts.uri.path()))
            && !handles_any_format(parts.uri.path()))
    {
        return Err(Fallback("non-HTML format"));
    }
    Ok(())
}

#[derive(PartialEq)]
enum Format {
    Html,
    Other,
}

/// `request.format` as `ActionDispatch::Http::MimeNegotiation` picks it:
/// a browser-like Accept (`..., */*`) counts only on an XHR.
/// `_set_vary_header` on a render: `Vary: Accept` when the format came
/// from the Accept header (`should_apply_vary_header?`). API routes default
/// `:format` to json and a path extension sets it.
pub(crate) fn vary_accept(parts: &Parts, res: &mut Response) {
    let path = parts.uri.path();
    let format_param = path.starts_with("/api/") || path.rsplit('/').next().is_some_and(|seg| seg.contains('.'));
    let h = |n: &str| parts.headers.get(n).and_then(|v| v.to_str().ok()).unwrap_or("");
    let accept = h("accept");
    let xhr = h("x-requested-with").eq_ignore_ascii_case("xmlhttprequest");
    // `BROWSER_LIKE_ACCEPTS`: `*/*` next to another type
    let browser_like = accept.split(',').count() > 1 && accept.split(',').any(|t| t.trim().starts_with("*/*"));
    let valid = !accept.is_empty() && (xhr || !browser_like);
    if !format_param && valid && !res.headers().contains_key(axum::http::header::VARY) {
        res.headers_mut().insert(axum::http::header::VARY, axum::http::HeaderValue::from_static("Accept"));
    }
}

/// `respond_to` picks `format.html`.
pub(crate) fn html_format(parts: &Parts) -> bool {
    matches!(format_of(parts), Format::Html)
}

fn format_of(parts: &Parts) -> Format {
    let accept = parts.headers.get("accept").and_then(|v| v.to_str().ok()).unwrap_or("*/*");
    let xhr = parts.headers.get("x-requested-with").and_then(|v| v.to_str().ok()) == Some("XMLHttpRequest");
    let browser_like = accept.contains(",") && accept.split(',').any(|t| t.trim().starts_with("*/*"));
    if accept.contains("text/html") || accept.starts_with("*/*") || (browser_like && !xhr) {
        Format::Html
    } else {
        Format::Other
    }
}

/// An XHR whose browser-like Accept list starts with a JSON type.
fn format_of_xhr_json(parts: &Parts) -> bool {
    let accept = parts.headers.get("accept").and_then(|v| v.to_str().ok()).unwrap_or("");
    accept.split(',').next().is_some_and(|t| t.trim().starts_with("application/json"))
        && accept.split(',').any(|t| t.trim().starts_with("*/*"))
}

/// Actions with no `respond_to`, so a JSON request still renders their HTML
/// template (with an empty `js_env`). Their unauthorized paths, which Rails
/// renders as JSON then, already fall back. Only actions checked against
/// Rails are listed.
fn renders_html_for_any_format(path: &str) -> bool {
    let course_action = path
        .strip_prefix("/courses/")
        .and_then(|rest| rest.split_once('/'))
        .is_some_and(|(id, action)| id.bytes().all(|b| b.is_ascii_digit()) && matches!(action, "modules" | "grades"));
    path == "/" || course_action
}

/// Actions whose handler answers its JSON requests (`.json` or a JSON
/// Accept) itself and refuses the formats it doesn't: `sub_accounts#index`'s
/// search.
fn answers_json_itself(path: &str) -> bool {
    let segs: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    matches!(segs.as_slice(), ["help_links"] | ["accounts", _, "sub_accounts" | "sub_accounts.json"])
        || matches!(segs.as_slice(), ["courses" | "groups", _, "discussion_topics", id, rest @ ..]
            if !matches!(rest, ["insights" | "edit"]) && id.split('.').next().is_some_and(|s| s.parse::<i64>().is_ok()))
}

/// Actions whose handler answers every format itself (`media_objects#show`
/// at `/media_attachments/:id/info`, `external_content#cancel` and
/// `#success` in `routes::lti::external_content`, and a course's
/// `groups#new`, which has no view to pick a format with).
fn handles_any_format(path: &str) -> bool {
    let media = path
        .strip_prefix("/media_attachments/")
        .and_then(|rest| rest.strip_suffix("/info"))
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()));
    let segs: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let external_content = matches!(
        segs.as_slice(),
        ["external_content", "cancel" | "success", _]
            | ["external_content", "success", _, _]
            | ["groups" | "accounts" | "users", _, "external_content", "success", _]
            | ["courses" | "groups" | "accounts" | "users", _, "external_content", "success", _, _]
    );
    let groups_new = matches!(segs.as_slice(), ["courses", _, "groups", "new"]);
    let discussion = matches!(
        segs.as_slice(),
        ["courses" | "groups", _, "announcements" | "discussion_topics"]
            | ["courses" | "groups", _, "discussion_topics", "new"]
            | ["courses" | "groups", _, "discussion_topics", _, "edit"]
    );
    let course_download = matches!(segs.as_slice(), ["courses", _, "media_download.mp4"]);
    media || course_download || external_content || groups_new || discussion
}

/// `ApplicationController#mobile_device?`: a `mobile` param (any value),
/// or an iPod, iPhone, iPad or Android user agent.
pub fn mobile_device(req: &Req) -> bool {
    req.params.get("mobile").is_some()
        || req.user_agent.as_deref().is_some_and(|ua| {
            let ua = ua.to_ascii_lowercase();
            ["ipod", "iphone", "ipad", "android"].iter().any(|m| ua.contains(m))
        })
}

pub use layout::render;
pub(crate) use layout::uuid_v4;
pub(crate) use layout::json_env;

/// `api_find(Account, id)` for a page's `:account_id`: `self` is the domain
/// root account, `default` and `site_admin` the special accounts, else
/// [`crate::api::find::account_id`]. An id no account has (`RecordNotFound`)
/// goes to Rails, as a missing account row does in `AccountShell::load`.
pub async fn account_id_param(req: &Req, raw: &str) -> Result<i64, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    match raw {
        "self" => Ok(req.ctx.domain_root_account.id),
        "default" | "site_admin" => Ok(canvas_db::accounts::special(pool, raw)
            .await?
            .ok_or(Fallback("special account creation"))?
            .id),
        _ => crate::api::find::account_id(&req.ctx, raw).await?.ok_or(Fallback("account row")),
    }
}
