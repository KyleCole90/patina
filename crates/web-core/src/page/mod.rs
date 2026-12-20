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
pub mod broken_links;
pub mod context;
pub mod dates;
pub mod env;
pub mod env_helpers;
pub mod error_pages;
pub mod feed_problem;
pub mod layout;
pub mod locale;
pub mod nav;
pub mod csp;
pub mod rce;
pub mod ruby_yaml;
pub mod services_jwt;
pub mod shell;
pub use shell::k5_account_lists;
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
pub use shell::resolve_brand_account;
pub use shell::root_service_enabled;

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
            html_format: page_suffix(parts.uri.path()).map_or_else(|| format_of(parts) != Format::Other, |f| f == "html"),
            ctx,
        }
    }

    /// [`serve`]'s request for a handler that runs its own filters first.
    pub fn from_parts(ctx: Ctx, parts: &Parts) -> Req {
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
    /// Override `shell.locale` when rendering outside `around_action :set_locale`
    /// (e.g. Rails `rescue_from ActionController::UnknownFormat` renders in `:en`).
    pub locale_override: Option<&'static str>,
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
    /// A view that reads consent settings before layout rendering shares the same js_env inputs.
    pub usage_metrics: Option<Box<env::UsageMetrics>>,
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
    /// `layout: "layouts/styleguide"`: `_head`, `<body class="Sg-only">`,
    /// the static and flash notices, the content in `#main`, `_foot`.
    pub styleguide: bool,
}

/// Run a page handler and render any controller exception.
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
    let bytes = match crate::api::read_param_body(&parts, body).await {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };
    let params = match crate::api::request_params(&app, &parts, &bytes).await {
        Ok(params) => params,
        Err(response) => return response,
    };
    serve_parts(app, parts, axum::body::Body::from(bytes), Some(params), false, handler).await
}

