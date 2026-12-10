//! `ContextModulesApiController#create` (with complex params) and `#update`:
//! - `POST /api/v1/courses/:course_id/modules`
//! - `PUT  /api/v1/courses/:course_id/modules/:id`

use std::collections::HashMap;

use canvas_db::modules_html_rows as mhdb;
use canvas_db::modules_rows::{self as mdb, ContentTagRow, CourseRow, Prerequisite, uniq_i64};
use canvas_db::pages_store::{self as pdb, UpdateWikiPage, WikiPageRow};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use chrono::NaiveDateTime;
use serde_json::{Value, json};

use super::api_modules::render_single_module_json;
use super::update_item::encode_wiki_version_yaml;
use super::{
    ModPerm, Outcome, bad_request_msg, check_english, course_has_course_paces_setting, find_course,
    is_horizon_course, parse_id, require_user, unauthorized,
};
use crate::api::params::Param;
use crate::api::{ApiError, Call, Fallback};

fn ruby_to_i(s: &str) -> i64 {
    let t = s.trim_start();
    let (sign, rest) = match t.strip_prefix('-') {
        Some(r) => (-1, r),
        None => (1, t.strip_prefix('+').unwrap_or(t)),
    };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<i64>().map(|n| n * sign).unwrap_or(0)
}

fn value_to_bool(v: &Param) -> bool {
    match v {
        Param::Bool(b) => *b,
        Param::Null => false,
        Param::Str(s) | Param::Num(s) => matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "yes" | "y" | "true" | "t" | "on" | "1"
        ),
        _ => false,
    }
}

/// `unlock_at=` with a param: the attribute cast in `Time.zone`.
async fn parse_unlock_at(call: &Call, v: &Param) -> Result<Option<NaiveDateTime>, Fallback> {
    match v {
        Param::Null | Param::Num(_) | Param::Bool(_) | Param::List(_) | Param::Hash(_) => Ok(None),
        Param::Str(t) => {
            let zone = crate::time_parse::request_zone(&call.ctx).await?;
            Ok(crate::time_parse::ar_cast(&zone, t, call.ctx.clock.now_naive()))
        }
    }
}

/// `@module.requirement_count = params[:module][:requirement_count]`: the
/// integer cast, whose overflow raises on the module's first save, before
/// any write.
fn parse_req_count(v: &Param) -> Result<Option<i32>, Fallback> {
    crate::api::raised::ar_integer(v)
        .map(crate::api::raised::int4)
        .transpose()
        .map_err(crate::api::raised::before_write)
}

fn parse_prereq_ids(v: &Param) -> Result<Vec<i64>, Fallback> {
    match v {
        Param::Null => Ok(vec![]),
        Param::Str(s) if s.trim().is_empty() => Ok(vec![]),
        Param::List(list) => {
            let mut out = Vec::with_capacity(list.len());
            for item in list {
                let id = match item {
                    Param::Null | Param::Bool(_) => 0,
                    Param::Str(s) | Param::Num(s) => ruby_to_i(s),
                    other => {
                        let n = crate::api::raised::param_to_i(other)
                            .map_err(crate::api::raised::before_write)?;
                        i64::try_from(n).unwrap_or(0)
                    }
                };
                if id > 0 {
                    out.push(id);
                }
            }
            Ok(out)
        }
        other => Err(Fallback::raised(
            "NoMethodError",
            format!("undefined method 'map' for {}", crate::api::raised::receiver(other)),
        )),
    }
}

