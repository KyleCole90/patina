//! Route group `chrome` (rust/docs/route-groups.md): the polls and the
//! forwarder iframe the layout loads on every page.
//! `release_notes#unread_count` and `#latest`, `conversations#unread_count`,
//! `content_shares#unread_count`, `info#help_links`, and
//! `lti/platform_storage#post_message_forwarding`.

use std::sync::OnceLock;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{Path, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use canvas_core::yaml::{self, Value as YamlVal};
use canvas_db::accounts;
use canvas_db::chrome_counts;
use canvas_db::feature_flags::ContextRef;
use canvas_flags::{Env, Target};
use canvas_policy::Policy;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::load::{Scope, load};
use serde_json::{Map, Value, json};

use super::ported;
use crate::api::{self, ApiError, Call, Encoding, Fallback, Param, Params};
use crate::auth::Login;
use crate::ctx::{Ctx, CtxError};
use crate::page::error_pages::ErrorAt;
use crate::policy_flags::PolicyFlags;
use crate::{AppState, page, proxy};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/release_notes/unread_count", ported(get(release_notes_unread_count)))
        .route("/api/v1/release_notes/latest", ported(get(release_notes_latest)))
        .route("/api/v1/conversations/unread_count", ported(get(conversations_unread_count)))
        .route(
            "/api/v1/users/{user_id}/content_shares/unread_count",
            ported(get(content_shares_unread_count)),
        )
        .route("/post_message_forwarding", ported(get(post_message_forwarding)))
        .route("/help_links", ported(get(help_links)))
        .route("/favicon.ico", ported(get(favicon)))
        .route("/api/v1/error_reports", ported(post(error_reports_create)))
        .route("/error_reports", ported(get(error_reports_index).post(error_reports_web_create)))
        .route("/error_reports/{id}", ported(get(error_reports_show)))
        .route("/api/v1/jwts/refresh", ported(post(jwts_refresh)))
        .route("/api/v1/jwts/refresh.json", ported(post(jwts_refresh)))
        .route("/courses/{course_id}/canvas_career_validation", ported(get(horizon_validate_course)))
        .route("/api/session", ported(get(api_session_not_found)))
}

type Outcome = Result<Response, Fallback>;

/// `ApplicationController`'s `require_user` (a user and a pseudonym).
async fn require_user(call: &Call) -> Result<Result<&Login, ApiError>, Fallback> {
    let Some(login) = &call.ctx.login else {
        return Ok(Err(ApiError::Unauthenticated));
    };
    if login.pseudonym.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    Ok(Ok(login))
}

macro_rules! authed {
    ($call:expr) => {
        match require_user(&$call).await? {
            Ok(login) => login,
            Err(e) => return Ok($call.error(e)),
        }
    };
}

/// `ReleaseNote.enabled?`: `release_notes.yml` in the private dynamic settings
/// (`ddb_table_name` present). With none, every user's note list is empty.
async fn release_notes_enabled(call: &Call) -> bool {
    let Some(raw) = crate::dynamic_settings::find(None)
        .tree("private")
        .get_failsafe(Some(call.ctx.app.db.default_pool()), call.ctx.app.test_mode, "release_notes.yml")
        .await
    else {
        return false;
    };
    let Some(doc) = yaml_rust2::YamlLoader::load_from_str(&raw).ok().and_then(|d| d.into_iter().next()) else {
        return false;
    };
    let tbl = &doc["ddb_table_name"];
    !tbl.is_badvalue() && !tbl.is_null()
}

pub async fn release_notes_unread_count(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        authed!(call);
        if release_notes_enabled(&call).await {
            return Err(Fallback("ReleaseNote.enabled?"));
        }
        Ok(call.json(json!({ "unread_count": 0 })))
    })
    .await
}

pub async fn release_notes_latest(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        authed!(call);
        if release_notes_enabled(&call).await {
            return Err(Fallback("ReleaseNote.enabled?"));
        }
        Ok(call.json(json!([])))
    })
    .await
}

pub async fn conversations_unread_count(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        let user = authed!(call).user.id;
        let pool = call.ctx.app.db.default_pool();
        // reject_student_view_student
        let (prefs, student_view) = chrome_counts::fake_student_facts(pool, user).await?;
        if student_view && Settings::parse(prefs.as_deref()).truthy("fake_student") {
            return Ok(call.error(ApiError::Unauthorized));
        }
        // a string, for backwards compatibility; `nil.to_s` for a NULL column
        let count = chrome_counts::unread_conversations(pool, user).await?;
        let count = count.map(|c| c.to_string()).unwrap_or_default();
        Ok(call.json(json!({ "unread_count": count })))
    })
    .await
}

pub async fn content_shares_unread_count(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| content_shares(call, user_id)).await
}

/// `get_user_param` then `authorized_action(@user, @current_user, :read)`.
async fn content_shares(call: Call, user_id: String) -> Outcome {
    // Rails answers a logged-out API request 401 before `get_user_param`
    let me = authed!(call).user.id;
    let pool = call.ctx.app.db.default_pool();
    let Some(target_id) = crate::api::find::user_id(pool, call.ctx.domain_root_account.id, Some(me), &user_id).await?
    else {
        return Ok(call.error(ApiError::NotFound));
    };
    if target_id != me {
        if canvas_db::users::profile(pool, target_id).await?.is_none() {
            return Ok(call.error(ApiError::NotFound));
        }
        let site_admin_id = accounts::special(pool, "site_admin").await?.map(|a| a.id);
        let mut scope_accounts = vec![AccountId(call.ctx.domain_root_account.id)];
        if let Some(sa) = site_admin_id {
            scope_accounts.push(AccountId(sa));
        }
        let facts = load(
            pool,
            &Scope { users: vec![UserId(me), UserId(target_id)], accounts: scope_accounts, courses: vec![] },
        )
        .await?;
        let Some(target_user) = facts.users.get(&UserId(target_id)) else {
            return Ok(call.error(ApiError::NotFound));
        };
        let env = Env {
            pool,
            registry: &call.ctx.app.flags,
            site_admin_id,
            domain_root_account_id: Some(call.ctx.domain_root_account.id),
            local: call.ctx.app.test_mode,
        };
        let now = call.ctx.clock.now_naive();
        let granted = PolicyFlags::new(&call.ctx.app.flags)
            .settle(&env, |flags| Policy::new(&facts, flags, now).grants(target_user, Some(UserId(me)), "read"))
            .await?;
        if !granted {
            return Ok(call.error(ApiError::Unauthorized));
        }
    }
    let count = chrome_counts::unread_received_shares(pool, target_id).await?;
    Ok(call.json(json!({ "unread_count": count })))
}

/// The forwarder page. `load_user` is skipped, so no request context is
/// built: only the host headers, the JWT, and one setting decide it.
pub async fn post_message_forwarding(State(app): State<AppState>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    match forwarding(&app, &parts).await {
        Ok(res) => res,
        Err(Fallback(why)) => proxy::forward_parts(&app, parts, body, why).await,
    }
}

async fn forwarding(app: &AppState, parts: &Parts) -> Outcome {
    let test_header = |name: &str| {
        parts.headers.get(name).and_then(|v| v.to_str().ok()).filter(|_| app.test_mode)
    };
    // `HostUrl.context_host`: the default host, `config/domain.yml`'s test domain
    let current = test_header("x-canvas-test-host").unwrap_or("localhost").to_string();
    let params = Params::from_query(parts.uri.query().unwrap_or(""));
    let parent = match params.get("token").filter(|t| !t.trim().is_empty()) {
        None => current.clone(),
        Some(token) => match super::lti::crypto::decode_canvas_jwt(token, chrono::Utc::now(), false) {
            Ok(claims) => parent_domain_from_claims(&claims).unwrap_or_else(|| current.clone()),
            Err(_) => {
                let mut res = (StatusCode::FORBIDDEN, "Invalid token").into_response();
                let h = res.headers_mut();
                h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
                h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
                if varies_on_accept(parts, &params) {
                    h.insert(header::VARY, HeaderValue::from_static("Accept"));
                }
                for (k, v) in [
                    ("x-content-type-options", "nosniff"),
                    ("x-xss-protection", "1; mode=block"),
                    ("referrer-policy", "no-referrer-when-downgrade"),
                    ("x-download-options", "noopen"),
                    ("x-permitted-cross-domain-policies", "none"),
                ] {
                    h.insert(k, HeaderValue::from_static(v));
                }
                return Ok(res);
            }
        },
    };
    let pool = app.db.default_pool();
    let ttl = match canvas_db::settings::get(pool, "post_message_forwarding_html_ttl").await? {
        None => 31_556_952, // 1.year
        Some(v) => crate::api::paginate::ruby_to_i(v.trim()),
    };
    let script = page::assets::get()
        .map_err(|reason| Fallback::raised("ActionView::Template::Error", reason.into()))?
        .path_to_asset("javascripts/lti_post_message_forwarding.js");
    // HostUrl.protocol is http: test domain.yml sets no ssl, and the env isn't production
    let origin = Encoding::default().encode(Value::String(format!("http://{parent}")));
    let html = format!(
        "\n<!DOCTYPE html>\n<html>\n<head>\n  <meta name=\"robots\" content=\"noindex,nofollow\" />\n  \
         <title>Canvas LTI PostMessageForwarding</title>\n  <script>\n    \
         window.ENV = {{ PARENT_ORIGIN: {origin} }}\n  </script>\n</head>\n<body>\n  \
         <script src=\"{script}\"></script>\n</body>\n</html>\n"
    );
    // set_response_headers, after set_extra_csp_frame_ancestor! added the parent
    let mut ancestors = vec![current];
    if !ancestors.contains(&parent) {
        ancestors.push(parent);
    }
    // The iframe has no JSON template. On an explicit JSON XHR the
    // exception renderer returns JSON, keeping the action's cache policy.
    let xhr_json = parts.headers.get("x-requested-with").is_some_and(|h| h.as_bytes().eq_ignore_ascii_case(b"XMLHttpRequest"))
        && parts.headers.get(header::ACCEPT).is_some_and(|v| v.as_bytes().starts_with(b"application/json"));
    let mut res = if xhr_json {
        use super::auth::session_cookie::SessionHash;
        let now = crate::ctx::request_clock(app, &parts.headers).now().timestamp();
        let mut sess = SessionHash::from_headers(&app.cookie_key, &parts.headers, now);
        if let Some(rc) = parts.extensions.get::<crate::request_context::RequestContext>() {
            rc.load_session_id(&sess.ensure_session_id());
        }
        let mut res = Encoding::default().render(StatusCode::INTERNAL_SERVER_ERROR,
            json!({"errors": {"base": "Unexpected error, ID: unknown"}, "status": "500 Internal Server Error"}));
        res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(&app.cookie_key, now));
        res
    } else {
        axum::response::Html(html).into_response()
    };
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_str(&format!("max-age={ttl}, private"))
        .expect("integer max-age is a valid header"));
    if varies_on_accept(parts, &params) {
        h.insert(header::VARY, HeaderValue::from_static("Accept"));
    }
    shared_headers(h, &ancestors.join(" "))?;
    Ok(res)
}

/// `set_response_headers`' frame-ancestors, and the fixed headers Rails puts
/// on every response.
fn shared_headers(h: &mut axum::http::HeaderMap, ancestors: &str) -> Result<(), Fallback> {
    let csp = format!("frame-ancestors 'self' {ancestors};");
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_str(&csp)
        .map_err(|_| Fallback::raised("ArgumentError", "header value cannot contain CR or LF".into()))?);
    for (k, v) in [
        ("x-content-type-options", "nosniff"),
        ("x-xss-protection", "1; mode=block"),
        ("referrer-policy", "no-referrer-when-downgrade"),
        ("x-download-options", "noopen"),
        ("x-permitted-cross-domain-policies", "none"),
    ] {
        h.insert(k, HeaderValue::from_static(v));
    }
    Ok(())
}

