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
    let accept = crate::api::format::negotiated_accept(req.headers()).unwrap_or("");
    accept.contains("application/json") || accept.contains("text/javascript")
}

async fn index_v1(State(app): State<AppState>, req: Request) -> Response {
    if !wants_json(&req) {
        return crate::page::serve(app, req, html::index_page).await;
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
        return Err(Fallback::LOGIN_REQUIRED);
    }
    if let Some(res) = require_site_admin_permission(&call, "view_jobs").await? {
        return Ok(res);
    }
    // `before_action :set_site_admin_context, only: [:index]`
    let sa_id = crate::site_admin::id(&call.ctx).await?;
    crate::after_write::note_context("Account", sa_id);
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
                other => return Err(Fallback::raised("ArgumentError", format!("invalid flavor: {other}"))),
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
                Some(s) => s.trim().parse::<i64>().map_err(|_| {
                    Fallback::raised(
                        "ArgumentError",
                        format!("invalid value for Integer(): {}", crate::api::error_report::ruby_str(s)),
                    )
                })?,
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
                other => {
                    if q.is_some() {
                        return Err(Fallback::raised(
                            "ArgumentError",
                            format!("invalid flavor: {}", crate::api::error_report::ruby_str(other)),
                        ));
                    }
                    (vec![], 0)
                }
            };
            Ok(call.json(json!({ "jobs": jobs, "total": total })))
        }
        _ => Ok(call.error(ApiError::Json(
            axum::http::StatusCode::NOT_ACCEPTABLE,
            json!({ "errors": [{ "message": "An error occurred.", "error_code": "not_acceptable" }] }),
        ))),
    }
}

async fn show_action(call: Call, raw_id: String, is_api: bool) -> Outcome {
    if !is_api && call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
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
        return Err(Fallback::LOGIN_REQUIRED);
    }
    if let Some(res) = require_site_admin_permission(&call, "manage_jobs").await? {
        return Ok(res);
    }
    let action_name = call.params.get("update_action").unwrap_or("");
    let action = match action_name {
        "hold" => Some(BulkAction::Hold),
        "unhold" => Some(BulkAction::Unhold),
        "destroy" => Some(BulkAction::Destroy),
        _ => None,
    };
    let flavor_param = call.params.get("flavor").filter(|s| !s.trim().is_empty());
    let raw_ids = ruby_array(&call.params, "job_ids").unwrap_or_default();
    let non_empty_ids: Vec<String> = raw_ids.into_iter().filter(|s| !s.is_empty()).collect();

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    let count = if !non_empty_ids.is_empty() {
        let failed = flavor_param == Some("failed");
        if failed && matches!(action, Some(BulkAction::Hold | BulkAction::Unhold)) {
            return Err(Fallback::raised("RuntimeError", format!("Can't {action_name} failed jobs")));
        }
        let Some(action) = action else {
            return Ok(call.json(json!({ "status": "OK", "count": 0 })));
        };
        // `where(id: params[:job_ids])`
        let ids: Vec<i64> = non_empty_ids.iter().filter_map(|s| crate::api::find::where_id(s)).collect();
        db::bulk_update(pool, action, BulkTarget::Ids { ids: &ids, failed }, now).await?
    } else if let Some(fl) = flavor_param {
        let Some(f) = parse_v1_flavor(fl) else {
            return Err(Fallback::raised(
                "ArgumentError",
                format!("invalid flavor: {}", crate::api::error_report::ruby_str(fl)),
            ));
        };
        if f == V1Flavor::Failed && matches!(action, Some(BulkAction::Hold | BulkAction::Unhold)) {
            return Err(Fallback::raised("RuntimeError", format!("Can't {action_name} failed jobs")));
        }
        let Some(action) = action else {
            return Ok(call.json(json!({ "status": "OK", "count": 0 })));
        };
        let q = call.params.get("q");
        db::bulk_update(pool, action, BulkTarget::Flavor { flavor: f, query: q }, now).await?
    } else {
        0
    };

    Ok(call.json(json!({ "status": "OK", "count": count })))
}

