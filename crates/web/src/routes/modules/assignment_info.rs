//! `ContextModulesController` info endpoints:
//! - `GET /courses/:course_id/modules/items/assignment_info` (`content_tag_assignment_data`, 1,358 reqs)
//! - `GET /courses/:course_id/modules/items/estimated_duration_info` (`content_tag_estimated_duration_data`, 21 reqs)
//! - `GET /courses/:course_id/modules/items/master_course_info` (`content_tag_master_course_data`, 43 reqs)
//! - `GET /courses/:course_id/modules/:context_module_id/prerequisites/:code` (`content_tag_prerequisites_needing_finishing`, 14 reqs)

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::modules_rows::{self as mdb, uniq_i64};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use canvas_serializers::time;
use serde_json::{Map, Value, json};

use super::{
    ModPerm, Outcome, accept_language, check_english, find_course, module_items_visible_to,
    modules_visible_to, parse_id, progression_is_outdated, unauthorized,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};

pub(crate) async fn assignment_info(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| assignment_info_action(call, course, lang)).await
}

pub(crate) async fn estimated_duration_info(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        estimated_duration_info_action(call, course, lang)
    })
    .await
}

pub(crate) async fn master_course_info(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        master_course_info_action(call, course, lang)
    })
    .await
}

pub(crate) async fn prerequisites_needing_finishing(
    State(app): State<AppState>,
    Path((course, module_id, code)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        prerequisites_action(call, course, module_id, code, lang)
    })
    .await
}

