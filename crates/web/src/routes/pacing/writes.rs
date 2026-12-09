//! Write and calculation endpoints for `pacing`:
//! - `PUT /api/v1/courses/:course_id/blackout_dates` (`blackout_dates#bulk_update`)
//! - `POST /api/v1/courses/:course_id/course_pacing/compress_dates` (`course_paces#compress_dates`)
//! - `POST /api/v1/courses/:course_id/course_pacing` (`course_paces#create`)
//! - `PUT /api/v1/courses/:course_id/course_pacing/:id` (`course_paces#update`)
//! - `DELETE /api/v1/courses/:course_id/course_pacing/:id` (`course_paces#destroy`)

use std::collections::HashSet;

use axum::http::StatusCode;
use axum::response::IntoResponse;
use canvas_db::pacing_rows::{
    self as db, BlackoutDateInput, CoursePaceRow, CourseRow, PaceModuleItemWriteInput, PaceWriteInput,
};
use chrono::NaiveDate;
use serde_json::{Map, Value, json};

use super::compress::{self, CompressItem, DateConfig};
use super::presenter::{
    PaceItemModel, PaceModel, PaceZones, TagBundle, blackout_date_json, course_pace_json,
    pace_start_and_end_dates,
};
use super::{Outcome, authorize_course, course_flags, ensure_pacing_enabled, find_course};
use crate::api::error::{RecordError, record_invalid};
use crate::api::{ApiError, Call, Fallback, Param};

/// Parse a date string as Ruby `Date.parse` handles ISO dates (`YYYY-MM-DD` or `YYYY-MM-DDTHH:MM:SS...`).
/// ActiveModel's Date cast of a string.
fn parse_date(raw: &str) -> Result<Option<NaiveDate>, Fallback> {
    Ok(crate::time_parse::date_cast(raw)?)
}

fn parse_i64_param(p: Option<&Param>) -> Result<Option<i64>, Fallback> {
    match p {
        None | Some(Param::Null) => Ok(None),
        Some(Param::Str(s)) if s.trim().is_empty() => Ok(None),
        Some(other) => {
            let t = other.text().ok_or(Fallback("non-scalar id param"))?;
            let id = t.parse::<i64>().map_err(|_| Fallback("non-numeric id param"))?;
            Ok(Some(id))
        }
    }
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

    // `params.permit(blackout_dates: [...])` drops a scalar: `nil.pluck`
    let incoming_raw = match call.params.value("blackout_dates") {
        Some(Param::List(l)) => l,
        None | Some(Param::Null | Param::Str(_) | Param::Num(_) | Param::Bool(_)) => {
            return Err(Fallback::nil_method("pluck"));
        }
        Some(Param::Hash(_)) => return Err(Fallback("hash blackout_dates param")),
    };

    let mut incoming = Vec::with_capacity(incoming_raw.len());
    for item in incoming_raw {
        if !matches!(item, Param::Hash(_)) {
            return Err(Fallback("non-object blackout_date item"));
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
        let start = d.start.clone().unwrap_or(Some(row.start_date));
        let end = d.end.clone().unwrap_or(Some(row.end_date));
        let title = d.title.clone().unwrap_or_else(|| Some(row.event_title.clone()));
        let (start, end, title) = match blackout_valid(start, end, title)? {
            Ok(v) => v,
            Err(errors) => return Ok(record_invalid(&call, &errors)),
        };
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
    start: Option<Option<NaiveDate>>,
    end: Option<Option<NaiveDate>>,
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
            Some(v @ (Param::Str(_) | Param::Num(_))) => {
                let raw = v.text().unwrap_or_default().to_string();
                let to_i = crate::api::raised::param_to_i(v).map_err(crate::api::raised::before_write)?;
                (BlackoutId::Present(raw), i64::try_from(to_i).unwrap_or(0))
            }
            Some(_) => return Err(Fallback("blackout date id that isn't a string")),
        };
        let attrs = super::blackout_dates::cast_attrs(item)?;
        Ok(Self { id, id_to_i, start: attrs.start_date, end: attrs.end_date, title: attrs.event_title })
    }
}

