//! `Lti::IMS::ScoresController#create` (LTI Advantage AGS scores): the
//! Advantage and `GradebookServices` checks, the controller's validations in
//! `before_action` order, then the submission, the grade, the result row
//! and the asset access, as Rails writes them.

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::lti_ags::{self as rows, ResultAttrs};
use canvas_db::submissions_grading as sg;
use chrono::{DateTime, Duration, NaiveDateTime, Utc};
use serde_json::{Map, Value, json};

use super::advantage::{self, all_of, not_found, render_error};
use super::ags_line_items::{cache_headers, default_host, json_with};
use super::ims_services::{ServiceCall, serve_lti_service};
use crate::AppState;
use crate::api::{Fallback, Param};

const SCORE: &str = "https://purl.imsglobal.org/spec/lti-ags/scope/score";
const MIME_TYPE: &str = "application/vnd.ims.lis.v1.score+json; charset=utf-8";
const AGS_EXT_SUBMISSION: &str = "https://canvas.instructure.com/lti/submission";
const ACCEPT_GIVEN_SCORE_TYPES: &[&str] = &["FullyGraded", "PendingManual"];
const NEEDS_GRADING: &[&str] = &["Submitted", "Completed"];
const ACTIVITY_PROGRESS_TYPES: &[&str] = &["Initialized", "Started", "InProgress", "Submitted", "Completed"];
const GRADING_PROGRESS_TYPES: &[&str] = &["FullyGraded", "Pending", "PendingManual", "Failed", "NotReady"];
const SCORE_SUBMISSION_TYPES: &[&str] = &["none", "basic_lti_launch", "online_text_entry", "online_url", "external_tool", "online_upload"];
/// `EXTENSION_PARAMS`' scalar keys, in permit order.
const EXTENSION_KEYS: &[&str] =
    &["new_submission", "preserve_score", "submission_type", "prioritize_non_tool_grade", "submission_data", "submitted_at"];

pub async fn create(State(app): State<AppState>, Path((course_id, li)): Path<(String, String)>, req: Request) -> Response {
    let host = default_host(&app, &req);
    cache_headers(serve_lti_service(app, req, move |call| async move { create_action(&call, &course_id, &li, &host).await }).await)
}

/// `ActionController::ParameterMissing` as the API renders it.
fn parameter_missing(k: &str) -> Response {
    let mut res = axum::response::IntoResponse::into_response((
        StatusCode::BAD_REQUEST,
        json!({ "errors": [{ "message": format!("{k} is missing") }] }).to_string(),
    ));
    res.headers_mut().insert(axum::http::header::CONTENT_TYPE, axum::http::HeaderValue::from_static("application/json; charset=utf-8"));
    res
}

fn bad(status: StatusCode, message: &str) -> Response {
    let kind = match status {
        StatusCode::BAD_REQUEST => "bad_request",
        _ => "unprocessable_entity",
    };
    render_error(status, kind, message)
}


/// `x.to_f` on a String or a Numeric param.
fn to_f(p: &Param) -> f64 {
    let s = p.text().unwrap_or("").trim_start();
    let mut end = 0;
    let b = s.as_bytes();
    if end < b.len() && (b[end] == b'-' || b[end] == b'+') {
        end += 1;
    }
    while end < b.len() && (b[end].is_ascii_digit() || b[end] == b'.' || b[end] == b'e' || b[end] == b'E' || b[end] == b'_') {
        end += 1;
    }
    let mut cut = &s[..end];
    while !cut.is_empty() && cut.parse::<f64>().is_err() {
        cut = &cut[..cut.len() - 1];
    }
    cut.replace('_', "").parse().unwrap_or(0.0)
}

/// `parse_timestamp`: `Time.zone.iso8601`; a string only `Time.zone.parse`
/// reads isn't modeled.
fn parse_timestamp(raw: Option<&str>) -> Result<Option<NaiveDateTime>, Fallback> {
    let Some(t) = raw.filter(|t| !t.trim().is_empty()) else {
        return Ok(None);
    };
    match DateTime::parse_from_rfc3339(t) {
        Ok(d) => Ok(Some(d.with_timezone(&Utc).naive_utc())),
        Err(_) => Err(Fallback("AGS scores non-ISO 8601 timestamp")),
    }
}

