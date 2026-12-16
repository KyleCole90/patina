//! The part of `routes::courses::misc` other areas use; the rest is in
//! rust/crates/web-courses/src/routes/courses/misc.rs.

use canvas_core::yaml;
use canvas_core::yaml::Value as YamlVal;
use canvas_db::courses_rows as cdb;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use chrono::NaiveDateTime;
use serde_json::{Value, json};
use crate::api::{Call, Fallback};

pub fn syllabus_settings(raw: Option<&str>, now: chrono::NaiveDateTime) -> Result<String, Fallback> {
    // `update_syllabus_timestamp`: a `Time#to_s` string setting
    let mut entries = super::settings::decode_settings_yaml(raw)?;
    let stamp = YamlVal::Str(now.format("%Y-%m-%d %H:%M:%S UTC").to_string());
    match entries.iter_mut().find(|(k, _)| matches!(k, YamlVal::Symbol(s) | YamlVal::Str(s) if s == "syllabus_updated_at")) {
        Some(e) => e.1 = stamp,
        None => entries.push((YamlVal::Symbol("syllabus_updated_at".into()), stamp)),
    }
    Ok(yaml::encode(&YamlVal::Hash(entries)))
}

/// The accessibility fixer saves a Course through SyllabusResource. Its
/// attribute order is the same as a syllabus restore.
pub async fn save_fixed_syllabus(
    conn: &mut canvas_db::PgConnection,
    course_id: i64,
    body: &str,
    call: &Call,
    versioning: bool,
) -> Result<(), Fallback> {
    let course = cdb::course_version_row(conn, course_id).await?;
    if course.syllabus_body.as_deref() == Some(body) {
        return Ok(());
    }
    let now = call.ctx.clock.now_naive();
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let settings = syllabus_settings(course.settings.as_deref(), now)?;
    let me = call.ctx.login.as_ref().expect("checked login").user.id;
    cdb::update_course_syllabus_and_settings(conn, course_id, Some(body), &settings, now).await?;
    if versioning {
        super::writes::save_syllabus_versions_in(
            conn, course_id, course.syllabus_body.as_deref(), me, super::writes::RESTORE_VERSION_LEADING, now, &zone,
        ).await.map_err(Fallback::after_write)?;
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ReqItem {
    pub id: i64,
    pub rtype: Option<String>,
    pub min_score: Option<String>,
}

pub fn parse_req_items(raw: Option<&str>) -> Result<Vec<ReqItem>, Fallback> {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(vec![]);
    };
    let doc = crate::api::raised::yaml(s)?;
    let Some(arr) = doc.as_array() else {
        return Ok(vec![]);
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        // ContextModule#completion_requirements_visible_to matches integer
        // content tag ids. A missing type still participates in hash equality.
        let Some(YamlVal::Int(id)) = item.get("id") else { continue };
        let id = *id;
        let rtype = item.get("type").and_then(|v| match v {
            YamlVal::Str(st) | YamlVal::Symbol(st) => Some(st.clone()),
            _ => None,
        });
        let min_score = item.get("min_score").and_then(|v| match v {
            YamlVal::Nil => None,
            YamlVal::Int(n) => Some(n.to_string()),
            YamlVal::Float(f) => Some(f.to_string()),
            YamlVal::Str(st) if !st.is_empty() => Some(st.clone()),
            _ => None,
        });
        out.push(ReqItem { id, rtype, min_score });
    }
    Ok(out)
}

pub fn compute_course_progress_json(
    course_id: i64,
    origin: &str,
    modules: &[canvas_db::modules_rows::ContextModuleRow],
    tags: &[(i64, i64, Option<i32>)],
    progs: &[cdb::ModuleProgressRow],
) -> Result<Value, Fallback> {
    progress_json(course_id, origin, modules, tags, progs, progs)
}

fn progress_json(
    course_id: i64,
    origin: &str,
    modules: &[canvas_db::modules_rows::ContextModuleRow],
    tags: &[(i64, i64, Option<i32>)],
    progs: &[cdb::ModuleProgressRow],
    completion_times: &[cdb::ModuleProgressRow],
) -> Result<Value, Fallback> {
    use std::collections::{HashMap, HashSet};

    let mut active_tag_ids_by_mod: HashMap<i64, HashSet<i64>> = HashMap::new();
    let mut tags_by_mod: HashMap<i64, Vec<(i64, Option<i32>)>> = HashMap::new();
    for &(tid, mid, pos) in tags {
        active_tag_ids_by_mod.entry(mid).or_default().insert(tid);
        tags_by_mod.entry(mid).or_default().push((tid, pos));
    }
    let req_count_map: HashMap<_, _> = modules.iter().map(|m| (m.id, m.requirement_count)).collect();
    let prog_by_mod: HashMap<i64, &cdb::ModuleProgressRow> =
        progs.iter().map(|p| (p.context_module_id, p)).collect();

    let mut mod_reqs_map: HashMap<i64, Vec<ReqItem>> = HashMap::new();
    let mut all_reqs_seen: HashSet<ReqItem> = HashSet::new();
    let mut requirement_count: usize = 0;

    for m in modules {
        let parsed = parse_req_items(m.completion_requirements.as_deref())?;
        let active_set = active_tag_ids_by_mod.get(&m.id);
        let visible: Vec<ReqItem> = parsed
            .into_iter()
            .filter(|r| active_set.is_some_and(|s| s.contains(&r.id)))
            .collect();
        for r in &visible {
            if all_reqs_seen.insert(r.clone()) {
                requirement_count += 1;
            }
        }
        mod_reqs_map.insert(m.id, visible);
    }

    let mut completed_seen: HashSet<ReqItem> = HashSet::new();
    let mut all_progs_completed = true;

    for p in progs {
        let mod_reqs = mod_reqs_map.get(&p.context_module_id);
        let met = parse_req_items(p.requirements_met.as_deref())?;
        let mut met_for_mod: HashSet<ReqItem> = HashSet::new();
        if let Some(reqs) = mod_reqs {
            for r in met {
                if reqs.contains(&r) {
                    met_for_mod.insert(r.clone());
                    completed_seen.insert(r);
                }
            }
        }
        let visible_count = mod_reqs.map_or(0, Vec::len);
        let needed = if visible_count > 0 {
            req_count_map
                .get(&p.context_module_id)
                .copied()
                .flatten()
                .map_or(visible_count, |n| n.max(0) as usize)
        } else {
            0
        };
        if met_for_mod.len() < needed {
            all_progs_completed = false;
        }
    }

    let current_module = modules.iter().find(|m| {
        prog_by_mod
            .get(&m.id)
            .is_none_or(|p| p.workflow_state.as_deref() != Some("completed"))
    });
    let next_requirement_url: Option<String> = current_module
        .filter(|m| m.require_sequential_progress == Some(true))
        .and_then(|m| {
            let cur_pos = prog_by_mod.get(&m.id).and_then(|p| p.current_position)?;
            let mod_tags = tags_by_mod.get(&m.id)?;
            let (tag_id, _) = mod_tags.iter().find(|(_, pos)| *pos == Some(cur_pos))?;
            Some(format!("{origin}/courses/{course_id}/modules/items/{tag_id}"))
        });

    let completed_at = if requirement_count > 0 && all_progs_completed {
        completion_times.iter().filter_map(|p| p.completed_at).max().map(iso8601)
    } else {
        None
    };

    Ok(json!({
        "requirement_count": requirement_count,
        "requirement_completed_count": completed_seen.len(),
        "next_requirement_url": next_requirement_url,
        "completed_at": completed_at,
    }))
}

// ============================================================================
// Helpers
// ============================================================================

pub fn has_completion_requirements(raw: Option<&str>) -> bool {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return false;
    };
    match yaml::decode(s) {
        Ok(YamlVal::Array(arr)) => !arr.is_empty(),
        _ => true,
    }
}

