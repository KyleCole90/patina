//! `Login::OpenidConnectController#new` (`GET`/`POST /login/openid_connect`,
//! `GET /login/openid_connect/:id`) and `Login::OAuth2Controller#create`
//! (`GET`/`POST /login/oauth2/callback`) for an OpenID Connect provider.
//!
//! `new`: the redirect to the provider's authorize URL, with the nonce
//! pushed onto `session[:oauth2_nonce]` and the signed `state` JWT.
//!
//! `create`: `validate_request` (flash redirects, the state JWT, the nonce)
//! and `reset_session_for_login`, then `get_token` opens a connection to the
//! token endpoint. When that connection fails (refused, no such host), Rails'
//! `rescue => e` answers: the `OAuth2::ConnectionError` ErrorReport, the
//! `delegated_message` flash and a redirect to `/login`. When the endpoint
//! answers, the request goes to Rails before anything is sent, so the
//! single-use code is still unused.

use std::time::Duration;

use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue};
use canvas_core::yaml::Value as Y;
use canvas_db::auth_rows::{self as db, AuthProviderRow};
use serde_json::{Map, Value};

use crate::api::{Fallback, Params};
use crate::ctx::Ctx;
use crate::routes::auth::Outcome;
use crate::routes::auth::crypto::random_hex;
use crate::routes::auth::redis_client::RedisClient;
use crate::routes::auth::session_cookie::{SessionHash, SessionVal, marshal_str_array};
use crate::routes::lti::crypto::{JwtError, decode_canvas_jwt, sign_jwt_hs256};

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

fn header<'a>(h: &'a HeaderMap, n: &str) -> Option<&'a str> {
    h.get(n).and_then(|v| v.to_str().ok())
}

/// `forbid_on_files_domain`
fn forbid_on_files_domain(parts: &Parts) -> Result<(), Fallback> {
    let host = header(&parts.headers, "host").unwrap_or("localhost");
    if header(&parts.headers, "x-canvas-test-host").is_some_and(|th| !th.is_empty() && th != host) {
        return Err(Fallback("forbid_on_files_domain"));
    }
    Ok(())
}

/// `request.host_with_port`: the Host header without the scheme's default port.
fn host_with_port(parts: &Parts) -> (String, String) {
    let scheme = header(&parts.headers, "x-forwarded-proto").unwrap_or("http").to_string();
    let host = header(&parts.headers, "host").unwrap_or("localhost");
    let default = if scheme == "https" { ":443" } else { ":80" };
    (scheme, host.strip_suffix(default).unwrap_or(host).to_string())
}

/// `aac.debugging?` (a `failsafe:` Redis read: unreachable reads as unset).
fn debugging(ctx: &Ctx, gid: i64) -> bool {
    RedisClient::connect(ctx.app.test_mode)
        .ok()
        .and_then(|mut r| r.get(&format!("auth_provider_debugging/{gid}/debugging")).ok().flatten())
        .is_some()
}

/// `Canvas::Plugin.value_to_boolean`, true side.
fn truthy(v: &str) -> bool {
    matches!(v.to_ascii_lowercase().as_str(), "yes" | "true" | "on" | "1")
}

/// `Faraday::Utils.escape`: `[a-zA-Z0-9.~_-]` stay, everything else (a
/// space too) is `%XX`.
fn faraday_escape(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'~' | b'_' | b'-' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// An absolute `http(s)://host[:port]/path` URL Faraday's `build_url` keeps
/// as written: a lowercase host, no userinfo, query, fragment or default
/// port, and a non-empty path of plain characters.
fn plain_absolute_url(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else { return false };
    if !matches!(scheme, "http" | "https") {
        return false;
    }
    let Some(slash) = rest.find('/') else { return false };
    let (authority, path) = rest.split_at(slash);
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    let default = if scheme == "https" { "443" } else { "80" };
    if port.is_some_and(|p| p.is_empty() || p == default || !p.bytes().all(|b| b.is_ascii_digit()) || p.starts_with('0')) {
        return false;
    }
    !host.is_empty()
        && host.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
        && path.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'-' | b'_' | b'~'))
}

