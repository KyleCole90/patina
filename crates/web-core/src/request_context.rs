//! `RequestContext::Generator` and `RequestContext::Session` (the
//! `request_context` gem) for Rust-served responses: the request id, the
//! `X-Request-Context-Id`, `X-Session-Id` and `X-Canvas-Meta` headers, and
//! the `log_session_id` cookie. A proxied response carries Rails' own.
//!
//! The meta header collects `name=value;` pairs in the order Rails adds
//! them: the queue time and trace ids here, the access token in `Ctx::build`,
//! the controller and action, the context and page view after the action,
//! and the throttle's resource use last.

use std::fmt::Display;
use std::sync::{Arc, Mutex};

use axum::extract::{Request, State};
use axum::http::{HeaderValue, header};
use axum::middleware::Next;
use axum::response::Response;

use crate::AppState;

#[derive(Clone)]
pub struct RequestContext(Arc<Mutex<Inner>>);

struct Inner {
    id: String,
    meta: String,
    /// Incoming log_session_id, before a new session can be created.
    log_session_id: Option<String>,
    /// `env["rack.session.options"][:id]`, once the session was loaded.
    session_id: Option<String>,
    /// `store_request_meta` ran (the controller and action).
    request_meta: bool,
}

impl RequestContext {
    fn with<T>(&self, f: impl FnOnce(&mut Inner) -> T) -> T {
        f(&mut self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// `RequestContext::Generator.request_id`.
    pub fn id(&self) -> String {
        self.with(|i| i.id.clone())
    }

    /// The meta headers added so far (`RequestContext::Generator`'s, mid-action).
    pub fn meta(&self) -> String {
        self.with(|i| i.meta.clone())
    }

    /// `add_meta_header`: a blank value adds nothing.
    pub fn add_meta(&self, name: &str, value: impl Display) {
        let v = value.to_string();
        if v.trim().is_empty() {
            return;
        }
        self.with(|i| {
            i.meta.push_str(name);
            i.meta.push('=');
            i.meta.push_str(&v);
            i.meta.push(';');
        });
    }

    pub fn log_session_id(&self) -> Option<String> {
        self.with(|i| i.log_session_id.clone())
    }

    /// Parameter parsing, or a prepended filter (`load_user`), can stop the
    /// request before controller callbacks run.
    pub fn skip_action_meta(&self) {
        self.with(|i| i.request_meta = true);
    }

    /// `store_request_meta`: the route's controller and action, once.
    pub fn store_request_meta(&self, method: &str, path: &str) {
        if self.with(|i| std::mem::replace(&mut i.request_meta, true)) {
            return;
        }
        if let Some((c, a)) = crate::route_actions::find(method, path) {
            self.add_meta("o", c);
            self.add_meta("n", a);
        }
    }

    /// The session's id, the first time something reads it.
    pub fn load_session_id(&self, id: &str) {
        self.with(|i| {
            if i.session_id.is_none() && !id.is_empty() {
                i.session_id = Some(id.to_string());
            }
        });
    }

    /// A request whose new session is never written sends no
    /// `log_session_id` (Rails has no session id to log).
    pub fn forget_session_id(&self) {
        self.with(|i| i.session_id = None);
    }

    /// `reset_session` gave the request a new session id.
    pub fn replace_session_id(&self, id: &str) {
        self.with(|i| i.session_id = Some(id.to_string()));
    }

    pub fn session_id(&self) -> Option<String> {
        self.with(|i| i.session_id.clone())
    }
}

pub async fn layer(State(app): State<AppState>, mut req: Request, next: Next) -> Response {
    let rc = RequestContext(Arc::new(Mutex::new(Inner {
        id: crate::page::uuid_v4(),
        log_session_id: crate::api::error_report::log_session_id(req.headers()),
        meta: String::new(),
        session_id: None,
        request_meta: false,
    })));
    {
        let h = |n: &str| req.headers().get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
        // `store_request_queue_time`, `store_cloudfront_id`, `store_alb_trace_id`
        if let Some(start) = h("x-request-start").as_deref().and_then(queue_start) {
            let now = chrono::Utc::now().timestamp_micros();
            rc.add_meta("q", now - start);
        }
        if let Some(v) = h("x-amz-cf-id") {
            rc.add_meta("cfid", v);
        }
        if let Some(v) = h("x-amzn-trace-id") {
            rc.add_meta("tid", v);
        }
    }
    if app.test_mode && req.headers().contains_key("x-canvas-test-reset") {
        crate::session_sync::forget_global_base();
    }
    // `set_response_headers`' `HostUrl.context_hosts`
    let csp_host = req.headers().get("x-canvas-test-host").and_then(|v| v.to_str().ok()).filter(|_| app.test_mode)
        .unwrap_or("localhost").to_string();
    let api = req.uri().path().starts_with("/api/");
    req.extensions_mut().insert(rc.clone());
    let mut res = canvas_db::shards::with_base_write_pool(
        app.db.default_pool().clone(),
        crate::after_write::scope(next.run(req)),
    )
    .await;
    let (id, meta, sid, controller) =
        rc.with(|i| (i.id.clone(), std::mem::take(&mut i.meta), i.session_id.clone(), i.request_meta));
    // the routing 404 commits no cookie
    let routing_error = res.extensions().get::<crate::proxy::RoutingError>().is_some();
    let halted = matches!(crate::session_sync::Filters::of(&res), Some(crate::session_sync::Filters::Halted));
    // a page renders its own CSP (or none when `@embeddable`); a redirect
    // the action issued gets the after_action's
    // so does a layoutless response from an action that ran (a JSON
    // `render_unauthorized_action`)
    let ran = matches!(crate::session_sync::Filters::of(&res), Some(crate::session_sync::Filters::Ran));
    let layout = res.extensions().get::<crate::page::LayoutRendered>().is_some();
    let csp = !halted && (api || res.status().is_redirection() || (ran && !layout));
    let hs = res.headers_mut();
    if controller || routing_error {
        controller_headers(hs, Some(csp_host.as_str()).filter(|_| csp));
    }
    if let Some(sid) = &sid {
        if let Ok(v) = HeaderValue::from_str(sid) {
            hs.insert("x-session-id", v);
        }
        if let Ok(v) = HeaderValue::from_str(&crate::session::log_session_id_cookie(sid))
            && !routing_error
        {
            hs.append(header::SET_COOKIE, v);
        }
    }
    if let Ok(v) = HeaderValue::from_str(&id) {
        hs.insert("x-request-context-id", v);
    }
    if !meta.is_empty()
        && let Ok(v) = HeaderValue::from_str(&meta)
    {
        hs.insert("x-canvas-meta", v);
    }
    res
}

/// What every controller response carries in Rails, unless the action set
/// its own: `config.action_dispatch.default_headers` (config/application.rb
/// drops `X-Frame-Options` and sets `Referrer-Policy`), and for an API
/// response or a redirect `set_response_headers`' `frame-ancestors` CSP,
/// which `rescue_exception` also adds, so only a halted chain
/// ([`crate::session_sync::Filters::Halted`]) lacks it. Static files and throttle rejections never
/// reach a controller and get neither.
fn controller_headers(hs: &mut axum::http::HeaderMap, csp_host: Option<&str>) {
    for (k, v) in [
        ("x-xss-protection", "1; mode=block"),
        ("x-content-type-options", "nosniff"),
        ("x-download-options", "noopen"),
        ("x-permitted-cross-domain-policies", "none"),
        ("referrer-policy", "no-referrer-when-downgrade"),
    ] {
        if !hs.contains_key(k) {
            hs.insert(k, HeaderValue::from_static(v));
        }
    }
    if let Some(host) = csp_host
        && !hs.contains_key(header::CONTENT_SECURITY_POLICY)
        && let Ok(v) = HeaderValue::from_str(&format!("frame-ancestors 'self' {host};"))
    {
        hs.insert(header::CONTENT_SECURITY_POLICY, v);
    }
}

/// `X-Request-Start: t=<microseconds>`.
fn queue_start(v: &str) -> Option<i64> {
    let i = v.find("t=")?;
    let digits: String = v[i + 2..].chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_queue_start() {
        assert_eq!(queue_start("t=1700000000123456"), Some(1_700_000_000_123_456));
        assert_eq!(queue_start("x"), None);
    }

    #[test]
    fn meta_skips_blank_values() {
        let rc = RequestContext(Arc::new(Mutex::new(Inner {
            id: "x".into(),
            log_session_id: None,
            meta: String::new(),
            session_id: None,
            request_meta: false,
        })));
        rc.add_meta("a", 1);
        rc.add_meta("b", "");
        rc.add_meta("c", "t");
        assert_eq!(rc.with(|i| i.meta.clone()), "a=1;c=t;");
    }
}
