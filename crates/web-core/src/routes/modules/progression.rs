//! The part of `routes::modules::progression` other areas use; the rest is in
//! rust/crates/web-modules/src/routes/modules/progression.rs.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;

use canvas_db::modules_rows::{
    self as mdb, CompletionRequirement, ContentTagRow, ContextModuleRow, CourseRow,
    IncompleteRequirement, ProgQuizSubmissionRow, ProgSubmissionRow, ProgressionRow,
    RequirementMet, uniq_i64,
};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use chrono::NaiveDateTime;

use super::{ModPerm, course_conditional_release_enabled, progression_is_outdated};
use crate::api::Fallback;

/// `ContextModule#find_or_create_progression(user)`.
pub async fn find_or_create_progression(
    pool: &canvas_db::PgPool,
    perm: &mut ModPerm<'_>,
    course: &CourseRow,
    cm: &ContextModuleRow,
    user_id: i64,
) -> Result<Option<ProgressionRow>, Fallback> {
    if let Some(existing) = mdb::find_progression(pool, cm.id, user_id).await? {
        return Ok(Some(existing));
    }

    let has_enrollment = mdb::user_has_any_course_enrollment(pool, course.id, user_id).await?;
    let can_create = if has_enrollment {
        true
    } else {
        let uid = Some(UserId(user_id));
        let cid = CourseId(course.id);
        let read_as_admin = if perm.facts.users.contains_key(&UserId(user_id))
            && perm.facts.courses.contains_key(&cid)
        {
            perm.ask(|p| p.grants(&p.facts.courses[&cid], uid, "read_as_admin"))
                .await?
        } else {
            let mut accounts = vec![
                canvas_policy::ids::AccountId(course.account_id),
                canvas_policy::ids::AccountId(course.root_account_id),
            ];
            if let Some(sa) = perm.env.site_admin_id {
                accounts.push(canvas_policy::ids::AccountId(sa));
            }
            if let Some(dr) = perm.env.domain_root_account_id {
                accounts.push(canvas_policy::ids::AccountId(dr));
            }
            let extra = canvas_policy::load::load(
                pool,
                &canvas_policy::load::Scope {
                    users: vec![UserId(user_id)],
                    courses: vec![cid],
                    accounts,
                },
            )
            .await?;
            let now = perm.now;
            if let Some(c) = extra.courses.get(&cid) {
                perm.flags
                    .settle(&perm.env, |features| {
                        canvas_policy::Policy::new(&extra, features, now).grants(c, uid, "read_as_admin")
                    })
                    .await?
            } else {
                false
            }
        };
        read_as_admin && mdb::user_exists(pool, user_id).await?
    };

    if !can_create {
        return Ok(None);
    }

    let root_account_id = cm.root_account_id.unwrap_or(course.root_account_id);
    // write-safety: create_progression_if_missing; Rails' rerun finds it
    let row = mdb::create_progression_if_missing(pool, cm.id, user_id, root_account_id)
        .await?;
    Ok(Some(row))
}

