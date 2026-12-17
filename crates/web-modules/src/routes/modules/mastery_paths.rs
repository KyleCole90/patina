//! `include[]=mastery_paths` on module items: `ConditionalRelease::Service.rules_data`
//! for the student and `CyoeHelper#conditional_release_json` per item.

pub use canvas_web_core::routes::modules::mastery_paths::*;
use std::collections::HashMap;

use canvas_db::modules_rows as mdb;
use canvas_policy::Policy;
use canvas_policy::coursework_facts::load as load_coursework;
use canvas_policy::enrollment_facts::load_groups;
use canvas_policy::ids::AccountId;
use canvas_serializers::View;
use canvas_serializers::assignment::{AssignmentArgs, AssignmentNeed, AssignmentRows, AssignmentView};
use serde_json::{Value, json};

use super::overrides_and_rules::{cr_matching_range_ids, cr_percent_from_points};
use super::{encryption_key, jwt_encryption_key};
use crate::api::{Call, Fallback};
use crate::policy_flags::PolicyFlags;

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
            Ok::<_, canvas_serializers::ProjectionError>(m)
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
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let (published, tags) = apply_sets(call, course, student, &[choice], &previous, zone).await?;
    let now = call.ctx.clock.now_naive();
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

async fn apply_sets(
    call: &Call,
    course: &mdb::CourseRow,
    student: i64,
    choices: &[i64],
    previous: &[i64],
    zone: crate::routes::calendar::tz::CalTz,
) -> Result<(Vec<i64>, Vec<(i64,i64,i64)>), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let selected: Vec<_> = mdb::assignment_set_assocs_for_sets(pool, choices)
        .await?
        .into_iter()
        .filter_map(|row| row.assignment_id)
        .collect();
    let removed = mdb::assignment_set_assocs_for_sets(pool, previous).await?;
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
    Ok((published, tags))
}

/// A grade selects only ranges that contain a single choice. Alternatives
/// inside a matching range remain available for the student to choose.
pub async fn handle_grade_change(
    call: &Call,
    course: &mdb::CourseRow,
    submission: &canvas_db::submissions_grading::SubmissionFullRow,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let trigger = submission.assignment_id;
    let student = submission.user_id;
    let points = mdb::cr_course_assignments(pool, course.id, &[trigger]).await?
        .first().and_then(|r| r.1);
    let score = cr_percent_from_points(submission.score, points);
    let mut choices = Vec::new();
    let mut excluded = Vec::new();
    for rule in mdb::conditional_release_rules_for_course(pool, course.id, Some(trigger)).await? {
        let ranges = mdb::scoring_ranges_for_rules(pool, &[rule.id]).await?;
        let matching = score.map(|s| cr_matching_range_ids(&ranges, s)).unwrap_or_default();
        let ids: Vec<_> = ranges.iter().map(|r| r.id).collect();
        let mut eligible = Vec::new();
        for set in mdb::assignment_sets_for_ranges(pool, &ids).await? {
            if matching.contains(&set.scoring_range_id) {
                eligible.push(set.id);
            } else {
                excluded.push(set.id);
            }
        }
        if let [only] = eligible.as_slice() {
            choices.push(*only);
        }
    }
    let previous: Vec<_> = mdb::cr_current_assignment_sets_for_students(pool, &[student], &excluded)
        .await?.into_iter().map(|(_, id)| id).collect();
    if choices.is_empty() && previous.is_empty() {
        return Ok(());
    }
    // A worker has no request time zone.
    apply_sets(call, course, student, &choices, &previous, crate::routes::calendar::tz::CalTz::utc()).await?;
    mdb::cr_record_actions(pool, student, submission.grader_id.unwrap_or(student), "grade_change",
        &choices, &previous, call.ctx.clock.now_naive()).await?;
    Ok(())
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
