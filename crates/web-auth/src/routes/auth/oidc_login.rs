//! OAuth2 and OpenID Connect in `Login::OAuth2Controller#create` after
//! `validate_request`: `get_token` at the token endpoint (`OAuth2::Client`
//! 2.0, through Faraday), `process_token` (the ID token's claims, then
//! `userinfo` when the login attribute is missing), and `find_pseudonym`
//! with `successful_login`.

pub(super) mod profiles;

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
use crate::canvas_http::Protected;
use crate::routes::auth::session_cookie::{SessionHash, SessionVal};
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
    pub params: &'a crate::api::Params,
    /// `I18n.locale` for the flashes and messages.
    pub locale: String,
    /// The provider's debugging keys, when this login is the one an admin
    /// watches (`instance_debugging`).
    pub debug: Option<super::aac_debug::AacDebug>,
}

impl Callback<'_> {
    fn t(&self, default: &str, vars: &[(&str, &str)]) -> String {
        crate::i18n::t_inferred(&self.locale, default, vars)
    }

    fn debug_set(&mut self, key: &str, value: &str) {
        if let Some(d) = self.debug.as_mut() {
            d.set(key, value, true);
        }
    }
}

/// How the exchange ended short of a login.
pub(super) enum Failed {
    /// `rescue => e`: an ErrorReport and the "problem logging in" flash
    Raised(&'static str, String),
    /// `rescue Timeout::Error, Faraday::TimeoutError`
    Timeout(&'static str, String),
    /// `OAuthValidationError` and the unknown-user answers
    Unknown(String),
}

impl Failed {
    /// The raise, where nothing rescues it (Rails' 500).
    pub(super) fn raise(self) -> Fallback {
        match self {
            Failed::Raised(class, message) | Failed::Timeout(class, message) => Fallback::raised(class, message),
            Failed::Unknown(message) => Fallback::raised("OAuthValidationError", message),
        }
    }
}

/// One run of the `Canvas.timeout_protection` block.
enum Attempt {
    Done(axum::response::Response),
    Failed(Failed),
}

/// `x.to_i` on a settings value.
fn setting_to_i(v: Option<&Value>) -> Result<i64, Fallback> {
    match v {
        None | Some(Value::Null) => Ok(0),
        Some(Value::String(s)) => Ok(crate::api::paginate::ruby_to_i(s)),
        Some(Value::Number(n)) => Ok(n.as_i64().unwrap_or_else(|| n.as_f64().unwrap_or(0.0) as i64)),
        Some(other) => Err(Fallback::raised(
            "NoMethodError",
            format!("undefined method 'to_i' for {}", if other == &Value::Bool(true) { "true" } else { "an instance of Array" }),
        )),
    }
}

pub(super) async fn finish(mut cb: Callback<'_>, settings: &Value) -> Outcome {
    let ctx = cb.ctx;
    let pool = ctx.app.db.default_pool();
    let retries = setting_to_i(settings.get("oauth2_timeout_retries"))?;
    let service = format!("oauth:{}", cb.gid);
    let mut attempts = 0;
    // `Canvas.timeout_protection("oauth:<id>", creation_timeout_options)`
    // around `get_token` and `process_token`, retried on a timeout
    let (report, flash) = loop {
        let run = crate::canvas_http::protect(pool, &service, ctx.app.test_mode, ctx.clock, 10.0, attempt(&mut cb, settings)).await?;
        let timeout = match run {
            Protected::Ran(attempt) => match attempt? {
                Attempt::Done(res) => return Ok(res),
                Attempt::Failed(Failed::Unknown(msg)) => return unknown_user(&mut cb, &msg),
                Attempt::Failed(Failed::Raised(class, message)) => {
                    let name = cb.root.as_ref().and_then(|r| r.name.clone()).unwrap_or_default();
                    break (Some((class, message)), cb.t("There was a problem logging in at %{institution}", &[("institution", &name)]));
                }
                Attempt::Failed(Failed::Timeout(class, message)) => (class, message),
            },
            Protected::TimedOut => ("Timeout::Error", "execution expired".to_string()),
            // `Canvas::TimeoutCutoff`: no retry, no report
            Protected::Cutoff => break (None, cb.t("A timeout occurred contacting external authentication service", &[])),
        };
        if attempts < retries {
            attempts += 1;
            continue;
        }
        break (Some(timeout), cb.t("A timeout occurred contacting external authentication service", &[]));
    };
    if let Some((class, message)) = report {
        let s = |v: &str| Y::Str(v.into());
        let extra = vec![(s("type"), Y::Symbol("oauth_consumer".into())), (s("aac_id"), Y::Int(cb.gid.into()))];
        let base = crate::session_sync::global_base(pool).await.map_err(crate::api::raised::db_err)?;
        crate::api::error_report::capture(ctx, cb.parts, class, &message, extra, Some(base + cb.aac.account_id))
            .await
            .map_err(Fallback::after_write)?;
    }
    super::oidc::flash_redirect(ctx, std::mem::take(&mut cb.sess), cb.origin, &flash).map_err(Fallback::after_write)
}

/// `get_token`, then `process_token`.
async fn attempt(cb: &mut Callback<'_>, settings: &Value) -> Result<Attempt, Fallback> {
    match exchange(cb, settings).await? {
        Ok(found) => log_in(cb, found).await,
        Err(f) => Ok(Attempt::Failed(f)),
    }
}

/// The login the token named: its claims and `unique_id`.
struct Found {
    jwt_string: Option<String>,
    claims: Map<String, Value>,
    unique_id: Option<String>,
}

async fn exchange(cb: &mut Callback<'_>, settings: &Value) -> Result<Result<Found, Failed>, Fallback> {
    let aac = cb.aac;
    let ctx = cb.ctx;
    let secret = match (&aac.auth_crypted_password, &aac.auth_password_salt) {
        (Some(c), Some(s)) => canvas_core::security::decrypt_password(c, s, "instructure_auth", &ctx.app.encryption_keys),
        _ => None,
    };
    let client_id = aac.entity_id.clone();
    let token = match get_token(cb, settings, client_id.as_deref(), secret.as_deref()).await {
        Ok(t) => t,
        Err(f) => {
            // `@aac.debug_set(:get_token_response, e) if debugging`
            if let Failed::Raised(_, m) | Failed::Timeout(_, m) = &f {
                cb.debug_set("get_token_response", m);
            }
            return Ok(Err(f));
        }
    };
    let kind = aac.auth_type.as_deref().unwrap_or_default();
    let oidc = matches!(kind, "openid_connect" | "apple" | "google" | "microsoft");
    let jwt_string = token.params.get("id_token").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| token.access.clone());
    let result = if oidc {
        claims(cb, settings, &token, &jwt_string, client_id.as_deref(), secret.as_deref()).await?
    } else {
        profiles::attributes(cb, &token, settings).await
    };
    let claims = match result {
        Ok(c) => c,
        Err(f) => {
            match &f {
                Failed::Unknown(m) => cb.debug_set("validation_error", m),
                Failed::Raised(_, m) | Failed::Timeout(_, m) => cb.debug_set("claims_response", m),
            }
            return Ok(Err(f));
        }
    };
    let attr = profiles::attr(aac);
    // `find_pseudonym`: an array's first element, a hash's login attribute
    let mut v = claims.get(attr).cloned().unwrap_or(Value::Null);
    if let Value::Array(a) = &v {
        v = a.first().cloned().unwrap_or(Value::Null);
    }
    if let Value::Object(o) = &v {
        v = o.get(attr).cloned().unwrap_or(Value::Null);
    }
    let unique_id = match v {
        Value::Null => None,
        Value::String(s) => Some(s),
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => Some(crate::api::params::ruby_num_to_s(&n.to_string())),
        // `Pseudonym.normalize(array.to_s)`
        other => Some(ruby_inspect(&other)),
    };
    let jwt_string = (oidc && kind != "apple").then_some(jwt_string);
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
    let kind = cb.aac.auth_type.as_deref().unwrap_or_default();
    if kind == "apple" {
        // Apple's response_mode=form_post supplies the ID token directly.
        let access = cb.params.get("id_token").unwrap_or_default().to_string();
        return Ok(Token { access, params: Map::new() });
    }
    let url = profiles::token_url(cb.aac, settings);
    let Some(ep) = super::oidc::token_endpoint(Some(&url)) else {
        return Err(Failed::Raised("URI::InvalidURIError", "bad token URL".into()));
    };
    if let Some(message) = super::oidc::connect_failure(&ep).await {
        return Err(Failed::Raised("OAuth2::ConnectionError", message));
    }
    let route = if cb.parts.uri.path() == "/login/clever/callback" { "clever" } else { "oauth2" };
    let redirect_uri = format!("{}/login/{route}/callback", cb.origin);
    // `token_endpoint_auth_method`: unset is `client_secret_post`; a value
    // `client_options` doesn't name leaves oauth2's default, basic auth
    let post_auth = match kind {
        "openid_connect" => settings.get("token_endpoint_auth_method").and_then(Value::as_str).is_none_or(|s| s == "client_secret_post"),
        "linkedin" | "microsoft" => true,
        _ => false,
    };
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
    let res = if kind == "openid_connect" {
        canvas_http::send_with_headers("POST", &url, &headers, body.as_bytes(), Duration::from_secs(10)).await
    } else {
        canvas_http::service_request("POST", &url, &headers, body.as_bytes()).await
    }.map_err(|e| http_failure(e, &url))?;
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

/// `AuthenticationProvider::OpenIDConnect#claims`. `Err` is a raise the
/// controller answers itself (a validation or a request error); a Rust
/// error past the code is answered too (the code is spent).
async fn claims(
    cb: &mut Callback<'_>,
    settings: &Value,
    token: &Token,
    jwt_string: &str,
    client_id: Option<&str>,
    secret: Option<&str>,
) -> Result<Result<Map<String, Value>, Failed>, Fallback> {
    let now = cb.ctx.clock.now().timestamp();
    cb.debug_set("id_token", jwt_string);
    let (header, mut claims) = if jwt_string.trim().is_empty() {
        (Value::Object(Map::new()), Map::new())
    } else {
        // `Canvas::Security.decode_jwt(jwt_string, [:skip_verification])`
        let decoded = decode_jwt_unverified(jwt_string).and_then(|(h, body)| {
            let Value::Object(body) = body else { unreachable!("decode_jwt_unverified checks for an object") };
            verify_canvas_jwt_timestamps(&body, now, false).map(|_| (h, body))
        });
        match decoded {
            Ok(d) => d,
            Err(e) => return Ok(Err(Failed::Unknown(jwt_message(e)))),
        }
    };
    cb.debug_set("header", &header.to_string());
    cb.debug_set("claims", &Value::Object(claims.clone()).to_string());
    let missing: Vec<&str> = ["aud", "iss", "iat", "exp", "nonce"].into_iter().filter(|k| !claims.contains_key(*k)).collect();
    if !missing.is_empty() {
        let joined = missing.join(", ");
        let (form, default) = if missing.len() == 1 { ("one", "Missing claim %{claims}") } else { ("other", "Missing claims %{claims}") };
        let key = format!("{}.{form}", crate::i18n::inferred_key("Missing claims %{claims}").unwrap_or_default());
        return Ok(Err(Failed::Unknown(crate::i18n::t(&cb.locale, &key, default, &[("claims", &joined)]))));
    }
    let aud = &claims["aud"];
    let ok = match aud {
        // `Array(aud).include?(client_id)`
        Value::Array(a) => a.iter().any(|v| match v {
            Value::String(s) => Some(s.as_str()) == client_id,
            Value::Null => client_id.is_none(),
            _ => false,
        }),
        Value::Null => false,
        v => v.as_str().is_some_and(|s| Some(s) == client_id),
    };
    if !ok {
        return Ok(Err(Failed::Unknown(cb.t("Invalid JWT audience: %{audience}", &[("audience", &ruby_inspect(aud))]))));
    }
    let kind = cb.aac.auth_type.as_deref().unwrap_or_default();
    let iss = claims["iss"].as_str();
    let valid_issuer = match kind {
        "google" => matches!(iss, Some("accounts.google.com" | "https://accounts.google.com")),
        "apple" => iss == Some("https://appleid.apple.com"),
        "microsoft" => true, // tenant policy below
        _ => {
            let Some(issuer) = cb.aac.idp_entity_id.as_deref().filter(|i| !i.trim().is_empty()) else {
                return Ok(Err(Failed::Unknown(cb.t("No issuer configured for OpenID Connect provider", &[]))));
            };
            iss == Some(issuer)
        }
    };
    if !valid_issuer {
        let iss = match &claims["iss"] {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            Value::Number(n) => crate::api::params::ruby_num_to_s(&n.to_string()),
            v => ruby_inspect(v),
        };
        return Ok(Err(Failed::Unknown(cb.t("Invalid JWT issuer: %{issuer}", &[("issuer", &iss)]))));
    }
    if claims["nonce"].as_str() != Some(cb.nonce.as_str()) {
        return Ok(Err(Failed::Unknown(cb.t("Invalid nonce claim in ID Token", &[]))));
    }
    // Microsoft returns the token directly over verified TLS and may
    // use claims-mapping keys. Apple and Google have fixed key endpoints.
    if kind != "microsoft" {
        let mut verification = settings.clone();
        match kind {
            "google" => verification["jwks_uri"] = Value::String("https://www.googleapis.com/oauth2/v3/certs".into()),
            "apple" => verification["jwks_uri"] = Value::String("https://appleid.apple.com/auth/keys".into()),
            _ => {}
        }
        match validate_signature(cb.ctx, cb.aac, &cb.locale, &verification, jwt_string, &header, secret).await? {
            Ok(None) => {}
            Ok(Some(e)) => return Ok(Err(Failed::Unknown(cb.t("Invalid signature: %{signature_error}", &[("signature_error", &e)])))),
            Err(f) => return Ok(Err(f)),
        }
    }
    // `userinfo` when a requested claim (the login attribute or a
    // federated attribute's) is missing
    let attr = cb.aac.login_attribute.as_deref().filter(|a| !a.is_empty()).unwrap_or("sub");
    let mut requested = vec![Value::String(attr.to_string())];
    let federated = match super::oidc::federated_attributes(settings) {
        Ok(f) => f,
        Err(e) => return Ok(Err(Failed::Raised(e.class, e.message))),
    };
    for (_, a) in federated {
        requested.push(a.unwrap_or(Value::Null));
    }
    let wants_more = requested.iter().any(|c| c.as_str().is_none_or(|c| !claims.contains_key(c)));
    let userinfo = match kind {
        "google" => Some("https://www.googleapis.com/oauth2/v3/userinfo"),
        "openid_connect" => settings.get("userinfo_endpoint").and_then(Value::as_str).filter(|u| !u.trim().is_empty()),
        _ => None,
    };
    if let Some(url) = userinfo
        && wants_more
    {
        let auth = format!("Bearer {}", token.access);
        let response = if kind == "google" {
            canvas_http::service_request("GET", url, &[("Authorization", &auth)], &[]).await
        } else {
            canvas_http::send_with_headers("GET", url, &[("User-Agent", "Faraday v2.14.1"), ("Authorization", &auth)], b"", Duration::from_secs(10)).await
        };
        let res = match response {
            Ok(r) => r,
            Err(e) => return Ok(Err(http_failure(e, url))),
        };
        let text = String::from_utf8_lossy(&res.body).into_owned();
        if res.status >= 400 {
            let p = parsed(&res).ok().flatten();
            return Ok(Err(Failed::Raised("OAuth2::Error", oauth2_error(p.as_ref(), &text))));
        }
        let info = match parsed(&res) {
            Ok(i) => i,
            Err(f) => return Ok(Err(f)),
        };
        cb.debug_set("userinfo", &info.as_ref().map_or(Value::Null, |i| Value::Object(i.clone())).to_string());
        let Some(info) = info else {
            return Ok(Err(Failed::Raised("NoMethodError", "undefined method '[]' for nil".into())));
        };
        if info.get("sub") == claims.get("sub") {
            claims.extend(info);
        }
    }
    Ok(profiles::check_claims(cb, settings, &mut claims).map(|()| claims))
}

/// `validate_signature(id_token)`: `None` when the signature checks out,
/// else the error message; `Err` for what it raises.
pub(super) async fn validate_signature(
    ctx: &Ctx,
    aac: &AuthProviderRow,
    locale: &str,
    settings: &Value,
    jwt_string: &str,
    header: &Value,
    secret: Option<&str>,
) -> Result<Result<Option<String>, Failed>, Fallback> {
    use super::oidc_jwks::{Verified, parse_set, verify};
    let t = |s: &str| crate::i18n::t_inferred(locale, s, &[]);
    let alg = header.get("alg").and_then(Value::as_str);
    match alg {
        Some("none") => return Ok(Ok(Some(t("Token is not signed")))),
        Some("HS256" | "HS384" | "HS512") => {
            return Ok(Ok(match secret {
                Some(s) if verify_jwt_hmac(jwt_string, s).is_ok() => None,
                _ => Some("JSON::JWS::VerificationFailed".to_string()),
            }));
        }
        _ => {}
    }
    let jwks_uri = settings.get("jwks_uri").and_then(Value::as_str).filter(|u| !u.is_empty());
    let mut jwks = settings.get("jwks").and_then(Value::as_str).map(str::to_string);
    if jwks.is_none() && let Some(uri) = jwks_uri {
        // `jwks` downloads implicitly when validation hasn't run
        jwks = download_jwks(ctx, uri).await?;
    }
    let mut tries = 1;
    loop {
        let Some(text) = jwks.as_deref() else {
            return Ok(Ok(Some(t("No JWKS available to validate signature"))));
        };
        let Some(keys) = parse_set(text) else {
            return Ok(Err(Failed::Raised("JSON::ParserError", "unexpected token".into())));
        };
        match verify(jwt_string, header, &keys) {
            Verified::Ok => {
                // `save! if changed? && tries == 2`
                if tries == 2 && jwks.as_deref() != settings.get("jwks").and_then(Value::as_str) {
                    save_jwks(ctx, aac, settings, jwks.as_deref()).await?;
                }
                return Ok(Ok(None));
            }
            Verified::UnknownKey(m) => return Ok(Err(Failed::Raised("JSON::JWK::UnknownAlgorithm", m.into()))),
            Verified::Failed(m) => return Ok(Ok(Some(m))),
            Verified::KidNotFound if tries == 1 => {
                tries = 2;
                // `download_jwks(force: true)`: no URI clears the keys
                jwks = match jwks_uri {
                    Some(uri) => download_jwks(ctx, uri).await?.or(jwks),
                    None => None,
                };
            }
            Verified::KidNotFound => return Ok(Ok(Some("JSON::JWK::Set::KidNotFound".to_string()))),
        }
    }
}

/// `download_jwks`: `CanvasHttp.get(jwks_uri)` inside
/// `timeout_protection("oidc_jwks_fetch")`. `None` when the request
/// failed (the error goes to the model's `errors`) or timed out.
async fn download_jwks(ctx: &Ctx, uri: &str) -> Result<Option<String>, Fallback> {
    let pool = ctx.app.db.default_pool();
    let fetch = async {
        if matches!(uri, "https://www.googleapis.com/oauth2/v3/certs" | "https://appleid.apple.com/auth/keys") {
            canvas_http::service_request("GET", uri, &[], &[]).await
        } else {
            canvas_http::request_checked("GET", uri, &[], &[], ctx.app.test_mode).await
        }
    };
    let fetched = crate::canvas_http::timeout_protection(pool, "oidc_jwks_fetch", ctx.app.test_mode, ctx.clock, fetch)
        .await
        .map_err(Fallback::after_write)?;
    Ok(match fetched {
        Some(Ok(res)) if (200..300).contains(&res.status) => Some(String::from_utf8_lossy(&res.body).into_owned()),
        _ => None,
    })
}

/// The provider's `save!` with the keys a forced download replaced.
async fn save_jwks(ctx: &Ctx, aac: &AuthProviderRow, settings: &Value, jwks: Option<&str>) -> Result<(), Fallback> {
    let mut settings = settings.clone();
    if let Value::Object(o) = &mut settings {
        o.insert("jwks".into(), jwks.map_or(Value::Null, |j| Value::String(j.to_string())));
    }
    let now = ctx.clock.now().naive_utc();
    db::update_auth_provider_settings(ctx.app.db.default_pool(), aac.id, &settings.to_string(), now)
        .await
        .map_err(Fallback::after_write)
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
fn unknown_user<'a>(mut cb: impl std::ops::DerefMut<Target = Callback<'a>>, message: &str) -> Outcome {
    let sess = std::mem::take(&mut cb.sess);
    unknown_user_url(cb.ctx, sess, cb.origin, cb.root.as_ref(), message)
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
async fn log_in(cb: &mut Callback<'_>, found: Found) -> Result<Attempt, Fallback> {
    let ctx = cb.ctx;
    let pool = ctx.app.db.default_pool();
    let Some(unique_id) = found.unique_id.clone() else {
        let msg = cb.t(
            "Authentication with %{provider} was successful, but no unique ID for logging in to Canvas was provided.",
            &[("provider", super::login_pages::auth_type_display_name(cb.aac.auth_type.as_deref().unwrap_or_default()))],
        );
        return unknown_user(cb, &msg).map(Attempt::Done);
    };
    let settings = super::oidc::provider_settings(cb.aac).map_err(Fallback::after_write)?;
    // `for_auth_configuration`, then the provider's attributes on what it
    // found, or a JIT-provisioned login
    let mut ps = match super::crypto::normalize_unique_id(&unique_id) {
        Ok(n) => canvas_db::auth_login_rows::provider_pseudonym(pool, cb.aac.account_id, cb.aac.id, false, &n)
            .await
            .map_err(Fallback::after_write)?,
        Err(_) => None,
    };
    let applied = match &ps {
        Some(p) => super::federated::apply(ctx, &settings, false, p, &found.claims).await?.map(|()| None),
        None if cb.aac.jit_provisioning => {
            super::federated::provision(ctx, cb.parts, cb.aac, &settings, false, &unique_id, &found.claims).await?.map(Some)
        }
        None => Ok(None),
    };
    match applied {
        Ok(Some(p)) => ps = Some(p),
        Ok(None) => {}
        Err(e) => return Ok(Attempt::Failed(Failed::Raised(e.class, e.message))),
    }
    let user = match &ps {
        Some(p) => db::find_user(pool, p.user_id).await.map_err(Fallback::after_write)?.filter(|u| u.workflow_state != "deleted"),
        None => None,
    };
    let (Some(ps), Some(user)) = (ps, user) else {
        let msg = cb.t("Canvas doesn't have an account for user: %{user}", &[("user", &unique_id)]);
        return unknown_user(cb, &msg).map(Attempt::Done);
    };
    start_session(ctx, cb.parts, &mut cb.sess, ps.clone(), &user).await?;
    cb.sess.set_i64("login_aac", cb.gid);
    // `persist_to_session`
    if let Some(jwt) = &found.jwt_string {
        cb.sess.set_str("oidc_id_token", jwt);
        for k in ["iss", "sub"] {
            let v = json_session_val(found.claims.get(k).unwrap_or(&Value::Null));
            cb.sess.set(&format!("oidc_id_token_{k}"), v);
        }
        match found.claims.get("sid") {
            None | Some(Value::Null) | Some(Value::Bool(false)) => {}
            Some(v) => {
                let v = json_session_val(v);
                cb.sess.set("oidc_id_token_sid", v);
            }
        }
        let base = crate::session_sync::global_base(pool).await.map_err(Fallback::after_write)?;
        let redirect = match found.claims.get(POST_LOGIN_REDIRECT_CLAIM) {
            Some(Value::String(s)) => Some(s.as_str()),
            _ => None,
        };
        super::oidc::set_return_to(ctx, cb.parts, &mut cb.sess, Some((base + ps.id, base + user.id)), redirect)
            .await
            .map_err(Fallback::after_write)?;
    }
    super::login_success::successful_login(super::login_success::Success {
        ctx,
        parts: cb.parts,
        origin: cb.origin,
        is_json: false,
        sess: std::mem::take(&mut cb.sess),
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
    .map(Attempt::Done)
}

/// A claim as the session's Marshal stores it.
fn json_session_val(v: &Value) -> SessionVal {
    match v {
        Value::Null => SessionVal::Nil,
        Value::Bool(b) => SessionVal::Bool(*b),
        Value::String(s) => SessionVal::str_utf8(s),
        Value::Number(n) => match n.as_i64() {
            Some(i) => SessionVal::Int(i),
            None => SessionVal::Float(n.as_f64().expect("JSON number")),
        },
        Value::Array(a) => SessionVal::Array(a.iter().map(json_session_val).collect()),
        Value::Object(o) => SessionVal::Hash(
            o.iter().map(|(k, v)| (SessionVal::str_utf8(k), json_session_val(v))).collect(),
            None,
        ),
    }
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
        .then(|| crate::time_parse::login_asserted_zone(account.as_ref().and_then(|a| a.default_time_zone.as_deref())));
    db::register_user_and_set_tz(pool, user.id, new_ws, new_tz.as_deref(), now).await.map_err(Fallback::after_write)?;
    let peer = parts.extensions.get::<axum::extract::ConnectInfo<std::net::SocketAddr>>().map(|c| c.0.ip());
    let remote_ip = crate::remote_ip::remote_ip(&parts.headers, peer).map(|ip| ip.to_string());
    db::record_pseudonym_successful_login(pool, &ps, remote_ip.as_deref(), new_persistence.as_deref(), None, now)
        .await
        .map_err(Fallback::after_write)?;
    sess.set_str("pseudonym_credentials", &ps.persistence_token);
    sess.set_i64("pseudonym_credentials_id", ps.id);
    Ok(())
}
