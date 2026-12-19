//! Live events subscriptions: `Lti::DataServicesController` (LTI Advantage,
//! for an active root account by id or `lti_context_id`, with no tool
//! check) and `Lti::SubscriptionsApiController` (LTI 2 webhooks, for the
//! token's tool proxy). After each one's checks, `verify_service_configured`,
//! then `Services::LiveEventsSubscriptionService` asks the subscription
//! service and the answer is rendered as it came.

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use canvas_db::lti_rows as db;
use serde_json::{Value, json};

use super::advantage::{self, AuthedKey, all_of};
use super::ags_line_items::cache_headers;
use super::ims_services::{ServiceCall, serve_lti_service};
use crate::AppState;
use crate::api::{ApiError, Fallback, Param};

const PREFIX: &str = "https://canvas.instructure.com/lti/data_services/scope/";
const MIME: &str = "application/vnd.canvas.dataservices+json; charset=utf-8";
const JSON: &str = "application/json; charset=utf-8";
const GRANT_ALL: &str = "vnd.instructure.webhooks.root_account.all";

pub async fn index(State(app): State<AppState>, Path(account_id): Path<String>, req: Request) -> Response {
    serve(app, req, account_id, None, "list").await
}

pub async fn create(State(app): State<AppState>, Path(account_id): Path<String>, req: Request) -> Response {
    serve(app, req, account_id, None, "create").await
}

pub async fn show(State(app): State<AppState>, Path((account_id, id)): Path<(String, String)>, req: Request) -> Response {
    serve(app, req, account_id, Some(id), "show").await
}

pub async fn update(State(app): State<AppState>, Path((account_id, id)): Path<(String, String)>, req: Request) -> Response {
    serve(app, req, account_id, Some(id), "update").await
}

pub async fn destroy(State(app): State<AppState>, Path((account_id, id)): Path<(String, String)>, req: Request) -> Response {
    serve(app, req, account_id, Some(id), "destroy").await
}

async fn serve(app: AppState, req: Request, account_id: String, id: Option<String>, scope: &'static str) -> Response {
    let parts = super::ims_services::parts_snapshot(&req);
    cache_headers(serve_lti_service(app, req, move |call| async move { action(&call, &parts, &account_id, id, scope).await }).await)
}

