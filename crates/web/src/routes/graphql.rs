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
mod exec;
mod helpers;
pub(crate) mod raised;
mod variables;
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
pub(crate) use ops_wave7::{StreamTimes, build_topic_stream_item_yaml_ext, build_topic_stream_item_yaml_keyed};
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
use crate::activity::{ActivitySlot, PendingActivity};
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
    let activity = req.extensions().get::<ActivitySlot>().cloned();
    api::serve_json(app, req, move |call| execute_action(call, accept_json, raw, activity)).await
}

/// `GraphQLController#get_context`: for `CreateDiscussionEntry` the topic's
/// course or group is `@context`, so a 2xx answer records the course
/// enrollment's activity (`update_enrollment_last_activity_at`).
async fn subject_context(call: &Call, variables: &Map<String, Value>, slot: Option<ActivitySlot>) -> Result<(), Fallback> {
    if call.params.get("operationName") != Some("CreateDiscussionEntry") {
        return Ok(());
    }
    // `DiscussionTopic.where(id:)` casts the raw variable; an id no row can
    // have (nil, "abc") picks nothing, so there is no context
    let id = match variables.get("discussionTopicId") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => api::find::where_id(s),
        Some(Value::Number(n)) => Some(n.as_i64().ok_or(Fallback("graphql: CreateDiscussionEntry subject id"))?),
        _ => return Err(Fallback("graphql: CreateDiscussionEntry subject id")),
    };
    let Some(id) = id else {
        return Ok(());
    };
    let pool = call.ctx.app.db.default_pool();
    let Some((context_type, context_id)) =
        canvas_db::graphql_w17_discussions::topic_context(pool, id).await.map_err(raised::db_err)?
    else {
        return Ok(());
    };
    let (Some(login), true) = (call.ctx.login.as_ref(), context_type == "Course") else {
        // a group's membership isn't an `Enrollment`; `api_find(Group.active)`
        // and other contexts are Rails'
        return match context_type.as_str() {
            "Group" if canvas_db::graphql_w17_discussions::group_active(pool, context_id).await.map_err(raised::db_err)? => Ok(()),
            "Course" => Ok(()),
            _ => Err(Fallback("graphql: CreateDiscussionEntry subject context")),
        };
    };
    // `api_find(Course.active, ...)`
    if !canvas_db::graphql_w17_discussions::course_active(pool, context_id).await.map_err(raised::db_err)? {
        return Err(Fallback("graphql: CreateDiscussionEntry subject context"));
    }
    let enrollment = canvas_db::recent_activity::find_context_enrollment(pool, context_id, login.user.id)
        .await
        .map_err(raised::db_err)?;
    if let (Some(enrollment), Some(slot)) = (enrollment, slot) {
        slot.set(PendingActivity { enrollment, clock: call.ctx.clock });
    }
    Ok(())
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
    let key = &call.ctx.app.cookie_key;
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
    sess.flash_keep_set("warning", "You must be logged in to access this page");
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
    /// The request's own document when the executor runs it as a
    /// projection of `raw_query` (a known document); `None` when the
    /// request is the known document.
    pub incoming_query: Option<String>,
}

pub(crate) async fn flag_env(call: &Call) -> Result<Env<'_>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    // `Account.site_admin`: created on first use outside production, nil in it
    let site_admin_id = match canvas_db::accounts::special(pool, "site_admin").await.map_err(raised::db_err)? {
        Some(a) => Some(a.id),
        None if call.ctx.app.test_mode => Some(crate::site_admin::id(&call.ctx).await?),
        None => None,
    };
    Ok(Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id,
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    })
}

