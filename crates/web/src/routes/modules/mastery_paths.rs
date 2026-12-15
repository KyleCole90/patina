//! `include[]=mastery_paths` on module items: `ConditionalRelease::Service.rules_data`
//! for the student and `CyoeHelper#conditional_release_json` per item.

use std::collections::{HashMap, HashSet};

use canvas_db::modules_rows as mdb;
use canvas_policy::Policy;
use canvas_policy::coursework_facts::load as load_coursework;
use canvas_policy::enrollment_facts::load_groups;
use canvas_policy::ids::AccountId;
use canvas_serializers::View;
use canvas_serializers::assignment::{AssignmentArgs, AssignmentNeed, AssignmentRows, AssignmentView};
use serde_json::{Map, Value, json};

use super::overrides_and_rules::{cr_matching_range_ids, cr_percent_from_points};
use super::{encryption_key, jwt_encryption_key};
use crate::api::{Call, Fallback};
use crate::policy_flags::PolicyFlags;

/// One rule of `rules_data`: what `conditional_release_assignment_set` slices out.
struct RuleData {
    trigger_assignment_id: Option<i64>,
    locked: bool,
    selected_set_id: Option<i64>,
    /// `(set_id, set json without associations, [(association json, assignment_id)])`.
    sets: Vec<(i64, Map<String, Value>, Vec<(Map<String, Value>, Option<i64>)>)>,
}

impl RuleData {
    fn awaiting_choice(&self) -> bool {
        self.selected_set_id.is_none() && !self.sets.is_empty()
    }

    async fn still_processing(&self, pool: &canvas_db::PgPool, user: i64) -> Result<Option<bool>, Fallback> {
        if !self.awaiting_choice() && self.sets.len() == 1 {
            return Ok(Some(
                !mdb::cr_assignment_set_action_exists(pool, self.sets[0].0, user).await?,
            ));
        }
        Ok(None)
    }
}

#[derive(Clone, Copy)]
pub(super) enum Placeholder {
    Locked,
    Choice(usize),
    Processing,
}

/// `CyoeHelper#show_cyoe_placeholder`, keyed by trigger assignment.
/// The link has a lock description for all viewers, the extra row is student-only.
pub(super) async fn placeholders(
    pool: &canvas_db::PgPool,
    course_id: i64,
    user: i64,
    is_student: bool,
) -> Result<HashMap<i64, Placeholder>, Fallback> {
    let mut out = HashMap::new();
    for rule in rules_data(pool, course_id, user).await? {
        let Some(id) = rule.trigger_assignment_id else { continue };
        let state = if rule.locked {
            Placeholder::Locked
        } else if is_student && rule.awaiting_choice() {
            Placeholder::Choice(rule.sets.len())
        } else if is_student && rule.still_processing(pool, user).await? == Some(true) {
            Placeholder::Processing
        } else {
            continue;
        };
        out.entry(id).or_insert(state);
    }
    Ok(out)
}

fn t(v: chrono::NaiveDateTime) -> Value {
    canvas_serializers::time(Some(v))
}

