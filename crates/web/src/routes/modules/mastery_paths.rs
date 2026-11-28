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
    /// `(set json without associations, [(association json, assignment_id)])`.
    sets: Vec<(Map<String, Value>, Vec<(Map<String, Value>, Option<i64>)>)>,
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
        return Ok(items.iter().map(|(tid, _)| (*tid, Value::Null)).collect());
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
        let tid = r.trigger_assignment_id.ok_or(Fallback("mastery_paths rule without trigger"))?;
        let pp = *triggers.get(&tid).ok_or(Fallback("mastery_paths trigger assignment missing"))?;
        let rule_ranges: Vec<mdb::ScoringRangeRow> =
            ranges.iter().filter(|sr| sr.rule_id == r.id).cloned().collect();
        let mut chosen: Vec<&mdb::AssignmentSetRow> = vec![];
        let mut relative = None;
        let mut selected = None;
        if let Some(Some(score)) = scores.get(&tid) {
            let rel = cr_percent_from_points(Some(*score), pp).ok_or(Fallback("mastery_paths score"))?;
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
                sm.insert("created_at".into(), t(s.created_at));
                sm.insert("updated_at".into(), t(s.updated_at));
                sm.insert("position".into(), s.position.map_or(Value::Null, Into::into));
                let list = assocs
                    .iter()
                    .filter(|a| a.assignment_set_id == Some(s.id))
                    .map(|a| {
                        let mut am = Map::new();
                        am.insert("id".into(), a.id.into());
                        am.insert("assignment_set_id".into(), a.assignment_set_id.map_or(Value::Null, Into::into));
                        am.insert("assignment_id".into(), a.assignment_id.map_or(Value::Null, Into::into));
                        am.insert("created_at".into(), t(a.created_at));
                        am.insert("updated_at".into(), t(a.updated_at));
                        am.insert("position".into(), a.position.map_or(Value::Null, Into::into));
                        (am, a.assignment_id)
                    })
                    .collect();
                (sm, list)
            })
            .collect();
        data.push(RuleData {
            trigger_assignment_id: r.trigger_assignment_id,
            locked: relative.is_none(),
            selected_set_id: selected,
            sets: sets_json,
        });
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
        .flat_map(|rd| rd.sets.iter().flat_map(|(_, l)| l.iter().filter_map(|(_, a)| *a)))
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
                    .map(|(sm, list)| {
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
    if states.iter().any(|(_, _, ws)| ws == "deleted") || states.len() != ids.len() {
        return Err(Fallback("mastery_paths deleted or missing assignment model"));
    }
    let now = call.ctx.clock.now_naive();
    let root = call.ctx.domain_root_account.id;
    let need = AssignmentNeed {
        course: Some(course_id),
        assignments: ids.to_vec(),
        viewer: Some(viewer),
        ..AssignmentNeed::default()
    };
    let mut rows = AssignmentRows::load(pool, &need, root, now).await?;
    crate::user_content::prerender_assignments(call, &mut rows, Some(viewer)).await;
    let (mut gscope, cw_scope) = rows.policy_scopes(Some(viewer), root);
    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .ok_or(Fallback("no site admin"))?
        .id;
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
            for &id in ids {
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
    out.map_err(|e| Fallback(e.0))
}