/// `InfoController#help_links` uses the same session and OTP filters as
/// other pages. The action renders JSON for every negotiated format.
pub async fn help_links(State(app): State<AppState>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let request = Request::from_parts(parts.clone(), body);
    page::serve(app, request, move |req| async move {
        help_links_for(req, &parts).await
    }).await
}

async fn help_links_for(req: page::Req, parts: &Parts) -> Outcome {
    let ctx = &req.ctx;
    let params = &req.params;
    let header = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok());
    let xhr = header("x-requested-with").is_some_and(|v| v.eq_ignore_ascii_case("XMLHttpRequest"));
    let pool = ctx.app.db.default_pool();
    let root = accounts::layout(pool, ctx.domain_root_account.id).await?.ok_or(Fallback::NOT_FOUND)?;
    let settings = Settings::parse(root.settings.as_deref());
    // respect_account_privacy saves the return URL in the login session.
    let private = settings.truthy("require_user") && ctx.login.as_ref().is_none_or(|l| l.pseudonym.is_none());
    if private && !xhr && req.html_format {
        return super::auth::login_redirect::redirect_to_login(&req, header("cookie"));
    }
    if ctx.login.is_none() && !super::misc::has_session_cookie(&parts.headers)
        && let Some(rc) = parts.extensions.get::<crate::request_context::RequestContext>() {
        rc.forget_session_id();
    }
    if private {
        if header("accept").is_some_and(|v| v.starts_with("application/json")) {
            let mut res = ApiError::Unauthenticated.render(Encoding::default());
            res.headers_mut().remove(header::WWW_AUTHENTICATE);
            return Ok(res);
        }
        return Ok((StatusCode::UNAUTHORIZED, "Unauthenticated").into_response());
    }
    let has_custom = settings.get("custom_help_links").is_some() || settings.truthy("new_custom_help_links");
    // set_locale: English only
    crate::api::locale::english(&ctx, crate::api::locale::Context::None).await?;
    let me = ctx.login.as_ref().map(|l| l.user.id);
    let pool = ctx.app.db.default_pool();
    let site_admin = accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let env = Env {
        pool,
        registry: &ctx.app.flags,
        site_admin_id: site_admin,
        domain_root_account_id: Some(root.id),
        local: ctx.app.test_mode,
    };
    let target = Target::existing(&env, ContextRef::Account(root.id)).await?;
    let ada = env.feature_enabled(&target, "ada_chatbot").await?;
    let feedback = canvas_db::settings::get(pool, "show_feedback_link").await?.as_deref() == Some("true");
    let links = if has_custom {
        let roles = match me {
            Some(id) => user_roles(pool, id, root.id, site_admin).await?,
            None => vec![],
        };
        build_custom_help_links(root.settings.as_deref(), ada, feedback, &roles)?
    } else {
        // `instructor_question` is the one link not available_to "user"
        let student = match me {
            Some(id) if feedback => chrome_counts::student_in_root(pool, id, root.id).await?,
            _ => false,
        };
        let everyone = json!(["user", "student", "teacher", "admin", "observer", "unenrolled"]);
        let link = |available_to: Value, text: &str, subtext: &str, url: &str, id: &str, featured: bool, headline: &str| {
            json!({
                "available_to": available_to, "text": text, "subtext": subtext, "url": url,
                "type": "default", "id": id, "is_featured": featured, "is_new": false,
                "feature_headline": headline,
            })
        };
        // `instantiate_links` puts the featured link (the guides) first
        let mut links = vec![link(
            everyone.clone(), "Search the Canvas Guides", "Find answers to common questions.",
            "https://community.instructure.com/en/all-guides", "search_the_canvas_guides", true,
            "Little lost? Try here first!",
        )];
        if feedback && student {
            links.push(link(
                json!(["student"]), "Ask Your Instructor a Question",
                "Questions are submitted to your instructor.", "#teacher_feedback", "instructor_question",
                false, "",
            ));
        }
        if feedback {
            links.push(link(
                everyone.clone(), "Report a Problem", "If Canvas misbehaves, tell us about it.",
                "#create_ticket", "report_a_problem", false, "",
            ));
        }
        if ada {
            links.push(link(
                everyone, "Ask Panda Bot", "Get instant help from our Virtual Assistant.", "#ada_chatbot",
                "ada_chatbot", false, "",
            ));
        }
        links
    };
    let mut res = Encoding::default().render(StatusCode::OK, Value::Array(links));
    let h = res.headers_mut();
    // cache_buster, which skips XHRs
    if !xhr {
        h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    if varies_on_accept(parts, params) {
        h.insert(header::VARY, HeaderValue::from_static("Accept"));
    }
    // `HostUrl.context_hosts`: the default host
    shared_headers(h, header("x-canvas-test-host").filter(|_| ctx.app.test_mode).unwrap_or("localhost"))?;
    Ok(res)
}

/// ActionDispatch's `should_apply_vary_header?` on a non-XHR: no `format`
/// param, and an Accept header that isn't a browser's (`*/*` in a list).
fn varies_on_accept(parts: &Parts, params: &Params) -> bool {
    if parts.headers.get("x-requested-with").is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"xmlhttprequest")) {
        return params.get("format").is_none();
    }
    let accept = parts.headers.get(header::ACCEPT).and_then(|v| v.to_str().ok());
    let browser_like = |a: &str| {
        let squeezed: String = a.chars().filter(|c| !c.is_whitespace()).collect();
        squeezed.contains(",*/*") || squeezed.contains("*/*,")
    };
    params.get("format").is_none() && accept.is_some_and(|a| !a.trim().is_empty() && !browser_like(a))
}

/// `decoded_jwt["parent_domain"]` from a verified Canvas JWT.
fn parent_domain_from_claims(claims: &Map<String, Value>) -> Option<String> {
    match claims.get("parent_domain") {
        None | Some(Value::Null) => None,
        Some(Value::String(d)) => Some(d.clone()),
        Some(v) => Some(v.to_string()),
    }
}

/// `User#roles(root_account)`.
pub(crate) async fn user_roles(
    pool: &canvas_db::PgPool,
    user_id: i64,
    root_id: i64,
    site_admin_id: Option<i64>,
) -> Result<Vec<&'static str>, Fallback> {
    let mut roles = vec!["user"];
    let (types, is_admin, is_root_admin) =
        chrome_counts::user_roles_facts(pool, user_id, root_id, site_admin_id).await?;
    let (prefs, sv) = chrome_counts::fake_student_facts(pool, user_id).await?;
    let is_fake = sv && Settings::parse(prefs.as_deref()).truthy("fake_student");
    if types.iter().any(|t| t == "StudentEnrollment" || t == "StudentViewEnrollment") {
        roles.push("student");
    }
    if is_fake {
        roles.push("fake_student");
    }
    if types.iter().any(|t| t == "ObserverEnrollment") {
        roles.push("observer");
    }
    if types.iter().any(|t| matches!(t.as_str(), "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment")) {
        roles.push("teacher");
    }
    if is_admin {
        roles.push("admin");
        if is_root_admin {
            roles.push("root_admin");
        }
    }
    Ok(roles)
}

fn yaml_key(k: &YamlVal) -> Option<&str> {
    match k {
        YamlVal::Str(s) | YamlVal::Symbol(s) => Some(s.as_str()),
        _ => None,
    }
}

fn yaml_to_json(v: &YamlVal) -> Result<Value, Fallback> {
    // `as_json`, as checked against Rails in canvas-core's psych_diff
    crate::api::raised::yaml_json(v)
}

fn is_ruby_blank(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) | Some(Value::Bool(false)) => true,
        Some(Value::String(s)) => s.trim().is_empty(),
        Some(Value::Array(a)) => a.is_empty(),
        Some(Value::Object(o)) => o.is_empty(),
        _ => false,
    }
}

pub(crate) fn default_help_links(ada: bool, feedback: bool) -> Vec<Map<String, Value>> {
    let everyone = json!(["user", "student", "teacher", "admin", "observer", "unenrolled"]);
    let mk = |available_to: Value, text: &str, subtext: &str, url: &str, id: &str, featured: bool, headline: &str| {
        let mut m = Map::new();
        m.insert("available_to".into(), available_to);
        m.insert("text".into(), json!(text));
        m.insert("subtext".into(), json!(subtext));
        m.insert("url".into(), json!(url));
        m.insert("type".into(), json!("default"));
        m.insert("id".into(), json!(id));
        m.insert("is_featured".into(), json!(featured));
        m.insert("is_new".into(), json!(false));
        m.insert("feature_headline".into(), json!(headline));
        m
    };
    let mut all = vec![
        mk(
            json!(["student"]), "Ask Your Instructor a Question",
            "Questions are submitted to your instructor.", "#teacher_feedback", "instructor_question",
            false, "",
        ),
        mk(
            everyone.clone(), "Search the Canvas Guides", "Find answers to common questions.",
            "https://community.instructure.com/en/all-guides", "search_the_canvas_guides", true,
            "Little lost? Try here first!",
        ),
        mk(
            everyone.clone(), "Report a Problem", "If Canvas misbehaves, tell us about it.",
            "#create_ticket", "report_a_problem", false, "",
        ),
    ];
    if ada {
        all.push(mk(
            everyone, "Ask Panda Bot", "Get instant help from our Virtual Assistant.", "#ada_chatbot",
            "ada_chatbot", false, "",
        ));
    }
    if !feedback {
        all.retain(|m| {
            let id = m.get("id").and_then(Value::as_str).unwrap_or("");
            id != "report_a_problem" && id != "instructor_question"
        });
    }
    all
}

fn help_link_index_error(value: &YamlVal) -> Fallback {
    match value {
        YamlVal::Array(_) => Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()),
        YamlVal::Str(_) => Fallback::raised("TypeError", "no implicit conversion of Symbol into String".into()),
        _ => match yaml_to_json(value) {
            Ok(v) => no_method("[]", &v),
            Err(e) => e,
        },
    }
}

/// Help link entries and JWT claims are ordinary Ruby objects, not
/// ActionController::Parameters.
fn no_method(method: &str, value: &Value) -> Fallback {
    let receiver = match value {
        Value::Null => "nil",
        Value::Bool(true) => "true",
        Value::Bool(false) => "false",
        Value::String(_) => "an instance of String",
        Value::Number(n) if n.is_f64() => "an instance of Float",
        Value::Number(_) => "an instance of Integer",
        Value::Array(_) => "an instance of Array",
        Value::Object(_) => "an instance of Hash",
    };
    Fallback::raised("NoMethodError", format!("undefined method '{method}' for {receiver}"))
}

/// `Account#help_links` + `InfoController#help_links` role filtering when
/// `custom_help_links` or `new_custom_help_links` is set in `accounts.settings`.
fn build_custom_help_links(
    raw_settings: Option<&str>,
    ada: bool,
    feedback: bool,
    roles: &[&str],
) -> Result<Vec<Value>, Fallback> {
    let featured = account_help_links(raw_settings, ada, feedback)?;
    // InfoController#help_links role filter
    let out: Vec<Value> = featured
        .into_iter()
        .filter(|m| {
            let Some(Value::Array(avail)) = m.get("available_to") else { return false };
            avail.iter().any(|r| {
                let Some(rs) = r.as_str() else { return false };
                rs == "user" || roles.contains(&rs) || (roles == ["user"] && rs == "unenrolled")
            })
        })
        .map(Value::Object)
        .collect();
    Ok(out)
}

