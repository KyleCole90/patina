//! `GET /login/session_token` (`LoginController#session_token`): an access
//! token's holder gets a URL on this host that logs a browser in
//! (`SessionToken`, read back by `initiate_session_from_token`).

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::json;

use crate::AppState;
use crate::api::{Fallback, Params};
use crate::auth::Source;
use crate::ctx::Ctx;
use canvas_db::auth_rows as db;

pub async fn session_token(State(app): State<AppState>, req: Request) -> Response {
    super::login::run_web(app, req, action).await
}

async fn action(ctx: Ctx, parts: axum::http::request::Parts, params: Params, origin: String) -> Result<Response, Fallback> {
    // `render_unauthorized_action unless @access_token`
    let Some(login) = ctx.login.as_ref().filter(|l| matches!(l.source, Source::Token(_))) else {
        return Err(Fallback("session_token without an access token"));
    };
    if login.real.is_some() {
        return Err(Fallback("session_token for a masquerading token"));
    }
    let pseudonym = login.pseudonym.as_ref().ok_or(Fallback("session_token without a pseudonym"))?;
    let (scheme, host_with_port) = origin.split_once("://").ok_or(Fallback("session_token origin"))?;
    let referer = parts.headers.get(axum::http::header::REFERER).and_then(|v| v.to_str().ok());
    let root_url = format!("{origin}/");
    let return_to = params.get("return_to").or(referer).unwrap_or(&root_url);
    let url = SimpleUrl::parse(return_to).ok_or(Fallback("session_token return_to URI.parse"))?;
    // `request.host` drops the port
    let host = host_with_port.rsplit_once(':').map_or(host_with_port, |(h, _)| h);
    if url.scheme != scheme || !url.host.eq_ignore_ascii_case(host) {
        return Err(Fallback("session_token return_to on another host"));
    }
    let consent = match params.get("mobile_consent") {
        Some(v) if !v.trim().is_empty() => Some(v == "true"),
        _ => None,
    };
    let pool = ctx.app.db.default_pool();
    let base = crate::session_sync::global_base(pool).await?;
    let key = ctx.app.encryption_keys.first().ok_or(Fallback("session_token without an encryption key"))?;
    let created_at = ctx.clock.now().timestamp();
    let pseudonym_gid = base + pseudonym.id;
    // `SessionToken#signature_string`: nil values drop out of the list
    let mut values = vec![created_at.to_string(), pseudonym_gid.to_string(), String::new(), "true".to_string()];
    if let Some(c) = consent {
        values.push(c.to_string());
    }
    // `JSONToken` wraps the binary hexdigest: `{"_binary": Base64.encode64(sig)}`
    let signature = canvas_core::token::hashed(&values.join("::"), key);
    let signature = json!({ "_binary": format!("{}\n", base64::Engine::encode(&base64::engine::general_purpose::STANDARD, signature)) });
    let token = crate::api::paginate::json_token_encode(&json!({
        "created_at": created_at,
        "pseudonym_id": pseudonym_gid,
        "current_user_id": null,
        "used_remember_me_token": true,
        "consent_from_mobile": consent,
        "signature": signature,
    }));
    let query = match url.query {
        Some(q) => format!("{q}&session_token={token}"),
        None => format!("session_token={token}"),
    };
    let session_url = format!("{}?{query}{}", url.before_query, url.fragment.map(|f| format!("#{f}")).unwrap_or_default());
    // `login_pseudonym.account.require_acceptance_of_terms?(@current_user)`
    let account = db::find_account(pool, pseudonym.account_id).await.map_err(crate::api::raised::db_err)?;
    let user = db::find_user(pool, login.user.id).await.map_err(crate::api::raised::db_err)?.ok_or(Fallback::NOT_FOUND)?;
    let terms = super::check_require_acceptance_of_terms(pool, pseudonym.account_id, account.as_ref(), &user).await?;
    let mut res = crate::api::Encoding::default()
        .render(StatusCode::OK, json!({ "session_url": session_url, "requires_terms_acceptance": terms }));
    crate::page::vary_accept(&parts, &mut res);
    let xhr = parts.headers.get("x-requested-with").is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"xmlhttprequest"));
    Ok(super::login_redirect::cache_buster(xhr, res))
}

/// An absolute `http(s)` URL that `URI.parse` reads the same way: no
/// userinfo, no characters it would refuse or reinterpret.
struct SimpleUrl<'a> {
    scheme: &'a str,
    host: &'a str,
    /// Everything before `?` (or `#`).
    before_query: &'a str,
    query: Option<&'a str>,
    fragment: Option<&'a str>,
}

impl<'a> SimpleUrl<'a> {
    fn parse(s: &'a str) -> Option<SimpleUrl<'a>> {
        let ok = |c: char| c.is_ascii_alphanumeric() || "-._~:/?#[]@!$&'()*+,;=%".contains(c);
        if s.is_empty() || !s.chars().all(ok) || s.contains('@') || s.contains('[') {
            return None;
        }
        let (scheme, rest) = s.split_once("://")?;
        if scheme != "http" && scheme != "https" {
            return None;
        }
        let (main, fragment) = match s.split_once('#') {
            Some((m, f)) => (m, Some(f)),
            None => (s, None),
        };
        let (before_query, query) = match main.split_once('?') {
            Some((b, q)) => (b, Some(q)),
            None => (main, None),
        };
        let authority = rest.split(['/', '?', '#']).next()?;
        let host = match authority.rsplit_once(':') {
            Some((h, port)) if port.bytes().all(|b| b.is_ascii_digit()) => h,
            Some(_) => return None,
            None => authority,
        };
        if host.is_empty() || !host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.') {
            return None;
        }
        // `URI#query=` keeps an empty query, `?` alone
        if fragment.is_some_and(|f| f.contains('#')) {
            return None;
        }
        Some(SimpleUrl { scheme, host, before_query, query, fragment })
    }
}
