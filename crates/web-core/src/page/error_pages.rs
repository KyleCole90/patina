//! `ApplicationController#render_rescue_action` for
//! `ActionController::InvalidAuthenticityToken` on a non-API request: the
//! `AUT` answer. `session[:last_error_id]` is set (to nil: the exception
//! writes no `ErrorReport`), so the session cookie is rewritten.

use axum::body::{Body, Bytes};
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::AppState;
use crate::api::Fallback;
use crate::routes::auth::session_cookie::{SessionHash, SessionVal};

/// The `submit_error_form` partial (`shared/errors/_error_form`). `email` is
/// the field's `value`; `None` renders no attribute (`@current_user.email` nil).
pub fn error_form(category: &str, url: &str, roles: Option<&str>, email: Option<&str>) -> String {
    error_form_in("en", category, url, roles, email)
}

fn error_form_in(locale: &str, category: &str, url: &str, roles: Option<&str>, email: Option<&str>) -> String {
    let esc = crate::redirect::html_escape;
    let (label, roles) = match roles {
        Some(r) => (
            esc(&crate::i18n::before_label(
                locale,
                &crate::i18n::t(locale, "shared.errors.error_form.labels.email_optional", "Email (optional)", &[]),
            )),
            format!(
                "\n      <input value=\"{}\" autocomplete=\"off\" type=\"hidden\" name=\"error[user_roles]\" id=\"error_user_roles\" />",
                esc(r)
            ),
        ),
        None => (
            esc(&crate::i18n::before_label(
                locale,
                &crate::i18n::t(locale, "shared.errors.error_form.labels.email_required", "Email (required)", &[]),
            )),
            String::new(),
        ),
    };
    let submit = esc(&crate::i18n::t(locale, "shared.errors.error_form.buttons.submit", "Send Comments", &[]));
    let email_value = email.map_or(String::new(), |e| format!("value=\"{}\" ", esc(e)));
    format!(
        r##"<form id="submit_error_form" style="display: none;" action="/error_reports" method="POST">
  <input value="{category}" autocomplete="off" type="hidden" name="error[category]" id="error_category" />
  <input autocomplete="off" type="hidden" name="error[id]" id="error_id" />
  <input value="{url}" autocomplete="off" type="hidden" name="error[url]" id="error_url" />
  <div style="width: 100%; margin: 0px auto;">
    <input value="" type="text" name="error[username]" id="error_username" />
    <textarea style="width: 100%; height: 100px; border: 1px solid #888;" name="error[comments]" id="error_comments">
</textarea>
      {label}{roles}
    <input {email_value}style="border: 1px solid #888;" type="text" name="error[email]" id="error_email" />
  </div>
  <div class="button-container">
    <button type="submit" class="btn">{submit}</button>
  </div>
</form>
"##,
        url = esc(url),
    )
}

