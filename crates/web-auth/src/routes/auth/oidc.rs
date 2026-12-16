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
//! `delegated_message` flash and a redirect to `/login`. The OIDC exchange spends the code once in `oidc_login`.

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

/// `scope_for_options`: `openid` first, then the configured scopes, plus
/// what `requested_claims` (the login attribute and federated attributes) need.
fn scope_for_options(aac: &AuthProviderRow) -> Result<String, Fallback> {
    let login_attribute = aac.login_attribute.as_deref().filter(|s| !s.is_empty()).unwrap_or("sub");
    // `requested_claims`: the login attribute, then each federated attribute's claim
    let settings = provider_settings(aac)?;
    let mut claims = vec![login_attribute.to_string()];
    for (_, attr) in federated_attributes(&settings).map_err(crate::api::raised::before_write)? {
        if let Some(Value::String(a)) = attr {
            claims.push(a);
        }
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

/// SAML's reading of `Login::Shared.set_return_to_from_provider` with no pseudonym: a same-host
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

/// `Login::Shared.set_return_to_from_provider(request, session, pseudonym,
/// domain_root_account, url)`. `url` is `None` for a value that isn't a
/// string (`URI.parse` raises `InvalidURIError` for it, which is rescued);
/// `pseudonym` is the login's global id and its user's.
pub(super) async fn set_return_to(
    ctx: &Ctx,
    parts: &Parts,
    sess: &mut SessionHash,
    pseudonym: Option<(i64, i64)>,
    url: Option<&str>,
) -> Result<bool, Fallback> {
    let Some(url) = url.filter(|u| !u.trim().is_empty()) else {
        return Ok(false);
    };
    let Some(uri) = crate::ruby_uri::parse(url) else { return Ok(false) };
    let Some(path) = uri.path.as_deref() else { return Ok(false) };
    let (scheme, host_with_port) = host_with_port(parts);
    if path.starts_with("/login") || uri.scheme.as_deref().is_some_and(|s| s != scheme && s != "https") {
        return Ok(false);
    }
    let Some(host) = uri.host.as_deref() else {
        // absolute paths on the same domain
        if path.starts_with('/') {
            sess.set_str("return_to", url);
            return Ok(true);
        }
        return Ok(false);
    };
    if host == host_with_port {
        sess.set_str("return_to", url);
        return Ok(true);
    }
    // `Account.find_by_domain(uri.host)`: `Account.default` on the default host
    if crate::routes::modules::default_host(ctx).as_deref() != Some(host) {
        return Ok(false);
    }
    let pool = ctx.app.db.default_pool();
    let default_id = canvas_db::accounts::special(pool, "default").await.map_err(crate::api::raised::db_err)?.map(|a| a.id);
    let same_root = default_id == Some(ctx.domain_root_account.id);
    // `pseudonym&.works_for_account?` is true for any login
    if !same_root && pseudonym.is_none() {
        return Ok(false);
    }
    let Some((pseudonym_gid, user_gid)) = pseudonym else {
        return Err(Fallback::raised("NoMethodError", "undefined method 'global_id' for nil".into()));
    };
    let token = session_token(ctx, pseudonym_gid, Some(user_gid));
    let query = match uri.query.as_deref() {
        Some(q) => format!("{q}&session_token={token}"),
        None => format!("session_token={token}"),
    };
    sess.set_str("return_to", &uri_to_s(&uri, Some(&query)));
    Ok(true)
}

/// `URI::Generic#to_s` with `query` in place of the URI's own.
pub(super) fn uri_to_s(uri: &crate::ruby_uri::Parsed, query: Option<&str>) -> String {
    let mut s = String::new();
    if let Some(sc) = &uri.scheme {
        s.push_str(sc);
        s.push(':');
    }
    if let Some(h) = &uri.host {
        s.push_str("//");
        if let Some(u) = &uri.userinfo {
            s.push_str(u);
            s.push('@');
        }
        s.push_str(h);
        let default = match uri.scheme.as_deref() {
            Some("http" | "ws") => Some(80),
            Some("https" | "wss") => Some(443),
            Some("ftp") => Some(21),
            _ => None,
        };
        if let Some(p) = uri.port.as_deref().filter(|p| !p.is_empty()) {
            let n: u64 = p.parse().unwrap_or(0);
            if Some(n) != default {
                s.push_str(&format!(":{n}"));
            }
        }
    }
    s.push_str(uri.path.as_deref().unwrap_or(""));
    if let Some(q) = query {
        s.push('?');
        s.push_str(q);
    }
    if let Some(f) = &uri.fragment {
        s.push('#');
        s.push_str(f);
    }
    s
}

/// `SessionToken.new(pseudonym_id, current_user_id:).to_s` (`JSONToken`,
/// HMAC-SHA1 signed with the first encryption key).
fn session_token(ctx: &Ctx, pseudonym_id: i64, current_user_id: Option<i64>) -> String {
    use base64::Engine;
    let key = &ctx.app.encryption_keys[0];
    let created_at = ctx.clock.now().timestamp();
    let user = current_user_id.map(|u| u.to_string()).unwrap_or_default();
    let sig = canvas_core::token::hashed(&format!("{created_at}::{pseudonym_id}::{user}::"), key);
    let mut b64 = base64::engine::general_purpose::STANDARD.encode(sig.as_bytes());
    b64.push('\n');
    let token = serde_json::json!({
        "created_at": created_at,
        "pseudonym_id": pseudonym_id,
        "current_user_id": current_user_id,
        "used_remember_me_token": null,
        "consent_from_mobile": null,
        "signature": { "_binary": b64 },
    });
    let enc = base64::engine::general_purpose::STANDARD.encode(token.to_string());
    enc.replace('+', "-").replace('/', "_").replace('=', "")
}

pub async fn new_action(ctx: Ctx, parts: Parts, params: Params, origin: String, path_id: Option<String>) -> Outcome {
    use crate::api::Param;
    // `fix_ms_office_redirects`
    if super::login_redirect::ms_office(header(&parts.headers, "user-agent")) {
        return Ok(super::login_redirect::ms_office_page(&ctx));
    }
    let key = &ctx.app.cookie_key;
    let now = ctx.clock.now().timestamp();
    // `invalidate_session` keeps a login controller's `new` going on an
    // empty session
    let mut sess = if ctx.voided_session {
        SessionHash::default()
    } else {
        SessionHash::from_headers_with_expiry(key, &parts.headers, now, ctx.session_expire_after)
    };
    let (_, host_port) = host_with_port(&parts);
    let target = match params.value("target_link_uri") {
        Some(Param::Str(s)) => Some(s.as_str()),
        _ => None,
    };
    set_return_to(&ctx, &parts, &mut sess, None, target).await?;
    let nonce = random_hex(24);
    push_nonce(&mut sess, &nonce)?;

    // `aac`: by `iss` first, else `params[:id]`, else the first active one;
    // `RecordNotFound` answers with the session as it now is
    let pool = ctx.app.db.default_pool();
    let root_id = ctx.domain_root_account.id;
    let truthy = |p: &Param| !matches!(p, Param::Null | Param::Bool(false));
    let aac = if let Some(iss) = params.value("iss").filter(|p| truthy(p)) {
        // `where(idp_entity_id: params[:iss])`: a list is `IN (...)`
        let values: Vec<String> = match iss {
            Param::Str(s) | Param::Num(s) => vec![s.clone()],
            Param::Bool(b) => vec![if *b { "t".into() } else { "f".into() }],
            Param::List(items) => items.iter().filter_map(|i| i.text().map(str::to_string)).collect(),
            _ => return Err(Fallback::raised("TypeError", "can't quote ActionController::Parameters".into())),
        };
        let mut found = None;
        for v in &values {
            found = db::find_active_auth_provider_by_type_and_issuer(pool, root_id, "openid_connect", v)
                .await
                .map_err(crate::api::raised::db_err)?;
            if found.is_some() {
                break;
            }
        }
        found
    } else if let Some(raw) = path_id.clone().or_else(|| params.value("id").filter(|p| truthy(p)).map(Param::ruby_to_s)) {
        match crate::api::find::find_id(&raw)? {
            Some(id) => db::find_active_auth_provider_by_id(pool, root_id, id)
                .await
                .map_err(crate::api::raised::db_err)?
                .filter(|ap| ap.auth_type.as_deref() == Some("openid_connect")),
            None => None,
        }
    } else {
        db::find_active_auth_provider_by_type(pool, root_id, "openid_connect").await.map_err(crate::api::raised::db_err)?
    };
    let Some(aac) = aac else {
        return not_found_with_session(ctx, &parts, sess).await;
    };
    let gid = crate::session_sync::global_base(pool).await.map_err(crate::api::raised::db_err)? + aac.id;

    // `Canvas::Security.create_jwt({aac_id:, nonce:, host:}, 10.minutes.from_now)`
    let mut claims = Map::new();
    claims.insert("aac_id".into(), Value::from(gid));
    claims.insert("nonce".into(), Value::from(nonce.clone()));
    claims.insert("host".into(), Value::from(host_port.clone()));
    claims.insert("exp".into(), Value::from(now + 600));
    let state = sign_jwt_hs256(&Value::Object(claims), crate::security_yml::jwt_encryption_key()?);

    // `generate_authorize_url` with `additional_authorize_params`:
    // `params.permit(:login_hint)` keeps a scalar (a JSON null too)
    let mut query: Vec<(String, Option<String>)> = vec![
        ("response_type".into(), Some("code".into())),
        ("client_id".into(), aac.entity_id.clone()),
        ("redirect_uri".into(), Some(format!("{origin}/login/oauth2/callback"))),
        ("state".into(), Some(state)),
        ("nonce".into(), Some(nonce.clone())),
        ("scope".into(), Some(scope_for_options(&aac)?)),
    ];
    match params.value("login_hint") {
        Some(Param::Null) => query.push(("login_hint".into(), None)),
        Some(p @ (Param::Str(_) | Param::Num(_) | Param::Bool(_))) => query.push(("login_hint".into(), Some(p.ruby_to_s()))),
        _ => {}
    }
    let force = match params.value("force_login") {
        Some(p) => p.text().is_some_and(truthy_str),
        None => false,
    };
    if super::session_cookie::force_login_after_logout(&mut sess, ctx.clock.now()) || force {
        query.push(("prompt".into(), Some("login".into())));
    }
    let authorize_url = faraday_build_url(aac.log_in_url.as_deref(), query)?;

    let mut debug = super::aac_debug::AacDebug::new(ctx.app.test_mode, gid);
    if debug.debugging() && debug.set("nonce", &nonce, false) {
        let locale = crate::api::locale::infer(&ctx, crate::api::locale::Context::None).await?;
        debug.set("debugging", &crate::i18n::t_inferred(&locale, "Redirected to identity provider", &[]), true);
        debug.set("authorize_url", &authorize_url, true);
    }
    let mut res = rails_redirect(&ctx, &authorize_url, sess.to_set_cookie(key, now))?;
    if ctx.voided_session
        && let Some(c) = super::login::destroy_remember_me_cookie(pool, &parts.headers, ctx.session_writes.as_ref()).await
    {
        res.headers_mut().append(header::SET_COOKIE, c);
    }
    Ok(res)
}

/// `Canvas::Plugin.value_to_boolean`, true side, for a string.
fn truthy_str(v: &str) -> bool {
    matches!(v.to_ascii_lowercase().as_str(), "yes" | "true" | "on" | "1")
}

/// `Faraday::Connection#build_url(url, params)` on OAuth2's connection (no
/// site, so `url_prefix` is `http:/`): the URL's own query decoded, the
/// params merged over it, and the keys sorted (`NestedParamsEncoder`).
/// A param with no value is its key alone.
fn faraday_build_url(url: Option<&str>, params: Vec<(String, Option<String>)>) -> Result<String, Fallback> {
    let url = url.unwrap_or("");
    let invalid = || Fallback::raised("URI::InvalidURIError", format!("bad URI (is not URI?): {}", crate::api::raised::ruby_inspect_str(url)));
    let mut uri = crate::ruby_uri::parse(url).ok_or_else(invalid)?;
    if uri.scheme.is_none() {
        // `URI("http:/") + url`
        uri.scheme = Some("http".into());
        if uri.host.is_none() {
            let path = uri.path.clone().unwrap_or_default();
            let merged = if path.starts_with('/') {
                path
            } else {
                format!("/{path}")
            };
            uri.path = Some(remove_dot_segments(&merged));
        }
    }
    let parsed = Params::from_query(uri.query.as_deref().unwrap_or_default());
    if parsed.malformed() {
        return Err(Fallback::raised("TypeError", "Invalid nested query parameters".to_owned()));
    }
    let mut pairs = parsed.tree_json();
    for (k, v) in params {
        pairs.insert(k, v.map_or(Value::Null, Value::String));
    }
    let mut qs = Vec::new();
    let mut keys: Vec<_> = pairs.keys().collect();
    keys.sort();
    for k in keys {
        faraday_pair(&mut qs, &faraday_escape(k), &pairs[k]);
    }
    Ok(uri_to_s(&uri, Some(&qs.join("&"))))
}

/// Faraday::NestedParamsEncoder sorts escaped hash keys, preserving array
/// order. Numeric subkeys become an array even when the indices have gaps.
fn faraday_pair(out: &mut Vec<String>, key: &str, value: &Value) {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<_> = map.iter().map(|(k, v)| (faraday_escape(k), v)).collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            let indexed = entries.iter().all(|(k, _)| !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit()));
            for (k, v) in entries {
                let sub = if indexed { "" } else { &k };
                faraday_pair(out, &format!("{key}%5B{sub}%5D"), v);
            }
        }
        Value::Array(items) => {
            let sub = format!("{key}%5B%5D");
            if items.is_empty() {
                out.push(sub);
            } else {
                for item in items {
                    faraday_pair(out, &sub, item);
                }
            }
        }
        Value::String(s) => out.push(format!("{key}={}", faraday_escape(s))),
        _ => out.push(key.to_owned()),
    }
}

