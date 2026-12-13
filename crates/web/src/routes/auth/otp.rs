//! `GET /login/otp` (`Login::OtpController#new`) mid-login, for a user whose
//! one-time passcode goes out by SMS through the mail gateway.
//!
//! `send_otp` → `CommunicationChannel#send_otp!` → (no notification service)
//! `send_otp_via_sms_gateway!`, which delivers the message inline over SMTP
//! (`outgoing_mail.yml`). The port opens the same SMTP connection. When it is
//! refused, Rails raises `Errno::ECONNREFUSED` out of the action: the
//! `ErrorReport` row and the 500 page. When the SMTP server answers, the
//! request goes to Rails before anything is sent. Every other branch (setting
//! up a new factor, an authenticator app, the notification service) is
//! Rails'.

use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use canvas_db::auth_rows as db;

use crate::AppState;
use crate::api::Fallback;
use crate::routes::auth::session_cookie::{SessionHash, SessionVal};

pub async fn new(State(app): State<AppState>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 1 << 20).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    match refused(&app, &parts).await {
        Ok(Otp::Refused(host, port, user_id)) => error_page(app, parts, bytes, host, port, user_id).await,
        // the action skips `check_pending_otp`, as an exception page does
        Ok(Otp::App) => {
            let p = parts.clone();
            crate::page::serve_exception_page(app, parts, bytes, move |req| authenticator_page(req, p)).await
        }
        Ok(Otp::Sent) => crate::proxy::forward_parts(&app, parts, axum::body::Body::from(bytes), "login/otp").await,
        Err(Fallback(why)) => crate::proxy::forward_parts(&app, parts, axum::body::Body::from(bytes), why).await,
    }
}

/// What `Login::OtpController#new` does for a configured factor.
enum Otp {
    /// `send_otp` fails to connect to (smtp host, port), for the user.
    Refused(String, u16, i64),
    /// An authenticator app: nothing is sent, the page asks for its code.
    App,
    /// `send_otp` delivers the code.
    Sent,
}

async fn refused(app: &AppState, parts: &axum::http::request::Parts) -> Result<Otp, Fallback> {
    if parts.uri.query().is_some_and(|q| !q.is_empty()) || parts.uri.path().ends_with(".json") {
        return Err(Fallback("login/otp params or format"));
    }
    let ctx = crate::ctx::Ctx::build(app, parts).await.map_err(Fallback::from)?;
    let Some(login) = ctx.login.as_ref().filter(|l| l.real.is_none()) else {
        return Err(Fallback("login/otp without a login"));
    };
    let key = &ctx.app.cookie_key;
    let sess = SessionHash::from_headers_with_expiry(key, &parts.headers, ctx.clock.now().timestamp(), ctx.session_expire_after);
    // waiting on the code for a configured factor: not reconfiguring, no
    // channel picked mid-setup, and nothing `require_password_session` or
    // `forbid_on_files_domain` stops
    let set = |k: &str| sess.get(k).is_some_and(|v| *v != SessionVal::Nil && *v != SessionVal::Bool(false));
    if !set("pending_otp")
        || set("pending_otp_secret_key")
        || set("pending_otp_communication_channel_id")
        || set("used_remember_me_token")
        || set("flash")
    {
        return Err(Fallback("login/otp configuring or session state"));
    }
    let pool = ctx.app.db.default_pool();
    let user = db::find_user(pool, login.user.id).await?.ok_or(Fallback::NOT_FOUND)?;
    if user.otp_secret_key_enc.as_deref().is_none_or(str::is_empty) {
        return Err(Fallback("login/otp without a secret"));
    }
    let Some(cc_id) = user.otp_communication_channel_id else {
        if !crate::page::html_format(parts) {
            return Err(Fallback("login/otp JSON"));
        }
        return Ok(Otp::App);
    };
    let Some(cc) = db::find_comm_channel_by_id_for_user(pool, user.id, cc_id, false).await? else {
        return Err(Fallback("login/otp channel row"));
    };
    if cc.path_type != "sms" {
        return Err(Fallback("login/otp email channel"));
    }
    // `Setting.get("mfa_via_sms", true) == "true" && e164_path &&
    // account.feature_enabled?(:notification_service)` picks the service
    let via_sms = canvas_db::settings::get(pool, "mfa_via_sms").await?.is_none_or(|v| v == "true");
    if via_sms && e164(&cc.path) {
        // the site admin account always exists
        let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.ok_or(Fallback::NOT_FOUND)?;
        let env = canvas_flags::Env {
            pool,
            registry: &ctx.app.flags,
            site_admin_id: Some(site_admin.id),
            domain_root_account_id: Some(ctx.domain_root_account.id),
            local: ctx.app.test_mode,
        };
        let target = canvas_flags::Target::account(&env, ctx.domain_root_account.id).await?;
        if env.feature_enabled(&target, "notification_service").await? {
            return Err(Fallback("login/otp notification service"));
        }
    }
    let mail = crate::api::outgoing_mail::config();
    if mail.delivery_method != "smtp" {
        return Err(Fallback("login/otp non-SMTP delivery"));
    }
    // `Net::SMTP#start`: open_timeout 30 seconds
    let attempt = tokio::time::timeout(
        Duration::from_secs(30),
        tokio::net::TcpStream::connect((mail.address.as_str(), mail.port)),
    )
    .await;
    match attempt {
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
            Ok(Otp::Refused(mail.address.clone(), mail.port, user.id))
        }
        _ => Ok(Otp::Sent),
    }
}