/// `ContextModule#evaluate_for(user)`.
pub async fn evaluate_for(
    pool: &canvas_db::PgPool,
    perm: &mut ModPerm<'_>,
    course: &CourseRow,
    cm: &ContextModuleRow,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<Option<ProgressionRow>, Fallback> {
    let Some(prog) = find_or_create_progression(pool, perm, course, cm, user_id).await?
    else {
        return Ok(None);
    };

    // For concluded enrollments, return existing progression without re-evaluating.
    if mdb::user_all_course_enrollments_completed(pool, course.id, user_id).await? {
        return Ok(Some(prog));
    }

    let evaluated = evaluate_progression(pool, perm, course, cm, prog, None, now).await?;
    Ok(Some(evaluated))
}

/// `ContextModuleProgression#evaluate!` on an already-persisted progression row.
pub async fn evaluate_existing(
    pool: &canvas_db::PgPool,
    perm: &mut ModPerm<'_>,
    course: &CourseRow,
    cm: &ContextModuleRow,
    prog: ProgressionRow,
    now: NaiveDateTime,
) -> Result<ProgressionRow, Fallback> {
    evaluate_progression(pool, perm, course, cm, prog, None, now).await
}

// write-safety: a recomputation from the same rows; Rails' rerun finds the progression current
pub fn evaluate_progression<'a>(
    pool: &'a canvas_db::PgPool,
    perm: &'a mut ModPerm<'_>,
    course: &'a CourseRow,
    cm: &'a ContextModuleRow,
    mut prog: ProgressionRow,
    as_prerequisite_for: Option<i64>,
    now: NaiveDateTime,
) -> Pin<Box<dyn Future<Output = Result<ProgressionRow, Fallback>> + Send + 'a>> {
    Box::pin(async move {
        if !progression_is_outdated(&prog, cm, now) {
            return Ok(prog);
        }
        if cm.unpublished() {
            return Ok(prog);
        }

        let Some(uid) = prog.user_id else {
            return Err(Fallback::raised(
                "NoMethodError",
                "undefined method 'id' for nil".into(),
            ));
        };

        let old_state = prog.workflow_state.clone();
        let orig_workflow_state = prog.workflow_state.clone();
        let orig_requirements_met = prog.requirements_met.clone();
        let orig_incomplete_requirements = prog.incomplete_requirements.clone();
        let orig_current_position = prog.current_position;
        let orig_completed_at = prog.completed_at;
        let orig_current = prog.current;
        let orig_evaluated_at = prog.evaluated_at;
        prog.evaluated_at = Some(now);
        prog.current = Some(true);

        let mut reqs_met = mdb::parse_requirements_met(prog.requirements_met.as_deref()).map_err(crate::api::raised::stored_yaml)?;
        let mut inc_reqs = mdb::parse_incomplete_requirements(prog.incomplete_requirements.as_deref()).map_err(crate::api::raised::stored_yaml)?;

        // 1. check_prerequisites
        let unlocked = check_prerequisites(pool, perm, course, cm, &mut prog, uid, now).await?;

        // 2. evaluate_requirements_met
        let comp_reqs = mdb::parse_completion_requirements(cm.completion_requirements.as_deref()).map_err(crate::api::raised::stored_yaml)?;

        let mut cached_tags: Option<Vec<ContentTagRow>> = None;
        if unlocked {
            if comp_reqs.is_empty() {
                inc_reqs.clear();
                let orig_keys = sorted_action_keys(&reqs_met);
                reqs_met.retain(|r| r.kind != "min_score" && r.kind != "min_percentage");
                let _ = orig_keys;
                prog.workflow_state = "completed".into();
            } else {
                let tags = load_student_tags_for_module(pool, perm, course, cm, uid).await?;
                let tags_by_id: HashMap<i64, &ContentTagRow> =
                    tags.iter().map(|t| (t.id, t)).collect();
                evaluate_requirements_met(
                    pool,
                    cm,
                    uid,
                    &comp_reqs,
                    &tags_by_id,
                    &mut reqs_met,
                    &mut inc_reqs,
                    &mut prog.workflow_state,
                )
                .await?;
                cached_tags = Some(tags);
            }
        }

        let completion_changed = old_state != prog.workflow_state
            && (old_state == "completed" || prog.workflow_state == "completed");

        // 3. evaluate_current_position
        if cm.require_sequential_progress == Some(true) {
            let tags = match cached_tags {
                Some(t) => t,
                None => load_student_tags_for_module(pool, perm, course, cm, uid).await?,
            };
            let mut cur_pos: Option<i32> = None;
            for tag in &tags {
                if let Some(pos) = tag.position {
                    cur_pos = Some(pos);
                }
                let all_met = comp_reqs
                    .iter()
                    .filter(|r| r.id == tag.id)
                    .all(|req| reqs_met.iter().any(|m| m.id == req.id && m.kind == req.kind));
                if !all_met {
                    break;
                }
            }
            prog.current_position = cur_pos;
        } else {
            prog.current_position = None;
        }

        // 4. set_completed_at
        if prog.workflow_state == "completed" {
            if prog.completed_at.is_none() {
                prog.completed_at = Some(now);
            }
        } else {
            prog.completed_at = None;
        }

        // Serialize YAML arrays: `serialize type: Array` stores the default `[]` as NULL.
        prog.requirements_met =
            (!reqs_met.is_empty()).then(|| mdb::dump_requirements_met(&reqs_met));
        prog.incomplete_requirements =
            (!inc_reqs.is_empty()).then(|| mdb::dump_incomplete_requirements(&inc_reqs));

        // 5. Save + touch_user (ActiveRecord skips the UPDATE & lock_version bump when unchanged)
        let changed = prog.workflow_state != orig_workflow_state
            || prog.requirements_met != orig_requirements_met
            || prog.incomplete_requirements != orig_incomplete_requirements
            || prog.current_position != orig_current_position
            || prog.completed_at != orig_completed_at
            || prog.current != orig_current
            || prog.evaluated_at != orig_evaluated_at;
        let saved = if changed {
            mdb::save_evaluated_progression(pool, &prog, now).await?
        } else {
            // ActiveRecord runs after_save even when no columns changed.
            mdb::touch_user(pool, uid, now).await?;
            prog
        };

        // 6. trigger_reevaluation_of_dependent_progressions
        if completion_changed {
            trigger_dependent_reevaluation(
                pool,
                perm,
                course,
                cm,
                uid,
                as_prerequisite_for,
                now,
            )
            .await.map_err(crate::api::Fallback::after_write)?;
        }

        // ContextModuleProgression#trigger_completion_events runs after
        // dependent reevaluation and publishes only this student's grades.
        if completion_changed && saved.workflow_state == "completed"
            && cm.completion_events.as_deref().is_some_and(|s| s.split(',').any(|e| e == "publish_final_grade"))
            && mdb::plugin_setting_enabled(pool, "grade_export").await.map_err(Fallback::after_write)?
        {
            let full = canvas_db::courses_rows::course_by_id(pool, course.id).await
                .map_err(Fallback::after_write)?.ok_or_else(|| Fallback::after_write("missing module course"))?;
            let clock = crate::ctx::Clock::Frozen(now.and_utc());
            if let Some((class, message)) = crate::routes::courses::publish_final_grades(
                &perm.env, clock, &full, uid, Some(uid),
            ).await.map_err(Fallback::after_write)? {
                return Err(Fallback::after_write(crate::after_write::RubyError { class, message }));
            }
        }

        Ok(saved)
    })
}

pub async fn check_prerequisites(
    pool: &canvas_db::PgPool,
    perm: &mut ModPerm<'_>,
    course: &CourseRow,
    cm: &ContextModuleRow,
    prog: &mut ProgressionRow,
    uid: i64,
    now: NaiveDateTime,
) -> Result<bool, Fallback> {
    if cm.unlock_at.is_some_and(|u| u > now.into()) {
        return Ok(false);
    }
    if prog.workflow_state == "locked" {
        let prereqs = mdb::parse_prerequisites(cm.prerequisites.as_deref()).map_err(crate::api::raised::stored_yaml)?;
        if prereqs.is_empty() {
            prog.workflow_state = "unlocked".into();
        } else {
            let active_mods = mdb::course_modules(pool, course.id, false).await?;
            let active_by_id: HashMap<i64, &ContextModuleRow> =
                active_mods.iter().map(|m| (m.id, m)).collect();
            let active_prereqs: Vec<i64> = prereqs
                .into_iter()
                .filter(|p| p.kind == "context_module" && active_by_id.contains_key(&p.id))
                .map(|p| p.id)
                .collect();

            if active_prereqs.is_empty() {
                prog.workflow_state = "unlocked".into();
            } else {
                // `find_or_create_progressions_for_user`: a progression for every active module.
                let mut related: HashMap<i64, ProgressionRow> = HashMap::new();
                for m in &active_mods {
                    if let Some(p) = find_or_create_progression(pool, perm, course, m, uid).await? {
                        related.insert(m.id, p);
                    }
                }
                let mut all_satisfied = true;
                for pre_id in active_prereqs {
                    let pre_mod = active_by_id[&pre_id];
                    if let Some(pre_prog) = related.remove(&pre_id) {
                        let eval_pre = evaluate_progression(
                            pool,
                            perm,
                            course,
                            pre_mod,
                            pre_prog,
                            Some(cm.id),
                            now,
                        )
                        .await?;
                        if eval_pre.workflow_state != "completed" {
                            all_satisfied = false;
                            break;
                        }
                    }
                }
                if all_satisfied {
                    prog.workflow_state = "unlocked".into();
                }
            }
        }
    }
    Ok(prog.workflow_state != "locked")
}