async fn execute_action(
    call: Call,
    accept_json: bool,
    raw: LoginRedirectHeaders,
    activity: Option<ActivitySlot>,
) -> Outcome {
    // `RequestContext::Generator.store_request_meta`: the operation name
    if let (Some(rc), Some(op)) = (call.ctx.request_context.as_ref(), call.params.get("operationName")) {
        rc.add_meta("on", op);
    }
    // 1. Auth gate matching `GraphQLController#require_auth?` + `require_user`.
    if call.ctx.login.is_none() {
        // When `graphql_persisted_queries` is enabled on the domain root account,
        // anonymous persisted queries (e.g. public courses) may be allowed.
        let env = flag_env(&call).await?;
        let root_target = Target::account(&env, call.ctx.domain_root_account.id)
            .await
            .map_err(raised::db_err)?;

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
    let user_id = login.user.id;
    let rc = call.ctx.request_context.clone();
    let out = execute_authenticated(call, user_id, activity).await?;
    Ok(stamp_ge_meta(rc.as_ref(), out).await)
}

/// `GraphQLController#execute`: `RequestContext::Generator.add_meta_header("ge", any_error_occured ? "t" : "f")`.
async fn stamp_ge_meta(rc: Option<&crate::request_context::RequestContext>, res: Response) -> Response {
    let Some(rc) = rc else {
        return res;
    };
    if res.status() != axum::http::StatusCode::OK {
        return res;
    }
    let (parts, body) = res.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, usize::MAX).await else {
        return Response::from_parts(parts, axum::body::Body::empty());
    };
    if let Ok(val) = serde_json::from_slice::<Value>(&bytes) {
        let has_err = graphql_result_has_errors(&val);
        rc.add_meta("ge", if has_err { "t" } else { "f" });
    }
    Response::from_parts(parts, axum::body::Body::from(bytes))
}

