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

/// `line_item_params`, typed as the columns cast them. Anything ActiveRecord
/// would cast in a way not modeled here falls back.
struct LiParams {
    score_maximum: Given<Score>,
    label: Given<String>,
    tag: Given<String>,
    resource_id: Given<String>,
    start_date_time: Given<NaiveDateTime>,
    end_date_time: Given<NaiveDateTime>,
}

fn text_param(call: &ServiceCall, key: &str) -> Result<Given<String>, Fallback> {
    match call.params.value(key) {
        None => Ok(None),
        Some(Param::Null) => Ok(Some(None)),
        Some(Param::Str(s)) => Ok(Some(Some(s.clone()))),
        Some(_) => Err(Fallback("AGS line item non-string param")),
    }
}

fn time_param(call: &ServiceCall, key: &str, zone: &crate::routes::calendar::tz::CalTz) -> Result<Given<NaiveDateTime>, Fallback> {
    match text_param(call, key)? {
        None => Ok(None),
        Some(None) => Ok(Some(None)),
        Some(Some(s)) if s.trim().is_empty() => Ok(Some(None)),
        Some(Some(s)) => match DateTime::parse_from_rfc3339(s.trim()) {
            Ok(t) => Ok(Some(Some(t.naive_utc()))),
            Err(_) => Ok(Some(crate::time_parse::ar_cast(zone, s.trim(), call.clock.now().naive_utc()))),
        },
    }
}

