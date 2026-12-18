//! The part of `routes::assignments::overrides` other areas use; the rest is in
//! rust/crates/web-assignments/src/routes/assignments/overrides.rs.

use std::collections::{HashMap, HashSet};
use canvas_db::assignments_store as store;
use canvas_db::assignment_versions as av;
use canvas_db::serializer_assignment_rows as adb;
use canvas_policy::ids::UserId;
use chrono::NaiveDateTime;
use crate::routes::calendar::tz::CalTz;
use serde_json::{Value, json};
use super::{CwPerm, all_day_interpretation, fancy_midnight, param_to_bool};
use crate::api::{Fallback, Param};

/// Deserialize `params[:assignment_overrides]` matching `Api::V1::AssignmentOverride#deserialize_overrides`.
pub fn deserialize_overrides_param(param: Option<&Param>) -> Option<Vec<&Param>> {
    match param? {
        Param::List(items) => Some(items.iter().collect()),
        Param::Hash(map) => {
            if map.is_empty() {
                return Some(vec![]);
            }
            let mut pairs: Vec<(usize, &Param)> = Vec::with_capacity(map.len());
            for (k, v) in map {
                let idx = k.parse::<usize>().ok()?;
                if idx.to_string() != *k {
                    return None;
                }
                pairs.push((idx, v));
            }
            pairs.sort_by_key(|(i, _)| *i);
            for (expected, (actual, _)) in pairs.iter().enumerate() {
                if *actual != expected {
                    return None;
                }
            }
            Some(pairs.into_iter().map(|(_, v)| v).collect())
        }
        _ => None,
    }
}

#[derive(Clone)]
pub struct ParsedOverrideInput {
    pub set_type: String,
    pub set_id: Option<i64>,
    pub title: String,
    pub student_ids: Option<Vec<i64>>,
    pub due_at_overridden: bool,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at_overridden: bool,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at_overridden: bool,
    pub lock_at: Option<NaiveDateTime>,
    pub unassign_item: bool,
    /// `Time.zone`, which `fancy_midnight` and `all_day` read.
    pub zone: CalTz,
}

impl ParsedOverrideInput {
    /// `due_at=`'s `CanvasTime.fancy_midnight` in `Time.zone`.
    pub fn due_at_fm(&self) -> Option<NaiveDateTime> {
        self.due_at.map(|d| fancy_midnight_in(&self.zone, d))
    }

    /// `lock_at=`'s `CanvasTime.fancy_midnight` in `Time.zone`.
    pub fn lock_at_fm(&self) -> Option<NaiveDateTime> {
        self.lock_at.map(|d| fancy_midnight_in(&self.zone, d))
    }

    /// The fancy-midnight times the save assigned, which the version records
    /// with Ruby's nanoseconds.
    pub fn precise(&self) -> Vec<(&'static str, canvas_core::yaml::Value)> {
        let mem = |t: Option<NaiveDateTime>, overridden: bool| {
            t.filter(|_| overridden).map(|d| self.zone.local_to_utc(super::fancy_midnight_mem(self.zone.utc_to_local(d))))
        };
        super::api_crud::precise_times(&[
            ("due_at", mem(self.due_at, self.due_at_overridden)),
            ("lock_at", mem(self.lock_at, self.lock_at_overridden)),
        ])
    }

    /// `Assignment.all_day_interpretation` in `Time.zone`.
    pub fn all_day(
        &self,
        due_at: Option<NaiveDateTime>,
        was: Option<NaiveDateTime>,
        all_day_was: bool,
        date_was: Option<chrono::NaiveDate>,
    ) -> (bool, Option<chrono::NaiveDate>) {
        let local = |d: NaiveDateTime| self.zone.utc_to_local(d);
        all_day_interpretation(due_at.map(local), was.map(local), all_day_was, date_was)
    }
}

/// `Time.zone` and its `now`, for parsing override dates.
pub struct ZoneNow {
    pub zone: CalTz,
    pub now: NaiveDateTime,
}

impl ZoneNow {
    /// `set_time_zone`'s zone for this request.
    pub async fn of(ctx: &crate::ctx::Ctx) -> Result<ZoneNow, Fallback> {
        Ok(ZoneNow { zone: crate::time_parse::request_zone(ctx).await?, now: ctx.clock.now_naive() })
    }
}

/// `CanvasTime.fancy_midnight` for a time held in `zone`.
pub fn fancy_midnight_in(zone: &CalTz, dt: NaiveDateTime) -> NaiveDateTime {
    zone.local_to_utc(fancy_midnight(zone.utc_to_local(dt)))
}

pub fn title_from_student_count(n: usize) -> String {
    if n == 0 {
        "No Students".into()
    } else if n == 1 {
        "1 student".into()
    } else {
        format!("{n} students")
    }
}

pub fn decode_hex_str(hex: &str) -> Option<String> {
    if hex.len() % 2 != 0 {
        return None;
    }
    let mut bytes = Vec::with_capacity(hex.len() / 2);
    for pair in hex.as_bytes().chunks_exact(2) {
        let s = std::str::from_utf8(pair).ok()?;
        bytes.push(u8::from_str_radix(s, 16).ok()?);
    }
    String::from_utf8(bytes).ok()
}

