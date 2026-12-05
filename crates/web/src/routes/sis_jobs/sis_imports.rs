//! `SisImportsApiController` and `SisImportErrorsApiController`.

use std::collections::{BTreeSet, HashMap};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use canvas_core::yaml::{self, RubyValue, Value as YVal};
use canvas_db::files_store::{self as fdb, NewAttachment};
use canvas_db::sis_jobs_rows::{self as db, NewSisBatch, SisAccountRow, SisBatchRow, UpdateSisBatch};
use canvas_flags::Env as FlagEnv;
use canvas_jobs::progress;
use canvas_jobs::queue::{Strand, priority};
use canvas_jobs::ruby::{
    self as ruby_jobs, PerformableMethod, RubyJob, RubyOptions, Target, progress_process_job,
    shard_id_from_default,
};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::files_facts::load_files;
use canvas_policy::ids::{AccountId, UserId};
use canvas_serializers::attachment::{
    AttachmentNeed, AttachmentOpts, AttachmentRows, AttachmentUrlOpts, attachment_json,
};
use canvas_serializers::{Need, Rows, Unported, View};
use chrono::TimeDelta;
use serde_json::{Map, Value, json};

use super::{
    Outcome, Perm, find_sis_account, iso8601, iso8601_opt, links_no_total, parse_canvas_time, parse_id,
    require_user, ruby_array, unauthorized, yaml_to_json,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Encoding, Fallback, Page, Param, Params};
use crate::ctx::{Ctx, CtxError};
use crate::file_store::{self, LocalStore, PreflightOpts};
use crate::policy_flags::PolicyFlags;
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
        .route("/accounts/{account_id}/sis_imports", ported(get(web_index).post(create_html)))
        .route("/accounts/{account_id}/sis_imports/{id}", ported(get(web_show)))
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

/// `index` and `show` outside `/api` answer the same JSON. Their errors are
/// HTML there (a login redirect, the 401 and 404 pages), so only a logged-in
/// request for JSON is served here.
fn web_json(call: &Call, json: bool) -> Result<(), Fallback> {
    if call.ctx.login.is_none() {
        return Err(Fallback("sis_imports outside /api logged out"));
    }
    if !json {
        return Err(Fallback("sis_imports outside /api non-JSON format"));
    }
    Ok(())
}

fn is_xhr(req: &Request) -> bool {
    req.headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"))
}

fn accepts_json(req: &Request) -> bool {
    req.uri().path().ends_with(".json")
        || req
            .headers()
            .get(axum::http::header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|a| a.starts_with("application/json"))
}

async fn web_index(State(app): State<AppState>, Path(account_id): Path<String>, req: Request) -> Response {
    let json = accepts_json(&req);
    let xhr = is_xhr(&req);
    api::serve(app, req, move |call| async move {
        web_json(&call, json)?;
        let res = crate::routes::auth::login_redirect::web_not_found(index_action(call, account_id).await?)?;
        Ok(crate::routes::auth::login_redirect::cache_buster_after_action(xhr, res))
    })
    .await
}

async fn web_show(State(app): State<AppState>, Path((account_id, id)): Path<(String, String)>, req: Request) -> Response {
    let json = accepts_json(&req);
    let xhr = is_xhr(&req);
    api::serve(app, req, move |call| async move {
        web_json(&call, json)?;
        let res = crate::routes::auth::login_redirect::web_not_found(show_action(call, account_id, id).await?)?;
        Ok(crate::routes::auth::login_redirect::cache_buster_after_action(xhr, res))
    })
    .await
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
    create_guard(app, req, account_id, true).await
}

async fn create_html(State(app): State<AppState>, Path(account_id): Path<String>, req: Request) -> Response {
    create_guard(app, req, account_id, false).await
}

