//! `Lti::AccountExternalToolsController#index` and `#show`: the Advantage
//! checks for the active account with the `lti_context_id` in the path,
//! then `external_tool_json` over `Lti::ContextToolFinder.all_tools_for`.
//! `create` (`new_external_tool`) and `destroy` (`tool.destroy`) run the
//! tool's model callbacks; they stay on Rails.

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_db::lti_rows::{self as db, AccountRow, ExternalToolRow};

use super::advantage::{self, AuthedKey, all_of, not_found, render_error};
use super::ags_line_items::{cache_headers, json_with};
use super::ims_services::{ServiceCall, serve_lti_service};
use super::settings::{ToolJsonOpts, account_chain_i64_list, deployment_id, external_tool_json, valid_placements};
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
        return Err(Fallback("account external tools context not found"));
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
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id).ok_or(Fallback("site admin account"))?;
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
    for t in tools {
        if db::has_estimated_duration(pool, t.id).await? {
            return Err(Fallback("external_tool estimated_duration"));
        }
        // the tool's context is an account in the chain; its opaque id is read, never saved here
        let opaque = match (t.context_type.as_deref(), t.context_id) {
            (Some("Account"), Some(id)) => chain.iter().find(|a| a.id == id).and_then(|a| a.lti_context_id.clone()),
            _ => None,
        };
        let opaque = opaque.ok_or(Fallback("account external tools context without lti_context_id"))?;
        let opts = ToolJsonOpts {
            valid_placements: &placements,
            allow_membership_flag,
            rce_favorite_ids: rce_favs.as_deref(),
            top_nav_favorite_ids: top_nav_favs.as_deref(),
            tool_placements: tool_placements.get(&t.id).map(Vec::as_slice).unwrap_or(&[]),
            shard_id,
            deployment_id: deployment_id(t.id, &opaque),
            lti_registrations_templates_flag,
        };
        out.push(external_tool_json(t, &opts)?);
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
    let mut res = json_with(StatusCode::OK, &serde_json::Value::Array(body), MIME_TYPE);
    // `account_external_tools_index_path`: a path, not a URL
    let link = page.link_header(&format!("/api/lti/accounts/{raw_ctx}/external_tools"), &call.params);
    res.headers_mut().insert(header::LINK, HeaderValue::from_str(&link).map_err(|_| Fallback("link header"))?);
    Ok(res)
}

async fn show_action(call: &ServiceCall, raw_ctx: &str, raw_tool: &str) -> Result<Response, Fallback> {
    let (account, tools) = match checked(call, raw_ctx, "show").await? {
        Ok(x) => x,
        Err(res) => return Ok(res),
    };
    let shard = call.default_shard().await?;
    let Ok(tool_id) = call.local_id(raw_tool, shard) else {
        return Err(Fallback("account external tools non-numeric tool id"));
    };
    let Some(tool) = tools.into_iter().find(|t| t.id == tool_id) else {
        return Ok(not_found());
    };
    let mut body = serialize(call, &account, &[tool]).await?;
    Ok(json_with(StatusCode::OK, &body.remove(0), MIME_TYPE))
}