/// `ActiveRecord::Type::Boolean.new.cast`
fn ar_bool(p: Option<&Param>) -> Option<bool> {
    match p? {
        Param::Null => None,
        Param::Bool(b) => Some(*b),
        Param::Str(s) if s.is_empty() => None,
        p => Some(!matches!(p.text(), Some("0" | "f" | "F" | "false" | "FALSE" | "off" | "OFF"))),
    }
}

/// The extension hash `scores_params` keeps (`EXTENSION_PARAMS`), as JSON.
fn extension(call: &ServiceCall) -> Result<Option<Map<String, Value>>, Fallback> {
    let Some(p) = call.params.value(AGS_EXT_SUBMISSION) else {
        return Ok(None);
    };
    let Param::Hash(h) = p else {
        return Err(Fallback("AGS scores non-hash submission extension"));
    };
    if h.contains_key("content_items") {
        return Err(Fallback("AGS scores content items"));
    }
    let mut out = Map::new();
    for (k, v) in h {
        if !EXTENSION_KEYS.contains(&k.as_str()) {
            continue;
        }
        let j = match v {
            Param::Str(s) => json!(s),
            Param::Num(n) => serde_json::from_str(n).map_err(|_| Fallback("AGS scores extension number"))?,
            Param::Bool(b) => json!(b),
            Param::Null => Value::Null,
            // `permit` drops a non-scalar
            _ => continue,
        };
        out.insert(k.clone(), j);
    }
    Ok(Some(out))
}

fn ext_text<'a>(ext: Option<&'a Map<String, Value>>, k: &str) -> Option<&'a Value> {
    ext.and_then(|e| e.get(k)).filter(|v| !v.is_null())
}

/// `GradebookServices#user`: `params.fetch(:userId, params[:user_id])` as an
/// active user's `lti_id` or a user id, else a past lti id in the course.
pub(super) async fn gradebook_user(call: &ServiceCall, course_id: i64) -> Result<Option<i64>, Fallback> {
    let user_param = call.params.value("userId").or_else(|| call.params.value("user_id"));
    let raw_user = match user_param {
        None | Some(Param::Null) => None,
        Some(Param::Str(s)) => Some(s.clone()),
        // a JSON integer: `where(lti_id:)` casts it to its string, and
        // `user_id`'s `[id.to_i, id.to_i.to_s].include?(id)` keeps it
        Some(Param::Num(n)) if n.strip_prefix('-').unwrap_or(n).bytes().all(|b| b.is_ascii_digit()) && !n.is_empty() => Some(n.clone()),
        Some(_) => return Err(Fallback("AGS non-string userId")),
    };
    let numeric_id = raw_user.as_deref().and_then(|s| s.parse::<i64>().ok().filter(|i| i.to_string() == s));
    Ok(match rows::find_user(&call.pool, raw_user.as_deref(), numeric_id).await? {
        Some(u) => Some(u),
        None => match raw_user.as_deref() {
            Some(lti) => rows::past_lti_id_user(&call.pool, course_id, lti).await?,
            None => None,
        },
    })
}

/// `user_enrollment_active?`: an active-or-pending-by-date student enrollment.
pub(super) async fn passback_enrollment(call: &ServiceCall, course_id: i64, user: i64) -> Result<bool, Fallback> {
    let states = ["active", "invited", "pending_invited", "pending_active"];
    Ok(rows::student_enrollment_in_states(&call.pool, course_id, user, false, &states, true).await?)
}

pub(super) fn concluded_for_student() -> Response {
    bad(
        StatusCode::UNPROCESSABLE_ENTITY,
        "This course has concluded for this student. AGS requests will no longer be accepted for this course.",
    )
}

