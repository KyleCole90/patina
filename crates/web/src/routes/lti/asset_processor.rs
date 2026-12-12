//! `Lti::IMS::AssetProcessorController` (LTI Asset and Asset Report
//! services): the Advantage checks for the processor's course, the
//! `lti_asset_processor` flag, `verify_developer_key_owns_asset_processor`,
//! then `create_report` or `lti_asset_show`. Served: reports with known,
//! valid attributes and at most one extension; text entry and discussion
//! entry downloads of the current attempt. Attachments
//! (`render_or_redirect_to_stored_file`) fall back.

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_db::lti_ags::{self as rows, AssetProcessor, NewAssetReport};
use serde_json::{Map, Value, json};

use super::advantage::{self, all_of, not_found, render_error};
use super::ags_line_items::cache_headers;
use super::ims_services::{ServiceCall, serve_lti_service};
use crate::AppState;
use crate::api::{Fallback, Param};

const REPORT: &str = "https://purl.imsglobal.org/spec/lti/scope/report";
const ASSET_READ: &str = "https://purl.imsglobal.org/spec/lti/scope/asset.readonly";
/// `ASSET_REPORT_RECOGNIZED_PARAMS`
const RECOGNIZED: [&str; 12] = [
    "assetId", "comment", "errorCode", "indicationAlt", "indicationColor", "priority",
    "processingProgress", "result", "timestamp", "title", "type", "visibleToOwner",
];

pub async fn create_report(State(app): State<AppState>, Path(processor_id): Path<String>, req: Request) -> Response {
    cache_headers(serve_lti_service(app, req, move |call| async move { create_action(&call, &processor_id).await }).await)
}

pub async fn asset_show(State(app): State<AppState>, Path((processor_id, asset_id)): Path<(String, String)>, req: Request) -> Response {
    serve_lti_service(app, req, move |call| async move { show_action(&call, &processor_id, &asset_id).await }).await
}

/// The before_actions every action shares, in order.
async fn check(call: &ServiceCall, raw_id: &str, scope: &str) -> Result<Result<AssetProcessor, Response>, Fallback> {
    let pool = &call.pool;
    let key = match advantage::authenticate(call, all_of(&[scope])).await? {
        Ok(k) => k,
        Err(res) => return Ok(Err(res)),
    };
    // `Lti::AssetProcessor.active.find(params[:asset_processor_id].to_i)`
    let ap_id = crate::api::paginate::ruby_to_i(raw_id) as i64;
    let Some(p) = rows::active_asset_processor(pool, ap_id).await? else {
        return Ok(Err(not_found()));
    };
    let course = canvas_db::lti_rows::find_course(pool, p.course_id).await?.ok_or(Fallback::NOT_FOUND)?;
    if !advantage::usable_in(call, &key.key, course.account_id, course.root_account_id).await? {
        return Ok(Err(render_error(StatusCode::UNAUTHORIZED, "unauthorized", "Invalid Developer Key")));
    }
    if course.workflow_state == "deleted" {
        return Ok(Err(render_error(StatusCode::NOT_FOUND, "not_found", "Context is deleted or not found")));
    }
    if let Err(res) = advantage::find_tool(call, key.key.id, Some(course.id), course.account_id, course.root_account_id).await? {
        return Ok(Err(res));
    }
    if !advantage::root_flag(call, course.root_account_id, "lti_asset_processor").await? {
        return Ok(Err(call.json(
            StatusCode::NOT_FOUND,
            json!({ "errors": [{ "message": "An error occurred.", "error_code": "not_found" }] }),
        )));
    }
    let tool = canvas_db::lti_rows::find_external_tool(pool, p.context_external_tool_id).await?;
    if tool.and_then(|t| t.developer_key_id) != Some(key.key.id) {
        return Ok(Err(render_error(StatusCode::FORBIDDEN, "forbidden", "Asset processor not owned by this developer key")));
    }
    Ok(Ok(p))
}