pub(super) async fn create_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    if let Some(res) = require_user(&call)? {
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
    let can_create = perm
        .ask(|p| {
            me.is_some()
                && p.grants(
                    &p.facts.courses[&CourseId(course.id)],
                    me.map(UserId),
                    "manage_course_content_add",
                )
        })
        .await?;
    if !can_create {
        return Ok(unauthorized(&call));
    }

    let m = match call.params.value("module") {
        None | Some(Param::Null | Param::Bool(false)) => {
            return Ok(bad_request_msg(&call, "missing module parameter"));
        }
        Some(Param::Hash(m)) => m,
        // `params[:module][:name]`
        Some(Param::Str(_) | Param::List(_)) => {
            return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".to_string()));
        }
        Some(v @ Param::Num(_)) if matches!(crate::api::raised::receiver(v), "an instance of Integer") => {
            return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".to_string()));
        }
        Some(v) => {
            return Err(Fallback::raised(
                "NoMethodError",
                format!("undefined method '[]' for {}", crate::api::raised::receiver(v)),
            ));
        }
    };
    let non_empty_complex_name = matches!(m.get("name"), Some(Param::List(l)) if !l.is_empty())
        || matches!(m.get("name"), Some(Param::Hash(h)) if !h.is_empty());
    let name: Option<String> = if non_empty_complex_name {
        // present, so past the name check, then dropped by `permit` -> saves NULL
        None
    } else {
        let s = match m.get("name") {
            Some(Param::Str(s) | Param::Num(s)) => s.clone(),
            Some(Param::Bool(true)) => "t".into(),
            _ => String::new(),
        };
        if s.trim().is_empty() {
            return Ok(bad_request_msg(&call, "missing module name"));
        }
        Some(s)
    };

    let unlock_at = match m.get("unlock_at") {
        None | Some(Param::List(_) | Param::Hash(_)) => None,
        Some(v) => parse_unlock_at(&call, v).await?,
    };
    // `permit` drops a list or hash
    let req_seq = match m.get("require_sequential_progress") {
        None | Some(Param::List(_) | Param::Hash(_)) => None,
        Some(v) => v.ar_bool(),
    };
    let pub_final = m
        .get("publish_final_grade")
        .filter(|v| !matches!(v, Param::List(_) | Param::Hash(_)))
        .is_some_and(value_to_bool);
    let comp_events = pub_final.then_some("publish_final_grade");

    let is_horizon = is_horizon_course(&perm, &course).await?;
    let req_count = if is_horizon {
        match m.get("requirement_count") {
            None | Some(Param::Null) | Some(Param::Bool(false)) => None,
            Some(v) => parse_req_count(v)?,
        }
    } else {
        None
    };

    // `set_position`: `insert_at(params[:module][:position].to_i)` after the
    // module's save, so its `to_i` and its `RangeError` raise after a write
    let explicit_pos = match m.get("position") {
        None | Some(Param::Null) | Some(Param::Bool(false)) => None,
        Some(v) => Some(crate::api::raised::param_to_i(v).and_then(crate::api::raised::int4)),
    };

    let prereq_ids = match m.get("prerequisite_module_ids") {
        None | Some(Param::Null) | Some(Param::Bool(false)) => vec![],
        Some(v) => parse_prereq_ids(v)?,
    };
    let existing_mods = mdb::not_deleted_module_names_positions(pool, course.id).await?;
    let names: HashMap<i64, Option<String>> = existing_mods
        .iter()
        .map(|(id, n, _)| (*id, n.clone()))
        .collect();
    let max_pos = existing_mods
        .iter()
        .filter_map(|(_, _, p)| *p)
        .max()
        .unwrap_or(0);
    let my_init_pos = max_pos + 1;
    let mut prereqs = Vec::new();
    for pid in prereq_ids {
        let Some(opt_name) = names.get(&pid) else {
            continue;
        };
        prereqs.push(Prerequisite {
            id: pid,
            kind: "context_module".into(),
            name: opt_name.clone(),
        });
    }

    let now = call.ctx.clock.now_naive();
    let prereqs_yaml = mdb::dump_prerequisites(&prereqs);
    let empty_reqs = mdb::dump_completion_requirements(&[]);
    let created = mdb::insert_context_module(
        pool,
        course.id,
        course.root_account_id,
        name.as_deref(),
        my_init_pos,
        unlock_at,
        req_seq,
        Some(&prereqs_yaml),
        Some(&empty_reqs),
        comp_events,
        req_count,
        now,
    )
    .await?;

    match explicit_pos {
        Some(Ok(pos)) => {
            move_module_position(pool, course.id, created.id, Some(my_init_pos), pos, now)
                .await
                .map_err(crate::api::Fallback::after_write)?;
        }
        // the save's `touch_context` ran; `insert_at` rolls back its own writes
        Some(Err(e)) => {
            mdb::touch_course(pool, course.id, now).await.map_err(Fallback::after_write)?;
            return Err(Fallback::after_write(e));
        }
        None => mdb::touch_course(pool, course.id, now).await?,
    }

    render_single_module_json(&call, &course, created.id, me, now)
        .await
        .map_err(crate::api::Fallback::after_write)
}

