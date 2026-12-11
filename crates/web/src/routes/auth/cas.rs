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

async fn destroy_action(ctx: Ctx, parts: Parts, params: Params, _origin: String) -> Outcome {
    let host = header(&parts.headers, "host").unwrap_or("localhost");
    if header(&parts.headers, "x-canvas-test-host").is_some_and(|th| !th.is_empty() && th != host) {
        return Err(Fallback("forbid_on_files_domain"));
    }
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
    // `forbid_on_files_domain`
    let host = header(&parts.headers, "host").unwrap_or("localhost");
    if header(&parts.headers, "x-canvas-test-host").is_some_and(|th| !th.is_empty() && th != host) {
        return Err(Fallback("forbid_on_files_domain"));
    }
    // `fix_ms_office_redirects`
    if header(&parts.headers, "user-agent").is_some_and(|ua| ua.contains("ms-office") || ua.contains("Microsoft Office")) {
        return Err(Fallback("cas ms office"));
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
        let sess = SessionHash::from_headers_with_expiry(key, &parts.headers, ctx.clock.now().timestamp(), ctx.session_expire_after);
        if sess.get("just_logged_out").is_some() {
            return Err(Fallback("cas force_login_after_logout"));
        }
        let mut url = format!("{base}/login?service={service}");
        if params.get("force_login").is_some_and(|v| matches!(v, "1" | "true" | "on" | "yes" | "TRUE" | "True")) {
            url.push_str("&renew=true");
        }
        return Ok(super::login_redirect::cache_buster(false, redirect::found(&url)));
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
        Ok(Ok(_open)) => return Err(Fallback("cas ticket validation (server reachable)")),
        Err(_) => return Err(Fallback("cas ticket validation timeout")),
        Ok(Err(e)) => tracing::warn!(ticket, "Failed to validate CAS ticket: {e}"),
    }
    let _ = ticket;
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
    Ok(res)
}

#[cfg(test)]
mod tests {
    #[test]
    fn cgi_escape_like_ruby() {
        assert_eq!(super::cgi_escape("http://127.0.0.1:3000/login/cas"), "http%3A%2F%2F127.0.0.1%3A3000%2Flogin%2Fcas");
        assert_eq!(super::cgi_escape("a b*~"), "a+b%2A~");
    }
}
