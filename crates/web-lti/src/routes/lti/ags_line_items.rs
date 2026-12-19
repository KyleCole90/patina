//! `Lti::IMS::LineItemsController#index` and `#show` (LTI Advantage
//! Assignment and Grade Services): the Advantage checks, then the
//! `GradebookServices` ones, then `LineItemsSerializer`.

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_db::lti_ags::{self as rows, LineItem};
use serde_json::{Map, Value, json};

use super::advantage::{self, any_of, not_found, render_error};
use super::ims_services::{ServiceCall, serve_lti_service};
use crate::AppState;
use crate::routes::calendar::tz::CalTz;
use crate::api::{Fallback, Page, Param, paginate::ruby_to_i};

pub(super) const LINE_ITEM: &str = "https://purl.imsglobal.org/spec/lti-ags/scope/lineitem";
const LINE_ITEM_READ_ONLY: &str = "https://purl.imsglobal.org/spec/lti-ags/scope/lineitem.readonly";
pub(super) const MIME_TYPE: &str = "application/vnd.ims.lis.v2.lineitem+json; charset=utf-8";
const CONTAINER_MIME_TYPE: &str = "application/vnd.ims.lis.v2.lineitemcontainer+json; charset=utf-8";
const LAUNCH_URL_EXT: &str = "https://canvas.instructure.com/lti/launch_url";

/// `HostUrl.default_host` (`X-Canvas-Test-Host` in the test env).
pub(super) fn default_host(app: &AppState, req: &Request) -> String {
    req.headers()
        .get("x-canvas-test-host")
        .and_then(|v| v.to_str().ok())
        .filter(|_| app.test_mode)
        .unwrap_or("localhost")
        .to_string()
}

/// A rendered response's cache header: Rack's `no-cache` for an error,
/// `ETag`'s `max-age=0` for a 200.
pub(super) fn cache_headers(mut res: Response) -> Response {
    let v = if res.status().is_success() && res.status() != StatusCode::NO_CONTENT { "max-age=0, private, must-revalidate" } else { "no-cache" };
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(v));
    res
}

pub async fn index(State(app): State<AppState>, Path(course_id): Path<String>, req: Request) -> Response {
    let host = default_host(&app, &req);
    cache_headers(serve_lti_service(app, req, move |call| async move { index_action(&call, &course_id, &host).await }).await)
}

pub async fn show(State(app): State<AppState>, Path((course_id, id)): Path<(String, String)>, req: Request) -> Response {
    let host = default_host(&app, &req);
    cache_headers(serve_lti_service(app, req, move |call| async move { show_action(&call, &course_id, &id, &host).await }).await)
}

/// `verify_course_not_concluded_for_user`:
/// `course.completed? || course.soft_concluded_for_all?(teacher/TA types)`.
pub(super) async fn concluded(call: &ServiceCall, course_id: i64) -> Result<Option<Response>, Fallback> {
    let Some(res) = concluded_any(call, course_id).await? else {
        return Ok(None);
    };
    if call.params.value("userId").is_some() || call.params.value("user_id").is_some() {
        let user = super::ags_scores::gradebook_user(call, course_id).await?;
        match user {
            None => return Ok(Some(res)),
            Some(u) if !super::ags_scores::passback_enrollment(call, course_id, u).await? => {
                return Ok(Some(super::ags_scores::concluded_for_student()));
            }
            Some(_) => return Ok(None),
        }
    }
    Ok(Some(res))
}

/// `verify_course_not_concluded`'s error when `course_concluded?(context)`.
pub(super) async fn concluded_any(call: &ServiceCall, course_id: i64) -> Result<Option<Response>, Fallback> {
    let c = rows::conclusion(&call.pool, course_id, &["TeacherEnrollment", "TaEnrollment"])
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let now = call.clock.now().naive_utc();
    let soft = match (c.conclude_at, c.restrict_enrollments_to_course_dates) {
        (Some(end), Some(true)) => end < now,
        _ => [c.term_end_at, c.override_end_at].into_iter().flatten().max().is_some_and(|e| e < now),
    };
    Ok((c.workflow_state == "completed" || soft).then(|| {
        render_error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable_entity",
            "This course has concluded. AGS requests will no longer be accepted for this course.",
        )
    }))
}