/// [`serve_csrf_exempt`] for an error page `rescue_action_in_public`
/// renders whatever the request's format (`formats: [:html]`).
pub async fn serve_error_page<F, Fut>(app: AppState, parts: Parts, body: axum::body::Bytes, handler: F) -> Response
where
    F: FnOnce(Req) -> Fut,
    Fut: Future<Output = Result<Response, Fallback>>,
{
    let content_type = parts.headers.get(axum::http::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
    let mut params = Params::from_query(parts.uri.query().unwrap_or(""));
    if !body.is_empty() && content_type.starts_with("application/x-www-form-urlencoded") {
        params = params.with_form(&body);
    }
    serve_parts(app, parts, axum::body::Body::from(body), Some(params), true, handler).await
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
    let params = Params::from_query(parts.uri.query().unwrap_or(""));
    serve_parts(app, parts, axum::body::Body::from(body), Some(params), true, handler).await
}

async fn serve_parts<F, Fut>(
    app: AppState,
    parts: Parts,
    body: axum::body::Body,
    form: Option<Params>,
    any_format: bool,
    handler: F,
) -> Response
where
    F: FnOnce(Req) -> Fut,
    Fut: Future<Output = Result<Response, Fallback>>,
{
    let outcome = match Ctx::build_with_params(&app, &parts, form.as_ref()).await {
        Ok(ctx) if pending_otp_halts(&ctx, &parts, any_format, form.is_some()) => {
            let result = crate::routes::auth::otp::pending_otp(&ctx, &parts).await;
            return finish(app, parts, body, result).await;
        }
        Ok(ctx) => before_actions(&parts, form.is_some(), any_format).map(|()| {
            let mut r = Req::new(ctx, &parts);
            if let Some(params) = form {
                r.params = params;
            }
            r.params.filter_includes(r.ctx.login.as_ref());
            if let Some(slot) = &r.ctx.page_view {
                slot.note_interaction(r.params.get("page_view_token"), r.params.get("interaction_seconds"));
            }
            r
        }),
        Err(e @ CtxError::Unsupported(_)) => Err(e.into()),
        Err(e) => return e.into_response(),
    };
    let handler = |r: Req| {
        let tools = rce::DisplayTools::new(&r.ctx);
        dates::DATES.scope(Default::default(), rce::DISPLAY_TOOLS.scope(tools, handler(r)))
    };
    let loaded_flash = outcome.as_ref().is_ok_and(|r| r.ctx.session.as_ref().is_some_and(|s| s.flash.is_some()));
    let action = async {
        match outcome {
            // `require_reacceptance_of_terms` runs before the action's own filters
            Ok(r) if crate::session::requires_terms(&r, &parts.method) => crate::session::terms_required(r).await,
            // `initiate_session_from_token` runs next
            Ok(r) if r.params.get("session_token").is_some() => {
                match crate::session::initiate_session_from_token(&r, &parts).await {
                    Ok(Some(res)) => Ok(res),
                    Ok(None) => handler(r).await,
                    Err(f) => Err(f),
                }
            }
            Ok(r) if !any_format && matches!(parts.method, axum::http::Method::GET | axum::http::Method::HEAD) => {
                match crate::routes::career_redirect(&r, &parts.headers).await {
                    Ok(Some(res)) => Ok(res),
                    Ok(None) => handler(r).await,
                    Err(f) => Err(f),
                }
            }
            Ok(r) => handler(r).await,
            Err(f) => Err(f),
        }
    };
    let (outcome, body) = crate::rescue::with_request_body(body, action).await;
    let failure = outcome.as_ref().ok().and_then(|res| res.extensions().get::<StreamFailure>().cloned());
    if let Some(failure) = failure {
        let path = parts.uri.path().rsplit_once('.').map_or(parts.uri.path(), |(path, _)| path);
        let meta = parts.extensions.get::<crate::request_context::RequestContext>().map(|rc| {
            rc.store_request_meta(parts.method.as_str(), path);
            rc.add_meta("t", "Course");
            rc.add_meta("i", failure.course);
            rc.meta()
        });
        let now = crate::ctx::request_clock(&app, &parts.headers).now_naive();
        if let Err(err) = crate::api::error_report::capture_at(
            app.db.default_pool(), now, &parts, "ActionView::Template::Error", &failure.message, vec![], None, meta,
        ).await {
            return finish(app, parts, body, Err(Fallback::after_write(err))).await;
        }
    }
    // redirect_to runs flash.keep. Otherwise commit the discard in
    // the same cookie as the handler's writes, even on an error.
    let mut outcome = outcome;
    if let Ok(res) = &mut outcome
        && loaded_flash && !res.status().is_redirection() && res.extensions().get::<FlashSwept>().is_none()
    {
        res.extensions_mut().insert(crate::session_sync::SweepFlash);
    }
    finish(app, parts, body, outcome).await
}

/// A web action or before filter can exit through the same rescue dispatch
/// as an API action. Keep the body untouched until a rescue needs it.
pub async fn finish(
    app: AppState, parts: Parts, body: axum::body::Body, outcome: Result<Response, Fallback>,
) -> Response {
    match outcome {
        Ok(res) => res,
        // `InvalidAuthenticityToken` from the handler's own check: the `AUT` answer
        Err(Fallback::INVALID_AUTHENTICITY) => match crate::api::read_param_body(&parts, body).await {
            Ok(bytes) => Box::pin(crate::page::error_pages::invalid_authenticity(app, parts, bytes)).await,
            Err(res) => res,
        },
        Err(exit) => match Box::pin(proxy::rescue_controller(&app, parts, body, exit.0)).await {
            Ok(response) => response,
            Err((parts, _)) => {
                // A failed rescue must never re-enter context construction
                // or replay a controller action.
                tracing::error!(reason = exit.0, path = parts.uri.path(), "unhandled controller exit");
                crate::api::failsafe()
            }
        },
    }
}

/// `after_action :set_response_headers`' CSP on responses that skip the
/// layout (redirects, `layout: false` pages): `frame-ancestors` for the
/// default host.
pub fn frame_ancestors(mut res: Response, default_host: &str) -> Response {
    if let Ok(v) = axum::http::HeaderValue::from_str(&format!("frame-ancestors 'self' {default_host};")) {
        res.headers_mut().insert("content-security-policy", v);
    }
    res
}

/// Response extension indicating the handler already rewrote `_normandy_session`
/// (sweeping or replacing `flash`), so the session layer must leave it alone.
#[derive(Clone, Copy)]
pub struct FlashSwept;

/// OTP runs after CSRF verification, including on actions exempt from
/// verification. Exception pages and the OTP controller skip it.
fn pending_otp_halts(ctx: &Ctx, parts: &Parts, any_format: bool, csrf_exempt: bool) -> bool {
    !any_format && (matches!(parts.method, axum::http::Method::GET | axum::http::Method::HEAD) || csrf_exempt)
        && ctx.session.as_ref().is_some_and(|s| s.pending_otp)
}

/// Routes where Journey captures a suffix on the last dynamic segment.
/// Their actions negotiate after context lookup and authorization.
pub fn page_suffix(path: &str) -> Option<&'static str> {
    let (route, ext) = path.rsplit_once('.')?;
    if ext.contains('/') {
        return None;
    }
    let parts: Vec<_> = route.trim_start_matches('/').split('/').collect();
    match parts.as_slice() {
        ["groups", _]
        | ["courses" | "accounts", _, "groups" | "question_banks", _]
        | ["courses" | "accounts" | "users", _, "rubrics", _]
        | ["courses", _, "users" | "grades" | "gradebook_uploads" | "sections" | "quizzes" | "assignments", _]
        | ["assessment_questions", _, "files", _, "download"]
        | ["quizzes", "quiz_submissions", _, "files", _, "download"]
        | ["courses", _, "activity_builder" | "take" | "reports" | "submission-confirmation" | "submission-screen", _, ..]
        | ["courses", _, "outcomes", "users", _]
        | ["courses", _, "quizzes", _, "take", "questions", _] => Some(crate::api::format::mime_symbol(ext)),
        _ => None,
    }
}

