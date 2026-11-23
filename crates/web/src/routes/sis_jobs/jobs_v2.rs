//! `JobsV2Controller`: `/api/v1/jobs2/*`.

use std::collections::HashMap;

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post, put};
use canvas_db::sis_jobs_rows::{
    self as db, Bucket, DelayedJobRow, FailedJobRow, GroupBy, UnblockResult, V2ListFilter, V2Scope,
};
use canvas_jobs::progress;
use canvas_jobs::queue::priority;
use canvas_jobs::ruby::{RubyOptions, RubyValue, Target, progress_process_job, shard_id_from_default};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::{
    Outcome, iso8601, iso8601_opt, parse_id, parse_iso8601_strict, require_site_admin_permission, ruby_array,
    strip_json,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page};
use crate::routes::ported;

const SEARCH_LIMIT: i64 = 100;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/jobs2/throttle/check", ported(get(throttle_check)))
        .route("/api/v1/jobs2/throttle", ported(put(throttle)))
        .route("/api/v1/jobs2/manage", ported(put(manage)))
        .route("/api/v1/jobs2/unstuck", ported(put(unstuck)))
        .route("/api/v1/jobs2/{id}/requeue", ported(post(requeue)))
        .route("/api/v1/jobs2/{bucket}/by_tag/search", ported(get(search_tag)))
        .route("/api/v1/jobs2/{bucket}/by_strand/search", ported(get(search_strand)))
        .route("/api/v1/jobs2/{bucket}/by_singleton/search", ported(get(search_singleton)))
        .route("/api/v1/jobs2/{bucket}/by_tag", ported(get(grouped_tag)))
        .route("/api/v1/jobs2/{bucket}/by_strand", ported(get(grouped_strand)))
        .route("/api/v1/jobs2/{bucket}/by_singleton", ported(get(grouped_singleton)))
        .route("/api/v1/jobs2/{segment}", ported(get(list_or_lookup)))
}

async fn grouped_tag(State(app): State<AppState>, Path(bucket): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| grouped_info_action(call, bucket, GroupBy::Tag)).await
}
async fn grouped_strand(State(app): State<AppState>, Path(bucket): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| grouped_info_action(call, bucket, GroupBy::Strand)).await
}
async fn grouped_singleton(State(app): State<AppState>, Path(bucket): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| grouped_info_action(call, bucket, GroupBy::Singleton)).await
}

async fn search_tag(State(app): State<AppState>, Path(bucket): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| search_action(call, bucket, GroupBy::Tag)).await
}
async fn search_strand(State(app): State<AppState>, Path(bucket): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| search_action(call, bucket, GroupBy::Strand)).await
}
async fn search_singleton(State(app): State<AppState>, Path(bucket): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| search_action(call, bucket, GroupBy::Singleton)).await
}

async fn list_or_lookup(State(app): State<AppState>, Path(segment): Path<String>, req: Request) -> Response {
    let clean = strip_json(&segment).to_string();
    if let Some(bucket) = Bucket::parse(&clean) {
        api::serve(app, req, move |call| list_action(call, bucket)).await
    } else if !clean.is_empty() && clean.bytes().all(|b| b.is_ascii_digit()) {
        api::serve(app, req, move |call| lookup_action(call, clean)).await
    } else {
        let (parts, body) = req.into_parts();
        crate::proxy::forward_parts(&app, parts, body, "jobs2 unported route").await
    }
}

async fn manage(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, manage_action).await
}

async fn requeue(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| requeue_action(call, id)).await
}

async fn unstuck(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, unstuck_action).await
}

async fn throttle_check(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, throttle_check_action).await
}

async fn throttle(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, throttle_action).await
}