/// `mastery_paths` for each `(tag_id, assignment_id)`; items whose assignment triggers no
/// rule get `null`. `student` is `@student`; `viewer` is `@student || @current_user`.
pub(crate) async fn mastery_paths_for_items(
    call: &Call,
    course_id: i64,
    student: i64,
    viewer: i64,
    items: &[(i64, Option<i64>)],
) -> Result<HashMap<i64, Value>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let data = rules_data(pool, course_id, student).await?;
    if data.is_empty() {
        return Ok(items.iter().map(|(tid, _)| (*tid, Value::Null)).collect());
    }

    // Which rules the items use, and the assignments their associations reference.
    let mut picked: HashMap<i64, &RuleData> = HashMap::new();
    for (tid, aid) in items {
        if let Some(aid) = aid {
            if let Some(rd) = data.iter().find(|d| d.trigger_assignment_id == Some(*aid)) {
                picked.insert(*tid, rd);
            }
        }
    }
    let mut model_ids: Vec<i64> = picked
        .values()
        .flat_map(|rd| rd.sets.iter().flat_map(|(_, _, l)| l.iter().filter_map(|(_, a)| *a)))
        .collect();
    model_ids.sort_unstable();
    model_ids.dedup();
    let models = assignment_jsons(call, course_id, viewer, &model_ids).await?;

    let mut out = HashMap::new();
    for (tid, _) in items {
        let v = match picked.get(tid) {
            None => Value::Null,
            Some(rd) => {
                let sets: Vec<Value> = rd
                    .sets
                    .iter()
                    .map(|(_, sm, list)| {
                        let mut sm = sm.clone();
                        let assoc: Vec<Value> = list
                            .iter()
                            .map(|(am, aid)| {
                                let mut am = am.clone();
                                let model = aid.and_then(|a| models.get(&a).cloned()).unwrap_or(Value::Null);
                                am.insert("model".into(), model);
                                Value::Object(am)
                            })
                            .collect();
                        sm.insert("assignment_set_associations".into(), Value::Array(assoc));
                        Value::Object(sm)
                    })
                    .collect();
                json!({
                    "locked": rd.locked,
                    "assignment_sets": sets,
                    "selected_set_id": rd.selected_set_id,
                })
            }
        };
        out.insert(*tid, v);
    }
    Ok(out)
}

/// `ConditionalRelease::Service.rules_data(course, student)`, minus the assignment
/// models; empty when every rule is functionally empty.
async fn rules_data(pool: &canvas_db::PgPool, course_id: i64, student: i64) -> Result<Vec<RuleData>, Fallback> {
    let rules = mdb::conditional_release_rules_for_course(pool, course_id, None).await?;
    let rule_ids: Vec<i64> = rules.iter().map(|r| r.id).collect();
    let ranges = mdb::scoring_ranges_for_rules(pool, &rule_ids).await?;
    let range_ids: Vec<i64> = ranges.iter().map(|r| r.id).collect();
    let sets = mdb::assignment_sets_for_ranges(pool, &range_ids).await?;
    let set_ids: Vec<i64> = sets.iter().map(|s| s.id).collect();
    let assocs = mdb::assignment_set_assocs_for_sets(pool, &set_ids).await?;

    // Ignore functionally empty rules.
    let has_assoc = |set_id: i64| assocs.iter().any(|a| a.assignment_set_id == Some(set_id));
    let live: Vec<&mdb::ConditionalReleaseRuleRow> = rules
        .iter()
        .filter(|r| {
            !ranges
                .iter()
                .filter(|sr| sr.rule_id == r.id)
                .all(|sr| sets.iter().filter(|s| s.scoring_range_id == sr.id).all(|s| !has_assoc(s.id)))
        })
        .collect();
    if live.is_empty() {
        return Ok(Vec::new());
    }

    let trigger_ids: Vec<i64> = live.iter().filter_map(|r| r.trigger_assignment_id).collect();
    let triggers: HashMap<i64, Option<f64>> = mdb::cr_course_assignments(pool, course_id, &trigger_ids)
        .await?
        .into_iter()
        .map(|(id, pp, _)| (id, pp))
        .collect();
    let scores = mdb::cr_graded_posted_scores(pool, student, &triggers.keys().copied().collect::<Vec<_>>()).await?;
    let all_set_ids: Vec<i64> = live
        .iter()
        .flat_map(|r| ranges.iter().filter(move |sr| sr.rule_id == r.id))
        .flat_map(|sr| sets.iter().filter(move |s| s.scoring_range_id == sr.id).map(|s| s.id))
        .collect();
    let assigned: HashSet<i64> = mdb::cr_current_assignment_sets_for_students(pool, &[student], &all_set_ids)
        .await?
        .into_iter()
        .map(|(_, sid)| sid)
        .collect();

    let mut data = Vec::with_capacity(live.len());
    for r in &live {
        let mut chosen: Vec<&mdb::AssignmentSetRow> = vec![];
        let mut relative = None;
        let mut selected = None;
        if let Some(tid) = r.trigger_assignment_id
            && let Some(&pp) = triggers.get(&tid)
            && let Some(Some(score)) = scores.get(&tid)
        {
            let rule_ranges: Vec<mdb::ScoringRangeRow> =
                ranges.iter().filter(|sr| sr.rule_id == r.id).cloned().collect();
            let rel = cr_percent_from_points(Some(*score), pp).expect("Some points give Some");
            relative = Some(rel);
            for rid in cr_matching_range_ids(&rule_ranges, rel) {
                chosen.extend(sets.iter().filter(|s| s.scoring_range_id == rid));
            }
            selected = if chosen.len() == 1 {
                Some(chosen[0].id)
            } else {
                chosen.iter().map(|s| s.id).find(|id| assigned.contains(id))
            };
        }
        let sets_json = chosen
            .iter()
            .map(|s| {
                let mut sm = Map::new();
                sm.insert("id".into(), s.id.into());
                sm.insert("scoring_range_id".into(), s.scoring_range_id.into());
                // `as_json` writes columns in table order
                sm.insert("position".into(), s.position.map_or(Value::Null, Into::into));
                sm.insert("created_at".into(), t(s.created_at));
                sm.insert("updated_at".into(), t(s.updated_at));
                let list = assocs
                    .iter()
                    .filter(|a| a.assignment_set_id == Some(s.id))
                    .map(|a| {
                        let mut am = Map::new();
                        am.insert("id".into(), a.id.into());
                        am.insert("assignment_set_id".into(), a.assignment_set_id.map_or(Value::Null, Into::into));
                        am.insert("assignment_id".into(), a.assignment_id.map_or(Value::Null, Into::into));
                        am.insert("position".into(), a.position.map_or(Value::Null, Into::into));
                        am.insert("created_at".into(), t(a.created_at));
                        am.insert("updated_at".into(), t(a.updated_at));
                        (am, a.assignment_id)
                    })
                    .collect();
                (s.id, sm, list)
            })
            .collect();
        data.push(RuleData {
            trigger_assignment_id: r.trigger_assignment_id,
            locked: relative.is_none(),
            selected_set_id: selected,
            sets: sets_json,
        });
    }

    Ok(data)
}