/// `params[:include]&.include?("launch_url")`: an array's element, or a
/// string's substring.
fn include_launch_url(call: &ServiceCall) -> bool {
    match call.params.value("include") {
        Some(Param::Str(s)) => s.contains("launch_url"),
        Some(Param::List(items)) => items.iter().any(|p| p.text() == Some("launch_url")),
        _ => false,
    }
}

/// `Time.zone` for an LTI service call: there's no user, so the domain root
/// account's zone.
pub(super) async fn service_zone(call: &ServiceCall, course_root: i64) -> Result<CalTz, Fallback> {
    let root = call.domain_root_account_id.unwrap_or(course_root);
    let stored = canvas_db::accounts::layout(&call.pool, root).await?.and_then(|l| l.default_time_zone);
    Ok(crate::time_parse::account_zone(stored.as_deref()))
}

/// `LineItemsSerializer#as_json`: dates in `Time.zone`
pub(super) async fn serialize(
    call: &ServiceCall,
    li: &LineItem,
    host: &str,
    raw_course_id: &str,
    launch_url: bool,
    zone: &CalTz,
) -> Result<Value, Fallback> {
    let at = |t: Option<crate::time_parse::WideTime>| t.map_or(Value::Null, |t| json!(crate::page::env_helpers::iso8601_in(zone, t)));
    let mut h = Map::new();
    h.insert("id".into(), json!(format!("http://{host}/api/lti/courses/{raw_course_id}/line_items/{}", li.id)));
    h.insert("scoreMaximum".into(), json!(li.score_maximum));
    h.insert("label".into(), json!(li.label));
    h.insert("resourceId".into(), json!(li.resource_id));
    h.insert("tag".into(), json!(li.tag));
    h.insert("startDateTime".into(), at(li.start_date_time));
    h.insert("endDateTime".into(), at(li.end_date_time));
    h.insert("resourceLinkId".into(), json!(li.resource_link_uuid));
    merge_extensions(&mut h, li.extensions.as_deref())?;
    if launch_url {
        let url = rows::assignment_tool_tag_url(&call.pool, li.assignment_id).await?.flatten();
        h.insert(LAUNCH_URL_EXT.into(), json!(url));
    }
    h.retain(|_, v| !v.is_null());
    Ok(Value::Object(h))
}

/// GradebookServices#verify_line_item_in_context runs on every member action.
pub(super) fn verify_link(call: &ServiceCall, li: &LineItem) -> Result<Option<Response>, Fallback> {
    let Some(rl) = call.params.value("resourceLinkId").filter(|p| !p.blank() && **p != Param::Bool(false)) else {
        return Ok(None);
    };
    if li.lti_resource_link_id.is_none() {
        return Err(Fallback::nil_method("resource_link_uuid"));
    }
    if matches!(rl, Param::Str(s) if Some(s) == li.resource_link_uuid.as_ref()) {
        return Ok(None);
    }
    Ok(Some(render_error(
        StatusCode::PRECONDITION_FAILED,
        "precondition_failed",
        "The specified LTI link ID is not associated with the line item.",
    )))
}

/// `hash.merge(record.extensions)` on the jsonb column: anything but an
/// object raises `TypeError` (SQL `NULL` and JSON `null` are both nil).
pub(super) fn merge_extensions(h: &mut serde_json::Map<String, Value>, raw: Option<&str>) -> Result<(), Fallback> {
    let v = match raw.map(serde_json::from_str::<Value>) {
        None => Value::Null,
        Some(Ok(v)) => v,
        Some(Err(e)) => return Err(crate::api::raised::db_err(e)),
    };
    let class = match v {
        Value::Object(ext) => {
            h.extend(ext);
            return Ok(());
        }
        Value::Null => "nil",
        Value::Bool(true) => "true",
        Value::Bool(false) => "false",
        Value::Array(_) => "Array",
        Value::String(_) => "String",
        Value::Number(n) if n.is_i64() || n.is_u64() => "Integer",
        Value::Number(_) => "Float",
    };
    Err(Fallback::raised("TypeError", format!("no implicit conversion of {class} into Hash")))
}

pub(super) fn json_with(status: StatusCode, body: &Value, content_type: &'static str) -> Response {
    let mut res = axum::response::IntoResponse::into_response((status, crate::api::json::escape_html_entities(&body.to_string())));
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    res
}