/// The `AUT` answer for `parts` (a request whose CSRF token didn't match).
pub fn invalid_authenticity(
    app: AppState,
    parts: Parts,
    body: Bytes,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Response> + Send>> {
    Box::pin(invalid_authenticity_inner(app, parts, body))
}

async fn invalid_authenticity_inner(app: AppState, parts: Parts, body: Bytes) -> Response {
    let original = parts.clone();
    crate::page::serve_error_page(app, parts, body, move |mut req| async move {
        let mut res = authenticity_error(&mut req, &original.headers, ErrorAt::default()).await?;
        if is_xhr(&original.headers) || original.headers.get(header::ACCEPT).is_some_and(|v| v.as_bytes().starts_with(b"text/plain")) {
            crate::page::vary_accept(&original, &mut res);
        }
        // `verify_authenticity_token` raises before `set_user_id_header`.
        res.headers_mut().remove("x-canvas-user-id");
        res.headers_mut().remove("x-canvas-real-user-id");
        res.extensions_mut().insert(crate::session_sync::NoUserIdHeader);
        Ok(res)
    })
    .await
}

/// The same AUT template is also used for an exception raised by an action,
/// after its context and user headers have been set.
pub async fn authenticity_error(
    req: &mut crate::page::Req,
    headers: &axum::http::HeaderMap,
    at: ErrorAt,
) -> Result<Response, Fallback> {
    let mut res = if is_xhr(headers) || headers.get(header::ACCEPT).is_some_and(|v| v.as_bytes().starts_with(b"text/plain")) {
        crate::api::Encoding::default().render(
            StatusCode::UNPROCESSABLE_ENTITY,
            serde_json::json!({ "errors": { "base": "Unexpected error, ID: unknown" }, "status": "AUT" }),
        )
    } else {
        let json_request = !req.html_format;
        req.html_format = true;
        let shell = load_shell(req).await?;
        let url = format!("{}://{}{}", req.scheme, req.host, req.fullpath);
        let roles = req.ctx.login.as_ref().map(|_| shell.roles().join(","));
        let email = match req.ctx.login.as_ref() {
            Some(l) => canvas_db::chrome_counts::user_email(req.ctx.app.db.default_pool(), l.user.id).await?,
            None => Some(String::new()),
        };
        let content = format!(
            r##"<div style="width: 400px; margin-left: auto; margin-right: auto; margin-top: 50px;">
  <h2>Page Error</h2>
  <p>There was a problem with your last request.  You may have tried to perform an action after a long period of inactivity.  If that&#39;s the case, try going back, reloading the page you were working on, and resubmitting.  If not, please let us know what you were doing when the error happened.</p>
  <a href="#" style="font-size: 1.2em;" class="submit_error_link discussion-topic">Click here to tell us what happened</a>

{}

</div>
"##,
            error_form("AUT", &url, roles.as_deref(), email.as_deref())
        );
        // a non-HTML request renders the template with an empty `js_env`
        let mut env = serde_json::Map::new();
        if !json_request {
            env.insert("SENTRY_BOOT_MESSAGE".into(), "Invalid authenticity token on post".into());
        }
        let mut page = crate::page::Page {
            title: Some("Session Timeout".into()),
            js_bundles: vec!["error_form"],
            env,
            content,
            js_env_from_view: json_request,
            ..crate::page::Page::default()
        };
        if let Some(layout) = context_layout(req, &shell, headers, at).await? {
            page = layout(page);
            page.crumbs.clear();
            page.crumb_ids.clear();
            page.context_crumbs = 0;
        }
        let mut res = crate::page::render(req, &shell, page).await?;
        *res.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
        res
    };
    fresh_cache_headers(&mut res);
    finish_error_session(&req.ctx, &mut res, None);
    Ok(res)
}

/// `render_rescue_action` stores the error id and consumes the incoming
/// flash in the same cookie. A second session write in `sweep_flash`
/// would send the request to Rails after we already logged the error.
pub fn finish_error_session(ctx: &crate::ctx::Ctx, res: &mut Response, id: Option<i64>) {
    // its `request.format = :html` sets the format param: no `Vary: Accept`
    res.extensions_mut().remove::<crate::page::LayoutRendered>();
    let mut sess = if ctx.voided_session { SessionHash::default() } else { SessionHash::from_ctx(ctx) };
    // A read of an absent last_error_id also returns nil. Setting it
    // to nil does not dirty an otherwise unchanged existing session.
    if id.is_none() && !ctx.voided_session && ctx.session.is_some()
        && sess.get("last_error_id").is_none() && sess.get("flash").is_none()
    {
        return;
    }
    sess.set("last_error_id", id.map_or(SessionVal::Nil, SessionVal::Int));
    sess.delete("flash");
    let cookie = sess.to_set_cookie(&ctx.app.cookie_key, ctx.clock.now().timestamp());
    res.headers_mut().append(header::SET_COOKIE, cookie);
    res.extensions_mut().insert(crate::page::FlashSwept);
}

/// `rescue_action_in_public` for an exception an HTML action raised: the
/// `ErrorReport` row, `session[:last_error_id]`, and either the 500 page
/// or `render_xhr_exception` for an XHR or text request.
pub async fn exception_page(
    app: AppState,
    parts: Parts,
    body: Bytes,
    class: &'static str,
    message: String,
    meta_headers: &'static str,
    path_parameters: &'static [(&'static str, &'static str)],
) -> Response {
    let raise = crate::after_write::PageRaise {
        class: class.to_string(),
        message,
        meta_headers: meta_headers.to_string(),
        team: "unknown".to_string(),
        in_context: false,
    };
    raised_page(app, parts, body, raise, path_parameters, false, None).await
}

/// ShowExceptions dispatches the first overflowing parameter walk to
/// GET /500, retaining the original action and params in the report.
pub async fn stack_overflow(app: AppState, parts: Parts, body: Bytes) -> Response {
    dispatch_exception(app, parts, body, "SystemStackError", "stack level too deep", false).await
}

/// ActionDispatch::ShowExceptions also handles a failure writing the session.
pub async fn dispatch_exception(
    app: AppState, mut parts: Parts, body: Bytes, class: &str, message: &str, after_action: bool,
) -> Response {
    use crate::api::error_report::{OriginalRequestPath, OriginalRoute, route_path_parameters};
    let route = route_path_parameters(&parts);
    let rc = parts.extensions.get::<crate::request_context::RequestContext>().cloned();
    let writes = parts.extensions.get::<crate::session_sync::UserIdSlot>().cloned();
    let unknown_method = class == "ActionController::UnknownHttpMethod";
    if !unknown_method && let Some(rc) = &rc {
        rc.store_request_meta(parts.method.as_str(), parts.uri.path());
    }
    // Session commit failed after Rails had already dispatched the action.
    if after_action && let Some(rc) = &rc
        && let Some((controller, action)) = crate::route_actions::find(parts.method.as_str(), parts.uri.path())
    {
        rc.add_meta("o", controller);
        rc.add_meta("n", action);
    }
    let meta_headers = rc.as_ref().map(|rc| rc.meta()).unwrap_or_default();
    // UnknownHttpMethod is raised before Journey can set any route defaults.
    if !unknown_method {
        parts.extensions.insert(OriginalRoute(route));
    }
    parts.extensions.insert(OriginalRequestPath(parts.uri.path().into()));
    parts.method = axum::http::Method::GET;
    parts.uri = axum::http::Uri::from_static(if unknown_method { "/405" } else { "/500" });
    let raise = crate::after_write::PageRaise {
        class: class.into(),
        message: message.into(),
        meta_headers,
        team: "unknown".into(),
        in_context: false,
    };
    let at = ErrorAt { before_format: true, ..Default::default() };
    let mut response = raised_page(app, parts, body, raise, &[], false, Some(at)).await;
    // ShowExceptions runs outside the cookie/session middleware.
    if let Some(rc) = rc { rc.forget_session_id(); }
    if let Some(writes) = writes { writes.forget(); }
    response.headers_mut().remove(header::SET_COOKIE);
    response
}

/// [`crate::api::Fallback::RAISED`]: the 500 Rails answers for the exception
/// the handler noted, `rescue_action_in_api`'s on /api/, else the page's.
/// `context_to_rails`: when true and the route has a context, load that
/// context's shell so the 500 page carries its navigation and `js_env`; false
/// for an error Rails can't have ([`crate::api::Fallback::TEMPLATE_ERROR`]).
pub async fn raised(app: &AppState, parts: Parts, body: Body, context_to_rails: bool) -> Response {
    let at = crate::after_write::take_error_at();
    let raise = crate::after_write::page_raise(&parts);
    let Some(raise) = raise.filter(|_| !parts.uri.path().starts_with("/api/")) else {
        return crate::after_write::respond(app, &parts, body).await;
    };
    let bytes = match crate::api::read_param_body(&parts, body).await {
        Ok(bytes) => bytes,
        Err(res) => return res,
    };
    let mut res = raised_page(app.clone(), parts, bytes, raise, &[], context_to_rails, at).await;
    // the rescue renders on a fresh response: `no-cache`, no `Pragma`
    res.headers_mut().insert(header::CACHE_CONTROL, crate::after_write::raised_cache_control());
    res.headers_mut().remove(header::PRAGMA);
    res
}

async fn resolve_route_context(
    req: &crate::page::Req,
    routed: &[(String, String)],
) -> Result<Option<(&'static str, i64)>, Fallback> {
    for (param, kind) in [
        ("course_id", "Course"),
        ("group_id", "Group"),
        ("account_id", "Account"),
        ("user_id", "User"),
    ] {
        let Some((_, raw)) = routed.iter().find(|(k, _)| k == param) else {
            continue;
        };
        let id = match kind {
            "Account" => crate::page::account_id_param(req, raw).await.ok(),
            "Course" => crate::api::find::course_id_in(&req.ctx, raw).await.ok().flatten(),
            "Group" => crate::api::find::find_id(raw).ok().flatten(),
            "User" => match raw.as_str() {
                "self" => req.ctx.login.as_ref().map(|l| l.user.id),
                _ => crate::api::find::find_id(raw).ok().flatten(),
            },
            _ => None,
        };
        if let Some(id) = id {
            return Ok(Some((kind, id)));
        }
    }
    Ok(None)
}

async fn raised_page(
    app: AppState,
    parts: Parts,
    body: Bytes,
    raise: crate::after_write::PageRaise,
    path_parameters: &'static [(&'static str, &'static str)],
    with_context: bool,
    error_at: Option<ErrorAt>,
) -> Response {
    let parts2 = parts.clone();
    let bytes = body.clone();
    // The exception page reloads the session. Preserve the action's
    // anonymous principal when the controller skipped load_user.
    let anonymous = crate::after_write::who_user() == Some(None);
    crate::page::serve_exception_page(app, parts, body, move |mut req| async move {
        if anonymous {
            req.ctx.login = None;
            crate::after_write::note_who(None, req.ctx.domain_root_account.id);
        }
        render_raised_page(req, parts2, &bytes, raise, path_parameters, with_context, error_at).await
    })
    .await
}

/// Render using the already authenticated request after a controller has
/// committed a write. Never enter serve_exception_page, which can proxy.
pub async fn committed_error(
    ctx: crate::ctx::Ctx,
    parts: &Parts,
    body: &[u8],
    raise: crate::after_write::PageRaise,
) -> Result<Response, Fallback> {
    let req = crate::page::Req::from_parts(ctx, parts);
    let at = crate::after_write::take_error_at();
    let mut response = render_raised_page(req, parts.clone(), body, raise, &[], true, at).await?;
    fresh_cache_headers(&mut response);
    Ok(response)
}

async fn render_raised_page(
    mut req: crate::page::Req,
    parts2: Parts,
    body: &[u8],
    raise: crate::after_write::PageRaise,
    path_parameters: &'static [(&'static str, &'static str)],
    with_context: bool,
    error_at: Option<ErrorAt>,
) -> Result<Response, Fallback> {
    let crate::after_write::PageRaise { class, message, meta_headers, team, in_context } = raise;
    let bad_request = class == "ActionController::BadRequest";
    let status = match class.as_str() {
        "ActionController::BadRequest" => StatusCode::BAD_REQUEST,
        "ActionController::UnknownHttpMethod" => StatusCode::METHOD_NOT_ALLOWED,
        "AuthenticationMethods::LoggedOutError" => StatusCode::UNAUTHORIZED,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    let title_key = if bad_request { "shared.errors.400_message.title" } else { "shared.errors.500_message.title" };
    if let Some(user) = error_at.and_then(|a| a.feed_user) {
        super::feed_problem::set_user(&mut req, user).await?;
    }
    let h = |n: &str| parts2.headers.get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
    let xhr = h("x-requested-with").is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let is_text = h("accept").is_some_and(|a| a.starts_with("text/plain"))
        || parts2.uri.path().ends_with(".txt");
    let request_parameters =
        crate::api::error_report::inspect_body(h("content-type").as_deref(), body).unwrap_or_else(|| "{}".into());
    // ExceptionsApp starts a fresh HTML response at /500, but the
    // original route defaults still determine the request format.
    let before_format = error_at.is_some_and(|a| a.before_format) || !path_parameters.is_empty();
    if path_parameters.contains(&("format", "json")) {
        req.html_format = false;
    }
    // a registered path extension (`.atom`) decides the format before Accept
    let json_request = parts2.extensions.get::<crate::api::error_report::OriginalRoute>().is_some()
        || !req.html_format || request_format(&req).is_some_and(|f| !f.is_empty() && f != "html");
    if xhr || is_text {
        // `render_xhr_exception`: the report's id in a JSON body
        let routed = crate::api::error_report::route_path_parameters(&parts2);
        let path_parameters: Vec<(&str, &str)> = if path_parameters.is_empty() {
            routed.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
        } else {
            path_parameters.to_vec()
        };
        let raised = crate::api::error_report::Raised {
            class: &class,
            message: &message,
            response_code: status.as_u16(),
            meta_headers: &meta_headers,
            path_parameters: &path_parameters,
            request_parameters: &request_parameters,
            json: json_request,
        };
        let rcid = crate::api::error_report::request_context_id();
        // `fix_xhr_requests` (a filter before every action's) made an html XHR js
        let js = xhr
            && !json_request
            && !is_text
            && !parts2.uri.path().ends_with(".atom")
            && h("accept").is_none_or(|a| a.trim() != "*/*")
            && crate::api::Params::from_query(parts2.uri.query().unwrap_or("")).get("html_xhr").is_none();
        let id = if js {
            crate::api::error_report::log_with_format(&req.ctx, &parts2, &raised, &rcid, "js", &team).await?
        } else {
            crate::api::error_report::log_team(&req.ctx, &parts2, &raised, &rcid, &team).await?
        };
        let mut res = crate::api::Encoding::default().render(
            status,
            serde_json::json!({ "errors": { "base": format!("Unexpected error, ID: {id}") }, "status": status.to_string() }),
        );
        finish_error_session(&req.ctx, &mut res, Some(id));
        return Ok(res);
    }
    let routed = crate::api::error_report::route_path_parameters(&parts2);
    // a stale second raise from the action itself is not the page's
    let _ = crate::after_write::take_nested();
    let rendered: Result<Response, Fallback> = async {
    req.html_format = html_request(&req, &parts2.headers);
    let shell = match req.ctx.login {
        Some(_) => crate::page::Shell::load(&req).await?,
        None => crate::page::Shell::load_anonymous(&req).await?,
    };
    // the tab the action set before it raised (`@active_tab`) stays on the page
    let noted_tab = error_at.as_ref().and_then(|a| a.tab);
    let layout = if with_context || error_at.is_some_and(|a| a.feed_user.is_some()) {
        if let Some(at) = error_at.filter(|a| a.ctx.is_some()) {
            context_layout(&req, &shell, &parts2.headers, at).await?
        } else if in_context {
            if let Some(ctx) = resolve_route_context(&req, &routed).await? {
                let at = ErrorAt { ctx: Some(ctx), tab: noted_tab, ..ErrorAt::default() };
                context_layout(&req, &shell, &parts2.headers, at).await?
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };
    req.html_format = true;
    // Rails `around_action :set_locale` resets `I18n.locale = :en` in its
    // `ensure` block before `rescue_from` renders 400/406/422/500 pages.
    let l = "en";
    let content = error_message_content(&req, &shell, bad_request, None, l).await?;
    // a non-HTML request renders the template with an empty `js_env`
    let mut page = *crate::after_write::take_page().unwrap_or_default();
    if !json_request {
        page.env.insert("SENTRY_BOOT_MESSAGE".into(), "Invalid authenticity token on post".into());
    } else {
        page.env.clear();
    }
    page.locale_override = Some("en");
    // `_head`'s `<title>` prefers an `@page_title` the action set before it
    // raised; the template's `provide :page_title` still heads the page.
    let error_title = crate::i18n::t(l, title_key, "Page Error", &[]);
    if page.title.is_some() {
        page.header_title = Some(error_title);
    } else {
        page.title = Some(error_title);
    }
    page.body_classes.push("full-width");
    page.js_bundles.push("error_form");
    page.content = content;
    page.js_env_from_view = json_request;
    if let Some(layout) = layout {
        let action_tab = page.active_tab.take();
        page = layout(page);
        if json_request {
            page.env.clear();
            page.js_env_from_view = true;
            if let Some(c) = page.context.as_mut().and_then(|c| c.course.as_mut()) {
                c.badge = None;
                c.badge_write = None;
            }
        }
        page.crumbs.clear();
        page.crumb_ids.clear();
        page.context_crumbs = 0;
        page.active_tab = action_tab.or_else(|| noted_tab.map(Into::into));
    } else if page.active_tab.is_none() {
        // `@active_tab` set before the raise shows without a context too
        page.active_tab = noted_tab.map(Into::into);
    }
    if error_at.is_some_and(|at| at.feed_user.is_some() && matches!(at.ctx, Some(("User", _)))) {
        page.context_features = Some([false, false]);
    }
    let mut res = crate::page::render(&req, &shell, page).await?;
    *res.status_mut() = status;
    // the action's `X-Robots-Tag`, set before it raised, stays on the 500
    if error_at.is_some_and(|a| a.robots_noindex) {
        res.headers_mut().insert("x-robots-tag", axum::http::HeaderValue::from_static("noindex, nofollow"));
    }
    if json_request && !before_format {
        // The HTML template keeps the request's content type.
        let mime = match request_format(&req).or_else(|| parts2.uri.path().ends_with(".atom").then_some("atom")) {
            Some("atom") => "application/atom+xml; charset=utf-8",
            Some("rss") => "application/rss+xml; charset=utf-8",
            Some("csv") => "text/csv; charset=utf-8",
            _ => "application/json; charset=utf-8",
        };
        res.headers_mut().insert(header::CONTENT_TYPE, axum::http::HeaderValue::from_static(mime));
    }
    Ok(res)
    }
    .await;
    // the page is rendered (it never shows the id): write the report
    let path_parameters: Vec<(&str, &str)> = if path_parameters.is_empty() {
        routed.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
    } else {
        path_parameters.to_vec()
    };
    let raised = crate::api::error_report::Raised {
        class: &class,
        message: &message,
        response_code: status.as_u16(),
        meta_headers: &meta_headers,
        path_parameters: &path_parameters,
        request_parameters: &request_parameters,
        json: json_request,
    };
    let rcid = crate::api::error_report::request_context_id();
    let mut res = match rendered {
        Ok(res) => res,
        // The 500 page raised too: Rails' outer handler writes a second
        // report, with the first as its cause and no user, and answers an
        // empty 500.
        Err(f) if f.0 == Fallback::RAISED.0 => {
            let Some((class2, message2)) = crate::after_write::take_nested() else {
                return Err(Fallback::AFTER_WRITE);
            };
            let id = crate::api::error_report::log_team(&req.ctx, &parts2, &raised, &rcid, &team).await?;
            crate::api::error_report::capture(
                &req.ctx, &parts2, &class2, &format!("{message2} caused by {message}"), vec![], None,
            ).await.map_err(Fallback::after_write)?;
            let mut res = Response::new(Body::empty());
            *res.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
            res.headers_mut().insert(header::CONTENT_TYPE, axum::http::HeaderValue::from_static("text/html"));
            // `session[:last_error_id]` was set before the template raised
            finish_error_session(&req.ctx, &mut res, Some(id));
            return Ok(res);
        }
        Err(f) => return Err(f),
    };
    let id = crate::api::error_report::log_team(&req.ctx, &parts2, &raised, &rcid, &team).await?;
    finish_error_session(&req.ctx, &mut res, Some(id));
    Ok(res)
}

/// The streaming layout failed and rendering its error page raised a
/// second exception. The outer handler sees that second failure without
/// a request user. Both reports survive and Rails returns an empty body.
pub async fn streaming_failure(
    ctx: &crate::ctx::Ctx,
    parts: Parts,
    second_message: &str,
) -> Result<Response, Fallback> {
    rescue_page_raised(ctx, parts, "ActionView::Template::Error", second_message).await
}

/// The action raised (noted with [`Fallback::raised`]) and its 500 page
/// raised `class` too: the action's report, a second one without a user
/// (`second_message` ends in "caused by" the first), and an empty 500.
pub async fn rescue_page_raised(
    ctx: &crate::ctx::Ctx,
    parts: Parts,
    class: &str,
    second_message: &str,
) -> Result<Response, Fallback> {
    let mut response = raised(&ctx.app, parts.clone(), Body::empty(), false).await;
    crate::api::error_report::capture(
        ctx, &parts, class, second_message, vec![], None,
    ).await.map_err(Fallback::after_write)?;
    *response.body_mut() = Body::empty();
    response.headers_mut().remove(header::CONTENT_LENGTH);
    response.headers_mut().insert(header::CONTENT_TYPE, axum::http::HeaderValue::from_static("text/html"));
    Ok(response)
}

/// `not_found`'s 404 page raised `class`: one report without a user
/// ("... caused by Not Found") and an empty 404, with the rescue's
/// `set_response_headers` CSP.
pub async fn not_found_page_raised(
    ctx: &crate::ctx::Ctx,
    parts: &Parts,
    default_host: &str,
    class: &str,
    message: &str,
) -> Result<Response, Fallback> {
    crate::api::error_report::capture(ctx, parts, class, &format!("{message} caused by Not Found"), vec![], None)
        .await
        .map_err(Fallback::after_write)?;
    let mut res = Response::new(Body::empty());
    *res.status_mut() = StatusCode::NOT_FOUND;
    res.headers_mut().insert(header::CONTENT_TYPE, axum::http::HeaderValue::from_static("text/html"));
    res.headers_mut().insert(header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-cache"));
    Ok(crate::page::frame_ancestors(res, default_host))
}

/// The `UrlGenerationError` a page with a `CourseSection` `@context`
/// raises: the layout's context crumb passes the section as the course to
/// `course_section_url` and leaves out its id.
pub async fn section_url_error(pool: &canvas_db::PgPool, id: i64) -> Result<String, Fallback> {
    let raw = canvas_db::groups_collab_store::section_route_attributes(pool, id).await?.ok_or(Fallback::NOT_FOUND)?;
    let attrs: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&raw).map_err(crate::api::raised::db_err)?;
    let fields = attrs
        .iter()
        .map(|(k, v)| {
            let value = match v {
                serde_json::Value::Null => "nil".to_string(),
                serde_json::Value::String(s) => crate::api::params::ruby_str_inspect(s),
                _ => v.to_string(),
            };
            format!("{k}: {value}")
        })
        .collect::<Vec<_>>()
        .join(", ");
    Ok(format!(
        r#"No route matches {{action: "show", controller: "sections", course_id: #<CourseSection {fields}>}}, missing required keys: [:id]"#
    ))
}

/// `shared/errors/400_message` (`bad_request`) or `500_message`.
async fn error_message_content(
    req: &crate::page::Req,
    shell: &crate::page::Shell,
    bad_request: bool,
    message: Option<&str>,
    l: &str,
) -> Result<String, Fallback> {
    let url = format!("{}://{}{}", req.scheme, req.host, req.fullpath);
    let roles = req.ctx.login.as_ref().map(|_| shell.roles().join(","));
    let email = match req.ctx.login.as_ref() {
        Some(l) => canvas_db::chrome_counts::user_email(req.ctx.app.db.default_pool(), l.user.id).await?,
        None => Some(String::new()),
    };
    let esc = crate::redirect::html_escape;
    let heading_key = if bad_request { "shared.errors.400_message.headings.page" } else { "shared.errors.500_message.headings.page" };
    let heading = esc(&crate::i18n::t(l, heading_key, "Page Error", &[]));
    let broke = esc(&crate::i18n::t_inferred(l, "Something broke unexpectedly.", &[]));
    let tell_raw = crate::i18n::t_inferred(l, "If you have a moment, *click here to tell us what happened*.", &[]);
    let tell = match tell_raw.split_once('*') {
        Some((before, rest)) => match rest.split_once('*') {
            Some((inner, after)) => format!(
                "{}<a href=\"#\" class=\"submit_error_link\">{}</a>{}",
                esc(before),
                esc(inner),
                esc(after)
            ),
            None => esc(&tell_raw),
        },
        None => esc(&tell_raw),
    };
    // the template's leading ERB lines leave two newlines before the div
    Ok(format!(
        r##"

<div class="ic-Error-page">
  <img class="ic-Error-img" role="presentation" alt="" aria-hidden="true" src="/images/500_pageerror.svg">
  <h1>{heading}</h1>
  <p>{broke}
  {}<br>{tell}</p>
{}  <div class="ic-Error-form">
    
{}

  </div>
</div>
"##,
        if bad_request { "  " } else { "" },
        if bad_request { error_detail(l, "shared.errors.400_message.error", message) } else { String::new() },
        error_form_in(l, if bad_request { "400" } else { "500" }, &url, roles.as_deref(), email.as_deref())
    ))
}

fn error_detail(locale: &str, key: &str, message: Option<&str>) -> String {
    let Some(message) = message else { return String::new() };
    let label = crate::i18n::t(locale, key, "Error:", &[]);
    let esc = crate::redirect::html_escape;
    format!("    <p>{} {}</p>\n", esc(&label), esc(message))
}

/// `rescue_action_in_public` for a `RecordNotFound` an HTML action raised
/// before it had a context (`get_context` found no such course): the 404 page
/// in the application layout. See [`render_not_found`].
pub async fn not_found_page(
    req: &crate::page::Req,
    headers: &axum::http::HeaderMap,
    active_tab: Option<&'static str>,
) -> Result<Response, Fallback> {
    render_not_found(req, None, headers, NotFound { active_tab, ..NotFound::default() }).await
}

/// What the action had set up when its `find` raised `RecordNotFound`.
#[derive(Default)]
pub struct NotFound<'a> {
    /// `@context`'s layout (`CourseShell::page`, say). `None`: no context.
    pub layout: Option<Box<dyn FnOnce(crate::page::Page) -> crate::page::Page + Send + 'a>>,
    pub active_tab: Option<&'static str>,
    /// The `js_env` the `before_action`s set (`rce_js_env`).
    pub env: serde_json::Map<String, serde_json::Value>,
}

/// `rescue_action_in_public` for `RecordNotFound`: no `ErrorReport` (404s
/// write none), `session[:last_error_id] = nil`, `clear_crumbs`, and
/// `shared/errors/404_message` in the application layout, or for an XHR
/// `render_xhr_exception`'s JSON. `shell` is the one the action loaded,
/// else it's loaded here.
pub async fn render_not_found(
    req: &crate::page::Req,
    shell: Option<&crate::page::Shell>,
    headers: &axum::http::HeaderMap,
    nf: NotFound<'_>,
) -> Result<Response, Fallback> {
    render_not_found_with_message(req, shell, headers, nf, None).await
}

pub async fn render_not_found_with_message(
    req: &crate::page::Req,
    shell: Option<&crate::page::Shell>,
    headers: &axum::http::HeaderMap,
    nf: NotFound<'_>,
    message: Option<&str>,
) -> Result<Response, Fallback> {
    use axum::http::HeaderValue;
    let hv = |n: header::HeaderName| headers.get(n).and_then(|v| v.to_str().ok());
    let xhr = headers
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let is_text = hv(header::ACCEPT).is_some_and(|a| a.starts_with("text/plain"))
        || req.path.ends_with(".txt");
    let mut res = if xhr || is_text {
        crate::api::Encoding::default().render(
            StatusCode::NOT_FOUND,
            serde_json::json!({ "errors": { "base": "Unexpected error, ID: unknown" }, "status": "404 Not Found" }),
        )
    } else {
        let non_html = !req.html_format || request_format(req).is_some_and(|f| !f.is_empty() && f != "html");
        let loaded;
        let shell = match shell {
            Some(s) => s,
            None => {
                loaded = match req.ctx.login {
                    Some(_) => crate::page::Shell::load(req).await?,
                    None => crate::page::Shell::load_anonymous(req).await?,
                };
                &loaded
            }
        };
        let link = super::broken_links::prepare(req, shell, headers, false).await;
        let banner = super::broken_links::banner(&link, &shell.locale);
        let l = shell.locale.as_str();
        let mut p = crate::page::Page {
            title: Some(crate::i18n::t(l, "shared.errors.404_message.title", "Page Not Found", &[])),
            js_bundles: vec!["not_found_index"],
            css_bundles: vec!["not_found_index"],
            active_tab: nf.active_tab.map(Into::into),
            env: nf.env,
            content: not_found_content(
                &crate::redirect::html_escape(&crate::i18n::t(l, "shared.errors.404_message.headings.page", "Page Not Found", &[])),
                &format!("{}{banner}", message.map_or_else(String::new, |m| format!("    <p>{}</p>\n", crate::redirect::html_escape(m)))),
            ),
            js_env_from_view: non_html,
            force_html_format: non_html,
            ..Default::default()
        };
        if let Some(layout) = nf.layout {
            p = layout(p);
        }
        // `js_env(SENTRY_BOOT_MESSAGE: ...) if ActionController::InvalidAuthenticityToken`
        // runs before `request.format = :html`, so non-HTML requests skip it.
        if !non_html {
            p.env.insert("SENTRY_BOOT_MESSAGE".into(), serde_json::json!("Invalid authenticity token on post"));
        }
        // `clear_crumbs`
        p.crumbs.clear();
        p.crumb_ids.clear();
        p.context_crumbs = 0;
        let mut res = crate::page::render(req, shell, p).await?;
        super::broken_links::defer(req, &mut res, link);
        *res.status_mut() = StatusCode::NOT_FOUND;
        let h = res.headers_mut();
        // the rescue renders outside the action's caching headers
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        h.remove(header::PRAGMA);
        res
    };
    finish_error_session(&req.ctx, &mut res, None);
    Ok(res)
}

/// [`render_not_found`] for a `RecordNotFound` raised after `@context` was set:
/// `p` is the page as the `before_action`s left it (the context's layout,
/// their `js_env`, the active tab).
pub async fn not_found_in_context(
    req: &crate::page::Req,
    shell: &crate::page::Shell,
    headers: &axum::http::HeaderMap,
    p: crate::page::Page,
) -> Result<Response, Fallback> {
    let layout = move |base: crate::page::Page| crate::page::Page {
        title: base.title,
        js_bundles: base.js_bundles,
        css_bundles: base.css_bundles,
        content: base.content,
        ..p
    };
    render_not_found(req, Some(shell), headers, NotFound { layout: Some(Box::new(layout)), ..NotFound::default() }).await
}

/// `render status: :not_found, template: "shared/errors/404_message"` from
/// inside an action. Unlike the rescue page ([`render_not_found`]) it keeps
/// the action's crumbs, caching headers and flash: `p` is the page as the
/// action left it (the context's layout, crumbs, active tab, `js_env`).
pub async fn render_404_message(
    req: &crate::page::Req,
    shell: &crate::page::Shell,
    headers: &axum::http::HeaderMap,
    p: crate::page::Page,
) -> Result<Response, Fallback> {
    render_404_message_with(req, shell, headers, p, None).await
}

/// [`render_404_message`] with the action's `@not_found_message`, shown
/// under the heading.
pub async fn render_404_message_with(
    req: &crate::page::Req,
    shell: &crate::page::Shell,
    headers: &axum::http::HeaderMap,
    p: crate::page::Page,
    message: Option<&str>,
) -> Result<Response, Fallback> {
    let link = super::broken_links::prepare(req, shell, headers, false).await;
    let banner = super::broken_links::banner(&link, &shell.locale);
    let l = shell.locale.as_str();
    let heading = crate::redirect::html_escape(&crate::i18n::t(l, "shared.errors.404_message.headings.page", "Page Not Found", &[]));
    // the view's bundles follow any the action added
    let js_bundles = p.js_bundles.iter().copied().chain(["not_found_index"]).collect();
    let css_bundles = p.css_bundles.iter().copied().chain(["not_found_index"]).collect();
    let p = crate::page::Page {
        title: Some(crate::i18n::t(l, "shared.errors.404_message.title", "Page Not Found", &[])),
        js_bundles,
        css_bundles,
        content: not_found_content(
            &heading,
            &format!("{}{banner}", message.map_or_else(String::new, |m| format!("    <p>{}</p>\n", crate::redirect::html_escape(m)))),
        ),
        ..p
    };
    // An explicit render of the template uses no layout on an XHR.
    let mut res = if is_xhr(headers) {
        let mut partial = axum::response::Html(p.content).into_response();
        fresh_cache_headers(&mut partial);
        finish_layoutless_session(req, headers);
        partial
    } else {
        crate::page::render(req, shell, p).await?
    };
    super::broken_links::defer(req, &mut res, link);
    *res.status_mut() = StatusCode::NOT_FOUND;
    Ok(res)
}

/// Without a layout, load_user is the only source of a new session.
fn finish_layoutless_session(req: &crate::page::Req, headers: &axum::http::HeaderMap) {
    let rc = req.ctx.request_context.as_ref();
    if req.ctx.login.is_none() && !crate::routes::has_session_cookie(headers) && let Some(rc) = rc {
        rc.forget_session_id();
    }
}

/// The response as Rails leaves it when `cache_buster` never ran: `no-cache`
/// and no `Pragma`.
fn fresh_cache_headers(res: &mut Response) {
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-cache"));
    h.remove(header::PRAGMA);
}

/// [`render_404_message`] at the [`ErrorAt`] a handler noted with
/// [`Fallback::not_found_message_at`].
async fn render_404_message_at(req: &crate::page::Req, headers: &axum::http::HeaderMap, at: ErrorAt) -> Result<Response, Fallback> {
    let shell = load_shell(req).await?;
    let l = shell.locale.as_str();
    let mut crumbs = Vec::new();
    if let (Some(c), Some((kind, id))) = (at.crumb, at.ctx) {
        let base = match kind {
            "Course" => "courses",
            "Group" => "groups",
            "Account" => "accounts",
            _ => return Err(unknown_context_kind(kind)),
        };
        crumbs.push(crate::page::Crumb::link(crate::i18n::t(l, c.key, c.default, &[]), format!("/{base}/{id}/{}", c.path)));
    }
    let mut p = crate::page::Page { active_tab: at.tab.map(Into::into), crumbs, js_env_from_view: at.js_env_from_view, ..Default::default() };
    if let Some(layout) = context_layout(req, &shell, headers, at).await? {
        p = layout(p);
    }
    let mut res = render_404_message(req, &shell, headers, p).await?;
    if at.page_no_cache {
        fresh_cache_headers(&mut res);
    }
    Ok(res)
}

/// `rescue_action_in_public` for `ActionController::UnknownFormat` (406):
/// no `ErrorReport` (the rescue logs it at `:info`),
/// `session[:last_error_id] = nil`, `clear_crumbs`, and
/// `shared/errors/500_message` in the application layout, with the action's
/// context from `nf`; for an XHR, `render_xhr_exception`'s JSON. The page
/// renders as HTML (`request.format = :html`), but `js_env` calls made
/// before that, under a non-HTML format, set nothing.
pub async fn render_not_acceptable(
    req: &mut crate::page::Req,
    shell: Option<&crate::page::Shell>,
    headers: &axum::http::HeaderMap,
    nf: NotFound<'_>,
) -> Result<Response, Fallback> {
    render_unreported(req, shell, headers, nf, StatusCode::NOT_ACCEPTABLE).await
}

/// `rescue_action_in_public` for `ActiveRecord::RecordInvalid` (422):
/// same unreported `500_message` page or XHR JSON as [`render_not_acceptable`],
/// with status 422 and no `ErrorReport`.
pub async fn render_unprocessable(
    req: &mut crate::page::Req,
    shell: Option<&crate::page::Shell>,
    headers: &axum::http::HeaderMap,
    nf: NotFound<'_>,
) -> Result<Response, Fallback> {
    render_unreported(req, shell, headers, nf, StatusCode::UNPROCESSABLE_ENTITY).await
}

/// [`render_not_acceptable`] for `status`: 406 renders `500_message`, 400
/// (`ActionController::ParameterMissing`) `400_message`.
pub async fn render_unreported(
    req: &mut crate::page::Req,
    shell: Option<&crate::page::Shell>,
    headers: &axum::http::HeaderMap,
    nf: NotFound<'_>,
    status: StatusCode,
) -> Result<Response, Fallback> {
    render_request_error(req, shell, headers, nf, status, None).await
}

pub async fn render_request_error(
    req: &mut crate::page::Req,
    shell: Option<&crate::page::Shell>,
    headers: &axum::http::HeaderMap,
    nf: NotFound<'_>,
    status: StatusCode,
    message: Option<&str>,
) -> Result<Response, Fallback> {
    use axum::http::HeaderValue;
    let html = html_request(req, headers);

    let accept = headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()).unwrap_or("");
    let is_text = match request_format(req) {
        Some(f) => f == "text",
        None => accept.starts_with("text/plain"),
    };
    let mut res = if is_xhr(headers) || is_text {
        let reason = if status == StatusCode::UNPROCESSABLE_ENTITY {
            "Unprocessable Content"
        } else {
            status.canonical_reason().unwrap_or_default()
        };
        let line = format!("{} {reason}", status.as_u16());
        crate::api::Encoding::default().render(
            status,
            serde_json::json!({ "errors": { "base": "Unexpected error, ID: unknown" }, "status": line }),
        )
    } else {
        req.html_format = true;
        let req = &*req;
        let loaded;
        let shell = match shell {
            Some(s) => s,
            None => {
                loaded = load_shell(req).await?;
                &loaded
            }
        };
        let rescued_en = status != StatusCode::FORBIDDEN;
        let l = if rescued_en { "en" } else { shell.locale.as_str() };
        let title_key = if status == StatusCode::BAD_REQUEST {
            "shared.errors.400_message.title"
        } else {
            "shared.errors.500_message.title"
        };
        let mut link = None;
        let (title, content, js_bundles) = if status == StatusCode::FORBIDDEN {
            link = super::broken_links::prepare(req, shell, headers, true).await;
            let banner = super::broken_links::banner(&link, l);
            let esc = crate::redirect::html_escape;
            let title = crate::i18n::t_inferred(l, "Access Denied", &[]);
            let text = crate::i18n::t_inferred(l, "You don't have permission to access this resource.", &[]);
            let content = format!(
                r#"<div class="ic-Error-page">
  <img class="ic-Error-img" role="presentation" alt="" aria-hidden="true" src="/images/401_permissions.svg">
  <h1>{}</h1>
  <p>{}</p>
{}{banner}</div>
"#,
                esc(&title), esc(&text), error_detail(l, "shared.errors.403_message.error", message)
            );
            (title, content, vec![])
        } else {
            let title = crate::i18n::t(l, title_key, "Page Error", &[]);
            let content = error_message_content(req, shell, status == StatusCode::BAD_REQUEST, message, l).await?;
            (title, content, vec!["error_form"])
        };
        // `provide :page_title`: an `@page_title` the action set wins in `<title>`
        let mut p = crate::page::Page {
            title: Some(title.clone()),
            header_title: Some(title),
            locale_override: rescued_en.then_some("en"),
            body_classes: vec!["full-width"],
            js_bundles,
            active_tab: nf.active_tab.map(Into::into),
            env: nf.env,
            content,
            ..Default::default()
        };
        if let Some(layout) = nf.layout {
            p = layout(p);
        }
        if html {
            // `js_env(SENTRY_BOOT_MESSAGE: ...) if ActionController::InvalidAuthenticityToken` (always true)
            p.env.insert("SENTRY_BOOT_MESSAGE".into(), serde_json::json!("Invalid authenticity token on post"));
        } else {
            p.env.clear();
            p.js_env_from_view = true;
            // `get_context` sets `@set_badge_counts` only `if request.format.html?`
            if let Some(c) = p.context.as_mut().and_then(|c| c.course.as_mut()) {
                c.badge = None;
                c.badge_write = None;
            }
        }
        // `clear_crumbs`
        p.crumbs.clear();
        p.crumb_ids.clear();
        p.context_crumbs = 0;
        let mut res = crate::page::render(req, shell, p).await?;
        super::broken_links::defer(req, &mut res, link);
        *res.status_mut() = status;
        let h = res.headers_mut();
        // the rescue renders outside the action's caching headers
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        h.remove(header::PRAGMA);
        res
    };
    finish_error_session(&req.ctx, &mut res, None);
    Ok(res)
}

/// `request.format.html?` before the rescue sets it: the path's
/// `(.:format)`, else the Accept (an empty one is HTML).
fn html_request(req: &crate::page::Req, headers: &axum::http::HeaderMap) -> bool {
    let empty_accept = headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()).is_some_and(|a| a.trim().is_empty());
    request_format(req).map_or(req.html_format || empty_accept, |f| f == "html")
}

/// `request.format.symbol` from `params[:format]`: the path's `(.:format)`
/// suffix, else the query's `format` (`""` for a type Rails doesn't know);
/// `None` without either, when the Accept header decides.
fn request_format(req: &crate::page::Req) -> Option<&'static str> {
    // The web rubric assessment import routes default to :json.
    if req.path.ends_with("/rubric/assessments/imports") {
        return Some("json");
    }
    let last = req.path.rsplit('/').next()?;
    match last.split_once('.') {
        Some((_, ext)) => Some(crate::api::format::mime_symbol(ext)),
        None => req.params.get("format").filter(|f| !f.is_empty()).map(crate::api::format::mime_symbol),
    }
}

