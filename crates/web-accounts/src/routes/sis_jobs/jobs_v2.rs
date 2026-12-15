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
        .route("/api/v1/jobs2/clusters", ported(get(clusters)))
        .route("/api/v1/jobs2/clusters.json", ported(get(clusters)))
        .route("/api/v1/jobs2/stuck/strands", ported(get(stuck_strands)))
        .route("/api/v1/jobs2/stuck/strands.json", ported(get(stuck_strands)))
        .route("/api/v1/jobs2/stuck/singletons", ported(get(stuck_singletons)))
        .route("/api/v1/jobs2/stuck/singletons.json", ported(get(stuck_singletons)))
        .route("/jobs", ported(get(jobs_redirect)))
        .route("/jobs_v2", ported(get(jobs_v2_index)))
        .route("/job_stats", ported(get(job_stats_index)))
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
    } else {
        api::serve(app, req, move |call| lookup_action(call, clean)).await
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

/// A shard without the account filter column raises StatementInvalid.
/// Include the cursor that libpq prints for the actual query.
fn query_error((error, sql): db::V2QueryError) -> Fallback {
    use crate::routes::users::pg_error;
    if let Some(pg) = canvas_db::pg_error::parts(&error)
        && let Some(class) = pg_error::pg_class(&pg.code)
    {
        let text = pg_error::libpq_message("ERROR", &pg.message, &sql, pg.position);
        return Fallback::raised("ActiveRecord::StatementInvalid", format!("{class}: {text} caused by {text}"));
    }
    api::raised::db_err(error)
}

async fn build_scope(call: &Call, bucket: Bucket) -> Result<V2Scope, Fallback> {
    let start_date = call.params.get("start_date").and_then(parse_iso8601_strict);
    let end_date = call.params.get("end_date").and_then(parse_iso8601_strict);
    let pool = call.ctx.app.db.default_pool();
    let shard_ids = match call.params.get("scope") {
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
        account_id: (call.params.get("scope") == Some("account")).then_some(call.ctx.domain_root_account.id),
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
        return Err(Fallback::raised("UncaughtThrowError", "uncaught throw :abort".into()));
    };
    let scope = build_scope(&call, bucket).await?;
    let pool = call.ctx.app.db.default_pool();
    let total = db::v2_grouped_info_count(pool, &scope, group).await.map_err(query_error)?;
    let Some(page) = Page::from_params(&call.params, total as usize) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let rows = match i64::try_from((page.current - 1) * i128::from(page.per_page)) {
        Ok(offset) => db::v2_grouped_info(pool, &scope, group, call.params.get("order"), page.per_page, offset).await?,
        Err(_) => vec![],
    };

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
    let scope = build_scope(&call, bucket).await?;
    let non_empty = |k: &str| call.params.get(k).filter(|s| !s.trim().is_empty()).map(str::to_string);
    let shard_id = non_empty("shard_id").map(|s| api::paginate::ruby_to_i(&s));
    let filter = V2ListFilter {
        account_id: non_empty("account_id").map(|s| api::paginate::ruby_to_i(&s)),
        tag: non_empty("tag"),
        strand: non_empty("strand"),
        singleton: non_empty("singleton"),
        shard_id,
    };
    let pool = call.ctx.app.db.default_pool();
    let total = db::v2_list_count(pool, &scope, &filter).await.map_err(query_error)?;
    let Some(page) = Page::from_params(&call.params, total as usize) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let order = call.params.get("order");
    let now = call.ctx.clock.now_naive();

    let body: Vec<Value> = match i64::try_from((page.current - 1) * i128::from(page.per_page)) {
        Ok(offset) if bucket == Bucket::Failed => {
            db::v2_list_failed_jobs(pool, &scope, &filter, order, page.per_page, offset)
                .await?
                .iter()
                .map(|j| v2_failed_job_json(j, Some(bucket), now))
                .collect()
        }
        Ok(offset) => db::v2_list_jobs(pool, &scope, &filter, order, page.per_page, offset)
            .await?
            .iter()
            .map(|j| v2_active_job_json(j, Some(bucket), now))
            .collect(),
        Err(_) => vec![],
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
        return Err(Fallback::raised("UncaughtThrowError", "uncaught throw :abort".into()));
    };
    let Some(term) = call.params.get("term").filter(|s| !s.trim().is_empty()) else {
        return Err(Fallback::raised("ActionController::BadRequest", "ActionController::BadRequest".into()));
    };
    let scope = build_scope(&call, bucket).await?;
    let pool = call.ctx.app.db.default_pool();
    let rows = db::v2_search(pool, &scope, group, term, SEARCH_LIMIT).await.map_err(query_error)?;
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
    // `Delayed::Job.where(id:)` and `Failed.where(id:).or(where(original_job_id: id))`;
    // 0 matches no row
    let id = crate::api::find::where_id(strip_json(&raw_id)).unwrap_or(0);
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
        return Err(Fallback::raised("ArgumentError", "Empty list of attributes to change".into()));
    }
    let pool = call.ctx.app.db.default_pool();
    match db::manage_strand(pool, strand, max_concurrent, priority).await? {
        Ok(count) => Ok(call.json(json!({ "status": "OK", "count": count }))),
        // write-safety: `manage_strand` rolls its update back before `Err(())`
        Err(()) => Err(Fallback::raised(
            "SwitchmanInstJobs::JobsBlockedError",
            "SwitchmanInstJobs::JobsBlockedError".into(),
        )),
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
    let me = call.ctx.login.as_ref().map(|l| l.user.id).expect("require_site_admin_permission requires a login");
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
    .map_err(Fallback::after_write)?;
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
        return Err(Fallback::raised("ActionController::BadRequest", "missing term".into()));
    };
    let shard_id = call
        .params
        .get("shard_id")
        .filter(|s| !s.trim().is_empty())
        .map(api::paginate::ruby_to_i);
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
        return Err(Fallback::raised("ActionController::BadRequest", "missing term".into()));
    };
    let shard_id = call
        .params
        .get("shard_id")
        .filter(|s| !s.trim().is_empty())
        .map(api::paginate::ruby_to_i);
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

