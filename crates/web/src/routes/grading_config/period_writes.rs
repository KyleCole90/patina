//! Writes for `GradingPeriodSetsController` (`create`, `update`, `destroy`) and
//! `GradingPeriodsController` (`update`, `destroy`, `batch_update`).
//! Operations that would trigger asynchronous score recomputation or
//! `SubmissionLifecycleManager` fall back to Rails with a named reason.

use axum::http::StatusCode;
use axum::response::IntoResponse;
use canvas_core::id::GlobalId;
use canvas_db::grading_config_rows::{self as rows, Group, Period, PeriodsOf};
use chrono::{DateTime, NaiveDateTime, Timelike};
use serde_json::json;

use super::context::{Context, Kind, On, Outcome, Perms, render_json_unauthorized, unauthorized};
use super::periods::{group_rights, period_json, set_json};
use crate::api::{ApiError, Call, Fallback, Param};

fn bool_param(v: Option<&Param>) -> Result<Option<bool>, Fallback> {
    match v {
        None => Ok(None),
        Some(Param::Bool(b)) => Ok(Some(*b)),
        Some(Param::Null) => Ok(None),
        Some(Param::Str(s)) => match s.as_str() {
            "true" | "1" | "t" | "T" | "TRUE" => Ok(Some(true)),
            "false" | "0" | "f" | "F" | "FALSE" | "" => Ok(Some(false)),
            _ => Err(Fallback("non-boolean grading period param")),
        },
        _ => Err(Fallback("non-boolean grading period param")),
    }
}

fn opt_string(v: Option<&Param>) -> Result<Option<Option<String>>, Fallback> {
    match v {
        None => Ok(None),
        Some(Param::Null) => Ok(Some(None)),
        Some(Param::Str(s)) => Ok(Some(Some(s.clone()))),
        _ => Err(Fallback("non-string grading period param")),
    }
}

fn opt_float(v: Option<&Param>) -> Result<Option<Option<f64>>, Fallback> {
    match v {
        None => Ok(None),
        Some(Param::Null) => Ok(Some(None)),
        Some(Param::Num(n)) => Ok(Some(Some(n.parse::<f64>().map_err(|_| Fallback("non-numeric weight"))?))),
        Some(Param::Str(s)) => {
            if s.trim().is_empty() {
                Ok(Some(None))
            } else {
                Ok(Some(Some(s.trim().parse::<f64>().map_err(|_| Fallback("invalid weight"))?)))
            }
        }
        _ => Err(Fallback("non-numeric weight")),
    }
}

fn parse_utc(v: Option<&Param>) -> Result<Option<NaiveDateTime>, Fallback> {
    let Some(p) = v else { return Ok(None) };
    let Param::Str(s) = p else {
        return match p {
            Param::Null => Ok(None),
            _ => Err(Fallback("non-string date")),
        };
    };
    if s.trim().is_empty() {
        return Ok(None);
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s.trim()) {
        return Ok(Some(dt.naive_utc()));
    }
    Err(Fallback("non-ISO8601 grading period date"))
}

fn parse_term_ids(call: &Call) -> Result<Vec<i64>, Fallback> {
    let Some(v) = call.params.value("enrollment_term_ids") else {
        return Ok(vec![]);
    };
    let Param::List(items) = v else {
        return Err(Fallback("enrollment_term_ids not a list"));
    };
    let mut ids = Vec::with_capacity(items.len());
    for item in items {
        let raw = match item {
            Param::Str(s) => s.as_str(),
            Param::Num(n) => {
                let id = n.parse::<i64>().map_err(|_| Fallback("non-integer term id"))?;
                if !ids.contains(&id) {
                    ids.push(id);
                }
                continue;
            }
            _ => return Err(Fallback("non-scalar term id")),
        };
        if raw.trim().is_empty() {
            continue;
        }
        let gid = GlobalId::parse(raw).ok_or(Fallback("non-numeric term id"))?;
        if gid.shard() != 0 {
            return Err(Fallback("cross-shard term id"));
        }
        if !ids.contains(&gid.0) {
            ids.push(gid.0);
        }
    }
    Ok(ids)
}

fn trunc_min(t: NaiveDateTime) -> NaiveDateTime {
    t.with_second(0).and_then(|d| d.with_nanosecond(0)).unwrap_or(t)
}

fn no_content() -> axum::response::Response {
    StatusCode::NO_CONTENT.into_response()
}

