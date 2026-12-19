//! Route group `graphql` (`POST /api/graphql`).
//!
//! Resolve registered operations by name and normalized document hash.
//! For other requests the projection planner can select a registered
//! resolver and reshape its result. Anonymous requests may use only
//! the selected public persisted document.

pub use canvas_web_core::routes::graphql::*;
mod assets;
mod doc;
mod exec;
mod helpers;
mod node_context;
mod media;
pub(crate) use helpers::ruby_inspect;
pub(crate) mod raised;
mod variables;
// Delay construction of the handler future until dispatch. Captured
// booleans select the plain or Apollo response shape.
macro_rules! resolver {
    ($handler:path $(, $arg:expr)*) => {{
        let resolve: super::Resolver = Box::new(move |req| Box::pin($handler(req $(, $arg)*)));
        resolve
    }};
}

mod introspection;
mod ruby_parse;
mod validate;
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
mod ops_w30;
mod ops_w31_gradebook;
mod ops_w31_assignments;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::header;
use axum::response::Response;
use axum::routing::post;
use canvas_flags::Target;
use serde_json::{Map, Value};

use super::ported;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::activity::{ActivitySlot, PendingActivity};
use crate::AppState;

pub(crate) type Outcome = Result<Response, Fallback>;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/graphql", ported(post(execute)))
        .route("/api/graphql.json", ported(post(execute)))
}

async fn execute(State(app): State<AppState>, req: Request) -> Response {
    // Rails ignores a browser-like list containing */* on non-XHR
    // requests, including an anonymous JSON POST from a browser.
    let xhr = req.headers().get("x-requested-with").is_some_and(|v| v == "XMLHttpRequest");
    let accept_json = req
        .headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("application/json") && (xhr || !v.split(',').any(|t| t.trim().starts_with("*/*"))));
    let raw = {
        let cookie = req.headers().get(header::COOKIE).cloned();
        let referer = req
            .headers()
            .get(header::REFERER)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        RequestInfo { cookie, referer, fullpath: req.uri().path_and_query().map_or_else(String::new, ToString::to_string) }
    };
    let activity = req.extensions().get::<ActivitySlot>().cloned();
    api::serve_json(app, req, move |call| execute_action(call, accept_json, raw, activity)).await
}

fn subject_param<'a>(call: &Call, variables: &'a Map<String, Value>) -> Option<&'a Value> {
    let key = match call.params.get("operationName") {
        Some("CreateDiscussionEntry") => "discussionTopicId",
        Some("CreateSubmission") => "assignmentLid",
        _ => return None,
    };
    Some(variables.get(key).unwrap_or(&Value::Null))
}

async fn subject_row(call: &Call, raw: &Value) -> Result<Option<(String, i64)>, Fallback> {
    let id = match raw {
        Value::String(s) => api::find::where_id(s),
        Value::Number(n) => n.as_i64(),
        Value::Bool(b) => Some(i64::from(*b)),
        _ => None,
    };
    let Some(id) = id else { return Ok(None) };
    let pool = call.ctx.app.db.default_pool();
    match call.params.get("operationName") {
        Some("CreateDiscussionEntry") => canvas_db::graphql_w17_discussions::topic_context(pool, id)
            .await
            .map_err(raised::db_err),
        Some("CreateSubmission") => Ok(canvas_db::graphql_rows::find_assignment_for_lti(pool, id)
            .await
            .map_err(raised::db_err)?
            .filter(|a| a.workflow_state != "deleted")
            .map(|a| (a.context_type, a.context_id))),
        _ => Ok(None),
    }
}

