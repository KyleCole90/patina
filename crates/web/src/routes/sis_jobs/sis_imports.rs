//! `SisImportsApiController` and `SisImportErrorsApiController`.

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use canvas_core::yaml::{self, Value as YVal};
use canvas_db::sis_jobs_rows::{self as db, AbortOutcome, SisAccountRow, SisBatchRow};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use canvas_serializers::user::UserArgs;
use canvas_serializers::{Need, Rows, Unported, View};
use chrono::TimeDelta;
use serde_json::{Map, Value, json};

use super::{
    Outcome, Perm, find_sis_account, iso8601, iso8601_opt, links_no_total, parse_canvas_time, parse_id,
    require_user, ruby_array, unauthorized, yaml_to_json,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Encoding, Fallback, Page};
use crate::ctx::{Ctx, CtxError};
use crate::routes::ported;

const VALID_WORKFLOW_STATES: &[&str] = &[
    "initializing",
    "created",
    "importing",
    "cleanup_batch",
    "imported",
    "imported_with_messages",
    "aborted",
    "failed",
    "failed_with_messages",
    "restoring",
    "partially_restored",
    "restored",
];

pub fn routes() -> Router<AppState> {
    Router::new()
        // SisImportErrorsApiController
        .route("/api/v1/accounts/{account_id}/sis_import_errors", ported(get(errors_account_index)))
        .route("/api/v1/accounts/{account_id}/sis_import_errors.json", ported(get(errors_account_index)))
        .route("/api/v1/accounts/{account_id}/sis_imports/{id}/errors", ported(get(errors_batch_index)))
        .route("/api/v1/accounts/{account_id}/sis_imports/{id}/errors.json", ported(get(errors_batch_index)))
        // SisImportsApiController
        .route(
            "/api/v1/accounts/{account_id}/sis_imports",
            ported(get(index).post(create_api)),
        )
        .route(
            "/api/v1/accounts/{account_id}/sis_imports.json",
            ported(get(index).post(create_api)),
        )
        .route("/accounts/{account_id}/sis_imports", ported(post(create_html)))
        .route("/accounts/{account_id}/sis_imports.json", ported(post(create_html)))
        .route("/api/v1/accounts/{account_id}/sis_imports/importing", ported(get(importing)))
        .route("/api/v1/accounts/{account_id}/sis_imports/importing.json", ported(get(importing)))
        .route(
            "/api/v1/accounts/{account_id}/sis_imports/abort_all_pending",
            ported(put(abort_all_pending)),
        )
        .route(
            "/api/v1/accounts/{account_id}/sis_imports/abort_all_pending.json",
            ported(put(abort_all_pending)),
        )
        .route("/api/v1/accounts/{account_id}/sis_imports/{id}/abort", ported(put(abort)))
        .route("/api/v1/accounts/{account_id}/sis_imports/{id}/abort.json", ported(put(abort)))
        .route(
            "/api/v1/accounts/{account_id}/sis_imports/{id}/restore_states",
            ported(put(restore_states)),
        )
        .route(
            "/api/v1/accounts/{account_id}/sis_imports/{id}/restore_states.json",
            ported(put(restore_states)),
        )
        .route("/api/v1/accounts/{account_id}/sis_imports/{id}", ported(get(show)))
}

async fn errors_account_index(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| errors_index_action(call, account_id, None)).await
}

async fn errors_batch_index(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| errors_index_action(call, account_id, Some(id))).await
}

async fn index(State(app): State<AppState>, Path(account_id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| index_action(call, account_id)).await
}

async fn importing(State(app): State<AppState>, Path(account_id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| importing_action(call, account_id)).await
}

async fn show(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| show_action(call, account_id, id)).await
}

async fn abort(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| abort_action(call, account_id, id)).await
}

async fn abort_all_pending(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| abort_all_pending_action(call, account_id)).await
}

async fn restore_states(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| restore_states_action(call, account_id, id)).await
}

async fn create_api(State(app): State<AppState>, Path(account_id): Path<String>, req: Request) -> Response {
    create_guard(app, req, account_id).await
}

async fn create_html(State(app): State<AppState>, Path(account_id): Path<String>, req: Request) -> Response {
    create_guard(app, req, account_id).await
}