/// `Account#help_links` for an account's raw `settings` YAML.
pub(crate) fn account_help_links(
    raw_settings: Option<&str>,
    ada: bool,
    feedback: bool,
) -> Result<Vec<Map<String, Value>>, Fallback> {
    let pairs: Vec<(YamlVal, YamlVal)> = match raw_settings.filter(|s| !s.trim().is_empty()) {
        None => Vec::new(),
        Some(raw) => match crate::api::raised::yaml(raw)? {
            YamlVal::Nil => Vec::new(),
            YamlVal::Hash(p) | YamlVal::HashWithIndifferentAccess(p) => p,
            v => return Err(help_link_index_error(&v)),
        },
    };
    let get = |name: &str| pairs.iter().find(|(k, _)| yaml_key(k) == Some(name)).map(|(_, v)| v);
    let new_custom = get("new_custom_help_links")
        .is_some_and(|v| !matches!(v, YamlVal::Nil | YamlVal::Bool(false)));
    let defaults = default_help_links(ada, feedback);
    let custom_links: Option<Vec<Map<String, Value>>> = match get("custom_help_links") {
        None | Some(YamlVal::Nil) | Some(YamlVal::Bool(false)) => None,
        Some(YamlVal::Array(arr)) if arr.is_empty() => Some(Vec::new()),
        Some(YamlVal::Array(arr)) => {
            let mut mapped = Vec::new();
            for item in arr {
                let Value::Object(mut m) = yaml_to_json(item)? else {
                    return Err(help_link_index_error(item));
                };
                if is_ruby_blank(m.get("type")) {
                    m.insert("type".into(), json!("custom"));
                }
                let is_default_type = m.get("type").and_then(Value::as_str) == Some("default");
                let id_str = m.get("id").and_then(Value::as_str);
                let default_link = if is_default_type {
                    id_str.and_then(|id| defaults.iter().find(|d| d.get("id").and_then(Value::as_str) == Some(id)))
                } else {
                    None
                };
                if is_default_type && default_link.is_none() && is_ruby_blank(m.get("text")) {
                    continue;
                }
                if let Some(dl) = default_link {
                    for k in ["text", "subtext", "url", "no_new_window", "feature_headline"] {
                        let missing_or_falsy = match m.get(k) {
                            None | Some(Value::Null) | Some(Value::Bool(false)) => true,
                            _ => false,
                        };
                        if missing_or_falsy {
                            if let Some(dv) = dl.get(k) {
                                m.insert(k.into(), dv.clone());
                            } else if k == "no_new_window" {
                                m.insert(k.into(), Value::Null);
                            }
                        }
                    }
                    if !m.contains_key("is_featured") {
                        m.insert("is_featured".into(), dl["is_featured"].clone());
                    }
                    if !m.contains_key("is_new") {
                        m.insert("is_new".into(), dl["is_new"].clone());
                    }
                }
                mapped.push(m);
            }
            Some(mapped)
        }
        Some(YamlVal::Hash(_) | YamlVal::HashWithIndifferentAccess(_)) =>
            return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into())),
        Some(v) => return Err(no_method("each", &yaml_to_json(v)?)),
    };

    let mut result = if new_custom {
        custom_links.unwrap_or_else(|| defaults.clone())
    } else {
        let mut combined = defaults;
        if let Some(extra) = custom_links {
            combined.extend(extra);
        }
        combined
    };

    // filtered_links
    if !feedback {
        result.retain(|m| {
            let id = m.get("id").and_then(Value::as_str).unwrap_or("");
            id != "report_a_problem" && id != "instructor_question"
        });
    }

    // instantiate_links: partition featured first
    let (mut featured, not_featured): (Vec<_>, Vec<_>) =
        result.into_iter().partition(|m| m.get("is_featured").is_some_and(|v| !matches!(v, Value::Null | Value::Bool(false))));
    featured.extend(not_featured);
    Ok(featured)
}

/// `GET /favicon.ico`: static file served from `public/favicon.ico`.
pub async fn favicon(State(app): State<AppState>, req: Request) -> Response {
    static FAVICON: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    let bytes = FAVICON.get_or_init(|| {
        let root = std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into());
        std::fs::read(format!("{root}/public/favicon.ico")).ok()
    });
    let Some(bytes) = bytes.as_ref() else {
        return no_route(app, req, false, false).await;
    };
    let mut res = (StatusCode::OK, bytes.clone()).into_response();
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("image/vnd.microsoft.icon"));
    res
}

/// `POST /api/v1/error_reports` (`ErrorsController#create`).
/// Skips CSRF and `require_user`, matching the controller's `skip_before_action`.
pub async fn error_reports_create(State(app): State<AppState>, req: Request) -> Response {
    error_reports_post(app, req, true).await
}

/// `POST /error_reports` (`ErrorsController#create`, web route).
pub async fn error_reports_web_create(State(app): State<AppState>, req: Request) -> Response {
    error_reports_post(app, req, false).await
}

async fn error_reports_post(app: AppState, req: Request, is_api: bool) -> Response {
    let (parts, body) = req.into_parts();
    let Ok(bytes) = to_bytes(body, 1 << 20).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let outcome = match Ctx::build(&app, &parts).await {
        Ok(ctx) => create_error_report(ctx, &parts, &bytes, is_api).await,
        Err(CtxError::Unsupported(what)) => Err(Fallback(what)),
        Err(e) => return e.into_response(),
    };
    match outcome {
        Ok(res) => res,
        Err(Fallback(why)) => proxy::forward_parts(&app, parts, Body::from(bytes), why).await,
    }
}

/// `GET /error_reports` (`ErrorsController#index`).
pub async fn error_reports_index(State(app): State<AppState>, req: Request) -> Response {
    error_reports_get(app, None, req).await
}

/// `GET /error_reports/:id` (`ErrorsController#show`).
pub async fn error_reports_show(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    error_reports_get(app, Some(id), req).await
}

async fn error_reports_get(app: AppState, show_id: Option<String>, req: Request) -> Response {
    let accept = req
        .headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("*/*");
    let wants_json = !accept.contains("text/html") && !accept.contains("*/*") && accept.contains("application/json");
    let cookie = req.headers().get(header::COOKIE).and_then(|v| v.to_str().ok()).map(str::to_string);
    let headers = req.headers().clone();

    if wants_json {
        let parts = req.into_parts();
        let req = Request::from_parts(parts.0.clone(), parts.1);
        let req_headers = req.headers().clone();
        let rc = req.extensions().get::<crate::request_context::RequestContext>().cloned();
        return api::serve(app, req, move |call| async move {
            let Some(login) = &call.ctx.login else {
                if !crate::routes::misc::has_session_cookie(&req_headers)
                    && let Some(rc) = &rc
                {
                    rc.forget_session_id();
                }
                let mut res = call.error(ApiError::Unauthenticated);
                res.headers_mut().remove(header::WWW_AUTHENTICATE);
                res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
                res.headers_mut().insert(header::VARY, HeaderValue::from_static("Accept"));
                return Ok(res);
            };
            if login.pseudonym.is_none() {
                return Err(Fallback::LOGIN_REQUIRED);
            }
            if !can_view_error_reports(&call.ctx, login.user.id).await? {
                let mut res = call.error(ApiError::Json(
                    StatusCode::FORBIDDEN,
                    json!({ "status": "unauthorized", "errors": [{ "message": "user not authorized to perform that action" }] }),
                ));
                res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
                res.headers_mut().insert(header::VARY, HeaderValue::from_static("Accept"));
                crate::routes::misc::ensure_web_session_cookie(&call.ctx, &req_headers, rc.as_ref(), &mut res).await;
                return Ok(res);
            }
            // Implicit rendering on index raises UnknownFormat. Show
            // first looks up the report, then explicitly renders :index.
            let Some(raw) = show_id else { return Err(Fallback::UNKNOWN_FORMAT) };
            let at = ErrorAt::default();
            let Some(id) = api::find::find_id(&raw)? else { return Err(Fallback::not_found_at(at)) };
            if canvas_db::misc_rows::find_error_report(call.ctx.app.db.default_pool(), id).await?.is_none() {
                return Err(Fallback::not_found_at(at));
            }
            let mut req = page::Req::from_parts(call.ctx, &parts.0);
            page::error_pages::render_missing_template_at(&mut req, &req_headers, at).await
        })
        .await;
    }

    page::serve(app, req, move |mut req| async move {
        let Some(login) = &req.ctx.login else {
            return crate::routes::auth::login_redirect::redirect_to_login(&req, cookie.as_deref());
        };
        let uid = login.user.id;
        if !can_view_error_reports(&req.ctx, uid).await? {
            let key = &req.ctx.app.cookie_key;
            let now = req.ctx.clock.now().timestamp();
            let mut sess = crate::routes::auth::session_cookie::SessionHash::from_headers_with_expiry(
                key,
                &headers,
                now,
                req.ctx.session_expire_after,
            );
            sess.flash_keep_set("error", "You don't have permission to access that page");
            let mut res = crate::redirect::found(&format!("{}/", req.base_url()));
            res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now));
            res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
            res.extensions_mut().insert(page::FlashSwept);
            return Ok(res);
        }

        let pool = req.ctx.app.db.default_pool();
        let search_enabled = canvas_db::settings::get(pool, "error_search_enabled")
            .await
            .map_err(api::raised::db_err)?
            .as_deref()
            .unwrap_or("true")
            == "true";
        let categories = canvas_db::misc_rows::error_report_categories(pool)
            .await
            .map_err(api::raised::db_err)?;

        let (reports, is_index, page_num, has_next, message_param, category_param) = match show_id {
            Some(raw_id) => {
                let report = match api::find::find_id(&raw_id)? {
                    Some(id) => canvas_db::misc_rows::find_error_report(pool, id)
                        .await
                        .map_err(api::raised::db_err)?,
                    None => None,
                };
                let Some(report) = report else {
                    return page::error_pages::not_found_page(&req, &headers, None).await;
                };
                (vec![report], false, 1i64, false, "", None)
            }
            None => {
                let raw_page = req.params.get("page").map(api::paginate::ruby_to_i).unwrap_or(0);
                let page_num = if raw_page > 0 { raw_page } else { 1 };
                let message_param = req.params.get("message").unwrap_or("");
                let category_param = req.params.get("category").filter(|s| !s.trim().is_empty());
                let (msg_like, exclude_404) = if search_enabled && !message_param.trim().is_empty() {
                    (Some(format!("%{message_param}%")), false)
                } else {
                    (None, category_param.is_none())
                };
                let offset = (page_num - 1) * 20;
                let mut rows = canvas_db::misc_rows::list_error_reports(
                    pool,
                    msg_like.as_deref(),
                    category_param,
                    exclude_404,
                    21,
                    offset,
                )
                .await
                .map_err(api::raised::db_err)?;
                let has_next = rows.len() > 20;
                rows.truncate(20);
                (rows, true, page_num, has_next, message_param, category_param)
            }
        };

        req.ctx.localized = true;
        let shell = page::Shell::load(&req).await?;
        let base_url = req.base_url();
        let content = render_error_reports_html(
            uid,
            &base_url,
            &categories,
            &reports,
            search_enabled,
            message_param,
            category_param,
            is_index,
            page_num,
            has_next,
        )?;
        let p = page::Page {
            title: Some("Error Reports".into()),
            crumbs: vec![page::Crumb::text("Error Reports")],
            content,
            js_env_from_view: true,
            ..page::Page::default()
        };
        page::render(&req, &shell, p).await
    })
    .await
}

async fn can_view_error_reports(ctx: &Ctx, user_id: i64) -> Result<bool, Fallback> {
    let pool = ctx.app.db.default_pool();
    let site_admin_id = crate::site_admin::id(ctx).await?;
    let facts = load(
        pool,
        &Scope {
            users: vec![UserId(user_id)],
            accounts: vec![AccountId(site_admin_id), AccountId(ctx.domain_root_account.id)],
            courses: vec![],
        },
    )
    .await?;
    let Some(sa) = facts.accounts.get(&AccountId(site_admin_id)) else {
        return Ok(false);
    };
    let env = Env {
        pool,
        registry: &ctx.app.flags,
        site_admin_id: Some(site_admin_id),
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: ctx.app.test_mode,
    };
    let now = ctx.clock.now_naive();
    PolicyFlags::new(&ctx.app.flags)
        .settle(&env, |flags| Policy::new(&facts, flags, now).grants(sa, Some(UserId(user_id)), "view_error_reports"))
        .await
        .map_err(api::raised::db_err)
}