/// `GraphQLController#get_context`: for `CreateDiscussionEntry` and
/// `CreateSubmission`, the topic/assignment's course or group is `@context`,
/// so a 2xx answer records the course enrollment's activity
/// (`update_enrollment_last_activity_at`).
async fn subject_context(
    call: &Call,
    variables: &Map<String, Value>,
    slot: Option<ActivitySlot>,
) -> Result<Option<Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let Some(raw) = subject_param(call, variables) else { return Ok(None) };
    // The before action picks one matching row, even for an array.
    let mut ctx_pair = None;
    for key in raw.as_array().map(Vec::as_slice).unwrap_or(std::slice::from_ref(raw)) {
        ctx_pair = subject_row(call, key).await?;
        if ctx_pair.is_some() {
            break;
        }
    }
    let Some((context_type, context_id)) = ctx_pair else {
        return Ok(None);
    };
    match context_type.as_str() {
        "Course" => {
            // `api_find(Course.active, ...)`
            if !canvas_db::graphql_w17_discussions::course_active(pool, context_id)
                .await
                .map_err(raised::db_err)?
            {
                return Ok(Some(call.error(ApiError::NotFound)));
            }
            if let Some(login) = call.ctx.login.as_ref() {
                let enrollment = canvas_db::recent_activity::find_context_enrollment(
                    pool,
                    context_id,
                    login.user.id,
                )
                .await
                .map_err(raised::db_err)?;
                if let (Some(enrollment), Some(slot)) = (enrollment, slot) {
                    slot.set(PendingActivity { enrollment, clock: call.ctx.clock });
                }
            }
            Ok(None)
        }
        "Group" => {
            // `api_find(Group.active, ...)`
            if !canvas_db::graphql_w17_discussions::group_active(pool, context_id)
                .await
                .map_err(raised::db_err)?
            {
                return Ok(Some(call.error(ApiError::NotFound)));
            }
            Ok(None)
        }
        other => Err(Fallback::after_write(crate::after_write::RubyError {
            class: "RuntimeError",
            message: format!("Can not handle {other} in GraphQL context"),
        })),
    }
}

/// Request headers `redirect_to_login` and observer cookies read.
struct RequestInfo {
    cookie: Option<axum::http::HeaderValue>,
    referer: Option<String>,
    fullpath: String,
}

/// `require_user` -> `redirect_to_login` for a non-JSON POST: `store_location`
/// (the referer when present), the warning flash, then a 302 to the absolute login URL.
fn login_redirect(call: &Call, raw: &RequestInfo) -> Outcome {
    use super::auth::session_cookie::{SessionHash, clean_return_to, fresh_csrf_cookie};
    let key = &call.ctx.app.cookie_key;
    // Preserve the whole session (including page state and terms) when
    // replacing the flash and return location.
    let return_to = raw
        .referer
        .as_deref()
        .and_then(|r| clean_return_to(r, &call.origin));
    let now = call.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_ctx(&call.ctx);
    if let Some(rt) = return_to {
        sess.set_str("return_to", &rt);
    }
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
    pub authenticated: bool,
    pub cookie_header: Option<String>,
    fullpath: String,
    /// The request's own document when the executor runs it as a
    /// projection of `raw_query` (a known document); `None` when the
    /// request is the known document.
    pub incoming_query: Option<String>,
    projected_fields: Option<std::collections::HashSet<String>>,
}

impl GqlRequest {
    fn selects_field(&self, name: &str) -> bool {
        self.projected_fields.as_ref().is_none_or(|fields| fields.contains(name))
    }

    pub(crate) fn viewer_id(&self) -> Option<i64> {
        self.authenticated.then_some(self.user_id)
    }
}

const PERSISTED: &[&str] = &[
    "GetCourseStudentQuery",
    "GetModulesStudentQuery",
    "GetModulesQuery",
    "GetModuleItemsQuery",
    "GetModuleItemsStudentQuery",
    "GetModuleItemTitlesQuery",
];

