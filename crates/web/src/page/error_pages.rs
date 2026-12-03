//! `ApplicationController#render_rescue_action` for
//! `ActionController::InvalidAuthenticityToken` on a non-API request: the
//! `AUT` answer. `session[:last_error_id]` is set (to nil: the exception
//! writes no `ErrorReport`), so the session cookie is rewritten.

use axum::body::{Body, Bytes};
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::Response;

use crate::AppState;
use crate::api::Fallback;
use crate::routes::auth::session_cookie::{SessionHash, SessionVal};

/// The `submit_error_form` partial (`shared/errors/_error_form`). `email` is
/// the field's `value`; `None` renders no attribute (`@current_user.email` nil).
pub fn error_form(category: &str, url: &str, roles: Option<&str>, email: Option<&str>) -> String {
    let esc = crate::redirect::html_escape;
    let (label, roles) = match roles {
        Some(r) => (
            "Email (optional):",
            format!(
                "\n      <input value=\"{}\" autocomplete=\"off\" type=\"hidden\" name=\"error[user_roles]\" id=\"error_user_roles\" />",
                esc(r)
            ),
        ),
        None => ("Email (required):", String::new()),
    };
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
    <button type="submit" class="btn">Send Comments</button>
  </div>
</form>
"##,
        url = esc(url),
    )
}

/// The `AUT` answer for `parts` (a request whose CSRF token didn't match).
pub async fn invalid_authenticity(app: AppState, parts: Parts, body: Bytes) -> Response {
    let h = |n: &str| parts.headers.get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
    let xhr = h("x-requested-with").is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let csrf_cookie = parts
        .headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|c| c.trim().strip_prefix("_csrf_token=").map(str::to_string));
    let accept = h("accept").unwrap_or_default();
    // `request.xhr? || request.format == :text` first, then a blank
    // `_csrf_token` cookie (the `needs_cookies` redirect and `reset_session`)
    if accept.starts_with("text/plain") {
        return crate::proxy::forward_parts(&app, parts, Body::from(body), "CSRF token").await;
    }
    if xhr {
        let app2 = app.clone();
        let parts2 = parts.clone();
        return crate::page::serve_error_page(app2, parts, body, move |req| async move {
            let mut res = crate::api::Encoding::default().render(
                StatusCode::UNPROCESSABLE_ENTITY,
                serde_json::json!({ "errors": { "base": "Unexpected error, ID: unknown" }, "status": "AUT" }),
            );
            last_error_id(&req.ctx, &parts2, &mut res)?;
            Ok(res)
        })
        .await;
    }
    if csrf_cookie.is_none_or(|c| c.is_empty()) {
        return crate::proxy::forward_parts(&app, parts, Body::from(body), "CSRF token").await;
    }
    let parts2 = parts.clone();
    crate::page::serve_error_page(app, parts, body, move |mut req| async move {
        // the template renders as HTML whatever the request's format
        let json_request = !req.html_format;
        req.html_format = true;
        let shell = match req.ctx.login {
            Some(_) => crate::page::Shell::load(&req).await?,
            None => crate::page::Shell::load_anonymous(&req).await?,
        };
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
        let page = crate::page::Page {
            title: Some("Session Timeout".into()),
            js_bundles: vec!["error_form"],
            env,
            content,
            js_env_from_view: json_request,
            ..crate::page::Page::default()
        };
        let mut res = crate::page::render(&req, &shell, page).await?;
        *res.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
        last_error_id(&req.ctx, &parts2, &mut res)?;
        Ok(res)
    })
    .await
}

/// `session[:last_error_id] = nil`: the session cookie, rewritten.
fn last_error_id(ctx: &crate::ctx::Ctx, parts: &Parts, res: &mut Response) -> Result<(), Fallback> {
    let Some(key) = ctx.app.cookie_key.as_ref() else {
        return Err(Fallback("no session cookie key"));
    };
    let now = ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers_with_expiry(key, &parts.headers, now, ctx.session_expire_after);
    sess.set("last_error_id", SessionVal::Nil);
    res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now));
    Ok(())
}