#[allow(clippy::too_many_arguments)]
fn render_error_reports_html(
    uid: i64,
    base_url: &str,
    categories: &[String],
    reports: &[canvas_db::misc_rows::ErrorReportRow],
    search_enabled: bool,
    message_param: &str,
    category_param: Option<&str>,
    is_index: bool,
    page_num: i64,
    has_next: bool,
) -> Result<String, Fallback> {
    use std::fmt::Write;
    let esc = crate::redirect::html_escape;
    let mut out = String::new();
    let _ = write!(
        out,
        "\n\n<form class=\"edit_user\" id=\"edit_user_{uid}\" action=\"/error_reports\" accept-charset=\"UTF-8\" method=\"get\">\
         <input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />\n"
    );
    if search_enabled {
        let _ = write!(
            out,
            "    Message contains\n    <input type=\"text\" name=\"message\" value=\"{}\" style=\"width: 250px;\"/>\n",
            esc(message_param)
        );
    }
    out.push_str("  <select name=\"category\">\n    <option value=\"\">- All Categories -</option>");
    for cat in categories {
        let sel = if category_param == Some(cat.as_str()) { " selected=\"selected\"" } else { "" };
        let _ = write!(out, "\n<option{sel} value=\"{c}\">{c}</option>", c = esc(cat));
    }
    out.push_str("\n  </select>\n  <button type=\"submit\" class=\"btn\">Search</button>\n</form>\n\n");

    let pagination = if is_index && (page_num > 1 || has_next) {
        let mut p = String::from("<div class=\"pagination\">");
        if page_num > 1 {
            let _ = write!(p, "<a class=\"previous_page\" rel=\"prev\" href=\"/error_reports?page={}\">&#8592; Previous</a> ", page_num - 1);
        } else {
            p.push_str("<span class=\"previous_page disabled\">&#8592; Previous</span> ");
        }
        if has_next {
            let _ = write!(p, "<a class=\"next_page\" rel=\"next\" href=\"/error_reports?page={}\">Next &#8594;</a>", page_num + 1);
        } else {
            p.push_str("<span class=\"next_page disabled\">Next &#8594;</span>");
        }
        p.push_str("</div>");
        p
    } else {
        String::new()
    };

    out.push_str(&pagination);
    out.push('\n');

    let multi = reports.len() > 1;
    for r in reports {
        let msg = r.message.as_deref().unwrap_or("");
        let shown_msg = if multi { truncate_ruby(msg, 80, "...") } else { msg.to_string() };
        let _ = write!(
            out,
            "\n  <div style=\"margin-bottom: 20px;\">\n    <h3>\n      <a href=\"{base_url}/error_reports/{id}\">#{id}</a>\n        {m}\n    </h3>\n\n    <div style=\"border: 1px solid #eee; -moz-border-radius: 5px; padding: 5px 20px;\">\n",
            id = r.id,
            m = esc(&shown_msg),
        );
        if let Some(aid) = r.account_id {
            let aname = r.account_name.as_deref().unwrap_or("");
            let _ = write!(out, "        account: <a href=\"{base_url}/accounts/{aid}\">{}</a><br />\n", esc(aname));
        }
        if let Some(cat) = &r.category {
            let _ = write!(out, "        category: {}<br/>\n", esc(cat));
        }
        if let Some(subj) = &r.subject {
            let _ = write!(out, "        subject: {}<br/>\n", esc(subj));
        }
        let created = r
            .created_at
            .map(|t| format!("{} UTC", t.format("%Y-%m-%d %H:%M:%S")))
            .unwrap_or_default();
        let _ = write!(out, "      created at: {created}<br />\n");
        if let Some(ruid) = r.user_id {
            let uname = r.user_name.as_deref().unwrap_or("");
            let _ = write!(out, "        user: <a href=\"{base_url}/users/{ruid}\">{}</a><br />\n", esc(uname));
        }
        if let Some(url) = r.url.as_deref().filter(|s| !s.trim().is_empty()) {
            let safe = (url.starts_with("http://") || url.starts_with("https://"))
                && !url.chars().any(|c| c.is_whitespace());
            if safe {
                let u = esc(url);
                let _ = write!(out, "        url:\n        <a href=\"{u}\">{u}</a><br />\n");
            } else {
                let _ = write!(out, "        url:\n        {}<br />\n", esc(url));
            }
        }
        if let Some(rcid) = &r.request_context_id {
            let _ = write!(out, "        request context id: {}<br />\n", esc(rcid));
        }
        if let Some(comments) = &r.comments {
            let _ = write!(out, "        comments: {}<br />\n", esc(comments));
        }
        let mut ex_msg = String::new();
        if let Some(raw_data) = r.data.as_deref().filter(|s| !s.trim().is_empty()) {
            if let YamlVal::Hash(pairs) | YamlVal::HashWithIndifferentAccess(pairs) = api::raised::yaml(raw_data)? {
                let mut items: Vec<(String, String)> = Vec::new();
                for (k, v) in &pairs {
                    let ks = yaml_display(k);
                    let vs = yaml_display(v);
                    if ks == "exception_message" {
                        ex_msg = vs;
                    } else {
                        items.push((ks, vs));
                    }
                }
                items.sort_by(|a, b| a.0.cmp(&b.0));
                for (k, v) in items {
                    let _ = write!(out, "        <br>{}: {}\n", esc(&k), esc(&v));
                }
            }
        }
        let max_h = if multi { "max-height: 150px;" } else { "" };
        let bt = r.backtrace.as_deref().unwrap_or("");
        let _ = write!(
            out,
            "      <br />\n      <pre style=\"font-size: 0.8em; margin-left: 20px; {max_h} overflow: auto;\"><!--\n        -->{}<br /><br />{}<!--\n      --></pre>\n    </div>\n  </div>\n",
            esc(&ex_msg),
            esc(bt),
        );
    }

    out.push('\n');
    out.push_str(&pagination);
    out.push('\n');
    Ok(out)
}

fn yaml_display(v: &YamlVal) -> String {
    match v {
        YamlVal::Nil => String::new(),
        YamlVal::Bool(b) => b.to_string(),
        YamlVal::Int(i) => i.to_string(),
        YamlVal::Float(f) => f.to_string(),
        YamlVal::Str(s) | YamlVal::Symbol(s) => s.clone(),
        other => api::raised::yaml_json(other)
            .map(|j| j.to_string())
            .unwrap_or_default(),
    }
}

fn param_to_yaml(p: &Param) -> YamlVal {
    match p {
        Param::Str(s) => YamlVal::Str(s.clone()),
        Param::Num(s) => {
            if let Ok(i) = s.parse::<i64>() {
                YamlVal::Int(i)
            } else if let Ok(f) = s.parse::<f64>() {
                YamlVal::Float(f)
            } else {
                YamlVal::Str(s.clone())
            }
        }
        Param::Bool(b) => YamlVal::Bool(*b),
        Param::Null => YamlVal::Nil,
        Param::List(items) => YamlVal::Array(items.iter().map(param_to_yaml).collect()),
        Param::Hash(map) => YamlVal::Hash(
            map.iter().map(|(k, v)| (YamlVal::Str(k.clone()), param_to_yaml(v))).collect(),
        ),
    }
}

fn truncate_ruby(s: &str, max: usize, omission: &str) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let keep = max.saturating_sub(omission.chars().count());
    let mut out: String = s.chars().take(keep).collect();
    out.push_str(omission);
    out
}

/// CaptchaValidation#validate_captcha uses the credential, not the
/// unrelated captcha_type setting. The caller skips authenticated users.
async fn captcha_errors(ctx: &Ctx, parts: &Parts, params: &Params) -> Result<Option<Value>, Fallback> {
    let root = std::path::PathBuf::from(std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into()));
    if root.join("config/credentials.yml.enc").exists() || crate::inst_access::vault_over_http(&root, ctx.app.test_mode) {
        return Err(Fallback("reCAPTCHA keys in encrypted credentials or HTTP Vault"));
    }
    let Some(keys) = crate::inst_access::credentials_section("recaptcha_keys", ctx.app.test_mode) else {
        return Ok(None);
    };
    let Some(key) = keys["server_key"].as_str().filter(|s| !s.trim().is_empty()) else {
        return Ok(None);
    };
    let response = crate::canvas_http::faraday_post_form(
        "https://www.google.com/recaptcha/api/siteverify",
        &[("secret", key), ("response", params.get("g-recaptcha-response").unwrap_or(""))],
    ).await;
    let Some(response) = response.ok().filter(|res| res.status == 200) else {
        return Err(Fallback::raised("RuntimeError", "Failed to connect to captcha service".into()));
    };
    let data: Value = serde_json::from_slice(&response.body)
        .map_err(|e| Fallback::raised("JSON::ParserError", e.to_string()))?;
    if data["success"] != true {
        return Ok(data.get("error-codes").filter(|v| !v.is_null()).cloned());
    }
    let host = parts.headers.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("localhost");
    let host = host.parse::<axum::http::uri::Authority>().ok();
    Ok((data["hostname"].as_str() != host.as_ref().map(|h| h.host())).then(|| json!(["invalid-hostname"])))
}