async fn action(call: &ServiceCall, parts: &Parts, raw_id: &str, id: Option<String>, scope: &str) -> Result<Response, Fallback> {
    let pool = &call.pool;
    let wanted = format!("{PREFIX}{scope}");
    let key = match advantage::authenticate(call, all_of(&[wanted.as_str()])).await? {
        Ok(k) => k,
        Err(res) => return Ok(res),
    };
    // `api_find_all(Account.root_accounts.active, [id]).first || ...find_by(lti_context_id:)`
    let by_id = match raw_id {
        "self" => call.domain_root_account_id,
        "default" | "site_admin" => canvas_db::accounts::special(pool, raw_id).await?.map(|a| a.id),
        _ => crate::api::find::mapped_id(
            pool, call.domain_root_account_id.unwrap_or_default(), canvas_db::api_find::SisTable::Accounts, raw_id,
        ).await?,
    };
    let by_id = match by_id {
        Some(id) => db::find_account(pool, id).await?,
        None => None,
    };
    let account = match by_id.filter(|a| a.is_root() && a.workflow_state != "deleted") {
        Some(a) => Some(a),
        None => match canvas_db::lti_ags::context_by_lti_context_id(pool, "accounts", raw_id).await? {
            Some(id) => db::find_account(pool, id).await?.filter(|a| a.is_root() && a.workflow_state != "deleted"),
            None => None,
        },
    };
    let Some(account) = account else {
        return Ok(advantage::render_error(StatusCode::UNAUTHORIZED, "unauthorized", "Invalid Developer Key"));
    };
    if !advantage::usable_in(call, &key.key, account.id, account.id).await? {
        return Ok(advantage::render_error(StatusCode::UNAUTHORIZED, "unauthorized", "Invalid Developer Key"));
    }
    crate::after_write::note_context("Account", account.id);
    let Some(host) = service_host(call).await else { return Ok(not_configured(call)) };
    let shard = call.default_shard().await?;
    let uuid = canvas_db::accounts::uuid(pool, account.id).await?.unwrap_or_default();
    let dk = key.dk_global.to_string();
    let jwt = json!({ "sub": format!("{dk}:{uuid}"), "DeveloperKey": dk, "RootAccountId": canvas_db::shards::global_id(shard, account.id), "RootAccountUUID": uuid });
    let id = id.unwrap_or_default();
    let res = match scope {
        "list" => send(call, &host, "GET", "/api/root_account_subscriptions?limit_deleted=90&exclude_services=true", &jwt, None, None).await?,
        "show" => send(call, &host, "GET", &format!("/api/subscriptions/{id}"), &jwt, None, None).await?,
        "destroy" => send(call, &host, "DELETE", &format!("/api/subscriptions/{id}"), &jwt, None, None).await?,
        "create" => {
            let mut sub = match subscription(call, "Symbol")? {
                Ok(s) => s,
                Err(res) => return Ok(res),
            };
            match retrieve_context(call, &sub).await? {
                Ok(Some(_)) => {}
                Ok(None) | Err(ContextError::NotFound(_)) => return Ok(context_not_found(call)),
                Err(ContextError::InvalidType) => return Ok(invalid_context_type(call)),
            }
            // `add_owner` merges into the indifferent hash: its keys replace
            // write-safety: its only write is the ErrorReport of the 422 it answers
            if let Some(res) = add_owner(call, parts, &key, account.id, &mut sub, ("OwnerId", "OwnerType"), true).await? {
                return Ok(res);
            }
            send(call, &host, "POST", "/api/subscriptions", &jwt, Some(&sub), None).await?
        }
        _ => {
            let sub = match subscription(call, "Symbol")? {
                Ok(s) => s,
                Err(res) => return Ok(res),
            };
            if get(&sub, "ContextType").is_some_and(truthy) {
                match retrieve_context(call, &sub).await? {
                    Ok(Some(_)) => {}
                    Ok(None) | Err(ContextError::NotFound(_)) => return Ok(context_not_found(call)),
                    Err(ContextError::InvalidType) => return Ok(invalid_context_type(call)),
                }
            }
            // `{ Id: params[:id] }.merge(sub.to_unsafe_h)` is a plain hash:
            // its symbol keys sit beside the subscription's string keys, and
            // the service reads `subscription["Id"]`, the subscription's own
            let path_id = get(&sub, "Id").map(ruby_to_s).unwrap_or_default();
            let mut updates = vec![("Id".to_string(), Value::String(id))];
            updates.extend(sub);
            // write-safety: its only write is the ErrorReport of the 422 it answers
            if let Some(res) = add_owner(call, parts, &key, account.id, &mut updates, ("UpdatedBy", "UpdatedByType"), false).await? {
                return Ok(res);
            }
            send(call, &host, "PUT", &format!("/api/subscriptions/{path_id}"), &jwt, Some(&updates), None).await?
        }
    };
    forward(res, MIME, false)
}

