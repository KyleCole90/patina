//! `AuthenticationMethods#load_user`'s `session[:user_id] =
//! @current_user.global_id` ("required by the user throttling middleware")
//! for Rust-served requests: when a cookie session's `user_id` isn't the
//! logged-in user yet, the response re-seals the session with it, as Rails'
//! cookie store does for a changed session.
//!
//! Also `after_action :discard_flash_if_xhr`: an XHR (or `text/plain`)
//! request drops the session's flash. And `around_action :set_locale` /
//! `:set_timezone`, which store `params[:session_locale]` /
//! `params[:session_timezone]` in the session and apply them to this response.
//!
//! Also `browser_supported?`'s `browser_key` and `browser_supported`, which a
//! layout page stores when the user agent changed (a new session for a
//! request without one).
//!
//! [`Ctx::build`](crate::ctx::Ctx::build) records the user in the request's
//! [`UserIdSlot`]; the layer writes the cookie after a Rust-served response,
//! or commits the one the handler set ([`commit`]). The user id always
//! (`load_user` runs first); the flash discard below 400 only (after_actions
//! don't run when a filter halts or an action raises) unless the response
//! carries [`Filters`]; the browser keys a page wrote while rendering, always.

use std::sync::{Arc, Mutex};

use axum::extract::{Request, State};
use axum::http::{HeaderValue, header};
use axum::middleware::Next;
use axum::response::Response;
use canvas_core::marshal::{RString, Encoding, Value};

use crate::AppState;
use crate::session;

/// What `load_user` left for the response: the global id to store in the
/// session when it doesn't hold it yet, and the `set_user_id_header` ids.
#[derive(Clone, Default)]
pub struct UserIdSlot(Arc<Mutex<Seen>>);

/// State left by `PseudonymSession#persist_by_cookie` when a remember-me
/// `pseudonym_credentials` cookie logged the user in and rotated its token.
#[derive(Clone, Debug)]
pub struct RememberSession {
    pub persistence_token: String,
    pub pseudonym_id: i64,
    pub new_token_id: i64,
    pub set_cookie: Option<String>,
}

#[derive(Default)]
struct Seen {
    locale: Option<String>,
    timezone: Option<String>,
    store: Option<i64>,
    /// `browser_supported?`'s new `browser_key` and `browser_supported`.
    browser: Option<(i64, bool)>,
    /// (`@current_user`, `@real_current_user`) global ids.
    header: Option<(i64, Option<i64>)>,
    /// The unmasked token `masked_authenticity_token` re-sets the
    /// `_csrf_token` cookie with.
    csrf: Option<canvas_core::csrf::Raw>,
    /// Remember-me login rotated in `Ctx::build` (`persist_by_cookie`).
    remember: Option<RememberSession>,
}

/// `supported_timezones` lists the TZInfo identifiers in Rails' mapping.
pub fn supported_timezone(zone: &str) -> bool {
    use crate::routes::calendar::tz::{RAILS_ZONE_NAMES, rails_to_iana};
    RAILS_ZONE_NAMES.iter().any(|name| rails_to_iana(name) == Some(zone))
}

impl UserIdSlot {
    pub(crate) fn set_preferences(&self, params: &crate::api::Params) {
        let locale = params.get("session_locale").filter(|l| crate::api::locale::available(l));
        let timezone = params.get("session_timezone").filter(|z| supported_timezone(z));
        if (locale.is_some() || timezone.is_some()) && let Ok(mut g) = self.0.lock() {
            g.locale = locale.map(str::to_owned);
            g.timezone = timezone.map(str::to_owned);
        }
    }

    pub(crate) fn locale(&self) -> Option<String> {
        self.0.lock().ok()?.locale.clone()
    }

    pub fn set(&self, store: Option<i64>, user: i64, real: Option<i64>) {
        if let Ok(mut g) = self.0.lock() {
            g.store = store;
            g.header = Some((user, real));
        }
    }

