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
//! Also `browser_supported?`'s `browser_key` and `browser_supported`, which a
//! layout page stores when the user agent changed (a new session for a
//! request without one).
//!
//! [`Ctx::build`](crate::ctx::Ctx::build) records the user in the request's
//! [`UserIdSlot`]; the layer writes the cookie after a Rust-served response
//! that didn't already set the session cookie itself. Below 400 only for the
//! user id and flash (after_actions don't run when a filter halts or an
//! action raises); the browser keys a page wrote while rendering, always.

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
    /// `browser_supported?`'s new `browser_key` and `browser_supported`.
    browser: Option<(i64, bool)>,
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

    /// `browser_supported?` saw a user agent the session hasn't checked.
    pub(crate) fn set_browser(&self, key: i64, supported: bool) {
        if let Ok(mut g) = self.0.lock() {
            g.browser = Some((key, supported));
        }
    }

    /// Writes the session keys this request changed into `entries` (and
    /// forgets them, so the session is written once). True when any changed.
    pub(crate) fn apply(&self, entries: &mut Vec<(Value, Value)>) -> bool {
        let (store, browser) = self.0.lock().map(|mut g| (g.store.take(), g.browser.take())).unwrap_or_default();
        let mut changed = false;
        let mut set = |k: &str, v: Value| {
            let k = text(k);
            match entries.iter_mut().find(|(e, _)| *e == k) {
                Some((_, old)) => *old = v,
                None => entries.push((k, v)),
            }
            changed = true;
        };
        if let Some(gid) = store {
            set("user_id", Value::int(gid));
        }
        if let Some((key, supported)) = browser {
            set("browser_key", Value::int(key));
            set("browser_supported", Value::Bool(supported));
        }
        changed
    }

    fn take(&self) -> Seen {
        self.0.lock().map(|mut g| std::mem::take(&mut *g)).unwrap_or_default()
    }
}

fn text(s: &str) -> Value {
    Value::Str(std::rc::Rc::new(RString { bytes: s.as_bytes().to_vec(), encoding: Encoding::Utf8 }))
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
    let rc = req.extensions().get::<crate::request_context::RequestContext>().cloned();
    // `request.xhr? || request.format.to_s == "text/plain"`
    let discard_flash = {
        let h = |n: &str| req.headers().get(n).and_then(|v| v.to_str().ok()).unwrap_or("");
        h("x-requested-with").eq_ignore_ascii_case("XMLHttpRequest") || h("accept").starts_with("text/plain")
    };
    let mut res = next.run(req).await;
    if res.extensions().get::<Proxied>().is_some() {
        return res;
    }
    // the after_actions (and what this layer models of load_user) stop at a
    // 4xx or 5xx; what a page wrote while rendering (`browser_supported?`) stays
    let failed = res.status().as_u16() >= 400;
    let mut seen = slot.take();
    if failed {
        seen.store = None;
        seen.header = None;
    }
    let discard_flash = discard_flash && !failed;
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
    let Some(key) = app.cookie_key.as_ref() else {
        return res;
    };
    if seen.store.is_none() && seen.browser.is_none() && !discard_flash {
        return res;
    }
    let prefix = format!("{}=", session::COOKIE);
    if res.headers().get_all(header::SET_COOKIE).iter().any(|v| v.to_str().is_ok_and(|c| c.starts_with(&prefix))) {
        return res;
    }
    let pending = UserIdSlot(Arc::new(Mutex::new(Seen { store: seen.store, browser: seen.browser, header: None })));
    let now = clock.now().timestamp();
    let cookie = match raw {
        Some(raw) => session::rewritten(key, &raw, now, |entries| {
            let mut changed = false;
            if discard_flash {
                let before = entries.len();
                entries.retain(|(k, _)| *k != text("flash"));
                changed |= entries.len() != before;
            }
            pending.apply(entries) || changed
        }),
        // a new session: the store's id, then what the request wrote
        None if seen.browser.is_some() => rc.and_then(|rc| rc.session_id()).and_then(|sid| {
            let mut entries = vec![(text("session_id"), text(&sid))];
            pending.apply(&mut entries);
            session::fresh(key, now, entries)
        }),
        None => None,
    };
    if let Some(v) = cookie.and_then(|c| HeaderValue::from_str(&c).ok()) {
        res.headers_mut().append(header::SET_COOKIE, v);
    }
    res
}
