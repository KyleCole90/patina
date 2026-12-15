//! `GET /login/session_token` and `GET /api/v1/login/session_token`
//! (`LoginController#session_token`): an access token's holder gets a URL on
//! this host that logs a browser in (`SessionToken`, read back by
//! `initiate_session_from_token`).

use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use serde_json::json;

use crate::AppState;
use crate::api::{ApiError, Encoding, Fallback, Params};
use crate::auth::Source;
use crate::ctx::Ctx;
use crate::page::Shell;
use crate::routes::auth::session_cookie::{SessionHash, fresh_csrf_cookie};
use canvas_db::auth_rows as db;

pub async fn session_token(State(app): State<AppState>, req: Request) -> Response {
    super::login::run_web(app, req, action).await
}

fn wants_json(parts: &axum::http::request::Parts) -> bool {
    let path = parts.uri.path();
    if path.starts_with("/api/") || path.ends_with(".json") {
        return true;
    }
    let accept = parts
        .headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let xhr = parts
        .headers
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    xhr || (accept.contains("application/json") && !accept.contains("text/html"))
}

async fn render_unauthorized_action(
    ctx: &Ctx,
    parts: &axum::http::request::Parts,
    origin: &str,
) -> Result<Response, Fallback> {
    let xhr = parts
        .headers
        .get("x-requested-with")
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"xmlhttprequest"));
    if wants_json(parts) {
        let err = if ctx.login.is_some() {
            ApiError::Unauthorized
        } else {
            ApiError::Unauthenticated
        };
        let res = err.render(Encoding::default());
        return Ok(if ctx.login.is_some() {
            super::login_redirect::cache_buster(xhr, res)
        } else {
            res
        });
    }
    if ctx.login.is_none() {
        let mut res = crate::redirect::found(&format!("{origin}/login"));
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        let key = &ctx.app.cookie_key;
        let now_ts = ctx.clock.now().timestamp();
        let mut sess = SessionHash::from_headers_with_expiry(
            key,
            &parts.headers,
            now_ts,
            ctx.session_expire_after,
        );
        let sid = sess.ensure_session_id();
        if let Some(rc) = parts.extensions.get::<crate::request_context::RequestContext>() {
            rc.load_session_id(&sid);
        }
        let (_, csrf) = fresh_csrf_cookie();
        res.headers_mut().append(header::SET_COOKIE, csrf);
        res.headers_mut()
            .append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
        return Ok(res);
    }
    let page_req = crate::page::Req::from_parts(ctx.clone(), parts);
    let shell = Shell::load(&page_req).await?;
    let res = crate::routes::groups_collab::pages::render_unauthorized_no_context(
        &page_req,
        &shell,
        &parts.headers,
    )
    .await?;
    Ok(res)
}

async fn action(
    ctx: Ctx,
    parts: axum::http::request::Parts,
    params: Params,
    origin: String,
) -> Result<Response, Fallback> {
    // `render_unauthorized_action unless @access_token`
    let Some(login) = ctx.login.as_ref().filter(|l| matches!(l.source, Source::Token(_))) else {
        return render_unauthorized_action(&ctx, &parts, &origin).await;
    };
    let (scheme, host_with_port) = origin.split_once("://").unwrap_or(("http", "localhost"));
    let referer = parts.headers.get(header::REFERER).and_then(|v| v.to_str().ok());
    let root_url = format!("{origin}/");
    let return_to = params.get("return_to").or(referer).unwrap_or(&root_url);
    let url = match parse_uri(return_to) {
        ParsedUri::Valid(u) => u,
        ParsedUri::Invalid => {
            let locale = crate::api::locale::infer(&ctx, crate::api::locale::Context::None).await?;
            let msg = crate::i18n::t_inferred(&locale, "Invalid redirect URL", &[]);
            let mut res = Encoding::default()
                .render(StatusCode::BAD_REQUEST, json!({ "error": msg }));
            res.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
            crate::page::vary_accept(&parts, &mut res);
            return Ok(res);
        }
    };
    // `request.host` drops the port
    let host = host_with_port.rsplit_once(':').map_or(host_with_port, |(h, _)| h);
    if url.scheme != Some(scheme)
        || !url
            .host
            .is_some_and(|h| h.eq_ignore_ascii_case(host))
    {
        return render_unauthorized_action(&ctx, &parts, &origin).await;
    }

    let login_pseudonym = login
        .real
        .as_ref()
        .and_then(|r| r.pseudonym.as_ref())
        .or(login.pseudonym.as_ref())
        .ok_or_else(|| Fallback::nil_method("global_id"))?;

    let consent = match params.get("mobile_consent") {
        Some(v) if !v.trim().is_empty() => Some(v == "true"),
        _ => None,
    };
    let pool = ctx.app.db.default_pool();
    let base = crate::session_sync::global_base(pool).await?;
    let Some(key) = ctx.app.encryption_keys.first() else {
        return Err(Fallback::raised(
            "RuntimeError",
            "encryption key required, see config/security.yml".into(),
        ));
    };
    let created_at = ctx.clock.now().timestamp();
    let pseudonym_gid = base + login_pseudonym.id;
    let current_user_gid = login.real.as_ref().map(|_| base + login.user.id);
    // `SessionToken#signature_string`: nil values drop out of the list
    let mut values = vec![
        created_at.to_string(),
        pseudonym_gid.to_string(),
        current_user_gid.map(|id| id.to_string()).unwrap_or_default(),
        "true".to_string(),
    ];
    if let Some(c) = consent {
        values.push(c.to_string());
    }
    // `JSONToken` wraps the binary hexdigest: `{"_binary": Base64.encode64(sig)}`
    let signature = canvas_core::token::hashed(&values.join("::"), key);
    let signature = json!({ "_binary": format!("{}\n", base64::Engine::encode(&base64::engine::general_purpose::STANDARD, signature)) });
    let token = crate::api::paginate::json_token_encode(&json!({
        "created_at": created_at,
        "pseudonym_id": pseudonym_gid,
        "current_user_id": current_user_gid,
        "used_remember_me_token": true,
        "consent_from_mobile": consent,
        "signature": signature,
    }));
    let query = match url.query {
        Some(q) => format!("{q}&session_token={token}"),
        None => format!("session_token={token}"),
    };
    let session_url = format!(
        "{}?{query}{}",
        url.before_query,
        url.fragment.map(|f| format!("#{f}")).unwrap_or_default()
    );
    // `login_pseudonym.account.require_acceptance_of_terms?(@real_current_user || @current_user)`
    let terms_uid = login.real.as_ref().map(|r| r.user.id).unwrap_or(login.user.id);
    let account = db::find_account(pool, login_pseudonym.account_id)
        .await
        .map_err(crate::api::raised::db_err)?;
    let user = db::find_user(pool, terms_uid)
        .await
        .map_err(crate::api::raised::db_err)?
        .ok_or(Fallback::NOT_FOUND)?;
    let terms = super::check_require_acceptance_of_terms(
        pool,
        login_pseudonym.account_id,
        account.as_ref(),
        &user,
    )
    .await?;
    let mut res = Encoding::default().render(
        StatusCode::OK,
        json!({ "session_url": session_url, "requires_terms_acceptance": terms }),
    );
    crate::page::vary_accept(&parts, &mut res);
    Ok(res)
}

