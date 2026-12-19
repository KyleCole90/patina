//! `ApplicationController`'s page view callbacks for Rust-served requests:
//! `set_page_view` (before the action) and `log_page_view` (after it:
//! `add_interaction_seconds`, `log_participation`, `log_gets`,
//! `finalize_page_view`), with `PageView#store`.
//!
//! [`layer`] puts a [`Slot`] in the request's extensions and runs the route
//! inside [`canvas_db::asset_access::scope`], so the asset user access a
//! handler logs is the page view's `asset_user_access_id`, written once the
//! handler answered. `Ctx::build` fills in the logged-in user; a handler may
//! name `@context` or turn page views off. A proxied request is left to
//! Rails, which logs its own.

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

/// The request's page view state, shared by [`layer`], `Ctx::build` and the
/// handler.
#[derive(Clone)]
pub struct Slot(Arc<Mutex<Inner>>);

struct Inner {
    /// `RequestContext::Generator.request_id`: the page view's id.
    request_id: String,
    started: Instant,
    user: Option<User>,
    /// `@context`: one of `PageView::CONTEXT_TYPES`, or a section or
    /// enrollment, which only the meta header shows.
    context: Option<(&'static str, i64)>,
    /// A before_action raised before `get_context` set `@context`.
    no_context: bool,
    /// The action loaded `@context` itself ([`Slot::own_context`]); nothing
    /// replaces it.
    own_context: bool,
    /// `disable_page_views`.
    disabled: bool,
    /// `params[:page_view_token]` and `params[:interaction_seconds]`.
    interaction: Option<(String, String)>,
    /// A POST with `_method=PUT`, which Rails sees as a PUT.
    put_override: bool,
}

/// What `set_page_view` and `finalize_page_view` read from the request.
#[derive(Clone)]
pub struct User {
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

/// `PageView::CONTEXT_TYPES`.
fn page_view_type(c: &(&'static str, i64)) -> bool {
    matches!(c.0, "Course" | "Account" | "Group" | "User" | "UserProfile")
}

impl Slot {
    fn new(request_id: String) -> Slot {
        Slot(Arc::new(Mutex::new(Inner {
            request_id,
            started: Instant::now(),
            user: None,
            context: None,
            no_context: false,
            own_context: false,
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

    pub fn set_user(&self, user: User) {
        self.with(|s| s.user = Some(user));
    }

    /// `@context`. A page view keeps only `PageView::CONTEXT_TYPES`; a
    /// section or enrollment (`course_paces#load_context`) reaches only the
    /// meta header's `t=`/`i=`.
    pub fn set_context(&self, context_type: &str, id: i64) {
        let t = match context_type {
            "Course" => "Course",
            "Account" => "Account",
            "Group" => "Group",
            "User" => "User",
            "UserProfile" => "UserProfile",
            "CourseSection" => "CourseSection",
            "StudentEnrollment" => "StudentEnrollment",
            "TeacherEnrollment" => "TeacherEnrollment",
            "TaEnrollment" => "TaEnrollment",
            "DesignerEnrollment" => "DesignerEnrollment",
            "ObserverEnrollment" => "ObserverEnrollment",
            "StudentViewEnrollment" => "StudentViewEnrollment",
            _ => return,
        };
        self.with(|s| {
            if !s.no_context && !s.own_context {
                s.context = Some((t, id));
            }
        });
    }

    /// `@context` a before_action loaded from a param (`course_paces`'
    /// enrollment or section): the course loaded after it doesn't replace it.
    pub fn own_context(&self, context_type: &str, id: i64) {
        self.set_context(context_type, id);
        self.with(|s| s.own_context = s.context.is_some());
    }

    /// A before_action raised (a 404) before `get_context` ran, so
    /// `@context` stays nil whatever the path names.
    pub fn no_context(&self) {
        self.with(|s| {
            s.context = None;
            s.no_context = true;
        });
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
    pub fn default_context(&self, context_type: &'static str, id: i64) {
        self.with(|s| {
            if s.context.is_none() && !s.no_context {
                s.context = Some((context_type, id));
            }
        });
    }

    /// `disable_page_views`.
    pub fn disable(&self) {
        self.with(|s| s.disabled = true);
    }

    /// `Rack::MethodOverride` turned this POST into a PUT.
    pub fn method_override_put(&self) {
        self.with(|s| s.put_override = true);
    }

    pub fn note_interaction(&self, token: Option<&str>, seconds: Option<&str>) {
        if let (Some(t), Some(s)) = (token, seconds) {
            self.with(|st| st.interaction = Some((t.to_string(), s.to_string())));
        }
    }

    /// The page view `set_page_view` generated, for the layout: its id and
    /// `page_view_update_url`. `None` when there is none.
    pub fn generated(&self, jwt_key: &str) -> Option<(String, String)> {
        self.with(|s| {
            let u = s.user.as_ref()?;
            u.config.enabled.then(|| ())?;
            let token = token(&s.request_id, Some(u.global_user_id), u.created_at, jwt_key);
            Some((s.request_id.clone(), format!("/page_views/{}?page_view_token={token}", s.request_id)))
        })
    }
}

pub async fn layer(State(app): State<AppState>, mut req: Request, next: Next) -> Response {
    let rc = req.extensions().get::<crate::request_context::RequestContext>().cloned();
    let slot = Slot::new(rc.as_ref().map_or_else(crate::page::uuid_v4, |rc| rc.id()));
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
    let vary = crate::page::should_apply_vary(&path, req.headers());
    let user_request_param = req.uri().query().is_some_and(|q| q.split('&').any(|p| p.split('=').next() == Some("user_request")));

    let (mut res, accessed, aua_error) = canvas_db::asset_access::scope(canvas_db::submission_callbacks::scope_request(next.run(req)), |_| true).await;
    if let Some(e) = aua_error {
        tracing::error!(error = ?e, "asset user access");
    }
    if vary && res.extensions().get::<crate::page::LayoutRendered>().is_some() && !res.headers().contains_key(header::VARY) {
        res.headers_mut().insert(header::VARY, HeaderValue::from_static("Accept"));
    }
    let st = slot.with(|s| Inner {
        request_id: s.request_id.clone(),
        started: s.started,
        user: s.user.take(),
        context: s.context,
        no_context: s.no_context,
        own_context: s.own_context,
        disabled: s.disabled,
        interaction: s.interaction.take(),
        put_override: s.put_override,
    });
    if let Some(rc) = &rc {
        rc.store_request_meta(method.as_str(), &path);
    }
    // the `after_action`s: a filter that rendered or an exception skip
    // them; an unmarked 4xx or 5xx is one of those, and an action that
    // rendered one (`authorized_action` refusing) is marked `Ran`
    let filters = crate::session_sync::Filters::of(&res);
    let failed = res.status().is_client_error() || res.status().is_server_error();
    let ran = match filters {
        Some(crate::session_sync::Filters::Halted) => false,
        Some(crate::session_sync::Filters::Ran) => true,
        None => !failed,
    };
    let pool = app.db.default_pool();
    // `@context`: the action's own, else the page's or `get_context`'s
    let own = if ran { action_context(pool, route, &path, st.user.as_ref()).await } else { None };
    // `set_response_headers`: `store_context_meta(@context)` (a new profile
    // has no id yet). `rescue_exception` calls it too, and an action that
    // rendered a 4xx ran its after_actions, so only a halted chain skips it.
    let halted = matches!(filters, Some(crate::session_sync::Filters::Halted));
    if let Some(rc) = rc.as_ref().filter(|_| !halted) {
        let meta = match own {
            Some(Context::Profile(user_id)) => {
                Some(("UserProfile", page_views::existing_user_profile_id(pool, user_id).await.ok().flatten()))
            }
            Some(Context::Row(t, id)) => Some((t, Some(id))),
            None => match st.context {
                Some(c) => Some(c),
                None if st.no_context => None,
                None => route_context(pool, method.as_str(), &path, st.user.as_ref(), res.status()).await,
            }
            .map(|(t, id)| (t, Some(id))),
        };
        if let Some((t, id)) = meta {
            rc.add_meta("t", t);
            rc.add_meta("i", id.map(|i| i.to_string()).unwrap_or_default());
        }
    }
    if !ran {
        return res;
    }
    let Some(u) = st.user else { return res };
    if st.disabled {
        return res;
    }
    let method = if st.put_override { Method::PUT } else { method };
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
        if let Some(up) = interaction_update(pool, &u, &tok, &secs, &jwt_key, st.context.filter(page_view_type), now).await {
            let created = iso8601_2(up.created_at);
            if up.saved {
                let t = token(&up.request_id, up.user_global_id, up.created_at, &jwt_key);
                if let Ok(v) = HeaderValue::from_str(&format!("/page_views/{}?page_view_token={t}", up.request_id)) {
                    res.headers_mut().insert("x-canvas-page-view-update-url", v);
                }
            } else {
                // `find_for_update`'s new page view has an id and no user
                let t = token(&up.request_id, None, up.created_at, &jwt_key);
                if let Ok(v) = HeaderValue::from_str(&format!("/page_views/{}?page_view_token={t}", up.request_id)) {
                    res.headers_mut().insert("x-canvas-page-view-update-url", v);
                }
            }
            if let Some(rc) = &rc {
                // `store_interaction_seconds_update`, then `finalize_page_view`'s
                // `store_page_view_meta`
                rc.add_meta("r", format!("{}|{created}|{secs}", up.request_id));
                rc.add_meta("x", crate::throttle::ruby_float(up.seconds));
                rc.add_meta("p", if up.participated { "t" } else { "f" });
                rc.add_meta("e", up.asset_user_access_id.map(|i| i.to_string()).unwrap_or_default());
                rc.add_meta("f", created);
            }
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
        let context = match own {
            Some(Context::Profile(user_id)) => page_views::user_profile_id(pool, user_id).await.ok().map(|id| ("UserProfile", id)),
            Some(Context::Row(t, id)) => Some((t, id)),
            None => match st.context {
                Some(c) => Some(c).filter(page_view_type),
                None if st.no_context => None,
                None => route_context(pool, method.as_str(), &path, Some(&u), res.status())
                    .await
                    .filter(|(t, _)| matches!(*t, "Course" | "Account" | "Group" | "User")),
            },
        };
        let pv = NewPageView {
            request_id: &st.request_id,
            session_id: Some(u.session_id.as_str()).filter(|s| !s.is_empty()),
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
    // `store_page_view_meta`
    if let Some(rc) = &rc {
        rc.add_meta("x", "5.0");
        rc.add_meta("p", if participated == Some(true) { "t" } else { "f" });
        rc.add_meta("e", aua.map(|i| i.to_string()).unwrap_or_default());
        rc.add_meta("f", iso8601_2(u.created_at));
    }
    res
}

/// An `@context` the action sets itself.
#[derive(Clone, Copy)]
enum Context {
    Row(&'static str, i64),
    /// `user.profile`, which may not be saved yet.
    Profile(i64),
}

/// The `@context` an action sets itself, where neither the page nor
/// `get_context` names it: the user's profile (`profile_controller.rb`, saved
/// by the page view's `belongs_to` autosave when it is new), and the API's
/// `courses#show` and `groups#show`.
async fn action_context(
    pool: &canvas_db::PgPool,
    route: Option<(&str, &str)>,
    path: &str,
    u: Option<&User>,
) -> Option<Context> {
    let path = path.strip_suffix(".json").unwrap_or(path);
    let segs: Vec<&str> = path.trim_matches('/').split('/').collect();
    let me = u.map(|u| u.user_id);
    match (route?, segs.as_slice()) {
        (("profile", "settings" | "communication" | "observees" | "content_shares" | "qr_mobile_login"), ["profile", ..]) => {
            me.map(Context::Profile)
        }
        // `@context = @user.profile if @user == @current_user`
        (("profile", "show"), ["profile"]) => me.map(Context::Profile),
        (("profile", "show"), ["about", id]) => id.parse().ok().filter(|id| Some(*id) == me).map(Context::Profile),
        // `/api/v1/users/:user_id/profile`: `@user.profile`
        (("profile", "settings"), ["api", "v1", "users", id, "profile"]) => {
            if *id == "self" { me } else { id.parse().ok() }.map(Context::Profile)
        }
        (("courses", "show"), ["api", "v1", "courses", id] | ["api", "v1", "accounts", _, "courses", id]) => {
            let root = u.map(|u| u.account_id)?;
            let id = canvas_db::recent_activity::resolve_active_course_id(pool, id, root).await.ok()??;
            Some(Context::Row("Course", id))
        }
        (("groups", "show"), ["api", "v1", "groups", id]) => id.parse().ok().map(|id| Context::Row("Group", id)),
        _ => None,
    }
}

/// What `add_interaction_seconds` updated.
struct Updated {
    request_id: String,
    created_at: DateTime<Utc>,
    /// Saved to the row (`db?` and updates on); else a new page view `store`
    /// can't save.
    saved: bool,
    user_global_id: Option<i64>,
    seconds: f64,
    participated: bool,
    asset_user_access_id: Option<i64>,
}

/// Actions that run `get_context` or set `@context` themselves, from
/// Rails' callback chains (`docs/get-context.tsv`, written by
/// `scripts/get-context/generate.rb`).
fn runs_get_context(controller: &str, action: &str) -> bool {
    static SET: std::sync::OnceLock<std::collections::HashSet<(&'static str, &'static str)>> = std::sync::OnceLock::new();
    SET.get_or_init(|| {
        include_str!("../../../docs/get-context.tsv")
            .lines()
            .skip(1)
            .filter_map(|l| l.split_once('\t'))
            .collect()
    })
    .contains(&(controller, action))
}

/// `get_context`'s `@context` for an action that runs it, from the route's
/// path parameters in its order: `course_id`, `account_id` (an accounts
/// action's `id`), `group_id`, `user_id` (a users action's `id`),
/// `course_section_id`, else the viewer on its user paths. A 404 is
/// `api_find` failing, which leaves no `@context`, unless the row exists.
async fn route_context(
    pool: &canvas_db::PgPool,
    method: &str,
    path: &str,
    u: Option<&User>,
    status: axum::http::StatusCode,
) -> Option<(&'static str, i64)> {
    let (controller, action, params) = crate::route_actions::find_with_params(method, path)?;
    if !runs_get_context(controller, action) {
        return None;
    }
    let get = |k: &str| params.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_str());
    let own_id = |c: &str| (controller == c).then(|| get("id")).flatten();
    let me = u.map(|u| u.user_id);
    let (t, id) = if let Some(c) = get("course_id") {
        ("Course", c.parse().ok()?)
    } else if let Some(a) = get("account_id").or_else(|| own_id("accounts")) {
        let id = match a {
            "self" => u.map(|u| u.account_id)?,
            "site_admin" => canvas_db::accounts::special(pool, "site_admin").await.ok()??.id,
            a => a.parse().ok()?,
        };
        ("Account", id)
    } else if let Some(g) = get("group_id") {
        ("Group", g.parse().ok()?)
    } else if let Some(id) = get("user_id").or_else(|| own_id("users")) {
        ("User", if id == "self" { me? } else { id.parse().ok()? })
    } else if let Some(s) = get("course_section_id").or_else(|| own_id("sections")) {
        ("CourseSection", s.parse().ok()?)
    } else if path.starts_with("/profile")
        || path == "/"
        || path.starts_with("/dashboard/files")
        || path.starts_with("/calendar")
        || path.starts_with("/assignments")
        || path.starts_with("/files")
        || path == "/api/v1/calendar_events/visible_contexts"
    {
        ("User", me?)
    } else {
        return None;
    };
    if status == axum::http::StatusCode::NOT_FOUND && !page_views::context_exists(pool, t, id).await.unwrap_or(false) {
        return None;
    }
    Some((t, id))
}

/// `add_interaction_seconds`'s `find_for_update`, `do_update` and save for a
/// `page_view_token`.
async fn interaction_update(
    pool: &canvas_db::PgPool,
    u: &User,
    tok: &str,
    secs: &str,
    jwt_key: &str,
    context: Option<(&'static str, i64)>,
    now: DateTime<Utc>,
) -> Option<Updated> {
    let claims = crate::file_store::decode_jwt(tok, &[jwt_key.to_string()], now.timestamp())?;
    let request_id = claims.get("i")?.as_str()?.to_string();
    let token_created = claims
        .get("c")
        .and_then(|c| c.as_str())
        .and_then(|c| DateTime::parse_from_rfc3339(c).ok())
        .map(|c| c.with_timezone(&Utc));
    let param = ruby_to_i(secs);
    if !(u.config.db && u.config.updates_enabled) {
        // a new page view: no seconds yet, and `store` finds no user
        let created_at = token_created.unwrap_or(now);
        // (`updated_at` is now, so no seconds pass; `store` never saves, so
        // nothing caps them)
        let seconds = if param > 0 { param as f64 } else { 0.0 };
        return Some(Updated {
            request_id,
            created_at,
            saved: false,
            user_global_id: None,
            seconds,
            participated: false,
            asset_user_access_id: None,
        });
    }
    if u.config.pv4 {
        return None;
    }
    let row = page_views::find(pool, &request_id).await.ok()??;
    let created_at = row.created_at.and_utc();
    let mut seconds = row.interaction_seconds.unwrap_or(0.0);
    if param > 0 {
        seconds += param as f64;
    } else {
        let since = (now - row.updated_at.and_utc()).as_seconds_f64();
        seconds += since.min(5.0);
        seconds = seconds.min((now - created_at).as_seconds_f64());
    }
    let seconds = seconds.min(600.0);
    let context = context.filter(|_| row.context_id.is_none());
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
    Some(Updated {
        request_id,
        created_at,
        saved: true,
        user_global_id: Some(base + row.user_id),
        seconds,
        participated: row.participated == Some(true),
        asset_user_access_id: row.asset_user_access_id,
    })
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

/// `Time#utc.iso8601(2)`: centiseconds, truncated.
fn iso8601_2(t: DateTime<Utc>) -> String {
    format!("{}.{:02}Z", t.format("%Y-%m-%dT%H:%M:%S"), t.timestamp_subsec_nanos() / 10_000_000)
}

/// `CanvasSecurity::PageViewJwt.generate`: HS256 JWT over `{i, u, c}`.
pub fn token(request_id: &str, global_user_id: Option<i64>, created_at: DateTime<Utc>, key: &str) -> String {
    let head = URL_SAFE_NO_PAD.encode(br#"{"typ":"JWT","alg":"HS256"}"#);
    let body = URL_SAFE_NO_PAD.encode(json!({ "i": request_id, "u": global_user_id, "c": iso8601_2(created_at) }).to_string());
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