/// `ContextModulesController#content_tag_assignment_data` (1,358 reqs).
async fn assignment_info_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[], &[]).await?;
    let (can_read, user_is_admin) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            (
                p.grants(c, me.map(UserId), "read"),
                p.grants(c, me.map(UserId), "read_as_admin"),
            )
        })
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let modules_perf = perm
        .account_feature_enabled(course.account_id, "modules_perf")
        .await?;

    let mut all_tags = module_items_visible_to(pool, &mut perm, &course, me).await?;
    if modules_perf {
        if let Some(raw_mid) = call.params.get("context_module_id") {
            let mid = parse_id(raw_mid, "non-numeric context_module_id")?;
            let vis_mods = modules_visible_to(pool, &mut perm, &course, me).await?;
            if !vis_mods.iter().any(|m| m.id == mid) {
                return Ok(call.enc.render(StatusCode::NOT_FOUND, json!({})));
            }
            all_tags.retain(|t| t.context_module_id == Some(mid));
        }
    }

    // Collect content IDs by type
    let mut asg_ids = Vec::new();
    let mut quiz_ids = Vec::new();
    let mut disc_ids = Vec::new();
    let mut wp_ids = Vec::new();

    for t in &all_tags {
        let Some(cid) = t.content_id else { continue };
        if cid <= 0 {
            continue;
        }
        match t.content_type_str() {
            "Assignment" => asg_ids.push(cid),
            "Quizzes::Quiz" | "Quiz" => quiz_ids.push(cid),
            "DiscussionTopic" => disc_ids.push(cid),
            "WikiPage" => wp_ids.push(cid),
            _ => {}
        }
    }

    let quizzes = mdb::quizzes_meta(pool, &uniq_i64(quiz_ids.clone())).await?;
    let discussions = mdb::discussions_meta(pool, &uniq_i64(disc_ids)).await?;
    let wiki_pages = mdb::wiki_pages_meta(pool, &uniq_i64(wp_ids)).await?;

    let mut all_asg_ids = asg_ids;
    for q in quizzes.values() {
        if let Some(aid) = q.assignment_id {
            all_asg_ids.push(aid);
        }
    }
    for d in discussions.values() {
        if let Some(aid) = d.assignment_id {
            all_asg_ids.push(aid);
        }
    }
    for w in wiki_pages.values() {
        if let Some(aid) = w.assignment_id {
            all_asg_ids.push(aid);
        }
    }
    all_asg_ids = uniq_i64(all_asg_ids);
    let assignments = mdb::assignments_basic_meta(pool, &all_asg_ids).await?;

    // Check peer_review_allocation_and_grading feature
    let pr_enabled = perm
        .course_feature_enabled(course.id, "peer_review_allocation_and_grading")
        .await?;

    // Check overrides counts for assignments & standalone quizzes
    let asg_ov_counts = mdb::override_counts_for_assignments(pool, &all_asg_ids).await?;
    let plain_quiz_ids: Vec<i64> = quizzes
        .values()
        .filter(|q| q.assignment_id.is_none())
        .map(|q| q.id)
        .collect();
    let quiz_ov_counts = mdb::override_counts_for_quizzes(pool, &plain_quiz_ids).await?;

    // Check for any complex cases we hand to Rails with a named reason:
    // - assignments with active overrides (OverrideTooltipPresenter / overridden_for)
    // - assignments with sub_assignments (discussion checkpoints)
    // - assignments with peer_reviews when peer_review_allocation_and_grading is on
    // - plain quizzes with active overrides
    for a in assignments.values() {
        if me.is_some() {
            if a.has_sub_assignments {
                return Err(Fallback("content_tag_assignment_data checkpoints"));
            }
            if pr_enabled && a.peer_reviews == Some(true) {
                return Err(Fallback("content_tag_assignment_data peer_review"));
            }
            if asg_ov_counts.get(&a.id).copied().unwrap_or(0) > 0 {
                return Err(Fallback("content_tag_assignment_data assignment overrides"));
            }
        }
    }
    for &qid in &plain_quiz_ids {
        if me.is_some() && quiz_ov_counts.get(&qid).copied().unwrap_or(0) > 0 {
            return Err(Fallback("content_tag_assignment_data quiz overrides"));
        }
    }

    // Batch submissions / excused / external_data
    let submitted_asgs: HashSet<i64> = if let (Some(uid), false) = (me, all_asg_ids.is_empty()) {
        mdb::submitted_assignment_ids_for_user(pool, uid, &all_asg_ids).await?
    } else {
        HashSet::new()
    };
    let excused_asgs: HashSet<i64> = if let (Some(uid), false) = (me, all_asg_ids.is_empty()) {
        mdb::excused_assignment_ids_for_user(pool, uid, &all_asg_ids).await?
    } else {
        HashSet::new()
    };
    let submitted_quizzes: HashSet<i64> =
        if let (Some(uid), false) = (me, plain_quiz_ids.is_empty()) {
            mdb::submitted_quiz_ids_for_user(pool, uid, &plain_quiz_ids).await?
        } else {
            HashSet::new()
        };
    let ext_data = mdb::assignment_external_data(pool, &all_asg_ids).await?;

    let now = call.ctx.clock.now_naive();
    let _ = user_is_admin;
    let mut info = Map::new();

    for tag in &all_tags {
        let ct = tag.content_type_str();
        let cid = tag.content_id.unwrap_or(0);

        // Determine linked assignment & todo_date
        let (linked_asg, plain_quiz, todo_date) = match ct {
            "Assignment" => (assignments.get(&cid), None, None),
            "DiscussionTopic" => {
                let d = discussions.get(&cid);
                let a = d.and_then(|d| d.assignment_id).and_then(|aid| assignments.get(&aid));
                (a, None, d.and_then(|d| d.todo_date))
            }
            "WikiPage" => {
                let w = wiki_pages.get(&cid);
                let a = w.and_then(|w| w.assignment_id).and_then(|aid| assignments.get(&aid));
                (a, None, w.and_then(|w| w.todo_date))
            }
            "Quizzes::Quiz" | "Quiz" => {
                let q = quizzes.get(&cid);
                let a = q.and_then(|q| q.assignment_id).and_then(|aid| assignments.get(&aid));
                if a.is_some() {
                    (a, None, None)
                } else {
                    (None, q, None)
                }
            }
            _ => (None, None, None),
        };

        let mut entry = Map::new();
        if let Some(a) = linked_asg {
            if me.is_some() {
                if let Some(due_at) = a.due_at {
                    entry.insert("due_date".into(), time(Some(due_at)));
                }
                entry.insert("points_possible".into(), float_or_null(a.points_possible));
                if let Some(due_at) = a.due_at {
                    if due_at < now
                        && expects_submission(a.submission_types.as_deref())
                        && !submitted_asgs.contains(&a.id)
                        && !excused_asgs.contains(&a.id)
                    {
                        entry.insert("past_due".into(), Value::Bool(true));
                    }
                }
            }
            entry.insert("todo_date".into(), time(todo_date));
            if let Some(raw_ed) = ext_data.get(&a.id) {
                if let Ok(v) = serde_json::from_str::<Value>(raw_ed) {
                    if v.get("key").and_then(|k| k.as_str())
                        == Some("https://canvas.instructure.com/lti/mastery_connect_assessment")
                    {
                        if let Some(obj) = v.get("objectives") {
                            entry.insert("mc_objectives".into(), obj.clone());
                        }
                    }
                }
            }
        } else if let Some(q) = plain_quiz {
            if me.is_some() {
                if let Some(due_at) = q.due_at {
                    entry.insert("due_date".into(), time(Some(due_at)));
                }
                if q.quiz_type.as_deref() != Some("survey") {
                    entry.insert("points_possible".into(), float_or_null(q.points_possible));
                }
                if let Some(due_at) = q.due_at {
                    if due_at < now && !submitted_quizzes.contains(&q.id) {
                        entry.insert("past_due".into(), Value::Bool(true));
                    }
                }
            }
            entry.insert("todo_date".into(), Value::Null);
        } else {
            entry.insert("points_possible".into(), Value::Null);
            entry.insert("due_date".into(), Value::Null);
            entry.insert("todo_date".into(), time(todo_date));
        }

        info.insert(tag.id.to_string(), Value::Object(entry));
    }

    Ok(call.json(Value::Object(info)))
}

