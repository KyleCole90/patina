//! `JobsController` (v1): `/jobs_v1`, `/jobs_v1/:id`, `/jobs_v1/batch_update`,
//! `/api/v1/jobs`, `/api/v1/jobs/:id`, `/api/v1/jobs/batch_update`.

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::response::Response;
use axum::routing::{get, post};
use canvas_db::sis_jobs_rows::{self as db, BulkAction, BulkTarget, DelayedJobRow, FailedJobRow, V1Flavor};
use serde_json::{Map, Value, json};

use super::{Outcome, iso8601, iso8601_opt, parse_id, require_site_admin_permission, ruby_array};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::routes::ported;

const POPULAR_TAG_COUNTS: i64 = 12;
const DEFAULT_LIMIT: i64 = 100;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/jobs_v1", ported(get(index_v1)))
        .route("/jobs_v1.json", ported(get(index_v1_json)))
        .route("/jobs_v1/batch_update", ported(post(batch_update_v1)))
        .route("/jobs_v1/batch_update.json", ported(post(batch_update_v1)))
        .route("/jobs_v1/{id}", ported(get(show_v1)))
        .route("/api/v1/jobs", ported(get(index_api)))
        .route("/api/v1/jobs.json", ported(get(index_api)))
        .route("/api/v1/jobs/batch_update", ported(post(batch_update)))
        .route("/api/v1/jobs/batch_update.json", ported(post(batch_update)))
        .route("/api/v1/jobs/{id}", ported(get(show)))
}

fn wants_json(req: &Request) -> bool {
    if req.uri().path().ends_with(".json") {
        return true;
    }
    let accept = req
        .headers()
        .get("accept")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    accept.contains("application/json") || accept.contains("text/javascript")
}

async fn index_v1(State(app): State<AppState>, req: Request) -> Response {
    if !wants_json(&req) {
        let (parts, body) = req.into_parts();
        return crate::proxy::forward_parts(&app, parts, body, "jobs#index HTML page (site_admin layout)").await;
    }
    api::serve(app, req, |call| index_action(call, false)).await
}

async fn index_v1_json(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, |call| index_action(call, false)).await
}

async fn index_api(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, |call| index_action(call, true)).await
}

async fn show_v1(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| show_action(call, id, false)).await
}

async fn show(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| show_action(call, id, true)).await
}

async fn batch_update_v1(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, |call| batch_update_action(call, false)).await
}

async fn batch_update(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, |call| batch_update_action(call, true)).await
}

fn delayed_job_as_json(j: &DelayedJobRow, include_large: bool) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), json!(j.id));
    m.insert("priority".into(), json!(j.priority));
    m.insert("attempts".into(), json!(j.attempts));
    if include_large {
        m.insert("handler".into(), json!(j.handler));
        m.insert("last_error".into(), json!(j.last_error));
    }
    m.insert("queue".into(), json!(j.queue));
    m.insert("run_at".into(), Value::String(iso8601(j.run_at)));
    m.insert("locked_at".into(), iso8601_opt(j.locked_at));
    m.insert("failed_at".into(), iso8601_opt(j.failed_at));
    m.insert("locked_by".into(), json!(j.locked_by));
    m.insert("created_at".into(), Value::String(iso8601(j.created_at)));
    m.insert("updated_at".into(), Value::String(iso8601(j.updated_at)));
    m.insert("tag".into(), json!(j.tag));
    m.insert("max_attempts".into(), json!(j.max_attempts));
    m.insert("strand".into(), json!(j.strand));
    m.insert("next_in_strand".into(), json!(j.next_in_strand));
    m.insert("shard_id".into(), json!(j.shard_id));
    m.insert("source".into(), json!(j.source));
    m.insert("max_concurrent".into(), json!(j.max_concurrent));
    m.insert("expires_at".into(), iso8601_opt(j.expires_at));
    m.insert("strand_order_override".into(), json!(j.strand_order_override));
    m.insert("singleton".into(), json!(j.singleton));
    Value::Object(m)
}

