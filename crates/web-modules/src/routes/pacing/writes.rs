//! Write and calculation endpoints for `pacing`:
//! - `PUT /api/v1/courses/:course_id/blackout_dates` (`blackout_dates#bulk_update`)
//! - `POST /api/v1/courses/:course_id/course_pacing/compress_dates` (`course_paces#compress_dates`)
//! - `POST /api/v1/courses/:course_id/course_pacing` (`course_paces#create`)
//! - `PUT /api/v1/courses/:course_id/course_pacing/:id` (`course_paces#update`)
//! - `DELETE /api/v1/courses/:course_id/course_pacing/:id` (`course_paces#destroy`)

pub use canvas_web_core::routes::pacing::writes::*;
use std::collections::HashSet;

use axum::http::StatusCode;
use axum::response::IntoResponse;
use canvas_db::pacing_rows::{
    self as db, BlackoutDateInput, CoursePaceRow, CourseRow, PaceModuleItemWriteInput, PaceWriteInput,
};
use serde_json::{Map, Value, json};

use canvas_db::civil_date::CivilDate;
use super::blackout_dates::{DateVal, blackout_pair, require_pg_date};
use super::compress::{self, CompressItem, DateConfig};
use super::presenter::{
    PaceItemModel, PaceModel, PaceZones, TagBundle, blackout_date_json, course_pace_json,
    pace_start_and_end_dates,
};
use super::{Outcome, authorize_course, course_flags, ensure_pacing_enabled, find_course};
use crate::api::error::{RecordError, record_invalid};
use crate::api::{ApiError, Call, Fallback, Param, raised};

/// ActiveModel's Date cast of a string.
fn parse_date(raw: &str) -> Result<Option<CivilDate>, Fallback> {
    Ok(crate::time_parse::civil_date(raw)?)
}

/// ActiveModel integer cast (`permit` drops lists/hashes, `ar_integer` casts scalars).
fn parse_i64_param(p: Option<&Param>) -> Result<Option<i64>, Fallback> {
    let Some(v) = p.filter(|v| !matches!(v, Param::List(_) | Param::Hash(_))) else {
        return Ok(None);
    };
    let Some(n) = raised::ar_integer(v) else {
        return Ok(None);
    };
    i64::try_from(n).map(Some).map_err(|_| {
        Fallback::raised(
            "ActiveModel::RangeError",
            format!("{n} is out of range for ActiveModel::Type::Integer with limit 8 bytes"),
        )
    })
}

fn parse_i32_param(p: Option<&Param>) -> Result<Option<i32>, Fallback> {
    let Some(v) = p.filter(|v| !matches!(v, Param::List(_) | Param::Hash(_))) else {
        return Ok(None);
    };
    let Some(n) = raised::ar_integer(v) else {
        return Ok(None);
    };
    raised::int4(n).map(Some).map_err(raised::before_write)
}

/// A boolean column in `permit`: `None` when absent or dropped (a list or
/// hash isn't a permitted scalar), else `ActiveModel::Type::Boolean#cast`,
/// whose nil (`""`, null) the NOT NULL column refuses on save.
fn parse_bool_param(p: Option<&Param>) -> Option<Option<bool>> {
    match p {
        None | Some(Param::List(_) | Param::Hash(_)) => None,
        Some(v) => Some(v.ar_bool()),
    }
}

/// `PUT /api/v1/courses/:course_id/blackout_dates` (`blackout_dates#bulk_update`).
pub async fn blackout_dates_bulk_update(call: Call, raw_course: String) -> Outcome {
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if let Some(res) = authorize_course(&call, &course, &["manage_course_content_edit"]).await? {
        return Ok(res);
    }

    // `params.permit(blackout_dates: [...])` drops a scalar (`nil.pluck`) and
    // permits a hash as `ActionController::Parameters` (which has no `pluck`)
    let incoming_raw = match call.params.value("blackout_dates") {
        Some(Param::List(l)) => l,
        None | Some(Param::Null | Param::Str(_) | Param::Num(_) | Param::Bool(_)) => {
            return Err(Fallback::nil_method("pluck"));
        }
        Some(Param::Hash(_)) => {
            return Err(Fallback::raised(
                "NoMethodError",
                "undefined method 'pluck' for an instance of ActionController::Parameters".to_string(),
            ));
        }
    };

    let mut incoming = Vec::with_capacity(incoming_raw.len());
    for item in incoming_raw {
        // `permit(blackout_dates: [...])` silently drops non-hash list elements
        if !matches!(item, Param::Hash(_)) {
            continue;
        }
        incoming.push(IncomingBlackout::read(item)?);
    }

    let pool = call.ctx.app.db.default_pool();
    let existing = db::course_blackout_dates(pool, course.id).await?;
    // `pluck(:id) - incoming.pluck(:id).map(&:to_i)`
    let kept: HashSet<i64> = incoming.iter().map(|d| d.id_to_i).collect();
    let delete_ids: Vec<i64> = existing.iter().map(|d| d.id).filter(|id| !kept.contains(id)).collect();

    // One transaction: the first `find` or `update!`/`create!` that raises
    // rolls every write back, so the port checks them all before it writes.
    let mut updates = Vec::new();
    for d in incoming.iter().filter(|d| matches!(d.id, BlackoutId::Present(_))) {
        let BlackoutId::Present(raw) = &d.id else { unreachable!() };
        let row = match crate::api::find::find_id(raw)? {
            Some(id) => existing.iter().find(|r| r.id == id),
            None => None,
        };
        let Some(row) = row else { return Ok(call.error(ApiError::NotFound)) };
        let start = d.start.clone().unwrap_or(Some(DateVal::Date(row.start_date)));
        let end = d.end.clone().unwrap_or(Some(DateVal::Date(row.end_date)));
        let title = d.title.clone().unwrap_or_else(|| Some(row.event_title.clone()));
        let (start, end, title) = match blackout_valid(start, end, title)? {
            Ok(v) => v,
            Err(errors) => return Ok(record_invalid(&call, &errors)),
        };
        let (start, end) = blackout_pair(&start, &end, "Course", course.id, Some(row))?;
        if (start, end, title.as_str()) != (row.start_date, row.end_date, row.event_title.as_str()) {
            updates.push(BlackoutDateInput { id: Some(row.id), start_date: start, end_date: end, event_title: title });
        }
    }
    let mut creates = Vec::new();
    for d in incoming.iter().filter(|d| matches!(d.id, BlackoutId::Nil)) {
        let (start, end, title) =
            match blackout_valid(d.start.clone().flatten(), d.end.clone().flatten(), d.title.clone().flatten())? {
                Ok(v) => v,
                Err(errors) => return Ok(record_invalid(&call, &errors)),
            };
        let (start, end) = blackout_pair(&start, &end, "Course", course.id, None)?;
        creates.push(BlackoutDateInput { id: None, start_date: start, end_date: end, event_title: title });
    }

    let now = call.ctx.clock.now_naive();
    let Some(final_rows) =
        db::bulk_update_blackout_dates(pool, course.id, course.root_account_id, &delete_ids, &updates, &creates, now)
            .await?
    else {
        return Err(Fallback::AFTER_WRITE);
    };

    let json_rows: Vec<Value> = final_rows.iter().map(blackout_date_json).collect();
    Ok(call.json(Value::Array(json_rows)))
}

/// A permitted blackout date's `id`: `nil` creates, a present one updates,
/// a blank one does neither.
enum BlackoutId {
    Nil,
    Blank,
    Present(String),
}

