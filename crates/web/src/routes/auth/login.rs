//! `LoginController` & `Login::CanvasController`
//! (`app/controllers/login_controller.rb`, `app/controllers/login/canvas_controller.rb`,
//! `app/controllers/login/shared.rb`, `lib/canvas/security/login_registry.rb`):
//! - `GET    /login` (`login#new`)
//! - `GET    /login/:id` (`login#new`)
//! - `POST   /login/canvas` (`login/canvas#create`)
//! - `DELETE /logout` (`login#destroy`)
//! - `GET    /logout` (`login#logout_landing`)
//!
//! Security invariants enforced natively in Rust:
//! 1. Exact Authlogic crypto (`ScryptProvider("4000$8$1$")` + `Sha512` transition + `{SSHA}`).
//! 2. Exact `Canvas::Security::LoginRegistry` lockout & rapid-login throttle via Redis.
//! 3. Session cookie read/write strictly through `canvas_core::{cookie, marshal}` + fixation reset.
//! 4. CSRF verification + `_csrf_token` rotation on login/logout.
//! 5. Open-redirect protection on `return_to` (`clean_return_to`).
//! 6. Suspended/deleted pseudonym and deleted user refusal.

use axum::body::{Body, to_bytes};
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::auth_rows::{self as db, AuthAccountRow, AuthPseudonymRow};
use canvas_policy::ids::{AccountId, UserId};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, Fallback, Params, json as api_json};
use crate::ctx::{Ctx, CtxError};
use crate::proxy;
use crate::redirect;
use crate::routes::auth::crypto::{
    canvas_slug, friendly_token, normalize_unique_id, random_uuid, scrypt_encrypt,
    verify_pseudonym_password,
};
use crate::routes::auth::login_pages;
use crate::routes::auth::oauth2;
use crate::routes::auth::redis_client::RedisClient;
use crate::routes::auth::session_cookie::{
    SessionHash, SessionVal, clean_return_to, fresh_csrf_cookie, hash_get, hash_get_str,
};
use crate::routes::auth::{
    Outcome, account_setting_bool, account_setting_str, eval_policy, fmt_time, fmt_time_opt, parse_local_id,
};

const MAX_BODY: usize = 1 << 20;

const LOGIN_SAVED_SESSION_KEYS: &[&str] = &[
    "return_to",
    "oauth",
    "oauth2",
    "confirm",
    "enrollment",
    "expected_user_id",
    "masquerade_return_to",
    "oauth2_nonce",
];

const VALID_AUTH_TYPES: &[&str] = &[
    "apple",
    "canvas",
    "cas",
    "clever",
    "facebook",
    "github",
    "google",
    "ldap",
    "linkedin",
    "microsoft",
    "openid_connect",
    "saml",
    "saml_idp_discovery",
];

pub async fn login_new(State(app): State<AppState>, mut req: Request) -> Response {
    // a login controller's `new` keeps going after `invalidate_session`
    req.extensions_mut().insert(crate::ctx::AllowVoidedSession);
    run_web(app, req, |ctx, parts, params, origin| {
        login_new_action(ctx, parts, params, origin, None)
    })
    .await
}

pub async fn login_new_with_id(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    // Specific provider routes (`login/cas`, `login/ldap`, `login/saml`, etc.)
    // precede `get "login/:id" => "login#new"` in config/routes.rb. Proxy them!
    const RESERVED_LOGIN_SUBROUTES: &[&str] = &[
        "canvas",
        "cas",
        "ldap",
        "saml",
        "saml_idp_discovery",
        "apple",
        "clever",
        "facebook",
        "github",
        "google",
        "linkedin",
        "microsoft",
        "openid_connect",
        "otp",
        "session_token",
        "oauth",
        "oauth2",
    ];
    if id == "otp" && req.method() == axum::http::Method::GET {
        return crate::routes::auth::otp::new(State(app), req).await;
    }
    if id == "session_token" && req.method() == axum::http::Method::GET {
        return super::session_token::session_token(State(app), req).await;
    }
    if id == "cas" {
        return run_web(app, req, crate::routes::auth::cas::new_action).await;
    }
    if id == "openid_connect" {
        return run_web(app, req, |ctx, parts, params, origin| {
            crate::routes::auth::oidc::new_action(ctx, parts, params, origin, None)
        })
        .await;
    }
    if let Some(t) = ["google", "microsoft", "clever"].into_iter().find(|t| *t == id) {
        return crate::routes::auth::oidc::oauth2_provider_new_without_id(app, req, t).await;
    }
    if RESERVED_LOGIN_SUBROUTES.contains(&id.as_str()) {
        let (parts, body) = req.into_parts();
        return proxy::forward_parts(&app, parts, body, "external/specialized login provider").await;
    }
    let mut req = req;
    req.extensions_mut().insert(crate::ctx::AllowVoidedSession);
    run_web(app, req, move |ctx, parts, params, origin| {
        login_new_action(ctx, parts, params, origin, Some(id))
    })
    .await
}

pub async fn canvas_create(State(app): State<AppState>, req: Request) -> Response {
    run_web(app, req, canvas_create_action).await
}

pub async fn logout_destroy(State(app): State<AppState>, req: Request) -> Response {
    run_web(app, req, logout_destroy_action).await
}

/// `POST /login/saml` (`login/saml#create`). Only the `parse_response`
/// before_action is ported: a message that can't be XML answers as
/// `rescue_from SAML2::InvalidMessage` does. A message that may be XML (an
/// IdP's real response) goes to Rails.
pub async fn saml_create(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    if id == "openid_connect" {
        return run_web(app, req, |ctx, parts, params, origin| {
            crate::routes::auth::oidc::new_action(ctx, parts, params, origin, None)
        })
        .await;
    }
    if let Some(t) = ["google", "microsoft"].into_iter().find(|t| *t == id) {
        return crate::routes::auth::oidc::oauth2_provider_new_without_id(app, req, t).await;
    }
    if id != "saml" {
        let (parts, body) = req.into_parts();
        return proxy::forward_parts(&app, parts, body, "POST /login/:id").await;
    }
    run_web(app, req, |ctx, _parts, params, _origin| async move {
        if ctx.login.is_some() {
            return Err(Fallback("saml create with a session"));
        }
        // `forbid_on_files_domain`: `HostUrl.is_file_host?` is false, as
        // `config/domain.yml` sets no `files_domain` (and the test host is
        // both hosts)
        // `HTTP_POST.decode`: `SAMLRequest || SAMLResponse`, then `Base64.decode64`
        let Some(b64) = params.get("SAMLRequest").or_else(|| params.get("SAMLResponse")) else {
            return Err(Fallback("saml create without a message"));
        };
        if b64.len() > 65536 {
            return Err(Fallback("saml create large message"));
        }
        let xml = canvas_core::security::ruby_decode64(b64);
        // strict `Nokogiri::XML` fails on a document that can't start with `<`
        // (allowing whitespace or a byte order mark first)
        if xml.first().is_none_or(|b| matches!(b, b'<' | b' ' | b'\t' | b'\n' | b'\r' | 0xEF | 0xFE | 0xFF)) {
            return Err(Fallback("saml create message may be XML"));
        }
        let mut res = (StatusCode::BAD_REQUEST, "SAML2::CorruptMessage").into_response();
        let h = res.headers_mut();
        for (k, v) in [
            ("content-type", "text/plain; charset=utf-8"),
            ("cache-control", "no-cache"),
            ("vary", "Accept"),
            ("x-content-type-options", "nosniff"),
            ("x-xss-protection", "1; mode=block"),
            ("referrer-policy", "no-referrer-when-downgrade"),
            ("x-download-options", "noopen"),
            ("x-permitted-cross-domain-policies", "none"),
        ] {
            h.insert(k, axum::http::HeaderValue::from_static(v));
        }
        // the masked `_csrf_token` every Rails response sets
        let masked = crate::session::masked_csrf_token(&ctx.csrf.token);
        h.append(
            header::SET_COOKIE,
            axum::http::HeaderValue::from_str(&crate::session::csrf_set_cookie(&masked)).expect("url-encoded token"),
        );
        Ok(res)
    })
    .await
}

/// `GET /login/openid_connect/:id` (`Login::OpenidConnectController#new`).
pub async fn oidc_new_with_id(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    run_web(app, req, move |ctx, parts, params, origin| {
        crate::routes::auth::oidc::new_action(ctx, parts, params, origin, Some(id))
    })
    .await
}

/// `GET`/`POST /login/oauth2/callback` (`Login::OAuth2Controller#create`).
pub async fn oauth2_callback(State(app): State<AppState>, req: Request) -> Response {
    run_web(app, req, crate::routes::auth::oidc::callback_action).await
}

pub async fn logout_post(State(app): State<AppState>, req: Request) -> Response {
    run_web(app, req, |ctx, parts, params, origin| async move {
        if params
            .get("_method")
            .is_some_and(|m| m.eq_ignore_ascii_case("delete"))
        {
            logout_destroy_action(ctx, parts, params, origin).await
        } else {
            Err(Fallback::method_override_or_no_route(params.get("_method")))
        }
    })
    .await
}

pub async fn logout_landing(State(app): State<AppState>, req: Request) -> Response {
    run_web(app, req, logout_landing_action).await
}

pub(super) async fn run_web<F, Fut>(app: AppState, req: Request, handler: F) -> Response
where
    F: FnOnce(Ctx, axum::http::request::Parts, Params, String) -> Fut,
    Fut: std::future::Future<Output = Outcome>,
{
    let (parts, body) = req.into_parts();
    let Ok(bytes) = to_bytes(body, MAX_BODY).await else {
        return proxy::forward_parts(&app, parts, Body::empty(), "body too large").await;
    };
    let ctx = match Ctx::build(&app, &parts).await {
        Ok(c) => c,
        Err(CtxError::Unsupported(why)) => {
            return proxy::forward_parts(&app, parts, Body::from(bytes), why).await;
        }
        Err(e) => return e.into_response(),
    };
    let mut params = Params::from_query(parts.uri.query().unwrap_or(""));
    if params.get("session_token").is_some() {
        return proxy::forward_parts(
            &app,
            parts,
            Body::from(bytes),
            "initiate_session_from_token",
        )
        .await;
    }
    if !bytes.is_empty() {
        let ct = parts
            .headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if ct.starts_with("application/x-www-form-urlencoded") {
            params = params.with_form(&bytes);
        } else if ct.starts_with("application/json") {
            match serde_json::from_slice(&bytes) {
                Ok(Value::Object(map)) => params = params.with_json(map),
                _ => {
                    return proxy::forward_parts(&app, parts, Body::from(bytes), "invalid JSON body")
                        .await;
                }
            }
        } else {
            return proxy::forward_parts(&app, parts, Body::from(bytes), "non-form body").await;
        }
    }
    if params.malformed() {
        return proxy::forward_parts(&app, parts, Body::from(bytes), "malformed params").await;
    }
    if ctx.session.as_ref().is_some_and(|s| s.pending_otp) {
        let csrf_ok = !ctx.csrf.checked
            || matches!(parts.method, axum::http::Method::GET | axum::http::Method::HEAD)
            || [params.get("authenticity_token"), header_str(&parts.headers, "x-csrf-token")]
                .iter()
                .any(|t| ctx.csrf.accepts(*t));
        if csrf_ok {
            return match super::otp::pending_otp(&ctx, &parts).await {
                Ok(res) => res,
                Err(Fallback(why)) => proxy::forward_parts(&app, parts, Body::from(bytes), why).await,
            };
        }
        return crate::page::error_pages::invalid_authenticity(app, parts, bytes).await;
    }

    let scheme = parts
        .headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("http");
    let host = parts
        .headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("localhost");
    let origin = format!("{scheme}://{host}");

    let parts_for_fallback = parts.clone();
    match handler(ctx, parts, params, origin).await {
        Ok(res) => res,
        // `InvalidAuthenticityToken` from the handler's own check: the `AUT` answer
        Err(Fallback("CSRF token")) => crate::page::error_pages::invalid_authenticity(app, parts_for_fallback, bytes).await,
        Err(Fallback(why)) => {
            proxy::forward_parts(&app, parts_for_fallback, Body::from(bytes), why).await
        }
    }
}

