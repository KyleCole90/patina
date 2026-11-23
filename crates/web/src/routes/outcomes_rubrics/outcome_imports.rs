//! `OutcomeImportsApiController` (`app/controllers/outcome_imports_api_controller.rb`).
//! - `GET /api/v1/courses/{course_id}/outcome_imports/{id}`
//! - `GET /api/v1/accounts/{account_id}/outcome_imports/{id}`
//! - `GET /api/v1/accounts/{account_id}/outcome_imports/{id}/created_group_ids`
//! - `GET /api/v1/courses/{course_id}/outcome_imports/{id}/created_group_ids`
//! (`POST .../outcome_imports` falls back to Rails for multipart attachment + CSV import job.)

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::outcomes_rubrics_rows::{self as db, OutcomeImportRow};
use canvas_policy::ids::UserId;
use canvas_policy::outcomes_rubrics_facts::OutcomesRubricsScope;
use serde_json::{Map, Value, json};

use super::common::{
    ContextObj, Outcome, Perm, ScopeKind, iso8601_utc, load_context, opt_time, parse_id,
    scope_for_context, serialize_user_json, serialize_user_json_in_account, unauthorized,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};

pub async fn course_show(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| show(call, ScopeKind::Course, course_id, id)).await
}

pub async fn account_show(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| show(call, ScopeKind::Account, account_id, id)).await
}

pub async fn account_created_group_ids(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        created_group_ids(call, ScopeKind::Account, account_id, id)
    })
    .await
}

pub async fn course_created_group_ids(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        created_group_ids(call, ScopeKind::Course, course_id, id)
    })
    .await
}

async fn resolve_import(
    call: &Call,
    ctx: &ContextObj,
    raw_import_id: &str,
) -> Result<Result<OutcomeImportRow, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let (ct, cid) = ctx.context_pair().ok_or(Fallback("global outcome_import"))?;
    let latest_id = match ctx {
        ContextObj::Account(a) => a.latest_outcome_import_id,
        ContextObj::Course(c) => c.latest_outcome_import_id,
        ContextObj::Global => None,
    };

    if raw_import_id == "latest" {
        let Some(id) = latest_id else {
            return Ok(Err(call.error(ApiError::Json(
                StatusCode::NOT_FOUND,
                json!({ "message": "ActiveRecord::RecordNotFound" }),
            ))));
        };
        let Some(row) = db::find_outcome_import(pool, ct, cid, id).await? else {
            return Ok(Err(call.error(ApiError::Json(
                StatusCode::NOT_FOUND,
                json!({ "message": "ActiveRecord::RecordNotFound" }),
            ))));
        };
        return Ok(Ok(row));
    }

    let id = parse_id(raw_import_id)?;
    let Some(row) = db::find_outcome_import(pool, ct, cid, id).await? else {
        let msg = format!(
            "Couldn't find OutcomeImport with 'id'={raw_import_id} [WHERE \"outcome_imports\".\"context_id\" = $1 AND \"outcome_imports\".\"context_type\" = $2]"
        );
        return Ok(Err(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "message": msg }),
        ))));
    };
    Ok(Ok(row))
}

async fn show(call: Call, scope: ScopeKind, ctx_id: String, import_id: String) -> Outcome {
    let ctx = match load_context(&call, scope, Some(&ctx_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm
        .context_grants_any(&ctx, me, &["import_outcomes", "manage_outcomes"])
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let import = match resolve_import(&call, &ctx, &import_id).await? {
        Ok(i) => i,
        Err(res) => return Ok(res),
    };

    let pool = call.ctx.app.db.default_pool();
    let errs = db::outcome_import_errors(pool, import.id).await?;
    let processing_errors: Vec<Value> = errs
        .into_iter()
        .map(|e| json!([e.row, e.message]))
        .collect();
    let data_val: Value = match &import.data_text {
        Some(t) => serde_json::from_str(t).unwrap_or(Value::Null),
        None => Value::Null,
    };

    let mut m = Map::new();
    m.insert("id".into(), json!(import.id));
    m.insert("created_at".into(), Value::String(iso8601_utc(import.created_at)));
    m.insert("ended_at".into(), opt_time(import.ended_at));
    m.insert("updated_at".into(), Value::String(iso8601_utc(import.updated_at)));
    m.insert(
        "progress".into(),
        import.progress.map(|p| json!(p)).unwrap_or(Value::Null),
    );
    m.insert("workflow_state".into(), Value::String(import.workflow_state));
    m.insert("data".into(), data_val);
    m.insert("processing_errors".into(), Value::Array(processing_errors));
    if let Some(uid) = import.user_id {
        let user = match &ctx {
            ContextObj::Account(a) => {
                serialize_user_json_in_account(&call, uid, None, a.id, &[], &[]).await?
            }
            ContextObj::Course(c) => {
                serialize_user_json(&call, uid, None, Some(c.id), &[], &[]).await?
            }
            ContextObj::Global => {
                serialize_user_json(&call, uid, None, None, &[], &[]).await?
            }
        };
        m.insert("user".into(), user);
    }
    Ok(call.json(Value::Object(m)))
}

async fn created_group_ids(
    call: Call,
    scope: ScopeKind,
    ctx_id: String,
    import_id: String,
) -> Outcome {
    let ctx = match load_context(&call, scope, Some(&ctx_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm
        .context_grants_any(&ctx, me, &["import_outcomes", "manage_outcomes"])
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let import = match resolve_import(&call, &ctx, &import_id).await? {
        Ok(i) => i,
        Err(res) => return Ok(res),
    };

    if import.workflow_state == "failed" {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "message": "Import has failed" }),
        )));
    }
    if import.workflow_state != "succeeded" {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "message": "Import is still being processed" }),
        )));
    }

    let pool = call.ctx.app.db.default_pool();
    let ids = db::created_group_ids_for_import(pool, import.id).await?;
    let out: Vec<Value> = ids.into_iter().map(|id| Value::String(id.to_string())).collect();
    Ok(call.json(Value::Array(out)))
}
