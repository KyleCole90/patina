//! `Lti::DeploymentsController#destroy` behind
//! `gates::account_checks(Controls)`: `ContextExternalTool#destroy` on the
//! registration's deployment in this root account.

pub use canvas_web_core::routes::lti::deployment_writes::*;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::lti_gates_rows as grows;
use canvas_db::lti_rows::{self as db, AccountRow};
use serde_json::json;

use super::controls_json::{self, Templates};
use super::deployments::{int_id, param, registration};
use super::gates::{self, Family};
use super::reg_services::{self, DeployContext};
use super::{Env, Outcome};
use crate::AppState;
use crate::api::{self, ApiError, Fallback, Param};

pub async fn create(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
    let raw = param(&p, "account_id").to_string();
    let json = gates::api_json(&req);
    api::serve_json(app, req, move |call| async move {
        let (e, acc) = gates::pass!(gates::account_checks(&call, json, &raw, Family::Controls).await?);
        create_one(&e, &acc, &p).await
    })
    .await
}

async fn create_one(e: &Env<'_>, acc: &AccountRow, p: &[(String, String)]) -> Outcome {
    let sub_param = e.call.params.value("for_subaccount_id").filter(|v| !v.blank() && **v != Param::Bool(false));
    let crs_param = e.call.params.value("for_course_id").filter(|v| !v.blank() && **v != Param::Bool(false));
    if sub_param.is_some() && crs_param.is_some() {
        return Ok(e.call.enc.render(
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({ "error": "Cannot specify both for_subaccount_id and for_course_id" }),
        ));
    }

    // `Account.find(list)` / `Course.find(list)` is an Array, which lacks
    // `root_account_id`; `find` of a hash or `true` finds nothing
    for (v, is_account) in [(sub_param, true), (crs_param, false)] {
        let Some(v) = v else { continue };
        let ids = match v {
            Param::List(l) => l,
            Param::Hash(_) | Param::Bool(_) => return e.render(ApiError::NotFound),
            _ => continue,
        };
        for id in ids {
            let found = match id.text() {
                Some(raw) => match int_id(e, raw)? {
                    Some(id) if is_account => db::find_account(e.pool, id).await?.is_some(),
                    Some(id) => db::find_course(e.pool, id).await?.is_some(),
                    None => false,
                },
                None => false,
            };
            if !found {
                return e.render(ApiError::NotFound);
            }
        }
        return Err(Fallback::no_method_on("root_account_id", v));
    }

    let ctx = if let Some(v) = sub_param {
        let Some(raw) = v.text() else {
            return e.render(ApiError::NotFound);
        };
        let Some(id) = int_id(e, raw)? else {
            return e.render(ApiError::NotFound);
        };
        let Some(a) = db::find_account(e.pool, id).await? else {
            return e.render(ApiError::NotFound);
        };
        DeployContext::Account {
            id: a.id,
            root_account_id: a.resolved_root_id(),
        }
    } else if let Some(v) = crs_param {
        let Some(raw) = v.text() else {
            return e.render(ApiError::NotFound);
        };
        let Some(id) = int_id(e, raw)? else {
            return e.render(ApiError::NotFound);
        };
        let Some(c) = db::find_course(e.pool, id).await? else {
            return e.render(ApiError::NotFound);
        };
        DeployContext::Course {
            id: c.id,
            account_id: c.account_id,
            root_account_id: c.root_account_id,
        }
    } else {
        DeployContext::Account {
            id: acc.id,
            root_account_id: acc.resolved_root_id(),
        }
    };

    let belongs = match ctx {
        DeployContext::Account { id, root_account_id } => id == acc.id || root_account_id == acc.id,
        DeployContext::Course { root_account_id, .. } => root_account_id == acc.id,
    };
    if !belongs {
        return Ok(e.call.enc.render(
            StatusCode::NOT_FOUND,
            json!({ "error": "Context must belong to the current root account" }),
        ));
    }

    let Some(reg) = registration(e, param(p, "id")).await? else {
        return e.render(ApiError::NotFound);
    };

    // `available: params[:available]`, cast by the control's boolean column
    let available = e.call.params.value("available").and_then(Param::ar_bool);

    let dep_id = reg_services::create_deployment_for_reg(e, &reg, ctx, e.user_id(), available).await?;

    let d = grows::deployments_by_ids(e.pool, &[dep_id])
        .await
        .map_err(|_| Fallback::AFTER_WRITE)?
        .into_iter()
        .next()
        .ok_or(Fallback::AFTER_WRITE)?;
    let mut tpl = Templates::new(e);
    let body = controls_json::deployment_json(e, &mut tpl, &d, None)
        .await
        .map_err(Fallback::after_write)?;
    Ok(e.call.json(body))
}

pub async fn destroy(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
    let raw = param(&p, "account_id").to_string();
    let json = gates::api_json(&req);
    api::serve_json(app, req, move |call| async move {
        let (e, acc) = gates::pass!(gates::account_checks(&call, json, &raw, Family::Controls).await?);
        destroy_one(&e, &acc, &p).await
    })
    .await
}

async fn destroy_one(e: &Env<'_>, acc: &AccountRow, p: &[(String, String)]) -> Outcome {
    // `#deployment`: `Lti::Registration.find`, then the deployment in this
    // root account in any state
    let Some(reg) = registration(e, param(p, "id")).await? else {
        return e.render(ApiError::NotFound);
    };
    let templates = e.account_flag(acc.id, "lti_registrations_templates").await?;
    let Some(id) = int_id(e, param(p, "deployment_id"))? else {
        return e.render(ApiError::NotFound);
    };
    if grows::registration_deployment(e.pool, reg.id, templates, id, acc.id).await?.is_none() {
        return e.render(ApiError::NotFound);
    }
    let tool = db::find_external_tool(e.pool, id).await?.ok_or(Fallback::NOT_FOUND)?;
    let plan = match plan_tool_destroy(e, &tool).await? {
        Ok(plan) => plan,
        Err(invalid) => return Ok(invalid.render(e.call)),
    };
    let now = e.call.ctx.clock.now_naive();
    let mut tx = e.pool.begin().await?;
    write_tool_destroy(&mut tx, &plan, now).await?;
    tx.commit().await?;
    touch_after_tool_destroy(e, &plan, now).await?;
    let d = grows::registration_deployment(e.pool, reg.id, templates, id, acc.id)
        .await
        .map_err(|_| Fallback::AFTER_WRITE)?
        .ok_or(Fallback::AFTER_WRITE)?;
    let mut tpl = Templates::new(e);
    let body = controls_json::deployment_json(e, &mut tpl, &d, None).await.map_err(Fallback::after_write)?;
    Ok(e.call.json(body))
}