/// Early validation guards for `sis_imports_api#create` (auth, root/enabled account,
/// non-UTF-8 raw charset). Actual file uploads and `SisBatch::Work` enqueue hand off
/// to Rails with a named reason because the file upload store / Attachment JSON is
/// being built in parallel.
async fn create_guard(app: AppState, req: Request, account_id: String) -> Response {
    let (parts, body) = req.into_parts();
    let Ok(bytes) = to_bytes(body, 1 << 20).await else {
        return crate::proxy::forward_parts(&app, parts, Body::empty(), "sis_import body too large").await;
    };
    let ctx = match Ctx::build(&app, &parts).await {
        Ok(c) => c,
        Err(CtxError::Unsupported(why)) => {
            return crate::proxy::forward_parts(&app, parts, Body::from(bytes), why).await;
        }
        Err(e) => return e.into_response(),
    };
    if ctx.session.as_ref().is_some_and(|s| s.pending_otp) {
        return crate::proxy::forward_parts(&app, parts, Body::from(bytes), "check_pending_otp").await;
    }
    let enc = Encoding::from_headers(&parts.headers);
    let params = api::Params::from_query(parts.uri.query().unwrap_or(""));
    let h = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok());
    let submitted = [params.get("authenticity_token"), h("x-csrf-token")];
    if !submitted.iter().any(|t| ctx.csrf.accepts(*t)) {
        return crate::proxy::forward_parts(&app, parts, Body::from(bytes), "CSRF token").await;
    }
    let scheme = h("x-forwarded-proto").unwrap_or("http");
    let host = h("host").unwrap_or("localhost");
    let call = Call {
        ctx,
        params,
        enc,
        origin: format!("{scheme}://{host}"),
    };
    let guard_res: Result<Option<Response>, Fallback> = async {
        if let Some(res) = require_user(&call)? {
            return Ok(Some(res));
        }
        let account = match check_sis_account(&call, &account_id).await? {
            Ok(a) => a,
            Err(res) => return Ok(Some(res)),
        };
        if !can_sis(&call, account.id, &["import_sis"]).await? {
            return Ok(Some(unauthorized(&call)));
        }
        // Check raw-post non-UTF-8 charset rejection (before file upload)
        if let Some(ct) = h("content-type") {
            let lower = ct.to_ascii_lowercase();
            if !lower.starts_with("multipart/form-data")
                && !lower.starts_with("application/json")
                && call.params.get("extension").is_none()
                && !call.params.has("pre_attachment")
            {
                for part in ct.split(';').skip(1) {
                    if let Some((k, v)) = part.trim().split_once('=') {
                        if k.trim().eq_ignore_ascii_case("charset") {
                            let val = v.trim().trim_matches('"');
                            if !val.is_empty() && !val.eq_ignore_ascii_case("utf-8") {
                                return Ok(Some(call.error(ApiError::Json(
                                    StatusCode::BAD_REQUEST,
                                    json!({ "error": "Invalid content type, UTF-8 required" }),
                                ))));
                            }
                        }
                    }
                }
            }
        }
        Ok(None)
    }
    .await;

    match guard_res {
        Ok(Some(res)) => res,
        Ok(None) => {
            crate::proxy::forward_parts(&app, parts, Body::from(bytes), "sis_import file upload and importer job").await
        }
        Err(Fallback(why)) => crate::proxy::forward_parts(&app, parts, Body::from(bytes), why).await,
    }
}

/// `get_context` + `check_account`.
async fn check_sis_account(call: &Call, raw: &str) -> Result<Result<SisAccountRow, Response>, Fallback> {
    let account = match find_sis_account(call, raw).await? {
        Ok(a) => a,
        Err(res) => return Ok(Err(res)),
    };
    if !account.is_root() {
        return Ok(Err(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": ["SIS imports can only be executed on root accounts"] }),
        ))));
    }
    if !account.allow_sis_import() {
        return Ok(Err(call.error(ApiError::Json(
            StatusCode::FORBIDDEN,
            json!({ "errors": ["SIS imports are not enabled for this account"] }),
        ))));
    }
    Ok(Ok(account))
}

