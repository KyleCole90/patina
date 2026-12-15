//! `Lti::AccountExternalToolsController#index` and `#show`: the Advantage
//! checks for the active account with the `lti_context_id` in the path,
//! then `external_tool_json` over `Lti::ContextToolFinder.all_tools_for`.
//! `create` (`new_external_tool`) and `destroy` (`tool.destroy`) run the
//! tool's model callbacks.

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_core::id::IDS_PER_SHARD;
use canvas_db::lti_rows::{self as db, AccountRow, ExternalToolRow};
use serde_json::{Value, json};

use super::advantage::{self, AuthedKey, all_of, not_found, render_error};
use super::ags_line_items::{cache_headers, json_with};
use super::ims_services::{ServiceCall, serve_lti_service};
use super::settings::{
    ToolJsonOpts, account_chain_i64_list, deployment_id,
    external_tool_json, parse_settings, valid_placements,
};
use crate::AppState;
use crate::api::{Fallback, Page};

const PREFIX: &str = "https://canvas.instructure.com/lti/account_external_tools/scope/";
const MIME_TYPE: &str = "application/vnd.canvas.contextexternaltools+json; charset=utf-8";

pub async fn index(State(app): State<AppState>, Path(account_id): Path<String>, req: Request) -> Response {
    cache_headers(serve_lti_service(app, req, move |call| async move { index_action(&call, &account_id).await }).await)
}

pub async fn show(State(app): State<AppState>, Path((account_id, tool_id)): Path<(String, String)>, req: Request) -> Response {
    cache_headers(serve_lti_service(app, req, move |call| async move { show_action(&call, &account_id, &tool_id).await }).await)
}

pub async fn create(State(app): State<AppState>, Path(account_id): Path<String>, req: Request) -> Response {
    cache_headers(serve_lti_service(app, req, move |call| async move { create_action(&call, &account_id).await }).await)
}

pub async fn destroy(State(app): State<AppState>, Path((account_id, tool_id)): Path<(String, String)>, req: Request) -> Response {
    cache_headers(serve_lti_service(app, req, move |call| async move { destroy_action(&call, &account_id, &tool_id).await }).await)
}

/// The checks, then the context's tools (`all_tools_for`, name then id).
async fn checked(call: &ServiceCall, raw_ctx: &str, scope: &str) -> Result<Result<(AccountRow, Vec<ExternalToolRow>), Response>, Fallback> {
    let pool = &call.pool;
    let wanted = format!("{PREFIX}{scope}");
    let key: AuthedKey = match advantage::authenticate(call, all_of(&[wanted.as_str()])).await? {
        Ok(k) => k,
        Err(res) => return Ok(Err(res)),
    };
    // `Account.active.find_by(lti_context_id: params[:account_id])`
    let account = match canvas_db::lti_ags::context_by_lti_context_id(pool, "accounts", raw_ctx).await? {
        Some(id) => db::find_account(pool, id).await?.filter(|a| a.workflow_state != "deleted"),
        None => None,
    };
    let Some(account) = account else {
        return Ok(Err(render_error(StatusCode::UNAUTHORIZED, "unauthorized", "Invalid Developer Key")));
    };
    let root = if account.is_root() { account.id } else { account.root_account_id.unwrap_or(account.id) };
    if !advantage::usable_in(call, &key.key, account.id, root).await? {
        return Ok(Err(render_error(StatusCode::UNAUTHORIZED, "unauthorized", "Invalid Developer Key")));
    }
    if let Err(res) = advantage::find_tool(call, key.key.id, None, account.id, root).await? {
        return Ok(Err(res));
    }
    let chain = db::account_chain(pool, account.id).await?;
    let account_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    let mut tools = db::list_active_tools_for_contexts(pool, &[], &account_ids, &[]).await?;
    if advantage::root_flag(call, root, "lti_registrations_next").await? && tools.iter().any(|t| t.lti_version != "1.1") {
        let paths = super::lti_apps::context_control_paths(&account_ids, None);
        let available = db::context_control_available_deployment_ids(pool, &paths).await?;
        tools.retain(|t| t.lti_version == "1.1" || available.contains(&t.id));
    }
    Ok(Ok((account, tools)))
}

