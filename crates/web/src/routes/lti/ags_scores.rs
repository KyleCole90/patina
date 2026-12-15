//! `Lti::IMS::ScoresController#create` (LTI Advantage AGS scores): the
//! Advantage and `GradebookServices` checks, the controller's validations in
//! `before_action` order, then the submission, the grade, the result row
//! and the asset access, as Rails writes them.

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::lti_ags::{self as rows, ResultAttrs};
use canvas_db::submissions_grading as sg;
use chrono::{Datelike, Duration, NaiveDateTime};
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
const CONTENT_ITEM_KEYS: &[&str] = &["type", "url", "title", "media_type"];

#[derive(Clone, Debug)]
struct FileContentItem {
    item_type: String,
    url: Option<String>,
    title: Option<String>,
    media_type: Option<String>,
}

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

/// PostgreSQL can store years beyond chrono's upper bound. Keep the
/// actual year separately and use an equivalent Gregorian cycle for
/// time zone conversion, leap days and offsets across New Year.
#[derive(Clone, Copy)]
struct ScoreTime {
    year: i64,
    at: NaiveDateTime,
}

impl ScoreTime {
    fn from_date(at: NaiveDateTime) -> Self {
        Self { year: at.year().into(), at }
    }

    fn sql(self) -> String {
        let (year, era) = if self.year > 0 { (i128::from(self.year), "") } else { (1 - i128::from(self.year), " BC") };
        let fmt = if self.at.and_utc().timestamp_subsec_micros() == 0 {
            "%m-%d %H:%M:%S"
        } else {
            "%m-%d %H:%M:%S%.6f"
        };
        format!("{year:04}-{}{era}", self.at.format(fmt))
    }
}

/// `parse_timestamp`: `Time.zone.iso8601` (its `ArgumentError` rescued),
/// then `Time.zone.parse` unless `enforce_iso8601_for_lti_scores` isn't
/// "false"; `Time.zone.parse`'s own `ArgumentError` isn't rescued.
fn parse_timestamp(
    raw: Option<&str>,
    zone: &crate::routes::calendar::tz::CalTz,
    now: NaiveDateTime,
    enforce_iso8601: bool,
) -> Result<Option<ScoreTime>, Fallback> {
    let Some(t) = raw.filter(|t| !t.trim().is_empty()) else { return Ok(None) };
    if let Some(at) = crate::time_parse::zone_iso8601(zone, t) {
        return Ok(Some(ScoreTime::from_date(at)));
    }
    if enforce_iso8601 {
        return Ok(None);
    }
    match crate::time_parse::zone_parse(zone, t, now) {
        Ok(at) => Ok(at.map(ScoreTime::from_date)),
        Err(crate::time_parse::Invalid::Raised(m)) => Err(Fallback::raised("ArgumentError", m)),
        Err(crate::time_parse::Invalid::Unmodeled) => {
            let mut parts = crate::time_parse::date_parse(t)?;
            let Some(year) = parts.year else { return Ok(None) };
            let equivalent = 2000 + year.rem_euclid(400);
            parts.year = Some(equivalent);
            let at = crate::time_parse::parts_to_time(zone, &parts, now)?;
            Ok(Some(ScoreTime { year: year.saturating_add(i64::from(at.year()) - equivalent), at }))
        }
    }
}

/// `params.dig(outer, inner)`: `Hash#dig` raises `TypeError` on a value
/// that has no `dig`, and `Array#dig` on a symbol.
fn dig<'a>(call: &'a ServiceCall, outer: &str, inner: &str) -> Result<Option<&'a Param>, Fallback> {
    let class = match call.params.value(outer) {
        None | Some(Param::Null) => return Ok(None),
        Some(h @ Param::Hash(_)) => return Ok(h.get(inner)),
        Some(Param::List(_)) => {
            return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()));
        }
        Some(Param::Str(_)) => "String",
        Some(Param::Num(n)) if n.contains(['.', 'e', 'E']) => "Float",
        Some(Param::Num(_)) => "Integer",
        Some(Param::Bool(true)) => "TrueClass",
        Some(Param::Bool(false)) => "FalseClass",
    };
    Err(Fallback::raised("TypeError", format!("{class} does not have #dig method")))
}

