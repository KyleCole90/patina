//! `ApplicationController`'s page view callbacks for Rust-served requests:
//! `set_page_view` (before the action) and `log_page_view` (after it:
//! `add_interaction_seconds`, `log_participation`, `log_gets`,
//! `finalize_page_view`), with `PageView#store`.
//!
//! [`layer`] puts a [`Slot`] in the request's extensions and runs the route
//! inside [`canvas_db::asset_access::scope`], so the asset user access a
//! handler logs is the page view's `asset_user_access_id`. `Ctx::build`
//! fills in the logged-in user; a handler may name `@context` or turn page
//! views off. A proxied request is left to Rails, which logs its own.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::extract::{Request, State};
use axum::http::{HeaderValue, Method, header};
use axum::middleware::Next;
use axum::response::Response;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use canvas_db::page_views::{self, Config, NewPageView};
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use serde_json::json;
use sha2::Sha256;

use crate::AppState;
use crate::ctx::Clock;
use crate::proxy::Proxied;

/// The request's page view state, shared by [`layer`], `Ctx::build` and the
/// handler.
#[derive(Clone)]
pub struct Slot(Arc<Mutex<Inner>>);

struct Inner {
    /// `RequestContext::Generator.request_id`: the page view's id.
    request_id: String,
    started: Instant,
    user: Option<User>,
    /// `@context`, when it is one of `PageView::CONTEXT_TYPES`.
    context: Option<(&'static str, i64)>,
    /// `disable_page_views`.
    disabled: bool,
    /// `params[:page_view_token]` and `params[:interaction_seconds]`.
    interaction: Option<(String, String)>,
    /// A POST with `_method=PUT`, which Rails sees as a PUT.
    put_override: bool,
}

/// What `set_page_view` and `finalize_page_view` read from the request.
#[derive(Clone)]
pub(crate) struct User {
    pub config: Config,
    pub user_id: i64,
    pub global_user_id: i64,
    pub real_user_id: Option<i64>,
    /// `@domain_root_account.id`.
    pub account_id: i64,
    /// `@access_token.developer_key_id`.
    pub developer_key_id: Option<i64>,
    /// `request.session_options[:id]`.
    pub session_id: String,
    pub api: bool,
    pub clock: Clock,
    /// `Time.zone.now` when `set_page_view` generated the page view.
    pub created_at: DateTime<Utc>,
}

impl Slot {
    fn new() -> Slot {
        Slot(Arc::new(Mutex::new(Inner {
            request_id: crate::page::uuid_v4(),
            started: Instant::now(),
            user: None,
            context: None,
            disabled: false,
            interaction: None,
            put_override: false,
        })))
    }

