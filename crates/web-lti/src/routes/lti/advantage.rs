//! `Lti::IMS::Concerns::LtiServices` and `AdvantageServices`: the LTI
//! Advantage access token (`AdvantageAccessToken`, validated as
//! `AdvantageAccessTokenRequestHelper.token_info` does), then the developer
//! key, scope, account binding, context and tool checks, in the
//! controllers' `before_action` order.

pub use canvas_web_core::routes::lti::advantage::*;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_db::lti_rows::{self as db, CourseRow, ExternalToolRow};
use canvas_flags::{Env as FlagEnv, Target};
use serde_json::{Value, json};
use super::ims_services::ServiceCall;
use crate::api::{Fallback, Param};

/// `permit` drops arrays and hashes before the string column casts the scalar.
pub(super) fn permitted_string(p: &Param) -> Option<Option<String>> {
    match p {
        Param::List(_) | Param::Hash(_) => None,
        Param::Num(_) => Some(Some(p.ruby_to_s())),
        _ => Some(super::reg_services::ar_string(&p.to_json())),
    }
}

/// ActiveRecord treats an array in a string predicate as an IN list.
pub(super) fn string_filter(param: &Param) -> Result<Vec<String>, Fallback> {
    let values = match param {
        Param::List(v) => v.as_slice(),
        p => std::slice::from_ref(p),
    };
    values.iter().map(|p| match p {
        Param::Hash(_) => Err(Fallback::raised("TypeError", "can't quote ActionController::Parameters".into())),
        Param::List(_) => Err(Fallback::raised("TypeError", "can't quote Array".into())),
        Param::Bool(b) => Ok(if *b { "t" } else { "f" }.into()),
        _ => Ok(p.ruby_to_s()),
    }).collect()
}

/// `AuthenticationMethods.access_token(request)`: the Bearer header, else
/// the `access_token` param.
pub(crate) fn raw_token<'a>(authorization: Option<&'a str>, param: Option<&'a str>) -> Option<&'a str> {
    match authorization.and_then(|a| a.split_once(' ')) {
        Some(("Bearer", t)) => Some(t),
        _ => param.filter(|p| !p.is_empty()),
    }
}

/// `render_error(message, status)`
pub(crate) fn render_error(status: StatusCode, kind: &str, message: &str) -> Response {
    let body = json!({ "errors": { "type": kind, "message": message } });
    let mut res = axum::response::IntoResponse::into_response((status, body.to_string()));
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json; charset=utf-8"));
    res
}

/// `ActiveRecord::RecordNotFound` rescued for the API.
pub(crate) fn not_found() -> Response {
    let mut res = axum::response::IntoResponse::into_response((
        StatusCode::NOT_FOUND,
        json!({ "errors": [{ "message": "The specified resource does not exist." }] }).to_string(),
    ));
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json; charset=utf-8"));
    res
}

/// What the checks found, for the action.
pub(crate) struct Advantage {
    pub dk_global: i64,
    pub course: CourseRow,
    pub tool: ExternalToolRow,
    pub site_admin: Option<i64>,
}

/// `verify_access_token`, `verify_developer_key` and `verify_access_scope`
/// (`LtiServices`): the token's developer key.
pub(crate) struct AuthedKey {
    pub dk_global: i64,
    pub key: canvas_db::dev_keys_store::Key,
}

