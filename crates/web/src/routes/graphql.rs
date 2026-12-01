//! Route group `graphql` (`POST /api/graphql`).
//!
//! Per-operation porting design:
//! - Every request parses `operationName`, `query`, and `variables`.
//! - Rust serves a request ONLY when BOTH the operation is ported AND the
//!   SHA-256 of the normalized GraphQL document matches a known document hash
//!   registered by that operation's resolver.
//! - Any unported operation, unrecognized document text, persisted-query-only
//!   body, or unsupported edge case returns `Err(Fallback(...))` so the exact
//!   original request is proxied to Rails unchanged.

mod doc;
mod helpers;
mod introspection;
mod ops_batch2;
mod ops_batch3;
mod ops_extra;
mod ops_modules;
mod ops_wave6;
mod ops_wave7;
mod ops_wave10;
mod ops_people;
mod ops_reads;
mod ops_dashboard;
mod ops_discussions;
mod ops_grading;
mod ops_inbox_outcomes;
mod ops_w12_outcomes;
mod ops_w12_writes;
mod ops_w12_inbox;
mod ops_w13;
mod ops_w16_notif;
mod ops_w16_mentions;
pub(crate) use ops_discussions::compute_subscription_hold;
pub(crate) use ops_wave7::build_topic_stream_item_yaml_ext;
pub(crate) use ops_w12_writes::{finish_graded_remove, plan_graded_remove};

use axum::Router;
use axum::extract::{Request, State};
use axum::http::header;
use axum::response::Response;
use axum::routing::post;
use canvas_flags::{Env, Target};
use serde_json::{Map, Value};

use super::ported;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::{AppState, Source};

pub(crate) type Outcome = Result<Response, Fallback>;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/graphql", ported(post(execute)))
        .route("/api/graphql.json", ported(post(execute)))
}

async fn execute(State(app): State<AppState>, req: Request) -> Response {
    let accept_json = req
        .headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("application/json"));
    let raw = {
        let hdr = |n: header::HeaderName| req.headers().get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
        LoginRedirectHeaders { cookie: hdr(header::COOKIE), referer: hdr(header::REFERER) }
    };
    api::serve_json(app, req, move |call| execute_action(call, accept_json, raw)).await
}

/// Request headers `redirect_to_login` reads (the session cookie and, for a
/// POST, `store_location`'s referer).
struct LoginRedirectHeaders {
    cookie: Option<String>,
    referer: Option<String>,
}

/// `require_user` -> `redirect_to_login` for a non-JSON POST: `store_location`
/// (the referer), the warning flash, then a 302 to the absolute login URL.
fn login_redirect(call: &Call, raw: &LoginRedirectHeaders) -> Outcome {
    use super::auth::session_cookie::{SessionHash, clean_return_to, fresh_csrf_cookie};
    if !call.ctx.app.test_mode {
        return Err(Fallback("graphql: login redirect outside test mode"));
    }
    let key = call.ctx.app.cookie_key.as_ref().ok_or(Fallback("graphql: login redirect without cookie key"))?;
    if call.ctx.session.as_ref().is_some_and(|s| s.page_state_besides_flash || s.require_terms) {
        return Err(Fallback("graphql: login redirect with session state"));
    }
    let return_to = raw
        .referer
        .as_deref()
        .and_then(|r| clean_return_to(r, &call.origin))
        .ok_or(Fallback("graphql: login redirect without a referer"))?;
    let now = call.ctx.clock.now().timestamp();
    let mut sess = match (call.ctx.session.as_ref(), raw.cookie.as_deref()) {
        (Some(_), Some(c)) => {
            let mut h = axum::http::HeaderMap::new();
            h.insert(header::COOKIE, axum::http::HeaderValue::from_str(c).map_err(|_| Fallback("graphql: cookie header"))?);
            SessionHash::from_headers_with_expiry(key, &h, now, call.ctx.session_expire_after)
        }
        _ => SessionHash::default(),
    };
    sess.set_str("return_to", &return_to);
    if !sess.flash_keep_set("warning", "You must be logged in to access this page") {
        return Err(Fallback("graphql: login redirect flash shape"));
    }
    let mut res = crate::redirect::found(&format!("{}/login", call.origin));
    let (_, csrf_cookie) = fresh_csrf_cookie();
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-cache"));
    h.append(header::SET_COOKIE, csrf_cookie);
    h.append(header::SET_COOKIE, sess.to_set_cookie(key, now));
    Ok(res)
}

/// Parsed GraphQL execution request passed to per-operation resolvers.
pub(crate) struct GqlRequest {
    pub call: Call,
    pub op_name: String,
    pub raw_query: String,
    pub doc_hash: String,
    pub variables: Map<String, Value>,
    pub user_id: i64,
}

pub(crate) async fn flag_env(call: &Call) -> Result<Env<'_>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let site_admin_id = canvas_db::accounts::special(pool, "site_admin")
        .await
        .map_err(|_| Fallback("graphql: site_admin lookup"))?
        .map(|a| a.id);
    Ok(Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id,
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    })
}

