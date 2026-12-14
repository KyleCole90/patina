//! The OpenID Connect half of `Login::OAuth2Controller#create` after
//! `validate_request`: `get_token` at the token endpoint (`OAuth2::Client`
//! 2.0, through Faraday), `process_token` (the ID token's claims, then
//! `userinfo` when the login attribute is missing), and `find_pseudonym`
//! with `successful_login`.

use std::time::Duration;

use axum::http::request::Parts;
use base64::Engine as _;
use canvas_core::yaml::Value as Y;
use canvas_db::auth_rows::{self as db, AuthAccountRow, AuthProviderRow};
use serde_json::{Map, Value};

use crate::api::Fallback;
use crate::canvas_http::{self, HttpError, HttpFullResponse};
use crate::ctx::Ctx;
use crate::routes::auth::Outcome;
use crate::routes::auth::session_cookie::SessionHash;
use crate::routes::lti::crypto::{JwtError, decode_jwt_unverified, verify_canvas_jwt_timestamps, verify_jwt_hmac};
use crate::routes::lti::schema::ruby_inspect;

const POST_LOGIN_REDIRECT_CLAIM: &str = "https://instructure.com/claims/post_login_redirect";

/// What the callback knows once `validate_request` passed.
pub(super) struct Callback<'a> {
    pub ctx: &'a Ctx,
    pub parts: &'a Parts,
    pub origin: &'a str,
    pub sess: SessionHash,
    pub aac: &'a AuthProviderRow,
    pub gid: i64,
    pub nonce: String,
    pub root: Option<AuthAccountRow>,
    pub code: String,
}