/// `Lti::SubscriptionsApiController`, after `authorized_lti2_tool`.
pub(super) async fn lti2(
    call: &ServiceCall, tool_proxy: Option<&db::ToolProxyRow>, id: Option<&str>, start_key: Option<&str>,
) -> super::Outcome {
    let Some(host) = service_host(call).await else { return Ok(not_configured(call)) };
    let nil = |method: &str| Fallback::raised("NoMethodError", format!("undefined method '{method}' for nil"));
    let res = match (call.method.as_str(), id) {
        ("POST", _) => {
            let sub = match subscription(call, "to_unsafe_h")? {
                Ok(s) => s,
                Err(res) => return Ok(res),
            };
            if let Some(res) = validate_request(call, tool_proxy.ok_or_else(|| nil("enabled_capabilities"))?, &sub).await? {
                return Ok(res);
            }
            let jwt = tool_proxy_jwt(call, tool_proxy.ok_or_else(|| nil("guid"))?).await?;
            send(call, &host, "POST", "/api/subscriptions", &jwt, Some(&sub), None).await?
        }
        ("PUT", Some(id)) => {
            // `subscription["Id"] = params.require(:id)` on the parameters
            let mut sub = match subscription(call, "[]=")? {
                Ok(s) => s,
                Err(res) => return Ok(res),
            };
            set(&mut sub, "Id", Value::String(id.to_string()));
            if let Some(res) = validate_request(call, tool_proxy.ok_or_else(|| nil("enabled_capabilities"))?, &sub).await? {
                return Ok(res);
            }
            let jwt = tool_proxy_jwt(call, tool_proxy.ok_or_else(|| nil("guid"))?).await?;
            send(call, &host, "PUT", &format!("/api/subscriptions/{id}"), &jwt, Some(&sub), None).await?
        }
        (method, Some(id)) => {
            let jwt = tool_proxy_jwt(call, tool_proxy.ok_or_else(|| nil("guid"))?).await?;
            let method = if method == "DELETE" { "DELETE" } else { "GET" };
            send(call, &host, method, &format!("/api/subscriptions/{id}"), &jwt, None, None).await?
        }
        (_, None) => {
            let jwt = tool_proxy_jwt(call, tool_proxy.ok_or_else(|| nil("guid"))?).await?;
            send(call, &host, "GET", "/api/root_account_subscriptions", &jwt, None, start_key).await?
        }
    };
    forward(res, JSON, id.is_none() && call.method == "GET")
}

/// `Services::LiveEventsSubscriptionService.available?`: its `app-host`.
async fn service_host(call: &ServiceCall) -> Option<String> {
    crate::dynamic_settings::find(Some("live-events-subscription-service"))
        .get_failsafe(Some(&call.pool), call.app.test_mode, "app-host")
        .await
        .filter(|h| !h.trim().is_empty())
}

fn not_configured(call: &ServiceCall) -> Response {
    call.json(StatusCode::INTERNAL_SERVER_ERROR, json!({ "error": "Subscription service not configured" }))
}

fn invalid_context_type(call: &ServiceCall) -> Response {
    call.json(StatusCode::BAD_REQUEST, json!({ "error": "Invalid context type for subscription" }))
}

fn context_not_found(call: &ServiceCall) -> Response {
    call.json(StatusCode::BAD_REQUEST, json!({ "error": "Invalid context for subscription - context not found." }))
}

type Entries = Vec<(String, Value)>;

/// `params.require(:subscription)` as a hash's entries. Anything else is
/// the error of the first hash method the action calls on it (`method`).
fn subscription(call: &ServiceCall, method: &str) -> Result<Result<Entries, Response>, Fallback> {
    match call.params.require("subscription") {
        Err(e) => Ok(Err(call.error(e))),
        Ok(Param::Hash(h)) => Ok(Ok(h.iter().map(|(k, v)| (k.clone(), v.to_json())).collect())),
        Ok(other) => {
            let on = match other {
                Param::Str(_) => "an instance of String",
                Param::List(_) => "an instance of Array",
                Param::Num(n) if n.contains(['.', 'e', 'E']) => "an instance of Float",
                Param::Num(_) => "an instance of Integer",
                Param::Bool(true) => "true",
                _ => "false",
            };
            Err(match (method, other) {
                // `"..."[:ContextType]`, `[...][:ContextType]`
                ("Symbol", Param::Str(_) | Param::List(_) | Param::Num(_)) => {
                    Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into())
                }
                ("[]=", Param::Str(_)) => Fallback::raised("IndexError", "string not matched".into()),
                ("[]=", Param::List(_)) => Fallback::raised("TypeError", "no implicit conversion of String into Integer".into()),
                ("Symbol", _) => Fallback::raised("NoMethodError", format!("undefined method '[]' for {on}")),
                (m, _) => Fallback::raised("NoMethodError", format!("undefined method '{m}' for {on}")),
            })
        }
    }
}