/// One `params.permit(blackout_dates: %i[id start_date end_date event_title])`
/// entry, each attribute cast (`None`: not given).
struct IncomingBlackout {
    id: BlackoutId,
    /// `d[:id].to_i`
    id_to_i: i64,
    start: Option<Option<DateVal>>,
    end: Option<Option<DateVal>>,
    title: Option<Option<String>>,
}

impl IncomingBlackout {
    fn read(item: &Param) -> Result<Self, Fallback> {
        // a list or hash isn't a permitted scalar: dropped
        let given = |k: &str| item.get(k).filter(|v| !matches!(v, Param::List(_) | Param::Hash(_)));
        let (id, id_to_i) = match given("id") {
            None | Some(Param::Null) => (BlackoutId::Nil, 0),
            Some(Param::Bool(false)) => (BlackoutId::Blank, 0),
            Some(v) if v.blank() => (BlackoutId::Blank, 0),
            Some(v) => {
                let to_i = raised::param_to_i(v).map_err(raised::before_write)?;
                let raw = v.text().unwrap_or_default().to_string();
                (BlackoutId::Present(raw), i64::try_from(to_i).unwrap_or(0))
            }
        };
        let attrs = super::blackout_dates::cast_attrs(item)?;
        Ok(Self { id, id_to_i, start: attrs.start_date, end: attrs.end_date, title: attrs.event_title })
    }
}

/// `create!`/`update!` on a blackout date: `RecordInvalid`, which the API
/// answers with a 422 (`Err`). Nothing stays written: the action's
/// transaction rolls back.
fn blackout_valid(
    start: Option<DateVal>,
    end: Option<DateVal>,
    title: Option<String>,
) -> Result<Result<(DateVal, DateVal, String), Vec<RecordError<'static>>>, Fallback> {
    let errors = super::blackout_dates::validate(start.as_ref(), end.as_ref(), title.as_deref())?;
    Ok(match (start, end, title) {
        (Some(s), Some(e), Some(t)) if errors.is_empty() => Ok((s, e, t)),
        _ => Err(errors),
    })
}

pub(super) struct ParsedPaceParams {
    /// Outer `Some`: `course_id` was permitted in params (only on create).
    pub(super) course_id: Option<Option<i64>>,
    /// Outer `Some`: `course_section_id` was given (directly or via `context_type=Section`).
    pub(super) course_section_id: Option<Option<i64>>,
    /// Outer `Some`: `user_id` was given (directly or via `context_type=Enrollment`).
    pub(super) user_id: Option<Option<i64>>,
    pub(super) end_date: Option<DateVal>,
    /// `None`: not given; `Some(None)`: given as nil.
    pub(super) exclude_weekends: Option<Option<bool>>,
    pub(super) hard_end_dates: Option<Option<bool>>,
    pub(super) workflow_state: Option<String>,
    pub(super) time_to_complete_calendar_days: Option<i32>,
    pub(super) selected_days_to_skip: Option<Vec<String>>,
    pub(super) assignments_weighting: Option<String>,
    pub(super) items: Option<Vec<ParsedItemParam>>,
    pub(super) start_date_override: Option<CivilDate>,
}

pub(super) struct ParsedItemParam {
    pub(super) id: Option<i64>,
    /// `None` when not provided (or cast to nil).
    pub(super) module_item_id: Option<i64>,
    /// An existing item (`id`) given without `module_item_id`: nested
    /// attributes keep its module item.
    pub(super) keeps_module_item: bool,
    pub(super) duration: i32,
    pub(super) root_account_id: Option<i64>,
}

fn ruby_type_name(p: &Param) -> &'static str {
    match p {
        Param::Null => "nil",
        Param::Bool(true) => "true",
        Param::Bool(false) => "false",
        Param::Str(_) => "String",
        Param::Num(n) if n.contains(['.', 'e', 'E']) => "Float",
        Param::Num(_) => "Integer",
        Param::List(_) => "Array",
        Param::Hash(_) => "ActionController::Parameters",
    }
}

/// `params.require(key).permit(...)`: `Ok(Err(_))` is its
/// `ParameterMissing`.
pub(super) fn parse_pace_params(
    call: &Call,
    key: &str,
    allow_item_id: bool,
    parse_start_date: bool,
) -> Result<Result<ParsedPaceParams, ApiError>, Fallback> {
    let cp = match call.params.require(key) {
        Ok(cp @ Param::Hash(_)) => cp,
        Ok(other) => {
            return Err(Fallback::raised(
                "NoMethodError",
                format!("undefined method 'permit' for {}", raised::receiver(other)),
            ));
        }
        Err(e) => return Ok(Err(e)),
    };

    Ok(Ok(pace_attributes(cp, allow_item_id, parse_start_date)?))
}

fn pace_attributes(cp: &Param, allow_item_id: bool, parse_start_date: bool) -> Result<ParsedPaceParams, Fallback> {
    let permitted_scalar = |k: &str| cp.get(k).filter(|v| !matches!(v, Param::List(_) | Param::Hash(_)));
    let course_id = match permitted_scalar("course_id") {
        Some(v) => Some(parse_i64_param(Some(v))?),
        None => None,
    };
    let mut course_section_id = match permitted_scalar("course_section_id") {
        Some(v) => Some(parse_i64_param(Some(v))?),
        None => None,
    };
    let mut user_id = match permitted_scalar("user_id") {
        Some(v) => Some(parse_i64_param(Some(v))?),
        None => None,
    };

    // `set_context_ids_in`
    let context_id = parse_i64_param(permitted_scalar("context_id"))?;
    let context_type = permitted_scalar("context_type").and_then(Param::text).filter(|s| !s.is_empty());
    if let (Some(cid), Some(ct)) = (context_id, context_type) {
        if ct == "Section" {
            course_section_id = Some(Some(cid));
        } else if ct == "Enrollment" {
            user_id = Some(Some(cid));
        }
    }

    let end_date = match permitted_scalar("end_date") {
        None | Some(Param::Null | Param::Bool(_)) => None,
        Some(Param::Str(s)) if s.trim().is_empty() => None,
        Some(Param::Str(s)) => parse_date(s)?.map(DateVal::Date),
        Some(Param::Num(n)) => {
            let is_float = n.contains(['.', 'e', 'E']);
            Some(DateVal::Num { val: n.parse::<f64>().unwrap_or(0.0), is_float })
        }
        Some(_) => None,
    };

    // `Date.parse(params.dig(:course_pace, :start_date))` (used only by `compress_dates`)
    let start_date_override = if parse_start_date {
        match cp.get("start_date") {
            None | Some(Param::Null | Param::Bool(false)) => None,
            Some(v) if v.blank() => None,
            Some(Param::Str(s)) => {
                let date = parse_date(s)?
                    .ok_or_else(|| Fallback::raised("Date::Error", "invalid date".to_string()))?;
                Some(date)
            }
            Some(other) => {
                return Err(Fallback::raised(
                    "TypeError",
                    format!("no implicit conversion of {} into String", ruby_type_name(other)),
                ));
            }
        }
    } else {
        None
    };

    let exclude_weekends = parse_bool_param(cp.get("exclude_weekends"));
    let hard_end_dates = parse_bool_param(cp.get("hard_end_dates"));

    let workflow_state = permitted_scalar("workflow_state")
        .and_then(Param::text)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let time_to_complete_calendar_days = parse_i32_param(permitted_scalar("time_to_complete_calendar_days"))?;

    // `selected_days_to_skip: []` permits only a list of scalars (deep_munge
    // already dropped its nils); anything else is dropped. The string
    // column casts `true`/`false` to "t"/"f".
    let selected_days_to_skip = match cp.get("selected_days_to_skip") {
        Some(Param::List(list)) if list.iter().all(|v| !matches!(v, Param::List(_) | Param::Hash(_))) => Some(
            list.iter()
                .filter_map(|v| match v {
                    Param::Bool(b) => Some(if *b { "t" } else { "f" }.to_string()),
                    v => v.text().map(str::to_string),
                })
                .collect(),
        ),
        _ => None,
    };

    let assignments_weighting = match cp.get("assignments_weighting") {
        None | Some(Param::Null | Param::Bool(false)) => None,
        Some(Param::List(list)) if list.is_empty() => None,
        Some(v) => arbitrary_filter(v).map(|rv| canvas_core::yaml::encode_ruby(&rv)),
    };

    let parse_one_item = |item: &Param| -> Result<ParsedItemParam, Fallback> {
        let id = if allow_item_id { parse_i64_param(item.get("id"))? } else { None };
        let raw_mi = item.get("module_item_id").filter(|v| !matches!(v, Param::List(_) | Param::Hash(_)));
        let (module_item_id, keeps_module_item) = match raw_mi {
            Some(v) => (parse_i64_param(Some(v))?, false),
            None if id.is_some() => (None, true),
            None => (None, false),
        };
        let duration = parse_i32_param(item.get("duration"))?.unwrap_or(0);
        let root_account_id = parse_i64_param(item.get("root_account_id"))?;
        Ok(ParsedItemParam { id, module_item_id, keeps_module_item, duration, root_account_id })
    };

    let items = match cp.get("course_pace_module_items_attributes") {
        None | Some(Param::Null | Param::Bool(_) | Param::Str(_) | Param::Num(_)) => None,
        Some(Param::List(list)) => {
            let mut out = Vec::with_capacity(list.len());
            for item in list {
                if !matches!(item, Param::Hash(_)) {
                    continue;
                }
                out.push(parse_one_item(item)?);
            }
            Some(out)
        }
        Some(h @ Param::Hash(_)) => {
            let mut out = Vec::new();
            if h_entries(h).next().is_some() && h_entries(h).all(|(k, _)| is_nested_key(k)) {
                for (_, v) in h_entries(h) {
                    if matches!(v, Param::Hash(_)) {
                        out.push(parse_one_item(v)?);
                    }
                }
            } else {
                out.push(parse_one_item(h)?);
            }
            Some(out)
        }
    };

    Ok(ParsedPaceParams {
        course_id,
        course_section_id,
        user_id,
        end_date,
        exclude_weekends,
        hard_end_dates,
        workflow_state,
        time_to_complete_calendar_days,
        selected_days_to_skip,
        assignments_weighting,
        items,
        start_date_override,
    })
}

