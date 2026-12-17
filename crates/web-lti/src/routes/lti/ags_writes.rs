//! `Lti::IMS::LineItemsController#create`, `#update` and `#destroy` (LTI
//! Advantage AGS line item writes): the Advantage checks, the
//! `GradebookServices` ones, then the write and `LineItemsSerializer`.

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use canvas_db::assignment_versions as av;
use canvas_db::assignments_store as store;
use canvas_db::lti_ags::{self as rows, LineItem, LineItemAttrs};
use chrono::{DateTime, NaiveDateTime};

use super::advantage::{self, Advantage, all_of, not_found, render_error};
use super::ags_line_items::{LINE_ITEM, MIME_TYPE, cache_headers, concluded, default_host, json_with, serialize, service_zone};
use super::ims_services::{ServiceCall, serve_lti_service};
use crate::AppState;
use crate::api::{Fallback, Param};

mod assignment;
mod wiki;

const EXT_SUBMISSION_TYPE: &str = "https://canvas.instructure.com/lti/submission_type";

pub async fn create(State(app): State<AppState>, Path(course_id): Path<String>, req: Request) -> Response {
    let host = default_host(&app, &req);
    cache_headers(serve_lti_service(app, req, move |call| async move { create_action(&call, &course_id, &host).await }).await)
}

pub async fn update(State(app): State<AppState>, Path((course_id, id)): Path<(String, String)>, req: Request) -> Response {
    let host = default_host(&app, &req);
    cache_headers(serve_lti_service(app, req, move |call| async move { update_action(&call, &course_id, &id, &host).await }).await)
}

pub async fn destroy(State(app): State<AppState>, Path((course_id, id)): Path<(String, String)>, req: Request) -> Response {
    cache_headers(serve_lti_service(app, req, move |call| async move { destroy_action(&call, &course_id, &id).await }).await)
}

/// One permitted attribute: absent, or given (maybe `nil`).
type Given<T> = Option<Option<T>>;

/// A given `scoreMaximum` as the float column casts it.
#[derive(Clone, Copy)]
enum Score {
    Num(f64),
    /// A string `Kernel.Float` rejects: `to_f` passes `presence`, the raw
    /// value fails `numericality`.
    NotANumber,
}

/// `line_item_params`, typed as the columns cast them.
struct LiParams {
    score_maximum: Given<Score>,
    label: Given<String>,
    tag: Given<String>,
    resource_id: Given<String>,
    start_date_time: Given<crate::time_parse::WideTime>,
    end_date_time: Given<crate::time_parse::WideTime>,
}

fn text_param(call: &ServiceCall, key: &str) -> Given<String> {
    call.params.value(key).and_then(advantage::permitted_string)
}

fn time_param(call: &ServiceCall, key: &str, zone: &crate::routes::calendar::tz::CalTz) -> Given<crate::time_parse::WideTime> {
    let value = text_param(call, key)?;
    Some(value.and_then(|s| {
        DateTime::parse_from_rfc3339(s.trim()).ok().map(|t| t.naive_utc().into())
            .or_else(|| crate::time_parse::wide_ar_cast(zone, s.trim(), call.clock.now().naive_utc()))
    }))
}

/// ActiveModel numericality checks the supplied string, rejecting hex
/// literals and accepting underscores only between decimal digits.
pub(super) fn decimal(raw: &str) -> Option<f64> {
    let text = raw.trim_ascii();
    let bytes = text.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'_' {
            if i == 0 || !bytes[i - 1].is_ascii_digit() || !bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
                return None;
            }
        } else if !b.is_ascii_digit() && !b"+-.eE".contains(&b) {
            return None;
        }
    }
    text.replace('_', "").parse().ok()
}