/// The last value under `key` (`hash[key]`).
fn get<'a>(entries: &'a Entries, key: &str) -> Option<&'a Value> {
    entries.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// `hash.merge(key => value)` for a hash whose keys match the new one's.
fn set(entries: &mut Entries, key: &str, value: Value) {
    match entries.iter_mut().find(|(k, _)| k == key) {
        Some((_, v)) => *v = value,
        None => entries.push((key.to_string(), value)),
    }
}

fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Null | Value::Bool(false))
}

fn ruby_to_s(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// `Hash#to_json`, keeping a symbol key beside a string key of the same name.
fn ruby_json(entries: &Entries) -> String {
    let body = entries
        .iter()
        .map(|(k, v)| format!("{}:{}", Value::String(k.clone()), v))
        .collect::<Vec<_>>()
        .join(",");
    crate::api::json::escape_html_entities(&format!("{{{body}}}"))
}

enum ContextError {
    InvalidType,
    /// `model.find`'s `RecordNotFound` message
    NotFound(String),
}

/// `SubscriptionsValidator.retrieve_context`: a root account by uuid (`nil`
/// when none has it) or an assignment by id, as (type, id, course or account).
async fn retrieve_context(call: &ServiceCall, sub: &Entries) -> Result<Result<Option<(&'static str, i64)>, ContextError>, Fallback> {
    let context_id = get(sub, "ContextId");
    match get(sub, "ContextType").and_then(Value::as_str) {
        Some("root_account") => {
            let uuid = context_id.filter(|v| !v.is_null()).map(ruby_to_s);
            let found = match uuid {
                Some(uuid) => db::account_id_by_uuid(&call.pool, &uuid).await?,
                None => None,
            };
            Ok(Ok(found.map(|id| ("Account", id))))
        }
        Some("assignment") => {
            let id = match context_id.map(ruby_to_s) {
                Some(raw) => crate::api::find::find_id(&raw).ok().flatten(),
                None => None,
            };
            let course = match id {
                Some(id) => db::assignment_course_id(&call.pool, id).await?,
                None => None,
            };
            let not_found = || match context_id.filter(|v| !v.is_null()) {
                Some(v) => format!("Couldn't find Assignment with 'id'={}", super::schema::ruby_inspect(v)),
                None => "Couldn't find Assignment without an ID".to_string(),
            };
            Ok(course.map(|c| Some(("Course", c))).ok_or_else(|| ContextError::NotFound(not_found())))
        }
        _ => Ok(Err(ContextError::InvalidType)),
    }
}

/// `add_owner` / `add_updater`: a person named by the subscription (who
/// must hold `manage_data_services` on the root account), else the key's
/// tool in the account, else the key itself. `replace` when the hash is
/// indifferent (its keys are strings, as the new ones become).
async fn add_owner(
    call: &ServiceCall, parts: &Parts, key: &AuthedKey, account: i64, sub: &mut Entries, (id_key, type_key): (&str, &str), replace: bool,
) -> Result<Option<Response>, Fallback> {
    let put = |sub: &mut Entries, k: &str, v: Value| {
        if replace { set(sub, k, v) } else { sub.push((k.to_string(), v)) }
    };
    if let Some(user) = get(sub, id_key).filter(|v| truthy(v)) {
        let found = match crate::api::find::find_id(&ruby_to_s(user)).ok().flatten() {
            Some(id) => canvas_db::users_rows::find_user(&call.pool, id).await?.map(|u| u.id),
            None => None,
        };
        let Some(user) = found else { return Ok(Some(call.error(ApiError::NotFound))) };
        if !grants_manage_data_services(call, account, user).await? {
            // `raise ActiveRecord::RecordInvalid` with no record: the API
            // rescue's `exception.record.errors` raises in turn, and the
            // failsafe reports that and answers `head 422`
            let meta = call.request_context.as_ref().map(|rc| format!("{}t=Account;i={account};", rc.meta()));
            crate::api::error_report::capture_at(
                &call.pool, call.clock.now_naive(), parts, "NoMethodError",
                "undefined method 'errors' for nil caused by Record invalid", vec![], None, meta,
            ).await?;
            let mut res = StatusCode::UNPROCESSABLE_ENTITY.into_response();
            res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
            return Ok(Some(res));
        }
        put(sub, type_key, json!("person"));
    } else if let Ok(tool) = advantage::find_tool(call, key.key.id, None, account, account).await? {
        let shard = call.default_shard().await?;
        put(sub, id_key, json!((canvas_db::shards::global_id(shard, tool.id)).to_string()));
        put(sub, type_key, json!("external_tool"));
    } else {
        put(sub, id_key, json!(key.dk_global.to_string()));
        put(sub, type_key, json!("internal_service"));
    }
    Ok(None)
}

/// `context.grants_right?(user, nil, :manage_data_services)` on a root account.
async fn grants_manage_data_services(call: &ServiceCall, account: i64, user: i64) -> Result<bool, Fallback> {
    use canvas_policy::Policy;
    use canvas_policy::ids::{AccountId, UserId};
    use canvas_policy::load::{Scope, load};
    let pool = &call.pool;
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map_or(0, |a| a.id);
    let scope = Scope { users: vec![UserId(user)], accounts: vec![AccountId(account), AccountId(site_admin)], courses: vec![] };
    let facts = load(pool, &scope).await?;
    let Some(target) = facts.accounts.get(&AccountId(account)) else { return Ok(false) };
    let env = canvas_flags::Env {
        pool,
        registry: &call.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: call.domain_root_account_id.or(Some(account)),
        local: call.app.test_mode,
    };
    let now = call.now_naive();
    Ok(crate::policy_flags::PolicyFlags::new(&call.app.flags)
        .settle(&env, |flags| Policy::new(&facts, flags, now).grants(target, Some(UserId(user)), "manage_data_services"))
        .await?)
}

/// `SubscriptionsValidator#validate_subscription_request!`.
async fn validate_request(call: &ServiceCall, tp: &db::ToolProxyRow, sub: &Entries) -> Result<Option<Response>, Fallback> {
    let unauthorized = || Ok(Some(call.json(StatusCode::UNAUTHORIZED, json!({ "error": "Unauthorized subscription" }))));
    // `check_required_capabilities!`
    let raw = super::ims_services::parse_raw_data(&tp.raw_data)?;
    let enabled: Vec<&str> = match &raw["enabled_capability"] {
        Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
        Value::String(s) => vec![s.as_str()],
        _ => vec![],
    };
    if !enabled.contains(&GRANT_ALL) {
        let each = |on: &str| Fallback::raised("NoMethodError", format!("undefined method 'each' for {on}"));
        let types: Vec<&Value> = match get(sub, "EventTypes") {
            Some(Value::Array(a)) => a.iter().collect(),
            Some(Value::Object(o)) if o.is_empty() => vec![],
            Some(Value::Object(_)) => {
                return Err(Fallback::raised("NoMethodError", "undefined method 'to_sym' for an instance of Array".into()));
            }
            None | Some(Value::Null) => return Err(each("nil")),
            Some(Value::String(_)) => return Err(each("an instance of String")),
            Some(Value::Bool(b)) => return Err(each(if *b { "true" } else { "false" })),
            Some(Value::Number(n)) => return Err(each(if n.is_f64() { "an instance of Float" } else { "an instance of Integer" })),
        };
        for t in types {
            let Some(t) = t.as_str() else {
                let on = match t {
                    Value::Number(n) if n.is_f64() => "an instance of Float",
                    Value::Number(_) => "an instance of Integer",
                    Value::Bool(true) => "true",
                    Value::Bool(false) => "false",
                    Value::Array(_) => "an instance of Array",
                    _ => "an instance of Hash",
                };
                return Err(Fallback::raised("NoMethodError", format!("undefined method 'to_sym' for {on}")));
            };
            let Some(needed) = webhook_capabilities(t) else { return unauthorized() };
            if !needed.iter().any(|c| enabled.contains(c)) {
                return unauthorized();
            }
        }
    }
    // `check_tool_context!`
    let context = match retrieve_context(call, sub).await? {
        Ok(Some(c)) => c,
        Ok(None) => return Err(Fallback::raised("NoMethodError", "undefined method 'account_chain' for nil".into())),
        Err(ContextError::InvalidType) => return Ok(Some(call.json(StatusCode::BAD_REQUEST, json!({ "error": "Invalid subscription" })))),
        Err(ContextError::NotFound(cause)) => {
            const CLASS: &str = "Lti::SubscriptionsValidator::ContextNotFound";
            return Err(Fallback::raised(CLASS, format!("{CLASS} caused by {cause}")));
        }
    };
    let account = match context {
        ("Course", id) => db::find_course(&call.pool, id).await?.map(|c| c.account_id),
        (_, id) => Some(id),
    };
    let Some(account) = account else { return unauthorized() };
    let chain: Vec<i64> = db::account_chain(&call.pool, account).await?.iter().map(|a| a.id).collect();
    let active = db::find_proxies_for_context(&call.pool, context.0, context.1, &chain, true).await?;
    if !active.iter().any(|p| p.id == tp.id) {
        return unauthorized();
    }
    Ok(None)
}

/// `ToolConsumerProfile::WEBHOOK_SUBSCRIPTION_CAPABILITIES[event_type.to_sym]`.
fn webhook_capabilities(event_type: &str) -> Option<&'static [&'static str]> {
    Some(match event_type {
        "all" => &[GRANT_ALL],
        "quiz_submitted" => &["vnd.instructure.webhooks.root_account.quiz_submitted", "vnd.instructure.webhooks.assignment.quiz_submitted"],
        "grade_change" => &["vnd.instructure.webhooks.root_account.grade_change"],
        "attachment_created" => {
            &["vnd.instructure.webhooks.root_account.attachment_created", "vnd.instructure.webhooks.assignment.attachment_created"]
        }
        "submission_created" => {
            &["vnd.instructure.webhooks.root_account.submission_created", "vnd.instructure.webhooks.assignment.submission_created"]
        }
        "plagiarism_resubmit" => {
            &["vnd.instructure.webhooks.root_account.plagiarism_resubmit", "vnd.instructure.webhooks.assignment.plagiarism_resubmit"]
        }
        "submission_updated" => {
            &["vnd.instructure.webhooks.root_account.submission_updated", "vnd.instructure.webhooks.assignment.submission_updated"]
        }
        _ => return None,
    })
}