async fn assignable_items(pool: &canvas_db::PgPool, items_in: &[ParsedItemParam]) -> Result<bool, Fallback> {
    let tag_ids: Vec<i64> = items_in.iter().filter_map(|i| i.module_item_id).collect();
    let tags = db::content_tags_by_ids(pool, &tag_ids).await?;
    let bundle = TagBundle::load(pool, tags).await?;
    for it in items_in {
        let valid = it.module_item_id.is_some_and(|mid| {
            bundle
                .tags
                .get(&mid)
                .is_some_and(|t| t.tag_type.as_deref() == Some("context_module"))
                && bundle.assignment_ids.contains_key(&mid)
        });
        if !valid {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Course#bulk_assign_enrollment_paces receives the already permitted
/// attributes. Enrollment owns the course and user even if both are in
/// the payload. Invalid saves skip publication and continue the batch.
pub async fn assign_enrollment_paces(
    pool: &canvas_db::PgPool, enrollments: Vec<(i64, i64, i64)>, attributes: &Param, now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    if enrollments.is_empty() {
        return Ok(());
    }
    let parsed = pace_attributes(attributes, false, false)?;
    let items = parsed.items.unwrap_or_default();
    if parsed.course_section_id.flatten().is_some() || !assignable_items(pool, &items).await? {
        return Ok(());
    }
    let end_date = parsed.end_date.as_ref().map(|d| require_pg_date("end_date", d)).transpose()?;
    for (course_id, user_id, root_account_id) in enrollments {
        let input = PaceWriteInput {
            course_id, root_account_id, user_id: Some(user_id), course_section_id: None,
            workflow_state: "active".into(), end_date,
            exclude_weekends: parsed.exclude_weekends.unwrap_or(Some(true)),
            hard_end_dates: parsed.hard_end_dates.unwrap_or(Some(false)),
            selected_days_to_skip: parsed.selected_days_to_skip.clone().unwrap_or_else(|| vec!["sat".into(), "sun".into()]),
            assignments_weighting: None,
            time_to_complete_calendar_days: parsed.time_to_complete_calendar_days,
        };
        let item_inputs: Vec<_> = items.iter().map(|item| PaceModuleItemWriteInput {
            id: None, module_item_id: item.module_item_id.unwrap(), duration: item.duration,
            root_account_id: item.root_account_id.unwrap_or(root_account_id),
        }).collect();
        let pace = db::create_course_pace(pool, &input, &item_inputs, now).await?;
        enqueue_course_pace_publish(pool, pace.id, None, now, now).await?;
    }
    Ok(())
}

/// `POST /api/v1/courses/:course_id/course_pacing/compress_dates` (`course_paces#compress_dates`).
pub async fn compress_dates(call: Call, raw_course: String) -> Outcome {
    let (course, _) = match super::load_context(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if let Some(res) = ensure_pacing_enabled(&call, &course) {
        return Ok(res);
    }
    if let Some(res) = authorize_course(&call, &course, &["manage_course_content_edit"]).await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let chain = db::account_chain(pool, course.account_id).await?;
    let zones = PaceZones::load(&call.ctx, &course).await?;

    let parsed = match parse_pace_params(&call, "course_pace", false, true)? {
        Ok(p) => p,
        Err(e) => return Ok(call.error(e)),
    };
    let parsed_sec = parsed.course_section_id.flatten();
    let parsed_user = parsed.user_id.flatten();
    if parsed_sec.is_some() && parsed_user.is_some() {
        return Ok(call.error(ApiError::Json(
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({ "success": false, "errors": ["Only one of course_section_id and user_id can be given"] }),
        )));
    }

    let items_in = parsed.items.unwrap_or_default();
    let tag_ids: Vec<i64> = items_in.iter().filter_map(|i| i.module_item_id).collect();
    let tags = db::content_tags_by_ids(pool, &tag_ids).await?;
    let bundle = TagBundle::load(pool, tags).await?;

    // Validate every item is an assignable context_module tag
    for it in &items_in {
        let valid = it.module_item_id.is_some_and(|mid| {
            bundle
                .tags
                .get(&mid)
                .is_some_and(|t| t.tag_type.as_deref() == Some("context_module"))
                && bundle.assignment_ids.contains_key(&mid)
        });
        if !valid {
            return Ok(call.error(ApiError::Json(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "success": false, "errors": ["Course pace module items module item is not assignable"] }),
            )));
        }
    }

    let flags = course_flags(&call, &course).await?;
    let term = db::find_term(pool, course.enrollment_term_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let all_paces = db::course_paces_not_deleted(pool, course.id).await?;
    let now = call.ctx.clock.now_naive();

    let end_date_naive = match &parsed.end_date {
        Some(DateVal::Date(d)) => Some(*d),
        Some(DateVal::Num { is_float, .. }) => {
            let cls = if *is_float { "Float" } else { "Integer" };
            return Err(Fallback::raised("NoMethodError", format!("undefined method 'in_time_zone' for an instance of {cls}")));
        }
        None => None,
    };

    let selected_days = parsed
        .selected_days_to_skip
        .unwrap_or_else(|| vec!["sat".into(), "sun".into()]);
    let pace_model = PaceModel {
        id: None,
        course_id: course.id,
        course_section_id: parsed_sec,
        user_id: parsed_user,
        workflow_state: parsed.workflow_state.unwrap_or_else(|| "unpublished".into()),
        end_date: end_date_naive,
        exclude_weekends: parsed.exclude_weekends.unwrap_or(Some(true)).unwrap_or(false),
        selected_days_to_skip: selected_days.clone(),
        hard_end_dates: parsed.hard_end_dates.flatten().unwrap_or(false),
        created_at: None,
        updated_at: None,
        published_at: None,
        root_account_id: None,
        assignments_weighting: None,
        time_to_complete_calendar_days: parsed.time_to_complete_calendar_days,
        items: items_in
            .iter()
            .map(|i| PaceItemModel {
                id: None,
                duration: i.duration,
                course_pace_id: None,
                root_account_id: i.root_account_id,
                module_item_id: i.module_item_id.unwrap(),
            })
            .collect(),
    };

    let (pace_start_dt, _, _, _) =
        pace_start_and_end_dates(pool, &pace_model, &course, &term, &all_paces, &zones, now).await?;
    // `Time.use_zone(@course.time_zone)` from here on
    let local_date = |t: chrono::NaiveDateTime| CivilDate::from(zones.course.utc_to_local(t).date());
    let start_date = parsed.start_date_override.unwrap_or_else(|| local_date(pace_start_dt));
    if let Some(end_d) = end_date_naive {
        // `@course_pace.end_date` is the course's midnight; a parsed `Date`
        // compares as midnight UTC, `start_date` as its instant
        let start_instant = match parsed.start_date_override {
            Some(d) => d.midnight_seconds(),
            None => pace_start_dt.and_utc().timestamp(),
        };
        if zones.midnight_seconds(end_d) < start_instant {
            return Ok(call.error(ApiError::Json(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "success": false, "errors": "End date cannot be before start date" }),
            )));
        }
    }

    // Collect blackout dates: DB course blackout_dates + optional param blackout_dates + calendar event blackout_dates
    let mut blackout_ranges: Vec<(CivilDate, CivilDate)> = db::course_blackout_dates(pool, course.id)
        .await?
        .into_iter()
        .map(|b| (b.start_date, b.end_date))
        .collect();
    if let Some(Param::List(extra_bds)) = call.params.value("blackout_dates") {
        for bd in extra_bds {
            let s = bd.get("start_date").and_then(Param::text).map(parse_date).transpose()?.flatten();
            let e = bd.get("end_date").and_then(Param::text).map(parse_date).transpose()?.flatten();
            if let (Some(sd), Some(ed)) = (s, e) {
                blackout_ranges.push((sd, ed));
            }
        }
    }
    let mut context_codes: Vec<String> = chain.iter().map(|a| format!("account_{}", a.id)).collect();
    context_codes.push(format!("course_{}", course.id));
    for ce in db::calendar_event_blackout_dates(pool, &context_codes).await? {
        if let (Some(s), Some(e)) = (ce.start_at, ce.end_at) {
            blackout_ranges.push((local_date(s), local_date(e)));
        }
    }

    let cfg = DateConfig::build(
        flags.skip_selected_days,
        &selected_days,
        pace_model.exclude_weekends,
        &blackout_ranges,
    )?;

    let mut compress_items = Vec::with_capacity(items_in.len());
    for it in &items_in {
        let mid = it.module_item_id.unwrap();
        let tag = &bundle.tags[&mid];
        let cm_pos = tag
            .context_module_id
            .and_then(|cm_id| bundle.modules.get(&cm_id))
            .and_then(|cm| cm.position)
            .unwrap_or(0);
        compress_items.push(CompressItem {
            id: None,
            module_item_id: mid,
            duration: it.duration,
            module_position: cm_pos,
            item_position: tag.position.unwrap_or(0),
        });
    }

    let effective_end = end_date_naive
        .or_else(|| course.conclude_at.map(local_date))
        .or_else(|| term.end_at.map(local_date));

    let compressed = compress::compress(&cfg, compress_items, false, start_date, effective_end)?;
    let due_dates = compress::get_due_dates(&cfg, &compressed, false, start_date)?;

    let mut out = Map::new();
    for (k, d) in due_dates {
        // `due_date.in_time_zone(course.time_zone).midnight`
        out.insert(k.to_string(), json!(zones.midnight_json(d, true)));
    }
    Ok(call.json(Value::Object(out)))
}

/// `POST /api/v1/courses/:course_id/course_pacing` (`course_paces#create`).
pub async fn create_course_pace(call: Call, raw_course: String) -> Outcome {
    let (course, pctx) = match super::load_context(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if let Some(res) = ensure_pacing_enabled(&call, &course) {
        return Ok(res);
    }
    if let Some(res) = authorize_course(&call, &course, &["manage_course_content_add"]).await? {
        return Ok(res);
    }
    pctx.course_paces()?;
    let pool = call.ctx.app.db.default_pool();

    let flags = course_flags(&call, &course).await?;
    let parsed = match parse_pace_params(&call, "course_pace", false, false)? {
        Ok(p) => p,
        Err(e) => return Ok(call.error(e)),
    };

    // `@context.course_paces.new(create_params)`:
    // - Course: defaults `course_id = course.id` (overridable by `create_params[:course_id]`)
    // - Section: defaults `course_section_id = sid`, `course_id` only from `create_params`
    // - StudentEnrollment (`has_many :course_paces, through: :student`): neither set; both from `create_params`
    let (default_cid, default_sid) = match &pctx {
        super::PaceContext::Course => (Some(course.id), None),
        super::PaceContext::Section(sid) => (None, Some(*sid)),
        super::PaceContext::Enrollment { .. } => (None, None),
    };
    let effective_course_id = match parsed.course_id {
        Some(opt) => opt,
        None => default_cid,
    };
    let effective_section_id = match parsed.course_section_id {
        Some(opt) => opt,
        None => default_sid,
    };
    let effective_user_id = parsed.user_id.flatten();

    let will_publish = if flags.draft_state {
        parsed.workflow_state.as_deref() == Some("active")
    } else {
        true
    };

    // Validations in declaration order: `validates :course_id, presence: true`,
    // `valid_secondary_context`, then nested items' `assignable_module_item`
    let mut errs: Vec<&'static str> = Vec::new();
    if effective_course_id.is_none() {
        errs.push("Course can't be blank");
    }
    if effective_section_id.is_some() && effective_user_id.is_some() {
        errs.push("Only one of course_section_id and user_id can be given");
    }

    let items_in = parsed.items.unwrap_or_default();
    if !assignable_items(pool, &items_in).await? {
        errs.push("Course pace module items module item is not assignable");
    }
    if !errs.is_empty() {
        return Ok(call.error(ApiError::Json(
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({ "success": false, "errors": errs }),
        )));
    }

    let target_course_id = effective_course_id.unwrap();
    let target_course = if target_course_id == course.id {
        Some(course.clone())
    } else {
        db::find_course(pool, target_course_id).await?
    };
    let end_date = match &parsed.end_date {
        Some(dv) => Some(require_pg_date("end_date", dv)?),
        None => None,
    };
    let workflow_state = match parsed.workflow_state.as_deref() {
        Some(ws @ ("unpublished" | "active" | "deleted")) => ws.to_string(),
        Some(_) => "active".to_string(),
        None => "unpublished".to_string(),
    };

    let now = call.ctx.clock.now_naive();
    let Some(target_course) = target_course else {
        let write_input = PaceWriteInput {
            course_id: target_course_id,
            course_section_id: effective_section_id,
            user_id: effective_user_id,
            workflow_state,
            end_date,
            exclude_weekends: parsed.exclude_weekends.unwrap_or(Some(true)),
            hard_end_dates: parsed.hard_end_dates.unwrap_or(Some(false)),
            root_account_id: 0,
            selected_days_to_skip: parsed
                .selected_days_to_skip
                .unwrap_or_else(|| vec!["sat".into(), "sun".into()]),
            assignments_weighting: parsed.assignments_weighting,
            time_to_complete_calendar_days: parsed.time_to_complete_calendar_days,
        };
        db::create_course_pace_null_root(pool, &write_input, now)
            .await
            .map_err(crate::api::raised::db_err)?;
        return Err(crate::api::Fallback::AFTER_WRITE);
    };
    let zones = PaceZones::load(&call.ctx, &target_course).await?;
    let write_input = PaceWriteInput {
        course_id: target_course.id,
        course_section_id: effective_section_id,
        user_id: effective_user_id,
        workflow_state,
        end_date,
        exclude_weekends: parsed.exclude_weekends.unwrap_or(Some(true)),
        hard_end_dates: parsed.hard_end_dates.unwrap_or(Some(false)),
        root_account_id: target_course.root_account_id,
        selected_days_to_skip: parsed
            .selected_days_to_skip
            .unwrap_or_else(|| vec!["sat".into(), "sun".into()]),
        assignments_weighting: parsed.assignments_weighting,
        time_to_complete_calendar_days: parsed.time_to_complete_calendar_days,
    };
    let item_inputs: Vec<PaceModuleItemWriteInput> = items_in
        .into_iter()
        .map(|i| PaceModuleItemWriteInput {
            id: None,
            module_item_id: i.module_item_id.unwrap(),
            duration: i.duration,
            root_account_id: i.root_account_id.unwrap_or(target_course.root_account_id),
        })
        .collect();

    let created = db::create_course_pace(pool, &write_input, &item_inputs, now).await?;
    let progress_val = if will_publish {
        let p = enqueue_course_pace_publish(pool, created.id, None, now, now).await?;
        p.json(None, &call.origin)
    } else {
        Value::Null
    };
    let created_items = db::pace_module_items(pool, created.id).await?;
    let model = PaceModel::from_row(&created, created_items);
    let term = db::find_term(pool, target_course.enrollment_term_id)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let all_paces = db::course_paces_not_deleted(pool, target_course.id).await?;
    let pace_json = course_pace_json(
        &call.ctx,
        pool,
        &model,
        &target_course,
        &term,
        &all_paces,
        flags.skip_selected_days,
        flags.mastery_paths,
        &zones,
        now,
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;

    Ok(call.json(json!({ "course_pace": pace_json, "progress": progress_val })))
}

/// `PUT /api/v1/courses/:course_id/course_pacing/:id` (`course_paces#update`).
pub async fn update_course_pace(call: Call, raw_course: String, raw_id: String) -> Outcome {
    let (course, pctx) = match super::load_context(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if let Some(res) = ensure_pacing_enabled(&call, &course) {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let Some(existing) = pctx.find_pace(&call, &course, &raw_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if let Some(res) = authorize_course(&call, &course, &["manage_course_content_edit"]).await? {
        return Ok(res);
    }
    let zones = PaceZones::load(&call.ctx, &course).await?;

    let flags = course_flags(&call, &course).await?;
    let parsed = match parse_pace_params(&call, "course_pace", true, false)? {
        Ok(p) => p,
        Err(e) => return Ok(call.error(e)),
    };
    let should_publish_flag = flags.draft_state
        && (existing.workflow_state == "active" || parsed.workflow_state.as_deref() == Some("active"));
    let next_state = if should_publish_flag {
        "active".to_string()
    } else {
        match parsed.workflow_state.as_deref() {
            Some(ws @ ("unpublished" | "active" | "deleted")) => ws.to_string(),
            Some(_) => "active".to_string(),
            None => existing.workflow_state.clone(),
        }
    };
    let will_publish = should_publish_flag || next_state == "active";

    let next_sec = match parsed.course_section_id {
        Some(opt) => opt,
        None => existing.course_section_id,
    };
    let next_user = match parsed.user_id {
        Some(opt) => opt,
        None => existing.user_id,
    };
    if next_sec.is_some() && next_user.is_some() {
        return Ok(call.error(ApiError::Json(
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({ "success": false, "errors": ["Only one of course_section_id and user_id can be given"] }),
        )));
    }

    let item_inputs = if let Some(items_in) = parsed.items {
        let own: std::collections::HashMap<i64, Option<i64>> = db::pace_module_items_stored_order(pool, existing.id)
            .await?
            .into_iter()
            .map(|i| (i.id, i.module_item_id))
            .collect();
        if items_in.iter().any(|i| i.id.is_some_and(|id| !own.contains_key(&id))) {
            return Ok(call.error(ApiError::NotFound));
        }
        let mut resolved = Vec::with_capacity(items_in.len());
        for i in items_in {
            let mid = match i.id {
                Some(id) if i.keeps_module_item => own[&id],
                _ => i.module_item_id,
            };
            resolved.push((i, mid));
        }
        let tag_ids: Vec<i64> = resolved.iter().filter_map(|(_, m)| *m).collect();
        let tags = db::content_tags_by_ids(pool, &tag_ids).await?;
        let bundle = TagBundle::load(pool, tags).await?;
        for (_, mid) in &resolved {
            let valid = mid.is_some_and(|m| {
                bundle
                    .tags
                    .get(&m)
                    .is_some_and(|t| t.tag_type.as_deref() == Some("context_module"))
                    && bundle.assignment_ids.contains_key(&m)
            });
            if !valid {
                return Ok(call.error(ApiError::Json(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    json!({ "success": false, "errors": ["Course pace module items module item is not assignable"] }),
                )));
            }
        }
        Some(
            resolved
                .into_iter()
                .map(|(i, mid)| PaceModuleItemWriteInput {
                    id: i.id,
                    module_item_id: mid.unwrap(),
                    duration: i.duration,
                    root_account_id: i.root_account_id.unwrap_or(course.root_account_id),
                })
                .collect::<Vec<_>>(),
        )
    } else {
        None
    };

    let now = call.ctx.clock.now_naive();
    let cp = call.params.value("course_pace");
    let has_field = |k: &str| cp.and_then(|v| v.get(k)).is_some();
    let end_date = if has_field("end_date") {
        match &parsed.end_date {
            Some(dv) => Some(require_pg_date("end_date", dv)?),
            None => None,
        }
    } else {
        existing.end_date
    };
    let write_input = PaceWriteInput {
        course_id: course.id,
        course_section_id: next_sec,
        user_id: next_user,
        workflow_state: next_state,
        end_date,
        exclude_weekends: parsed.exclude_weekends.unwrap_or(Some(existing.exclude_weekends)),
        hard_end_dates: parsed.hard_end_dates.unwrap_or(Some(existing.hard_end_dates)),
        root_account_id: existing.root_account_id,
        selected_days_to_skip: parsed
            .selected_days_to_skip
            .unwrap_or_else(|| existing.selected_days_to_skip.clone()),
        assignments_weighting: if has_field("assignments_weighting") {
            parsed.assignments_weighting
        } else {
            existing.assignments_weighting.clone()
        },
        time_to_complete_calendar_days: if has_field("time_to_complete_calendar_days") {
            parsed.time_to_complete_calendar_days
        } else {
            existing.time_to_complete_calendar_days
        },
    };

    let mut mc_changed: Vec<&'static str> = Vec::new();
    if write_input.workflow_state != existing.workflow_state {
        mc_changed.push("workflow_state");
    }
    if write_input.exclude_weekends != Some(existing.exclude_weekends) {
        mc_changed.push("exclude_weekends");
    }
    if write_input.selected_days_to_skip != existing.selected_days_to_skip {
        mc_changed.push("selected_days_to_skip");
    }
    if write_input.hard_end_dates != Some(existing.hard_end_dates) {
        mc_changed.push("hard_end_dates");
    }
    if let Some(msg) = crate::master_courses::check_child_write_restrictions(
        pool,
        existing.migration_id.as_deref(),
        canvas_db::master_courses::RestrictedModel::CoursePace,
        &mc_changed,
    )
    .await?
    {
        return Ok(call.error(ApiError::Json(
            StatusCode::UNPROCESSABLE_ENTITY,
            crate::master_courses::locked_error_full_messages_json(&msg),
        )));
    }
    let existing_items_before = if item_inputs.is_some()
        && canvas_db::master_courses::is_child_content(existing.migration_id.as_deref())
    {
        db::pace_module_items(pool, existing.id).await?
    } else {
        Vec::new()
    };
    let duration_changed = item_inputs.as_ref().is_some_and(|ins| {
        ins.iter().any(|inp| {
            inp.id.is_some_and(|iid| {
                existing_items_before
                    .iter()
                    .any(|old| old.id == iid && old.duration != inp.duration)
            })
        })
    });

    let Some(updated) = db::update_course_pace(pool, existing.id, &write_input, item_inputs.as_deref(), now).await?
    else {
        return Ok(call.error(ApiError::NotFound));
    };
    if duration_changed {
        mc_changed.push("duration");
    }
    crate::master_courses::mark_downstream_if_child(
        pool,
        "CoursePace",
        existing.id,
        existing.migration_id.as_deref(),
        canvas_db::master_courses::RestrictedModel::CoursePace,
        &mc_changed,
        false,
        now,
    )
    .await?;
    let progress_val = if will_publish {
        let p = enqueue_course_pace_publish(pool, updated.id, None, now, now).await?;
        p.json(None, &call.origin)
    } else {
        Value::Null
    };
    let updated_items = db::pace_module_items(pool, updated.id).await?;
    let model = PaceModel::from_row(&updated, updated_items);
    let term = db::find_term(pool, course.enrollment_term_id)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let all_paces = db::course_paces_not_deleted(pool, course.id).await?;
    let pace_json = course_pace_json(
        &call.ctx,
        pool,
        &model,
        &course,
        &term,
        &all_paces,
        flags.skip_selected_days,
        flags.mastery_paths,
        &zones,
        now,
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;

    Ok(call.json(json!({ "course_pace": pace_json, "progress": progress_val })))
}

/// `POST /api/v1/courses/:course_id/course_pacing/:id/publish` (`course_paces#publish`).
pub async fn publish_course_pace(call: Call, raw_course: String, raw_id: String) -> Outcome {
    let (course, pctx) = match super::load_context(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if let Some(res) = ensure_pacing_enabled(&call, &course) {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let Some(pace) = pctx.find_pace(&call, &course, &raw_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if let Some(res) = authorize_course(&call, &course, &["manage_course_content_edit"]).await? {
        return Ok(res);
    }
    let now = call.ctx.clock.now_naive();
    let progress = enqueue_course_pace_publish(pool, pace.id, None, now, now).await?;
    // `log_course_paces_publishing` only counts `paces_publishing`, whose
    // side effect (destroying orphaned progresses) still happens
    let all_paces = db::course_paces_not_deleted(pool, course.id).await.map_err(Fallback::after_write)?;
    super::index_page::load_paces_publishing(pool, &course, &all_paces).await.map_err(Fallback::after_write)?;
    Ok(call.json(progress.json(None, &call.origin)))
}

/// `POST /api/v1/courses/:course_id/course_pacing/bulk_create_enrollment_paces`
/// (`course_paces#bulk_create_enrollment_paces`): queues
/// `Course#bulk_assign_enrollment_paces` behind a `bulk_assign_paces`
/// progress. The action renders nothing: a 204 for a non-browser request.
pub async fn bulk_create_enrollment_paces(call: Call, raw_course: String) -> Outcome {
    let (course, _) = match super::load_context(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if let Some(res) = ensure_pacing_enabled(&call, &course) {
        return Ok(res);
    }
    if let Some(res) = authorize_course(&call, &course, &["manage_course_content_edit"]).await? {
        return Ok(res);
    }
    let cp = match call.params.require("course_pace") {
        Ok(cp @ Param::Hash(_)) => cp,
        // `require` hands a scalar back, and `permit` on it raises
        Ok(other) => {
            return Err(Fallback::raised("NoMethodError", format!("undefined method 'permit' for {}", crate::api::raised::receiver(other))));
        }
        Err(e) => return Ok(call.error(e)),
    };
    let has_unpermitted_hash = call.params.value("enrollment_ids").is_some_and(contains_hash);
    let enrollment_ids = match call.params.value("enrollment_ids") {
        Some(v) => param_ruby(v),
        None => canvas_jobs::ruby::RubyValue::Nil,
    };
    let create_params = bulk_create_params(cp);
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let shard = canvas_db::default_shard_id(pool).await?;
    let mut tx = pool.begin().await?;
    let progress = canvas_jobs::progress::create(&mut tx, "bulk_assign_paces", "Course", course.id, None, now).await?;
    if has_unpermitted_hash {
        // `Progress.create!` commits before `progress.process_job` calls `YAML.dump`,
        // where `ArbitraryStrongishParams#encode_with` raises `RuntimeError`
        tx.commit().await.map_err(Fallback::after_write)?;
        return Err(Fallback::after_write(crate::after_write::RubyError {
            class: "RuntimeError",
            message: "Strong parameters should not be dumped to YAML".into(),
        }));
    }
    let mut opts = canvas_jobs::ruby::progress_job_options(canvas_jobs::ruby::shard_id_from_default(shard));
    opts.priority = canvas_jobs::queue::priority::HIGH;
    canvas_jobs::ruby::progress_process_job(
        &mut tx,
        &progress,
        canvas_jobs::ruby::Target::ActiveRecord { class: "Course".into(), id: course.id },
        "bulk_assign_enrollment_paces",
        vec![enrollment_ids, create_params],
        vec![],
        opts,
        false,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    tx.commit().await.map_err(Fallback::after_write)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

fn contains_hash(p: &Param) -> bool {
    match p {
        Param::Hash(_) => true,
        Param::List(l) => l.iter().any(contains_hash),
        _ => false,
    }
}

/// A raw param as the job's YAML holds it: JSON numbers stay numbers.
fn param_ruby(p: &Param) -> canvas_jobs::ruby::RubyValue {
    use canvas_jobs::ruby::RubyValue as R;
    match p {
        Param::Null => R::Nil,
        Param::Bool(b) => R::Bool(*b),
        Param::Str(s) => R::Str(s.clone()),
        Param::Num(n) => match n.parse::<i64>() {
            Ok(i) => R::Int(i),
            Err(_) => n.parse::<f64>().map_or_else(|_| R::Str(n.clone()), R::Float),
        },
        Param::List(l) => R::Array(l.iter().map(param_ruby).collect()),
        Param::Hash(h) => R::HashWithIndifferentAccess(
            h.iter().map(|(k, v)| (R::Str(k.to_string()), param_ruby(v))).collect(),
        ),
    }
}

fn h_entries(p: &Param) -> impl Iterator<Item = (&String, &Param)> {
    let entries = match p {
        Param::Hash(h) => Some(h.iter()),
        _ => None,
    };
    entries.into_iter().flatten()
}

fn is_scalar(p: &Param) -> bool {
    !matches!(p, Param::List(_) | Param::Hash(_))
}

/// `params.require(:course_pace).permit(...)`'s `to_h` (`bulk_create_params`):
/// the scalar filters in order, then the hash filters, each kept only in the
/// shape its filter permits.
fn bulk_create_params(cp: &Param) -> canvas_jobs::ruby::RubyValue {
    use canvas_jobs::ruby::RubyValue as R;
    const SCALARS: [&str; 8] = [
        "course_id",
        "course_section_id",
        "user_id",
        "end_date",
        "exclude_weekends",
        "hard_end_dates",
        "workflow_state",
        "time_to_complete_calendar_days",
    ];
    const ITEM_KEYS: [&str; 3] = ["duration", "module_item_id", "root_account_id"];
    let permit_item = |item: &Param| {
        R::HashWithIndifferentAccess(
            ITEM_KEYS
                .iter()
                .filter_map(|k| item.get(k).filter(|v| is_scalar(v)).map(|v| (R::Str((*k).into()), param_ruby(v))))
                .collect(),
        )
    };
    let mut out = Vec::new();
    for k in SCALARS {
        if let Some(v) = cp.get(k).filter(|v| is_scalar(v)) {
            out.push((R::Str(k.into()), param_ruby(v)));
        }
    }
    // `hash_filter` skips a nil or false value
    let truthy = |k: &str| cp.get(k).filter(|v| !matches!(v, Param::Null | Param::Bool(false)));
    match truthy("course_pace_module_items_attributes") {
        Some(Param::List(l)) => {
            let items = l.iter().filter(|i| matches!(i, Param::Hash(_))).map(permit_item).collect();
            out.push((R::Str("course_pace_module_items_attributes".into()), R::Array(items)));
        }
        // `fields_for` style (every key an integer) is a hash of items
        Some(h @ Param::Hash(_)) if h_entries(h).next().is_some() && h_entries(h).all(|(k, _)| is_nested_key(k)) => {
            let items = h_entries(h)
                .filter(|(_, v)| matches!(v, Param::Hash(_)))
                .map(|(k, v)| (R::Str(k.clone()), permit_item(v)))
                .collect();
            out.push((R::Str("course_pace_module_items_attributes".into()), R::HashWithIndifferentAccess(items)));
        }
        Some(h @ Param::Hash(_)) => {
            out.push((R::Str("course_pace_module_items_attributes".into()), permit_item(h)));
        }
        _ => {}
    }
    if let Some(Param::List(l)) = truthy("selected_days_to_skip") {
        if l.iter().all(is_scalar) {
            out.push((R::Str("selected_days_to_skip".into()), param_ruby(&Param::List(l.clone()))));
        }
    }
    if let Some(v) = truthy("assignments_weighting") {
        if let Some(f) = arbitrary_filter(v) {
            out.push((R::Str("assignments_weighting".into()), f));
        }
    }
    R::HashWithIndifferentAccess(out)
}

/// `Parameters#nested_attribute?`: `/\A-?\d+\z/`.
fn is_nested_key(k: &str) -> bool {
    let d = k.strip_prefix('-').unwrap_or(k);
    !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())
}

/// `ArbitraryStrongishParams#recursive_arbitrary_filter`: nested hashes and
/// lists keep their permitted scalars (`to_h` makes each hash indifferent).
fn arbitrary_filter(v: &Param) -> Option<canvas_jobs::ruby::RubyValue> {
    use canvas_jobs::ruby::RubyValue as R;
    match v {
        Param::Hash(_) => Some(R::HashWithIndifferentAccess(
            h_entries(v).filter_map(|(k, v)| arbitrary_filter(v).map(|f| (R::Str(k.clone()), f))).collect(),
        )),
        Param::List(l) => Some(R::Array(l.iter().filter_map(arbitrary_filter).collect())),
        scalar => Some(param_ruby(scalar)),
    }
}

/// `DELETE /api/v1/courses/:course_id/course_pacing/:id` (`course_paces#destroy`).
pub async fn destroy_course_pace(call: Call, raw_course: String, raw_id: String) -> Outcome {
    let (course, pctx) = match super::load_context(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if let Some(res) = ensure_pacing_enabled(&call, &course) {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let Some(existing) = pctx.find_pace(&call, &course, &raw_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if let Some(res) = authorize_course(&call, &course, &["manage_course_content_delete"]).await? {
        return Ok(res);
    }
    let zones = PaceZones::load(&call.ctx, &course).await?;

    let is_primary = existing.workflow_state != "deleted"
        && existing.course_section_id.is_none()
        && existing.user_id.is_none();
    let was_published = existing.workflow_state == "active";
    if is_primary && was_published {
        return Ok(call.error(ApiError::Json(
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({ "success": false, "errors": crate::i18n::t_inferred(
                crate::api::locale::current(), "You cannot delete the default course pace.", &[],
            ) }),
        )));
    }

    if existing.workflow_state != "deleted" {
        if let Some(msg) = crate::master_courses::check_child_write_restrictions(
            pool,
            existing.migration_id.as_deref(),
            canvas_db::master_courses::RestrictedModel::CoursePace,
            &["workflow_state"],
        )
        .await?
        {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                crate::master_courses::locked_error_reporter_json(&msg),
            )));
        }
    }

    let all_paces = db::course_paces_not_deleted(pool, course.id).await?;
    let now = call.ctx.clock.now_naive();
    let deleted = if existing.workflow_state == "deleted" {
        existing.clone()
    } else {
        let row = db::soft_delete_course_pace(pool, existing.id, now)
            .await?
            .ok_or(crate::api::Fallback::AFTER_WRITE)?;
        crate::master_courses::mark_downstream_if_child(
            pool,
            "CoursePace",
            existing.id,
            existing.migration_id.as_deref(),
            canvas_db::master_courses::RestrictedModel::CoursePace,
            &["workflow_state"],
            true,
            now,
        )
        .await?;
        row
    };

    let remaining_paces = db::course_paces_not_deleted(pool, course.id).await?;
    if was_published {
        republish_affected_enrollments(pool, &course, &existing, &all_paces, &remaining_paces, now)
            .await?;
    }

    let flags = course_flags(&call, &course)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    let term = db::find_term(pool, course.enrollment_term_id)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let model = PaceModel::from_row(&deleted, vec![]);
    let pace_json = course_pace_json(
        &call.ctx,
        pool,
        &model,
        &course,
        &term,
        &remaining_paces,
        flags.skip_selected_days,
        flags.mastery_paths,
        &zones,
        now,
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;

    Ok(call.json(json!({ "course_pace": pace_json })))
}

/// `CoursePace#republish_paces_for_affected_enrollments` (`app/models/course_pace.rb:244`).
async fn republish_affected_enrollments(
    pool: &canvas_db::PgPool,
    course: &CourseRow,
    deleted_pace: &CoursePaceRow,
    paces_before: &[CoursePaceRow],
    remaining_paces: &[CoursePaceRow],
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    use std::collections::BTreeMap;

    let active = db::active_student_enrollments_in_course(pool, course.id).await?;
    let user_pace_users: HashSet<i64> = paces_before
        .iter()
        .filter(|p| p.id != deleted_pace.id)
        .filter_map(|p| p.user_id)
        .collect();
    let sec_pace_secs: HashSet<i64> = paces_before
        .iter()
        .filter(|p| p.id != deleted_pace.id)
        .filter_map(|p| p.course_section_id)
        .collect();

    let affected: Vec<_> = if let Some(uid) = deleted_pace.user_id {
        active.iter().filter(|e| e.user_id == uid).collect()
    } else if let Some(sid) = deleted_pace.course_section_id {
        active
            .iter()
            .filter(|e| e.course_section_id == sid && !user_pace_users.contains(&e.user_id))
            .collect()
    } else {
        active
            .iter()
            .filter(|e| !user_pace_users.contains(&e.user_id) && !sec_pace_secs.contains(&e.course_section_id))
            .collect()
    };
    if affected.is_empty() {
        return Ok(());
    }

    let primary_published_id = remaining_paces
        .iter()
        .find(|p| p.workflow_state == "active" && p.course_section_id.is_none() && p.user_id.is_none())
        .map(|p| p.id);

    let mut sections_by_user: BTreeMap<i64, HashSet<i64>> = BTreeMap::new();
    for e in &active {
        sections_by_user
            .entry(e.user_id)
            .or_default()
            .insert(e.course_section_id);
    }

    let mut grouped: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
    for e in affected {
        let user_secs = sections_by_user.get(&e.user_id);
        let fallback_pace_id = remaining_paces
            .iter()
            .filter(|p| {
                p.workflow_state == "active"
                    && p.course_section_id
                        .is_some_and(|sid| user_secs.is_some_and(|s| s.contains(&sid)))
            })
            .max_by_key(|p| p.id)
            .map(|p| p.id)
            .or(primary_published_id);
        if let Some(pid) = fallback_pace_id {
            grouped.entry(pid).or_default().push(e.id);
        }
    }

    let delay_secs: i64 = canvas_db::settings::get(pool, "course_pace_publish_interval")
        .await?
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(300);
    let run_at = now + chrono::TimeDelta::seconds(delay_secs);
    for (pace_id, enr_ids) in grouped {
        enqueue_course_pace_publish(pool, pace_id, Some(enr_ids), run_at, now).await?;
    }
    Ok(())
}

/// `ContentTag#update_course_pace_module_items` for a saved, not deleted
/// module item in a course with `enable_course_paces`.
pub(crate) async fn update_course_pace_module_items(
    pool: &canvas_db::PgPool,
    course_id: i64,
    tag_id: i64,
    saved_change_to_position: bool,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let mut run_at = None;
    for (pace_id, root_account_id) in canvas_db::pacing_rows::published_pace_ids(pool, course_id).await? {
        let republish = match canvas_db::pacing_rows::pace_module_item_id(pool, pace_id, tag_id).await? {
            // `create(duration: 0)`; an invalid one isn't saved and
            // `destroy` on it leaves it `destroyed?`
            None => {
                if canvas_db::pacing_rows::tag_has_assignment(pool, tag_id).await? {
                    canvas_db::pacing_rows::insert_pace_module_item(pool, pace_id, tag_id, root_account_id, now).await?;
                }
                true
            }
            Some(id) if !canvas_db::pacing_rows::tag_has_assignment(pool, tag_id).await? => {
                canvas_db::pacing_rows::delete_pace_module_item(pool, id).await?;
                true
            }
            Some(_) => saved_change_to_position,
        };
        if republish {
            let at = match run_at {
                Some(at) => at,
                None => {
                    let secs: i64 = canvas_db::settings::get(pool, "course_pace_publish_interval")
                        .await?
                        .and_then(|s| s.trim().parse().ok())
                        .unwrap_or(300);
                    *run_at.insert(now + chrono::TimeDelta::seconds(secs))
                }
            };
            enqueue_course_pace_publish(pool, pace_id, None, at, now).await?;
        }
    }
    Ok(())
}

/// CoursePace.pace_for_context(enrollment) followed by
/// CoursePaceDueDatesCalculator#get_due_dates(by_assignment: true).
pub(crate) async fn mastery_path_dates(
    call: &Call,
    course_id: i64,
    student: i64,
) -> Result<Option<std::collections::HashMap<i64, chrono::NaiveDateTime>>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let paces = db::course_paces_not_deleted(pool, course_id).await?;
    if paces.is_empty() {
        return Ok(None);
    }
    let Some(enrollment) = db::latest_active_student_enrollment(pool, course_id, student).await? else {
        return Ok(None);
    };
    // Prefer student, then section, then primary, published before draft at each level.
    let Some(pace) = paces
        .iter()
        .filter_map(|pace| {
            let priority = match (pace.user_id, pace.course_section_id) {
                (Some(uid), _) if uid == student => 0,
                (None, Some(section)) if section == enrollment.course_section_id => 1,
                (None, None) => 2,
                _ => return None,
            };
            Some(((priority, pace.published_at.is_none()), pace))
        })
        .min_by_key(|(key, _)| *key)
        .map(|(_, pace)| pace)
    else {
        return Ok(None);
    };
    Ok(Some(pace_assignment_dates(call, pace, &enrollment, false).await?.0.into_iter().collect()))
}

/// Use the course zone and compress the stored pace when publishing.
/// The mastery path caller has already picked the applicable student pace.
pub async fn pace_assignment_dates(
    call: &Call,
    pace: &CoursePaceRow,
    enrollment: &db::EnrollmentRow,
    publish: bool,
) -> Result<
    (
        Vec<(i64, chrono::NaiveDateTime)>,
        crate::routes::calendar::tz::CalTz,
    ),
    Fallback,
> {
    let pool = call.ctx.app.db.default_pool();
    let course_id = pace.course_id;
    let course = db::find_course(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let term = db::find_term(pool, course.enrollment_term_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let mut zones = PaceZones::load(&call.ctx, &course).await?;
    if publish {
        zones.request = zones.course.clone();
    }
    let start = super::presenter::enrollment_start(pool, &course, &term, Some(enrollment))
        .await?
        .unwrap_or(enrollment.created_at);
    let flags = course_flags(call, &course).await?;
    let mut blackouts: Vec<_> = db::course_blackout_dates(pool, course_id)
        .await?
        .into_iter()
        .map(|bd| (bd.start_date, bd.end_date))
        .collect();
    let mut codes: Vec<_> = db::account_chain(pool, course.account_id)
        .await?
        .iter()
        .map(|a| format!("account_{}", a.id))
        .collect();
    codes.push(format!("course_{course_id}"));
    for event in db::calendar_event_blackout_dates(pool, &codes).await? {
        if let (Some(s), Some(e)) = (event.start_at, event.end_at) {
            blackouts.push((zones.request_date(s), zones.request_date(e)));
        }
    }
    let model = PaceModel::from_row(
        pace,
        db::pace_module_items_stored_order(pool, pace.id).await?,
    );
    let cfg = DateConfig::build(
        flags.skip_selected_days,
        &model.selected_days_to_skip,
        model.exclude_weekends,
        &blackouts,
    )?;
    let mut items = Vec::new();
    for item in model.items {
        let Some(id) =
            canvas_db::module_course_paces::tag_assignment_id(pool, item.module_item_id).await?
        else {
            continue;
        };
        items.push(CompressItem {
            id: None,
            module_item_id: id,
            duration: item.duration,
            module_position: 0,
            item_position: 0,
        });
    }
    let first = zones.request_date(start);
    if publish {
        let end = pace
            .end_date
            .or_else(|| course.conclude_at.map(|t| zones.request_date(t)))
            .or_else(|| term.end_at.map(|t| zones.request_date(t)));
        items = compress::compress(&cfg, items, false, first, end)?;
    }
    let dates = compress::get_due_dates(&cfg, &items, false, first)?;
    Ok((
        dates
            .into_iter()
            .map(|(id, date)| {
                let wall = chrono::DateTime::from_timestamp(date.midnight_seconds(), 0)
                    .ok_or_else(|| Fallback::raised("RangeError", "time out of range".into()))?;
                Ok((
                    id,
                    zones
                        .course
                        .local_to_utc(super::super::assignments::fancy_midnight(wall.naive_utc())),
                ))
            })
            .collect::<Result<_, Fallback>>()?,
        zones.course,
    ))
}
