//! Write and calculation endpoints for `pacing`:
//! - `PUT /api/v1/courses/:course_id/blackout_dates` (`blackout_dates#bulk_update`)
//! - `POST /api/v1/courses/:course_id/course_pacing/compress_dates` (`course_paces#compress_dates`)
//! - `POST /api/v1/courses/:course_id/course_pacing` (`course_paces#create`)
//! - `PUT /api/v1/courses/:course_id/course_pacing/:id` (`course_paces#update`)
//! - `DELETE /api/v1/courses/:course_id/course_pacing/:id` (`course_paces#destroy`)

use std::collections::HashSet;

use axum::http::StatusCode;
use canvas_db::pacing_rows::{
    self as db, BlackoutDateInput, CoursePaceRow, CourseRow, PaceModuleItemWriteInput, PaceWriteInput,
};
use chrono::NaiveDate;
use serde_json::{Map, Value, json};

use super::compress::{self, CompressItem, DateConfig};
use super::presenter::{
    PaceItemModel, PaceModel, TagBundle, blackout_date_json, course_pace_json, fmt_date_midnight_utc,
    pace_start_and_end_dates,
};
use super::{Outcome, authorize_course, course_flags, ensure_pacing_enabled, ensure_utc_course, find_course};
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

fn parse_bool_param(p: Option<&Param>, default: bool) -> Result<bool, Fallback> {
    match p {
        None | Some(Param::Null) => Ok(default),
        Some(Param::Bool(b)) => Ok(*b),
        Some(other) => match other.text().map(str::to_ascii_lowercase).as_deref() {
            Some("true" | "1" | "t" | "yes" | "y" | "on") => Ok(true),
            Some("false" | "0" | "f" | "no" | "n" | "off") => Ok(false),
            Some("") => Ok(default),
            _ => Err(Fallback("non-boolean param")),
        },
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

    let mut parsed = Vec::with_capacity(incoming_raw.len());
    for item in incoming_raw {
        let Param::Hash(_) = item else {
            return Err(Fallback("non-object blackout_date item"));
        };
        let id = parse_i64_param(item.get("id"))?;
        let start_str = item.get("start_date").and_then(Param::text).ok_or(Fallback("blackout_date validation"))?;
        let end_str = item.get("end_date").and_then(Param::text).ok_or(Fallback("blackout_date validation"))?;
        let title = item.get("event_title").and_then(Param::text).ok_or(Fallback("blackout_date validation"))?;
        if title.is_empty() || title.chars().count() > 255 {
            return Err(Fallback("blackout_date validation"));
        }
        // a date that casts to nil fails `create!`/`update!`'s presence validation
        let start_date = parse_date(start_str)?.ok_or(Fallback("blackout_date validation"))?;
        let end_date = parse_date(end_str)?.ok_or(Fallback("blackout_date validation"))?;
        if end_date < start_date {
            return Err(Fallback("blackout_date validation"));
        }
        parsed.push(BlackoutDateInput {
            id,
            start_date,
            end_date,
            event_title: title.to_string(),
        });
    }

    let pool = call.ctx.app.db.default_pool();
    let existing = db::course_blackout_dates(pool, course.id).await?;
    let incoming_ids: HashSet<i64> = parsed.iter().filter_map(|d| d.id).collect();
    let delete_ids: Vec<i64> = existing
        .iter()
        .map(|d| d.id)
        .filter(|id| !incoming_ids.contains(id))
        .collect();
    let updates: Vec<BlackoutDateInput> = parsed.iter().filter(|d| d.id.is_some()).cloned().collect();
    let creates: Vec<BlackoutDateInput> = parsed.into_iter().filter(|d| d.id.is_none()).collect();

    let now = call.ctx.clock.now_naive();
    let Some(final_rows) =
        db::bulk_update_blackout_dates(pool, course.id, course.root_account_id, &delete_ids, &updates, &creates, now)
            .await?
    else {
        return Ok(call.error(ApiError::NotFound));
    };

    let json_rows: Vec<Value> = final_rows.iter().map(blackout_date_json).collect();
    Ok(call.json(Value::Array(json_rows)))
}

pub(super) struct ParsedPaceParams {
    pub(super) course_section_id: Option<i64>,
    pub(super) user_id: Option<i64>,
    pub(super) end_date: Option<NaiveDate>,
    pub(super) exclude_weekends: bool,
    pub(super) hard_end_dates: bool,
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

    let exclude_weekends = parse_bool_param(cp.get("exclude_weekends"), true)?;
    let hard_end_dates = parse_bool_param(cp.get("hard_end_dates"), false)?;

    let workflow_state = cp
        .get("workflow_state")
        .and_then(Param::text)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let time_to_complete_calendar_days = match parse_i64_param(cp.get("time_to_complete_calendar_days"))? {
        Some(n) => Some(i32::try_from(n).map_err(|_| Fallback("time_to_complete_calendar_days overflow"))?),
        None => None,
    };

    let selected_days_to_skip = match cp.get("selected_days_to_skip") {
        None | Some(Param::Null) => None,
        Some(Param::List(list)) => {
            let mut days = Vec::with_capacity(list.len());
            for v in list {
                let s = v.text().ok_or(Fallback("non-string selected_days_to_skip"))?;
                days.push(s.to_string());
            }
            Some(days)
        }
        _ => return Err(Fallback("non-list selected_days_to_skip")),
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
    if call.params.has("enrollment_id") || call.params.has("course_section_id") {
        return Err(Fallback("compress_dates with non-course context param"));
    }
    let course = match find_course(&call, &raw_course).await? {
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
    ensure_utc_course(&call, &course, &chain).await?;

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
        exclude_weekends: parsed.exclude_weekends,
        selected_days_to_skip: selected_days.clone(),
        hard_end_dates: parsed.hard_end_dates,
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
        pace_start_and_end_dates(pool, &pace_model, &course, &term, &all_paces, now).await?;
    let start_date = parsed.start_date_override.unwrap_or_else(|| pace_start_dt.date());
    if let Some(end_d) = parsed.end_date {
        if end_d < start_date {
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
            blackout_ranges.push((s.date(), e.date()));
        }
    }

    let cfg = DateConfig::build(
        flags.skip_selected_days,
        &selected_days,
        parsed.exclude_weekends,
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
        .or_else(|| course.conclude_at.map(|d| d.date()))
        .or_else(|| term.end_at.map(|d| d.date()));

    let compressed = compress::compress(&cfg, compress_items, false, start_date, effective_end)?;
    let due_dates = compress::get_due_dates(&cfg, &compressed, false, start_date)?;

    let mut out = Map::new();
    for (k, d) in due_dates {
        out.insert(k.to_string(), Value::String(fmt_date_midnight_utc(d)));
    }
    Ok(call.json(Value::Object(out)))
}

/// `POST /api/v1/courses/:course_id/course_pacing` (`course_paces#create`).
pub async fn create_course_pace(call: Call, raw_course: String) -> Outcome {
    if call.params.has("enrollment_id") || call.params.has("course_section_id") {
        return Err(Fallback("create course_pace with non-course context param"));
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if let Some(res) = ensure_pacing_enabled(&call, &course) {
        return Ok(res);
    }
    if let Some(res) = authorize_course(&call, &course, &["manage_course_content_add"]).await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let chain = db::account_chain(pool, course.account_id).await?;
    ensure_utc_course(&call, &course, &chain).await?;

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
        exclude_weekends: parsed.exclude_weekends,
        hard_end_dates: parsed.hard_end_dates,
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
        now,
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;

    Ok(call.json(json!({ "course_pace": pace_json, "progress": progress_val })))
}

/// `PUT /api/v1/courses/:course_id/course_pacing/:id` (`course_paces#update`).
pub async fn update_course_pace(call: Call, raw_course: String, raw_id: String) -> Outcome {
    if call.params.has("enrollment_id") || call.params.has("course_section_id") {
        return Err(Fallback("update course_pace with non-course context param"));
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if let Some(res) = ensure_pacing_enabled(&call, &course) {
        return Ok(res);
    }
    let Some(pace_id) = super::local_id(&raw_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(existing) = db::find_course_pace(pool, course.id, pace_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if let Some(res) = authorize_course(&call, &course, &["manage_course_content_edit"]).await? {
        return Ok(res);
    }
    let chain = db::account_chain(pool, course.account_id).await?;
    ensure_utc_course(&call, &course, &chain).await?;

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
        exclude_weekends: if has_field("exclude_weekends") {
            parsed.exclude_weekends
        } else {
            existing.exclude_weekends
        },
        hard_end_dates: if has_field("hard_end_dates") {
            parsed.hard_end_dates
        } else {
            existing.hard_end_dates
        },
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
    if write_input.exclude_weekends != existing.exclude_weekends {
        mc_changed.push("exclude_weekends");
    }
    if write_input.selected_days_to_skip != existing.selected_days_to_skip {
        mc_changed.push("selected_days_to_skip");
    }
    if write_input.hard_end_dates != existing.hard_end_dates {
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
        now,
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;

    Ok(call.json(json!({ "course_pace": pace_json, "progress": progress_val })))
}

/// `DELETE /api/v1/courses/:course_id/course_pacing/:id` (`course_paces#destroy`).
pub async fn destroy_course_pace(call: Call, raw_course: String, raw_id: String) -> Outcome {
    if call.params.has("enrollment_id") || call.params.has("course_section_id") {
        return Err(Fallback("destroy course_pace with non-course context param"));
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if let Some(res) = ensure_pacing_enabled(&call, &course) {
        return Ok(res);
    }
    let Some(pace_id) = super::local_id(&raw_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(existing) = db::find_course_pace(pool, course.id, pace_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if let Some(res) = authorize_course(&call, &course, &["manage_course_content_delete"]).await? {
        return Ok(res);
    }
    let chain = db::account_chain(pool, course.account_id).await?;
    ensure_utc_course(&call, &course, &chain).await?;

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
    use canvas_jobs::queue::OnConflict;
    use canvas_jobs::ruby::{
        RubyValue, Target, progress_job_options, progress_process_job, shard_id_from_default,
    };

    let shard = canvas_db::default_shard_id(pool).await?;
    let global_id = shard * 10_000_000_000_000 + pace_id;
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
    let mut opts = progress_job_options(shard_id_from_default(shard));
    opts.run_at = Some(run_at);
    opts.singleton = Some(format!("course_pace_publish:{global_id}"));
    opts.on_conflict = Some(OnConflict::Overwrite);
    let enr_val = match enrollment_ids {
        Some(ids) => RubyValue::Array(ids.into_iter().map(RubyValue::Int).collect()),
        None => RubyValue::Nil,
    };
    progress_process_job(
        &mut tx,
        &progress,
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
    tx.commit().await?;
    Ok(progress)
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
