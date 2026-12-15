//! `Lti::IMS::AssetProcessorEulaController`: a tool's EULA acceptances.
//! `validate_tool_id` and the `lti_asset_processor` flag run before the
//! token checks; the context is the tool's own. `update_tool_eula` runs
//! the tool's save callbacks before returning the new requirement.

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use canvas_db::lti_ags as rows;
use serde_json::json;

use super::advantage::{self, AuthedKey, ToolContext, all_of, render_error};
use super::ags_line_items::cache_headers;
use super::ims_services::{ServiceCall, serve_lti_service};
use crate::AppState;
use crate::api::{Fallback, Param};

const EULA_USER: &str = "https://purl.imsglobal.org/spec/lti/scope/eula/user";
const EULA_DEPLOYMENT: &str = "https://purl.imsglobal.org/spec/lti/scope/eula/deployment";

pub async fn update_tool_eula(State(app): State<AppState>, Path(tool_id): Path<String>, req: Request) -> Response {
    cache_headers(serve_lti_service(app, req, move |call| async move { update_deployment_action(&call, &tool_id).await }).await)
}

pub async fn create_acceptance(State(app): State<AppState>, Path(tool_id): Path<String>, req: Request) -> Response {
    cache_headers(serve_lti_service(app, req, move |call| async move { create_action(&call, &tool_id).await }).await)
}

pub async fn delete_acceptances(State(app): State<AppState>, Path(tool_id): Path<String>, req: Request) -> Response {
    cache_headers(serve_lti_service(app, req, move |call| async move { delete_action(&call, &tool_id).await }).await)
}

/// The before_actions shared by the EULA actions, in order.
async fn check(call: &ServiceCall, raw_tool_id: &str, scope: &'static str) -> Result<Result<(AuthedKey, ToolContext), Response>, Fallback> {
    let Some(t) = advantage::tool_context(call, raw_tool_id).await? else {
        return Ok(Err(render_error(StatusCode::NOT_FOUND, "not_found", "not found")));
    };
    if !advantage::root_flag(call, t.root_account_id, "lti_asset_processor").await? {
        return Ok(Err(call.json(
            StatusCode::NOT_FOUND,
            json!({ "errors": [{ "message": "An error occurred.", "error_code": "not_found" }] }),
        )));
    }
    let key = match advantage::authenticate(call, all_of(&[scope])).await? {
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

async fn update_deployment_action(call: &ServiceCall, raw_tool_id: &str) -> Result<Response, Fallback> {
    let (_, t) = match check(call, raw_tool_id, EULA_DEPLOYMENT).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let required = match call.params.value("eulaRequired") {
        None | Some(Param::Null) => {
            return Ok(call.json(
                StatusCode::BAD_REQUEST,
                json!({ "errors": [{ "message": "eulaRequired is missing" }] }),
            ));
        }
        Some(Param::Str(s)) if s.is_empty() => {
            return Ok(call.json(
                StatusCode::BAD_REQUEST,
                json!({ "errors": [{ "message": "eulaRequired is missing" }] }),
            ));
        }
        Some(p) => p.ar_bool().unwrap_or(true),
    };
    use super::settings::{ALL_PLACEMENTS, calculate_identity_hash, dump_settings, parse_settings};
    use canvas_db::lti_rows as db;
    let tool = &t.tool;
    let url = tool.url.as_deref().filter(|s| !s.trim().is_empty());
    let domain = tool.domain.as_deref().filter(|s| !s.trim().is_empty());
    let ct = tool.context_type.as_deref().ok_or_else(|| Fallback::nil_method("root_account"))?;
    let cid = tool.context_id.ok_or_else(|| Fallback::nil_method("root_account"))?;
    let original = parse_settings(tool.settings.as_deref())?;
    let mut settings = original.clone();
    super::external_tools::normalize_and_infer_settings(&mut settings, url);
    let identity_changed = settings != original || url != tool.url.as_deref() || domain != tool.domain.as_deref();
    let yaml = (settings != original).then(|| dump_settings(&settings));
    let placements: Vec<String> = ALL_PLACEMENTS.iter()
        .filter(|&&pl| settings.get(pl).is_some_and(|v| !v.is_null() && v != false))
        .map(|s| (*s).to_owned()).collect();
    let now = call.now_naive();
    let shard = call.default_shard().await?;
    let mut tx = call.pool.begin().await?;
    let hash = if identity_changed {
        let hash = calculate_identity_hash(&tool.name, cid, ct, domain, url, &tool.consumer_key, &tool.shared_secret,
            tool.description.as_deref(), &tool.workflow_state, &settings);
        Some(if db::identity_hash_exists(&mut *tx, &hash).await? { "duplicate".to_owned() } else { hash })
    } else {
        None
    };
    db::sync_tool_placements(&mut tx, tool.id, &placements).await?;
    if rows::update_tool_eula_required(&mut tx, tool.id, required, hash.as_deref(), yaml.as_deref(), now).await? {
        db::touch_context(&mut *tx, ct, cid, now).await?;
        if identity_changed {
            super::external_tools::schedule_update(&mut tx, shard, now, tool.id).await?;
        }
    }
    tx.commit().await.map_err(Fallback::after_write)?;
    Ok(call.json(StatusCode::OK, json!({ "eulaRequired": required })))
}

fn param_missing_resp(call: &ServiceCall, k: &str) -> Response {
    call.json(StatusCode::BAD_REQUEST, json!({ "errors": [{ "message": format!("{k} is missing") }] }))
}

/// `params.require(k)`: `blank?`, but `false` passes.
fn require_param<'a>(call: &'a ServiceCall, k: &str) -> Result<&'a Param, Response> {
    match call.params.value(k) {
        Some(p) if !p.blank() => Ok(p),
        _ => Err(param_missing_resp(call, k)),
    }
}

async fn create_action(call: &ServiceCall, raw_tool_id: &str) -> Result<Response, Fallback> {
    let (_, t) = match check(call, raw_tool_id, EULA_USER).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    // `validate_user`: an active user with this LTI id in the tool context's root account
    // `find_by(lti_id:)`: the string column casts a scalar ("t"/"f" for booleans)
    let ids = match require_param(call, "userId") {
        Ok(p) => advantage::string_filter(p)?,
        Err(res) => return Ok(res),
    };
    let user = rows::active_user_by_lti_id(&call.pool, &ids).await?;
    let shard = call.default_shard().await?;
    let global_root = shard * canvas_core::id::IDS_PER_SHARD + t.root_account_id;
    let Some((user_id, _, lti_id)) = user.filter(|(_, roots, _)| roots.iter().any(|r| *r == t.root_account_id || *r == global_root)) else {
        return Ok(render_error(StatusCode::NOT_FOUND, "not_found", "not found"));
    };
    // `validate_timestamp`: `Time.zone.iso8601`
    let raw_ts = match require_param(call, "timestamp") {
        Ok(Param::Str(s)) => s,
        Ok(p) => return Err(super::ags_scores::iso8601_type_error(p)),
        Err(res) => return Ok(res),
    };
    let zone = super::ags_line_items::service_zone(call, t.root_account_id).await?;
    let Some(ts) = crate::time_parse::zone_iso8601(&zone, raw_ts) else {
        return Ok(render_error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "A valid ISO8601 timestamp must be provided",
        ));
    };
    let accepted = match require_param(call, "accepted") {
        Ok(p) => p.ar_bool().unwrap_or(true),
        Err(res) => return Ok(res),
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
    let (_, t) = match check(call, raw_tool_id, EULA_USER).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    rows::delete_eula_acceptances(&call.pool, t.tool.id, None, call.now_naive()).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