pub fn iso8601(dt: NaiveDateTime) -> String {
    dt.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// `CourseProgress.new(course, user, preloaded_progressions:).to_json` in
/// `courses_for_user` (not read-only): `next_requirement_url` walks the
/// modules after `evaluate_for` runs on each, while the completed count and
/// `completed_at` read the progressions preloaded before.
pub async fn course_progress_evaluated(call: &Call, course_id: i64, user_id: i64) -> Result<Value, Fallback> {
    course_progress_with_preload(call, course_id, user_id, true).await
}

/// Show uses an ActiveRecord relation. Its maximum(:completed_at) query
/// sees progressions evaluated by current_requirement_url, unlike index's
/// preloaded array. Both count completed requirements before evaluation.
pub async fn course_progress_with_preload(
    call: &Call, course_id: i64, user_id: i64, preloaded: bool,
) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let modules = cdb::course_active_modules(pool, course_id).await?;
    let module_based = modules.iter().any(|m| has_completion_requirements(m.completion_requirements.as_deref()));
    if !module_based || !cdb::user_is_student_in_course(pool, course_id, user_id).await? {
        return Ok(json!({
            "error": {
                "message": "no progress available because this course is not module based (has modules and module completion requirements) or the user is not enrolled as a student in this course"
            }
        }));
    }
    progress_for_user(call, course_id, user_id, true, preloaded).await
}