// Additions to `rust/crates/web/src/routes/sis_jobs/jobs_v2.rs`:
// Routes to add in `pub fn routes()`:
//   .route("/api/v1/jobs2/clusters", ported(get(clusters)))
//   .route("/api/v1/jobs2/clusters.json", ported(get(clusters)))
//   .route("/api/v1/jobs2/stuck/strands", ported(get(stuck_strands)))
//   .route("/api/v1/jobs2/stuck/strands.json", ported(get(stuck_strands)))
//   .route("/api/v1/jobs2/stuck/singletons", ported(get(stuck_singletons)))
//   .route("/api/v1/jobs2/stuck/singletons.json", ported(get(stuck_singletons)))
//   .route("/jobs", ported(get(jobs_redirect)))
//   .route("/jobs_v2", ported(get(jobs_v2_index)))
//   .route("/job_stats", ported(get(job_stats_index)))

async fn clusters(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, clusters_action).await
}

async fn stuck_strands(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, stuck_strands_action).await
}

async fn stuck_singletons(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, stuck_singletons_action).await
}

async fn jobs_redirect(State(app): State<AppState>, req: Request) -> Response {
    crate::routes::auth::login_redirect::serve_user(app, req, jobs_redirect_page).await
}

async fn jobs_v2_index(State(app): State<AppState>, req: Request) -> Response {
    crate::routes::auth::login_redirect::serve_user(app, req, jobs_v2_index_page).await
}

async fn job_stats_index(State(app): State<AppState>, req: Request) -> Response {
    crate::routes::auth::login_redirect::serve_user(app, req, job_stats_page).await
}