/// `external_tool_json(tool, context, nil, nil)` for each tool.
async fn serialize(call: &ServiceCall, account: &AccountRow, tools: &[ExternalToolRow]) -> Result<Vec<serde_json::Value>, Fallback> {
    let pool = &call.pool;
    let root = if account.is_root() { account.id } else { account.root_account_id.unwrap_or(account.id) };
    let site_admin = crate::site_admin::id_at(&call.app, call.now_naive()).await?;
    let placements = valid_placements(
        advantage::root_flag(call, site_admin, "conference_selection_lti_placement").await?,
        advantage::root_flag(call, root, "lti_asset_processor").await?,
        advantage::root_flag(call, root, "lti_asset_processor_discussions").await?,
        advantage::root_flag(call, root, "top_navigation_placement").await?,
    );
    let allow_membership_flag = advantage::root_flag(call, root, "membership_service_for_lti_tools").await?;
    let lti_registrations_templates_flag = advantage::root_flag(call, root, "lti_registrations_templates").await?;
    let chain = db::account_chain(pool, account.id).await?;
    let rce_favs = account_chain_i64_list(&chain, "rce_favorite_tool_ids");
    let top_nav_favs = account_chain_i64_list(&chain, "top_nav_favorite_tool_ids");
    let ids: Vec<i64> = tools.iter().map(|t| t.id).collect();
    let mut tool_placements: HashMap<i64, Vec<String>> = HashMap::new();
    for (tid, p) in db::placements_for_tools(pool, &ids).await? {
        tool_placements.entry(tid).or_default().push(p);
    }
    let shard_id = call.default_shard().await?;
    let mut out = Vec::with_capacity(tools.len());
    let mut pending = HashMap::new();
    for t in tools {
        let ctx = chain.iter().find(|a| Some(a.id) == t.context_id)
            .ok_or_else(|| Fallback::nil_method("lti_context_id"))?;
        let opaque = match &ctx.lti_context_id {
            Some(id) => id,
            None => pending.entry(ctx.id).or_insert_with(|| {
                super::account_opaque_id(shard_id * IDS_PER_SHARD + ctx.id, call.app.encryption_keys.current())
            }),
        };
        let opts = ToolJsonOpts {
            valid_placements: &placements,
            allow_membership_flag,
            rce_favorite_ids: rce_favs.as_deref(),
            top_nav_favorite_ids: top_nav_favs.as_deref(),
            tool_placements: tool_placements.get(&t.id).map(Vec::as_slice).unwrap_or(&[]),
            shard_id,
            deployment_id: deployment_id(t.id, opaque),
            lti_registrations_templates_flag,
        };
        out.push(external_tool_json(t, &opts, &parse_settings(t.settings.as_deref())?));
    }
    for (id, opaque) in pending {
        db::set_account_lti_context_id(pool, id, &opaque, call.now_naive()).await.map_err(Fallback::after_write)?;
    }
    Ok(out)
}

async fn index_action(call: &ServiceCall, raw_ctx: &str) -> Result<Response, Fallback> {
    let (account, tools) = match checked(call, raw_ctx, "list").await? {
        Ok(x) => x,
        Err(res) => return Ok(res),
    };
    let Some(page) = Page::from_params(&call.params, tools.len()) else {
        return Ok(not_found());
    };
    let body = serialize(call, &account, page.slice(&tools)).await?;
    let res = json_with(StatusCode::OK, &serde_json::Value::Array(body), MIME_TYPE);
    // `account_external_tools_index_path`: a path, not a URL
    let link = page.link_header(&format!("/api/lti/accounts/{raw_ctx}/external_tools"), &call.params);
    Ok(crate::api::with_link(res, &link))
}

async fn show_action(call: &ServiceCall, raw_ctx: &str, raw_tool: &str) -> Result<Response, Fallback> {
    let (account, tools) = match checked(call, raw_ctx, "show").await? {
        Ok(x) => x,
        Err(res) => return Ok(res),
    };
    // `tools.active.find(params["external_tool_id"])`
    let tool_id = crate::api::find::find_id(raw_tool)?;
    let Some(tool) = tools.into_iter().find(|t| Some(t.id) == tool_id) else {
        return Ok(not_found());
    };
    let mut body = serialize(call, &account, &[tool]).await?;
    Ok(json_with(StatusCode::OK, &body.remove(0), MIME_TYPE))
}