/// `POST /api/v1/accounts/:account_id/grading_period_sets`
pub async fn sets_create(call: &Call, ctx: &Context) -> Outcome {
    let Kind::Account(account) = &ctx.kind else { unreachable!("account route") };
    let mut perms = Perms::load(call, ctx).await?;
    if !account.is_root() || !perms.grants(On::Account(account.id), "manage").await? {
        return Ok(render_json_unauthorized(call));
    }
    let Some(Param::Hash(set_map)) = call.params.value("grading_period_set") else {
        return Err(Fallback("grading_period_set param missing"));
    };
    let title = opt_string(set_map.get("title"))?.flatten();
    let weighted = bool_param(set_map.get("weighted"))?;
    let display_totals = bool_param(set_map.get("display_totals_for_all_grading_periods"))?.unwrap_or(false);
    let term_ids = parse_term_ids(call)?;
    let pool = call.ctx.app.db.default_pool();
    if !term_ids.is_empty() {
        let found = rows::active_terms_in_account(pool, account.id, &term_ids).await?;
        if found.len() != term_ids.len() {
            return Err(Fallback("enrollment term not found"));
        }
    }
    let now = call.ctx.clock.now_naive();
    let mut tx = pool.begin().await?;
    let g = rows::insert_group(&mut *tx, account.id, title.as_deref(), weighted, display_totals, now).await?;
    if !term_ids.is_empty() {
        rows::set_group_terms(&mut *tx, g.id, &[], &term_ids, now).await?;
    }
    tx.commit().await?;
    let rights = group_rights(&mut perms, &g).await?;
    let body = json!({ "grading_period_set": set_json(&g, vec![], &rights) });
    Ok(call.enc.render(StatusCode::CREATED, body))
}

/// `PATCH /api/v1/accounts/:account_id/grading_period_sets/:id`
pub async fn sets_update(call: &Call, ctx: &Context, raw_id: &str) -> Outcome {
    let Kind::Account(account) = &ctx.kind else { unreachable!("account route") };
    let mut perms = Perms::load(call, ctx).await?;
    if !account.is_root() || !perms.grants(On::Account(account.id), "manage").await? {
        return Ok(render_json_unauthorized(call));
    }
    let id = GlobalId::parse(raw_id).filter(|g| g.shard() == 0).ok_or(Fallback("non-numeric set id"))?.0;
    let pool = call.ctx.app.db.default_pool();
    let Some(g) = rows::group_active(pool, id).await?.filter(|g| g.account_id == Some(account.id)) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(Param::Hash(set_map)) = call.params.value("grading_period_set") else {
        return Err(Fallback("grading_period_set param missing"));
    };
    let title = match opt_string(set_map.get("title"))? {
        Some(t) => t,
        None => g.title.clone(),
    };
    let weighted = match set_map.get("weighted") {
        Some(v) => bool_param(Some(v))?,
        None => g.weighted,
    };
    let display_totals = match set_map.get("display_totals_for_all_grading_periods") {
        Some(v) => bool_param(Some(v))?.unwrap_or(false),
        None => g.display_totals_for_all_grading_periods,
    };
    let new_terms = parse_term_ids(call)?;
    if !new_terms.is_empty() {
        let found = rows::active_terms_in_account(pool, account.id, &new_terms).await?;
        if found.len() != new_terms.len() {
            return Err(Fallback("enrollment term not found"));
        }
    }
    let old_terms = rows::group_term_ids(pool, g.id).await?;
    let removed: Vec<i64> = old_terms.iter().copied().filter(|t| !new_terms.contains(t)).collect();
    let added: Vec<i64> = new_terms.iter().copied().filter(|t| !old_terms.contains(t)).collect();
    if !removed.is_empty() && rows::terms_have_active_courses(pool, &removed).await? {
        return Err(Fallback("grading period score recomputation"));
    }
    if weighted != g.weighted && rows::terms_have_active_courses(pool, &new_terms).await? {
        return Err(Fallback("grading period score recomputation"));
    }
    let now = call.ctx.clock.now_naive();
    let mut tx = pool.begin().await?;
    rows::set_group_terms(&mut *tx, g.id, &removed, &added, now).await?;
    rows::update_group(&mut *tx, g.id, title.as_deref(), weighted, display_totals, now).await?;
    tx.commit().await?;
    Ok(no_content())
}