/// `create!`/`update!` on a blackout date: `RecordInvalid`, which the API
/// answers with a 422 (`Err`). Nothing stays written: the action's
/// transaction rolls back.
fn blackout_valid(
    start: Option<NaiveDate>,
    end: Option<NaiveDate>,
    title: Option<String>,
) -> Result<Result<(NaiveDate, NaiveDate, String), Vec<RecordError<'static>>>, Fallback> {
    let errors = super::blackout_dates::validate(start, end, title.as_deref())?;
    Ok(match (start, end, title) {
        (Some(s), Some(e), Some(t)) if errors.is_empty() => Ok((s, e, t)),
        _ => Err(errors),
    })
}

pub(super) struct ParsedPaceParams {
    pub(super) course_section_id: Option<i64>,
    pub(super) user_id: Option<i64>,
    pub(super) end_date: Option<NaiveDate>,
    /// `None`: not given; `Some(None)`: given as nil.
    pub(super) exclude_weekends: Option<Option<bool>>,
    pub(super) hard_end_dates: Option<Option<bool>>,
    pub(super) workflow_state: Option<String>,
    pub(super) time_to_complete_calendar_days: Option<i32>,
    pub(super) selected_days_to_skip: Option<Vec<String>>,
    pub(super) assignments_weighting: Option<String>,
    pub(super) items: Option<Vec<ParsedItemParam>>,
    pub(super) start_date_override: Option<NaiveDate>,
}

pub(super) struct ParsedItemParam {
    pub(super) id: Option<i64>,
    /// 0 when `keeps_module_item`.
    pub(super) module_item_id: i64,
    /// An existing item (`id`) given without `module_item_id`: nested
    /// attributes keep its module item.
    pub(super) keeps_module_item: bool,
    pub(super) duration: i32,
    pub(super) root_account_id: Option<i64>,
}