/// `scope_for_options`: `openid` first, then the configured scopes, plus
/// what `requested_claims` (the login attribute and federated attributes) need.
fn scope_for_options(aac: &AuthProviderRow) -> Result<String, Fallback> {
    let login_attribute = aac.login_attribute.as_deref().filter(|s| !s.is_empty()).unwrap_or("sub");
    // `requested_claims`: the login attribute, then each federated attribute's claim
    let settings: Value = serde_json::from_str(&aac.settings).map_err(|_| Fallback("oidc settings json"))?;
    let mut claims = vec![login_attribute.to_string()];
    match settings.get("federated_attributes") {
        None | Some(Value::Null) => {}
        Some(Value::Object(m)) => {
            for d in m.values() {
                match d.get("attribute") {
                    Some(Value::String(a)) => claims.push(a.clone()),
                    _ => return Err(Fallback("oidc federated attribute shape")),
                }
            }
        }
        Some(_) => return Err(Fallback("oidc federated attribute shape")),
    }
    let has = |c: &str| claims.iter().any(|x| x == c);
    let mut result: Vec<&str> = vec!["openid"];
    result.extend(aac.requested_authn_context.as_deref().unwrap_or("").split_whitespace());
    const PROFILE: &[&str] = &[
        "name", "family_name", "given_name", "middle_name", "nickname", "preferred_username", "profile",
        "picture", "website", "gender", "birthdate", "zoneinfo", "locale", "updated_at",
    ];
    if PROFILE.iter().any(|p| has(p)) {
        result.push("profile");
    }
    if has("email") || has("email_verified") {
        result.push("email");
    }
    if has("address") {
        result.push("address");
    }
    if has("phone_number") || has("phone_number_verified") {
        result.push("phone");
    }
    let mut seen = Vec::new();
    for s in result {
        if !seen.contains(&s) {
            seen.push(s);
        }
    }
    Ok(seen.join(" "))
}

/// `Login::Shared.set_return_to_from_provider` with no pseudonym: a same-host
/// URL or an absolute path outside `/login` becomes `session[:return_to]`.
/// `Some(true)` when it set it; `None` for a URL this doesn't read as
/// `URI.parse` does, or one only a pseudonym's account could match.
fn set_return_to_from_provider(
    sess: &mut SessionHash,
    scheme: &str,
    host_with_port: &str,
    default_host: Option<&str>,
    url: Option<&str>,
) -> Option<bool> {
    let Some(url) = url.filter(|u| !u.trim().is_empty()) else {
        return Some(false);
    };
    // what `URI.parse` reads the same way: plain characters only
    if !url.bytes().all(|b| b.is_ascii_alphanumeric() || b"/:.-_~?=&%#+,;@!$'()*".contains(&b)) {
        return None;
    }
    let (uri_scheme, rest) = match url.split_once("://") {
        Some((s, r)) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphabetic()) => (Some(s), r),
        _ if url.starts_with('/') && !url.starts_with("//") => (None, url),
        _ => return None,
    };
    let (host, path) = match uri_scheme {
        None => (None, rest),
        Some(_) => {
            let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            let authority = &rest[..end];
            if authority.contains('@') || authority.is_empty() {
                return None;
            }
            (Some(authority), &rest[end..])
        }
    };
    let path = &path[..path.find(['?', '#']).unwrap_or(path.len())];
    if path.starts_with("/login") {
        return Some(false);
    }
    if uri_scheme.is_some_and(|s| s != scheme && s != "https") {
        return Some(false);
    }
    match host {
        Some(authority) => {
            // `uri.host == request.host_with_port`: a URI's host has no port
            let uri_host = authority.rsplit_once(':').map_or(authority, |(h, _)| h);
            if uri_host != host_with_port {
                // `Account.find_by_domain(uri.host)` finds `Account.default`
                // only for the default host; that needs a pseudonym's token
                if Some(uri_host) == default_host {
                    return None;
                }
                return Some(false);
            }
            if uri_scheme.is_some_and(|s| !matches!(s, "http" | "https")) {
                return None;
            }
        }
        None if !path.starts_with('/') => return Some(false),
        None => {}
    }
    sess.set_str("return_to", url);
    Some(true)
}