/// `ContextModulesController#content_tag_estimated_duration_data` (21 reqs).
async fn estimated_duration_info_action(
    call: Call,
    raw_course: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = super::require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[], &[]).await?;
    let can_read = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], me.map(UserId), "read"))
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let modules_perf = perm
        .account_feature_enabled(course.account_id, "modules_perf")
        .await?;
    let mut all_tags = module_items_visible_to(pool, &mut perm, &course, me).await?;
    if modules_perf {
        if let Some(raw_mid) = call.params.get("context_module_id") {
            let mid = parse_id(raw_mid, "non-numeric context_module_id")?;
            let vis_mods = modules_visible_to(pool, &mut perm, &course, me).await?;
            if !vis_mods.iter().any(|m| m.id == mid) {
                return Ok(call.enc.render(StatusCode::NOT_FOUND, json!({})));
            }
            all_tags.retain(|t| t.context_module_id == Some(mid));
        }
    }

    let tag_ids: Vec<i64> = all_tags.iter().map(|t| t.id).collect();
    let mut asg_ids = Vec::new();
    let mut att_ids = Vec::new();
    let mut wp_ids = Vec::new();
    let mut disc_ids = Vec::new();
    let mut quiz_ids = Vec::new();
    for t in &all_tags {
        let Some(cid) = t.content_id else { continue };
        match t.content_type_str() {
            "Assignment" => asg_ids.push(cid),
            "Attachment" => att_ids.push(cid),
            "WikiPage" => wp_ids.push(cid),
            "DiscussionTopic" => disc_ids.push(cid),
            "Quizzes::Quiz" | "Quiz" => quiz_ids.push(cid),
            _ => {}
        }
    }
    let durs = mdb::estimated_durations_batch(
        pool,
        &tag_ids,
        &uniq_i64(asg_ids),
        &uniq_i64(att_ids),
        &uniq_i64(wp_ids),
        &uniq_i64(disc_ids),
        &uniq_i64(quiz_ids),
    )
    .await?;

    let mut tag_durs: HashMap<i64, i64> = HashMap::new();
    let mut content_durs: HashMap<(&'static str, i64), i64> = HashMap::new();
    for d in durs {
        if d.has_ym {
            return Err(Fallback("estimated_duration year/month interval"));
        }
        let secs = d.duration_secs.unwrap_or(0);
        if let Some(id) = d.content_tag_id {
            tag_durs.insert(id, secs);
        }
        if let Some(id) = d.assignment_id {
            content_durs.insert(("Assignment", id), secs);
        }
        if let Some(id) = d.attachment_id {
            content_durs.insert(("Attachment", id), secs);
        }
        if let Some(id) = d.wiki_page_id {
            content_durs.insert(("WikiPage", id), secs);
        }
        if let Some(id) = d.discussion_topic_id {
            content_durs.insert(("DiscussionTopic", id), secs);
        }
        if let Some(id) = d.quiz_id {
            content_durs.insert(("Quizzes::Quiz", id), secs);
        }
    }

    let mut info: Map<String, Value> = Map::new();
    for t in &all_tags {
        let Some(mid) = t.context_module_id else { continue };
        let ct = t.content_type_str();
        let secs = match ct {
            "Attachment" | "Assignment" | "WikiPage" | "Quizzes::Quiz" | "DiscussionTopic" => t
                .content_id
                .and_then(|cid| content_durs.get(&(ct, cid)).copied())
                .or_else(|| tag_durs.get(&t.id).copied())
                .unwrap_or(0),
            _ => tag_durs.get(&t.id).copied().unwrap_or(0),
        };
        let mins = secs / 60;
        let mod_entry = info
            .entry(mid.to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if let Value::Object(m) = mod_entry {
            m.insert(
                t.id.to_string(),
                json!({
                    "estimated_duration_minutes": mins,
                    "can_set_estimated_duration": t.can_set_estimated_duration()
                }),
            );
        }
    }

    Ok(call.json(Value::Object(info)))
}

/// `ContextModulesController#content_tag_master_course_data` (43 reqs).
async fn master_course_info_action(
    call: Call,
    raw_course: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = super::require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[], &[]).await?;
    let can_read_admin = perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course.id)],
                me.map(UserId),
                "read_as_admin",
            )
        })
        .await?;
    if !can_read_admin {
        return Ok(unauthorized(&call));
    }

    let is_child = mdb::is_child_course(pool, course.id).await?;
    let is_master = mdb::is_master_course(pool, course.id).await?;
    if !is_child && !is_master {
        return Ok(call.json(json!({})));
    }

    let modules_perf = perm
        .account_feature_enabled(course.account_id, "modules_perf")
        .await?;
    let mut all_tags = module_items_visible_to(pool, &mut perm, &course, me).await?;
    if modules_perf {
        if let Some(raw_mid) = call.params.get("context_module_id") {
            let mid = parse_id(raw_mid, "non-numeric context_module_id")?;
            let vis_mods = modules_visible_to(pool, &mut perm, &course, me).await?;
            if !vis_mods.iter().any(|m| m.id == mid) {
                return Ok(call
                    .enc
                    .render(StatusCode::NOT_FOUND, json!({ "tag_restrictions": {} })));
            }
            all_tags.retain(|t| t.context_module_id == Some(mid));
        }
    }

    all_tags.retain(|t| {
        matches!(
            t.content_type_str(),
            "Assignment" | "Attachment" | "DiscussionTopic" | "Quizzes::Quiz" | "WikiPage"
        )
    });
    if let Some(raw_tid) = call.params.get("tag_id") {
        let tid = parse_id(raw_tid, "non-numeric tag_id")?;
        all_tags.retain(|t| t.id == tid);
    }

    let tag_ids: Vec<i64> = all_tags.iter().map(|t| t.id).collect();
    let mut restrictions = Map::new();
    if !tag_ids.is_empty() {
        let rows = if is_child {
            mdb::fetch_module_item_restrictions_for_child(pool, &tag_ids).await?
        } else {
            mdb::fetch_module_item_restrictions_for_master(pool, &tag_ids).await?
        };
        let mut seen = HashSet::new();
        for (tid, raw) in rows {
            seen.insert(tid);
            let parsed = parse_restrictions_yaml(raw.as_deref())?;
            restrictions.insert(tid.to_string(), parsed);
        }
        if !is_child {
            for tid in &tag_ids {
                if !seen.contains(tid) {
                    restrictions.insert(tid.to_string(), Value::Object(Map::new()));
                }
            }
        }
    }

    Ok(call.json(json!({ "tag_restrictions": restrictions })))
}