/// How the exchange ended short of a login.
enum Failed {
    /// `rescue => e`: an ErrorReport and the "problem logging in" flash
    Raised(&'static str, String),
    /// `rescue Timeout::Error, Faraday::TimeoutError`
    Timeout(&'static str, String),
    /// `OAuthValidationError` and the unknown-user answers
    Unknown(String),
}

/// A token request this port can't send, checked before the code is spent.
pub(super) fn unported_exchange(settings: &Value) -> Option<Fallback> {
    if settings.get("token_endpoint_auth_method").is_some_and(|m| !m.is_null() && !matches!(m.as_str(), Some("client_secret_basic" | "client_secret_post"))) {
        return Some(Fallback("oidc token_endpoint_auth_method"));
    }
    None
}

/// What a successful exchange would need that this port lacks
/// (provisioning, federated attributes, a JWKS to check an RSA
/// signature). Checked before the code is spent, but none of it matters
/// when the exchange fails to connect.
pub(super) fn unported_after_exchange(aac: &AuthProviderRow, settings: &Value) -> Option<Fallback> {
    if aac.jit_provisioning {
        return Some(Fallback("oidc jit provisioning"));
    }
    if settings.get("federated_attributes").is_some_and(|f| f.as_object().is_none_or(|o| !o.is_empty())) {
        return Some(Fallback("oidc federated attributes"));
    }
    let present = |k: &str| settings.get(k).is_some_and(|v| !v.is_null() && v.as_str() != Some(""));
    if present("jwks") || present("jwks_uri") {
        return Some(Fallback("oidc jwks"));
    }
    None
}

pub(super) async fn finish(cb: Callback<'_>, settings: &Value) -> Outcome {
    let ctx = cb.ctx;
    let pool = ctx.app.db.default_pool();
    let name = cb.root.as_ref().and_then(|r| r.name.clone()).unwrap_or_default();
    let failed = match exchange(&cb, settings).await? {
        Ok(found) => return log_in(cb, found).await,
        Err(f) => f,
    };
    let (class, message, flash) = match failed {
        Failed::Unknown(msg) => return unknown_user(cb, &msg),
        Failed::Raised(class, message) => (class, message, format!("There was a problem logging in at {name}")),
        Failed::Timeout(class, message) => (class, message, "A timeout occurred contacting external authentication service".to_string()),
    };
    let s = |v: &str| Y::Str(v.into());
    let extra = vec![(s("type"), Y::Symbol("oauth_consumer".into())), (s("aac_id"), Y::Int(cb.gid.into()))];
    let base = crate::session_sync::global_base(pool).await.map_err(crate::api::raised::db_err)?;
    crate::api::error_report::capture(ctx, cb.parts, class, &message, extra, Some(base + cb.aac.account_id))
        .await
        .map_err(Fallback::after_write)?;
    super::oidc::flash_redirect(ctx, cb.sess, cb.origin, &flash).map_err(Fallback::after_write)
}

/// The login the token named: its claims and `unique_id`.
struct Found {
    jwt_string: String,
    claims: Map<String, Value>,
    unique_id: Option<String>,
}

async fn exchange(cb: &Callback<'_>, settings: &Value) -> Result<Result<Found, Failed>, Fallback> {
    let aac = cb.aac;
    let ctx = cb.ctx;
    let secret = match (&aac.auth_crypted_password, &aac.auth_password_salt) {
        (Some(c), Some(s)) => canvas_core::security::decrypt_password(c, s, "instructure_auth", &ctx.app.encryption_keys),
        _ => None,
    };
    let client_id = aac.entity_id.clone();
    let token = match get_token(cb, settings, client_id.as_deref(), secret.as_deref()).await {
        Ok(t) => t,
        Err(f) => return Ok(Err(f)),
    };
    // `unverified_id_token`
    let jwt_string = token.params.get("id_token").and_then(Value::as_str).map(str::to_string).unwrap_or(token.access.clone());
    let claims = match claims(cb, settings, &token, &jwt_string, client_id.as_deref(), secret.as_deref()).await {
        Ok(c) => c,
        Err(f) => return Ok(Err(f)),
    };
    let attr = aac.login_attribute.as_deref().filter(|a| !a.is_empty()).unwrap_or("sub");
    let unique_id = match claims.get(attr) {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        Some(_) => return Err(Fallback::after_write(Fallback("oidc unique_id shape"))),
    };
    Ok(Ok(Found { jwt_string, claims, unique_id }))
}

/// `OAuth2::AccessToken`: the token and the response's other keys.
struct Token {
    access: String,
    params: Map<String, Value>,
}

/// `OAuth2::Error#message`: `"code: description"` over the body.
fn oauth2_error(parsed: Option<&Map<String, Value>>, body: &str) -> String {
    let code = parsed.and_then(|p| p.get("error")).filter(|v| !v.is_null());
    let desc = parsed.and_then(|p| p.get("error_description")).filter(|v| !v.is_null());
    let text = |v: &Value| v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string());
    let mut lines = Vec::new();
    if code.is_some() || desc.is_some() {
        let mut d = String::new();
        if let Some(c) = code {
            d.push_str(&format!("{}: ", text(c)));
        }
        if let Some(v) = desc {
            d.push_str(&text(v));
        }
        lines.push(d);
    }
    lines.push(body.to_string());
    lines.join("\n")
}

/// `OAuth2::Response#parsed` for the content types a token endpoint sends,
/// with `SnakyHash` keys. `Err` for a body Rails' parser raises on.
fn parsed(res: &HttpFullResponse) -> Result<Option<Map<String, Value>>, Failed> {
    let ct = res.header("content-type").unwrap_or("").split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let json = matches!(
        ct.as_str(),
        "application/json" | "text/javascript" | "application/hal+json" | "application/vnd.collection+json" | "application/vnd.api+json" | "application/problem+json"
    );
    if json {
        if res.body.is_empty() {
            return Ok(None);
        }
        return match serde_json::from_slice::<Value>(&res.body) {
            Ok(Value::Object(o)) => Ok(Some(snaky(o))),
            Ok(_) => Ok(None),
            Err(_) => Err(Failed::Raised("JSON::ParserError", "unexpected token".into())),
        };
    }
    if ct == "application/x-www-form-urlencoded" {
        // `Rack::Utils.parse_query`: a bare key is nil
        let mut out = Map::new();
        for part in res.body.split(|b| *b == b'&').filter(|p| !p.is_empty()) {
            let (k, v) = match part.iter().position(|b| *b == b'=') {
                Some(i) => (&part[..i], Some(&part[i + 1..])),
                None => (part, None),
            };
            let dec = |b: &[u8]| form_urlencoded::parse(&[b"x=", b].concat()).next().map(|(_, v)| v.into_owned()).unwrap_or_default();
            out.insert(dec(k), v.map_or(Value::Null, |v| Value::String(dec(v))));
        }
        return Ok(Some(snaky(out)));
    }
    Ok(None)
}

/// `Hashie::Mash#inspect` for a `SnakyHash::StringKeyed`: sorted keys, and
/// nested hashes are mashes too.
fn mash_inspect(v: &Value) -> String {
    match v {
        Value::Object(o) => {
            let mut keys: Vec<&String> = o.keys().collect();
            keys.sort();
            let mut out = String::from("#<SnakyHash::StringKeyed");
            for k in keys {
                out.push_str(&format!(" {k}={}", mash_inspect(&o[k])));
            }
            out.push('>');
            out
        }
        Value::Array(a) => format!("[{}]", a.iter().map(mash_inspect).collect::<Vec<_>>().join(", ")),
        v => ruby_inspect(v),
    }
}

/// `SnakyHash::StringKeyed`: camelCase keys become snake_case.
fn snaky(o: Map<String, Value>) -> Map<String, Value> {
    o.into_iter()
        .map(|(k, v)| {
            let mut s = String::new();
            for (i, c) in k.chars().enumerate() {
                if c.is_ascii_uppercase() {
                    if i > 0 {
                        s.push('_');
                    }
                    s.push(c.to_ascii_lowercase());
                } else {
                    s.push(c);
                }
            }
            (s, v)
        })
        .collect()
}

fn http_failure(e: HttpError, url: &str) -> Failed {
    match e {
        HttpError::OpenTimeout | HttpError::ReadTimeout => Failed::Timeout("OAuth2::TimeoutError", "execution expired".into()),
        _ => Failed::Raised("OAuth2::ConnectionError", format!("{url}: connection failed")),
    }
}

/// `client.auth_code.get_token(code, redirect_uri:)`.
async fn get_token(cb: &Callback<'_>, settings: &Value, client_id: Option<&str>, secret: Option<&str>) -> Result<Token, Failed> {
    let Some(ep) = super::oidc::token_endpoint(cb.aac.auth_base.as_deref()) else {
        return Err(Failed::Raised("URI::InvalidURIError", "bad token URL".into()));
    };
    if let Some(message) = super::oidc::connect_failure(&ep).await {
        return Err(Failed::Raised("OAuth2::ConnectionError", message));
    }
    let url = cb.aac.auth_base.clone().unwrap_or_default();
    let redirect_uri = format!("{}/login/oauth2/callback", cb.origin);
    // `token_endpoint_auth_method`: unset is `client_secret_post`
    let post_auth = settings.get("token_endpoint_auth_method").and_then(Value::as_str) != Some("client_secret_basic");
    let mut form: Vec<(&str, &str)> = Vec::new();
    if post_auth {
        if let Some(id) = client_id {
            form.push(("client_id", id));
        }
        if let Some(s) = secret {
            form.push(("client_secret", s));
        }
    }
    form.push(("code", &cb.code));
    form.push(("grant_type", "authorization_code"));
    form.push(("redirect_uri", &redirect_uri));
    // Faraday's `NestedParamsEncoder` sorts the keys
    form.sort_by(|a, b| a.0.cmp(b.0));
    let body: String = form_urlencoded::Serializer::new(String::new()).extend_pairs(form).finish();
    let basic = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", client_id.unwrap_or(""), secret.unwrap_or("")))
    );
    let mut headers = vec![("User-Agent", "Faraday v2.14.1"), ("Content-Type", "application/x-www-form-urlencoded")];
    if !post_auth {
        headers.push(("Authorization", basic.as_str()));
    }
    let res = canvas_http::send_with_headers("POST", &url, &headers, body.as_bytes(), Duration::from_secs(10))
        .await
        .map_err(|e| http_failure(e, &url))?;
    let text = String::from_utf8_lossy(&res.body).into_owned();
    if matches!(res.status, 301 | 302 | 303 | 307) || res.status >= 400 || res.status < 200 {
        let p = parsed(&res).ok().flatten();
        return Err(Failed::Raised("OAuth2::Error", oauth2_error(p.as_ref(), &text)));
    }
    let Some(mut p) = parsed(&res)?.filter(|p| !p.is_empty()) else {
        return Err(Failed::Raised("OAuth2::Error", oauth2_error(None, &text)));
    };
    // `AccessToken.from_hash`: the first token key present
    let key = ["access_token", "id_token", "token"].into_iter().find(|k| p.contains_key(*k));
    let access = key.and_then(|k| p.remove(k)).map(|v| v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())).unwrap_or_default();
    let refresh = p.get("refresh_token").and_then(Value::as_str).unwrap_or("");
    if access.is_empty() && refresh.is_empty() {
        // `OAuth2::Error.new({error:, error_description:})`: the hash's inspect,
        // the options a `SnakyHash` without the token keys
        let mut opts = p.clone();
        for k in ["refresh_token", "expires_in", "expires_at", "expires_latency"] {
            opts.remove(k);
        }
        let desc = crate::api::raised::ruby_inspect_str(&format!("Options are: {}", mash_inspect(&Value::Object(opts))));
        return Err(Failed::Raised("OAuth2::Error", format!("{{error: \"OAuth2::AccessToken has no token\", error_description: {desc}}}")));
    }
    Ok(Token { access, params: p })
}

