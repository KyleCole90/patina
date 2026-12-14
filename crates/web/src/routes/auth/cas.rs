//! `GET /login/cas` (`Login::CasController#new`, and `#create` when CAS
//! sends the browser back with a `ticket`).
//!
//! Without a ticket: the redirect to the CAS server's login page.
//! With a ticket: `CASClient::Client#validate_service_ticket` opens a
//! connection to `<auth_base>/proxyValidate`. The port makes the same
//! connection. When it fails (refused, unreachable, no such host), Rails'
//! `rescue => e` answers: the `delegated_message` flash and a redirect to
//! `/login`. When the CAS server answers the connection, the request goes to
//! Rails before anything is sent, so the single-use ticket is still unused.

use std::time::Duration;

use axum::extract::{Path, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};

use crate::AppState;
use crate::api::{Fallback, Params};
use crate::ctx::Ctx;
use crate::redirect;
use crate::routes::auth::Outcome;
use crate::routes::auth::redis_client::RedisClient;
use crate::routes::auth::session_cookie::{SessionHash, SessionVal, marshal_hash};
use canvas_db::auth_rows as db;

/// `CGI.escape`: unreserved `[a-zA-Z0-9_.\-~]` stay, a space is `+`.
fn cgi_escape(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// `CGI.unescape`: `+` is a space, `%XX` a byte.
fn cgi_unescape(s: &str) -> String {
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
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether `URI.parse` (RFC 3986) accepts `url`; it raises
/// `URI::InvalidURIError` otherwise.
pub(crate) fn ruby_uri_ok(url: &str) -> bool {
    let b = url.as_bytes();
    url.matches('#').count() <= 1
        && b.iter().enumerate().all(|(i, &c)| match c {
            b'%' => b.get(i + 1).is_some_and(u8::is_ascii_hexdigit) && b.get(i + 2).is_some_and(u8::is_ascii_hexdigit),
            0x21..=0x7e => !b"\"<>\\^`{|}".contains(&c),
            _ => false,
        })
}

/// `AuthenticationProvider::CAS#user_logout_redirect`: rubycas-client's
/// `logout_url(nil, service, service)` on `"#{auth_base}/logout"`, the
/// base's own query (`CGI.parse`) kept ahead of `url` and `service`.
pub(super) fn logout_url(auth_base: Option<&str>, service: &str) -> Result<String, Fallback> {
    let Some(base) = auth_base else {
        return Err(Fallback::raised("NoMethodError", "undefined method '+' for nil".into()));
    };
    // `cas_base_url.gsub(/\/$/, "")`
    let url = format!("{}/logout", base.strip_suffix('/').unwrap_or(base));
    if !ruby_uri_ok(&url) {
        return Err(Fallback::raised("URI::InvalidURIError", format!("bad URI (is not URI?): {url:?}")));
    }
    let (before_frag, frag) = match url.split_once('#') {
        Some((a, f)) => (a, Some(f)),
        None => (url.as_str(), None),
    };
    let (head, query) = match before_frag.split_once('?') {
        Some((h, q)) => (h, Some(q)),
        None => (before_frag, None),
    };
    // `CGI.parse`: each key's values in order; a key without `=` has none
    let mut h: Vec<(String, Vec<String>)> = Vec::new();
    for pair in query.unwrap_or("").split(['&', ';']) {
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (cgi_unescape(k), Some(cgi_unescape(v))),
            None => (cgi_unescape(pair), None),
        };
        let i = match h.iter().position(|(x, _)| *x == k) {
            Some(i) => i,
            None => {
                h.push((k, Vec::new()));
                h.len() - 1
            }
        };
        h[i].1.extend(v);
    }
    for key in ["url", "service"] {
        match h.iter_mut().find(|(x, _)| x == key) {
            Some(e) => e.1 = vec![service.to_string()],
            None => h.push((key.to_string(), vec![service.to_string()])),
        }
    }
    let pairs: Vec<String> =
        h.iter().flat_map(|(k, vs)| vs.iter().map(move |v| format!("{}={}", cgi_escape(k), cgi_escape(v)))).collect();
    let mut out = format!("{head}?{}", pairs.join("&"));
    if let Some(f) = frag {
        out.push('#');
        out.push_str(f);
    }
    Ok(out)
}

fn header<'a>(h: &'a HeaderMap, n: &str) -> Option<&'a str> {
    h.get(n).and_then(|v| v.to_str().ok())
}