pub(crate) async fn authenticate(
    call: &ServiceCall,
    scopes_ok: impl Fn(&[String]) -> bool,
) -> Result<Result<AuthedKey, Response>, Fallback> {
    let pool = &call.pool;
    let Some(raw) = raw_token(call.authorization.as_deref(), call.params.get("access_token")) else {
        return Ok(Err(render_error(StatusCode::UNAUTHORIZED, "unauthorized", "Missing access token")));
    };
    let token = match validate(raw, &call.scheme, &call.host_with_port, call.clock.now()) {
        Ok(t) => t,
        Err(e) => {
            // `handled_error`: `ErrorReport.log_exception(nil, e)` unless `Rails.env.production?`
            if crate::dynamic_settings::rails_env(call.app.test_mode) != "production" {
                let (category, message) = &e.report;
                // write-safety: the 401 below answers; nothing runs after this write
                log_exception(pool, category, message, call.clock.now().naive_utc()).await?;
            }
            return Ok(Err(render_error(StatusCode::UNAUTHORIZED, "unauthorized", &e.api_message)));
        }
    };
    let shard = canvas_db::default_shard_id(pool).await?;
    // `DeveloperKey.find_cached(access_token.client_id)`, `active?`
    let dk_global = match &token.client_id {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    };
    let key = match dk_global {
        Some(g) => canvas_db::dev_keys_store::find(pool, g % canvas_core::id::IDS_PER_SHARD).await?,
        None => None,
    };
    // the IMS services never run `get_context`: no `@context` meta in a report
    crate::after_write::note_no_context();
    // `verify_developer_key`: the `dk` meta header for any key found
    if let (Some(k), Some(rc)) = (&key, &call.request_context) {
        rc.add_meta("dk", shard * canvas_core::id::IDS_PER_SHARD + k.id);
    }
    let Some(key) = key.filter(|k| k.workflow_state == "active") else {
        return Ok(Err(render_error(StatusCode::UNAUTHORIZED, "unauthorized", "Unknown or inactive Developer Key")));
    };
    let dk_global = shard * canvas_core::id::IDS_PER_SHARD + key.id;
    if !scopes_ok(&token.scopes) {
        return Ok(Err(render_error(StatusCode::UNAUTHORIZED, "unauthorized", "Insufficient permissions")));
    }
    Ok(Ok(AuthedKey { dk_global, key }))
}

/// `developer_key.usable_in_context?(context)` for a context in
/// `account_id`'s chain under `root_account_id`.
pub(crate) async fn usable_in(call: &ServiceCall, key: &canvas_db::dev_keys_store::Key, account_id: i64, root_account_id: i64) -> Result<bool, Fallback> {
    let pool = &call.pool;
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let flags = FlagEnv {
        pool,
        registry: &call.app.flags,
        site_admin_id: site_admin,
        domain_root_account_id: call.domain_root_account_id.or(Some(root_account_id)),
        local: call.app.test_mode,
    };
    let root_target = Target::account(&flags, root_account_id).await?;
    if super::authorize::dev_key_test_cluster_blocked(pool, key.test_cluster_only).await? {
        return Ok(false);
    }
    Ok(if key.is_lti_key && flags.feature_enabled(&root_target, "lti_deactivate_registrations").await? {
        match key.lti_registration_id {
            Some(id) => canvas_db::dev_keys_lti::registration(pool, id).await?.is_some_and(|r| r.workflow_state == "active"),
            None => false,
        }
    } else {
        let chain = db::account_chain(pool, account_id).await?;
        let root_first: Vec<i64> = chain.iter().rev().map(|a| a.id).collect();
        let binding = canvas_db::dev_keys_store::binding_for(pool, key, site_admin.unwrap_or(0), &root_first).await?;
        binding.is_some_and(|b| b.workflow_state == "on")
    })
}