/// `rescue_action_in_public` for an exception an HTML action raised: the
/// `ErrorReport` row, `session[:last_error_id]`, and the 500 page
/// (`shared/errors/500_message` in the application layout). An XHR or
/// `text` request (`render_xhr_exception`) goes to Rails, before any write.
pub async fn exception_page(
    app: AppState,
    parts: Parts,
    body: Bytes,
    class: &'static str,
    message: String,
    meta_headers: &'static str,
    path_parameters: &'static [(&'static str, &'static str)],
) -> Response {
    let h = |n: &str| parts.headers.get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
    let xhr = h("x-requested-with").is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    if h("accept").is_some_and(|a| a.starts_with("text/plain")) {
        return crate::proxy::forward_parts(&app, parts, Body::from(body), "exception page for format text").await;
    }
    let parts2 = parts.clone();
    let request_parameters = crate::api::error_report::inspect_form(&body);
    crate::page::serve_exception_page(app, parts, body, move |mut req| async move {
        let json_request = !req.html_format;
        if xhr {
            // `render_xhr_exception`: the report's id in a JSON body
            let routed = crate::api::error_report::route_path_parameters(&parts2);
            let path_parameters: Vec<(&str, &str)> = if path_parameters.is_empty() {
                routed.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
            } else {
                path_parameters.to_vec()
            };
            let raised = crate::api::error_report::Raised {
                class,
                message: &message,
                response_code: 500,
                meta_headers,
                path_parameters: &path_parameters,
                request_parameters: &request_parameters,
                json: json_request,
            };
            let rcid = crate::api::error_report::request_context_id();
            let id = crate::api::error_report::log(&req.ctx, &parts2, &raised, &rcid).await?;
            let mut res = crate::api::Encoding::default().render(
                StatusCode::INTERNAL_SERVER_ERROR,
                serde_json::json!({ "errors": { "base": format!("Unexpected error, ID: {id}") }, "status": "500 Internal Server Error" }),
            );
            let Some(key) = req.ctx.app.cookie_key.as_ref() else {
                return Err(Fallback("no session cookie key"));
            };
            let now = req.ctx.clock.now().timestamp();
            let mut sess = SessionHash::from_headers_with_expiry(key, &parts2.headers, now, req.ctx.session_expire_after);
            sess.set("last_error_id", SessionVal::Int(id));
            res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now));
            return Ok(res);
        }
        req.html_format = true;
        let shell = match req.ctx.login {
            Some(_) => crate::page::Shell::load(&req).await?,
            None => crate::page::Shell::load_anonymous(&req).await?,
        };
        let url = format!("{}://{}{}", req.scheme, req.host, req.fullpath);
        let roles = req.ctx.login.as_ref().map(|_| shell.roles().join(","));
        let email = match req.ctx.login.as_ref() {
            Some(l) => canvas_db::chrome_counts::user_email(req.ctx.app.db.default_pool(), l.user.id).await?,
            None => Some(String::new()),
        };
        let content = format!(
            r##"<div class="ic-Error-page">
  <img class="ic-Error-img" role="presentation" alt="" aria-hidden="true" src="/images/500_pageerror.svg">
  <h1>Page Error</h1>
  <p>Something broke unexpectedly.
  <br>If you have a moment, <a href="#" class="submit_error_link">click here to tell us what happened</a>.</p>
  <div class="ic-Error-form">
    
{}

  </div>
</div>
"##,
            error_form("500", &url, roles.as_deref(), email.as_deref())
        );
        // a non-HTML request renders the template with an empty `js_env`
        let mut env = serde_json::Map::new();
        if !json_request {
            env.insert("SENTRY_BOOT_MESSAGE".into(), "Invalid authenticity token on post".into());
        }
        let page = crate::page::Page {
            title: Some("Page Error".into()),
            body_classes: vec!["full-width"],
            js_bundles: vec!["error_form"],
            env,
            content,
            js_env_from_view: json_request,
            ..crate::page::Page::default()
        };
        let mut res = crate::page::render(&req, &shell, page).await?;
        *res.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
        // the page is rendered (it never shows the id): write the report
        let routed = crate::api::error_report::route_path_parameters(&parts2);
        let path_parameters: Vec<(&str, &str)> = if path_parameters.is_empty() {
            routed.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
        } else {
            path_parameters.to_vec()
        };
        let raised = crate::api::error_report::Raised {
            class,
            message: &message,
            response_code: 500,
            meta_headers,
            path_parameters: &path_parameters,
            request_parameters: &request_parameters,
            json: json_request,
        };
        let rcid = crate::api::error_report::request_context_id();
        let id = crate::api::error_report::log(&req.ctx, &parts2, &raised, &rcid).await?;
        let Some(key) = req.ctx.app.cookie_key.as_ref() else {
            return Err(Fallback("no session cookie key"));
        };
        let now = req.ctx.clock.now().timestamp();
        let mut sess = SessionHash::from_headers_with_expiry(key, &parts2.headers, now, req.ctx.session_expire_after);
        sess.set("last_error_id", SessionVal::Int(id));
        res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now));
        Ok(res)
    })
    .await
}