pub async fn new_with_id(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    super::login::run_web(app, req, move |ctx, parts, params, origin| {
        new_action_inner(ctx, parts, params, origin, Some(id))
    })
    .await
}

pub async fn destroy_with_id(
    State(app): State<AppState>,
    Path(_id): Path<String>,
    req: Request,
) -> Response {
    super::login::run_web(app, req, destroy_action).await
}

async fn destroy_action(ctx: Ctx, _parts: Parts, params: Params, _origin: String) -> Outcome {
    let Ok(mut redis) = RedisClient::connect(ctx.app.test_mode) else {
        let mut res = (StatusCode::METHOD_NOT_ALLOWED, "NOT SUPPORTED").into_response();
        res.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
        return Ok(super::login_redirect::cache_buster(false, res));
    };
    if let Some(xml) = params.get("logoutRequest")
        && let Ok(doc) = roxmltree::Document::parse(xml)
    {
        let root = doc.root_element();
        let schema_ok = root.tag_name().name() == "LogoutRequest"
            && root.attribute("ID").is_some_and(|s| !s.is_empty())
            && root.attribute("Version") == Some("2.0")
            && root.attribute("IssueInstant").is_some_and(|s| !s.is_empty())
            && root
                .children()
                .any(|n| n.is_element() && matches!(n.tag_name().name(), "NameID" | "BaseID" | "EncryptedID"));
        if schema_ok {
            let indices: Vec<&str> = root
                .descendants()
                .filter(|n| n.is_element() && n.tag_name().name() == "SessionIndex")
                .filter_map(|n| n.text().map(str::trim).filter(|t| !t.is_empty()))
                .collect();
            if indices.len() == 1 {
                let ticket = indices[0];
                let key = format!("cas_session_slo:{ticket}");
                if redis.set_ex(&key, 86_400, "true").is_ok() {
                    let mut res = (StatusCode::OK, "OK").into_response();
                    res.headers_mut().insert(
                        header::CONTENT_TYPE,
                        HeaderValue::from_static("text/plain; charset=utf-8"),
                    );
                    return Ok(super::login_redirect::cache_buster(false, res));
                }
            }
        }
    }
    let mut res = (StatusCode::NOT_FOUND, "NO SESSION FOUND").into_response();
    res.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
    Ok(super::login_redirect::cache_buster(false, res))
}

pub async fn new_action(ctx: Ctx, parts: Parts, params: Params, origin: String) -> Outcome {
    new_action_inner(ctx, parts, params, origin, None).await
}