fn failed_job_as_json(j: &FailedJobRow, include_large: bool) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), json!(j.id));
    m.insert("priority".into(), json!(j.priority));
    m.insert("attempts".into(), json!(j.attempts));
    if include_large {
        m.insert("handler".into(), json!(j.handler));
        m.insert("last_error".into(), json!(j.last_error));
    }
    m.insert("queue".into(), json!(j.queue));
    m.insert("run_at".into(), iso8601_opt(j.run_at));
    m.insert("locked_at".into(), iso8601_opt(j.locked_at));
    m.insert("failed_at".into(), iso8601_opt(j.failed_at));
    m.insert("locked_by".into(), json!(j.locked_by));
    m.insert("created_at".into(), iso8601_opt(j.created_at));
    m.insert("updated_at".into(), iso8601_opt(j.updated_at));
    m.insert("tag".into(), json!(j.tag));
    m.insert("max_attempts".into(), json!(j.max_attempts));
    m.insert("strand".into(), json!(j.strand));
    m.insert("shard_id".into(), json!(j.shard_id));
    m.insert("original_job_id".into(), json!(j.original_job_id));
    m.insert("source".into(), json!(j.source));
    m.insert("expires_at".into(), iso8601_opt(j.expires_at));
    m.insert("strand_order_override".into(), json!(j.strand_order_override));
    m.insert("singleton".into(), json!(j.singleton));
    m.insert("requeued_job_id".into(), json!(j.requeued_job_id));
    Value::Object(m)
}

fn parse_v1_flavor(s: &str) -> Option<V1Flavor> {
    match s {
        "current" => Some(V1Flavor::Current),
        "future" => Some(V1Flavor::Future),
        "failed" => Some(V1Flavor::Failed),
        "strand" => Some(V1Flavor::Strand),
        "tag" => Some(V1Flavor::Tag),
        _ => None,
    }
}

async fn index_action(call: Call, is_api: bool) -> Outcome {
    if !is_api && call.ctx.login.is_none() {
        return Err(Fallback("jobs_v1 unauthenticated browser route"));
    }
    if let Some(res) = require_site_admin_permission(&call, "view_jobs").await? {
        return Ok(res);
    }
    let flavor = call
        .params
        .get("flavor")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("current");
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    match call.params.get("only") {
        Some("running") => {
            let rows = db::running_jobs(pool).await?;
            let list: Vec<Value> = rows.iter().map(|j| delayed_job_as_json(j, false)).collect();
            Ok(call.json(json!({ "running": list })))
        }
        Some("tags") => {
            let current_only = match flavor {
                "current" => true,
                "all" => false,
                _ => return Err(Fallback("jobs#index invalid tags flavor")),
            };
            let rows = db::tag_counts(pool, current_only, now, POPULAR_TAG_COUNTS).await?;
            let list: Vec<Value> = rows
                .into_iter()
                .map(|r| json!({ "tag": r.tag, "count": r.count }))
                .collect();
            Ok(call.json(json!({ "tags": list })))
        }
        Some("jobs") => {
            let limit = match call.params.get("limit").filter(|s| !s.is_empty()) {
                Some(s) => s.parse::<i64>().map_err(|_| Fallback("jobs#index non-numeric limit"))?,
                None => DEFAULT_LIMIT,
            };
            let offset = call
                .params
                .get("offset")
                .map_or(0, api::paginate::ruby_to_i);
            let q = call.params.get("q").filter(|s| !s.trim().is_empty());

            let (jobs, total): (Vec<Value>, i64) = match flavor {
                "id" => match q {
                    Some(raw_id) => {
                        let id = api::paginate::ruby_to_i(raw_id);
                        match db::find_job(pool, id).await? {
                            Some(j) => (vec![delayed_job_as_json(&j, false)], 1),
                            None => (vec![], 0),
                        }
                    }
                    None => (vec![], 0),
                },
                "failed" => {
                    let rows = db::v1_list_failed_jobs(pool, limit, offset).await?;
                    let total = db::v1_jobs_count(pool, V1Flavor::Failed, None, now).await?;
                    (rows.iter().map(|j| failed_job_as_json(j, false)).collect(), total)
                }
                "current" | "future" => {
                    let f = parse_v1_flavor(flavor).unwrap();
                    let rows = db::v1_list_jobs(pool, f, None, now, limit, offset).await?;
                    let total = db::v1_jobs_count(pool, f, None, now).await?;
                    (rows.iter().map(|j| delayed_job_as_json(j, false)).collect(), total)
                }
                "strand" | "tag" => {
                    if let Some(query) = q {
                        let f = parse_v1_flavor(flavor).unwrap();
                        let rows = db::v1_list_jobs(pool, f, Some(query), now, limit, offset).await?;
                        let total = db::v1_jobs_count(pool, f, Some(query), now).await?;
                        (rows.iter().map(|j| delayed_job_as_json(j, false)).collect(), total)
                    } else {
                        (vec![], 0)
                    }
                }
                _ => return Err(Fallback("jobs#index invalid flavor")),
            };
            Ok(call.json(json!({ "jobs": jobs, "total": total })))
        }
        _ => Err(Fallback("jobs#index unknown only param")),
    }
}