pub async fn trigger_dependent_reevaluation(
    pool: &canvas_db::PgPool,
    perm: &mut ModPerm<'_>,
    course: &CourseRow,
    cm: &ContextModuleRow,
    uid: i64,
    dependent_module_to_skip: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let active_mods = mdb::course_modules(pool, course.id, false).await?;
    // `find_or_create_progressions_for_user`: every active module, in order
    let mut progs = Vec::with_capacity(active_mods.len());
    for m in &active_mods {
        progs.push(find_or_create_progression(pool, perm, course, m, uid).await?);
    }
    let mut dependents: Vec<(&ContextModuleRow, ProgressionRow)> = Vec::new();
    for (m, prog) in active_mods.iter().zip(progs) {
        if m.id == cm.id || dependent_module_to_skip == Some(m.id) {
            continue;
        }
        let prereqs = mdb::parse_prerequisites(m.prerequisites.as_deref()).map_err(crate::api::raised::stored_yaml)?;
        let is_prereq = prereqs
            .iter()
            .any(|p| p.kind == "context_module" && p.id == cm.id);
        if !is_prereq {
            continue;
        }
        if let Some(p) = prog {
            dependents.push((m, p));
        }
    }
    if dependents.is_empty() {
        return Ok(());
    }
    let dep_ids: Vec<i64> = dependents.iter().map(|(_, p)| p.id).collect();
    mdb::mark_progressions_outdated(pool, &dep_ids, &[uid], now).await?;

    // `progression.evaluate!(self)` on the objects loaded before the `update_all`:
    // one loaded current stays current in memory, and `outdated?` decides
    for (dep_mod, dep_prog) in dependents {
        let _ = evaluate_progression(pool, perm, course, dep_mod, dep_prog, Some(cm.id), now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
    }
    Ok(())
}

/// Filters a module's tags for Differentiated Assignments / Selective Release visibility.
/// Mirrors `ContextModule#filter_tags_for_da` (or course-wide `ContentTag.visible_to_students_in_course_with_da`
/// when `require_module_vis` is true).
pub async fn filter_tags_for_da(
    pool: &canvas_db::PgPool,
    course_id: i64,
    da_users: &[i64],
    tags: &mut Vec<ContentTagRow>,
    require_module_vis: bool,
) -> Result<(), Fallback> {
    if tags.is_empty() {
        return Ok(());
    }
    // An active tag can point at an unpublished assignment. Rails still
    // checks the asset's visibility in courses without selective release.
    let has_asg = tags.iter().any(|t| t.content_type_str() == "Assignment");
    let has_wp = tags.iter().any(|t| t.content_type_str() == "WikiPage");
    let has_quiz = tags
        .iter()
        .any(|t| matches!(t.content_type_str(), "Quizzes::Quiz" | "Quiz"));
    let has_disc = tags
        .iter()
        .any(|t| t.content_type_str() == "DiscussionTopic");

    let vis_mods = if require_module_vis {
        mdb::visible_module_ids_for_students(pool, course_id, da_users).await?
    } else {
        HashSet::new()
    };
    let vis_asgs = if has_asg || has_disc || has_wp {
        mdb::visible_assignment_ids_for_students(pool, course_id, da_users).await?
    } else {
        HashSet::new()
    };
    let (vis_wps, wp_meta) = if has_wp {
        let wp_ids = uniq_i64(
            tags.iter()
                .filter(|t| t.content_type_str() == "WikiPage")
                .filter_map(|t| t.content_id),
        );
        let vis = mdb::visible_wiki_page_ids_for_students(pool, course_id, da_users).await?;
        let meta = mdb::wiki_pages_meta(pool, &wp_ids).await?;
        (vis, meta)
    } else {
        (HashSet::new(), HashMap::new())
    };
    let vis_quizzes = if has_quiz {
        mdb::visible_quiz_ids_for_students(pool, course_id, da_users).await?
    } else {
        HashSet::new()
    };
    let vis_discs = if has_disc {
        mdb::visible_discussion_ids_for_students(pool, course_id, da_users, &vis_asgs).await?
    } else {
        HashSet::new()
    };

    tags.retain(|t| match t.content_type_str() {
        "Assignment" => t.content_id.is_some_and(|id| vis_asgs.contains(&id)),
        "WikiPage" => t.content_id.is_some_and(|id| {
            match wp_meta.get(&id).and_then(|w| w.assignment_id) {
                Some(aid) => vis_asgs.contains(&aid),
                None => vis_wps.contains(&id),
            }
        }),
        "Quizzes::Quiz" | "Quiz" => t.content_id.is_some_and(|id| vis_quizzes.contains(&id)),
        "DiscussionTopic" => t.content_id.is_some_and(|id| vis_discs.contains(&id)),
        _ => !require_module_vis || t.context_module_id.is_some_and(|mid| vis_mods.contains(&mid)),
    });
    Ok(())
}

/// `ContextModule#content_tags_for(user, is_teacher: false, ignore_observer_logic: true)`.
pub async fn load_student_tags_for_module(
    pool: &canvas_db::PgPool,
    perm: &mut ModPerm<'_>,
    course: &CourseRow,
    cm: &ContextModuleRow,
    uid: i64,
) -> Result<Vec<ContentTagRow>, Fallback> {
    if course_conditional_release_enabled(perm, course).await?
        && perm
            .account_feature_enabled(
                course.root_account_id,
                "mastery_path_unreleased_items_block_progression",
            )
            .await?
    {
        // `(tags + content_tags_visible_to(user)).uniq`: active tags whose assignment a
        // pending trigger releases come first, then the visible tags.
        let targets: HashSet<i64> =
            mdb::cr_pending_target_assignment_ids(pool, course.id, uid).await?.into_iter().collect();
        if !targets.is_empty() {
            let active = mdb::context_module_tags_for_modules(pool, &[cm.id], false).await?;
            let (mut qids, mut dids, mut wids) = (vec![], vec![], vec![]);
            for t in &active {
                if let Some(id) = t.content_id {
                    match t.content_type_str() {
                        "Quizzes::Quiz" | "Quiz" => qids.push(id),
                        "DiscussionTopic" => dids.push(id),
                        "WikiPage" => wids.push(id),
                        _ => {}
                    }
                }
            }
            let quizzes = mdb::quizzes_meta(pool, &qids).await?;
            let discs = mdb::discussions_meta(pool, &dids).await?;
            let pages = mdb::wiki_pages_meta(pool, &wids).await?;
            let assignment_of = |t: &ContentTagRow| -> Option<i64> {
                let id = t.content_id?;
                match t.content_type_str() {
                    "Assignment" => Some(id),
                    "Quizzes::Quiz" | "Quiz" => quizzes.get(&id).and_then(|q| q.assignment_id),
                    "DiscussionTopic" => discs.get(&id).and_then(|d| d.assignment_id),
                    "WikiPage" => pages.get(&id).and_then(|w| w.assignment_id),
                    _ => None,
                }
            };
            let mut out: Vec<ContentTagRow> = active
                .iter()
                .filter(|t| assignment_of(t).is_some_and(|a| targets.contains(&a)))
                .cloned()
                .collect();
            let mut visible = mdb::context_module_tags_for_modules(pool, &[cm.id], false).await?;
            filter_student_tags(pool, perm, course, uid, &mut visible).await?;
            for t in visible {
                if !out.iter().any(|o| o.id == t.id) {
                    out.push(t);
                }
            }
            return Ok(out);
        }
    }

    let mut tags = mdb::context_module_tags_for_modules(pool, &[cm.id], false).await?;
    filter_student_tags(pool, perm, course, uid, &mut tags).await?;
    Ok(tags)
}

/// `DifferentiableAssignment.filter(tags, user, ignore_observer_logic: true)`:
/// teachers and users outside the course see every tag, anyone else (an
/// observer too) only what is visible to them.
pub async fn filter_student_tags(
    pool: &canvas_db::PgPool,
    perm: &mut ModPerm<'_>,
    course: &CourseRow,
    uid: i64,
    tags: &mut Vec<ContentTagRow>,
) -> Result<(), Fallback> {
    if super::teacher_or_public_user(pool, perm, course, uid).await? {
        return Ok(());
    }
    filter_tags_for_da(pool, course.id, &[uid], tags, false).await
}

#[allow(clippy::too_many_arguments)]
pub async fn evaluate_requirements_met(
    pool: &canvas_db::PgPool,
    cm: &ContextModuleRow,
    uid: i64,
    comp_reqs: &[CompletionRequirement],
    tags_by_id: &HashMap<i64, &ContentTagRow>,
    reqs_met: &mut Vec<RequirementMet>,
    inc_reqs: &mut Vec<IncompleteRequirement>,
    workflow_state: &mut String,
) -> Result<(), Fallback> {
    let orig_keys = sorted_action_keys(reqs_met);
    let mut actions_done: Vec<RequirementMet> = reqs_met
        .iter()
        .filter(|r| r.kind != "min_score" && r.kind != "min_percentage")
        .cloned()
        .collect();
    inc_reqs.clear();

    // Preload quizzes, discussions, assignments, submissions for scoreable tags referenced by comp_reqs
    let mut quiz_ids = Vec::new();
    let mut disc_ids = Vec::new();
    let mut asg_ids = Vec::new();
    for req in comp_reqs {
        let Some(&tag) = tags_by_id.get(&req.id) else {
            continue;
        };
        let Some(cid) = tag.content_id else { continue };
        match tag.content_type_str() {
            "Assignment" => asg_ids.push(cid),
            "Quizzes::Quiz" | "Quiz" => quiz_ids.push(cid),
            "DiscussionTopic" => disc_ids.push(cid),
            _ => {}
        }
    }
    let quizzes = mdb::quizzes_meta(pool, &uniq_i64(quiz_ids.clone())).await?;
    let discussions = mdb::discussions_meta(pool, &uniq_i64(disc_ids)).await?;
    for q in quizzes.values() {
        if let Some(aid) = q.assignment_id {
            asg_ids.push(aid);
        }
    }
    for d in discussions.values() {
        if let Some(aid) = d.assignment_id {
            asg_ids.push(aid);
        }
    }
    let all_asg_ids = uniq_i64(asg_ids);
    let assignments = mdb::assignments_basic_meta(pool, &all_asg_ids).await?;
    let subs = mdb::active_submissions_for_progression(pool, uid, &all_asg_ids).await?;
    let quiz_subs = mdb::quiz_submissions_for_progression(pool, uid, &uniq_i64(quiz_ids)).await?;

    let mut subs_by_asg: HashMap<i64, Vec<&ProgSubmissionRow>> = HashMap::new();
    for s in &subs {
        subs_by_asg.entry(s.assignment_id).or_default().push(s);
    }
    let mut qsubs_by_quiz: HashMap<i64, Vec<&ProgQuizSubmissionRow>> = HashMap::new();
    for qs in &quiz_subs {
        qsubs_by_quiz.entry(qs.quiz_id).or_default().push(qs);
    }

    let mut met_count: i32 = 0;
    let mut any_unmet = false;
    let mut view_reqs: Vec<&CompletionRequirement> = Vec::new();

    for req in comp_reqs {
        let Some(&tag) = tags_by_id.get(&req.id) else {
            continue;
        };

        if actions_done
            .iter()
            .any(|r| r.id == req.id && r.kind == req.kind)
        {
            met_count += 1;
            continue;
        }

        let (tag_subs, tag_qsubs, linked_asg_id) = match tag.content_type_str() {
            "Assignment" => {
                let aid = tag.content_id;
                let s = aid
                    .and_then(|id| subs_by_asg.get(&id))
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                (s, &[][..], aid)
            }
            "Quizzes::Quiz" | "Quiz" => {
                let qid = tag.content_id;
                let qs = qid
                    .and_then(|id| qsubs_by_quiz.get(&id))
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let aid = qid.and_then(|id| quizzes.get(&id)).and_then(|q| q.assignment_id);
                let s = aid
                    .and_then(|id| subs_by_asg.get(&id))
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                (s, qs, aid)
            }
            "DiscussionTopic" => {
                let aid = tag
                    .content_id
                    .and_then(|id| discussions.get(&id))
                    .and_then(|d| d.assignment_id);
                let s = aid
                    .and_then(|id| subs_by_asg.get(&id))
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                (s, &[][..], aid)
            }
            _ => (&[][..], &[][..], None),
        };

        let is_scoreable = matches!(
            tag.content_type_str(),
            "Assignment" | "Quizzes::Quiz" | "Quiz"
        ) || (tag.content_type_str() == "DiscussionTopic"
            && linked_asg_id.is_some());

        if is_scoreable && tag_subs.iter().any(|s| s.excused == Some(true)) {
            met_count += 1;
            actions_done.push(req_to_met(req));
            continue;
        }

        match req.kind.as_str() {
            "must_view" => {
                view_reqs.push(req);
            }
            "must_contribute" | "must_mark_done" => {
                any_unmet = true;
            }
            "must_submit" => {
                let is_disc_checkpoint = tag.content_type_str() == "DiscussionTopic"
                    && linked_asg_id
                        .and_then(|id| assignments.get(&id))
                        .is_some_and(|a| a.has_sub_assignments);
                let mut req_met = tag_subs.iter().any(|sub| {
                    if sub.workflow_state == "graded"
                        && sub.attempt.is_none()
                        && !is_disc_checkpoint
                    {
                        false
                    } else {
                        matches!(
                            sub.workflow_state.as_str(),
                            "submitted" | "graded" | "complete" | "pending_review"
                        )
                    }
                });
                if !req_met {
                    req_met = tag_qsubs.iter().any(|qs| {
                        if qs.workflow_state == "graded" && qs.attempt.is_none() {
                            false
                        } else {
                            matches!(
                                qs.workflow_state.as_str(),
                                "submitted" | "graded" | "complete" | "pending_review"
                            )
                        }
                    });
                }
                if req_met {
                    met_count += 1;
                    actions_done.push(req_to_met(req));
                } else {
                    any_unmet = true;
                }
            }
            "min_score" | "min_percentage" => {
                let asg_points = linked_asg_id
                    .and_then(|id| assignments.get(&id))
                    .and_then(|a| a.points_possible);
                let met = evaluate_numeric_req(
                    req,
                    tag_subs,
                    tag_qsubs,
                    asg_points,
                    inc_reqs,
                )?;
                if met {
                    met_count += 1;
                    actions_done.push(req_to_met(req));
                } else {
                    any_unmet = true;
                }
            }
            _ => {}
        }
    }

    // check_view_requirements
    for req in view_reqs {
        if actions_done.iter().any(|r| r.id == req.id) {
            met_count += 1;
            actions_done.push(req_to_met(req));
        } else {
            any_unmet = true;
        }
    }

    let count_needed = cm.requirement_count.unwrap_or(0);
    *workflow_state = if (count_needed > 0 && met_count >= count_needed) || !any_unmet {
        "completed".into()
    } else if met_count >= 1 || !inc_reqs.is_empty() {
        "started".into()
    } else {
        "unlocked".into()
    };

    if sorted_action_keys(&actions_done) != orig_keys {
        *reqs_met = actions_done;
    }

    Ok(())
}

pub fn evaluate_numeric_req(
    req: &CompletionRequirement,
    subs: &[&ProgSubmissionRow],
    qsubs: &[&ProgQuizSubmissionRow],
    asg_points_possible: Option<f64>,
    inc_reqs: &mut Vec<IncompleteRequirement>,
) -> Result<bool, Fallback> {
    inc_reqs.retain(|r| r.id != req.id);
    if subs.is_empty() && qsubs.is_empty() {
        return Ok(false);
    }

    // Check unposted Submission first (Ruby: `subs.detect { |sub| sub.is_a?(Submission) && !sub.posted? }`)
    if let Some(unposted) = subs.iter().find(|s| s.posted_at.is_none()) {
        if unposted.workflow_state != "unsubmitted" {
            update_incomplete_req(inc_reqs, req, None);
        }
        return Ok(false);
    }

    // Ruby iterates `qsubs + subs` in `any?` order
    for qs in qsubs {
        let score = qs.kept_score;
        let met = validate_score(score, req, asg_points_possible)?;
        if met {
            inc_reqs.retain(|r| r.id != req.id);
            return Ok(true);
        } else {
            update_incomplete_req(inc_reqs, req, score);
        }
    }

    for sub in subs {
        let score = sub.score;
        let met = validate_score(score, req, asg_points_possible)?;
        if met {
            inc_reqs.retain(|r| r.id != req.id);
            return Ok(true);
        } else if sub.workflow_state != "unsubmitted" {
            update_incomplete_req(inc_reqs, req, score);
        }
    }

    Ok(false)
}

pub fn validate_score(
    score: Option<f64>,
    req: &CompletionRequirement,
    points_possible: Option<f64>,
) -> Result<bool, Fallback> {
    let Some(s) = score else {
        return Ok(false);
    };
    match req.kind.as_str() {
        "min_score" => {
            let rounded = s.round();
            let new_score = if (s - rounded).abs() < 1e-6 {
                rounded
            } else {
                s
            };
            Ok(new_score >= req.min_score.unwrap_or(0.0))
        }
        "min_percentage" => {
            let Some(pp) = points_possible else {
                return Ok(false);
            };
            if pp <= 0.0 {
                return Ok(false);
            }
            Ok((s / pp) * 100.0 >= req.min_percentage.unwrap_or(0.0))
        }
        _ => Ok(false),
    }
}

pub fn update_incomplete_req(
    inc_reqs: &mut Vec<IncompleteRequirement>,
    req: &CompletionRequirement,
    score: Option<f64>,
) {
    if let Some(existing) = inc_reqs.iter_mut().find(|r| r.id == req.id) {
        if existing.score.is_none() {
            existing.score = score;
        } else if let (Some(s), Some(cur)) = (score, existing.score) {
            if s > cur {
                existing.score = Some(s);
            }
        }
    } else {
        inc_reqs.push(IncompleteRequirement {
            id: req.id,
            kind: req.kind.clone(),
            min_score: req.min_score,
            min_percentage: req.min_percentage,
            score,
        });
    }
}

pub fn req_to_met(req: &CompletionRequirement) -> RequirementMet {
    RequirementMet {
        id: req.id,
        kind: req.kind.clone(),
        min_score: req.min_score,
        min_percentage: req.min_percentage,
    }
}

pub fn sorted_action_keys(reqs: &[RequirementMet]) -> Vec<String> {
    let mut keys: Vec<String> = reqs
        .iter()
        .map(|r| format!("{}_{}", r.id, r.kind))
        .collect();
    keys.sort();
    keys
}

/// Evaluate progressions for multiple modules for a single user (returning a map by module_id).
pub async fn evaluate_for_modules(
    pool: &canvas_db::PgPool,
    perm: &mut ModPerm<'_>,
    course: &CourseRow,
    mods: &[ContextModuleRow],
    user_id: i64,
    now: NaiveDateTime,
) -> Result<HashMap<i64, ProgressionRow>, Fallback> {
    let mut out = HashMap::with_capacity(mods.len());
    let mut seen: HashSet<i64> = HashSet::new();
    for cm in mods {
        if !seen.insert(cm.id) {
            continue;
        }
        if let Some(p) = evaluate_for(pool, perm, course, cm, user_id, now).await? {
            out.insert(cm.id, p);
        }
    }
    Ok(out)
}

// `courses#show` renders the classic modules home through these;
// `progression` is the modules submodule already visible to the crate.
pub use super::html_views::{
    CourseHomeModules, course_home_classic, course_home_classic_k5, load_menu_tools_for_course, modal_launch_definitions,
};

/// One module tag of an item whose lock state a serializer needs.
pub struct ItemTag {
    pub tag_id: i64,
    pub context_module_id: i64,
    pub position: Option<i32>,
}

/// `ContentTag#locked_for?(user, deep_check_if_needed: true)` for each tag whose module
/// is active, not waiting on `unlock_at`, and gated by prerequisites or sequential
/// progress (the case `AssignmentView::assignment_lock_info` cannot decide from rows).
/// Like Rails, this creates and evaluates the user's progression. Returns tag id -> locked.
pub async fn gated_tag_locks(
    ctx: &crate::ctx::Ctx,
    course_id: i64,
    user_id: i64,
    tags: &[ItemTag],
) -> Result<HashMap<i64, bool>, Fallback> {
    tag_locks(ctx, course_id, user_id, tags, false, true).await
}

/// [`gated_tag_locks`] that also decides tags in active modules waiting on
/// `unlock_at`: `available_for?` skips its shortcut for them (`to_be_unlocked`)
/// and the user's progression, which stays locked, answers. `deep` is
/// `deep_check_if_needed` (evaluate the progression and look again).
pub async fn gated_tag_locks_including_pending(
    ctx: &crate::ctx::Ctx,
    course_id: i64,
    user_id: i64,
    tags: &[ItemTag],
    deep: bool,
) -> Result<HashMap<i64, bool>, Fallback> {
    tag_locks(ctx, course_id, user_id, tags, true, deep).await
}

pub async fn tag_locks(
    ctx: &crate::ctx::Ctx,
    course_id: i64,
    user_id: i64,
    tags: &[ItemTag],
    include_pending: bool,
    deep: bool,
) -> Result<HashMap<i64, bool>, Fallback> {
    let pool = ctx.app.db.default_pool();
    let now = ctx.clock.now_naive();
    let mut out = HashMap::new();
    if tags.is_empty() {
        return Ok(out);
    }
    let mod_ids = uniq_i64(tags.iter().map(|t| t.context_module_id).collect::<Vec<i64>>());
    let modules: HashMap<i64, ContextModuleRow> = mdb::course_modules(pool, course_id, true)
        .await?
        .into_iter()
        .filter(|m| mod_ids.contains(&m.id))
        .map(|m| (m.id, m))
        .collect();
    let open = |p: &Option<ProgressionRow>, t: &ItemTag, cm: &ContextModuleRow| {
        p.as_ref().is_some_and(|p| {
            p.workflow_state != "locked"
                && !(cm.require_sequential_progress == Some(true)
                    && t.position.is_some_and(|tp| p.current_position.is_some_and(|cp| cp < tp)))
        })
    };
    let mut observer = None;
    let mut loaded: Option<(CourseRow, ModPerm<'_>)> = None;
    // Rails' `context_module_tags.all? { locked_for? }` stops at the first open tag.
    for t in tags {
        let Some(cm) = modules.get(&t.context_module_id) else { break };
        let pending = cm.unlock_at.is_some_and(|u| u > now.into());
        if !cm.active() || (pending && !include_pending) {
            continue;
        }
        let prereqs = mdb::parse_prerequisites(cm.prerequisites.as_deref()).map_err(crate::api::raised::stored_yaml)?;
        let reqs = mdb::parse_completion_requirements(cm.completion_requirements.as_deref()).map_err(crate::api::raised::stored_yaml)?;
        if !pending && prereqs.is_empty() && (reqs.is_empty() || cm.require_sequential_progress != Some(true)) {
            out.insert(t.tag_id, false);
            break;
        }
        if observer.is_none() {
            observer =
                Some(canvas_db::enrollments_store::user_has_been_observer(pool, course_id, user_id).await?);
        }
        if observer == Some(true) {
            out.insert(t.tag_id, false);
            break;
        }
        if loaded.is_none() {
            let Some(course) = mdb::find_course(pool, course_id).await? else {
                out.insert(t.tag_id, false);
                break;
            };
            let scope = GroupScope {
                users: vec![UserId(user_id)],
                courses: vec![CourseId(course_id)],
                ..Default::default()
            };
            let all_ids: Vec<i64> = modules.keys().copied().collect();
            loaded = Some((course, ModPerm::load_ctx(ctx, scope, None, &all_ids, &[]).await?));
        }
        let (course, perm) = loaded.as_mut().expect("loaded above");
        let prog = find_or_create_progression(pool, perm, course, cm, user_id).await?;
        let mut avail = open(&prog, t, cm);
        if !avail && deep {
            // `deep_check_if_needed`: evaluate the progression and look again.
            let prog = evaluate_for(pool, perm, course, cm, user_id, now).await?;
            avail = open(&prog, t, cm);
        }
        out.insert(t.tag_id, !avail);
        if avail {
            break;
        }
    }
    Ok(out)
}

/// `ContextModuleItem#locked_by_module_item?(user, deep_check_if_needed: true)` for an
/// item whose facts-only answer was `NeedsEvaluation`: [`item_locked`], deep.
pub async fn item_locked_deep(
    ctx: &crate::ctx::Ctx,
    lock_facts: &canvas_policy::module_lock::ModuleLockFacts,
    content_type: &str,
    content_id: i64,
    user_id: i64,
) -> Result<Option<canvas_policy::module_lock::LockedModuleInfo>, Fallback> {
    item_locked(ctx, lock_facts, content_type, content_id, user_id, true).await
}

/// `ContextModuleItem#locked_by_module_item?(user, deep_check_if_needed: deep)`: the
/// item's tags from `lock_facts`, each module's progression created (and with `deep`
/// evaluated) as Rails does. A tag in an unpublished module is locked (no
/// `read_as_admin` user gets here). Returns the first tag's module when every tag is
/// locked.
pub async fn item_locked(
    ctx: &crate::ctx::Ctx,
    lock_facts: &canvas_policy::module_lock::ModuleLockFacts,
    content_type: &str,
    content_id: i64,
    user_id: i64,
    deep: bool,
) -> Result<Option<canvas_policy::module_lock::LockedModuleInfo>, Fallback> {
    let Some(tags) = lock_facts.item_tags.get(&(content_type.to_string(), content_id)) else {
        return Ok(None);
    };
    let Some(first) = tags.first() else { return Ok(None) };
    let Some(first_cm) = lock_facts.modules.get(&first.module_id) else { return Ok(None) };
    // (a module's context is always its course)
    let items: Vec<ItemTag> = tags
        .iter()
        .map(|t| ItemTag { tag_id: t.tag_id, context_module_id: t.module_id, position: t.position })
        .collect();
    let locks = gated_tag_locks_including_pending(ctx, first_cm.context_id, user_id, &items, deep).await?;
    let unpublished =
        |mid: i64| lock_facts.modules.get(&mid).is_some_and(|m| m.workflow_state != "active" && m.workflow_state != "deleted");
    let all_locked = items
        .iter()
        .all(|t| unpublished(t.context_module_id) || locks.get(&t.tag_id) == Some(&true));
    Ok(all_locked.then(|| first_cm.info()))
}

/// [`gated_tag_locks`] for the module tags of one loaded assignment.
pub async fn assignment_gated_locks(
    ctx: &crate::ctx::Ctx,
    course_id: i64,
    user_id: i64,
    rows: &canvas_serializers::assignment::AssignmentRows,
    assignment_id: i64,
) -> Result<HashMap<i64, bool>, Fallback> {
    let Some(a) = rows.assignments.get(&assignment_id) else {
        return Ok(HashMap::new());
    };
    let tags: Vec<ItemTag> = rows
        .modulable_tags(a)
        .unwrap_or(&[])
        .iter()
        .map(|t| ItemTag {
            tag_id: t.id,
            context_module_id: t.context_module_id,
            position: t.position,
        })
        .collect();
    gated_tag_locks(ctx, course_id, user_id, &tags).await
}

/// `AbstractAssignment#context_module_action(user, :read)` over `all_context_module_tags`:
/// `ContextModule#update_for` per tag, which evaluates the progression and, when the module
/// has a `must_view` requirement on the tag, marks it met and re-evaluates.
pub async fn read_action(
    ctx: &crate::ctx::Ctx,
    course_id: i64,
    user_id: i64,
    tags: &[ItemTag],
) -> Result<(), Fallback> {
    simple_item_action(ctx, course_id, user_id, tags, &["must_view"]).await
}

pub async fn simple_item_action(
    ctx: &crate::ctx::Ctx,
    course_id: i64,
    user_id: i64,
    tags: &[ItemTag],
    req_kinds: &[&str],
) -> Result<(), Fallback> {
    if tags.is_empty() {
        return Ok(());
    }
    let pool = ctx.app.db.default_pool();
    let now = ctx.clock.now_naive();
    let Some(course) = mdb::find_course(pool, course_id).await? else {
        return Ok(());
    };
    let modules: HashMap<i64, ContextModuleRow> = mdb::course_modules(pool, course_id, true)
        .await?
        .into_iter()
        .map(|m| (m.id, m))
        .collect();
    let scope = GroupScope {
        users: vec![UserId(user_id)],
        courses: vec![CourseId(course_id)],
        ..Default::default()
    };
    let all_ids: Vec<i64> = modules.keys().copied().collect();
    let mut perm = ModPerm::load_ctx(ctx, scope, None, &all_ids, &[]).await?;
    let cid = CourseId(course_id);
    let student = perm
        .ask(|p| p.grants(&p.facts.courses[&cid], Some(UserId(user_id)), "participate_as_student"))
        .await?;
    if !student {
        return Ok(());
    }
    for t in tags {
        let Some(cm) = modules.get(&t.context_module_id) else {
            continue;
        };
        let Some(prog) = evaluate_for(pool, &mut perm, &course, cm, user_id, now).await? else {
            continue;
        };
        if prog.workflow_state == "locked" {
            continue;
        }
        let reqs = mdb::parse_completion_requirements(cm.completion_requirements.as_deref()).map_err(crate::api::raised::stored_yaml)?;
        let Some(req) = reqs.iter().find(|r| r.id == t.tag_id && req_kinds.contains(&r.kind.as_str())) else {
            continue;
        };
        let mut met = mdb::parse_requirements_met(prog.requirements_met.as_deref()).map_err(crate::api::raised::stored_yaml)?;
        if met.iter().any(|r| r.id == t.tag_id && r.kind == req.kind) {
            continue;
        }
        met.push(mdb::RequirementMet {
            id: t.tag_id,
            kind: req.kind.clone(),
            min_score: None,
            min_percentage: None,
        });
        let inc = mdb::parse_incomplete_requirements(prog.incomplete_requirements.as_deref()).map_err(crate::api::raised::stored_yaml)?;
        // write-safety: outdated progression re-evaluated; Rails' rerun finds it current
        let updated = mdb::update_progression_requirements_outdated(
            pool,
            prog.id,
            &mdb::dump_requirements_met(&met),
            &mdb::dump_incomplete_requirements(&inc),
            now,
        )
        .await?;
        evaluate_existing(pool, &mut perm, &course, cm, updated, now).await?;
    }
    Ok(())
}

/// `all_context_module_tags` of a loaded assignment: its own tags, then its quiz's or topic's.
pub fn assignment_all_tags(
    rows: &canvas_serializers::assignment::AssignmentRows,
    assignment_id: i64,
) -> Vec<ItemTag> {
    let Some(a) = rows.assignments.get(&assignment_id) else {
        return vec![];
    };
    let own = rows.module_tags.get(&("Assignment".to_string(), a.id)).map(Vec::as_slice).unwrap_or(&[]);
    let sub = rows.modulable_tags(a).unwrap_or(&[]);
    let sub = if std::ptr::eq(own, sub) || sub.first().is_some_and(|t| t.content_type == "Assignment") { &[][..] } else { sub };
    own.iter()
        .chain(sub)
        .map(|t| ItemTag { tag_id: t.id, context_module_id: t.context_module_id, position: t.position })
        .collect()
}

/// `PlannerApiHelper#sync_module_requirement_done` once the item's one
/// must_mark_done tag is known: `ContextModule#update_for(user, :done, tag)`
/// when `complete`, else `uncomplete_requirement` + `evaluate` if the
/// requirement is met.
pub async fn sync_module_requirement_done(
    call: &crate::api::Call,
    cm_id: i64,
    tag_id: i64,
    user_id: i64,
    complete: bool,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let Some(cm) = mdb::context_modules_by_ids(pool, &[cm_id]).await?.into_iter().next() else {
        return Err(Fallback::nil_method("completion_requirements"));
    };
    let Some(course) = mdb::find_course(pool, cm.context_id).await? else {
        return Err(Fallback::nil_method("grants_right?"));
    };
    let scope = GroupScope {
        users: vec![UserId(user_id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(call, scope, None, &[cm_id], &[tag_id]).await?;
    let now = call.ctx.clock.now_naive();
    let prog = if complete {
        let is_student = perm
            .ask(|p| {
                let c = &p.facts.courses[&CourseId(course.id)];
                p.grants(c, Some(UserId(user_id)), "participate_as_student")
            })
            .await?;
        if !is_student {
            return Ok(());
        }
        let Some(prog) = evaluate_for(pool, &mut perm, &course, &cm, user_id, now).await.map_err(Fallback::after_write)? else {
            return Ok(());
        };
        if prog.workflow_state == "locked" {
            return Ok(());
        }
        prog
    } else {
        let Some(prog) = mdb::find_progression(pool, cm.id, user_id).await? else {
            return Ok(());
        };
        prog
    };
    let action = if complete { RequirementChange::MarkDone } else { RequirementChange::UndoIfMet };
    change_requirement(pool, &mut perm, &course, &cm, prog, tag_id, action, now).await
}

/// The planner only undoes met checkboxes. A direct undo on a module item
/// reevaluates the progression even if no requirement was marked as met.
#[derive(Clone, Copy, PartialEq)]
pub enum RequirementChange {
    MarkDone,
    UndoIfMet,
    Undo,
}

pub async fn change_requirement(
    pool: &canvas_db::PgPool,
    perm: &mut ModPerm<'_>,
    course: &CourseRow,
    cm: &ContextModuleRow,
    prog: ProgressionRow,
    tag_id: i64,
    action: RequirementChange,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let yaml = crate::api::raised::stored_yaml;
    let complete = action == RequirementChange::MarkDone;
    // write-safety: on the done path evaluate_for may have created the progression
    let after = |f: Fallback| if complete { Fallback::after_write(f) } else { f };
    let mut met = mdb::parse_requirements_met(prog.requirements_met.as_deref()).map_err(|e| after(yaml(e)))?;
    let mut inc =
        mdb::parse_incomplete_requirements(prog.incomplete_requirements.as_deref()).map_err(|e| after(yaml(e)))?;
    let is_met = met.iter().any(|r| r.id == tag_id && r.kind == "must_mark_done");
    if action != RequirementChange::Undo && complete == is_met {
        return Ok(());
    }
    if complete {
        met.push(RequirementMet { id: tag_id, kind: "must_mark_done".into(), min_score: None, min_percentage: None });
    } else {
        // `requirements_met.delete(requirements_met.find { |r| r[:id] == id })`
        if let Some(i) = met.iter().position(|r| r.id == tag_id) {
            met.remove(i);
        }
        inc.retain(|r| r.id != tag_id);
        // uncomplete_requirement marks the in-memory progression outdated.
        // Only evaluate saves it. A preliminary UPDATE increments lock_version twice.
        let mut pending = prog;
        pending.current = Some(false);
        pending.requirements_met = Some(mdb::dump_requirements_met(&met));
        pending.incomplete_requirements = Some(mdb::dump_incomplete_requirements(&inc));
        evaluate_existing(pool, perm, course, cm, pending, now).await?;
        return Ok(());
    }
    let updated = mdb::update_progression_requirements_outdated(
        pool,
        prog.id,
        &mdb::dump_requirements_met(&met),
        &mdb::dump_incomplete_requirements(&inc),
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    evaluate_existing(pool, perm, course, cm, updated, now).await.map_err(Fallback::after_write)?;
    Ok(())
}


/// PlannerApiHelper#mark_doneable_tag: only one module can control a
/// plannable's checkbox. Shared by both directions of the sync.
pub async fn mark_doneable_tag(
    pool: &canvas_db::PgPool,
    content_type: &str,
    id: i64,
) -> Result<Option<(i64, i64)>, Fallback> {
    let mut doneable = Vec::new();
    for (tag_id, cm_id, reqs) in canvas_db::dashboard_rows::module_tags_with_requirements(pool, content_type, id).await? {
        let Some(cm_id) = cm_id else {
            return Err(Fallback::nil_method("completion_requirements"));
        };
        let reqs = canvas_db::modules_rows::parse_completion_requirements(reqs.as_deref())
            .map_err(crate::api::raised::stored_yaml)?;
        if reqs.iter().any(|r| r.id == tag_id && r.kind == "must_mark_done") {
            doneable.push((cm_id, tag_id));
        }
    }
    Ok(match doneable.as_slice() {
        [only] => Some(*only),
        _ => None,
    })
}