/// Where an action stood when it raised `RecordNotFound` or called
/// `render_unauthorized_action`: its `@context` and active tab. A handler with
/// no page request (a [`crate::api::Call`] one) hands this over with
/// [`Fallback::not_found_at`] or [`Fallback::unauthorized_at`].
#[derive(Clone, Copy, Debug, Default)]
pub struct ErrorAt {
    /// get_feed_context overrides the session login for this request.
    pub feed_user: Option<i64>,
    /// The action can load elementary courses in the regular error layout.
    pub allow_k5: bool,
    /// `@context` as (`"Course"`, id); `None` for no context, or the viewer
    /// on the 401 page (bare `/files/:id`).
    pub ctx: Option<(&'static str, i64)>,
    pub tab: Option<&'static str>,
    /// The action never called `js_env` (no cookie consent script in `<head>`).
    pub js_env_from_view: bool,
    /// The login redirect keeps the controller's `no-store` (files).
    pub login_no_store: bool,
    /// The 401 page itself is cached as `no-cache` (`discussion_entries#show`),
    /// or the explicit 404 page renders in a `before_action`, which halts
    /// before `cache_buster`.
    pub page_no_cache: bool,
    /// `@context` is nil (an action whose `get_context` found no context
    /// param): the 401 page has no context, rather than the viewer's.
    pub no_context: bool,
    /// `files#show` sets `X-Robots-Tag: noindex, nofollow` before anything
    /// can raise.
    pub robots_noindex: bool,
    /// `show_student_view_button?` for an action `STUDENT_VIEW_PAGES` lists
    /// with no tab (`files#show`): a course page shows it to anyone who may
    /// `use_student_view`.
    pub student_view: bool,
    /// `reject_student_view_student` runs before the action and supplies
    /// its own message and cache policy.
    pub reject_student_view: bool,
    /// The controller's `add_crumb` under the context's crumb, which an
    /// explicit `404_message` render keeps ([`Fallback::not_found_message_at`]).
    pub crumb: Option<ErrorCrumb>,
    /// `@context` came from `api_find`, not `get_context`, so no
    /// `@set_badge_counts`: the 401 page has no badge counts.
    pub no_badge: bool,
    /// The controller's `use_new_math_equation_handling?` is false
    /// (`question_banks`, `eportfolio_entries`, `quizzes/quizzes#edit`).
    pub legacy_math: bool,
    /// The raise came inside `respond_to` before it picked `format.json`, so
    /// the 500 page keeps `formats: [:html]`'s `text/html`.
    pub before_format: bool,
}

/// A controller's `add_crumb { named_context_url(@context, ...) }`: its
/// label's i18n key and default, and the path under the context's URL.
#[derive(Clone, Copy, Debug)]
pub struct ErrorCrumb {
    pub key: &'static str,
    pub default: &'static str,
    pub path: &'static str,
}

impl ErrorCrumb {
    /// `ContextModulesController`'s "Modules" crumb.
    pub const MODULES: ErrorCrumb = ErrorCrumb { key: "crumbs.modules", default: "Modules", path: "modules" };
}

impl ErrorAt {
    /// `@context` `kind` (`"Course"`, `"Group"`, ...) `id` under `tab`, with
    /// no `js_env` before the refusal.
    pub fn new(kind: &'static str, id: i64, tab: Option<&'static str>) -> ErrorAt {
        ErrorAt { ctx: Some((kind, id)), tab, js_env_from_view: true, ..ErrorAt::default() }
    }
}

/// `render_unauthorized_action` as HTML: nobody logged in goes to the login
/// page; anyone else gets `shared/unauthorized` in `at`'s context (or the
/// viewer's, with none).
pub async fn render_unauthorized(
    req: crate::page::Req,
    headers: &axum::http::HeaderMap,
    at: ErrorAt,
) -> Result<Response, Fallback> {
    // `authorized_action` refuses inside the action: its after_actions
    // (`log_page_view`, `set_response_headers`) run
    let res = unauthorized_page(req, headers, at).await?;
    Ok(match crate::session_sync::Filters::of(&res) {
        Some(_) => res,
        None => crate::session_sync::Filters::Ran.mark(res),
    })
}

async fn unauthorized_page(
    mut req: crate::page::Req,
    headers: &axum::http::HeaderMap,
    at: ErrorAt,
) -> Result<Response, Fallback> {
    use crate::page::{CourseShell, Page, Shell};
    use crate::routes::auth::login_redirect;
    use crate::routes::groups_collab::pages as gp;
    use axum::http::HeaderValue;
    let ErrorAt { ctx, tab, js_env_from_view, login_no_store, page_no_cache, no_context, no_badge, .. } = at;
    if req.ctx.login.is_none() {
        let cookie = headers.get(header::COOKIE).and_then(|v| v.to_str().ok());
        let res = login_redirect::unauthorized_to_login(&req, cookie);
        return if login_no_store { res.map(login_redirect::no_cache) } else { res };
    }
    req.ctx.localized = true;
    let req = &req;
    let shell = Shell::load(req).await?;
    if at.reject_student_view {
        if let Some(wrap) = context_layout(req, &shell, headers, at).await? {
            return gp::reject_student_view_in(req, &shell, headers, wrap, tab).await;
        }
        return crate::routes::users::reject_student_view_page(req, &shell, headers).await;
    }
    let mut res = match ctx {
        None if no_context => gp::render_unauthorized_no_context_in_tab(req, &shell, headers, tab).await,
        // bare `/files/:id/...`: `get_context` makes the viewer the context
        None => {
            let me = req.ctx.login.as_ref().map_or(0, |l| l.user.id);
            gp::render_unauthorized_user_context(req, &shell, headers, me).await
        }
        Some(("Course", id)) => {
            let load = crate::page::context::LoadOpts { defer_badge: no_badge, ..Default::default() };
            let course = CourseShell::load_opts(req, &shell, id, &[], load).await?;
            let opts = crate::routes::discussions::pages::CourseUnauthOpts { active_tab: tab, js_env_from_view, ..Default::default() };
            crate::routes::discussions::pages::render_course_unauthorized(req, &shell, course, headers, opts).await
        }
        Some(("Group", id)) => {
            let group = crate::page::GroupShell::load(req, &shell, id, &[]).await?;
            let public = group.group.is_public.unwrap_or(false).then(|| group.group.name.clone().unwrap_or_default());
            gp::render_unauthorized_page(
                req,
                &shell,
                headers,
                Box::new(move |p| Page { js_env_from_view, ..group.page(p) }),
                public.as_deref(),
                tab,
                false,
            )
            .await
        }
        Some(("User", id)) => {
            let pool = req.ctx.app.db.default_pool();
            let Some(user) = canvas_db::users::profile(pool, id).await? else {
                // `get_context`'s `api_find(User.active, ..)`
                return Err(Fallback::NOT_FOUND);
            };
            gp::render_unauthorized_in_user(req, &shell, headers, id, user.short_name(), tab).await
        }
        Some(("Account", id)) => gp::render_unauthorized_in_account(req, &shell, headers, id, tab).await,
        Some(("AssessmentQuestion", _)) => {
            let layout = context_layout(req, &shell, headers, at).await?;
            let wrap = Box::new(move |p: Page| {
                let p = match layout {
                    Some(l) => l(p),
                    None => p,
                };
                Page { js_env_from_view, ..p }
            });
            gp::render_unauthorized_page(req, &shell, headers, wrap, None, tab, false).await
        }
        Some((kind, _)) => Err(unknown_context_kind(kind)),
    }?;
    if page_no_cache && res.status() == StatusCode::UNAUTHORIZED {
        let h = res.headers_mut();
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        h.remove(header::PRAGMA);
        h.remove("content-security-policy");
    }
    Ok(res)
}

/// The 404 page in `at`'s context, after the action's `get_context`.
async fn render_not_found_at(req: &crate::page::Req, headers: &axum::http::HeaderMap, at: ErrorAt) -> Result<Response, Fallback> {
    let shell = load_shell(req).await?;
    let layout = context_layout(req, &shell, headers, at).await?;
    let legacy_math = at.legacy_math;
    let layout = layout.map(|l| -> Box<dyn FnOnce(crate::page::Page) -> crate::page::Page + Send> {
        Box::new(move |p| {
            let mut p = l(p);
            p.legacy_math |= legacy_math;
            p
        })
    });
    // the `js_env` the action set before its `find` raised stays on the page
    let env = crate::after_write::take_page().map(|p| p.env).unwrap_or_default();
    render_not_found(req, Some(&shell), headers, NotFound { layout, active_tab: at.tab, env }).await
}

/// A respond_to block can save before negotiating a format. Use the
/// action's existing context and never re-dispatch that request.
pub async fn not_acceptable_after_write(
    ctx: crate::ctx::Ctx,
    parts: &Parts,
    at: ErrorAt,
) -> Result<Response, Fallback> {
    let mut req = crate::page::Req::new(ctx, parts);
    render_not_acceptable_at(&mut req, &parts.headers, at)
        .await
        .map_err(Fallback::after_write)
}

/// The 406 page in `at`'s context, after the action's `get_context`.
pub async fn render_not_acceptable_at(
    req: &mut crate::page::Req,
    headers: &axum::http::HeaderMap,
    at: ErrorAt,
) -> Result<Response, Fallback> {
    render_not_acceptable_with_env(req, headers, at, None).await
}

/// [`render_not_acceptable_at`], keeping the RCE env a controller built
/// before the feed replaced its user.
async fn render_not_acceptable_with_env(
    req: &mut crate::page::Req,
    headers: &axum::http::HeaderMap,
    at: ErrorAt,
    initial_env_shell: Option<Box<crate::page::Shell>>,
) -> Result<Response, Fallback> {
    // the context loads as `get_context` did, under the request's own format
    req.html_format = html_request(req, headers);
    let shell = load_shell(req).await?;
    let layout = context_layout(req, &shell, headers, at).await?;
    let layout = if let Some(initial) = initial_env_shell {
        use super::rce::{RceInputs, RceContext, insert_rce_js_env};
        let mut env = serde_json::Map::new();
        insert_rce_js_env(&mut env, &RceInputs {
            pool: req.ctx.app.db.default_pool(),
            test_mode: req.ctx.app.test_mode,
            domain: &req.host,
            has_user: !initial.anonymous,
            context: RceContext::None,
            account_chain: None,
        }).await?;
        let before: Box<dyn FnOnce(crate::page::Page) -> crate::page::Page + Send> = Box::new(move |p| {
            let mut p = match layout { Some(f) => f(p), None => p };
            p.env = env;
            p.initial_env_shell = Some(initial);
            p.context_in_env = false;
            if let Some(course) = p.context.as_mut().and_then(|c| c.course.as_mut()) {
                course.features.clear();
            }
            p
        });
        Some(before)
    } else {
        layout
    };
    render_not_acceptable(req, Some(&shell), headers, NotFound { layout, active_tab: at.tab, ..NotFound::default() }).await
}

/// The 422 page (`ActiveRecord::RecordInvalid`) in `at`'s context.
pub async fn render_unprocessable_at(
    req: &mut crate::page::Req,
    headers: &axum::http::HeaderMap,
    at: ErrorAt,
) -> Result<Response, Fallback> {
    req.html_format = html_request(req, headers);
    let shell = load_shell(req).await?;
    let layout = context_layout(req, &shell, headers, at).await?;
    let nf = NotFound { layout, active_tab: at.tab, ..NotFound::default() };
    render_unreported(req, Some(&shell), headers, nf, StatusCode::UNPROCESSABLE_ENTITY).await
}

/// `require_registered_user`'s `shared/registration_incomplete` (401): the
/// email to confirm, and a link to re-send the confirmation to the user's
/// first unretired channel.
async fn render_registration_incomplete(req: &crate::page::Req, headers: &axum::http::HeaderMap) -> Result<Response, Fallback> {
    let _ = headers;
    let shell = crate::page::Shell::load(req).await?;
    let l = shell.locale.as_str();
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let email = canvas_db::users::email(pool, me).await?.unwrap_or_default();
    let cc = canvas_db::confirmations_store::default_channel(pool, me).await?;
    let link = match cc {
        Some(cc) => format!("/confirmations/{me}/re_send/{}", cc.id),
        None => format!("/confirmations/{me}/re_send"),
    };
    let title = crate::i18n::t(l, "shared.registration_incomplete.headings.confirm_email", "Confirm Your Email Address", &[]);
    let wrappers = [
        "<b>\\1</b>".to_string(),
        format!("<a href=\"{link}\" class=\"re_send_confirmation_link\">\\1</a>"),
    ];
    let wrappers: Vec<&str> = wrappers.iter().map(String::as_str).collect();
    let text = crate::i18n::t_wrapped(
        l,
        "shared.registration_incomplete.confirm_email_instructions",
        "Before you can view this page, you need to *verify your email address* (%{email}). Click the link in your email to finish setting up your account. If you don't see the email, **click to re-send it**, and make sure to check your spam box.",
        &[("email", &email)],
        &wrappers,
    );
    let esc = crate::redirect::html_escape(&title);
    let content = format!(
        "\n<div id=\"unauthorized_holder\">\n  <div id=\"unauthorized_message\">\n    <h2 class=\"ui-state-error\">\n      {esc}\n    </h2>\n    <p style=\"font-weight: normal\">\n      {text}\n    </p>\n  </div>\n</div>\n"
    );
    let p = crate::page::Page {
        // the `provide :page_title` block's capture
        title: Some(format!("  {title}\n")),
        // no `before_action` called `js_env`: no head cookie-consent script
        js_env_from_view: true,
        js_bundles: vec!["confirm_email"],
        css_bundles: vec!["unauthorized_message"],
        content,
        ..Default::default()
    };
    let mut res = crate::page::render(req, &shell, p).await?;
    *res.status_mut() = StatusCode::UNAUTHORIZED;
    Ok(crate::routes::auth::login_redirect::halted_before_cache_buster(res))
}

/// The 400 page (`ActionController::ParameterMissing`) in `at`'s context.
async fn render_bad_request_at(
    req: &mut crate::page::Req,
    headers: &axum::http::HeaderMap,
    at: ErrorAt,
) -> Result<Response, Fallback> {
    req.html_format = html_request(req, headers);
    let shell = load_shell(req).await?;
    let layout = context_layout(req, &shell, headers, at).await?;
    let nf = NotFound { layout, active_tab: at.tab, ..NotFound::default() };
    let json = request_format(req) == Some("json");
    let mut res = render_unreported(req, Some(&shell), headers, nf, StatusCode::BAD_REQUEST).await?;
    if json {
        // The non-XHR rescue renders an HTML template with the requested MIME type.
        res.headers_mut().insert(header::CONTENT_TYPE, axum::http::HeaderValue::from_static("application/json; charset=utf-8"));
    }
    Ok(res)
}

/// The unreported 500 page (`ActionView::MissingTemplate` from `render status: :forbidden`)
/// in `at`'s context.
pub async fn render_missing_template_at(
    req: &mut crate::page::Req,
    headers: &axum::http::HeaderMap,
    at: ErrorAt,
) -> Result<Response, Fallback> {
    req.html_format = html_request(req, headers);
    let shell = load_shell(req).await?;
    let layout = context_layout(req, &shell, headers, at).await?;
    let nf = NotFound { layout, active_tab: at.tab, ..NotFound::default() };
    render_unreported(req, Some(&shell), headers, nf, StatusCode::INTERNAL_SERVER_ERROR).await
}

pub async fn load_shell(req: &crate::page::Req) -> Result<crate::page::Shell, Fallback> {
    match req.ctx.login {
        Some(_) => crate::page::Shell::load(req).await,
        None => crate::page::Shell::load_anonymous(req).await,
    }
}

/// A state Rails can't reach, so a Rust bug: answered with Rails' 500 page
/// and its `ErrorReport`, like a template error.
pub fn rust_bug(what: String) -> Fallback {
    let e = minijinja::Error::new(minijinja::ErrorKind::InvalidOperation, what);
    Fallback::template_error("rust", &e)
}

/// A handler noted an [`ErrorAt`] context kind no error page renders.
fn unknown_context_kind(kind: &str) -> Fallback {
    rust_bug(format!("error page in a {kind} context"))
}

/// `@context`'s layout for an error page at `at`.
pub async fn context_layout(
    req: &crate::page::Req,
    shell: &crate::page::Shell,
    headers: &axum::http::HeaderMap,
    at: ErrorAt,
) -> Result<Option<Box<dyn FnOnce(crate::page::Page) -> crate::page::Page + Send>>, Fallback> {
    use crate::page::{AccountShell, CourseShell, GroupShell};
    Ok(match at.ctx {
        None => None,
        Some(("Course", id)) => {
            let load = crate::page::context::LoadOpts {
                any_root: true,
                horizon: true,
                defer_badge: at.no_badge,
                k5: at.allow_k5,
                ..Default::default()
            };
            let c = CourseShell::load_opts(req, shell, id, &[], load).await?;
            let student_view_button =
                (at.student_view && c.can("use_student_view")).then(|| format!("/courses/{id}/student_view/1"));
            Some(Box::new(move |p| c.page(crate::page::Page { student_view_button, ..p })))
        }
        Some(("Group", id)) => {
            let g = GroupShell::load_any_root(req, shell, id, &[]).await?;
            Some(Box::new(move |p| g.page(p)))
        }
        Some(("Account", id)) => {
            let a = if id == shell.site_admin {
                AccountShell::load_site_admin(req, shell, &[]).await?
            } else {
                AccountShell::load_any_root(req, shell, id, &[]).await?
            };
            Some(Box::new(move |p| a.page(p)))
        }
        // an XHR's error is JSON: no layout to build
        Some(_) if is_xhr(headers) => None,
        // the viewer as `@context` (`get_context` on `/files/:id`), which
        // `js_env` names as `current_context`
        Some(("User", id)) if id == shell.user.id && !shell.anonymous => {
            let current = serde_json::json!({
                "id": id.to_string(),
                "name": shell.user.name,
                "type": "User",
                "url": format!("{}/about/{id}", shell.base_url),
            });
            let zone = shell.user.time_zone.as_deref().and_then(crate::time_parse::known_zone);
            if let Some(z) = &zone {
                crate::page::layout::preflight_zone(&z.iana)?;
            }
            Some(Box::new(move |mut p: crate::page::Page| {
                if let Some(z) = zone {
                    p.env.insert("CONTEXT_TIMEZONE".into(), serde_json::json!(z.iana));
                }
                crate::page::Page {
                    user_current_context: Some(current),
                    context_asset: Some(format!("user_{id}")),
                    context_in_env: true,
                    ..p
                }
            }))
        }
        Some(("User", id)) if !shell.anonymous => {
            let user = canvas_db::auth_rows::find_user(req.ctx.app.db.default_pool(), id)
                .await?.ok_or(Fallback::NOT_FOUND)?;
            let current = serde_json::json!({
                "id": id.to_string(), "name": user.name, "type": "User",
                "url": format!("{}/users/{id}", shell.base_url),
            });
            Some(Box::new(move |p| crate::page::Page {
                user_current_context: Some(current),
                context_asset: Some(format!("user_{id}")),
                context_in_env: true,
                ..p
            }))
        }
        // `files` under `/assessment_questions/:id`: a context with no
        // tabs, crumbs or time zone
        Some(("AssessmentQuestion", id)) if at.robots_noindex => {
            // FilesController#show keeps the asset but skips the context crumb.
            Some(Box::new(move |p: crate::page::Page| crate::page::Page {
                context_asset: Some(format!("assessment_question_{id}")),
                context_in_env: true,
                ..p
            }))
        }
        Some(("AssessmentQuestion", id)) => {
            let pool = req.ctx.app.db.default_pool();
            let name = canvas_db::files_store::assessment_question_name(pool, id).await?.ok_or(Fallback::NOT_FOUND)?;
            let current = serde_json::json!({
                "id": id.to_string(),
                "name": name,
                "type": "AssessmentQuestion",
                "url": format!("{}/assessment_questions/{id}", shell.base_url),
            });
            Some(Box::new(move |p: crate::page::Page| crate::page::Page {
                user_current_context: Some(current),
                context_asset: Some(format!("assessment_question_{id}")),
                context_in_env: true,
                ..p
            }))
        }
        Some((kind, _)) => return Err(unknown_context_kind(kind)),
    })
}

/// `why` as the sentinel [`rescue`] answers, if it is one.
pub fn rescued(why: &str) -> Option<&'static str> {
    [
        Fallback::NOT_FOUND.0,
        Fallback::UNAUTHORIZED.0,
        Fallback::INVALID_PAGE.0,
        Fallback::LOGIN_REQUIRED.0,
        Fallback::NO_ROUTE.0,
        Fallback::UNKNOWN_FORMAT.0,
        Fallback::NOT_FOUND_MESSAGE.0,
        Fallback::PARAMETER_MISSING.0,
        Fallback::RECORD_INVALID.0,
        Fallback::REGISTRATION_INCOMPLETE.0,
    ]
        .into_iter()
        .find(|s| *s == why)
}