async fn create_action(call: &ServiceCall, raw_course_id: &str, raw_li: &str, host: &str) -> Result<Response, Fallback> {
    let pool = &call.pool;
    let adv = match advantage::authorize(call, raw_course_id, all_of(&[SCORE])).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let course_id = adv.course.id;
    let now = call.clock.now().naive_utc();

    let user = gradebook_user(call, course_id).await?;
    // `verify_course_not_concluded_for_user`
    if let Some(res) = super::ags_line_items::concluded_any(call, course_id).await? {
        match user {
            None => return Ok(res),
            Some(u) if !passback_enrollment(call, course_id, u).await? => return Ok(concluded_for_student()),
            Some(_) => {}
        }
    }
    // `verify_line_item_in_context`
    // `Lti::LineItem.active.where(id:).take!`
    let Some(li) = super::ags_line_items::line_item(call, raw_li).await? else {
        return Ok(not_found());
    };
    if li.assignment_context_id != crate::api::paginate::ruby_to_i(raw_course_id) {
        return Ok(not_found());
    }
    if let Some(rl) = call.params.get("resourceLinkId").filter(|s| !s.trim().is_empty()) {
        if li.lti_resource_link_id.is_none() {
            return Err(Fallback("AGS resourceLinkId on a line item without a link (nil error)"));
        }
        if li.resource_link_uuid.as_deref() != Some(rl) {
            return Ok(render_error(
                StatusCode::PRECONDITION_FAILED,
                "precondition_failed",
                "The specified LTI link ID is not associated with the line item.",
            ));
        }
    }
    // `verify_user_in_context`
    let states = ["active", "invited", "completed", "pending_invited", "pending_active"];
    let user = match user {
        Some(u) if rows::student_enrollment_in_states(pool, course_id, u, true, &states, false).await? => u,
        _ => return Ok(bad(StatusCode::UNPROCESSABLE_ENTITY, "User not found in course or is not a student")),
    };
    // `verify_required_params` (`userId` is present: the user was found by it)
    if matches!(call.params.value("userId"), None | Some(Param::Null)) || call.params.value("userId").and_then(Param::text) == Some("") {
        return Ok(parameter_missing("userId"));
    }
    for k in ["activityProgress", "gradingProgress", "timestamp"] {
        let blank = match call.params.value(k) {
            None | Some(Param::Null) => true,
            Some(Param::Str(s)) => s.is_empty(),
            Some(Param::List(l)) => l.is_empty(),
            Some(Param::Hash(h)) => h.is_empty(),
            _ => false,
        };
        if blank {
            return Ok(parameter_missing(k));
        }
    }
    let asg = rows::score_assignment(pool, li.assignment_id).await?.ok_or(Fallback("AGS scores assignment row"))?;
    // `verify_assignment_published`
    if !matches!(asg.workflow_state.as_str(), "published" | "duplicating" | "failed_to_duplicate" | "importing" | "fail_to_import" | "migrating" | "failed_to_migrate") {
        return Ok(bad(StatusCode::UNPROCESSABLE_ENTITY, "This assignment is still unpublished"));
    }
    if asg.workflow_state != "published" {
        return Err(Fallback("AGS scores assignment in a transitional state"));
    }
    // `verify_valid_timestamp`
    let ts_param = call.params.value("timestamp");
    let ts_raw = match ts_param {
        Some(Param::Str(s)) => s.clone(),
        _ => return Err(Fallback("AGS scores non-string timestamp")),
    };
    let Some(timestamp) = parse_timestamp(Some(&ts_raw))? else {
        return Ok(bad(StatusCode::BAD_REQUEST, &format!("Provided timestamp of {ts_raw} not a valid timestamp")));
    };
    let all_results = rows::results_for_user(pool, li.id, user).await?;
    let result = all_results.iter().find(|r| r.workflow_state == "active").cloned();
    if result.is_none() && !all_results.is_empty() {
        return Err(Fallback("AGS scores deleted result for the user (unique index)"));
    }
    if let Some(r) = &result
        && r.updated_at > timestamp
    {
        // `result.updated_at` interpolated: `TimeWithZone#iso8601(3)` in `Time.zone`
        let zone = super::ags_line_items::service_zone(call, adv.course.root_account_id).await?;
        let iso = crate::page::env_helpers::iso8601_in(&zone, r.updated_at);
        let shown_at = format!("{}{}{}", &iso[..19], r.updated_at.format("%.3f"), &iso[19..]);
        return Ok(bad(
            StatusCode::BAD_REQUEST,
            &format!("Provided timestamp of {ts_raw} before last updated timestamp of {shown_at}"),
        ));
    }
    let grading_progress = call.params.value("gradingProgress");
    let score_given = call.params.value("scoreGiven").filter(|p| !matches!(p, Param::Null));
    let reset_score = !grading_progress.and_then(Param::text).is_some_and(|g| ACCEPT_GIVEN_SCORE_TYPES.contains(&g)) || score_given.is_none();
    // `verify_valid_score_maximum`
    let score_max = call.params.value("scoreMaximum");
    if !reset_score {
        match score_max {
            None => return Ok(bad(StatusCode::UNPROCESSABLE_ENTITY, "ScoreMaximum not supplied when ScoreGiven present.")),
            Some(p) if to_f(p) >= 0.0 => {
                if to_f(p) == 0.0 && li.score_maximum != 0.0 {
                    return Ok(bad(StatusCode::UNPROCESSABLE_ENTITY, "cannot be zero if line item's maximum is not zero"));
                }
            }
            Some(_) => return Ok(bad(StatusCode::UNPROCESSABLE_ENTITY, "ScoreMaximum must be greater than or equal to 0")),
        }
        // `verify_valid_score_given`
        if score_given.is_some_and(|p| to_f(p) < 0.0) {
            return Ok(bad(StatusCode::UNPROCESSABLE_ENTITY, "ScoreGiven must be greater than or equal to 0"));
        }
    }
    let ext = extension(call)?;
    // `verify_valid_submitted_at`
    let submitted_raw = match call.params.value("submission[submittedAt]") {
        Some(Param::Str(s)) if !s.is_empty() => Some(s.clone()),
        Some(Param::Str(_)) | Some(Param::Null) | None => match ext_text(ext.as_ref(), "submitted_at") {
            Some(Value::String(s)) => Some(s.clone()),
            None => None,
            Some(_) => return Err(Fallback("AGS scores non-string submitted_at")),
        },
        Some(_) => return Err(Fallback("AGS scores non-string submittedAt")),
    };
    let submitted_at = parse_timestamp(submitted_raw.as_deref())?;
    if let (Some(raw), None) = (&submitted_raw, submitted_at) {
        if !raw.trim().is_empty() {
            return Ok(bad(StatusCode::BAD_REQUEST, &format!("Provided submitted_at timestamp of {raw} not a valid timestamp")));
        }
    }
    if let (Some(raw), Some(at)) = (&submitted_raw, submitted_at)
        && at > now + Duration::minutes(1)
    {
        return Ok(bad(StatusCode::BAD_REQUEST, &format!("Provided submitted_at timestamp of {raw} in the future")));
    }
    // `submission_type`; `verify_valid_content_item_submission_type`
    let submission_type = match ext_text(ext.as_ref(), "submission_type") {
        None => "external_tool".to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => return Err(Fallback("AGS scores non-string submission_type")),
    };
    if submission_type == "online_upload" {
        return Ok(bad(StatusCode::UNPROCESSABLE_ENTITY, "Content items must be provided with submission type 'online_upload'"));
    }
    let new_flag = ar_bool(ext.as_ref().and_then(|_| call.params.value(&format!("{AGS_EXT_SUBMISSION}[new_submission]"))));
    let new_submission = new_flag != Some(false) && submission_type != "none";
    let is_assignment_li = rows::first_line_item_id(pool, li.assignment_id).await? == Some(li.id);
    // `verify_attempts_for_online_upload`: `find_or_create_submission`
    let existing_sub = rows::submission_for(pool, asg.id, user).await?;
    if new_submission {
        if existing_sub.is_none() {
            return Err(Fallback("AGS scores creates the submission"));
        }
        if asg.allowed_attempts.is_some_and(|a| a > 0) {
            return Err(Fallback("AGS scores allowed attempts"));
        }
    }
    let ext_flag = |k: &str| ar_bool(ext.as_ref().and_then(|_| call.params.value(&format!("{AGS_EXT_SUBMISSION}[{k}]"))));
    let preserve = ext_flag("preserve_score") == Some(true);
    let prioritize = ext_flag("prioritize_non_tool_grade") == Some(true);
    let comment = match call.params.value("comment") {
        None | Some(Param::Null) => None,
        Some(Param::Str(s)) => Some(s.clone()),
        Some(_) => return Err(Fallback("AGS scores non-string comment")),
    };
    let activity = call.params.value("activityProgress").and_then(Param::text).map(str::to_string);
    let grading = grading_progress.and_then(Param::text).map(str::to_string);
    // `Lti::Result` validations
    if activity.as_deref().is_some_and(|a| !ACTIVITY_PROGRESS_TYPES.contains(&a))
        || grading.as_deref().is_some_and(|g| !GRADING_PROGRESS_TYPES.contains(&g))
    {
        return Err(Fallback("AGS scores invalid progress (RecordInvalid)"));
    }
    let num = |p: Option<&Param>| -> Result<Option<f64>, Fallback> {
        match p {
            None | Some(Param::Null) => Ok(None),
            Some(Param::Num(n)) => n.parse().map(Some).map_err(|_| Fallback("AGS scores number")),
            Some(Param::Str(s)) => s.trim().parse().map(Some).map_err(|_| Fallback("AGS scores non-numeric score (RecordInvalid)")),
            Some(_) => Err(Fallback("AGS scores score type")),
        }
    };
    let result_score = num(score_given)?;
    let result_maximum = num(score_max)?;
    if result_score.is_some() && result_maximum.is_none() {
        return Err(Fallback("AGS scores result_maximum missing (RecordInvalid)"));
    }
    if is_assignment_li && (preserve || reset_score) {
        return Err(Fallback("AGS scores reset or preserve the submission score"));
    }
    if is_assignment_li && prioritize && existing_sub.as_ref().is_some_and(|s| s.score.is_some()) {
        return Err(Fallback("AGS scores prioritize a non-tool grade"));
    }
    if comment.as_deref().is_some_and(|c| !c.trim().is_empty()) && is_assignment_li {
        return Err(Fallback("AGS scores submission comment"));
    }
    if let Some(endpoint) = crate::dynamic_settings::find(None)
        .tree("private")
        .get_failsafe(Some(pool), call.app.test_mode, "frontend_data_collection_endpoint")
        .await
        && !endpoint.is_empty()
    {
        return Err(Fallback("AGS grade progress metric endpoint (CanvasHttp.put)"));
    }
    let body_or_url = match submission_type.as_str() {
        "basic_lti_launch" | "online_url" | "online_text_entry" => match ext_text(ext.as_ref(), "submission_data") {
            Some(Value::String(s)) => Some(s.clone()),
            None => None,
            Some(_) => return Err(Fallback("AGS scores non-string submission_data")),
        },
        _ => None,
    };
    if submission_type == "online_text_entry" && body_or_url.as_deref().is_some_and(|b| b.contains('<') || b.contains('&')) {
        return Err(Fallback("AGS scores html submission body"));
    }
    if !SCORE_SUBMISSION_TYPES.contains(&submission_type.as_str()) && new_submission && NEEDS_GRADING.contains(&activity.as_deref().unwrap_or("")) {
        return Err(Fallback("AGS scores unlisted submission_type"));
    }
    let flags = canvas_flags::Env {
        pool,
        registry: &call.app.flags,
        site_admin_id: adv.site_admin,
        domain_root_account_id: call.domain_root_account_id.or(Some(adv.course.root_account_id)),
        local: call.app.test_mode,
    };
    let account = canvas_flags::Target::account(&flags, adv.course.account_id).await?;
    let checkpoints = flags.feature_enabled(&account, "discussion_checkpoints").await?;
    let ek = call.app.encryption_keys.current().clone();
    let post_manually = asg.post_manually.unwrap_or(false);
    // the auditor record's `request_id`: this request's context id
    let request_id = call.request_id.clone().unwrap_or_else(|| "MISSING".to_string());
    let grade_err = |e: sg::GradeError| match e {
        sg::GradeError::Fallback(why) => Fallback(why),
        sg::GradeError::Db(e) => Fallback::from(e),
        _ => Fallback("AGS scores grade error"),
    };

    // the module actions `submit_homework` and `grade_student` run inline
    let module_env = crate::routes::modules::module_action::ActionEnv {
        app: &call.app,
        clock: &call.clock,
        domain_root_account_id: call.domain_root_account_id.unwrap_or(adv.course.root_account_id),
    };
    // `submit_homework` if `new_submission? && trigger_submission?`
    let mut submitted = false;
    if is_assignment_li && new_submission && NEEDS_GRADING.contains(&activity.as_deref().unwrap_or("")) {
        let listed = SCORE_SUBMISSION_TYPES.contains(&submission_type.as_str());
        let opts = sg::SubmitHomeworkOpts {
            submission_type: listed.then_some(submission_type.as_str()),
            body: (submission_type == "online_text_entry").then_some(body_or_url.as_deref()).flatten(),
            url: matches!(submission_type.as_str(), "basic_lti_launch" | "online_url").then_some(body_or_url.as_deref()).flatten(),
            attachment_ids: None,
            media_comment_id: None,
            media_comment_type: None,
            submitted_at,
            comment: None,
            group_comment: false,
            eula_agreement_timestamp: None,
            resource_link_lookup_uuid: None,
            annotatable_attachment_id: None,
            effective_due_date: existing_sub.as_ref().and_then(|s| s.cached_due_date),
            post_manually,
            discussion_checkpoints_enabled: checkpoints,
            encryption_key: &ek,
            request_id: &request_id,
        };
        // a human grade a late policy could change would update the result
        if existing_sub.as_ref().is_some_and(|s| s.score.is_some() && !s.grader_id.is_some_and(|g| g < 0)) {
            return Err(Fallback("AGS scores submit over a human grade"));
        }
        crate::routes::modules::module_action::with_module_actions_env(module_env, sg::submit_homework(pool, asg.id, user, &opts, now))
            .await?
            .map_err(grade_err)?;
        submitted = true;
    }
    // `update_or_create_result`: `score_submission`
    let submission_id = if is_assignment_li {
        let (grade, score) = if asg.grading_type.as_deref() == Some("pass_fail") {
            (Some(if result_score.unwrap_or(0.0) > 0.0 { "pass" } else { "fail" }), None)
        } else {
            let res_max = result_maximum.unwrap_or(0.0);
            let scale = if res_max.is_nan() || res_max.abs() < f64::EPSILON { 1.0 } else { li.score_maximum / res_max };
            (None, Some(result_score.unwrap_or(0.0) * scale))
        };
        let opts = sg::GradeStudentOpts {
            grader_id: -adv.tool.id,
            grade,
            score,
            excuse: None,
            prefer_points_over_scheme: false,
            sub_assignment_tag: None,
            submission_type: None,
            url: None,
            body: None,
            post_manually,
            discussion_checkpoints_enabled: checkpoints,
            grader_is_account_admin: false,
            request_id: &request_id,
        };
        // `rescue Assignment::GradeError => e`: 422 with its message
        let graded = crate::routes::modules::module_action::with_module_actions_env(module_env, sg::grade_student(pool, asg.id, user, &opts, now));
        let ids = match graded.await? {
            Ok(ids) => ids,
            Err(sg::GradeError::BadRequest(m) | sg::GradeError::Forbidden(m)) => return Ok(bad(StatusCode::UNPROCESSABLE_ENTITY, &m)),
            Err(e) => return Err(if submitted { Fallback::after_write(grade_err(e)) } else { grade_err(e) }),
        };
        Some(*ids.first().ok_or_else(|| Fallback::after_write(Fallback("AGS scores graded no submission")))?)
    } else {
        None
    };
    let mut ext_json = Map::new();
    if let Some(e) = &ext {
        ext_json.insert(AGS_EXT_SUBMISSION.into(), Value::Object(e.clone()));
    }
    let ext_text = Value::Object(ext_json).to_string();
    let attrs = ResultAttrs {
        activity_progress: activity.as_deref(),
        grading_progress: grading.as_deref(),
        comment: comment.as_deref(),
        extensions: &ext_text,
        result_score,
        result_maximum,
    };
    let result_id = match &result {
        None => {
            let sub_root = match submission_id {
                Some(_) => existing_sub.as_ref().and_then(|s| s.root_account_id),
                None => None,
            };
            let root = sub_root.unwrap_or(adv.course.root_account_id);
            rows::insert_result(pool, li.id, user, submission_id, root, &attrs, timestamp).await?
        }
        Some(r) => {
            rows::update_result(pool, r.id, &attrs, call.params.value("comment").is_none(), timestamp).await?;
            r.id
        }
    };
    // `log_asset_access(assignment, "assignments", assignment_group, "participate")`
    canvas_db::calendar_web_rows::log_asset_access_participate(
        pool,
        user,
        "Course",
        course_id,
        adv.course.root_account_id,
        &format!("assignment_{}", asg.id),
        "assignments",
        &asg.assignment_group_id.map(|g| format!("assignment_group_{g}")).unwrap_or_default(),
        None,
        asg.title.as_deref(),
        now,
    )
    .await?;
    let body = json!({
        AGS_EXT_SUBMISSION: { "content_items": [] },
        "resultUrl": format!("http://{host}/api/lti/courses/{course_id}/line_items/{}/results/{result_id}", li.id),
    });
    Ok(json_with(StatusCode::OK, &body, MIME_TYPE))
}