/// RFC 3986 `remove_dot_segments`, as `URI::Generic#merge` runs it.
fn remove_dot_segments(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let segs: Vec<&str> = path.split('/').collect();
    for (i, seg) in segs.iter().enumerate() {
        let last = i == segs.len() - 1;
        match *seg {
            "." => {
                if last {
                    out.push("");
                }
            }
            ".." => {
                if out.len() > 1 {
                    out.pop();
                }
                if last {
                    out.push("");
                }
            }
            s => out.push(s),
        }
    }
    let joined = out.join("/");
    if joined.starts_with('/') { joined } else { format!("/{joined}") }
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
    let pool = ctx.app.db.default_pool();
    let root = db::find_account(pool, ctx.domain_root_account.id).await.map_err(crate::api::raised::db_err)?;
    let locale = crate::api::locale::infer(&ctx, crate::api::locale::Context::None).await?;
    let tr = |s: &str| crate::i18n::t_inferred(&locale, s, &[]);
    let now = ctx.clock.now();
    let mut sess = SessionHash::from_headers_with_expiry(key, &parts.headers, now.timestamp(), ctx.session_expire_after);

    // `validate_request`
    let truthy = |p: &crate::api::Param| !matches!(p, crate::api::Param::Null | crate::api::Param::Bool(false));
    // `blank?`: `false.blank?` too
    let blank = |name: &str| params.value(name).is_none_or(|p| p.blank() || matches!(p, crate::api::Param::Bool(false)));
    if let Some(desc) = params.value("error_description").filter(|p| truthy(p)) {
        // `Sanitize.clean` reads `to_s` (a hash or an array's `inspect`)
        let clean = crate::user_content::sanitize_default(&desc.ruby_to_s())?;
        return flash_redirect(&ctx, sess, &origin, &clean);
    }
    if blank("state") {
        return flash_redirect(&ctx, sess, &origin, &tr("Missing state parameter from external authentication service"));
    }
    if blank("code") {
        return flash_redirect(&ctx, sess, &origin, &tr("Missing code parameter from external authentication service"));
    }
    // `rescue Canvas::Security::TokenExpired`, an alias of
    // `AuthenticationError`: an invalid token is answered as an expired one
    let jwt = match params.value("state").map(|p| p.ruby_to_s()).map(|st| decode_canvas_jwt(&st, now, false)) {
        Some(Ok(j)) => j,
        _ => return flash_redirect(&ctx, sess, &origin, &tr("It took too long to login. Please try again")),
    };
    let nonce = jwt.get("nonce").unwrap_or(&Value::Null);
    let nonce_blank = match nonce {
        Value::Null | Value::Bool(false) => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        Value::Bool(true) | Value::Number(_) => false,
    };
    if nonce_blank {
        return flash_redirect(&ctx, sess, &origin, &tr("Missing nonce from external authentication service"));
    }
    match pop_nonce(&mut sess, nonce) {
        PopNonce::Found => {}
        // `raise ActionController::InvalidAuthenticityToken`
        PopNonce::Missing => return Err(Fallback::INVALID_AUTHENTICITY),
        PopNonce::MissingAfterDelete => return invalid_authenticity_with(&ctx, &parts, sess).await,
    }
    sess.reset_saving_keys(LOGIN_SAVED_SESSION_KEYS);

    // `AuthenticationProvider.find(jwt["aac_id"])`, an OAuth2 provider;
    // `RecordNotFound` comes after the reset session
    let base = crate::session_sync::global_base(pool).await.map_err(crate::api::raised::db_err)?;
    let local = match jwt.get("aac_id").and_then(ar_find_id) {
        Some(gid) if gid >= base && gid < base + canvas_core::id::IDS_PER_SHARD => Some(gid - base),
        Some(gid) if gid < canvas_core::id::IDS_PER_SHARD => Some(gid),
        // another shard's id: this deployment has one shard
        _ => None,
    };
    let aac = match local {
        Some(id) => db::find_auth_provider_by_id_any(pool, id).await.map_err(crate::api::raised::db_err)?,
        None => None,
    };
    let Some(aac) = aac.filter(|a| oauth2_type(a.auth_type.as_deref())) else {
        return not_found_with_session(ctx, &parts, sess).await;
    };
    let gid = base + aac.id;
    let mut debug = super::aac_debug::AacDebug::new(ctx.app.test_mode, gid);
    let debugging = debug.debugging() && debug.get("nonce").as_deref() == nonce.as_str();
    if debugging {
        debug.set("debugging", &tr("Received callback from identity provider"), true);
    }
    let settings = provider_settings(&aac)?;
    let code = params.value("code").map(|p| p.ruby_to_s()).unwrap_or_default();
    super::oidc_login::finish(
        super::oidc_login::Callback {
            ctx: &ctx,
            parts: &parts,
            origin: &origin,
            sess,
            aac: &aac,
            gid,
            nonce: nonce.as_str().unwrap_or_default().to_string(),
            root,
            code,
            params: &params,
            locale: locale.clone(),
            debug: debugging.then_some(debug),
        },
        &settings,
    )
    .await
}