async fn clusters_action(call: Call) -> Outcome {
    if let Some(res) = require_site_admin_permission(&call, "view_jobs").await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let filter_ids: Vec<i64> = ruby_array(&call.params, "job_shards")
        .unwrap_or_default()
        .into_iter()
        .filter_map(|s| s.trim().parse::<i64>().ok())
        .collect();

    let mut shards = canvas_db::auth_admin_rows::list_delayed_job_shards(pool).await?;
    if !filter_ids.is_empty() {
        shards.retain(|s| filter_ids.contains(&s.id));
    }

    // Default per_page is 1 (`Api.paginate(scope, self, api_v1_job_clusters_url, default_per_page: 1)`)
    let total = shards.len();
    let per_page = call
        .params
        .get("per_page")
        .map(|s| api::paginate::ruby_to_i(s).clamp(1, 100))
        .unwrap_or(1);
    let current = match call.params.get("page") {
        None | Some("") => 1usize,
        Some(p) => {
            let n = api::paginate::ruby_to_i(p);
            if n < 1 {
                return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
            }
            n as usize
        }
    };
    let page = Page {
        current: current as i128,
        per_page,
        total: total as i64,
    };
    let slice = page.slice(&shards);
    let now = call.ctx.clock.now_naive();
    let mut out = Vec::with_capacity(slice.len());
    for s in slice {
        let block_stranded = canvas_db::auth_admin_rows::shard_ids_block_stranded(pool, s.id).await?;
        let jobs_held = canvas_db::auth_admin_rows::shard_ids_jobs_held(pool, s.id).await?;
        let mut tx = canvas_db::shards::read_on(pool, Some(s.id)).await.map_err(api::raised::db_err)?;
        let domain = canvas_db::auth_admin_rows::first_active_account_domain(&mut tx).await;
        let host = domain.unwrap_or_else(|| {
            call.origin
                .trim_start_matches("http://")
                .trim_start_matches("https://")
                .to_string()
        });
        let counts =
            canvas_db::auth_admin_rows::delayed_job_cluster_counts(&mut tx, now, db::ON_HOLD_LOCKED_BY)
                .await.map_err(api::raised::db_err)?;
        tx.commit().await.map_err(api::raised::db_err)?;

        out.push(json!({
            "id": s.id,
            "database_server_id": s.database_server_id,
            "block_stranded_shard_ids": block_stranded,
            "jobs_held_shard_ids": jobs_held,
            "domain": host,
            "counts": {
                "queued": counts.queued,
                "running": counts.running,
                "future": counts.future,
                "blocked": counts.blocked,
            },
        }));
    }

    let link = page.link_header(&format!("{}/api/v1/jobs2/clusters", call.origin), &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

async fn check_job_shard(call: &Call) -> Result<Result<Option<i64>, Response>, Fallback> {
    let Some(raw) = call.params.get("job_shard").filter(|s| !s.trim().is_empty()) else {
        return Ok(Ok(None));
    };
    let id = api::paginate::ruby_to_i(raw);
    let pool = call.ctx.app.db.default_pool();
    let Some(jobs) = db::job_shard(pool, id).await? else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    if jobs.is_some_and(|j| j != id) {
        return Ok(Err(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "not a job shard" }),
        ))));
    }
    Ok(Ok(Some(id)))
}

