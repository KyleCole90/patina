//! Route group `chrome` (rust/docs/route-groups.md): the polls and the
//! forwarder iframe the layout loads on every page.
//! `release_notes#unread_count` and `#latest`, `conversations#unread_count`,
//! `content_shares#unread_count`, and
//! `lti/platform_storage#post_message_forwarding`.

use std::sync::OnceLock;

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use canvas_core::id::GlobalId;
use canvas_db::chrome_counts;
use canvas_policy::facts::Settings;
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::Sha512;

use super::ported;
use crate::api::{self, ApiError, Call, Encoding, Fallback, Params};
use crate::auth::Login;
use crate::{AppState, page, proxy};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/release_notes/unread_count", ported(get(release_notes_unread_count)))
        .route("/api/v1/release_notes/latest", ported(get(release_notes_latest)))
        .route("/api/v1/conversations/unread_count", ported(get(conversations_unread_count)))
        .route(
            "/api/v1/users/{user_id}/content_shares/unread_count",
            ported(get(content_shares_unread_count)),
        )
        .route("/post_message_forwarding", ported(get(post_message_forwarding)))
}

type Outcome = Result<Response, Fallback>;

/// `ApplicationController`'s `require_user` (a user and a pseudonym), after
/// `set_page_view`, which the port doesn't write.
async fn require_user(call: &Call) -> Result<Result<&Login, ApiError>, Fallback> {
    let Some(login) = &call.ctx.login else {
        return Ok(Err(ApiError::Unauthenticated));
    };
    if login.pseudonym.is_none() {
        return Err(Fallback("require_user without a pseudonym"));
    }
    let pool = call.ctx.app.db.default_pool();
    if canvas_db::settings::get(pool, "enable_page_views").await?.is_some_and(|v| v != "false") {
        return Err(Fallback("page views"));
    }
    Ok(Ok(login))
}

macro_rules! authed {
    ($call:expr) => {
        match require_user(&$call).await? {
            Ok(login) => login,
            Err(e) => return Ok($call.error(e)),
        }
    };
}

/// `ReleaseNote.enabled?`: a `release_notes.yml` key in the private dynamic
/// settings. With none, every user's note list is empty.
fn release_notes_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        let root = std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into());
        std::fs::read_to_string(format!("{root}/config/dynamic_settings.yml"))
            .unwrap_or_default()
            .lines()
            .any(|l| !l.trim_start().starts_with('#') && l.contains("release_notes.yml"))
    })
}

pub async fn release_notes_unread_count(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        authed!(call);
        if release_notes_enabled() {
            return Err(Fallback("ReleaseNote.enabled?"));
        }
        Ok(call.json(json!({ "unread_count": 0 })))
    })
    .await
}

pub async fn release_notes_latest(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        authed!(call);
        if release_notes_enabled() {
            return Err(Fallback("ReleaseNote.enabled?"));
        }
        Ok(call.json(json!([])))
    })
    .await
}

pub async fn conversations_unread_count(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        let user = authed!(call).user.id;
        let pool = call.ctx.app.db.default_pool();
        // reject_student_view_student
        let (prefs, student_view) = chrome_counts::fake_student_facts(pool, user).await?;
        if student_view && Settings::parse(prefs.as_deref()).truthy("fake_student") {
            return Ok(call.error(ApiError::Unauthorized));
        }
        // a string, for backwards compatibility; `nil.to_s` for a NULL column
        let count = chrome_counts::unread_conversations(pool, user).await?;
        let count = count.map(|c| c.to_string()).unwrap_or_default();
        Ok(call.json(json!({ "unread_count": count })))
    })
    .await
}

pub async fn content_shares_unread_count(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| content_shares(call, user_id)).await
}

/// `get_user_param` then `authorized_action(@user, @current_user, :read)`.
/// Only the caller's own shares are ported: every other user needs the
/// User policy's other `:read` rules.
async fn content_shares(call: Call, user_id: String) -> Outcome {
    let me = authed!(call).user.id;
    let own = user_id == "self" || GlobalId::parse(&user_id).is_some_and(|id| id.shard() == 0 && id.0 == me);
    if !own {
        return Err(Fallback("content shares of another user"));
    }
    let count = chrome_counts::unread_received_shares(call.ctx.app.db.default_pool(), me).await?;
    Ok(call.json(json!({ "unread_count": count })))
}

/// The forwarder page. `load_user` is skipped, so no request context is
/// built: only the host headers, the JWT, and one setting decide it.
pub async fn post_message_forwarding(State(app): State<AppState>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    match forwarding(&app, &parts).await {
        Ok(res) => res,
        Err(Fallback(why)) => proxy::forward_parts(&app, parts, body, why).await,
    }
}