async fn create_error_report(ctx: Ctx, parts: &Parts, body: &[u8], is_api: bool) -> Outcome {
    use crate::routes::auth::session_cookie::{SessionHash, SessionVal};
    if ctx.session.as_ref().is_some_and(|s| s.pending_otp) {
        return super::auth::otp::pending_otp(&ctx, parts).await;
    }
    let h = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok());
    let xhr = h("x-requested-with").is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let accept = h("accept").unwrap_or("*/*");
    let wants_json = is_api || (!accept.contains("text/html") && !accept.contains("*/*") && accept.contains("application/json"));
    let mut params = Params::from_query(parts.uri.query().unwrap_or(""));
    if !body.is_empty() {
        let ct = h("content-type").unwrap_or("");
        if ct.starts_with("application/x-www-form-urlencoded") {
            params = params.with_form(body);
        } else if ct.starts_with("application/json") {
            match serde_json::from_slice(body) {
                Ok(serde_json::Value::Object(map)) => params = params.with_json(map),
                Ok(other) => params = params.with_json(Map::from_iter([("_json".into(), other)])),
                Err(_) => return Err(Fallback::PARAMETER_MISSING),
            }
        } else if ct.starts_with("multipart/form-data") {
            params = params.with_multipart(ct, body).ok_or(Fallback::PARAMETER_MISSING)?;
        } else if ct.is_empty() {
            params = params.with_form(body);
        }
    }
    if params.malformed() {
        return Err(Fallback::PARAMETER_MISSING);
    }
    if ctx.login.is_none() && let Some(errors) = captcha_errors(&ctx, parts, &params).await? {
        if wants_json {
            return Ok(Encoding::default().render(StatusCode::BAD_REQUEST, json!({ "errors": errors })));
        }
        if !page::html_format(parts) { return Err(Fallback::UNKNOWN_FORMAT); }
        let req = page::Req::from_parts(ctx, parts);
        let origin = req.base_url();
        let loc = crate::redirect::back_or(&parts.headers, &origin, format!("{origin}/")).unwrap_or_else(|| format!("{origin}/"));
        let key = &req.ctx.app.cookie_key;
        let now = req.ctx.clock.now().timestamp();
        let mut sess = SessionHash::from_headers_with_expiry(key, &parts.headers, now, req.ctx.session_expire_after);
        sess.flash_keep_set("error", "Try again");
        let mut res = crate::redirect::found(&loc);
        res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now));
        return Ok(res);
    }
    let pool = ctx.app.db.default_pool();
    let error_map = match params.value("error") {
        Some(Param::Hash(m)) => m.clone(),
        None | Some(Param::Null) => Default::default(),
        Some(other) => return Err(Fallback::no_method_on("to_unsafe_h", other)),
    };
    // Honeypot field
    if error_map.get("username").and_then(Param::text).is_some_and(|s| !s.trim().is_empty()) {
        if !is_api
            && ctx.login.is_none()
            && !crate::routes::misc::has_session_cookie(&parts.headers)
            && let Some(rc) = parts.extensions.get::<crate::request_context::RequestContext>()
        {
            rc.forget_session_id();
        }
        let mut res = StatusCode::BAD_REQUEST.into_response();
        if is_api {
            res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
        } else {
            res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html"));
            res = crate::routes::auth::login_redirect::cache_buster(xhr, res);
        }
        return Ok(res);
    }

    let now_ts = ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers_with_expiry(
        &ctx.app.cookie_key,
        &parts.headers,
        now_ts,
        ctx.session_expire_after,
    );
    let mut sess_changed = false;

    // Look up existing report by error[:id] or session[:last_error_id]
    let mut existing: Option<canvas_db::misc_rows::ErrorReportRow> = None;
    if let Some(raw_id) = error_map.get("id").and_then(Param::text).filter(|s| !s.trim().is_empty()) {
        let rid = api::paginate::ruby_to_i(raw_id);
        if rid != 0 {
            existing = canvas_db::misc_rows::find_error_report(pool, rid).await.map_err(api::raised::db_err)?;
        }
    }
    if existing.is_none() {
        let last_id = match sess.get("last_error_id") {
            None | Some(SessionVal::Nil | SessionVal::Bool(false)) => None,
            Some(SessionVal::Int(i)) => Some(*i),
            Some(v @ SessionVal::Str(..)) => v
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .map(|s| api::paginate::ruby_to_i(&s)),
            Some(_) => None,
        };
        if let Some(lid) = last_id {
            sess.delete("last_error_id");
            sess_changed = true;
            existing = canvas_db::misc_rows::find_error_report(pool, lid).await.map_err(api::raised::db_err)?;
        }
    }

    let reporter_id = match &ctx.login {
        Some(login) => {
            let (prefs, sv) = chrome_counts::fake_student_facts(pool, login.user.id).await?;
            if sv && Settings::parse(prefs.as_deref()).truthy("fake_student") {
                login.real.as_ref().map(|r| r.user.id)
            } else {
                Some(login.user.id)
            }
        }
        None => None,
    };
    let str_field = |k: &str| error_map.get(k).and_then(Param::text).map(str::to_string);
    let subject = str_field("subject").or_else(|| existing.as_ref().and_then(|e| e.subject.clone()));
    let comments = str_field("comments").or_else(|| existing.as_ref().and_then(|e| e.comments.clone()));
    let url = str_field("url").or_else(|| existing.as_ref().and_then(|e| e.url.clone()));
    let message = str_field("message")
        .or_else(|| existing.as_ref().and_then(|e| e.message.clone()))
        .map(|m| truncate_ruby(&m, 1024, "...<truncated>"));
    let category = match existing.as_ref().and_then(|e| e.category.as_deref()).filter(|s| !s.trim().is_empty()) {
        Some(c) => Some(c.to_string()),
        None => str_field("category"),
    };
    let mut backtrace = str_field("backtrace").unwrap_or_default();
    if let Some(old_bt) = existing.as_ref().and_then(|e| e.backtrace.as_deref()) {
        backtrace.push_str("\n\n-----------------------------------------\n\n");
        backtrace.push_str(old_bt);
    }
    let user_agent = h("user-agent").map(str::to_string);
    let email = match str_field("email")
        .or_else(|| existing.as_ref().and_then(|e| e.email.clone()))
        .filter(|s| !s.is_empty())
    {
        Some(e) => e,
        None => match reporter_id {
            Some(uid) => match chrome_counts::user_email(pool, uid).await? {
                Some(e) if !e.is_empty() => e,
                _ => crate::api::error_report::unknown_email(),
            },
            None => crate::api::error_report::unknown_email(),
        },
    };
    let http_env_yaml = match error_map.get("http_env") {
        Some(p) => yaml::encode(&param_to_yaml(p)),
        None => match existing.as_ref().and_then(|e| e.http_env.as_deref()) {
            Some(prev) => prev.to_string(),
            None => build_error_report_http_env(parts, body, is_api),
        },
    };
    let mut data_pairs: Vec<(YamlVal, YamlVal)> = match existing.as_ref().and_then(|e| e.data.as_deref()) {
        Some(raw) if !raw.trim().is_empty() => match api::raised::yaml(raw)? {
            YamlVal::Hash(p) | YamlVal::HashWithIndifferentAccess(p) => p,
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };
    const COLUMNS: &[&str] = &[
        "id", "created_at", "updated_at", "data", "username",
        "subject", "comments", "email", "url", "message", "category",
        "backtrace", "user_agent", "request_method", "http_env",
        "request_context_id", "user_id", "account_id", "during_tests", "zendesk_ticket_id",
    ];
    for (k, v) in &error_map {
        if !COLUMNS.contains(&k.as_str()) {
            let val = param_to_yaml(v);
            if let Some(slot) = data_pairs.iter_mut().find(|(ek, _)| yaml_key(ek) == Some(k.as_str())) {
                slot.1 = val;
            } else {
                data_pairs.push((YamlVal::Str(k.clone()), val));
            }
        }
    }
    if let Some(uid) = reporter_id {
        if !data_pairs.iter().any(|(k, _)| yaml_key(k) == Some("user_roles")) {
            let site_admin = accounts::special(pool, "site_admin").await?.map(|a| a.id);
            let roles = user_roles(pool, uid, ctx.domain_root_account.id, site_admin).await?;
            data_pairs.push((YamlVal::Str("user_roles".into()), YamlVal::Str(roles.join(","))));
        }
    }
    let data_yaml = (!data_pairs.is_empty()).then(|| yaml::encode(&YamlVal::Hash(data_pairs)));
    let mut req_id_bytes = [0u8; 16];
    getrandom::fill(&mut req_id_bytes).expect("OS randomness");
    let request_context_id = format!(
        "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
        u32::from_be_bytes([req_id_bytes[0], req_id_bytes[1], req_id_bytes[2], req_id_bytes[3]]),
        u16::from_be_bytes([req_id_bytes[4], req_id_bytes[5]]),
        u16::from_be_bytes([req_id_bytes[6], req_id_bytes[7]]),
        u16::from_be_bytes([req_id_bytes[8], req_id_bytes[9]]),
        u64::from_be_bytes([0, 0, req_id_bytes[10], req_id_bytes[11], req_id_bytes[12], req_id_bytes[13], req_id_bytes[14], req_id_bytes[15]]),
    );
    let now = ctx.clock.now_naive();
    let account_id = existing
        .as_ref()
        .and_then(|e| e.account_id)
        .unwrap_or(ctx.domain_root_account.id);
    let row = canvas_db::misc_rows::UpdateErrorReport {
        id: existing.as_ref().map_or(0, |e| e.id),
        subject: subject.as_deref(),
        comments: comments.as_deref(),
        email: Some(email.as_str()),
        url: url.as_deref(),
        message: message.as_deref(),
        category: category.as_deref(),
        backtrace: &backtrace,
        user_agent: user_agent.as_deref(),
        http_env: &http_env_yaml,
        data: data_yaml.as_deref(),
        request_context_id: &request_context_id,
        user_id: reporter_id,
        account_id,
    };
    let id: i64 = match existing {
        Some(prev) => {
            canvas_db::misc_rows::update_error_report(pool, &row, now)
                .await
                .map_err(api::raised::db_err)?;
            prev.id
        }
        None => canvas_db::misc_rows::insert_error_report(pool, &row, now)
            .await
            .map_err(api::raised::db_err)?,
    };
    let default_shard = canvas_db::default_shard_id(pool).await.map_err(Fallback::after_write)?;
    let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
        canvas_jobs::ruby::PerformableMethod::on_record("ErrorReport", id, "send_to_external").sender(
            if ctx.app.test_mode {
                canvas_jobs::ruby::Sender::Other
            } else {
                canvas_jobs::ruby::Sender::Bypass
            },
        ),
    );
    let opts = canvas_jobs::ruby::RubyOptions {
        shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard),
        ..canvas_jobs::ruby::RubyOptions::default()
    };
    let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
    canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;

    let mut res = if wants_json {
        if !is_api
            && ctx.login.is_none()
            && !sess_changed
            && !crate::routes::misc::has_session_cookie(&parts.headers)
            && let Some(rc) = parts.extensions.get::<crate::request_context::RequestContext>()
        {
            rc.forget_session_id();
        }
        let enc = Encoding::from_headers(&parts.headers);
        let r = enc.render(StatusCode::OK, json!({ "logged": true, "id": id }));
        if is_api { r } else { crate::routes::auth::login_redirect::cache_buster(xhr, r) }
    } else {
        sess.flash_keep_set("notice", "Thanks for your help!  We'll get right on this");
        sess_changed = true;
        let scheme = h("x-forwarded-proto").unwrap_or("http");
        let host = h("host").unwrap_or("localhost");
        let r = crate::redirect::found(&format!("{scheme}://{host}/"));
        crate::routes::auth::login_redirect::cache_buster(xhr, r)
    };
    if sess_changed {
        res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(&ctx.app.cookie_key, now_ts));
    }
    Ok(res)
}

fn build_error_report_http_env(parts: &Parts, body: &[u8], is_api: bool) -> String {
    let header = |n: &str| parts.headers.get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
    let host = header("host").unwrap_or_else(|| "localhost".into());
    let (server_name, server_port) = match host.rsplit_once(':') {
        Some((n, p)) => (n.to_string(), p.to_string()),
        None => (host.clone(), "80".into()),
    };
    let path = parts.uri.path();
    let query = parts.uri.query().unwrap_or("");
    let scheme = header("x-forwarded-proto").unwrap_or_else(|| "http".into());
    let url = if query.is_empty() {
        format!("{scheme}://{host}{path}")
    } else {
        format!("{scheme}://{host}{path}?{query}")
    };
    let s = |v: &str| YamlVal::Str(v.into());
    let mut data: Vec<(YamlVal, YamlVal)> = Vec::new();
    let env: [(&str, Option<String>); 16] = [
        ("HTTP_ACCEPT", header("accept")),
        ("HTTP_ACCEPT_ENCODING", header("accept-encoding")),
        ("HTTP_HOST", header("host")),
        ("HTTP_REFERER", header("referer")),
        ("HTTP_USER_AGENT", header("user-agent")),
        ("PATH_INFO", Some(path.to_string())),
        ("QUERY_STRING", Some(format!("?{query}"))),
        ("REQUEST_METHOD", Some(parts.method.as_str().to_string())),
        ("REQUEST_PATH", Some(path.to_string())),
        ("REQUEST_URI", Some(url)),
        ("SERVER_NAME", Some(server_name)),
        ("SERVER_PORT", Some(server_port)),
        ("SERVER_PROTOCOL", Some("HTTP/1.1".into())),
        ("HTTP_X_FORWARDED_HOST", header("x-forwarded-host")),
        ("HTTP_X_FORWARDED_PROTO", header("x-forwarded-proto")),
        ("HTTP_X_FORWARDED_FOR", header("x-forwarded-for")),
    ];
    for (k, v) in env {
        if let Some(v) = v {
            data.push((s(k), YamlVal::Str(v)));
        }
    }
    let peer = parts
        .extensions
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|c| c.0.ip());
    let remote_ip = crate::remote_ip::remote_ip(&parts.headers, peer);
    data.push((s("REMOTE_ADDR"), remote_ip.map_or(YamlVal::Nil, |ip| YamlVal::Str(ip.to_string()))));
    let path_params = if is_api {
        r#"{format: "json", controller: "errors", action: "create"}"#
    } else {
        r#"{controller: "errors", action: "create"}"#
    };
    data.push((s("path_parameters"), s(path_params)));
    data.push((s("query_parameters"), YamlVal::Str(crate::api::error_report::inspect_form(query.as_bytes()))));
    let ct = header("content-type").unwrap_or_default();
    let req_params = crate::api::error_report::inspect_body(Some(&ct), body).unwrap_or_else(|| "{}".into());
    data.push((s("request_parameters"), YamlVal::Str(req_params.chars().take(65_535).collect())));
    yaml::encode(&YamlVal::Hash(data))
}