async fn index_action(call: &ServiceCall, raw_course_id: &str, host: &str) -> Result<Response, Fallback> {
    let adv = match advantage::authorize(call, raw_course_id, any_of(&[LINE_ITEM, LINE_ITEM_READ_ONLY])).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    if let Some(res) = concluded(call, adv.course.id).await? {
        return Ok(res);
    }
    let zone = service_zone(call, adv.course.root_account_id).await?;
    // `rlid.present?`; `tag` and `resource_id` only drop nil.
    let filter = |k: &str| call.params.value(k).filter(|p| **p != Param::Null).map(advantage::string_filter).transpose();
    let rlid = call.params.value("resource_link_id").filter(|p| !p.blank()).map(advantage::string_filter).transpose()?;
    let (tag, resource_id) = (filter("tag")?, filter("resource_id")?);
    let items = rows::index(&call.pool, adv.course.id, adv.dk_global, rlid.as_deref(), tag.as_deref(), resource_id.as_deref()).await?;
    // `pagination_args`: `limit` overrides `per_page`, unclamped (0 returns `[]` with `per_page=0` Link)
    let Some(mut page) = Page::from_params(&call.params, items.len()) else {
        return Ok(not_found());
    };
    let base = format!("{}/api/lti/courses/{}/line_items", call.origin, adv.course.id);
    if let Some(limit) = call.params.get("limit") {
        let n = ruby_to_i(limit);
        if n <= 0 {
            let res = json_with(StatusCode::OK, &Value::Array(vec![]), CONTAINER_MIME_TYPE);
            let link = super::ags_writes::zero_limit_link_header(&base, page.current, &call.params);
            return Ok(crate::api::with_link(res, &link));
        }
        page.per_page = n;
    }
    let launch = include_launch_url(call);
    let link = page.link_header(&base, &call.params);
    let _ = call.rendered.set(super::ims_services::Rendered::Link(link.clone()));
    let mut out = Vec::new();
    for li in page.slice(&items) {
        out.push(serialize(call, li, host, raw_course_id, launch, &zone).await?);
    }
    let res = json_with(StatusCode::OK, &Value::Array(out), CONTAINER_MIME_TYPE);
    Ok(crate::api::with_link(res, &link))
}

/// `Lti::LineItem.active.where(id: raw).take`: `where`'s cast of the id
/// (`12abc` is 12).
pub(crate) async fn line_item(call: &ServiceCall, raw_id: &str) -> Result<Option<LineItem>, Fallback> {
    let Some(id) = crate::api::find::where_id(raw_id) else { return Ok(None) };
    Ok(rows::active(&call.pool, id).await?)
}

/// `line_item.client_id != developer_key.global_id`: a remote item's key
/// reads login-relative through the shard views, so compare global ids.
pub(crate) async fn tool_owns(call: &ServiceCall, li: &LineItem, dk_global: i64) -> Result<bool, Fallback> {
    let Some(c) = li.client_id else { return Ok(false) };
    let login = canvas_db::default_shard_id(&call.pool).await?;
    Ok(canvas_db::shards::global_id(login, c) == dk_global)
}

async fn show_action(call: &ServiceCall, raw_course_id: &str, raw_id: &str, host: &str) -> Result<Response, Fallback> {
    let adv = match advantage::authorize(call, raw_course_id, any_of(&[LINE_ITEM, LINE_ITEM_READ_ONLY])).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    if let Some(res) = concluded(call, adv.course.id).await? {
        return Ok(res);
    }
    let zone = service_zone(call, adv.course.root_account_id).await?;
    // `verify_line_item_client_id_connection`
    // `Lti::LineItem.active.where(id:).take!`
    let Some(li) = line_item(call, raw_id).await? else {
        return Ok(not_found());
    };
    if !tool_owns(call, &li, adv.dk_global).await? {
        return Ok(render_error(StatusCode::PRECONDITION_FAILED, "precondition_failed", "Tool does not have permission to view line_item"));
    }
    // `verify_line_item_in_context`
    if li.assignment_context_id != crate::api::paginate::ruby_to_i(raw_course_id) {
        return Ok(not_found());
    }
    if let Some(res) = super::ags_line_items::verify_link(call, &li)? {
        return Ok(res);
    }
    if li.assignment_workflow_state == "deleted" {
        let mut res = axum::response::IntoResponse::into_response(StatusCode::NOT_FOUND);
        res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
        return Ok(res);
    }
    let body = serialize(call, &li, host, raw_course_id, include_launch_url(call), &zone).await?;
    Ok(json_with(StatusCode::OK, &body, MIME_TYPE))
}