async fn create_action(call: &ServiceCall, raw_ctx: &str) -> Result<Response, Fallback> {
    let (account, _) = match checked(call, raw_ctx, "create").await? {
        Ok(x) => x,
        Err(res) => return Ok(res),
    };
    let pool = &call.pool;
    let shard = call.default_shard().await?;
    let Some(raw_cid) = call.params.get("client_id").filter(|s| !s.trim().is_empty()) else {
        return Ok(not_found());
    };
    let dk_id = call.local_id(raw_cid, shard)?;
    let Some(target_dk) = canvas_db::dev_keys_store::find(pool, dk_id).await?.filter(|k| k.workflow_state != "deleted") else {
        return Ok(not_found());
    };
    let root = if account.is_root() { account.id } else { account.root_account_id.unwrap_or(account.id) };
    if !advantage::usable_in(call, &target_dk, account.id, root).await? {
        return Ok(super::service_gates::head_unauthorized());
    }
    if advantage::root_flag(call, root, "lock_lti_registrations").await?
        && let Some(reg_id) = target_dk.lti_registration_id
        && canvas_db::lti_rows::registration_locks_deploying(pool, reg_id).await?
    {
        return Ok(json_with(
            StatusCode::FORBIDDEN,
            &json!({ "errors": [{ "message": "This app has been locked by an administrator and cannot be installed via client ID." }] }),
            MIME_TYPE,
        ));
    }
    use super::reg_services as services;
    let reg_id = target_dk.lti_registration_id.ok_or_else(|| Fallback::nil_method("new_external_tool"))?;
    let reg = canvas_db::lti_gates_rows::find_registration(pool, reg_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let site_admin = crate::site_admin::id_at(&call.app, call.now_naive()).await?;
    let app_id = services::install_app_id(pool, site_admin, reg_id, reg.account_id, root,
        advantage::root_flag(call, root, "lti_registrations_templates")).await?;
    let target = services::DeployContext::Account { id: account.id, root_account_id: root };
    let plan = match services::prepare_registration_deployment(pool, site_admin, &reg, app_id, target, None).await? {
        Ok(plan) => plan,
        Err(errors) => return Ok(call.json(StatusCode::BAD_REQUEST, Value::Object(errors))),
    };
    if call.params.value("verify_uniqueness").is_some_and(|p| !p.blank() && *p != crate::api::Param::Bool(false))
        && super::external_tools::duplicate(pool, None, account.id, plan.url.as_deref(), plan.domain.as_deref()).await?
    {
        return Ok(call.json(StatusCode::BAD_REQUEST, super::external_tools::duplicate_errors()));
    }
    let id = services::save_deployment(pool, &plan, None, call.now_naive(), call.app.test_mode).await?;
    let tool = db::find_external_tool(pool, id).await.map_err(Fallback::after_write)?.ok_or(Fallback::AFTER_WRITE)?;
    let mut body = serialize(call, &account, &[tool]).await.map_err(Fallback::after_write)?;
    Ok(json_with(StatusCode::OK, &body.remove(0), MIME_TYPE))
}

async fn destroy_action(call: &ServiceCall, raw_ctx: &str, raw_tool: &str) -> Result<Response, Fallback> {
    let (account, tools) = match checked(call, raw_ctx, "destroy").await? {
        Ok(x) => x,
        Err(res) => return Ok(res),
    };
    let tool_id = crate::api::find::find_id(raw_tool)?;
    let Some(tool) = tools.into_iter().find(|t| Some(t.id) == tool_id) else {
        return Ok(not_found());
    };
    let plan = match super::deployment_writes::prepare_tool_destroy(&tool)? {
        Ok(plan) => plan,
        Err(invalid) => return Ok(call.json(StatusCode::UNPROCESSABLE_ENTITY, invalid.to_hash())),
    };
    let shard = call.default_shard().await?;
    super::context_controls::invalidate_tool_cache(&call.pool, call.app.test_mode, shard, &[tool.id]).await?;
    let now = call.now_naive();
    let mut tx = call.pool.begin().await?;
    super::deployment_writes::write_tool_destroy(&mut tx, &plan, now).await?;
    tx.commit().await.map_err(Fallback::after_write)?;
    db::touch_context(&call.pool, "Account", tool.context_id.unwrap_or(account.id), now).await.map_err(Fallback::after_write)?;
    let deleted = db::find_external_tool(&call.pool, tool.id).await.map_err(Fallback::after_write)?.ok_or(Fallback::AFTER_WRITE)?;
    let mut body = serialize(call, &account, &[deleted]).await.map_err(Fallback::after_write)?;
    Ok(json_with(StatusCode::OK, &body.remove(0), MIME_TYPE))
}