/// `AuthenticationProvider::OAuth2` and its subclasses.
fn oauth2_type(auth_type: Option<&str>) -> bool {
    matches!(
        auth_type,
        Some("openid_connect" | "google" | "microsoft" | "apple" | "clever" | "facebook" | "github" | "linkedin")
    )
}

/// `ActiveRecord::Base.find(value)` on a JSON claim: an integer, or a
/// string of digits (its leading integer, as the id column casts it).
fn ar_find_id(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64)),
        Value::String(s) => crate::api::find::find_id(s).ok().flatten(),
        _ => None,
    }
}

/// The provider's `settings` (a JSON column; Rails can't load a provider
/// whose column isn't JSON at all).
pub(super) fn provider_settings(aac: &AuthProviderRow) -> Result<Value, Fallback> {
    match serde_json::from_str::<Value>(&aac.settings) {
        Ok(Value::Null) => Ok(Value::Object(Map::new())),
        Ok(v) => Ok(v),
        Err(_) => Err(Fallback::raised("JSON::ParserError", "unexpected token".into())),
    }
}

/// `federated_attributes.values.pluck("attribute")`, by canvas name.
pub(super) fn federated_attributes(settings: &Value) -> Result<Vec<(String, Option<Value>)>, crate::after_write::RubyError> {
    Ok(super::federated::attributes(settings)?.into_iter().map(|a| (a.canvas, a.provider)).collect())
}