pub fn parse_sis_lookup(raw: &str, prefixes: &[(&str, &'static str)]) -> Option<(&'static str, String)> {
    let owned;
    let s = if let Some(h) = raw.strip_prefix("hex:") {
        owned = decode_hex_str(h)?;
        owned.as_str()
    } else {
        raw
    };
    for &(prefix, col) in prefixes {
        if let Some(val) = s.strip_prefix(prefix) {
            return Some((col, val.to_string()));
        }
    }
    None
}

pub fn validate_parsed_override_model_map(p: &ParsedOverrideInput, allow_due_at: bool) -> serde_json::Map<String, Value> {
    let mut errors = serde_json::Map::new();
    if p.title.trim().is_empty() {
        errors.insert(
            "title".into(),
            json!([{ "attribute": "title", "type": "blank", "message": "can't be blank" }]),
        );
    } else if p.title.chars().count() > 255 {
        errors.insert(
            "title".into(),
            json!([{ "attribute": "title", "type": "too_long", "message": "is too long (maximum is 255 characters)" }]),
        );
    }
    if p.set_type == "Course" && p.unassign_item {
        let msg = "must be false with set_type Course";
        errors.insert(
            "unassign_item".into(),
            json!([{ "attribute": "unassign_item", "type": msg, "message": msg }]),
        );
    }
    if !allow_due_at && p.due_at.is_some() {
        let msg = "cannot be set for pages, discussions, or files";
        errors.insert(
            "due_at".into(),
            json!([{ "attribute": "due_at", "type": msg, "message": msg }]),
        );
    }
    errors
}

pub fn validate_parsed_override_model(p: &ParsedOverrideInput, allow_due_at: bool) -> Option<Value> {
    let errors = validate_parsed_override_model_map(p, allow_due_at);
    (!errors.is_empty()).then(|| json!({ "errors": errors }))
}

pub async fn interpret_override_input(
    pool: &canvas_db::PgPool,
    course_id: i64,
    effective_group_category_id: Option<i64>,
    existing_set_type: Option<&str>,
    existing_title: Option<&str>,
    data_param: Option<&Param>,
    perm: &mut CwPerm<'_>,
    me: i64,
    tz: &ZoneNow,
) -> Result<Result<ParsedOverrideInput, Vec<String>>, Fallback> {
    let empty_hash = indexmap::IndexMap::new();
    let data = match data_param {
        None | Some(Param::Null) if existing_set_type.is_some() => &empty_hash,
        None | Some(Param::Null) => {
            return Ok(Err(vec!["one of student_ids, group_id, or course_section_id is required".into()]));
        }
        Some(Param::Hash(h)) => h,
        _ => return Ok(Err(vec!["invalid override data".into()])),
    };

    let mut errors: Vec<String> = Vec::new();
    let mut set_type: Option<String> = existing_set_type.map(str::to_string);
    let mut set_id: Option<i64> = None;
    let mut set_name: Option<String> = None;
    let mut student_ids: Option<Vec<i64>> = None;

    if set_type.is_none() && data.get("student_ids").is_some_and(|v| !matches!(v, Param::Null)) {
        set_type = Some("ADHOC".into());
    }

    if set_type.as_deref() == Some("ADHOC") && data.get("student_ids").is_some_and(|v| !matches!(v, Param::Null)) {
        match data.get("student_ids") {
            Some(Param::List(list)) if !list.is_empty() => {
                const STUDENT_SIS: &[(&str, &str)] = &[
                    ("sis_user_id:", "sis_user_id"),
                    ("sis_login_id:", "unique_id"),
                    ("sis_integration_id:", "integration_id"),
                ];
                let mut raw_strs: Vec<String> = Vec::with_capacity(list.len());
                let mut numeric_ids: Vec<i64> = Vec::new();
                let mut sis_entries: Vec<(usize, &'static str, String)> = Vec::new();
                for (idx, item) in list.iter().enumerate() {
                    let s = item.text().unwrap_or("").to_string();
                    if let Some((col, val)) = parse_sis_lookup(&s, STUDENT_SIS) {
                        sis_entries.push((idx, col, val));
                    } else if let Ok(n) = s.parse::<i64>() {
                        numeric_ids.push(n);
                    }
                    raw_strs.push(s);
                }
                let mut sis_resolved: HashMap<usize, i64> = HashMap::new();
                if !sis_entries.is_empty() {
                    let root_acct = canvas_db::page_env_store::course_env(pool, course_id)
                        .await?
                        .ok_or(Fallback::NOT_FOUND)?
                        .root_account_id;
                    for (idx, col, val) in sis_entries {
                        if let Some(uid) = store::find_course_student_by_sis(pool, course_id, root_acct, col, &val).await? {
                            sis_resolved.insert(idx, uid);
                        }
                    }
                }
                let found = store::course_all_student_ids(pool, course_id, &numeric_ids).await?;
                let found_set: HashSet<i64> = found.iter().copied().collect();
                let mut bad: Vec<String> = Vec::new();
                let mut uniq: Vec<i64> = Vec::new();
                for (idx, s) in raw_strs.iter().enumerate() {
                    let resolved_uid = if let Some(&uid) = sis_resolved.get(&idx) {
                        Some(uid)
                    } else {
                        s.parse::<i64>().ok().filter(|id| found_set.contains(id))
                    };
                    if let Some(uid) = resolved_uid {
                        if !uniq.contains(&uid) {
                            uniq.push(uid);
                        }
                    } else {
                        bad.push(s.clone());
                    }
                }
                if !bad.is_empty() {
                    let formatted: Vec<String> = bad.iter().map(|b| format!("\"{b}\"")).collect();
                    errors.push(format!("unknown student ids: [{}]", formatted.join(", ")));
                }
                // `api_find_all(context.all_students, ids)` returns the
                // course shard's rows in their stored-key order.
                let login = canvas_db::default_shard_id(pool).await?;
                uniq.sort_by_key(|&id| canvas_db::shards::stored_key(id, login, course_id));
                student_ids = Some(uniq);
            }
            other => {
                let repr = match other {
                    Some(Param::List(_)) => "[]".to_string(),
                    Some(p) => format!("{:?}", p.text().unwrap_or("")),
                    None => "nil".to_string(),
                };
                errors.push(format!("invalid student_ids {repr}"));
                student_ids = Some(vec![]);
            }
        }
    }

    if set_type.is_none() && data.get("group_id").and_then(Param::text).is_some_and(|s| !s.is_empty()) {
        let raw_gid = data["group_id"].text().unwrap();
        let parsed_gid = raw_gid.parse::<i64>().ok();
        let group_opt = match parsed_gid {
            Some(gid) => store::find_active_group_for_course(pool, gid, Some(course_id)).await?,
            None => None,
        };
        match group_opt {
            Some(g) => {
                if g.non_collaborative {
                    let cenv = canvas_db::page_env_store::course_env(pool, course_id)
                        .await?
                        .ok_or(Fallback::NOT_FOUND)?;
                    let chain = canvas_db::page_env_store::account_chain_settings(pool, cenv.account_id).await?;
                    let allow_tags = crate::page::env_helpers::account_inherited_bool(
                        &chain,
                        "allow_assign_to_differentiation_tags",
                        false,
                    );
                    if allow_tags {
                        set_type = Some("Group".into());
                        set_id = Some(g.id);
                        set_name = g.name;
                    } else {
                        errors.push("group_id is not valid".into());
                    }
                } else if effective_group_category_id.is_some()
                    && g.group_category_id == effective_group_category_id
                {
                    set_type = Some("Group".into());
                    set_id = Some(g.id);
                    set_name = g.name;
                } else {
                    errors.push("group_id is not valid".into());
                }
            }
            None => {
                let formatted_gid = match &data["group_id"] {
                    Param::Num(n) => n.clone(),
                    _ => format!("{raw_gid:?}"),
                };
                errors.push(format!("unknown group id {formatted_gid}"));
            }
        }
    }

    if set_type.is_none() && data.get("course_section_id").and_then(Param::text).is_some_and(|s| !s.is_empty()) {
        set_type = Some("CourseSection".into());
        let raw_sid = data["course_section_id"].text().unwrap();
        const SECTION_SIS: &[(&str, &str)] = &[
            ("sis_section_id:", "sis_source_id"),
            ("sis_integration_id:", "integration_id"),
        ];
        let sec_opt = if let Some((col, val)) = parse_sis_lookup(raw_sid, SECTION_SIS) {
            let root_acct = canvas_db::page_env_store::course_env(pool, course_id)
                .await?
                .ok_or(Fallback::NOT_FOUND)?
                .root_account_id;
            store::find_active_section_by_sis(pool, Some(course_id), root_acct, col, &val).await?
        } else {
            match raw_sid.parse::<i64>() {
                Ok(sid) => store::find_active_section(pool, sid, Some(course_id)).await?,
                Err(_) => None,
            }
        };
        let can_read_sec = match &sec_opt {
            Some(sec) => perm
                .ask(|p| {
                    p.facts
                        .group_facts
                        .course_sections
                        .get(&sec.id)
                        .is_some_and(|ps| p.grants(ps, Some(UserId(me)), "read"))
                })
                .await?,
            None => false,
        };
        if let (Some(sec), true) = (sec_opt, can_read_sec) {
            set_id = Some(sec.id);
            set_name = Some(sec.name);
        } else {
            let formatted_sid = match &data["course_section_id"] {
                Param::Num(n) => n.clone(),
                _ => format!("{raw_sid:?}"),
            };
            errors.push(format!("unknown section id {formatted_sid}"));
        }
    }

    if set_type.is_none() && data.get("course_id").and_then(Param::text).is_some_and(|s| !s.is_empty()) {
        let cenv = canvas_db::page_env_store::course_env(pool, course_id)
            .await?
            .ok_or(Fallback::NOT_FOUND)?;
        set_type = Some("Course".into());
        set_id = Some(course_id);
        set_name = cenv.name;
    }

    if set_type.is_none() && data.contains_key("noop_id") {
        // `override.set_id = noop_id`: Switchman `Shard.integral_id_for` accepts strict integers only
        let nid = match data.get("noop_id") {
            None | Some(Param::Null) => None,
            Some(Param::Bool(_)) => None,
            Some(p) => p.text().and_then(|raw| raw.trim().parse::<i64>().ok()),
        };
        set_type = Some("Noop".into());
        set_id = nid;
    }

    if set_type.is_none() && errors.is_empty() {
        errors.push("one of student_ids, group_id, or course_section_id is required".into());
    }

    let parse_ov_date = |field: &str, errs: &mut Vec<String>| -> (bool, Option<NaiveDateTime>) {
        if !data.contains_key(field) {
            return (false, None);
        }
        match data.get(field) {
            None | Some(Param::Null) => (true, None),
            Some(p) => match p.text() {
                None | Some("") => (true, None),
                // `Time.zone.parse(data[field].to_s)`; a raise or nil is invalid
                Some(s) => match crate::time_parse::chrono_zone_parse(&tz.zone, s, tz.now).ok().flatten() {
                    Some(dt) => (true, Some(dt)),
                    None => {
                        errs.push(format!("invalid {field} \"{s}\""));
                        (true, None)
                    }
                },
            },
        }
    };

    let (due_at_overridden, due_at) = parse_ov_date("due_at", &mut errors);
    let (unlock_at_overridden, unlock_at) = parse_ov_date("unlock_at", &mut errors);
    let (lock_at_overridden, lock_at) = parse_ov_date("lock_at", &mut errors);

    if !errors.is_empty() {
        return Ok(Err(errors));
    }

    let st = set_type.unwrap();
    let title = if st == "ADHOC" || st == "Noop" {
        if let Some(t) = data.get("title").and_then(Param::text) {
            t.to_string()
        } else if st == "ADHOC" {
            if let Some(ref sids) = student_ids {
                title_from_student_count(sids.len())
            } else if let Some(prev) = existing_title {
                prev.to_string()
            } else {
                "No Title".into()
            }
        } else if let Some(prev) = existing_title {
            prev.to_string()
        } else {
            "No Title".into()
        }
    } else {
        set_name
            .or_else(|| existing_title.map(str::to_string))
            .unwrap_or_else(|| "No Title".into())
    };
    let unassign_item = data.get("unassign_item").is_some_and(param_to_bool);

    Ok(Ok(ParsedOverrideInput {
        set_type: st,
        set_id,
        title,
        student_ids,
        due_at_overridden,
        due_at,
        unlock_at_overridden,
        unlock_at,
        lock_at_overridden,
        lock_at,
        unassign_item,
        zone: tz.zone.clone(),
    }))
}

/// `AssignmentOverride#destroy`'s rows: its child overrides, then the
/// override and its students, each override versioned, and their smart
/// alerts. `lead` is what the caller assigned before the save
/// ([`DESTROY_LEAD`] here, [`RELOADED_DESTROY_LEAD`] from a model callback).
pub async fn destroy_override_rows(
    pool: &canvas_db::PgPool,
    ov_id: i64,
    asg_id: i64,
    lead: &[&'static str],
    zone: &CalTz,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let before = override_attrs(pool, ov_id).await?;
    let child_ids = canvas_db::checkpoint_writes::child_override_ids(pool, ov_id).await?;
    let mut child_befores = Vec::with_capacity(child_ids.len());
    for cid in child_ids {
        child_befores.push((cid, override_attrs(pool, cid).await?));
    }
    store::destroy_child_overrides(pool, ov_id, now).await?;
    const CHILD_DESTROY_LEAD: [&str; 5] = ["parent_override_id", "workflow_state", "assignment_version", "quiz_id", "title"];
    for (cid, cbefore) in &child_befores {
        version_override(pool, *cid, Some((cbefore, destroy_lead(&CHILD_DESTROY_LEAD, cbefore))), zone, &[], now).await?;
        canvas_db::checkpoint_writes::delete_override_smart_alert(pool, *cid).await?;
    }
    store::destroy_assignment_override(pool, ov_id, asg_id, now).await?;
    version_override(pool, ov_id, Some((&before, destroy_lead(lead, &before))), zone, &[], now).await?;
    canvas_db::checkpoint_writes::delete_override_smart_alert(pool, ov_id).await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Shared `batch_update_assignment_overrides` helper for `api_crud` & `date_details`
// ---------------------------------------------------------------------------

pub struct PreparedOverrideSync {
    pub course_id: i64,
    pub to_delete: Vec<i64>,
    pub to_update: Vec<(i64, adb::AssignmentOverride, ParsedOverrideInput)>,
    pub to_create: Vec<ParsedOverrideInput>,
    /// `Time.zone`, which the override versions' times are written in.
    pub zone: CalTz,
}

pub struct PlannedParentOverride {
    pub set_type: String,
    pub set_id: Option<i64>,
    pub student_ids: Vec<i64>,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
}

impl PreparedOverrideSync {
    /// What `gather_override_data` reads from the batch: creates and updates
    /// as assigned, deletes as stored. Returns the batch's ids and each row's
    /// `(due_at_overridden, due_at)`.
    pub fn sis_due_rows(&self) -> (Vec<i64>, Vec<(bool, Option<NaiveDateTime>)>) {
        let mut ids: Vec<i64> = self.to_delete.clone();
        let mut rows: Vec<(bool, Option<NaiveDateTime>)> = Vec::new();
        for (id, ex, p) in &self.to_update {
            ids.push(*id);
            rows.push(if p.due_at_overridden { (true, p.due_at) } else { (ex.due_at_overridden, ex.due_at) });
        }
        for p in &self.to_create {
            rows.push((p.due_at_overridden, p.due_at));
        }
        (ids, rows)
    }

    pub fn affected_count(&self) -> usize {
        self.to_delete.len() + self.to_update.len() + self.to_create.len()
    }

    /// `grading_periods_allow_assignment_overrides_batch_update?`'s refusal for
    /// a user it constrains: the error message, or `None` when allowed.
    pub async fn closed_grading_period_error(
        &self,
        pool: &canvas_db::PgPool,
        periods: &[canvas_db::quizzes_store::GradingPeriodRow],
        now: NaiveDateTime,
    ) -> Result<Option<&'static str>, Fallback> {
        use crate::routes::quizzes::common::date_in_closed_grading_period as closed;
        let assigned = |p: &ParsedOverrideInput| if p.due_at_overridden { p.due_at_fm() } else { None };
        // `can_create_overrides?`
        if self.to_create.iter().any(|p| closed(assigned(p), periods, now)) {
            return Ok(Some("Cannot set override due date to a date within a closed grading period"));
        }
        // `can_update_overrides?`: those whose due date changes (`to_i`)
        let secs = |d: Option<NaiveDateTime>| d.map_or(0, |d| d.and_utc().timestamp());
        let changed: Vec<(Option<NaiveDateTime>, Option<NaiveDateTime>)> = self
            .to_update
            .iter()
            .map(|(_, ex, p)| (ex.due_at, assigned(p)))
            .filter(|(was, is)| secs(*was) != secs(*is))
            .collect();
        if changed.iter().any(|(was, _)| closed(*was, periods, now)) {
            return Ok(Some("Cannot change the due date of an override in a closed grading period"));
        }
        if changed.iter().any(|(_, is)| closed(*is, periods, now)) {
            return Ok(Some("Cannot change an override due date to a date within a closed grading period"));
        }
        // `can_delete_overrides?`
        for id in &self.to_delete {
            let due = canvas_db::assignment_slm::override_due_at(pool, *id).await?;
            if closed(due, periods, now) {
                return Ok(Some("Cannot delete an override with a due date within a closed grading period"));
            }
        }
        Ok(None)
    }

    pub async fn planned_parent_overrides(
        &self,
        pool: &canvas_db::PgPool,
    ) -> Result<Vec<PlannedParentOverride>, Fallback> {
        let mut out = Vec::with_capacity(self.to_update.len() + self.to_create.len());
        for (_, ex, parsed) in &self.to_update {
            let st = ex.set_type.as_deref().unwrap_or(&parsed.set_type).to_string();
            let sids = if st == "ADHOC" {
                let mut list = match &parsed.student_ids {
                    Some(v) => v.clone(),
                    None => adb::override_students(pool, &[ex.id])
                        .await?
                        .into_iter()
                        .map(|r| r.user_id)
                        .collect(),
                };
                list.sort();
                list.dedup();
                list
            } else {
                vec![]
            };
            out.push(PlannedParentOverride {
                set_type: st,
                set_id: ex.set_id.or(parsed.set_id),
                student_ids: sids,
                due_at: if parsed.due_at_overridden {
                    parsed.due_at_fm()
                } else {
                    None
                },
                unlock_at: if parsed.unlock_at_overridden {
                    parsed.unlock_at
                } else {
                    None
                },
                lock_at: if parsed.lock_at_overridden {
                    parsed.lock_at_fm()
                } else {
                    None
                },
            });
        }
        for parsed in &self.to_create {
            let mut sids = parsed.student_ids.clone().unwrap_or_default();
            sids.sort();
            sids.dedup();
            out.push(PlannedParentOverride {
                set_type: parsed.set_type.clone(),
                set_id: parsed.set_id,
                student_ids: sids,
                due_at: if parsed.due_at_overridden {
                    parsed.due_at_fm()
                } else {
                    None
                },
                unlock_at: if parsed.unlock_at_overridden {
                    parsed.unlock_at
                } else {
                    None
                },
                lock_at: if parsed.lock_at_overridden {
                    parsed.lock_at_fm()
                } else {
                    None
                },
            });
        }
        Ok(out)
    }
}

/// Format an `AssignmentOverride` validation error JSON (`{"errors": {...}}`) as
/// `update_api_assignment`'s `rescue ActiveRecord::RecordInvalid => e; assignment.errors.add("invalid_record", e)`.
pub fn invalid_record_errors_from_override_json(err_json: &Value) -> Value {
    fn human_attr(attr: &str) -> &'static str {
        match attr {
            "set_id" => "Set",
            "due_at" => "Due at",
            "unlock_at" => "Unlock at",
            "lock_at" => "Lock at",
            "title" => "Title",
            "assignment_override_students" => "Assignment override students",
            "base" => "",
            _ => "",
        }
    }
    let mut parts: Vec<String> = Vec::new();
    let mut base_entries: Vec<Value> = Vec::new();
    match err_json.get("errors") {
        Some(Value::Array(arr)) => {
            for item in arr {
                let msg = item
                    .as_str()
                    .or_else(|| item.get("message").and_then(Value::as_str));
                if let Some(m) = msg {
                    parts.push(m.to_string());
                    base_entries.push(json!({
                        "attribute": Value::Null,
                        "message": m,
                        "type": m,
                    }));
                }
            }
        }
        Some(Value::Object(map)) => {
            for (attr, vals) in map {
                let human = human_attr(attr);
                if let Some(arr) = vals.as_array() {
                    for item in arr {
                        if let Some(msg) = item.get("message").and_then(Value::as_str) {
                            if human.is_empty() {
                                parts.push(msg.to_string());
                            } else {
                                parts.push(format!("{human} {msg}"));
                            }
                        }
                    }
                }
            }
        }
        _ => {}
    }
    let inv = format!("Validation failed: {}", parts.join(", "));
    let mut errors = serde_json::Map::new();
    if !base_entries.is_empty() {
        errors.insert("base".into(), Value::Array(base_entries));
    }
    errors.insert(
        "invalid_record".into(),
        json!([{
            "attribute": "invalid_record",
            "message": inv,
            "type": inv,
        }]),
    );
    json!({ "errors": errors })
}

/// Read-only validation and planning for `assignment_overrides` batch sync
/// (`prepare_assignment_overrides_for_batch_update`) for an assignment, returning
/// `Ok(Err(err_json))` on validation failure instead of falling back.
#[allow(clippy::too_many_arguments)]
pub async fn try_prepare_sync_assignment_overrides(
    pool: &canvas_db::PgPool,
    course_id: i64,
    asg: &store::AssignmentWriteMeta,
    effective_group_category_id: Option<i64>,
    allow_peer_review_children: bool,
    raw_param: Option<&Param>,
    perm: &mut CwPerm<'_>,
    me: i64,
    tz: &ZoneNow,
) -> Result<Result<PreparedOverrideSync, Value>, Fallback> {
    let existing = store::all_active_overrides_for_assignment(pool, asg.id).await?;
    prepare_sync_object_overrides_inner(
        pool,
        course_id,
        existing,
        effective_group_category_id,
        true,
        allow_peer_review_children,
        raw_param,
        perm,
        me,
        tz,
    )
    .await
}

/// Read-only validation and planning for `assignment_overrides` batch sync
/// (`prepare_assignment_overrides_for_batch_update`) for any learning object.
#[allow(clippy::too_many_arguments)]
pub async fn try_prepare_sync_object_overrides(
    pool: &canvas_db::PgPool,
    course_id: i64,
    existing: Vec<adb::AssignmentOverride>,
    effective_group_category_id: Option<i64>,
    allow_due_at: bool,
    allow_peer_review_children: bool,
    raw_param: Option<&Param>,
    perm: &mut CwPerm<'_>,
    me: i64,
    tz: &ZoneNow,
) -> Result<Result<PreparedOverrideSync, Value>, Fallback> {
    prepare_sync_object_overrides_inner(
        pool,
        course_id,
        existing,
        effective_group_category_id,
        allow_due_at,
        allow_peer_review_children,
        raw_param,
        perm,
        me,
        tz,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn prepare_sync_object_overrides_inner(
    pool: &canvas_db::PgPool,
    course_id: i64,
    existing: Vec<adb::AssignmentOverride>,
    effective_group_category_id: Option<i64>,
    allow_due_at: bool,
    _allow_peer_review_children: bool,
    raw_param: Option<&Param>,
    perm: &mut CwPerm<'_>,
    me: i64,
    tz: &ZoneNow,
) -> Result<Result<PreparedOverrideSync, Value>, Fallback> {
    // `pull_overrides_from_params`: non-array treated as empty list
    let items = deserialize_overrides_param(raw_param).unwrap_or_default();

    if items.is_empty() && existing.is_empty() {
        return Ok(Ok(PreparedOverrideSync {
            course_id,
            to_delete: vec![],
            to_update: vec![],
            to_create: vec![],
            zone: tz.zone.clone(),
        }));
    }

    let limited_vis = store::user_has_limited_section_visibility(pool, course_id, me).await?;
    let (visible_sections, visible_students): (Option<HashSet<i64>>, Option<Vec<i64>>) = if limited_vis {
        let vis_rows = canvas_db::gradebook_rows::user_course_visibilities(pool, course_id, me).await?;
        let sec_set: HashSet<i64> = vis_rows.iter().map(|v| v.course_section_id).collect();
        let vis = canvas_db::gradebook_rows::EnrollmentVisibilityFilter::from_rights(me, &vis_rows, true, true);
        let stu_ids = canvas_db::gradebook_rows::visible_student_user_ids(pool, course_id, true, true, &vis).await?;
        (Some(sec_set), Some(stu_ids))
    } else {
        (None, None)
    };

    // Collect requested IDs and split existing into keep vs delete.
    let mut keep_ids: HashSet<i64> = HashSet::new();
    for item in &items {
        let Param::Hash(h) = item else {
            continue;
        };
        if let Some(id) = h
            .get("id")
            .and_then(Param::text)
            .and_then(|s| s.parse::<i64>().ok())
        {
            keep_ids.insert(id);
        }
    }

    let mut existing_by_id: HashMap<i64, adb::AssignmentOverride> = HashMap::new();
    let mut to_delete: Vec<i64> = Vec::new();
    for ov in existing {
        if ov.context_module_id.is_some() {
            // `learning_object.assignment_overrides` only mutates direct overrides, never module overrides.
            continue;
        }
        if let Some(ref vis_secs) = visible_sections {
            if ov.set_type.as_deref() == Some("CourseSection") {
                if ov.set_id.is_none_or(|sid| !vis_secs.contains(&sid)) {
                    continue;
                }
            } else if ov.set_type.as_deref() == Some("ADHOC") {
                if let Some(ref vis_stus) = visible_students {
                    let existing_stus = adb::override_students(pool, &[ov.id]).await?;
                    if !existing_stus.iter().any(|r| vis_stus.contains(&r.user_id)) {
                        continue;
                    }
                }
            }
        }
        if keep_ids.contains(&ov.id) {
            existing_by_id.insert(ov.id, ov);
        } else {
            to_delete.push(ov.id);
        }
    }

    let mut to_update: Vec<(i64, adb::AssignmentOverride, ParsedOverrideInput)> = Vec::new();
    let mut to_create: Vec<ParsedOverrideInput> = Vec::new();
    let mut seen_sets: HashSet<(String, i64)> = HashSet::new();
    let mut seen_adhoc_students: HashSet<i64> = HashSet::new();
    let mut seen_existing_ids: HashSet<i64> = HashSet::new();

    for item in &items {
        let Param::Hash(h) = item else {
            continue;
        };
        let req_id = h
            .get("id")
            .and_then(Param::text)
            .and_then(|s| s.parse::<i64>().ok());
        let matched = req_id.and_then(|id| {
            if seen_existing_ids.insert(id) {
                existing_by_id.get(&id).cloned()
            } else {
                None
            }
        });

        let mut parsed = match interpret_override_input(
            pool,
            course_id,
            effective_group_category_id,
            matched.as_ref().and_then(|o| o.set_type.as_deref()),
            matched.as_ref().map(|o| o.title.as_str()),
            Some(*item),
            perm,
            me,
            tz,
        )
        .await?
        {
            Ok(p) => p,
            Err(errs) => return Ok(Err(json!({ "errors": errs }))),
        };

        // Preserve invisible students on section-limited ADHOC override updates.
        if let (Some(ex), Some(vis_stus)) = (&matched, &visible_students) {
            if parsed.set_type == "ADHOC" {
                if let Some(ref mut sids) = parsed.student_ids {
                    let invis = store::invisible_adhoc_override_students(pool, ex.id, vis_stus).await?;
                    for uid in invis {
                        if !sids.contains(&uid) {
                            sids.push(uid);
                        }
                    }
                    if h.get("title").and_then(Param::text).is_none() {
                        parsed.title = title_from_student_count(sids.len());
                    }
                }
            }
        }

        if let Some(err_json) = validate_parsed_override_model(&parsed, allow_due_at) {
            return Ok(Err(err_json));
        }

        // Check duplicate set_type + set_id across final set of overrides
        let eff_set_id = parsed.set_id.or_else(|| matched.as_ref().and_then(|o| o.set_id));
        if matches!(parsed.set_type.as_str(), "CourseSection" | "Group" | "Course") {
            if let Some(sid) = eff_set_id {
                if !seen_sets.insert((parsed.set_type.clone(), sid)) {
                    return Ok(Err(json!({ "errors": { "set_id": [{ "attribute": "set_id", "message": "has already been taken", "type": "taken" }] } })));
                }
            }
        }
        if parsed.set_type == "ADHOC" {
            let sids = match &parsed.student_ids {
                Some(list) => list.clone(),
                None => {
                    if let Some(ref ex) = matched {
                        adb::override_students(pool, &[ex.id])
                            .await?
                            .into_iter()
                            .map(|r| r.user_id)
                            .collect()
                    } else {
                        vec![]
                    }
                }
            };
            if sids.is_empty() {
                let msg = "must have at least one student";
                return Ok(Err(json!({ "errors": { "assignment_override_students": [{ "attribute": "assignment_override_students", "message": msg, "type": msg }] } })));
            }
            for uid in sids {
                if !seen_adhoc_students.insert(uid) {
                    return Ok(Err(json!({ "errors": { "assignment_override_students": [{ "attribute": "assignment_override_students", "message": "already belongs to an assignment override", "type": "taken" }] } })));
                }
            }
            // `AssignmentOverride.new` belongs to the login shard, and so do
            // its new links: `no_enrollment?` looks there for a remote course.
            if matched.is_none() && canvas_core::id::GlobalId(course_id).shard() != 0 {
                let msg = "is not in the assignment's course";
                return Ok(Err(json!({ "errors": { "assignment_override_students": [{ "attribute": "assignment_override_students", "message": msg, "type": msg }] } })));
            }
        }

        match matched {
            Some(ex) => to_update.push((ex.id, ex, parsed)),
            None => to_create.push(parsed),
        }
    }

    Ok(Ok(PreparedOverrideSync {
        course_id,
        to_delete,
        to_update,
        to_create,
        zone: tz.zone.clone(),
    }))
}

/// Apply a validated [`PreparedOverrideSync`] for any learning object (`Assignment`, `Quiz`, `WikiPage`, `DiscussionTopic`, `Attachment`).
pub async fn apply_sync_object_overrides(
    pool: &canvas_db::PgPool,
    root_account_id: Option<i64>,
    target: store::OverrideObjectTarget,
    plan: &PreparedOverrideSync,
    now: NaiveDateTime,
) -> Result<(usize, Vec<OverrideSave>), Fallback> {
    if plan.affected_count() == 0 {
        return Ok((0, vec![]));
    }
    // AssignmentOverride#update_due_date_smart_alerts runs for published
    // assignments in an active course when the cached due date changes.
    let alert_root = match target {
        store::OverrideObjectTarget::Assignment { id, .. }
            if canvas_db::checkpoint_writes::assignment_workflow_state(pool, id).await?.as_deref() == Some("published")
                && canvas_db::quizzes_store::course_active_now(pool, plan.course_id, now).await? => root_account_id,
        _ => None,
    };
    let mut saves = Vec::new();

    // `perform_batch_update_assignment_overrides` saves each override, so each
    // destroy, update and create writes a version
    for &del_id in &plan.to_delete {
        let before = override_attrs(pool, del_id).await?;
        store::destroy_child_overrides(pool, del_id, now).await?;
        store::destroy_override_and_peer_review_children(pool, del_id, now).await?;
        let lead = destroy_lead(&DESTROY_LEAD, &before);
        saves.push(OverrideSave { id: del_id, before: Some((before, lead)), zone: plan.zone.clone(), precise: vec![] });
    }

    for (ov_id, ex, parsed) in &plan.to_update {
        let due_at = parsed.due_at_fm();
        let lock_at = parsed.lock_at_fm();
        let (all_day, all_day_date) = if parsed.due_at_overridden {
            let (ad, add) = parsed.all_day(
                due_at,
                ex.due_at,
                ex.all_day.unwrap_or(false),
                ex.all_day_date,
            );
            (Some(ad), add)
        } else {
            (Some(false), None)
        };
        let before = override_attrs(pool, *ov_id)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        store::update_object_override(
            pool,
            *ov_id,
            &store::ObjectOverrideWrite {
                target,
                root_account_id,
                set_type: ex.set_type.as_deref().unwrap_or(&parsed.set_type),
                set_id: ex.set_id,
                title: &parsed.title,
                due_at_overridden: parsed.due_at_overridden,
                due_at,
                all_day,
                all_day_date,
                unlock_at_overridden: parsed.unlock_at_overridden,
                unlock_at: parsed.unlock_at,
                lock_at_overridden: parsed.lock_at_overridden,
                lock_at,
                unassign_item: parsed.unassign_item,
                student_ids: parsed.student_ids.as_deref(),
                now,
            },
        )
        .await?;
        if let Some(root) = alert_root
            && (ex.due_at_overridden != parsed.due_at_overridden || (parsed.due_at_overridden && ex.due_at != due_at))
        {
            store::sync_due_date_smart_alert_for_type(pool, "AssignmentOverride", *ov_id, root, due_at, now).await?;
        }
        saves.push(OverrideSave { id: *ov_id, before: Some((before, &DATES_LEAD[..])), zone: plan.zone.clone(), precise: parsed.precise() });
    }

    for parsed in &plan.to_create {
        let due_at = parsed.due_at_fm();
        let lock_at = parsed.lock_at_fm();
        let (all_day, all_day_date) = if parsed.due_at_overridden {
            let (ad, add) = parsed.all_day(due_at, None, false, None);
            (Some(ad), add)
        } else {
            (Some(false), None)
        };
        let created = store::create_object_override(
            pool,
            &store::ObjectOverrideWrite {
                target,
                root_account_id,
                set_type: &parsed.set_type,
                set_id: parsed.set_id,
                title: &parsed.title,
                due_at_overridden: parsed.due_at_overridden,
                due_at,
                all_day,
                all_day_date,
                unlock_at_overridden: parsed.unlock_at_overridden,
                unlock_at: parsed.unlock_at,
                lock_at_overridden: parsed.lock_at_overridden,
                lock_at,
                unassign_item: parsed.unassign_item,
                student_ids: parsed.student_ids.as_deref(),
                now,
            },
        )
        .await?;
        if let Some(root) = alert_root {
            store::sync_due_date_smart_alert_for_type(pool, "AssignmentOverride", created.id, root, due_at, now).await?;
        }
        saves.push(OverrideSave { id: created.id, before: None, zone: plan.zone.clone(), precise: parsed.precise() });
    }

    store::touch_override_object(pool, target, now).await?;
    Ok((plan.affected_count(), saves))
}

/// Read-only validation and planning for `assignment_overrides` batch sync on an Assignment.
#[allow(clippy::too_many_arguments)]
pub async fn prepare_sync_assignment_overrides(
    pool: &canvas_db::PgPool,
    course_id: i64,
    asg: &store::AssignmentWriteMeta,
    effective_group_category_id: Option<i64>,
    allow_peer_review_children: bool,
    raw_param: Option<&Param>,
    perm: &mut CwPerm<'_>,
    me: i64,
    tz: &ZoneNow,
) -> Result<Result<PreparedOverrideSync, Value>, Fallback> {
    let plan = try_prepare_sync_assignment_overrides(
        pool,
        course_id,
        asg,
        effective_group_category_id,
        allow_peer_review_children,
        raw_param,
        perm,
        me,
        tz,
    )
    .await?;
    Ok(plan.map_err(|validation| invalid_record_errors_from_override_json(&validation)))
}

/// Apply a validated [`PreparedOverrideSync`] (delete -> update -> create -> touch assignment).
pub async fn apply_sync_assignment_overrides(
    pool: &canvas_db::PgPool,
    course_root_account_id: i64,
    asg_id: i64,
    asg_version: i32,
    asg_root_account_id: Option<i64>,
    plan: &PreparedOverrideSync,
    now: NaiveDateTime,
) -> Result<Vec<OverrideSave>, Fallback> {
    if plan.affected_count() == 0 {
        return Ok(vec![]);
    }
    let root_acct = asg_root_account_id.or(Some(course_root_account_id));
    let quiz_info = store::find_quiz_for_assignment(pool, asg_id).await?;
    let target = store::OverrideObjectTarget::Assignment {
        id: asg_id,
        version: asg_version,
        quiz_id: quiz_info.map(|(qid, _)| qid),
        quiz_version: quiz_info.map(|(_, qv)| qv),
    };
    // the caller versions these from `override_stamps`, with their precise times
    Ok(apply_sync_object_overrides(pool, root_acct, target, plan, now).await?.1)
}

pub async fn override_attrs(pool: &canvas_db::PgPool, id: i64) -> Result<av::RowAttrs, Fallback> {
    // an override row versions every column; only a database error fails here
    av::load_override_attrs(pool, id).await.map_err(crate::api::Fallback::after_write)
}

/// An override a batch saved, with its attributes before the save (none for a
/// create) and what the save assigned first. [`write_override_versions`]
/// versions it once the caller's own writes to it are done.
pub struct OverrideSave {
    pub id: i64,
    pub before: Option<(av::RowAttrs, &'static [&'static str])>,
    pub zone: CalTz,
    pub precise: Vec<(&'static str, canvas_core::yaml::Value)>,
}

pub async fn write_override_versions(
    pool: &canvas_db::PgPool,
    saves: &[OverrideSave],
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    for s in saves {
        version_override(pool, s.id, s.before.as_ref().map(|(b, lead)| (b, *lead)), &s.zone, &s.precise, now).await?;
    }
    Ok(())
}

/// What `destroy` assigns before its save, in order.
pub const DESTROY_LEAD: [&str; 6] = ["assignment_id", "set_type", "workflow_state", "assignment_version", "quiz_id", "title"];

/// [`DESTROY_LEAD`] for an override a model callback loads and destroys
/// (`destroy_if_empty_set`, `CoursePacing::RemoveOverridesService`), which
/// reads neither `assignment_id` nor `set_type` first.
pub const RELOADED_DESTROY_LEAD: [&str; 4] = ["workflow_state", "assignment_version", "quiz_id", "title"];

/// `default_values`' `set_title_if_needed` on a destroy assigns `title` unless
/// an ADHOC override (its students already gone) keeps the title it has.
pub fn destroy_lead<'a>(lead: &'a [&'static str], before: &av::RowAttrs) -> &'a [&'static str] {
    use canvas_core::yaml::Value as Y;
    let adhoc = matches!(before.get("set_type"), Some(Y::Str(t)) if t == "ADHOC");
    let titled = matches!(before.get("title"), Some(Y::Str(_)));
    if adhoc && titled { &lead[..lead.len() - 1] } else { lead }
}

/// What `interpret_assignment_override_data` assigns, in order.
pub const DATES_LEAD: [&str; 10] = [
    "assignment_id",
    "set_type",
    "due_at_overridden",
    "due_at",
    "all_day",
    "all_day_date",
    "unlock_at_overridden",
    "unlock_at",
    "lock_at_overridden",
    "lock_at",
];

/// `AssignmentOverride`'s `simply_versioned keep: 10`: a version on create,
/// and on a save that changed more than `updated_at`.
pub async fn version_override(
    pool: &canvas_db::PgPool,
    id: i64,
    before: Option<(&av::RowAttrs, &[&str])>,
    zone: &CalTz,
    precise: &[(&str, canvas_core::yaml::Value)],
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let mut after = override_attrs(pool, id).await?;
    if before.is_some_and(|(b, _)| b.same_except_updated_at(&after)) {
        return Ok(());
    }
    for (k, v) in precise {
        after.set(k, v.clone());
    }
    if !zone.is_utc() {
        after.in_zone(&zone.iana, |t| zone.utc_to_local(t));
    }
    let body = match before {
        None => after.new_record_version_yaml(),
        // the attributes the save touched first lead the yaml
        Some((_, lead)) => after.version_yaml(lead),
    };
    av::insert_typed_version_now(pool, "AssignmentOverride", id, &body, av::OVERRIDE_KEEP, now).await?;
    Ok(())
}