fn param_to_json(p: &Param) -> Value {
    match p {
        Param::Str(s) => Value::String(s.clone()),
        Param::Num(s) => {
            if let Ok(i) = s.parse::<i64>() {
                json!(i)
            } else if let Ok(f) = s.parse::<f64>() {
                json!(f)
            } else {
                Value::String(s.clone())
            }
        }
        Param::Bool(b) => Value::Bool(*b),
        Param::Null => Value::Null,
        Param::List(items) => Value::Array(items.iter().map(param_to_json).collect()),
        Param::Hash(map) => Value::Object(map.iter().map(|(k, v)| (k.clone(), param_to_json(v))).collect()),
    }
}

const VALID_ENROLLMENT_DROP_STATUS: &[&str] = &[
    "deleted",
    "inactive",
    "completed",
    "deleted_last_completed",
];
const VALID_USER_REMOVE_STATUS: &[&str] = &["deleted", "suspended"];
const MAX_SIS_UPLOAD_BODY: usize = 16 * 1024 * 1024;

fn build_sis_options_yaml(entries: Vec<(&str, RubyValue)>) -> String {
    let pairs = entries
        .into_iter()
        .map(|(k, v)| (RubyValue::Symbol(k.into()), v))
        .collect();
    yaml::encode_ruby(&RubyValue::Hash(pairs))
}