/// CourseProgress uses the student's visible modules and items even when
/// requested by an instructor. Read-only endpoints never evaluate progress.
pub async fn student_progress(call: &Call, course_id: i64, user_id: i64, evaluate: bool) -> Result<Value, Fallback> {
    progress_for_user(call, course_id, user_id, evaluate, false).await
}

async fn progress_for_user(
    call: &Call, course_id: i64, user_id: i64, evaluate: bool, preloaded_rows: bool,
) -> Result<Value, Fallback> {
    use crate::routes::modules;
    let pool = call.ctx.app.db.default_pool();
    let course = match crate::routes::modules::find_course(call, &course_id.to_string()).await? {
        Ok(c) => c,
        Err(_) => return Err(Fallback::NOT_FOUND),
    };
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().chain([user_id]).map(UserId).collect(),
        courses: vec![CourseId(course_id)],
        ..Default::default()
    };
    let mut perm = crate::routes::modules::ModPerm::load(call, scope, None, &[], &[]).await?;
    let visible = crate::routes::modules::modules_visible_to(pool, &mut perm, &course, Some(user_id)).await?;
    let mod_ids: Vec<_> = visible.iter().map(|m| m.id).collect();
    let mut tags = canvas_db::modules_rows::course_context_module_tags(pool, course_id, false).await?;
    tags.retain(|tag| tag.context_module_id.is_some_and(|id| mod_ids.contains(&id)));
    modules::progression::filter_tags_for_da(pool, course_id, &[user_id], &mut tags, false).await?;
    let tags: Vec<_> = tags.into_iter().filter_map(|tag| Some((tag.id, tag.context_module_id?, tag.position))).collect();
    let preloaded = cdb::course_module_progressions_for_users(pool, &mod_ids, &[user_id]).await?;
    let origin = format!("http://{}", modules::default_host(&call.ctx).unwrap_or_default());
    if !evaluate {
        return compute_course_progress_json(course_id, &origin, &visible, &tags, &preloaded);
    }
    let now = call.ctx.clock.now_naive();
    modules::progression::evaluate_for_modules(pool, &mut perm, &course, &visible, user_id, now).await?;
    let evaluated = cdb::course_module_progressions_for_users(pool, &mod_ids, &[user_id]).await?;
    // completed? enumerates the relation cached by requirements_completed.
    // Only maximum(:completed_at) issues another query after evaluate_for.
    let times = if preloaded_rows { &preloaded } else { &evaluated };
    let mut out = progress_json(course_id, &origin, &visible, &tags, &preloaded, times)?;
    let current = compute_course_progress_json(course_id, &origin, &visible, &tags, &evaluated)?;
    if let (Some(o), Some(url)) = (out.as_object_mut(), current.get("next_requirement_url")) {
        o.insert("next_requirement_url".into(), url.clone());
    }
    Ok(out)
}