fn ruby_json_present(v: &Value) -> bool {
    match v {
        Value::Null | Value::Bool(false) => false,
        Value::Bool(true) | Value::Number(_) => true,
        Value::String(s) => !s.trim().is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn graphql_result_has_errors(result: &Value) -> bool {
    if result.get("errors").is_some_and(ruby_json_present) {
        return true;
    }
    result
        .get("data")
        .and_then(Value::as_object)
        .is_some_and(|data| {
            data.values().any(|v| {
                v.as_object()
                    .and_then(|o| o.get("errors"))
                    .is_some_and(ruby_json_present)
            })
        })
}

async fn execute_authenticated(
    call: Call,
    user_id: i64,
    activity: Option<ActivitySlot>,
) -> Outcome {
    // 2. Extract query text, operationName, and variables.
    let subject_op = matches!(call.params.get("operationName"), Some("CreateSubmission" | "CreateDiscussionEntry"));
    let vars_param = call.params.value("variables");
    if subject_op && !matches!(vars_param, Some(Param::Hash(_))) {
        // write-safety: nothing has been written; Rails' 500 from
        // `get_context`'s `params[:variables][:id]`
        let p = vars_param.unwrap_or(&Param::Null);
        return Err(Fallback::after_write(match ruby_class(p) {
            "String" | "Array" | "Integer" => crate::after_write::RubyError {
                class: "TypeError",
                message: "no implicit conversion of Symbol into Integer".into(),
            },
            "Float" => crate::after_write::RubyError { class: "NoMethodError", message: "undefined method '[]' for an instance of Float".into() },
            _ => crate::after_write::RubyError {
                class: "NoMethodError",
                message: format!("undefined method '[]' for {}", match p {
                    Param::Bool(b) => if *b { "true" } else { "false" },
                    _ => "nil",
                }),
            },
        }));
    }
    if let Some(Param::Str(_)) = vars_param {
        // write-safety: nothing has been written; `GraphQL::Query#initialize`
        // raises before it reads the query (Rails' 500)
        return Err(Fallback::after_write(crate::after_write::RubyError {
            class: "ArgumentError",
            message: "Query variables should be a Hash, not a String. Try JSON.parse to prepare variables.".into(),
        }));
    }
    // graphql-ruby reads a list, number or boolean as no variables until
    // the document declares one
    let non_hash_vars = matches!(vars_param, Some(Param::List(_) | Param::Num(_) | Param::Bool(_)));
    let variables = extract_variables(&call);
    subject_context(&call, &variables, activity).await?;
    let query = match call.params.value("query") {
        Some(Param::Str(q)) if !q.trim().is_empty() => q.to_string(),
        // `prep_page_view_for_*` still runs after the error
        None | Some(Param::Null | Param::Str(_)) if subject_op => return Err(Fallback("graphql: missing query")),
        Some(Param::Str(_)) => return Ok(call.json(serde_json::json!({ "errors": [{ "message": "Unexpected end of document", "locations": [] }] }))),
        None | Some(Param::Null) => return Ok(call.json(serde_json::json!({ "errors": [{ "message": "No query string was present" }] }))),
        Some(other) => {
            // write-safety: nothing has been written; Rails' 500
            return Err(Fallback::after_write(crate::after_write::RubyError {
                class: "ArgumentError",
                message: format!("Query string argument should be a String, got {} instead.", ruby_class(other)),
            }));
        }
    };
    if non_hash_vars && query.contains('$') {
        return Err(Fallback("graphql: non-object variables"));
    }
    let op_name = call
        .params
        .get("operationName")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| doc::declared_operation_name(&query))
        .unwrap_or_default();

    let hash = doc::request_hash(&query);
    warm();
    if doc::is_known(&hash)
        && let Some(res) = variable_errors(&call, &query, &variables).await?
    {
        return Ok(res);
    }

    // `set_time_zone`: `Types::DateTimeType` prints times in `Time.zone`
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let gql = GqlRequest {
        call,
        op_name,
        raw_query: query,
        doc_hash: hash,
        variables,
        user_id,
        incoming_query: None,
    };

    // 3. Per-operation dispatch (checks BOTH operationName and normalized
    // document hash), then any other document over the fields those
    // documents resolve.
    helpers::with_time_zone(zone, async {
        match dispatch(&gql).await {
            // write-safety: a dispatcher gives this only before its resolver runs
            Err(Fallback(UNPORTED)) => run_projection(gql).await,
            res => res,
        }
    })
    .await
}

const UNPORTED: &str = "graphql: unported operation";

/// A document no resolver knows: run it through the known document it is a
/// projection of (`exec`), and reshape the answer. A document that isn't
/// one goes to Rails before any resolver runs.
async fn run_projection(gql: GqlRequest) -> Outcome {
    warm();
    let overridden = canvas_db::graphql_tuning::graphql_tuning_overridden(gql.call.ctx.app.db.default_pool())
        .await
        .map_err(raised::db_err)?;
    let limits = (!overridden).then_some(exec::Limits::DEFAULT);
    let Some(plan) = exec::plan(&gql.raw_query, &gql.op_name, &gql.variables, &doc::known_docs(), limits) else {
        tracing::info!(op = %gql.op_name, why = %exec::why(), "graphql document outside the ported fields");
        return Err(Fallback("graphql: document outside the ported fields"));
    };
    // a projection of a known document is as valid as that document
    if let Some(res) = variable_errors(&gql.call, &gql.raw_query, &gql.variables).await? {
        return Ok(res);
    }
    let known = GqlRequest {
        call: gql.call,
        op_name: plan.known_op.clone(),
        raw_query: plan.known_text.clone(),
        doc_hash: plan.known_hash.clone(),
        variables: gql.variables,
        user_id: gql.user_id,
        incoming_query: Some(gql.raw_query),
    };
    let res = dispatch(&known).await?;
    if res.status() != axum::http::StatusCode::OK {
        return Ok(res);
    }
    let (mut parts, body) = res.into_parts();
    let miss = |what: &'static str| {
        if plan.mutation {
            // write-safety: a mutation's resolver may have written; Rails' answer can't be had now.
            Fallback::after_write(what)
        } else {
            // write-safety: a query's resolvers make only lazy writes
            Fallback("graphql: projection miss")
        }
    };
    let bytes = axum::body::to_bytes(body, usize::MAX).await.map_err(|_| miss("graphql: projection body"))?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| miss("graphql: projection json"))?;
    let out = plan.reshape(&value).map_err(|m| miss(m.0))?;
    parts.headers.remove(header::CONTENT_LENGTH);
    Ok(Response::from_parts(parts, axum::body::Body::from(serde_json::to_vec(&out).unwrap_or_default())))
}