async fn can_sis(call: &Call, account_id: i64, rights: &[&'static str]) -> Result<bool, Fallback> {
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        accounts: vec![AccountId(account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    perm.ask(|p| {
        let a = p.account(AccountId(account_id));
        rights.iter().any(|r| p.grants(a, me.map(UserId), r))
    })
    .await
}

fn decode_optional_yaml(raw: Option<&str>) -> Result<Option<YVal>, Fallback> {
    let Some(text) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(None);
    };
    match yaml::decode(text) {
        Ok(YVal::Nil) => Ok(None),
        Ok(v) => Ok(Some(v)),
        Err(_) => Err(Fallback("sis_batch yaml decode")),
    }
}

fn extract_i64_list(val: &YVal, key: &str) -> Vec<i64> {
    val.get(key)
        .and_then(YVal::as_array)
        .map(|items| items.iter().filter_map(YVal::as_i64).collect())
        .unwrap_or_default()
}

async fn serialize_batches(call: &Call, batches: &[SisBatchRow]) -> Result<Vec<Value>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    // Pre-decode YAML and bail out early if any batch needs Attachment JSON (not yet in crates/serializers).
    let mut decoded_data = Vec::with_capacity(batches.len());
    let mut decoded_options = Vec::with_capacity(batches.len());
    let mut decoded_errors = Vec::with_capacity(batches.len());
    let mut decoded_warnings = Vec::with_capacity(batches.len());

    for b in batches {
        if b.errors_attachment_id.is_some() {
            return Err(Fallback("sis_import errors_attachment attachment_json"));
        }
        let data = decode_optional_yaml(b.data.as_deref())?;
        if let Some(d) = &data {
            let att_ids = extract_i64_list(d, "downloadable_attachment_ids");
            if !att_ids.is_empty() && db::batch_has_any_attachments(pool, b.id, &att_ids).await? {
                return Err(Fallback("sis_import csv_attachments attachment_json"));
            }
        }
        decoded_data.push(data);
        decoded_options.push(decode_optional_yaml(b.options.as_deref())?);
        decoded_errors.push(decode_optional_yaml(b.processing_errors.as_deref())?);
        decoded_warnings.push(decode_optional_yaml(b.processing_warnings.as_deref())?);
    }

    // Load user JSON in one batch via `canvas-serializers` if any batch has a user_id.
    let user_ids: Vec<i64> = batches.iter().filter_map(|b| b.user_id).collect();
    let user_jsons: std::collections::HashMap<i64, Value> = if !user_ids.is_empty() {
        let me = call.ctx.login.as_ref().map(|l| l.user.id);
        let need = Need {
            users: user_ids.clone(),
            ..Need::default()
        };
        let rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
        let mut perm = Perm::load(call, &rows.policy_scope(me, call.ctx.domain_root_account.id)).await?;
        perm.ask(|p| {
            let v = View {
                p,
                rows: &rows,
                viewer: me,
                domain_root: call.ctx.domain_root_account.id,
                origin: &call.origin,
            };
            let mut map = std::collections::HashMap::new();
            for &uid in &user_ids {
                if !rows.users.contains_key(&uid) || map.contains_key(&uid) {
                    continue;
                }
                let obj = v.user_json(&UserArgs {
                    user: uid,
                    includes: &[],
                    course: None,
                    enrollments: None,
                    excludes: &[],
                })?;
                map.insert(uid, Value::Object(obj));
            }
            Ok::<_, Unported>(map)
        })
        .await?
        .map_err(|Unported(why)| Fallback(why))?
    } else {
        std::collections::HashMap::new()
    };

    let mut out = Vec::with_capacity(batches.len());
    for (i, b) in batches.iter().enumerate() {
        let data_json = match &decoded_data[i] {
            Some(v) => yaml_to_json(v)?,
            None => Value::Null,
        };
        let opt_val = |key: &str| -> Result<Value, Fallback> {
            match decoded_options[i].as_ref().and_then(|o| o.get(key)) {
                Some(v) => yaml_to_json(v),
                None => Ok(Value::Null),
            }
        };
        let term_id = match b.batch_mode_term_id {
            Some(tid) if db::sis_batch_has_active_term(pool, tid).await? => Some(tid),
            _ => None,
        };

        let mut m = Map::new();
        m.insert("id".into(), json!(b.id));
        m.insert("created_at".into(), Value::String(iso8601(b.created_at)));
        m.insert("started_at".into(), iso8601_opt(b.started_at));
        m.insert("ended_at".into(), iso8601_opt(b.ended_at));
        m.insert("updated_at".into(), Value::String(iso8601(b.updated_at)));
        m.insert("progress".into(), json!(b.progress));
        m.insert("workflow_state".into(), json!(b.workflow_state));
        m.insert("data".into(), data_json);
        m.insert("batch_mode".into(), json!(b.batch_mode));
        m.insert("batch_mode_term_id".into(), json!(term_id));
        m.insert("multi_term_batch_mode".into(), opt_val("multi_term_batch_mode")?);
        m.insert("override_sis_stickiness".into(), opt_val("override_sis_stickiness")?);
        m.insert("add_sis_stickiness".into(), opt_val("add_sis_stickiness")?);
        m.insert(
            "update_sis_id_if_login_claimed".into(),
            opt_val("update_sis_id_if_login_claimed")?,
        );
        m.insert("clear_sis_stickiness".into(), opt_val("clear_sis_stickiness")?);
        m.insert("diffing_data_set_identifier".into(), json!(b.diffing_data_set_identifier));
        m.insert("diffing_remaster".into(), json!(b.diffing_remaster));
        m.insert("diffed_against_import_id".into(), opt_val("diffed_against_sis_batch_id")?);
        m.insert("diffing_drop_status".into(), opt_val("diffing_drop_status")?);
        m.insert("diffing_user_remove_status".into(), opt_val("diffing_user_remove_status")?);
        m.insert("skip_deletes".into(), opt_val("skip_deletes")?);
        m.insert("change_threshold".into(), json!(b.change_threshold));
        m.insert("diff_row_count_threshold".into(), opt_val("diff_row_count_threshold")?);

        if let Some(errs) = &decoded_errors[i] {
            let v = yaml_to_json(errs)?;
            if v.as_array().is_some_and(|a| !a.is_empty()) {
                m.insert("processing_errors".into(), v);
            }
        }
        if let Some(warns) = &decoded_warnings[i] {
            let v = yaml_to_json(warns)?;
            if v.as_array().is_some_and(|a| !a.is_empty()) {
                m.insert("processing_warnings".into(), v);
            }
        }
        if b.diffing_data_set_identifier.is_some() {
            m.insert("diffing_threshold_exceeded".into(), json!(b.diffing_threshold_exceeded));
        }
        if let Some(uid) = b.user_id {
            if let Some(u) = user_jsons.get(&uid) {
                m.insert("user".into(), u.clone());
            }
        }
        out.push(Value::Object(m));
    }
    Ok(out)
}

async fn index_action(call: Call, account_id: String) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let account = match check_sis_account(&call, &account_id).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    if !can_sis(&call, account.id, &["import_sis", "manage_sis"]).await? {
        return Ok(unauthorized(&call));
    }
    let created_since = call.params.get("created_since").and_then(parse_canvas_time);
    let created_before = call.params.get("created_before").and_then(parse_canvas_time);
    let states: Option<Vec<String>> = ruby_array(&call.params, "workflow_state").map(|list| {
        list.into_iter()
            .filter(|s| VALID_WORKFLOW_STATES.contains(&s.as_str()))
            .collect()
    });
    let states = states.filter(|s| !s.is_empty());

    let Some(page) = Page::from_params(&call.params, 0) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let offset = i64::try_from((page.current - 1) * i128::from(page.per_page))
        .map_err(|_| Fallback("sis_imports page past i64"))?;
    let pool = call.ctx.app.db.default_pool();
    let batches = db::list_sis_batches(
        pool,
        account.id,
        created_since,
        created_before,
        states.as_deref(),
        page.per_page,
        offset,
    )
    .await?;
    let has_next = batches.len() as i64 == page.per_page;
    let body = serialize_batches(&call, &batches).await?;
    let path = format!("/api/v1/accounts/{}/sis_imports", account.id);
    let link = links_no_total(&call, &path, &page, has_next);
    Ok(api::with_link(call.json(json!({ "sis_imports": body })), &link))
}

