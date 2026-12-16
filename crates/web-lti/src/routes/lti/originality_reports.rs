//! `Lti::OriginalityReportsApiController` (84 check-suite requests across 5 routes):
//! - `POST /api/lti/assignments/{assignment_id}/submissions/{submission_id}/originality_report`
//! - `PUT  /api/lti/assignments/{assignment_id}/submissions/{submission_id}/originality_report/{id}`
//! - `GET  /api/lti/assignments/{assignment_id}/submissions/{submission_id}/originality_report/{id}`
//! - `PUT  /api/lti/assignments/{assignment_id}/files/{file_id}/originality_report`
//! - `GET  /api/lti/assignments/{assignment_id}/files/{file_id}/originality_report`

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_core::id::{GlobalId, IDS_PER_SHARD};
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::lti_rows::{
    self as db, AssignmentLookupRow, LtiLinkRow, OriginalityReportRow, SubmissionLookupRow,
    ToolProxyRow, UpsertOriginalityReport,
};
use chrono::{Duration, NaiveDate, NaiveDateTime, NaiveTime};
use serde_json::{Map, Value, json};

use super::crypto::random_uuid_v4;
use super::ims_services::{
    ServiceCall, serve_lti2_api, tool_proxy_active_in_course, validate_lti2_bearer,
};
use super::settings::yaml_to_json;
use super::Outcome;
use crate::AppState;
use crate::api::{self, ApiError, Fallback, Param};

const SERVICE_NAME: &str = "vnd.Canvas.OriginalityReport";

// ============================================================================
// Route entrypoints
// ============================================================================