/// `GET /courses/:course_id/canvas_career_validation` (`HorizonController#validate_course`).
pub async fn horizon_validate_course(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let wants_json = req.uri().path().ends_with(".json")
        || req
            .headers()
            .get(header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|a| a.contains("application/json"));
    let req_headers = req.headers().clone();
    let rc = req.extensions().get::<crate::request_context::RequestContext>().cloned();
    api::serve(app, req, move |call| async move {
        let Some(login) = &call.ctx.login else {
            if !super::misc::has_session_cookie(&req_headers) && let Some(rc) = &rc {
                rc.forget_session_id();
            }
            return Err(Fallback::LOGIN_REQUIRED);
        };
        if login.pseudonym.is_none() {
            return Err(Fallback::LOGIN_REQUIRED);
        }
        // `require_context`: `api_find(Course.active, ...)`
        let not_found = || Fallback::not_found_at(ErrorAt::default());
        let cid = crate::api::find::course_id(&call, &course_id).await?.ok_or_else(not_found)?;
        let pool = call.ctx.app.db.default_pool();
        if !chrome_counts::course_active(pool, cid).await? {
            return Err(not_found());
        }
        let me = login.user.id;
        let site_admin_id = accounts::special(pool, "site_admin").await?.map(|a| a.id);
        let facts = load(
            pool,
            &Scope { users: vec![UserId(me)], accounts: vec![], courses: vec![CourseId(cid)] },
        )
        .await?;
        let Some(course) = facts.courses.get(&CourseId(cid)) else {
            return Err(not_found());
        };
        let env = Env {
            pool,
            registry: &call.ctx.app.flags,
            site_admin_id,
            domain_root_account_id: Some(call.ctx.domain_root_account.id),
            local: call.ctx.app.test_mode,
        };
        let now = call.ctx.clock.now_naive();
        let granted = PolicyFlags::new(&call.ctx.app.flags)
            .settle(&env, |flags| Policy::new(&facts, flags, now).grants(course, Some(UserId(me)), "manage_courses_admin"))
            .await?;
        if !granted {
            if wants_json {
                let mut res = call.error(ApiError::Json(
                    StatusCode::FORBIDDEN,
                    json!({"status": "unauthorized", "errors": [{"message": "user not authorized to perform that action"}]}),
                ));
                res.headers_mut().insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
                res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                super::misc::ensure_web_session_cookie(&call.ctx, &req_headers, rc.as_ref(), &mut res).await;
                return Ok(res);
            }
            return Err(Fallback::unauthorized_at(ErrorAt::new("Course", cid, None)));
        }
        let data = canvas_db::courses_rows::horizon_validation_data(pool, cid).await.map_err(api::raised::db_err)?;
        use canvas_db::undelete_rows::{RecordKind, model_records};
        let issues = super::courses::validation_errors(cid, &data, |_, id, name, link, attrs| {
            (id, name.map(str::to_owned), link, attrs.into_iter().map(|(k, m)| (k.to_owned(), m)).collect::<Vec<_>>())
        });
        let zone = crate::time_parse::request_zone(&call.ctx).await?;
        let mut errors = Map::new();
        for (key, entries) in issues {
            let (kind, model) = match key {
                "assignments" => (RecordKind::Assignment, "assignment"),
                "groups" => (RecordKind::Group, "group"),
                "discussions" => (RecordKind::DiscussionTopic, "discussion_topic"),
                "quizzes" => (RecordKind::Quiz, "quiz"),
                "collaborations" => (RecordKind::Collaboration, "collaboration"),
                "outcomes" => (RecordKind::LearningOutcome, "learning_outcome"),
                _ => unreachable!("Horizon validation entity"),
            };
            let ids = entries.iter().map(|e| e.0).collect::<Vec<_>>();
            let mut rows = model_records(pool, kind, "Course", cid, &ids).await?
                .into_iter().collect::<std::collections::HashMap<_, _>>();
            let mut values = Vec::with_capacity(entries.len());
            for (id, name, link, attrs) in entries {
                let Some(raw) = rows.remove(&id) else { continue };
                let row = super::pages::json::stored_json(&raw)?;
                let base = json!({(model): super::context_pages::model_json(kind, row, &zone)?});
                let mut details = Map::new();
                for (attribute, message) in attrs {
                    let detail = json!({"base": base, "attribute": attribute, "type": message, "raw_type": message, "options": {}});
                    details.entry(attribute).or_insert_with(|| json!([])).as_array_mut().unwrap().push(detail);
                }
                values.push(json!({ "id": id, "name": name, "link": link, "errors": details }));
            }
            errors.insert(key.to_owned(), Value::Array(values));
        }
        let mut res = call.json(json!({ "errors": errors }));
        super::misc::ensure_web_session_cookie(&call.ctx, &req_headers, rc.as_ref(), &mut res).await;
        Ok(res)
    })
    .await
}

/// Unmatched `GET /api/session` handled by Rails `ExceptionsApp` (404).
/// XHR and explicit JSON requests get the rescue JSON body; browser HTML
/// requests (including `fetch` with `Accept: */*`) get the 404 layout page.
pub async fn api_session_not_found(State(app): State<AppState>, req: Request) -> Response {
    routing_not_found(app, req).await
}

pub(crate) async fn routing_not_found_route(State(app): State<AppState>, req: Request) -> Response {
    no_route(app, req, false, false).await
}

/// `AbstractController::ActionNotFound` in a controller whose
/// `use_new_math_equation_handling?` is false (`eportfolio_entries#edit`).
pub(crate) async fn routing_not_found_legacy_math_route(State(app): State<AppState>, req: Request) -> Response {
    no_route(app, req, false, true).await
}

/// `AbstractController::ActionNotFound`: a route to an action its
/// controller lacks. The same page as [`routing_not_found_route`], but no
/// `js_env` runs first (no `SENTRY_BOOT_MESSAGE`).
pub(crate) async fn action_not_found_route(State(app): State<AppState>, req: Request) -> Response {
    no_route(app, req, true, false).await
}

async fn no_route(app: AppState, req: Request, action_missing: bool, legacy_math: bool) -> Response {
    let xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    if xhr || req.headers().get(header::ACCEPT).is_some_and(|v| v.as_bytes().starts_with(b"text/plain")) {
        let mut res = routing_error_json();
        if xhr {
            res.headers_mut().remove(header::CACHE_CONTROL);
            res.extensions_mut().insert(crate::conditional::OutsideEtag);
        } else {
            res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            res.headers_mut().insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
        }
        return res;
    }
    // ExceptionsApp dispatches ApplicationController with PATH_INFO
    // changed to /404. It never calls load_pseudonym_from_access_token
    // or load_pseudonym_from_jwt on that non-API path.
    let mut req = req;
    req.headers_mut().remove(header::AUTHORIZATION);
    // The router raises before any controller runs and renders the HTML
    // page for any Accept, so render it as a GET for HTML. A non-GET moves
    // to a sub-path no route has, so a fallback proxies a 404 too (the GET
    // of the same path can be a real route).
    let (mut parts, _) = req.into_parts();
    let accept = parts.headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()).unwrap_or("*/*");
    // Rails takes the format from a registered path extension
    // (`File.extname`) before the Accept header
    let ext = parts.uri.path().rsplit('/').next().and_then(|seg| seg.rsplit_once('.')).map(|(_, e)| e.to_string());
    let sentry_boot = !action_missing
        && match ext.as_deref().map(crate::api::format::mime_symbol) {
            Some(sym) if !sym.is_empty() => sym == "html",
            _ => accept.contains("text/html") || accept.contains("*/*"),
        };
    // a `.json` GET goes to Rails from `page::serve`, which must still see
    // the browser's Accept to take the format from the path
    let keep_accept = parts.method == axum::http::Method::GET && ext.as_deref() == Some("json");
    if parts.method != axum::http::Method::GET {
        let path = format!("{}/__no_route", parts.uri.path().trim_end_matches('/'));
        let Ok(uri) = path.parse() else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        parts.uri = uri;
        parts.method = axum::http::Method::GET;
    }
    parts.headers.remove(header::CONTENT_TYPE);
    parts.headers.remove(header::CONTENT_LENGTH);
    if !keep_accept {
        parts.headers.insert(header::ACCEPT, HeaderValue::from_static("text/html"));
    }
    let mut res = not_found_page(app, Request::from_parts(parts, Body::empty()), sentry_boot, legacy_math).await;
    if !action_missing {
        res.headers_mut().remove(header::SET_COOKIE);
        res.extensions_mut().insert(proxy::RoutingError);
    }
    res
}

/// Rails' answer for a path no route matches (`ActionController::RoutingError`
/// through `ExceptionsApp`), as for `GET /api/session`.
async fn routing_not_found(app: AppState, req: Request) -> Response {
    let is_xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let accept = req
        .headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("*/*");
    let explicit_json = accept.contains("application/json")
        && !accept.contains("text/html")
        && !accept.contains("*/*");
    if is_xhr || explicit_json {
        return routing_error_json();
    }
    not_found_page(app, req, true, false).await
}

fn routing_error_json() -> Response {
    let mut res = (
        StatusCode::NOT_FOUND,
        serde_json::to_string(&json!({
            "errors": { "base": "Unexpected error, ID: unknown" },
            "status": "404 Not Found",
        }))
        .expect("json"),
    )
        .into_response();
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    h.insert(header::VARY, HeaderValue::from_static("Accept"));
    res
}

/// `shared/errors/404_message` in the layout, status 404.
async fn not_found_page(app: AppState, req: Request, sentry_boot: bool, legacy_math: bool) -> Response {
    page::serve(app, req, move |mut r| async move {
        // logged out: the same page in the logged-out layout
        r.ctx.localized = true;
        let mut shell = if r.ctx.login.is_some() { page::Shell::load(&r).await? } else { page::Shell::load_anonymous(&r).await? };
        // `ExceptionsApp` renders with `PATH_INFO` set to `/404`
        shell.fullpath = match shell.fullpath.split_once('?') {
            Some((_, q)) => format!("/404?{q}"),
            None => "/404".into(),
        };
        let l = shell.locale.as_str();
        let title = crate::i18n::t(l, "shared.errors.404_message.title", "Page Not Found", &[]);
        let heading = crate::i18n::t(l, "shared.errors.404_message.headings.page", "Page Not Found", &[]);
        let mut p = page::Page {
            title: Some(title),
            js_bundles: vec!["not_found_index"],
            css_bundles: vec!["not_found_index"],
            content: format!(
                "<div>\n  <div id=\"not_found_root\"></div>\n\n<div class=\"ic-Error-page\">\n  <h1>{}</h1>\n</div>\n</div>",
                crate::page::nav::esc(&heading)
            ),
            skip_translation_preload: true,
            legacy_math,
            ..Default::default()
        };
        // ApplicationController#render_rescue_action checks `if ActionController::InvalidAuthenticityToken`
        // (the class constant is always truthy), so every HTML rescue sets this key.
        // (not when the request asked for JSON: Rails renders the page from
        // another format branch, without it)
        // a JSON request renders the page "as JSON": no head consent script
        p.js_env_from_view = !sentry_boot;
        if sentry_boot {
            p.env.insert(
                "SENTRY_BOOT_MESSAGE".into(),
                json!("Invalid authenticity token on post"),
            );
        }
        let mut res = page::render(&r, &shell, p).await?;
        *res.status_mut() = StatusCode::NOT_FOUND;
        if !sentry_boot {
            // nor a CSRF cookie
            let keep: Vec<HeaderValue> = res
                .headers()
                .get_all(header::SET_COOKIE)
                .iter()
                .filter(|v| !v.as_bytes().starts_with(b"_csrf_token="))
                .cloned()
                .collect();
            res.headers_mut().remove(header::SET_COOKIE);
            for v in keep {
                res.headers_mut().append(header::SET_COOKIE, v);
            }
        }
        Ok(res)
    })
    .await
}