async fn build_scope(call: &Call, bucket: Bucket) -> Result<V2Scope, Fallback> {
    let start_date = call.params.get("start_date").and_then(parse_iso8601_strict);
    let end_date = call.params.get("end_date").and_then(parse_iso8601_strict);
    let pool = call.ctx.app.db.default_pool();
    let shard_ids = match call.params.get("scope") {
        Some("account") => return Err(Fallback("jobs2 account scope")),
        Some("shard") => {
            let sid = canvas_db::default_shard_id(pool).await?;
            Some(vec![sid])
        }
        Some("cluster") => {
            let sid = canvas_db::default_shard_id(pool).await?;
            Some(db::cluster_shard_ids_for_shard(pool, sid).await?)
        }
        _ => None,
    };
    Ok(V2Scope {
        bucket,
        now: call.ctx.clock.now_naive(),
        start_date,
        end_date,
        shard_ids,
    })
}

fn elapsed_seconds(now: NaiveDateTime, then: NaiveDateTime) -> Value {
    let us = (now - then).num_microseconds().unwrap_or(0);
    let secs = us as f64 / 1_000_000.0;
    serde_json::Number::from_f64(secs).map_or(Value::Null, Value::Number)
}

fn info_value(bucket: Bucket, now: NaiveDateTime, ts: Option<NaiveDateTime>) -> Value {
    match (bucket, ts) {
        (Bucket::Queued | Bucket::Running, Some(t)) => elapsed_seconds(now, t),
        (Bucket::Future | Bucket::Failed, Some(t)) => Value::String(iso8601(t)),
        (_, None) => Value::Null,
    }
}

fn infer_bucket_active(j: &DelayedJobRow, now: NaiveDateTime) -> &'static str {
    if j.locked_at.is_some() && j.locked_by.as_deref() != Some(db::ON_HOLD_LOCKED_BY) {
        "running"
    } else if j.run_at <= now {
        "queued"
    } else {
        "future"
    }
}

fn v2_active_job_json(j: &DelayedJobRow, bucket: Option<Bucket>, now: NaiveDateTime) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), json!(j.id));
    m.insert("tag".into(), json!(j.tag));
    m.insert("strand".into(), json!(j.strand));
    m.insert("singleton".into(), json!(j.singleton));
    m.insert("shard_id".into(), json!(j.shard_id));
    m.insert("max_concurrent".into(), json!(j.max_concurrent));
    m.insert("priority".into(), json!(j.priority));
    m.insert("attempts".into(), json!(j.attempts));
    m.insert("max_attempts".into(), json!(j.max_attempts));
    m.insert("locked_by".into(), json!(j.locked_by));
    m.insert("run_at".into(), Value::String(iso8601(j.run_at)));
    m.insert("locked_at".into(), iso8601_opt(j.locked_at));
    m.insert("handler".into(), json!(j.handler));
    if let Some(b) = bucket {
        let ts = match b {
            Bucket::Queued | Bucket::Future => Some(j.run_at),
            Bucket::Running => j.locked_at,
            Bucket::Failed => j.failed_at,
        };
        m.insert("info".into(), info_value(b, now, ts));
    } else {
        m.insert("bucket".into(), json!(infer_bucket_active(j, now)));
    }
    Value::Object(m)
}

fn v2_failed_job_json(j: &FailedJobRow, bucket: Option<Bucket>, now: NaiveDateTime) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), json!(j.id));
    m.insert("tag".into(), json!(j.tag));
    m.insert("strand".into(), json!(j.strand));
    m.insert("singleton".into(), json!(j.singleton));
    m.insert("shard_id".into(), json!(j.shard_id));
    m.insert("priority".into(), json!(j.priority));
    m.insert("attempts".into(), json!(j.attempts));
    m.insert("max_attempts".into(), json!(j.max_attempts));
    m.insert("locked_by".into(), json!(j.locked_by));
    m.insert("run_at".into(), iso8601_opt(j.run_at));
    m.insert("locked_at".into(), iso8601_opt(j.locked_at));
    m.insert("handler".into(), json!(j.handler));
    m.insert("failed_at".into(), iso8601_opt(j.failed_at));
    m.insert("original_job_id".into(), json!(j.original_job_id));
    m.insert("requeued_job_id".into(), json!(j.requeued_job_id));
    m.insert("last_error".into(), json!(j.last_error));
    if let Some(b) = bucket {
        m.insert("info".into(), info_value(b, now, j.failed_at));
    } else {
        m.insert("bucket".into(), json!("failed"));
    }
    Value::Object(m)
}

