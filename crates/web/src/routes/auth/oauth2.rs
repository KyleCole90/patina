//! `OAuth2ProviderController` (`app/controllers/oauth2_provider_controller.rb`,
//! `lib/canvas/oauth/{provider,token,pkce,request_error,grant_types/*}.rb`):
//! - `GET    /login/oauth2/auth` (`auth`)
//! - `POST   /login/oauth2/accept` (`accept`)
//! - `GET    /login/oauth2/deny` (`deny`)
//! - `POST   /login/oauth2/token` (`token`)
//! - `DELETE /login/oauth2/token` (`destroy`)
//!
//! `GET /login/oauth2/confirm` handles authorization + `custom_csrf_token` session
//! setup and falls back to Rails for the ERB confirmation page.

use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use canvas_core::token as core_token;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::auth_rows::{self as db, AuthDeveloperKeyRow, NewAccessToken};
use canvas_policy::ids::AccountId;
use chrono::Duration;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{Fallback, Param, Params, json as api_json};
use crate::ctx::{Ctx, CtxError};
use crate::proxy;
use crate::redirect;
use crate::routes::auth::crypto::{canvas_slug, pkce_s256, random_hex, secure_compare};
use crate::routes::auth::redis_client::RedisClient;
use crate::routes::auth::session_cookie::{
    SessionHash, SessionVal, hash_get_str, hash_get_vec_str, marshal_str_array, marshal_sym_hash,
};
use crate::routes::auth::tokens::{mint_token_pair, parse_yaml_string_array};
use crate::routes::auth::{Outcome, eval_policy, parse_local_id};

const MAX_BODY: usize = 1 << 20;
const OOB_URI: &str = "urn:ietf:wg:oauth:2.0:oob";
const OAUTH2_REDIS_PREFIX: &str = "oauth2:";
const PKCE_REDIS_PREFIX: &str = "oauth2/pkce:";
const CODE_TTL_SECS: i64 = 600;

pub async fn auth(State(app): State<AppState>, req: Request) -> Response {
    run_oauth(app, req, auth_action).await
}

pub async fn accept(State(app): State<AppState>, req: Request) -> Response {
    run_oauth(app, req, accept_action).await
}

pub async fn deny(State(app): State<AppState>, req: Request) -> Response {
    run_oauth(app, req, deny_action).await
}

pub async fn token(State(app): State<AppState>, req: Request) -> Response {
    run_oauth(app, req, token_action).await
}

pub async fn destroy(State(app): State<AppState>, req: Request) -> Response {
    run_oauth(app, req, destroy_action).await
}

async fn run_oauth<F, Fut>(app: AppState, req: Request, handler: F) -> Response
where
    F: FnOnce(Ctx, axum::http::request::Parts, Params, String) -> Fut,
    Fut: std::future::Future<Output = Outcome>,
{
    let (parts, body) = req.into_parts();
    let Ok(bytes) = to_bytes(body, MAX_BODY).await else {
        return proxy::forward_parts(&app, parts, Body::empty(), "body too large").await;
    };
    let ctx = match Ctx::build(&app, &parts).await {
        Ok(c) => c,
        Err(CtxError::Unsupported(why)) => {
            return proxy::forward_parts(&app, parts, Body::from(bytes), why).await;
        }
        Err(e) => return e.into_response(),
    };
    let mut params = Params::from_query(parts.uri.query().unwrap_or(""));
    if !bytes.is_empty() {
        let ct = parts
            .headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if ct.starts_with("application/x-www-form-urlencoded") {
            params = params.with_form(&bytes);
        } else if ct.starts_with("application/json") {
            match serde_json::from_slice(&bytes) {
                Ok(Value::Object(map)) => params = params.with_json(map),
                _ => {
                    return proxy::forward_parts(&app, parts, Body::from(bytes), "invalid JSON body")
                        .await;
                }
            }
        } else {
            return proxy::forward_parts(&app, parts, Body::from(bytes), "non-form body").await;
        }
    }
    if params.malformed() {
        return proxy::forward_parts(&app, parts, Body::from(bytes), "malformed params").await;
    }

    let scheme = parts
        .headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("http");
    let host = parts
        .headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("localhost");
    let origin = format!("{scheme}://{host}");

    let parts_for_fallback = parts.clone();
    let result = handler(ctx, parts, params, origin).await;
    super::login::finish_web(&app, parts_for_fallback, Body::from(bytes), result).await
}

fn oauth_error_response(error: &str, description: &str, status: StatusCode) -> Response {
    let mut res = api_json::Encoding::default().render(
        status,
        json!({ "error": error, "error_description": description }),
    );
    if status == StatusCode::UNAUTHORIZED {
        res.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_static("Canvas OAuth 2.0"),
        );
    }
    res
}

fn plain_response(status: StatusCode, msg: &str) -> Response {
    let mut res = (status, msg.to_string()).into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    res
}

async fn load_valid_dev_key(
    pool: &canvas_db::PgPool,
    raw_client_id: Option<&str>,
) -> Result<Option<AuthDeveloperKeyRow>, Fallback> {
    let Some(raw) = raw_client_id.filter(|s| !s.trim().is_empty()) else {
        return Ok(None);
    };
    let Some(id) = parse_local_id(raw)? else {
        return Ok(None);
    };
    let key = db::find_developer_key(pool, id)
        .await
        .map_err(crate::api::raised::db_err)?;
    Ok(key.filter(|k| k.workflow_state == "active"))
}

async fn key_authorized_for_account(
    pool: &canvas_db::PgPool,
    key: &AuthDeveloperKeyRow,
    root_account_id: i64,
) -> Result<bool, Fallback> {
    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await
        .map_err(crate::api::raised::db_err)?
        .map(|a| a.id);
    let dk_lite = canvas_db::developer_keys::DeveloperKey {
        id: key.id,
        account_id: key.account_id,
        workflow_state: key.workflow_state.clone(),
        auto_expire_tokens: key.auto_expire_tokens,
        require_scopes: key.require_scopes,
    };
    let binding =
        canvas_db::developer_keys::binding_state(pool, &dk_lite, site_admin, &[root_account_id])
            .await
            .map_err(crate::api::raised::db_err)?;
    Ok(binding.as_deref() == Some("on")
        && key.workflow_state == "active"
        && key.account_id.is_none_or(|a| a == root_account_id))
}