enum PopNonce {
    Found,
    /// `pop_nonce` found nothing and left the session as it was.
    Missing,
    /// `pop_nonce` found nothing in an empty array, and deleted it.
    MissingAfterDelete,
}

/// `pop_nonce(expected_nonce)` over the session's `oauth2_nonce`, as Ruby
/// runs it on whatever the key holds (`Array.wrap` of a non-array).
fn pop_nonce(sess: &mut SessionHash, expected: &Value) -> PopNonce {
    let matches = |v: &SessionVal| match (v, expected) {
        (SessionVal::Str(b, _), Value::String(s)) => b == s.as_bytes(),
        (SessionVal::Int(i), Value::Number(n)) => n.as_i64() == Some(*i),
        (SessionVal::Bool(b), Value::Bool(e)) => b == e,
        _ => false,
    };
    match sess.get("oauth2_nonce").cloned() {
        None | Some(SessionVal::Nil | SessionVal::Bool(false)) => PopNonce::Missing,
        Some(SessionVal::Array(mut items)) => match items.iter().position(matches) {
            Some(i) => {
                items.remove(i);
                if items.is_empty() {
                    sess.delete("oauth2_nonce");
                } else {
                    sess.set("oauth2_nonce", SessionVal::Array(items));
                }
                PopNonce::Found
            }
            None if items.is_empty() => {
                sess.delete("oauth2_nonce");
                PopNonce::MissingAfterDelete
            }
            None => PopNonce::Missing,
        },
        Some(v) if matches(&v) => {
            sess.delete("oauth2_nonce");
            PopNonce::Found
        }
        Some(_) => PopNonce::Missing,
    }
}