    fn with<T>(&self, f: impl FnOnce(&mut Inner) -> T) -> T {
        f(&mut self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub fn request_id(&self) -> String {
        self.with(|s| s.request_id.clone())
    }

    pub(crate) fn set_user(&self, user: User) {
        self.with(|s| s.user = Some(user));
    }

    /// `@context`; only the types a page view keeps are stored.
    pub fn set_context(&self, context_type: &str, id: i64) {
        let t = match context_type {
            "Course" => "Course",
            "Account" => "Account",
            "Group" => "Group",
            "User" => "User",
            "UserProfile" => "UserProfile",
            _ => return,
        };
        self.with(|s| s.context = Some((t, id)));
    }

    /// `@context` from its asset string (`course_1`, `user_2`).
    pub fn set_context_asset(&self, asset: &str) {
        let Some((kind, id)) = asset.rsplit_once('_') else { return };
        let Ok(id) = id.parse() else { return };
        let t = match kind {
            "course" => "Course",
            "account" => "Account",
            "group" => "Group",
            "user" => "User",
            _ => return,
        };
        self.set_context(t, id);
    }

    /// A context `get_context` would set, unless the handler named one.
    pub(crate) fn default_context(&self, context_type: &'static str, id: i64) {
        self.with(|s| {
            if s.context.is_none() {
                s.context = Some((context_type, id));
            }
        });
    }

    /// `disable_page_views`.
    pub fn disable(&self) {
        self.with(|s| s.disabled = true);
    }

    /// `Rack::MethodOverride` turned this POST into a PUT.
    pub(crate) fn method_override_put(&self) {
        self.with(|s| s.put_override = true);
    }

    pub(crate) fn note_interaction(&self, token: Option<&str>, seconds: Option<&str>) {
        if let (Some(t), Some(s)) = (token, seconds) {
            self.with(|st| st.interaction = Some((t.to_string(), s.to_string())));
        }
    }

    /// The page view `set_page_view` generated, for the layout: its id and
    /// `page_view_update_url`. `None` when there is none.
    pub(crate) fn generated(&self, jwt_key: &str) -> Option<(String, String)> {
        self.with(|s| {
            let u = s.user.as_ref()?;
            u.config.enabled.then(|| ())?;
            let token = token(&s.request_id, Some(u.global_user_id), u.created_at, jwt_key);
            Some((s.request_id.clone(), format!("/page_views/{}?page_view_token={token}", s.request_id)))
        })
    }
}

pub async fn layer(State(app): State<AppState>, mut req: Request, next: Next) -> Response {
    let slot = Slot::new();
    req.extensions_mut().insert(slot.clone());
    let method = req.method().clone();
    let xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let (url, user_agent) = {
        let h = |n: &str| req.headers().get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
        let scheme = h("x-forwarded-proto").unwrap_or_else(|| "http".into());
        let host = h("host").unwrap_or_else(|| "localhost".into());
        let pq = req.uri().path_and_query().map(|p| p.as_str().to_string()).unwrap_or_else(|| req.uri().path().to_string());
        (page_views::filter_uri(&format!("{scheme}://{host}{pq}")), h("user-agent"))
    };
    let remote_ip = crate::remote_ip::remote_ip(req.headers(), crate::remote_ip::peer(&req)).map(|ip| ip.to_string());
    let route = crate::route_actions::find(method.as_str(), req.uri().path());
    let path = req.uri().path().to_string();
    let user_request_param = req.uri().query().is_some_and(|q| q.split('&').any(|p| p.split('=').next() == Some("user_request")));

    let (mut res, accessed) = canvas_db::asset_access::scope(next.run(req)).await;
    if res.extensions().get::<Proxied>().is_some() {
        return res;
    }
    let st = slot.with(|s| Inner {
        request_id: s.request_id.clone(),
        started: s.started,
        user: s.user.take(),
        context: s.context,
        disabled: s.disabled,
        interaction: s.interaction.take(),
        put_override: s.put_override,
    });
    let Some(u) = st.user else { return res };
    // `log_page_view` is an `after_action`: a filter that rendered or an
    // exception (Rust's 4xx and 5xx answers) skips it
    if st.disabled || res.status().is_client_error() || res.status().is_server_error() {
        return res;
    }
    let method = if st.put_override { Method::PUT } else { method };
    let pool = app.db.default_pool();
    let jwt_key = match crate::page::assets::get() {
        Ok(a) => a.jwt_key.clone(),
        Err(_) => return res,
    };
    let now = u.clock.now();
    // `set_page_view`
    let mut generated = u.config.enabled && !xhr && method == Method::GET;
    let mut update = false;
    let mut participated = None;
    let mut aua = None;

    // `add_interaction_seconds`
    if let Some((tok, secs)) = st.interaction.filter(|_| (xhr || method == Method::PUT) && u.config.enabled) {
        if let Some(found) = interaction_update(pool, &u, &tok, &secs, &jwt_key, st.context, now).await {
            let (request_id, created_at, user_global_id, seconds_param) = found;
            let t = token(&request_id, user_global_id, created_at, &jwt_key);
            if let Ok(v) = HeaderValue::from_str(&format!("/page_views/{request_id}?page_view_token={t}")) {
                res.headers_mut().insert("x-canvas-page-view-update-url", v);
            }
            let _ = seconds_param;
            update = true;
        }
    }
    // `log_participation`
    if let Some(a) = accessed.filter(|a| a.participated || !update) {
        if !generated && a.participated && u.config.enabled {
            generated = true;
        }
        if generated {
            participated = Some(a.participated);
            aua = Some(a.id);
        }
        update = true;
    }
    // `log_gets`
    let html = res
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.contains("html"));
    let gets = generated && !xhr && method == Method::GET && (html || u.api);
    // `finalize_page_view` and `store`
    if !(generated && (update || gets)) {
        return res;
    }
    if u.config.db {
        let context = match action_context(pool, route, &path, &u).await {
            Some(c) => Some(c),
            None => st.context.or_else(|| api_group_context(&path)),
        };
        let pv = NewPageView {
            request_id: &st.request_id,
            session_id: Some(u.session_id.as_str()),
            user_id: u.user_id,
            real_user_id: u.real_user_id,
            account_id: u.account_id,
            developer_key_id: u.developer_key_id,
            url: &url,
            context_type: context.map(|c| c.0),
            context_id: context.map(|c| c.1),
            controller: route.map(|r| r.0),
            action: route.map(|r| r.1),
            user_request: (user_request_param || (!xhr && method == Method::GET)).then_some(true),
            render_time: gets.then(|| st.started.elapsed().as_secs_f64()),
            user_agent: user_agent.as_deref(),
            http_method: &method.as_str().to_ascii_lowercase(),
            remote_ip: remote_ip.as_deref(),
            asset_user_access_id: aua,
            participated,
            now: u.created_at.naive_utc(),
        };
        if let Err(e) = page_views::insert(pool, &pv).await {
            tracing::warn!("page_view insert failed: {e}");
        }
    }
    if u.config.redis_user_counts {
        let exp = canvas_db::settings::get(pool, "page_views_active_user_exptime")
            .await
            .ok()
            .flatten()
            .and_then(|v| v.trim().parse::<i64>().ok())
            .unwrap_or(86_400);
        crate::throttle::redis_user_count(&app, &page_views::user_count_bucket(u.created_at), u.global_user_id, exp).await;
    }
    res
}

/// The `@context` an action sets itself, where neither the page nor
/// `get_context` names it: the user's profile (`profile_controller.rb`, saved
/// by the page view's `belongs_to` autosave when it is new), and the API's
/// `courses#show` and `groups#show`.
async fn action_context(
    pool: &canvas_db::PgPool,
    route: Option<(&str, &str)>,
    path: &str,
    u: &User,
) -> Option<(&'static str, i64)> {
    let segs: Vec<&str> = path.trim_matches('/').split('/').collect();
    let profile_of = match (route?, segs.as_slice()) {
        (("profile", "settings" | "communication" | "observees" | "content_shares" | "qr_mobile_login"), ["profile", ..]) => {
            Some(u.user_id)
        }
        // `@context = @user.profile if @user == @current_user`
        (("profile", "show"), ["profile"]) => Some(u.user_id),
        (("profile", "show"), ["about", id]) => id.parse().ok().filter(|id| *id == u.user_id),
        // `/api/v1/users/:user_id/profile`: `@user.profile`
        (("profile", "settings"), ["api", "v1", "users", id, "profile"]) => {
            if *id == "self" { Some(u.user_id) } else { id.parse().ok() }
        }
        (("courses", "show"), ["api", "v1", "courses", id] | ["api", "v1", "accounts", _, "courses", id]) => {
            let id = canvas_db::recent_activity::resolve_active_course_id(pool, id, u.account_id).await.ok()??;
            return Some(("Course", id));
        }
        (("groups", "show"), ["api", "v1", "groups", id]) => return id.parse().ok().map(|id| ("Group", id)),
        _ => None,
    }?;
    let id = page_views::user_profile_id(pool, profile_of).await.ok()?;
    Some(("UserProfile", id))
}

/// `get_context`'s group for a group-scoped API route
/// (`/api/v1/groups/:group_id/...`), when nothing else named `@context`.
fn api_group_context(path: &str) -> Option<(&'static str, i64)> {
    let rest = path.strip_prefix("/api/v1/groups/")?;
    let (id, sub) = rest.split_once('/')?;
    (!sub.is_empty()).then_some(())?;
    id.parse().ok().map(|id| ("Group", id))
}

/// `add_interaction_seconds`'s `find_for_update`, `do_update` and save for a
/// `page_view_token`. Returns the page view's id, `created_at`, global user
/// id (for the next update url) and the seconds param.
async fn interaction_update(
    pool: &canvas_db::PgPool,
    u: &User,
    tok: &str,
    secs: &str,
    jwt_key: &str,
    context: Option<(&'static str, i64)>,
    now: DateTime<Utc>,
) -> Option<(String, DateTime<Utc>, Option<i64>, String)> {
    let claims = crate::file_store::decode_jwt(tok, &[jwt_key.to_string()], now.timestamp())?;
    let request_id = claims.get("i")?.as_str()?.to_string();
    let token_created = claims
        .get("c")
        .and_then(|c| c.as_str())
        .and_then(|c| DateTime::parse_from_rfc3339(c).ok())
        .map(|c| c.with_timezone(&Utc));
    let param = ruby_to_i(secs);
    if !(u.config.db && u.config.updates_enabled) {
        // a new, unsaved page view: `store` finds no user and saves nothing
        return Some((request_id, token_created.unwrap_or(now), None, secs.to_string()));
    }
    if u.config.pv4 {
        return None;
    }
    let (user_id, seconds, created_at, updated_at, context_id) = page_views::find(pool, &request_id).await.ok()??;
    let created_at = created_at.and_utc();
    let mut seconds = seconds.unwrap_or(0.0);
    if param > 0 {
        seconds += param as f64;
    } else {
        let since = (now - updated_at.and_utc()).as_seconds_f64();
        seconds += since.min(5.0);
        seconds = seconds.min((now - created_at).as_seconds_f64());
    }
    let context = context.filter(|_| context_id.is_none());
    if let Err(e) = page_views::update_interaction(
        pool,
        &request_id,
        seconds,
        u.account_id,
        u.developer_key_id,
        context,
        now.naive_utc(),
    )
    .await
    {
        tracing::warn!("page_view update failed: {e}");
    }
    let base = crate::session_sync::global_base(pool).await.unwrap_or(0);
    Some((request_id, created_at, Some(base + user_id), secs.to_string()))
}

/// Ruby's `String#to_i`: leading digits with an optional sign, else 0.
fn ruby_to_i(s: &str) -> i64 {
    let s = s.trim_start();
    let (neg, rest) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '_').filter(|c| *c != '_').collect();
    let n: i64 = digits.parse().unwrap_or(0);
    if neg { -n } else { n }
}

/// `CanvasSecurity::PageViewJwt.generate`: HS256 JWT over `{i, u, c}`.
pub(crate) fn token(request_id: &str, global_user_id: Option<i64>, created_at: DateTime<Utc>, key: &str) -> String {
    let head = URL_SAFE_NO_PAD.encode(br#"{"typ":"JWT","alg":"HS256"}"#);
    let centis = created_at.timestamp_subsec_nanos() / 10_000_000;
    let created_str = format!("{}.{:02}Z", created_at.format("%Y-%m-%dT%H:%M:%S"), centis);
    let body = URL_SAFE_NO_PAD.encode(json!({ "i": request_id, "u": global_user_id, "c": created_str }).to_string());
    let signing = format!("{head}.{body}");
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).expect("any key length");
    mac.update(signing.as_bytes());
    format!("{signing}.{}", URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_i_reads_leading_digits() {
        assert_eq!(ruby_to_i("42"), 42);
        assert_eq!(ruby_to_i("12abc"), 12);
        assert_eq!(ruby_to_i("abc"), 0);
        assert_eq!(ruby_to_i("-3"), -3);
    }

    #[test]
    fn token_matches_rails_shape() {
        let ts = chrono::DateTime::from_timestamp(1_764_233_712, 340_000_000).unwrap();
        let t = token("req-1", Some(42), ts, "k");
        let parts: Vec<_> = t.split('.').collect();
        let head = String::from_utf8(URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
        let body = String::from_utf8(URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
        assert_eq!(head, r#"{"typ":"JWT","alg":"HS256"}"#);
        assert_eq!(body, r#"{"i":"req-1","u":42,"c":"2025-11-27T08:55:12.34Z"}"#);
    }

    #[test]
    fn token_roundtrips_through_decode() {
        let t = DateTime::parse_from_rfc3339("2026-12-01T10:00:00.123Z").unwrap().with_timezone(&Utc);
        let tok = token("req-1", Some(42), t, "k");
        let c = crate::file_store::decode_jwt(&tok, &["k".to_string()], 0).unwrap();
        assert_eq!(c["i"], "req-1");
        assert_eq!(c["u"], 42);
        assert_eq!(c["c"], "2026-12-01T10:00:00.12Z");
    }
}