/// `AuthenticationProvider::OpenIDConnect#claims`.
async fn claims(
    cb: &Callback<'_>,
    settings: &Value,
    token: &Token,
    jwt_string: &str,
    client_id: Option<&str>,
    secret: Option<&str>,
) -> Result<Map<String, Value>, Failed> {
    let now = cb.ctx.clock.now().timestamp();
    let (header, mut claims) = if jwt_string.trim().is_empty() {
        (Value::Null, Map::new())
    } else {
        // `Canvas::Security.decode_jwt(jwt_string, [:skip_verification])`
        let (header, body) = decode_jwt_unverified(jwt_string).map_err(|e| Failed::Unknown(jwt_message(e)))?;
        let Value::Object(body) = body else { unreachable!("decode_jwt_unverified checks for an object") };
        verify_canvas_jwt_timestamps(&body, now, false).map_err(|e| Failed::Unknown(jwt_message(e)))?;
        (header, body)
    };
    let missing: Vec<&str> = ["aud", "iss", "iat", "exp", "nonce"].into_iter().filter(|k| !claims.contains_key(*k)).collect();
    if !missing.is_empty() {
        let word = if missing.len() == 1 { "claim" } else { "claims" };
        return Err(Failed::Unknown(format!("Missing {word} {}", missing.join(", "))));
    }
    let aud = &claims["aud"];
    let ok = match aud {
        Value::Array(a) => a.iter().any(|v| v.as_str().is_some_and(|s| Some(s) == client_id)),
        Value::Null => false,
        v => v.as_str().is_some_and(|s| Some(s) == client_id),
    };
    if !ok {
        return Err(Failed::Unknown(format!("Invalid JWT audience: {}", ruby_inspect(aud))));
    }
    let issuer = cb.aac.idp_entity_id.as_deref().filter(|i| !i.trim().is_empty());
    let Some(issuer) = issuer else {
        return Err(Failed::Unknown("No issuer configured for OpenID Connect provider".into()));
    };
    if claims["iss"].as_str() != Some(issuer) {
        let iss = match &claims["iss"] {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            v => v.to_string(),
        };
        return Err(Failed::Unknown(format!("Invalid JWT issuer: {iss}")));
    }
    if claims["nonce"].as_str() != Some(cb.nonce.as_str()) {
        return Err(Failed::Unknown("Invalid nonce claim in ID Token".into()));
    }
    // `validate_signature`
    let alg = header.get("alg").and_then(Value::as_str);
    let signature_error = match alg {
        Some("none") => Some("Token is not signed".to_string()),
        Some("HS256" | "HS384" | "HS512") => match secret {
            Some(s) if verify_jwt_hmac(jwt_string, s).is_ok() => None,
            _ => Some("JSON::JWS::VerificationFailed".to_string()),
        },
        _ => Some("No JWKS available to validate signature".to_string()),
    };
    if let Some(e) = signature_error {
        return Err(Failed::Unknown(format!("Invalid signature: {e}")));
    }
    // `userinfo` when a requested claim (the login attribute) is missing
    let attr = cb.aac.login_attribute.as_deref().filter(|a| !a.is_empty()).unwrap_or("sub");
    let userinfo = settings.get("userinfo_endpoint").and_then(Value::as_str).filter(|u| !u.trim().is_empty());
    if let Some(url) = userinfo
        && !claims.contains_key(attr)
    {
        let auth = format!("Bearer {}", token.access);
        let res = canvas_http::send_with_headers("GET", url, &[("User-Agent", "Faraday v2.14.1"), ("Authorization", &auth)], b"", Duration::from_secs(10))
            .await
            .map_err(|e| http_failure(e, url))?;
        let text = String::from_utf8_lossy(&res.body).into_owned();
        if res.status >= 400 {
            let p = parsed(&res).ok().flatten();
            return Err(Failed::Raised("OAuth2::Error", oauth2_error(p.as_ref(), &text)));
        }
        let info = parsed(&res)?;
        let Some(info) = info else {
            return Err(Failed::Raised("NoMethodError", "undefined method '[]' for nil".into()));
        };
        if info.get("sub") == claims.get("sub") {
            claims.extend(info);
        }
    }
    Ok(claims)
}