/// `login/new.html.erb`: an SSO's error from the flash (`@headers = false`).
/// The flash is discarded as the response commits the session.
async fn delegated_message_page(
    ctx: Ctx,
    parts: &axum::http::request::Parts,
    mut sess: SessionHash,
    origin: &str,
) -> Outcome {
    use crate::page::{Page, Shell};
    let message = sess
        .get("flash")
        .and_then(|flash| hash_get(flash, "flashes"))
        .and_then(|flashes| hash_get_str(flashes, "delegated_message"))
        .unwrap_or_default();
    sess.delete("flash");
    let now_ts = ctx.clock.now().timestamp();
    let req = crate::page::Req::from_parts(ctx, parts);
    let shell = match req.ctx.login {
        Some(_) => Shell::load(&req).await?,
        None => Shell::load_anonymous(&req).await?,
    };
    let content = format!(
        r#"<div id="unauthorized_holder">
  <div id="unauthorized_message">
    <h2 class="ui-state-error">
      Failed to Log In
    </h2>
    <p>
      {}
    </p>
    <p>
      You can try to <a href="{origin}/login">log in again</a>.
    </p>
  </div>
</div>
"#,
        crate::page::nav::esc(&message)
    );
    let page = Page {
        // `provide :page_title do` keeps the block's whitespace
        title: Some("\n  Failed to Log In\n".into()),
        css_bundles: vec!["unauthorized_message"],
        no_headers: true,
        // no `before_action` called `js_env`: no head `CANVAS_COOKIE_CONSENT_STATE` script
        js_env_from_view: true,
        content,
        ..Default::default()
    };
    let mut res = crate::page::render(&req, &shell, page).await?;
    res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(&req.ctx.app.cookie_key, now_ts));
    Ok(res)
}

fn is_json_request(parts: &axum::http::request::Parts) -> bool {
    wants_json(&parts.headers, parts.uri.path())
}

