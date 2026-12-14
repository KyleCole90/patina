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

use axum::extract::{Path, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_db::auth_rows::{self as db, AuthProviderRow};
use serde_json::{Map, Value};

use crate::AppState;
use crate::api::{Fallback, Params};
use crate::ctx::Ctx;
use crate::routes::auth::Outcome;
use crate::routes::auth::crypto::random_hex;
use crate::routes::auth::redis_client::RedisClient;
use crate::routes::auth::session_cookie::{SessionHash, SessionVal, marshal_str_array};
use crate::routes::lti::crypto::{decode_canvas_jwt, sign_jwt_hs256};

pub(super) const LOGIN_SAVED_SESSION_KEYS: &[&str] = &[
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


/// `request.host_with_port`: the Host header without the scheme's default port.
pub(super) fn host_with_port(parts: &Parts) -> (String, String) {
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

/// `URI.encode_www_form_component`: `[*\-.0-9A-Z_a-z]` stay, a space is `+`.
fn www_form_escape(b: &[u8]) -> String {
    let mut out = String::new();
    for &c in b {
        match c {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => out.push(c as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{c:02X}")),
        }
    }
    out
}

/// `URI.decode_www_form_component`: `+` and valid `%XX` only.
fn www_form_unescape(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if b.get(i + 1).is_some_and(u8::is_ascii_hexdigit) && b.get(i + 2).is_some_and(u8::is_ascii_hexdigit) => {
                out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap_or(0));
                i += 2;
            }
            c => out.push(c),
        }
        i += 1;
    }
    out
}

/// `OpenIDConnect#user_logout_redirect` with an `end_session_endpoint`:
/// `client_id`, `post_logout_redirect_uri` and `id_token_hint`, then the
/// endpoint's own query params, which win where they overlap.
/// `None` when `URI.parse` refuses the endpoint (Rails falls to `super`).
pub(super) fn end_session_url(endpoint: &str, client_id: Option<&str>, login_url: &str, id_token: Option<String>) -> Option<String> {
    if !super::cas::ruby_uri_ok(endpoint) {
        return None;
    }
    let (before_frag, frag) = match endpoint.split_once('#') {
        Some((a, f)) => (a, Some(f)),
        None => (endpoint, None),
    };
    let (head, query) = match before_frag.split_once('?') {
        Some((h, q)) => (h, Some(q)),
        None => (before_frag, None),
    };
    // `explicit.reverse_merge(ours)` is `ours.merge(explicit)`: Canvas's keys
    // first, an explicit value replacing ours, then the other explicit keys
    let mut params: Vec<(Vec<u8>, Option<Vec<u8>>)> = vec![
        (b"client_id".to_vec(), client_id.map(|c| c.as_bytes().to_vec())),
        (b"post_logout_redirect_uri".to_vec(), Some(login_url.as_bytes().to_vec())),
    ];
    if let Some(t) = id_token {
        params.push((b"id_token_hint".to_vec(), Some(t.into_bytes())));
    }
    for seg in query.filter(|q| !q.is_empty()).map(|q| q.split('&').collect::<Vec<_>>()).unwrap_or_default() {
        let (k, v) = seg.split_once('=').unwrap_or((seg, ""));
        let (k, v) = (www_form_unescape(k), www_form_unescape(v));
        match params.iter_mut().find(|(x, _)| *x == k) {
            Some(e) => e.1 = Some(v),
            None => params.push((k, Some(v))),
        }
    }
    let q: Vec<String> = params
        .iter()
        .map(|(k, v)| match v {
            Some(v) => format!("{}={}", www_form_escape(k), www_form_escape(v)),
            None => www_form_escape(k),
        })
        .collect();
    let mut out = format!("{head}?{}", q.join("&"));
    if let Some(f) = frag {
        out.push('#');
        out.push_str(f);
    }
    Some(out)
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
pub(super) fn set_return_to_from_provider(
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
    // `fix_ms_office_redirects`
    if super::login_redirect::ms_office(header(&parts.headers, "user-agent")) {
        return Ok(super::login_redirect::ms_office_page(&ctx));
    }
    let key = &ctx.app.cookie_key;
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
    if super::session_cookie::force_login_after_logout(&mut sess, ctx.clock.now()) || params.get("force_login").is_some_and(truthy) {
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
pub(super) fn rails_redirect(ctx: &Ctx, url: &str, session_cookie: HeaderValue) -> Outcome {
    super::login::cache_busted_redirect(ctx, url, Some(session_cookie))
}

/// The flash redirect every `validate_request` failure and the rescue answer
/// with: `flash[:delegated_message]` and a redirect to `/login`.
pub(super) fn flash_redirect(ctx: &Ctx, mut sess: SessionHash, origin: &str, msg: &str) -> Outcome {
    let key = &ctx.app.cookie_key;
    sess.flash_keep_set("delegated_message", msg);
    rails_redirect(ctx, &format!("{origin}/login"), sess.to_set_cookie(key, ctx.clock.now().timestamp()))
}

/// How `Net::HTTP` names the token endpoint it fails to reach: `host`,
/// `port`, and the host as `connect(2)` reports it.
pub(super) struct TokenEndpoint {
    host: String,
    port: u16,
}

/// `OAuth2::Client#token_url` for the provider's `auth_base`: no URL means
/// Faraday's default `oauth/token` with no site, a connection to no host.
/// `None` for a URL whose host or port this doesn't read as Ruby does.
pub(super) fn token_endpoint(token_url: Option<&str>) -> Option<TokenEndpoint> {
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
pub(super) async fn connect_failure(ep: &TokenEndpoint) -> Option<String> {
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
    let key = &ctx.app.cookie_key;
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
    // `rescue Canvas::Security::TokenExpired`, an alias of
    // `AuthenticationError`: an invalid token is answered as an expired one
    let Ok(jwt) = decode_canvas_jwt(state.unwrap_or_default(), now, false) else {
        return flash_redirect(&ctx, sess, &origin, "It took too long to login. Please try again");
    };
    let nonce = jwt.get("nonce").unwrap_or(&Value::Null);
    let blank = match nonce {
        Value::Null | Value::Bool(false) => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        Value::Bool(true) | Value::Number(_) => false,
    };
    if blank {
        return flash_redirect(&ctx, sess, &origin, "Missing nonce from external authentication service");
    }
    // a stored nonce is a string: any other claim is never found
    let nonce = nonce.as_str();
    // `pop_nonce`; a miss raises `InvalidAuthenticityToken`
    let mut nonces: Vec<String> = match sess.get("oauth2_nonce") {
        None | Some(SessionVal::Nil) => return Err(Fallback("CSRF token")),
        Some(SessionVal::Array(items)) => {
            let mut out = Vec::new();
            for v in items {
                out.push(v.as_str().ok_or(Fallback("oidc stored nonce shape"))?);
            }
            out
        }
        Some(v) => vec![v.as_str().ok_or(Fallback("oidc stored nonce shape"))?],
    };
    let Some(found) = nonces.iter().position(|n| Some(n.as_str()) == nonce) else {
        // an empty list is deleted before the raise: a session write
        if nonces.is_empty() {
            return Err(Fallback("oidc nonce mismatch"));
        }
        return Err(Fallback("CSRF token"));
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

    let settings: Value = serde_json::from_str(&aac.settings).map_err(|_| Fallback("oidc settings json"))?;
    if let Some(f) = super::oidc_login::unported_exchange(&settings) {
        return Err(f);
    }
    if let Some(f) = super::oidc_login::unported_after_exchange(&aac, &settings) {
        // an IdP that can't be reached fails `get_token` with the
        // ConnectionError `finish` answers, and spends no code
        let unreachable = match token_endpoint(aac.auth_base.as_deref()) {
            Some(ep) => connect_failure(&ep).await.is_some(),
            None => false,
        };
        if !unreachable {
            return Err(f);
        }
    }
    let code = text("code")?.unwrap_or_default().to_string();
    super::oidc_login::finish(
        super::oidc_login::Callback {
            ctx: &ctx,
            parts: &parts,
            origin: &origin,
            sess,
            aac: &aac,
            gid,
            nonce: nonce.unwrap_or_default().to_string(),
            root,
            code,
        },
        &settings,
    )
    .await
}

/// `GET /login/google/{id}` (`Login::GoogleController#new`).
pub async fn google_new_with_id(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    super::login::run_web(app, req, move |ctx, parts, params, origin| {
        oauth2_provider_new(ctx, parts, params, origin, "google", Some(id))
    })
    .await
}

/// `GET`/`POST /login/google`, `/login/microsoft` and `GET /login/clever`
/// (`Login::OAuth2Controller#new` without an id).
pub async fn oauth2_provider_new_without_id(app: AppState, req: Request, auth_type: &'static str) -> Response {
    super::login::run_web(app, req, move |ctx, parts, params, origin| {
        oauth2_provider_new(ctx, parts, params, origin, auth_type, None)
    })
    .await
}

/// `GET /login/microsoft/{id}` (`Login::MicrosoftController#new`).
pub async fn microsoft_new_with_id(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    super::login::run_web(app, req, move |ctx, parts, params, origin| {
        oauth2_provider_new(ctx, parts, params, origin, "microsoft", Some(id))
    })
    .await
}

/// `GET /login/clever/{id}` (`Login::CleverController#new`).
pub async fn clever_new_with_id(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    super::login::run_web(app, req, move |ctx, parts, params, origin| {
        oauth2_provider_new(ctx, parts, params, origin, "clever", Some(id))
    })
    .await
}

/// `GET /login/clever/callback` (`Login::CleverController#create`).
pub async fn clever_callback(State(app): State<AppState>, req: Request) -> Response {
    super::login::run_web(app, req, |ctx, parts, params, origin| async move {
        if params.get("state").is_none() {
            return Ok(super::login_redirect::cache_buster(
                false,
                crate::redirect::found(&format!("{origin}/login/clever")),
            ));
        }
        callback_action(ctx, parts, params, origin).await
    })
    .await
}

async fn oauth2_provider_new(
    ctx: Ctx,
    parts: Parts,
    params: Params,
    origin: String,
    auth_type: &'static str,
    path_id: Option<String>,
) -> Outcome {
    // `fix_ms_office_redirects`
    if super::login_redirect::ms_office(header(&parts.headers, "user-agent")) {
        return Ok(super::login_redirect::ms_office_page(&ctx));
    }
    let pool = ctx.app.db.default_pool();
    let root_id = ctx.domain_root_account.id;
    let aac = if let Some(raw_id) = path_id.as_deref().or_else(|| params.get("id")) {
        let Some(pid) = crate::api::find::find_id(raw_id)? else {
            return super::login::not_found_page(ctx, &parts).await;
        };
        db::find_active_auth_provider_by_id(pool, root_id, pid)
            .await
            .map_err(crate::api::raised::db_err)?
            .filter(|ap| ap.auth_type.as_deref() == Some(auth_type))
    } else {
        db::find_active_auth_provider_by_type(pool, root_id, auth_type)
            .await
            .map_err(crate::api::raised::db_err)?
    };
    let Some(aac) = aac else {
        return super::login::not_found_page(ctx, &parts).await;
    };
    let gid = crate::session_sync::global_base(pool)
        .await
        .map_err(crate::api::raised::db_err)?
        + aac.id;
    if debugging(&ctx, gid) {
        return Err(Fallback("oauth2 provider debugging"));
    }
    let Some(client_id) = aac.entity_id.as_deref().filter(|s| !s.is_empty()) else {
        return Err(Fallback("oauth2 provider without client_id"));
    };
    let key = &ctx.app.cookie_key;
    let now = ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers_with_expiry(key, &parts.headers, now, ctx.session_expire_after);
    // `OAuth2Controller#additional_authorize_params` is `{}`: no `login_hint`,
    // no `prompt`, and `just_logged_out` stays
    let (_, host_port) = host_with_port(&parts);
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

    let mut claims = Map::new();
    claims.insert("aac_id".into(), Value::from(gid));
    claims.insert("nonce".into(), Value::from(nonce.clone()));
    claims.insert("host".into(), Value::from(host_port));
    claims.insert("exp".into(), Value::from(now + 600));
    let state = sign_jwt_hs256(&Value::Object(claims), crate::security_yml::jwt_encryption_key()?);

    let settings: Value = serde_json::from_str(&aac.settings).unwrap_or(Value::Null);
    let (authorize_url, redirect_uri, scope, extra_params) = match auth_type {
        "google" => {
            let login_attr = aac.login_attribute.as_deref().unwrap_or("");
            let hd = aac.auth_filter.as_deref().filter(|s| !s.is_empty());
            let mut scopes = vec!["openid"];
            let has_email_fed = settings
                .get("federated_attributes")
                .and_then(Value::as_object)
                .is_some_and(|m| m.values().any(|v| v.get("attribute").and_then(Value::as_str) == Some("email")));
            let has_name_fed = settings
                .get("federated_attributes")
                .and_then(Value::as_object)
                .is_some_and(|m| m.values().any(|v| v.get("attribute").and_then(Value::as_str) == Some("name")));
            if login_attr == "email" || hd.is_some() || has_email_fed {
                scopes.push("email");
            }
            if has_name_fed {
                scopes.push("profile");
            }
            let mut extra = vec![("nonce", nonce)];
            if let Some(h) = hd {
                let hd_val = if h.contains(',') { "*" } else { h };
                extra.push(("hd", hd_val.to_string()));
            }
            (
                "https://accounts.google.com/o/oauth2/auth".to_string(),
                format!("{origin}/login/oauth2/callback"),
                scopes.join(" "),
                extra,
            )
        }
        "microsoft" => {
            let tenant = aac.auth_filter.as_deref().filter(|s| !s.is_empty()).unwrap_or("common");
            let allowed = settings
                .get("allowed_tenants")
                .and_then(Value::as_array)
                .map(|a| a.len())
                .unwrap_or(0);
            let tenant_val = if allowed > 0 || tenant == "common" {
                "common"
            } else if tenant == "microsoft" {
                "9188040d-6c67-4c5b-b112-36a304b66dad"
            } else {
                tenant
            };
            let login_attr = aac.login_attribute.as_deref().unwrap_or("tid+oid");
            let mut scopes = vec!["openid"];
            let mut req_attrs = vec![login_attr];
            if let Some(m) = settings.get("federated_attributes").and_then(Value::as_object) {
                for v in m.values() {
                    if let Some(a) = v.get("attribute").and_then(Value::as_str) {
                        req_attrs.push(a);
                    }
                }
            }
            if req_attrs.iter().any(|a| matches!(*a, "name" | "oid" | "preferred_username" | "tid+oid" | "upn")) {
                scopes.push("profile");
            }
            if req_attrs.contains(&"email") {
                scopes.push("email");
            }
            (
                format!("https://login.microsoftonline.com/{tenant_val}/oauth2/v2.0/authorize"),
                format!("{origin}/login/oauth2/callback"),
                scopes.join(" "),
                vec![("nonce", nonce)],
            )
        }
        "clever" => {
            let mut extra = Vec::new();
            if let Some(d) = aac.auth_filter.as_deref().filter(|s| !s.is_empty()) {
                extra.push(("district_id", d.to_string()));
            }
            (
                "https://clever.com/oauth/authorize".to_string(),
                format!("{origin}/login/clever/callback"),
                "read:user_id read:users".to_string(),
                extra,
            )
        }
        _ => return Err(Fallback("unknown oauth2 provider")),
    };

    let mut query: Vec<(&str, String)> = vec![
        ("response_type", "code".into()),
        ("client_id", client_id.to_string()),
        ("redirect_uri", redirect_uri),
        ("state", state),
        ("scope", scope),
    ];
    query.extend(extra_params);
    query.sort_by(|a, b| a.0.cmp(b.0));
    let qs: Vec<String> = query.iter().map(|(k, v)| format!("{k}={}", faraday_escape(v))).collect();
    rails_redirect(&ctx, &format!("{authorize_url}?{}", qs.join("&")), sess.to_set_cookie(key, now))
}

/// `POST /login/openid_connect/logout` (`Login::OpenidConnectController#destroy`).
pub async fn backchannel_logout(State(app): State<AppState>, req: Request) -> Response {
    super::login::run_web(app, req, |ctx, _parts, params, _origin| async move {
        let plain = |status: StatusCode, body: &str| {
            let mut res = (status, body.to_string()).into_response();
            res.headers_mut()
                .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
            Ok(super::login_redirect::cache_buster(false, res))
        };
        let Ok(mut redis) = RedisClient::connect(ctx.app.test_mode) else {
            return plain(StatusCode::METHOD_NOT_ALLOWED, "NOT SUPPORTED");
        };
        let Some(jwt_str) = params.get("logout_token") else {
            return plain(StatusCode::BAD_REQUEST, "Invalid logout token");
        };
        // `Canvas::Security.decode_jwt(jwt_string, [:skip_verification])`
        let segs: Vec<&str> = jwt_str.split('.').collect();
        if segs.len() != 3 {
            return plain(StatusCode::BAD_REQUEST, "Invalid logout token");
        }
        let Ok(payload_bytes) = base64::Engine::decode(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD,
            segs[1].trim_end_matches('='),
        ) else {
            return plain(StatusCode::BAD_REQUEST, "Invalid logout token");
        };
        let Ok(Value::Object(claims)) = serde_json::from_slice::<Value>(&payload_bytes) else {
            return plain(StatusCode::BAD_REQUEST, "Invalid logout token");
        };
        let now = ctx.clock.now().timestamp();
        if let Some(exp) = claims.get("exp").and_then(Value::as_i64)
            && exp < now
        {
            return plain(StatusCode::UNAUTHORIZED, "An error occurred.");
        }
        let required = ["aud", "iss", "iat", "exp", "events", "jti"];
        let missing: Vec<&str> = required
            .iter()
            .copied()
            .filter(|k| !claims.contains_key(*k))
            .collect();
        if !missing.is_empty() {
            let plural = if missing.len() > 1 { "s" } else { "" };
            return plain(
                StatusCode::BAD_REQUEST,
                &format!("Missing claim{plural} {}", missing.join(", ")),
            );
        }
        let valid_events = claims
            .get("events")
            .and_then(Value::as_object)
            .and_then(|e| e.get("http://schemas.openid.net/event/backchannel-logout"))
            .is_some_and(Value::is_object);
        if !valid_events {
            return plain(StatusCode::BAD_REQUEST, "Invalid events");
        }
        let has_sid = claims.get("sid").is_some_and(|v| !v.is_null() && v != &Value::Bool(false));
        let has_sub = claims.get("sub").is_some_and(|v| !v.is_null() && v != &Value::Bool(false));
        if !has_sid && !has_sub {
            return plain(StatusCode::BAD_REQUEST, "Missing session information");
        }
        if claims.get("nonce").is_some_and(|v| !v.is_null() && v != &Value::Bool(false)) {
            return plain(StatusCode::BAD_REQUEST, "Nonce must not be provided");
        }
        let jti_str = match claims.get("jti") {
            Some(Value::String(s)) => s.clone(),
            Some(v) => v.to_string(),
            None => String::new(),
        };
        let exp_str = claims
            .get("exp")
            .and_then(Value::as_i64)
            .unwrap_or(now + 60)
            .to_string();
        let dup_key = format!("oidc_slo_jti_{}", md5_hex(jti_str.as_bytes()));
        if redis.get(&dup_key).ok().flatten().is_some() {
            return plain(StatusCode::BAD_REQUEST, "Received duplicate logout token");
        }
        let aud = claims.get("aud").and_then(Value::as_str).unwrap_or("");
        let iss = claims.get("iss").and_then(Value::as_str).unwrap_or("");
        let pool = ctx.app.db.default_pool();
        let ap = db::find_active_auth_provider_by_entity_and_issuer(
            pool,
            ctx.domain_root_account.id,
            "openid_connect",
            aud,
            iss,
        )
        .await
        .map_err(crate::api::raised::db_err)?;
        if ap.is_some() {
            return Err(Fallback("oidc backchannel logout signature validation"));
        }
        let set_res = redis.cmd(&["SET", &dup_key, "true", "NX", "EXAT", &exp_str]);
        match set_res {
            Ok(super::redis_client::Resp::Simple(_)) => {}
            _ => return plain(StatusCode::BAD_REQUEST, "Received duplicate logout token"),
        }
        plain(StatusCode::NOT_FOUND, "Invalid audience/issuer pair")
    })
    .await
}

/// Minimal RFC 1321 MD5 hex digest for `oidc_slo_jti_#{Digest::MD5.hexdigest(jti)}`.
fn md5_hex(data: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22,
        5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20,
        4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
        6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
        0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
        0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
        0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
        0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
        0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
        0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
    ];
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());
    let (mut a0, mut b0, mut c0, mut d0) = (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
    for chunk in msg.chunks_exact(64) {
        let mut m = [0u32; 16];
        for (i, w) in m.iter_mut().enumerate() {
            *w = u32::from_le_bytes([chunk[4 * i], chunk[4 * i + 1], chunk[4 * i + 2], chunk[4 * i + 3]]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(K[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut digest = [0u8; 16];
    digest[0..4].copy_from_slice(&a0.to_le_bytes());
    digest[4..8].copy_from_slice(&b0.to_le_bytes());
    digest[8..12].copy_from_slice(&c0.to_le_bytes());
    digest[12..16].copy_from_slice(&d0.to_le_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // expected values from `OpenIDConnect#user_logout_redirect` on Rails
    #[test]
    fn end_session_url_like_rails() {
        let login = "http://www.example.com/login";
        let l = "http%3A%2F%2Fwww.example.com%2Flogin";
        for (ep, tok, want) in [
            ("https://idp.example.com/logout", None, format!("https://idp.example.com/logout?client_id=cid+%26+x&post_logout_redirect_uri={l}")),
            (
                "https://idp.example.com/logout?foo=bar&client_id=mine",
                Some("tok.en"),
                format!("https://idp.example.com/logout?client_id=mine&post_logout_redirect_uri={l}&id_token_hint=tok.en&foo=bar"),
            ),
            (
                "https://idp.example.com/logout?post_logout_redirect_uri=x&a=1&a=2",
                None,
                "https://idp.example.com/logout?client_id=cid+%26+x&post_logout_redirect_uri=x&a=2".to_string(),
            ),
            (
                "https://idp.example.com/logout#f",
                Some("t t"),
                format!("https://idp.example.com/logout?client_id=cid+%26+x&post_logout_redirect_uri={l}&id_token_hint=t+t#f"),
            ),
            ("https://idp.example.com", None, format!("https://idp.example.com?client_id=cid+%26+x&post_logout_redirect_uri={l}")),
        ] {
            assert_eq!(end_session_url(ep, Some("cid & x"), login, tok.map(str::to_string)).as_deref(), Some(want.as_str()), "{ep}");
        }
    }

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