    /// The request's CSRF token: the first [`Ctx::build`](crate::ctx::Ctx::build)
    /// records `token`, and a later one in the same request reuses it, so a
    /// fresh token stays the one the cookie gets.
    pub fn csrf_token(&self, token: canvas_core::csrf::Raw) -> canvas_core::csrf::Raw {
        self.0.lock().map(|mut g| *g.csrf.get_or_insert(token)).unwrap_or(token)
    }

    /// `browser_supported?` saw a user agent the session hasn't checked.
    pub fn set_browser(&self, key: i64, supported: bool) {
        if let Ok(mut g) = self.0.lock() {
            g.browser = Some((key, supported));
        }
    }

    pub fn set_remember(&self, r: RememberSession) {
        if let Ok(mut g) = self.0.lock() {
            g.remember = Some(r);
        }
    }

    pub fn remember_snapshot(&self) -> Option<RememberSession> {
        self.0.lock().ok().and_then(|g| g.remember.clone())
    }

    pub fn take_remember(&self) -> Option<RememberSession> {
        self.0.lock().ok().and_then(|mut g| g.remember.take())
    }

    /// The router answered before any controller filter (a routing 404
    /// rescued after a handler loaded the user): nothing `load_user` left
    /// applies, so no session write, CSRF cookie or user id headers.
    pub fn forget(&self) {
        drop(self.take());
    }

    pub fn store_snapshot(&self) -> Option<i64> {
        self.0.lock().ok().and_then(|g| g.store)
    }

    /// Writes the session keys this request changed into `entries` (and
    /// forgets them, so the session is written once). True when any changed.
    pub fn apply(&self, entries: &mut Vec<(Value, Value)>) -> bool {
        let (store, browser, remember, locale, timezone) = self
            .0
            .lock()
            .map(|mut g| (g.store.take(), g.browser.take(), g.remember.take(), g.locale.take(), g.timezone.take()))
            .unwrap_or_default();
        let mut changed = false;
        let mut set = |k: &str, v: Value| {
            let k = text(k);
            match entries.iter_mut().find(|(e, _)| *e == k) {
                Some((_, old)) => *old = v,
                None => entries.push((k, v)),
            }
            changed = true;
        };
        if let Some(r) = remember {
            set("pseudonym_credentials", text(&r.persistence_token));
            set("pseudonym_credentials_id", Value::int(r.pseudonym_id));
            set("used_remember_me_token", Value::Bool(true));
        }
        if let Some(gid) = store {
            set("user_id", Value::int(gid));
        }
        if let Some(locale) = locale {
            set("locale", text(&locale));
        }
        if let Some(timezone) = timezone {
            set("timezone", text(&timezone));
        }
        if let Some((key, supported)) = browser {
            set("browser_key", Value::int(key));
            set("browser_supported", Value::Bool(supported));
        }
        changed
    }

    /// `destroy_session`: nothing `load_user` saw reaches the response
    /// except the `_csrf_token` cookie, which the session doesn't hold.
    pub fn clear(&self) {
        let csrf = self.take().csrf;
        if let Ok(mut g) = self.0.lock() {
            g.csrf = csrf;
        }
    }

    fn take(&self) -> Seen {
        self.0.lock().map(|mut g| std::mem::take(&mut *g)).unwrap_or_default()
    }
}

/// A page loaded the flash and rendered without keeping it. Only the
/// incoming flash is discarded, preserving any replacement by the action.
#[derive(Clone, Copy)]
pub struct SweepFlash;

/// An answer from before the `set_user_id_header` before_action
/// (`verify_authenticity_token`, `check_pending_otp`): no `X-Canvas-User-Id`.
#[derive(Clone, Copy)]
pub struct NoUserIdHeader;

/// What ran around the action, when the status alone doesn't say: a
/// `before_action` that answered halts the chain, so no after_action
/// (`discard_flash_if_xhr`) runs; an action that renders a 4xx still runs
/// them.
///
/// The after_actions decide the session's flash, `set_response_headers`'
/// CSP and context meta, and `log_page_view`. With no marker a 4xx or 5xx
/// counts as halted for the session and page views; the CSP layer treats
/// only `Halted` as halted.
#[derive(Clone, Copy)]
pub enum Filters {
    Halted,
    Ran,
}