async fn execute_action(call: Call, accept_json: bool, raw: LoginRedirectHeaders) -> Outcome {
    // 1. Auth gate matching `GraphQLController#require_auth?` + `require_user`.
    if call.ctx.login.is_none() {
        // When `graphql_persisted_queries` is enabled on the domain root account,
        // anonymous persisted queries (e.g. public courses) may be allowed.
        let env = flag_env(&call).await?;
        let root_target = Target::account(&env, call.ctx.domain_root_account.id)
            .await
            .map_err(|_| Fallback("graphql: flag eval error"))?;
        if env
            .feature_enabled(&root_target, "graphql_persisted_queries")
            .await
            .unwrap_or(false)
        {
            return Err(Fallback("graphql: anonymous persisted query"));
        }
        // Without `Accept: application/json`, Rails redirects 302 to `/login`
        // and sets session cookies; let Rails handle browser-navigation redirects.
        if !accept_json {
            return login_redirect(&call, &raw);
        }
        return Ok(call.error(ApiError::Unauthenticated));
    }

    let login = call.ctx.login.as_ref().unwrap();
    // Scoped developer-key tokens check `AuthenticationMethods.graphql_type_authorized?`.
    if matches!(login.source, Source::Token(_)) {
        return Err(Fallback("graphql: access token scope check"));
    }
    if login.real.is_some() {
        return Err(Fallback("graphql: masquerading"));
    }
    let user_id = login.user.id;

    // 2. Extract query text, operationName, and variables.
    let query = match call.params.get("query") {
        Some(q) if !q.trim().is_empty() => q.to_string(),
        _ => return Err(Fallback("graphql: missing query")),
    };
    let op_name = call
        .params
        .get("operationName")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| doc::declared_operation_name(&query))
        .unwrap_or_default();

    let variables = extract_variables(&call)?;
    let hash = doc::doc_hash(&query);

    let gql = GqlRequest {
        call,
        op_name,
        raw_query: query,
        doc_hash: hash,
        variables,
        user_id,
    };

    // 3. Per-operation dispatch (checks BOTH operationName and normalized document hash).
    if let Some(res) = introspection::dispatch(&gql) { return res; }
    if let Some(res) = ops_w12_outcomes::dispatch(&gql).await { return res; }
    if let Some(res) = ops_w12_writes::dispatch(&gql).await { return res; }
    if let Some(res) = ops_w12_inbox::dispatch(&gql).await { return res; }
    if let Some(res) = ops_w13::dispatch(&gql).await { return res; }
    if let Some(res) = ops_w16_notif::dispatch(&gql).await { return res; }
    if let Some(res) = ops_w16_mentions::dispatch(&gql).await { return res; }
    if let Some(res) = ops_reads::dispatch(&gql).await { return res; }
    if let Some(res) = ops_modules::dispatch(&gql).await {
        return res;
    }
    if let Some(res) = ops_discussions::dispatch(&gql).await {
        return res;
    }
    if let Some(res) = ops_extra::dispatch(&gql).await {
        return res;
    }
    if let Some(res) = ops_batch2::dispatch(&gql).await {
        return res;
    }
    if let Some(res) = ops_batch3::dispatch(&gql).await {
        return res;
    }
    if let Some(res) = ops_dashboard::dispatch(&gql).await {
        return res;
    }
    if let Some(res) = ops_grading::dispatch(&gql).await {
        return res;
    }
    if let Some(res) = ops_inbox_outcomes::dispatch(&gql).await {
        return res;
    }

    if let Some(res) = ops_wave6::dispatch(&gql).await {
        return res;
    }
    if let Some(res) = ops_wave7::dispatch(&gql).await {
        return res;
    }
    if let Some(res) = ops_wave10::dispatch(&gql).await {
        return res;
    }
    if let Some(res) = ops_people::dispatch(&gql).await {
        return res;
    }

    tracing::info!(op = %gql.op_name, hash = %gql.doc_hash, "graphql unported operation");
    Err(Fallback("graphql: unported operation"))
}

fn extract_variables(call: &Call) -> Result<Map<String, Value>, Fallback> {
    let Some(param) = call.params.value("variables") else {
        return Ok(Map::new());
    };
    match param {
        Param::Null => Ok(Map::new()),
        Param::Str(s) if s.trim().is_empty() => Ok(Map::new()),
        Param::Str(s) => match serde_json::from_str::<Value>(s) {
            Ok(Value::Object(map)) => Ok(map),
            Ok(Value::Null) => Ok(Map::new()),
            _ => Err(Fallback("graphql: non-object variables string")),
        },
        Param::Hash(entries) => {
            let mut map = Map::new();
            for (k, v) in entries {
                map.insert(k.clone(), param_to_json(v));
            }
            Ok(map)
        }
        _ => Err(Fallback("graphql: non-object variables")),
    }
}

fn param_to_json(p: &Param) -> Value {
    match p {
        Param::Null => Value::Null,
        Param::Bool(b) => Value::Bool(*b),
        Param::Num(s) => {
            if let Ok(n) = s.parse::<i64>() {
                Value::Number(n.into())
            } else if let Ok(f) = s.parse::<f64>() {
                serde_json::Number::from_f64(f)
                    .map(Value::Number)
                    .unwrap_or(Value::Null)
            } else {
                Value::String(s.clone())
            }
        }
        Param::Str(s) => Value::String(s.clone()),
        Param::List(items) => Value::Array(items.iter().map(param_to_json).collect()),
        Param::Hash(entries) => {
            let mut m = Map::new();
            for (k, v) in entries {
                m.insert(k.clone(), param_to_json(v));
            }
            Value::Object(m)
        }
    }
}