/// A string attribute through `params.permit`: a list or hash is dropped, and
/// the column casts `true`/`false` to "t"/"f" and an integer to its digits.
fn opt_str(call: &ServiceCall, k: &str) -> Result<Option<String>, Fallback> {
    match call.params.value(k) {
        None | Some(Param::Null | Param::List(_) | Param::Hash(_)) => Ok(None),
        Some(Param::Str(s)) => Ok(Some(s.clone())),
        Some(Param::Bool(b)) => Ok(Some(if *b { "t" } else { "f" }.to_string())),
        Some(Param::Num(n)) if n.parse::<i64>().is_ok() => Ok(Some(n.clone())),
        Some(Param::Num(_)) => Err(Fallback("asset report float attribute (Float#to_s)")),
    }
}

async fn create_action(call: &ServiceCall, raw_id: &str) -> Result<Response, Fallback> {
    let p = match check(call, raw_id, REPORT).await? {
        Ok(p) => p,
        Err(res) => return Ok(res),
    };
    if !call.content_type.as_deref().is_some_and(|c| c.starts_with("application/json")) {
        return Err(Fallback("asset report non-JSON body"));
    }
    let bad = |m: &str| render_error(StatusCode::BAD_REQUEST, "bad_request", m);
    // `verify_valid_type`
    let report_type = match call.params.require("type") {
        Ok(Param::Str(s)) => s.clone(),
        Ok(_) => return Ok(bad("type must be a non-empty string")),
        Err(e) => return Ok(e.render(call.enc)),
    };
    // `verify_valid_report_timestamp`: `Time.zone.iso8601`
    // `params.require(:timestamp)`: `blank?`, but `false` passes
    let ts = match call.params.value("timestamp") {
        None => None,
        Some(p) if p.blank() => None,
        Some(Param::Str(s)) => Some(s.clone()),
        // `Time.zone.iso8601` raises `TypeError` on anything but a string
        Some(p) => return Err(super::ags_scores::iso8601_type_error(p)),
    };
    let Some(ts) = ts else {
        return Ok(call.json(StatusCode::BAD_REQUEST, json!({ "errors": [{ "message": "timestamp is missing" }] })));
    };
    let course_root = canvas_db::lti_rows::find_course(&call.pool, p.course_id).await?.ok_or(Fallback::NOT_FOUND)?.root_account_id;
    let zone = super::ags_line_items::service_zone(call, course_root).await?;
    let Some(ts_naive) = crate::time_parse::zone_iso8601(&zone, &ts) else {
        return Ok(bad("A valid ISO8601 timestamp must be provided"));
    };
    let ts = ts_naive.and_utc();
    // `verify_report_compatible_with_asset`
    // `Lti::Asset.find_by(uuid: params.require(:assetId))`: the uuid column
    // casts a scalar to its string ("t"/"f" for booleans)
    let asset_uuid = match call.params.value("assetId") {
        None => None,
        Some(p) if p.blank() => None,
        Some(Param::Str(s) | Param::Num(s)) => Some(s.clone()),
        Some(Param::Bool(b)) => Some(if *b { "t" } else { "f" }.to_string()),
        Some(_) => return Err(Fallback("asset report assetId list or hash (where IN)")),
    };
    let Some(asset_uuid) = asset_uuid else {
        return Ok(call.json(StatusCode::BAD_REQUEST, json!({ "errors": [{ "message": "assetId is missing" }] })));
    };
    let asset = rows::asset_by_uuid(&call.pool, &asset_uuid).await?;
    let Some(asset) = asset.filter(|a| a.assignment_id == Some(p.assignment_id)) else {
        return Ok(bad("Invalid asset"));
    };
    // `verify_no_newer_report`
    if rows::newer_asset_report(&call.pool, p.id, asset.id, &report_type, ts_naive).await? {
        return Ok(render_error(StatusCode::CONFLICT, "conflict", "An existing report has a newer timestamp"));
    }
    // `Lti::AssetReport` model validations (`RecordInvalid` -> 422 in Rails attribute order)
    let (title, comment) = (opt_str(call, "title")?, opt_str(call, "comment")?);
    let (indication_color, indication_alt) = (opt_str(call, "indicationColor")?, opt_str(call, "indicationAlt")?);
    let (error_code, result) = (opt_str(call, "errorCode")?, opt_str(call, "result")?);
    let progress = opt_str(call, "processingProgress")?;
    let (title, comment, indication_color) = (title.as_deref(), comment.as_deref(), indication_color.as_deref());
    let (indication_alt, error_code, result) = (indication_alt.as_deref(), error_code.as_deref(), result.as_deref());
    let progress = progress.as_deref();
    let priority_opt = match call.params.value("priority") {
        Some(Param::Num(n)) => n.parse::<i32>().ok().filter(|n| (0..=5).contains(n)),
        Some(Param::Str(s)) => s.trim().parse::<i32>().ok().filter(|n| (0..=5).contains(n)),
        _ => None,
    };
    let visible_opt = match call.params.value("visibleToOwner") {
        None => Some(false),
        Some(Param::Null) => None,
        Some(Param::Bool(b)) => Some(*b),
        Some(p) => p.ar_bool(),
    };
    let mut errs: Vec<(Option<&str>, String, String)> = Vec::new();
    let check_len = |errs: &mut Vec<(Option<&str>, String, String)>, field: &'static str, v: Option<&str>, min: usize, max: usize, max_label: &str| {
        if let Some(s) = v {
            let n = s.chars().count();
            if n < min {
                let unit = if min == 1 { "character" } else { "characters" };
                errs.push((Some(field), format!("is too short (minimum is {min} {unit})"), "too_short".into()));
            } else if n > max {
                errs.push((Some(field), format!("is too long (maximum is {max_label} characters)"), "too_long".into()));
            }
        }
    };
    check_len(&mut errs, "report_type", Some(&report_type), 0, 1024, "1,024");
    check_len(&mut errs, "title", title, 1, 1024, "1,024");
    check_len(&mut errs, "result", result, 0, 255, "255");
    check_len(&mut errs, "comment", comment, 1, 65536, "65,536");
    if let Some(c) = indication_color {
        let color_ok = c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit());
        if !color_ok {
            errs.push((
                Some("indication_color"),
                "Indication color must be a valid hex code".into(),
                "invalid".into(),
            ));
        }
    }
    check_len(&mut errs, "indication_alt", indication_alt, 1, 1024, "1,024");
    check_len(&mut errs, "error_code", error_code, 1, 1024, "1,024");
    if priority_opt.is_none() {
        errs.push((Some("priority"), "is not included in the list".into(), "inclusion".into()));
    }
    let progress_valid = progress.filter(|s| !s.trim().is_empty());
    if progress_valid.is_none() {
        errs.push((Some("processing_progress"), "can't be blank".into(), "blank".into()));
    }
    if visible_opt.is_none() {
        errs.push((Some("visible_to_owner"), "is not included in the list".into(), "inclusion".into()));
    }
    if !errs.is_empty() {
        return Ok(super::ags_writes::record_invalid_owned(&errs));
    }
    let progress = progress_valid.expect("checked above");
    let priority = priority_opt.expect("checked above");
    let visible_to_owner = visible_opt.expect("checked above");
    // `request_parameters.except(*RECOGNIZED)`, then the model keeps http(s) keys
    let body: Map<String, Value> = serde_json::from_slice(&call.raw_body).map_err(|_| Fallback("asset report body"))?;
    let mut extensions = Map::new();
    for (k, v) in &body {
        if !RECOGNIZED.contains(&k.as_str()) && (k.starts_with("http://") || k.starts_with("https://")) {
            extensions.insert(k.clone(), v.clone());
        }
    }
    let ext_text = Value::Object(extensions.clone()).to_string();
    let now = call.now_naive();
    rows::delete_asset_reports_upto(&call.pool, p.id, asset.id, &report_type, ts_naive, now).await?;
    rows::insert_asset_report(
        &call.pool,
        &NewAssetReport {
            report_type: &report_type,
            timestamp: ts_naive,
            title,
            comment,
            indication_color,
            indication_alt,
            processing_progress: progress,
            error_code,
            priority,
            extensions: &ext_text,
            asset_id: asset.id,
            processor_id: p.id,
            root_account_id: p.root_account_id,
            result,
            visible_to_owner,
        },
        now,
    )
    .await?;
    // `report_to_api_json`: the recognized attributes (compacted), then assetId, type, extensions
    let mut out = Map::new();
    let mut put = |k: &str, v: Option<Value>| {
        if let Some(v) = v {
            out.insert(k.into(), v);
        }
    };
    put("comment", comment.map(|s| json!(s)));
    put("errorCode", error_code.map(|s| json!(s)));
    put("indicationAlt", indication_alt.map(|s| json!(s)));
    put("indicationColor", indication_color.map(|s| json!(s)));
    put("priority", Some(json!(priority)));
    put("processingProgress", Some(json!(progress)));
    put("result", result.map(|s| json!(s)));
    put("timestamp", Some(json!(crate::api::json::time(ts))));
    put("title", title.map(|s| json!(s)));
    put("visibleToOwner", Some(json!(visible_to_owner)));
    out.insert("assetId".into(), json!(asset_uuid));
    out.insert("type".into(), json!(report_type));
    for (k, v) in extensions {
        out.insert(k, v);
    }
    Ok(call.json(StatusCode::CREATED, Value::Object(out)))
}