impl Filters {
    /// Marks who answered `res`: a `before_action` ([`Filters::Halted`]) or
    /// the action ([`Filters::Ran`]).
    pub fn mark(self, mut res: Response) -> Response {
        res.extensions_mut().insert(self);
        res
    }

    pub fn of(res: &Response) -> Option<Filters> {
        res.extensions().get::<Filters>().copied()
    }
}

/// The session a handler wrote, as Rails commits it: `session_id` first,
/// `load_user`'s
/// `user_id` before the keys the action added, the after_actions' edits,
/// and a new flash last (`commit_flash` runs at the end). `None` when it
/// equals the request's session: the cookie store writes only a changed
/// session (a Hash compare, so order aside).
fn commit(
    mut entries: Vec<(Value, Value)>,
    original: Option<&[(Value, Value)]>,
    edit: impl FnOnce(&mut Vec<(Value, Value)>) -> bool,
) -> Option<Vec<(Value, Value)>> {
    let had = |k: &Value| *k == text("session_id") || original.is_some_and(|o| o.iter().any(|(ok, _)| ok == k));
    let has = |e: &[(Value, Value)], k: &str| e.iter().position(|(ek, _)| *ek == text(k));
    let had_user_id = has(&entries, "user_id").is_some();
    edit(&mut entries);
    // the store loads `session_id` first
    if let Some(p) = has(&entries, "session_id") {
        let id = entries.remove(p);
        entries.insert(0, id);
    }
    if !had_user_id && let Some(p) = has(&entries, "user_id") {
        let u = entries.remove(p);
        let at = entries.iter().rposition(|(k, _)| had(k)).map_or(0, |i| i + 1);
        entries.insert(at, u);
    }
    if !had(&text("flash")) && let Some(p) = has(&entries, "flash") {
        let f = entries.remove(p);
        entries.push(f);
    }
    let same = original.is_some_and(|o| o.len() == entries.len() && o.iter().all(|e| entries.contains(e)));
    (!same).then_some(entries)
}

fn text(s: &str) -> Value {
    Value::Str(std::rc::Rc::new(RString { bytes: s.as_bytes().to_vec(), encoding: Encoding::Utf8 }))
}

static GLOBAL_BASE: Mutex<Option<i64>> = Mutex::new(None);

/// `Shard.default.id * 10**13`, cached like Switchman's `Shard.default`
/// until [`forget_global_base`].
pub async fn global_base(pool: &canvas_db::PgPool) -> Result<i64, canvas_db::Error> {
    if let Some(b) = *GLOBAL_BASE.lock().unwrap_or_else(|e| e.into_inner()) {
        return Ok(b);
    }
    let b = canvas_db::default_shard_id(pool).await? * canvas_core::id::IDS_PER_SHARD;
    *GLOBAL_BASE.lock().unwrap_or_else(|e| e.into_inner()) = Some(b);
    Ok(b)
}