/// `CanvasSecurity::InvalidToken`/`TokenExpired`'s message for an ID token.
fn jwt_message(e: JwtError) -> String {
    match e {
        JwtError::InvalidFormat => "Invalid JWT Format. JWT should include 3 or 5 segments.".into(),
        JwtError::TokenExpired => "CanvasSecurity::TokenExpired".into(),
        _ => "CanvasSecurity::InvalidToken".into(),
    }
}

/// `redirect_to_unknown_user_url(message)`.
fn unknown_user(cb: Callback<'_>, message: &str) -> Outcome {
    unknown_user_url(cb.ctx, cb.sess, cb.origin, cb.root.as_ref(), message)
}

/// `redirect_to_unknown_user_url(message)`: the root's `unknown_user_url`
/// with the message, else the `delegated_message` flash and `/login`.
pub(super) fn unknown_user_url(ctx: &Ctx, mut sess: SessionHash, origin: &str, root: Option<&AuthAccountRow>, message: &str) -> Outcome {
    let url = root.and_then(|r| crate::routes::auth::account_setting_str(r.settings.as_deref(), "unknown_user_url")).filter(|u| !u.trim().is_empty());
    let Some(url) = url else {
        return super::oidc::flash_redirect(ctx, sess, origin, message).map_err(Fallback::after_write);
    };
    let sep = if url.contains('?') { "&" } else { "?" };
    let target = format!("{url}{sep}message={}", uri_escape(message));
    let key = &ctx.app.cookie_key;
    super::oidc::rails_redirect(ctx, &target, sess.to_set_cookie(key, ctx.clock.now().timestamp())).map_err(Fallback::after_write)
}

