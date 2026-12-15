//! `PageViewsController`'s pv5 query actions against the configured
//! PageViews service (`app/services/page_views`).
use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::UserId;
use serde_json::{Value, json};

use crate::AppState;
use crate::api::params::Param;
use crate::api::{self, ApiError, Call, Fallback};
use crate::canvas_http::{self, HttpError, HttpFullResponse};

/// `PageViews::Configuration.configured?` and its `uri`: config/pv5.yml's
/// section for the Rails env, read once.
pub(in crate::routes) fn config(test_mode: bool) -> &'static Option<Result<String, String>> {
    static CFG: std::sync::OnceLock<Option<Result<String, String>>> = std::sync::OnceLock::new();
    CFG.get_or_init(|| {
        let root = std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into());
        let text = std::fs::read_to_string(std::path::Path::new(&root).join("config/pv5.yml")).ok()?;
        let doc = yaml_rust2::YamlLoader::load_from_str(&text).ok()?.into_iter().next()?;
        let env = crate::dynamic_settings::rails_env(test_mode);
        let section = &doc[env.as_str()];
        // `present?`: a non-empty hash
        let yaml_rust2::Yaml::Hash(h) = section else { return None };
        if h.is_empty() {
            return None;
        }
        // `regions[region]` needs a region; Canvas has none here, so `uri`
        Some(match &section["uri"] {
            yaml_rust2::Yaml::String(s) if base_of(s).is_some() => Ok(s.clone()),
            yaml_rust2::Yaml::String(s) => Err(format!("Invalid URI in pv5 config: bad URI (is not URI?): {s:?}")),
            _ => Err("Invalid URI in pv5 config: bad URI (is not URI?): nil".into()),
        })
    })
}

/// `scheme://authority` of `uri`, for `URI#merge` with an absolute path.
fn base_of(uri: &str) -> Option<String> {
    let (scheme, rest) = uri.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next().filter(|a| !a.is_empty())?;
    matches!(scheme, "http" | "https").then(|| format!("{scheme}://{authority}"))
}

/// The prelude every pv5 action shares: `require_user`, then
/// `require_pv5_configured!`. `Ok(Err(base))` is the service base URL.
async fn prelude(call: &Call, lang: Option<&str>) -> Result<Result<String, Response>, Fallback> {
    // no `get_context` here: a report names no `@context`
    crate::after_write::note_no_context();
    if call.ctx.login.is_none() {
        return Ok(Err(call.error(ApiError::Unauthenticated)));
    }
    super::super::courses::english(call, lang).await?;
    match config(call.ctx.app.test_mode) {
        None => Ok(Err(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "error": "Page views history is not available in this environment." }),
        )))),
        Some(Err(message)) => Err(Fallback::raised("PageViews::Common::ConfigurationError", message.clone())),
        Some(Ok(uri)) => Ok(Ok(base_of(uri).unwrap_or_default())),
    }
}

fn error_json(call: &Call, status: StatusCode, message: impl Into<String>) -> Response {
    call.error(ApiError::Json(status, json!({ "error": message.into() })))
}

/// `ServiceBase#request_headers`: a services JWT for the requesting user.
async fn request_headers(call: &Call) -> Result<Vec<(&'static str, String)>, Fallback> {
    let me = call.ctx.login.as_ref().map(|l| l.user.id).unwrap_or_default();
    headers_for_user(call, me).await
}

pub(in crate::routes) async fn headers_for_user(call: &Call, me: i64) -> Result<Vec<(&'static str, String)>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let base = crate::session_sync::global_base(pool).await.map_err(api::raised::db_err)?;
    let uuid = canvas_db::users_rows::user_uuid(pool, me).await.map_err(api::raised::db_err)?;
    let now = call.ctx.clock.now().timestamp();
    let payload = json!({
        "sub": base + me,
        "user_uuid": uuid,
        "domain": super::super::modules::default_host(&call.ctx),
        "iss": "Canvas",
        "aud": ["Instructure"],
        "exp": now + 3600,
        "nbf": now - 30,
        "iat": now,
        "jti": crate::page::services_jwt::random_uuid_v4(),
    });
    let jwt = crate::page::services_jwt::sign_unencrypted(pool, call.ctx.app.test_mode, &payload).await?;
    let request_id = call.ctx.request_context.as_ref().map(|r| r.id()).unwrap_or_default();
    Ok(vec![("Authorization", format!("Bearer {jwt}")), ("X-Request-Context-Id", request_id)])
}