/// `JwtsController#refresh` (`POST /api/v1/jwts/refresh`):
/// `CanvasSecurity::ServicesJwt.refresh_for_user` with `symmetric: true`.
pub async fn jwts_refresh(State(app): State<AppState>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let Ok(bytes) = to_bytes(body, 1 << 20).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let facts = crate::rescue::RequestFacts::with_body(&parts, &bytes);
    let domain = crate::ctx::host_with_port(&parts).to_string();
    let req = Request::from_parts(parts, Body::from(bytes));
    api::serve_json(app, req, |call| async move {
        let Some(login) = &call.ctx.login else {
            return Ok(call.error(ApiError::Unauthenticated));
        };
        // `require_non_jwt_auth`
        if login.authenticated_with_jwt() {
            return Ok(call.error(ApiError::Json(
                StatusCode::FORBIDDEN,
                json!({ "error": "cannot generate a JWT when authorized by a JWT" }),
            )));
        }
        if login.pseudonym.is_none() {
            return Err(Fallback::LOGIN_REQUIRED);
        }
        let jwt = match call.params.value("jwt") {
            None | Some(Param::Null) => {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "errors": { "jwt": "required" } }),
                )));
            }
            Some(p) => p.clone(),
        };
        let pool = call.ctx.app.db.default_pool();
        let site_admin = crate::site_admin::id(&call.ctx).await?;
        let flag_env = Env {
            pool,
            registry: &call.ctx.app.flags,
            site_admin_id: Some(site_admin),
            domain_root_account_id: Some(call.ctx.domain_root_account.id),
            local: call.ctx.app.test_mode,
        };
        let sa = Target::account(&flag_env, site_admin).await.map_err(api::raised::db_err)?;
        let for_others =
            flag_env.feature_enabled(&sa, "new_quizzes_allow_service_jwt_refresh").await.map_err(api::raised::db_err)?;
        // `CanvasSecurity.base64_decode`: `token_string.dup.force_encoding`
        let jwt = match jwt {
            Param::Str(s) => s,
            other => return Err(Fallback::no_method_on("force_encoding", &other)),
        };
        let mut who = Who { user: login.user.id, real: login.real.as_ref().map(|r| r.user.id) };
        let refreshed = if for_others {
            refresh_for_another_user(&call, login, &jwt, &mut who).await?
        } else {
            None
        };
        let refreshed = match refreshed {
            Some(r) => r,
            None => refresh_for_user(&call, who, &jwt, &domain, site_admin, &flag_env).await?,
        };
        match refreshed {
            Refreshed::Token(token) => Ok(call.json(json!({ "token": token }))),
            Refreshed::Invalid => Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "errors": { "jwt": "invalid refresh" } }),
            ))),
            // `CanvasSecurity::InvalidToken` (an `AuthenticationError`, 401)
            Refreshed::InvalidToken => Ok(call.error(ApiError::Status(StatusCode::UNAUTHORIZED))),
            Refreshed::NotFound => Ok(call.error(ApiError::NotFound)),
            Refreshed::Raised(class, message) => {
                let act = crate::rescue::Action {
                    controller: "jwts",
                    action: "refresh",
                    path_params: &[],
                    format_json: true,
                    context: None,
                };
                crate::rescue::api_error(&call, &facts, &act, &crate::rescue::Raised { class, message }).await
            }
        }
    })
    .await
}

enum Refreshed {
    Token(String),
    /// `ServicesJwt::InvalidRefresh` (or the `InvalidFormat` it rescues): 400.
    Invalid,
    InvalidToken,
    /// `payload[:context_type].constantize.find(...)` missed.
    NotFound,
    Raised(&'static str, &'static str),
}

/// The `user` and `real_user` a refresh is for.
#[derive(Clone, Copy)]
struct Who {
    user: i64,
    real: Option<i64>,
}

/// `refresh_for_another_user?`, `user_can_refresh?` and the `User.find`s
/// that swap `who` to the token's users. `Some` ends the refresh early.
async fn refresh_for_another_user(call: &Call, login: &Login, jwt: &str, who: &mut Who) -> Result<Option<Refreshed>, Fallback> {
    use crate::page::services_jwt::{self as sj, TokenError};
    let ctx = &call.ctx;
    let pool = ctx.app.db.default_pool();
    let secrets = sj::Secrets::load(ctx.app.test_mode, ctx.rcs_host.is_some());
    // `decrypted_jwt`: `ServicesJwt.decrypt(..., ignore_expiration: true)`
    let payload = match sj::decrypt(&sj::ruby_base64_decode(jwt), &secrets, ctx.clock.now().timestamp(), true) {
        Ok(p) => p,
        Err(TokenError::InvalidFormat) => return Ok(Some(Refreshed::Invalid)),
        Err(TokenError::Invalid | TokenError::Expired) => return Ok(Some(Refreshed::InvalidToken)),
        Err(TokenError::Raised(c, m)) => return Ok(Some(Refreshed::Raised(c, m))),
        Err(TokenError::Unported(r)) => return Err(Fallback(r)),
    };
    let base = crate::session_sync::global_base(pool).await.map_err(api::raised::db_err)?;
    let sub = match ruby_to_i(payload.get("sub")) {
        Ok(v) => v,
        Err(m) => return Ok(Some(Refreshed::Raised("NoMethodError", m))),
    };
    if base + login.user.id == sub {
        return Ok(None);
    }
    // `@current_user.root_admin_for?(@domain_root_account) && @access_token.developer_key.internal_service?`
    let roots = [ctx.domain_root_account.id, crate::site_admin::id(ctx).await?];
    if !canvas_db::grants::has_account_user(pool, login.user.id, &roots).await.map_err(api::raised::db_err)? {
        return Ok(Some(Refreshed::Invalid));
    }
    let crate::auth::Source::Token(token) = &login.source else {
        return Ok(Some(Refreshed::Raised("NoMethodError", "undefined method 'developer_key' for nil")));
    };
    if !canvas_db::lti_rows::developer_key_is_internal_service(pool, token.developer_key_id).await.map_err(api::raised::db_err)? {
        return Ok(Some(Refreshed::Invalid));
    }
    // `User.find(decrypted_jwt["sub"])`, then `User.find(masq_sub)` when present
    let find = |id: i64| async move {
        let local = if (base..base + canvas_core::id::IDS_PER_SHARD).contains(&id) { id - base } else { id };
        let found = local > 0
            && local < canvas_core::id::IDS_PER_SHARD
            && canvas_db::user_content_store::context_exists(pool, "User", local).await.map_err(api::raised::db_err)?;
        Ok::<_, Fallback>(found.then_some(local))
    };
    let Some(user) = find(sub).await? else {
        return Ok(Some(Refreshed::NotFound));
    };
    let real = match payload.get("masq_sub").filter(|v| present(v)) {
        None => None,
        Some(m) => {
            let m = match ruby_to_i(Some(m)) {
                Ok(v) => v,
                Err(_) => return Ok(Some(Refreshed::NotFound)),
            };
            match find(m).await? {
                Some(id) => Some(id),
                None => return Ok(Some(Refreshed::NotFound)),
            }
        }
    };
    *who = Who { user, real };
    Ok(None)
}

/// Ruby `#to_i` on a decoded JWT claim: `nil.to_i` is 0, a String reads
/// its leading integer, and an Array, Hash or boolean has no `to_i`.
fn ruby_to_i(v: Option<&Value>) -> Result<i64, &'static str> {
    match v {
        None | Some(Value::Null) => Ok(0),
        Some(Value::Number(n)) => Ok(n.as_i64().unwrap_or_else(|| n.as_f64().map_or(0, |f| f.trunc() as i64))),
        Some(Value::String(s)) => {
            let t = s.trim_start();
            let (neg, rest) = match t.as_bytes().first() {
                Some(b'-') => (true, &t[1..]),
                Some(b'+') => (false, &t[1..]),
                _ => (false, t),
            };
            let mut n: i64 = 0;
            let mut prev_digit = false;
            for b in rest.bytes() {
                match b {
                    b'0'..=b'9' => {
                        n = n.saturating_mul(10).saturating_add(i64::from(b - b'0'));
                        prev_digit = true;
                    }
                    b'_' if prev_digit => prev_digit = false,
                    _ => break,
                }
            }
            Ok(if neg { -n } else { n })
        }
        Some(Value::Bool(true)) => Err("undefined method 'to_i' for true"),
        Some(Value::Bool(false)) => Err("undefined method 'to_i' for false"),
        Some(Value::Array(_)) => Err("undefined method 'to_i' for an instance of Array"),
        Some(Value::Object(_)) => Err("undefined method 'to_i' for an instance of ActiveSupport::HashWithIndifferentAccess"),
    }
}