async fn forwarding(app: &AppState, parts: &Parts) -> Outcome {
    let test_header = |name: &str| {
        parts.headers.get(name).and_then(|v| v.to_str().ok()).filter(|_| app.test_mode)
    };
    // fix_xhr_requests switches an XHR's format, which changes Vary; the
    // browser loads this page in an iframe, never by XHR
    if parts.headers.contains_key("x-requested-with") {
        return Err(Fallback("xhr"));
    }
    if test_header("x-canvas-test-cdn-host").is_some() {
        return Err(Fallback("cdn host"));
    }
    // `HostUrl.context_host`: the default host, `config/domain.yml`'s test domain
    let current = test_header("x-canvas-test-host").unwrap_or("localhost").to_string();
    let params = Params::from_query(parts.uri.query().unwrap_or(""));
    let parent = match params.get("token").filter(|t| !t.trim().is_empty()) {
        None => current.clone(),
        Some(token) => {
            let assets = page::assets::get().map_err(Fallback)?;
            decode_parent_domain(token, &assets.jwt_key)?.unwrap_or_else(|| current.clone())
        }
    };
    let pool = app.db.default_pool();
    let ttl = match canvas_db::settings::get(pool, "post_message_forwarding_html_ttl").await? {
        None => 31_556_952, // 1.year
        Some(v) => v.trim().parse::<i64>().map_err(|_| Fallback("post_message_forwarding_html_ttl"))?,
    };
    let script = page::assets::get()
        .map_err(Fallback)?
        .url_for("javascripts/lti_post_message_forwarding.js")
        .ok_or(Fallback("no forwarder script in the rev manifest"))?;
    // HostUrl.protocol is http: test domain.yml sets no ssl, and the env isn't production
    let origin = Encoding::default().encode(Value::String(format!("http://{parent}")));
    let html = format!(
        "\n<!DOCTYPE html>\n<html>\n<head>\n  <meta name=\"robots\" content=\"noindex,nofollow\" />\n  \
         <title>Canvas LTI PostMessageForwarding</title>\n  <script>\n    \
         window.ENV = {{ PARENT_ORIGIN: {origin} }}\n  </script>\n</head>\n<body>\n  \
         <script src=\"{script}\"></script>\n</body>\n</html>\n"
    );
    // set_response_headers, after set_extra_csp_frame_ancestor! added the parent
    let mut ancestors = vec![current];
    if !ancestors.contains(&parent) {
        ancestors.push(parent);
    }
    let mut res = (StatusCode::OK, html).into_response();
    let h = res.headers_mut();
    let mut set = |k: header::HeaderName, v: &str| {
        h.insert(k, HeaderValue::from_str(v).map_err(|_| Fallback("header value"))?);
        Ok::<(), Fallback>(())
    };
    set(header::CONTENT_TYPE, "text/html; charset=utf-8")?;
    set(header::CACHE_CONTROL, &format!("max-age={ttl}, private"))?;
    if varies_on_accept(parts, &params) {
        set(header::VARY, "Accept")?;
    }
    set(header::CONTENT_SECURITY_POLICY, &format!("frame-ancestors 'self' {};", ancestors.join(" ")))?;
    set(header::X_CONTENT_TYPE_OPTIONS, "nosniff")?;
    set(header::X_XSS_PROTECTION, "1; mode=block")?;
    set(header::REFERRER_POLICY, "no-referrer-when-downgrade")?;
    set(header::HeaderName::from_static("x-download-options"), "noopen")?;
    set(header::HeaderName::from_static("x-permitted-cross-domain-policies"), "none")?;
    Ok(res)
}

/// ActionDispatch's `should_apply_vary_header?` on a non-XHR: no `format`
/// param, and an Accept header that isn't a browser's (`*/*` in a list).
fn varies_on_accept(parts: &Parts, params: &Params) -> bool {
    let accept = parts.headers.get(header::ACCEPT).and_then(|v| v.to_str().ok());
    let browser_like = |a: &str| {
        let squeezed: String = a.chars().filter(|c| !c.is_whitespace()).collect();
        squeezed.contains(",*/*") || squeezed.contains("*/*,")
    };
    params.get("format").is_none() && accept.is_some_and(|a| !a.trim().is_empty() && !browser_like(a))
}

/// `decoded_jwt["parent_domain"]` for a token signed the way the layout signs
/// it (HS512 with `CanvasSecurity.jwt_encryption_key`, body
/// `{parent_domain:}`). Rails tries other keys and answers a bad token with a
/// 403, so any other token is a [`Fallback`].
fn decode_parent_domain(token: &str, key: &str) -> Result<Option<String>, Fallback> {
    const BAD: Fallback = Fallback("unverified forwarding token");
    let mut segments = token.split('.');
    let (Some(head), Some(body), Some(sig), None) =
        (segments.next(), segments.next(), segments.next(), segments.next())
    else {
        return Err(BAD);
    };
    let segment = |s: &str| URL_SAFE_NO_PAD.decode(s).ok();
    let header: Value = segment(head).and_then(|b| serde_json::from_slice(&b).ok()).ok_or(BAD)?;
    if header.get("alg") != Some(&json!("HS512")) {
        return Err(BAD);
    }
    let mut mac = Hmac::<Sha512>::new_from_slice(key.as_bytes()).expect("any key length");
    mac.update(format!("{head}.{body}").as_bytes());
    let sig = segment(sig).ok_or(BAD)?;
    mac.verify_slice(&sig).map_err(|_| BAD)?;
    let claims: Value = segment(body)
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or(BAD)?;
    let Some(claims) = claims.as_object() else {
        return Err(BAD);
    };
    // exp, nbf, and the rest would go through `verify_jwt`
    if claims.keys().any(|k| k != "parent_domain") {
        return Err(Fallback("forwarding token claims"));
    }
    match claims.get("parent_domain") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(d)) => Ok(Some(d.clone())),
        Some(_) => Err(Fallback("forwarding token claims")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_only_tokens_signed_like_the_layout() {
        let head = URL_SAFE_NO_PAD.encode(br#"{"typ":"JWT","alg":"HS512"}"#);
        let body = URL_SAFE_NO_PAD.encode(br#"{"parent_domain":"10.0.0.1:3000"}"#);
        let mut mac = Hmac::<Sha512>::new_from_slice(b"k").unwrap();
        mac.update(format!("{head}.{body}").as_bytes());
        let token = format!("{head}.{body}.{}", URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes()));
        assert_eq!(decode_parent_domain(&token, "k").unwrap().as_deref(), Some("10.0.0.1:3000"));
        assert!(decode_parent_domain(&token, "other").is_err());
        assert!(decode_parent_domain(&format!("{token}x"), "k").is_err());
        assert!(decode_parent_domain("garbage", "k").is_err());
    }
}