/// The Ruby exception `CanvasHttp.request` or `Net::HTTP` raises for `err`.
pub(in crate::routes) fn http_raised(err: &HttpError, url: &str) -> (&'static str, String) {
    let host = canvas_http::host(url).unwrap_or_default();
    let port = url
        .split_once("://")
        .and_then(|(_, r)| r.split(['/', '?', '#']).next())
        .and_then(|a| a.rsplit_once(':'))
        .and_then(|(_, p)| p.parse::<u16>().ok())
        .unwrap_or(if url.starts_with("https://") { 443 } else { 80 });
    match err {
        HttpError::Url => ("URI::InvalidURIError", format!("bad URI (is not URI?): {url:?}")),
        HttpError::Unresolvable => ("CanvasHttp::UnresolvableUriError", format!("{host} cannot be resolved to any address")),
        HttpError::Insecure => ("CanvasHttp::InsecureUriError", "CanvasHttp::InsecureUriError".into()),
        HttpError::CircuitOpen => ("CanvasHttp::CircuitBreakerError", "CanvasHttp::CircuitBreakerError".into()),
        HttpError::TooManyRedirects => ("CanvasHttp::TooManyRedirectsError", "CanvasHttp::TooManyRedirectsError".into()),
        HttpError::OpenTimeout => ("Net::OpenTimeout", format!("Failed to open TCP connection to {host}:{port} (execution expired)")),
        HttpError::ReadTimeout => ("Net::ReadTimeout", "Net::ReadTimeout with #<TCPSocket:(closed)>".into()),
        HttpError::Io(m) if m.contains("Connection refused") => (
            "Errno::ECONNREFUSED",
            format!("Failed to open TCP connection to {host}:{port} (Connection refused - connect(2) for \"{host}\" port {port})"),
        ),
        HttpError::Io(m) if m.contains("Connection reset") => ("Errno::ECONNRESET", "Connection reset by peer".into()),
        HttpError::Io(m) => ("SystemCallError", m.clone()),
    }
}

/// `ServiceBase#handle_generic_errors`: the exception a status raises.
fn generic_error(res: &HttpFullResponse) -> (&'static str, String) {
    match res.status {
        400 => {
            let body = String::from_utf8_lossy(&res.body).into_owned();
            let messages: Vec<String> = serde_json::from_str::<Value>(&body)
                .ok()
                .map(|v| match &v["errors"] {
                    Value::Array(a) => a.iter().filter(|e| !e.is_null()).map(ruby_to_s).collect(),
                    Value::Null => vec![],
                    other => vec![ruby_to_s(other)],
                })
                .unwrap_or_default();
            let detail = if messages.is_empty() { body } else { messages.join(", ") };
            ("PageViews::Common::InvalidRequestError", format!("Invalid request: {detail}"))
        }
        403 => ("PageViews::Common::AccessDeniedError", "Access denied to the requested resource".into()),
        404 => ("PageViews::Common::NotFoundError", "Resource not found".into()),
        429 => ("PageViews::Common::TooManyRequestsError", "Rate limit exceeded".into()),
        204 => ("PageViews::Common::NoContentError", "Empty result, no content available".into()),
        500 => ("PageViews::Common::InternalServerError", "Internal server error".into()),
        503 => ("PageViews::Common::ServiceUnavailable", "Service temporarily unavailable".into()),
        other => ("RuntimeError", format!("Unexpected response: {other}")),
    }
}