/// `params.require(key).permit(...)`: `Ok(Err(_))` is its
/// `ParameterMissing`.
pub(super) fn parse_pace_params(call: &Call, key: &str, allow_item_id: bool) -> Result<Result<ParsedPaceParams, ApiError>, Fallback> {
    let cp = match call.params.require(key) {
        Ok(cp @ Param::Hash(_)) => cp,
        Ok(_) => return Err(Fallback("non-object course_pace param")),
        Err(e) => return Ok(Err(e)),
    };

    let mut course_section_id = parse_i64_param(cp.get("course_section_id"))?;
    let mut user_id = parse_i64_param(cp.get("user_id"))?;

    // `set_context_ids_in`
    let context_id = parse_i64_param(cp.get("context_id"))?;
    let context_type = cp.get("context_type").and_then(Param::text).filter(|s| !s.is_empty());
    if let (Some(cid), Some(ct)) = (context_id, context_type) {
        if ct == "Section" {
            course_section_id = Some(cid);
        } else if ct == "Enrollment" {
            user_id = Some(cid);
        }
    }

    let end_date = match cp.get("end_date") {
        None | Some(Param::Null) => None,
        Some(Param::Str(s)) if s.trim().is_empty() => None,
        Some(other) => parse_date(other.text().ok_or(Fallback("non-string end_date"))?)?,
    };

    let start_date_override = match cp.get("start_date") {
        None | Some(Param::Null) => None,
        Some(Param::Str(s)) if s.trim().is_empty() => None,
        Some(other) => {
            let s = other.text().ok_or(Fallback("non-string start_date"))?;
            // `Date.parse` (with two-digit year completion) isn't ported: a
            // leading `YYYY-MM-DD` only
            let t = s.trim();
            let lead = t.get(..10).and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());
            Some(lead.ok_or(Fallback("unparseable start_date"))?)
        }
    };

    let exclude_weekends = parse_bool_param(cp.get("exclude_weekends"));
    let hard_end_dates = parse_bool_param(cp.get("hard_end_dates"));

    let workflow_state = cp
        .get("workflow_state")
        .and_then(Param::text)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let time_to_complete_calendar_days = match parse_i64_param(cp.get("time_to_complete_calendar_days"))? {
        Some(n) => Some(i32::try_from(n).map_err(|_| Fallback("time_to_complete_calendar_days overflow"))?),
        None => None,
    };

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
        None | Some(Param::Null) => None,
        Some(Param::List(list)) if list.is_empty() => None,
        Some(_) => return Err(Fallback("non-empty assignments_weighting")),
    };

    let items = match cp.get("course_pace_module_items_attributes") {
        None | Some(Param::Null) => None,
        Some(Param::List(list)) => {
            let mut out = Vec::with_capacity(list.len());
            for item in list {
                let Param::Hash(_) = item else {
                    return Err(Fallback("non-object module item"));
                };
                let id = if allow_item_id { parse_i64_param(item.get("id"))? } else { None };
                let (module_item_id, keeps_module_item) = match parse_i64_param(item.get("module_item_id"))? {
                    Some(m) => (m, false),
                    None if id.is_some() => (0, true),
                    None => return Err(Fallback("missing module_item_id")),
                };
                let duration = match parse_i64_param(item.get("duration"))? {
                    Some(d) => i32::try_from(d).map_err(|_| Fallback("duration overflow"))?,
                    None => 0,
                };
                let root_account_id = parse_i64_param(item.get("root_account_id"))?;
                out.push(ParsedItemParam { id, module_item_id, keeps_module_item, duration, root_account_id });
            }
            Some(out)
        }
        _ => return Err(Fallback("non-list course_pace_module_items_attributes")),
    };

    Ok(Ok(ParsedPaceParams {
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
    }))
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

    let parsed = match parse_pace_params(&call, "course_pace", false)? {
        Ok(p) => p,
        Err(e) => return Ok(call.error(e)),
    };
    if parsed.course_section_id.is_some() && parsed.user_id.is_some() {
        return Ok(call.error(ApiError::Json(
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({ "success": false, "errors": ["Only one of course_section_id and user_id can be given"] }),
        )));
    }

    let items_in = parsed.items.unwrap_or_default();
    let tag_ids: Vec<i64> = items_in.iter().map(|i| i.module_item_id).collect();
    let tags = db::content_tags_by_ids(pool, &tag_ids).await?;
    let bundle = TagBundle::load(pool, tags).await?;

    // Validate every item is an assignable context_module tag
    for it in &items_in {
        let valid = bundle
            .tags
            .get(&it.module_item_id)
            .is_some_and(|t| t.tag_type.as_deref() == Some("context_module"))
            && bundle.assignment_ids.contains_key(&it.module_item_id);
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

    let selected_days = parsed
        .selected_days_to_skip
        .unwrap_or_else(|| vec!["sat".into(), "sun".into()]);
    let pace_model = PaceModel {
        id: None,
        course_id: course.id,
        course_section_id: parsed.course_section_id,
        user_id: parsed.user_id,
        workflow_state: parsed.workflow_state.unwrap_or_else(|| "unpublished".into()),
        end_date: parsed.end_date,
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
                module_item_id: i.module_item_id,
            })
            .collect(),
    };

    let (pace_start_dt, _, _, _) =
        pace_start_and_end_dates(pool, &pace_model, &course, &term, &all_paces, &zones, now).await?;
    // `Time.use_zone(@course.time_zone)` from here on
    let local_date = |t: chrono::NaiveDateTime| zones.course.utc_to_local(t).date();
    let start_date = parsed.start_date_override.unwrap_or_else(|| local_date(pace_start_dt));
    if let Some(end_d) = parsed.end_date {
        // `@course_pace.end_date` is the course's midnight; a parsed `Date`
        // compares as midnight UTC, `start_date` as its instant
        let start_instant = match parsed.start_date_override {
            Some(d) => d.and_time(chrono::NaiveTime::MIN),
            None => pace_start_dt,
        };
        if zones.course_midnight(end_d) < start_instant {
            return Ok(call.error(ApiError::Json(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "success": false, "errors": "End date cannot be before start date" }),
            )));
        }
    }

    // Collect blackout dates: DB course blackout_dates + optional param blackout_dates + calendar event blackout_dates
    let mut blackout_ranges: Vec<(NaiveDate, NaiveDate)> = db::course_blackout_dates(pool, course.id)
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
        let tag = &bundle.tags[&it.module_item_id];
        let cm_pos = tag
            .context_module_id
            .and_then(|cm_id| bundle.modules.get(&cm_id))
            .and_then(|cm| cm.position)
            .unwrap_or(0);
        compress_items.push(CompressItem {
            id: None,
            module_item_id: it.module_item_id,
            duration: it.duration,
            module_position: cm_pos,
            item_position: tag.position.unwrap_or(0),
        });
    }

    let effective_end = parsed
        .end_date
        .or_else(|| course.conclude_at.map(local_date))
        .or_else(|| term.end_at.map(local_date));

    let compressed = compress::compress(&cfg, compress_items, false, start_date, effective_end)?;
    let due_dates = compress::get_due_dates(&cfg, &compressed, false, start_date)?;

    let mut out = Map::new();
    for (k, d) in due_dates {
        // `due_date.in_time_zone(course.time_zone).midnight`
        out.insert(k.to_string(), json!(crate::time_parse::oj_time(&zones.course, zones.course_midnight(d))));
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
    if matches!(pctx, super::PaceContext::Section(_)) {
        // `section.course_paces.new` takes no course_id from the section
        return Err(Fallback("create course_pace in a section context"));
    }
    let pool = call.ctx.app.db.default_pool();
    let zones = PaceZones::load(&call.ctx, &course).await?;

    let flags = course_flags(&call, &course).await?;
    let parsed = match parse_pace_params(&call, "course_pace", false)? {
        Ok(p) => p,
        Err(e) => return Ok(call.error(e)),
    };

    let will_publish = if flags.draft_state {
        parsed.workflow_state.as_deref() == Some("active")
    } else {
        true
    };

    if parsed.course_section_id.is_some() && parsed.user_id.is_some() {
        return Ok(call.error(ApiError::Json(
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({ "success": false, "errors": ["Only one of course_section_id and user_id can be given"] }),
        )));
    }

    let items_in = parsed.items.unwrap_or_default();
    let tag_ids: Vec<i64> = items_in.iter().map(|i| i.module_item_id).collect();
    let tags = db::content_tags_by_ids(pool, &tag_ids).await?;
    let bundle = TagBundle::load(pool, tags).await?;
    for it in &items_in {
        let valid = bundle
            .tags
            .get(&it.module_item_id)
            .is_some_and(|t| t.tag_type.as_deref() == Some("context_module"))
            && bundle.assignment_ids.contains_key(&it.module_item_id);
        if !valid {
            return Ok(call.error(ApiError::Json(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "success": false, "errors": ["Course pace module items module item is not assignable"] }),
            )));
        }
    }

    let now = call.ctx.clock.now_naive();
    let write_input = PaceWriteInput {
        course_id: course.id,
        course_section_id: parsed.course_section_id,
        user_id: parsed.user_id,
        workflow_state: parsed.workflow_state.unwrap_or_else(|| "unpublished".into()),
        end_date: parsed.end_date,
        exclude_weekends: parsed.exclude_weekends.unwrap_or(Some(true)),
        hard_end_dates: parsed.hard_end_dates.unwrap_or(Some(false)),
        root_account_id: course.root_account_id,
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
            module_item_id: i.module_item_id,
            duration: i.duration,
            root_account_id: i.root_account_id.unwrap_or(course.root_account_id),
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
    let term = db::find_term(pool, course.enrollment_term_id)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let all_paces = db::course_paces_not_deleted(pool, course.id).await?;
    let pace_json = course_pace_json(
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
    let parsed = match parse_pace_params(&call, "course_pace", true)? {
        Ok(p) => p,
        Err(e) => return Ok(call.error(e)),
    };
    if parsed.items.as_ref().is_some_and(|items| items.iter().any(|i| i.keeps_module_item)) {
        return Err(Fallback("missing module_item_id"));
    }
    let should_publish_flag = flags.draft_state
        && (existing.workflow_state == "active" || parsed.workflow_state.as_deref() == Some("active"));
    let next_state = if should_publish_flag {
        "active".to_string()
    } else {
        parsed
            .workflow_state
            .clone()
            .unwrap_or_else(|| existing.workflow_state.clone())
    };
    let will_publish = should_publish_flag || next_state == "active";

    let next_sec = parsed.course_section_id.or(existing.course_section_id);
    let next_user = parsed.user_id.or(existing.user_id);
    if next_sec.is_some() && next_user.is_some() {
        return Ok(call.error(ApiError::Json(
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({ "success": false, "errors": ["Only one of course_section_id and user_id can be given"] }),
        )));
    }

    let item_inputs = if let Some(items_in) = parsed.items {
        let tag_ids: Vec<i64> = items_in.iter().map(|i| i.module_item_id).collect();
        let tags = db::content_tags_by_ids(pool, &tag_ids).await?;
        let bundle = TagBundle::load(pool, tags).await?;
        for it in &items_in {
            let valid = bundle
                .tags
                .get(&it.module_item_id)
                .is_some_and(|t| t.tag_type.as_deref() == Some("context_module"))
                && bundle.assignment_ids.contains_key(&it.module_item_id);
            if !valid {
                return Ok(call.error(ApiError::Json(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    json!({ "success": false, "errors": ["Course pace module items module item is not assignable"] }),
                )));
            }
        }
        Some(
            items_in
                .into_iter()
                .map(|i| PaceModuleItemWriteInput {
                    id: i.id,
                    module_item_id: i.module_item_id,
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
    let write_input = PaceWriteInput {
        course_id: course.id,
        course_section_id: next_sec,
        user_id: next_user,
        workflow_state: next_state,
        end_date: if has_field("end_date") { parsed.end_date } else { existing.end_date },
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
    let enrollment_ids = match call.params.value("enrollment_ids") {
        Some(Param::Hash(_)) => return Err(Fallback("bulk enrollment_ids as a hash")),
        Some(v) => param_ruby(v),
        None => canvas_jobs::ruby::RubyValue::Nil,
    };
    let create_params = bulk_create_params(cp);
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let shard = canvas_db::default_shard_id(pool).await?;
    let mut tx = pool.begin().await?;
    let progress = canvas_jobs::progress::create(&mut tx, "bulk_assign_paces", "Course", course.id, None, now).await?;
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
            json!({ "success": false, "errors": "You cannot delete the default course pace." }),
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

pub(crate) async fn enqueue_course_pace_publish(
    pool: &canvas_db::PgPool,
    pace_id: i64,
    enrollment_ids: Option<Vec<i64>>,
    run_at: chrono::NaiveDateTime,
    now: chrono::NaiveDateTime,
) -> Result<canvas_jobs::progress::Progress, Fallback> {
    let shard = canvas_db::default_shard_id(pool).await?;
    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    let progress = canvas_jobs::progress::create(
        &mut tx,
        "course_pace_publish",
        "CoursePace",
        pace_id,
        None,
        now,
    )
    .await?;
    run_publish_progress(&mut tx, shard, &progress, pace_id, enrollment_ids, run_at, now).await?;
    tx.commit().await?;
    Ok(progress)
}

/// `CoursePace#run_publish_progress`: `progress.process_job(pace, :publish)`
/// as the pace's publish singleton.
pub(crate) async fn run_publish_progress(
    conn: &mut canvas_db::PgConnection,
    shard: i64,
    progress: &canvas_jobs::progress::Progress,
    pace_id: i64,
    enrollment_ids: Option<Vec<i64>>,
    run_at: chrono::NaiveDateTime,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_jobs::queue::OnConflict;
    use canvas_jobs::ruby::{
        RubyValue, Target, progress_job_options, progress_process_job, shard_id_from_default,
    };

    let global_id = shard * 10_000_000_000_000 + pace_id;
    let mut opts = progress_job_options(shard_id_from_default(shard));
    opts.run_at = Some(run_at);
    opts.singleton = Some(format!("course_pace_publish:{global_id}"));
    opts.on_conflict = Some(OnConflict::Overwrite);
    let enr_val = match enrollment_ids {
        Some(ids) => RubyValue::Array(ids.into_iter().map(RubyValue::Int).collect()),
        None => RubyValue::Nil,
    };
    progress_process_job(
        conn,
        progress,
        Target::ActiveRecord {
            class: "CoursePace".into(),
            id: pace_id,
        },
        "publish",
        vec![],
        vec![("enrollment_ids".into(), enr_val)],
        opts,
        false,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    Ok(())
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