fn parse_restrictions_yaml(raw: Option<&str>) -> Result<Value, Fallback> {
    let Some(text) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(Value::Object(Map::new()));
    };
    let val = canvas_core::yaml::decode(text)
        .map_err(|_| Fallback("master_course restrictions yaml"))?;
    match val {
        canvas_core::yaml::Value::Nil => Ok(Value::Object(Map::new())),
        canvas_core::yaml::Value::Hash(pairs)
        | canvas_core::yaml::Value::HashWithIndifferentAccess(pairs) => {
            let mut m = Map::new();
            for (k, v) in pairs {
                let ks = match k {
                    canvas_core::yaml::Value::Symbol(s) | canvas_core::yaml::Value::Str(s) => s,
                    _ => return Err(Fallback("master_course restriction non-string key")),
                };
                let jv = match v {
                    canvas_core::yaml::Value::Bool(b) => Value::Bool(b),
                    canvas_core::yaml::Value::Nil => Value::Null,
                    canvas_core::yaml::Value::Str(s) => Value::String(s),
                    canvas_core::yaml::Value::Int(n) => Value::from(n),
                    _ => return Err(Fallback("master_course restriction value type")),
                };
                m.insert(ks, jv);
            }
            Ok(Value::Object(m))
        }
        _ => Err(Fallback("master_course restrictions not a hash")),
    }
}