/// `push_nonce`: `(session[:oauth2_nonce] ||= []) << nonce`, as Ruby runs
/// it on whatever the key holds.
fn push_nonce(sess: &mut SessionHash, nonce: &str) -> Result<(), Fallback> {
    match sess.get("oauth2_nonce").cloned() {
        None | Some(SessionVal::Nil | SessionVal::Bool(false)) => {
            sess.set("oauth2_nonce", marshal_str_array(&[nonce.to_string()]));
        }
        Some(SessionVal::Array(mut items)) => {
            items.push(SessionVal::str_utf8(nonce));
            sess.set("oauth2_nonce", SessionVal::Array(items));
        }
        // `String#<<` appends in place
        Some(SessionVal::Str(mut b, enc)) => {
            b.extend_from_slice(nonce.as_bytes());
            sess.set("oauth2_nonce", SessionVal::Str(b, enc));
        }
        // `Integer#<<` is a shift: the session keeps its integer, and the
        // string shift count raises
        Some(SessionVal::Int(_)) => {
            return Err(Fallback::raised("TypeError", "no implicit conversion of String into Integer".into()));
        }
        Some(v) => {
            let class = match v {
                SessionVal::Bool(_) => "true",
                SessionVal::Symbol(_) => "Symbol",
                SessionVal::Hash(..) => "Hash",
                _ => "Time",
            };
            let message = match class {
                "true" => "undefined method '<<' for true".to_string(),
                c => format!("undefined method '<<' for an instance of {c}"),
            };
            return Err(Fallback::raised("NoMethodError", message));
        }
    }
    Ok(())
}