pub(super) enum TagPublishOp {
    TagOnly {
        tag_id: i64,
        state: &'static str,
    },
    Assignment {
        tag_id: i64,
        tag_state: &'static str,
        asg_id: i64,
        asg_state: &'static str,
    },
    WikiPage {
        tag_id: i64,
        tag_state: &'static str,
        page: WikiPageRow,
    },
    WarnOnly {
        tag_id: i64,
        title: String,
        reason: &'static str,
    },
    UnpublishBlocked,
}

pub(super) async fn update_action(
    call: Call,
    raw_course: String,
    raw_module: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;
    let module_id = parse_id(&raw_module, "non-numeric module id")?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mods = mdb::context_modules_by_ids(pool, &[module_id]).await?;
    let Some(cm) = mods
        .into_iter()
        .find(|m| m.context_id == course.id && m.context_type == "Course" && !m.deleted())
    else {
        return Ok(call.error(ApiError::NotFound));
    };

    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[cm.id], &[]).await?;
    let can_update = perm
        .ask(|p| p.grants(p.context_module(cm.id), me.map(UserId), "update"))
        .await?;
    if !can_update {
        return Ok(unauthorized(&call));
    }
    let me_id = me.expect("require_user returned without a login");

    if matches!(call.params.value("module"), None | Some(Param::Null | Param::Bool(false))) {
        return Ok(bad_request_msg(&call, "missing module parameter"));
    }
    // `params.require(:module).permit(...)`
    let m = match call.params.require("module") {
        Ok(Param::Hash(m)) => m,
        Ok(other) => {
            return Err(Fallback::raised(
                "NoMethodError",
                format!("undefined method 'permit' for {}", crate::api::raised::receiver(other)),
            ));
        }
        Err(e) => return Ok(call.error(e)),
    };

    let name = match m.get("name") {
        None | Some(Param::List(_) | Param::Hash(_)) => cm.name.clone(),
        Some(Param::Null) => None,
        Some(Param::Str(s) | Param::Num(s)) => Some(s.clone()),
        Some(Param::Bool(b)) => Some(if *b { "t" } else { "f" }.into()),
    };
    let unlock_at = match m.get("unlock_at") {
        None | Some(Param::List(_) | Param::Hash(_)) => cm.unlock_at,
        Some(v) => parse_unlock_at(&call, v).await?,
    };
    // `permit` drops a list or hash
    let require_seq = match m.get("require_sequential_progress") {
        None | Some(Param::List(_) | Param::Hash(_)) => cm.require_sequential_progress,
        Some(v) => v.ar_bool(),
    };
    let completion_events = match m.get("publish_final_grade") {
        None | Some(Param::List(_) | Param::Hash(_)) => cm.completion_events.clone(),
        Some(v) => {
            if value_to_bool(v) {
                Some("publish_final_grade".to_string())
            } else {
                None
            }
        }
    };

    let is_horizon = is_horizon_course(&perm, &course).await?;
    let requirement_count = if is_horizon {
        match m.get("requirement_count") {
            None | Some(Param::Null) | Some(Param::Bool(false)) => cm.requirement_count,
            Some(v) => parse_req_count(v)?,
        }
    } else {
        cm.requirement_count
    };

    // `set_position`: `insert_at(params[:module][:position].to_i)` after the
    // module's save, so its `to_i` and its `RangeError` raise after a write
    let explicit_pos = match m.get("position") {
        None | Some(Param::Null) | Some(Param::Bool(false)) => None,
        Some(v) => Some(crate::api::raised::param_to_i(v).and_then(crate::api::raised::int4)),
    };

    // Prerequisites
    let old_prereqs = mdb::parse_prerequisites(cm.prerequisites.as_deref()).map_err(crate::api::raised::stored_yaml)?;
    let existing_mods = mdb::not_deleted_module_names_positions(pool, course.id).await?;
    let names: HashMap<i64, Option<String>> = existing_mods
        .iter()
        .map(|(id, n, _)| (*id, n.clone()))
        .collect();
    let positions: HashMap<i64, i32> = existing_mods
        .iter()
        .map(|(id, _, p)| (*id, p.unwrap_or(0)))
        .collect();
    let set_prereqs = match m.get("prerequisite_module_ids") {
        None | Some(Param::Null) | Some(Param::Bool(false)) => old_prereqs.clone(),
        Some(v) => {
            let ids = parse_prereq_ids(v)?;
            let mut out = Vec::new();
            for pid in ids {
                let Some(opt_n) = names.get(&pid) else {
                    continue;
                };
                out.push(Prerequisite {
                    id: pid,
                    kind: "context_module".into(),
                    name: opt_n.clone(),
                });
            }
            out
        }
    };
    let my_pos = cm.position.unwrap_or(0);
    let new_prereqs: Vec<Prerequisite> = set_prereqs
        .into_iter()
        .filter(|pre| {
            pre.kind == "context_module" && positions.get(&pre.id).copied().unwrap_or(0) < my_pos
        })
        .collect();

    // Publish / unpublish planning (BEFORE any DB write)
    let has_published_param = m.contains_key("published");
    let want_pub = m.get("published").is_some_and(value_to_bool);
    let skip_tags = m.get("skip_content_tags").is_some_and(value_to_bool);
    let new_wf_state = if has_published_param {
        if want_pub {
            "active".to_string()
        } else {
            "unpublished".to_string()
        }
    } else {
        cm.workflow_state.clone()
    };

    let mut tag_ops: Vec<TagPublishOp> = Vec::new();
    let mut publish_warning = false;
    let mut publish_warning_items: Vec<Value> = Vec::new();
    let mut unpublish_warning = false;

    if has_published_param {
        let tags = mdb::module_non_deleted_tags(pool, cm.id).await?;
        // Active DiscussionTopic tags trigger stream item callbacks on module state change.
        if new_wf_state != cm.workflow_state
            && tags
                .iter()
                .any(|t| t.content_type_str() == "DiscussionTopic" && t.active())
        {
            return Err(Fallback("context_modules_api update discussion stream items"));
        }
        if !skip_tags {
            let planned = plan_module_tags_publish(pool, &perm, &course, &tags, want_pub).await?;
            tag_ops = planned;
            if want_pub {
                for op in &tag_ops {
                    if let TagPublishOp::WarnOnly { tag_id, title, reason } = op {
                        publish_warning = true;
                        publish_warning_items.push(json!({
                            "id": tag_id,
                            "title": title,
                            "reason": reason,
                        }));
                    }
                }
            } else if tag_ops
                .iter()
                .any(|op| matches!(op, TagPublishOp::UnpublishBlocked))
            {
                unpublish_warning = true;
            }
        }
    }

    let now = call.ctx.clock.now_naive();
    let cm_mid = canvas_db::master_courses::content_migration_id(pool, "ContextModule", cm.id).await?;
    let mut mc_changed: Vec<&'static str> = Vec::new();
    if new_wf_state != cm.workflow_state {
        mc_changed.push("workflow_state");
    }
    if new_prereqs != old_prereqs {
        mc_changed.push("prerequisites");
    }
    if requirement_count != cm.requirement_count {
        mc_changed.push("requirement_count");
    }
    if require_seq != cm.require_sequential_progress {
        mc_changed.push("require_sequential_progress");
    }
    if let Some(msg) = crate::master_courses::check_child_write_restrictions(
        pool,
        cm_mid.as_deref(),
        canvas_db::master_courses::RestrictedModel::ContextModule,
        &mc_changed,
    )
    .await?
    {
        return Ok(call.enc.render(
            axum::http::StatusCode::BAD_REQUEST,
            crate::master_courses::locked_error_active_model_json(&msg),
        ));
    }

    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;

    // 1. Apply module workflow_state + tag/asset publish/unpublish (Rails runs this before @module.update)
    let wf_changed = new_wf_state != cm.workflow_state;
    if wf_changed {
        mdb::update_module_workflow_state(&mut tx, cm.id, &new_wf_state, now).await?;
    }
    let saved_tags = apply_tag_publish_ops(&mut *tx, &course, Some(me_id), tag_ops, now).await?;

    // 2. Apply module attribute updates
    let attrs_changed = name != cm.name
        || unlock_at != cm.unlock_at
        || require_seq != cm.require_sequential_progress
        || completion_events != cm.completion_events
        || requirement_count != cm.requirement_count
        || new_prereqs != old_prereqs;
    if attrs_changed {
        let reqs_raw = cm
            .completion_requirements
            .as_deref()
            .unwrap_or("--- []\n");
        mdb::update_context_module_settings_conn(
            &mut tx,
            cm.id,
            name.as_deref(),
            unlock_at,
            require_seq,
            &mdb::dump_prerequisites(&new_prereqs),
            Some(reqs_raw),
            completion_events.as_deref(),
            requirement_count,
            now,
        )
        .await?;
    }
    mdb::touch_course_conn(&mut tx, course.id, now).await?;
    tx.commit().await?;
    if !saved_tags.is_empty() {
        super::course_paces::after_tag_saves(pool, &course, &saved_tags, now).await?;
    }

    crate::master_courses::mark_downstream_if_child(
        pool,
        "ContextModule",
        cm.id,
        cm_mid.as_deref(),
        canvas_db::master_courses::RestrictedModel::ContextModule,
        &mc_changed,
        false,
        now,
    )
    .await?;

    // 3. Position change (`set_position`)
    if let Some(Ok(pos)) = explicit_pos {
        move_module_position(pool, course.id, cm.id, cm.position, pos, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
    }

    // 4. Invalidate & re-evaluate progressions
    if mdb::invalidate_module_progressions(pool, cm.id).await? > 0 {
        if let Some(saved) = mdb::context_modules_by_ids(pool, &[cm.id])
            .await?
            .into_iter()
            .next()
        {
            for prog in mdb::stale_module_progressions(pool, cm.id).await? {
                let uid = prog.user_id.ok_or(crate::api::Fallback::AFTER_WRITE)?;
                if mdb::concluded_enrollment_user(pool, course.id, uid).await? {
                    if prog.current != Some(true) {
                        mdb::mark_progression_current(pool, prog.id).await?;
                    }
                    continue;
                }
                super::progression::evaluate_existing(pool, &mut perm, &course, &saved, prog, now)
                    .await.map_err(Fallback::after_write)?;
            }
        }
    }

    // `set_position` raised after the update's commit (whose progressions
    // were invalidated above)
    if let Some(Err(e)) = explicit_pos {
        return Err(Fallback::after_write(e));
    }

    // 5. `relock_warning` calculation
    let mut relock_warning = false;
    if course.workflow_state == "available" && new_wf_state == "active" {
        if wf_changed && cm.workflow_state == "unpublished" {
            let old_reqs = mdb::parse_completion_requirements(cm.completion_requirements.as_deref())
                .unwrap_or_default();
            if !old_prereqs.is_empty() || !old_reqs.is_empty() || cm.unlock_at.is_some() {
                relock_warning = true;
            } else {
                let active_mods = mdb::course_modules(pool, course.id, false).await?;
                for other in &active_mods {
                    if let Ok(ps) = mdb::parse_prerequisites(other.prerequisites.as_deref()) {
                        if ps.iter().any(|p| p.kind == "context_module" && p.id == cm.id) {
                            relock_warning = true;
                            break;
                        }
                    }
                }
            }
        }
        if (unlock_at.is_some() && cm.unlock_at.is_none())
            || new_prereqs.iter().any(|r| !old_prereqs.contains(r))
        {
            relock_warning = true;
        }
    }

    // 6. Render response + warning fields
    let res = render_single_module_json(&call, &course, cm.id, me, now)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    let (parts, body) = res.into_parts();
    let bytes = axum::body::to_bytes(body, 4 * 1024 * 1024)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    let mut val: Value =
        serde_json::from_slice(&bytes).map_err(crate::api::Fallback::after_write)?;
    if let Some(obj) = val.as_object_mut() {
        if relock_warning {
            obj.insert("relock_warning".into(), Value::Bool(true));
        }
        obj.insert("publish_warning".into(), Value::Bool(publish_warning));
        if !publish_warning_items.is_empty() {
            obj.insert(
                "publish_warning_items".into(),
                Value::Array(publish_warning_items),
            );
        }
        obj.insert("unpublish_warning".into(), Value::Bool(unpublish_warning));
    }
    let _ = parts;
    Ok(call.json(val))
}

