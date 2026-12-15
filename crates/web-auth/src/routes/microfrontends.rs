//! `MicrofrontendsReleaseTagOverrideController#{create,destroy}`: the
//! session's `microfrontend_overrides` (`MicrofrontendsReleaseTagOverrideService`).
//! The error answers (422 for a bad app or host) stay with Rails.

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use axum::routing::get;
use canvas_core::id::IDS_PER_SHARD;
use serde_json::json;

use super::auth::session_cookie::{SessionHash, SessionVal};
use super::ported;
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};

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
    api::serve_json(app, req, move |call| async move { create_action(call, headers).await }).await
}

async fn destroy(State(app): State<AppState>, req: Request) -> Response {
    let headers = req.headers().clone();
    let delete = req.method() == axum::http::Method::DELETE;
    api::serve_json(app, req, move |call| async move { destroy_action(call, headers, delete).await }).await
}

/// `validate_environment`: `not_found` unless the Setting is "true".
async fn enabled(call: &Call) -> Result<bool, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let v = canvas_db::settings::get(pool, "allow_microfrontend_release_tag_override").await?;
    Ok(v.as_deref() == Some("true"))
}

fn unprocessable(call: &Call, msg: String) -> Response {
    call.error(ApiError::Json(StatusCode::UNPROCESSABLE_ENTITY, json!({ "error": msg })))
}

/// `URI.parse(url).host` for a plain `http(s)://host/...` URL.
enum ParsedUrl<'a> {
    Host(&'a str),
    NoHost,
    Invalid,
}

fn parse_url_host(url: &str) -> ParsedUrl<'_> {
    if url.bytes().any(|b| !b.is_ascii_graphic()) {
        return ParsedUrl::Invalid;
    }
    let Some(rest) = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")) else {
        return ParsedUrl::NoHost;
    };
    let host = rest.split(['/', '?', '#', ':']).next().unwrap_or("");
    if host.is_empty() || !host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') {
        return ParsedUrl::Invalid;
    }
    ParsedUrl::Host(host)
}

/// `params[:override].each { |app, assets_url| ... }` over a hash, or
/// over a list (each item a `[app, url]` pair or an `app` with no url).
fn override_pairs(over: &Param) -> Option<Vec<(Param, Param)>> {
    match over {
        Param::Hash(h) => Some(h.iter().map(|(k, v)| (Param::Str(k.clone()), v.clone())).collect()),
        Param::List(items) => Some(
            items
                .iter()
                .map(|item| match item {
                    Param::List(pair) => (
                        pair.first().cloned().unwrap_or(Param::Null),
                        pair.get(1).cloned().unwrap_or(Param::Null),
                    ),
                    other => (other.clone(), Param::Null),
                })
                .collect(),
        ),
        _ => None,
    }
}

/// `value.blank?` of a param (`false.blank?` too).
fn blank(p: &Param) -> bool {
    p.blank() || matches!(p, Param::Bool(false))
}

/// `"#{app}"`: Ruby's `to_s` of a param (an Array's or a Hash's `inspect`).
fn ruby_to_s(p: &Param) -> String {
    match p {
        Param::Str(s) => s.clone(),
        other => inspect(other),
    }
}

fn inspect(p: &Param) -> String {
    match p {
        Param::Null => "nil".into(),
        Param::Bool(b) => b.to_string(),
        Param::Num(n) => n.clone(),
        Param::Str(s) => format!("{s:?}"),
        Param::List(l) => format!("[{}]", l.iter().map(inspect).collect::<Vec<_>>().join(", ")),
        Param::Hash(h) => format!(
            "{{{}}}",
            h.iter().map(|(k, v)| format!("{k:?} => {}", inspect(v))).collect::<Vec<_>>().join(", ")
        ),
    }
}