/// `mastery_path` on `module_item_sequence` items: `conditional_release_rule_for_module_item`
/// with `rules_for(context, current_user)`, whose association models are the raw
/// `Assignment#as_json`, plus `build_path_data` and `check_if_processing` for students.
pub(crate) async fn sequence_mastery_paths(
    ctx: &crate::ctx::Ctx,
    origin: &str,
    course_id: i64,
    user: i64,
    is_student: bool,
    items: &[(i64, Option<i64>)],
) -> Result<HashMap<i64, Value>, Fallback> {
    let pool = ctx.app.db.default_pool();
    let data = rules_data(pool, course_id, user).await?;
    let mut out = HashMap::new();
    let mut tabs_disabled: Option<bool> = None;
    for (tid, aid) in items {
        let Some(rd) = aid.and_then(|aid| data.iter().find(|d| d.trigger_assignment_id == Some(aid))) else {
            out.insert(*tid, Value::Null);
            continue;
        };
        let mut sets = Vec::with_capacity(rd.sets.len());
        for (_, sm, list) in &rd.sets {
            let mut sm = sm.clone();
            let mut assoc = Vec::with_capacity(list.len());
            for (am, a) in list {
                let mut am = am.clone();
                // `course.assignments.where(id:)`: any state, nil when missing
                let model = match a {
                    Some(id) if !mdb::cr_course_assignments(pool, course_id, &[*id]).await?.is_empty() => {
                        let mut attrs = crate::routes::submissions::assignment_attributes_json(pool, *id).await?;
                        attrs.shift_remove("type");
                        attrs.shift_remove("group_category");
                        if let Some(gcid) = attrs.get("group_category_id").and_then(Value::as_i64)
                            && let Some((name, false)) =
                                canvas_db::assignments_store::group_category_name_deleted(pool, gcid).await?
                        {
                            attrs.insert("group_category".into(), name.map_or(Value::Null, Value::String));
                        }
                        apply_assignment_getters(pool, course_id, &mut attrs).await?;
                        json!({ "assignment": attrs })
                    }
                    _ => Value::Null,
                };
                am.insert("model".into(), model);
                assoc.push(Value::Object(am));
            }
            sm.insert("assignment_set_associations".into(), Value::Array(assoc));
            sets.push(Value::Object(sm));
        }
        let mut m = Map::new();
        m.insert("locked".into(), rd.locked.into());
        m.insert("assignment_sets".into(), Value::Array(sets));
        m.insert("selected_set_id".into(), rd.selected_set_id.map_or(Value::Null, Into::into));
        if is_student {
            let awaiting = rd.awaiting_choice();
            let disabled = match tabs_disabled {
                Some(d) => d,
                None => {
                    let d = !modules_tab_available(ctx, origin, course_id).await?;
                    tabs_disabled = Some(d);
                    d
                }
            };
            m.insert("is_student".into(), true.into());
            m.insert("awaiting_choice".into(), awaiting.into());
            m.insert("modules_url".into(), format!("/courses/{course_id}/modules").into());
            m.insert("choose_url".into(), format!("/courses/{course_id}/modules/items/{tid}/choose").into());
            m.insert("modules_tab_disabled".into(), disabled.into());
            if let Some(processing) = rd.still_processing(pool, user).await? {
                m.insert("still_processing".into(), processing.into());
            }
        }
        out.insert(*tid, Value::Object(m));
    }
    Ok(out)
}