/// Routing errors occur outside the session middleware, even on a POST.
pub(crate) async fn routing_error(app: &AppState, parts: Parts, body: Body) -> Response {
    // the router raises before any controller filter: no session or
    // CSRF cookies, and no session id to log
    let rc = parts.extensions.get::<crate::request_context::RequestContext>().cloned();
    let mut req = axum::extract::Request::from_parts(parts, body);
    if let Some(slot) = req.extensions_mut().remove::<crate::session_sync::UserIdSlot>() {
        slot.forget();
    }
    let mut res = crate::routes::chrome::routing_not_found_route(axum::extract::State(app.clone()), req).await;
    res.headers_mut().remove(header::SET_COOKIE);
    if let Some(rc) = rc {
        rc.forget_session_id();
    }
    res
}

/// Render the controller error at the [`ErrorAt`] the handler noted.
pub async fn rescue(app: &AppState, parts: Parts, body: Body, why: &'static str) -> Response {
    use axum::response::IntoResponse;
    let at = crate::after_write::take_error_at().unwrap_or_default();
    if why == Fallback::NO_ROUTE.0 {
        if parts.method == axum::http::Method::POST && parts.headers.contains_key("x-http-method-override") {
            // `Rack::MethodOverride` reads the header too
            return crate::api::method_override(app, parts, body).await;
        }
        return routing_error(app, parts, body).await;
    }
    let bytes = match crate::api::read_param_body(&parts, body).await {
        Ok(bytes) => bytes,
        Err(res) => return res,
    };
    let enc = crate::api::Encoding::from_headers(&parts.headers);
    let api = parts.uri.path().starts_with("/api/");
    if why == Fallback::LOGIN_REQUIRED.0 {
        return login_required(app, parts, bytes, enc, api).await;
    }
    if why == Fallback::UNKNOWN_FORMAT.0 || why == Fallback::PARAMETER_MISSING.0 || why == Fallback::RECORD_INVALID.0 {
        let status = match why {
            w if w == Fallback::PARAMETER_MISSING.0 => StatusCode::BAD_REQUEST,
            w if w == Fallback::RECORD_INVALID.0 => StatusCode::UNPROCESSABLE_ENTITY,
            _ => StatusCode::NOT_ACCEPTABLE,
        };
        if api {
            return crate::api::ApiError::Status(status).render(enc);
        }
        let headers = parts.headers.clone();
        return crate::page::serve_error_page(app.clone(), parts, bytes, move |mut req| async move {
            // DiscussionTopicsController runs rce_js_env before the feed
            // resolves its viewer. The surrounding layout uses the new user.
            let initial = if req.path.starts_with("/feeds/forums/") && html_request(&req, &headers) {
                Some(Box::new(load_shell(&req).await?))
            } else {
                None
            };
            if let Some(user) = at.feed_user {
                super::feed_problem::set_user(&mut req, user).await?;
            }
            match status {
                StatusCode::BAD_REQUEST => render_bad_request_at(&mut req, &headers, at).await,
                StatusCode::UNPROCESSABLE_ENTITY => render_unprocessable_at(&mut req, &headers, at).await,
                _ => render_not_acceptable_with_env(&mut req, &headers, at, initial).await,
            }
        })
        .await;
    }
    if why == Fallback::REGISTRATION_INCOMPLETE.0 {
        let headers = parts.headers.clone();
        return crate::page::serve_error_page(app.clone(), parts, bytes, move |req| async move {
            if api {
                let locale = crate::api::locale::infer(&req.ctx, crate::api::locale::Context::None).await?;
                let message = crate::i18n::t(
                    &locale, "errors.registration_incomplete",
                    "You need to confirm your email address before you can view this page", &[],
                );
                return Ok(enc.render(StatusCode::UNAUTHORIZED, serde_json::json!({
                    "status": "unauthorized", "message": message,
                })));
            }
            render_registration_incomplete(&req, &headers).await
        })
        .await;
    }
    if why == Fallback::NOT_FOUND_MESSAGE.0 {
        // a bare `render template:` renders the HTML page for an API request too
        let headers = parts.headers.clone();
        return crate::page::serve_error_page(app.clone(), parts, bytes, move |req| async move {
            render_404_message_at(&req, &headers, at).await
        })
        .await;
    }
    let not_found = why != Fallback::UNAUTHORIZED.0;
    if api {
        // `rescue_action_in_api`
        return match why {
            w if w == Fallback::INVALID_PAGE.0 => crate::api::ApiError::Status(StatusCode::NOT_FOUND).render(enc),
            w if w == Fallback::NOT_FOUND.0 => crate::api::ApiError::NotFound.render(enc),
            _ => match logged_in(app, &parts).await {
                Ok(user) => json_unauthorized(enc, user, true),
                Err(response) => response,
            },
        };
    }
    let headers = parts.headers.clone();
    let format = authorization_format(&parts);
    crate::page::serve_error_page(app.clone(), parts, bytes, move |mut req| async move {
        if let Some(user) = at.feed_user {
            super::feed_problem::set_user(&mut req, user).await?;
        }
        let mut res = if not_found {
            render_not_found_at(&req, &headers, at).await?
        } else {
            match format {
                Some("html" | "pdf") => render_unauthorized(req, &headers, at).await?,
                Some("zip") => {
                    // `url_for(path_params)` drops the format and query.
                    let path = req.path.strip_suffix(".zip").unwrap_or(&req.path);
                    crate::redirect::found(&format!("{}{path}", req.base_url()))
                }
                _ => {
                    let response = if format == Some("json") && at.reject_student_view && req.ctx.login.is_some() {
                        // `render_json_unauthorized` with `reject_student_view_student`'s message
                        let locale = crate::api::locale::infer(&req.ctx, crate::api::locale::Context::None).await?;
                        let msg = crate::i18n::t(
                            locale.as_str(),
                            "application.errors.student_view_unauthorized",
                            "You cannot access this functionality in student view.",
                            &[],
                        );
                        json_unauthorized_headers(enc.render(
                            StatusCode::UNAUTHORIZED,
                            serde_json::json!({ "status": "unauthorized", "errors": [{ "message": msg }] }),
                        ))
                    } else if format == Some("json") {
                        json_unauthorized(enc, req.ctx.login.is_some(), false)
                    } else {
                        crate::routes::auth::login_redirect::no_cache(
                            (StatusCode::UNAUTHORIZED, "Unauthorized").into_response(),
                        )
                    };
                    finish_layoutless_session(&req, &headers);
                    // `respond_to` picked the format from the Accept header
                    let mut response = response;
                    if crate::page::page_suffix(&req.path).is_none() && !req.params.has("format") {
                        response.headers_mut().insert(header::VARY, axum::http::HeaderValue::from_static("Accept"));
                    }
                    response
                }
            }
        };
        if at.robots_noindex {
            res.headers_mut().insert("x-robots-tag", axum::http::HeaderValue::from_static("noindex, nofollow"));
        }
        Ok(res)
    })
    .await
}