/// `DELETE /api/v1/accounts/:account_id/grading_period_sets/:id`
pub async fn sets_destroy(call: &Call, ctx: &Context, raw_id: &str) -> Outcome {
    let Kind::Account(account) = &ctx.kind else { unreachable!("account route") };
    let mut perms = Perms::load(call, ctx).await?;
    if !account.is_root() || !perms.grants(On::Account(account.id), "manage").await? {
        return Ok(render_json_unauthorized(call));
    }
    let id = GlobalId::parse(raw_id).filter(|g| g.shard() == 0).ok_or(Fallback("non-numeric set id"))?.0;
    let pool = call.ctx.app.db.default_pool();
    let Some(g) = rows::group_active(pool, id).await?.filter(|g| g.account_id == Some(account.id)) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let term_ids = rows::group_term_ids(pool, g.id).await?;
    if rows::group_has_scores(pool, g.id).await? || rows::terms_have_active_courses(pool, &term_ids).await? {
        return Err(Fallback("grading period score recomputation"));
    }
    let now = call.ctx.clock.now_naive();
    let mut tx = pool.begin().await?;
    rows::soft_delete_group(&mut *tx, g.id, now).await?;
    tx.commit().await?;
    Ok(no_content())
}

/// Find an active period belonging directly to `ctx` (`inherit: false`).
async fn find_own_period(pool: &canvas_db::PgPool, ctx: &Context, raw_id: &str) -> Result<Option<(Period, Group)>, Fallback> {
    let id = crate::api::paginate::ruby_to_i(raw_id);
    if id.to_string() != raw_id {
        return Err(Fallback("non-numeric grading period id"));
    }
    let of = match &ctx.kind {
        Kind::Course(c) => PeriodsOf::Course(c.id),
        Kind::Account(a) => PeriodsOf::Account(a.id),
    };
    let periods = rows::active_periods(pool, of, false).await?;
    let Some(p) = periods.into_iter().find(|p| p.id == id) else {
        return Ok(None);
    };
    let g = rows::group(pool, p.grading_period_group_id)
        .await?
        .ok_or(Fallback("grading period without a group"))?;
    Ok(Some((p, g)))
}

