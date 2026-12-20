//! `GET /api/v1/{courses,accounts}/:id/external_tools/:external_tool_id/migration_info`
//! (`external_tools#migration_info`): whether a 1.1 tool's content is being
//! moved to 1.3, and how far along.

use axum::extract::{Path, Request, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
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
        let cid = e.course_id(path_id(&course_id)?).await?;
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
        Some(text) => crate::api::raised::yaml(text)?,
        None => yaml::Value::Nil,
    };
    let total = progress_field(&results, "total_batches", false)?;
    let tool = progress_field(&results, "tool_id", false)?;
    let results_tool = match tool {
        yaml::Value::BigInt(n) => n.to_string(),
        _ => super::reg_services::ruby_to_s(&api::raised::yaml_json(tool)?),
    };
    let pending = db::delayed_job_count_for_strand(e.pool, &format!("ContextExternalTool#migrate_content_to_1_3/{results_tool}")).await?;
    let completed = match total {
        yaml::Value::Float(n) => yaml::Value::Float(n - pending as f64),
        yaml::Value::Array(_) => return Err(Fallback::raised("TypeError", "no implicit conversion of Integer into Array".into())),
        _ => total.integer_minus(pending).ok_or_else(|| undefined_method(total, "-"))?,
    };
    // Only booleans and numbers, with no id keys. Keep both counts out
    // of serde_json::Number, which would round Ruby's wide integers.
    let result = yaml::Value::Hash(vec![
        (yaml::Value::Str("migration_running".into()), yaml::Value::Bool(true)),
        (yaml::Value::Str("total_items".into()), total.clone()),
        (yaml::Value::Str("completed_items".into()), completed),
    ]);
    let body = result.encode_json().map_err(api::raised::yaml_err)?;
    Ok(([(header::CONTENT_TYPE, api::json::CONTENT_TYPE)], body).into_response())
}

/// Progress.results accessed with a symbol. Turnitin uses &.dig(:key),
/// external_tools#migration_info sends [] even to a missing result.
pub(super) fn progress_field<'a>(results: &'a yaml::Value, key: &str, dig: bool) -> Result<&'a yaml::Value, Fallback> {
    use yaml::Value as Y;
    let found = match results {
        Y::Nil if dig => None,
        Y::Hash(h) => h.iter().find_map(|(k, v)| matches!(k, Y::Symbol(s) if s == key).then_some(v)),
        Y::HashWithIndifferentAccess(h) => h.iter().find_map(|(k, v)| matches!(k, Y::Str(s) if s == key).then_some(v)),
        other if matches!(other, Y::Array(_)) || (!dig && matches!(other, Y::Str(_) | Y::Binary(_) | Y::Int(_))) => {
            return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()));
        }
        other => return Err(undefined_method(other, if dig { "dig" } else { "[]" })),
    };
    Ok(found.unwrap_or(&Y::Nil))
}

fn undefined_method(value: &yaml::Value, method: &str) -> Fallback {
    use yaml::Value as Y;
    let receiver = match value {
        Y::Nil => "nil".into(),
        Y::Bool(b) => b.to_string(),
        _ => {
            let name = match value {
                Y::Int(_) | Y::BigInt(_) => "Integer",
                Y::Float(_) => "Float",
                Y::BigDecimal(_) => "BigDecimal",
                Y::Str(_) | Y::Binary(_) => "String",
                Y::Symbol(_) => "Symbol",
                Y::Date(_) => "Date",
                Y::DateTime(_) => "DateTime",
                Y::Time(_) => "Time",
                Y::Array(_) => "Array",
                Y::Hash(_) => "Hash",
                Y::HashWithIndifferentAccess(_) => "ActiveSupport::HashWithIndifferentAccess",
                Y::Object { class, .. } => class.as_str(),
                Y::Nil | Y::Bool(_) => unreachable!(),
            };
            format!("an instance of {name}")
        }
    };
    Fallback::raised("NoMethodError", format!("undefined method '{method}' for {receiver}"))
}