/// An action can reject the request before the normal context was built.
/// Reuse a completed login to avoid consuming remember-me credentials twice.
async fn logged_in(app: &AppState, parts: &Parts) -> Result<bool, Response> {
    if let Some(user) = crate::after_write::who_user() {
        return Ok(user.is_some());
    }
    crate::ctx::Ctx::build(app, parts).await.map(|ctx| ctx.login.is_some()).map_err(IntoResponse::into_response)
}

/// `redirect_to_login`: `format.json` (the API, or a request whose format is JSON)
/// renders `render_json_unauthorized` without `set_no_cache_headers`; HTML
/// with nobody logged in stores the location and redirects with a warning.
async fn login_required(app: &AppState, parts: Parts, bytes: Bytes, enc: crate::api::Encoding, api: bool) -> Response {
    let headers = parts.headers.clone();
    let format = authorization_format(&parts);
    let json_format = format == Some("json");
    if api || json_format {
        let user = match logged_in(app, &parts).await {
            Ok(user) => user,
            Err(response) => return response,
        };
        let mut res = if user {
            crate::api::ApiError::Unauthorized.render(enc)
        } else {
            crate::api::ApiError::Unauthenticated.render(enc)
        };
        let h = res.headers_mut();
        if user {
            h.remove(header::PRAGMA);
            h.remove(header::CACHE_CONTROL);
        } else if !api {
            h.remove(header::WWW_AUTHENTICATE);
            if !crate::routes::has_session_cookie(&headers)
                && let Some(rc) = parts.extensions.get::<crate::request_context::RequestContext>()
            {
                rc.forget_session_id();
            }
        }
        return res;
    }
    let cookie = headers.get(header::COOKIE).and_then(|v| v.to_str().ok()).map(str::to_string);
    crate::page::serve_error_page(app.clone(), parts, bytes, move |req| async move {
        if !matches!(format, Some("html" | "pdf")) {
            let mut res = (StatusCode::UNAUTHORIZED, "Unauthenticated").into_response();
            fresh_cache_headers(&mut res);
            finish_layoutless_session(&req, &headers);
            return Ok(res);
        }
        crate::routes::auth::login_redirect::redirect_to_login(&req, cookie.as_deref())
    })
    .await
}