enum ParsedUri<'a> {
    Valid(SimpleUrl<'a>),
    Invalid,
}

struct SimpleUrl<'a> {
    scheme: Option<&'a str>,
    host: Option<&'a str>,
    before_query: &'a str,
    query: Option<&'a str>,
    fragment: Option<&'a str>,
}

/// Parses a URI like Ruby's `URI.parse`: rejects invalid URI characters
/// (`URI::InvalidURIError` -> 400), accepts relative or non-HTTP URIs as valid
/// so the caller returns `render_unauthorized_action` (403) instead of 400.
fn parse_uri(s: &str) -> ParsedUri<'_> {
    let ok = |c: char| c.is_ascii_alphanumeric() || "-._~:/?#[]@!$&'()*+,;=%".contains(c);
    if !s.chars().all(ok) {
        return ParsedUri::Invalid;
    }
    let (main, fragment) = match s.split_once('#') {
        Some((m, f)) => {
            if f.contains('#') {
                return ParsedUri::Invalid;
            }
            (m, Some(f))
        }
        None => (s, None),
    };
    let (before_query, query) = match main.split_once('?') {
        Some((b, q)) => (b, Some(q)),
        None => (main, None),
    };
    let Some((scheme, after_colon)) = before_query.split_once(':') else {
        // Relative URI (valid URI, not absolute -> unauthorized, not 400)
        return ParsedUri::Valid(SimpleUrl {
            scheme: None,
            host: None,
            before_query,
            query,
            fragment,
        });
    };
    let valid_scheme = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
    if !valid_scheme {
        // Could be a relative path containing ':' after '/' (e.g. "/a:b")
        if before_query.starts_with('/') {
            return ParsedUri::Valid(SimpleUrl {
                scheme: None,
                host: None,
                before_query,
                query,
                fragment,
            });
        }
        return ParsedUri::Invalid;
    }
    let Some(rest) = after_colon.strip_prefix("//") else {
        // Opaque/absolute non-hierarchical URI (e.g. mailto:foo)
        return ParsedUri::Valid(SimpleUrl {
            scheme: Some(scheme),
            host: None,
            before_query,
            query,
            fragment,
        });
    };
    let authority = rest.split('/').next().unwrap_or("");
    let hostport = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    let host = if hostport.starts_with('[') {
        match hostport.find(']') {
            Some(end) => {
                let after = &hostport[end + 1..];
                if !after.is_empty()
                    && !after
                        .strip_prefix(':')
                        .is_some_and(|p| p.bytes().all(|b| b.is_ascii_digit()))
                {
                    return ParsedUri::Invalid;
                }
                &hostport[..=end]
            }
            None => return ParsedUri::Invalid,
        }
    } else {
        match hostport.rsplit_once(':') {
            Some((h, port)) if port.bytes().all(|b| b.is_ascii_digit()) => h,
            Some(_) => return ParsedUri::Invalid,
            None => hostport,
        }
    };
    if !host.is_empty()
        && !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'[' | b']' | b':'))
    {
        return ParsedUri::Invalid;
    }
    ParsedUri::Valid(SimpleUrl {
        scheme: Some(scheme),
        host: (!host.is_empty()).then_some(host),
        before_query,
        query,
        fragment,
    })
}