/// `rescue_action_in_public` for a `RecordNotFound` an HTML action raised
/// before it had a context (`get_context` found no such course): no
/// `ErrorReport` (404s write none), `session[:last_error_id] = nil`, and
/// `shared/errors/404_message` in the application layout, or for an XHR
/// `render_xhr_exception`'s JSON.
pub async fn not_found_page(
    req: &crate::page::Req,
    headers: &axum::http::HeaderMap,
    active_tab: Option<&'static str>,
) -> Result<Response, Fallback> {
    use axum::http::HeaderValue;
    let hv = |n: header::HeaderName| headers.get(n).and_then(|v| v.to_str().ok());
    // `send_broken_content!` reads the referer
    if hv(header::REFERER).is_some() {
        return Err(Fallback("404 page with a referer"));
    }
    if req.ctx.session.as_ref().is_some_and(|s| s.page_state_besides_flash || s.require_terms) {
        return Err(Fallback("404 page session state"));
    }
    let key = req.ctx.app.cookie_key.as_ref().ok_or(Fallback("404 page without a cookie key"))?;
    let now = req.ctx.clock.now().timestamp();
    let mut sess = match req.ctx.session {
        Some(_) => SessionHash::from_headers_with_expiry(key, headers, now, req.ctx.session_expire_after),
        None => SessionHash::default(),
    };
    let xhr = headers
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let mut res = if xhr {
        crate::api::Encoding::default().render(
            StatusCode::NOT_FOUND,
            serde_json::json!({ "errors": { "base": "Unexpected error, ID: unknown" }, "status": "404 Not Found" }),
        )
    } else {
        let accept = hv(header::ACCEPT).unwrap_or("*/*");
        if !(accept.contains("text/html") || accept.starts_with("*/*")) {
            return Err(Fallback("404 page format"));
        }
        let shell = match req.ctx.login {
            Some(_) => crate::page::Shell::load(req).await?,
            None => crate::page::Shell::load_anonymous(req).await?,
        };
        let l = shell.locale.as_str();
        let mut p = crate::page::Page {
            title: Some(crate::i18n::t(l, "shared.errors.404_message.title", "Page Not Found", &[])),
            js_bundles: vec!["not_found_index"],
            css_bundles: vec!["not_found_index"],
            active_tab,
            content: format!(
                "<div>\n  <div id=\"not_found_root\"></div>\n\n<div class=\"ic-Error-page\">\n  <h1>{}</h1>\n</div>\n</div>",
                crate::redirect::html_escape(&crate::i18n::t(l, "shared.errors.404_message.headings.page", "Page Not Found", &[]))
            ),
            ..Default::default()
        };
        // `js_env(SENTRY_BOOT_MESSAGE: ...) if ActionController::InvalidAuthenticityToken` (always true)
        p.env.insert("SENTRY_BOOT_MESSAGE".into(), serde_json::json!("Invalid authenticity token on post"));
        let mut res = crate::page::render(req, &shell, p).await?;
        *res.status_mut() = StatusCode::NOT_FOUND;
        let h = res.headers_mut();
        // the rescue skips `cache_buster`
        h.insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        h.remove(header::PRAGMA);
        res
    };
    sess.delete("flash");
    res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now));
    res.extensions_mut().insert(crate::page::FlashSwept);
    Ok(res)
}

/// [`not_found_page`] for a `RecordNotFound` raised after `@context` was set
/// (the context exists, a record under it doesn't): the 404 message in the
/// context's layout. `p` is the page as the `before_action`s left it: the
/// context (`CourseShell::page` and the like), their `js_env`, the active
/// tab. The rescue clears the crumbs. HTML only; anything else falls back.
pub async fn not_found_in_context(
    req: &crate::page::Req,
    shell: &crate::page::Shell,
    headers: &axum::http::HeaderMap,
    mut p: crate::page::Page,
) -> Result<Response, Fallback> {
    use axum::http::HeaderValue;
    let hv = |n: header::HeaderName| headers.get(n).and_then(|v| v.to_str().ok());
    if hv(header::REFERER).is_some() {
        return Err(Fallback("404 page with a referer"));
    }
    if req.ctx.session.as_ref().is_some_and(|s| s.page_state_besides_flash || s.require_terms) {
        return Err(Fallback("404 page session state"));
    }
    let accept = hv(header::ACCEPT).unwrap_or("*/*");
    if headers.contains_key("x-requested-with") || !(accept.contains("text/html") || accept.starts_with("*/*")) {
        return Err(Fallback("404 page format"));
    }
    let key = req.ctx.app.cookie_key.as_ref().ok_or(Fallback("404 page without a cookie key"))?;
    let now = req.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers_with_expiry(key, headers, now, req.ctx.session_expire_after);
    let l = shell.locale.as_str();
    p.title = Some(crate::i18n::t(l, "shared.errors.404_message.title", "Page Not Found", &[]));
    p.js_bundles = vec!["not_found_index"];
    p.css_bundles = vec!["not_found_index"];
    p.content = format!(
        "<div>\n  <div id=\"not_found_root\"></div>\n\n<div class=\"ic-Error-page\">\n  <h1>{}</h1>\n</div>\n</div>\n",
        crate::redirect::html_escape(&crate::i18n::t(l, "shared.errors.404_message.headings.page", "Page Not Found", &[]))
    );
    p.env.insert("SENTRY_BOOT_MESSAGE".into(), serde_json::json!("Invalid authenticity token on post"));
    // `clear_crumbs`
    p.crumbs.clear();
    p.crumb_ids.clear();
    p.context_crumbs = 0;
    let mut res = crate::page::render(req, shell, p).await?;
    *res.status_mut() = StatusCode::NOT_FOUND;
    let h = res.headers_mut();
    h.insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    h.remove(header::PRAGMA);
    sess.delete("flash");
    res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now));
    res.extensions_mut().insert(crate::page::FlashSwept);
    Ok(res)
}