/// Static persisted queries from `ui/shared/graphql/persistedQueries/manifest.json`.
/// All entries have `anonymous_access_allowed: true`.
fn persisted_query(op_name: &str) -> Option<&'static str> {
    match op_name {
        "GetCourseStudentQuery" => Some(include_str!(
            "../../../../../ui/shared/graphql/persistedQueries/GetCourseStudentQuery.graphql"
        )),
        "GetModulesStudentQuery" => Some(include_str!(
            "../../../../../ui/shared/graphql/persistedQueries/GetModulesStudentQuery.graphql"
        )),
        "GetModulesQuery" => Some(include_str!(
            "../../../../../ui/shared/graphql/persistedQueries/GetModulesQuery.graphql"
        )),
        "GetModuleItemsQuery" => Some(include_str!(
            "../../../../../ui/shared/graphql/persistedQueries/GetModuleItemsQuery.graphql"
        )),
        "GetModuleItemsStudentQuery" => Some(include_str!(
            "../../../../../ui/shared/graphql/persistedQueries/GetModuleItemsStudentQuery.graphql"
        )),
        "GetModuleItemTitlesQuery" => Some(include_str!(
            "../../../../../ui/shared/graphql/persistedQueries/GetModuleItemTitlesQuery.graphql"
        )),
        _ => None,
    }
}