/// `PUT /api/v1/courses/:course_id/grading_periods/:id`
pub async fn period_update(call: &Call, ctx: &Context, raw_id: &str) -> Outcome {
    let Some(Param::List(list)) = call.params.value("grading_periods") else {
        return Err(Fallback("grading_periods param missing"));
    };
    let Some(Param::Hash(p_map)) = list.first() else {
        return Err(Fallback("grading_periods first item missing"));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some((p, g)) = find_own_period(pool, ctx, raw_id).await? else {
        return Err(Fallback("grading period routing 404"));
    };
    let mut perms = Perms::load(call, ctx).await?;
    let rights = group_rights(&mut perms, &g).await?;
    if !rights.update {
        return Ok(unauthorized(call));
    }
    let title = match opt_string(p_map.get("title"))? {
        Some(t) => t,
        None => p.title.clone(),
    };
    let start_date = match p_map.get("start_date") {
        Some(v) => parse_utc(Some(v))?.ok_or(Fallback("blank start_date"))?,
        None => p.start_date,
    };
    let end_date = match p_map.get("end_date") {
        Some(v) => parse_utc(Some(v))?.ok_or(Fallback("blank end_date"))?,
        None => p.end_date,
    };
    let close_date = if g.course_id.is_some() {
        end_date
    } else {
        match p_map.get("close_date") {
            Some(v) => parse_utc(Some(v))?.unwrap_or(end_date),
            None => p.close_date.unwrap_or(end_date),
        }
    };
    let weight = match p_map.get("weight") {
        Some(v) => opt_float(Some(v))?.flatten(),
        None => p.weight,
    };
    if title.as_deref().is_none_or(|t| t.trim().is_empty()) || end_date < start_date || close_date < end_date {
        return Err(Fallback("grading period validation error"));
    }
    let siblings = rows::group_active_periods(pool, g.id).await?;
    let overlaps = siblings.iter().filter(|s| s.id != p.id).any(|s| {
        trunc_min(s.end_date) > trunc_min(start_date) && trunc_min(s.start_date) < trunc_min(end_date)
    });
    if overlaps {
        return Err(Fallback("grading period overlap validation"));
    }
    let dates_changed = start_date != p.start_date || end_date != p.end_date;
    let weight_changed = g.weighted == Some(true) && weight != p.weight;
    if dates_changed || weight_changed {
        if let Some(cid) = g.course_id {
            if rows::course_has_score_deps(pool, cid).await? {
                return Err(Fallback("grading period score recomputation"));
            }
        } else {
            let terms = rows::group_term_ids(pool, g.id).await?;
            if rows::terms_have_active_courses(pool, &terms).await? {
                return Err(Fallback("grading period score recomputation"));
            }
        }
    }
    let now = call.ctx.clock.now_naive();
    let mut tx = pool.begin().await?;
    let updated = rows::update_period(&mut *tx, p.id, title.as_deref(), start_date, end_date, close_date, weight, now).await?;
    tx.commit().await?;
    let body = json!({ "grading_periods": [period_json(&updated, &rights, now)?], "meta": {} });
    Ok(call.json(body))
}

/// `DELETE /api/v1/courses/:course_id/grading_periods/:id` and
/// `DELETE /api/v1/accounts/:account_id/grading_periods/:id`
pub async fn period_destroy(call: &Call, ctx: &Context, raw_id: &str) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let Some((p, g)) = find_own_period(pool, ctx, raw_id).await? else {
        return Err(Fallback("grading period routing 404"));
    };
    let mut perms = Perms::load(call, ctx).await?;
    let rights = group_rights(&mut perms, &g).await?;
    if !rights.delete {
        return Ok(unauthorized(call));
    }
    if rows::period_has_scores(pool, p.id).await? {
        return Err(Fallback("grading period score recomputation"));
    }
    if let Some(cid) = g.course_id {
        if rows::course_has_score_deps(pool, cid).await? {
            return Err(Fallback("grading period score recomputation"));
        }
    } else {
        let terms = rows::group_term_ids(pool, g.id).await?;
        if rows::terms_have_active_courses(pool, &terms).await? {
            return Err(Fallback("grading period score recomputation"));
        }
    }
    let siblings = rows::group_active_periods(pool, g.id).await?;
    let last_legacy = g.course_id.is_some() && g.workflow_state == "active" && siblings.iter().all(|s| s.id == p.id);
    let now = call.ctx.clock.now_naive();
    let mut tx = pool.begin().await?;
    rows::soft_delete_period(&mut *tx, p.id, now).await?;
    if last_legacy {
        rows::soft_delete_group(&mut *tx, g.id, now).await?;
    }
    tx.commit().await?;
    Ok(no_content())
}