async fn grouped_info_action(call: Call, bucket_raw: String, group: GroupBy) -> Outcome {
    if let Some(res) = require_site_admin_permission(&call, "view_jobs").await? {
        return Ok(res);
    }
    let Some(bucket) = Bucket::parse(&bucket_raw) else {
        return Err(Fallback("jobs2 invalid bucket"));
    };
    let scope = build_scope(&call, bucket).await?;
    let pool = call.ctx.app.db.default_pool();
    let total = db::v2_grouped_info_count(pool, &scope, group).await?;
    let Some(page) = Page::from_params(&call.params, total as usize) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let offset = i64::try_from((page.current - 1) * i128::from(page.per_page))
        .map_err(|_| Fallback("jobs2 page past i64"))?;
    let rows = db::v2_grouped_info(pool, &scope, group, call.params.get("order"), page.per_page, offset).await?;

    let statuses: HashMap<String, bool> =
        if matches!(group, GroupBy::Strand | GroupBy::Singleton) && matches!(bucket, Bucket::Queued | Bucket::Future) {
            let vals: Vec<String> = rows.iter().map(|r| r.group_val.clone()).collect();
            db::v2_group_statuses(pool, group, &vals).await?.into_iter().collect()
        } else {
            HashMap::new()
        };

    let now = call.ctx.clock.now_naive();
    let col = group.col();
    let body: Vec<Value> = rows
        .into_iter()
        .map(|row| {
            let mut m = Map::new();
            m.insert("count".into(), json!(row.count));
            m.insert(col.into(), Value::String(row.group_val.clone()));
            m.insert("info".into(), info_value(bucket, now, row.agg_time));
            if let Some(&orphaned) = statuses.get(&row.group_val) {
                m.insert("orphaned".into(), Value::Bool(orphaned));
            }
            Value::Object(m)
        })
        .collect();

    let base = format!("{}/api/v1/jobs2/{bucket_raw}/by_{col}", call.origin);
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

async fn list_action(call: Call, bucket: Bucket) -> Outcome {
    if let Some(res) = require_site_admin_permission(&call, "view_jobs").await? {
        return Ok(res);
    }
    if call.params.get("account_id").is_some_and(|s| !s.trim().is_empty()) {
        return Err(Fallback("jobs2 account_id filter"));
    }
    let scope = build_scope(&call, bucket).await?;
    let non_empty = |k: &str| call.params.get(k).filter(|s| !s.trim().is_empty()).map(str::to_string);
    let shard_id = match non_empty("shard_id") {
        Some(s) => Some(s.parse::<i64>().map_err(|_| Fallback("jobs2 non-numeric shard_id"))?),
        None => None,
    };
    let filter = V2ListFilter {
        tag: non_empty("tag"),
        strand: non_empty("strand"),
        singleton: non_empty("singleton"),
        shard_id,
    };
    let pool = call.ctx.app.db.default_pool();
    let total = db::v2_list_count(pool, &scope, &filter).await?;
    let Some(page) = Page::from_params(&call.params, total as usize) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let offset = i64::try_from((page.current - 1) * i128::from(page.per_page))
        .map_err(|_| Fallback("jobs2 page past i64"))?;
    let order = call.params.get("order");
    let now = call.ctx.clock.now_naive();

    let body: Vec<Value> = if bucket == Bucket::Failed {
        db::v2_list_failed_jobs(pool, &scope, &filter, order, page.per_page, offset)
            .await?
            .iter()
            .map(|j| v2_failed_job_json(j, Some(bucket), now))
            .collect()
    } else {
        db::v2_list_jobs(pool, &scope, &filter, order, page.per_page, offset)
            .await?
            .iter()
            .map(|j| v2_active_job_json(j, Some(bucket), now))
            .collect()
    };

    let bucket_str = match bucket {
        Bucket::Queued => "queued",
        Bucket::Running => "running",
        Bucket::Future => "future",
        Bucket::Failed => "failed",
    };
    let base = format!("{}/api/v1/jobs2/{bucket_str}", call.origin);
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

async fn search_action(call: Call, bucket_raw: String, group: GroupBy) -> Outcome {
    if let Some(res) = require_site_admin_permission(&call, "view_jobs").await? {
        return Ok(res);
    }
    let Some(bucket) = Bucket::parse(&bucket_raw) else {
        return Err(Fallback("jobs2 invalid bucket"));
    };
    let Some(term) = call.params.get("term").filter(|s| !s.trim().is_empty()) else {
        return Err(Fallback("jobs2 ActionController::BadRequest"));
    };
    let scope = build_scope(&call, bucket).await?;
    let pool = call.ctx.app.db.default_pool();
    let rows = db::v2_search(pool, &scope, group, term, SEARCH_LIMIT).await?;
    let mut map = Map::new();
    for (k, count) in rows {
        map.insert(k.unwrap_or_default(), json!(count));
    }
    Ok(call.json(Value::Object(map)))
}

async fn lookup_action(call: Call, raw_id: String) -> Outcome {
    if let Some(res) = require_site_admin_permission(&call, "view_jobs").await? {
        return Ok(res);
    }
    let id = parse_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let (active, failed) = db::v2_lookup(pool, id).await?;
    let mut out = Vec::with_capacity(active.len() + failed.len());
    for j in &active {
        out.push(v2_active_job_json(j, None, now));
    }
    for j in &failed {
        out.push(v2_failed_job_json(j, None, now));
    }
    Ok(call.json(Value::Array(out)))
}

async fn manage_action(call: Call) -> Outcome {
    if let Some(res) = require_site_admin_permission(&call, "manage_jobs").await? {
        return Ok(res);
    }
    let Some(strand) = call.params.get("strand").filter(|s| !s.trim().is_empty()) else {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "missing strand" }),
        )));
    };
    let max_concurrent = call
        .params
        .get("max_concurrent")
        .filter(|s| !s.trim().is_empty())
        .map(|s| api::paginate::ruby_to_i(s) as i32);
    let priority = call
        .params
        .get("priority")
        .filter(|s| !s.trim().is_empty())
        .map(|s| api::paginate::ruby_to_i(s) as i32);
    if max_concurrent.is_none() && priority.is_none() {
        return Err(Fallback("jobs2 manage with empty update args"));
    }
    let pool = call.ctx.app.db.default_pool();
    match db::manage_strand(pool, strand, max_concurrent, priority).await? {
        Ok(count) => Ok(call.json(json!({ "status": "OK", "count": count }))),
        Err(()) => Err(Fallback("jobs2 manage blocked strand")),
    }
}