/// `before_action :verify_access_token, :verify_developer_key,
/// :verify_access_scope, :verify_active_in_account, :verify_context,
/// :verify_tool` for a course's service. `Err(response)` is the error Rails
/// renders.
pub(crate) async fn authorize(
    call: &ServiceCall,
    raw_course_id: &str,
    scopes_ok: impl Fn(&[String]) -> bool,
) -> Result<Result<Advantage, Response>, Fallback> {
    let pool = &call.pool;
    let AuthedKey { dk_global, key } = match authenticate(call, scopes_ok).await? {
        Ok(k) => k,
        Err(res) => return Ok(Err(res)),
    };
    // `Course.find(params[:course_id])`
    let Some(course_id) = crate::api::find::find_id(raw_course_id)? else {
        return Ok(Err(not_found()));
    };
    let Some(course) = db::find_course(pool, course_id).await? else {
        return Ok(Err(not_found()));
    };
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    if !usable_in(call, &key, course.account_id, course.root_account_id).await? {
        return Ok(Err(render_error(StatusCode::UNAUTHORIZED, "unauthorized", "Invalid Developer Key")));
    }
    if course.workflow_state == "deleted" {
        return Ok(Err(render_error(StatusCode::NOT_FOUND, "not_found", "Context is deleted or not found")));
    }
    let tool = match find_tool(call, key.id, Some(course.id), course.account_id, course.root_account_id).await? {
        Ok(t) => t,
        Err(res) => return Ok(Err(res)),
    };
    Ok(Ok(Advantage { dk_global, course, tool, site_admin }))
}

/// `verify_tool`: `Lti::ContextToolFinder.new(context, base_scope:
/// order(:id).where(developer_key:)).all_tools_scope_union.take` for a
/// course (`course_id`) or an account context in `account_id`'s chain.
pub(crate) async fn find_tool(
    call: &ServiceCall,
    key_id: i64,
    course_id: Option<i64>,
    account_id: i64,
    root_account_id: i64,
) -> Result<Result<ExternalToolRow, Response>, Fallback> {
    let pool = &call.pool;
    let chain = db::account_chain(pool, account_id).await?;
    let account_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    let courses: Vec<i64> = course_id.into_iter().collect();
    let mut tools: Vec<ExternalToolRow> = db::list_active_tools_for_contexts(pool, &courses, &account_ids, &[])
        .await?
        .into_iter()
        .filter(|t| t.developer_key_id == Some(key_id))
        .collect();
    if root_flag(call, root_account_id, "lti_registrations_next").await? {
        let paths = super::lti_apps::context_control_paths(&account_ids, course_id);
        let available = db::context_control_available_deployment_ids(pool, &paths).await?;
        tools.retain(|t| t.lti_version == "1.1" || available.contains(&t.id));
    }
    // The base scope orders by id, including across course and
    // inherited account deployments on the same shard.
    Ok(tools.into_iter().min_by_key(|t| t.id).ok_or_else(|| {
        render_error(StatusCode::UNAUTHORIZED, "unauthorized", "Access Token not linked to a Tool associated with this Context")
    }))
}

/// A tool found by its id param (`ContextExternalTool.active`) and its
/// own context, which tool-scoped services use as theirs.
pub(crate) struct ToolContext {
    pub tool: ExternalToolRow,
    pub course_id: Option<i64>,
    /// `related_account`: the account, or the course's account
    pub account_id: i64,
    pub root_account_id: i64,
    pub deleted: bool,
    pub lti_context_id: Option<String>,
}

