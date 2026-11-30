//! `MicrofrontendsReleaseTagOverrideController#{create,destroy}`: the
//! session's `microfrontend_overrides` (`MicrofrontendsReleaseTagOverrideService`).
//! The error answers (422 for a bad app or host) stay with Rails.

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::Response;
use axum::routing::get;
use canvas_core::id::IDS_PER_SHARD;

use super::auth::crypto::random_bytes;
use super::auth::session_cookie::{SessionHash, SessionVal, hash_get};
use super::ported;
use crate::AppState;
use crate::api::{self, Call, Fallback, Param};

type Outcome = Result<Response, Fallback>;

const SESSION_KEY: &str = "microfrontend_overrides";
const SUPPORTED_APPS: &[&str] = &["canvas_career_learner", "canvas_career_learning_provider"];
const ALLOWED_HOSTS: &[&str] = &["assets.instructure.com"];

pub fn routes() -> Router<AppState> {
    Router::new().route(
        "/api/v1/microfrontends/release_tag_override",
        ported(get(create).delete(destroy).post(destroy)),
    )
}

async fn create(State(app): State<AppState>, req: Request) -> Response {
    let headers = req.headers().clone();
    api::serve(app, req, move |call| async move { create_action(call, headers).await }).await
}

async fn destroy(State(app): State<AppState>, req: Request) -> Response {
    let headers = req.headers().clone();
    let delete = req.method() == axum::http::Method::DELETE;
    api::serve(app, req, move |call| async move { destroy_action(call, headers, delete).await }).await
}

/// `validate_environment`: `not_found` unless the Setting is "true".
async fn enabled(call: &Call) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let v = canvas_db::settings::get(pool, "allow_microfrontend_release_tag_override").await?;
    if v.as_deref() != Some("true") {
        return Err(Fallback("microfrontends override disabled"));
    }
    if !call.ctx.app.test_mode {
        return Err(Fallback("session cookie outside test mode"));
    }
    Ok(())
}

/// `URI.parse(url).host` for a plain `http(s)://host/...` URL; anything else
/// is left to Rails.
fn host_of(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next()?;
    let ok = !host.is_empty() && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    let ok = ok && url.bytes().all(|b| b.is_ascii_graphic());
    ok.then_some(host)
}

async fn create_action(call: Call, headers: HeaderMap) -> Outcome {
    // `ApplicationController`'s `require_user` refuses anyone else first
    if call.ctx.login.as_ref().is_none_or(|l| l.pseudonym.is_none()) {
        return Err(Fallback("microfrontends override require_user"));
    }
    enabled(&call).await?;
    // `validate_params!`: a hash of supported apps to allowed-host URLs
    let Some(Param::Hash(over)) = call.params.value("override") else {
        return Err(Fallback("microfrontends override param shape"));
    };
    let mut sets = vec![];
    for (app, url) in over {
        let Param::Str(url) = url else {
            return Err(Fallback("microfrontends override param shape"));
        };
        if url.trim().is_empty() {
            continue;
        }
        if !SUPPORTED_APPS.contains(&app.as_str()) || !host_of(url).is_some_and(|h| ALLOWED_HOSTS.contains(&h)) {
            return Err(Fallback("microfrontends override invalid"));
        }
        sets.push((app.clone(), url.clone()));
    }
    let (mut session, before) = load(&call, &headers).await?;
    // `@session[SESSION_KEY] ||= {}` then `[app] = assets_url`
    let mut entries = match hash_get(&SessionVal::Hash(session.entries.clone(), None), SESSION_KEY) {
        Some(SessionVal::Hash(e, None)) => e.clone(),
        Some(_) => return Err(Fallback("microfrontends override session shape")),
        None => vec![],
    };
    for (app, url) in &sets {
        let v = SessionVal::str_utf8(url);
        match entries.iter_mut().find(|(k, _)| matches!(k, SessionVal::Str(s, _) if s == app.as_bytes())) {
            Some(e) => e.1 = v,
            None => entries.push((SessionVal::str_utf8(app), v)),
        }
    }
    session.set(SESSION_KEY, SessionVal::Hash(entries, None));
    respond(&call, session, before, &format!("{}/", call.origin))
}

