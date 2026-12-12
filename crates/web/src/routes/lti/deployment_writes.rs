//! `Lti::DeploymentsController#destroy` behind
//! `gates::account_checks(Controls)`: `ContextExternalTool#destroy` on the
//! registration's deployment in this root account.

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::lti_gates_rows as grows;
use canvas_db::lti_reg_rows as rows;
use canvas_db::lti_rows::{self as db, AccountRow};
use serde_json::{Value, json};

use super::controls_json::{self, Templates};
use super::deployments::{int_id, param, registration};
use super::gates::{self, Family};
use super::reg_services::{self, DeployContext};
use super::settings::{ALL_PLACEMENTS, calculate_identity_hash, parse_settings};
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

/// ContextExternalTool#destroy validates before infer_defaults and save!.
pub(super) struct ToolDestroy {
    id: i64,
    ctx_type: String,
    ctx_id: i64,
    placements: Vec<String>,
    normalized: Option<rows::ToolDefaults>,
    /// The recomputed identity hash input, when the state changes.
    raw_hash: Option<String>,
}

pub(super) async fn plan_tool_destroy(
    e: &Env<'_>,
    tool: &db::ExternalToolRow,
) -> Result<Result<ToolDestroy, reg_services::Invalid>, Fallback> {
    let plan = prepare_tool_destroy(tool)?;
    if plan.is_ok() {
        super::context_controls::nav_cache_ok(e, &[tool.id]).await?;
    }
    Ok(plan)
}

pub(super) fn prepare_tool_destroy(tool: &db::ExternalToolRow) -> Result<Result<ToolDestroy, reg_services::Invalid>, Fallback> {
    let ctx_type = tool.context_type.clone().unwrap_or_default();
    let ctx_id = tool.context_id.unwrap_or_default();
    let mut settings = parse_settings(tool.settings.as_deref())?;
    let url = tool.url.as_deref().filter(|s| !s.trim().is_empty());
    let domain = tool.domain.as_deref().filter(|s| !s.trim().is_empty());
    let invalid = super::external_tools::validate_tool(&tool.name, &tool.consumer_key, &tool.shared_secret, url, domain, &settings);
    let mut errors = Vec::new();
    for (key, missing) in [
        ("context_id", tool.context_id.is_none()),
        ("context_type", ctx_type.trim().is_empty()),
    ] {
        if missing {
            errors.push((key, "can't be blank".into(), "blank".into()));
        }
    }
    for key in ["name", "consumer_key", "shared_secret", "url", "domain"] {
        if let Some(list) = invalid.get("errors").and_then(|v| v[key].as_array()) {
            for row in list {
                let msg = row["message"].as_str().unwrap_or_default();
                errors.push((key, msg.into(), if msg == "can't be blank" { "blank" } else { msg }.into()));
            }
        }
    }
    let mut validate_url = |url: &str| {
        if !crate::ruby_uri::valid_reference(url) {
            let msg = format!("Incorrect url for {url}");
            errors.push(("url", msg.clone(), msg));
        }
    };
    if let Some(u) = &tool.url {
        validate_url(u);
    }
    for placement in ALL_PLACEMENTS {
        if let Some(v) = settings.get(*placement).filter(|v| !v.is_null()) {
            let Some(m) = v.as_object() else {
                return Err(reg_services::no_method("with_indifferent_access", v));
            };
            if let Some(u) = m.get("url").or_else(|| m.get("target_link_uri")).and_then(Value::as_str) {
                validate_url(u);
            }
        }
    }
    if !errors.is_empty() {
        return Ok(Err(reg_services::Invalid(errors)));
    }
    let original = settings.clone();
    let favorite = tool.is_rce_favorite && settings.get("editor_button").is_some_and(Value::is_object);
    reg_services::normalize_sizes_in_map(&mut settings)?;
    let truthy = |v: &Value| !matches!(v, Value::Null | Value::Bool(false));
    let default_url = settings.get("url").is_some_and(truthy) || url.is_some();
    let mut placements = Vec::new();
    for pl in ALL_PLACEMENTS {
        if let Some(Value::Object(m)) = settings.get_mut(*pl) {
            reg_services::normalize_sizes_in_map(m)?;
            if m.contains_key("enabled") || m.get("url").is_some_and(truthy) || default_url {
                placements.push((*pl).to_string());
            } else {
                settings.shift_remove(*pl);
            }
        }
    }
    let changed = original != settings || url != tool.url.as_deref() || domain != tool.domain.as_deref();
    // The model serializes the normalized HashWithIndifferentAccess
    // on save, including when the only change is the hash class.
    let serialized = super::settings::dump_settings(&settings);
    let retag = !settings.is_empty() && tool.settings.as_deref() != Some(serialized.as_str());
    let normalized = (changed || retag || favorite != tool.is_rce_favorite).then(|| rows::ToolDefaults {
        url: url.map(str::to_owned),
        domain: domain.map(str::to_owned),
        favorite,
        settings: serialized,
    });
    // `add_identity_hash`: only when an identity field (the state) changed
    let raw_hash = (tool.workflow_state != "deleted" || changed).then(|| {
        calculate_identity_hash(
            &tool.name,
            ctx_id,
            &ctx_type,
            domain,
            url,
            &tool.consumer_key,
            &tool.shared_secret,
            tool.description.as_deref(),
            "deleted",
            &settings,
        )
    });
    Ok(Ok(ToolDestroy {
        id: tool.id,
        ctx_type,
        ctx_id,
        placements,
        raw_hash,
        normalized,
    }))
}

/// The writes inside the destroy's transaction: every control `deleted`
/// (`update_all`, no `updated_at`), the placement sync and the `save!`.
pub(super) async fn write_tool_destroy(tx: &mut canvas_db::PgConnection, d: &ToolDestroy, now: chrono::NaiveDateTime) -> Result<(), canvas_db::Error> {
    rows::delete_deployment_controls(&mut *tx, d.id).await?;
    db::destroy_tool_dependents(tx, d.id, now).await?;
    db::sync_tool_placements(&mut *tx, d.id, &d.placements).await?;
    if let Some(defaults) = &d.normalized {
        rows::write_tool_defaults(&mut *tx, d.id, defaults, now).await?;
    }
    if let Some(raw) = &d.raw_hash {
        let hash = if db::identity_hash_exists(&mut *tx, raw).await? { "duplicate".to_string() } else { raw.clone() };
        rows::mark_tool_deleted(&mut *tx, d.id, &hash, now).await?;
    }
    Ok(())
}

/// `after_save :touch_context`, run after the commit.
pub(super) async fn touch_after_tool_destroy(e: &Env<'_>, d: &ToolDestroy, now: chrono::NaiveDateTime) -> Result<(), Fallback> {
    db::touch_context(e.pool, &d.ctx_type, d.ctx_id, now).await.map_err(|_| Fallback::AFTER_WRITE)
}
