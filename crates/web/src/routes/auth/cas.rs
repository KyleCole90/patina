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
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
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
    let query = merge_query(query, &[("url", service), ("service", service)]);
    let mut out = format!("{head}?{query}");
    if let Some(f) = frag {
        out.push('#');
        out.push_str(f);
    }
    Ok(out)
}

/// rubycas-client's `hash_to_query(query_to_hash(query).merge(set))`:
/// `CGI.parse` keeps each key's values in order (none for a key without
/// `=`, which then writes nothing), and `set` replaces a key's values.
fn merge_query(query: Option<&str>, set: &[(&str, &str)]) -> String {
    let mut h: Vec<(String, Vec<Option<String>>)> = Vec::new();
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
        if v.is_some() {
            h[i].1.push(v);
        }
    }
    for (key, value) in set {
        match h.iter_mut().find(|(x, _)| x == key) {
            Some(e) => e.1 = vec![Some(value.to_string())],
            None => h.push((key.to_string(), vec![Some(value.to_string())])),
        }
    }
    h.iter()
        .flat_map(|(k, vs)| {
            vs.iter().map(move |v| match v {
                Some(v) => format!("{}={}", cgi_escape(k), cgi_escape(v)),
                None => cgi_escape(k),
            })
        })
        .collect::<Vec<_>>()
        .join("&")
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
    // `CASClient::Client.new(cas_base_url: auth_base)`
    let Some(auth_base) = aac.auth_base.as_deref() else {
        return Err(Fallback::raised("ArgumentError", "Missing :cas_base_url parameter!".into()));
    };
    // `gsub(/\/$/, "")`
    let base = auth_base.strip_suffix('/').unwrap_or(auth_base).to_string();
    // `cas_login_url`: `url_for` with the permitted `id`
    let service_raw = match explicit_id {
        Some(raw) => format!("{origin}/login/cas/{}", path_segment(raw)),
        None => format!("{origin}/login/cas"),
    };
    let Some(ticket) = params.get("ticket") else {
        let login_url = format!("{base}/login");
        let Some(uri) = crate::ruby_uri::parse(&login_url) else {
            return Err(Fallback::raised("URI::InvalidURIError", format!("bad URI (is not URI?): {login_url:?}")));
        };
        let key = &ctx.app.cookie_key;
        let now = ctx.clock.now();
        let mut sess = SessionHash::from_headers_with_expiry(key, &parts.headers, now.timestamp(), ctx.session_expire_after);
        let mut query = match uri.query.as_deref() {
            Some(q) => format!("{q}&service={}", cgi_escape(&service_raw)),
            None => format!("service={}", cgi_escape(&service_raw)),
        };
        if super::session_cookie::force_login_after_logout(&mut sess, now)
            || params.get("force_login").is_some_and(|v| matches!(v, "1" | "true" | "on" | "yes" | "TRUE" | "True"))
        {
            query.push_str("&renew=true");
        }
        // `session.delete(:just_logged_out)` loads the session, so it is written
        let mut res = redirect::found(&super::oidc::uri_to_s(&uri, Some(&query)));
        res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now.timestamp()));
        return Ok(super::login_redirect::cache_buster(false, res));
    };

    let root = db::find_account(pool, ctx.domain_root_account.id).await.map_err(crate::api::raised::db_err)?;
    let locale = crate::api::locale::infer(&ctx, crate::api::locale::Context::None).await?;
    let t = |s: &str, vars: &[(&str, &str)]| crate::i18n::t_inferred(&locale, s, vars);
    let gid = crate::session_sync::global_base(pool).await.map_err(crate::api::raised::db_err)? + aac.id;
    // `debug_set(:ticket_received, ticket, overwrite: false) if aac.debugging?`
    let mut debug = super::aac_debug::AacDebug::new(ctx.app.test_mode, gid);
    let debugging = debug.debugging() && debug.set("ticket_received", ticket, false);
    let validate_url = format!("{base}/proxyValidate");
    let checked = crate::canvas_http::protect(
        pool,
        &format!("cas:{gid}"),
        ctx.app.test_mode,
        ctx.clock,
        10.0,
        validate(&validate_url, &service_raw, ticket),
    )
    .await?;
    // `rescue => e`: the error the debugging page shows, then the flash
    let failed = match checked {
        crate::canvas_http::Protected::Ran(Ok(st)) => Ok(st),
        crate::canvas_http::Protected::Ran(Err(Checked::Raised(class, message))) => {
            return Err(Fallback::raised(class, message));
        }
        crate::canvas_http::Protected::Ran(Err(Checked::Failed(message))) => Err(message),
        // `Canvas::TimeoutCutoff`'s message is the error count
        crate::canvas_http::Protected::Cutoff => Err("Canvas::TimeoutCutoff".to_string()),
        crate::canvas_http::Protected::TimedOut => Err("execution expired".to_string()),
    };
    let st = match failed {
        Ok(st) if st.valid => st,
        Ok(st) => {
            if debugging {
                let msg = match (&st.failure_code, &st.failure_message) {
                    (None, None) => t("CAS server rejected ticket.", &[]),
                    (code, message) => t(
                        "CAS server rejected ticket: %{message} (%{code})",
                        &[("message", message.as_deref().unwrap_or("")), ("code", code.as_deref().unwrap_or(""))],
                    ),
                };
                debug.set("validate_service_ticket", &msg, true);
            }
            tracing::warn!(ticket, "Failed CAS login attempt.");
            return problem_flash(&ctx, &parts, &origin, root.as_ref(), &t);
        }
        Err(e) => {
            tracing::warn!(ticket, "Failed to validate CAS ticket: {e}");
            if debugging {
                debug.set("validate_service_ticket", &t("Failed to validate CAS ticket: %{error}", &[("error", &e)]), true);
            }
            return problem_flash(&ctx, &parts, &origin, root.as_ref(), &t);
        }
    };
    if debugging {
        let user = st.user.as_deref().unwrap_or("");
        debug.set("validate_service_ticket", &t("Validated ticket for %{username}", &[("username", user)]), true);
    }
    log_in(ctx, parts, origin, root, &aac, ticket, st, &locale).await
}