/// `Array#join`'s `to_s` of a JSON value.
fn ruby_to_s(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// `uuid?(params[:query_id])` (`\Z` allows one trailing newline).
fn valid_query_id(id: &str) -> bool {
    let id = id.strip_suffix('\n').unwrap_or(id);
    let parts: Vec<&str> = id.split('-').collect();
    parts.len() == 5
        && parts.iter().zip([8, 4, 4, 4, 12]).all(|(p, n)| p.len() == n && p.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

/// `params.require(key)`: blank values are missing, `false` is not.
fn required<'a>(call: &'a Call, key: &str) -> Option<&'a Param> {
    call.params.value(key).filter(|p| match p {
        Param::Null => false,
        Param::Str(s) => !s.trim().is_empty(),
        Param::List(l) => !l.is_empty(),
        Param::Hash(h) => !h.is_empty(),
        _ => true,
    })
}

fn param_missing(call: &Call, key: &str) -> Response {
    error_json(call, StatusCode::BAD_REQUEST, format!("Parameter {key} is missing."))
}

/// `parse_date_only`: `Ok(Err(message))` is the `ArgumentError`.
fn parse_date_only(p: &Param) -> Result<Result<chrono::NaiveDate, &'static str>, Fallback> {
    let Param::Str(s) = p else {
        let e = crate::after_write::RubyError::no_method_on("match?", p);
        return Err(Fallback::raised(e.class, e.message));
    };
    let b = s.as_bytes();
    let shaped = b.len() == 10
        && b.iter().enumerate().all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() });
    if !shaped {
        return Ok(Err("Date must be in YYYY-MM-DD format"));
    }
    Ok(chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| "invalid date"))
}

/// `user.root_account_ids` as cached account uuids.
async fn root_account_uuids(call: &Call, user_id: i64) -> Result<Vec<String>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    canvas_db::page_views::user_root_account_uuids(pool, user_id).await.map_err(api::raised::db_err)
}

fn format_ok(p: &Param) -> bool {
    matches!(p.text(), Some("csv" | "jsonl"))
}

/// `CanvasHttp.post(..., content_type: "application/json")`, then the
/// query id from a 201's `Location`. `Ok(Err(..))` is the raised error.
async fn post_query(call: &Call, url: &str, body: &Value) -> Result<Result<String, (&'static str, String)>, Fallback> {
    let mut headers = request_headers(call).await?;
    headers.push(("Content-Type", "application/json".into()));
    let pairs: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let res = match canvas_http::request_checked("POST", url, &pairs, body.to_string().as_bytes(), call.ctx.app.test_mode).await {
        Ok(r) => r,
        Err(e) => return Ok(Err(http_raised(&e, url))),
    };
    if res.status != 201 {
        return Ok(Err(generic_error(&res)));
    }
    match res.header("location") {
        Some(loc) => Ok(Ok(loc.rsplit('/').next().unwrap_or("").to_string())),
        None => Ok(Err(("NoMethodError", "undefined method 'split' for nil".into()))),
    }
}

/// `start_date`/`end_date`/format checks shared by both request structs.
enum Bad {
    Argument(&'static str),
}

fn check_range(start: chrono::NaiveDate, end: chrono::NaiveDate) -> Option<Bad> {
    use chrono::Datelike;
    if start > end {
        return Some(Bad::Argument("Start date must be before or equal to end date"));
    }
    if start.day() != 1 || end.day() != 1 {
        return Some(Bad::Argument("Only full-month intervals are supported"));
    }
    None
}

fn escape_segment(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'!' | b'$' | b'&' | b'\'' | b'(' | b')'
            | b'*' | b'+' | b',' | b';' | b'=' | b':' | b'@' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// `api_find(User, raw)` then `authorized_action(user, @current_user, :view_statistics)`.
async fn find_viewable_user(call: &Call, raw: &str) -> Result<Result<i64, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id).unwrap_or_default();
    let Some(uid) = crate::api::find::user_id(pool, call.ctx.domain_root_account.id, Some(me), raw).await? else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    if canvas_db::users_rows::find_user(pool, uid).await.map_err(api::raised::db_err)?.is_none() {
        return Ok(Err(call.error(ApiError::NotFound)));
    }
    let scope = GroupScope { users: vec![UserId(me), UserId(uid)], ..GroupScope::default() };
    let mut perm = crate::routes::users::Perm::load(call, &scope).await?;
    let allowed = perm.ask(|p| p.grants(&p.facts.users[&UserId(uid)], Some(UserId(me)), "view_statistics")).await?;
    if !allowed {
        return Ok(Err(call.error(ApiError::Unauthorized)));
    }
    Ok(Ok(uid))
}

