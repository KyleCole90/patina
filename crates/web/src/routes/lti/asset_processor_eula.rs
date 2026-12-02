//! `Lti::IMS::AssetProcessorEulaController`: a tool's EULA acceptances.
//! `validate_tool_id` and the `lti_asset_processor` flag run before the
//! token checks; the context is the tool's own. `update_tool_eula` falls
//! back: `tool.update!` runs the tool's save callbacks (defaults, identity
//! hash, context touch, caches).

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use canvas_db::lti_ags as rows;
use chrono::{DateTime, Utc};
use serde_json::json;

use super::advantage::{self, AuthedKey, ToolContext, all_of, render_error};
use super::ags_line_items::cache_headers;
use super::ims_services::{ServiceCall, serve_lti_service};
use crate::AppState;
use crate::api::{Fallback, Param};

const EULA_USER: &str = "https://purl.imsglobal.org/spec/lti/scope/eula/user";

pub async fn create_acceptance(State(app): State<AppState>, Path(tool_id): Path<String>, req: Request) -> Response {
    cache_headers(serve_lti_service(app, req, move |call| async move { create_action(&call, &tool_id).await }).await)
}

pub async fn delete_acceptances(State(app): State<AppState>, Path(tool_id): Path<String>, req: Request) -> Response {
    cache_headers(serve_lti_service(app, req, move |call| async move { delete_action(&call, &tool_id).await }).await)
}

/// The before_actions shared by the user actions, in order.
async fn check(call: &ServiceCall, raw_tool_id: &str) -> Result<Result<(AuthedKey, ToolContext), Response>, Fallback> {
    let Some(t) = advantage::tool_context(call, raw_tool_id).await? else {
        return Ok(Err(render_error(StatusCode::NOT_FOUND, "not_found", "not found")));
    };
    if !advantage::root_flag(call, t.root_account_id, "lti_asset_processor").await? {
        return Err(Fallback("EULA service with lti_asset_processor off (not_found)"));
    }
    let key = match advantage::authenticate(call, all_of(&[EULA_USER])).await? {
        Ok(k) => k,
        Err(res) => return Ok(Err(res)),
    };
    if let Some(res) = advantage::verify_tool_context(call, &key, &t).await? {
        return Ok(Err(res));
    }
    if t.tool.developer_key_id != Some(key.key.id) {
        return Ok(Err(render_error(StatusCode::BAD_REQUEST, "bad_request", "bad request")));
    }
    Ok(Ok((key, t)))
}

fn str_param<'a>(call: &'a ServiceCall, k: &str) -> Result<&'a str, Fallback> {
    match call.params.value(k) {
        Some(Param::Str(s)) if !s.is_empty() => Ok(s),
        _ => Err(Fallback("EULA param missing or not a string")),
    }
}

async fn create_action(call: &ServiceCall, raw_tool_id: &str) -> Result<Response, Fallback> {
    let (_, t) = match check(call, raw_tool_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    // `validate_user`: an active user with this LTI id in the tool context's root account
    let lti_id = str_param(call, "userId")?;
    let user = rows::active_user_by_lti_id(&call.pool, lti_id).await?;
    let shard = call.default_shard().await?;
    let global_root = shard * canvas_core::id::IDS_PER_SHARD + t.root_account_id;
    let Some((user_id, _)) = user.filter(|(_, roots)| roots.iter().any(|r| *r == t.root_account_id || *r == global_root)) else {
        return Ok(render_error(StatusCode::NOT_FOUND, "not_found", "not found"));
    };
    // `validate_timestamp`: `Time.zone.iso8601`; only full RFC 3339 times are modeled
    let raw_ts = str_param(call, "timestamp")?;
    let Ok(ts) = DateTime::parse_from_rfc3339(raw_ts) else {
        return Err(Fallback("EULA timestamp outside RFC 3339"));
    };
    let ts = ts.with_timezone(&Utc).naive_utc();
    let accepted = match call.params.value("accepted") {
        Some(Param::Bool(b)) => *b,
        _ => return Err(Fallback("EULA accepted not a boolean")),
    };
    if rows::eula_acceptance_since(&call.pool, user_id, t.tool.id, ts).await? {
        return Ok(call.json(StatusCode::CONFLICT, json!({ "error": "timestamp older than latest" })));
    }
    let now = call.now_naive();
    rows::delete_eula_acceptances(&call.pool, t.tool.id, Some(user_id), now).await?;
    rows::insert_eula_acceptance(&call.pool, user_id, t.tool.id, t.tool.root_account_id, accepted, ts, now).await?;
    let body = json!({
        "timestamp": crate::api::json::time(ts.and_utc()),
        "accepted": accepted,
        "userId": lti_id,
    });
    Ok(call.json(StatusCode::CREATED, body))
}

async fn delete_action(call: &ServiceCall, raw_tool_id: &str) -> Result<Response, Fallback> {
    let (_, t) = match check(call, raw_tool_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    rows::delete_eula_acceptances(&call.pool, t.tool.id, None, call.now_naive()).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