async fn new_action_inner(
    ctx: Ctx,
    parts: Parts,
    params: Params,
    origin: String,
    path_id: Option<String>,
) -> Outcome {
    // `forbid_on_files_domain`: never a files host (see `login.rs`)
    // `fix_ms_office_redirects`
    if super::login_redirect::ms_office(header(&parts.headers, "user-agent")) {
        return Ok(super::login_redirect::ms_office_page(&ctx));
    }
    let pool = ctx.app.db.default_pool();
    let explicit_id = path_id.as_deref().or_else(|| params.get("id"));
    let aac = if let Some(raw_id) = explicit_id {
        let Some(pid) = crate::api::find::find_id(raw_id)? else {
            return super::login::not_found_page(ctx, &parts).await;
        };
        db::find_active_auth_provider_by_id(pool, ctx.domain_root_account.id, pid)
            .await
            .map_err(crate::api::raised::db_err)?
            .filter(|ap| ap.auth_type.as_deref() == Some("cas"))
    } else {
        db::find_active_auth_provider_by_type(pool, ctx.domain_root_account.id, "cas")
            .await
            .map_err(crate::api::raised::db_err)?
    };
    let Some(aac) = aac else {
        return super::login::not_found_page(ctx, &parts).await;
    };
    let base = aac.auth_base.clone().unwrap_or_default();
    let Ok(base_uri) = base.parse::<Uri>() else {
        return Err(Fallback("cas auth_base unparsable"));
    };
    if base_uri.query().is_some() || !matches!(base_uri.scheme_str(), Some("http" | "https")) || base_uri.host().is_none() {
        return Err(Fallback("cas auth_base shape"));
    }
    let service_raw = match explicit_id {
        Some(_) => format!("{origin}/login/cas/{}", aac.id),
        None => format!("{origin}/login/cas"),
    };
    let service = cgi_escape(&service_raw);
    let Some(ticket) = params.get("ticket") else {
        let key = &ctx.app.cookie_key;
        let now = ctx.clock.now();
        let mut sess = SessionHash::from_headers_with_expiry(key, &parts.headers, now.timestamp(), ctx.session_expire_after);
        let mut url = format!("{base}/login?service={service}");
        if super::session_cookie::force_login_after_logout(&mut sess, now)
            || params.get("force_login").is_some_and(|v| matches!(v, "1" | "true" | "on" | "yes" | "TRUE" | "True"))
        {
            url.push_str("&renew=true");
        }
        // `session.delete(:just_logged_out)` loads the session, so it is written
        let mut res = redirect::found(&url);
        res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now.timestamp()));
        return Ok(super::login_redirect::cache_buster(false, res));
    };

    // the flash is translated: English only
    let root = db::find_account(pool, ctx.domain_root_account.id).await.map_err(crate::api::raised::db_err)?;
    if root.as_ref().is_some_and(|r| r.default_locale.is_some()) || ctx.login.is_some() {
        return Err(Fallback("cas ticket locale or session"));
    }
    crate::page::english_only(header(&parts.headers, "accept-language"), None)?;
    // `aac.debugging?` and `Canvas.timeout_protection("cas:<id>")`'s cutoff;
    // both reads pass `failsafe:`, so an unreachable Redis reads as unset
    let mut redis = RedisClient::connect(ctx.app.test_mode).ok();
    let mut get = |key: String| redis.as_mut().and_then(|r| r.get(&key).ok().flatten());
    if get(format!("auth_provider_debugging/{}/debugging", aac.id)).is_some()
        || get(format!("service:timeouts:cas:{}:error_count", aac.id)).is_some()
    {
        return Err(Fallback("cas debugging or timeout protection"));
    }
    let setting = |name: String| async move { canvas_db::settings::get(pool, &name).await.ok().flatten() };
    if setting(format!("service_cas:{}_timeout_protection_method", aac.id)).await.is_some() {
        return Err(Fallback("cas percentage timeout protection"));
    }
    let timeout: f64 = match setting(format!("service_cas:{}_timeout", aac.id)).await {
        Some(t) => t.parse().map_err(|_| Fallback("cas timeout setting"))?,
        None => 10.0,
    };
    // `URI.parse(validate_url)`'s host and port
    let https = base_uri.scheme_str() == Some("https");
    let port = base_uri.port_u16().unwrap_or(if https { 443 } else { 80 });
    let host_name = base_uri.host().unwrap_or_default().trim_start_matches('[').trim_end_matches(']').to_string();
    let attempt =
        tokio::time::timeout(Duration::from_secs_f64(timeout), tokio::net::TcpStream::connect((host_name.as_str(), port))).await;
    match attempt {
        Ok(Ok(_open)) => {
            // what the port can't answer goes to Rails before the ticket is spent
            let settings: serde_json::Value = serde_json::from_str(&aac.settings).unwrap_or_default();
            if aac.jit_provisioning || settings.get("federated_attributes").is_some_and(|f| f.as_object().is_none_or(|o| !o.is_empty())) {
                return Err(Fallback("cas jit provisioning or federated attributes"));
            }
            let url = format!("{base}/proxyValidate?service={service}&ticket={}", cgi_escape(ticket));
            if let Some(user) = validate(&url, timeout).await? {
                return log_in(ctx, parts, origin, root, &aac, ticket, user).await;
            }
        }
        Err(_) => return Err(Fallback("cas ticket validation timeout")),
        Ok(Err(e)) => tracing::warn!(ticket, "Failed to validate CAS ticket: {e}"),
    }
    let name = root.and_then(|r| r.name).unwrap_or_default();
    let key = &ctx.app.cookie_key;
    let now = ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers_with_expiry(key, &parts.headers, now, ctx.session_expire_after);
    let msg = format!("There was a problem logging in at {name}");
    sess.set(
        "flash",
        marshal_hash(vec![
            ("discard", SessionVal::Array(Vec::new())),
            (
                "flashes",
                marshal_hash(vec![(
                    "delegated_message",
                    SessionVal::Str(msg.into_bytes(), canvas_core::marshal::Encoding::Utf8),
                )]),
            ),
        ]),
    );
    let mut res = redirect::found(&format!("{origin}/login"));
    res.headers_mut().append(axum::http::header::SET_COOKIE, sess.to_set_cookie(key, now));
    Ok(super::login_redirect::cache_buster(false, res))
}