pub(crate) async fn enqueue_sis_batch_job(
    conn: &mut canvas_db::PgConnection,
    account_id: i64,
    run_at: Option<chrono::NaiveDateTime>,
    shard_id: Option<i64>,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let job = RubyJob::SisBatchWork(
        PerformableMethod::on_class("SisBatch", "process_all_for_account").arg(
            RubyValue::ActiveRecord {
                class: "Account".into(),
                id: account_id,
            },
        ),
    );
    let opts = RubyOptions {
        priority: priority::LOW,
        max_attempts: 1,
        singleton: Some(format!("sis_batch:account:{account_id}")),
        run_at,
        shard_id,
        ..RubyOptions::default()
    };
    ruby_jobs::enqueue(conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(())
}

/// Full `sis_imports_api#create` handler for both API (`/api/v1/accounts/:id/sis_imports`)
/// and UI (`/accounts/:id/sis_imports`) routes: multipart uploads, raw POST uploads,
/// and `pre_attachment` preflight, plus `SisBatch::Work` Ruby job enqueueing.
async fn create_guard(app: AppState, req: Request, account_id: String, api_request: bool) -> Response {
    let (parts, body) = req.into_parts();
    let Ok(bytes) = to_bytes(body, MAX_SIS_UPLOAD_BODY).await else {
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
    let mut params = Params::from_query(parts.uri.query().unwrap_or(""));
    let h = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok());
    let ct = h("content-type").unwrap_or("");
    let ct_lower = ct.to_ascii_lowercase();
    let is_multipart = ct_lower.starts_with("multipart/form-data");
    let is_json = ct_lower.starts_with("application/json");

    let mut multipart_has_file_attachment = false;
    let mut multipart_has_pre_attachment = false;
    let mut multipart_form = None;
    if is_json && !bytes.is_empty() {
        if let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(&bytes) {
            params = params.with_json(map);
        }
    } else if is_multipart {
        if let Some(form) = file_store::parse_multipart(ct, &bytes) {
            multipart_has_file_attachment = form
                .file
                .as_ref()
                .is_some_and(|f| f.field_name == "attachment")
                || form.fields.iter().any(|(k, _)| k == "attachment");
            multipart_has_pre_attachment = form
                .fields
                .iter()
                .any(|(k, _)| k == "pre_attachment" || k.starts_with("pre_attachment["));
            multipart_form = Some(form);
        } else {
            return crate::proxy::forward_parts(&app, parts, Body::from(bytes), "sis_import multipart parse").await;
        }
    }

    let form_csrf = multipart_form.as_ref().and_then(|f| f.field("authenticity_token"));
    let submitted = [params.get("authenticity_token"), form_csrf, h("x-csrf-token")];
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

        let pool = call.ctx.app.db.default_pool();
        let mp_field = |name: &str| -> Option<&str> {
            call.params
                .get(name)
                .or_else(|| multipart_form.as_ref().and_then(|f| f.field(name)))
        };
        let import_type = mp_field("import_type").unwrap_or("instructure_csv");
        if import_type != "instructure_csv" {
            return Err(Fallback("sis_import invalid import_type"));
        }

        if !api_request && db::account_current_sis_batch_importing(pool, account.id).await? {
            return Ok(Some(call.json(json!({
                "error": true,
                "error_message": "An SIS import is already in process.",
                "batch_in_progress": true
            }))));
        }

        let has_pre_attachment = call.params.has("pre_attachment") || multipart_has_pre_attachment;
        let has_attachment = call.params.has("attachment") || multipart_has_file_attachment;

        if has_pre_attachment && has_attachment {
            return Ok(Some(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "error": true, "error_message": "Cannot specify both attachment and pre_attachment" }),
            ))));
        }
        if is_multipart && !has_pre_attachment && !has_attachment {
            return Ok(Some(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "error": true, "error_message": "Missing attachment" }),
            ))));
        }

        // Determine uploaded file payload (None for pre_attachment)
        struct UploadPayload {
            raw_filename: String,
            content_type: String,
            bytes: Vec<u8>,
        }
        let upload: Option<UploadPayload> = if has_pre_attachment {
            None
        } else if is_multipart {
            let Some(file) = multipart_form
                .as_ref()
                .and_then(|f| f.file.as_ref())
                .filter(|f| f.field_name == "attachment")
            else {
                return Err(Fallback("sis_import non-file multipart attachment"));
            };
            let raw_name = file
                .filename
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or("sis_import.csv")
                .to_string();
            let ctype = file
                .content_type
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| file_store::mimetype(&raw_name).to_string());
            Some(UploadPayload {
                raw_filename: raw_name,
                content_type: ctype,
                bytes: file.bytes.clone(),
            })
        } else if has_attachment {
            return Err(Fallback("sis_import non-multipart attachment param"));
        } else {
            // Raw POST body
            if let Some(ext) = mp_field("extension").filter(|s| !s.is_empty()) {
                let fname = format!("sis_import.{ext}");
                let ctype = file_store::mimetype(&fname).to_string();
                Some(UploadPayload {
                    raw_filename: fname,
                    content_type: ctype,
                    bytes: bytes.to_vec(),
                })
            } else {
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
                let media_type = ct.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
                let ext = match media_type.as_str() {
                    "application/zip" => "zip",
                    "text/xml" => "xml",
                    "text/plain" | "text/csv" => "csv",
                    _ => "zip",
                };
                let fname = format!("sis_import.{ext}");
                let ctype = if media_type.is_empty() {
                    "application/x-www-form-urlencoded".to_string()
                } else {
                    media_type
                };
                Some(UploadPayload {
                    raw_filename: fname,
                    content_type: ctype,
                    bytes: bytes.to_vec(),
                })
            }
        };

        let bool_val = |name: &str| -> bool {
            match mp_field(name).map(str::to_ascii_lowercase).as_deref() {
                None => false,
                Some("yes" | "y" | "true" | "t" | "on" | "1") => true,
                Some("no" | "n" | "false" | "f" | "off" | "0") => false,
                Some(other) => api::paginate::ruby_to_i(other) != 0,
            }
        };

        let batch_mode_param = bool_val("batch_mode");
        let multi_term_present = mp_field("multi_term_batch_mode").is_some_and(|s| !s.is_empty());
        let batch_mode_term_id: Option<i64> = if batch_mode_param {
            let term_raw = mp_field("batch_mode_term_id").filter(|s| !s.trim().is_empty());
            let found = match term_raw {
                None => None,
                Some(raw) => {
                    if raw.contains(':') || matches!(raw, "default" | "current") {
                        return Err(Fallback("sis_import batch_mode_term_id sis lookup"));
                    }
                    // `api_find` raises `RecordNotFound` before the 400 below
                    let found = match crate::api::find::plain_id(raw)? {
                        Some(tid) => db::find_active_enrollment_term_id(pool, account.id, tid).await?,
                        None => None,
                    };
                    if found.is_none() {
                        if !api_request {
                            return Err(Fallback::NOT_FOUND);
                        }
                        return Ok(Some(call.error(ApiError::NotFound)));
                    }
                    found
                }
            };
            if found.is_none() && !multi_term_present {
                return Ok(Some(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "message": "Batch mode specified, but the given batch_mode_term_id cannot be found." }),
                ))));
            }
            found
        } else {
            None
        };

        // Parse & validate options before writing (matches Rails's status codes and messages).
        let change_threshold: Option<i32> = mp_field("change_threshold")
            .filter(|s| !s.trim().is_empty())
            .map(|s| api::paginate::ruby_to_i(s) as i32);

        let mut opts_entries: Vec<(&str, RubyValue)> = Vec::new();
        if let Some(raw_th) = mp_field("diff_row_count_threshold").filter(|s| !s.trim().is_empty()) {
            let th = api::paginate::ruby_to_i(raw_th);
            if th > 0 {
                opts_entries.push(("diff_row_count_threshold", RubyValue::Int(th)));
            }
        }

        let mut final_batch_mode: Option<bool> = None;
        let mut final_term_id: Option<i64> = None;
        let mut diffing_id: Option<String> = None;
        let mut diffing_remaster: Option<bool> = None;

        if let Some(tid) = batch_mode_term_id {
            final_batch_mode = Some(true);
            final_term_id = Some(tid);
        } else if multi_term_present {
            final_batch_mode = Some(true);
            opts_entries.push(("multi_term_batch_mode", RubyValue::Bool(bool_val("multi_term_batch_mode"))));
            if change_threshold.is_none() {
                return Ok(Some(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "message": "change_threshold is required to use multi term_batch mode." }),
                ))));
            }
        } else if let Some(dsid) = mp_field("diffing_data_set_identifier").filter(|s| !s.trim().is_empty()) {
            if dsid.len() > 128 {
                return Err(Fallback("sis_import diffing_data_set_identifier too long"));
            }
            diffing_id = Some(dsid.to_string());
            diffing_remaster = Some(bool_val("diffing_remaster_data_set"));
        }

        opts_entries.push(("skip_deletes", RubyValue::Bool(bool_val("skip_deletes"))));
        opts_entries.push((
            "update_sis_id_if_login_claimed",
            RubyValue::Bool(bool_val("update_sis_id_if_login_claimed")),
        ));

        if bool_val("override_sis_stickiness") {
            opts_entries.push(("override_sis_stickiness", RubyValue::Bool(true)));
            if bool_val("add_sis_stickiness") {
                opts_entries.push(("add_sis_stickiness", RubyValue::Bool(true)));
            }
            if bool_val("clear_sis_stickiness") {
                opts_entries.push(("clear_sis_stickiness", RubyValue::Bool(true)));
            }
        }

        let first_valid = |name: &str, valid: &[&'static str]| -> Option<Option<&'static str>> {
            let vals: Vec<String> = if let Some(list) = ruby_array(&call.params, name) {
                list
            } else if let Some(v) = multipart_form.as_ref().and_then(|f| f.field(name)) {
                vec![v.to_string()]
            } else {
                return None;
            };
            let non_empty: Vec<&str> = vals.iter().map(String::as_str).filter(|s| !s.trim().is_empty()).collect();
            if non_empty.is_empty() {
                return None;
            }
            let matched = non_empty
                .into_iter()
                .find_map(|v| valid.iter().copied().find(|&ok| ok == v));
            Some(matched)
        };

        if let Some(m) = first_valid("diffing_drop_status", VALID_ENROLLMENT_DROP_STATUS) {
            let Some(val) = m else {
                return Ok(Some(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "message": "Invalid diffing_drop_status" }),
                ))));
            };
            opts_entries.push(("diffing_drop_status", RubyValue::Str(val.into())));
        }
        if let Some(m) = first_valid("diffing_user_remove_status", VALID_USER_REMOVE_STATUS) {
            let Some(val) = m else {
                return Ok(Some(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "message": "Invalid diffing_user_remove_status" }),
                ))));
            };
            opts_entries.push(("diffing_user_remove_status", RubyValue::Str(val.into())));
        }
        if let Some(m) = first_valid("batch_mode_enrollment_drop_status", VALID_ENROLLMENT_DROP_STATUS) {
            let Some(val) = m else {
                return Ok(Some(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "message": "Invalid batch_mode_enrollment_drop_status" }),
                ))));
            };
            opts_entries.push(("batch_mode_enrollment_drop_status", RubyValue::Str(val.into())));
        }

        let store = LocalStore::from_env(call.ctx.app.test_mode)?;
        let data_yaml = "---\n:import_type: instructure_csv\n";
        let opts_yaml = build_sis_options_yaml(opts_entries);
        let now = call.ctx.clock.now_naive();
        let me = call.ctx.login.as_ref().map(|l| l.user.id);

        if let Some(payload) = upload {
            let batch = db::insert_sis_batch(
                pool,
                &NewSisBatch {
                    account_id: account.id,
                    workflow_state: "initializing",
                    data: data_yaml,
                    options: &opts_yaml,
                    user_id: me,
                    batch_mode: final_batch_mode,
                    batch_mode_term_id: final_term_id,
                    diffing_data_set_identifier: diffing_id.as_deref(),
                    diffing_remaster,
                    change_threshold,
                    now,
                },
            )
            .await?;

            let sanitized = file_store::sanitize_filename(&payload.raw_filename);
            let display_name = file_store::truncate_filename(&payload.raw_filename, 255);
            let uuid = file_store::generate_uuid();
            let md5 = file_store::md5_hex(&payload.bytes);
            let ns = format!("account_{}", account.id);
            let att = fdb::insert_attachment(
                pool,
                &NewAttachment {
                    context_type: "SisBatch",
                    context_id: batch.id,
                    root_account_id: account.id,
                    folder_id: None,
                    user_id: None,
                    filename: &sanitized,
                    display_name: &display_name,
                    content_type: &payload.content_type,
                    uuid: &uuid,
                    locked: false,
                    file_state: "available",
                    workflow_state: "processed",
                    category: "uncategorized",
                    namespace: Some(&ns),
                    size: Some(payload.bytes.len() as i64),
                    md5: Some(&md5),
                    now,
                },
            )
            .await?;
            store
                .write(att.id, &sanitized, &payload.bytes)
                .map_err(crate::api::Fallback::after_write)?;

            let batch = db::update_sis_batch(
                pool,
                &UpdateSisBatch {
                    id: batch.id,
                    attachment_id: Some(att.id),
                    workflow_state: "created",
                    options: &opts_yaml,
                    batch_mode: final_batch_mode,
                    batch_mode_term_id: final_term_id,
                    diffing_data_set_identifier: diffing_id.as_deref(),
                    diffing_remaster,
                    change_threshold,
                    now,
                },
            )
            .await?;

            let delay_secs: f64 = canvas_db::settings::get(pool, "sis_batch_process_start_delay")
                .await?
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(0.0);
            let run_at = (delay_secs > 0.0).then(|| now + TimeDelta::milliseconds((delay_secs * 1000.0) as i64));
            let default_shard = canvas_db::default_shard_id(pool).await?;
            let shard_id = shard_id_from_default(default_shard);
            let mut conn = pool.acquire().await?;
            enqueue_sis_batch_job(&mut conn, account.id, run_at, shard_id, now).await?;
            drop(conn);

            if !api_request {
                db::set_account_current_sis_batch(pool, account.id, batch.id, now).await?;
            }

            let mut items = serialize_batches(&call, account.id, &[batch]).await.map_err(Fallback::after_write)?;
            return Ok(Some(call.json(items.remove(0))));
        }

        // write-safety-reset: the upload branch above returns
        // Pre-attachment workflow: `initializing` SisBatch + local preflight.
        let Some(Param::Hash(pre_hash)) = call.params.value("pre_attachment") else {
            return Err(Fallback("sis_import non-hash pre_attachment"));
        };
        let pre_map: Map<String, Value> = pre_hash
            .iter()
            .map(|(k, v)| (k.clone(), param_to_json(v)))
            .collect();
        let pre_params = Params::default().with_json(pre_map);

        let batch = db::insert_sis_batch(
            pool,
            &NewSisBatch {
                account_id: account.id,
                workflow_state: "initializing",
                data: data_yaml,
                options: &opts_yaml,
                user_id: me,
                batch_mode: final_batch_mode,
                batch_mode_term_id: final_term_id,
                diffing_data_set_identifier: diffing_id.as_deref(),
                diffing_remaster,
                change_threshold,
                now,
            },
        )
        .await?;

        let outcome = file_store::preflight(
            &call,
            &store,
            &PreflightOpts {
                context_type: "SisBatch",
                context_id: batch.id,
                root_account_id: account.id,
                user_id: me,
                default_folder_id: None,
                check_quota: false,
                temporary: false,
                file_param: None,
                usage_rights_required: false,
            },
            Some(&pre_params),
        )
        .await.map_err(Fallback::after_write).map_err(Fallback::after_write)?;
        if outcome.attachment.is_none() {
            return Ok(Some(outcome.response));
        }
        let pre_bytes = to_bytes(outcome.response.into_body(), 1 << 20)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        let pre_json: Value = serde_json::from_slice(&pre_bytes)
            .map_err(crate::api::Fallback::after_write)?;
        if !api_request {
            db::set_account_current_sis_batch(pool, account.id, batch.id, now).await?;
        }
        let mut items = serialize_batches_with_preflight(&call, account.id, &[batch], Some(pre_json)).await.map_err(crate::api::Fallback::after_write)?;
        Ok(Some(call.json(items.remove(0))))
    }
    .await;

    match guard_res {
        Ok(Some(res)) => res,
        Ok(None) => {
            crate::proxy::forward_parts(&app, parts, Body::from(bytes), "sis_import unhandled create").await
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

async fn serialize_batches(call: &Call, account_id: i64, batches: &[SisBatchRow]) -> Result<Vec<Value>, Fallback> {
    serialize_batches_with_preflight(call, account_id, batches, None).await
}

async fn serialize_batches_with_preflight(
    call: &Call,
    account_id: i64,
    batches: &[SisBatchRow],
    attachment_preflight: Option<Value>,
) -> Result<Vec<Value>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let mut decoded_data = Vec::with_capacity(batches.len());
    let mut decoded_options = Vec::with_capacity(batches.len());
    let mut decoded_errors = Vec::with_capacity(batches.len());
    let mut decoded_warnings = Vec::with_capacity(batches.len());
    let mut all_att_ids = BTreeSet::new();
    let mut batch_downloadable_ids: Vec<Vec<i64>> = Vec::with_capacity(batches.len());
    let mut batch_diffed_ids: Vec<BTreeSet<i64>> = Vec::with_capacity(batches.len());

    for b in batches {
        if let Some(eid) = b.errors_attachment_id {
            all_att_ids.insert(eid);
        }
        let data = decode_optional_yaml(b.data.as_deref())?;
        let dl_ids = data
            .as_ref()
            .map(|d| extract_i64_list(d, "downloadable_attachment_ids"))
            .unwrap_or_default();
        let diff_ids: BTreeSet<i64> = data
            .as_ref()
            .map(|d| extract_i64_list(d, "diffed_attachment_ids").into_iter().collect())
            .unwrap_or_default();
        all_att_ids.extend(dl_ids.iter().copied());
        batch_downloadable_ids.push(dl_ids);
        batch_diffed_ids.push(diff_ids);
        decoded_data.push(data);
        decoded_options.push(decode_optional_yaml(b.options.as_deref())?);
        decoded_errors.push(decode_optional_yaml(b.processing_errors.as_deref())?);
        decoded_warnings.push(decode_optional_yaml(b.processing_warnings.as_deref())?);
    }

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let domain_root = call.ctx.domain_root_account.id;

    // Load attachment JSON in one batch via `canvas-serializers::attachment` if any batch has attachments.
    let (arows, att_jsons): (Option<AttachmentRows>, HashMap<i64, Value>) = if !all_att_ids.is_empty() {
        let ids: Vec<i64> = all_att_ids.into_iter().collect();
        let arows = AttachmentRows::load(
            pool,
            &AttachmentNeed {
                attachments: ids.clone(),
                ..AttachmentNeed::default()
            },
            domain_root,
        )
        .await?;
        let site_admin = crate::site_admin::id(&call.ctx).await?;
        let mut fscope = arows.policy_scope(me, domain_root);
        fscope.accounts.push(AccountId(site_admin));
        let facts = load_files(pool, &fscope).await?;
        let mut pflags = PolicyFlags::new(&call.ctx.app.flags);
        let fenv = FlagEnv {
            pool,
            registry: &call.ctx.app.flags,
            site_admin_id: Some(site_admin),
            domain_root_account_id: Some(domain_root),
            local: call.ctx.app.test_mode,
        };
        let now = call.ctx.clock.now_naive();
        let url_opts = AttachmentUrlOpts::default();
        let att_opts = AttachmentOpts::default();
        let map = pflags
            .settle(&fenv, |features| {
                let p = Policy::new(&facts, features, now);
                let mut m = HashMap::new();
                for &aid in &ids {
                    if !arows.attachments.contains_key(&aid) || !facts.files.attachments.contains_key(&aid) {
                        continue;
                    }
                    let obj = attachment_json(&p, &arows, me, domain_root, &call.origin, aid, &url_opts, &att_opts)?;
                    m.insert(aid, Value::Object(obj));
                }
                Ok::<_, Unported>(m)
            })
            .await?
            .map_err(|Unported(why)| Fallback(why))?;
        (Some(arows), map)
    } else {
        (None, HashMap::new())
    };

    // Load user JSON in one batch via `canvas-serializers` if any batch has a user_id.
    let user_ids: Vec<i64> = batches.iter().filter_map(|b| b.user_id).collect();
    let user_jsons: HashMap<i64, Value> = if !user_ids.is_empty() {
        let need = Need {
            users: user_ids.clone(),
            account_json: vec![account_id],
            ..Need::default()
        };
        let rows = Rows::load(pool, &need, domain_root).await?;
        let mut perm = Perm::load(call, &rows.policy_scope(me, domain_root)).await?;
        perm.ask(|p| {
            let v = View {
                p,
                rows: &rows,
                viewer: me,
                domain_root,
                origin: &call.origin,
            };
            let mut map = HashMap::new();
            for &uid in &user_ids {
                if !rows.users.contains_key(&uid) || map.contains_key(&uid) {
                    continue;
                }
                let obj = v.user_json_in_account(uid, account_id, &[], &[])?;
                map.insert(uid, Value::Object(obj));
            }
            Ok::<_, Unported>(map)
        })
        .await?
        .map_err(|Unported(why)| Fallback(why))?
    } else {
        HashMap::new()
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
        if let Some(eid) = b.errors_attachment_id {
            let Some(ea) = att_jsons.get(&eid) else {
                return Err(Fallback("sis_import missing errors_attachment"));
            };
            m.insert("errors_attachment".into(), ea.clone());
        }
        if let Some(uid) = b.user_id {
            if let Some(u) = user_jsons.get(&uid) {
                m.insert("user".into(), u.clone());
            }
        }
        if let Some(arows_ref) = &arows {
            let mut matching: Vec<i64> = batch_downloadable_ids[i]
                .iter()
                .copied()
                .filter(|aid| {
                    arows_ref.attachments.get(aid).is_some_and(|a| {
                        a.context_type.as_deref() == Some("SisBatch") && a.context_id == Some(b.id)
                    })
                })
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            matching.sort_unstable();
            let diff_set = &batch_diffed_ids[i];
            let uploaded: Vec<Value> = matching
                .iter()
                .filter(|id| !diff_set.contains(id))
                .filter_map(|id| att_jsons.get(id).cloned())
                .collect();
            if !uploaded.is_empty() {
                m.insert("csv_attachments".into(), Value::Array(uploaded));
            }
            let diffed: Vec<Value> = matching
                .iter()
                .filter(|id| diff_set.contains(id))
                .filter_map(|id| att_jsons.get(id).cloned())
                .collect();
            if !diffed.is_empty() {
                m.insert("diffed_csv_attachments".into(), Value::Array(diffed));
            }
        }
        if let Some(pa) = &attachment_preflight {
            m.insert("pre_attachment".into(), pa.clone());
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
    let body = serialize_batches(&call, account.id, &batches).await?;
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
    let body = serialize_batches(&call, account.id, &batches).await?;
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
    let mut items = serialize_batches(&call, account.id, &[batch]).await?;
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
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = shard_id_from_default(default_shard);
    let mut tx = pool.begin().await?;
    let Some((batch, other_pending)) = db::abort_sis_batch_in_tx(&mut tx, account.id, id, now).await? else {
        tx.rollback().await?;
        return Ok(call.error(ApiError::NotFound));
    };
    if other_pending {
        enqueue_sis_batch_job(&mut tx, account.id, Some(now + TimeDelta::minutes(10)), shard_id, now).await?;
    }
    tx.commit().await?;
    let mut items = serialize_batches(&call, account.id, &[batch]).await.map_err(Fallback::after_write)?;
    Ok(call.json(items.remove(0)))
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
    let batch_mode = call.params.boolean("batch_mode");
    let undelete_only = call.params.boolean("undelete_only");
    let unconclude_only = call.params.boolean("unconclude_only");
    if undelete_only && unconclude_only {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "cannot set both undelete_only and unconclude_only" }),
        )));
    }
    let now = call.ctx.clock.now_naive();
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = shard_id_from_default(default_shard);
    let mut tx = pool.begin().await?;
    let mut p = progress::create(&mut tx, "sis_batch_state_restore", "SisBatch", id, None, now).await?;
    db::set_progress_completion(&mut tx, p.id, 0.0).await?;
    p.completion = Some(0.0);
    let opts = RubyOptions {
        priority: priority::LOW,
        max_attempts: 3,
        strand: Strand::N("restore_states_for_batch".into(), Some(account.id.to_string())),
        shard_id,
        ..RubyOptions::default()
    };
    progress_process_job(
        &mut tx,
        &p,
        Target::ActiveRecord {
            class: "SisBatch".into(),
            id,
        },
        "restore_states_for_batch",
        vec![],
        vec![
            ("batch_mode".into(), RubyValue::Bool(batch_mode)),
            ("undelete_only".into(), RubyValue::Bool(undelete_only)),
            ("unconclude_only".into(), RubyValue::Bool(unconclude_only)),
        ],
        opts,
        false,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    tx.commit().await?;
    Ok(call.json(p.json(None, &call.origin)))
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