async fn show_action(call: &ServiceCall, raw_id: &str, asset_uuid: &str) -> Result<Response, Fallback> {
    let p = match check(call, raw_id, ASSET_READ).await? {
        Ok(p) => p,
        Err(res) => return Ok(cache_headers(res)),
    };
    // `verify_processor_compatible_with_asset`: a missing asset renders twice (500)
    let Some(asset) = rows::asset_by_uuid(&call.pool, asset_uuid).await? else {
        return Err(Fallback("asset show missing asset (double render)"));
    };
    if asset.assignment_id != Some(p.assignment_id) {
        return Ok(cache_headers(render_error(StatusCode::BAD_REQUEST, "bad_request", "Invalid asset")));
    }
    // `asset_type`: a submission attempt is RCE text, then an attachment, then a discussion entry
    let data = if let Some(target_attempt) = asset.submission_attempt {
        if asset.submission_attempt != asset.attempt {
            let Some(sub_id) = asset.submission_id else {
                return Err(Fallback("asset show older attempt without submission_id"));
            };
            let yamls = rows::submission_version_yamls(&call.pool, sub_id).await?;
            super::launches::submission_history_body_for_attempt(&yamls, target_attempt).unwrap_or_default()
        } else {
            asset.body.unwrap_or_default()
        }
    } else if asset.attachment_id.is_some() {
        return Err(Fallback("asset show attachment (stored file)"));
    } else if let Some(dev_id) = asset.discussion_entry_version_id {
        if !advantage::root_flag(call, p.root_account_id, "lti_asset_processor_discussions").await? {
            return Ok(cache_headers(render_error(StatusCode::NOT_FOUND, "not_found", "not found")));
        }
        rows::discussion_entry_version_message(&call.pool, dev_id).await?.unwrap_or_default()
    } else {
        return Err(Fallback("asset show unknown type"));
    };
    // `send_data(..., disposition: "attachment", type: "text/html")`
    let mut res = (StatusCode::OK, data).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html"));
    h.insert(header::CONTENT_DISPOSITION, HeaderValue::from_static("attachment"));
    h.insert("content-transfer-encoding", HeaderValue::from_static("binary"));
    Ok(cache_headers(res))
}

