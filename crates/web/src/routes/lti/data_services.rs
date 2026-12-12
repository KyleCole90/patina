//! `Lti::DataServicesController`: live events subscriptions. The Advantage
//! checks run for an active root account (by id or `lti_context_id`), with
//! no tool check; then `verify_service_configured`. Without a configured
//! subscription service every action answers its 500; with one, the
//! request is forwarded to it, so it falls back.

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::lti_rows as db;
use serde_json::json;

use super::advantage::{self, all_of};
use super::ags_line_items::cache_headers;
use super::ims_services::{ServiceCall, serve_lti_service};
use crate::AppState;
use crate::api::Fallback;

const PREFIX: &str = "https://canvas.instructure.com/lti/data_services/scope/";

pub async fn index(State(app): State<AppState>, Path(account_id): Path<String>, req: Request) -> Response {
    serve(app, req, account_id, "list").await
}

pub async fn create(State(app): State<AppState>, Path(account_id): Path<String>, req: Request) -> Response {
    serve(app, req, account_id, "create").await
}

pub async fn show(State(app): State<AppState>, Path((account_id, _id)): Path<(String, String)>, req: Request) -> Response {
    serve(app, req, account_id, "show").await
}

pub async fn update(State(app): State<AppState>, Path((account_id, _id)): Path<(String, String)>, req: Request) -> Response {
    serve(app, req, account_id, "update").await
}

pub async fn destroy(State(app): State<AppState>, Path((account_id, _id)): Path<(String, String)>, req: Request) -> Response {
    serve(app, req, account_id, "destroy").await
}

async fn serve(app: AppState, req: Request, account_id: String, scope: &'static str) -> Response {
    cache_headers(serve_lti_service(app, req, move |call| async move { action(&call, &account_id, scope).await }).await)
}

async fn action(call: &ServiceCall, raw_id: &str, scope: &str) -> Result<Response, Fallback> {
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
        // SIS ids still go to Rails (`plain_id`)
        _ => crate::api::find::plain_id(raw_id)?,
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
    subscription_endpoint(call).await
}

/// Both the LTI 2 and Advantage subscriptions APIs use this service.
pub(super) async fn subscription_endpoint(call: &ServiceCall) -> super::Outcome {
    let pool = &call.pool;
    let host = crate::dynamic_settings::find(Some("live-events-subscription-service"))
        .get_failsafe(Some(pool), call.app.test_mode, "app-host")
        .await;
    if host.is_some_and(|h| !h.trim().is_empty()) {
        return Err(Fallback("data services forward to the subscription service"));
    }
    Ok(call.json(StatusCode::INTERNAL_SERVER_ERROR, json!({ "error": "Subscription service not configured" })))
}