/// `url_for`'s escaping of a path segment.
fn path_segment(raw: &str) -> String {
    let mut out = String::new();
    for b in raw.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'!' | b'$' | b'&' | b'\'' | b'('
            | b')' | b'*' | b'+' | b',' | b';' | b'=' | b':' | b'@' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The "problem logging in" flash and the redirect to `/login`.
fn problem_flash(
    ctx: &Ctx,
    parts: &Parts,
    origin: &str,
    root: Option<&db::AuthAccountRow>,
    t: &dyn Fn(&str, &[(&str, &str)]) -> String,
) -> Outcome {
    let name = root.and_then(|r| r.name.clone()).unwrap_or_default();
    let key = &ctx.app.cookie_key;
    let now = ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers_with_expiry(key, &parts.headers, now, ctx.session_expire_after);
    let msg = t("There was a problem logging in at %{institution}", &[("institution", &name)]);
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

/// What `client.validate_service_ticket(st)` leaves on the ticket.
struct ServiceTicket {
    valid: bool,
    user: Option<String>,
    /// `extra_attributes`: `nil` for a CAS 1.0 answer
    extra: Option<serde_json::Map<String, serde_json::Value>>,
    failure_code: Option<String>,
    failure_message: Option<String>,
}

/// How validation fails.
enum Checked {
    /// a `StandardError` the controller rescues, by its message
    Failed(String),
    /// `CASClient::BadResponseException`, which it doesn't: Rails' 500
    Raised(&'static str, String),
}

/// `Net::HTTPResponse#inspect`'s class for a status.
fn net_http_class(status: u16) -> &'static str {
    match status {
        400 => "Net::HTTPBadRequest",
        401 => "Net::HTTPUnauthorized",
        403 => "Net::HTTPForbidden",
        404 => "Net::HTTPNotFound",
        405 => "Net::HTTPMethodNotAllowed",
        500 => "Net::HTTPInternalServerError",
        501 => "Net::HTTPNotImplemented",
        502 => "Net::HTTPBadGateway",
        503 => "Net::HTTPServiceUnavailable",
        504 => "Net::HTTPGatewayTimeout",
        300..=399 => "Net::HTTPRedirection",
        400..=499 => "Net::HTTPClientError",
        _ => "Net::HTTPServerError",
    }
}

/// `client.validate_service_ticket(st)`: `<base>/proxyValidate` with the
/// base's own query, `service` and `ticket`, over `Net::HTTP`; then
/// rubycas' `ValidationResponse`. A response it can't read raises
/// `CASClient::BadResponseException`, an `Exception` the controller's
/// `rescue => e` doesn't catch.
async fn validate(validate_url: &str, service: &str, ticket: &str) -> Result<ServiceTicket, Checked> {
    const BAD: &str = "CASClient::BadResponseException";
    let Some(uri) = crate::ruby_uri::parse(validate_url) else {
        return Err(Checked::Failed(format!("bad URI (is not URI?): {validate_url:?}")));
    };
    let query = merge_query(uri.query.as_deref(), &[("service", service), ("ticket", ticket)]);
    let display = super::oidc::uri_to_s(&uri, Some(&query));
    let https = uri.scheme.as_deref() == Some("https");
    let port = uri.port.as_deref().and_then(|p| p.parse::<u16>().ok()).unwrap_or(if https { 443 } else { 80 });
    let host = uri.host.clone().unwrap_or_default();
    let url = format!("{}://{host}:{port}{}?{query}", if https { "https" } else { "http" }, uri.path.as_deref().unwrap_or(""));
    let headers = [("Accept-Encoding", "gzip;q=1.0,deflate;q=0.6,identity;q=0.3"), ("Accept", "*/*"), ("User-Agent", "Ruby")];
    let res = match crate::canvas_http::send_with_headers("GET", &url, &headers, b"", Duration::from_secs(60)).await {
        Ok(r) => r,
        Err(crate::canvas_http::HttpError::Io(e)) if e.contains("refused") => {
            return Err(Checked::Failed(format!("The CAS authentication server at {display} is not responding!")));
        }
        Err(e) => return Err(Checked::Failed(format!("{e:?}"))),
    };
    if !(200..300).contains(&res.status) && res.status != 422 {
        let reason = axum::http::StatusCode::from_u16(res.status).ok().and_then(|s| s.canonical_reason()).unwrap_or("");
        return Err(Checked::Failed(format!(
            "The CAS authentication server at {display} responded with an error (#<{} {} {reason} readbody=true>)!",
            net_http_class(res.status),
            res.status
        )));
    }
    let text = String::from_utf8_lossy(&res.body).into_owned();
    if text.trim().is_empty() {
        return Err(Checked::Raised(BAD, "CAS response is empty/blank.".into()));
    }
    let mut st = ServiceTicket { valid: false, user: None, extra: None, failure_code: None, failure_message: None };
    // CAS 1.0: `/^(yes|no)\n(.*?)\n$/m`
    static V1: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"(?ms)^(yes|no)\n(.*?)\n$").expect("CAS 1.0 pattern"));
    if let Some(c) = V1.captures(&text) {
        st.valid = &c[1] == "yes";
        st.user = Some(c[2].to_string());
        return Ok(st);
    }
    let inspect = crate::api::raised::ruby_inspect_str(&text);
    let doc = match roxmltree::Document::parse(&text) {
        Ok(d) => d,
        Err(e) => return Err(Checked::Raised(BAD, format!("MALFORMED CAS RESPONSE:\n{inspect}\n\nEXCEPTION:\n{e}"))),
    };
    let root = doc.root_element();
    let cas = root.lookup_namespace_uri(Some("cas"));
    let is_cas = |n: &roxmltree::Node, name: &str| n.tag_name().name() == name && n.tag_name().namespace() == cas;
    if !is_cas(&root, "serviceResponse") {
        let msg = format!("This does not appear to be a valid CAS response (missing cas:serviceResponse root element)!\nXML DOC:\n{}", text.trim_end());
        return Err(Checked::Raised(BAD, msg));
    }
    // a `NoMethodError` on a missing text, or the `NameError` of the
    // `else` branch's undefined `doc`, is rescued
    let Some(first) = root.children().find(|n| n.is_element()) else {
        return Err(Checked::Failed("undefined method 'name' for nil".into()));
    };
    match first.tag_name().name() {
        "authenticationSuccess" => {
            st.valid = true;
            if let Some(u) = first.children().find(|n| n.is_element() && is_cas(n, "user")) {
                match u.text() {
                    Some(t) => st.user = Some(t.trim().to_string()),
                    None => return Err(Checked::Failed("undefined method 'strip' for nil".into())),
                }
            }
            st.extra = Some(extra_attributes(first));
            Ok(st)
        }
        "authenticationFailure" => {
            st.failure_code = first.attribute("code").map(str::to_string);
            match first.text() {
                Some(t) => st.failure_message = Some(t.trim().to_string()),
                None => return Err(Checked::Failed("undefined method 'strip' for nil".into())),
            }
            Ok(st)
        }
        _ => Err(Checked::Failed("undefined local variable or method 'doc'".into())),
    }
}