/// `POST /api/lti/asset_processors/:asset_processor_id/notices/:student_id/attempts/:attempt`
/// (`Lti::AssetProcessorController#resubmit_notice`).
pub async fn resubmit_notice(
    State(app): State<AppState>,
    Path((asset_processor_id, student_id, attempt)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    crate::api::serve(app, req, move |call| {
        resubmit_notice_action(call, asset_processor_id, student_id, attempt)
    })
    .await
}

/// `POST /api/lti/asset_processors/discussion_notices/:assignment_id/:student_id/resubmit_all`
/// (`Lti::AssetProcessorController#resubmit_discussion_notices_all`).
pub async fn resubmit_discussion_notices_all(
    State(app): State<AppState>,
    Path((assignment_id, student_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    crate::api::serve(app, req, move |call| {
        resubmit_discussion_notices_all_action(call, assignment_id, student_id)
    })
    .await
}

fn plain_forbidden() -> Response {
    let mut res = Response::new(axum::body::Body::from("invalid_request"));
    *res.status_mut() = StatusCode::FORBIDDEN;
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
    res
}

async fn resolve_ap_student(
    pool: &canvas_db::PgPool,
    assignment_id: i64,
    raw_student: &str,
) -> Result<Option<i64>, Fallback> {
    if let Some(anon) = raw_student.strip_prefix("anonymous:") {
        return Ok(rows::find_ap_student_by_anonymous_id(pool, assignment_id, anon).await?);
    }
    let Some(uid) = crate::api::find::find_id(raw_student)? else {
        return Ok(None);
    };
    if rows::user_exists(pool, uid).await? {
        Ok(Some(uid))
    } else {
        Ok(None)
    }
}

async fn resubmit_notice_action(
    call: crate::api::Call,
    raw_ap: String,
    raw_student: String,
    raw_attempt: String,
) -> Result<Response, Fallback> {
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let env = super::Env::new(&call).await?;
    let Some(ap_id) = crate::api::find::find_id(&raw_ap)? else {
        return Err(Fallback::NOT_FOUND);
    };
    let Some((_asg_id, asg_opt)) = rows::find_ap_assignment_by_processor(env.pool, ap_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let Some(asg) = asg_opt else {
        return Err(Fallback::NOT_FOUND);
    };
    if !env.account_flag(asg.root_account_id, "lti_asset_processor").await? {
        return Err(Fallback::NOT_FOUND);
    }
    if asg.context_type != "Course" {
        return Ok(plain_forbidden());
    }
    let allowed = env.grants_course(asg.context_id, "manage_grades").await?
        || env.grants_course(asg.context_id, "view_all_grades").await?;
    if !allowed {
        return Ok(plain_forbidden());
    }
    let Some(student_uid) = resolve_ap_student(env.pool, asg.id, &raw_student).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let Some(sub) = rows::find_ap_active_submission(env.pool, asg.id, student_uid).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let attempt = crate::api::paginate::ruby_to_i(&raw_attempt) as i32;
    if attempt > 0 && sub.attempt != Some(attempt) {
        return Err(Fallback("lti asset_processor resubmit_notice historical attempt"));
    }
    if sub.group_id.is_some() && sub.real_submitter_id != Some(student_uid) {
        return Err(Fallback("lti asset_processor resubmit_notice group submission"));
    }
    let is_disc = asg.submission_types.as_deref().is_some_and(|st| st.split(',').any(|s| s == "discussion_topic"));
    let compatible = matches!(sub.submission_type.as_deref(), Some("online_upload" | "online_text_entry"));
    if is_disc || !compatible {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    Err(Fallback("lti asset_processor resubmit_notice notify_tools"))
}

async fn resubmit_discussion_notices_all_action(
    call: crate::api::Call,
    raw_asg: String,
    raw_student: String,
) -> Result<Response, Fallback> {
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let env = super::Env::new(&call).await?;
    let Some(asg_id) = crate::api::find::find_id(&raw_asg)? else {
        return Err(Fallback::NOT_FOUND);
    };
    let Some(asg) = rows::find_ap_assignment(env.pool, asg_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    if !env.account_flag(asg.root_account_id, "lti_asset_processor").await? {
        return Err(Fallback::NOT_FOUND);
    }
    if asg.context_type != "Course" {
        return Ok(plain_forbidden());
    }
    let allowed = env.grants_course(asg.context_id, "manage_grades").await?
        || env.grants_course(asg.context_id, "view_all_grades").await?;
    if !allowed {
        return Ok(plain_forbidden());
    }
    let Some(student_uid) = resolve_ap_student(env.pool, asg.id, &raw_student).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    if rows::find_ap_active_submission(env.pool, asg.id, student_uid).await?.is_none() {
        return Err(Fallback::NOT_FOUND);
    }
    let Some(topic_id) = rows::find_discussion_topic_for_assignment(env.pool, asg.id).await? else {
        return Ok(call.enc.render(
            StatusCode::UNPROCESSABLE_ENTITY,
            serde_json::json!({ "error": "Not a discussion assignment" }),
        ));
    };
    if !env.grants_course(asg.context_id, "manage_grades").await? {
        return Ok(plain_forbidden());
    }
    if !rows::discussion_student_has_entry_versions(env.pool, topic_id, student_uid).await? {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    Err(Fallback("lti asset_processor resubmit_discussion_notices_all with entries"))
}