/// The AUT page for an `InvalidAuthenticityToken` raised after the action
/// changed the session: the page, with the action's session cookie.
async fn invalid_authenticity_with(ctx: &Ctx, parts: &Parts, sess: SessionHash) -> Outcome {
    let mut req = crate::page::Req::from_parts(ctx.clone(), parts);
    let res = crate::page::error_pages::authenticity_error(&mut req, &parts.headers, crate::page::error_pages::ErrorAt::default()).await?;
    Ok(with_session_cookie(ctx, res, sess))
}

/// Rails' 404 page for a `RecordNotFound` raised after the action changed
/// the session: `rescue_action_in_public` sets `session[:last_error_id] = nil`
/// on the action's session.
async fn not_found_with_session(ctx: Ctx, parts: &Parts, mut sess: SessionHash) -> Outcome {
    let res = super::login::not_found_page(ctx.clone(), parts).await?;
    sess.set("last_error_id", SessionVal::Nil);
    Ok(with_session_cookie(&ctx, res, sess))
}

/// `res` with `sess` as its session cookie in place of the one it set.
fn with_session_cookie(ctx: &Ctx, mut res: Response, mut sess: SessionHash) -> Response {
    let others: Vec<HeaderValue> = res
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter(|c| !c.as_bytes().starts_with(b"_normandy_session="))
        .cloned()
        .collect();
    res.headers_mut().remove(header::SET_COOKIE);
    for c in others {
        res.headers_mut().append(header::SET_COOKIE, c);
    }
    let cookie = sess.to_set_cookie(&ctx.app.cookie_key, ctx.clock.now().timestamp());
    res.headers_mut().append(header::SET_COOKIE, cookie);
    res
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
    let key = &ctx.app.cookie_key;
    let now = ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers_with_expiry(key, &parts.headers, now, ctx.session_expire_after);
    // `OAuth2Controller#additional_authorize_params` is `{}`: no `login_hint`,
    // no `prompt`, and `just_logged_out` stays
    let (_, host_port) = host_with_port(&parts);
    let nonce = random_hex(24);
    push_nonce(&mut sess, &nonce)?;

    let pool = ctx.app.db.default_pool();
    let root_id = ctx.domain_root_account.id;
    let auth_type = if ctx.app.test_mode && auth_type == "oauth2" {
        params.get("auth_type").unwrap_or(auth_type)
    } else {
        auth_type
    };
    let aac = if let Some(raw_id) = path_id.as_deref().or_else(|| params.get("id")) {
        match crate::api::find::find_id(raw_id)? {
            Some(pid) => db::find_active_auth_provider_by_id(pool, root_id, pid)
                .await
                .map_err(crate::api::raised::db_err)?
                .filter(|ap| ap.auth_type.as_deref() == Some(auth_type)),
            None => None,
        }
    } else {
        db::find_active_auth_provider_by_type(pool, root_id, auth_type)
            .await
            .map_err(crate::api::raised::db_err)?
    };
    let Some(aac) = aac else {
        return not_found_with_session(ctx, &parts, sess).await;
    };
    let gid = crate::session_sync::global_base(pool)
        .await
        .map_err(crate::api::raised::db_err)?
        + aac.id;

    let mut claims = Map::new();
    claims.insert("aac_id".into(), Value::from(gid));
    claims.insert("nonce".into(), Value::from(nonce.clone()));
    claims.insert("host".into(), Value::from(host_port));
    claims.insert("exp".into(), Value::from(now + 600));
    let state = sign_jwt_hs256(&Value::Object(claims), crate::security_yml::jwt_encryption_key()?);

    let settings = provider_settings(&aac)?;
    use super::oidc_login::profiles;
    let fields = profiles::requested(&aac, &settings);
    let has = |k: &str| fields.iter().any(|v| v == k);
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
            let mut extra = vec![("nonce", nonce.clone())];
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
            let tenant_val = profiles::tenant(&aac, &settings);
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
                vec![("nonce", nonce.clone())],
            )
        }
        "apple" => {
            let mut scopes = Vec::new();
            if has("firstName") || has("lastName") { scopes.push("name"); }
            if has("email") { scopes.push("email"); }
            ("https://appleid.apple.com/auth/authorize".into(), format!("{origin}/login/oauth2/callback"),
                scopes.join(" "), vec![("nonce", nonce.clone()), ("response_mode", "form_post".into())])
        }
        "linkedin" => (
            "https://www.linkedin.com/oauth/v2/authorization".into(), format!("{origin}/login/oauth2/callback"),
            if has("emailAddress") { "r_liteprofile r_emailaddress" } else { "r_liteprofile" }.into(), vec![],
        ),
        "github" => (
            format!("https://{}/login/oauth/authorize", profiles::github_domain(&aac)), format!("{origin}/login/oauth2/callback"),
            if has("email") { "user:email" } else { "" }.into(), vec![],
        ),
        "facebook" => (
            "https://www.facebook.com/dialog/oauth".into(), format!("{origin}/login/oauth2/callback"),
            if has("email") { "email" } else { "" }.into(), vec![],
        ),
        // Clever
        _ => {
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
    };

    let mut query: Vec<(String, Option<String>)> = vec![
        ("response_type".into(), Some(if auth_type == "apple" { "code id_token" } else { "code" }.into())),
        ("client_id".into(), aac.entity_id.clone()),
        ("redirect_uri".into(), Some(redirect_uri)),
        ("state".into(), Some(state)),
    ];
    if !scope.is_empty() || !matches!(auth_type, "github" | "facebook") {
        query.push(("scope".into(), Some(scope)));
    }
    query.extend(extra_params.into_iter().map(|(k, v)| (k.to_string(), Some(v))));
    let url = faraday_build_url(Some(&authorize_url), query)?;
    let mut debug = super::aac_debug::AacDebug::new(ctx.app.test_mode, gid);
    if debug.debugging() && debug.set("nonce", &nonce, false) {
        let locale = crate::api::locale::infer(&ctx, crate::api::locale::Context::None).await?;
        debug.set("debugging", &crate::i18n::t_inferred(&locale, "Redirected to identity provider", &[]), true);
        debug.set("authorize_url", &url, true);
    }
    rails_redirect(&ctx, &url, sess.to_set_cookie(key, now))
}

