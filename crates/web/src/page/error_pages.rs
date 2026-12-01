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
            Some(l) => canvas_db::chrome_counts::user_email(req.ctx.app.db.default_pool(), l.user.id).await?.unwrap_or_default(),
            None => String::new(),
        };
        let content = format!(
            r##"<div style="width: 400px; margin-left: auto; margin-right: auto; margin-top: 50px;">
  <h2>Page Error</h2>
  <p>There was a problem with your last request.  You may have tried to perform an action after a long period of inactivity.  If that&#39;s the case, try going back, reloading the page you were working on, and resubmitting.  If not, please let us know what you were doing when the error happened.</p>
  <a href="#" style="font-size: 1.2em;" class="submit_error_link discussion-topic">Click here to tell us what happened</a>

{}

</div>
"##,
            error_form("AUT", &url, roles.as_deref(), Some(email.as_str()).filter(|e| !e.is_empty()))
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
            Some(l) => canvas_db::chrome_counts::user_email(req.ctx.app.db.default_pool(), l.user.id).await?.unwrap_or_default(),
            None => String::new(),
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
            error_form("500", &url, roles.as_deref(), Some(email.as_str()).filter(|e| !e.is_empty()))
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