/// `client.validate_service_ticket(st)` and `st.is_valid?`: the user a
/// valid ticket names (`None` inside for no `cas:user`), or `None` for
/// every answer Rails turns into the "problem logging in" flash (an error
/// status, a rejected ticket, a timeout). A response rubycas can't read
/// raises `CASClient::BadResponseException`, an `Exception` the
/// controller's `rescue => e` doesn't catch: Rails' 500.
async fn validate(url: &str, timeout: f64) -> Result<Option<Option<String>>, Fallback> {
    const BAD: &str = "CASClient::BadResponseException";
    let headers = [("Accept-Encoding", "gzip;q=1.0,deflate;q=0.6,identity;q=0.3"), ("Accept", "*/*"), ("User-Agent", "Ruby")];
    let Ok(res) = crate::canvas_http::send_with_headers("GET", url, &headers, b"", Duration::from_secs_f64(timeout)).await else {
        return Ok(None);
    };
    if !(200..300).contains(&res.status) && res.status != 422 {
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&res.body).into_owned();
    if text.trim().is_empty() {
        return Err(Fallback::raised(BAD, "CAS response is empty/blank.".into()));
    }
    // CAS 1.0: `/^(yes|no)\n(.*?)\n$/m`
    static V1: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"(?ms)^(yes|no)\n(.*?)\n$").expect("CAS 1.0 pattern"));
    if let Some(c) = V1.captures(&text) {
        return Ok((&c[1] == "yes").then(|| Some(c[2].to_string())));
    }
    let inspect = crate::api::raised::ruby_inspect_str(&text);
    let doc = match roxmltree::Document::parse(&text) {
        Ok(d) => d,
        Err(e) => return Err(Fallback::raised(BAD, format!("MALFORMED CAS RESPONSE:\n{inspect}\n\nEXCEPTION:\n{e}"))),
    };
    let root = doc.root_element();
    let cas = root.lookup_namespace_uri(Some("cas"));
    let is_cas = |n: &roxmltree::Node, name: &str| n.tag_name().name() == name && n.tag_name().namespace() == cas;
    if !is_cas(&root, "serviceResponse") {
        let msg = format!("This does not appear to be a valid CAS response (missing cas:serviceResponse root element)!\nXML DOC:\n{}", text.trim_end());
        return Err(Fallback::raised(BAD, msg));
    }
    // a `NoMethodError` on a missing text, or the `NameError` of the
    // `else` branch's undefined `doc`, is rescued: the flash
    let Some(first) = root.children().find(|n| n.is_element()) else {
        return Ok(None);
    };
    if first.tag_name().name() != "authenticationSuccess" {
        return Ok(None);
    }
    match first.children().find(|n| n.is_element() && is_cas(n, "user")) {
        None => Ok(Some(None)),
        Some(u) => Ok(u.text().map(|t| Some(t.trim().to_string()))),
    }
}

