//! `Login::OtpController#new` (`GET /login/otp`) and `#create`
//! (`POST /login/otp`), and `ApplicationController#check_pending_otp`.
//!
//! The controller skips `check_pending_otp`, so its pages render the way an
//! exception page does (`page::serve_exception_page`). `send_otp` delivers
//! the code inline (`otp_mail`): SMTP or the notification service.

use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_db::auth_login_rows as rows;
use canvas_db::auth_rows as db;
use serde_json::{Value, json};

use crate::AppState;
use crate::api::{Fallback, Params};
use crate::ctx::Ctx;
use crate::routes::auth::otp_mail::{self, Channel};
use crate::routes::auth::session_cookie::{SessionHash, SessionVal};
use crate::routes::auth::totp;

/// A session value Ruby treats as true.
fn truthy(v: Option<&SessionVal>) -> bool {
    v.is_some_and(|v| *v != SessionVal::Nil && *v != SessionVal::Bool(false))
}

/// What an OTP action answers: a finished response, or the `new` page.
enum Step {
    Done(Response),
    Page(Box<View>),
    /// `render` of a view the action doesn't have: `ActionView::MissingTemplate`,
    /// rescued at :info (`rescue_expected_error_type`), so no ErrorReport
    MissingTemplate,
}

/// `login/otp/new.html.erb`'s inputs.
struct View {
    configuring: bool,
    secret: String,
    mfa_required: bool,
    root_name: String,
    unique_id: String,
    sms_region: bool,
    sms_channels: Vec<(i64, String)>,
    cc: Option<Channel>,
    session_cookie: Option<HeaderValue>,
}

/// Runs an OTP action: its `Step::Page` renders as an exception page does
/// (the controller skips `check_pending_otp`), a fallback is answered by
/// `forward_parts` (the sentinels render; nothing here proxies).
async fn drive<F, Fut>(app: AppState, req: Request, action: F) -> Response
where
    F: FnOnce(Ctx, axum::http::request::Parts, Params, String) -> Fut,
    Fut: std::future::Future<Output = Result<Step, Fallback>>,
{
    let (parts, body) = req.into_parts();
    let Ok(bytes) = to_bytes(body, 1 << 20).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let ctx = match Ctx::build(&app, &parts).await {
        Ok(c) => c,
        Err(crate::ctx::CtxError::Unsupported(why)) => return crate::proxy::forward_parts(&app, parts, Body::from(bytes), why).await,
        Err(e) => return e.into_response(),
    };
    let mut params = Params::from_query(parts.uri.query().unwrap_or(""));
    let ct = parts.headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
    if !bytes.is_empty() && ct.starts_with("application/x-www-form-urlencoded") {
        params = params.with_form(&bytes);
    } else if !bytes.is_empty()
        && ct.starts_with("application/json")
        && let Ok(serde_json::Value::Object(map)) = serde_json::from_slice(&bytes)
    {
        params = params.with_json(map);
    }
    let h = |n: &str| parts.headers.get(n).and_then(|v| v.to_str().ok());
    let origin = format!("{}://{}", h("x-forwarded-proto").unwrap_or("http"), crate::ctx::host_with_port(&parts));
    match action(ctx, parts.clone(), params, origin).await {
        // `cache_buster`, unless the answer set its own cache headers
        Ok(Step::Done(res)) if res.headers().contains_key(header::CACHE_CONTROL) => res,
        Ok(Step::Done(res)) => super::login_redirect::cache_buster_after_action(super::otp_extra::is_xhr(&parts.headers), res),
        Ok(Step::Page(view)) => {
            let p = parts.clone();
            crate::page::serve_exception_page(app, parts, bytes, move |req| page(req, p, *view)).await
        }
        Ok(Step::MissingTemplate) => {
            let headers = parts.headers.clone();
            crate::page::serve_error_page(app, parts, bytes, move |mut req| async move {
                crate::page::error_pages::render_missing_template_at(&mut req, &headers, Default::default()).await
            })
            .await
        }
        Err(f) if f.0 == Fallback::INVALID_AUTHENTICITY.0 => crate::page::error_pages::invalid_authenticity(app, parts, bytes).await,
        Err(f) => crate::proxy::forward_parts(&app, parts, Body::from(bytes), f.0).await,
    }
}

/// `before_action :require_password_session` (`require_user` first).
fn password_session(ctx: &Ctx, parts: &axum::http::request::Parts, origin: &str) -> Result<Option<Response>, Fallback> {
    if ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    Ok(super::otp_extra::check_password_session(ctx, parts, origin))
}

