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
        Ok(Some((host, port, user_id))) => error_page(app, parts, bytes, host, port, user_id).await,
        Ok(None) => crate::proxy::forward_parts(&app, parts, axum::body::Body::from(bytes), "login/otp").await,
        Err(Fallback(why)) => crate::proxy::forward_parts(&app, parts, axum::body::Body::from(bytes), why).await,
    }
}

/// `Some((smtp host, port, user))` when `send_otp` would fail to connect.
async fn refused(app: &AppState, parts: &axum::http::request::Parts) -> Result<Option<(String, u16, i64)>, Fallback> {
    if parts.uri.query().is_some_and(|q| !q.is_empty()) || parts.uri.path().ends_with(".json") {
        return Err(Fallback("login/otp params or format"));
    }
    let ctx = crate::ctx::Ctx::build(app, parts).await.map_err(Fallback::from)?;
    let Some(login) = ctx.login.as_ref().filter(|l| l.real.is_none()) else {
        return Err(Fallback("login/otp without a login"));
    };
    let Some(key) = ctx.app.cookie_key.as_ref() else {
        return Err(Fallback("no session cookie key"));
    };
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
    let host = parts.headers.get("host").and_then(|v| v.to_str().ok()).unwrap_or("localhost");
    if parts.headers.get("x-canvas-test-host").and_then(|v| v.to_str().ok()).is_some_and(|th| !th.is_empty() && th != host) {
        return Err(Fallback("forbid_on_files_domain"));
    }
    let pool = ctx.app.db.default_pool();
    let user = db::find_user(pool, login.user.id).await?.ok_or(Fallback("user row"))?;
    if user.otp_secret_key_enc.as_deref().is_none_or(str::is_empty) {
        return Err(Fallback("login/otp without a secret"));
    }
    let Some(cc_id) = user.otp_communication_channel_id else {
        return Err(Fallback("login/otp authenticator app"));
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
        let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.ok_or(Fallback("site admin"))?;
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
            Ok(Some((mail.address.clone(), mail.port, user.id)))
        }
        _ => Ok(None),
    }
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
