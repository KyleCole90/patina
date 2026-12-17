//! The part of `routes::chrome` other areas use; the rest is in
//! rust/crates/web-auth/src/routes/chrome.rs.

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use canvas_core::yaml::Value as YamlVal;
use canvas_db::chrome_counts;
use canvas_policy::facts::Settings;
use serde_json::{Map, Value, json};
use crate::api;
use crate::api::{ApiError, Call, Fallback};
use crate::auth::Login;
use crate::{AppState, page, proxy};

/// `ApplicationController`'s `require_user` (a user and a pseudonym).
pub async fn require_user(call: &Call) -> Result<Result<&Login, ApiError>, Fallback> {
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

/// `User#roles(root_account)`.
pub async fn user_roles(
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

pub fn yaml_key(k: &YamlVal) -> Option<&str> {
    match k {
        YamlVal::Str(s) | YamlVal::Symbol(s) => Some(s.as_str()),
        _ => None,
    }
}

pub fn yaml_to_json(v: &YamlVal) -> Result<Value, Fallback> {
    // `as_json`, as checked against Rails in canvas-core's psych_diff
    crate::api::raised::yaml_json(v)
}

pub fn is_ruby_blank(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) | Some(Value::Bool(false)) => true,
        Some(Value::String(s)) => s.trim().is_empty(),
        Some(Value::Array(a)) => a.is_empty(),
        Some(Value::Object(o)) => o.is_empty(),
        _ => false,
    }
}

pub fn default_help_links(ada: bool, feedback: bool) -> Vec<Map<String, Value>> {
    default_help_links_in(crate::api::locale::current(), ada, feedback)
}

pub fn default_help_links_in(locale: &str, ada: bool, feedback: bool) -> Vec<Map<String, Value>> {
    let everyone = json!(["user", "student", "teacher", "admin", "observer", "unenrolled"]);
    let mk = |available_to: Value, text: &str, subtext: &str, url: &str, id: &str, featured: bool, headline: &str| {
        let mut m = Map::new();
        m.insert("available_to".into(), available_to);
        let (title, description) = match id {
            "instructor_question" => ("help_dialog.instructor_question", "help_dialog.instructor_question_sub"),
            "report_a_problem" => ("help_dialog.report_problem", "help_dialog.report_problem_sub"),
            "ada_chatbot" => ("help_dialog.ada_chatbot", "help_dialog.ada_chatbot_sub"),
            _ => ("help_dialog.search_the_canvas_guides", "help_dialog.canvas_help_sub"),
        };
        let text = crate::i18n::t(locale, title, text, &[]);
        let subtext = crate::i18n::t(locale, description, subtext, &[]);
        let (url, headline) = if id == "search_the_canvas_guides" {
            (crate::i18n::t(locale, "community.guides_home", url, &[]), crate::i18n::t_inferred(locale, headline, &[]))
        } else {
            (url.to_owned(), headline.to_owned())
        };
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
    all.sort_by_key(|link| link["is_featured"] != true);
    all
}

pub fn help_link_index_error(value: &YamlVal) -> Fallback {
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
pub fn no_method(method: &str, value: &Value) -> Fallback {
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

/// `Account#help_links` for an account's raw `settings` YAML.
pub fn account_help_links(
    raw_settings: Option<&str>,
    ada: bool,
    feedback: bool,
) -> Result<Vec<Map<String, Value>>, Fallback> {
    account_help_links_in(crate::api::locale::current(), raw_settings, ada, feedback)
}

pub fn account_help_links_in(
    locale: &str,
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
    let defaults = default_help_links_in(locale, ada, feedback);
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

/// Unmatched `GET /api/session` handled by Rails `ExceptionsApp` (404).
/// XHR and explicit JSON requests get the rescue JSON body; browser HTML
/// requests (including `fetch` with `Accept: */*`) get the 404 layout page.
pub async fn api_session_not_found(State(app): State<AppState>, req: Request) -> Response {
    routing_not_found(app, req).await
}

pub async fn routing_not_found_route(State(app): State<AppState>, req: Request) -> Response {
    no_route(app, req, false, false).await
}

/// `AbstractController::ActionNotFound` in a controller whose
/// `use_new_math_equation_handling?` is false (`eportfolio_entries#edit`).
pub async fn routing_not_found_legacy_math_route(State(app): State<AppState>, req: Request) -> Response {
    no_route(app, req, false, true).await
}

/// `AbstractController::ActionNotFound`: a route to an action its
/// controller lacks. The same page as [`routing_not_found_route`], but no
/// `js_env` runs first (no `SENTRY_BOOT_MESSAGE`).
pub async fn action_not_found_route(State(app): State<AppState>, req: Request) -> Response {
    no_route(app, req, true, false).await
}

pub async fn no_route(app: AppState, req: Request, action_missing: bool, legacy_math: bool) -> Response {
    let xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    if xhr || req.uri().path().ends_with(".txt")
        || req.headers().get(header::ACCEPT).is_some_and(|v| v.as_bytes().starts_with(b"text/plain"))
    {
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
pub async fn routing_not_found(app: AppState, req: Request) -> Response {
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

pub fn routing_error_json() -> Response {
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
pub async fn not_found_page(app: AppState, req: Request, sentry_boot: bool, legacy_math: bool) -> Response {
    page::serve(app, req, move |mut r| async move {
        // logged out: the same page in the logged-out layout
        // ExceptionsApp negotiates an unknown extension from Accept. The
        // original path's suffix must not suppress the HTML rescue's ENV.
        if sentry_boot {
            r.html_format = true;
        }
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