pub fn is_xhr(headers: &axum::http::HeaderMap) -> bool {
    headers
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"))
}

/// AuthenticationMethods#invalidate_session runs before get_context.
/// Use the fresh session to render the error without authenticating again.
pub(crate) async fn invalidate_session(ctx: crate::ctx::Ctx, parts: &Parts, body: &[u8]) -> Response {
    use crate::api::error_report;
    const CLASS: &str = "AuthenticationMethods::LoggedOutError";
    let pool = ctx.app.db.default_pool();
    let slot = parts.extensions.get::<crate::session_sync::UserIdSlot>();
    let remember = crate::routes::auth::login::destroy_remember_me_cookie(pool, &parts.headers, slot).await;
    if let Some(slot) = slot {
        slot.forget();
    }
    let mut res = if ctx.api {
        let routed = error_report::route_path_parameters(parts);
        let content_type = parts.headers.get(header::CONTENT_TYPE).and_then(|h| h.to_str().ok());
        let params = error_report::inspect_body(content_type, body);
        let raised = error_report::Raised {
            class: CLASS, message: CLASS, response_code: 401, meta_headers: "",
            path_parameters: &routed.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect::<Vec<_>>(),
            request_parameters: params.as_deref().unwrap_or("{}"), json: true,
        };
        let who = error_report::Who { user_id: None, account_id: ctx.domain_root_account.id };
        let id = error_report::log_for(pool, ctx.clock.now_naive(), &who, parts, &raised,
            &error_report::request_context_id()).await.ok();
        let mut json = serde_json::json!({"errors": [{"message": "An error occurred.", "error_code": "unauthorized"}]});
        if let Some(id) = id {
            json["error_report_id"] = id.into();
        }
        let mut res = crate::api::Encoding::from_headers(&parts.headers).render(StatusCode::UNAUTHORIZED, json);
        res.headers_mut().append(header::SET_COOKIE, SessionHash::default().to_set_cookie(
            &ctx.app.cookie_key, ctx.clock.now().timestamp()));
        res
    } else if authorization_format(parts) == Some("json") {
        let raise = crate::after_write::PageRaise {
            class: CLASS.into(), message: CLASS.into(), meta_headers: String::new(), team: "unknown".into(), in_context: false,
        };
        let req = crate::page::Req::from_parts(ctx, parts);
        let at = ErrorAt { before_format: true, ..Default::default() };
        render_raised_page(req, parts.clone(), body, raise, &[], false, Some(at))
            .await.unwrap_or_else(|_| crate::api::failsafe())
    } else {
        let req = crate::page::Req::from_parts(ctx, parts);
        crate::routes::auth::login_redirect::redirect_to_login(&req, None).unwrap_or_else(|_| crate::api::failsafe())
    };
    res.headers_mut().remove(header::PRAGMA);
    res.headers_mut().insert(header::CACHE_CONTROL, crate::after_write::raised_cache_control());
    if let Some(cookie) = remember {
        res.headers_mut().append(header::SET_COOKIE, cookie);
    }
    res
}