/// `Time.zone.iso8601(value)` on a present param that isn't a string.
pub(super) fn iso8601_type_error(p: &Param) -> Fallback {
    let class = match p {
        Param::Num(n) if n.contains(['.', 'e', 'E']) => "Float",
        Param::Num(_) => "Integer",
        Param::Bool(true) => "true",
        Param::Bool(false) => "false",
        Param::List(_) => "Array",
        Param::Hash(_) => "ActionController::Parameters",
        Param::Null => "nil",
        Param::Str(_) => "String",
    };
    Fallback::raised("TypeError", format!("no implicit conversion of {class} into String"))
}

/// The extension hash `scores_params` keeps (`EXTENSION_PARAMS`), as JSON,
/// plus any `type: "file"` content items for preflighting.
fn extension(call: &ServiceCall) -> Result<(Option<Map<String, Value>>, Vec<FileContentItem>), Fallback> {
    let Some(p) = call.params.value(AGS_EXT_SUBMISSION) else {
        return Ok((None, Vec::new()));
    };
    let h = match p {
        Param::Hash(h) => h,
        // `permit` keeps an array of hashes, which `dig` then raises on
        Param::List(_) => return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into())),
        // and drops a scalar
        _ => return Ok((None, Vec::new())),
    };
    let mut out = Map::new();
    let mut file_items = Vec::new();
    for (k, v) in h {
        if k == "content_items" {
            let Param::List(items) = v else {
                continue;
            };
            let mut permitted_items = Vec::with_capacity(items.len());
            for item in items {
                let Param::Hash(ih) = item else { continue };
                let mut obj = Map::new();
                for ck in CONTENT_ITEM_KEYS {
                    if let Some(cv) = ih.get(*ck) {
                        if !matches!(cv, Param::List(_) | Param::Hash(_)) {
                            obj.insert((*ck).to_string(), cv.to_json());
                        }
                    }
                }
                if obj.get("type").and_then(Value::as_str) == Some("file") {
                    file_items.push(FileContentItem {
                        item_type: "file".to_string(),
                        url: obj.get("url").and_then(Value::as_str).map(str::to_string),
                        title: obj.get("title").and_then(Value::as_str).map(str::to_string),
                        media_type: obj.get("media_type").and_then(Value::as_str).map(str::to_string),
                    });
                }
                permitted_items.push(Value::Object(obj));
            }
            out.insert("content_items".to_string(), Value::Array(permitted_items));
            continue;
        }
        if !EXTENSION_KEYS.contains(&k.as_str()) {
            continue;
        }
        if !matches!(v, Param::List(_) | Param::Hash(_)) {
            out.insert(k.clone(), v.to_json());
        }
    }
    Ok((Some(out), file_items))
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
        Some(p @ (Param::Str(_) | Param::Num(_))) => Some(p.ruby_to_s()),
        Some(p) => return Err(Fallback::no_method_on("to_i", p)),
    };
    // `[id.to_i, id.to_i.to_s].include?(id)` accepts integral JSON floats.
    let numeric_id = match user_param {
        Some(Param::Num(n)) if n.contains(['.', 'e', 'E']) => n.parse::<f64>().ok()
            .filter(|f| f.fract() == 0.0 && *f >= i64::MIN as f64 && *f < -(i64::MIN as f64))
            .map(|f| f as i64),
        _ => raw_user.as_deref().and_then(|s| s.parse::<i64>().ok().filter(|i| i.to_string() == s)),
    };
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
    if let Some(res) = super::ags_line_items::verify_link(call, &li)? {
        return Ok(res);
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
        // `params.require`: `blank?` but `false` passes
        let blank = call.params.value(k).is_none_or(Param::blank);
        if blank {
            return Ok(parameter_missing(k));
        }
    }
    let asg = rows::score_assignment(pool, li.assignment_id).await?.ok_or(Fallback::NOT_FOUND)?;
    // `verify_assignment_published`
    if asg.workflow_state != "published" {
        return Ok(bad(StatusCode::UNPROCESSABLE_ENTITY, "This assignment is still unpublished"));
    }
    // `verify_valid_timestamp`
    let zone = super::ags_line_items::service_zone(call, adv.course.root_account_id).await?;
    // `Setting.get("enforce_iso8601_for_lti_scores", "false") == "false"`
    let enforce_iso8601 = canvas_db::settings::get(pool, "enforce_iso8601_for_lti_scores")
        .await?
        .is_some_and(|v| v != "false");
    let ts_param = call.params.value("timestamp");
    let ts_raw = match ts_param {
        Some(Param::Str(s)) => s.clone(),
        // `parse_timestamp`: `false.present?` is false, so no timestamp
        Some(Param::Bool(false)) => {
            return Ok(bad(StatusCode::BAD_REQUEST, "Provided timestamp of false not a valid timestamp"));
        }
        Some(p) => return Err(iso8601_type_error(p)),
        None => unreachable!("timestamp was required above"),
    };
    let Some(timestamp) = parse_timestamp(Some(&ts_raw), &zone, now, enforce_iso8601)? else {
        return Ok(bad(StatusCode::BAD_REQUEST, &format!("Provided timestamp of {ts_raw} not a valid timestamp")));
    };
    let all_results = rows::results_for_user(pool, li.id, user).await?;
    let result = all_results.iter().find(|r| r.workflow_state == "active").cloned();
    if let Some(r) = &result
        && (i64::from(r.updated_year), r.updated_at.ordinal(), r.updated_at.time())
            > (timestamp.year, timestamp.at.ordinal(), timestamp.at.time())
    {
        // `result.updated_at` interpolated: `TimeWithZone#iso8601(3)` in `Time.zone`
        let iso = crate::page::env_helpers::iso8601_in(&zone, r.updated_at);
        let shown_at = format!("{:04}{}{}{}", r.updated_year, &iso[4..19], r.updated_at.format("%.3f"), &iso[19..]);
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
            Some(p @ (Param::Hash(_) | Param::List(_) | Param::Bool(_))) => return Err(Fallback::no_method_on("to_f", p)),
            Some(p) if to_f(p) >= 0.0 => {
                if to_f(p) == 0.0 && li.score_maximum != 0.0 {
                    return Ok(bad(StatusCode::UNPROCESSABLE_ENTITY, "cannot be zero if line item's maximum is not zero"));
                }
            }
            Some(_) => return Ok(bad(StatusCode::UNPROCESSABLE_ENTITY, "ScoreMaximum must be greater than or equal to 0")),
        }
        // `verify_valid_score_given`
        if let Some(p @ (Param::Hash(_) | Param::List(_) | Param::Bool(_))) = score_given {
            return Err(Fallback::no_method_on("to_f", p));
        }
        if score_given.is_some_and(|p| to_f(p) < 0.0) {
            return Ok(bad(StatusCode::UNPROCESSABLE_ENTITY, "ScoreGiven must be greater than or equal to 0"));
        }
    }
    let (ext, file_items) = extension(call)?;
    // `verify_valid_submitted_at`
    // `params.dig(:submission, :submittedAt) || params.dig(EXT, :submitted_at)`
    let submitted = match dig(call, "submission", "submittedAt")? {
        None | Some(Param::Null | Param::Bool(false)) => dig(call, AGS_EXT_SUBMISSION, "submitted_at")?,
        found => found,
    };
    let submitted_raw = match submitted {
        None | Some(Param::Null | Param::Bool(false)) => None,
        Some(Param::Str(s)) => Some(s.clone()),
        Some(p) => return Err(iso8601_type_error(p)),
    };
    let submitted_at = parse_timestamp(submitted_raw.as_deref(), &zone, now, enforce_iso8601)?;
    if let (Some(raw), None) = (&submitted_raw, submitted_at) {
        if !raw.trim().is_empty() {
            return Ok(bad(StatusCode::BAD_REQUEST, &format!("Provided submitted_at timestamp of {raw} not a valid timestamp")));
        }
    }
    if let (Some(raw), Some(at)) = (&submitted_raw, submitted_at)
        && (at.year > i64::from(now.year()) + 1 || (at.year == i64::from(at.at.year()) && at.at > now + Duration::minutes(1)))
    {
        return Ok(bad(StatusCode::BAD_REQUEST, &format!("Provided submitted_at timestamp of {raw} in the future")));
    }
    let submitted_time = submitted_at;
    let submitted_at = submitted_time.map(|t| t.at);
    // `submission_type`; `verify_valid_content_item_submission_type`
    let submission_type = if !file_items.is_empty() {
        "online_upload".to_string()
    } else {
        match ext_text(ext.as_ref(), "submission_type") {
            None | Some(Value::Bool(false)) => "external_tool".to_string(),
            Some(Value::String(s)) => s.clone(),
            // Unlisted values still count as new submissions. They do not
            // set submission_opts[:submission_type].
            Some(v) => v.to_string(),
        }
    };
    if file_items.is_empty() && submission_type == "online_upload" {
        return Ok(bad(StatusCode::UNPROCESSABLE_ENTITY, "Content items must be provided with submission type 'online_upload'"));
    }
    let new_flag = ext.as_ref().and_then(|_| call.params.value(&format!("{AGS_EXT_SUBMISSION}[new_submission]"))).and_then(Param::ar_bool);
    let new_submission = new_flag != Some(false) && submission_type != "none";
    let is_assignment_li = rows::first_line_item_id(pool, li.assignment_id).await? == Some(li.id);
    // `verify_attempts_for_online_upload`: `find_or_create_submission`
    let existing_sub = rows::submission_for(pool, asg.id, user).await?;
    if new_submission {
        if let Some(allowed) = asg.allowed_attempts.filter(|&a| a > 0) {
            let max_att = allowed + existing_sub.as_ref().and_then(|s| s.extra_attempts).unwrap_or(0);
            let used = existing_sub.as_ref().and_then(|s| s.attempt).unwrap_or(0);
            let same_submitted_at = existing_sub
                .as_ref()
                .and_then(|s| s.submitted_at)
                .is_some_and(|sa| Some(sa) == submitted_at);
            if max_att - used <= 0 && !same_submitted_at {
                return Ok(bad(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "The maximum number of allowed attempts has been reached for this submission",
                ));
            }
        }
    }
    let ext_flag = |k: &str| ext.as_ref().and_then(|_| call.params.value(&format!("{AGS_EXT_SUBMISSION}[{k}]"))).and_then(Param::ar_bool);
    let preserve = ext_flag("preserve_score") == Some(true);
    let prioritize = ext_flag("prioritize_non_tool_grade") == Some(true);
    let comment = call.params.value("comment").and_then(advantage::permitted_string).flatten();
    let activity = call.params.value("activityProgress").and_then(Param::text).map(str::to_string);
    let grading = grading_progress.and_then(Param::text).map(str::to_string);
    // `Lti::Result` validations (collected before any write; returned after `submit_homework` if `should_submit`)
    let mut result_errors: Vec<super::ags_writes::FieldError> = Vec::new();
    let parse_opt_num = |p: Option<&Param>| match p {
        None | Some(Param::Null) => (None, false),
        Some(Param::Str(s)) if s.trim().is_empty() => (None, false),
        Some(Param::Str(s) | Param::Num(s)) => match super::ags_writes::decimal(s) {
            Some(v) if v.is_finite() => (Some(v), false),
            _ => (None, true),
        },
        Some(_) => (None, true),
    };
    let (result_score, score_nan) = parse_opt_num(score_given);
    let (result_maximum, max_nan) = parse_opt_num(score_max);
    if (result_score.is_some() || score_nan) && result_maximum.is_none() && !max_nan {
        result_errors.push(("result_maximum", ("can't be blank", "blank")));
    }
    if score_nan {
        result_errors.push(("result_score", ("is not a number", "not_a_number")));
    }
    if max_nan {
        result_errors.push(("result_maximum", ("is not a number", "not_a_number")));
    }
    if activity.as_deref().is_some_and(|a| !ACTIVITY_PROGRESS_TYPES.contains(&a)) {
        result_errors.push(("activity_progress", ("is not included in the list", "inclusion")));
    }
    if grading.as_deref().is_some_and(|g| !GRADING_PROGRESS_TYPES.contains(&g)) {
        result_errors.push(("grading_progress", ("is not included in the list", "inclusion")));
    }
    let body_or_url = match submission_type.as_str() {
        "basic_lti_launch" | "online_url" | "online_text_entry" => match ext_text(ext.as_ref(), "submission_data") {
            Some(Value::String(s)) => Some(s.clone()),
            None => None,
            Some(Value::Bool(b)) => Some(if *b { "t" } else { "f" }.into()),
            Some(v) => Some(v.to_string()),
        },
        _ => None,
    };
    let body_or_url = if submission_type == "online_text_entry" {
        match body_or_url {
            Some(b) => Some(crate::user_content::sanitize(&b)?),
            None => None,
        }
    } else {
        body_or_url
    };
    if !file_items.is_empty() {
        // InstFS or non-local storage uses `InstFS.upload_preflight_json` + `CanvasHttp.post`.
        let _store = crate::file_store::LocalStore::from_env(call.app.test_mode)?;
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
    use super::grade_passback::grade_err;
    let should_submit = is_assignment_li && new_submission && NEEDS_GRADING.contains(&activity.as_deref().unwrap_or(""));
    if should_submit {
        sg::submit_homework_precheck(pool, asg.id, user, now).await.map_err(grade_err)?;
    }
    let notifier = super::Notifier::for_service(call, adv.course.root_account_id).await?;
    if should_submit {
        super::asset_processor_delivery_precheck(&notifier, asg.id).await?;
    }

    // the module actions `submit_homework` and `grade_student` run inline
    let module_env = crate::routes::modules::module_action::ActionEnv {
        app: &call.app,
        clock: &call.clock,
        domain_root_account_id: call.domain_root_account_id.unwrap_or(adv.course.root_account_id),
    };
    if let Some(t) = submitted_time.filter(|t| t.year != i64::from(t.at.year())) {
        rows::validate_score_time(pool, &t.sql()).await?;
    }
    let mut wrote = false;
    // Metrics are best effort. Keep all proxy-capable prechecks before
    // the outbound request, so Rails cannot report the same event again.
    if let Some(endpoint) = crate::dynamic_settings::find(None)
        .tree("private")
        .get_failsafe(Some(pool), call.app.test_mode, "frontend_data_collection_endpoint")
        .await
        .filter(|s| !s.is_empty())
        && let Some(root) = call.domain_root_account_id
        && let Ok(Some(account)) = canvas_db::lti_rows::find_account(pool, root).await
    {
        let metric = json!([{
            "id": super::crypto::random_uuid_v4(),
            "type": "ags_grade_progress",
            "account_id": root.to_string(),
            "account_name": account.name,
            "tool_domain": adv.tool.domain,
            "grading_progress": call.params.value("gradingProgress").map(Param::to_json),
        }]);
        wrote = true;
        if let Err(error) = crate::canvas_http::put_json(&endpoint, metric.to_string().as_bytes(), call.app.test_mode).await {
            tracing::warn!(?error, "Couldn't send LTI AGS grade progress metric");
        }
    }
    // `compute_preflights_and_attachments`
    let mut att_ids: Vec<i64> = Vec::with_capacity(file_items.len());
    let mut resp_content_items: Vec<Value> = Vec::with_capacity(file_items.len());
    if !file_items.is_empty() {
        let default_shard = canvas_db::default_shard_id(pool).await?;
        let shard_id = canvas_jobs::ruby::shard_id_from_default(default_shard);
        let folder_id = sg::get_or_create_submissions_folder(
            pool,
            "User",
            user,
            0,
            course_id,
            &adv.course.name,
            now,
        )
        .await
        .map_err(Fallback::after_write)?;
        wrote = true;
        let att_root_account_id = call.domain_root_account_id.unwrap_or(adv.course.root_account_id);
        let att_namespace = format!("account_{att_root_account_id}");
        for item in &file_items {
            if let Some(rc) = &call.request_context {
                rc.add_meta("as", 0);
            }
            let url_str = item.url.as_deref().unwrap_or("");
            let raw_name = item
                .title
                .clone()
                .filter(|s| !s.is_empty())
                .or_else(|| crate::file_store::infer_filename_from_url(url_str).filter(|s| !s.is_empty()));
            let content_type = infer_content_item_mime(item);
            let raw_filename = raw_name.as_deref().unwrap_or("File");
            let mut sanitized = crate::file_store::sanitize_filename(raw_filename);
            let display_name = crate::file_store::truncate_filename(raw_filename, 255);
            if !sanitized.contains('.')
                && let Some(ext) = crate::file_store::extension_for_mime(&content_type)
            {
                sanitized.push('.');
                sanitized.push_str(ext);
            }
            let uuid = crate::file_store::generate_uuid();
            let att = canvas_db::files_store::precreate_attachment(
                pool,
                &canvas_db::files_store::NewAttachment {
                    context_type: "User",
                    context_id: user,
                    root_account_id: att_root_account_id,
                    folder_id: Some(folder_id),
                    user_id: Some(user),
                    filename: &sanitized,
                    display_name: &display_name,
                    content_type: &content_type,
                    uuid: &uuid,
                    locked: false,
                    file_state: "deleted",
                    workflow_state: "unattached",
                    category: "uncategorized",
                    namespace: Some(att_namespace.as_str()),
                    size: None,
                    md5: None,
                    now,
                },
                raw_name.is_some(),
            )
            .await
            .map_err(Fallback::after_write)?;
            canvas_db::submission_callbacks::touch_user(pool, user, now).await.map_err(Fallback::after_write)?;
            if item.url.is_none() {
                // Local preflight creates the attachment first. Without a
                // URL the upload has no progress object for the serializer.
                let method = if item.title.is_some() { "[]" } else { "tr" };
                return Err(Fallback::after_write(crate::after_write::RubyError {
                    class: "NoMethodError", message: format!("undefined method '{method}' for nil"),
                }));
            }
            let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
            let prog = canvas_jobs::progress::create(
                &mut tx,
                "upload_via_url",
                "Assignment",
                asg.id,
                Some(user),
                now,
            )
            .await
            .map_err(Fallback::after_write)?;
            sg::set_progress_completion(&mut tx, prog.id, 0.0)
                .await
                .map_err(Fallback::after_write)?;
            tx.commit().await.map_err(Fallback::after_write)?;
            if let Some(sa) = submitted_at {
                rows::set_progress_created_at(pool, prog.id, sa, now)
                    .await
                    .map_err(Fallback::after_write)?;
            }
            let executor = canvas_jobs::ruby::RubyValue::Struct {
                class: "Services::SubmitHomeworkService::CloneUrlExecutor".into(),
                fields: vec![
                    (canvas_jobs::ruby::RubyValue::Str("url".into()), canvas_jobs::ruby::RubyValue::Str(url_str.to_string())),
                    (
                        canvas_jobs::ruby::RubyValue::Str("duplicate_handling".into()),
                        canvas_jobs::ruby::RubyValue::Str("overwrite".into()),
                    ),
                    (canvas_jobs::ruby::RubyValue::Str("check_quota".into()), canvas_jobs::ruby::RubyValue::Bool(false)),
                    (
                        canvas_jobs::ruby::RubyValue::Str("opts".into()),
                        canvas_jobs::ruby::RubyValue::Hash(vec![(
                            canvas_jobs::ruby::RubyValue::Symbol("progress".into()),
                            canvas_jobs::ruby::RubyValue::ActiveRecord {
                                class: "Progress".into(),
                                id: prog.id,
                            },
                        )]),
                    ),
                ],
            };
            let job = canvas_jobs::ruby::RubyJob::Struct {
                class: "Services::SubmitHomeworkService::CopyWorker".into(),
                fields: vec![
                    ("attachment_id".into(), canvas_jobs::ruby::RubyValue::Int(att.id)),
                    ("progress_id".into(), canvas_jobs::ruby::RubyValue::Int(prog.id)),
                    ("clone_url_executor".into(), executor),
                ],
                tag: None,
            };
            let strand = match crate::file_store::clone_url_strand_suffix(url_str) {
                Some(host_part) => canvas_jobs::queue::Strand::N("file_download".into(), Some(host_part)),
                None => canvas_jobs::queue::Strand::N("file_download".into(), None),
            };
            let job_opts = canvas_jobs::ruby::RubyOptions {
                priority: canvas_jobs::queue::priority::HIGH,
                strand,
                shard_id,
                ..canvas_jobs::ruby::RubyOptions::default()
            };
            let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
            canvas_jobs::ruby::enqueue(&mut conn, &job, &job_opts, now)
                .await
                .map_err(Fallback::after_write)?;
            att_ids.push(att.id);
            resp_content_items.push(json!({
                "type": item.item_type,
                "url": item.url,
                "title": item.title,
                "progress": format!("http://{host}/api/lti/courses/{course_id}/progress/{}", prog.id),
            }));
        }
    }
    // `submit_homework` if `new_submission? && trigger_submission?`
    if should_submit {
        let listed = SCORE_SUBMISSION_TYPES.contains(&submission_type.as_str());
        let opts = sg::SubmitHomeworkOpts {
            // An unrecognized type leaves the submission attribute alone.
            submission_type: listed.then_some(submission_type.as_str()),
            body: (submission_type == "online_text_entry").then_some(body_or_url.as_deref()).flatten(),
            url: matches!(submission_type.as_str(), "basic_lti_launch" | "online_url").then_some(body_or_url.as_deref()).flatten(),
            attachment_ids: (!att_ids.is_empty()).then_some(att_ids),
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
        let done = crate::routes::modules::module_action::with_module_actions_env(
            module_env,
            sg::submit_homework(pool, asg.id, user, &opts, now),
        )
        .await;
        let primary = match done {
            Ok(Ok(r)) => r.primary_sub_id,
            Ok(Err(e)) => return Err(if wrote { Fallback::after_write(grade_err(e)) } else { grade_err(e) }),
            Err(f) => return Err(if wrote { Fallback::after_write(f) } else { f }),
        };
        wrote = true;
        super::notify_asset_processors(&notifier, asg.id, primary).await.map_err(crate::routes::lti::after_notify)?;
    }
    // `update_or_create_result`: `Lti::Result` validation errors roll back before scoring/upsert
    // On a reset, the controller skips the numeric checks. Result's float
    // cast first runs after the submission has been saved. Rails retries
    // the cast while handling the failure.
    for value in [score_given, score_max].into_iter().flatten() {
        let receiver = match value {
            Param::List(_) => "Array",
            Param::Hash(_) => "ActionController::Parameters",
            _ => continue,
        };
        let msg = format!("undefined method 'to_f' for an instance of {receiver}");
        return Err(Fallback::after_write(crate::after_write::RubyError {
            class: "NoMethodError",
            message: format!("{msg} caused by {msg}"),
        }));
    }
    if !result_errors.is_empty() {
        return Ok(super::ags_writes::record_invalid(&result_errors));
    }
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
    let timestamp_sql = timestamp.sql();
    if timestamp.year != i64::from(timestamp.at.year()) {
        rows::validate_score_time(pool, &timestamp_sql).await.map_err(Fallback::after_write)?;
    }
    if result.is_none() && !all_results.is_empty() {
        // A soft-deleted result still owns the unique key. Rails rolls
        // back scoring and the insert together, keeping submit_homework.
        // Let PostgreSQL produce the actual constraint error before grading.
        let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
        let sub_id = existing_sub.as_ref().map(|s| s.id);
        let result = rows::insert_result(&mut *tx, li.id, user, sub_id, adv.course.root_account_id, &attrs, &timestamp_sql).await;
        tx.rollback().await.map_err(Fallback::after_write)?;
        result.map_err(Fallback::after_write)?;
    }
    let has_existing_score = existing_sub.as_ref().is_some_and(|s| s.score.is_some());
    let mut resave_leading: Option<&[&str]> = None;
    let mut already_sent_to_stream = false;
    let submission_id = if is_assignment_li {
        if preserve || reset_score || (prioritize && has_existing_score) {
            let clear_score = (preserve || reset_score) && !preserve;
            if clear_score {
                already_sent_to_stream = true;
            }
            resave_leading = Some(if clear_score {
                &["assignment_id", "score", "workflow_state", "grade"][..]
            } else {
                &["assignment_id", "workflow_state", "grade"][..]
            });
            let done = crate::routes::modules::module_action::with_module_actions_env(
                module_env,
                sg::ags_reset_or_save_submission(pool, asg.id, user, clear_score, post_manually, checkpoints, &request_id, now),
            )
            .await;
            let sid = match done {
                Ok(Ok(id)) => id,
                Ok(Err(e)) => return Err(if wrote { Fallback::after_write(grade_err(e)) } else { grade_err(e) }),
                Err(f) => return Err(if wrote { Fallback::after_write(f) } else { f }),
            };
            wrote = true;
            Some(sid)
        } else {
            resave_leading = Some(&["assignment_id", "user_id", "grade", "grader_id", "excused", "score"][..]);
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
            let ids = match graded.await {
                Ok(Ok(ids)) => ids,
                Ok(Err(sg::GradeError::BadRequest(m) | sg::GradeError::Forbidden(m))) => return Ok(bad(StatusCode::UNPROCESSABLE_ENTITY, &m)),
                Ok(Err(e)) => return Err(if wrote { Fallback::after_write(grade_err(e)) } else { grade_err(e) }),
                Err(f) => return Err(if wrote { Fallback::after_write(f) } else { f }),
            };
            wrote = true;
            already_sent_to_stream = true;
            Some(*ids.first().ok_or_else(|| Fallback::after_write(crate::after_write::RubyError {
                class: "NoMethodError", message: "undefined method 'save!' for nil".into(),
            }))?)
        }
    } else {
        None
    };
    // Submission#add_comment strips the string after strong parameters,
    // and the Result separately keeps the untrimmed value.
    if let Some(sid) = submission_id
        && let Some(Param::Str(raw)) = call.params.value("comment")
        && !raw.trim().is_empty()
    {
        let fields = if already_sent_to_stream {
            resave_leading.unwrap_or_default()
        } else {
            &["assignment_id", "updated_at"][..]
        };
        already_sent_to_stream = true;
        super::grade_passback::tool_comment(call, asg.id, sid, user, raw.trim_ascii(), Some(fields))
            .await.map_err(Fallback::after_write)?;
    }
    let result_id = match &result {
        None => {
            let sub_root = match submission_id {
                Some(_) => existing_sub.as_ref().and_then(|s| s.root_account_id),
                None => None,
            };
            let root = sub_root.unwrap_or(adv.course.root_account_id);
            rows::insert_result(pool, li.id, user, submission_id, root, &attrs, &timestamp_sql)
                .await
                .map_err(|e| if wrote { Fallback::after_write(e) } else { Fallback::from(e) })?
        }
        Some(r) => {
            rows::update_result(pool, r.id, &attrs, call.params.value("comment").is_none(), &timestamp_sql)
                .await
                .map_err(|e| if wrote { Fallback::after_write(e) } else { Fallback::from(e) })?;
            r.id
        }
    };
    if is_assignment_li {
        let done = crate::routes::modules::module_action::with_module_actions_env(
            module_env,
            sg::ags_resave_submission(pool, asg.id, user, post_manually, checkpoints, resave_leading, already_sent_to_stream, &request_id, now),
        )
        .await;
        match done {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(Fallback::after_write(grade_err(e))),
            Err(f) => return Err(Fallback::after_write(f)),
        }
    }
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
    .await
    .map_err(Fallback::after_write)?;
    let body = json!({
        AGS_EXT_SUBMISSION: { "content_items": resp_content_items },
        "resultUrl": format!("http://{host}/api/lti/courses/{course_id}/line_items/{}/results/{result_id}", li.id),
    });
    Ok(json_with(StatusCode::OK, &body, MIME_TYPE))
}

fn infer_content_item_mime(item: &FileContentItem) -> String {
    if let Some(ct) = item.media_type.as_deref().filter(|s| !s.is_empty() && *s != "unknown/unknown") {
        return ct.to_string();
    }
    if let Some(t) = item.title.as_deref() {
        let m = crate::file_store::mimetype(t);
        if m != "unknown/unknown" {
            return m.to_string();
        }
    }
    if let Some(u) = item.url.as_deref() {
        let candidate = u.split(['?', '#']).next().unwrap_or(u);
        let m = crate::file_store::mimetype(candidate);
        if m != "unknown/unknown" {
            return m.to_string();
        }
    }
    "unknown/unknown".to_string()
}