pub(super) async fn apply_tag_publish_ops(
    tx: &mut canvas_db::PgConnection,
    course: &CourseRow,
    me_id: Option<i64>,
    tag_ops: Vec<TagPublishOp>,
    now: NaiveDateTime,
) -> Result<Vec<super::course_paces::SavedTag>, Fallback> {
    let mut extra_touched_mods: Vec<i64> = Vec::new();
    let mut saved_tags: Vec<super::course_paces::SavedTag> = Vec::new();
    for op in tag_ops {
        match op {
            TagPublishOp::TagOnly { tag_id, state } => {
                mdb::update_tag_workflow_state(tx, tag_id, state, now).await?;
                saved_tags.push(super::course_paces::SavedTag {
                    id: tag_id,
                    deleted: false,
                    position_changed: false,
                });
            }
            TagPublishOp::Assignment {
                tag_id,
                tag_state,
                asg_id,
                asg_state,
            } => {
                mdb::update_tag_workflow_state(tx, tag_id, tag_state, now).await?;
                mdb::update_assignment_workflow_state_conn(tx, asg_id, asg_state, now).await?;
                let touched = mdb::sync_content_tags_workflow_state_conn(
                    tx,
                    "Assignment",
                    asg_id,
                    tag_id,
                    tag_state,
                    now,
                )
                .await?;
                extra_touched_mods.extend(touched);
                saved_tags.push(super::course_paces::SavedTag {
                    id: tag_id,
                    deleted: false,
                    position_changed: false,
                });
            }
            TagPublishOp::WikiPage {
                tag_id,
                tag_state,
                page,
            } => {
                mdb::update_tag_workflow_state(tx, tag_id, tag_state, now).await?;
                if page.workflow_state != tag_state {
                    let saved = pdb::update_wiki_page(
                        tx,
                        &UpdateWikiPage {
                            id: page.id,
                            title: page.title.as_deref().unwrap_or(""),
                            url: page.url.as_deref().unwrap_or(""),
                            body: page.body.as_deref(),
                            workflow_state: tag_state,
                            user_id: me_id.or(page.user_id),
                            editing_roles: page.editing_roles.as_deref(),
                            revised_at: Some(now),
                            todo_date: page.todo_date,
                            publish_at: page.publish_at,
                            now,
                        },
                    )
                    .await?;
                    let yaml = encode_wiki_version_yaml(&saved);
                    pdb::insert_version(tx, saved.id, &yaml, now).await?;
                    pdb::touch_wiki_and_context(tx, saved.wiki_id, "Course", course.id, now)
                        .await?;
                    let touched = mdb::sync_content_tags_workflow_state_conn(
                        tx,
                        "WikiPage",
                        page.id,
                        tag_id,
                        tag_state,
                        now,
                    )
                    .await?;
                    extra_touched_mods.extend(touched);
                }
                saved_tags.push(super::course_paces::SavedTag {
                    id: tag_id,
                    deleted: false,
                    position_changed: false,
                });
            }
            TagPublishOp::WarnOnly { .. } | TagPublishOp::UnpublishBlocked => {}
        }
    }
    if !extra_touched_mods.is_empty() {
        mdb::touch_context_modules_conn(tx, &uniq_i64(extra_touched_mods), now).await?;
    }
    Ok(saved_tags)
}

