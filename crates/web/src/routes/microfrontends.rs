//! `MicrofrontendsReleaseTagOverrideController#{create,destroy}`: the
//! session's `microfrontend_overrides` (`MicrofrontendsReleaseTagOverrideService`).
//! The error answers (422 for a bad app or host) stay with Rails.

use std::rc::Rc;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, header};
use axum::response::Response;
use axum::routing::get;
use canvas_core::marshal::{Encoding, RHash, Value};

use super::ported;
use crate::AppState;
use crate::api::{self, Call, Fallback, Param};

type Outcome = Result<Response, Fallback>;

const SESSION_KEY: &[u8] = b"microfrontend_overrides";
const SUPPORTED_APPS: &[&str] = &["canvas_career_learner", "canvas_career_learning_provider"];
const ALLOWED_HOSTS: &[&str] = &["assets.instructure.com"];

pub fn routes() -> Router<AppState> {
    Router::new().route(
        "/api/v1/microfrontends/release_tag_override",
        ported(get(create).delete(destroy).post(destroy)),
    )
}

async fn create(State(app): State<AppState>, req: Request) -> Response {
    let raw = session_cookie(&req);
    api::serve(app, req, move |call| async move { create_action(call, raw).await }).await
}

async fn destroy(State(app): State<AppState>, req: Request) -> Response {
    let raw = session_cookie(&req);
    let referer = req.headers().get(header::REFERER).and_then(|v| v.to_str().ok()).map(str::to_string);
    let delete = req.method() == axum::http::Method::DELETE;
    api::serve(app, req, move |call| async move { destroy_action(call, raw, referer, delete).await }).await
}

fn session_cookie(req: &Request) -> Option<String> {
    let prefix = format!("{}=", crate::session::COOKIE);
    req.headers()
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|pair| pair.trim().strip_prefix(prefix.as_str()).map(str::to_string))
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

async fn create_action(call: Call, raw: Option<String>) -> Outcome {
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
    let cookie = rewrite(&call, raw, |entries| {
        let at = match entries.iter().position(|(k, _)| is_key(k)) {
            Some(i) => i,
            None => {
                entries.push((Value::str("microfrontend_overrides", Encoding::UsAscii), hash(vec![])));
                entries.len() - 1
            }
        };
        let Value::Hash(h) = &entries[at].1 else { return false };
        let mut h = (**h).clone();
        for (app, url) in &sets {
            let v = Value::str(url, Encoding::Utf8);
            match h.entries.iter_mut().find(|(k, _)| matches!(k, Value::Str(s) if s.bytes == app.as_bytes())) {
                Some(e) => e.1 = v,
                None => h.entries.push((Value::str(app, Encoding::Utf8), v)),
            }
        }
        entries[at].1 = Value::Hash(Rc::new(h));
        true
    })?;
    redirect(&format!("{}/", call.origin), cookie)
}

async fn destroy_action(call: Call, raw: Option<String>, referer: Option<String>, delete: bool) -> Outcome {
    // `button_to ..., method: :delete` posts `_method=delete` (Rack::MethodOverride)
    if !delete && !call.params.get("_method").is_some_and(|m| m.eq_ignore_ascii_case("delete")) {
        return Err(Fallback("microfrontends override POST"));
    }
    enabled(&call).await?;
    let cookie = rewrite(&call, raw, |entries| {
        let before = entries.len();
        entries.retain(|(k, _)| !is_key(k));
        entries.len() != before
    })?;
    let to = referer.filter(|r| !r.is_empty()).unwrap_or_else(|| format!("{}/", call.origin));
    redirect(&to, cookie)
}

fn is_key(k: &Value) -> bool {
    matches!(k, Value::Str(s) if s.bytes == SESSION_KEY)
}

fn hash(entries: Vec<(Value, Value)>) -> Value {
    Value::Hash(Rc::new(RHash { entries, default: None }))
}

/// The session must already exist (a logged-in browser). A redirect keeps
/// the rest of it as is, but rewrites a flash (`flash.keep`).
fn rewrite(
    call: &Call,
    raw: Option<String>,
    edit: impl FnOnce(&mut Vec<(Value, Value)>) -> bool,
) -> Result<String, Fallback> {
    let key = call.ctx.app.cookie_key.as_ref().ok_or(Fallback("session without a cookie key"))?;
    let raw = raw.ok_or(Fallback("microfrontends override without a session"))?;
    if call.ctx.session.as_ref().is_none_or(|s| s.session_id.is_none() || s.flash.is_some()) {
        return Err(Fallback("microfrontends override session state"));
    }
    let now = call.ctx.clock.now().timestamp();
    crate::session::rewritten(key, &raw, now, edit).ok_or(Fallback("microfrontends override session unchanged"))
}

fn redirect(to: &str, cookie: String) -> Outcome {
    let mut res = crate::redirect::found(to);
    res.headers_mut()
        .append(header::SET_COOKIE, HeaderValue::from_str(&cookie).map_err(|_| Fallback("session cookie"))?);
    Ok(res)
}