/// Before building an action-specific denial page, leave other formats
/// to ApplicationController's shared authorization response.
pub fn html_denial(req: &Req) -> Result<(), Fallback> {
    match page_suffix(&req.path) {
        Some("html" | "pdf") | None => Ok(()),
        Some(_) => Err(Fallback::UNAUTHORIZED),
    }
}

/// ImplicitRender raises UnknownFormat when only an HTML view exists.
/// JS falls back to the HTML template, and an unknown extension leaves
/// the lookup context's formats empty, allowing the default templates.
pub fn missing_html_view(req: &Req) -> bool {
    matches!(page_suffix(&req.path), Some(f) if !matches!(f, "" | "html" | "js"))
}

#[derive(Clone)]
struct StreamFailure {
    course: i64,
    message: String,
}

/// An explicit streamed render has already committed its content type
/// when ActionView fails to find the requested template.
pub fn missing_stream(req: &Req, shell: &Shell, course: i64) -> Option<Response> {
    use axum::http::{StatusCode, header, HeaderValue};
    use axum::response::IntoResponse;
    if !missing_html_view(req) {
        return None;
    }
    let symbol = page_suffix(&req.path)?;
    let (_, mime, _) = crate::api::format::MIME_SET.iter().find(|(s, ..)| *s == symbol)?;
    let path = req.path.rsplit_once('.')?.0;
    let (controller, action) = crate::route_actions::find("GET", path)?;
    let layout = r#"call add_body_class for ["full-width"] in the controller when using streaming templates"#;
    let views = include_str!("../../../web-courses/src/routes/courses/view_paths.txt");
    let locale = &shell.locale;
    let message = format!("{layout} caused by {layout} caused by Missing template {controller}/{action}, application/{action} with {{locale: [:{locale}], formats: [:{symbol}], variants: [], handlers: [:raw, :erb, :html, :builder, :ruby, :prawn]}}.\n\nSearched in:\n{views}");
    let mut res = StatusCode::INTERNAL_SERVER_ERROR.into_response();
    res.extensions_mut().insert(StreamFailure { course, message });
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    Some(res)
}

