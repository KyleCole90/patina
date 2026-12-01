//! `AuthenticationMethods#load_user`'s `session[:user_id] =
//! @current_user.global_id` ("required by the user throttling middleware")
//! for Rust-served requests: when a cookie session's `user_id` isn't the
//! logged-in user yet, the response re-seals the session with it, as Rails'
//! cookie store does for a changed session.
//!
//! Also `after_action :discard_flash_if_xhr`: an XHR (or `text/plain`)
//! request drops the session's flash. And `around_action :set_locale` /
//! `:set_timezone`, which store `params[:session_locale]` /
//! `params[:session_timezone]` in the session: such a request goes to Rails
//! before anything runs, since the locale or zone also applies to the
//! response it renders.
//!
//! [`Ctx::build`](crate::ctx::Ctx::build) records the user in the request's
//! [`UserIdSlot`]; the layer writes the cookie after a Rust-served response
//! below 400 (after_actions don't run when a filter halts or an action
//! raises) that didn't already set the session cookie itself.

use std::sync::{Arc, Mutex};

use axum::extract::{Request, State};
use axum::http::{HeaderValue, header};
use axum::middleware::Next;
use axum::response::Response;
use canvas_core::marshal::{RString, Encoding, Value};

use crate::AppState;
use crate::proxy::Proxied;
use crate::session;

/// What `load_user` left for the response: the global id to store in the
/// session when it doesn't hold it yet, and the `set_user_id_header` ids.
#[derive(Clone, Default)]
pub(crate) struct UserIdSlot(Arc<Mutex<Seen>>);

#[derive(Default)]
struct Seen {
    store: Option<i64>,
    /// (`@current_user`, `@real_current_user`) global ids.
    header: Option<(i64, Option<i64>)>,
}

impl UserIdSlot {
    pub(crate) fn set(&self, store: Option<i64>, user: i64, real: Option<i64>) {
        if let Ok(mut g) = self.0.lock() {
            g.store = store;
            g.header = Some((user, real));
        }
    }

    fn take(&self) -> Seen {
        self.0.lock().map(|mut g| std::mem::take(&mut *g)).unwrap_or_default()
    }
}

/// `Shard.default.id * 10**13`, read once.
pub(crate) async fn global_base(pool: &canvas_db::PgPool) -> Result<i64, canvas_db::Error> {
    static BASE: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    if let Some(b) = BASE.get() {
        return Ok(*b);
    }
    let b = canvas_db::default_shard_id(pool).await? * canvas_core::id::IDS_PER_SHARD;
    Ok(*BASE.get_or_init(|| b))
}

pub async fn layer(State(app): State<AppState>, mut req: Request, next: Next) -> Response {
    let sets_session = form_urlencoded::parse(req.uri().query().unwrap_or("").as_bytes())
        .any(|(k, _)| k == "session_locale" || k == "session_timezone");
    if sets_session {
        let (parts, body) = req.into_parts();
        return crate::proxy::forward_parts(&app, parts, body, "session_locale or session_timezone").await;
    }
    let slot = UserIdSlot::default();
    req.extensions_mut().insert(slot.clone());
    let raw = req
        .headers()
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|c| c.trim().strip_prefix(session::COOKIE)?.strip_prefix('=').map(str::to_string));
    let clock = crate::ctx::request_clock(&app, req.headers());
    // `request.xhr? || request.format.to_s == "text/plain"`
    let discard_flash = {
        let h = |n: &str| req.headers().get(n).and_then(|v| v.to_str().ok()).unwrap_or("");
        h("x-requested-with").eq_ignore_ascii_case("XMLHttpRequest") || h("accept").starts_with("text/plain")
    };
    let mut res = next.run(req).await;
    if res.extensions().get::<Proxied>().is_some() || res.status().as_u16() >= 400 {
        return res;
    }
    let seen = slot.take();
    if let Some((user, real)) = seen.header {
        let h = res.headers_mut();
        if !h.contains_key("x-canvas-user-id") {
            h.insert("x-canvas-user-id", HeaderValue::from(user));
        }
        if let Some(real) = real
            && !h.contains_key("x-canvas-real-user-id")
        {
            h.insert("x-canvas-real-user-id", HeaderValue::from(real));
        }
    }
    let user_id = seen.store;
    let (Some(raw), Some(key)) = (raw, app.cookie_key.as_ref()) else {
        return res;
    };
    if user_id.is_none() && !discard_flash {
        return res;
    }
    let prefix = format!("{}=", session::COOKIE);
    if res.headers().get_all(header::SET_COOKIE).iter().any(|v| v.to_str().is_ok_and(|c| c.starts_with(&prefix))) {
        return res;
    }
    let text = |s: &str| Value::Str(std::rc::Rc::new(RString { bytes: s.as_bytes().to_vec(), encoding: Encoding::Utf8 }));
    let cookie = session::rewritten(key, &raw, clock.now().timestamp(), |entries| {
        let mut changed = false;
        if discard_flash {
            let before = entries.len();
            entries.retain(|(k, _)| *k != text("flash"));
            changed |= entries.len() != before;
        }
        if let Some(gid) = user_id {
            let k = text("user_id");
            match entries.iter_mut().find(|(e, _)| *e == k) {
                Some((_, v)) => *v = Value::int(gid),
                None => entries.push((k, Value::int(gid))),
            }
            changed = true;
        }
        changed
    });
    if let Some(v) = cookie.and_then(|c| HeaderValue::from_str(&c).ok()) {
        res.headers_mut().append(header::SET_COOKIE, v);
    }
    res
}