async fn execute_action(
    call: Call,
    accept_json: bool,
    raw: RequestInfo,
    activity: Option<ActivitySlot>,
) -> Outcome {
    // `RequestContext::Generator.store_request_meta`: the operation name
    if let (Some(rc), Some(op)) = (call.ctx.request_context.as_ref(), call.params.get("operationName")) {
        rc.add_meta("on", op);
    }
    let cookie_header = raw
        .cookie
        .as_ref()
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    // 1. Auth gate matching `GraphQLController#require_auth?` + `require_user`.
    if call.ctx.login.is_none() {
        // When `graphql_persisted_queries` is enabled on the domain root account,
        // anonymous persisted queries in `manifest.json` bypass `require_user`.
        if let Some(pq_text) = call.params.get("operationName").and_then(persisted_query) {
            let env = flag_env(&call).await?;
            let root_target = Target::account(&env, call.ctx.domain_root_account.id)
                .await
                .map_err(raised::db_err)?;
            if env
                .feature_enabled(&root_target, "graphql_persisted_queries")
                .await
                .unwrap_or(false)
            {
                let in_app = call.ctx.session.as_ref().is_some_and(|s| s.session_id.is_some());
                let rc = call.ctx.request_context.clone();
                let out = execute_request(
                    call,
                    None,
                    cookie_header,
                    raw.fullpath,
                    in_app.then_some(pq_text),
                    activity,
                )
                .await?;
                return Ok(stamp_ge_meta(rc.as_ref(), out).await);
            }
        }
        // Without `Accept: application/json`, Rails redirects 302 to `/login`
        // and sets session cookies.
        if !accept_json {
            return login_redirect(&call, &raw);
        }
        return Ok(call.error(ApiError::Unauthenticated));
    }

    let login = call.ctx.login.as_ref().unwrap();
    let user_id = login.user.id;
    let rc = call.ctx.request_context.clone();
    let out = execute_request(call, Some(user_id), cookie_header, raw.fullpath, None, activity).await?;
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

async fn prep_page_view_missing_subject(
    call: &Call,
    variables: &Map<String, Value>,
) -> Result<Option<Response>, Fallback> {
    let Some(raw) = subject_param(call, variables) else { return Ok(None) };
    // Unlike the before action, find requires every supplied key.
    for key in raw.as_array().map(Vec::as_slice).unwrap_or(std::slice::from_ref(raw)) {
        if subject_row(call, key).await?.is_none() {
            return Ok(Some(call.error(ApiError::NotFound)));
        }
    }
    if raw.as_array().is_some_and(|a| !a.is_empty()) {
        return Err(Fallback::raised("NoMethodError", "undefined method 'shard' for nil".into()));
    }
    Ok(None)
}

async fn execute_request(
    call: Call,
    viewer_id: Option<i64>,
    cookie_header: Option<String>,
    fullpath: String,
    persisted_override: Option<&'static str>,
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
    let non_hash_vars = vars_param.filter(|p| matches!(p, Param::List(_) | Param::Num(_) | Param::Bool(true)));
    let variables = extract_variables(&call);
    if let Some(res) = subject_context(&call, &variables, activity).await? {
        return Ok(res);
    }
    let query = if let Some(pq) = persisted_override {
        pq.to_string()
    } else {
        match call.params.value("query") {
            Some(Param::Str(q)) if !q.trim().is_empty() => q.to_string(),
            Some(Param::Str(_)) => {
                if subject_op
                    && let Some(res) = prep_page_view_missing_subject(&call, &variables).await?
                {
                    return Ok(res);
                }
                return Ok(call.json(serde_json::json!({ "errors": [{ "message": "Unexpected end of document", "locations": [] }] })));
            }
            None | Some(Param::Null) => {
                if subject_op
                    && let Some(res) = prep_page_view_missing_subject(&call, &variables).await?
                {
                    return Ok(res);
                }
                return Ok(call.json(serde_json::json!({ "errors": [{ "message": "No query string was present" }] })));
            }
            Some(other) => {
                // write-safety: nothing has been written; Rails' 500
                return Err(Fallback::after_write(crate::after_write::RubyError {
                    class: "ArgumentError",
                    message: format!("Query string argument should be a String, got {} instead.", ruby_class(other)),
                }));
            }
        }
    };
    // params[:variables] || {} treats false as empty. Other non-hashes
    // fail when graphql-ruby indexes them by their first variable name.
    if let Some(raw) = non_hash_vars
        && async_graphql_parser::parse_query(&query).is_ok_and(|doc| {
            doc.operations.iter().any(|(_, op)| !op.node.variable_definitions.is_empty())
        })
    {
        // static validation runs before graphql-ruby reads the variables
        if !canvas_db::graphql_tuning::graphql_tuning_overridden(call.ctx.app.db.default_pool())
                .await
                .map_err(raised::db_err)?
            && let Some(body) = validate::errors(&query, None, None, validate::Tuning::DEFAULT)
        {
            return Ok(call.json(body));
        }
        return Err(match ruby_class(raw) {
            "TrueClass" => Fallback::raised("NoMethodError", "undefined method '[]' for true".into()),
            "Float" => Fallback::raised("NoMethodError", "undefined method '[]' for an instance of Float".into()),
            _ => Fallback::raised("TypeError", "no implicit conversion of String into Integer".into()),
        });
    }
    let op_name = call
        .params
        .get("operationName")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| doc::declared_operation_name(&query))
        .unwrap_or_default();

    // GraphqlController passes operationName to the persisted query
    // lookup and request hooks, but not to schema.execute.
    let op_name = if let Ok(doc) = async_graphql_parser::parse_query(&query) {
        use async_graphql_parser::types::DocumentOperations;
        match doc.operations {
            DocumentOperations::Multiple(ops) if ops.len() > 1 => {
                return Ok(call.json(serde_json::json!({"errors":[{"message":"An operation name is required"}]})));
            }
            DocumentOperations::Multiple(ops) => ops.keys().next().map(ToString::to_string).unwrap_or_default(),
            DocumentOperations::Single(_) if persisted_override.is_none() => String::new(),
            _ => op_name,
        }
    } else { op_name };
    let hash = doc::request_hash(&query);
    warm();
    if doc::is_known(&hash)
        && let Some(res) = variable_errors(&call, &query, &variables).await?
    {
        return Ok(res);
    }

    // graphql-ruby's QueryComplexity runs once the variables coerce
    if let Some(c) = exec::complexity::complexity(&query, &variables)
        && c > exec::complexity::MAX_COMPLEXITY
        && matches!(variables::coerce(&query, &variables), variables::Coerced::Valid)
    {
        // with the default tuning, every analyzer error at once (depth
        // before complexity), as static validation reports them
        if !canvas_db::graphql_tuning::graphql_tuning_overridden(call.ctx.app.db.default_pool())
            .await
            .map_err(raised::db_err)?
            && let Some(body) = validate::errors(&query, None, Some(&variables), validate::Tuning::DEFAULT)
        {
            return Ok(call.json(body));
        }
        let max = tuned_max_complexity(&call).await?;
        if c > max {
            let message = format!("Query has complexity of {c}, which exceeds max complexity of {max}");
            return Ok(call.json(serde_json::json!({"errors": [{"message": message}]})));
        }
    }
    let cursor_check = exec::cursors::may_rewrite(&query, &variables).then(|| (query.clone(), variables.clone()));

    // `set_time_zone`: `Types::DateTimeType` prints times in `Time.zone`
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let gql = GqlRequest {
        call,
        op_name,
        raw_query: query,
        doc_hash: hash,
        variables,
        user_id: viewer_id.unwrap_or(0),
        authenticated: viewer_id.is_some(),
        cookie_header,
        fullpath,
        incoming_query: None,
        projected_fields: None,
    };

    // 3. Per-operation dispatch (checks BOTH operationName and normalized
    // document hash), then any other document over the fields those
    // documents resolve.
    let out = helpers::with_time_zone(zone, async {
        match lookup(&gql.op_name, &gql.doc_hash, gql.authenticated) {
            Some(resolve) => resolve(&gql).await,
            None => run_projection(gql).await,
        }
    })
    .await;
    match cursor_check {
        Some((doc, vars)) => rewrite_cursors(out, &doc, &vars).await,
        None => out,
    }
}

