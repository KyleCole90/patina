//! `Lti::IMS::ResultsController#index` and `#show` (LTI Advantage AGS
//! results): the Advantage checks, the `GradebookServices` ones, then
//! `ResultsSerializer`.

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_db::lti_ags::{self as rows, ResultRow};
use serde_json::{Map, Value, json};

use super::advantage::{self, all_of, not_found, render_error};
use super::ags_line_items::{cache_headers, default_host, json_with};
use super::ims_services::{ServiceCall, serve_lti_service};
use crate::AppState;
use crate::api::{Fallback, Page, paginate::ruby_to_i};

const RESULT_READ_ONLY: &str = "https://purl.imsglobal.org/spec/lti-ags/scope/result.readonly";
const MIME_TYPE: &str = "application/vnd.ims.lis.v2.resultcontainer+json; charset=utf-8";

pub async fn index(State(app): State<AppState>, Path((course_id, li)): Path<(String, String)>, req: Request) -> Response {
    let host = default_host(&app, &req);
    cache_headers(serve_lti_service(app, req, move |call| async move { action(&call, &course_id, &li, None, &host).await }).await)
}

pub async fn show(State(app): State<AppState>, Path((course_id, li, id)): Path<(String, String, String)>, req: Request) -> Response {
    let host = default_host(&app, &req);
    cache_headers(serve_lti_service(app, req, move |call| async move { action(&call, &course_id, &li, Some(&id), &host).await }).await)
}

/// `ResultsSerializer#as_json`
fn serialize(r: &ResultRow, li_url: &str) -> Result<Value, Fallback> {
    let mut h = Map::new();
    h.insert("id".into(), json!(format!("{li_url}/results/{}", r.id)));
    h.insert("scoreOf".into(), json!(li_url));
    h.insert("userId".into(), json!(r.user_lti_id));
    // `Lti::Result#result_score`: a human grader's score is rescaled to the result maximum
    let score = match (r.result_score, r.submission_grader_id, r.result_maximum, r.points_possible) {
        (Some(raw), Some(g), Some(max), Some(pp)) if g >= 0 && pp != 0.0 && max != 0.0 => Some(raw * max / pp),
        (Some(raw), Some(g), Some(max), None) if g >= 0 && max != 0.0 => Some(raw),
        (s, ..) => s,
    };
    h.insert("resultScore".into(), json!(score));
    h.insert("resultMaximum".into(), json!(r.result_maximum));
    h.insert("comment".into(), json!(r.comment));
    match r.extensions.as_deref().map(serde_json::from_str::<Value>) {
        None | Some(Ok(Value::Null)) => {}
        Some(Ok(Value::Object(ext))) => {
            for (k, v) in ext {
                h.insert(k, v);
            }
        }
        Some(_) => return Err(Fallback("AGS result extensions")),
    }
    h.retain(|_, v| !v.is_null());
    Ok(Value::Object(h))
}

async fn action(call: &ServiceCall, raw_course_id: &str, raw_li: &str, raw_id: Option<&str>, host: &str) -> Result<Response, Fallback> {
    let adv = match advantage::authorize(call, raw_course_id, all_of(&[RESULT_READ_ONLY])).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    // `GradebookServices#user`, then `verify_course_not_concluded_for_user`
    let user = super::ags_scores::gradebook_user(call, adv.course.id).await?;
    if let Some(res) = super::ags_line_items::concluded_any(call, adv.course.id).await? {
        match user {
            None => return Ok(res),
            Some(u) if !super::ags_scores::passback_enrollment(call, adv.course.id, u).await? => {
                return Ok(super::ags_scores::concluded_for_student());
            }
            Some(_) => {}
        }
    }
    let Some(li_id) = raw_li.parse::<i64>().ok() else {
        return Err(Fallback("AGS non-numeric line item id"));
    };
    // `line_item`: `Lti::LineItem.active.where(id:).take!`
    let Some(li) = rows::active(&call.pool, li_id).await? else {
        return Ok(not_found());
    };
    // `verify_line_item_client_id_connection` (show only)
    if raw_id.is_some() && li.client_id != Some(adv.dk_global) {
        return Ok(render_error(StatusCode::PRECONDITION_FAILED, "precondition_failed", "Tool does not have permission to view line_item"));
    }
    // `verify_line_item_in_context`
    if Some(li.assignment_context_id) != raw_course_id.parse::<i64>().ok() {
        return Ok(not_found());
    }
    if let Some(rl) = call.params.get("resourceLinkId").filter(|s| !s.trim().is_empty())
        && li.resource_link_uuid.as_deref() != Some(rl)
    {
        return Ok(render_error(
            StatusCode::PRECONDITION_FAILED,
            "precondition_failed",
            "The specified LTI link ID is not associated with the line item.",
        ));
    }
    let li_url = format!("http://{host}/api/lti/courses/{raw_course_id}/line_items/{raw_li}");
    if let Some(raw_id) = raw_id {
        // `verify_result_in_line_item`
        let Some(id) = raw_id.parse::<i64>().ok() else {
            return Err(Fallback("AGS non-numeric result id"));
        };
        let Some(r) = rows::active_result(&call.pool, id).await?.filter(|r| r.lti_line_item_id == li.id) else {
            return Ok(not_found());
        };
        return Ok(json_with(StatusCode::OK, &serialize(&r, &li_url)?, MIME_TYPE));
    }
    // `user.present? && !context.user_is_student?(user)`: available course, active by date
    if let Some(u) = user {
        let student = adv.course.workflow_state == "available"
            && rows::student_enrollment_in_states(&call.pool, adv.course.id, u, false, &["active"], false).await?;
        if !student {
            return Ok(json_with(StatusCode::OK, &Value::Array(vec![]), MIME_TYPE));
        }
    }
    let mut results = rows::results(&call.pool, li.id).await?;
    // `results.where(user:)` when `params.key?(:user_id)`
    if call.params.value("user_id").is_some() {
        results.retain(|r| Some(r.user_id) == user);
    }
    let Some(mut page) = Page::from_params(&call.params, results.len()) else {
        return Ok(not_found());
    };
    if let Some(limit) = call.params.get("limit") {
        if call.params.get("per_page").is_some() || !limit.bytes().all(|b| b.is_ascii_digit()) || ruby_to_i(limit) < 1 {
            return Err(Fallback("AGS results limit param"));
        }
        page.per_page = ruby_to_i(limit);
    }
    let out = page.slice(&results).iter().map(|r| serialize(r, &li_url)).collect::<Result<Vec<_>, _>>()?;
    let mut res = json_with(StatusCode::OK, &Value::Array(out), MIME_TYPE);
    // `Api.paginate(results, self, "#{line_item_url}/results")`
    let link = page.link_header(&format!("{li_url}/results"), &call.params);
    res.headers_mut().insert(header::LINK, HeaderValue::from_str(&link).map_err(|_| Fallback("link header"))?);
    Ok(res)
}