fn redirect_uri_matches(key: &AuthDeveloperKeyRow, redirect_uri: &str) -> bool {
    if redirect_uri == OOB_URI {
        return true;
    }
    if redirect_uri.is_empty() {
        return false;
    }
    if key.redirect_uris.iter().any(|u| u == redirect_uri) {
        return true;
    }
    // Legacy `redirect_uri` column: same scheme + exact host or subdomain match
    let Some(ref self_uri) = key.redirect_uri else {
        return false;
    };
    let Some((s_scheme, s_host)) = parse_scheme_host(self_uri) else {
        return false;
    };
    let Some((o_scheme, o_host)) = parse_scheme_host(redirect_uri) else {
        return false;
    };
    s_scheme.eq_ignore_ascii_case(o_scheme)
        && (s_host.eq_ignore_ascii_case(o_host)
            || o_host
                .to_ascii_lowercase()
                .ends_with(&format!(".{}", s_host.to_ascii_lowercase())))
}

fn parse_scheme_host(url: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = url.split_once("://")?;
    if scheme.is_empty() {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit('@').next()?;
    let host = host_port.split(':').next()?;
    if host.is_empty() {
        return None;
    }
    Some((scheme, host))
}

pub(super) fn build_final_redirect(
    sess: &mut SessionHash,
    origin: &str,
    redirect_uri: &str,
    params: &[(&str, String)],
) -> String {
    sess.delete("oauth2");
    let mut sorted: Vec<(&str, &str)> = params
        .iter()
        .map(|(k, v)| (*k, v.as_str()))
        .collect();
    // Ruby `Hash#to_query` sorts keys lexicographically!
    sorted.sort_by_key(|(k, _)| *k);
    let qs: String = form_urlencoded::Serializer::new(String::new())
        .extend_pairs(sorted)
        .finish();
    if redirect_uri == OOB_URI {
        format!("{origin}/login/oauth2/auth?{qs}")
    } else if redirect_uri.contains('?') {
        format!("{redirect_uri}&{qs}")
    } else {
        format!("{redirect_uri}?{qs}")
    }
}

fn generate_code_in_redis(
    test_mode: bool,
    user_id: i64,
    real_user_id: Option<i64>,
    client_id: &str,
    scopes: &[String],
    purpose: Option<&str>,
    remember_access: bool,
    code_challenge: Option<&str>,
    code_challenge_method: Option<&str>,
) -> Result<String, Fallback> {
    let mut redis = RedisClient::connect_or_raise(test_mode)?;
    let code = random_hex(64);
    let payload = json!({
        "user": user_id,
        "real_user": real_user_id,
        "client_id": client_id,
        "scopes": scopes,
        "purpose": purpose,
        "remember_access": remember_access,
    });
    redis
        .setex(
            &format!("{OAUTH2_REDIS_PREFIX}{code}"),
            CODE_TTL_SECS,
            &payload.to_string(),
        )
        .map_err(|e| e.raised(test_mode))?;
    if let (Some(ch), Some(method)) = (code_challenge, code_challenge_method)
        && method == "S256"
        && !ch.is_empty()
    {
        redis
            .setex(&format!("{PKCE_REDIS_PREFIX}{code}"), CODE_TTL_SECS, ch)
            .map_err(|e| e.raised(test_mode))?;
    }
    Ok(code)
}

/// Called by `login::canvas_create_action` when `session[:oauth2]` is present after login!
pub async fn confirmation_redirect_after_login(
    ctx: &Ctx,
    sess: &mut SessionHash,
    oauth2_val: &SessionVal,
    user_id: i64,
    origin: &str,
) -> Result<String, Fallback> {
    let pool = ctx.app.db.default_pool();
    let client_id = hash_get_str(oauth2_val, "client_id").unwrap_or_default();
    let redirect_uri = hash_get_str(oauth2_val, "redirect_uri").unwrap_or_default();
    let scopes = hash_get_vec_str(oauth2_val, "scopes");
    let purpose = hash_get_str(oauth2_val, "purpose");
    let state = hash_get_str(oauth2_val, "state");
    let code_challenge = hash_get_str(oauth2_val, "code_challenge");
    let code_challenge_method = hash_get_str(oauth2_val, "code_challenge_method");

    let key = load_valid_dev_key(pool, Some(&client_id)).await?;
    let auto_authorized = if redirect_uri == OOB_URI {
        false
    } else if let Some(ref k) = key {
        k.trusted.unwrap_or(false)
            || find_reusable_token(pool, user_id, k, &scopes, purpose.as_deref(), None, ctx.clock.now_naive())
                .await?
                .is_some()
    } else {
        false
    };

    if auto_authorized {
        let code = generate_code_in_redis(
            ctx.app.test_mode,
            user_id,
            None,
            &client_id,
            &scopes,
            purpose.as_deref(),
            false,
            code_challenge.as_deref(),
            code_challenge_method.as_deref(),
        )?;
        let mut q = vec![("code", code)];
        if let Some(st) = state {
            q.push(("state", st));
        }
        Ok(build_final_redirect(sess, origin, &redirect_uri, &q))
    } else {
        Ok(format!("{origin}/login/oauth2/confirm"))
    }
}

// ============================================================================
// GET /login/oauth2/auth
// ============================================================================

/// `oauth2_provider#auth` with `code` or `error`: the out-of-band failsafe
/// page (`auth.html.erb`) in the application layout, for anyone (the action
/// skips `require_user` but not `require_reacceptance_of_terms`).
async fn oob_page(ctx: Ctx, parts: &axum::http::request::Parts) -> Outcome {
    let mut req = crate::page::Req::from_parts(ctx, parts);
    req.ctx.localized = true;
    if crate::session::requires_terms(&req, &parts.method) {
        return crate::session::terms_required(req).await;
    }
    if let Some(res) = crate::routes::career_redirect(&req, &parts.headers).await? {
        return Ok(res);
    }
    let loaded_flash = req.ctx.session.as_ref().is_some_and(|s| s.flash.is_some());
    let shell = if req.ctx.login.is_some() {
        crate::page::Shell::load(&req).await?
    } else {
        crate::page::Shell::load_anonymous(&req).await?
    };
    let msg = crate::redirect::html_escape(&crate::i18n::t(
        &shell.locale,
        "oauth2_provider.auth.oauth2_complete",
        "The application has finished the login workflow, and should reactivate shortly.",
        &[],
    ));
    let page = crate::page::Page {
        content: format!("\n{msg}\n"),
        js_env_from_view: true,
        ..Default::default()
    };
    let mut res = crate::page::render(&req, &shell, page).await?;
    // the layout shows the flash; the session commits its discard
    if loaded_flash && res.extensions().get::<crate::page::FlashSwept>().is_none() {
        res.extensions_mut().insert(crate::session_sync::SweepFlash);
    }
    Ok(res)
}

async fn auth_action(
    ctx: Ctx,
    parts: axum::http::request::Parts,
    params: Params,
    origin: String,
) -> Outcome {
    if params.get("code").is_some() || params.get("error").is_some() {
        return oob_page(ctx, &parts).await;
    }

    let pool = ctx.app.db.default_pool();
    let client_id = params.get("client_id").unwrap_or("");
    let redirect_uri = params.get("redirect_uri").unwrap_or("");
    let scopes_raw = params
        .get("scope")
        .or_else(|| params.get("scopes"))
        .unwrap_or("");
    let scopes: Vec<String> = scopes_raw
        .split_whitespace()
        .map(str::to_string)
        .collect();
    let purpose = params.get("purpose").map(str::to_string);
    let code_challenge = params.get("code_challenge").map(str::to_string);
    let code_challenge_method = params.get("code_challenge_method").map(str::to_string);

    let Some(key) = load_valid_dev_key(pool, Some(client_id)).await? else {
        return Ok(oauth_error_response(
            "invalid_client",
            "unknown client",
            StatusCode::UNAUTHORIZED,
        ));
    };
    if !redirect_uri_matches(&key, redirect_uri) {
        return Ok(oauth_error_response(
            "invalid_request",
            "redirect_uri does not match client settings",
            StatusCode::BAD_REQUEST,
        ));
    }

    let cookie_key = &ctx.app.cookie_key;
    let now_ts = ctx.clock.now().timestamp();
    let now = ctx.clock.now_naive();
    let mut sess = SessionHash::from_headers(cookie_key, &parts.headers, now_ts);

    let mut oauth_entries: Vec<(&str, SessionVal)> = vec![
        ("client_id", SessionVal::str_utf8(client_id)),
        ("redirect_uri", SessionVal::str_utf8(redirect_uri)),
        ("scopes", marshal_str_array(&scopes)),
        (
            "purpose",
            purpose
                .as_deref()
                .map_or(SessionVal::Nil, SessionVal::str_utf8),
        ),
        (
            "code_challenge",
            code_challenge
                .as_deref()
                .map_or(SessionVal::Nil, SessionVal::str_utf8),
        ),
        (
            "code_challenge_method",
            code_challenge_method
                .as_deref()
                .map_or(SessionVal::Nil, SessionVal::str_utf8),
        ),
    ];
    let state = params.get("state").map(str::to_string);
    if let Some(ref st) = state {
        oauth_entries.push(("state", SessionVal::str_utf8(st)));
    }
    if let Some(nonce) = params.get("nonce") {
        oauth_entries.push(("nonce", SessionVal::str_utf8(nonce)));
    }
    sess.set("oauth2", marshal_sym_hash(oauth_entries));

    let send_redirect = |sess: &mut SessionHash, target: &str| {
        let mut res = redirect::found(target);
        res.headers_mut()
            .append(header::SET_COOKIE, sess.to_set_cookie(cookie_key, now_ts));
        Ok(res)
    };

    // Scope validation if key requires scopes
    if key.require_scopes {
        let key_scopes = parse_yaml_string_array(key.scopes.as_deref());
        let missing: Vec<&str> = scopes
            .iter()
            .filter(|s| !key_scopes.contains(s))
            .map(String::as_str)
            .collect();
        if scopes.is_empty() || !missing.is_empty() {
            let desc = format!(
                "A requested scope is invalid, unknown, malformed, or exceeds the scope granted by the resource owner. The following scopes were requested, but not granted: {}",
                to_sentence(&missing)
            );
            let mut q = vec![
                ("error", "invalid_scope".to_string()),
                ("error_description", desc),
            ];
            if let Some(ref st) = state {
                q.push(("state", st.clone()));
            }
            let target = build_final_redirect(&mut sess, &origin, redirect_uri, &q);
            return send_redirect(&mut sess, &target);
        }
    }

    // Account authorization check
    if !key_authorized_for_account(pool, &key, ctx.domain_root_account.id).await? {
        let mut q = vec![
            ("error", "unauthorized_client".to_string()),
            (
                "error_description",
                "Client does not have access to the specified Canvas account.".to_string(),
            ),
        ];
        if let Some(ref st) = state {
            q.push(("state", st.clone()));
        }
        let target = build_final_redirect(&mut sess, &origin, redirect_uri, &q);
        return send_redirect(&mut sess, &target);
    }

    // response_type == "code"
    if params.get("response_type") != Some("code") {
        let mut q = vec![
            ("error", "unsupported_response_type".to_string()),
            (
                "error_description",
                "Only response_type=code is permitted".to_string(),
            ),
        ];
        if let Some(ref st) = state {
            q.push(("state", st.clone()));
        }
        let target = build_final_redirect(&mut sess, &origin, redirect_uri, &q);
        return send_redirect(&mut sess, &target);
    }

    let mut force_login = params.get("force_login").is_some();
    match params.get("prompt") {
        None => {}
        Some("none") => {
            let Some(ref login) = ctx.login else {
                let mut q = vec![
                    ("error", "login_required".to_string()),
                    (
                        "error_description",
                        "prompt=none but there is no current session".to_string(),
                    ),
                ];
                if let Some(ref st) = state {
                    q.push(("state", st.clone()));
                }
                let target = build_final_redirect(&mut sess, &origin, redirect_uri, &q);
                return send_redirect(&mut sess, &target);
            };
            let real_id = login.real.as_ref().map(|r| r.user.id);
            let auto_ok = redirect_uri != OOB_URI
                && (key.trusted.unwrap_or(false)
                    || find_reusable_token(
                        pool,
                        login.user.id,
                        &key,
                        &scopes,
                        purpose.as_deref(),
                        real_id,
                        now,
                    )
                    .await?
                    .is_some());
            if !auto_ok {
                let mut q = vec![
                    ("error", "interaction_required".to_string()),
                    (
                        "error_description",
                        "prompt=none but a token cannot be granted without user interaction"
                            .to_string(),
                    ),
                ];
                if let Some(ref st) = state {
                    q.push(("state", st.clone()));
                }
                let target = build_final_redirect(&mut sess, &origin, redirect_uri, &q);
                return send_redirect(&mut sess, &target);
            }
            let code = generate_code_in_redis(
                ctx.app.test_mode,
                login.user.id,
                real_id.or(Some(login.user.id)),
                client_id,
                &scopes,
                purpose.as_deref(),
                false,
                code_challenge.as_deref(),
                code_challenge_method.as_deref(),
            )?;
            let mut q = vec![("code", code)];
            if let Some(ref st) = state {
                q.push(("state", st.clone()));
            }
            let target = build_final_redirect(&mut sess, &origin, redirect_uri, &q);
            return send_redirect(&mut sess, &target);
        }
        Some("login") => {
            force_login = true;
        }
        Some(_) => {
            let mut q = vec![
                ("error", "unsupported_prompt_type".to_string()),
                (
                    "error_description",
                    "prompt must be \"none\" (or omitted)".to_string(),
                ),
            ];
            if let Some(ref st) = state {
                q.push(("state", st.clone()));
            }
            let target = build_final_redirect(&mut sess, &origin, redirect_uri, &q);
            return send_redirect(&mut sess, &target);
        }
    }

    if let Some(ref login) = ctx.login
        && login.pseudonym.is_some()
        && !force_login
    {
        let real_id = login.real.as_ref().map(|r| r.user.id);
        let auto_ok = redirect_uri != OOB_URI
            && (key.trusted.unwrap_or(false)
                || find_reusable_token(
                    pool,
                    login.user.id,
                    &key,
                    &scopes,
                    purpose.as_deref(),
                    real_id,
                    now,
                )
                .await?
                .is_some());
        if auto_ok {
            let code = generate_code_in_redis(
                ctx.app.test_mode,
                login.user.id,
                real_id.or(Some(login.user.id)),
                client_id,
                &scopes,
                purpose.as_deref(),
                false,
                code_challenge.as_deref(),
                code_challenge_method.as_deref(),
            )?;
            let mut q = vec![("code", code)];
            if let Some(ref st) = state {
                q.push(("state", st.clone()));
            }
            let target = build_final_redirect(&mut sess, &origin, redirect_uri, &q);
            return send_redirect(&mut sess, &target);
        }
        return send_redirect(&mut sess, &format!("{origin}/login/oauth2/confirm"));
    }

    // Not logged in (or force_login): redirect to `/login` preserving permitted params
    let mut login_q: Vec<(String, String)> = Vec::new();
    if let Some(v) = params.get("authentication_provider") {
        login_q.push(("authentication_provider".into(), v.into()));
    }
    if let Some(v) = params.get("canvas_login") {
        login_q.push(("canvas_login".into(), v.into()));
    }
    if force_login {
        let v = params.get("force_login").unwrap_or("true");
        login_q.push(("force_login".into(), v.into()));
    }
    if let Some(uid) = params.get("unique_id") {
        login_q.push(("pseudonym_session[unique_id]".into(), uid.into()));
    }
    let target = if login_q.is_empty() {
        format!("{origin}/login")
    } else {
        let qs: String = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(login_q)
            .finish();
        format!("{origin}/login?{qs}")
    };
    send_redirect(&mut sess, &target)
}

// ============================================================================
// POST /login/oauth2/accept
// ============================================================================

async fn accept_action(
    ctx: Ctx,
    parts: axum::http::request::Parts,
    params: Params,
    origin: String,
) -> Outcome {
    let cookie_key = &ctx.app.cookie_key;
    let now_ts = ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(cookie_key, &parts.headers, now_ts);

    let Some(oauth2_val) = sess.get("oauth2").cloned() else {
        return Ok(plain_response(
            StatusCode::BAD_REQUEST,
            "Invalid or missing session for oauth",
        ));
    };
    let Some(expected_csrf) = hash_get_str(&oauth2_val, "custom_csrf_token").filter(|s| !s.is_empty())
    else {
        return Ok(plain_response(
            StatusCode::BAD_REQUEST,
            "Missing custom CSRF token",
        ));
    };
    let submitted_csrf = params.get("custom_csrf_token").unwrap_or("");
    if !secure_compare(expected_csrf.as_bytes(), submitted_csrf.as_bytes()) {
        return Ok(plain_response(
            StatusCode::BAD_REQUEST,
            "Invalid custom CSRF token",
        ));
    }

    let Some(ref login) = ctx.login else {
        return Ok(plain_response(
            StatusCode::UNAUTHORIZED,
            "Authentication required",
        ));
    };
    let real_id = login.real.as_ref().map(|r| r.user.id).or(Some(login.user.id));

    let client_id = hash_get_str(&oauth2_val, "client_id").unwrap_or_default();
    let redirect_uri = hash_get_str(&oauth2_val, "redirect_uri").unwrap_or_default();
    let scopes = hash_get_vec_str(&oauth2_val, "scopes");
    let purpose = hash_get_str(&oauth2_val, "purpose");
    let state = hash_get_str(&oauth2_val, "state");
    let code_challenge = hash_get_str(&oauth2_val, "code_challenge");
    let code_challenge_method = hash_get_str(&oauth2_val, "code_challenge_method");
    let remember_access = params.boolean("remember_access");

    let code = generate_code_in_redis(
        ctx.app.test_mode,
        login.user.id,
        real_id,
        &client_id,
        &scopes,
        purpose.as_deref(),
        remember_access,
        code_challenge.as_deref(),
        code_challenge_method.as_deref(),
    )?;

    let mut q = vec![("code", code)];
    if let Some(st) = state {
        q.push(("state", st));
    }
    let target = build_final_redirect(&mut sess, &origin, &redirect_uri, &q);
    let mut res = redirect::found(&target);
    res.headers_mut()
        .append(header::SET_COOKIE, sess.to_set_cookie(cookie_key, now_ts));
    Ok(res)
}

// ============================================================================
// GET /login/oauth2/deny
// ============================================================================

async fn deny_action(
    ctx: Ctx,
    parts: axum::http::request::Parts,
    _params: Params,
    origin: String,
) -> Outcome {
    let deny_post_only = eval_policy(&ctx, &[], &[ctx.domain_root_account.id], |p| {
        p.feature_enabled(AccountId(ctx.domain_root_account.id), "oauth2_deny_post")
    })
    .await?;
    if deny_post_only && parts.method == axum::http::Method::GET {
        return Ok(plain_response(
            StatusCode::METHOD_NOT_ALLOWED,
            "This endpoint requires a POST request",
        ));
    }
    let cookie_key = &ctx.app.cookie_key;
    let now_ts = ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(cookie_key, &parts.headers, now_ts);
    let Some(oauth2_val) = sess.get("oauth2").cloned() else {
        return Ok(plain_response(
            StatusCode::BAD_REQUEST,
            "Invalid or missing session for oauth",
        ));
    };
    let redirect_uri = hash_get_str(&oauth2_val, "redirect_uri").unwrap_or_default();
    let mut q = vec![("error", "access_denied".to_string())];
    if let Some(st) = hash_get_str(&oauth2_val, "state") {
        q.push(("state", st));
    }
    let target = build_final_redirect(&mut sess, &origin, &redirect_uri, &q);
    let mut res = redirect::found(&target);
    res.headers_mut()
        .append(header::SET_COOKIE, sess.to_set_cookie(cookie_key, now_ts));
    Ok(res)
}

// ============================================================================
// POST /login/oauth2/token
// ============================================================================

/// ClientCredentials uses the form fields even when HTTP Basic is present.
/// A JWT assertion selects the key by subject, but cannot authorize a grant
/// until its signature, audience and timestamps have all been checked.
async fn client_credentials(ctx: &Ctx, params: &Params, origin: &str) -> Outcome {
    use crate::page::services_jwt;
    use crate::routes::lti::crypto::{decode_jwt_unverified, sign_jwt_hs256};
    let pool = ctx.app.db.default_pool();
    let invalid = |message: &str| oauth_error_response("invalid_request", message, StatusCode::BAD_REQUEST);
    let assertion = if params.get("client_assertion_type") == Some("urn:ietf:params:oauth:client-assertion-type:jwt-bearer") {
        let raw = params.get("client_assertion")
            .ok_or_else(|| Fallback::raised("NoMethodError", "undefined method 'count' for nil".into()))?;
        let (header, claims) = decode_jwt_unverified(raw).map_err(|e| {
            let (class, message) = e.rails_category_and_message();
            Fallback::raised(class, message.into())
        })?;
        Some((raw, header, claims))
    } else {
        None
    };
    let subject = match &assertion {
        Some((_, _, claims)) => claims.get("sub").cloned().unwrap_or(Value::Null),
        None => params.value("client_id").map(Param::to_json).unwrap_or(Value::Null),
    };
    let raw_id = match &subject {
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        _ => String::new(),
    };
    // Provider#client_id_is_valid? requires a signed 64-bit integer.
    let key = match raw_id.trim().parse::<i64>().ok() {
        Some(id) => canvas_db::dev_keys_store::find(pool, id).await.map_err(crate::api::raised::db_err)?,
        None => None,
    };
    let Some(key) = key.filter(|k| k.workflow_state == "active") else {
        return Ok(oauth_error_response("invalid_client", "unknown client", StatusCode::UNAUTHORIZED));
    };
    let now = ctx.clock.now().timestamp();
    let audience = format!("{origin}/login/oauth2/token");
    let host = origin.split_once("://").map_or(origin, |(_, h)| h);
    let mut service = None;
    let mut token_audience = json!(audience);
    if let Some((token, header, claims)) = assertion {
        use super::oidc_jwks::{parse_set, verify, Verified};
        let verified = if let Some(url) = key.public_jwk_url.as_deref().filter(|s| !s.trim().is_empty()) {
            // No cache: revoked keys must stop authorizing new tokens immediately.
            let response = match crate::canvas_http::get(url, 3, ctx.app.test_mode).await {
                Ok(response) => response,
                Err(e) => {
                    let (class, message) = crate::canvas_http::ruby_error(&e, url);
                    if class.starts_with("CanvasHttp::") || class == "EOFError" {
                        return Ok(invalid(&format!("JWK Error: {message}")));
                    }
                    return Err(Fallback::raised(class, message));
                }
            };
            let Some(keys) = parse_set(&String::from_utf8_lossy(&response.body)) else {
                return Ok(invalid("JWK Error: Invalid JSON"));
            };
            verify(token, &header, &keys)
        } else if let Some(mut jwk) = key.public_jwk.as_deref().and_then(|s| serde_json::from_str::<Map<String, Value>>(s).ok()) {
            if header.get("alg").and_then(Value::as_str) != Some("RS256") {
                return Ok(invalid("JWS signature invalid."));
            }
            // A single configured key has no kid lookup.
            let mut selected = header.clone();
            selected["kid"] = json!("configured");
            jwk.insert("kid".into(), json!("configured"));
            verify(token, &selected, &[jwk])
        } else {
            return Ok(invalid("JWS signature invalid."));
        };
        if verified != Verified::Ok {
            return Ok(invalid("JWS signature invalid."));
        }
        let domain = crate::security_yml::oidc_auth_domain(host);
        token_audience = json!([audience, domain]);
        let errors = services_jwt::validate_claims(claims.as_object().expect("JWT object"), &[&audience, &domain], now, "sub", "jti", true);
        if !errors.is_empty() {
            return Ok(invalid(&errors.join(" | ")));
        }
    } else {
        let secret_ok = match (key.api_key.as_deref(), params.get("client_secret")) {
            (Some(expected), Some(given)) => secure_compare(expected.as_bytes(), given.as_bytes()),
            _ => false,
        };
        if !secret_ok {
            return Ok(oauth_error_response("invalid_client", "invalid client", StatusCode::UNAUTHORIZED));
        }
        if key.authorized_flows.iter().any(|s| s == "service_user_client_credentials") {
            service = db::service_user(pool, key.id).await.map_err(crate::api::raised::db_err)?;
        }
        if let Some((_, _, state, _)) = &service {
            if crate::routes::lti::dev_key_test_cluster_blocked(pool, key.test_cluster_only).await? {
                return Ok(invalid("Unknown client_id"));
            }
            if state == "deleted" {
                return Ok(invalid("No active service"));
            }
        } else if key.client_credentials_audience.as_deref() != Some("external") {
            return Ok(invalid("assertion method not supported for this grant_type"));
        }
    }
    let scopes: Vec<_> = params.get("scope").or_else(|| params.get("scopes")).unwrap_or("").split_ascii_whitespace().collect();
    let allowed = parse_yaml_string_array(key.scopes.as_deref());
    let missing: Vec<_> = scopes.iter().copied().filter(|s| !allowed.iter().any(|a| a == s)).collect();
    if !missing.is_empty() || (scopes.is_empty() && (service.is_none() || key.require_scopes)) {
        let desc = format!(
            "A requested scope is invalid, unknown, malformed, or exceeds the scope granted by the resource owner. The following scopes were requested, but not granted: {}",
            to_sentence(&missing)
        );
        return Ok(oauth_error_response("invalid_scope", &desc, StatusCode::BAD_REQUEST));
    }
    let body = if let Some((user, uuid, _, internal)) = service {
        let base = crate::session_sync::global_base(pool).await.map_err(crate::api::raised::db_err)?;
        let account = canvas_db::accounts::uuid(pool, ctx.domain_root_account.id).await.map_err(crate::api::raised::db_err)?.unwrap_or_default();
        let mint = crate::inst_access::MintParams {
            user_uuid: &uuid, account_uuid: &account, canvas_domain: host,
            real_user_uuid: None, real_user_shard_id: None, user_global_id: base + user,
            real_user_global_id: None, region: None, now, unencrypted: true,
        };
        let token = crate::inst_access::mint_for_client(Some(pool), ctx.app.test_mode, &mint, Some((base + key.id, internal)))
            .await.map_err(|e| match e {
                crate::inst_access::MintError::Config(msg) => Fallback::raised("InstAccess::ConfigError", msg.into()),
                crate::inst_access::MintError::Argument(msg) => Fallback::raised("ArgumentError", msg.into()),
            })?;
        json!({"access_token":token, "token_type":"Bearer", "expires_in":3600})
    } else {
        let scope = scopes.join(" ");
        let mut claims = json!({
            "iss": crate::security_yml::lti_iss(), "sub": subject, "aud": token_audience, "iat": now,
            "exp": now + 3600, "jti": services_jwt::random_uuid_v4(), "scopes": scope,
        });
        if let Some(id) = key.account_id {
            let uuid = canvas_db::accounts::uuid(pool, id).await.map_err(crate::api::raised::db_err)?;
            claims["canvas.instructure.com"] = json!({"account_uuid": uuid});
        }
        let token = if key.client_credentials_audience.as_deref() == Some("external")
            && let Some((rsa, kid)) = services_jwt::load_signing_key(pool, ctx.app.test_mode, "oauth2-asymmetric").await?
        {
            crate::inst_access::sign_rs256_jws(&claims, &rsa, kid.as_deref())
                .map_err(|e| Fallback::raised("OpenSSL::PKey::RSAError", e.to_string()))?
        } else {
            sign_jwt_hs256(&claims, crate::security_yml::jwt_encryption_key()?)
        };
        json!({"access_token":token, "token_type":"Bearer", "expires_in":3600, "scope":scope})
    };
    let mut response = api_json::Encoding::default().render(StatusCode::OK, body);
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    Ok(response)
}

async fn token_action(
    ctx: Ctx,
    parts: axum::http::request::Parts,
    params: Params,
    _origin: String,
) -> Outcome {
    let (basic_user, basic_pass) = parts
        .headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(parse_basic_auth)
        .unwrap_or((None, None));

    let client_id = params
        .get("client_id")
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or(basic_user);
    let client_secret = params
        .get("client_secret")
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or(basic_pass);

    let grant_type = match params.get("grant_type") {
        Some(gt) => gt,
        None => {
            if params.get("code").is_some() {
                "authorization_code"
            } else {
                "__UNSUPPORTED_PLACEHOLDER__"
            }
        }
    };

    if grant_type == "client_credentials" {
        let result = client_credentials(&ctx, &params, &_origin).await;
        if result.is_err() {
            crate::after_write::note_error_at(crate::page::error_pages::ErrorAt { before_format: true, ..Default::default() });
        } else if ctx.session_cookie.is_none()
            && let Some(rc) = parts.extensions.get::<crate::request_context::RequestContext>()
        {
            rc.forget_session_id();
        }
        return result;
    }
    if grant_type != "authorization_code" && grant_type != "refresh_token" {
        return Ok(oauth_error_response(
            "unsupported_grant_type",
            "The grant_type you requested is not currently supported",
            StatusCode::BAD_REQUEST,
        ));
    }

    let pool = ctx.app.db.default_pool();
    let Some(key) = load_valid_dev_key(pool, client_id.as_deref()).await? else {
        return Ok(oauth_error_response(
            "invalid_client",
            "unknown client",
            StatusCode::UNAUTHORIZED,
        ));
    };

    let use_pkce = grant_type == "authorization_code" && params.value("code_verifier").is_some();
    let allow_public = grant_type == "refresh_token" || use_pkce;

    let public_without_secret =
        allow_public && key.is_public_client() && client_secret.as_deref().unwrap_or("").is_empty();
    if !public_without_secret {
        let expected = key.api_key.as_deref().unwrap_or("");
        let given = client_secret.as_deref().unwrap_or("");
        if expected.is_empty() || !secure_compare(expected.as_bytes(), given.as_bytes()) {
            return Ok(oauth_error_response(
                "invalid_client",
                "invalid client",
                StatusCode::UNAUTHORIZED,
            ));
        }
    }

    let now_dt = ctx.clock.now();
    let now = now_dt.naive_utc();
    let enc_key = &ctx.app.encryption_keys[0];

    if grant_type == "authorization_code" {
        let Some(code) = params.get("code") else {
            return Ok(oauth_error_response(
                "invalid_request",
                "You must provide the code parameter when using the authorization_code grant type",
                StatusCode::BAD_REQUEST,
            ));
        };

        let mut redis = RedisClient::connect_or_raise(ctx.app.test_mode)?;

        if use_pkce {
            let pkce_key = format!("{PKCE_REDIS_PREFIX}{code}");
            let challenge = redis.get(&pkce_key).ok().flatten();
            let _ = redis.del(&pkce_key);
            let verifier = params.get("code_verifier").unwrap_or("");
            let ok = challenge.is_some_and(|ch| {
                let computed = pkce_s256(verifier);
                secure_compare(computed.as_bytes(), ch.as_bytes())
            });
            if !ok {
                return Ok(oauth_error_response(
                    "invalid_grant",
                    "The provided authorization grant is invalid, expired, revoked, does not match the redirection URI used in the authorization request, or was issued to another client.",
                    StatusCode::BAD_REQUEST,
                ));
            }
        }

        let code_key = format!("{OAUTH2_REDIS_PREFIX}{code}");
        let raw_code_data = redis.get(&code_key).ok().flatten();
        let Some(code_json) = raw_code_data
            .as_deref()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .filter(|v| v.as_object().is_some_and(|o| !o.is_empty()))
        else {
            return Ok(oauth_error_response(
                "invalid_grant",
                "authorization_code not found",
                StatusCode::BAD_REQUEST,
            ));
        };

        let stored_client_id = code_json
            .get("client_id")
            .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
            .unwrap_or(-1);
        if stored_client_id != key.id {
            return Ok(oauth_error_response(
                "invalid_grant",
                "incorrect client",
                StatusCode::BAD_REQUEST,
            ));
        }

        // `User.find(code_data["user"])`: nil or unknown raise RecordNotFound
        let Some(user_id) = code_json
            .get("user")
            .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
        else {
            return Err(Fallback::NOT_FOUND);
        };
        let real_user_id_raw = code_json.get("real_user").and_then(Value::as_i64);
        let real_user_id = real_user_id_raw.filter(|&rid| rid != user_id);
        let scopes: Vec<String> = code_json
            .get("scopes")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let purpose = code_json
            .get("purpose")
            .and_then(Value::as_str)
            .map(str::to_string);
        let remember_access = code_json
            .get("remember_access")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let replace_tokens = params.boolean("replace_tokens") || key.replace_tokens.unwrap_or(false);

        let user = db::find_user(pool, user_id)
            .await
            .map_err(crate::api::raised::db_err)?
            .ok_or(Fallback::NOT_FOUND)?;
        let real_user = if let Some(rid) = real_user_id {
            db::find_user(pool, rid)
                .await
                .map_err(crate::api::raised::db_err)?
        } else {
            None
        };

        // Check reusable token
        let reusable = find_reusable_token(
            pool,
            user_id,
            &key,
            &scopes,
            purpose.as_deref(),
            real_user_id,
            now,
        )
        .await?;

        let is_userinfo_only = scopes_match(&scopes, &["userinfo"]);

        let (full_token, plain_refresh, expires_at) = if let Some(tok) = reusable {
            if is_userinfo_only {
                (None, None, tok.expires_at)
            } else {
                let plain = canvas_slug(None, 64);
                let crypted = core_token::hashed(&plain, enc_key);
                let hint = plain[..5].to_string();
                let new_exp = if key.auto_expire_tokens {
                    Some(now + Duration::hours(1))
                } else {
                    tok.expires_at
                };
                let _ = db::update_access_token(
                    pool,
                    tok.id,
                    user_id,
                    tok.purpose.as_deref(),
                    tok.permanent_expires_at,
                    new_exp,
                    tok.scopes.as_deref(),
                    &tok.workflow_state,
                    Some(&crypted),
                    Some(&hint),
                    None,
                    now,
                )
                .await
                .map_err(crate::api::Fallback::after_write)?;
                (Some(plain), None, new_exp)
            }
        } else {
            if replace_tokens {
                let _ = db::soft_delete_tokens_for_dev_key(pool, user_id, key.id, now).await;
            }
            let (plain, crypted, hint, refresh, crypted_refresh) = mint_token_pair(enc_key);
            let eff_purpose = purpose
                .as_deref()
                .filter(|s| !s.is_empty())
                .or(key.name.as_deref())
                .unwrap_or("OAuth2");
            let scopes_yaml = if scopes.is_empty() {
                None
            } else {
                let arr = Yaml::Array(scopes.iter().cloned().map(Yaml::Str).collect());
                Some(yaml::encode(&arr))
            };
            let expires_at = if key.auto_expire_tokens {
                Some(now + Duration::hours(1))
            } else {
                None
            };
            let permanent_expires_at = if key.is_public_client() {
                let mins: f64 = canvas_db::settings::get(pool, "public_client_token_ttl")
                    .await
                    .ok()
                    .flatten()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(120.0);
                Some(now + Duration::seconds((mins * 60.0) as i64))
            } else {
                None
            };
            db::insert_access_token(
                pool,
                &NewAccessToken {
                    developer_key_id: key.id,
                    user_id,
                    real_user_id,
                    root_account_id: key.root_account_id,
                    workflow_state: "active",
                    purpose: Some(eff_purpose),
                    crypted_token: &crypted,
                    token_hint: &hint,
                    crypted_refresh_token: &crypted_refresh,
                    scopes: scopes_yaml.as_deref(),
                    remember_access: Some(remember_access),
                    expires_at,
                    permanent_expires_at,
                    now,
                },
            )
            .await
            .map_err(crate::api::Fallback::after_write)?;

            if is_userinfo_only {
                (None, None, expires_at)
            } else {
                (Some(plain), Some(refresh), expires_at)
            }
        };

        let _ = redis.del(&code_key);
        let body = oauth_token_response_json(
            pool,
            &user,
            real_user.as_ref(),
            &key,
            full_token.as_deref(),
            plain_refresh.as_deref(),
            expires_at,
            now_dt.timestamp(),
        )
        .await
        .map_err(crate::api::Fallback::after_write)?;
        Ok(api_json::Encoding::default().render(StatusCode::OK, body))
    } else {
        // refresh_token grant
        let Some(refresh_tok) = params.get("refresh_token").filter(|s| !s.is_empty()) else {
            return Ok(oauth_error_response(
                "invalid_request",
                "You must provide the refresh_token parameter when using the refresh_token grant type",
                StatusCode::BAD_REQUEST,
            ));
        };
        let hashes: Vec<String> = ctx
            .app
            .encryption_keys
            .iter()
            .map(|k| core_token::hashed(refresh_tok, k))
            .collect();
        let Some(tok) = db::find_access_token_by_crypted_refresh(pool, &hashes)
            .await
            .map_err(crate::api::Fallback::after_write)?
        else {
            return Ok(oauth_error_response(
                "invalid_grant",
                "refresh_token not found",
                StatusCode::BAD_REQUEST,
            ));
        };
        // Check usable for refresh: not expired, not pending
        if tok.workflow_state == "pending" || tok.permanent_expires_at.is_some_and(|t| t < now) {
            return Ok(oauth_error_response(
                "invalid_grant",
                "refresh_token not found",
                StatusCode::BAD_REQUEST,
            ));
        }
        if tok.developer_key_id != key.id {
            return Ok(oauth_error_response(
                "invalid_grant",
                "incorrect client",
                StatusCode::BAD_REQUEST,
            ));
        }
        let Some(user_id) = tok.user_id else {
            return Ok(oauth_error_response(
                "invalid_grant",
                "refresh_token not found",
                StatusCode::BAD_REQUEST,
            ));
        };
        let user = db::find_user(pool, user_id)
            .await
            .map_err(crate::api::Fallback::after_write)?
            .ok_or(crate::api::Fallback::AFTER_WRITE)?;
        let real_user = if let Some(rid) = tok.real_user_id {
            db::find_user(pool, rid)
                .await
                .map_err(crate::api::Fallback::after_write)?
        } else {
            None
        };

        let new_plain = canvas_slug(None, 64);
        let new_crypted = core_token::hashed(&new_plain, enc_key);
        let new_hint = new_plain[..5].to_string();
        let new_expires_at = if key.auto_expire_tokens {
            Some(now + Duration::hours(1))
        } else {
            tok.expires_at
        };

        let (new_perm_exp, new_plain_refresh, new_crypted_refresh) = if key.is_public_client() {
            let mins: f64 = canvas_db::settings::get(pool, "public_client_token_ttl")
                .await
                .ok()
                .flatten()
                .and_then(|s| s.parse().ok())
                .unwrap_or(120.0);
            let r = canvas_slug(None, 64);
            let cr = core_token::hashed(&r, enc_key);
            (
                Some(now + Duration::seconds((mins * 60.0) as i64)),
                Some(r),
                Some(cr),
            )
        } else {
            (tok.permanent_expires_at, None, None)
        };

        let _ = db::update_access_token(
            pool,
            tok.id,
            user_id,
            tok.purpose.as_deref(),
            new_perm_exp,
            new_expires_at,
            tok.scopes.as_deref(),
            &tok.workflow_state,
            Some(&new_crypted),
            Some(&new_hint),
            new_crypted_refresh.as_deref(),
            now,
        )
        .await
        .map_err(crate::api::Fallback::after_write)?;

        let body = oauth_token_response_json(
            pool,
            &user,
            real_user.as_ref(),
            &key,
            Some(&new_plain),
            new_plain_refresh.as_deref(),
            new_expires_at,
            now_dt.timestamp(),
        )
        .await
        .map_err(crate::api::Fallback::after_write)?;
        Ok(api_json::Encoding::default().render(StatusCode::OK, body))
    }
}

// ============================================================================
// DELETE /login/oauth2/token
// ============================================================================

async fn destroy_action(
    ctx: Ctx,
    parts: axum::http::request::Parts,
    params: Params,
    _origin: String,
) -> Outcome {
    let pool = ctx.app.db.default_pool();
    // `Ctx` ran `load_pseudonym_from_access_token` for this action
    let tok = match ctx.login.as_ref().map(|l| &l.source) {
        Some(crate::Source::Token(t)) => Some(t.clone()),
        _ => None,
    };
    let login = ctx.login.as_ref().map(|l| (l.user.id, l.pseudonym.as_ref().map(|p| (p.id, p.account_id))));

    // `logout_current_user_for_idp`'s redirect, as `forward_url`
    let mut forward_url = None;
    let mut cookies = Vec::new();
    if params.get("expire_sessions").is_some() {
        let (redirect, set) = super::login::logout_current_user_for_idp(&ctx, &parts, &_origin, login).await?;
        forward_url = redirect;
        cookies = set;
    }
    let with_cookies = |mut res: Response| {
        for c in &cookies {
            res.headers_mut().append(header::SET_COOKIE, c.clone());
        }
        res
    };
    let Some((tok, uid)) = tok.and_then(|t| Some((t.id, t.user_id?))) else {
        return Ok(with_cookies(api_json::Encoding::default().render(
            StatusCode::BAD_REQUEST,
            json!({ "message": "can't delete OAuth access token when not using an OAuth access token" }),
        )));
    };
    let now = ctx.clock.now_naive();
    let _ = db::soft_delete_access_token(pool, tok, uid, now)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    let body = match forward_url {
        Some(url) => json!({ "forward_url": url }),
        None => json!({}),
    };
    let xhr = parts.headers.get("x-requested-with").and_then(|v| v.to_str().ok()).is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let res = super::login_redirect::cache_buster(xhr, with_cookies(api_json::Encoding::default().render(StatusCode::OK, body)));
    Ok(res)
}

#[allow(clippy::too_many_arguments)]
async fn oauth_token_response_json(
    pool: &canvas_db::PgPool,
    user: &db::AuthUserRow,
    real_user: Option<&db::AuthUserRow>,
    key: &AuthDeveloperKeyRow,
    full_token: Option<&str>,
    plain_refresh: Option<&str>,
    expires_at: Option<chrono::NaiveDateTime>,
    now_ts: i64,
) -> Result<Value, Fallback> {
    let fake_student = db::user_is_fake_student(pool, user.id)
        .await
        .map_err(crate::api::raised::db_err)?;
    let locale = user.locale.as_deref().unwrap_or("en");

    let mut m = Map::new();
    m.insert("access_token".into(), json!(full_token));
    m.insert("token_type".into(), json!("Bearer"));
    m.insert(
        "user".into(),
        json!({
            "id": user.id,
            "name": user.name,
            "global_id": user.id.to_string(),
            "effective_locale": locale,
            "fake_student": fake_student,
        }),
    );
    m.insert("canvas_region".into(), json!("unknown"));
    if let Some(ru) = real_user
        && ru.id != user.id
    {
        m.insert(
            "real_user".into(),
            json!({
                "id": ru.id,
                "name": ru.name,
                "global_id": ru.id.to_string(),
            }),
        );
    }
    if let Some(rt) = plain_refresh {
        m.insert("refresh_token".into(), json!(rt));
    }
    if key.auto_expire_tokens
        && let Some(exp) = expires_at
    {
        m.insert("expires_in".into(), json!(exp.and_utc().timestamp() - now_ts));
    }
    Ok(Value::Object(m))
}

async fn find_reusable_token(
    pool: &canvas_db::PgPool,
    user_id: i64,
    key: &AuthDeveloperKeyRow,
    scopes: &[String],
    purpose: Option<&str>,
    real_user_id: Option<i64>,
    now: chrono::NaiveDateTime,
) -> Result<Option<db::AuthAccessTokenRow>, Fallback> {
    let is_userinfo = scopes_match(scopes, &["userinfo"]);
    if !key.force_token_reuse.unwrap_or(false) && !is_userinfo {
        return Ok(None);
    }
    let eff_real = real_user_id.filter(|&r| r != user_id);
    let rows = db::list_active_tokens_for_reuse(pool, user_id, key.id, purpose, eff_real, now)
        .await
        .map_err(crate::api::raised::db_err)?;
    let req_refs: Vec<&str> = scopes.iter().map(String::as_str).collect();
    for row in rows {
        if !key.force_token_reuse.unwrap_or(false) && is_userinfo && row.remember_access != Some(true) {
            continue;
        }
        let row_scopes = parse_yaml_string_array(row.scopes.as_deref());
        if scopes_match(&row_scopes, &req_refs) {
            return Ok(Some(row));
        }
    }
    Ok(None)
}

fn scopes_match(scopes: &[String], req_scopes: &[&str]) -> bool {
    if scopes.len() != req_scopes.len() {
        return false;
    }
    scopes.iter().all(|s| {
        req_scopes.iter().any(|req| {
            s == req || s.ends_with(&format!("/{req}"))
        })
    })
}

fn parse_basic_auth(header_val: &str) -> Option<(Option<String>, Option<String>)> {
    let b64 = header_val.strip_prefix("Basic ")?.trim();
    let decoded = STANDARD.decode(b64).ok()?;
    let text = String::from_utf8(decoded).ok()?;
    let (u, p) = text.split_once(':')?;
    Some((
        (!u.is_empty()).then(|| u.to_string()),
        (!p.is_empty()).then(|| p.to_string()),
    ))
}

fn to_sentence(items: &[&str]) -> String {
    match items.len() {
        0 => String::new(),
        1 => items[0].to_string(),
        2 => format!("{} and {}", items[0], items[1]),
        _ => format!(
            "{}, and {}",
            items[..items.len() - 1].join(", "),
            items[items.len() - 1]
        ),
    }
}