/// `login/otp/new.html.erb` for a factor without a channel.
async fn authenticator_page(req: crate::page::Req, parts: axum::http::request::Parts) -> Result<Response, Fallback> {
    use crate::page::{Page, Shell};
    let shell = Shell::load(&req).await?;
    let a = crate::page::assets::get().map_err(Fallback)?;
    let logo = a.url_for("images/login/canvas-logo@2x.png").ok_or(Fallback::TEMPLATE_ERROR)?;
    // `form_for` emits a token only while forgery protection is on
    let csrf_input = if req.ctx.csrf.protect {
        let token = crate::session::masked_csrf_token(&req.ctx.csrf.token);
        format!(r#"<input type="hidden" name="authenticity_token" value="{}" autocomplete="off" />"#, crate::page::nav::esc(&token))
    } else {
        String::new()
    };
    let content = format!(
        r#"<div id="modal-box" class="ic-Login-confirmation">
  <header class="ic-Login-confirmation__header">
    <img class="ic-Login-confirmation__logo" alt="Canvas by Instructure" src="{logo}" />
  </header>
  <div class="ic-Login-confirmation__content">
    <h2 class="ic-Login-confirmation__headline">Multi-Factor Authentication</h2>
      <div>
        <p>Please enter the verification code shown by your token.</p>
      </div>
    <form id="login_form" class="ic-Form-group" action="/login/otp" accept-charset="UTF-8" method="post"><input name="utf8" type="hidden" value="&#x2713;" autocomplete="off" />{csrf_input}
      <div class="ic-Form-control">
        <div class="ic-Input-group">
          <label class="ic-Label" for="otp_login_verification_code">Verification Code:</label>
          <input class="ic-Input" autocomplete="off" type="text" name="otp_login[verification_code]" id="otp_login_verification_code" />
          <button type="submit" class="Button Button--primary">
            Verify
          </button>
        </div>
      </div>
      <div>
        <input name="otp_login[remember_me]" type="hidden" value="0" autocomplete="off" /><input type="checkbox" value="1" name="otp_login[remember_me]" id="otp_login_remember_me" />
        <label for="otp_login_remember_me">Remember this computer</label>
      </div>
</form>  </div>
</div>
"#,
    );
    let page = Page {
        title: Some("Multi-Factor Authentication".into()),
        css_bundles: vec!["otp_login"],
        no_headers: true,
        body_classes: vec!["full-width", "modal", "body--login-confirmation"],
        meta_tags: r#"<meta name="viewport" id="vp" content="initial-scale=1.0,user-scalable=yes,width=device-width">"#.into(),
        content,
        // the action never calls `js_env`
        js_env_from_view: true,
        ..Default::default()
    };
    let mut res = crate::page::render(&req, &shell, page).await?;
    crate::page::vary_accept(&parts, &mut res);
    Ok(res)
}

/// `CommunicationChannel#e164_path` is present.
fn e164(path: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if path.strip_prefix('+').is_some_and(digits) || digits(path) {
        return true;
    }
    path.split_once('@').is_some_and(|(n, d)| digits(n) && !d.is_empty())
}

/// `rescue_action_in_public` for the refused SMTP connection.
async fn error_page(
    app: AppState,
    parts: axum::http::request::Parts,
    body: axum::body::Bytes,
    host: String,
    port: u16,
    _user_id: i64,
) -> Response {
    let message = format!("Connection refused - connect(2) for \"{host}\" port {port}");
    crate::page::error_pages::exception_page(
        app,
        parts,
        body,
        "Errno::ECONNREFUSED",
        message,
        "o=login/otp;n=new;",
        &[("controller", "login/otp"), ("action", "new")],
    )
    .await
}

/// `ApplicationController#check_pending_otp` for a request whose session
/// waits on a one-time passcode, outside `Login::OtpController`: an XHR
/// gets a 403, anything else `destroy_session` and the login redirect. It
/// halts before `set_user_id_header` and `set_page_view`.
pub(crate) async fn pending_otp(ctx: &crate::ctx::Ctx, parts: &axum::http::request::Parts) -> Result<Response, Fallback> {
    use axum::http::{HeaderValue, header};
    let pool = ctx.app.db.default_pool();
    let site_admin = crate::site_admin::id(ctx).await?;
    let env = canvas_flags::Env {
        pool,
        registry: &ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: ctx.app.test_mode,
    };
    let root = canvas_flags::Target::account(&env, ctx.domain_root_account.id).await?;
    let h = |n: &str| parts.headers.get(n).and_then(|v| v.to_str().ok());
    let is_json = parts.uri.path().starts_with("/api/")
        || parts.uri.path().ends_with(".json")
        || h("accept").is_some_and(|a| a.contains("application/json") && !a.contains("text/html"));
    // `if request.format.json? && @domain_root_account.feature_enabled?(:login_registration_ui_identity)`
    if is_json && env.feature_enabled(&root, "login_registration_ui_identity").await? {
        if let Some(pv) = &ctx.page_view {
            pv.disable();
        }
        let locale = crate::api::locale::infer(ctx, crate::api::locale::Context::None).await?;
        let msg = crate::i18n::t_inferred(
            &locale,
            "Verification required. Please complete multi-factor authentication by entering the code sent to your device.",
            &[],
        );
        let mut res = crate::api::Encoding::default()
            .render(StatusCode::FORBIDDEN, serde_json::json!({ "message": msg }));
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        res.extensions_mut().insert(crate::session_sync::Filters::Halted);
        return Ok(res);
    }
    let xhr = h("x-requested-with").is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    // an XHR's 403 discards a loaded flash, which needs a session rewrite
    let has_flash = SessionHash::from_headers_with_expiry(
        &ctx.app.cookie_key,
        &parts.headers,
        ctx.clock.now().timestamp(),
        ctx.session_expire_after,
    )
    .get("flash")
    .is_some();
    if xhr && has_flash {
        return Err(Fallback("check_pending_otp xhr with a flash"));
    }
    if let Some(pv) = &ctx.page_view {
        pv.disable();
    }
    let mut res = if xhr {
        let locale = crate::api::locale::infer(ctx, crate::api::locale::Context::None).await?;
        let msg = crate::i18n::t_inferred(&locale, "Please finish logging in", &[]);
        let mut res = (StatusCode::FORBIDDEN, msg).into_response();
        res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
        crate::page::vary_accept(parts, &mut res);
        res
    } else {
        // `destroy_session`: `@pseudonym_session.destroy` forgets a
        // remember-me cookie too
        // write-safety: runs only on the Ok(302 /login) path after all fallbacks
        let clear_remember = super::login::destroy_remember_me_cookie(pool, &parts.headers, ctx.session_writes.as_ref()).await;
        if let Some(slot) = &ctx.session_writes {
            slot.clear();
        }
        let origin = format!("{}://{}", h("x-forwarded-proto").unwrap_or("http"), crate::ctx::host_with_port(parts));
        let mut res = crate::redirect::found(&format!("{origin}/login"));
        let mut session = SessionHash::default();
        let sid = session.ensure_session_id();
        let now = ctx.clock.now().timestamp();
        // `redirect_to` keeps the loaded flash, and `commit_flash` stores it
        // in the new session
        let mut old = SessionHash::from_headers_with_expiry(&ctx.app.cookie_key, &parts.headers, now, ctx.session_expire_after);
        old.flash_keep();
        if let Some(flash) = old.get("flash").cloned() {
            session.set("flash", flash);
        }
        res.headers_mut().append(header::SET_COOKIE, session.to_set_cookie(&ctx.app.cookie_key, now));
        if let Some(c) = clear_remember {
            res.headers_mut().append(header::SET_COOKIE, c);
        }
        if let Some(rc) = parts.extensions.get::<crate::request_context::RequestContext>() {
            rc.replace_session_id(&sid);
        }
        res
    };
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    res.extensions_mut().insert(crate::session_sync::Filters::Halted);
    Ok(res)
}