fn before_actions(parts: &Parts, csrf_exempt_post: bool, any_format: bool) -> Result<(), Fallback> {
    if !matches!(parts.method, axum::http::Method::GET | axum::http::Method::HEAD) && !csrf_exempt_post {
        return Err(Fallback::NO_ROUTE);
    }

    // a JSON or JS request to a page action renders something else, except
    // where the action has no `respond_to`
    let format = format_of(parts);
    let path = parts.uri.path();
    let xhr_action = parts.headers.get("x-requested-with").is_some_and(|v| v == "XMLHttpRequest") && (path == "/search/all_courses"
        || path.trim_end_matches('/').strip_prefix("/courses/").is_some_and(|id| !id.contains('/')));
    if any_format || xhr_action || page_suffix(path).is_some() || answers_json_itself(path) {
        return Ok(());
    }
    if parts.uri.path().ends_with(".json")
        || (format == Format::Other
            && !(format_of_xhr_json(parts) && renders_html_for_any_format(parts.uri.path()))
            && !handles_any_format(parts.uri.path()))
    {
        return Err(Fallback::UNKNOWN_FORMAT);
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
pub fn vary_accept(parts: &Parts, res: &mut Response) {
    if should_apply_vary(parts.uri.path(), &parts.headers) && !res.headers().contains_key(axum::http::header::VARY) {
        res.headers_mut().insert(axum::http::header::VARY, axum::http::HeaderValue::from_static("Accept"));
    }
}

/// `should_apply_vary_header?` for a request's path and headers.
pub fn should_apply_vary(path: &str, headers: &axum::http::HeaderMap) -> bool {
    let format_param = path.starts_with("/api/") || path.rsplit('/').next().is_some_and(|seg| seg.contains('.'));
    let h = |n: &str| headers.get(n).and_then(|v| v.to_str().ok()).unwrap_or("");
    let accept = h("accept");
    let xhr = h("x-requested-with").eq_ignore_ascii_case("xmlhttprequest");
    // `BROWSER_LIKE_ACCEPTS`: `*/*` next to another type
    let browser_like = accept.split(',').count() > 1 && accept.split(',').any(|t| t.trim().starts_with("*/*"));
    let valid = !accept.is_empty() && (xhr || !browser_like);
    !format_param && valid
}

/// Marks a response the application layout rendered: `render` runs
/// `_set_vary_header`, which the page-view layer applies with the
/// request's headers.
#[derive(Clone, Copy)]
pub struct LayoutRendered;

/// `respond_to` picks `format.html`.
pub fn html_format(parts: &Parts) -> bool {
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

/// `request.format.html?` itself: false for a lone `Accept: */*`, which
/// Rails parses as an unregistered type, while `respond_to` still renders
/// HTML for it ([`Req::html_format`]).
pub fn request_format_html(parts: &Parts) -> bool {
    page_suffix(parts.uri.path()).map_or_else(|| format_is_html(parts), |f| f == "html")
}

/// `ActionDispatch::Http::MimeNegotiation#formats`' first entry is HTML,
/// for a path without an extension: an Accept list Rails trusts (not
/// browser-like, or any from an XHR) decides by its highest-q type; else an
/// XHR is JS and anything else HTML.
fn format_is_html(parts: &Parts) -> bool {
    let accept = parts.headers.get("accept").and_then(|v| v.to_str().ok()).unwrap_or("").trim();
    let xhr = parts.headers.get("x-requested-with").and_then(|v| v.to_str().ok()) == Some("XMLHttpRequest");
    let browser_like = {
        let parts: Vec<&str> = accept.split(',').map(str::trim).collect();
        parts.len() > 1 && parts.iter().any(|t| *t == "*/*" || t.starts_with("*/*;"))
    };
    if accept.is_empty() || (browser_like && !xhr) {
        return !xhr;
    }
    // `Mime::Type.parse`: the highest q wins, the earlier on a tie
    let mut best: Option<(f32, &str)> = None;
    for item in accept.split(',') {
        let mut fields = item.split(';').map(str::trim);
        let ty = fields.next().unwrap_or("");
        let q = fields
            .find_map(|f| f.strip_prefix("q=").and_then(|q| q.parse::<f32>().ok()))
            .unwrap_or(1.0);
        if best.is_none_or(|(bq, _)| q > bq) {
            best = Some((q, ty));
        }
    }
    best.is_some_and(|(_, ty)| ty.contains("html"))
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
    matches!(segs.as_slice(), ["media_attachments", _, "immersive_view"] | ["help_links"] | ["accounts", _, "sub_accounts" | "sub_accounts.json"])
        || matches!(segs.as_slice(), ["xsd", _])
        // `users#admin_merge` refuses through `render_unauthorized_action`
        // (`render_json_unauthorized` for JSON)
        || matches!(segs.as_slice(), ["users", _, "admin_merge"])
        || matches!(segs.as_slice(), ["assignments"] | ["assignments", _])
        || matches!(segs.as_slice(), ["courses", id] if matches!(id.split_once('.'), Some((cid, "json" | "xml")) if cid.parse::<i64>().is_ok()))
        || matches!(segs.as_slice(), ["courses", _, "search" | "assignments"])
        || matches!(segs.as_slice(), ["courses", _, "assignments", _, "edit"])
        || matches!(segs.as_slice(), ["courses" | "groups", _, "discussion_topics", id, rest @ ..]
            if !matches!(rest, ["insights" | "edit"]) && id.split('.').next().is_some_and(|s| s.parse::<i64>().is_ok()))
}

/// Actions whose handler answers every format itself (`media_objects#show`
/// at `/media_attachments/:id/info`, `external_content#cancel` and
/// `#success` in `routes::lti::external_content`, a course's `groups#new`,
/// which has no view to pick a format with, and `conferences#show`).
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
            | ["courses" | "groups" | "accounts" | "users", _, "external_content", "success", _]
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
    // `conferences#show` (external archive urls) has no `respond_to`
    let conference = matches!(segs.as_slice(), ["courses" | "groups", _, "conferences", id] if !id.contains('.'));
    media || course_download || conference || external_content || groups_new || discussion || path == "/ada_chat_popup"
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
pub use layout::uuid_v4;
pub use layout::json_env;

/// `api_find(Account, id)` for a page's `:account_id`: `self` is the domain
/// root account, `default` and `site_admin` the special accounts, else
/// [`crate::api::find::account_id`]. An id no account has (`RecordNotFound`)
/// renders the shared not-found response.
pub async fn account_id_param(req: &Req, raw: &str) -> Result<i64, Fallback> {
    match raw {
        "self" => Ok(req.ctx.domain_root_account.id),
        "default" => crate::site_admin::default_id(&req.ctx).await,
        "site_admin" => crate::site_admin::id(&req.ctx).await,
        _ => crate::api::find::account_id(&req.ctx, raw).await?.ok_or(Fallback::NOT_FOUND),
    }
}

#[cfg(test)]
mod suffix_tests {
    use super::page_suffix;

    #[test]
    fn action_suffixes_only_apply_to_the_last_page_segment() {
        assert_eq!(page_suffix("/courses/7/quizzes/2/take/questions/1.json"), Some("json"));
        assert_eq!(page_suffix("/courses/7/gradebook_uploads/new.xhtml"), Some("html"));
        assert_eq!(page_suffix("/accounts/7/rubrics/2.xyz"), Some(""));
        assert_eq!(page_suffix("/groups/2.js"), Some("js"));
        assert_eq!(page_suffix("/courses/7/users/2"), None);
        assert_eq!(page_suffix("/courses/7.json/grades/2"), None);
        assert_eq!(page_suffix("/courses/7/take/a.b/page.json"), Some("json"));
        assert_eq!(page_suffix("/courses/7/take/a.b/page"), None);
        assert_eq!(page_suffix("/api/v1/groups/2.json"), None);
        assert_eq!(page_suffix("/courses/7/files/2.json"), None);
    }
}