/// graphql-ruby coerces variables before any resolver runs: answer its
/// errors for a document Rails validates as valid. Every resolver can then
/// trust each variable to fit its declared type (`variables` module).
async fn variable_errors(call: &Call, doc: &str, vars: &Map<String, Value>) -> Result<Option<Response>, Fallback> {
    let errors = match variables::coerce(doc, vars) {
        variables::Coerced::Valid => return Ok(None),
        variables::Coerced::Errors(errors) => errors,
        variables::Coerced::Unknown => return Err(Fallback("graphql: variables Rust can't coerce")),
    };
    let unanswered = Err(Fallback("graphql: invalid variables Rails answers otherwise"));
    // these find their row by a variable after executing (a 404 when missing)
    if matches!(call.params.get("operationName"), Some("CreateSubmission" | "CreateDiscussionEntry")) {
        return unanswered;
    }
    // `validate_max_errors` comes from the graphql_tuning plugin
    let pool = call.ctx.app.db.default_pool();
    if canvas_db::graphql_tuning::graphql_tuning_overridden(pool).await.map_err(raised::db_err)? {
        return unanswered;
    }
    Ok(Some(call.json(serde_json::json!({ "errors": errors }))))
}

/// Registers every module's known documents with `doc::doc_hash`.
fn warm() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        ops_w12_outcomes::warm();
        ops_w12_writes::warm();
        ops_w12_inbox::warm();
        ops_w13::warm();
        ops_w16_notif::warm();
        ops_w16_mentions::warm();
        ops_reads::warm();
        ops_modules::warm();
        ops_discussions::warm();
        ops_extra::warm();
        ops_batch2::warm();
        ops_batch3::warm();
        ops_dashboard::warm();
        ops_grading::warm();
        ops_inbox_outcomes::warm();
        ops_wave6::warm();
        ops_wave7::warm();
        ops_wave10::warm();
        ops_people::warm();
    });
}

async fn dispatch(gql: &GqlRequest) -> Outcome {
    if let Some(res) = introspection::dispatch(gql) { return res; }
    if let Some(res) = ops_w12_outcomes::dispatch(gql).await { return res; }
    if let Some(res) = ops_w12_writes::dispatch(gql).await { return res; }
    if let Some(res) = ops_w12_inbox::dispatch(gql).await { return res; }
    if let Some(res) = ops_w13::dispatch(gql).await { return res; }
    if let Some(res) = ops_w16_notif::dispatch(gql).await { return res; }
    if let Some(res) = ops_w16_mentions::dispatch(gql).await { return res; }
    if let Some(res) = ops_reads::dispatch(gql).await { return res; }
    if let Some(res) = ops_modules::dispatch(gql).await {
        return res;
    }
    if let Some(res) = ops_discussions::dispatch(gql).await {
        return res;
    }
    if let Some(res) = ops_extra::dispatch(gql).await {
        return res;
    }
    if let Some(res) = ops_batch2::dispatch(gql).await {
        return res;
    }
    if let Some(res) = ops_batch3::dispatch(gql).await {
        return res;
    }
    if let Some(res) = ops_dashboard::dispatch(gql).await {
        return res;
    }
    if let Some(res) = ops_grading::dispatch(gql).await {
        return res;
    }
    if let Some(res) = ops_inbox_outcomes::dispatch(gql).await {
        return res;
    }

    if let Some(res) = ops_wave6::dispatch(gql).await {
        return res;
    }
    if let Some(res) = ops_wave7::dispatch(gql).await {
        return res;
    }
    if let Some(res) = ops_wave10::dispatch(gql).await {
        return res;
    }
    if let Some(res) = ops_people::dispatch(gql).await {
        return res;
    }

    tracing::info!(op = %gql.op_name, hash = %gql.doc_hash, "graphql unported operation");
    Err(Fallback("graphql: unported operation"))
}

fn extract_variables(call: &Call) -> Map<String, Value> {
    match call.params.value("variables") {
        Some(Param::Hash(entries)) => {
            let mut map = Map::new();
            for (k, v) in entries {
                map.insert(k.clone(), param_to_json(v));
            }
            map
        }
        _ => Map::new(),
    }
}

/// `value.class.name` for a non-String `params` value.
fn ruby_class(p: &Param) -> &'static str {
    match p {
        Param::Num(n) if n.contains(['.', 'e', 'E']) => "Float",
        Param::Num(_) => "Integer",
        Param::Bool(true) => "TrueClass",
        Param::Bool(false) => "FalseClass",
        Param::List(_) => "Array",
        Param::Hash(_) => "ActionController::Parameters",
        Param::Null => "NilClass",
        Param::Str(_) => "String",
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