/// `tool_proxy_jwt_body`.
async fn tool_proxy_jwt(call: &ServiceCall, tp: &db::ToolProxyRow) -> Result<Value, Fallback> {
    let pool = &call.pool;
    let nil = |method: &str| Fallback::raised("NoMethodError", format!("undefined method '{method}' for nil"));
    let shard = call.default_shard().await?;
    // `product_family.developer_key.global_id`
    let key = match tp.developer_key_id {
        Some(id) => db::find_developer_key(pool, id).await?,
        None => None,
    };
    let key = key.ok_or_else(|| nil("global_id"))?;
    let global = |id: i64| if id == 0 { 0 } else { canvas_db::shards::global_id(shard, id) };
    // `context.global_root_account_id || context.global_id` (a root
    // account's own `root_account_id` is 0, which Ruby takes), and
    // `context.root_account.uuid`
    let (id, root) = match tp.context_type.as_str() {
        "Course" => db::find_course(pool, tp.context_id).await?.map(|c| (global(c.root_account_id), c.root_account_id)),
        _ => db::find_account(pool, tp.context_id).await?.map(|a| match a.root_account_id {
            Some(r) => (global(r), if r == 0 { a.id } else { r }),
            None => (global(a.id), a.id),
        }),
    }
    .ok_or_else(|| nil("root_account"))?;
    let uuid = canvas_db::accounts::uuid(pool, root).await?.unwrap_or_default();
    Ok(json!({
        "sub": format!("ltiToolProxy:{}", tp.guid),
        "DeveloperKey": (canvas_db::shards::global_id(shard, key.id)).to_string(),
        "RootAccountId": id.to_string(),
        "RootAccountUUID": uuid,
    }))
}