async fn global_user_id(call: &Call, uid: i64) -> Result<i64, Fallback> {
    let base = crate::session_sync::global_base(call.ctx.app.db.default_pool()).await.map_err(api::raised::db_err)?;
    Ok(base + uid)
}

pub(super) async fn query(State(app): State<AppState>, Path(user_id): Path<String>, req: Request) -> Response {
    let lang = super::super::courses::accept_language(&req);
    api::serve(app, req, move |call| async move {
        let base = match prelude(&call, lang.as_deref()).await? {
            Ok(b) => b,
            Err(res) => return Ok(res),
        };
        crate::throttle::increment_request_cost(150.0);
        let (Some(start), Some(end), Some(format)) =
            (required(&call, "start_date"), required(&call, "end_date"), required(&call, "results_format"))
        else {
            let missing = ["start_date", "end_date", "results_format"].into_iter().find(|k| required(&call, k).is_none());
            return Ok(param_missing(&call, missing.unwrap_or("start_date")));
        };
        let uid = match find_viewable_user(&call, &user_id).await? {
            Ok(u) => u,
            Err(res) => return Ok(res),
        };
        // every ArgumentError renders the same message here
        let malformed = || error_json(&call, StatusCode::BAD_REQUEST, "Page Views received an invalid or malformed request.");
        let Ok(start) = parse_date_only(start)? else { return Ok(malformed()) };
        let Ok(end) = parse_date_only(end)? else { return Ok(malformed()) };
        let uuids = root_account_uuids(&call, uid).await?;
        if check_range(start, end).is_some() || uuids.is_empty() || !format_ok(format) {
            return Ok(malformed());
        }
        let body = json!({
            "start_date": start.to_string(),
            "end_date": end.to_string(),
            "user_id": global_user_id(&call, uid).await?,
            "root_account_uuids": uuids,
            "format": format_json(format),
        });
        let query_id = match post_query(&call, &format!("{base}/api/v5/pageviews/query"), &body).await? {
            Ok(id) => id,
            Err(("PageViews::Common::TooManyRequestsError", _)) => {
                return Ok(error_json(&call, StatusCode::TOO_MANY_REQUESTS, "Page Views rate limit exceeded. Please wait and try again."));
            }
            Err(("PageViews::Common::ServiceUnavailable", _)) => {
                return Ok(error_json(&call, StatusCode::SERVICE_UNAVAILABLE, "Query queue is at capacity. Please wait and try again."));
            }
            // the service already took the POST: answer here, never rerun
            Err((class, message)) => return Err(Fallback::after_write(crate::after_write::RubyError { class, message })),
        };
        let poll_url = format!("/api/v1/users/{}/page_views/query/{}", escape_segment(&user_id), escape_segment(&query_id));
        Ok(call.error(ApiError::Json(StatusCode::CREATED, json!({ "poll_url": poll_url }))))
    })
    .await
}

/// `results_format` as `to_json` writes it.
fn format_json(p: &Param) -> Value {
    match p {
        Param::Str(s) => json!(s),
        other => other.text().map(|t| json!(t)).unwrap_or(Value::Null),
    }
}