/// `POST /login/openid_connect/logout` (`Login::OpenidConnectController#destroy`).
pub async fn backchannel_logout(State(app): State<AppState>, req: Request) -> Response {
    // `request.request_parameters["logout_token"]`: the body's, never the query's
    let (parts, body) = req.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, super::login::MAX_BODY).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let body_params = crate::api::Params::from_query("");
    let body_params = match header(&parts.headers, "content-type") {
        Some(ct) if ct.starts_with("application/x-www-form-urlencoded") => body_params.with_form(&bytes),
        Some(ct) if ct.starts_with("application/json") => match serde_json::from_slice(&bytes) {
            Ok(Value::Object(m)) => body_params.with_json(m),
            _ => body_params,
        },
        _ => body_params,
    };
    let token = body_params.value("logout_token").cloned();
    let req = Request::from_parts(parts, axum::body::Body::from(bytes));
    super::login::run_web(app, req, |ctx, _parts, _params, origin| async move {
        let plain = |status: StatusCode, body: &str| {
            super::login::forget_unsaved_session(&ctx);
            let mut res = (status, body.to_string()).into_response();
            res.headers_mut()
                .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
            Ok(super::login_redirect::cache_buster(false, res))
        };
        let Ok(mut redis) = RedisClient::connect(ctx.app.test_mode) else {
            return plain(StatusCode::METHOD_NOT_ALLOWED, "NOT SUPPORTED");
        };
        let invalid = || plain(StatusCode::BAD_REQUEST, "Invalid logout token");
        // `Canvas::Security.decode_jwt(jwt_string, [:skip_verification])`
        let Some(jwt_str) = token.as_ref().and_then(|t| t.text()) else {
            return invalid();
        };
        let Ok((jwt_header, Value::Object(claims))) = crate::routes::lti::crypto::decode_jwt_unverified(jwt_str) else {
            return invalid();
        };
        let now = ctx.clock.now().timestamp();
        match crate::routes::lti::crypto::verify_canvas_jwt_timestamps(&claims, now, false) {
            Ok(_) => {}
            // `CanvasSecurity::TokenExpired` isn't `InvalidToken`: the
            // controller's `rescue_from` answers it
            Err(crate::routes::lti::crypto::JwtError::TokenExpired) => {
                let locale = crate::api::locale::infer(&ctx, crate::api::locale::Context::None).await?;
                let sess = SessionHash::from_headers_with_expiry(&ctx.app.cookie_key, &_parts.headers, now, ctx.session_expire_after);
                return flash_redirect(&ctx, sess, &origin, &crate::i18n::t_inferred(&locale, "It took too long to login. Please try again", &[]));
            }
            Err(_) => return invalid(),
        }
        let required = ["aud", "iss", "iat", "exp", "events", "jti"];
        let missing: Vec<&str> = required.iter().copied().filter(|k| !claims.contains_key(*k)).collect();
        if !missing.is_empty() {
            let plural = if missing.len() > 1 { "s" } else { "" };
            return plain(StatusCode::BAD_REQUEST, &format!("Missing claim{plural} {}", missing.join(", ")));
        }
        let valid_events = claims
            .get("events")
            .and_then(Value::as_object)
            .and_then(|e| e.get("http://schemas.openid.net/event/backchannel-logout"))
            .is_some_and(Value::is_object);
        if !valid_events {
            return plain(StatusCode::BAD_REQUEST, "Invalid events");
        }
        let truthy = |k: &str| claims.get(k).is_some_and(|v| !v.is_null() && v != &Value::Bool(false));
        if !truthy("sid") && !truthy("sub") {
            return plain(StatusCode::BAD_REQUEST, "Missing session information");
        }
        if truthy("nonce") {
            return plain(StatusCode::BAD_REQUEST, "Nonce must not be provided");
        }
        let jti = cache_param(&claims["jti"]);
        let digest: String = crate::routes::lti::crypto::md5_digest(jti.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
        let dup_key = format!("oidc_slo_jti_{digest}");
        let exat = cache_param(&claims["exp"]);
        if !matches!(redis.cmd(&["SET", &dup_key, "true", "NX", "EXAT", &exat]), Ok(super::redis_client::Resp::Simple(_))) {
            return plain(StatusCode::BAD_REQUEST, "Received duplicate logout token");
        }
        // `find_by(entity_id: aud, idp_entity_id: iss)`: a list is `IN (...)`
        let values = |v: &Value| -> Vec<String> {
            match v {
                Value::Array(a) => a.iter().filter(|x| !x.is_array() && !x.is_object()).map(cache_param).collect(),
                v => vec![cache_param(v)],
            }
        };
        let pool = ctx.app.db.default_pool();
        let mut ap = None;
        'find: for aud in values(&claims["aud"]) {
            for iss in values(&claims["iss"]) {
                ap = db::find_active_auth_provider_by_entity_and_issuer(pool, ctx.domain_root_account.id, "openid_connect", &aud, &iss)
                    .await
                    .map_err(crate::api::raised::db_err)?;
                if ap.is_some() {
                    break 'find;
                }
            }
        }
        let Some(ap) = ap else {
            return plain(StatusCode::NOT_FOUND, "Invalid audience/issuer pair");
        };
        let settings = provider_settings(&ap)?;
        let locale = crate::api::locale::infer(&ctx, crate::api::locale::Context::None).await?;
        let secret = match (&ap.auth_crypted_password, &ap.auth_password_salt) {
            (Some(c), Some(s)) => canvas_core::security::decrypt_password(c, s, "instructure_auth", &ctx.app.encryption_keys),
            _ => None,
        };
        let sig = super::oidc_login::validate_signature(&ctx, &ap, &locale, &settings, jwt_str, &jwt_header, secret.as_deref()).await?;
        match sig {
            Ok(None) => {}
            Ok(Some(e)) => return plain(StatusCode::BAD_REQUEST, &format!("Invalid signature: {e}")),
            Err(f) => return Err(f.raise()),
        }
        // `Pseudonym.expire_oidc_session`
        let sid = truthy("sid").then(|| cache_param(&claims["sid"]));
        let iss = cache_param(&claims["iss"]);
        let key = match &sid {
            Some(sid) => crate::session::oidc_session_key(&iss, "sid", sid),
            None => crate::session::oidc_session_key(&iss, "sub", &cache_param(claims.get("sub").unwrap_or(&Value::Null))),
        };
        if !matches!(redis.cmd(&["SET", &key, "true", "EX", "86400"]), Ok(super::redis_client::Resp::Simple(_))) {
            return plain(StatusCode::NOT_FOUND, "No session found");
        }
        plain(StatusCode::OK, "OK")
    })
    .await
}

use crate::session::cache_param;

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