/// `URI::DEFAULT_PARSER.escape`: RFC 2396 unsafe characters.
fn uri_escape(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'();/?:@&=+$,[]".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `find_pseudonym(unique_id, provider_attributes, token)`.
async fn log_in(mut cb: Callback<'_>, found: Found) -> Outcome {
    let ctx = cb.ctx;
    let pool = ctx.app.db.default_pool();
    let Some(unique_id) = found.unique_id.clone() else {
        return unknown_user(
            cb,
            "Authentication with OpenID Connect was successful, but no unique ID for logging in to Canvas was provided.",
        );
    };
    let Some((ps, user)) = find_login(pool, cb.aac.account_id, cb.aac.id, false, &unique_id).await? else {
        return unknown_user(cb, &format!("Canvas doesn't have an account for user: {unique_id}"));
    };
    start_session(ctx, cb.parts, &mut cb.sess, ps.clone(), &user).await?;
    cb.sess.set_i64("login_aac", cb.gid);
    // `persist_to_session`
    cb.sess.set_str("oidc_id_token", &found.jwt_string);
    let claim_str = |k: &str| match found.claims.get(k) {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    };
    for k in ["iss", "sub"] {
        match found.claims.get(k) {
            Some(Value::String(s)) => cb.sess.set_str(&format!("oidc_id_token_{k}"), s),
            None | Some(Value::Null) => cb.sess.set(&format!("oidc_id_token_{k}"), super::session_cookie::SessionVal::Nil),
            Some(_) => return Err(Fallback::after_write(Fallback("oidc claim shape"))),
        }
    }
    match found.claims.get("sid") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => {}
        Some(Value::String(s)) => cb.sess.set_str("oidc_id_token_sid", s),
        Some(_) => return Err(Fallback::after_write(Fallback("oidc sid shape"))),
    }
    if found.claims.get(POST_LOGIN_REDIRECT_CLAIM).is_some_and(|v| !v.is_string() && !v.is_null()) {
        return Err(Fallback::after_write(Fallback("oidc post_login_redirect shape")));
    }
    let (scheme, host) = super::oidc::host_with_port(cb.parts);
    let default_host = crate::routes::modules::default_host(ctx);
    if super::oidc::set_return_to_from_provider(&mut cb.sess, &scheme, &host, default_host.as_deref(), claim_str(POST_LOGIN_REDIRECT_CLAIM).as_deref()).is_none() {
        return Err(Fallback::after_write(Fallback("oidc post_login_redirect to another domain")));
    }
    super::login_success::successful_login(super::login_success::Success {
        ctx,
        parts: cb.parts,
        origin: cb.origin,
        is_json: false,
        sess: cb.sess,
        user: &user,
        pseudonym_id: ps.id,
        pseudonym_account_id: ps.account_id,
        login_aac_id: cb.aac.id,
        root_row: cb.root.as_ref(),
        otp_passed: false,
        cookies: Vec::new(),
        json_pseudonym: Value::Null,
    })
    .await
}