/// The service's answer to `request(method, endpoint)`.
struct ServiceResponse {
    status: u16,
    end_key: Option<String>,
    body: Vec<u8>,
}

/// `LiveEventsSubscriptionService.request`: HTTParty with a 10 second
/// timeout under `Canvas.timeout_protection(raise_on_timeout: true)`, and
/// an unencrypted services JWT as the bearer.
async fn send(
    call: &ServiceCall, host: &str, method: &'static str, endpoint: &str, jwt_body: &Value, body: Option<&Entries>, start_key: Option<&str>,
) -> Result<ServiceResponse, Fallback> {
    let url = format!("{host}{endpoint}");
    let path = endpoint.split('?').next().unwrap_or(endpoint);
    if !path.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@/%".contains(&b)) {
        return Err(Fallback::raised("URI::InvalidURIError", format!("bad URI (is not URI?): {url:?}")));
    }
    let now = call.now().timestamp();
    let mut payload = json!({
        "iss": "Canvas",
        "aud": ["Instructure"],
        "exp": now + 3600,
        "nbf": now - 30,
        "iat": now,
        "jti": crate::page::services_jwt::random_uuid_v4(),
    });
    if let (Value::Object(p), Value::Object(b)) = (&mut payload, jwt_body) {
        p.extend(b.clone());
    }
    let token = crate::page::services_jwt::sign_unencrypted(&call.pool, call.app.test_mode, &payload).await?;
    let auth = format!("Bearer {token}");
    let mut headers: Vec<(&str, &str)> = Vec::new();
    if let Some(k) = start_key {
        headers.push(("StartKey", k));
    }
    let body = body.map(ruby_json);
    if body.is_some() {
        headers.push(("Content-Type", "application/json"));
    }
    headers.push(("Authorization", &auth));
    let fut = crate::canvas_http::send_with_headers(
        method, &url, &headers, body.as_deref().unwrap_or_default().as_bytes(), std::time::Duration::from_secs(10),
    );
    let res = crate::canvas_http::timeout_protection(&call.pool, "live-events-subscription-service-session", call.app.test_mode, call.clock, fut)
        .await?
        .ok_or_else(|| Fallback::raised("Timeout::Error", "execution expired".into()))?;
    let res = res.map_err(|e| {
        let host_name = crate::canvas_http::host(&url).unwrap_or_default();
        let (class, message) = super::ims_services::ruby_http_error(&e, &host_name, &url);
        Fallback::raised(class, message)
    })?;
    Ok(ServiceResponse { status: res.status, end_key: res.header("endkey").map(str::to_string), body: res.body })
}

/// `render json: service_response.body, status: service_response.code`.
fn forward(res: ServiceResponse, content_type: &'static str, end_key: bool) -> super::Outcome {
    let status = StatusCode::from_u16(res.status)
        .map_err(|_| Fallback::raised("ArgumentError", format!("Invalid status code {}", res.status)))?;
    // Rack drops the body and content type of a body-less status
    let mut out = if matches!(status, StatusCode::NO_CONTENT | StatusCode::NOT_MODIFIED) {
        status.into_response()
    } else {
        let mut out = (status, res.body).into_response();
        out.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
        out
    };
    if end_key && let Some(k) = res.end_key.and_then(|k| HeaderValue::from_str(&k).ok()) {
        out.headers_mut().insert("EndKey", k);
    }
    Ok(out)
}