async fn destroy_action(call: Call, headers: HeaderMap, delete: bool) -> Outcome {
    // `button_to ..., method: :delete` posts `_method=delete` (Rack::MethodOverride)
    if !delete && !call.params.get("_method").is_some_and(|m| m.eq_ignore_ascii_case("delete")) {
        return Err(Fallback("microfrontends override POST"));
    }
    if call.ctx.login.as_ref().is_none_or(|l| l.pseudonym.is_none()) {
        return Err(Fallback("microfrontends override require_user"));
    }
    enabled(&call).await?;
    let (mut session, before) = load(&call, &headers).await?;
    session.delete(SESSION_KEY);
    let referer = headers.get(header::REFERER).and_then(|v| v.to_str().ok()).filter(|r| !r.is_empty());
    let to = referer.map(str::to_string).unwrap_or_else(|| format!("{}/", call.origin));
    respond(&call, session, before, &to)
}

/// The request's session, or the one `CookieStore#load_session` starts
/// (`session_id`), with `load_user`'s `session[:user_id] = @current_user.global_id`.
/// A flash would be rewritten by `redirect_to`'s `flash.keep`, so it stays with Rails.
/// Also returns the entries as the request sent them (`None` for a new session).
async fn load(call: &Call, headers: &HeaderMap) -> Result<(SessionHash, Option<Vec<(SessionVal, SessionVal)>>), Fallback> {
    let key = call.ctx.app.cookie_key.as_ref().ok_or(Fallback("session without a cookie key"))?;
    let now = call.ctx.clock.now().timestamp();
    let mut session = SessionHash::from_headers_with_expiry(key, headers, now, call.ctx.session_expire_after);
    if session.get("flash").is_some() {
        return Err(Fallback("microfrontends override session flash"));
    }
    if session.entries.is_empty() && headers.get_all(header::COOKIE).iter().any(|v| v.to_str().is_ok_and(|v| v.contains(crate::session::COOKIE))) {
        // a cookie the store rejected (expired or unreadable): Rails resets it
        return Err(Fallback("microfrontends override unreadable session"));
    }
    let before = (!session.entries.is_empty()).then(|| session.entries.clone());
    session.ensure_session_id();
    if let Some(login) = &call.ctx.login {
        let shard = canvas_db::default_shard_id(call.ctx.app.db.default_pool()).await?;
        session.set_i64("user_id", shard * IDS_PER_SHARD + login.user.id);
    }
    Ok((session, before))
}

/// `redirect_to`, with the session cookie, `RequestContext::Session`'s
/// `log_session_id` and the `_csrf_token` every response carries. The store
/// writes no session cookie when the hash is unchanged (`session_changed?`).
fn respond(call: &Call, mut session: SessionHash, before: Option<Vec<(SessionVal, SessionVal)>>, to: &str) -> Outcome {
    let key = call.ctx.app.cookie_key.as_ref().ok_or(Fallback("session without a cookie key"))?;
    let now = call.ctx.clock.now().timestamp();
    let sid = session.ensure_session_id();
    let mut res = crate::redirect::found(to);
    let h = res.headers_mut();
    if before.as_ref() != Some(&session.entries) {
        h.append(header::SET_COOKIE, session.to_set_cookie(key, now));
    }
    let log = HeaderValue::from_str(&format!("log_session_id={sid}; path=/; httponly")).map_err(|_| Fallback("session cookie"))?;
    h.append(header::SET_COOKIE, log);
    let masked = canvas_core::csrf::mask(&call.ctx.csrf.token, random_bytes::<{ canvas_core::csrf::TOKEN_LEN }>());
    let cookie: String = form_urlencoded::byte_serialize(masked.as_bytes()).collect();
    h.append(header::SET_COOKIE, HeaderValue::from_str(&format!("_csrf_token={cookie}; path=/")).map_err(|_| Fallback("csrf cookie"))?);
    Ok(res)
}