pub async fn create_by_submission(
    State(app): State<AppState>,
    Path((assignment_id, submission_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    serve_lti2_api(app, req, move |call| {
        handle_create(call, assignment_id, submission_id)
    })
    .await
}

pub async fn update_by_submission(
    State(app): State<AppState>,
    Path((assignment_id, submission_id, report_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    serve_lti2_api(app, req, move |call| {
        handle_update(call, assignment_id, Some(submission_id), Some(report_id), None)
    })
    .await
}

pub async fn show_by_submission(
    State(app): State<AppState>,
    Path((assignment_id, submission_id, report_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    serve_lti2_api(app, req, move |call| {
        handle_show(call, assignment_id, Some(submission_id), Some(report_id), None)
    })
    .await
}

pub async fn update_by_file(
    State(app): State<AppState>,
    Path((assignment_id, file_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    serve_lti2_api(app, req, move |call| {
        handle_update(call, assignment_id, None, None, Some(file_id))
    })
    .await
}

pub async fn show_by_file(
    State(app): State<AppState>,
    Path((assignment_id, file_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    serve_lti2_api(app, req, move |call| {
        handle_show(call, assignment_id, None, None, Some(file_id))
    })
    .await
}

// ============================================================================
// Shared before_action pipeline
// ============================================================================

#[allow(dead_code)]
struct ReportCtx {
    tool_proxy: ToolProxyRow,
    assignment: AssignmentLookupRow,
    submission: SubmissionLookupRow,
    attachment_id: Option<i64>,
    report: Option<OriginalityReportRow>,
    version_submitted_at: Option<NaiveDateTime>,
    shard: i64,
}

async fn load_report_context(
    call: &ServiceCall,
    raw_assignment_id: &str,
    raw_submission_id: Option<&str>,
    raw_report_id: Option<&str>,
    raw_file_id: Option<&str>,
    is_create: bool,
) -> Result<Result<ReportCtx, Response>, Fallback> {
    // 1. `before_action :authorized_lti2_tool`
    let auth = match validate_lti2_bearer(call, &[SERVICE_NAME]).await? {
        Ok(a) => a,
        Err(res) => return Ok(Err(res)),
    };
    let Some(tp) = auth.tool_proxy else {
        return Ok(Err(call.error(ApiError::Unauthenticated)));
    };

    let shard = call.default_shard().await?;

    // Resolve `assignment`
    let aid = match GlobalId::parse(raw_assignment_id) {
        Some(g) if g.shard() == 0 || g.shard() == shard => g.local(),
        _ => return Ok(Err(call.error(ApiError::NotFound))),
    };
    let Some(assignment) = db::find_assignment_by_id(&call.pool, aid).await? else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };

    // Resolve `submission` & `attachment`
    let path_file_id: Option<i64> = match raw_file_id {
        Some(raw) => match GlobalId::parse(raw) {
            Some(g) if g.shard() == 0 || g.shard() == shard => {
                if !db::attachment_exists(&call.pool, g.local()).await? {
                    return Ok(Err(call.error(ApiError::NotFound)));
                }
                Some(g.local())
            }
            _ => return Ok(Err(call.error(ApiError::NotFound))),
        },
        None => None,
    };

    let param_file_id: Option<i64> = if path_file_id.is_none() {
        match call
            .params
            .get("originality_report[file_id]")
            .filter(|s| !s.is_empty())
        {
            Some(raw) => match GlobalId::parse(raw) {
                Some(g) if g.shard() == 0 || g.shard() == shard => {
                    if !db::attachment_exists(&call.pool, g.local()).await? {
                        return Ok(Err(call.error(ApiError::NotFound)));
                    }
                    Some(g.local())
                }
                _ => return Ok(Err(call.error(ApiError::NotFound))),
            },
            None => None,
        }
    } else {
        None
    };

    let attachment_id = path_file_id.or(param_file_id);

    let submission = if let Some(fid) = path_file_id {
        match db::find_submission_by_attachment_association(&call.pool, fid).await? {
            Some(s) => s,
            None => return Ok(Err(call.error(ApiError::NotFound))),
        }
    } else {
        let Some(raw_sid) = raw_submission_id else {
            return Ok(Err(call.error(ApiError::NotFound)));
        };
        let sid = match GlobalId::parse(raw_sid) {
            Some(g) if g.shard() == 0 || g.shard() == shard => g.local(),
            _ => return Ok(Err(call.error(ApiError::NotFound))),
        };
        match db::find_active_submission(&call.pool, sid).await? {
            Some(s) => s,
            None => return Ok(Err(call.error(ApiError::NotFound))),
        }
    };

    // 2. `before_action :attachment_in_context, only: [:create]`
    let attachment_required = !assignment
        .submission_types
        .as_deref()
        .unwrap_or("")
        .contains("online_text_entry");

    if is_create {
        if !call.params.has("originality_report") {
            return Ok(Err(call.error(ApiError::Status(StatusCode::BAD_REQUEST))));
        }
        if let Some(err_res) =
            verify_submission_attachment(call, attachment_id, &submission, &assignment, attachment_required, shard)
                .await?
        {
            return Ok(Err(err_res));
        }
    }

    // 3. `before_action :find_originality_report`
    if submission.assignment_id != assignment.id {
        return Ok(Err(call.error(ApiError::NotFound)));
    }

    let mut report = match raw_report_id {
        Some(raw) => match GlobalId::parse(raw) {
            Some(g) if g.shard() == 0 || g.shard() == shard => {
                db::find_originality_report_by_id(&call.pool, g.local()).await?
            }
            _ => None,
        },
        None => None,
    };

    if report.is_none() {
        if let Some(aid) = attachment_id {
            report = db::find_originality_report_by_attachment(&call.pool, aid, Some(submission.id))
                .await?;
        }
    }

    let mut version_submitted_at = None;
    if report.is_none()
        && call.params.has("originality_report")
        && attachment_id.is_none()
        && !attachment_required
    {
        if let Some(attempt_str) = call
            .params
            .get("originality_report[attempt]")
            .filter(|s| !s.is_empty())
        {
            let Some(ts) = find_submission_version_time(&call.pool, submission.id, attempt_str).await?
            else {
                return Ok(Err(call.error(ApiError::NotFound)));
            };
            version_submitted_at = ts;
            report =
                db::find_originality_report_by_submission_time(&call.pool, submission.id, ts)
                    .await?;
        } else {
            report =
                db::find_originality_report_without_attachment(&call.pool, submission.id).await?;
        }
    }

    // 4. `before_action :report_in_context, only: [:show, :update]`
    if !is_create {
        let Some(ref rep) = report else {
            return Ok(Err(call.error(ApiError::NotFound)));
        };
        if let Some(err_res) = verify_submission_attachment(
            call,
            rep.attachment_id,
            &submission,
            &assignment,
            attachment_required,
            shard,
        )
        .await?
        {
            return Ok(Err(err_res));
        }
    }

    // 5. `before_action :ensure_tool_proxy_associated`
    if !tool_proxy_associated_with_assignment(&call.pool, &tp, &assignment).await? {
        return Ok(Err(call.error(ApiError::Unauthenticated)));
    }

    Ok(Ok(ReportCtx {
        tool_proxy: tp,
        assignment,
        submission,
        attachment_id,
        report,
        version_submitted_at,
        shard,
    }))
}

async fn verify_submission_attachment(
    call: &ServiceCall,
    attachment_id: Option<i64>,
    submission: &SubmissionLookupRow,
    assignment: &AssignmentLookupRow,
    attachment_required: bool,
    shard: i64,
) -> Result<Option<Response>, Fallback> {
    if attachment_required && attachment_id.is_none() {
        return Ok(Some(call.error(ApiError::NotFound)));
    }
    if submission.assignment_id != assignment.id {
        return Ok(Some(call.error(ApiError::Unauthenticated)));
    }
    if attachment_required {
        let aid = attachment_id.unwrap();
        if !attachment_in_history(&call.pool, submission, aid, shard).await? {
            return Ok(Some(call.error(ApiError::Unauthenticated)));
        }
    }
    Ok(None)
}

async fn attachment_in_history(
    pool: &canvas_db::PgPool,
    submission: &SubmissionLookupRow,
    attachment_id: i64,
    shard: i64,
) -> Result<bool, Fallback> {
    let local_s = attachment_id.to_string();
    let global_s = (shard * IDS_PER_SHARD + attachment_id).to_string();

    if let Some(ref cur) = submission.attachment_ids {
        if cur.split(',').any(|s| s.trim() == local_s || s.trim() == global_s) {
            return Ok(true);
        }
    }

    let yamls = db::submission_versions_yaml(pool, submission.id).await?;
    for y in yamls {
        if let Ok(v) = yaml::decode(&y) {
            if let Value::Object(m) = yaml_to_json(&v) {
                if let Some(ids_str) = m.get("attachment_ids").and_then(Value::as_str) {
                    if ids_str.split(',').any(|s| s.trim() == local_s || s.trim() == global_s) {
                        return Ok(true);
                    }
                }
            }
        }
    }
    Ok(false)
}

fn yaml_map_get<'a>(entries: &'a [(Yaml, Yaml)], key: &str) -> Option<&'a Yaml> {
    entries.iter().find_map(|(k, v)| match k {
        Yaml::Str(s) | Yaml::Symbol(s) if s == key => Some(v),
        _ => None,
    })
}

fn yaml_to_naive_utc(v: &Yaml) -> Option<NaiveDateTime> {
    match v {
        Yaml::Time(t) | Yaml::DateTime(t) => {
            let d = NaiveDate::from_ymd_opt(t.year, t.month as u32, t.day as u32)?;
            let tm = NaiveTime::from_hms_nano_opt(t.hour as u32, t.min as u32, t.sec as u32, t.nsec)?;
            let ndt = NaiveDateTime::new(d, tm);
            if t.utc {
                Some(ndt)
            } else {
                Some(ndt - Duration::seconds(t.utc_offset as i64))
            }
        }
        Yaml::Object { class, ivars } if class == "ActiveSupport::TimeWithZone" => {
            yaml_map_get(ivars, "utc").and_then(yaml_to_naive_utc)
        }
        Yaml::Str(s) => crate::time_parse::chrono_db_cast(s).ok().flatten(),
        _ => None,
    }
}

pub(super) fn version_submitted_at(entries: &[(Yaml, Yaml)]) -> Option<NaiveDateTime> {
    if matches!(yaml_map_get(entries, "submission_type"), None | Some(Yaml::Nil | Yaml::Bool(false))) {
        return None;
    }
    yaml_map_get(entries, "submitted_at").and_then(yaml_to_naive_utc)
        .or_else(|| yaml_map_get(entries, "updated_at").and_then(yaml_to_naive_utc))
}

async fn find_submission_version_time(
    pool: &canvas_db::PgPool,
    submission_id: i64,
    attempt: &str,
) -> Result<Option<Option<NaiveDateTime>>, Fallback> {
    let yamls = db::submission_versions_yaml(pool, submission_id).await?;
    for y in yamls {
        let Ok(v) = yaml::decode(&y) else {
            continue;
        };
        let entries = match &v {
            Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e) => e,
            _ => continue,
        };
        let att_matches = match yaml_map_get(entries, "attempt") {
            Some(Yaml::Int(n)) => n.to_string() == attempt,
            Some(Yaml::Str(s)) => s == attempt,
            _ => false,
        };
        if att_matches {
            // Submission#submitted_at fills a missing or uncastable
            // version timestamp from updated_at when there was a submission.
            let submitted = version_submitted_at(entries);
            return Ok(Some(submitted));
        }
    }
    Ok(None)
}

pub(super) async fn tool_proxy_associated_with_assignment(
    pool: &canvas_db::PgPool,
    tp: &ToolProxyRow,
    assignment: &AssignmentLookupRow,
) -> Result<bool, Fallback> {
    let Some(course) = db::find_course(pool, assignment.context_id).await? else {
        return Ok(false);
    };
    if !tool_proxy_active_in_course(pool, tp, course.id, course.account_id).await? {
        return Ok(false);
    }
    let Some(lookup) = db::find_assignment_tool_lookup(pool, assignment.id).await? else {
        return Ok(false);
    };
    if lookup.tool_vendor_code.as_deref() != Some(tp.vendor_code.as_str())
        || lookup.tool_product_code.as_deref() != Some(tp.product_code.as_str())
    {
        return Ok(false);
    }
    let Some(rtc) = lookup.tool_resource_type_code.as_deref() else {
        return Ok(false);
    };
    Ok(db::tool_proxy_has_message_handler_for_type_code(pool, tp.id, rtc).await?)
}

// ============================================================================
// Actions: create, update, show
// ============================================================================

async fn handle_show(
    call: ServiceCall,
    raw_aid: String,
    raw_sid: Option<String>,
    raw_rid: Option<String>,
    raw_fid: Option<String>,
) -> Outcome {
    let rctx = match load_report_context(
        &call,
        &raw_aid,
        raw_sid.as_deref(),
        raw_rid.as_deref(),
        raw_fid.as_deref(),
        false,
    )
    .await?
    {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let report = rctx.report.expect("report_in_context verified");
    let link = db::find_lti_link_for_report(&call.pool, report.id).await?;
    Ok(call.json(StatusCode::OK, report_json(&report, link.as_ref())))
}

async fn handle_create(
    call: ServiceCall,
    raw_aid: String,
    raw_sid: String,
) -> Outcome {
    let rctx = match load_report_context(&call, &raw_aid, Some(&raw_sid), None, None, true).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if rctx.report.is_some() {
        return do_update(&call, rctx).await;
    }

    let fields = extract_report_fields(&call, None, rctx.shard)?;
    if let Some(err_json) = validate_report_fields(&fields) {
        return Ok(call.json(StatusCode::BAD_REQUEST, err_json));
    }

    let wf = infer_workflow_state(fields.error_message.as_deref(), fields.originality_score, fields.workflow_state.as_deref());
    let sub_time = rctx.version_submitted_at.or(rctx.submission.submitted_at);
    let now = call.now_naive();

    let mut tx = call.pool.begin().await?;
    let report = db::insert_originality_report(
        &mut *tx,
        &UpsertOriginalityReport {
            attachment_id: rctx.attachment_id,
            originality_score: fields.originality_score,
            originality_report_attachment_id: fields.originality_report_file_id,
            originality_report_url: fields.originality_report_url.as_deref(),
            submission_id: rctx.submission.id,
            workflow_state: &wf,
            error_message: fields.error_message.as_deref(),
            submission_time: sub_time,
            root_account_id: rctx.submission.root_account_id,
            now,
        },
    )
    .await?;

    let link = if let Some((rtc, rurl)) = fields.tool_setting {
        Some(
            db::upsert_lti_link_for_report(
                &mut *tx,
                report.id,
                None,
                &random_uuid_v4(),
                &rctx.tool_proxy.vendor_code,
                &rctx.tool_proxy.product_code,
                &rtc,
                rurl.as_deref(),
                now,
            )
            .await?,
        )
    } else {
        None
    };
    tx.commit().await?;

    copy_to_group_submissions(&call, &rctx.submission, &report, link.as_ref()).await?;
    Ok(call.json(StatusCode::CREATED, report_json(&report, link.as_ref())))
}

async fn handle_update(
    call: ServiceCall,
    raw_aid: String,
    raw_sid: Option<String>,
    raw_rid: Option<String>,
    raw_fid: Option<String>,
) -> Outcome {
    let rctx = match load_report_context(
        &call,
        &raw_aid,
        raw_sid.as_deref(),
        raw_rid.as_deref(),
        raw_fid.as_deref(),
        false,
    )
    .await?
    {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    do_update(&call, rctx).await
}

async fn do_update(call: &ServiceCall, rctx: ReportCtx) -> Outcome {
    let existing = rctx.report.expect("report present");
    let existing_link = db::find_lti_link_for_report(&call.pool, existing.id).await?;
    let fields = extract_report_fields(call, Some((&existing, existing_link.as_ref())), rctx.shard)?;
    let now = call.now_naive();

    // Check touch fast path (`!@report.originality_score.nil? && (updates["originality_score"].to_f - @report.originality_score).abs < Float::EPSILON`)
    let raw_score_f = call
        .params
        .get("originality_report[originality_score]")
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);
    if let Some(cur_score) = existing.originality_score {
        if (raw_score_f - cur_score).abs() < f64::EPSILON {
            let touched = db::touch_originality_report(&call.pool, existing.id, now).await?;
            copy_to_group_submissions(call, &rctx.submission, &touched, existing_link.as_ref()).await?;
            return Ok(call.json(StatusCode::OK, report_json(&touched, existing_link.as_ref())));
        }
    }

    if let Some(err_json) = validate_report_fields(&fields) {
        return Ok(call.json(StatusCode::BAD_REQUEST, err_json));
    }

    let wf = infer_workflow_state(
        fields.error_message.as_deref(),
        fields.originality_score,
        fields.workflow_state.as_deref(),
    );

    let mut tx = call.pool.begin().await?;
    let report = db::update_originality_report(
        &mut *tx,
        existing.id,
        &UpsertOriginalityReport {
            attachment_id: existing.attachment_id,
            originality_score: fields.originality_score,
            originality_report_attachment_id: fields.originality_report_file_id,
            originality_report_url: fields.originality_report_url.as_deref(),
            submission_id: existing.submission_id,
            workflow_state: &wf,
            error_message: fields.error_message.as_deref(),
            submission_time: existing.submission_time,
            root_account_id: existing.root_account_id,
            now,
        },
    )
    .await?;

    let link = if let Some((rtc, rurl)) = fields.tool_setting {
        Some(
            db::upsert_lti_link_for_report(
                &mut *tx,
                report.id,
                existing_link.as_ref().map(|l| l.id),
                existing_link
                    .as_ref()
                    .map(|l| l.resource_link_id.as_str())
                    .unwrap_or(&random_uuid_v4()),
                &rctx.tool_proxy.vendor_code,
                &rctx.tool_proxy.product_code,
                &rtc,
                rurl.as_deref(),
                now,
            )
            .await?,
        )
    } else {
        if existing_link.is_some() {
            db::delete_lti_link_for_report(&mut *tx, report.id).await?;
        }
        None
    };
    tx.commit().await?;

    copy_to_group_submissions(call, &rctx.submission, &report, link.as_ref()).await?;
    Ok(call.json(StatusCode::OK, report_json(&report, link.as_ref())))
}

/// Inline copy to group submissions (matches `delay_if_production` in test env!).
async fn copy_to_group_submissions(
    call: &ServiceCall,
    submission: &SubmissionLookupRow,
    report: &OriginalityReportRow,
    link: Option<&LtiLinkRow>,
) -> Result<(), Fallback> {
    let Some(group_id) = submission.group_id else {
        return Ok(());
    };
    let peers =
        db::peer_group_submissions(&call.pool, submission.assignment_id, group_id, submission.id)
            .await?;
    for peer in peers {
        if db::has_newer_report(&call.pool, peer.id, report.attachment_id, report.updated_at).await? {
            continue;
        }
        let mut tx = call.pool.begin().await?;
        db::delete_older_reports(&mut *tx, peer.id, report.attachment_id, report.updated_at).await?;
        let copy = db::insert_originality_report(
            &mut *tx,
            &UpsertOriginalityReport {
                attachment_id: report.attachment_id,
                originality_score: report.originality_score,
                originality_report_attachment_id: report.originality_report_attachment_id,
                originality_report_url: report.originality_report_url.as_deref(),
                submission_id: peer.id,
                workflow_state: &report.workflow_state,
                error_message: report.error_message.as_deref(),
                submission_time: peer.submitted_at,
                root_account_id: peer.root_account_id,
                now: report.updated_at,
            },
        )
        .await?;
        if let Some(l) = link {
            db::upsert_lti_link_for_report(
                &mut *tx,
                copy.id,
                None,
                &random_uuid_v4(),
                &l.vendor_code,
                &l.product_code,
                &l.resource_type_code,
                l.resource_url.as_deref(),
                report.updated_at,
            )
            .await?;
        }
        tx.commit().await?;
    }
    Ok(())
}

struct ReportFields {
    originality_score: Option<f64>,
    originality_report_file_id: Option<i64>,
    originality_report_url: Option<String>,
    workflow_state: Option<String>,
    error_message: Option<String>,
    tool_setting: Option<(String, Option<String>)>,
}

fn extract_report_fields(
    call: &ServiceCall,
    existing: Option<(&OriginalityReportRow, Option<&LtiLinkRow>)>,
    shard: i64,
) -> Result<ReportFields, Fallback> {
    let p = &call.params;
    let or_val = p.value("originality_report");
    let get = |k: &str| -> Option<&Param> { or_val.and_then(|v| v.get(k)) };

    let originality_score = match get("originality_score") {
        Some(Param::Null) => None,
        Some(v) => v.text().and_then(|s| if s.is_empty() { None } else { s.parse::<f64>().ok() }),
        None => existing.and_then(|(r, _)| r.originality_score),
    };
    let originality_report_file_id = match get("originality_report_file_id") {
        Some(Param::Null) => None,
        Some(v) => match v.text().filter(|s| !s.is_empty()) {
            Some(s) => Some(call.local_id(s, shard)?),
            None => None,
        },
        None => existing.and_then(|(r, _)| r.originality_report_attachment_id),
    };
    let originality_report_url = match get("originality_report_url") {
        Some(Param::Null) => None,
        Some(v) => v.text().map(str::to_string),
        None => existing.and_then(|(r, _)| r.originality_report_url.clone()),
    };
    let workflow_state = match get("workflow_state") {
        Some(Param::Null) => None,
        Some(v) => v.text().map(str::to_string),
        None => existing.map(|(r, _)| r.workflow_state.clone()),
    };
    // Note: `update` merges `{ error_message: nil }` before params!
    let error_message = match get("error_message") {
        Some(Param::Null) | None => None,
        Some(v) => v.text().filter(|s| !s.is_empty()).map(str::to_string),
    };

    let tool_setting = match get("tool_setting") {
        Some(Param::Hash(ts)) => {
            let rtc = ts
                .get("resource_type_code")
                .and_then(Param::text)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let rurl = ts
                .get("resource_url")
                .and_then(Param::text)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            rtc.map(|code| (code, rurl))
        }
        Some(_) => None,
        None => existing.and_then(|(_, l)| {
            l.map(|link| (link.resource_type_code.clone(), link.resource_url.clone()))
        }),
    };

    Ok(ReportFields {
        originality_score,
        originality_report_file_id,
        originality_report_url,
        workflow_state,
        error_message,
        tool_setting,
    })
}

fn infer_workflow_state(
    error_message: Option<&str>,
    originality_score: Option<f64>,
    current: Option<&str>,
) -> String {
    if error_message.is_some_and(|s| !s.is_empty()) {
        return "error".into();
    }
    if current == Some("error") {
        return "error".into();
    }
    if originality_score.is_some() {
        "scored".into()
    } else {
        "pending".into()
    }
}

fn validate_report_fields(f: &ReportFields) -> Option<Value> {
    if let Some(score) = f.originality_score {
        if !(0.0..=100.0).contains(&score) {
            return Some(json!({
                "errors": {
                    "originality_score": [{
                        "attribute": "originality_score",
                        "type": "score must be between 0 and 100",
                        "message": "score must be between 0 and 100"
                    }]
                }
            }));
        }
    }
    None
}

fn report_json(r: &OriginalityReportRow, link: Option<&LtiLinkRow>) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), json!(r.id));
    m.insert("originality_score".into(), r.originality_score.map_or(Value::Null, |v| json!(v)));
    m.insert(
        "originality_report_url".into(),
        r.originality_report_url.as_deref().map_or(Value::Null, |s| json!(s)),
    );
    m.insert(
        "originality_report_lti_url".into(),
        r.originality_report_lti_url.as_deref().map_or(Value::Null, |s| json!(s)),
    );
    m.insert("created_at".into(), json!(api::json::time(r.created_at.and_utc())));
    m.insert("updated_at".into(), json!(api::json::time(r.updated_at.and_utc())));
    m.insert("submission_id".into(), json!(r.submission_id));
    m.insert("workflow_state".into(), json!(r.workflow_state));
    m.insert("link_id".into(), r.link_id.as_deref().map_or(Value::Null, |s| json!(s)));
    m.insert(
        "error_message".into(),
        r.error_message.as_deref().map_or(Value::Null, |s| json!(s)),
    );
    m.insert(
        "submission_time".into(),
        r.submission_time
            .map_or(Value::Null, |t| json!(api::json::time(t.and_utc()))),
    );
    m.insert("root_account_id".into(), json!(r.root_account_id));
    m.insert("file_id".into(), r.attachment_id.map_or(Value::Null, |id| json!(id)));
    m.insert(
        "originality_report_file_id".into(),
        r.originality_report_attachment_id.map_or(Value::Null, |id| json!(id)),
    );
    if let Some(l) = link {
        m.insert(
            "tool_setting".into(),
            json!({
                "resource_url": l.resource_url,
                "resource_type_code": l.resource_type_code,
            }),
        );
    }
    Value::Object(m)
}