/// The two login filters share HTML/PDF and JSON negotiation. An XHR
/// with an explicit HTML format becomes JS in `fix_xhr_requests`, but a
/// wildcard still selects the first branch of `respond_to`.
fn authorization_format(parts: &Parts) -> Option<&'static str> {
    use crate::api::format::{Format, negotiate};
    let path = match parts.uri.path().rsplit('/').next()?.rsplit_once('.') {
        Some((_, ext)) if super::page_suffix(parts.uri.path()).is_some() => Format::Other(ext),
        Some((_, ext @ ("json" | "pdf" | "html" | "zip" | "js" | "txt"))) => Format::Other(ext),
        _ => Format::None,
    };
    let choice = negotiate(&parts.headers, path, &["html", "pdf", "zip", "json"]);
    if choice == Some("html") && is_xhr(&parts.headers)
        && !parts.headers.get(header::ACCEPT).is_some_and(|v| v.as_bytes().starts_with(b"*/*"))
        && crate::api::Params::from_query(parts.uri.query().unwrap_or("")).get("html_xhr").is_none()
    {
        return None;
    }
    choice
}

/// `render_json_unauthorized` and `render_unauthorized_action`'s
/// `set_no_cache_headers`: 403 for a user, else 401 (with `WWW-Authenticate`
/// on the API).
pub fn json_unauthorized(enc: crate::api::Encoding, user: bool, api: bool) -> Response {
    let res = if user {
        crate::api::ApiError::Unauthorized.render(enc)
    } else {
        let mut res = crate::api::ApiError::Unauthenticated.render(enc);
        if !api {
            res.headers_mut().remove(header::WWW_AUTHENTICATE);
        }
        res
    };
    json_unauthorized_headers(res)
}

pub fn json_unauthorized_headers(mut res: Response) -> Response {
    use axum::http::HeaderValue;
    let h = res.headers_mut();
    h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

/// `shared/errors/404_message.html.erb`'s body, two leading blank lines
/// included: `heading` is escaped HTML, `extra` the `<p>` lines under it.
pub fn not_found_content(heading: &str, extra: &str) -> String {
    format!("\n\n<div>\n  <div id=\"not_found_root\"></div>\n\n<div class=\"ic-Error-page\">\n  <h1>{heading}</h1>\n{extra}</div>\n</div>\n")
}