/// `find_pseudonym(st)`: the ticket's user among the root's pseudonyms
/// (this provider's or none's), then `successful_login`.
async fn log_in(
    ctx: Ctx,
    parts: Parts,
    origin: String,
    root: Option<db::AuthAccountRow>,
    aac: &db::AuthProviderRow,
    ticket: &str,
    user: Option<String>,
) -> Outcome {
    let pool = ctx.app.db.default_pool();
    let key = &ctx.app.cookie_key;
    let now = ctx.clock.now();
    let mut sess = SessionHash::from_headers_with_expiry(key, &parts.headers, now.timestamp(), ctx.session_expire_after);
    sess.reset_saving_keys(super::oidc::LOGIN_SAVED_SESSION_KEYS);
    let unique_id = user.unwrap_or_default();
    let Some((ps, user)) = super::oidc_login::find_login(pool, ctx.domain_root_account.id, aac.id, true, &unique_id).await? else {
        let msg = format!("Canvas doesn't have an account for user: {unique_id}");
        return super::oidc_login::unknown_user_url(&ctx, sess, &origin, root.as_ref(), &msg);
    };
    super::oidc_login::start_session(&ctx, &parts, &mut sess, ps.clone(), &user).await?;
    sess.set_str("cas_session", ticket);
    sess.set_i64("login_aac", aac.id);
    // `pseudonym.infer_auth_provider(aac)` saves only an unchanged
    // pseudonym, and the login just changed it: nothing is written
    super::login_success::successful_login(super::login_success::Success {
        ctx: &ctx,
        parts: &parts,
        origin: &origin,
        is_json: false,
        sess,
        user: &user,
        pseudonym_id: ps.id,
        pseudonym_account_id: ps.account_id,
        login_aac_id: aac.id,
        root_row: root.as_ref(),
        otp_passed: false,
        cookies: Vec::new(),
        json_pseudonym: serde_json::Value::Null,
    })
    .await
}

#[cfg(test)]
mod tests {
    #[test]
    fn cgi_escape_like_ruby() {
        assert_eq!(super::cgi_escape("http://127.0.0.1:3000/login/cas"), "http%3A%2F%2F127.0.0.1%3A3000%2Flogin%2Fcas");
        assert_eq!(super::cgi_escape("a b*~"), "a+b%2A~");
    }

    // expected values from rubycas `logout_url(nil, svc, svc)` on Rails
    #[test]
    fn logout_url_like_rubycas() {
        let svc = |id| format!("http://www.example.com/login/cas/{id}");
        let enc = |id| format!("http%3A%2F%2Fwww.example.com%2Flogin%2Fcas%2F{id}");
        for (base, id, want) in [
            ("https://cas.example.com/cas", 7, format!("https://cas.example.com/cas/logout?url={}&service={}", enc(7), enc(7))),
            (
                "https://cas.example.com/cas/?a=1&b=x%20y#frag",
                8,
                format!("https://cas.example.com/cas/?a=1&b=x+y&url={}&service={}#frag/logout", enc(8), enc(8)),
            ),
            ("https://cas.example.com:8443/cas/", 9, format!("https://cas.example.com:8443/cas/logout?url={}&service={}", enc(9), enc(9))),
            ("https://cas.example.com/cas?url=z", 10, format!("https://cas.example.com/cas?url={}&service={}", enc(10), enc(10))),
        ] {
            assert_eq!(super::logout_url(Some(base), &svc(id)).unwrap(), want, "{base}");
        }
    }
}