pub async fn new_action(ctx: Ctx, parts: Parts, params: Params, origin: String, path_id: Option<String>) -> Outcome {
    forbid_on_files_domain(&parts)?;
    // `fix_ms_office_redirects`
    if header(&parts.headers, "user-agent").is_some_and(|ua| ua.contains("ms-office") || ua.contains("Microsoft Office")) {
        return Err(Fallback("oidc ms office"));
    }
    let Some(key) = ctx.app.cookie_key.as_ref() else {
        return Err(Fallback("no session cookie key"));
    };
    if ctx.voided_session {
        return Err(Fallback("oidc voided session"));
    }
    let now = ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers_with_expiry(key, &parts.headers, now, ctx.session_expire_after);
    let (scheme, host_port) = host_with_port(&parts);
    if params.value("target_link_uri").is_some() && params.get("target_link_uri").is_none() {
        return Err(Fallback("oidc non-scalar target_link_uri"));
    }
    let set_return_to = set_return_to_from_provider(
        &mut sess,
        &scheme,
        &host_port,
        crate::routes::modules::default_host(&ctx).as_deref(),
        params.get("target_link_uri"),
    )
    .ok_or(Fallback("oidc target_link_uri"))?;

    // `aac`: by `iss` first, else `params[:id]`, else the first active one
    let pool = ctx.app.db.default_pool();
    let root_id = ctx.domain_root_account.id;
    let aac = if let Some(iss) = params.value("iss") {
        let Some(iss) = iss.text() else { return Err(Fallback("oidc non-scalar iss")) };
        db::find_active_auth_provider_by_type_and_issuer(pool, root_id, "openid_connect", iss).await.map_err(crate::api::raised::db_err)?
    } else if let Some(id) = path_id.as_deref().or_else(|| params.get("id")) {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Fallback("oidc provider id shape"));
        }
        let id: i64 = id.parse().map_err(|_| Fallback("oidc provider id shape"))?;
        db::find_active_auth_provider_by_id(pool, root_id, id)
            .await
            .map_err(crate::api::raised::db_err)?
            .filter(|ap| ap.auth_type.as_deref() == Some("openid_connect"))
    } else {
        db::find_active_auth_provider_by_type(pool, root_id, "openid_connect").await.map_err(crate::api::raised::db_err)?
    };
    let Some(aac) = aac else {
        if set_return_to {
            return Err(Fallback("oidc provider not found with return_to"));
        }
        return super::login::not_found_page(ctx, &parts).await;
    };
    let gid = crate::session_sync::global_base(pool).await.map_err(crate::api::raised::db_err)? + aac.id;
    if debugging(&ctx, gid) {
        return Err(Fallback("oidc provider debugging"));
    }
    let Some(client_id) = aac.entity_id.as_deref() else {
        return Err(Fallback("oidc without a client_id"));
    };
    let Some(authorize_url) = aac.log_in_url.as_deref().filter(|u| plain_absolute_url(u)) else {
        return Err(Fallback("oidc authorize_url shape"));
    };

    // `push_nonce`
    let nonce = random_hex(24);
    let mut nonces = match sess.get("oauth2_nonce") {
        None | Some(SessionVal::Nil) => Vec::new(),
        Some(SessionVal::Array(items)) => {
            let mut out = Vec::new();
            for v in items {
                out.push(v.as_str().ok_or(Fallback("oidc stored nonce shape"))?);
            }
            out
        }
        Some(_) => return Err(Fallback("oidc stored nonce shape")),
    };
    nonces.push(nonce.clone());
    sess.set("oauth2_nonce", marshal_str_array(&nonces));

    // `Canvas::Security.create_jwt({aac_id:, nonce:, host:}, 10.minutes.from_now)`
    let mut claims = Map::new();
    claims.insert("aac_id".into(), Value::from(gid));
    claims.insert("nonce".into(), Value::from(nonce.clone()));
    claims.insert("host".into(), Value::from(host_port.clone()));
    claims.insert("exp".into(), Value::from(now + 600));
    let state = sign_jwt_hs256(&Value::Object(claims), crate::security_yml::jwt_encryption_key()?);

    // `additional_authorize_params`
    let mut query: Vec<(&str, String)> = vec![
        ("response_type", "code".into()),
        ("client_id", client_id.to_string()),
        ("redirect_uri", format!("{origin}/login/oauth2/callback")),
        ("state", state),
        ("nonce", nonce),
        ("scope", scope_for_options(&aac)?),
    ];
    if let Some(hint) = params.value("login_hint") {
        let Some(hint) = hint.text() else { return Err(Fallback("oidc non-scalar login_hint")) };
        query.push(("login_hint", hint.to_string()));
    }
    // `force_login_after_logout?` deletes `just_logged_out` and compares a Time
    if sess.get("just_logged_out").is_some() {
        return Err(Fallback("oidc force_login_after_logout"));
    }
    if params.get("force_login").is_some_and(truthy) {
        query.push(("prompt", "login".into()));
    } else if params.value("force_login").is_some_and(|v| v.text().is_none()) {
        return Err(Fallback("oidc non-scalar force_login"));
    }
    // Faraday's `NestedParamsEncoder` sorts the keys
    query.sort_by(|a, b| a.0.cmp(b.0));
    let qs: Vec<String> = query.iter().map(|(k, v)| format!("{k}={}", faraday_escape(v))).collect();
    rails_redirect(&ctx, &format!("{authorize_url}?{}", qs.join("&")), sess.to_set_cookie(key, now))
}