async fn show_action(call: Call, raw_id: String, is_api: bool) -> Outcome {
    if !is_api && call.ctx.login.is_none() {
        return Err(Fallback("jobs_v1 unauthenticated browser route"));
    }
    if let Some(res) = require_site_admin_permission(&call, "view_jobs").await? {
        return Ok(res);
    }
    let id = parse_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    if call.params.get("flavor") == Some("failed") {
        let Some(job) = db::find_failed_job(pool, id).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        Ok(call.json(failed_job_as_json(&job, true)))
    } else {
        let Some(job) = db::find_job(pool, id).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        Ok(call.json(delayed_job_as_json(&job, true)))
    }
}

async fn batch_update_action(call: Call, is_api: bool) -> Outcome {
    if !is_api && call.ctx.login.is_none() {
        return Err(Fallback("jobs_v1 unauthenticated browser route"));
    }
    if let Some(res) = require_site_admin_permission(&call, "manage_jobs").await? {
        return Ok(res);
    }
    let action = match call.params.get("update_action") {
        Some("hold") => BulkAction::Hold,
        Some("unhold") => BulkAction::Unhold,
        Some("destroy") => BulkAction::Destroy,
        _ => return Err(Fallback("jobs#batch_update invalid update_action")),
    };
    let flavor_param = call.params.get("flavor").filter(|s| !s.trim().is_empty());
    let raw_ids = ruby_array(&call.params, "job_ids").unwrap_or_default();
    let non_empty_ids: Vec<String> = raw_ids.into_iter().filter(|s| !s.is_empty()).collect();

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    let count = if !non_empty_ids.is_empty() {
        let failed = flavor_param == Some("failed");
        if failed && action != BulkAction::Destroy {
            return Err(Fallback("jobs#batch_update non-destroy on failed jobs"));
        }
        let ids: Vec<i64> = non_empty_ids
            .iter()
            .map(|s| s.parse::<i64>().map_err(|_| Fallback("jobs#batch_update non-numeric job_id")))
            .collect::<Result<_, _>>()?;
        db::bulk_update(pool, action, BulkTarget::Ids { ids: &ids, failed }, now).await?
    } else if let Some(fl) = flavor_param {
        let Some(f) = parse_v1_flavor(fl) else {
            return Err(Fallback("jobs#batch_update invalid flavor"));
        };
        if f == V1Flavor::Failed && action != BulkAction::Destroy {
            return Err(Fallback("jobs#batch_update non-destroy on failed jobs"));
        }
        let q = call.params.get("q");
        db::bulk_update(pool, action, BulkTarget::Flavor { flavor: f, query: q }, now).await?
    } else {
        0
    };

    Ok(call.json(json!({ "status": "OK", "count": count })))
}