pub(crate) async fn tool_context(call: &ServiceCall, raw_tool_id: &str) -> Result<Option<ToolContext>, Fallback> {
    let pool = &call.pool;
    // `Lti::ToolFinder.find(id, scope: ContextExternalTool.active)` (`find_by`
    // in the EULA controller): `find`'s ids either way
    let Some(tool_id) = crate::api::find::find_id(raw_tool_id)? else {
        return Ok(None);
    };
    let Some(tool) = db::find_external_tool(pool, tool_id).await?.filter(|t| !matches!(t.workflow_state.as_str(), "deleted" | "disabled")) else {
        return Ok(None);
    };
    // A dangling polymorphic context gives usable_in_context?(nil).
    // account_binding_for returns nil before looking for a binding.
    let missing = || ToolContext {
        tool: tool.clone(), course_id: None, account_id: 0, root_account_id: 0, deleted: true, lti_context_id: None,
    };
    let (course_id, account_id, root_account_id, deleted, lti_context_id) = match (tool.context_type.as_deref(), tool.context_id) {
        (Some("Course"), Some(id)) => {
            let Some(c) = db::find_course(pool, id).await? else { return Ok(Some(missing())) };
            (Some(id), c.account_id, c.root_account_id, c.workflow_state == "deleted", c.lti_context_id)
        }
        (Some("Account"), Some(id)) => {
            let Some(a) = db::find_account(pool, id).await? else { return Ok(Some(missing())) };
            let root = if a.is_root() { a.id } else { a.root_account_id.unwrap_or(a.id) };
            (None, a.id, root, a.workflow_state == "deleted", a.lti_context_id)
        }
        (Some("Group"), Some(id)) => {
            let Some(g) = db::find_group(pool, id).await? else { return Ok(Some(missing())) };
            (None, g.account_id, g.root_account_id, g.workflow_state == "deleted", None)
        }
        (_, None) | (None, _) => return Ok(Some(missing())),
        (Some(class), _) => return Err(Fallback::raised("NameError", format!("uninitialized constant {class}"))),
    };
    Ok(Some(ToolContext { tool, course_id, account_id, root_account_id, deleted, lti_context_id }))
}

/// `verify_active_in_account` and `verify_context` for a tool's context.
pub(crate) async fn verify_tool_context(call: &ServiceCall, key: &AuthedKey, t: &ToolContext) -> Result<Option<Response>, Fallback> {
    if t.account_id == 0 || !usable_in(call, &key.key, t.account_id, t.root_account_id).await? {
        return Ok(Some(render_error(StatusCode::UNAUTHORIZED, "unauthorized", "Invalid Developer Key")));
    }
    if t.deleted {
        return Ok(Some(render_error(StatusCode::NOT_FOUND, "not_found", "Context is deleted or not found")));
    }
    Ok(None)
}

/// `root_account.feature_enabled?(flag)`
pub(crate) async fn root_flag(call: &ServiceCall, root_account_id: i64, flag: &str) -> Result<bool, Fallback> {
    let pool = &call.pool;
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let flags = FlagEnv {
        pool,
        registry: &call.app.flags,
        site_admin_id: site_admin,
        domain_root_account_id: call.domain_root_account_id.or(Some(root_account_id)),
        local: call.app.test_mode,
    };
    let target = Target::account(&flags, root_account_id).await?;
    Ok(flags.feature_enabled(&target, flag).await?)
}

/// `any_of(*scopes)`
pub(crate) fn any_of<'a>(wanted: &'a [&'a str]) -> impl Fn(&[String]) -> bool + 'a {
    move |have| wanted.iter().any(|w| have.iter().any(|h| h == w))
}

/// `all_of(*scopes)`
pub(crate) fn all_of<'a>(wanted: &'a [&'a str]) -> impl Fn(&[String]) -> bool + 'a {
    move |have| wanted.iter().all(|w| have.iter().any(|h| h == w))
}

/// `ErrorReport.log_exception(nil, e)` outside a request's error context:
/// category, message, the `exception_message`/`hostname`/`pid` data, the
/// unknown email. The backtrace is Ruby's and stays empty.
pub(super) async fn log_exception(pool: &canvas_db::PgPool, category: &str, message: &str, now: chrono::NaiveDateTime) -> Result<(), Fallback> {
    use canvas_core::yaml::Value as Y;
    let data = canvas_core::yaml::encode(&Y::Hash(vec![
        (Y::Str("exception_message".into()), Y::Str(message.into())),
        (Y::Str("hostname".into()), Y::Str(std::fs::read_to_string("/etc/hostname").map(|s| s.trim().to_string()).unwrap_or_default())),
        (Y::Str("pid".into()), Y::Int(std::process::id().into())),
    ]));
    canvas_db::lti_ags::insert_error_report(pool, category, message, &crate::api::error_report::unknown_email(), &data, now).await?;
    Ok(())
}