pub(crate) fn cgi_unescape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';') {
            let ent = &after[..semi];
            let decoded = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ if ent.starts_with('#') => {
                    let num = ent[1..].strip_prefix(['x', 'X'])
                        .and_then(|h| u32::from_str_radix(h, 16).ok())
                        .or_else(|| ent[1..].parse::<u32>().ok());
                    num.and_then(char::from_u32)
                }
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

/// The `AbstractAssignment` readers `serializable_hash` goes through where they differ
/// from the column: `time_zone_edited` (`CGI.unescapeHTML(super || "")`) and an empty
/// `turnitin_settings` (Turnitin's defaults).
async fn apply_assignment_getters(
    pool: &canvas_db::PgPool,
    course_id: i64,
    attrs: &mut Map<String, Value>,
) -> Result<(), Fallback> {
    match attrs.get("time_zone_edited") {
        Some(Value::Null) | None => {
            attrs.insert("time_zone_edited".into(), "".into());
        }
        Some(Value::String(t)) if t.contains('&') => {
            let unescaped = cgi_unescape_html(t);
            attrs.insert("time_zone_edited".into(), Value::String(unescaped));
        }
        _ => {}
    }
    if attrs.get("turnitin_settings").is_none_or(|v| v.as_object().is_some_and(Map::is_empty) || v.is_null()) {
        let mut orig = "immediate".to_string();
        if mdb::course_settings_mention(pool, course_id, "turnitin_originality").await?
            && let Some(c) = mdb::find_course(pool, course_id).await?
        {
            let settings = canvas_policy::facts::Settings::parse(c.settings.as_deref());
            if let Some(v) = settings.str("turnitin_originality").filter(|s| !s.is_empty()) {
                orig = v.to_string();
            }
        }
        attrs.insert(
            "turnitin_settings".into(),
            json!({
                "originality_report_visibility": orig,
                "s_paper_check": "1",
                "internet_check": "1",
                "journal_check": "1",
                "exclude_biblio": "1",
                "exclude_quoted": "1",
                "exclude_type": "0",
                "exclude_value": "",
                "submit_papers_to": "1",
            }),
        );
    }
    Ok(())
}

/// `context.tabs_available(user)` has a "Modules" tab.
async fn modules_tab_available(ctx: &crate::ctx::Ctx, origin: &str, course_id: i64) -> Result<bool, Fallback> {
    let call = Call {
        ctx: ctx.clone(),
        params: Default::default(),
        enc: crate::api::Encoding::default(),
        origin: origin.to_string(),
    };
    let Ok(course) = crate::routes::courses::find_course_full(&call, &course_id.to_string(), false).await? else {
        return Ok(false);
    };
    let Some((_, tabs)) = crate::routes::courses::tabs::compute_course_tabs(&call, &course, false).await? else {
        return Ok(false);
    };
    Ok(tabs.iter().any(|t| t.label == "Modules"))
}

/// `assignment_json(assignment, user, nil)` with its default options.
async fn assignment_jsons(
    call: &Call,
    course_id: i64,
    viewer: i64,
    ids: &[i64],
) -> Result<HashMap<i64, Value>, Fallback> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let pool = call.ctx.app.db.default_pool();
    let states = mdb::cr_course_assignments(pool, course_id, ids).await?;
    let live_ids: Vec<i64> = states
        .into_iter()
        .filter(|(_, _, ws)| ws != "deleted")
        .map(|(id, _, _)| id)
        .collect();
    if live_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let now = call.ctx.clock.now_naive();
    let root = call.ctx.domain_root_account.id;
    let need = AssignmentNeed {
        course: Some(course_id),
        assignments: live_ids.clone(),
        viewer: Some(viewer),
        ..AssignmentNeed::default()
    };
    let mut rows = AssignmentRows::load(pool, &need, root, now).await?;
    crate::user_content::prerender_assignments(call, &mut rows, Some(viewer)).await;
    let (mut gscope, cw_scope) = rows.policy_scopes(Some(viewer), root);
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    gscope.accounts.push(AccountId(site_admin));
    let mut facts = load_groups(pool, &gscope).await?;
    load_coursework(pool, &mut facts, &cw_scope).await?;
    let app = &call.ctx.app;
    let env = canvas_flags::Env {
        pool,
        registry: &app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(root),
        local: app.test_mode,
    };
    let mut pflags = PolicyFlags::new(&app.flags);
    let enc_key = encryption_key(call)?.to_string();
    let jwt_key = jwt_encryption_key()?;
    let out = pflags
        .settle(&env, |features| {
            let p = Policy::new(&facts, features, now);
            let v = View { p: &p, rows: &rows.base, viewer: Some(viewer), domain_root: root, origin: &call.origin };
            let av = AssignmentView { view: &v, rows: &rows, encryption_key: &enc_key, jwt_key };
            let mut m = HashMap::new();
            for &id in &live_ids {
                let aj = av.assignment_json(&AssignmentArgs {
                    assignment: id,
                    include_discussion_topic: true,
                    override_dates: true,
                    ..AssignmentArgs::default()
                })?;
                m.insert(id, Value::Object(aj));
            }
            Ok::<_, canvas_serializers::Unported>(m)
        })
        .await?;
    Ok(out?)
}