/// The `graphql_tuning` plugin's `max_complexity`, when it is set.
async fn tuned_max_complexity(call: &Call) -> Result<i64, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    if let Some((true, Some(raw))) = canvas_db::gradebook_rows::plugin_setting_with_yaml(pool, "graphql_tuning")
        .await.map_err(raised::db_err)?
    {
        let settings = api::raised::yaml(&raw)?;
        if let Some(max) = settings.get("max_complexity").and_then(|v| {
            v.as_i64().or_else(|| v.as_str().map(api::paginate::ruby_to_i))
        }) {
            return Ok(max);
        }
    }
    Ok(exec::complexity::MAX_COMPLEXITY)
}

/// A resolver's 200 answer with graphql-ruby's errors for a cursor that
/// does not decode (`exec::cursors`).
async fn rewrite_cursors(out: Outcome, doc: &str, vars: &Map<String, Value>) -> Outcome {
    let res = out?;
    if res.status() != axum::http::StatusCode::OK {
        return Ok(res);
    }
    let (mut parts, body) = res.into_parts();
    // after the resolver ran: a mutation may have written
    let bytes = axum::body::to_bytes(body, usize::MAX).await.map_err(|_| Fallback::after_write("graphql: cursor body"))?;
    let rewritten = serde_json::from_slice::<Value>(&bytes).ok().and_then(|v| exec::cursors::rewrite(doc, vars, &v));
    let bytes = match rewritten {
        Some(v) => {
            parts.headers.remove(header::CONTENT_LENGTH);
            serde_json::to_vec(&v).unwrap_or_default().into()
        }
        None => bytes,
    };
    Ok(Response::from_parts(parts, axum::body::Body::from(bytes)))
}

