//! `Lti::FeatureFlagsController#show`: the Advantage checks for a course
//! or account found by id or `lti_context_id`, then
//! `context.lookup_feature_flag(feature) || Account.site_admin.lookup_feature_flag(feature)`
//! rendered as Rails renders it: a saved flag as `{"feature_flag": {...}}`,
//! a definition default as `{"state", "feature"}`, nothing as `null`.

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::feature_flags::ContextRef;
use canvas_db::{lti_ags as rows, lti_rows as db};
use canvas_flags::{Env as FlagEnv, Lookup, Resolved, Target};
use serde_json::{Value, json};

use super::advantage::{self, all_of, not_found, render_error};
use super::ags_line_items::{cache_headers, json_with};
use super::ims_services::{ServiceCall, serve_lti_service};
use crate::AppState;
use crate::api::Fallback;

const SHOW: &str = "https://canvas.instructure.com/lti/feature_flags/scope/show";
const MIME_TYPE: &str = "application/vnd.canvas.featureflags+json; charset=utf-8";

pub async fn account_show(State(app): State<AppState>, Path((id, feature)): Path<(String, String)>, req: Request) -> Response {
    cache_headers(serve_lti_service(app, req, move |call| async move { action(&call, "Account", &id, &feature).await }).await)
}

pub async fn course_show(State(app): State<AppState>, Path((id, feature)): Path<(String, String)>, req: Request) -> Response {
    cache_headers(serve_lti_service(app, req, move |call| async move { action(&call, "Course", &id, &feature).await }).await)
}

async fn action(call: &ServiceCall, kind: &str, raw_id: &str, feature: &str) -> Result<Response, Fallback> {
    let pool = &call.pool;
    let key = match advantage::authenticate(call, all_of(&[SHOW])).await? {
        Ok(k) => k,
        Err(res) => return Ok(res),
    };
    // `context_from_id`: the id when it reads back as itself, else `lti_context_id`
    let id = if raw_id.parse::<i64>().is_ok_and(|n| n.to_string() == raw_id) {
        let shard = call.default_shard().await?;
        Some(call.local_id(raw_id, shard)?)
    } else {
        rows::context_by_lti_context_id(pool, if kind == "Course" { "courses" } else { "accounts" }, raw_id).await?
    };
    let Some(id) = id else {
        return Ok(render_error(StatusCode::UNAUTHORIZED, "unauthorized", "Invalid Developer Key"));
    };
    let (course_id, account_id, root_account_id, deleted) = if kind == "Course" {
        let Some(c) = db::find_course(pool, id).await? else {
            return Ok(render_error(StatusCode::UNAUTHORIZED, "unauthorized", "Invalid Developer Key"));
        };
        (Some(c.id), c.account_id, c.root_account_id, c.workflow_state == "deleted")
    } else {
        let Some(a) = db::find_account(pool, id).await? else {
            return Ok(render_error(StatusCode::UNAUTHORIZED, "unauthorized", "Invalid Developer Key"));
        };
        let root = if a.is_root() { a.id } else { a.root_account_id.unwrap_or(a.id) };
        (None, a.id, root, a.workflow_state == "deleted")
    };
    if !advantage::usable_in(call, &key.key, account_id, root_account_id).await? {
        return Ok(render_error(StatusCode::UNAUTHORIZED, "unauthorized", "Invalid Developer Key"));
    }
    if deleted {
        return Ok(render_error(StatusCode::NOT_FOUND, "not_found", "Context is deleted or not found"));
    }
    if let Err(res) = advantage::find_tool(call, key.key.id, course_id, account_id, root_account_id).await? {
        return Ok(res);
    }
    // `lookup_feature_flag` raises "no such feature", rescued as RecordNotFound
    if !call.app.flags.exists(feature) {
        return Ok(not_found());
    }
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let env = FlagEnv {
        pool,
        registry: &call.app.flags,
        site_admin_id: site_admin,
        domain_root_account_id: call.domain_root_account_id.or(Some(root_account_id)),
        local: call.app.test_mode,
    };
    let ctx = match course_id {
        Some(c) => ContextRef::Course(c),
        None => ContextRef::Account(account_id),
    };
    let opts = Lookup::default();
    let target = Target::load(&env, ctx).await?.ok_or(Fallback::NOT_FOUND)?;
    let mut flag = env.lookup(&target, feature, opts).await?;
    if flag.is_none() {
        if let Some(sa) = site_admin {
            let sa = Target::account(&env, sa).await?;
            flag = env.lookup(&sa, feature, Lookup::default()).await?;
        }
    }
    let body = match flag {
        None => Value::Null,
        Some(Resolved::Default(s)) => json!({ "state": s.as_str(), "feature": feature }),
        Some(Resolved::Row(r)) => {
            let f = rows::feature_flag_json(pool, r.id).await?.ok_or(Fallback::NOT_FOUND)?;
            let t = |d: chrono::NaiveDateTime| crate::api::json::time(d.and_utc());
            json!({ "feature_flag": {
                "id": f.id, "context_id": f.context_id, "context_type": f.context_type, "feature": f.feature,
                "state": f.state, "created_at": t(f.created_at), "updated_at": t(f.updated_at), "root_account_ids": f.root_account_ids,
            }})
        }
        // Root opt-in flags synthesize an unsaved feature_flags.temp_record.
        Some(Resolved::Virtual { context, state }) => json!({ "feature_flag": {
            "id": null, "context_id": context.id(), "context_type": context.type_name(), "feature": feature,
            "state": state.as_str(), "created_at": null, "updated_at": null, "root_account_ids": [],
        }}),
    };
    Ok(json_with(StatusCode::OK, &body, MIME_TYPE))
}