async fn importing_action(call: Call, account_id: String) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let account = match check_sis_account(&call, &account_id).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    if !can_sis(&call, account.id, &["import_sis", "manage_sis"]).await? {
        return Ok(unauthorized(&call));
    }
    let pool = call.ctx.app.db.default_pool();
    let batches = db::importing_sis_batches(pool, account.id).await?;
    let body = serialize_batches(&call, &batches).await?;
    Ok(call.json(json!({ "sis_imports": body })))
}

async fn show_action(call: Call, account_id: String, raw_id: String) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let account = match check_sis_account(&call, &account_id).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    if !can_sis(&call, account.id, &["import_sis", "manage_sis"]).await? {
        return Ok(unauthorized(&call));
    }
    let id = parse_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(batch) = db::find_sis_batch(pool, account.id, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let mut items = serialize_batches(&call, &[batch]).await?;
    Ok(call.json(items.remove(0)))
}

async fn abort_action(call: Call, account_id: String, raw_id: String) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let account = match check_sis_account(&call, &account_id).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    if !can_sis(&call, account.id, &["import_sis", "manage_sis"]).await? {
        return Ok(unauthorized(&call));
    }
    let id = parse_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    match db::abort_sis_batch(pool, account.id, id, now).await? {
        AbortOutcome::NotFound => Ok(call.error(ApiError::NotFound)),
        AbortOutcome::NeedsQueueJob => Err(Fallback("sis_batch queue_job_for_account")),
        AbortOutcome::Aborted(batch) => {
            let mut items = serialize_batches(&call, &[batch]).await?;
            Ok(call.json(items.remove(0)))
        }
    }
}