async fn stuck_strands_action(call: Call) -> Outcome {
    if let Some(res) = require_site_admin_permission(&call, "view_jobs").await? {
        return Ok(res);
    }
    let shard = match check_job_shard(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let mut tx = canvas_db::shards::read_on(call.ctx.app.db.default_pool(), shard).await.map_err(api::raised::db_err)?;
    let rows = canvas_db::auth_admin_rows::stuck_strands(&mut tx).await.map_err(api::raised::db_err)?;
    tx.commit().await.map_err(api::raised::db_err)?;
    let Some(page) = Page::from_params(&call.params, rows.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let slice = page.slice(&rows);
    let out: Vec<Value> = slice
        .iter()
        .map(|(name, count)| json!({ "name": name, "count": count }))
        .collect();
    let link = page.link_header(&format!("{}/api/v1/jobs2/stuck/strands", call.origin), &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

async fn stuck_singletons_action(call: Call) -> Outcome {
    if let Some(res) = require_site_admin_permission(&call, "view_jobs").await? {
        return Ok(res);
    }
    let shard = match check_job_shard(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let mut tx = canvas_db::shards::read_on(call.ctx.app.db.default_pool(), shard).await.map_err(api::raised::db_err)?;
    let rows = canvas_db::auth_admin_rows::stuck_singletons(&mut tx).await.map_err(api::raised::db_err)?;
    tx.commit().await.map_err(api::raised::db_err)?;
    let Some(page) = Page::from_params(&call.params, rows.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let slice = page.slice(&rows);
    let out: Vec<Value> = slice
        .iter()
        .map(|(name, count)| json!({ "name": name, "count": count }))
        .collect();
    let link = page.link_header(
        &format!("{}/api/v1/jobs2/stuck/singletons", call.origin),
        &call.params,
    );
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

async fn check_site_admin_view_jobs_html(
    req: &crate::page::Req,
) -> Result<Result<(crate::page::Shell, crate::page::AccountShell), Response>, Fallback> {
    let shell = crate::page::Shell::load(req).await?;
    let ctx =
        crate::page::AccountShell::load_site_admin(req, &shell, &["view_jobs", "manage_jobs"])
            .await?;
    if !ctx.can("view_jobs") {
        return Ok(Err(crate::redirect::found(&format!("{}/", req.base_url()))));
    }
    Ok(Ok((shell, ctx)))
}

async fn jobs_redirect_page(mut req: crate::page::Req) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let (shell, _ctx) = match check_site_admin_view_jobs_html(&req).await? {
        Ok(pair) => pair,
        Err(res) => return Ok(res),
    };
    let pool = req.ctx.app.db.default_pool();
    let env_flags = canvas_flags::Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let sa_target = canvas_flags::Target::account(&env_flags, shell.site_admin)
        .await
        .map_err(crate::api::raised::db_err)?;
    let v2 = env_flags
        .feature_enabled(&sa_target, "jobs_v2")
        .await
        .map_err(crate::api::raised::db_err)?;
    let dest = if v2 {
        format!("{}/jobs_v2", req.base_url())
    } else {
        format!("{}/jobs_v1", req.base_url())
    };
    Ok(crate::redirect::found(&dest))
}

async fn jobs_v2_index_page(mut req: crate::page::Req) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let (shell, ctx) = match check_site_admin_view_jobs_html(&req).await? {
        Ok(pair) => pair,
        Err(res) => return Ok(res),
    };
    let l = shell.locale.as_str();
    let pool = req.ctx.app.db.default_pool();
    let shard_meta = canvas_db::auth_admin_rows::default_shard_meta(pool).await?;
    let shard_name = shard_meta
        .as_ref()
        .and_then(|(n, _)| n.as_deref())
        .filter(|s| !s.is_empty())
        .unwrap_or("public");
    let cluster_db = shard_meta
        .as_ref()
        .and_then(|(_, db)| db.as_deref())
        .filter(|s| !s.is_empty());
    let acct_name = shell.root.name.as_deref().unwrap_or("");
    let mut filter = Map::new();
    filter.insert(
        "jobs_server".into(),
        match cluster_db {
            Some(srv) => Value::String(crate::i18n::t_inferred(l, "Server: %{server}", &[("server", srv)])),
            None => Value::String(crate::i18n::t_inferred(l, "All Jobs", &[])),
        },
    );
    if let Some(c) = cluster_db {
        filter.insert(
            "cluster".into(),
            Value::String(crate::i18n::t_inferred(l, "Cluster: %{cluster}", &[("cluster", c)])),
        );
    }
    filter.insert(
        "shard".into(),
        Value::String(crate::i18n::t_inferred(l, "Shard: %{shard}", &[("shard", shard_name)])),
    );
    filter.insert(
        "account".into(),
        Value::String(crate::i18n::t_inferred(l, "Account: %{account}", &[("account", acct_name)])),
    );

    let mut env = Map::new();
    env.insert("manage_jobs".into(), Value::Bool(ctx.can("manage_jobs")));
    env.insert("jobs_scope_filter".into(), Value::Object(filter));

    let mut page = ctx.page(crate::page::Page {
        title: Some(crate::i18n::t_inferred(l, "Jobs Control Panel v2", &[])),
        css_bundles: vec!["jobs_v2"],
        deferred_js_bundles: vec!["jobs_v2"],
        active_tab: Some("jobs".into()),
        crumbs: vec![crate::page::Crumb::text(crate::i18n::t(l, "crumbs.jobs", "Jobs", &[]))],
        env,
        content: String::new(),
        ..crate::page::Page::default()
    });
    if let Some(first) = page.crumbs.first_mut() {
        first.name = crate::i18n::t(l, "crumbs.site_admin", "Site Admin", &[]);
        first.url = Some(format!("{}/accounts/site_admin", req.base_url()));
    }
    crate::page::render(&req, &shell, page).await
}

async fn job_stats_page(mut req: crate::page::Req) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let (shell, ctx) = match check_site_admin_view_jobs_html(&req).await? {
        Ok(pair) => pair,
        Err(res) => return Ok(res),
    };
    let l = shell.locale.as_str();
    let mut env = Map::new();
    env.insert("manage_jobs".into(), Value::Bool(ctx.can("manage_jobs")));
    let mut page = ctx.page(crate::page::Page {
        title: Some(crate::i18n::t_inferred(l, "Jobs Stats by Cluster", &[])),
        deferred_js_bundles: vec!["job_stats"],
        active_tab: Some("jobs".into()),
        crumbs: vec![crate::page::Crumb::text(crate::i18n::t_inferred(l, "Job Stats by Cluster", &[]))],
        env,
        content: String::new(),
        ..crate::page::Page::default()
    });
    if let Some(first) = page.crumbs.first_mut() {
        first.name = crate::i18n::t(l, "crumbs.site_admin", "Site Admin", &[]);
        first.url = Some(format!("{}/accounts/site_admin", req.base_url()));
    }
    crate::page::render(&req, &shell, page).await
}