/// A redirect from these controllers, with the session cookie.
fn rails_redirect(ctx: &Ctx, url: &str, session_cookie: HeaderValue) -> Outcome {
    super::login::cache_busted_redirect(ctx, url, Some(session_cookie))
}

/// The flash redirect every `validate_request` failure and the rescue answer
/// with: `flash[:delegated_message]` and a redirect to `/login`.
fn flash_redirect(ctx: &Ctx, mut sess: SessionHash, origin: &str, msg: &str) -> Outcome {
    let Some(key) = ctx.app.cookie_key.as_ref() else {
        return Err(Fallback("no session cookie key"));
    };
    if !sess.flash_keep_set("delegated_message", msg) {
        return Err(Fallback("oidc stored flash shape"));
    }
    rails_redirect(ctx, &format!("{origin}/login"), sess.to_set_cookie(key, ctx.clock.now().timestamp()))
}

/// How `Net::HTTP` names the token endpoint it fails to reach: `host`,
/// `port`, and the host as `connect(2)` reports it.
struct TokenEndpoint {
    host: String,
    port: u16,
}

/// `OAuth2::Client#token_url` for the provider's `auth_base`: no URL means
/// Faraday's default `oauth/token` with no site, a connection to no host.
/// `None` for a URL whose host or port this doesn't read as Ruby does.
fn token_endpoint(token_url: Option<&str>) -> Option<TokenEndpoint> {
    let Some(url) = token_url.filter(|u| !u.is_empty()) else {
        return Some(TokenEndpoint { host: String::new(), port: 80 });
    };
    let (scheme, rest) = url.split_once("://")?;
    let default_port = match scheme {
        "http" => 80,
        "https" => 443,
        _ => return None,
    };
    let authority = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    if authority.contains('@') {
        return None;
    }
    let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
        let (h, after) = v6.split_once(']')?;
        (h, after.strip_prefix(':'))
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        }
    };
    let port = match port {
        None => default_port,
        Some(p) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => p.parse().ok()?,
        Some(_) => return None,
    };
    if host.is_empty() || !host.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b".-:".contains(&b)) {
        return None;
    }
    Some(TokenEndpoint { host: host.to_string(), port })
}

/// `Net::HTTP#connect`'s failure, as Ruby words it, or `None` when the
/// endpoint answered (or took too long) and the request belongs to Rails.
async fn connect_failure(ep: &TokenEndpoint) -> Option<String> {
    let target = if ep.host.is_empty() { "localhost" } else { ep.host.as_str() };
    let attempt = tokio::time::timeout(Duration::from_secs(5), tokio::net::TcpStream::connect((target, ep.port))).await;
    let err = match attempt {
        Ok(Err(e)) => e,
        _ => return None,
    };
    let quoted = if ep.host.is_empty() { "nil".to_string() } else { format!("\"{}\"", ep.host) };
    let reason = if err.kind() == std::io::ErrorKind::ConnectionRefused {
        format!("Connection refused - connect(2) for {quoted} port {}", ep.port)
    } else {
        let text = err.to_string();
        // glibc's and musl's words for EAI_NONAME
        if text.contains("Name or service not known") || text.contains("Name does not resolve") {
            "getaddrinfo(3): Name or service not known".to_string()
        } else {
            tracing::warn!("oidc token endpoint: {text}");
            return None;
        }
    };
    let opened = format!("Failed to open TCP connection to {}:{} ({reason})", ep.host, ep.port);
    Some(format!("{opened} caused by {opened} caused by {opened} caused by {reason}"))
}

