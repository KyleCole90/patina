//! `GET /api/v1/{courses,accounts}/:id/external_tools/:external_tool_id/migration_info`
//! (`external_tools#migration_info`): whether a 1.1 tool's content is being
//! moved to 1.3, and how far along.

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::yaml;
use canvas_db::lti_rows as db;
use serde_json::json;

use super::{ContextKind, Env, Outcome, path_id};
use crate::AppState;
use crate::api::{self, ApiError, Fallback};

pub async fn course_migration_info(
    State(app): State<AppState>,
    Path((course_id, tool_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        if let Some(err) = super::external_tools::require_user_halt(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let cid = e.local_id(path_id(&course_id)?)?;
        let tid = e.local_id(path_id(&tool_id)?)?;
        let Some(c) = db::find_course(e.pool, cid).await? else {
            return e.render(ApiError::NotFound);
        };
        if c.workflow_state == "deleted" {
            return e.render(ApiError::NotFound);
        }
        // `require_access_to_context`
        let ctx = ContextKind::Course(c);
        if !e.grants_context(&ctx, "read").await? {
            return e.render(e.unauthorized_error());
        }
        migration_info(&e, ctx, tid).await
    })
    .await
}

pub async fn account_migration_info(
    State(app): State<AppState>,
    Path((account_id, tool_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        if let Some(err) = super::external_tools::require_user_halt(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let tid = e.local_id(path_id(&tool_id)?)?;
        let Some(a) = e.find_account(path_id(&account_id)?).await? else {
            return e.render(ApiError::NotFound);
        };
        migration_info(&e, ContextKind::Account(a), tid).await
    })
    .await
}

async fn migration_info(e: &Env<'_>, ctx: ContextKind, tool_id: i64) -> Outcome {
    if !e.grants_context(&ctx, "read_as_admin").await? {
        return e.render(e.unauthorized_error());
    }
    // `ContextExternalTool.find`: any context, any state
    if db::find_external_tool(e.pool, tool_id).await?.is_none() {
        return e.render(ApiError::NotFound);
    }
    let Some(results) = db::tool_running_progress_results(e.pool, tool_id).await? else {
        return Ok(e.call.json(json!({ "migration_running": false })));
    };
    // `migration_progress.results[:total_batches]` and `[:tool_id]`
    let results = match results.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(text) => yaml::decode(text).map_err(|_| Fallback("migration_info results yaml"))?,
        None => return Err(Fallback("migration_info progress without results")),
    };
    let get = |key: &str| match &results {
        yaml::Value::Hash(h) => h.iter().find_map(|(k, v)| matches!(k, yaml::Value::Symbol(s) if s == key).then_some(v)),
        yaml::Value::HashWithIndifferentAccess(h) => {
            h.iter().find_map(|(k, v)| matches!(k, yaml::Value::Str(s) if s == key).then_some(v))
        }
        _ => None,
    };
    let (Some(yaml::Value::Int(total)), Some(yaml::Value::Int(results_tool))) = (get("total_batches"), get("tool_id")) else {
        return Err(Fallback("migration_info results shape"));
    };
    let pending =
        db::delayed_job_count_for_strand(e.pool, &format!("ContextExternalTool#migrate_content_to_1_3/{results_tool}")).await?;
    Ok(e.call.json(json!({ "migration_running": true, "total_items": total, "completed_items": total - pending })))
}