/// `ContextModulesController#content_tag_prerequisites_needing_finishing` (14 reqs).
async fn prerequisites_action(
    call: Call,
    raw_course: String,
    raw_module: String,
    code: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = super::require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;
    let module_id = parse_id(&raw_module, "non-numeric context_module_id")?;

    let (asset_type, asset_id) = parse_asset_string(&code)?;
    if asset_id == 0 {
        return Ok(call.error(ApiError::NotFound));
    }

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let active_mods = mdb::course_modules(pool, course.id, false).await?;
    let Some(cm) = active_mods.iter().find(|m| m.id == module_id) else {
        return Ok(call.error(ApiError::NotFound));
    };

    let Some(uid) = me else {
        return Ok(call.json(json!({})));
    };
    let all_mod_ids: Vec<i64> = active_mods.iter().map(|m| m.id).collect();
    let progs = mdb::progressions_for_user(pool, uid, &all_mod_ids).await?;
    let progs_by_mod: HashMap<i64, &mdb::ProgressionRow> = progs
        .iter()
        .filter_map(|p| p.context_module_id.map(|mid| (mid, p)))
        .collect();

    let now = call.ctx.clock.now_naive();
    let Some(&prog) = progs_by_mod.get(&cm.id) else {
        return Err(Fallback("progression evaluation write"));
    };
    if progression_is_outdated(prog, cm, now) {
        return Err(Fallback("progression evaluation write"));
    }

    let active_tags = mdb::context_module_tags_for_modules(pool, &all_mod_ids, false).await?;
    let tag = if asset_type == "ContentTag" {
        active_tags.iter().find(|t| t.id == asset_id)
    } else {
        active_tags.iter().find(|t| {
            t.context_module_id == Some(module_id)
                && t.content_id == Some(asset_id)
                && t.content_type_str() == asset_type
        })
    };

    let cur_pos = prog.current_position.unwrap_or(0);
    if prog.workflow_state == "locked" {
        // Walk prerequisite chain of active modules with lower position
        let mut prev_mods: Vec<&mdb::ContextModuleRow> = active_mods
            .iter()
            .filter(|m| m.position.unwrap_or(0) < cm.position.unwrap_or(0))
            .collect();
        prev_mods.reverse();
        let mut prereq_ids: Vec<i64> = mdb::parse_prerequisites(cm.prerequisites.as_deref())
            .map_err(|_| Fallback("prerequisites yaml"))?
            .into_iter()
            .filter(|p| p.kind == "context_module")
            .map(|p| p.id)
            .collect();
        let mut valid_prev = Vec::new();
        for m in prev_mods {
            if prereq_ids.contains(&m.id) {
                valid_prev.push(m);
                let mp = mdb::parse_prerequisites(m.prerequisites.as_deref())
                    .map_err(|_| Fallback("prerequisites yaml"))?;
                prereq_ids.extend(
                    mp.into_iter()
                        .filter(|p| p.kind == "context_module")
                        .map(|p| p.id),
                );
            }
        }
        valid_prev.reverse();
        let mut out_mods = Vec::new();
        for m in valid_prev {
            let Some(&mp) = progs_by_mod.get(&m.id) else {
                return Err(Fallback("progression evaluation write"));
            };
            if progression_is_outdated(mp, m, now) {
                return Err(Fallback("progression evaluation write"));
            }
            if mp.workflow_state == "completed" {
                continue;
            }
            let pres = prereqs_needing_finishing(&call, course.id, m, mp, &active_tags, None)?;
            out_mods.push(json!({
                "id": m.id,
                "name": m.name,
                "prerequisites": pres,
                "locked": mp.workflow_state == "locked",
            }));
        }
        return Ok(call.json(json!({ "locked": true, "modules": out_mods })));
    }

    if cm.require_sequential_progress == Some(true)
        && tag.and_then(|t| t.position).is_some_and(|tp| cur_pos < tp)
    {
        let pres = prereqs_needing_finishing(&call, course.id, cm, prog, &active_tags, tag)?;
        return Ok(call.json(json!({
            "locked": true,
            "modules": [{
                "id": cm.id,
                "name": cm.name,
                "prerequisites": pres,
                "locked": false,
            }]
        })));
    }

    Ok(call.json(json!({ "locked": false })))
}