pub(super) async fn batch_query(State(app): State<AppState>, req: Request) -> Response {
    let lang = super::super::courses::accept_language(&req);
    api::serve(app, req, move |call| async move {
        let base = match prelude(&call, lang.as_deref()).await? {
            Ok(b) => b,
            Err(res) => return Ok(res),
        };
        crate::throttle::increment_request_cost(150.0);
        let keys = ["user_ids", "start_date", "end_date", "results_format"];
        if let Some(missing) = keys.into_iter().find(|k| required(&call, k).is_none()) {
            return Ok(param_missing(&call, missing));
        }
        let (ids, start, end, format) = (
            required(&call, "user_ids").unwrap(),
            required(&call, "start_date").unwrap(),
            required(&call, "end_date").unwrap(),
            required(&call, "results_format").unwrap(),
        );
        let len = match ids {
            Param::List(l) => l.len(),
            Param::Str(s) => s.chars().count(),
            other => {
                let e = crate::after_write::RubyError::no_method_on("length", other);
                return Err(Fallback::raised(e.class, e.message));
            }
        };
        if len > 10 {
            return Ok(error_json(&call, StatusCode::BAD_REQUEST, format!("Too many user IDs. Maximum: 10, provided: {len}")));
        }
        let Param::List(ids) = ids else {
            let e = crate::after_write::RubyError::no_method_on("detect", ids);
            return Err(Fallback::raised(e.class, e.message));
        };
        if let Some(dup) = ids.iter().find(|id| ids.iter().filter(|o| o == id).count() > 1) {
            let shown = dup.text().map(str::to_string).unwrap_or_default();
            return Ok(error_json(&call, StatusCode::BAD_REQUEST, format!("Duplicate user ID found: {shown}")));
        }
        let mut users = Vec::new();
        for id in ids {
            let Some(raw) = id.text() else {
                return Ok(call.error(ApiError::NotFound));
            };
            match find_viewable_user(&call, raw).await? {
                Ok(u) => users.push(u),
                Err(res) => return Ok(res),
            }
        }
        let bad = |m: &str| Ok(error_json(&call, StatusCode::BAD_REQUEST, m));
        let start = match parse_date_only(start)? {
            Ok(d) => d,
            Err(m) => return bad(m),
        };
        let end = match parse_date_only(end)? {
            Ok(d) => d,
            Err(m) => return bad(m),
        };
        let mut uuids: Vec<String> = Vec::new();
        let mut global_ids = Vec::new();
        for &u in &users {
            for uuid in root_account_uuids(&call, u).await? {
                if !uuids.contains(&uuid) {
                    uuids.push(uuid);
                }
            }
            global_ids.push(global_user_id(&call, u).await?);
        }
        if !format_ok(format) {
            return bad("Format must be one of csv, jsonl");
        }
        if let Some(Bad::Argument(m)) = check_range(start, end) {
            return bad(m);
        }
        if uuids.is_empty() {
            return bad("Root account UUIDs cannot be empty");
        }
        let body = json!({
            "start_date": start.to_string(),
            "end_date": end.to_string(),
            "user_ids": global_ids,
            "root_account_uuids": uuids,
            "format": format_json(format),
        });
        let query_id = match post_query(&call, &format!("{base}/api/v5/pageviews/batch-query"), &body).await? {
            Ok(id) => id,
            Err(("PageViews::Common::TooManyRequestsError", _)) => {
                return Ok(error_json(&call, StatusCode::TOO_MANY_REQUESTS, "Page Views rate limit exceeded. Please wait and try again."));
            }
            Err(("PageViews::Common::ServiceUnavailable", _)) => {
                return Ok(error_json(&call, StatusCode::SERVICE_UNAVAILABLE, "Query queue is at capacity. Please wait and try again."));
            }
            Err(("PageViews::Common::InvalidRequestError", m)) => return bad(&m),
            // the service already took the POST: answer here, never rerun
            Err((class, message)) => return Err(Fallback::after_write(crate::after_write::RubyError { class, message })),
        };
        let poll_url = format!("/api/v1/users/page_views/query/{}", escape_segment(&query_id));
        Ok(call.error(ApiError::Json(StatusCode::CREATED, json!({ "poll_url": poll_url }))))
    })
    .await
}