pub(super) async fn plan_module_tags_publish(
    pool: &canvas_db::PgPool,
    perm: &ModPerm<'_>,
    course: &CourseRow,
    tags: &[ContentTagRow],
    want_pub: bool,
) -> Result<Vec<TagPublishOp>, Fallback> {
    let sched_pub = perm
        .account_feature_enabled(course.root_account_id, "scheduled_page_publication")
        .await?;
    let mut ops = Vec::with_capacity(tags.len());
    let asg_ids = uniq_i64(
        tags.iter()
            .filter(|t| t.content_type_str() == "Assignment")
            .filter_map(|t| t.content_id),
    );
    let asgs = mdb::assignments_basic_meta(pool, &asg_ids).await?;
    let asg_subs = if !want_pub && !asg_ids.is_empty() {
        mdb::assignment_ids_with_submissions(pool, &asg_ids).await?
    } else {
        Default::default()
    };
    let att_ids = uniq_i64(
        tags.iter()
            .filter(|t| t.content_type_str() == "Attachment")
            .filter_map(|t| t.content_id),
    );
    let atts = mdb::attachments_meta(pool, &att_ids).await?;
    let folder_ids = uniq_i64(atts.values().filter_map(|a| a.folder_id));
    let folders: HashMap<i64, mhdb::FolderStateRow> = if folder_ids.is_empty() {
        HashMap::new()
    } else {
        mhdb::folders_by_ids(pool, &folder_ids)
            .await?
            .into_iter()
            .map(|f| (f.id, f))
            .collect()
    };
    let front_page = if !want_pub {
        if let Some(wid) = course.wiki_id {
            mdb::wiki_front_page_url(pool, wid).await?
        } else {
            None
        }
    } else {
        None
    };

    for tag in tags {
        let ct = tag.content_type_str();
        let target_state = if want_pub { "active" } else { "unpublished" };
        match ct {
            "ContextModuleSubHeader" | "ExternalUrl" | "ContextExternalTool" => {
                if tag.workflow_state != target_state {
                    ops.push(TagPublishOp::TagOnly {
                        tag_id: tag.id,
                        state: target_state,
                    });
                }
            }
            "Assignment" => {
                let Some(aid) = tag.content_id else {
                    continue;
                };
                let Some(a) = asgs.get(&aid) else {
                    continue;
                };
                if a.has_sub_assignments
                    || a.submission_types.as_deref().is_some_and(|s| {
                        s.contains("online_quiz")
                            || s.contains("discussion_topic")
                            || s.contains("wiki_page")
                    })
                {
                    return Err(Fallback("context_modules_api publish complex assignment"));
                }
                if want_pub {
                    if !matches!(a.workflow_state.as_str(), "unpublished" | "published") {
                        ops.push(TagPublishOp::WarnOnly {
                            tag_id: tag.id,
                            title: tag.title.clone().unwrap_or_default(),
                            reason: "unpublishable",
                        });
                    } else if tag.unpublished() || a.workflow_state != "published" {
                        ops.push(TagPublishOp::Assignment {
                            tag_id: tag.id,
                            tag_state: "active",
                            asg_id: aid,
                            asg_state: "published",
                        });
                    }
                } else if asg_subs.contains(&aid) {
                    if tag.active() {
                        ops.push(TagPublishOp::UnpublishBlocked);
                    }
                } else if tag.active() || a.workflow_state == "published" {
                    ops.push(TagPublishOp::Assignment {
                        tag_id: tag.id,
                        tag_state: "unpublished",
                        asg_id: aid,
                        asg_state: "unpublished",
                    });
                }
            }
            "WikiPage" => {
                let Some(wid) = course.wiki_id else {
                    continue;
                };
                let Some(pid) = tag.content_id else {
                    continue;
                };
                let Some(page) = pdb::find_page_by_id(pool, wid, pid, true).await? else {
                    continue;
                };
                if page.assignment_id.is_some() {
                    return Err(Fallback("context_modules_api publish graded wiki_page"));
                }
                if want_pub {
                    if sched_pub && page.publish_at.is_some() {
                        return Err(Fallback("context_modules_api publish scheduled wiki_page"));
                    }
                    if tag.unpublished() || page.workflow_state != "active" {
                        ops.push(TagPublishOp::WikiPage {
                            tag_id: tag.id,
                            tag_state: "active",
                            page,
                        });
                    }
                } else if front_page.is_some() && front_page == page.url {
                    if tag.active() {
                        ops.push(TagPublishOp::UnpublishBlocked);
                    }
                } else if tag.active() || page.workflow_state == "active" {
                    ops.push(TagPublishOp::WikiPage {
                        tag_id: tag.id,
                        tag_state: "unpublished",
                        page,
                    });
                }
            }
            "Attachment" if want_pub => {
                let Some(att_id) = tag.content_id else {
                    continue;
                };
                let Some(att) = atts.get(&att_id) else {
                    continue;
                };
                let folder_hidden = att
                    .folder_id
                    .and_then(|fid| folders.get(&fid))
                    .is_some_and(|f| f.hidden == Some(true));
                if folder_hidden {
                    ops.push(TagPublishOp::WarnOnly {
                        tag_id: tag.id,
                        title: tag.title.clone().unwrap_or_default(),
                        reason: "file_in_hidden_folder",
                    });
                } else {
                    return Err(Fallback("context_modules_api publish attachment"));
                }
            }
            _ => {
                return Err(Fallback("context_modules_api publish/unpublish other asset"));
            }
        }
    }
    Ok(ops)
}