/// `scope.pseudonyms.for_auth_configuration(unique_id, aac)` and
/// `login_assertions_for_user`'s user (`None` when deleted). `unattached`
/// for a provider whose filter is `[nil, self]`.
pub(super) async fn find_login(
    pool: &canvas_db::PgPool,
    account_id: i64,
    aac_id: i64,
    unattached: bool,
    unique_id: &str,
) -> Result<Option<(db::AuthPseudonymRow, db::AuthUserRow)>, Fallback> {
    let Ok(normalized) = super::crypto::normalize_unique_id(unique_id) else {
        return Ok(None);
    };
    let ps = canvas_db::auth_login_rows::provider_pseudonym(pool, account_id, aac_id, unattached, &normalized)
        .await
        .map_err(Fallback::after_write)?;
    let Some(ps) = ps else { return Ok(None) };
    let user = db::find_user(pool, ps.user_id).await.map_err(Fallback::after_write)?.filter(|u| u.workflow_state != "deleted");
    Ok(user.map(|u| (ps, u)))
}

/// `login_assertions_for_user` (a persistence token, the user registered
/// with a time zone), then `PseudonymSession.create!` and its session keys.
pub(super) async fn start_session(
    ctx: &Ctx,
    parts: &Parts,
    sess: &mut SessionHash,
    mut ps: db::AuthPseudonymRow,
    user: &db::AuthUserRow,
) -> Result<(), Fallback> {
    let pool = ctx.app.db.default_pool();
    let now = ctx.clock.now().naive_utc();
    let new_persistence = ps.persistence_token.is_empty().then(|| super::crypto::canvas_slug(Some("pseudo"), 15));
    if let Some(t) = &new_persistence {
        ps.persistence_token = t.clone();
    }
    let account = db::find_account(pool, ps.account_id).await.map_err(Fallback::after_write)?;
    let new_ws = (user.workflow_state != "registered").then_some("registered");
    let new_tz = user
        .time_zone
        .is_none()
        .then(|| account.as_ref().and_then(|a| a.default_time_zone.as_deref()).unwrap_or("UTC"));
    db::register_user_and_set_tz(pool, user.id, new_ws, new_tz, now).await.map_err(Fallback::after_write)?;
    let peer = parts.extensions.get::<axum::extract::ConnectInfo<std::net::SocketAddr>>().map(|c| c.0.ip());
    let remote_ip = crate::remote_ip::remote_ip(&parts.headers, peer).map(|ip| ip.to_string());
    db::record_pseudonym_successful_login(pool, &ps, remote_ip.as_deref(), new_persistence.as_deref(), None, now)
        .await
        .map_err(Fallback::after_write)?;
    sess.set_str("pseudonym_credentials", &ps.persistence_token);
    sess.set_i64("pseudonym_credentials_id", ps.id);
    Ok(())
}