/// `poll_query` (`user_id` given) and `poll_batch_query`.
async fn poll(call: Call, lang: Option<String>, user_id: Option<String>, query_id: String) -> Result<Response, Fallback> {
    let base = match prelude(&call, lang.as_deref()).await? {
        Ok(b) => b,
        Err(res) => return Ok(res),
    };
    crate::throttle::increment_request_cost(5.0);
    if !valid_query_id(&query_id) {
        return Ok(error_json(&call, StatusCode::BAD_REQUEST, "Invalid query ID"));
    }
    let kind = if user_id.is_some() { "query" } else { "batch-query" };
    let url = format!("{base}/api/v5/pageviews/{kind}/{query_id}");
    let headers = request_headers(&call).await?;
    let pairs: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let res = match canvas_http::request_checked("GET", &url, &pairs, &[], call.ctx.app.test_mode).await {
        Ok(r) => r,
        Err(e) => {
            let (class, message) = http_raised(&e, &url);
            return Err(Fallback::raised(class, message));
        }
    };
    if !matches!(res.status, 200 | 202) {
        return match generic_error(&res) {
            ("PageViews::Common::NotFoundError", _) => Ok(error_json(&call, StatusCode::NOT_FOUND, "The query was not found.")),
            ("PageViews::Common::InvalidRequestError", m) => Ok(error_json(&call, StatusCode::BAD_REQUEST, m)),
            (class, message) => Err(Fallback::raised(class, message)),
        };
    }
    let Ok(body) = serde_json::from_slice::<Value>(&res.body) else {
        return Err(Fallback::raised("JSON::ParserError", "unexpected token".into()));
    };
    let lower = |v: &Value| match v {
        Value::Null => String::new(),
        other => ruby_to_s(other).to_lowercase(),
    };
    let status = lower(&body["status"]);
    let results_url = (status == "finished").then(|| match &user_id {
        Some(u) => format!("/api/v1/users/{}/page_views/query/{}/results", escape_segment(u), escape_segment(&query_id)),
        None => format!("/api/v1/users/page_views/query/{}/results", escape_segment(&query_id)),
    });
    let mut out = serde_json::Map::new();
    out.insert("query_id".into(), json!(query_id));
    out.insert("status".into(), json!(status));
    out.insert("format".into(), json!(lower(&body["format"])));
    out.insert("results_url".into(), json!(results_url));
    out.insert("error_code".into(), body.get("errorCode").cloned().unwrap_or(Value::Null));
    if user_id.is_none() && !matches!(body.get("warnings"), None | Some(Value::Null | Value::Bool(false))) {
        out.insert("warnings".into(), body["warnings"].clone());
    }
    Ok(call.json(Value::Object(out)))
}

pub(super) async fn poll_query(State(app): State<AppState>, Path((user_id, query_id)): Path<(String, String)>, req: Request) -> Response {
    let lang = super::super::courses::accept_language(&req);
    api::serve(app, req, move |call| poll(call, lang, Some(user_id), query_id)).await
}

pub(super) async fn poll_batch_query(State(app): State<AppState>, Path(query_id): Path<String>, req: Request) -> Response {
    let lang = super::super::courses::accept_language(&req);
    api::serve(app, req, move |call| poll(call, lang, None, query_id)).await
}