/// Only a dispatcher miss can select another resolver. In particular a
/// resolver error, even one raised after writes, cannot trigger a retry.
async fn run_projection(mut gql: GqlRequest) -> Outcome {
    // An anonymous ad hoc query runs with no user: only the persisted
    // documents' resolvers answer for that viewer.
    let candidates = if gql.authenticated {
        doc::known_docs()
    } else {
        PERSISTED
            .iter()
            .filter_map(|op| persisted_query(op))
            .map(|text| (doc::request_hash(text), text.to_owned()))
            .collect()
    };
    let overridden = canvas_db::graphql_tuning::graphql_tuning_overridden(gql.call.ctx.app.db.default_pool())
        .await
        .map_err(raised::db_err)?;
    let limits = (!overridden).then_some(exec::Limits::DEFAULT);
    // Parsing, validation, analysis and the meta fields never read the
    // user: an anonymous ad hoc query (persisted-query flag on, outside
    // the app) gets them too.
    if let Some(limits) = limits
        && let Some(answer) = exec::meta::execute(&gql.raw_query, &gql.op_name, &gql.variables, limits)
    {
        if let Some(res) = variable_errors(&gql.call, &gql.raw_query, &gql.variables).await? {
            return Ok(res);
        }
        return Ok(gql.call.json(answer));
    }
    let Some(plan) = exec::plan(&gql.raw_query, &gql.op_name, &gql.variables, &candidates, limits)
        .and_then(|plan| Projection::new(plan, gql.authenticated)) else {
        if let Some(limits) = limits
            && let Some(outcome) = exec::roots::execute(&mut gql, limits, &candidates).await
        {
            return outcome;
        }
        // graphql-ruby parses, validates, coerces variables and analyzes the
        // query before it resolves any field: those errors are a 200
        // whatever the selection. `schema.execute` gets no operation name.
        if limits.is_some()
            && let Some(body) = validate::errors(&gql.raw_query, None, Some(&gql.variables), validate::Tuning::DEFAULT)
        {
            return Ok(gql.call.json(body));
        }
        if let Some(res) = variable_errors(&gql.call, &gql.raw_query, &gql.variables).await? {
            return Ok(res);
        }
        // No Rust resolver covers this document. Rails would answer it, but
        // Rails no longer runs: answer 500 with an ErrorReport naming the
        // unported field, so the gap is visible to operators.
        // write-safety: roots::execute returns None only during planning, before any resolver runs.
        return Err(Fallback::raised(
            "NotImplementedError",
            format!("GraphQL document outside the ported fields: {}", exec::why()),
        ));
    };
    // a projection of a known document is as valid as that document
    if let Some(res) = variable_errors(&gql.call, &gql.raw_query, &gql.variables).await? {
        return Ok(res);
    }
    match projected_answer(&mut gql, plan).await? {
        Ok((mut parts, body)) => {
            parts.headers.remove(header::CONTENT_LENGTH);
            Ok(Response::from_parts(parts, axum::body::Body::from(serde_json::to_vec(&body).unwrap_or_default())))
        }
        Err(response) => Ok(response),
    }
}

/// A mixed query can use a different registered document for each root.
/// Keep the request context and the original error locations across calls.
async fn projected_answer(
    gql: &mut GqlRequest,
    Projection { mut plan, resolve }: Projection,
) -> Result<Result<(axum::http::response::Parts, Value), Response>, Fallback> {
    let variables = plan.bindings.take().unwrap_or_else(|| gql.variables.clone());
    let original = std::mem::replace(&mut gql.variables, variables);
    std::mem::swap(&mut gql.op_name, &mut plan.known_op);
    std::mem::swap(&mut gql.doc_hash, &mut plan.known_hash);
    gql.incoming_query = Some(std::mem::replace(&mut gql.raw_query, std::mem::take(&mut plan.known_text)));
    gql.projected_fields = Some(std::mem::take(&mut plan.selected));
    let answer = resolve(gql).await;
    gql.raw_query = gql.incoming_query.take().expect("saved query");
    gql.projected_fields = None;
    gql.variables = original;
    std::mem::swap(&mut gql.op_name, &mut plan.known_op);
    std::mem::swap(&mut gql.doc_hash, &mut plan.known_hash);
    let res = answer?;
    if res.status() != axum::http::StatusCode::OK {
        return Ok(Err(res));
    }
    let (parts, body) = res.into_parts();
    // Reshaping a resolver's own answer can fail only on a Rust bug, after
    // the resolver ran: a mutation may have written, a query made lazy writes.
    let miss = Fallback::after_write;
    let bytes = axum::body::to_bytes(body, usize::MAX).await.map_err(|_| miss("graphql: projection body"))?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| miss("graphql: projection json"))?;
    let out = plan.reshape(&value).map_err(|m| miss(m.0))?;
    Ok(Ok((parts, out)))
}

/// graphql-ruby coerces variables before any resolver runs: answer its
/// errors for a document Rails validates as valid. Every resolver can then
/// trust each variable to fit its declared type (`variables` module).
async fn variable_errors(call: &Call, doc: &str, vars: &Map<String, Value>) -> Result<Option<Response>, Fallback> {
    let mut result = variables::coerce(doc, vars);
    if matches!(result, variables::Coerced::Errors(_)) {
        let pool = call.ctx.app.db.default_pool();
        if let Some((true, Some(raw))) = canvas_db::gradebook_rows::plugin_setting_with_yaml(pool, "graphql_tuning")
            .await.map_err(raised::db_err)?
        {
            let settings = api::raised::yaml(&raw)?;
            let limit = settings.get("validate_max_errors").and_then(|v| {
                v.as_i64().or_else(|| v.as_str().map(api::paginate::ruby_to_i))
            }).unwrap_or_default().max(0);
            result = variables::coerce_with_op(doc, None, vars, limit as usize);
        }
    }
    let errors = match result {
        variables::Coerced::Valid => return Ok(None),
        variables::Coerced::Errors(errors) => errors,
        variables::Coerced::DateTypeError(kind) => return Err(variables::date_type_error(kind)),
    };
    if let Some(response) = prep_page_view_missing_subject(call, vars).await? {
        return Ok(Some(response));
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
        ops_w30::warm();
        ops_w31_gradebook::warm();
        ops_w31_assignments::warm();
    });
}