pub async fn callback_action(ctx: Ctx, parts: Parts, params: Params, origin: String) -> Outcome {
    forbid_on_files_domain(&parts)?;
    let Some(key) = ctx.app.cookie_key.as_ref() else {
        return Err(Fallback("no session cookie key"));
    };
    if ctx.voided_session {
        return Err(Fallback("oidc voided session"));
    }
    // every answer below is a translated flash: English only
    let pool = ctx.app.db.default_pool();
    let root = db::find_account(pool, ctx.domain_root_account.id).await.map_err(crate::api::raised::db_err)?;
    if root.as_ref().is_some_and(|r| r.default_locale.is_some()) || ctx.login.is_some() {
        return Err(Fallback("oidc callback locale or session"));
    }
    crate::page::english_only(header(&parts.headers, "accept-language"), None)?;
    let now = ctx.clock.now();
    let mut sess = SessionHash::from_headers_with_expiry(key, &parts.headers, now.timestamp(), ctx.session_expire_after);

    // `validate_request`
    let text = |name: &str| -> Result<Option<&str>, Fallback> {
        match params.value(name) {
            None => Ok(None),
            Some(v) => v.text().map(Some).ok_or(Fallback("oidc non-scalar callback param")),
        }
    };
    if let Some(desc) = text("error_description")? {
        // `Sanitize.clean`: plain text passes through unchanged
        if desc.bytes().any(|b| matches!(b, b'<' | b'>' | b'&' | b'"') || b < 0x20) {
            return Err(Fallback("oidc error_description markup"));
        }
        return flash_redirect(&ctx, sess, &origin, desc);
    }
    let blank = |v: Option<&str>| v.is_none_or(|s| s.trim().is_empty());
    let state = text("state")?;
    if blank(state) {
        return flash_redirect(&ctx, sess, &origin, "Missing state parameter from external authentication service");
    }
    if blank(text("code")?) {
        return flash_redirect(&ctx, sess, &origin, "Missing code parameter from external authentication service");
    }
    let jwt = match decode_canvas_jwt(state.unwrap_or_default(), now, false) {
        Ok(j) => j,
        Err(JwtError::TokenExpired) => {
            return flash_redirect(&ctx, sess, &origin, "It took too long to login. Please try again");
        }
        Err(_) => return Err(Fallback("oidc invalid state jwt")),
    };
    let nonce = match jwt.get("nonce") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.as_str()),
        Some(_) => return Err(Fallback("oidc non-string nonce")),
    };
    let Some(nonce) = nonce.filter(|n| !n.trim().is_empty()) else {
        return flash_redirect(&ctx, sess, &origin, "Missing nonce from external authentication service");
    };
    // `pop_nonce`; a miss raises `InvalidAuthenticityToken`
    let mut nonces: Vec<String> = match sess.get("oauth2_nonce") {
        None | Some(SessionVal::Nil) => return Err(Fallback("oidc nonce mismatch")),
        Some(SessionVal::Array(items)) => {
            let mut out = Vec::new();
            for v in items {
                out.push(v.as_str().ok_or(Fallback("oidc stored nonce shape"))?);
            }
            out
        }
        Some(v) => vec![v.as_str().ok_or(Fallback("oidc stored nonce shape"))?],
    };
    let Some(found) = nonces.iter().position(|n| n == nonce) else {
        return Err(Fallback("oidc nonce mismatch"));
    };
    nonces.remove(found);
    if nonces.is_empty() {
        sess.delete("oauth2_nonce");
    } else {
        sess.set("oauth2_nonce", marshal_str_array(&nonces));
    }
    sess.reset_saving_keys(LOGIN_SAVED_SESSION_KEYS);

    // `AuthenticationProvider.find(jwt["aac_id"])`, an OAuth2 provider
    let Some(gid) = jwt.get("aac_id").and_then(Value::as_i64) else {
        return Err(Fallback("oidc aac_id shape"));
    };
    let base = crate::session_sync::global_base(pool).await.map_err(crate::api::raised::db_err)?;
    let local = if gid >= base && gid < base + canvas_core::id::IDS_PER_SHARD {
        gid - base
    } else if gid < canvas_core::id::IDS_PER_SHARD {
        gid
    } else {
        return Err(Fallback("oidc aac on another shard"));
    };
    let Some(aac) = db::find_auth_provider_by_id_any(pool, local).await.map_err(crate::api::raised::db_err)? else {
        return Err(Fallback("oidc aac not found"));
    };
    if aac.auth_type.as_deref() != Some("openid_connect") {
        return Err(Fallback("oidc callback for another provider type"));
    }
    let gid = base + aac.id;
    if debugging(&ctx, gid) {
        return Err(Fallback("oidc provider debugging"));
    }
    // `Canvas.timeout_protection("oauth:<id>")`'s cutoff and settings
    let tripped = RedisClient::connect(ctx.app.test_mode)
        .ok()
        .and_then(|mut r| r.get(&format!("service:timeouts:oauth:{gid}:error_count")).ok().flatten())
        .is_some();
    if tripped {
        return Err(Fallback("oidc timeout protection"));
    }
    let setting = |name: String| async move { canvas_db::settings::get(pool, &name).await.ok().flatten() };
    if setting(format!("service_oauth:{gid}_timeout_protection_method")).await.is_some()
        || setting(format!("service_oauth:{gid}_timeout")).await.is_some()
    {
        return Err(Fallback("oidc timeout protection settings"));
    }
    if aac.settings.contains("oauth2_timeout_retries") {
        return Err(Fallback("oidc timeout retries"));
    }

    // `get_token`
    let ep = token_endpoint(aac.auth_base.as_deref()).ok_or(Fallback("oidc token_url shape"))?;
    let Some(message) = connect_failure(&ep).await else {
        return Err(Fallback("oidc token exchange"));
    };
    let s = |v: &str| Y::Str(v.into());
    let extra = vec![(s("type"), Y::Symbol("oauth_consumer".into())), (s("aac_id"), Y::Int(gid.into()))];
    let account_id = crate::session_sync::global_base(pool).await.map_err(crate::api::raised::db_err)? + aac.account_id;
    crate::api::error_report::capture(&ctx, &parts, "OAuth2::ConnectionError", &message, extra, Some(account_id)).await?;
    let name = root.and_then(|r| r.name).unwrap_or_default();
    flash_redirect(&ctx, sess, &origin, &format!("There was a problem logging in at {name}")).map_err(Fallback::after_write)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn faraday_escape_like_ruby() {
        assert_eq!(faraday_escape("openid profile"), "openid%20profile");
        assert_eq!(faraday_escape("http://www.example.com/login/oauth2/callback"), "http%3A%2F%2Fwww.example.com%2Flogin%2Foauth2%2Fcallback");
    }

    #[test]
    fn token_endpoints() {
        let ep = token_endpoint(None).unwrap();
        assert_eq!((ep.host.as_str(), ep.port), ("", 80));
        let ep = token_endpoint(Some("http://127.0.0.1:9/token")).unwrap();
        assert_eq!((ep.host.as_str(), ep.port), ("127.0.0.1", 9));
        let ep = token_endpoint(Some("https://[::1]/t?x=1")).unwrap();
        assert_eq!((ep.host.as_str(), ep.port), ("::1", 443));
        assert!(token_endpoint(Some("/token")).is_none());
        assert!(token_endpoint(Some("http://Somewhere/t")).is_none());
    }

    #[test]
    fn authorize_urls() {
        assert!(plain_absolute_url("http://somewhere/oidc"));
        assert!(plain_absolute_url("https://idp.example.com:8443/a/b"));
        assert!(!plain_absolute_url("http://somewhere"));
        assert!(!plain_absolute_url("http://somewhere:80/x"));
        assert!(!plain_absolute_url("http://somewhere/x?y=1"));
    }

    #[test]
    fn return_to() {
        let mut s = SessionHash::default();
        assert!(set_return_to_from_provider(&mut s, "http", "www.example.com", Some("localhost"), Some("/courses")).unwrap());
        let mut s = SessionHash::default();
        assert!(!set_return_to_from_provider(&mut s, "http", "www.example.com", Some("localhost"), Some("/login/x")).unwrap());
        assert!(!set_return_to_from_provider(&mut s, "http", "www.example.com", Some("localhost"), Some("http://google.com")).unwrap());
        assert!(set_return_to_from_provider(&mut s, "http", "www.example.com", Some("localhost"), Some("http://localhost/x")).is_none());
        assert!(set_return_to_from_provider(&mut s, "http", "www.example.com", Some("localhost"), Some("http://www.example.com/x")).unwrap());
    }
}