fn line_item_params(call: &ServiceCall, zone: &crate::routes::calendar::tz::CalTz) -> Result<LiParams, Fallback> {
    if call.params.value(EXT_SUBMISSION_TYPE).is_some() {
        return Err(Fallback("AGS line item submission_type extension"));
    }
    let score_maximum = match call.params.value("scoreMaximum") {
        None => None,
        Some(Param::Null) => Some(None),
        Some(Param::Num(s)) => Some(Some(Score::Num(s.parse::<f64>().map_err(|_| Fallback("AGS line item scoreMaximum"))?))),
        Some(Param::Str(s)) => {
            let t = s.trim();
            if t.is_empty() {
                // a blank string casts to nil
                Some(None)
            } else if t.bytes().all(|b| b.is_ascii_digit() || b == b'.' || b == b'-') {
                // a plain decimal casts and validates the same
                Some(Some(Score::Num(t.parse::<f64>().map_err(|_| Fallback("AGS line item scoreMaximum"))?)))
            } else if t.bytes().any(|b| !(b.is_ascii_digit() || b"._xX+-eE".contains(&b))) {
                // no `Kernel.Float` form (hex, underscores, exponents) can hold it
                Some(Some(Score::NotANumber))
            } else {
                return Err(Fallback("AGS line item non-numeric scoreMaximum"));
            }
        }
        Some(_) => return Err(Fallback("AGS line item scoreMaximum type")),
    };
    Ok(LiParams {
        score_maximum,
        label: text_param(call, "label")?,
        tag: text_param(call, "tag")?,
        resource_id: text_param(call, "resourceId")?,
        start_date_time: time_param(call, "startDateTime", zone)?,
        end_date_time: time_param(call, "endDateTime", zone)?,
    })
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
                    return Err(Fallback("AGS line item invalid scoreMaximum"));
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
    match p {
        Param::Null => String::new(),
        Param::Str(s) | Param::Num(s) => s.clone(),
        Param::Bool(b) => if *b { "true".into() } else { "false".into() },
        Param::List(items) => {
            let parts: Vec<String> = items.iter().map(ruby_inspect).collect();
            format!("[{}]", parts.join(", "))
        }
        Param::Hash(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(k, v)| format!("{} => {}", ruby_quote(k), ruby_inspect(v)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

fn ruby_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn ruby_inspect(p: &Param) -> String {
    match p {
        Param::Null => "nil".into(),
        Param::Str(s) => ruby_quote(s),
        Param::Num(s) => s.clone(),
        Param::Bool(b) => if *b { "true".into() } else { "false".into() },
        Param::List(items) => {
            let parts: Vec<String> = items.iter().map(ruby_inspect).collect();
            format!("[{}]", parts.join(", "))
        }
        Param::Hash(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(k, v)| format!("{} => {}", ruby_quote(k), ruby_inspect(v)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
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
    if let Some(rl) = call.params.get("resourceLinkId").filter(|s| !s.trim().is_empty()) {
        if li.lti_resource_link_id.is_none() {
            return Err(Fallback("AGS resourceLinkId on a line item without a link (nil error)"));
        }
        if li.resource_link_uuid.as_deref() != Some(rl) {
            return Ok(Err(render_error(
                StatusCode::PRECONDITION_FAILED,
                "precondition_failed",
                "The specified LTI link ID is not associated with the line item.",
            )));
        }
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
    let p = line_item_params(call, &zone)?;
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
    if mapped_present && rows::first_line_item_id(&call.pool, li.assignment_id).await? == Some(li.id) {
        return Err(Fallback("AGS line item update saves its assignment"));
    }
    if after != before {
        rows::update_line_item(&call.pool, li.id, &after, call.clock.now().naive_utc()).await?;
    }
    let li = rows::active(&call.pool, li.id).await?.ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let body = serialize(call, &li, host, raw_course_id, false, &zone).await?;
    Ok(json_with(StatusCode::OK, &body, MIME_TYPE))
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
        crate::routes::assignments::api_crud::destroy_unlinked(&call.pool, call.app.test_mode, adv.course.id, li.assignment_id, now).await?;
        // `touch_context` after the save's commit
        canvas_db::lti_ags::touch_course(&call.pool, adv.course.id, now).await.map_err(crate::api::Fallback::after_write)?;
    } else {
        rows::soft_delete_line_item(&call.pool, li.id, now).await?;
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn create_action(call: &ServiceCall, raw_course_id: &str, host: &str) -> Result<Response, Fallback> {
    let adv = match authorize_write(call, raw_course_id).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    if call.params.value("resourceLinkId").is_some() {
        return Err(Fallback("AGS line item create on a resource link"));
    }
    let zone = service_zone(call, adv.course.root_account_id).await?;
    let p = line_item_params(call, &zone)?;
    let empty = LineItemAttrs { score_maximum: 0.0, label: None, tag: None, resource_id: None, start_date_time: None, end_date_time: None };
    let applied = p.apply(empty);
    // `Assignment.create!` validates first (`DueDate` -> `PointsPossible` -> `TitleLength` -> `TitlePresence`)
    let asg_score = match p.score_maximum.flatten() {
        Some(Score::Num(s)) => s,
        _ => 0.0,
    };
    let title_blank_change = p.label.as_ref().is_some_and(|l| l.as_deref().is_some_and(|l| l.trim().is_empty()));
    let asg_errs = assignment_validation_errors(&applied, asg_score, title_blank_change);
    if !asg_errs.is_empty() {
        assignment_checks(call, &adv).await?;
        return Ok(record_invalid(&asg_errs));
    }
    let attrs = match p.validated(applied.clone(), p.score_maximum.flatten())? {
        Ok(a) => a,
        Err(errors) => {
            assignment_checks(call, &adv).await?;
            return Ok(record_invalid(&errors));
        }
    };
    let asg = create_assignment(call, &adv, &attrs, &zone).await?;
    let now = call.clock.now().naive_utc();
    let id = rows::insert_line_item(&call.pool, asg, adv.course.root_account_id, adv.dk_global, &attrs, now).await?;
    let li = rows::active(&call.pool, id).await?.ok_or(crate::api::Fallback::AFTER_WRITE)?;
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

/// The assignment validations the port doesn't run: each falls back, before any write.
async fn assignment_checks(call: &ServiceCall, adv: &Advantage) -> Result<store::CourseWriteMeta, Fallback> {
    let pool = &call.pool;
    let course = &adv.course;
    let cmeta = store::course_write_meta(pool, course.id).await?;
    if store::course_has_grading_periods(pool, course.id, cmeta.enrollment_term_id).await? {
        return Err(Fallback("AGS line item create grading periods"));
    }
    let acct_chain = canvas_db::serializer_rows::accounts_with_chain(pool, &[course.account_id]).await?;
    if acct_chain.iter().filter_map(|a| a.settings.as_deref()).any(|s| s.contains("require_due_date") || s.contains("max_assignment_name_length")) {
        return Err(Fallback("AGS line item create account due date/name setting"));
    }
    Ok(cmeta)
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
) -> Result<i64, Fallback> {
    let pool = &call.pool;
    let course = &adv.course;
    let now = call.clock.now().naive_utc();
    if course.locale.as_deref().is_some_and(|l| !l.is_empty() && l != "en") {
        return Err(Fallback("AGS line item create in a non-English course"));
    }
    if course.settings.as_deref().is_some_and(|s| s.contains(":horizon_course: true")) {
        return Err(Fallback("AGS line item create in a horizon course"));
    }
    // `infer_all_day` reads `Time.zone` (`time_zone_edited` stays nil)
    let title = a.label.as_deref().unwrap_or_default();
    let cmeta = assignment_checks(call, adv).await?;
    let created_broadcast = if store::assignment_created_may_dispatch(pool, &cmeta, true).await? {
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
    let deprioritize = if has_students && call.app.test_mode {
        if canvas_db::modules_rows::module_slm_blockers(pool, course.id, &[-1]).await? {
            return Err(Fallback("AGS line item create test_mode sync SLM edge case"));
        }
        let flags = canvas_flags::Env {
            pool,
            registry: &call.app.flags,
            site_admin_id: adv.site_admin,
            domain_root_account_id: Some(call.domain_root_account_id.unwrap_or(course.root_account_id)),
            local: call.app.test_mode,
        };
        match adv.site_admin {
            Some(sa) => {
                let t = canvas_flags::Target::account(&flags, sa).await?;
                flags.feature_enabled(&t, "deprioritize_section_overrides_for_nonactive_enrollments").await?
            }
            None => false,
        }
    } else {
        false
    };
    let group = store::ensure_default_assignment_group_named(pool, course.id, Some(course.root_account_id), now, "Assignments", "Assignment")
        .await?
        .id;
    let position = canvas_db::assignments_submittable::acts_as_list_bottom(pool, group).await? + 1;
    let (all_day, all_day_date) = crate::routes::assignments::all_day_interpretation(a.end_date_time.map(|d| zone.utc_to_local(d)), None, false, None);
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
            points_possible: Some(a.score_maximum),
            grading_type: "points",
            grading_standard_id: None,
            submission_types: "none",
            workflow_state: "published",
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
        canvas_db::modules_rows::recompute_slm_for_module_assignments(pool, course.id, course.root_account_id, &[id], deprioritize, now).await?;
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
    Ok(id)
}