async fn create_action(call: Call, headers: HeaderMap) -> Outcome {
    // `ApplicationController`'s `require_user` refuses anyone else first
    if call.ctx.login.as_ref().is_none_or(|l| l.pseudonym.is_none()) {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    if !enabled(&call).await? {
        return Ok(call.error(ApiError::NotFound));
    }
    // `validate_params!`: anything `each` takes, of supported apps to allowed-host URLs
    let Some(pairs) = call.params.value("override").and_then(override_pairs) else {
        return Ok(unprocessable(&call, "override parameter must be a hash".into()));
    };
    let mut sets = vec![];
    for (app, url) in &pairs {
        if blank(url) {
            continue;
        }
        let app_name = ruby_to_s(app);
        if !matches!(app, Param::Str(a) if SUPPORTED_APPS.contains(&a.as_str())) {
            return Ok(unprocessable(
                &call,
                format!("app '{app_name}' must be one of: {}", SUPPORTED_APPS.join(", ")),
            ));
        }
        // `URI.parse` raises `InvalidURIError` on anything without `to_str`
        let parsed = match url {
            Param::Str(s) => parse_url_host(s),
            _ => ParsedUrl::Invalid,
        };
        match parsed {
            ParsedUrl::Host(h) if ALLOWED_HOSTS.contains(&h) => {
                let Param::Str(u) = url else { unreachable!("only a string parses to a host") };
                sets.push((app_name, u.clone()));
            }
            ParsedUrl::Host(_) | ParsedUrl::NoHost => {
                return Ok(unprocessable(
                    &call,
                    format!("assets_url host for '{app_name}' must be one of: {}", ALLOWED_HOSTS.join(", ")),
                ));
            }
            ParsedUrl::Invalid => {
                return Ok(unprocessable(&call, format!("assets_url for '{app_name}' must be a valid URL")));
            }
        }
    }
    let (mut session, before) = load(&call, &headers).await?;
    if !sets.is_empty() {
        // `@session[SESSION_KEY] ||= {}` then `[app] = assets_url`; only this
        // service writes the key, always a Hash
        let (mut entries, default) = match session.get(SESSION_KEY) {
            Some(SessionVal::Hash(e, d)) => (e.clone(), d.clone()),
            _ => (vec![], None),
        };
        for (app, url) in &sets {
            let v = SessionVal::str_utf8(url);
            match entries.iter_mut().find(|(k, _)| matches!(k, SessionVal::Str(s, _) if s == app.as_bytes())) {
                Some(e) => e.1 = v,
                None => entries.push((SessionVal::str_utf8(app), v)),
            }
        }
        session.set(SESSION_KEY, SessionVal::Hash(entries, default));
    }
    respond(&call, session, before, &format!("{}/", call.origin))
}

async fn destroy_action(call: Call, headers: HeaderMap, delete: bool) -> Outcome {
    // `button_to ..., method: :delete` posts `_method=delete` (Rack::MethodOverride)
    if !delete && !call.params.get("_method").is_some_and(|m| m.eq_ignore_ascii_case("delete")) {
        return Err(Fallback::method_override_or_no_route(call.params.get("_method")));
    }
    if call.ctx.login.as_ref().is_none_or(|l| l.pseudonym.is_none()) {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    if !enabled(&call).await? {
        return Ok(call.error(ApiError::NotFound));
    }
    let (mut session, before) = load(&call, &headers).await?;
    session.delete(SESSION_KEY);
    let referer = headers.get(header::REFERER).and_then(|v| v.to_str().ok()).filter(|r| !r.is_empty());
    let to = referer.map(str::to_string).unwrap_or_else(|| format!("{}/", call.origin));
    respond(&call, session, before, &to)
}

/// The request's session as the store loaded it (a cookie it rejects,
/// expired or unreadable, loads as an empty session with the request's
/// fresh id), with `load_user`'s `session[:user_id] = @current_user.global_id`,
/// and the entries as the request sent them (`None` for a new session).
async fn load(call: &Call, _headers: &HeaderMap) -> Result<(SessionHash, Option<Vec<(SessionVal, SessionVal)>>), Fallback> {
    let had_cookie = call.ctx.session.is_some();
    let mut session = SessionHash::from_ctx(&call.ctx);
    let before = had_cookie.then(|| session.entries.clone());
    if let Some(login) = &call.ctx.login {
        let shard = canvas_db::default_shard_id(call.ctx.app.db.default_pool()).await?;
        session.set_i64("user_id", shard * IDS_PER_SHARD + login.user.id);
    }
    Ok((session, before))
}

/// `redirect_to` (with its `flash.keep`), the session cookie when changed
/// (`session_changed?`) and the `_csrf_token` every response carries; the
/// `request_context` layer sends `log_session_id`.
fn respond(call: &Call, mut session: SessionHash, before: Option<Vec<(SessionVal, SessionVal)>>, to: &str) -> Outcome {
    let key = &call.ctx.app.cookie_key;
    let now = call.ctx.clock.now().timestamp();
    session.flash_keep();
    let mut res = crate::redirect::found(to);
    let h = res.headers_mut();
    if before.as_ref() != Some(&session.entries) {
        h.append(header::SET_COOKIE, session.to_set_cookie(key, now));
    }
    let masked = crate::session::masked_csrf_token(&call.ctx.csrf.token);
    h.append(header::SET_COOKIE, HeaderValue::from_str(&crate::session::csrf_set_cookie(&masked)).expect("url-encoded token"));
    Ok(res)
}
