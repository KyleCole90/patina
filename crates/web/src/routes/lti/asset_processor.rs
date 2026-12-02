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
use chrono::{DateTime, Timelike, Utc};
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
    if !raw_id.bytes().all(|b| b.is_ascii_digit()) || raw_id.is_empty() || raw_id.len() > 18 {
        return Err(Fallback("asset processor id form"));
    }
    let Some(p) = rows::active_asset_processor(pool, raw_id.parse().unwrap_or(0)).await? else {
        return Ok(Err(not_found()));
    };
    let course = canvas_db::lti_rows::find_course(pool, p.course_id).await?.ok_or(Fallback("asset processor course"))?;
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
        return Err(Fallback("asset processor service with lti_asset_processor off (RoutingError)"));
    }
    let tool = canvas_db::lti_rows::find_external_tool(pool, p.context_external_tool_id).await?;
    if tool.and_then(|t| t.developer_key_id) != Some(key.key.id) {
        return Ok(Err(render_error(StatusCode::FORBIDDEN, "forbidden", "Asset processor not owned by this developer key")));
    }
    Ok(Ok(p))
}

fn opt_str<'a>(call: &'a ServiceCall, k: &str) -> Result<Option<&'a str>, Fallback> {
    match call.params.value(k) {
        None | Some(Param::Null) => Ok(None),
        Some(Param::Str(s)) => Ok(Some(s)),
        Some(_) => Err(Fallback("asset report non-string attribute")),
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
    let report_type = match call.params.value("type") {
        None | Some(Param::Null) => return Err(Fallback("asset report type missing (ParameterMissing)")),
        Some(Param::Str(s)) if !s.is_empty() => s.clone(),
        Some(Param::Str(_)) => return Err(Fallback("asset report blank type (ParameterMissing)")),
        Some(_) => return Ok(bad("type must be a non-empty string")),
    };
    // `verify_valid_report_timestamp`: `Time.zone.iso8601`, modeled for RFC 3339 times
    let ts = match call.params.value("timestamp") {
        Some(Param::Str(s)) if !s.is_empty() => DateTime::parse_from_rfc3339(s).map_err(|_| Fallback("asset report timestamp outside RFC 3339"))?,
        _ => return Err(Fallback("asset report timestamp missing or not a string")),
    };
    let ts = ts.with_timezone(&Utc);
    if ts.nanosecond() != 0 {
        return Err(Fallback("asset report fractional timestamp"));
    }
    let ts_naive = ts.naive_utc();
    // `verify_report_compatible_with_asset`
    let asset_uuid = match call.params.value("assetId") {
        Some(Param::Str(s)) if !s.is_empty() => s.clone(),
        _ => return Err(Fallback("asset report assetId missing or not a string")),
    };
    let asset = rows::asset_by_uuid(&call.pool, &asset_uuid).await?;
    let Some(asset) = asset.filter(|a| a.assignment_id == Some(p.assignment_id)) else {
        return Ok(bad("Invalid asset"));
    };
    // `verify_no_newer_report`
    if rows::newer_asset_report(&call.pool, p.id, asset.id, &report_type, ts_naive).await? {
        return Ok(render_error(StatusCode::CONFLICT, "conflict", "An existing report has a newer timestamp"));
    }
    // the model's attributes and validations; anything invalid stays on Rails (RecordInvalid)
    let title = opt_str(call, "title")?;
    let comment = opt_str(call, "comment")?;
    let indication_color = opt_str(call, "indicationColor")?;
    let indication_alt = opt_str(call, "indicationAlt")?;
    let error_code = opt_str(call, "errorCode")?;
    let result = opt_str(call, "result")?;
    let Some(progress) = opt_str(call, "processingProgress")?.filter(|s| !s.trim().is_empty()) else {
        return Err(Fallback("asset report processingProgress missing (RecordInvalid)"));
    };
    let priority = match call.params.value("priority") {
        Some(Param::Num(n)) => n.parse::<i32>().ok().filter(|n| (0..=5).contains(n)),
        _ => None,
    }
    .ok_or(Fallback("asset report priority (RecordInvalid)"))?;
    let visible_to_owner = match call.params.value("visibleToOwner") {
        None => false,
        Some(Param::Bool(b)) => *b,
        Some(_) => return Err(Fallback("asset report visibleToOwner type")),
    };
    let len_ok = |v: Option<&str>, max: usize| v.is_none_or(|s| !s.is_empty() && s.chars().count() <= max);
    let color_ok = indication_color.is_none_or(|c| c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit()));
    if !(len_ok(title, 1024) && len_ok(comment, 65536) && len_ok(indication_alt, 1024) && len_ok(error_code, 1024) && color_ok
        && result.is_none_or(|r| r.chars().count() <= 255)
        && report_type.chars().count() <= 1024)
    {
        return Err(Fallback("asset report attribute validation (RecordInvalid)"));
    }
    // `request_parameters.except(*RECOGNIZED)`, then the model keeps http(s) keys
    let body: Map<String, Value> = serde_json::from_slice(&call.raw_body).map_err(|_| Fallback("asset report body"))?;
    let mut extensions = Map::new();
    for (k, v) in &body {
        if !RECOGNIZED.contains(&k.as_str()) && (k.starts_with("http://") || k.starts_with("https://")) {
            extensions.insert(k.clone(), v.clone());
        }
    }
    if extensions.len() > 1 {
        return Err(Fallback("asset report several extensions (key order)"));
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
    let data = if asset.submission_attempt.is_some() {
        // `body_for_attempt`: the current attempt's body; older ones are in versions
        if asset.submission_attempt != asset.attempt {
            return Err(Fallback("asset show older attempt body"));
        }
        asset.body.unwrap_or_default()
    } else if asset.attachment_id.is_some() {
        return Err(Fallback("asset show attachment (stored file)"));
    } else {
        return Err(Fallback("asset show discussion entry or unknown type"));
    };
    // `send_data(..., disposition: "attachment", type: "text/html")`
    let mut res = (StatusCode::OK, data).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html"));
    h.insert(header::CONTENT_DISPOSITION, HeaderValue::from_static("attachment"));
    h.insert("content-transfer-encoding", HeaderValue::from_static("binary"));
    Ok(cache_headers(res))
}