/// `X-Canvas-Test-Reset` drops the shard cache, the default shard included
/// (docs/test-mode-contract.md).
pub fn forget_global_base() {
    *GLOBAL_BASE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

pub async fn layer(State(app): State<AppState>, mut req: Request, next: Next) -> Response {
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
    if res.extensions().get::<crate::proxy::RoutingError>().is_some() {
        return res;
    }
    crate::page::broken_links::deliver(app.db.default_pool(), &mut res).await;
    // `load_user` ran before anything answered, so its `user_id` is stored
    // whatever the status (a rescued error still commits the session); the
    // after_actions stop at a 4xx or 5xx unless the handler says what ran;
    // what a page wrote while rendering (`browser_supported?`) stays
    let failed = res.status().as_u16() >= 400;
    let after_actions = match res.extensions().get::<Filters>() {
        Some(Filters::Halted) => false,
        Some(Filters::Ran) => true,
        None => !failed,
    };
    // `set_user_id_header` is also a before_action (after `load_user` and
    // `check_pending_otp`), so a 4xx or 5xx still names the user, unless
    // the answer came before it
    let mut seen = slot.take();
    if res.extensions().get::<NoUserIdHeader>().is_some() {
        seen.header = None;
    }
    // `load_user`'s `masked_authenticity_token`, unless the handler set the
    // cookie itself (a page's form token, or a login's reset token)
    if let Some(token) = seen.csrf
        && !res.headers().get_all(header::SET_COOKIE).iter().any(|v| v.as_bytes().starts_with(b"_csrf_token="))
    {
        let masked = session::masked_csrf_token(&token);
        if let Ok(v) = HeaderValue::from_str(&session::csrf_set_cookie(&masked)) {
            res.headers_mut().append(header::SET_COOKIE, v);
        }
    }
    let discard_flash = discard_flash && after_actions;
    let sweep_flash = res.extensions().get::<SweepFlash>().is_some();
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
    // `PseudonymSession#save_cookie` from `persist_by_cookie` (unless the
    // handler already set or deleted `pseudonym_credentials`, e.g. logout)
    if let Some(cookie) = seen.remember.as_ref().and_then(|r| r.set_cookie.as_deref())
        && !res.headers().get_all(header::SET_COOKIE).iter().any(|v| v.as_bytes().starts_with(b"pseudonym_credentials="))
        && let Ok(v) = HeaderValue::from_str(cookie)
    {
        res.headers_mut().append(header::SET_COOKIE, v);
    }
    let has_remember = seen.remember.is_some();
    let key = &app.cookie_key;
    let has_preferences = seen.locale.is_some() || seen.timezone.is_some();
    let pending = UserIdSlot(Arc::new(Mutex::new(Seen {
        locale: seen.locale,
        timezone: seen.timezone,
        store: seen.store,
        browser: seen.browser,
        remember: seen.remember,
        ..Seen::default()
    })));
    let now = clock.now().timestamp();
    let edit = |entries: &mut Vec<(Value, Value)>, sweep: bool| {
        let mut changed = false;
        if discard_flash || sweep {
            let before = entries.len();
            entries.retain(|(k, _)| !matches!(k, Value::Str(s) if s.bytes == b"flash"));
            changed |= entries.len() != before;
        }
        pending.apply(entries) || changed
    };
    let prefix = format!("{}=", session::COOKIE);
    let written: Vec<HeaderValue> = res.headers().get_all(header::SET_COOKIE).iter().cloned().collect();
    if let Some(i) = written.iter().position(|v| v.to_str().is_ok_and(|c| c.starts_with(&prefix))) {
        let value = written[i].to_str().unwrap_or_default()[prefix.len()..].split(';').next().unwrap_or_default().to_string();
        if let Some(entries) = session::entries(key, &value) {
            let original = raw.as_deref().and_then(|r| session::entries(key, r));
            let sweep = sweep_flash && original.as_ref().is_some_and(|old| {
                old.iter().any(|entry| matches!(&entry.0, Value::Str(s) if s.bytes == b"flash") && entries.contains(entry))
            });
            let cookie = commit(entries, original.as_deref(), |e| edit(e, sweep)).and_then(|e| session::fresh(key, now, e));
            res.headers_mut().remove(header::SET_COOKIE);
            for (j, v) in written.into_iter().enumerate() {
                if j != i {
                    res.headers_mut().append(header::SET_COOKIE, v);
                } else if let Some(c) = cookie.as_deref().and_then(|c| HeaderValue::from_str(c).ok()) {
                    res.headers_mut().append(header::SET_COOKIE, c);
                }
            }
        }
        return res;
    }
    if seen.store.is_none() && seen.browser.is_none() && !has_remember && !has_preferences && !discard_flash && !sweep_flash {
        return res;
    }
    let cookie = match raw {
        Some(raw) => session::rewritten(key, &raw, now, |e| edit(e, sweep_flash)),
        // a new session: the store's id, then what the request wrote
        None if seen.store.is_some() || seen.browser.is_some() || has_remember || has_preferences => rc.and_then(|rc| rc.session_id()).and_then(|sid| {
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