/// ConditionalRelease::OverrideHandler.handle_assignment_set_selection.
/// Validate the trigger and score before changing any previous selection.
pub(super) async fn select(
    call: &Call,
    course: &mdb::CourseRow,
    module_id: i64,
    trigger: i64,
    student: i64,
    viewer: i64,
    choice: i64,
) -> super::Outcome {
    let pool = call.ctx.app.db.default_pool();
    let rules = mdb::conditional_release_rules_for_course(pool, course.id, Some(trigger)).await?;
    let rule_ids: Vec<_> = rules.iter().map(|r| r.id).collect();
    let ranges = mdb::scoring_ranges_for_rules(pool, &rule_ids).await?;
    let scores = mdb::cr_graded_posted_scores(pool, student, &[trigger]).await?;
    let points = mdb::cr_course_assignments(pool, course.id, &[trigger])
        .await?
        .first()
        .and_then(|r| r.1);
    let Some(relative) = cr_percent_from_points(scores.get(&trigger).copied().flatten(), points) else {
        return Ok(call.error(crate::api::ApiError::NotFound));
    };
    let sets = mdb::assignment_sets_for_ranges(pool, &cr_matching_range_ids(&ranges, relative)).await?;
    let Some(chosen) = sets.iter().find(|s| s.id == choice) else {
        return Ok(call.error(crate::api::ApiError::NotFound));
    };
    let siblings: Vec<_> = sets
        .iter()
        .filter(|s| s.scoring_range_id == chosen.scoring_range_id && s.id != choice)
        .map(|s| s.id)
        .collect();
    let previous: Vec<_> = mdb::cr_current_assignment_sets_for_students(pool, &[student], &siblings)
        .await?
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    let selected: Vec<_> = mdb::assignment_set_assocs_for_sets(pool, &[choice])
        .await?
        .into_iter()
        .filter_map(|row| row.assignment_id)
        .collect();
    let removed = mdb::assignment_set_assocs_for_sets(pool, &previous).await?;
    let mut affected = selected.clone();
    affected.extend(removed.into_iter().filter_map(|row| row.assignment_id));
    let states = mdb::cr_course_assignments(pool, course.id, &affected).await?;
    let live: Vec<_> = states
        .iter()
        .filter(|(_, _, ws)| ws != "deleted")
        .map(|r| r.0)
        .collect();
    let published: Vec<_> = selected
        .iter()
        .copied()
        .filter(|&id| states.iter().any(|r| r.0 == id && r.2 == "published"))
        .collect();
    let tags = mdb::cr_affected_tags(pool, course.id, &live).await?;
    let dates = crate::routes::pacing::mastery_path_dates(call, course.id, student).await?;
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let now = call.ctx.clock.now_naive();

    // No errors from here can retry the request in Rails.
    for &aid in live.iter().filter(|id| !selected.contains(id)) {
        remove_student(call, course, aid, student)
            .await
            .map_err(Fallback::after_write)?;
    }
    for &aid in live.iter().filter(|id| selected.contains(id)) {
        assign_student(call, course, aid, student, dates.as_ref(), &zone)
            .await
            .map_err(Fallback::after_write)?;
    }
    if !live.is_empty() {
        mdb::recompute_slm_for_users(pool, course.id, course.root_account_id, &live, &[student], now)
            .await
            .map_err(Fallback::after_write)?;
    }
    let mut modules = Vec::new();
    for &(_, mid, _) in &tags {
        if !modules.contains(&mid) {
            modules.push(mid);
        }
    }
    let scope = canvas_policy::enrollment_facts::GroupScope {
        users: vec![canvas_policy::ids::UserId(student)],
        courses: vec![canvas_policy::ids::CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = super::ModPerm::load(call, scope, None, &modules, &[])
        .await
        .map_err(Fallback::after_write)?;
    for cm in mdb::context_modules_by_ids(pool, &modules)
        .await
        .map_err(Fallback::after_write)?
    {
        if let Some(prog) = super::progression::find_or_create_progression(pool, &mut perm, course, &cm, student)
            .await
            .map_err(Fallback::after_write)?
        {
            mdb::cr_mark_outdated(pool, prog.id)
                .await
                .map_err(Fallback::after_write)?;
            let prog = mdb::find_progression(pool, cm.id, student)
                .await
                .map_err(Fallback::after_write)?
                .ok_or(Fallback::AFTER_WRITE)?;
            super::progression::evaluate_existing(pool, &mut perm, course, &cm, prog, now)
                .await
                .map_err(Fallback::after_write)?;
        }
    }
    mdb::cr_record_selection(pool, student, choice, &previous, now).await.map_err(Fallback::after_write)?;
    let ids: Vec<_> = published.iter().flat_map(|aid| tags.iter()
        .filter(move |(a, m, _)| a == aid && *m == module_id).map(|r| r.2)).collect();
    let items = super::api_items_writes::render_module_items_json(call, course, module_id, &ids, Some(student), now).await.map_err(Fallback::after_write)?;
    let by_id = assignment_jsons(call, course.id, viewer, &published).await.map_err(Fallback::after_write)?;
    let assignments: Vec<_> = published.iter().filter_map(|id| by_id.get(id)).collect();
    Ok::<_, Fallback>(call.json(json!({
        "meta": {"primaryCollection": "assignments"}, "items": items, "assignments": assignments,
    })))
}

async fn remove_student(call: &Call, course: &mdb::CourseRow, aid: i64, student: i64) -> Result<(), Fallback> {
    use canvas_db::{assignments_store as store, checkpoint_writes as cp};
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    for row in store::direct_active_overrides_for_assignment(pool, aid).await? {
        if row.set_type.as_deref() != Some("ADHOC") {
            continue;
        }
        let mut users = cp::override_student_ids(pool, row.id).await?;
        if !users.contains(&student) {
            continue;
        }
        users.retain(|id| *id != student);
        if users.is_empty() {
            crate::routes::assignments::checkpoints::destroy_override(pool, row.id, None, now).await?;
        } else {
            store::replace_override_students(pool, aid, row.id, &users, course.root_account_id, now).await?;
        }
    }
    Ok(())
}

async fn assign_student(
    call: &Call,
    course: &mdb::CourseRow,
    aid: i64,
    student: i64,
    dates: Option<&HashMap<i64, chrono::NaiveDateTime>>,
    zone: &crate::routes::calendar::tz::CalTz,
) -> Result<(), Fallback> {
    use canvas_db::{assignment_versions as av, assignments_store as store, checkpoint_writes as cp};
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let overrides = store::direct_active_overrides_for_assignment(pool, aid).await?;
    let due_at = match dates {
        Some(dates) => dates.get(&aid).copied(),
        None => overrides
            .iter()
            .filter(|o| o.set_type.as_deref() == Some("Noop"))
            .filter_map(|o| o.due_at)
            .next_back(),
    };
    // Manual due date edits are preserved outside course pacing.
    let mut first = None;
    for row in overrides.iter().filter(|o| o.set_type.as_deref() == Some("ADHOC")) {
        if dates.is_some() && row.due_at != due_at {
            continue;
        }
        if cp::override_student_ids(pool, row.id).await?.contains(&student) {
            return Ok(());
        }
        first.get_or_insert(row.id);
    }
    if let Some(id) = first {
        cp::insert_override_students(pool, aid, id, &[student], course.root_account_id, now).await?;
        return Ok(());
    }
    let (all_day, all_day_date) = crate::routes::assignments::all_day_interpretation(due_at, None, false, None);
    let quiz = store::find_quiz_for_assignment(pool, aid).await?;
    let row = store::create_assignment_override(
        pool,
        &store::OverrideWrite {
            assignment_id: aid,
            assignment_version: av::max_version_number(pool, "Assignment", aid).await?,
            quiz_id: quiz.map(|q| q.0),
            quiz_version: None,
            root_account_id: Some(course.root_account_id),
            set_type: "ADHOC",
            set_id: None,
            title: "No Title",
            due_at_overridden: due_at.is_some(),
            due_at,
            all_day: Some(all_day),
            all_day_date,
            unlock_at_overridden: false,
            unlock_at: None,
            lock_at_overridden: false,
            lock_at: None,
            unassign_item: false,
            student_ids: Some(&[student]),
            now,
        },
    )
    .await?;
    crate::routes::assignments::version_override(pool, row.id, None, zone, &[], now).await
}