pub(super) async fn move_module_position(
    pool: &canvas_db::PgPool,
    course_id: i64,
    module_id: i64,
    cur_pos: Option<i32>,
    target_pos: i32,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    mdb::module_insert_at(&mut tx, course_id, module_id, cur_pos, target_pos, now).await?;
    // Re-validate prerequisites of all non-deleted modules after reorder (`validate_prerequisites`)
    let mods = mdb::course_modules_not_deleted_conn(&mut tx, course_id).await?;
    let positions: HashMap<i64, i32> = mods
        .iter()
        .map(|m| (m.id, m.position.unwrap_or(0)))
        .collect();
    for m in &mods {
        let my_p = m.position.unwrap_or(0);
        let prereqs = mdb::parse_prerequisites(m.prerequisites.as_deref()).map_err(crate::api::raised::stored_yaml)?;
        let filtered: Vec<Prerequisite> = prereqs
            .iter()
            .filter(|p| {
                p.kind == "context_module" && positions.get(&p.id).copied().unwrap_or(0) < my_p
            })
            .cloned()
            .collect();
        if filtered != prereqs {
            let dumped = mdb::dump_prerequisites(&filtered);
            mdb::update_module_prerequisites_yaml(&mut tx, m.id, &dumped, now).await?;
        }
    }
    mdb::touch_course_conn(&mut tx, course_id, now).await?;
    tx.commit().await?;
    Ok(())
}