fn line_item_params(call: &ServiceCall, zone: &crate::routes::calendar::tz::CalTz) -> LiParams {
    let score_maximum = match call.params.value("scoreMaximum") {
        None | Some(Param::List(_) | Param::Hash(_)) => None,
        Some(Param::Null) => Some(None),
        Some(Param::Str(s)) if s.trim().is_empty() => Some(None),
        Some(Param::Bool(b)) => Some(Some(Score::Num(if *b { 1.0 } else { 0.0 }))),
        Some(Param::Num(s) | Param::Str(s)) => Some(Some(decimal(s).map_or(Score::NotANumber, Score::Num))),
    };
    LiParams {
        score_maximum,
        label: text_param(call, "label"),
        tag: text_param(call, "tag"),
        resource_id: text_param(call, "resourceId"),
        start_date_time: time_param(call, "startDateTime", zone),
        end_date_time: time_param(call, "endDateTime", zone),
    }
}

impl LiParams {
    /// The attributes after `assign_attributes`, from `base`.
    fn apply(&self, base: LineItemAttrs) -> LineItemAttrs {
        LineItemAttrs {
            score_maximum: base.score_maximum,
            label: self.label.clone().unwrap_or(base.label),
            tag: self.tag.clone().unwrap_or(base.tag),
            resource_id: self.resource_id.clone().unwrap_or(base.resource_id),
            start_date_time: self.start_date_time.unwrap_or(base.start_date_time),
            end_date_time: self.end_date_time.unwrap_or(base.end_date_time),
        }
    }

    /// `validates :score_maximum, :label, :assignment, presence` then
    /// `validates :score_maximum, numericality`: the attributes, or the
    /// errors `RecordInvalid` reports, in that order.
    fn validated(&self, a: LineItemAttrs, score: Option<Score>) -> Result<Result<LineItemAttrs, Vec<FieldError>>, Fallback> {
        let mut errors = Vec::new();
        if score.is_none() {
            errors.push(("score_maximum", BLANK));
        }
        if a.label.as_deref().is_none_or(|l| l.trim().is_empty()) {
            errors.push(("label", BLANK));
        }
        match score {
            Some(Score::Num(s)) if errors.is_empty() => {
                if !s.is_finite() {
                    return Err(Fallback::raised("FloatDomainError", if s.is_sign_negative() { "-Infinity" } else { "Infinity" }.into()));
                }
                return Ok(Ok(LineItemAttrs { score_maximum: s, ..a }));
            }
            Some(Score::Num(_)) => {}
            None | Some(Score::NotANumber) => errors.push(("score_maximum", NOT_A_NUMBER)),
        }
        Ok(Err(errors))
    }
}