/// `GET /jobs_v1` (HTML): `JobsController#index` `format.html`, the site
/// admin "Jobs CP" page. The grids load their rows from `/jobs_v1?only=`.
mod html {
use axum::response::Response;
use serde_json::{Map, json};

use crate::api::Fallback;
use crate::page::{self, AccountShell, Crumb, Page, Req, Shell};
use crate::redirect::html_escape;

const STYLE: &str = r##"<style type="text/css">
  #content {
    position: relative;
    padding: 10px;
  }
  span.has-failed-attempts, span.on-hold, span.slow {
    color: orange;
  }
  span.has-failed-max-attempts, span.super-slow {
    color: red;
  }
  dl#job-attributes dt {
    float:left;
    clear:left;
  }
  dl#job-attributes dd {
    padding-left: 2em;
    float:left;
  }
  #show-job {
    margin-left: 25px;
    float:left;
  }
  #show-job dt {
    font-weight: bold;
  }
  #show-job h4 {
    font-size: 14px;
  }
  h2 {
    font-size: 16px;
  }
  div.grid {
    border: 2px solid #ccc;
    margin-bottom: 10px;
  }
  #tags-wrapper h2 { float:left; }
  #tags-flavor {
    float:right;
  }
  #jobs-grid { float:left; margin-top: 6px; }
  .slick-row.ui-state-active {
    color: black;
    font-weight: normal;
  }
  .selected {
    background-color: #ddd;
  }
  .show-field-wrapper { display: none; }
  textarea.show-field { width: 850px; height: 630px; }
  .unloaded-id { color: #aaa; }
</style>"##;

const SHOW_JOB: &str = r##"<div id="show-job">
  <h2>Selected Job</h2>
  <h4>id: <a href="#" id="job-id-link"><span id="job-id" class="show-field">&nbsp;</span></a></h4>
  <h4>tag: <span id='job-tag' class='show-field'>&nbsp;</span></h4>
  <h4>strand: <span id='job-strand' class='show-field'>&nbsp;</span></h4>
  <h4>singleton: <span id='job-singleton' class='show-field'>&nbsp;</span></h4>
  <h4>shard: <span id='job-shard_id' class='show-field'>&nbsp;</span></h4>
  <table id='job-attributes' cellspacing="0">
    <tr>
      <td width="150">Priority:</td>
      <td id="job-priority" class="show-field">&nbsp;</td>
    </tr>
    <tr>
      <td>Attempts:</td>
      <td id="job-attempts" class="show-field">&nbsp;</td>
    </tr>
    <tr>
      <td>Max Attempts:</td>
      <td id="job-max_attempts" class="show-field">&nbsp;</td>
    </tr>
    <tr>
      <td>Locked By:</td>
      <td id="job-locked_by" class="show-field">&nbsp;</td>
    </tr>
    <tr>
      <td>Run At:</td>
      <td id="job-run_at" class="show-field">&nbsp;</td>
    </tr>
    <tr>
      <td>Locked At:</td>
      <td id="job-locked_at" class="show-field">&nbsp;</td>
    </tr>
    <tr>
      <td>Failed At:</td>
      <td id="job-failed_at" class="show-field">&nbsp;</td>
    </tr>
    <tr>
      <td>Original Job ID:</td>
      <td id="job-original_job_id" class="show-field">&nbsp;</td>
    </tr>
    <tr>
      <td>Handler:</td>
      <td><div id='job-handler-wrapper' /></td>
    </tr>
    <tr>
      <td>Last Error:</td>
      <td><div id='job-last_error-wrapper' /></td>
    </tr>
  </table>
</div>"##;

/// `options_for_select(pairs, selected)`.
fn options(pairs: &[(String, &str)], selected: &str) -> String {
    pairs
        .iter()
        .map(|(label, value)| {
            let sel = if *value == selected { "selected=\"selected\" " } else { "" };
            format!("<option {sel}value=\"{}\">{}</option>", html_escape(value), html_escape(label))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub async fn index_page(mut req: Req) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    // `set_site_admin_context`; `require_site_admin_with_permission(:view_jobs)`
    let ctx = AccountShell::load_site_admin(&req, &shell, &["manage_jobs"]).await?;
    if !ctx.can("view_jobs") {
        let msg = crate::i18n::t(
            &shell.locale,
            "application.errors.permission_denied",
            "You don't have permission to access that page",
            &[],
        );
        return crate::routes::auth::session_cookie::flash_redirect(
            &req.ctx,
            &format!("{}/", req.base_url()),
            "error",
            &msg,
            false,
        );
    }
    let manage = ctx.can("manage_jobs");
    let flavor = req.params.get("flavor").filter(|f| !f.is_empty()).unwrap_or("current").to_string();
    let q = req.params.get("q").filter(|q| !q.is_empty()).map(str::to_string);
    let base = format!("{}/jobs_v1", req.base_url());

    let jobs_opts = json!({
        "max_attempts": 1,
        "flavor": flavor,
        "url": format!("{base}?only=jobs"),
        "batch_update_url": format!("{base}/batch_update"),
        "job_url": base,
        "on_hold_attempt_count": 50,
        "limit": 100,
        "starting_query": q,
        "slow_threshold": 600,
        "super_slow_threshold": 3600,
    });
    let mut running_opts = jobs_opts.clone();
    running_opts["url"] = json!(format!("{base}?only=running"));
    running_opts["starting_query"] = json!(null);
    running_opts["refresh_rate"] = json!(2000);
    let tags_opts = json!({ "url": format!("{base}?only=tags"), "refresh_rate": 10000 });
    let mut env = Map::new();
    env.insert("JOBS".into(), json!({ "opts": jobs_opts, "running_opts": running_opts, "tags_opts": tags_opts }));

    let l = shell.locale.as_str();
    let left = crate::i18n::direction(l, "left");
    let right = crate::i18n::direction(l, "right");
    let style = STYLE
        .replace("float:left;", "__FLOAT_LEFT__")
        .replace("float:right;", &format!("float:{right};"))
        .replace("__FLOAT_LEFT__", &format!("float:{left};"))
        .replace("padding-left:", &format!("padding-{left}:"))
        .replace("margin-left:", &format!("margin-{left}:"));
    let t = |k: &str, d: &str| html_escape(&crate::i18n::t(l, k, d, &[]));
    let bl = |k: &str, d: &str| html_escape(&crate::i18n::before_label(l, &crate::i18n::t(l, k, d, &[])));
    let show_job = format!(
        r##"<div id="show-job">
  <h2>{sel_job}</h2>
  <h4>{id_lbl} <a href="#" id="job-id-link"><span id="job-id" class="show-field">&nbsp;</span></a></h4>
  <h4>{tag_lbl} <span id='job-tag' class='show-field'>&nbsp;</span></h4>
  <h4>{strand_lbl} <span id='job-strand' class='show-field'>&nbsp;</span></h4>
  <h4>{singleton_lbl} <span id='job-singleton' class='show-field'>&nbsp;</span></h4>
  <h4>{shard_lbl} <span id='job-shard_id' class='show-field'>&nbsp;</span></h4>
  <table id='job-attributes' cellspacing="0">
    <tr>
      <td width="150">{priority_lbl}</td>
      <td id="job-priority" class="show-field">&nbsp;</td>
    </tr>
    <tr>
      <td>{attempts_lbl}</td>
      <td id="job-attempts" class="show-field">&nbsp;</td>
    </tr>
    <tr>
      <td>{max_attempts_lbl}</td>
      <td id="job-max_attempts" class="show-field">&nbsp;</td>
    </tr>
    <tr>
      <td>{locked_by_lbl}</td>
      <td id="job-locked_by" class="show-field">&nbsp;</td>
    </tr>
    <tr>
      <td>{run_at_lbl}</td>
      <td id="job-run_at" class="show-field">&nbsp;</td>
    </tr>
    <tr>
      <td>{locked_at_lbl}</td>
      <td id="job-locked_at" class="show-field">&nbsp;</td>
    </tr>
    <tr>
      <td>{failed_at_lbl}</td>
      <td id="job-failed_at" class="show-field">&nbsp;</td>
    </tr>
    <tr>
      <td>{orig_id_lbl}</td>
      <td id="job-original_job_id" class="show-field">&nbsp;</td>
    </tr>
    <tr>
      <td>{handler_lbl}</td>
      <td><div id='job-handler-wrapper' /></td>
    </tr>
    <tr>
      <td>{last_err_lbl}</td>
      <td><div id='job-last_error-wrapper' /></td>
    </tr>
  </table>
</div>"##,
        sel_job = t("jobs.index.headings.selected_job", "Selected Job"),
        id_lbl = bl("jobs.index.labels.id", "id"),
        tag_lbl = bl("jobs.index.labels.tag", "tag"),
        strand_lbl = bl("jobs.index.labels.strand", "strand"),
        singleton_lbl = bl("jobs.index.labels.singleton", "singleton"),
        shard_lbl = bl("jobs.index.labels.shard", "shard"),
        priority_lbl = bl("jobs.index.labels.priority", "Priority"),
        attempts_lbl = bl("jobs.index.labels.num_attempts", "Attempts"),
        max_attempts_lbl = bl("jobs.index.labels.max_attempts", "Max Attempts"),
        locked_by_lbl = bl("jobs.index.labels.locked_by", "Locked By"),
        run_at_lbl = bl("jobs.index.labels.run_at", "Run At"),
        locked_at_lbl = bl("jobs.index.labels.locked_at", "Locked At"),
        failed_at_lbl = bl("jobs.index.labels.failed_at", "Failed At"),
        orig_id_lbl = bl("jobs.index.labels.original_job_id", "Original Job ID"),
        handler_lbl = bl("jobs.index.labels.handler", "Handler"),
        last_err_lbl = bl("jobs.index.labels.last_error", "Last Error"),
    );

    let manage_buttons = if manage {
        format!(
            "\n      <button id='select-all-jobs'>{}</button>\n      {} \n      <button id='hold-jobs'>{}</button>\n      <button id='un-hold-jobs'>{}</button>\n      <button id='delete-jobs'>{}</button>",
            t("jobs.index.buttons.select_all", "select all"),
            bl("jobs.index.labels.with_selection", "With Selection"),
            t("jobs.index.buttons.hold", "hold"),
            t("jobs.index.buttons.un_hold", "un-hold"),
            t("jobs.index.buttons.delete", "delete"),
        )
    } else {
        String::new()
    };
    let tag_pairs = [
        (crate::i18n::t(l, "jobs.index.job_options.current", "Current", &[]), "current"),
        (crate::i18n::t(l, "jobs.index.job_options.all", "All", &[]), "all"),
    ];
    let job_pairs = [
        (crate::i18n::t(l, "jobs.index.job_options.current", "Current", &[]), "current"),
        (crate::i18n::t(l, "jobs.index.job_options.future", "Future", &[]), "future"),
        (crate::i18n::t(l, "jobs.index.job_options.failed", "Failed", &[]), "failed"),
        (crate::i18n::t(l, "jobs.index.job_options.id", "ID", &[]), "id"),
        (crate::i18n::t(l, "jobs.index.job_options.strand", "Strand", &[]), "strand"),
        (crate::i18n::t(l, "jobs.index.job_options.tag", "Tag", &[]), "tag"),
    ];
    let content = format!(
        r##"{style}

<div id="running-wrapper" style="float:{left}">
  <h2>{running_h}</h2>
  <div id="running-grid" style="width:700px; height:250px;" class='grid'>
  </div>
</div>
<div id="tags-wrapper" style="float:{right}">
  <h2>{tags_h}</h2>
  <select id="tags-flavor">
    {tags}
  </select>
  <div id="tags-grid" style="clear:both; width:250px; height:250px" class='grid'>
  </div>
</div>
<div style="clear:both">
  <h2>{jobs_h}</h2>
  <div id="jobs-grid-controls">
    <select id="jobs-flavor">
      {jobs}
    </select>
    <input type='search' results='15' placeholder='{search_ph}' autosave='canvas-jobs-search' id='jobs-search' name='q' value="{qv}" />
    <button id='jobs-refresh'>{refresh_btn}</button>
    {total_lbl} <span id='jobs-total'></span>{manage_buttons}
  </div>
  <div id="jobs-grid" style="width:700px; height:300px;" class='grid'>
  </div>
{show_job}
</div>
"##,
        running_h = t("jobs.index.headings.running_jobs", "Running Jobs"),
        tags_h = t("jobs.index.headings.popular_tags", "Popular Tags"),
        jobs_h = t("jobs.index.headings.jobs_list", "Jobs List"),
        search_ph = t("jobs.index.search_jobs", "Search Jobs"),
        refresh_btn = t("buttons.refresh", "refresh"),
        total_lbl = bl("jobs.index.labels.total_jobs", "Total"),
        tags = options(&tag_pairs, &flavor),
        jobs = options(&job_pairs, &flavor),
        qv = q.as_deref().map(html_escape).unwrap_or_default(),
    );
    let _ = SHOW_JOB;
    let mut page = ctx.page(Page {
        title: Some(crate::i18n::t(l, "jobs.index.title", "Jobs CP", &[])),
        css_bundles: vec!["slickgrid"],
        deferred_js_bundles: vec!["jobs"],
        env,
        crumbs: vec![Crumb::text(crate::i18n::t(l, "crumbs.jobs", "Jobs", &[]))],
        active_tab: Some("jobs".into()),
        js_env_from_view: true,
        content,
        ..Page::default()
    });
    // `set_site_admin_context` adds the crumb with `t("#crumbs.site_admin", "Site Admin"), url_for(Account.site_admin)`
    for c in &mut page.crumbs {
        if c.url.as_deref() == Some("/accounts/site_admin") {
            c.name = crate::i18n::t(l, "crumbs.site_admin", "Site Admin", &[]);
            c.url = Some(format!("{}/accounts/site_admin", req.base_url()));
        }
    }
    page::render(&req, &shell, page).await
}
}