/// `request.format.json?`: a `.json` path, else the first Accept type when
/// Rails trusts the header (an XHR, or a list without `*/*`); a
/// browser-like list from a plain request is HTML.
pub(super) fn wants_json(headers: &HeaderMap, path: &str) -> bool {
    if path.ends_with(".json") {
        return true;
    }
    let accept = header_str(headers, "accept").unwrap_or("");
    let xhr = header_str(headers, "x-requested-with").is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let browser_like = accept.contains(',') && accept.split(',').any(|t| t.trim().starts_with("*/*"));
    (xhr || !browser_like) && accept.split(',').next().is_some_and(|t| t.trim().starts_with("application/json"))
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

// ============================================================================
// GET /login and GET /login/:id (`LoginController#new`)
// ============================================================================

async fn login_new_action(
    ctx: Ctx,
    parts: axum::http::request::Parts,
    params: Params,
    origin: String,
    path_id: Option<String>,
) -> Outcome {
    if ctx.login.is_some()
        && params.get("force_login").is_none()
        && params.get("confirm").is_none()
        && params.get("expected_user_id").is_none()
        && !ctx
            .session
            .as_ref()
            .is_some_and(|s| s.used_remember_me_token)
    {
        let key = &ctx.app.cookie_key;
        let now_ts = ctx.clock.now().timestamp();
        let cookie = SessionHash::from_headers_with_expiry(key, &parts.headers, now_ts, ctx.session_expire_after)
            .to_set_cookie(key, now_ts);
        return cache_busted_redirect(&ctx, &format!("{origin}/"), Some(cookie));
    }

    if params.get("needs_cookies") == Some("1") {
        let page_req = crate::page::Req::from_parts(ctx.clone(), &parts);
        let shell = match ctx.login {
            Some(_) => crate::page::Shell::load(&page_req).await?,
            None => crate::page::Shell::load_anonymous(&page_req).await?,
        };
        let l = shell.locale.as_str();
        let title = crate::i18n::t(l, "shared.unauthorized.titles.unauthorized_action", "Unauthorized", &[]);
        let heading = crate::page::nav::esc(&crate::i18n::t(
            l,
            "shared.unauthorized.headings.needs_cookies",
            "Cookies Required",
            &[],
        ));
        let body_msg = crate::page::nav::esc(&crate::i18n::t_inferred(
            l,
            "Please adjust your security preferences before continuing.",
            &[],
        ));
        let content = format!(
            "<div id=\"unauthorized_message\" class=\"ic-Error-page\">\n      <img class=\"ic-Error-img\" role=\"presentation\" alt=\"\" aria-hidden=\"true\" src=\"/images/500_pageerror.svg\">\n      <h1>{heading}</h1>\n      <p>{body_msg}</p>\n</div>\n"
        );
        let mut body_classes = Vec::with_capacity(2);
        if params.get("embedded").is_some() {
            body_classes.push("embedded");
        }
        body_classes.push("full-width");
        let page = crate::page::Page {
            title: Some(format!("  {title}\n")),
            body_classes,
            content,
            js_env_from_view: true,
            ..crate::page::Page::default()
        };
        let mut res = crate::page::render(&page_req, &shell, page).await?;
        *res.status_mut() = StatusCode::UNAUTHORIZED;
        let key = &ctx.app.cookie_key;
        let now_ts = ctx.clock.now().timestamp();
        let mut sess = SessionHash::from_headers_with_expiry(key, &parts.headers, now_ts, ctx.session_expire_after);
        let sid = sess.ensure_session_id();
        if let Some(rc) = parts.extensions.get::<crate::request_context::RequestContext>() {
            rc.load_session_id(&sid);
        }
        let (_, csrf) = fresh_csrf_cookie();
        res.headers_mut().append(header::SET_COOKIE, csrf);
        res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
        let is_xhr = header_str(&parts.headers, "x-requested-with")
            .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
        return Ok(super::login_redirect::cache_buster(is_xhr, res));
    }

    let cookie_key = &ctx.app.cookie_key;
    let now_ts = ctx.clock.now().timestamp();
    // `invalidate_session` reset a void session: a fresh one is written
    let (mut sess, mut sess_dirty) = if ctx.voided_session {
        (SessionHash::default(), true)
    } else {
        (SessionHash::from_headers_with_expiry(cookie_key, &parts.headers, now_ts, ctx.session_expire_after), false)
    };

    // a loaded session (a cookie, or a login) is written back with its expiry
    let has_session = ctx.session.is_some() || ctx.login.is_some();
    let delegated_message = sess
        .get("flash")
        .and_then(|flash| hash_get(flash, "flashes"))
        .and_then(|flashes| hash_get_str(flashes, "delegated_message"))
        .is_some();

    if let Some(exp) = params.get("expected_user_id") {
        let n: i64 = api::paginate::ruby_to_i(exp);
        sess.set_i64("expected_user_id", n);
        sess_dirty = true;
    }
    if let Some(c) = params.get("confirm") {
        sess.set_str("confirm", c);
        sess_dirty = true;
    }
    if let Some(e) = params.get("enrollment") {
        sess.set_str("enrollment", e);
        sess_dirty = true;
    }

    let login_hint = params
        .get("login_hint")
        .map(str::to_string)
        .or_else(|| {
            ctx.login
                .as_ref()
                .and_then(|l| l.pseudonym.as_ref())
                .map(|p| p.unique_id.clone())
        })
        .or_else(|| params.get("pseudonym_session[unique_id]").map(str::to_string));

    let requested_provider = if params.get("canvas_login").is_some() {
        Some("canvas".to_string())
    } else {
        params
            .get("authentication_provider")
            .map(str::to_string)
            .or(path_id)
            .or_else(|| params.get("id").map(str::to_string))
    };

    let pool = ctx.app.db.default_pool();
    let root_row = db::find_account(pool, ctx.domain_root_account.id)
        .await
        .map_err(crate::api::raised::db_err)?;

    // `redirect_to_discovery_url` (`discovery_page_allowed?` is false, so
    // only `auth_discovery_url` counts) without an explicit provider
    if requested_provider.is_none()
        && let Some(ref root) = root_row
        && let Some(setting) = auth_discovery_url(root.settings.as_deref())?
    {
        // a relative URL gets the request's host; a delegated message is
        // appended as `message=`
        let delegated = sess
            .get("flash")
            .and_then(|flash| hash_get(flash, "flashes"))
            .and_then(|flashes| hash_get_str(flashes, "delegated_message"));
        // `URI.parse(5)`: no `to_str`
        if delegated.is_some() && !matches!(setting, Yaml::Str(_)) {
            return Err(Fallback::raised(
                "URI::InvalidURIError",
                format!("bad URI (is not URI?): {}", crate::api::raised::ruby_inspect_yaml(&setting)),
            ));
        }
        let mut url = discovery_redirect_target(setting)?;
        if let Some(msg) = delegated {
            if !super::cas::ruby_uri_ok(&url) {
                return Err(Fallback::raised("URI::InvalidURIError", format!("bad URI (is not URI?): {url:?}")));
            }
            // `URI.parse(url).query`: a `?` before any fragment
            let has_query = url.split('#').next().is_some_and(|u| u.contains('?'));
            url.push(if has_query { '&' } else { '?' });
            url.push_str("message=");
            url.push_str(&canvas_serializers::attachment::canvadoc_uri_escape(&msg));
        }
        let url = crate::redirect::location(&origin, &url);
        // `redirect_to`'s `ILLEGAL_HEADER_VALUE_REGEX`
        if url.bytes().any(|b| b < 0x20 && b != b'\t') {
            return Err(Fallback::raised(
                "ActionController::Redirecting::UnsafeRedirectError",
                format!("The redirect URL {url} contains one or more illegal HTTP header field character. Set of legal characters defined in https://datatracker.ietf.org/doc/html/rfc7230#section-3.2.6"),
            ));
        }
        if axum::http::HeaderValue::from_str(&url).is_err() {
            return Err(Fallback("login discovery redirect"));
        }
        let cookie = (sess_dirty || has_session).then(|| sess.to_set_cookie(cookie_key, now_ts));
        if cookie.is_none()
            && let Some(rc) = parts.extensions.get::<crate::request_context::RequestContext>()
        {
            rc.forget_session_id();
        }
        return cache_busted_redirect(&ctx, &url, cookie);
    }

    // `flash[:delegated_message]`: the SSO error page
    if delegated_message {
        return delegated_message_page(ctx, &parts, sess, &origin).await;
    }

    let mut redirect_id: Option<String> = None;
    let auth_type = if let Some(ref req_prov) = requested_provider {
        let found = if VALID_AUTH_TYPES.contains(&req_prov.as_str()) {
            db::find_active_auth_provider_by_type(pool, ctx.domain_root_account.id, req_prov)
                .await
                .map_err(crate::api::raised::db_err)?
        } else if let Some(id) = parse_local_id(req_prov)? {
            db::find_active_auth_provider_by_id(pool, ctx.domain_root_account.id, id)
                .await
                .map_err(crate::api::raised::db_err)?
        } else {
            None
        };
        let Some(ap) = found else {
            // Rails raises ActiveRecord::RecordNotFound -> 404 HTML page
            return not_found_page(ctx, &parts).await;
        };
        let t = ap.auth_type.unwrap_or_else(|| "canvas".to_string());
        if req_prov != &t {
            redirect_id = Some(req_prov.clone());
        }
        t
    } else {
        let active = db::list_active_auth_providers(pool, ctx.domain_root_account.id)
            .await
            .map_err(crate::api::raised::db_err)?;
        active
            .first()
            .and_then(|ap| ap.auth_type.clone())
            .unwrap_or_else(|| "canvas".to_string())
    };

    // Build `{origin}/login/{auth_type}` (or `/{id}`) + optional `login_hint`
    let mut url = format!("{origin}/login/{auth_type}");
    if let Some(ref rid) = redirect_id {
        if matches!(
            auth_type.as_str(),
            "cas" | "saml" | "saml_idp_discovery" | "clever" | "google" | "microsoft" | "openid_connect"
        ) {
            url.push('/');
            url.push_str(rid);
        } else {
            url.push_str("?id=");
            url.push_str(&form_urlencoded::byte_serialize(rid.as_bytes()).collect::<String>());
        }
    }
    if let Some(ref hint) = login_hint {
        let sep = if url.contains('?') { '&' } else { '?' };
        let enc: String = form_urlencoded::byte_serialize(hint.as_bytes()).collect();
        url.push_str(&format!("{sep}login_hint={enc}"));
    }

    let cookie = (sess_dirty || has_session).then(|| sess.to_set_cookie(cookie_key, now_ts));
    if cookie.is_none()
        && let Some(rc) = parts.extensions.get::<crate::request_context::RequestContext>()
    {
        rc.forget_session_id();
    }
    let mut res = cache_busted_redirect(&ctx, &url, cookie)?;
    if ctx.voided_session
        && let Some(c) = destroy_remember_me_cookie(
            ctx.app.db.default_pool(),
            &parts.headers,
            ctx.session_writes.as_ref(),
        )
        .await
    {
        res.headers_mut().append(header::SET_COOKIE, c);
    }
    Ok(res)
}

/// A login redirect as Rails sends it: the cache buster's `no-store`, the
/// session cookie when there is a session, and a masked `_csrf_token`.
pub(super) fn cache_busted_redirect(ctx: &Ctx, url: &str, session_cookie: Option<axum::http::HeaderValue>) -> Outcome {
    let mut res = redirect::found(url);
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
    h.insert(header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
    if let Some(cookie) = session_cookie {
        h.append(header::SET_COOKIE, cookie);
    }
    let masked = crate::session::masked_csrf_token(&ctx.csrf.token);
    h.append(
        header::SET_COOKIE,
        axum::http::HeaderValue::from_str(&crate::session::csrf_set_cookie(&masked)).expect("url-encoded token"),
    );
    Ok(res)
}

/// `settings[:auth_discovery_url]` when truthy. The SSO settings API
/// stores JSON scalars as given, so it can be a number or `true`.
fn auth_discovery_url(settings: Option<&str>) -> Result<Option<Yaml>, Fallback> {
    let Some(raw) = settings else {
        return Ok(None);
    };
    // `serialize :settings, type: Hash`: nil loads as `{}`
    let entries = match crate::api::raised::yaml(raw)? {
        Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e) => e,
        Yaml::Nil => return Ok(None),
        _ => {
            return Err(Fallback::raised(
                "ActiveRecord::SerializationTypeMismatch",
                "can't load `settings`: was supposed to be a Hash".into(),
            ));
        }
    };
    for (k, v) in entries {
        if matches!(&k, Yaml::Symbol(s) | Yaml::Str(s) if s == "auth_discovery_url") {
            return Ok(match v {
                Yaml::Nil | Yaml::Bool(false) => None,
                v => Some(v),
            });
        }
    }
    Ok(None)
}

/// `redirect_to setting`: anything but a String goes through `url_for`'s
/// `handle_model_call`, which calls `to_model` on it.
fn discovery_redirect_target(setting: Yaml) -> Result<String, Fallback> {
    match setting {
        Yaml::Str(s) => Ok(s),
        other => Err(no_to_model(&yaml_scalar_json(&other))),
    }
}

/// The JSON a `forward_url` renders for the setting.
fn yaml_scalar_json(v: &Yaml) -> Value {
    match v {
        Yaml::Str(s) => Value::String(s.clone()),
        Yaml::Int(i) => json!(i),
        Yaml::Float(f) => json!(f),
        Yaml::Bool(b) => json!(b),
        other => Value::String(crate::api::raised::ruby_inspect_yaml(other)),
    }
}

/// `NoMethodError` for `value.to_model` (Ruby 3.4 wording).
fn no_to_model(v: &Value) -> Fallback {
    let receiver = match v {
        Value::Bool(true) => "true".to_string(),
        Value::Number(n) if n.is_f64() => "an instance of Float".to_string(),
        Value::Number(_) => "an instance of Integer".to_string(),
        _ => "an instance of String".to_string(),
    };
    Fallback::raised("NoMethodError", format!("undefined method 'to_model' for {receiver}"))
}

// ============================================================================
// POST /login/canvas (`Login::CanvasController#create`)
// ============================================================================

async fn canvas_create_action(
    ctx: Ctx,
    parts: axum::http::request::Parts,
    params: Params,
    origin: String,
) -> Outcome {
    let pool = ctx.app.db.default_pool();
    let is_json = is_json_request(&parts);

    // `before_action :validate_auth_type`
    let Some(canvas_aac) =
        db::find_active_auth_provider_by_type(pool, ctx.domain_root_account.id, "canvas")
            .await
            .map_err(crate::api::raised::db_err)?
    else {
        // `take!` raises RecordNotFound before `create` checks the CSRF token
        return not_found_page(ctx, &parts).await;
    };

    let cookie_key = &ctx.app.cookie_key;
    let root_row = db::find_account(pool, ctx.domain_root_account.id)
        .await
        .map_err(crate::api::raised::db_err)?;

    let now_dt = ctx.clock.now();
    let now_ts = now_dt.timestamp();
    let now = now_dt.naive_utc();
    let mut sess = SessionHash::from_headers_with_expiry(
        cookie_key,
        &parts.headers,
        now_ts,
        ctx.session_expire_after,
    );

    // 1. CSRF check (`Login::CanvasController#create` lines 57-63)
    //    If authenticity_token param is present OR referer is NOT trusted, verify CSRF!
    let has_auth_token_param = params.value("authenticity_token").is_some();
    let referer = header_str(&parts.headers, "referer");
    let trusted_referer = is_trusted_referer(root_row.as_ref(), referer);
    if ctx.csrf.checked && (has_auth_token_param || !trusted_referer) {
        let submitted = [
            params.get("authenticity_token"),
            header_str(&parts.headers, "x-csrf-token"),
        ];
        if !submitted.iter().any(|t| ctx.csrf.accepts(*t)) {
            return unsuccessful_login(
                &ctx,
                &parts,
                &params,
                root_row.as_ref(),
                &mut sess,
                cookie_key,
                now_ts,
                is_json,
                "Invalid Authenticity Token",
            )
            .await;
        }
    }

    // 2. Session fixation protection (`reset_session_for_login`)
    sess.reset_saving_keys(LOGIN_SAVED_SESSION_KEYS);

    // 3. Blank password check
    let unique_id_raw = params
        .get("pseudonym_session[unique_id]")
        .unwrap_or("")
        .trim()
        .to_string();
    let password = params.get("pseudonym_session[password]").unwrap_or("");
    if params.value("pseudonym_session").is_none() || password.is_empty() {
        return unsuccessful_login(
            &ctx,
            &parts,
            &params,
            root_row.as_ref(),
            &mut sess,
            cookie_key,
            now_ts,
            is_json,
            "No password was given",
        )
        .await;
    }

    let remember_me = matches!(
        params.get("pseudonym_session[remember_me]"),
        Some("1") | Some("true")
    );

    if unique_id_raw.len() > 255 {
        return unsuccessful_login(
            &ctx,
            &parts,
            &params,
            root_row.as_ref(),
            &mut sess,
            cookie_key,
            now_ts,
            is_json,
            "Please verify your username or password and try again.",
        )
        .await;
    }

    let unique_id_norm = normalize_unique_id(&unique_id_raw)?;

    // If LDAP providers are active on this root account, defer non-Canvas matches to Rails
    let has_ldap = db::find_active_auth_provider_by_type(pool, ctx.domain_root_account.id, "ldap")
        .await
        .map_err(crate::api::raised::db_err)?
        .is_some();

    // 4. Locate pseudonym in domain_root_account (`Pseudonym.custom_find_by_unique_id`)
    let attempted = db::find_pseudonym_for_canvas_login(
        pool,
        ctx.domain_root_account.id,
        &unique_id_norm,
    )
    .await
    .map_err(crate::api::raised::db_err)?;

    // Track site_admin fallback lookup (`Pseudonym.authenticate`)
    let mut matched_pseudonym: Option<(AuthPseudonymRow, bool)> = None;
    let mut login_error: Option<LoginError> = None;

    if let Some(ref ps) = attempted {
        if ps.authentication_provider_type.as_deref() == Some("ldap") {
            return Err(Fallback("LDAP pseudonym login"));
        }
        let (pw_ok, needs_rehash) = verify_pseudonym_password(
            &ps.crypted_password,
            &ps.password_salt,
            ps.sis_ssha.as_deref(),
            ps.password_auto_generated.unwrap_or(false),
            password,
        );
        if !pw_ok && has_ldap && ps.authentication_provider_id.is_none() {
            return Err(Fallback("LDAP fallback login"));
        }
        let acct_for_ps = root_row.as_ref();
        login_error = audit_login_registry(pool, ctx.app.test_mode, ps, acct_for_ps, pw_ok, now).await;
        if login_error.is_none() && pw_ok {
            matched_pseudonym = Some((ps.clone(), needs_rehash));
        } else if !pw_ok {
            let _ = db::increment_pseudonym_failed_login(pool, ps.id, now).await;
        }
    } else {
        // write-safety-reset: no pseudonym matched; nothing above ran
        if has_ldap {
            return Err(Fallback("LDAP JIT/lookup login"));
        }
        // Check trusted accounts (site_admin) via `Pseudonym.authenticate`
        let site_admin = canvas_db::accounts::special(pool, "site_admin")
            .await
            .map_err(crate::api::raised::db_err)?;
        if let Some(sa) = site_admin
            && sa.id != ctx.domain_root_account.id
        {
            let sa_row = db::find_account(pool, sa.id)
                .await
                .map_err(crate::api::raised::db_err)?;
            let candidates =
                db::find_pseudonyms_in_accounts_by_unique_id(pool, &[sa.id], &unique_id_norm)
                    .await
                    .map_err(crate::api::raised::db_err)?;
            for ps in candidates {
                let (pw_ok, needs_rehash) = verify_pseudonym_password(
                    &ps.crypted_password,
                    &ps.password_salt,
                    ps.sis_ssha.as_deref(),
                    ps.password_auto_generated.unwrap_or(false),
                    password,
                );
                let err = audit_login_registry(
                    pool,
                    ctx.app.test_mode,
                    &ps,
                    sa_row.as_ref(),
                    pw_ok,
                    now,
                )
                .await;
                if login_error.is_none() {
                    login_error = err;
                }
                if pw_ok && login_error.is_none() {
                    matched_pseudonym = Some((ps, needs_rehash));
                    break;
                }
            }
        }
    }

    // 5. Handle lockout / throttle errors from `LoginRegistry`
    if let Some(err) = login_error {
        let msg = match err {
            LoginError::RemainingAttempts2 => {
                "Please verify your username or password and try again. After 2 more attempt(s), your account will be locked."
            }
            LoginError::RemainingAttempts1 => {
                "Please verify your username or password and try again. After 1 more attempt(s), your account will be locked."
            }
            LoginError::FinalAttempt => {
                "We've received several incorrect username or password entries. To protect your account, it has been locked. Please contact your system administrator."
            }
            LoginError::TooManyAttempts => {
                "Too many failed login attempts. Please try again later or contact your system administrator."
            }
            LoginError::TooRecentLogin => {
                "You have recently logged in multiple times too quickly. Please wait a few seconds and try again."
            }
        };
        return unsuccessful_login(
            &ctx,
            &parts,
            &params,
            root_row.as_ref(),
            &mut sess,
            cookie_key,
            now_ts,
            is_json,
            msg,
        )
        .await.map_err(Fallback::after_write);
    }

    let Some((mut ps, needs_rehash)) = matched_pseudonym else {
        // Invalid credentials, unknown user, or suspended pseudonym (never matched by active_only!)
        let link_url = root_row
            .as_ref()
            .and_then(|r| account_setting_str(r.settings.as_deref(), "login_help_url"))
            .filter(|u| !u.is_empty());
        let link_url = match link_url {
            Some(u) => Some(u),
            None => canvas_db::settings::get(pool, "invalid_login_faq_url")
                .await
                .ok()
                .flatten()
                .filter(|u| !u.is_empty()),
        };
        if let Some(url) = link_url {
            let escaped = url
                .replace('&', "&amp;")
                .replace('"', "&quot;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            let msg = format!(
                "Please verify your username or password and try again. Trouble logging in? <a href=\"{escaped}\">Check out our Login FAQs</a>."
            );
            return unsuccessful_login(
                &ctx,
                &parts,
                &params,
                root_row.as_ref(),
                &mut sess,
                cookie_key,
                now_ts,
                is_json,
                &msg,
            )
            .await.map_err(Fallback::after_write);
        }
        return unsuccessful_login(
            &ctx,
            &parts,
            &params,
            root_row.as_ref(),
            &mut sess,
            cookie_key,
            now_ts,
            is_json,
            "Please verify your username or password and try again.",
        )
        .await.map_err(Fallback::after_write);
    };

    // 6. Check user availability (deleted user refused!)
    let user = db::find_user(pool, ps.user_id)
        .await
        .map_err(crate::api::raised::db_err)?;
    let Some(user) = user else {
        return unsuccessful_login(
            &ctx,
            &parts,
            &params,
            root_row.as_ref(),
            &mut sess,
            cookie_key,
            now_ts,
            is_json,
            "That user account has been deleted.  Please contact your system administrator to have your account re-activated.",
        )
        .await;
    };
    if user.workflow_state == "deleted" {
        return unsuccessful_login(
            &ctx,
            &parts,
            &params,
            root_row.as_ref(),
            &mut sess,
            cookie_key,
            now_ts,
            is_json,
            "That user account has been deleted.  Please contact your system administrator to have your account re-activated.",
        )
        .await;
    }

    // 7. Check MFA / wrong-account redirect / terms of use
    let login_aac_id = ps.authentication_provider_id.unwrap_or(canvas_aac.id);
    let otp_passed = {
        let peer = parts.extensions.get::<axum::extract::ConnectInfo<std::net::SocketAddr>>().map(|c| c.0.ip());
        let ip = crate::remote_ip::remote_ip(&parts.headers, peer).map(|ip| ip.to_string());
        let cookie = crate::routes::auth::session_cookie::cookie_raw(&parts.headers, "canvas_otp_remember_me")
            .and_then(|c| canvas_core::cookie::rack_unescape(&c));
        otp_remember_me_valid(pool, &ctx.app.encryption_keys, user.id, cookie.as_deref(), ip.as_deref(), ctx.clock.now()).await?
    };
    // `successful_login` raises after the login's writes and audit record,
    // so an error here waits for them (`raised_after_login`)
    let mut raised_after_login: Option<Fallback> = None;
    let pending_otp = !otp_passed
        && mfa_required_at_login(pool, &user, login_aac_id, &canvas_aac)
            .await
            .unwrap_or_else(|e| {
                raised_after_login = Some(e);
                false
            });
    // `redirect_if_wrong_account`: a pseudonym of another root account
    // either goes home, or logs in here with a notice
    let mut wrong_account: Option<Result<String, String>> = None;
    if raised_after_login.is_none() && !pending_otp && ps.account_id != ctx.domain_root_account.id {
        let root = ctx.domain_root_account.id;
        let return_to = sess.get("return_to").and_then(SessionVal::as_str);
        let oauth2_blank = match sess.get("oauth2") {
            None | Some(SessionVal::Nil) => true,
            Some(SessionVal::Hash(e, _)) => e.is_empty(),
            Some(SessionVal::Str(b, _)) => b.iter().all(u8::is_ascii_whitespace),
            Some(_) => false,
        };
        let go_home = return_to.as_deref().is_none_or(|r| r.trim().is_empty() || r == "/")
            && oauth2_blank
            && !db::has_user_account_association(pool, root, user.id).await.map_err(crate::api::raised::db_err)?
            && !eval_policy(&ctx, &[user.id], &[root], |p| p.grants(p.account(AccountId(root)), Some(UserId(user.id)), "read"))
                .await?;
        wrong_account = Some(if go_home {
            // `dashboard_url(host: HostUrl.context_host(..), cross_domain_login: request.host_with_port)`
            let host = crate::routes::modules::default_host(&ctx).unwrap_or_else(|| "localhost".into());
            let scheme = origin.split("://").next().unwrap_or("http");
            let here: String = form_urlencoded::byte_serialize(origin.split("://").nth(1).unwrap_or_default().as_bytes()).collect();
            Ok(format!("{scheme}://{host}/?cross_domain_login={here}"))
        } else {
            let home = db::find_account(pool, ps.account_id).await.map_err(crate::api::raised::db_err)?;
            let locale = crate::api::locale::infer(&ctx, crate::api::locale::Context::None).await?;
            let here_name = root_row.as_ref().and_then(|r| r.name.clone()).unwrap_or_default();
            let home_name = home.and_then(|a| a.name).unwrap_or_default();
            Err(crate::i18n::t_inferred(
                &locale,
                "You are logged in at %{institution1} using your credentials from %{institution2}",
                &[("institution1", &here_name), ("institution2", &home_name)],
            ))
        });
    }
    let require_terms = if raised_after_login.is_some() || pending_otp || matches!(wrong_account, Some(Ok(_))) {
        false
    } else {
        check_require_acceptance_of_terms(pool, ctx.domain_root_account.id, root_row.as_ref(), &user)
            .await
            .unwrap_or_else(|e| {
                raised_after_login = Some(e);
                false
            })
    };

    // 8. `login_assertions_for_user` + persistence_token + optional scrypt rehash
    let new_persistence = if ps.persistence_token.is_empty() {
        let tok = canvas_slug(Some("pseudo"), 15);
        ps.persistence_token = tok.clone();
        Some(tok)
    } else {
        None
    };
    let rehash = if needs_rehash {
        let salt = friendly_token(20);
        let crypted = scrypt_encrypt(password, &salt);
        Some((crypted, salt))
    } else {
        None
    };
    let peer = parts
        .extensions
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|c| c.0.ip());
    let remote_ip = crate::remote_ip::remote_ip(&parts.headers, peer).map(|ip| ip.to_string());

    db::record_pseudonym_successful_login(
        pool,
        &ps,
        remote_ip.as_deref(),
        new_persistence.as_deref(),
        rehash.as_ref().map(|(c, s)| (c.as_str(), s.as_str())),
        now,
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;

    let new_ws = if user.workflow_state != "registered" {
        Some("registered")
    } else {
        None
    };
    let new_tz = if user.time_zone.is_none() {
        root_row
            .as_ref()
            .and_then(|r| r.default_time_zone.as_deref())
            .or(Some("UTC"))
    } else {
        None
    };
    let _ = db::register_user_and_set_tz(pool, user.id, new_ws, new_tz, now).await;

    // `PseudonymSession#save_cookie`: a `SessionPersistenceToken` and its
    // `pseudonym_credentials` cookie for two weeks
    let remember_cookie: Option<String> = if remember_me {
        let salt = crate::routes::auth::crypto::random_hex(8);
        let token = crate::routes::auth::crypto::random_hex(32);
        // `Authlogic::CryptoProviders::BCrypt.encrypt(salt, token)`: cost 10, `$2a$`
        let crypted = bcrypt::hash_with_result(format!("{salt}{token}"), 10)
            .map_err(crate::api::Fallback::after_write)?
            .format_for_version(bcrypt::Version::TwoA);
        let id = canvas_db::auth_remember::insert_session_persistence_token(pool, ps.id, &crypted, &salt, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        let value = format!("{id}::{}::{token}", ps.persistence_token);
        let expires = (now_dt + chrono::Duration::weeks(2)).format("%a, %d %b %Y %H:%M:%S GMT");
        let enc: String = form_urlencoded::byte_serialize(value.as_bytes()).collect();
        // `secure` is Authlogic's default (`session_options[:secure]` is nil),
        // and ActionDispatch writes a secure cookie only on an SSL request
        origin.starts_with("https://").then(|| {
            format!("pseudonym_credentials={enc}; path=/; expires={expires}; secure; httponly")
        })
    } else {
        None
    };

    // 9. Audit login record
    let auth_uuid = random_uuid();
    let req_id = header_str(&parts.headers, "x-request-id")
        .map(str::to_string)
        .unwrap_or_else(random_uuid);
    let _ = db::insert_authentication_audit(
        pool,
        &auth_uuid,
        ps.account_id,
        "login",
        ps.id,
        &req_id,
        user.id,
        now,
    )
    .await;
    if let Some(e) = raised_after_login {
        return Err(e);
    }

    // 10. Persist session cookie + rotate CSRF cookie
    sess.set_str("pseudonym_credentials", &ps.persistence_token);
    sess.set_i64("pseudonym_credentials_id", ps.id);
    sess.set_i64("login_aac", login_aac_id);
    let is_xhr = header_str(&parts.headers, "x-requested-with")
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let user_gid = crate::session_sync::global_base(pool).await.ok().map(|b| b + user.id);
    if pending_otp {
        // `successful_login` stops here: the next page is the OTP prompt
        sess.set("pending_otp", SessionVal::Bool(true));
        let (_, csrf_cookie) = fresh_csrf_cookie();
        let sess_cookie = sess.to_set_cookie(cookie_key, now_ts);
        let mut res = if is_json {
            api_json::Encoding::from_headers(&parts.headers).render(StatusCode::OK, json!({ "otp_required": true }))
        } else {
            let mut r = redirect::found(&format!("{origin}/login/otp"));
            if !is_xhr {
                r.headers_mut().insert(header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
                r.headers_mut().insert(header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
            }
            r
        };
        if let Some(gid) = user_gid {
            res.headers_mut().insert("x-canvas-user-id", axum::http::HeaderValue::from(gid));
        }
        if let Some(c) = remember_cookie.as_deref().and_then(|c| c.parse().ok()) {
            res.headers_mut().append(header::SET_COOKIE, c);
        }
        res.headers_mut().append(header::SET_COOKIE, sess_cookie);
        res.headers_mut().append(header::SET_COOKIE, csrf_cookie);
        return Ok(res);
    }
    sess.delete("shown_instfs_pixel");
    match wrong_account {
        Some(Ok(home)) => {
            let (_, csrf_cookie) = fresh_csrf_cookie();
            let sess_cookie = sess.to_set_cookie(cookie_key, now_ts);
            let mut res = if is_json {
                api_json::Encoding::from_headers(&parts.headers).render(StatusCode::OK, json!({ "location": home }))
            } else {
                let mut r = redirect::found(&home);
                if !is_xhr {
                    r.headers_mut().insert(header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
                    r.headers_mut().insert(header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
                }
                r
            };
            if let Some(gid) = user_gid {
                res.headers_mut().insert("x-canvas-user-id", axum::http::HeaderValue::from(gid));
            }
            if let Some(c) = remember_cookie.as_deref().and_then(|c| c.parse().ok()) {
                res.headers_mut().append(header::SET_COOKIE, c);
            }
            res.headers_mut().append(header::SET_COOKIE, sess_cookie);
            res.headers_mut().append(header::SET_COOKIE, csrf_cookie);
            return Ok(res);
        }
        Some(Err(notice)) => sess.flash_keep_set("notice", &notice),
        None => {}
    }
    if require_terms {
        sess.set("require_terms", SessionVal::Bool(true));
    }

    // 11. Determine redirect target with OPEN-REDIRECT PROTECTION
    let redirect_target = if let Some(oauth2_val) = sess.get("oauth2").cloned() {
        oauth2::confirmation_redirect_after_login(&ctx, &mut sess, &oauth2_val, user.id, &origin)
            .await.map_err(Fallback::after_write)?
    } else if let Some(confirm) = sess.delete("confirm").and_then(|v| v.as_str()) {
        let enrollment = sess.delete("enrollment").and_then(|v| v.as_str());
        let expected_uid = sess.delete("expected_user_id").and_then(|v| v.as_i64());
        let mut q = vec![("login_success".to_string(), "1".to_string())];
        if let Some(enr) = enrollment {
            q.push(("enrollment".to_string(), enr));
        }
        if expected_uid == Some(user.id) {
            q.push(("confirm".to_string(), "1".to_string()));
        }
        let qs: String = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(q)
            .finish();
        format!("/register/{confirm}?{qs}")
    } else {
        let raw_return_to = sess.delete("return_to").and_then(|v| v.as_str());
        // SECURITY: validate any stored return_to through `clean_return_to` to block open redirects!
        raw_return_to
            .as_deref()
            .and_then(|rt| clean_return_to(rt, &origin))
            .unwrap_or_else(|| format!("{origin}/?login_success=1"))
    };

    let (_, csrf_cookie) = fresh_csrf_cookie();
    let sess_cookie = sess.to_set_cookie(cookie_key, now_ts);

    let mut res = if is_json {
        let body = login_success_json(&ps, user.uuid.as_deref(), &redirect_target);
        api_json::Encoding::from_headers(&parts.headers).render(StatusCode::OK, body)
    } else {
        let mut r = redirect::found(&redirect_target);
        if !is_xhr {
            r.headers_mut().insert(header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
            r.headers_mut().insert(header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
        }
        r
    };
    if let Some(gid) = user_gid {
        res.headers_mut().insert("x-canvas-user-id", axum::http::HeaderValue::from(gid));
    }
    if let Some(c) = remember_cookie.as_deref().and_then(|c| c.parse().ok()) {
        res.headers_mut().append(header::SET_COOKIE, c);
    }
    res.headers_mut().append(header::SET_COOKIE, sess_cookie);
    res.headers_mut().append(header::SET_COOKIE, csrf_cookie);
    Ok(res)
}

fn yaml_time_to_naive_utc(t: yaml::Time) -> Option<chrono::NaiveDateTime> {
    let date = chrono::NaiveDate::from_ymd_opt(t.year, t.month as u32, t.day as u32)?;
    let time = chrono::NaiveTime::from_hms_nano_opt(t.hour as u32, t.min as u32, t.sec as u32, t.nsec)?;
    let dt = chrono::NaiveDateTime::new(date, time);
    if t.utc || t.utc_offset == 0 {
        Some(dt)
    } else {
        Some(dt - chrono::Duration::seconds(t.utc_offset as i64))
    }
}

fn yaml_hash_time(raw: Option<&str>, key: &str) -> Option<chrono::NaiveDateTime> {
    let raw = raw?;
    let val = yaml::decode(raw).ok()?;
    let pairs = match val {
        Yaml::Hash(p) | Yaml::HashWithIndifferentAccess(p) => p,
        _ => return None,
    };
    for (k, v) in pairs {
        let matched = matches!(&k, Yaml::Symbol(s) | Yaml::Str(s) if s == key);
        if matched {
            return match v {
                Yaml::Time(t) | Yaml::DateTime(t) => yaml_time_to_naive_utc(t),
                _ => None,
            };
        }
    }
    None
}

/// `User#validate_otp_secret_key_remember_me_cookie(cookies["canvas_otp_remember_me"],
/// request.remote_ip)`: `time-ip...-hmac`, no older than 30 days, naming
/// this IP, HMAC-SHA1 of `"time-sorted ips.otp_secret_key"` under any key.
async fn otp_remember_me_valid(
    pool: &canvas_db::PgPool,
    keys: &[String],
    user_id: i64,
    cookie: Option<&str>,
    remote_ip: Option<&str>,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<bool, Fallback> {
    let Some(cookie) = cookie else { return Ok(false) };
    // `String#split("-")` drops trailing empty fields
    let mut parts: Vec<&str> = cookie.split('-').collect();
    while parts.last() == Some(&"") {
        parts.pop();
    }
    let (time, ips, hmac) = match parts.as_slice() {
        [] => (0, &[][..], None),
        [t] => (api::paginate::ruby_to_i(t), &[][..], None),
        [t, ips @ .., h] => (api::paginate::ruby_to_i(t), ips, Some(*h)),
    };
    if time < (now - chrono::Duration::days(30)).timestamp() || !remote_ip.is_some_and(|ip| ips.contains(&ip)) {
        return Ok(false);
    }
    let Some(hmac) = hmac else { return Ok(false) };
    let secret = match db::user_otp_secret(pool, user_id).await.map_err(crate::api::raised::db_err)? {
        Some((Some(enc), salt)) => Some(
            canvas_core::security::decrypt_password(&enc, salt.as_deref().unwrap_or_default(), "otp_secret_key", keys)
                .ok_or_else(|| Fallback::raised("OpenSSL::Cipher::CipherError", "bad decrypt".into()))?,
        ),
        _ => None,
    };
    let mut sorted: Vec<&str> = ips.to_vec();
    sorted.sort_unstable();
    let mut fields = vec![time.to_string()];
    fields.extend(sorted.iter().map(|s| s.to_string()));
    let signed = format!("{}.{}", fields.join("-"), secret.unwrap_or_default());
    Ok(keys.iter().any(|k| canvas_core::token::hashed(&signed, k) == hmac))
}

/// `successful_login`'s MFA step: `User#mfa_settings` (no pseudonym hint at
/// login) and the login provider's `mfa_required?` / `skip_internal_mfa`.
async fn mfa_required_at_login(
    pool: &canvas_db::PgPool,
    user: &db::AuthUserRow,
    login_aac_id: i64,
    canvas_aac: &db::AuthProviderRow,
) -> Result<bool, Fallback> {
    let provider_settings = if login_aac_id == canvas_aac.id {
        Some(canvas_aac.settings.clone())
    } else {
        db::find_auth_provider_settings(pool, login_aac_id).await.map_err(crate::api::raised::db_err)?
    };
    let flag = |settings: Option<&str>, key: &str| {
        settings
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .and_then(|v| v.get(key).cloned())
            .is_some_and(|v| {
                matches!(v, Value::Bool(true))
                    || v.as_str().is_some_and(|s| matches!(s, "1" | "true"))
            })
    };
    if flag(provider_settings.as_deref(), "skip_internal_mfa") {
        return Ok(false);
    }
    // `Account#mfa_settings`: the setting, else :disabled; 3 is
    // `:required_for_admins`. Any other symbol is `None`, matching no
    // `case` branch (an admin can save any string).
    let mfa_of = |account_settings: Option<&str>| -> Option<u8> {
        match crate::routes::auth::account_setting_str(account_settings, "mfa_settings").as_deref().map(|v| v.trim_start_matches(':')) {
            None | Some("disabled") => Some(0),
            Some("optional") => Some(1),
            Some("required") => Some(2),
            Some("required_for_admins") => Some(3),
            Some(_) => None,
        }
    };
    // `AuthenticationProvider#mfa_required?`
    let provider_mfa_required = |provider: Option<&str>, provider_account: Option<&str>| -> Result<bool, Fallback> {
        Ok(match mfa_of(provider_account) {
            Some(0) => false,
            Some(2) => true,
            _ => flag(provider, "mfa_required"),
        })
    };
    let rows = db::mfa_pseudonyms(pool, user.id).await.map_err(crate::api::raised::db_err)?;
    let mut setting: Option<u8> = None;
    for r in &rows {
        if r.provider_settings.is_some()
            && provider_mfa_required(r.provider_settings.as_deref(), r.provider_account_settings.as_deref())?
        {
            setting = Some(2);
            break;
        }
    }
    if setting.is_none() {
        // the `case` results `.max` compares, `nil` included
        let mut levels: Vec<Option<u8>> = Vec::new();
        let mut seen = Vec::new();
        for r in rows.iter().filter(|r| r.active_root) {
            if seen.contains(&r.account_id) {
                continue;
            }
            seen.push(r.account_id);
            let level = match mfa_of(r.account_settings.as_deref()) {
                // an admin anywhere under this root or site admin: required
                Some(3) => {
                    let site_admin = canvas_db::accounts::special(pool, "site_admin")
                        .await
                        .map_err(crate::api::raised::db_err)?
                        .map_or(0, |a| a.id);
                    if db::has_account_users_for(pool, user.id, r.account_id, site_admin)
                        .await
                        .map_err(crate::api::raised::db_err)?
                    {
                        setting = Some(2);
                        break;
                    }
                    Some(1)
                }
                n => n,
            };
            if level == Some(2) {
                setting = Some(2);
                break;
            }
            levels.push(level);
        }
        if setting.is_none() {
            setting = ruby_max(&levels)?;
        }
    }
    let login_provider_account = db::find_auth_provider_account_settings(pool, login_aac_id)
        .await
        .map_err(crate::api::raised::db_err)?;
    let login_provider_required = provider_mfa_required(provider_settings.as_deref(), login_provider_account.as_deref())?;
    Ok(match setting.unwrap_or(0) {
        2 => true,
        1 => user.otp_secret_key_enc.is_some() || login_provider_required,
        _ => false,
    })
}

/// `Array#max` over `Integer`s and `nil`s: mixing them raises the way
/// Ruby compares the next element against the max so far.
fn ruby_max(levels: &[Option<u8>]) -> Result<Option<u8>, Fallback> {
    let mut iter = levels.iter().copied();
    let Some(mut max) = iter.next() else {
        return Ok(None);
    };
    for level in iter {
        max = match (max, level) {
            (Some(m), Some(n)) => Some(m.max(n)),
            (None, None) => None,
            (Some(m), None) => {
                return Err(Fallback::raised("ArgumentError", format!("comparison of NilClass with {m} failed")));
            }
            (None, Some(_)) => {
                return Err(Fallback::raised("ArgumentError", "comparison of Integer with nil failed".into()));
            }
        };
    }
    Ok(max)
}

/// Exact port of `Account#terms_required?` + `Account#require_acceptance_of_terms?(user)`.
pub(crate) async fn check_require_acceptance_of_terms(
    pool: &canvas_db::PgPool,
    root_account_id: i64,
    root_row: Option<&AuthAccountRow>,
    user: &db::AuthUserRow,
) -> Result<bool, Fallback> {
    let tos = db::find_terms_of_service(pool, root_account_id)
        .await
        .map_err(crate::api::raised::db_err)?;
    let (terms_required, tos_updated_at) = match tos {
        Some(t) => (!(t.terms_type == "no_terms" || t.passive), t.terms_updated_at),
        None => {
            let global_req = canvas_db::settings::get(pool, "terms_required")
                .await
                .ok()
                .flatten()
                .map(|s| s == "true")
                .unwrap_or(true);
            let acct_req = root_row
                .map(|r| {
                    account_setting_bool(r.settings.as_deref(), "account_terms_required", true)
                })
                .unwrap_or(true);
            (global_req && acct_req, None)
        }
    };
    if !terms_required {
        return Ok(false);
    }

    let soc2_start = if let Some(raw) = canvas_db::settings::get(pool, "SOC2_start_date")
        .await
        .ok()
        .flatten()
    {
        // `Setting.get(...).to_time`; `created_at < nil` raises
        let parsed = crate::time_parse::string_to_time(&raw, chrono::Utc::now().naive_utc())
            .map_err(|e| match e {
                crate::time_parse::Invalid::Raised(m) => Fallback::raised("ArgumentError", m),
                crate::time_parse::Invalid::Unmodeled => Fallback::raised("ArgumentError", "argument out of range".into()),
            })?;
        parsed.ok_or_else(|| {
            Fallback::raised("ArgumentError", "comparison of ActiveSupport::TimeWithZone with nil failed".into())
        })?
    } else {
        chrono::NaiveDate::from_ymd_opt(2015, 5, 16)
            .expect("valid date")
            .and_hms_opt(0, 0, 0)
            .expect("valid time")
    };
    if user.created_at < soc2_start {
        return Ok(false);
    }

    let terms_changed_at = tos_updated_at.or_else(|| {
        yaml_hash_time(
            root_row.and_then(|r| r.settings.as_deref()),
            "terms_changed_at",
        )
    });
    let last_accepted = yaml_hash_time(user.preferences.as_deref(), "accepted_terms");
    if let Some(accepted) = last_accepted
        && (terms_changed_at.is_none() || terms_changed_at.is_some_and(|c| accepted > c))
    {
        return Ok(false);
    }
    Ok(true)
}

#[allow(clippy::too_many_arguments)]
async fn unsuccessful_login(
    ctx: &Ctx,
    parts: &axum::http::request::Parts,
    params: &Params,
    root_row: Option<&AuthAccountRow>,
    sess: &mut SessionHash,
    cookie_key: &canvas_core::cookie::CookieKey,
    now_ts: i64,
    is_json: bool,
    message: &str,
) -> Outcome {
    if is_json {
        let res = api_json::Encoding::default()
            .render(StatusCode::BAD_REQUEST, json!({ "errors": [message] }));
        Ok(res)
    } else {
        let root = root_row.ok_or(Fallback::NOT_FOUND)?;
        login_pages::render_login_error(
            ctx, parts, params, root, sess.to_set_cookie(cookie_key, now_ts), message,
        )
        .await
    }
}

fn login_success_json(ps: &AuthPseudonymRow, user_uuid: Option<&str>, location: &str) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), json!(ps.id));
    m.insert("user_id".into(), json!(ps.user_id));
    m.insert("account_id".into(), json!(ps.account_id));
    m.insert("workflow_state".into(), json!(ps.workflow_state));
    m.insert("unique_id".into(), json!(ps.unique_id));
    m.insert("login_count".into(), json!(ps.login_count + 1));
    m.insert("failed_login_count".into(), json!(0));
    m.insert("last_request_at".into(), fmt_time_opt(ps.last_request_at));
    m.insert("last_login_at".into(), fmt_time_opt(ps.current_login_at));
    m.insert("current_login_at".into(), fmt_time_opt(ps.current_login_at));
    m.insert("last_login_ip".into(), json!(ps.current_login_ip));
    m.insert("current_login_ip".into(), json!(ps.current_login_ip));
    m.insert("position".into(), json!(ps.position));
    m.insert("created_at".into(), json!(fmt_time(ps.created_at)));
    m.insert("updated_at".into(), json!(fmt_time(ps.updated_at)));
    m.insert("sis_user_id".into(), json!(ps.sis_user_id));
    m.insert("integration_id".into(), json!(ps.integration_id));
    m.insert(
        "authentication_provider_id".into(),
        json!(ps.authentication_provider_id),
    );
    m.insert("declared_user_type".into(), json!(ps.declared_user_type));
    m.insert("user_code".into(), json!(user_uuid));
    // `pseudonym.as_json(methods: :user_code)` keeps its root, then `merge(location:)`
    json!({ "pseudonym": Value::Object(m), "location": location })
}

// ============================================================================
// DELETE /logout (`LoginController#destroy`) & GET /logout (`logout_landing`)
// ============================================================================

async fn logout_destroy_action(
    ctx: Ctx,
    parts: axum::http::request::Parts,
    params: Params,
    origin: String,
) -> Outcome {
    if ctx.csrf.checked {
        let submitted = [
            params.get("authenticity_token"),
            header_str(&parts.headers, "x-csrf-token"),
        ];
        if !submitted.iter().any(|t| ctx.csrf.accepts(*t)) {
            return Err(Fallback("CSRF token"));
        }
    }
    if ctx.login.is_none() {
        // `before_action :require_user` halts before `destroy`
        let mut res = redirect::found(&format!("{origin}/login"));
        res.headers_mut().insert(header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-cache"));
        res.extensions_mut().insert(crate::session_sync::Filters::Halted);
        return Ok(res);
    }
    let login = ctx.login.as_ref().map(|l| (l.user.id, l.pseudonym.as_ref().map(|p| (p.id, p.account_id))));
    let (redirect_url, cookies) = logout_current_user_for_idp(&ctx, &parts, &origin, login).await?;
    let target = match redirect_url {
        None => format!("{origin}/login"),
        Some(Value::String(url)) => url,
        // `redirect_to 5` raises after the logout's writes
        Some(other) => return Err(no_to_model(&other)),
    };
    let mut res = redirect::found(&target);
    let is_xhr = header_str(&parts.headers, "x-requested-with")
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    if !is_xhr {
        res.headers_mut().insert(header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
        res.headers_mut().insert(header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
    }
    for c in cookies {
        res.headers_mut().append(header::SET_COOKIE, c);
    }
    Ok(res)
}

/// `Login::Shared#logout_current_user_for_idp` for the user (and login) a
/// request authenticated as: the provider's logout redirect, and the
/// cookies `logout_current_user` sets (a fresh session, the cleared
/// remember-me cookie, a new CSRF token).
pub(super) async fn logout_current_user_for_idp(
    ctx: &Ctx,
    parts: &axum::http::request::Parts,
    origin: &str,
    login: Option<(i64, Option<(i64, i64)>)>,
) -> Result<(Option<Value>, Vec<axum::http::HeaderValue>), Fallback> {
    let origin = origin.to_string();
    let cookie_key = &ctx.app.cookie_key;
    let pool = ctx.app.db.default_pool();
    let now_dt = ctx.clock.now();
    let now_ts = now_dt.timestamp();
    let now = now_dt.naive_utc();
    let incoming = SessionHash::from_headers_with_expiry(
        cookie_key,
        &parts.headers,
        now_ts,
        ctx.session_expire_after,
    );

    // `Login::Shared#logout_current_user_for_idp`: compute IdP logout redirect.
    let mut redirect_url: Option<Value> = None;
    if let Some(aac_id) = incoming.get_i64("login_aac")
        && let Some(ap) = db::find_auth_provider_by_id_any(pool, aac_id)
            .await
            .map_err(crate::api::raised::db_err)?
    {
        match ap.auth_type.as_deref() {
            Some("canvas") | Some("ldap") => {
                let root_row = db::find_account(pool, ctx.domain_root_account.id)
                    .await
                    .map_err(crate::api::raised::db_err)?;
                let has_discovery = auth_discovery_url(
                    root_row.as_ref().and_then(|a| a.settings.as_deref()),
                )?
                .is_some_and(|u| !matches!(&u, Yaml::Str(s) if s.is_empty()));
                if !has_discovery {
                    let suffix = if ap.auth_type.as_deref() == Some("ldap") {
                        "/login/ldap"
                    } else {
                        "/login/canvas"
                    };
                    redirect_url = Some(Value::String(format!("{origin}{suffix}")));
                }
            }
            Some(_) => redirect_url = Some(delegated_logout_redirect(ctx, &incoming, &ap, &origin).await?),
            // the base class has no `user_logout_redirect`
            None => {}
        }
    }

    // `session[:just_logged_out] = Time.now.utc if
    // @current_pseudonym&.account&.feature_enabled?(:force_login_after_logout)`
    let mut just_logged_out = false;
    if let Some((_, Some((_, ps_account_id)))) = login {
        let site_admin = crate::site_admin::id(ctx).await?;
        let env = canvas_flags::Env {
            pool,
            registry: &ctx.app.flags,
            site_admin_id: Some(site_admin),
            domain_root_account_id: Some(ctx.domain_root_account.id),
            local: ctx.app.test_mode,
        };
        let account = canvas_flags::Target::account(&env, ps_account_id).await?;
        if env.feature_enabled(&account, "force_login_after_logout").await? {
            just_logged_out = true;
        }
    }
    if let Some((user_id, ps)) = login {
        let _ = db::update_user_last_logged_out(pool, user_id, now).await;
        if let Some((ps_id, ps_account_id)) = ps {
            let auth_uuid = random_uuid();
            let req_id = header_str(&parts.headers, "x-request-id")
                .map(str::to_string)
                .unwrap_or_else(random_uuid);
            let _ = db::insert_authentication_audit(
                pool,
                &auth_uuid,
                ps_account_id,
                "logout",
                ps_id,
                &req_id,
                user_id,
                now,
            )
            .await;
        }
    }

    // `PseudonymSession#destroy_cookie`: destroy the remember-me
    // `SessionPersistenceToken` and clear the browser cookie
    let clear_remember = destroy_remember_me_cookie(pool, &parts.headers, ctx.session_writes.as_ref()).await;

    // `reset_session` in `logout_current_user`: a fresh session. The
    // `flash[:logged_out]` set before it goes too (Rails 8's
    // `reset_session` sets `flash = nil`).
    let mut out_sess = SessionHash::default();
    if just_logged_out {
        out_sess.set("just_logged_out", SessionVal::time_utc(ctx.clock.now()));
    }
    let sess_cookie = out_sess.to_set_cookie(cookie_key, now_ts);
    let (_, csrf_cookie) = fresh_csrf_cookie();

    let mut cookies = vec![sess_cookie];
    cookies.extend(clear_remember);
    cookies.push(csrf_cookie);
    Ok((redirect_url, cookies))
}

/// `user_logout_redirect` for an `AuthenticationProvider::Delegated` (every
/// type but canvas and LDAP).
async fn delegated_logout_redirect(
    ctx: &Ctx,
    sess: &SessionHash,
    ap: &canvas_db::auth_rows::AuthProviderRow,
    origin: &str,
) -> Result<Value, Fallback> {
    let blank = |v: Option<&str>| v.is_none_or(|s| s.trim().is_empty());
    match ap.auth_type.as_deref() {
        Some("cas") => return super::cas::logout_url(ap.auth_base.as_deref(), &format!("{origin}/login/cas/{}", ap.id)).map(Value::String),
        Some("openid_connect") if !blank(ap.log_out_url.as_deref()) => {
            let id_token = sess.get("oidc_id_token").and_then(SessionVal::as_str);
            let endpoint = ap.log_out_url.as_deref().unwrap_or_default();
            if let Some(url) = super::oidc::end_session_url(endpoint, ap.entity_id.as_deref(), &format!("{origin}/login"), id_token) {
                return Ok(Value::String(url));
            }
        }
        // `idp_metadata.identity_providers.first.single_logout_services`:
        // the synthetic metadata has one only with a `log_out_url`
        Some("saml") => {
            let settings: Value = serde_json::from_str(&ap.settings).unwrap_or(Value::Null);
            let set = |k: &str| settings.get(k).is_some_and(|v| !v.is_null() && v != "" && v != &json!([]));
            if set("metadata") || set("signing_keys") || !blank(ap.log_out_url.as_deref()) {
                return Err(Fallback("SAML single logout redirect"));
            }
        }
        _ => {}
    }
    // `Delegated#user_logout_redirect`
    let pool = ctx.app.db.default_pool();
    let account = db::find_account(pool, ap.account_id).await.map_err(crate::api::raised::db_err)?;
    match auth_discovery_url(account.as_ref().and_then(|a| a.settings.as_deref()))? {
        Some(Yaml::Str(url)) => return Ok(Value::String(crate::redirect::location(origin, &url))),
        Some(other) => return Ok(yaml_scalar_json(&other)),
        None => {}
    }
    let primary = db::list_active_auth_providers(pool, ap.account_id).await.map_err(crate::api::raised::db_err)?;
    Ok(Value::String(match primary.first().and_then(|p| p.auth_type.as_deref()) {
        Some("canvas" | "ldap") => format!("{origin}/login"),
        _ => format!("{origin}/logout"),
    }))
}

/// `PseudonymSession#destroy_cookie`: deletes the `SessionPersistenceToken`
/// row named by the `pseudonym_credentials` cookie (or freshly rotated by
/// `persist_by_cookie` on this request) and returns the cookie-clearing
/// `Set-Cookie` header when the cookie was present.
pub(super) async fn destroy_remember_me_cookie(
    pool: &canvas_db::PgPool,
    headers: &HeaderMap,
    slot: Option<&crate::session_sync::UserIdSlot>,
) -> Option<axum::http::HeaderValue> {
    let rotated = slot.and_then(|s| s.take_remember());
    let has_cookie = super::session_cookie::has_remember_me_cookie(headers);
    if let Some(rem) = rotated {
        let _ = canvas_db::auth_remember::delete_session_persistence_token(pool, rem.new_token_id).await;
    } else if let Some(raw) = super::session_cookie::cookie_raw(headers, "pseudonym_credentials")
        && let Some(decoded) = canvas_core::cookie::rack_unescape(&raw)
    {
        let mut split = decoded.split("::");
        if let (Some(tid_str), Some(pt), Some(uuid)) = (split.next(), split.next(), split.next())
            && !tid_str.is_empty()
            && !pt.is_empty()
            && !uuid.is_empty()
            && let Ok(token_id) = tid_str.parse::<i64>()
            && let Ok(Some(row)) = canvas_db::auth_remember::find_token_with_pseudonym(pool, token_id).await
            && row.persistence_token == pt
            && bcrypt::verify(format!("{}{}", row.token_salt, uuid), &row.crypted_token).unwrap_or(false)
        {
            let _ = canvas_db::auth_remember::delete_session_persistence_token(pool, row.id).await;
        }
    }
    if has_cookie {
        Some(axum::http::HeaderValue::from_static(
            "pseudonym_credentials=; path=/; max-age=0; expires=Thu, 01 Jan 1970 00:00:00 GMT",
        ))
    } else {
        None
    }
}

async fn logout_landing_action(
    ctx: Ctx,
    parts: axum::http::request::Parts,
    _params: Params,
    origin: String,
) -> Outcome {
    if ctx.login.is_some() {
        return logout_confirm_page(ctx, &parts).await;
    }
    let has_flash_logged_out = {
        let sess = SessionHash::from_headers_with_expiry(
            &ctx.app.cookie_key,
            &parts.headers,
            ctx.clock.now().timestamp(),
            ctx.session_expire_after,
        );
        sess.get("flash")
            .and_then(|f| hash_get(f, "flashes"))
            .and_then(|fl| hash_get(fl, "logged_out"))
            .is_some_and(|v| !matches!(v, SessionVal::Nil | SessionVal::Bool(false)))
    };
    if has_flash_logged_out {
        // unreachable from a logout: `reset_session` drops the flash
        return Err(Fallback("logout_landing HTML page"));
    }
    if ctx.session_cookie.is_none() {
        if let Some(rc) = parts.extensions.get::<crate::request_context::RequestContext>() {
            rc.forget_session_id();
        }
    }
    let xhr = header_str(&parts.headers, "x-requested-with")
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let res = redirect::found(&format!("{origin}/login"));
    Ok(super::login_redirect::cache_buster(xhr, res))
}

/// `rescue_action_in_public` for a `RecordNotFound` in an HTML request:
/// `render_rescue_action` writes `session[:last_error_id]` (nil, as no
/// `ErrorReport` is kept for a 404) and renders `shared/errors/404_message`.
pub(super) async fn not_found_page(ctx: Ctx, parts: &axum::http::request::Parts) -> Outcome {
    let mut req = crate::page::Req::from_parts(ctx, parts);
    req.ctx.localized = true;
    // Only a referer from a context asset can trigger send_broken_content!.
    // Keep serving the login form and other non-context referers locally.
    let mut headers = parts.headers.clone();
    if let Some(referer) = header_str(&headers, "referer") {
        let path = referer.split_once("://").map_or(referer, |(_, rest)| {
            rest.find('/').map_or("", |i| &rest[i..])
        });
        if !["/courses/", "/groups/", "/users/", "/accounts/", "/api/"]
            .iter()
            .any(|p| path.starts_with(p))
        {
            headers.remove(header::REFERER);
        }
    }
    crate::page::error_pages::not_found_page(&req, &headers, None).await
}

/// Both login forms and logout confirmation explicitly render an HTML
/// template. Rails also tries HTML for a wildcard anywhere in the list.
pub(super) fn accepts_html(parts: &axum::http::request::Parts) -> bool {
    let accept = header_str(&parts.headers, "accept").unwrap_or_default();
    !parts.uri.path().ends_with(".json")
        && (accept.is_empty() || accept.contains("text/html") || accept.contains("*/*"))
}

/// The shared page renderer sets the HTML cache buster. Rails skips it
/// for XHR, leaving Rack::ETag to set Cache-Control.
pub(super) fn login_page_cache(headers: &HeaderMap, mut res: Response) -> Response {
    if crate::page::error_pages::is_xhr(headers) {
        res.headers_mut().remove(header::CACHE_CONTROL);
        res.headers_mut().remove(header::PRAGMA);
        res
    } else {
        super::login_redirect::no_cache(res)
    }
}

pub(super) async fn missing_login_template(ctx: Ctx, parts: &axum::http::request::Parts) -> Outcome {
    let mut req = crate::page::Req::from_parts(ctx, parts);
    req.ctx.localized = true;
    req.html_format = false;
    crate::page::error_pages::render_missing_template_at(&mut req, &parts.headers, Default::default()).await
}

/// `login#logout_landing` for a logged-in user: `render :logout_confirm`.
async fn logout_confirm_page(ctx: Ctx, parts: &axum::http::request::Parts) -> Outcome {
    // the layout renders the flash's notices; other page state isn't ported
    if ctx.session.as_ref().is_some_and(|s| s.page_state_besides_flash || s.require_terms) {
        return Err(Fallback("logout_confirm with session state"));
    }
    let had_flash = ctx.session.as_ref().is_some_and(|s| s.flash.is_some());
    if !accepts_html(parts) {
        return missing_login_template(ctx, parts).await;
    }
    let mut req = crate::page::Req::from_parts(ctx, parts);
    req.ctx.localized = true;
    let shell = crate::page::Shell::load(&req).await?;
    let l = shell.locale.as_str();
    let esc = crate::page::nav::esc;
    let a = crate::page::assets::get().map_err(Fallback)?;
    let logo = a.path_to_asset("images/login/canvas-logo.svg");
    let csrf_input = if req.ctx.csrf.protect {
        let token = crate::session::masked_csrf_token(&req.ctx.csrf.token);
        format!(r#"<input type="hidden" name="authenticity_token" value="{}" autocomplete="off" />"#, esc(&token))
    } else {
        String::new()
    };
    let logo_alt = esc(&crate::i18n::t_inferred(l, "Canvas by Instructure", &[]));
    let page_title = crate::i18n::t(l, "login.logout_confirm.page_title", "Log Out", &[]);
    let h1 = esc(&crate::i18n::t(l, "login.logout_confirm.log_out", "Log Out", &[]));
    let body_text = esc(&crate::i18n::t(l, "login.logout_confirm.details.log_out", "Are you sure you want to log out of Canvas?", &[]));
    let cancel_lbl = esc(&crate::i18n::t_inferred(l, "Cancel", &[]));
    let logout_btn = esc(&crate::i18n::t_inferred(l, "Log Out", &[]));
    let content = format!(
        r#"<div class="ic-Login">
  <div class="ic-Login__container">
    <div class="ic-Login__content">
      <div class="ic-Login__innerContent">
        <div class="ic-Login__header">
          <div class="ic-Login-header__logo">
    <img alt="{logo_alt}" src="{logo}" />
</div>
        </div>
        <div class="ic-Login__body">
          <h1 class="ic-Login__title">
            {h1}
          </h1>
          <p class="ic-Login__text">
            {body_text}
          </p>
          <form action="/logout" accept-charset="UTF-8" method="post"><input name="utf8" type="hidden" value="&#x2713;" autocomplete="off" /><input type="hidden" name="_method" value="delete" autocomplete="off" />{csrf_input}
            <div class="ic-Form-control ic-Form-control--login">
              <div class="ic-Login__actions">
                <div class="ic-Login__actions--left">
                  <button type="button" onclick="window.location.href='/'" class="ic-Login__link ic-Login__link--button">
                    {cancel_lbl}
                  </button>
                </div> <!-- end ic-Login__actions--left -->
                <div class="ic-Login__actions--right">
                  <button type="submit" class="Button Button--login" id="Button--logout-confirm">
                    {logout_btn}
                  </button>
                </div> <!-- end ic-Login__actions--right -->
              </div> <!-- end ic-Login__actions -->
            </div> <!-- end ic-Form-control -->
</form>        </div> <!-- end ic-Login__body -->
      </div> <!-- end ic-Login__innerContent -->
    </div> <!-- end ic-Login__content -->
  </div> <!-- end ic-Login__content -->
</div> <!-- end ic-Login__container -->"#
    );
    let page = crate::page::Page {
        title: Some(page_title),
        css_bundles: vec!["login"],
        no_headers: true,
        body_classes: vec!["full-width", "ic-Login-Body"],
        content,
        js_env_from_view: true,
        ..Default::default()
    };
    let mut res = crate::page::render(&req, &shell, page).await?;
    if had_flash {
        // the render discards the loaded flash
        let key = &req.ctx.app.cookie_key;
        let now_ts = req.ctx.clock.now().timestamp();
        let mut sess = SessionHash::from_headers_with_expiry(key, &parts.headers, now_ts, req.ctx.session_expire_after);
        sess.delete("flash");
        res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
    }
    Ok(login_page_cache(&parts.headers, res))
}

// ============================================================================
// Canvas::Security::LoginRegistry (Redis lockout & rapid-login throttle)
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LoginError {
    RemainingAttempts2,
    RemainingAttempts1,
    FinalAttempt,
    TooManyAttempts,
    TooRecentLogin,
}

pub(crate) async fn audit_login_registry(
    pool: &canvas_db::PgPool,
    test_mode: bool,
    ps: &AuthPseudonymRow,
    account: Option<&AuthAccountRow>,
    valid_password: bool,
    now: chrono::NaiveDateTime,
) -> Option<LoginError> {
    let Ok(mut redis) = RedisClient::connect(test_mode) else {
        // Failsafe open when Redis is unreachable, matching `Canvas::Security::LoginRegistry`
        return None;
    };

    let allow_suspension = account.is_some_and(|a| {
        account_setting_bool(a.settings.as_deref(), "allow_login_suspension", false)
    });

    let max_attempts = account
        .and_then(|a| password_policy_max_attempts(a.settings.as_deref()))
        .filter(|&n| n > 0 && n <= 20)
        .unwrap_or(10);

    let attempts_key = format!("login_attempts:{}", ps.id);
    let total: i64 = redis
        .hget(&attempts_key, "total")
        .ok()
        .flatten()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);

    let ttl_secs: i64 = canvas_db::settings::get(pool, "login_attempts_ttl")
        .await
        .ok()
        .flatten()
        .and_then(|s| s.parse().ok())
        .unwrap_or(300);

    if allow_suspension {
        if total > max_attempts {
            return Some(LoginError::FinalAttempt);
        }
        let diff = (max_attempts - total).abs();
        match diff {
            3 => {
                record_failed_redis(&mut redis, &attempts_key, &ps.unique_id, ttl_secs);
                return Some(LoginError::RemainingAttempts2);
            }
            2 => {
                record_failed_redis(&mut redis, &attempts_key, &ps.unique_id, ttl_secs);
                return Some(LoginError::RemainingAttempts1);
            }
            1 => {
                if ps.workflow_state == "active" {
                    let _ = db::suspend_pseudonym(pool, ps.id, now).await;
                }
                return Some(LoginError::FinalAttempt);
            }
            _ => {}
        }
    } else if total >= max_attempts {
        return Some(LoginError::TooManyAttempts);
    }

    if valid_password {
        let success_key = format!("successful_logins:{}", ps.id);
        let allowed: i64 = canvas_db::settings::get(pool, "succesful_logins_allowed")
            .await
            .ok()
            .flatten()
            .and_then(|s| s.parse().ok())
            .unwrap_or(5);
        let recent: i64 = redis
            .hget(&success_key, "count")
            .ok()
            .flatten()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        if recent > allowed {
            return Some(LoginError::TooRecentLogin);
        }
        let _ = redis.del(&attempts_key);
        let window_secs: i64 = canvas_db::settings::get(pool, "successful_login_window")
            .await
            .ok()
            .flatten()
            .and_then(|s| s.parse::<f64>().ok())
            .map(|f| f.round() as i64)
            .unwrap_or(5);
        let _ = redis.hincrby(&success_key, "count", 1);
        let _ = redis.expire(&success_key, window_secs.max(1));
        None
    } else {
        record_failed_redis(&mut redis, &attempts_key, &ps.unique_id, ttl_secs);
        None
    }
}

fn record_failed_redis(redis: &mut RedisClient, key: &str, unique_id: &str, ttl_secs: i64) {
    let _ = redis.hset(key, "unique_id", unique_id);
    let _ = redis.hincrby(key, "total", 1);
    let _ = redis.expire(key, ttl_secs.max(1));
}

fn password_policy_max_attempts(settings_yaml: Option<&str>) -> Option<i64> {
    let raw = settings_yaml?;
    let (Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries)) =
        yaml::decode(raw).ok()?
    else {
        return None;
    };
    for (k, v) in entries {
        if matches!(&k, Yaml::Symbol(s) | Yaml::Str(s) if s == "password_policy")
            && let Yaml::Hash(inner) | Yaml::HashWithIndifferentAccess(inner) = v
        {
            for (ik, iv) in inner {
                if matches!(&ik, Yaml::Symbol(s) | Yaml::Str(s) if s == "maximum_login_attempts") {
                    return match iv {
                        Yaml::Int(n) => Some(n),
                        Yaml::Str(s) => s.parse().ok(),
                        _ => None,
                    };
                }
            }
        }
    }
    None
}

/// Exact port of `Account#format_referer` (`app/models/account.rb:2637-2648`).
pub(crate) fn format_referer(referer_url: &str) -> Option<String> {
    if referer_url.is_empty()
        || referer_url
            .bytes()
            .any(|b| b <= 0x20 || b == 0x7f || matches!(b, b'\\' | b'<' | b'>' | b'"'))
    {
        return None;
    }
    let (scheme_raw, after_scheme) = referer_url.split_once("://")?;
    if scheme_raw.is_empty()
        || !scheme_raw.as_bytes()[0].is_ascii_alphabetic()
        || !scheme_raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    {
        return None;
    }
    let scheme = scheme_raw.to_ascii_lowercase();
    let authority = after_scheme.split(['/', '?', '#']).next()?;
    if authority.is_empty() {
        return None;
    }
    let hostport = match authority.split_once('@') {
        Some((_, rest)) => {
            if rest.contains('@') {
                return None;
            }
            rest
        }
        None => authority,
    };
    if hostport.is_empty() {
        return None;
    }
    let (host, explicit_port): (&str, Option<u16>) = if let Some(rest) = hostport.strip_prefix('[')
    {
        let (addr, after_bracket) = rest.split_once(']')?;
        if addr.is_empty()
            || !addr
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || matches!(b, b':' | b'.'))
        {
            return None;
        }
        let host = &hostport[..addr.len() + 2];
        let port = if after_bracket.is_empty() {
            None
        } else if let Some(p_str) = after_bracket.strip_prefix(':') {
            if p_str.is_empty() {
                None
            } else if p_str.bytes().all(|b| b.is_ascii_digit()) {
                Some(p_str.parse::<u16>().ok()?)
            } else {
                return None;
            }
        } else {
            return None;
        };
        (host, port)
    } else {
        let (h, p_opt) = match hostport.split_once(':') {
            Some((h, p_str)) => {
                if p_str.contains(':') {
                    return None;
                }
                if p_str.is_empty() {
                    (h, None)
                } else if p_str.bytes().all(|b| b.is_ascii_digit()) {
                    (h, Some(p_str.parse::<u16>().ok()?))
                } else {
                    return None;
                }
            }
            None => (hostport, None),
        };
        if h.is_empty()
            || !h
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
        {
            return None;
        }
        (h, p_opt)
    };

    let default_port: Option<u16> = match scheme.as_str() {
        "https" => Some(443),
        "http" => Some(80),
        "ftp" => Some(21),
        _ => None,
    };
    let port = explicit_port.or(default_port);
    let suppress_port = if scheme == "https" { 443 } else { 80 };
    let mut out = format!("{scheme}://{host}");
    match port {
        Some(p) if p == suppress_port => {}
        Some(p) => out.push_str(&format!(":{p}")),
        None => out.push(':'),
    }
    Some(out)
}

/// Exact port of `Account#trusted_referer?` (`app/models/account.rb:2656-2662`).
fn is_trusted_referer(root: Option<&AuthAccountRow>, referer: Option<&str>) -> bool {
    let (Some(root), Some(ref_str)) = (root, referer) else {
        return false;
    };
    let Some(formatted) = format_referer(ref_str) else {
        return false;
    };
    let Some(raw) = root.settings.as_deref() else {
        return false;
    };
    let Ok(Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries)) = yaml::decode(raw)
    else {
        return false;
    };
    for (k, v) in entries {
        if matches!(&k, Yaml::Symbol(s) | Yaml::Str(s) if s == "trusted_referers")
            && let Yaml::Str(allowed_csv) = v
        {
            if allowed_csv.trim().is_empty() {
                return false;
            }
            return allowed_csv.split(',').any(|entry| entry == formatted);
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account_with_referers(csv: &str) -> AuthAccountRow {
        AuthAccountRow {
            id: 1,
            name: None,
            parent_account_id: None,
            root_account_id: Some(0),
            workflow_state: "active".to_string(),
            default_time_zone: None,
            default_locale: None,
            settings: Some(format!("---\n:trusted_referers: \"{csv}\"\n")),
            uuid: None,
        }
    }

    #[test]
    fn format_referer_matches_ruby_uri() {
        assert_eq!(
            format_referer("https://trusted.example.com/login").as_deref(),
            Some("https://trusted.example.com")
        );
        assert_eq!(
            format_referer("https://trusted.example.com:443/login").as_deref(),
            Some("https://trusted.example.com")
        );
        assert_eq!(
            format_referer("https://trusted.example.com:8443/login").as_deref(),
            Some("https://trusted.example.com:8443")
        );
        assert_eq!(
            format_referer("http://trusted.example.com:80/login").as_deref(),
            Some("http://trusted.example.com")
        );
        assert_eq!(
            format_referer("https://trusted.example.com.evil.com/login").as_deref(),
            Some("https://trusted.example.com.evil.com")
        );
        assert_eq!(
            format_referer("https://trusted.example.com@evil.com/login").as_deref(),
            Some("https://evil.com")
        );
        assert_eq!(
            format_referer("HTTPS://trusted.example.com/login").as_deref(),
            Some("https://trusted.example.com")
        );
        assert_eq!(format_referer("javascript:alert(1)"), None);
        assert_eq!(format_referer(""), None);
    }

    #[test]
    fn trusted_referer_enforces_exact_origin_membership() {
        let acct = account_with_referers("https://trusted.example.com,https://alt.example.com:8443");
        assert!(is_trusted_referer(Some(&acct), Some("https://trusted.example.com/login")));
        assert!(is_trusted_referer(Some(&acct), Some("https://trusted.example.com:443/login")));
        assert!(is_trusted_referer(Some(&acct), Some("https://alt.example.com:8443/x")));
        assert!(!is_trusted_referer(Some(&acct), Some("https://trusted.example.com.evil.com/login")));
        assert!(!is_trusted_referer(Some(&acct), Some("https://trusted.example.com@evil.com/login")));
        assert!(!is_trusted_referer(Some(&acct), Some("https://trusted.example.com:8443/login")));
        assert!(!is_trusted_referer(Some(&acct), Some("http://trusted.example.com/login")));
        assert!(!is_trusted_referer(Some(&acct), Some("https://alt.example.com/x")));
    }
}