/// One `RecordInvalid` error: the attribute, and its message and type.
pub(super) type FieldError = (&'static str, (&'static str, &'static str));
const BLANK: (&str, &str) = ("can't be blank", "blank");
const NOT_A_NUMBER: (&str, &str) = ("is not a number", "not_a_number");

/// `RecordInvalid` in the API: 422 with `Api::Errors::Reporter.to_hash`
/// (no ErrorReport; the transaction rolled back every write).
pub(super) fn record_invalid(errors: &[FieldError]) -> Response {
    let list: Vec<serde_json::Value> = errors
        .iter()
        .map(|(f, (m, c))| serde_json::json!({ "field": f, "message": m, "error_code": c }))
        .collect();
    // `render json:` escapes `<`, `>` and `&`
    let body = crate::api::json::escape_html_entities(&serde_json::json!({ "errors": list }).to_string());
    let mut res = (StatusCode::UNPROCESSABLE_ENTITY, body).into_response();
    res.headers_mut().insert(axum::http::header::CONTENT_TYPE, axum::http::HeaderValue::from_static("application/json; charset=utf-8"));
    res
}

pub(super) fn record_invalid_owned(errors: &[(Option<&str>, String, String)]) -> Response {
    let list: Vec<serde_json::Value> = errors
        .iter()
        .map(|(f, m, c)| serde_json::json!({ "field": f, "message": m, "error_code": c }))
        .collect();
    // `render json:` escapes `<`, `>` and `&`
    let body = crate::api::json::escape_html_entities(&serde_json::json!({ "errors": list }).to_string());
    let mut res = (StatusCode::UNPROCESSABLE_ENTITY, body).into_response();
    res.headers_mut().insert(axum::http::header::CONTENT_TYPE, axum::http::HeaderValue::from_static("application/json; charset=utf-8"));
    res
}

/// Link header for AGS `limit=0` (`Folio::Ordinal::Page` with `per_page=0`).
pub(super) fn zero_limit_link_header(base: &str, current: i128, params: &crate::api::Params) -> String {
    let extra = params.to_query(&["page", "per_page", "access_token", "api_key"]);
    let url = |page: i128| {
        if extra.is_empty() {
            format!("{base}?page={page}&per_page=0")
        } else {
            format!("{base}?{extra}&page={page}&per_page=0")
        }
    };
    let mut links = vec![
        format!("<{}>; rel=\"current\"", url(current)),
        format!("<{}>; rel=\"next\"", url(current + 1)),
    ];
    if current > 1 {
        links.push(format!("<{}>; rel=\"prev\"", url(current - 1)));
    }
    links.push(format!("<{}>; rel=\"first\"", url(1)));
    links.join(",")
}

/// Ruby `Param#to_s` matching Ruby `String` / `Array` / `Hash` / `Integer` / `Bool` / `nil` `.to_s`.
pub(crate) fn ruby_param_to_s(p: &Param) -> String {
    p.ruby_to_s()
}

fn attrs_of(li: &LineItem) -> LineItemAttrs {
    LineItemAttrs {
        score_maximum: li.score_maximum,
        label: li.label.clone(),
        tag: li.tag.clone(),
        resource_id: li.resource_id.clone(),
        start_date_time: li.start_date_time,
        end_date_time: li.end_date_time,
    }
}

/// `verify_line_item_client_id_connection` and `verify_line_item_in_context`
/// for update and destroy, after the Advantage and conclusion checks.
async fn member(call: &ServiceCall, adv: &Advantage, raw_course_id: &str, raw_id: &str) -> Result<Result<LineItem, Response>, Fallback> {
    // `Lti::LineItem.active.where(id:).take!`
    let Some(li) = super::ags_line_items::line_item(call, raw_id).await? else {
        return Ok(Err(not_found()));
    };
    if li.client_id != Some(adv.dk_global) {
        return Ok(Err(render_error(StatusCode::PRECONDITION_FAILED, "precondition_failed", "Tool does not have permission to view line_item")));
    }
    if li.assignment_context_id != crate::api::paginate::ruby_to_i(raw_course_id) {
        return Ok(Err(not_found()));
    }
    if let Some(res) = super::ags_line_items::verify_link(call, &li)? {
        return Ok(Err(res));
    }
    Ok(Ok(li))
}

async fn authorize_write(call: &ServiceCall, raw_course_id: &str) -> Result<Result<Advantage, Response>, Fallback> {
    let adv = match advantage::authorize(call, raw_course_id, all_of(&[LINE_ITEM])).await? {
        Ok(a) => a,
        Err(res) => return Ok(Err(res)),
    };
    if let Some(res) = concluded(call, adv.course.id).await? {
        return Ok(Err(res));
    }
    Ok(Ok(adv))
}

async fn update_action(call: &ServiceCall, raw_course_id: &str, raw_id: &str, host: &str) -> Result<Response, Fallback> {
    let adv = match authorize_write(call, raw_course_id).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let li = match member(call, &adv, raw_course_id, raw_id).await? {
        Ok(li) => li,
        Err(res) => return Ok(res),
    };
    let zone = service_zone(call, adv.course.root_account_id).await?;
    let p = line_item_params(call, &zone);
    if matches!(call.params.value(EXT_SUBMISSION_TYPE), Some(Param::Hash(_) | Param::List(_))) {
        return Err(Fallback::raised("ActiveModel::UnknownAttributeError", format!(
            "unknown attribute '{EXT_SUBMISSION_TYPE}' for Lti::LineItem. caused by undefined method '{EXT_SUBMISSION_TYPE}=' for an instance of Lti::LineItem"
        )));
    }
    let before = attrs_of(&li);
    let score = p.score_maximum.unwrap_or(Some(Score::Num(before.score_maximum)));
    let after = match p.validated(p.apply(before.clone()), score)? {
        Ok(a) => a,
        Err(errors) => return Ok(record_invalid(&errors)),
    };
    // `update_assignment!` saves the assignment when a mapped param is present
    let mapped_present = p.label.as_ref().is_some_and(|v| v.as_ref().is_some_and(|s| !s.trim().is_empty()))
        || p.score_maximum.is_some_and(|v| v.is_some())
        || p.start_date_time.is_some_and(|v| v.is_some())
        || p.end_date_time.is_some_and(|v| v.is_some());
    let saves_assignment = mapped_present && rows::first_line_item_id(&call.pool, li.assignment_id).await? == Some(li.id);
    let mapped = if saves_assignment {
        assignment::plan(call, &adv, li.assignment_id, &p, &after, &zone).await?
    } else {
        None
    };
    // The line item commits first. A validation failure in update_assignment!
    // leaves the new line-item fields intact.
    if after != before {
        rows::update_line_item(&call.pool, li.id, &after, call.now_naive()).await?;
    }
    if let Some(plan) = mapped {
        if !plan.errors.is_empty() {
            return Ok(record_invalid(&plan.errors));
        }
        plan.save(call, &adv, &zone, li.id, &after).await.map_err(Fallback::after_write)?;
    } else if saves_assignment {
        store::touch_assignment_group_of(&call.pool, li.assignment_id, call.now_naive()).await.map_err(Fallback::after_write)?;
        rows::touch_course(&call.pool, adv.course.id, call.now_naive()).await.map_err(Fallback::after_write)?;
    }
    // Rails serializes the instance from line_item.update!, even if
    // process_if_quiz subsequently saved a different score to its row.
    let mut li = rows::active(&call.pool, li.id).await.map_err(Fallback::after_write)?.ok_or(Fallback::AFTER_WRITE)?;
    li.score_maximum = after.score_maximum;
    let body = serialize(call, &li, host, raw_course_id, false, &zone).await?;
    Ok(json_with(StatusCode::OK, &body, MIME_TYPE))
}

async fn callback_call(call: &ServiceCall, adv: &Advantage) -> Result<crate::api::Call, Fallback> {
    let root = canvas_db::accounts::find(&call.pool, call.domain_root_account_id.unwrap_or(adv.course.root_account_id))
        .await?.ok_or(Fallback::NOT_FOUND)?;
    Ok(crate::api::Call {
        ctx: crate::ctx::Ctx::for_service(&call.app, call.clock, root),
        params: call.params.clone(),
        enc: call.enc,
        origin: call.origin.clone(),
    })
}

async fn destroy_action(call: &ServiceCall, raw_course_id: &str, raw_id: &str) -> Result<Response, Fallback> {
    let adv = match authorize_write(call, raw_course_id).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let li = match member(call, &adv, raw_course_id, raw_id).await? {
        Ok(li) => li,
        Err(res) => return Ok(res),
    };
    if li.coupled {
        // `head :unauthorized` with the request's JSON format
        let mut res = StatusCode::UNAUTHORIZED.into_response();
        res.headers_mut().insert(axum::http::header::CONTENT_TYPE, axum::http::HeaderValue::from_static("application/json"));
        return Ok(res);
    }
    let now = call.clock.now().naive_utc();
    if rows::first_line_item_id(&call.pool, li.assignment_id).await? == Some(li.id) {
        // the assignment owns its first line item: `assignment.destroy!`
        let inner = callback_call(call, &adv).await?;
        crate::routes::assignments::api_crud::destroy_for_line_item(&inner, adv.course.id, li.assignment_id, now).await?;
        // `touch_context` after the save's commit
        canvas_db::lti_ags::touch_course(&call.pool, adv.course.id, now).await.map_err(crate::api::Fallback::after_write)?;
    } else {
        rows::soft_delete_line_item(&call.pool, li.id, now).await?;
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `prepare_line_item_for_ags!` and `verify_valid_resource_link`. The
/// migration runs even if validating the new line item later fails.
struct Linked {
    assignment: i64,
    resource_link: i64,
    migration: Option<String>,
}

async fn linked_assignment(call: &ServiceCall, adv: &Advantage, uuid: &str) -> Result<Result<Linked, Response>, Fallback> {
    use canvas_db::{lti13_launch, lti_rows};
    let pool = &call.pool;
    let Some(a) = lti_rows::find_assignment_by_lti_context_id(pool, uuid).await? else {
        return Ok(Err(not_found()));
    };
    let tag = lti_rows::find_assignment_external_tool_tag(pool, a.id).await?;
    let controls = super::advantage::root_flag(call, adv.course.root_account_id, "lti_registrations_next").await?;
    if !super::tool_finder::linked_to(pool, tag.as_ref(), &adv.course, &adv.tool, controls).await? {
        return Ok(Err(render_error(StatusCode::UNPROCESSABLE_ENTITY, "unprocessable_entity",
            "Resource link id points to Tool not associated with this Context")));
    }
    let mut found = rows::linked_assignment(pool, adv.tool.id, uuid).await?;
    // `migrate_to_1_3_if_needed!`: with no line items yet, `update_line_items`
    // creates the primary link (the assignment's uuid) and its coupled item
    if found.is_none()
        && adv.tool.lti_version == "1.3"
        && adv.tool.developer_key_id.is_some()
        && a.submission_types.as_deref() == Some("external_tool")
        && let Some(t) = tag.as_ref().filter(|t| t.content_type.as_deref() == Some("ContextExternalTool"))
    {
        let shard = call.default_shard().await?;
        let opaque = super::crypto::hmac_sha1_hex(
            &format!("content_tag_{}", shard * canvas_core::id::IDS_PER_SHARD + t.id),
            call.app.encryption_keys.current(),
        );
        canvas_db::lti_gates_rows::couple_launch_item(pool, a.id, adv.tool.id, adv.dk_global, &opaque, call.now_naive()).await?;
        found = rows::linked_assignment(pool, adv.tool.id, uuid).await.map_err(Fallback::after_write)?;
    }
    // `verify_valid_resource_link`: no link for this tool is a RecordNotFound
    let Some((link, first, active)) = found else {
        return Ok(Err(not_found()));
    };
    if !active || first != Some(a.id) || a.context_id != adv.course.id || a.context_type != "Course" || a.workflow_state == "deleted" {
        return Ok(Err(StatusCode::PRECONDITION_FAILED.into_response()));
    }
    let (_, _, primary) = lti13_launch::migration_state(pool, a.id).await?;
    let migration = if primary.is_some_and(|(_, id)| id.is_none_or(|s| s.is_empty())) {
        let shard = call.default_shard().await?;
        tag.map(|t| super::crypto::hmac_sha1_hex(
            &format!("content_tag_{}", shard * canvas_core::id::IDS_PER_SHARD + t.id),
            call.app.encryption_keys.current(),
        ))
    } else {
        None
    };
    Ok(Ok(Linked { assignment: a.id, resource_link: link, migration }))
}

/// The extension is permitted as a hash. A scalar is dropped.
fn submission_extension(call: &ServiceCall) -> Result<Result<(String, Option<String>, String), String>, Fallback> {
    let values = match call.params.value(EXT_SUBMISSION_TYPE) {
        Some(Param::Hash(h)) => h,
        Some(Param::List(_)) => return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into())),
        _ => return Ok(Ok(("none".into(), None, "{}".into()))),
    };
    let permitted = |k: &str| values.get(k).filter(|p| !matches!(p, Param::List(_) | Param::Hash(_)));
    let kind = match permitted("type") {
        Some(Param::Str(s)) => s,
        Some(p) => return Err(Fallback::no_method_on("to_sym", p)),
        None => return Err(Fallback::nil_method("to_sym")),
    };
    match kind.as_str() {
        "on_paper" | "none" | "external_tool" | "wiki_page" | "not_graded" | "peer_review" => {}
        _ => return Ok(Err(format!("Invalid submission_type for new assignment: {kind}"))),
    }
    let mut ext = serde_json::json!({"type": kind});
    if let Some(url) = permitted("external_tool_url") {
        ext["external_tool_url"] = url.to_json();
    }
    let url = permitted("external_tool_url").filter(|p| !matches!(p, Param::Null)).map(Param::ruby_to_s);
    Ok(Ok((kind.clone(), url, serde_json::json!({(EXT_SUBMISSION_TYPE): ext}).to_string())))
}

async fn create_action(call: &ServiceCall, raw_course_id: &str, host: &str) -> Result<Response, Fallback> {
    let adv = match authorize_write(call, raw_course_id).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let linked = match call.params.value("resourceLinkId") {
        None | Some(Param::Null | Param::Bool(false)) => None,
        Some(id) => match linked_assignment(call, &adv, &id.ruby_to_s()).await? {
            Ok(l) => Some(l),
            Err(res) => return Ok(res),
        },
    };
    let zone = service_zone(call, adv.course.root_account_id).await?;
    let p = line_item_params(call, &zone);
    let (submission_type, external_url, extensions) = match submission_extension(call)? {
        Ok(extension) => extension,
        Err(message) => {
            // LineItemsController rescues BadRequest without a request context.
            if crate::dynamic_settings::rails_env(call.app.test_mode) != "production" {
                super::advantage::log_exception(&call.pool, "ActionController::BadRequest", &message, call.now_naive()).await?;
            }
            return Ok(call.json(StatusCode::BAD_REQUEST, serde_json::json!({"error": message})));
        }
    };
    let empty = LineItemAttrs { score_maximum: 0.0, label: None, tag: None, resource_id: None, start_date_time: None, end_date_time: None };
    let applied = p.apply(empty);
    // `Assignment.create!` validates first (`DueDate` -> `PointsPossible` -> `TitleLength` -> `TitlePresence`)
    let asg_score = match p.score_maximum.flatten() {
        Some(Score::Num(s)) if !s.is_finite() => {
            return Err(Fallback::raised("FloatDomainError", if s.is_sign_negative() { "-Infinity" } else { "Infinity" }.into()));
        }
        Some(Score::Num(s)) => s,
        _ => 0.0,
    };
    let title_blank_change = p.label.as_ref().is_some_and(|l| l.as_deref().is_some_and(|l| l.trim().is_empty()));
    let asg_errs = assignment_validation_errors(&applied, asg_score, title_blank_change);
    if linked.is_none() && !asg_errs.is_empty() {
        return Ok(record_invalid(&asg_errs));
    }
    let validated = p.validated(applied, p.score_maximum.flatten())?;
    let now = call.now_naive();
    if let Some(link) = &linked
        && let Some(opaque) = &link.migration
    {
        canvas_db::lti13_launch::set_lti_1_1_id(&call.pool, link.resource_link, opaque, now).await?;
    }
    let attrs = match validated {
        Ok(a) => a,
        Err(errors) => {
            return Ok(record_invalid(&errors));
        }
    };
    let (asg, resource_link) = match linked {
        Some(link) => (link.assignment, Some(link.resource_link)),
        None => create_assignment(call, &adv, &attrs, &zone, &submission_type, external_url.as_deref()).await?,
    };
    let id = rows::insert_line_item(&call.pool, asg, adv.course.root_account_id, adv.dk_global, &attrs, resource_link, &extensions, now)
        .await.map_err(Fallback::after_write)?;
    let li = rows::active(&call.pool, id).await.map_err(Fallback::after_write)?.ok_or(Fallback::AFTER_WRITE)?;
    let body = serialize(call, &li, host, raw_course_id, false, &zone).await?;
    Ok(json_with(StatusCode::CREATED, &body, MIME_TYPE))
}

fn assignment_validation_errors(a: &LineItemAttrs, score: f64, title_blank_change: bool) -> Vec<FieldError> {
    let mut errs = Vec::new();
    if let (Some(u), Some(d)) = (a.start_date_time, a.end_date_time)
        && u > d
    {
        errs.push(("due_at", ("must be between availability dates", "must be between availability dates")));
    }
    if score.trunc() < 0.0 {
        errs.push((
            "points_possible",
            (
                "The value of possible points for this assignment must be zero or greater.",
                "The value of possible points for this assignment must be zero or greater.",
            ),
        ));
    } else if score.trunc() >= 1_000_000_000.0 {
        errs.push((
            "points_possible",
            (
                "The value of possible points for this assignment cannot exceed 999999999.",
                "The value of possible points for this assignment cannot exceed 999999999.",
            ),
        ));
    }
    if a.label.as_deref().unwrap_or_default().chars().count() > 255 {
        errs.push((
            "title",
            ("The title cannot be longer than 255 characters", "The title cannot be longer than 255 characters"),
        ));
    }
    if title_blank_change {
        errs.push(("title", BLANK));
    }
    errs
}

/// `Assignment.create!(context:, name: label, points_possible:
/// score_maximum, submission_types: "none", due_at: end_date_time,
/// unlock_at: start_date_time)`: the column defaults (published), the
/// `before_save`s and the `after_save`s a plain new assignment runs.
async fn create_assignment(
    call: &ServiceCall,
    adv: &Advantage,
    a: &LineItemAttrs,
    zone: &crate::routes::calendar::tz::CalTz,
    submission_type: &str,
    url: Option<&str>,
) -> Result<(i64, Option<i64>), Fallback> {
    let pool = &call.pool;
    let course = &adv.course;
    let now = call.clock.now().naive_utc();
    let horizon = canvas_db::submissions_rows::course_horizon_course(pool, course.id).await?
        && super::advantage::root_flag(call, course.account_id, "horizon_course_setting").await?;
    let submission_type = if horizon && submission_type != "external_tool" { "online_text_entry" } else { submission_type };
    let tool = match url {
        Some(url) if submission_type == "external_tool" && !url.is_empty() => {
            let controls = super::advantage::root_flag(call, course.root_account_id, "lti_registrations_next").await?;
            super::tool_finder::assignment_tool(pool, course, url, controls).await?
        }
        _ => None,
    };
    let ungraded = matches!(submission_type, "not_graded" | "wiki_page");
    // `infer_all_day` reads `Time.zone` (`time_zone_edited` stays nil)
    let title = a.label.as_deref().unwrap_or_default();
    let cmeta = store::course_write_meta(pool, course.id).await?;
    let created_broadcast = if store::assignment_created_may_dispatch(pool, &cmeta, !horizon).await? {
        crate::notifications::plan_assignment(
            pool,
            crate::notifications::AssignmentNote::Created,
            course.id,
            course.root_account_id,
            now,
        )
        .await?
    } else {
        None
    };
    let has_students = store::course_has_student_enrollments(pool, course.id).await?;
    let deprioritize = has_students && call.app.test_mode && assignment::deprioritize(call, adv).await?;
    let group = store::ensure_default_assignment_group(pool, course.id, Some(course.root_account_id), now)
        .await?
        .id;
    let position = canvas_db::assignments_submittable::acts_as_list_bottom(pool, group).await? + 1;
    let (all_day, all_day_date) = crate::routes::assignments::wide_all_day(a.end_date_time.map(|d| d.with_clock(zone.utc_to_local(d.representative))), None, false, None);
    let lti_context_id = crate::routes::assignments::random_uuid_v4()?;
    let id = store::create_assignment(
        pool,
        &store::NewAssignmentRow {
            course_id: course.id,
            root_account_id: Some(course.root_account_id),
            assignment_group_id: group,
            title,
            description: None,
            position,
            points_possible: (!ungraded).then_some(a.score_maximum),
            grading_type: if submission_type == "wiki_page" { "not_graded" } else { "points" },
            grading_standard_id: None,
            submission_types: submission_type,
            workflow_state: if horizon { "unpublished" } else { "published" },
            due_at: a.end_date_time,
            unlock_at: a.start_date_time,
            lock_at: None,
            all_day,
            all_day_date,
            only_visible_to_overrides: false,
            omit_from_final_grade: false,
            hide_in_gradebook: false,
            post_to_sis: false,
            peer_reviews: false,
            automatic_peer_reviews: false,
            peer_review_count: 0,
            peer_reviews_due_at: None,
            intra_group_peer_reviews: false,
            anonymous_peer_reviews: false,
            group_category_id: None,
            grade_group_students_individually: false,
            allowed_attempts: None,
            allowed_extensions: None,
            important_dates: false,
            sis_source_id: None,
            integration_id: None,
            integration_data: None,
            lti_context_id: &lti_context_id,
            time_zone_edited: None,
            muted: true,
            now,
        },
    )
    .await?;
    let link = if submission_type == "external_tool" {
        store::insert_assignment_external_tool_tag(
            pool, id, tool.as_ref().map(|t| t.id), tool.as_ref().map_or("No title", |t| t.name.as_str()),
            url, Some(course.root_account_id), now,
        ).await.map_err(Fallback::after_write)?;
        if let Some(tool) = tool.filter(|t| t.lti_version == "1.3") {
            Some(store::insert_lti_resource_link(
                pool, tool.id, course.root_account_id, id, &super::crypto::random_uuid_v4(),
                &lti_context_id, None, None, None, now,
            ).await.map_err(Fallback::after_write)?)
        } else {
            None
        }
    } else {
        None
    };
    if horizon || submission_type == "not_graded" {
        crate::routes::assignments::refresh_participation_counts(pool, course.id, 1, now)
            .await.map_err(Fallback::after_write)?;
    }
    // `touch_context`
    canvas_db::lti_ags::touch_course(pool, course.id, now).await?;
    store::mark_course_progressions_outdated(pool, course.id).await?;
    let attrs = av::load_attrs(pool, id).await.map_err(crate::api::Fallback::after_write)?;
    av::insert_version_now(pool, id, &attrs.new_record_version_yaml(), now).await?;
    store::create_default_post_policy(pool, course.id, id, course.root_account_id, now).await?;
    if canvas_db::quizzes_store::course_active_now(pool, course.id, now).await? {
        canvas_db::quizzes_store::sync_due_date_smart_alert(pool, id, a.end_date_time, now).await?;
    }
    if has_students && call.app.test_mode {
        assignment::recompute(call, adv, id, deprioritize, false, true).await.map_err(Fallback::after_write)?;
    } else if has_students {
        crate::routes::assignments::enqueue_slm_recompute(pool, course.id, vec![id], false, None, "rust:lti/ims/line_items#create", now)
            .await?;
    }
    if let Some(b) = created_broadcast {
        let base = format!(
            "http://{}",
            if call.app.test_mode { "localhost" } else { call.host.as_str() }
        );
        let msg = crate::notifications::AssignmentMsg {
            course_id: course.id,
            assignment_id: id,
            title: title.to_string(),
            due_at: a.end_date_time,
        };
        b.send(pool, &base, &msg, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
    }
    Ok((id, link))
}
