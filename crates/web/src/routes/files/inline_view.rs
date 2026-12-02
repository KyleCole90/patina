//! `POST /assignments/:assignment_id/files/:id/inline_view` (`files#show`
//! with `inline: "1"`): the doc preview's ping that the user viewed a file
//! inline. `fetch` sends it without a CSRF token, so Rails'
//! `verify_authenticity_token` (right after `load_user`) raises and
//! `render_rescue_action` renders `shared/errors/AUT_message` with 422.
//! `InvalidAuthenticityToken` is on ErrorReport's ignore list: no row.

use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::AppState;
use crate::api::Fallback;
use crate::routes::auth::session_cookie::SessionHash;

pub(super) async fn inline_view(State(app): State<AppState>, req: Request) -> Response {
    let headers = req.headers().clone();
    let (parts, body) = req.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 1 << 20).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    // the AUT rescue page renders whatever the format, like other error pages
    crate::page::serve_error_page(app, parts, bytes, move |req| async move {
        let h = |n: &str| headers.get(n).and_then(|v| v.to_str().ok());
        let submitted = [req.params.get("authenticity_token"), h("x-csrf-token")];
        if submitted.iter().any(|t| req.ctx.csrf.accepts(*t)) {
            // the real ping: module progression and an asset access
            return Err(Fallback("inline_view with a CSRF token"));
        }
        // `load_user` ran `masked_authenticity_token` first, so the
        // `_csrf_token` cookie is never blank here: no `needs_cookies` redirect
        let accept = h("accept").unwrap_or("*/*");
        if h("x-requested-with").is_some() || accept.starts_with("text/plain") {
            return Err(Fallback("inline_view xhr or text rescue"));
        }
        if req.ctx.session.as_ref().is_some_and(|s| s.page_state_besides_flash || s.require_terms) {
            return Err(Fallback("inline_view rescue page with session state"));
        }
        let html_format = accept.contains("text/html") || accept.starts_with("*/*");
        let key = req.ctx.app.cookie_key.as_ref().ok_or(Fallback("rescue page without a cookie key"))?;
        let now_ts = req.ctx.clock.now().timestamp();
        let mut sess = match req.ctx.session {
            Some(_) => SessionHash::from_headers_with_expiry(key, &headers, now_ts, req.ctx.session_expire_after),
            None => SessionHash::default(),
        };
        let shell = match req.ctx.login {
            Some(_) => crate::page::Shell::load(&req).await?,
            None => crate::page::Shell::load_anonymous(&req).await?,
        };
        let esc = crate::redirect::html_escape;
        let user = req.ctx.login.as_ref();
        let url = format!("{}://{}{}", req.scheme, req.host, req.fullpath);
        let (email_label, roles) = match user {
            Some(_) => (
                "Email (optional):",
                format!(
                    "\n      <input value=\"{}\" autocomplete=\"off\" type=\"hidden\" name=\"error[user_roles]\" id=\"error_user_roles\" />",
                    esc(&shell.roles().join(","))
                ),
            ),
            None => ("Email (required):", String::new()),
        };
        // `@current_user.email`: nil drops the `value` attribute
        let email = match user {
            Some(l) => canvas_db::chrome_counts::user_email(req.ctx.app.db.default_pool(), l.user.id).await?,
            None => Some(String::new()),
        };
        let content = format!(
            r##"<div style="width: 400px; margin-left: auto; margin-right: auto; margin-top: 50px;">
  <h2>Page Error</h2>
  <p>There was a problem with your last request.  You may have tried to perform an action after a long period of inactivity.  If that&#39;s the case, try going back, reloading the page you were working on, and resubmitting.  If not, please let us know what you were doing when the error happened.</p>
  <a href="#" style="font-size: 1.2em;" class="submit_error_link discussion-topic">Click here to tell us what happened</a>
  <form id="submit_error_form" style="display: none;" action="/error_reports" method="POST">
  <input value="AUT" autocomplete="off" type="hidden" name="error[category]" id="error_category" />
  <input autocomplete="off" type="hidden" name="error[id]" id="error_id" />
  <input value="{url}" autocomplete="off" type="hidden" name="error[url]" id="error_url" />
  <div style="width: 100%; margin: 0px auto;">
    <input value="" type="text" name="error[username]" id="error_username" />
    <textarea style="width: 100%; height: 100px; border: 1px solid #888;" name="error[comments]" id="error_comments">
</textarea>
      {email_label}{roles}
    <input {email}style="border: 1px solid #888;" type="text" name="error[email]" id="error_email" />
  </div>
  <div class="button-container">
    <button type="submit" class="btn">Send Comments</button>
  </div>
</form>

</div>
"##,
            url = esc(&url),
            email = email.map(|e| format!("value=\"{}\" ", esc(&e))).unwrap_or_default(),
        );
        let mut env = serde_json::Map::new();
        if html_format {
            env.insert("SENTRY_BOOT_MESSAGE".into(), serde_json::json!("Invalid authenticity token on post"));
        }
        let page = crate::page::Page {
            title: Some("Session Timeout".into()),
            js_bundles: vec!["error_form"],
            content,
            env,
            js_env_from_view: !html_format,
            ..crate::page::Page::default()
        };
        let mut res = crate::page::render(&req, &shell, page).await?;
        *res.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
        // the layout swept the flash; `last_error_id` is nil, which `session[]=` doesn't store
        sess.delete("flash");
        res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
        Ok(res)
    })
    .await
}