/// `query_results` and `batch_query_results`: the service's file, sent with
/// `send_data`.
async fn results(call: Call, lang: Option<String>, single: bool, query_id: String) -> Result<Response, Fallback> {
    let base = match prelude(&call, lang.as_deref()).await? {
        Ok(b) => b,
        Err(res) => return Ok(res),
    };
    crate::throttle::increment_request_cost(50.0);
    let unexpected = || error_json(&call, StatusCode::INTERNAL_SERVER_ERROR, "An unexpected error occurred.");
    // the `ArgumentError`: only the batch action rescues it as a 400
    if !valid_query_id(&query_id) {
        return Ok(if single { unexpected() } else { error_json(&call, StatusCode::BAD_REQUEST, "Invalid query ID") });
    }
    let kind = if single { "query" } else { "batch-query" };
    let url = format!("{base}/api/v5/pageviews/{kind}/{query_id}/results");
    let headers = request_headers(&call).await?;
    let pairs: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
    // `get_with_clean_redirect`: Net::HTTP directly, then a redirect's
    // `Location` through CanvasHttp.get without the credentials
    let mut res = match canvas_http::get_with_headers(&url, &pairs).await {
        Ok(r) => r,
        Err(_) => return Ok(unexpected()),
    };
    if (300..400).contains(&res.status) {
        let Some(loc) = res.header("location").map(str::to_string) else { return Ok(unexpected()) };
        res = match canvas_http::request_checked("GET", &loc, &[], &[], call.ctx.app.test_mode).await {
            Ok(r) => r,
            Err(_) => return Ok(unexpected()),
        };
    }
    // `Net::HTTP` inflates a gzip/deflate body as it reads it and drops
    // the header, so `response_compressed?` only sees a `.gz` filename
    if let Some(i) = res.headers.iter().position(|(k, v)| {
        !res.body.is_empty() && k.eq_ignore_ascii_case("content-encoding") && matches!(v.to_ascii_lowercase().as_str(), "gzip" | "x-gzip" | "deflate")
    }) {
        res.headers.remove(i);
        res.body = match canvas_core::inflate::net_http(&res.body) {
            Ok(b) => b,
            Err(_) => return Ok(unexpected()),
        };
    }
    if res.status != 200 {
        return Ok(match generic_error(&res).0 {
            "PageViews::Common::NotFoundError" => {
                error_json(&call, StatusCode::NOT_FOUND, "The result for query was not found.")
            }
            "PageViews::Common::NoContentError" => StatusCode::NO_CONTENT.into_response(),
            _ => unexpected(),
        });
    }
    // `determine_result_format`
    let Some(content_type) = res.header("content-type") else { return Ok(unexpected()) };
    let ct = content_type.split(';').next().unwrap_or("").trim().to_string();
    if !matches!(ct.as_str(), "application/jsonl" | "text/csv") {
        return Ok(error_json(&call, StatusCode::BAD_REQUEST, format!("Result format is invalid: {ct}")));
    }
    // `determine_filename`: `/filename="?([^";]+)"?/`
    let raw_name = res.header("content-disposition").and_then(|cd| {
        let rest = &cd[cd.find("filename=")? + "filename=".len()..];
        let rest = rest.strip_prefix('"').unwrap_or(rest);
        let name: String = rest.chars().take_while(|c| *c != '"' && *c != ';').collect();
        (!name.is_empty()).then_some(name)
    });
    let Some(raw_name) = raw_name else {
        return Ok(error_json(
            &call,
            StatusCode::BAD_REQUEST,
            "Unable to determine filename from Content-Disposition header",
        ));
    };
    let compressed = single && (res.header("content-encoding") == Some("gzip") || raw_name.ends_with(".gz"));
    let filename = if single { raw_name.strip_suffix(".gz").unwrap_or(&raw_name).to_string() } else { raw_name };
    let escaped = filename.replace('"', "\\\"");
    let mut encoded = String::new();
    for b in filename.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => encoded.push(b as char),
            _ => encoded.push_str(&format!("%{b:02X}")),
        }
    }
    let mut out = (StatusCode::OK, res.body).into_response();
    let h = out.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_str(&ct).unwrap_or(HeaderValue::from_static("text/csv")));
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{escaped}\"; filename*=UTF-8''{encoded}")) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    h.insert("content-transfer-encoding", HeaderValue::from_static("binary"));
    if compressed {
        h.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    Ok(out)
}

pub(super) async fn query_results(
    State(app): State<AppState>,
    Path((_user_id, query_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = super::super::courses::accept_language(&req);
    api::serve(app, req, move |call| results(call, lang, true, query_id)).await
}

pub(super) async fn batch_query_results(State(app): State<AppState>, Path(query_id): Path<String>, req: Request) -> Response {
    let lang = super::super::courses::accept_language(&req);
    api::serve(app, req, move |call| results(call, lang, false, query_id)).await
}