/// `User#otp_secret_key`.
fn user_secret(ctx: &Ctx, user: &db::AuthUserRow, salt: Option<&str>) -> Result<Option<String>, Fallback> {
    let Some(enc) = user.otp_secret_key_enc.as_deref() else { return Ok(None) };
    canvas_core::security::decrypt_password(enc, salt.unwrap_or_default(), "otp_secret_key", &ctx.app.encryption_keys)
        .map(Some)
        .ok_or_else(|| Fallback::raised("OpenSSL::Cipher::CipherError", "bad decrypt".into()))
}

async fn load_user(ctx: &Ctx) -> Result<(db::AuthUserRow, Option<String>), Fallback> {
    let pool = ctx.app.db.default_pool();
    let id = ctx.login.as_ref().ok_or(Fallback::LOGIN_REQUIRED)?.user.id;
    let user = db::find_user(pool, id).await.map_err(crate::api::raised::db_err)?.ok_or(Fallback::NOT_FOUND)?;
    let salt = db::user_otp_secret(pool, id).await.map_err(crate::api::raised::db_err)?.and_then(|(_, s)| s);
    let secret = user_secret(ctx, &user, salt.as_deref())?;
    Ok((user, secret))
}

fn channel(c: rows::Channel) -> Channel {
    Channel { id: c.id, path: c.path, path_type: c.path_type }
}

/// `send_otp(cc)`: the code goes to `cc` (or the user's OTP channel), and
/// to the user's email too when the number is outside the US.
async fn send_otp(ctx: &Ctx, user: &db::AuthUserRow, cc: Option<Channel>, secret: &str) -> Result<(), Fallback> {
    let pool = ctx.app.db.default_pool();
    let cc = match cc {
        Some(c) => Some(c),
        None => match user.otp_communication_channel_id {
            Some(id) => rows::channel(pool, id).await.map_err(crate::api::raised::db_err)?.map(channel),
            None => None,
        },
    };
    // `ROTP::TOTP.new(secret_key).now`
    let code = totp::at(secret, ctx.clock.now().timestamp())
        .ok_or_else(|| Fallback::raised("ROTP::Base32::Base32Error", "Invalid Base32 Character".into()))?;
    let Some(cc) = cc else { return Ok(()) };
    otp_mail::send_otp(ctx, &cc, &code, user.id).await?;
    if otp_mail::otp_impaired(&cc)
        && let Some(email) = rows::email_channel(pool, user.id).await.map_err(crate::api::raised::db_err)?
    {
        otp_mail::send_otp(ctx, &channel(email), &code, user.id).await?;
    }
    Ok(())
}

/// The request's `respond_to` format among html and json.
fn format(parts: &axum::http::request::Parts) -> Result<&'static str, Fallback> {
    let last = parts.uri.path().rsplit('/').next().unwrap_or_default();
    let (_, fmt) = crate::api::format::split(last)?;
    crate::api::format::negotiate(&parts.headers, fmt, &["html", "json"]).ok_or(Fallback::UNKNOWN_FORMAT)
}

/// `GET /login/otp`.
pub async fn new(State(app): State<AppState>, req: Request) -> Response {
    drive(app, req, |ctx, parts, _params, origin| async move { new_action(&ctx, &parts, &origin).await }).await
}