async fn abort_all_pending_action(call: Call, account_id: String) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let account = match check_sis_account(&call, &account_id).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    if !can_sis(&call, account.id, &["import_sis", "manage_sis"]).await? {
        return Ok(unauthorized(&call));
    }
    let pool = call.ctx.app.db.default_pool();
    db::abort_all_pending_sis_batches(pool, account.id).await?;
    Ok(call.json(json!({ "aborted": true })))
}

async fn restore_states_action(call: Call, account_id: String, raw_id: String) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let account = match check_sis_account(&call, &account_id).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    if !can_sis(&call, account.id, &["manage_sis"]).await? {
        return Ok(unauthorized(&call));
    }
    let id = parse_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(_batch) = db::find_sis_batch(pool, account.id, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let cutoff = call.ctx.clock.now_naive() - TimeDelta::days(30);
    if !db::has_not_expired_rollback_data(pool, id, cutoff).await? {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "restore data unavailable" }),
        )));
    }
    let undelete_only = call.params.boolean("undelete_only");
    let unconclude_only = call.params.boolean("unconclude_only");
    if undelete_only && unconclude_only {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "cannot set both undelete_only and unconclude_only" }),
        )));
    }
    Err(Fallback("sis_batch restore_states_later job"))
}

async fn errors_index_action(call: Call, account_id: String, batch_id_raw: Option<String>) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let account = match check_sis_account(&call, &account_id).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    if !can_sis(&call, account.id, &["import_sis", "manage_sis"]).await? {
        return Ok(unauthorized(&call));
    }
    let pool = call.ctx.app.db.default_pool();
    let batch_id = match batch_id_raw {
        Some(raw) => {
            let bid = parse_id(&raw)?;
            if db::find_sis_batch(pool, account.id, bid).await?.is_none() {
                return Ok(call.error(ApiError::NotFound));
            }
            Some(bid)
        }
        None => None,
    };
    let failure_only = call.params.boolean("failure");
    let total = db::count_sis_batch_errors(pool, account.id, batch_id, failure_only).await?;
    let Some(page) = Page::from_params(&call.params, total as usize) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let offset = i64::try_from((page.current - 1) * i128::from(page.per_page))
        .map_err(|_| Fallback("sis_import_errors page past i64"))?;
    let rows = db::list_sis_batch_errors(pool, account.id, batch_id, failure_only, page.per_page, offset).await?;
    let body: Vec<Value> = rows
        .into_iter()
        .map(|e| {
            json!({
                "sis_import_id": e.sis_batch_id,
                "file": e.file,
                "message": e.message,
                "row_info": e.row_info,
                "row": e.row,
            })
        })
        .collect();
    let base = match batch_id {
        Some(bid) => format!("{}/api/v1/accounts/{}/sis_imports/{bid}/errors", call.origin, account.id),
        None => format!("{}/api/v1/accounts/{}/sis_import_errors", call.origin, account.id),
    };
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(json!({ "sis_import_errors": body })), &link))
}