/// rubycas' `extra_attributes` with `encode_extra_attributes_as: :raw`:
/// the `cas:attributes` children and any other child of
/// `authenticationSuccess`, by name (or their `name`/`value` attributes),
/// the last of a name winning; a blank value is `nil`.
fn extra_attributes(success: roxmltree::Node) -> serde_json::Map<String, serde_json::Value> {
    use serde_json::Value;
    let mut out = serde_json::Map::new();
    let mut els: Vec<roxmltree::Node> = Vec::new();
    for c in success.children().filter(|n| n.is_element()) {
        match c.tag_name().name() {
            "attributes" => els.extend(c.children().filter(|n| n.is_element())),
            "proxies" | "proxyGrantingTicket" | "user" => {}
            _ => els.push(c),
        }
    }
    for el in els {
        let mut name = el.tag_name().name().to_string();
        let mut text = el.text().map(str::to_string);
        if el.attributes().len() > 0 {
            name = el.attribute("name").unwrap_or("").to_string();
            text = el.attribute("value").map(str::to_string);
        }
        let value = match text {
            Some(t) if !t.chars().all(char::is_whitespace) => Value::String(t),
            _ => Value::Null,
        };
        out.insert(name, value);
    }
    out
}

/// `find_pseudonym(st)`: the ticket's user among the root's pseudonyms
/// (this provider's or none's), with the provider's attributes, or a
/// JIT-provisioned login; then `successful_login`.
#[allow(clippy::too_many_arguments)]
async fn log_in(
    ctx: Ctx,
    parts: Parts,
    origin: String,
    root: Option<db::AuthAccountRow>,
    aac: &db::AuthProviderRow,
    ticket: &str,
    st: ServiceTicket,
    locale: &str,
) -> Outcome {
    let pool = ctx.app.db.default_pool();
    let key = &ctx.app.cookie_key;
    let now = ctx.clock.now();
    let mut sess = SessionHash::from_headers_with_expiry(key, &parts.headers, now.timestamp(), ctx.session_expire_after);
    sess.reset_saving_keys(super::oidc::LOGIN_SAVED_SESSION_KEYS);
    let unique_id = st.user.clone().unwrap_or_default();
    let settings = super::oidc::provider_settings(aac)?;
    let mut ps = match (&st.user, super::crypto::normalize_unique_id(&unique_id)) {
        (Some(_), Ok(n)) => canvas_db::auth_login_rows::provider_pseudonym(pool, ctx.domain_root_account.id, aac.id, true, &n)
            .await
            .map_err(crate::api::raised::db_err)?,
        _ => None,
    };
    // `extra_attributes` is nil for CAS 1.0: Ruby's `nil.key?`
    let attrs = st.extra.clone().unwrap_or_default();
    let fed = super::federated::attributes(&settings).map_err(crate::api::raised::before_write)?;
    if st.extra.is_none() && !fed.is_empty() && (ps.is_some() || aac.jit_provisioning) {
        return Err(Fallback::raised("NoMethodError", "undefined method 'key?' for nil".into()));
    }
    let applied = match &ps {
        Some(p) => super::federated::apply(&ctx, &settings, false, p, &attrs).await?.map(|()| None),
        None if aac.jit_provisioning => match &st.user {
            Some(u) => super::federated::provision(&ctx, &parts, aac, &settings, false, u, &attrs).await?.map(Some),
            // a login without a unique ID fails `save!` before any write
            None => return Err(Fallback::RECORD_INVALID),
        },
        None => Ok(None),
    };
    match applied {
        Ok(Some(p)) => ps = Some(p),
        Ok(None) => {}
        Err(e) => return Err(Fallback::after_write(Fallback::raised(e.class, e.message))),
    }
    let user = match &ps {
        Some(p) => db::find_user(pool, p.user_id).await.map_err(Fallback::after_write)?.filter(|u| u.workflow_state != "deleted"),
        None => None,
    };
    let (Some(ps), Some(user)) = (ps, user) else {
        let msg = crate::i18n::t_inferred(locale, "Canvas doesn't have an account for user: %{user}", &[("user", &unique_id)]);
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