fn prereqs_needing_finishing(
    call: &Call,
    course_id: i64,
    cm: &mdb::ContextModuleRow,
    prog: &mdb::ProgressionRow,
    all_tags: &[mdb::ContentTagRow],
    before_tag: Option<&mdb::ContentTagRow>,
) -> Result<Vec<Value>, Fallback> {
    let reqs = mdb::parse_completion_requirements(cm.completion_requirements.as_deref())
        .map_err(|_| Fallback("completion_requirements yaml"))?;
    let met = mdb::parse_requirements_met(prog.requirements_met.as_deref())
        .map_err(|_| Fallback("requirements_met yaml"))?;
    let cur_pos = prog.current_position.unwrap_or(0);
    let mut out = Vec::new();
    for tag in all_tags.iter().filter(|t| t.context_module_id == Some(cm.id)) {
        let Some(req) = reqs.iter().find(|r| r.id == tag.id) else {
            continue;
        };
        if met.iter().any(|m| m.id == req.id && m.kind == req.kind) {
            continue;
        }
        if let Some(bt) = before_tag {
            if tag.position.unwrap_or(0) > bt.position.unwrap_or(0) {
                continue;
            }
        }
        let mut req_map = Map::new();
        req_map.insert("id".into(), req.id.into());
        req_map.insert("type".into(), req.kind.clone().into());
        if let Some(ms) = req.min_score {
            req_map.insert("min_score".into(), float_or_null(Some(ms)));
        }
        if let Some(mp) = req.min_percentage {
            req_map.insert("min_percentage".into(), float_or_null(Some(mp)));
        }
        let desc = requirement_description(req);
        let available = prog.workflow_state != "locked"
            && (cm.require_sequential_progress != Some(true)
                || tag.position.unwrap_or(0) <= cur_pos);
        out.push(json!({
            "url": format!("{}/courses/{}/modules/items/{}", call.origin, course_id, tag.id),
            "id": tag.id,
            "context_module_id": cm.id,
            "title": tag.title,
            "requirement": Value::Object(req_map),
            "requirement_description": desc,
            "available": available,
        }));
    }
    Ok(out)
}

fn requirement_description(req: &mdb::CompletionRequirement) -> Value {
    match req.kind.as_str() {
        "must_view" => Value::String("must view the page".into()),
        "must_mark_done" => Value::String("must mark as done".into()),
        "must_contribute" => Value::String("must contribute to the page".into()),
        "must_submit" => Value::String("must submit the assignment".into()),
        "min_score" => {
            let s = req.min_score.map(format_ruby_float).unwrap_or_default();
            Value::String(format!("must score at least a {s}"))
        }
        "min_percentage" => {
            let s = req.min_score.map(format_ruby_float).unwrap_or_default();
            Value::String(format!("must score at least a {s}%"))
        }
        _ => Value::Null,
    }
}

fn format_ruby_float(f: f64) -> String {
    if f.fract() == 0.0 {
        format!("{f:.1}")
    } else {
        format!("{f}")
    }
}

fn parse_asset_string(code: &str) -> Result<(&'static str, i64), Fallback> {
    let Some(idx) = code.rfind('_') else {
        return Err(Fallback("invalid asset_string"));
    };
    let (prefix, id_str) = (&code[..idx], &code[idx + 1..]);
    let id: i64 = id_str.parse().unwrap_or(0);
    let typ = match prefix {
        "content_tag" => "ContentTag",
        "assignment" => "Assignment",
        "attachment" => "Attachment",
        "wiki_page" => "WikiPage",
        "discussion_topic" => "DiscussionTopic",
        "quizzes:quiz" | "quiz" => "Quizzes::Quiz",
        _ => return Err(Fallback("unknown asset_string type")),
    };
    Ok((typ, id))
}

fn expects_submission(submission_types: Option<&str>) -> bool {
    let Some(st) = submission_types else {
        return false;
    };
    let types: Vec<&str> = st.split(',').filter(|s| !s.is_empty()).collect();
    if types.is_empty() {
        return false;
    }
    !types
        .iter()
        .all(|t| matches!(*t, "none" | "not_graded" | "on_paper" | "wiki_page"))
}

fn float_or_null(v: Option<f64>) -> Value {
    match v {
        Some(f) => serde_json::Number::from_f64(f)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        None => Value::Null,
    }
}