async fn new_action(ctx: &Ctx, parts: &axum::http::request::Parts, origin: &str) -> Result<Step, Fallback> {
    if let Some(res) = password_session(ctx, parts, origin)? {
        return Ok(Step::Done(res));
    }
    let pool = ctx.app.db.default_pool();
    let now = ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers_with_expiry(&ctx.app.cookie_key, &parts.headers, now, ctx.session_expire_after);
    let (user, user_secret) = load_user(ctx).await?;
    let pending = truthy(sess.get("pending_otp"));
    let secret_key = sess.get("pending_otp_secret_key").and_then(SessionVal::as_str).or(user_secret.clone());
    let mut wrote = false;
    // waiting on a code but not set up, or not waiting and not configuring:
    // start configuring
    if (pending && secret_key.is_none()) || (!pending && !truthy(sess.get("pending_otp_secret_key"))) {
        sess.set_str("pending_otp_secret_key", &totp::random_secret());
        wrote = true;
    }
    let configuring = truthy(sess.get("pending_otp_secret_key"));
    let secret = sess.get("pending_otp_secret_key").and_then(SessionVal::as_str).or(user_secret).unwrap_or_default();
    let pending_cc = sess.get("pending_otp_communication_channel_id").cloned().filter(|v| truthy(Some(v)));
    let cc = match &pending_cc {
        Some(v) => {
            let id = v.as_i64().ok_or(Fallback::NOT_FOUND)?;
            Some(channel(rows::user_channel(pool, user.id, id).await.map_err(crate::api::raised::db_err)?.ok_or(Fallback::NOT_FOUND)?))
        }
        None if !configuring => match user.otp_communication_channel_id {
            Some(id) => rows::channel(pool, id).await.map_err(crate::api::raised::db_err)?.map(channel),
            None => None,
        },
        None => None,
    };
    if !configuring {
        let cc = cc.as_ref().map(|c| Channel { id: c.id, path: c.path.clone(), path_type: c.path_type.clone() });
        // a raise here comes before `respond_to`: the 500 page stays HTML
        if let Err(e) = send_otp(ctx, &user, cc, &secret).await {
            crate::after_write::note_error_at(crate::page::error_pages::ErrorAt { before_format: true, ..Default::default() });
            return Err(e);
        }
    }
    let session_cookie = wrote.then(|| sess.to_set_cookie(&ctx.app.cookie_key, now));
    if format(parts)? == "json" {
        let mut body = serde_json::Map::new();
        if configuring {
            body.insert("otp_configuring".into(), json!(true));
        } else if pending {
            body.insert("otp_sent".into(), json!(true));
        }
        if let Some(id) = pending_cc.as_ref().and_then(SessionVal::as_i64) {
            body.insert("pending_otp_communication_channel_id".into(), json!(id));
        }
        let mut res = crate::api::Encoding::default().render(StatusCode::OK, serde_json::Value::Object(body));
        if let Some(c) = session_cookie {
            res.headers_mut().append(header::SET_COOKIE, c);
        }
        return Ok(Step::Done(res));
    }
    let hint = match ctx.login.as_ref().and_then(|l| l.pseudonym.as_ref()) {
        Some(p) => rows::pseudonym_hint(pool, p.id).await.map_err(crate::api::raised::db_err)?,
        None => None,
    };
    let (mfa_required, sms_region, sms_channels) = if configuring {
        let required = super::login::mfa_settings(pool, user.id, hint.as_ref()).await? == 2;
        let region = otp_via_sms_in_us_region(pool, hint.as_ref()).await?;
        let ccs = if region {
            rows::unretired_sms_channels(pool, user.id).await.map_err(crate::api::raised::db_err)?.into_iter().map(|c| (c.id, c.path)).collect()
        } else {
            Vec::new()
        };
        (required, region, ccs)
    } else {
        (false, false, Vec::new())
    };
    let root_name = if configuring {
        canvas_db::lti_gates_rows::account_name(pool, ctx.domain_root_account.id).await.map_err(crate::api::raised::db_err)?.flatten().unwrap_or_default()
    } else {
        String::new()
    };
    Ok(Step::Page(Box::new(View {
        configuring,
        secret,
        mfa_required,
        root_name,
        unique_id: hint.as_ref().map(|h| h.unique_id.clone()).unwrap_or_default(),
        sms_region,
        sms_channels,
        cc,
        session_cookie,
    })))
}

/// `otp_via_sms_in_us_region?`: the login's provider allows SMS (and the
/// canvas provider when it has none), and the shard's database server is
/// in a `us-` region.
async fn otp_via_sms_in_us_region(pool: &canvas_db::PgPool, hint: Option<&rows::PseudonymHint>) -> Result<bool, Fallback> {
    let Some(h) = hint else { return Ok(false) };
    let settings = if h.provider_id.is_some() {
        h.provider_settings.clone()
    } else {
        match rows::canvas_provider_settings(pool, h.account_id).await.map_err(crate::api::raised::db_err)? {
            Some(s) => Some(s),
            None => return Ok(false),
        }
    };
    let via_sms = settings
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.get("otp_via_sms").cloned())
        .is_none_or(|v| !matches!(v, serde_json::Value::Null | serde_json::Value::Bool(false)));
    Ok(via_sms && database_region().is_some_and(|r| r.starts_with("us-")))
}

/// `Shard.current.database_server.region`: `region` in the environment's
/// section of `config/database.yml`.
fn database_region() -> Option<String> {
    let root = std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into());
    let text = std::fs::read_to_string(std::path::Path::new(&root).join("config/database.yml")).ok()?;
    let doc = yaml_rust2::YamlLoader::load_from_str(&text).ok()?.into_iter().next()?;
    doc[crate::api::outgoing_mail::rails_env().as_str()]["region"].as_str().map(str::to_string)
}