/// `ServicesJwt.refresh_for_user(jwt, domain, user, real_user:, symmetric: true)`.
async fn refresh_for_user(
    call: &Call,
    who: Who,
    jwt: &str,
    domain: &str,
    site_admin: i64,
    flag_env: &Env<'_>,
) -> Result<Refreshed, Fallback> {
    use crate::page::services_jwt::{self as sj, TokenError};
    let ctx = &call.ctx;
    let pool = ctx.app.db.default_pool();
    let secrets = sj::Secrets::load(ctx.app.test_mode, ctx.rcs_host.is_some());
    let now = ctx.clock.now().timestamp();
    // `new(jwt, wrapped: false).original_token(ignore_expiration: true)`
    let payload = match sj::decrypt(&sj::ruby_base64_decode(jwt), &secrets, now, true) {
        Ok(p) => p,
        Err(TokenError::InvalidFormat) => return Ok(Refreshed::Invalid),
        Err(TokenError::Invalid | TokenError::Expired) => return Ok(Refreshed::InvalidToken),
        Err(TokenError::Raised(c, m)) => return Ok(Refreshed::Raised(c, m)),
        Err(TokenError::Unported(r)) => return Err(Fallback(r)),
    };
    // `refresh_invalid_for_user?`
    let base = crate::session_sync::global_base(pool).await.map_err(api::raised::db_err)?;
    let same_id = |v: Option<&Value>, id: i64| v.and_then(Value::as_f64) == Some((base + id) as f64);
    let invalid_user = !same_id(payload.get("sub"), who.user);
    let invalid_domain = payload.get("domain").and_then(Value::as_str) != Some(domain);
    let masq = payload.get("masq_sub").filter(|v| present(v));
    let invalid_real = match (masq, who.real) {
        (Some(m), Some(real)) => !same_id(Some(m), real),
        (Some(_), None) => true,
        (None, real) => real.is_some(),
    };
    if invalid_user || invalid_domain || invalid_real {
        return Ok(Refreshed::Invalid);
    }
    // `past_refresh_window?(payload[:exp])`
    let Some(exp) = payload.get("exp").and_then(Value::as_f64) else {
        return Err(match payload.get("exp") {
            Some(Value::String(_)) => Fallback::raised("TypeError", "no implicit conversion of Integer into String".into()),
            Some(Value::Array(_)) => Fallback::raised("TypeError", "no implicit conversion of Integer into Array".into()),
            v => no_method("+", v.unwrap_or(&Value::Null)),
        });
    };
    if exp + 21600.0 <= now as f64 {
        return Ok(Refreshed::Invalid);
    }
    // `payload[:context_type].constantize.find(payload[:context_id])`
    let context = match payload.get("context_type").filter(|v| present(v)) {
        None => None,
        Some(Value::String(t)) if matches!(t.as_str(), "Course" | "Group" | "Account" | "User") => {
            let id = match payload.get("context_id") {
                Some(Value::String(s)) => api::find::find_id(s)?,
                Some(Value::Number(n)) => n.as_i64(),
                _ => None,
            };
            let Some(id) = id else { return Ok(Refreshed::NotFound) };
            let gid = canvas_core::id::GlobalId(id);
            if gid.shard() != 0 && id - gid.local() != base {
                return Ok(Refreshed::NotFound);
            }
            let id = gid.local();
            if !canvas_db::user_content_store::context_exists(pool, t, id).await.map_err(api::raised::db_err)? {
                return Ok(Refreshed::NotFound);
            }
            Some((t.clone(), id))
        }
        Some(Value::String(name)) => return Err(Fallback::raised("NameError", format!("uninitialized constant {name}"))),
        Some(value) => return Err(no_method("constantize", value)),
    };
    // `for_user(domain, user, real_user:, workflows: payload[:workflows], context:, symmetric: true)`
    let me = who.user;
    let mut claims = Map::new();
    claims.insert("sub".into(), json!(base + me));
    let uuid = canvas_db::users_rows::user_uuid(pool, me).await.map_err(api::raised::db_err)?;
    claims.insert("user_uuid".into(), json!(uuid));
    claims.insert("domain".into(), json!(domain));
    if let Some(real) = who.real {
        claims.insert("masq_sub".into(), json!(base + real));
    }
    if let Some(workflows) = payload.get("workflows").filter(|v| present(v)) {
        let Value::Array(labels) = workflows else {
            // Hash#inject yields [key, value] pairs to JWTWorkflow.get.
            return Err(if workflows.is_object() {
                no_method("to_sym", &Value::Array(Vec::new()))
            } else {
                no_method("inject", workflows)
            });
        };
        let mut state = Map::new();
        for label in labels {
            match label.as_str() {
                Some("rich_content") => {
                    let (usage_rights, can_upload, can_create_pages) =
                        rich_content_state(call, site_admin, me, context.as_ref()).await?;
                    state.insert("usage_rights_required".into(), json!(usage_rights));
                    state.insert("can_upload_files".into(), json!(can_upload));
                    state.insert("can_create_pages".into(), json!(can_create_pages));
                }
                Some("ui") => {
                    let high_contrast = match Target::load(flag_env, ContextRef::User(me)).await.map_err(api::raised::db_err)? {
                        Some(t) => flag_env.feature_enabled(&t, "high_contrast").await.map_err(api::raised::db_err)?,
                        None => false,
                    };
                    state.insert("use_high_contrast".into(), json!(high_contrast));
                }
                Some("scone") => {
                    // `next {} unless context.is_a?(Course)`; `grants_right?(user, :manage)`
                    if let Some((_, cid)) = context.as_ref().filter(|(t, _)| t == "Course") {
                        let can = workflow_rights(call, me, Some(*cid), None, &["manage"]).await?;
                        state.insert("can_manage_course".into(), json!(can[0]));
                    }
                }
                Some("autopilot") => {
                    // `next {} unless context.is_a?(Account) && user.present?`
                    if let Some((_, aid)) = context.as_ref().filter(|(t, _)| t == "Account") {
                        const RULES: [&str; 4] = ["manage_rules_view", "manage_rules_add", "manage_rules_edit", "manage_rules_delete"];
                        let can = workflow_rights(call, me, None, Some(*aid), &RULES).await?;
                        for (right, ok) in RULES.iter().zip(can) {
                            state.insert((*right).into(), json!(ok));
                        }
                    }
                }
                Some(_) => {}
                None => return Err(no_method("to_sym", label)),
            }
        }
        claims.insert("workflows".into(), workflows.clone());
        if !state.is_empty() {
            claims.insert("workflow_state".into(), Value::Object(state));
        }
    }
    if let Some((t, id)) = &context {
        claims.insert("context_type".into(), json!(t));
        claims.insert("context_id".into(), json!(id.to_string()));
    }
    // `create_payload`: `payload_data.reverse_merge(iss:, aud:, exp:, nbf:, iat:, jti:)`
    let mut payload = Map::new();
    payload.insert("iss".into(), json!("Canvas"));
    payload.insert("aud".into(), json!(["Instructure"]));
    payload.insert("exp".into(), json!(now + 3600));
    payload.insert("nbf".into(), json!(now - 30));
    payload.insert("iat".into(), json!(now));
    payload.insert("jti".into(), json!(sj::random_uuid_v4()));
    payload.extend(claims);
    // `create_encrypted_jwt` raises `InvalidJwtKey` (401) without both secrets
    let (Some(signing), Some(encryption)) = (secrets.signing.as_deref(), secrets.encryption.as_deref()) else {
        return Ok(Refreshed::InvalidToken);
    };
    let Ok(encryption) = <&[u8; 32]>::try_from(encryption) else {
        return Err(Fallback::raised("ArgumentError", "key must be 32 bytes".into()));
    };
    let environment = crate::dynamic_settings::rails_env(ctx.app.test_mode);
    Ok(Refreshed::Token(sj::encode_services_jwt(&Value::Object(payload), signing, encryption, Some(&environment))))
}

/// `context.grants_right?(user, right)` for each of `rights` on a course or
/// an account, for the `scone` and `autopilot` workflows.
async fn workflow_rights(
    call: &Call,
    me: i64,
    course: Option<i64>,
    account: Option<i64>,
    rights: &[&'static str],
) -> Result<Vec<bool>, Fallback> {
    use canvas_policy::enrollment_facts::GroupScope;
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: course.map(CourseId).into_iter().collect(),
        accounts: account.map(AccountId).into_iter().collect(),
        ..Default::default()
    };
    let mut perm = crate::routes::courses::Perm::load(call, &scope).await?;
    perm.ask(|p| {
        rights
            .iter()
            .map(|r| match (course, account) {
                (Some(c), _) => p.grants(&p.facts.courses[&CourseId(c)], Some(UserId(me)), r),
                (_, Some(a)) => p.grants(p.account(AccountId(a)), Some(UserId(me)), r),
                _ => false,
            })
            .collect::<Vec<bool>>()
    })
    .await
}

/// `Object#present?` for a JSON value.
fn present(v: &Value) -> bool {
    match v {
        Value::Null | Value::Bool(false) => false,
        Value::String(s) => !s.trim().is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        _ => true,
    }
}

/// The `rich_content` workflow's `usage_rights_required`, `can_upload_files`
/// and `can_create_pages` for the token's context.
async fn rich_content_state(
    call: &Call,
    site_admin: i64,
    me: i64,
    context: Option<&(String, i64)>,
) -> Result<(bool, bool, bool), Fallback> {
    use canvas_policy::files_facts::{FileContext, FilesScope, load_files};
    let Some((t, id)) = context else {
        return Ok((false, false, false));
    };
    let ctx = &call.ctx;
    let root = ctx.domain_root_account.id;
    let (usage_rights, can_create_pages) = if t == "User" {
        // a User has neither `usage_rights_required?` nor a wiki
        (false, false)
    } else {
        let asset = format!("{}_{id}", t.to_ascii_lowercase());
        let (_, _, u, c) = crate::page::rce::rich_content_context(ctx, root, site_admin, me, Some(&asset)).await?;
        (u, c)
    };
    let pool = ctx.app.db.default_pool();
    let fc = FileContext::parse(Some(t), Some(*id));
    let mut scope = FilesScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(site_admin), AccountId(root)],
        ..FilesScope::default()
    };
    match fc {
        FileContext::Course(c) => scope.courses.push(c),
        FileContext::Group(g) => scope.groups.push(g),
        FileContext::Account(a) => scope.accounts.push(a),
        FileContext::User(u) => scope.users.push(u),
        _ => {}
    }
    let facts = load_files(pool, &scope).await.map_err(api::raised::db_err)?;
    let flag_env = Env {
        pool,
        registry: &ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(root),
        local: ctx.app.test_mode,
    };
    let now = ctx.clock.now_naive();
    let can_upload = PolicyFlags::new(&ctx.app.flags)
        .settle(&flag_env, |flags| Policy::new(&facts, flags, now).file_context_grants(fc, Some(UserId(me)), "manage_files_add"))
        .await
        .map_err(api::raised::db_err)?;
    Ok((usage_rights, can_upload, can_create_pages))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_only_tokens_signed_like_the_layout() {
        use base64::Engine;
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;
        use hmac::{Hmac, Mac};
        use sha2::Sha512;

        let head = URL_SAFE_NO_PAD.encode(br#"{"typ":"JWT","alg":"HS512"}"#);
        let body = URL_SAFE_NO_PAD.encode(br#"{"parent_domain":"10.0.0.1:3000"}"#);
        let mut mac = Hmac::<Sha512>::new_from_slice(b"k").unwrap();
        mac.update(format!("{head}.{body}").as_bytes());
        let token = format!("{head}.{body}.{}", URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes()));
        let claims = super::super::lti::crypto::verify_jwt_hmac(&token, "k").unwrap();
        assert_eq!(parent_domain_from_claims(&claims).as_deref(), Some("10.0.0.1:3000"));
        assert!(super::super::lti::crypto::verify_jwt_hmac(&token, "other").is_err());
        assert!(super::super::lti::crypto::verify_jwt_hmac(&format!("{token}x"), "k").is_err());
        assert!(super::super::lti::crypto::verify_jwt_hmac("garbage", "k").is_err());
    }

    #[test]
    fn account_help_links_handles_nil_and_indifferent_access_yaml() {
        let none = account_help_links(None, false, false).unwrap();
        assert_eq!(none.len(), 1);
        assert_eq!(none[0]["id"], "search_the_canvas_guides");

        let nil_yaml = account_help_links(Some("---\n"), false, true).unwrap();
        assert_eq!(nil_yaml.len(), 3);
        assert_eq!(nil_yaml[0]["id"], "search_the_canvas_guides");

        let empty_new = account_help_links(
            Some("---\n:custom_help_links: []\n:new_custom_help_links: true\n"),
            false,
            true,
        )
        .unwrap();
        assert!(empty_new.is_empty());

        let saved = "\
---
:custom_help_links:
- !ruby/hash:ActiveSupport::HashWithIndifferentAccess
  text: FEATURED LINK
  subtext: FEATURED subtext
  url: https://featuredurl.example.com
  available_to:
  - user
  - student
  - teacher
  - admin
  - observer
  - unenrolled
  type: custom
  id: ''
  is_featured: true
  is_new: false
  feature_headline: ''
- !ruby/hash:ActiveSupport::HashWithIndifferentAccess
  available_to:
  - user
  - student
  - teacher
  - admin
  - observer
  - unenrolled
  type: default
  id: search_the_canvas_guides
  is_featured: false
:new_custom_help_links: true
";
        let links = account_help_links(Some(saved), false, false).unwrap();
        assert_eq!(links.len(), 2);
        assert_eq!(links[0]["text"], "FEATURED LINK");
        assert_eq!(links[0]["is_featured"], true);
        assert_eq!(links[1]["id"], "search_the_canvas_guides");
        assert_eq!(links[1]["text"], "Search the Canvas Guides");
        assert_eq!(links[1]["is_featured"], false);
        assert_eq!(links[1]["is_new"], false);
        assert_eq!(links[1]["no_new_window"], Value::Null);
    }
}