/// Lookup is synchronous. The returned closure has no request lifetime,
/// so all operations can be matched before a resolver sees any input.
#[derive(Clone, Copy)]
struct Operation<'a> {
    op_name: &'a str,
    doc_hash: &'a str,
}

type Answer<'a> = std::pin::Pin<Box<dyn std::future::Future<Output = Outcome> + Send + 'a>>;
type Resolver = Box<dyn for<'a> FnOnce(&'a GqlRequest) -> Answer<'a> + Send + Sync>;

fn lookup(op_name: &str, doc_hash: &str, authenticated: bool) -> Option<Resolver> {
    let key = Operation { op_name, doc_hash };
    if !authenticated {
        persisted_query(op_name)?;
        return ops_modules::lookup(key)
            .or_else(|| ops_extra::lookup(key))
            .or_else(|| ops_batch2::lookup(key))
            .or_else(|| ops_batch3::lookup(key));
    }
    introspection::lookup(key)
        .or_else(|| ops_w12_outcomes::lookup(key))
        .or_else(|| ops_w12_writes::lookup(key))
        .or_else(|| ops_w12_inbox::lookup(key))
        .or_else(|| ops_w13::lookup(key))
        .or_else(|| ops_w16_notif::lookup(key))
        .or_else(|| ops_w16_mentions::lookup(key))
        .or_else(|| ops_reads::lookup(key))
        .or_else(|| ops_modules::lookup(key))
        .or_else(|| ops_discussions::lookup(key))
        .or_else(|| ops_extra::lookup(key))
        .or_else(|| ops_batch2::lookup(key))
        .or_else(|| ops_batch3::lookup(key))
        .or_else(|| ops_dashboard::lookup(key))
        .or_else(|| ops_grading::lookup(key))
        .or_else(|| ops_inbox_outcomes::lookup(key))
        .or_else(|| ops_wave6::lookup(key))
        .or_else(|| ops_wave7::lookup(key))
        .or_else(|| ops_wave10::lookup(key))
        .or_else(|| ops_people::lookup(key))
        .or_else(|| ops_w30::lookup(key))
        .or_else(|| ops_w31_gradebook::lookup(key))
        .or_else(|| ops_w31_assignments::lookup(key))
}

struct Projection {
    plan: exec::Plan,
    resolve: Resolver,
}

impl Projection {
    fn new(plan: exec::Plan, authenticated: bool) -> Option<Self> {
        let resolve = lookup(&plan.known_op, &plan.known_hash, authenticated)?;
        Some(Self { plan, resolve })
    }
}

#[cfg(test)]
#[test]
fn every_registered_document_has_a_resolver() {
    warm();
    let _ = lookup("IntrospectionQuery", "", true);
    let documents = doc::known_docs();
    assert!(!documents.is_empty());
    for (hash, text) in documents {
        let op = doc::declared_operation_name(&text).unwrap_or_default();
        assert!(lookup(&op, &hash, true).is_some(), "{op} {hash}");
    }
    for op in ["GetCourseStudentQuery", "GetModulesStudentQuery", "GetModulesQuery", "GetModuleItemsQuery", "GetModuleItemsStudentQuery", "GetModuleItemTitlesQuery"] {
        let hash = doc::request_hash(persisted_query(op).unwrap());
        assert!(lookup(op, &hash, false).is_some(), "{op}");
    }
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
