//! `Lti::AccountLookupController#show`: the Advantage checks for an
//! account context (no tool check), then `account_json(read_only: true)`.

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::lti_ags as rows;
use serde_json::json;

use super::advantage::{self, all_of, not_found, render_error};
use super::ags_line_items::{cache_headers, json_with};
use super::ims_services::{ServiceCall, serve_lti_service};
use crate::AppState;
use crate::api::Fallback;

const LOOKUP: &str = "https://canvas.instructure.com/lti/account_lookup/scope/show";
const MIME_TYPE: &str = "application/vnd.canvas.accountlookup+json; charset=utf-8";

pub async fn show(State(app): State<AppState>, Path(account_id): Path<String>, req: Request) -> Response {
    cache_headers(serve_lti_service(app, req, move |call| async move { action(&call, &account_id).await }).await)
}

async fn action(call: &ServiceCall, raw_id: &str) -> Result<Response, Fallback> {
    let key = match advantage::authenticate(call, all_of(&[LOOKUP])).await? {
        Ok(k) => k,
        Err(res) => return Ok(res),
    };
    let shard = call.default_shard().await?;
    // `Account.find(params[:account_id])`
    let Ok(id) = call.local_id(raw_id, shard) else {
        return Err(Fallback("account lookup non-numeric id"));
    };
    let Some(a) = rows::lookup_account(&call.pool, id).await? else {
        return Ok(not_found());
    };
    let is_root = a.root_account_id.is_none_or(|r| r == 0);
    let root = if is_root { a.id } else { a.root_account_id.unwrap_or(a.id) };
    if !advantage::usable_in(call, &key.key, a.id, root).await? {
        return Ok(render_error(StatusCode::UNAUTHORIZED, "unauthorized", "Invalid Developer Key"));
    }
    if a.workflow_state == "deleted" {
        return Ok(render_error(StatusCode::NOT_FOUND, "not_found", "Context is deleted or not found"));
    }
    // `default_time_zone`: the account's, else its parent's, else the default zone
    let mut zone = a.default_time_zone.clone();
    let mut cur = a.parent_account_id;
    while zone.is_none() {
        let Some(pid) = cur else { break };
        let p = rows::lookup_account(&call.pool, pid).await?.ok_or(Fallback("account lookup parent"))?;
        zone = p.default_time_zone;
        cur = p.parent_account_id;
    }
    let zone = match zone {
        Some(z) => z,
        None if call.app.test_mode => "UTC".into(),
        None => return Err(Fallback("account lookup default zone outside test")),
    };
    let tz = match zone.as_str() {
        "UTC" => "Etc/UTC".to_string(),
        z if z.contains('/') => z.to_string(),
        z => canvas_serializers::course::rails_zone_iana(z).ok_or(Fallback("account lookup time zone"))?.to_string(),
    };
    let body = json!({
        "id": a.id,
        "name": a.name,
        "parent_account_id": a.parent_account_id,
        "root_account_id": if is_root { None } else { a.root_account_id },
        "workflow_state": a.workflow_state,
        "uuid": a.uuid,
        "default_time_zone": tz,
    });
    Ok(json_with(StatusCode::OK, &body, MIME_TYPE))
}