/// `PATCH /api/v1/grading_period_sets/:set_id/grading_periods/batch_update`
pub async fn batch_update(call: &Call, raw_set_id: &str) -> Outcome {
    let set_id = GlobalId::parse(raw_set_id).filter(|g| g.shard() == 0).ok_or(Fallback("non-numeric set id"))?.0;
    let pool = call.ctx.app.db.default_pool();
    let Some(g) = rows::group_active(pool, set_id).await? else {
        return Ok(call.error(ApiError::Json(StatusCode::NOT_FOUND, json!({ "message": "Page not found" }))));
    };
    let Some(account_id) = g.account_id else {
        return Ok(call.error(ApiError::Json(StatusCode::NOT_FOUND, json!({ "message": "Page not found" }))));
    };
    let Some(ctx) = super::context::load_context(call, super::context::Which::Account, &account_id.to_string()).await? else {
        return Ok(call.error(ApiError::Json(StatusCode::NOT_FOUND, json!({ "message": "Page not found" }))));
    };
    let mut perms = Perms::load(call, &ctx).await?;
    if !perms.grants(On::Account(account_id), "manage_grades").await? {
        return Ok(unauthorized(call));
    }
    let Some(Param::List(items)) = call.params.value("grading_periods") else {
        return Err(Fallback("grading_periods param missing"));
    };
    let rights = group_rights(&mut perms, &g).await?;
    let existing = rows::group_active_periods(pool, g.id).await?;
    struct Entry {
        id: Option<i64>,
        title: String,
        start_date: NaiveDateTime,
        end_date: NaiveDateTime,
        close_date: NaiveDateTime,
        weight: Option<f64>,
        changed_for_scores: bool,
    }
    let mut entries = Vec::with_capacity(items.len());
    for item in items {
        let Param::Hash(m) = item else {
            return Err(Fallback("grading period item not a map"));
        };
        let pid = match m.get("id") {
            None | Some(Param::Null) => None,
            Some(Param::Str(s)) if s.trim().is_empty() => None,
            Some(Param::Str(s)) => Some(GlobalId::parse(s).filter(|x| x.shard() == 0).ok_or(Fallback("non-numeric period id"))?.0),
            Some(Param::Num(n)) => Some(n.parse::<i64>().map_err(|_| Fallback("non-integer period id"))?),
            _ => return Err(Fallback("invalid period id")),
        };
        if pid.is_none() && !rights.create {
            return Ok(unauthorized(call));
        }
        if pid.is_some() && !rights.update {
            return Ok(unauthorized(call));
        }
        if let Some(id) = pid {
            let Some(old) = existing.iter().find(|p| p.id == id) else {
                return Ok(call.error(ApiError::NotFound));
            };
            let title = match opt_string(m.get("title"))? {
                Some(Some(t)) => t,
                Some(None) => return Err(Fallback("grading period validation error")),
                None => old.title.clone().unwrap_or_default(),
            };
            let start_date = match m.get("start_date") {
                Some(v) => parse_utc(Some(v))?.ok_or(Fallback("grading period validation error"))?,
                None => old.start_date,
            };
            let end_date = match m.get("end_date") {
                Some(v) => parse_utc(Some(v))?.ok_or(Fallback("grading period validation error"))?,
                None => old.end_date,
            };
            let close_date = match m.get("close_date") {
                Some(v) => parse_utc(Some(v))?.unwrap_or(end_date),
                None => old.close_date.unwrap_or(end_date),
            };
            let weight = match m.get("weight") {
                Some(v) => opt_float(Some(v))?.flatten(),
                None => old.weight,
            };
            if title.trim().is_empty() || end_date < start_date || close_date < end_date {
                return Err(Fallback("grading period validation error"));
            }
            let changed_for_scores = start_date != old.start_date
                || end_date != old.end_date
                || (g.weighted == Some(true) && weight != old.weight);
            entries.push(Entry { id: Some(id), title, start_date, end_date, close_date, weight, changed_for_scores });
        } else {
            let title = opt_string(m.get("title"))?.flatten().unwrap_or_default();
            let start_date = parse_utc(m.get("start_date"))?.ok_or(Fallback("grading period validation error"))?;
            let end_date = parse_utc(m.get("end_date"))?.ok_or(Fallback("grading period validation error"))?;
            let close_date = parse_utc(m.get("close_date"))?.unwrap_or(end_date);
            let weight = opt_float(m.get("weight"))?.flatten();
            if title.trim().is_empty() || end_date < start_date || close_date < end_date {
                return Err(Fallback("grading period validation error"));
            }
            entries.push(Entry { id: None, title, start_date, end_date, close_date, weight, changed_for_scores: true });
        }
    }
    // Check overlaps among submitted entries (mirrors no_overlapping_for_new_periods_validation_errors)
    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_by_key(|&i| entries[i].start_date);
    for pair in order.windows(2) {
        if trunc_min(entries[pair[1]].start_date) < trunc_min(entries[pair[0]].end_date) {
            return Err(Fallback("grading period overlap validation"));
        }
    }
    if entries.len() == 1 {
        let e = &entries[0];
        let overlaps = existing.iter().filter(|s| Some(s.id) != e.id).any(|s| {
            trunc_min(s.end_date) > trunc_min(e.start_date) && trunc_min(s.start_date) < trunc_min(e.end_date)
        });
        if overlaps {
            return Err(Fallback("grading period overlap validation"));
        }
    }
    if entries.iter().any(|e| e.changed_for_scores) {
        let terms = rows::group_term_ids(pool, g.id).await?;
        if rows::terms_have_active_courses(pool, &terms).await? {
            return Err(Fallback("grading period score recomputation"));
        }
    }
    let root_account_id = rows::group_root_account_id(pool, g.id).await?;
    let now = call.ctx.clock.now_naive();
    let mut tx = pool.begin().await?;
    let mut saved = Vec::with_capacity(entries.len());
    for e in entries {
        let p = match e.id {
            Some(id) => rows::update_period(&mut *tx, id, Some(&e.title), e.start_date, e.end_date, e.close_date, e.weight, now).await?,
            None => rows::insert_period(&mut *tx, g.id, root_account_id, &e.title, e.start_date, e.end_date, e.close_date, e.weight, now).await?,
        };
        saved.push(period_json(&p, &rights, now)?);
    }
    tx.commit().await?;
    Ok(call.json(json!({ "grading_periods": saved })))
}