/// `login/otp/new.html.erb`.
async fn page(req: crate::page::Req, parts: axum::http::request::Parts, v: View) -> Result<Response, Fallback> {
    use crate::page::nav::esc;
    use crate::page::{Page, Shell};
    let shell = Shell::load(&req).await?;
    let a = crate::page::assets::get().map_err(Fallback)?;
    let logo = a.url_for("images/login/canvas-logo@2x.png").ok_or(Fallback::TEMPLATE_ERROR)?;
    // `form_for` emits a token only while forgery protection is on
    let csrf_input = if req.ctx.csrf.protect {
        let token = crate::session::masked_csrf_token(&req.ctx.csrf.token);
        format!(r#"<input type="hidden" name="authenticity_token" value="{}" autocomplete="off" />"#, esc(&token))
    } else {
        String::new()
    };
    let form_open = |action: &str, id: &str, class: &str, style: &str| {
        format!(
            r#"<form id="{id}" class="{class}"{style} action="{action}" accept-charset="UTF-8" method="post"><input name="utf8" type="hidden" value="&#x2713;" autocomplete="off" />{csrf_input}"#
        )
    };
    let mut configure = String::new();
    if v.configuring {
        configure.push_str("      <div>\n");
        if v.mfa_required {
            configure.push_str("          <p>You are required to set up Multi-Factor Authentication.</p>\n");
        }
        let sms_message = if v.sms_region {
            "\n<p>The device can be a code generator or a mobile phone that receives text messages.\n<strong>Using an authenticator app is strongly recommended for enhanced security.</strong></p>"
        } else {
            ""
        };
        configure.push_str(&format!(
            "        <p>Multi-Factor Authentication (MFA) enhances security by requiring a physical device and your Canvas login password.{sms_message}</p>\n\n<p>Configure MFA by scanning the QR code with a Time-based One-Time Password (TOTP) app on iPhone or Android\n(e.g., Google Authenticator, Microsoft Authenticator, Authy). After setup, print backup codes from your profile\npage if your primary MFA device is unavailable.</p>\n"
        ));
        let uri = totp::provisioning_uri(&v.secret, &format!("{} Canvas- {}", v.root_name, v.unique_id));
        let matrix = super::qr_png::matrix(uri.as_bytes())
            .ok_or_else(|| Fallback::raised("RQRCodeCore::QRCodeRunTimeError", "Data length exceed maximum capacity of version 40".into()))?;
        let png = super::qr_png::base64_lines(&super::qr_png::png(&matrix));
        let (row_class, col_class, text_class) = if v.sms_region {
            ("otp-login__grid-row-divider", "col-xs-12 col-sm-12 col-md-6", r#" class="otp-login__text-align--xs-center""#)
        } else {
            ("center-xs", "col-xs-12", r#" class="""#)
        };
        configure.push_str(&format!(
            r#"        <div class="content-box">
          <div class="grid-row {row_class}">
            <div class="{col_class}">
              <h3>Use Authenticator App</h3>
              <div class="otp-qr-code">
                <img src="data:image/png;base64,{png}" alt="Time-based one-time password (TOTP) QR code">
              </div>
              <p{text_class}>
                <strong>Secret Key:</strong>
                <br>
                <span class="otp-login__secret-key">{secret}</span>
              </p>
            </div>
"#,
            secret = esc(&v.secret)
        ));
        if v.sms_region {
            configure.push_str("              <div class=\"col-xs-12 col-sm-12 col-md-6\">\n                <h3>Use SMS</h3>\n                <p>Only US mobile numbers are supported.</p>\n");
            if !v.sms_channels.is_empty() {
                let selected = v.cc.as_ref().map(|c| c.id);
                let mut options = String::new();
                for (id, path) in &v.sms_channels {
                    let sel = if Some(*id) == selected { r#" selected="selected""# } else { "" };
                    options.push_str(&format!(r#"<option{sel} value="{id}">{}</option>"#, esc(path)));
                    options.push('\n');
                }
                options.push_str(r#"<option value="{{id}}">&lt;&lt; a new mobile number &gt;&gt;</option>"#);
                configure.push_str(&format!(
                    r#"                  {}
                    <div class="ic-Form-control">
                      <label class="ic-Label" for="otp_login_otp_communication_channel_id">US Mobile Number</label>
                      <div class="controls">
                        <select class="ic-Input" name="otp_login[otp_communication_channel_id]" id="otp_login_otp_communication_channel_id">{options}</select>
                      </div>
                    </div>
                    <div>
                      <button type="submit" class="Button Button--primary">
                        Send
                      </button>
                    </div>
</form>
"#,
                    form_open("/login/otp/sms", "select_phone_form", "ic-Form-group ic-Form-group--horizontal", "")
                ));
            }
            let style = if v.sms_channels.is_empty() { "" } else { r#" style="display: none;""# };
            let back = if v.sms_channels.is_empty() {
                ""
            } else {
                "\n                      <a href=\"#\" class=\"Button Button--link\" id=\"back_to_choose_number_link\">\n                        Choose an existing number\n                      </a>"
            };
            configure.push_str(&format!(
                r#"                {}
                  <div class="ic-Form-control">
                    <label class="ic-Label" for="otp_login_phone_number">US Mobile Number</label>
                    <div class="controls">
                      <input class="ic-Input" type="text" name="otp_login[phone_number]" id="otp_login_phone_number" />
                    </div>
                  </div>
                  <div>
                    <button type="submit" class="Button Button--primary">
                      Send
                    </button>{back}
                  </div>
</form>              </div>
"#,
                form_open("/login/otp/sms", "new_phone_form", "ic-Form-group", style)
            ));
        }
        configure.push_str("          </div>\n        </div>\n      </div>\n");
    }
    let prompt = match &v.cc {
        Some(cc) => {
            let mut s = String::from("      <div>\n        <p>Please enter the verification code sent to your mobile phone number.</p>\n      </div>\n");
            if otp_mail::otp_impaired(cc) {
                s.push_str("        <div class=\"alert alert-warning\">\n          <p>Please check your email if your SMS code does not arrive soon.</p>\n        </div>\n");
            }
            s
        }
        None => "      <div>\n        <p>Please enter the verification code shown by your token.</p>\n      </div>\n".to_string(),
    };
    let content = format!(
        r#"<div id="modal-box" class="ic-Login-confirmation">
  <header class="ic-Login-confirmation__header">
    <img class="ic-Login-confirmation__logo" alt="Canvas by Instructure" src="{logo}" />
  </header>
  <div class="ic-Login-confirmation__content">
    <h2 class="ic-Login-confirmation__headline">Multi-Factor Authentication</h2>
{configure}{prompt}    {login_form}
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
        login_form = form_open("/login/otp", "login_form", "ic-Form-group", ""),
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
    if let Some(c) = v.session_cookie {
        res.headers_mut().append(header::SET_COOKIE, c);
    }
    Ok(res)
}

/// `POST /login/otp`.
pub async fn create(State(app): State<AppState>, req: Request) -> Response {
    drive(app, req, |ctx, parts, params, origin| async move { create_action(&ctx, &parts, &params, &origin).await }).await
}

async fn create_action(ctx: &Ctx, parts: &axum::http::request::Parts, params: &Params, origin: &str) -> Result<Step, Fallback> {
    super::otp_extra::check_csrf_for_write(ctx, parts, params)?;
    if let Some(res) = password_session(ctx, parts, origin)? {
        return Ok(Step::Done(res));
    }
    let pool = ctx.app.db.default_pool();
    let now_dt = ctx.clock.now();
    let now = now_dt.timestamp();
    let mut sess = SessionHash::from_headers_with_expiry(&ctx.app.cookie_key, &parts.headers, now, ctx.session_expire_after);
    let (user, user_secret) = load_user(ctx).await?;
    // `params[:otp_login][:verification_code].delete(" ")`
    let otp = params.value("otp_login");
    use crate::api::params::Param;
    let code = match otp {
        None | Some(Param::Null) => return Err(Fallback::raised("NoMethodError", "undefined method '[]' for nil".into())),
        Some(Param::Hash(_)) => match otp.and_then(|o| o.get("verification_code")) {
            Some(Param::Str(s)) => s.replace(' ', ""),
            Some(p) => return Err(Fallback::raised("NoMethodError", crate::after_write::RubyError::no_method_on("delete", p).message)),
            None => return Err(Fallback::raised("NoMethodError", "undefined method 'delete' for nil".into())),
        },
        Some(Param::Str(_)) => return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into())),
        Some(p) => return Err(Fallback::raised("NoMethodError", crate::after_write::RubyError::no_method_on("[]", p).message)),
    };
    let remember = otp.and_then(|o| o.get("remember_me")).and_then(|p| p.text()).is_some_and(|v| v == "1");
    // `otp_used:<user global id>:<code>` blocks reuse for 10 minutes
    let gid = crate::session_sync::global_base(pool).await.map_err(crate::api::raised::db_err)? + user.id;
    let mut force_fail = false;
    {
        let test_mode = ctx.app.test_mode;
        let mut redis = super::redis_client::RedisClient::connect_or_raise(test_mode)?;
        let key = format!("otp_used:{gid}:{code}");
        if redis.get(&key).map_err(|_| super::redis_client::unreachable(test_mode))?.is_some() {
            force_fail = true;
        } else {
            redis.setex(&key, 600, "1").map_err(|e| e.raised(test_mode))?;
        }
    }
    let configuring = truthy(sess.get("pending_otp_secret_key"));
    let secret = sess.get("pending_otp_secret_key").and_then(SessionVal::as_str).or(user_secret);
    // five minutes for a code sent by SMS
    let drift = if truthy(sess.get("pending_otp_communication_channel_id")) || (!configuring && user.otp_communication_channel_id.is_some()) {
        300
    } else {
        30
    };
    let totp_ok = !force_fail
        && match &secret {
            Some(s) => totp::verify(s, &code, drift, now)
                .ok_or_else(|| Fallback::raised("ROTP::Base32::Base32Error", "Invalid Base32 Character".into()))?,
            None => return Err(Fallback::raised("NoMethodError", "undefined method 'upcase' for nil".into())),
        };
    let wants_json = format(parts)? == "json";
    if !totp_ok && !rows::use_one_time_password(pool, user.id, &code, now_dt.naive_utc()).await.map_err(crate::api::raised::db_err)? {
        let locale = crate::api::locale::infer(ctx, crate::api::locale::Context::None).await?;
        let msg = crate::i18n::t_inferred(&locale, "Invalid verification code, please try again", &[]);
        if wants_json {
            let mut res = crate::api::Encoding::default().render(StatusCode::UNPROCESSABLE_ENTITY, json!({ "error": msg }));
            res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(&ctx.app.cookie_key, now));
            return Ok(Step::Done(res));
        }
        sess.flash_set("error", &msg);
        let mut res = crate::redirect::found(&format!("{origin}/login/otp"));
        res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(&ctx.app.cookie_key, now));
        return Ok(Step::Done(res));
    }
    // write-safety: everything from here on answers itself (writes below)
    let mut cookies = Vec::new();
    let mut user = user;
    if configuring {
        let new_secret = sess.delete("pending_otp_secret_key").and_then(|v| v.as_str()).unwrap_or_default();
        let cc_id = sess.delete("pending_otp_communication_channel_id").and_then(|v| v.as_i64());
        let cc = match cc_id {
            Some(id) => rows::channel(pool, id).await.map_err(crate::api::raised::db_err)?,
            None => None,
        };
        let key = ctx.app.encryption_keys.first().map(String::as_str).unwrap_or_default();
        let mut iv = [0u8; 16];
        getrandom::fill(&mut iv).expect("OS randomness");
        let (enc, salt) = canvas_core::security::encrypt_password(&new_secret, "otp_secret_key", key, iv);
        let disabled = canvas_policy::facts::Settings::parse(user.preferences.as_deref()).truthy("default_notifications_disabled");
        rows::configure_otp(
            pool,
            user.id,
            (&enc, &salt),
            cc_id.map(|id| (id, cc.as_ref().is_some_and(|c| c.workflow_state == "unconfirmed"))),
            disabled,
            now_dt.naive_utc(),
        )
        .await
        .map_err(Fallback::after_write)?;
        user.otp_secret_key_enc = Some(enc);
        user.otp_communication_channel_id = cc_id;
    }
    if remember {
        // `otp_secret_key_remember_me_cookie(now, old_cookie, request.remote_ip)`
        let peer = parts.extensions.get::<axum::extract::ConnectInfo<std::net::SocketAddr>>().map(|c| c.0.ip());
        let ip = crate::remote_ip::remote_ip(&parts.headers, peer).map(|ip| ip.to_string());
        let old = crate::routes::auth::session_cookie::cookie_raw(&parts.headers, "canvas_otp_remember_me")
            .and_then(|c| canvas_core::cookie::rack_unescape(&c));
        // the user's secret is now the one this code matched
        let secret_now = secret.clone();
        let old_valid = match &old {
            Some(o) => super::login::otp_remember_me_valid(pool, &ctx.app.encryption_keys, user.id, Some(o), None, now_dt)
                .await
                .map_err(Fallback::after_write)?,
            None => false,
        };
        let mut ips: Vec<String> = if old_valid {
            let o = old.as_deref().unwrap_or_default();
            let mut parts: Vec<&str> = o.split('-').collect();
            while parts.last() == Some(&"") {
                parts.pop();
            }
            if parts.len() > 2 { parts[1..parts.len() - 1].iter().map(|s| s.to_string()).collect() } else { Vec::new() }
        } else {
            Vec::new()
        };
        ips.extend(ip);
        ips.sort();
        let mut fields = vec![now.to_string()];
        fields.extend(ips);
        let body = fields.join("-");
        let key = ctx.app.encryption_keys.first().map(String::as_str).unwrap_or_default();
        let hmac = canvas_core::token::hashed(&format!("{body}.{}", secret_now.unwrap_or_default()), key);
        let value: String = form_urlencoded::byte_serialize(format!("{body}-{hmac}").as_bytes()).collect();
        let expires = (now_dt + chrono::Duration::days(30)).format("%a, %d %b %Y %H:%M:%S GMT");
        let domain = super::login::remember_me_cookie_domain().map(|d| format!("; domain={d}")).unwrap_or_default();
        let secure = if crate::session::options().secure { "; secure" } else { "" };
        cookies.push(format!("canvas_otp_remember_me={value}{domain}; path=/login; expires={expires}{secure}; httponly; samesite=none"));
    }
    if truthy(sess.delete("pending_otp").as_ref()) {
        let login = ctx.login.as_ref().ok_or(Fallback::AFTER_WRITE)?;
        let ps_id = login.pseudonym.as_ref().map(|p| p.id).ok_or(Fallback::AFTER_WRITE)?;
        let ps = db::find_pseudonym_by_id(pool, ps_id).await.map_err(Fallback::after_write)?.ok_or(Fallback::AFTER_WRITE)?;
        let root_row = db::find_account(pool, ctx.domain_root_account.id).await.map_err(Fallback::after_write)?;
        let login_aac_id = sess.get_i64("login_aac").or(ps.authentication_provider_id).unwrap_or_default();
        let json_pseudonym = pseudonym_as_json(pool, ps.id, user.uuid.as_deref()).await?;
        let res = super::login_success::successful_login(super::login_success::Success {
            ctx,
            parts,
            origin,
            is_json: wants_json,
            sess,
            user: &user,
            pseudonym_id: ps.id,
            pseudonym_account_id: ps.account_id,
            login_aac_id,
            root_row: root_row.as_ref(),
            otp_passed: true,
            cookies,
            json_pseudonym,
        })
        .await?;
        return Ok(Step::Done(res));
    }
    let mut res = if wants_json {
        crate::api::Encoding::default().render(StatusCode::OK, json!({ "otp_configured": true }))
    } else {
        let locale = crate::api::locale::infer(ctx, crate::api::locale::Context::None).await.map_err(Fallback::after_write)?;
        sess.flash_set("notice", &crate::i18n::t_inferred(&locale, "Multi-factor authentication configured", &[]));
        crate::redirect::found(&format!("{origin}/profile/settings"))
    };
    for c in cookies {
        if let Ok(v) = c.parse() {
            res.headers_mut().append(header::SET_COOKIE, v);
        }
    }
    res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(&ctx.app.cookie_key, now));
    Ok(Step::Done(res))
}

/// `ApplicationController#check_pending_otp` for a request whose session
/// waits on a one-time passcode, outside `Login::OtpController`: an XHR
/// gets a 403, anything else `destroy_session` and the login redirect. It
/// halts before `set_user_id_header` and `set_page_view`.
pub(crate) async fn pending_otp(ctx: &crate::ctx::Ctx, parts: &axum::http::request::Parts) -> Result<Response, Fallback> {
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
        let mut res = crate::api::Encoding::default().render(StatusCode::FORBIDDEN, serde_json::json!({ "message": msg }));
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        res.extensions_mut().insert(crate::session_sync::Filters::Halted);
        return Ok(res);
    }
    let xhr = h("x-requested-with").is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let now = ctx.clock.now().timestamp();
    if let Some(pv) = &ctx.page_view {
        pv.disable();
    }
    let mut res = if xhr {
        let locale = crate::api::locale::infer(ctx, crate::api::locale::Context::None).await?;
        let msg = crate::i18n::t_inferred(&locale, "Please finish logging in", &[]);
        let mut res = (StatusCode::FORBIDDEN, msg).into_response();
        res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
        crate::page::vary_accept(parts, &mut res);
        // the before_action halts, so `discard_flash_if_xhr` never runs:
        // the flash stays and the session isn't written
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

/// `POST /login/otp/sms` (`Login::OtpController#send_via_sms`): picks or
/// adds the SMS channel being set up, texts it a code, and goes back to
/// the prompt.
pub async fn send_via_sms(State(app): State<AppState>, req: Request) -> Response {
    drive(app, req, |ctx, parts, params, origin| async move { send_via_sms_action(&ctx, &parts, &params, &origin).await }).await
}

async fn send_via_sms_action(ctx: &Ctx, parts: &axum::http::request::Parts, params: &Params, origin: &str) -> Result<Step, Fallback> {
    use crate::api::params::Param;
    super::otp_extra::check_csrf_for_write(ctx, parts, params)?;
    if let Some(res) = password_session(ctx, parts, origin)? {
        return Ok(Step::Done(res));
    }
    let pool = ctx.app.db.default_pool();
    let now_dt = ctx.clock.now();
    let now = now_dt.timestamp();
    let mut sess = SessionHash::from_headers_with_expiry(&ctx.app.cookie_key, &parts.headers, now, ctx.session_expire_after);
    if !truthy(sess.get("pending_otp_secret_key")) {
        // `render status: :bad_request, text: ...`: Rails 8 has no `text:`,
        // so the action's (missing) template renders
        return Ok(Step::MissingTemplate);
    }
    let (user, user_secret) = load_user(ctx).await?;
    // `params[:otp_login].try(:[], key)`
    let otp = params.value("otp_login");
    let field = |key: &str| -> Result<Option<&Param>, Fallback> {
        match otp {
            None | Some(Param::Null) => Ok(None),
            Some(Param::Hash(_)) => Ok(otp.and_then(|o| o.get(key)).filter(|p| !matches!(p, Param::Null | Param::Bool(false)))),
            Some(Param::Str(_)) => Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into())),
            Some(p) => Err(Fallback::raised("NoMethodError", crate::after_write::RubyError::no_method_on("[]", p).message)),
        }
    };
    let mut cc: Option<Channel> = None;
    if let Some(id) = field("otp_communication_channel_id")? {
        let id = id.text().and_then(|t| crate::api::find::plain_id(t).ok().flatten()).ok_or(Fallback::NOT_FOUND)?;
        let found = rows::unretired_sms_channels(pool, user.id)
            .await
            .map_err(crate::api::raised::db_err)?
            .into_iter()
            .find(|c| c.id == id)
            .ok_or(Fallback::NOT_FOUND)?;
        sess.set_i64("pending_otp_communication_channel_id", found.id);
        cc = Some(channel(found));
    }
    if let Some(phone) = field("phone_number")? {
        let Some(phone) = phone.text() else {
            return Err(Fallback::raised("NoMethodError", crate::after_write::RubyError::no_method_on("gsub", phone).message));
        };
        let path: String = phone.chars().filter(char::is_ascii_digit).collect();
        let found = match rows::sms_channel_by_path(pool, user.id, &path).await.map_err(crate::api::raised::db_err)? {
            Some(c) => c,
            None => {
                // `sms.create!(path:)`: a blank path or too many channels
                // fails validation before anything is written
                if path.is_empty() || db::count_comm_channels_for_user(pool, user.id).await.map_err(crate::api::raised::db_err)?
                    > super::communication_channels::MAX_CCS_PER_USER
                {
                    return Err(Fallback::RECORD_INVALID);
                }
                let roots = canvas_db::feature_flag_writes::user_root_account_ids(pool, user.id).await.map_err(crate::api::raised::db_err)?;
                let row = db::insert_comm_channel(
                    pool,
                    user.id,
                    &path,
                    "sms",
                    "unconfirmed",
                    &super::crypto::canvas_slug(None, 4),
                    false,
                    &roots,
                    now_dt.naive_utc(),
                )
                .await
                .map_err(Fallback::after_write)?;
                rows::clear_build_pseudonym_on_confirm(pool, row.id).await.map_err(Fallback::after_write)?;
                rows::Channel { id: row.id, path: row.path, path_type: row.path_type, workflow_state: row.workflow_state }
            }
        };
        if found.workflow_state == "retired" {
            rows::unretire_channel(pool, found.id, user.id, now_dt.naive_utc()).await.map_err(Fallback::after_write)?;
        }
        sess.set_i64("pending_otp_communication_channel_id", found.id);
        cc = Some(channel(found));
    }
    let secret = sess.get("pending_otp_secret_key").and_then(SessionVal::as_str).or(user_secret).unwrap_or_default();
    send_otp(ctx, &user, cc, &secret).await.map_err(|f| if kept(&f) { f } else { Fallback::after_write(f) })?;
    let mut res = crate::redirect::found(&format!("{origin}/login/otp"));
    res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(&ctx.app.cookie_key, now));
    Ok(Step::Done(res))
}

/// `@current_pseudonym.as_json(methods: :user_code)`: every column but
/// the secrets, `stuck_sis_fields` as its list, then `user_code`.
async fn pseudonym_as_json(pool: &canvas_db::PgPool, id: i64, user_code: Option<&str>) -> Result<Value, Fallback> {
    const EXCLUDED: &[&str] =
        &["crypted_password", "password_salt", "reset_password_token", "persistence_token", "single_access_token", "perishable_token", "sis_ssha"];
    let rows = canvas_db::quizzes_store::rows_as_json(pool, "pseudonyms", "id = ANY($1)", "", &[id]).await.map_err(Fallback::after_write)?;
    let Some(Ok(Value::Object(row))) = rows.first().map(|r| serde_json::from_str::<Value>(r)) else {
        return Err(Fallback::AFTER_WRITE);
    };
    let mut out = serde_json::Map::new();
    for (k, v) in row {
        if EXCLUDED.contains(&k.as_str()) {
            continue;
        }
        let v = match (k.as_str(), v) {
            ("stuck_sis_fields", v) => {
                Value::Array(v.as_str().unwrap_or("").split(',').filter(|f| !f.is_empty()).map(|f| Value::String(f.into())).collect())
            }
            (k, Value::String(t)) if k.ends_with("_at") => match chrono::NaiveDateTime::parse_from_str(&t, "%Y-%m-%dT%H:%M:%S%.f") {
                Ok(dt) => Value::String(super::fmt_time(dt)),
                Err(_) => Value::String(t),
            },
            (_, v) => v,
        };
        out.insert(k, v);
    }
    out.insert("user_code".into(), json!(user_code));
    Ok(Value::Object(out))
}

/// A raise Rails answers itself (an error after a write stays Rails' raise).
fn kept(f: &Fallback) -> bool {
    [Fallback::RAISED, Fallback::AFTER_WRITE, Fallback::TEMPLATE_ERROR].iter().any(|k| k.0 == f.0)
}