async fn requeue_action(call: Call, raw_id: String) -> Outcome {
    if let Some(res) = require_site_admin_permission(&call, "manage_jobs").await? {
        return Ok(res);
    }
    let id = parse_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let Some(job) = db::requeue_failed_job(pool, id, now).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    Ok(call.json(v2_active_job_json(&job, None, now)))
}

async fn unstuck_action(call: Call) -> Outcome {
    if let Some(res) = require_site_admin_permission(&call, "manage_jobs").await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    if let Some(strand) = call.params.get("strand").filter(|s| !s.trim().is_empty()) {
        return match db::unblock_strand(pool, strand).await? {
            UnblockResult::Blocked => Ok(call.json(json!({ "status": "blocked" }))),
            UnblockResult::NotFound => Ok(call.error(ApiError::NotFound)),
            UnblockResult::Unblocked(count) => Ok(call.json(json!({ "status": "OK", "count": count }))),
        };
    }
    if let Some(singleton) = call.params.get("singleton").filter(|s| !s.trim().is_empty()) {
        return match db::unblock_singleton(pool, singleton).await? {
            UnblockResult::Blocked => Ok(call.json(json!({ "status": "blocked" }))),
            UnblockResult::NotFound => Ok(call.error(ApiError::NotFound)),
            UnblockResult::Unblocked(count) => Ok(call.json(json!({ "status": "OK", "count": count }))),
        };
    }
    let Some(me) = call.ctx.login.as_ref().map(|l| l.user.id) else {
        return Err(Fallback("jobs2 unstuck without user"));
    };
    let shard_ids: Vec<RubyValue> = ruby_array(&call.params, "job_shards")
        .unwrap_or_default()
        .into_iter()
        .map(RubyValue::Str)
        .collect();
    let now = call.ctx.clock.now_naive();
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = shard_id_from_default(default_shard);
    let mut tx = pool.begin().await?;
    let p = progress::create(&mut tx, "JobsV2Controller::run_unstucker!", "User", me, None, now).await?;
    let opts = RubyOptions {
        priority: priority::HIGH,
        max_attempts: 1,
        shard_id,
        ..RubyOptions::default()
    };
    progress_process_job(
        &mut tx,
        &p,
        Target::Class("JobsV2Controller".into()),
        "run_unstucker!",
        vec![],
        vec![("shard_ids".into(), RubyValue::Array(shard_ids))],
        opts,
        false,
        now,
    )
    .await
    .map_err(|_| Fallback("jobs2 unstuck enqueue error"))?;
    tx.commit().await?;
    Ok(call.json(json!({
        "status": "pending",
        "progress": p.json(None, &call.origin)
    })))
}

async fn throttle_check_action(call: Call) -> Outcome {
    if let Some(res) = require_site_admin_permission(&call, "view_jobs").await? {
        return Ok(res);
    }
    let Some(term) = call.params.get("term").filter(|s| !s.trim().is_empty()) else {
        return Err(Fallback("jobs2 ActionController::BadRequest"));
    };
    let shard_id = match call.params.get("shard_id").filter(|s| !s.trim().is_empty()) {
        Some(s) => Some(s.parse::<i64>().map_err(|_| Fallback("jobs2 non-numeric shard_id"))?),
        None => None,
    };
    let pool = call.ctx.app.db.default_pool();
    let (matched_jobs, matched_tags) = db::throttle_check(pool, term, shard_id).await?;
    Ok(call.json(json!({
        "matched_jobs": matched_jobs,
        "matched_tags": matched_tags
    })))
}

fn random_alphanumeric(len: usize) -> String {
    const ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut bytes = vec![0u8; len];
    getrandom::fill(&mut bytes).expect("OS randomness");
    bytes
        .into_iter()
        .map(|b| ALPHABET[(b as usize) % ALPHABET.len()] as char)
        .collect()
}

async fn throttle_action(call: Call) -> Outcome {
    if let Some(res) = require_site_admin_permission(&call, "manage_jobs").await? {
        return Ok(res);
    }
    let Some(term) = call.params.get("term").filter(|s| !s.trim().is_empty()) else {
        return Err(Fallback("jobs2 ActionController::BadRequest"));
    };
    let shard_id = match call.params.get("shard_id").filter(|s| !s.trim().is_empty()) {
        Some(s) => Some(s.parse::<i64>().map_err(|_| Fallback("jobs2 non-numeric shard_id"))?),
        None => None,
    };
    let max_concurrent = call
        .params
        .get("max_concurrent")
        .map_or(1, |s| api::paginate::ruby_to_i(s) as i32);
    let new_strand = format!("tmp_strand_{}", random_alphanumeric(16));
    let pool = call.ctx.app.db.default_pool();
    let job_count = db::apply_temp_strand(pool, term, shard_id, max_concurrent, &new_strand).await?;
    Ok(call.json(json!({
        "job_count": job_count,
        "new_strand": new_strand
    })))
}
