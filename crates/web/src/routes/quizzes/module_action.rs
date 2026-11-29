//! `Quizzes::Quiz#context_module_action`: each module item for the quiz (or
//! its assignment) runs `ContextModule#update_for`, which evaluates the
//! user's progression and records the completion requirement the action meets
//! (`ContextModuleProgression#update_requirement_met!`).
//!
//! Only modules that can't lock the quiz are handled here (no prerequisites,
//! no future `unlock_at`, no sequential progress, published); callers fall
//! back to Rails for the rest before writing anything.

use canvas_db::modules_rows::{self as mdb, RequirementMet};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use chrono::NaiveDateTime;

use canvas_policy::ids::AccountId;

use crate::api::Fallback;
use crate::ctx::Ctx;
use crate::routes::modules::{ModPerm, progression};

/// `ModPerm::load` for a page or API context (the course, the user, these modules).
async fn load_perm<'a>(
    ctx: &'a Ctx,
    course_id: i64,
    user_id: i64,
    module_ids: &[i64],
    tag_ids: &[i64],
) -> Result<ModPerm<'a>, Fallback> {
    let app = &ctx.app;
    let pool = app.db.default_pool();
    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .ok_or(Fallback("no site admin"))?
        .id;
    let scope = GroupScope {
        users: vec![UserId(user_id)],
        courses: vec![CourseId(course_id)],
        accounts: vec![AccountId(site_admin), AccountId(ctx.domain_root_account.id)],
        ..Default::default()
    };
    let mut facts = canvas_policy::enrollment_facts::load_groups(pool, &scope).await?;
    canvas_policy::modules_facts::load_into(pool, &mut facts, module_ids, tag_ids).await?;
    Ok(ModPerm {
        facts,
        flags: crate::policy_flags::PolicyFlags::new(&app.flags),
        env: canvas_flags::Env {
            pool,
            registry: &app.flags,
            site_admin_id: Some(site_admin),
            domain_root_account_id: Some(ctx.domain_root_account.id),
            local: app.test_mode,
        },
        now: ctx.clock.now_naive(),
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    Read,
    Scored,
    Submitted,
}

/// Module items (`content_tags`) for the quiz and its assignment, with their modules.
pub(super) struct QuizModuleTags {
    tags: Vec<(i64, i64)>,
}

impl QuizModuleTags {
    pub(super) fn is_empty(&self) -> bool {
        self.tags.is_empty()
    }
}

/// Loads the quiz's module items, or falls back when a module could lock it.
pub(super) async fn load_unlockable(
    pool: &canvas_db::PgPool,
    quiz_id: i64,
    assignment_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<QuizModuleTags, Fallback> {
    let tags = canvas_db::quizzes_store::quiz_module_tags(pool, quiz_id, assignment_id).await?;
    if tags.is_empty() {
        return Ok(QuizModuleTags { tags });
    }
    let module_ids: Vec<i64> = mdb::uniq_i64(tags.iter().map(|t| t.1).collect::<Vec<i64>>());
    if canvas_db::quizzes_store::modules_can_lock(pool, &module_ids, now).await? {
        return Err(Fallback("quiz module item with module locks"));
    }
    Ok(QuizModuleTags { tags })
}

/// `quiz.context_module_action(user, action, points)` for every module item.
#[allow(clippy::too_many_arguments)]
pub(super) async fn run(
    ctx: &Ctx,
    tags: &QuizModuleTags,
    course_id: i64,
    assignment_id: Option<i64>,
    user_id: i64,
    action: Action,
    points: Option<f64>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    if tags.is_empty() {
        return Ok(());
    }
    let pool = ctx.app.db.default_pool();
    let course = mdb::find_course(pool, course_id)
        .await?
        .ok_or(Fallback("quiz module action course"))?;
    let module_ids: Vec<i64> = mdb::uniq_i64(tags.tags.iter().map(|t| t.1).collect::<Vec<i64>>());
    let tag_ids: Vec<i64> = tags.tags.iter().map(|t| t.0).collect();
    let mut perm = load_perm(ctx, course_id, user_id, &module_ids, &tag_ids).await?;
    // `return nil unless context.grants_right?(user, :participate_as_student)`
    let participates = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course_id)], Some(UserId(user_id)), "participate_as_student"))
        .await?;
    if !participates {
        return Ok(());
    }
    let (muted, points_possible) = match assignment_id {
        Some(aid) => canvas_db::quizzes_store::assignment_muted_points(pool, aid).await?,
        None => (false, None),
    };
    let modules = mdb::context_modules_by_ids(pool, &module_ids).await?;
    for &(tag_id, module_id) in &tags.tags {
        let Some(cm) = modules.iter().find(|m| m.id == module_id) else {
            continue;
        };
        let Some(prog) = progression::evaluate_for(pool, &mut perm, &course, cm, user_id, now).await?
        else {
            continue;
        };
        if prog.workflow_state == "locked" {
            continue;
        }
        // `completion_requirement_for(action, tag)`
        let reqs = mdb::parse_completion_requirements(cm.completion_requirements.as_deref())
            .map_err(|_| Fallback("completion_requirements yaml"))?;
        let Some(req) = reqs.iter().find(|r| {
            r.id == tag_id
                && match r.kind.as_str() {
                    "must_view" => action == Action::Read,
                    "must_submit" | "min_score" | "min_percentage" => {
                        matches!(action, Action::Scored | Action::Submitted)
                    }
                    _ => false,
                }
        }) else {
            continue;
        };
        let met = match req.kind.as_str() {
            "must_submit" => false,
            "min_score" => {
                points.is_some_and(|p| p >= req.min_score.unwrap_or(0.0)) && !muted
            }
            "min_percentage" => match points_possible.filter(|pp| *pp > 0.0) {
                Some(pp) => {
                    points.is_some_and(|p| p / pp * 100.0 >= req.min_percentage.unwrap_or(0.0))
                        && !muted
                }
                None => true,
            },
            _ => true,
        };
        let mut reqs_met = mdb::parse_requirements_met(prog.requirements_met.as_deref())
            .map_err(|_| Fallback("progression requirements_met yaml"))?;
        let as_met = RequirementMet {
            id: req.id,
            kind: req.kind.clone(),
            min_score: req.min_score,
            min_percentage: req.min_percentage,
        };
        let present = reqs_met.contains(&as_met);
        let changed = if !met {
            reqs_met.retain(|r| r != &as_met);
            true
        } else if !present {
            reqs_met.push(as_met);
            true
        } else {
            false
        };
        if !changed {
            continue;
        }
        let saved = canvas_db::quizzes_store::save_progression_requirements_met(
            pool,
            prog.id,
            &mdb::dump_requirements_met(&reqs_met),
            now,
        )
        .await?;
        mdb::touch_user(pool, user_id, now).await?;
        // `delay_if_production.evaluate!` runs inline outside production
        progression::evaluate_existing(pool, &mut perm, &course, cm, saved, now).await?;
    }
    Ok(())
}

/// The quiz's module items and, for a module that could lock it, the
/// `locked_for?` module lock (`context_module_tags.all? { locked_for? }`),
/// evaluating the user's progressions as Rails does. Unpublished modules and
/// ones waiting on `unlock_at` still go to Rails.
pub(super) async fn load_with_lock(
    ctx: &Ctx,
    course_id: i64,
    quiz_id: i64,
    assignment_id: Option<i64>,
    user_id: i64,
    now: NaiveDateTime,
    // `locked_for?(deep_check_if_needed: true)`, as show and the submissions API ask
    deep: bool,
) -> Result<(QuizModuleTags, Option<canvas_serializers::locked_for::LockInfo>), Fallback> {
    let pool = ctx.app.db.default_pool();
    let tags = canvas_db::quizzes_store::quiz_module_tags_positioned(pool, quiz_id, assignment_id).await?;
    let out = QuizModuleTags { tags: tags.iter().map(|t| (t.0, t.1)).collect() };
    if tags.is_empty() {
        return Ok((out, None));
    }
    let module_ids: Vec<i64> = mdb::uniq_i64(tags.iter().map(|t| t.1).collect::<Vec<i64>>());
    let modules = mdb::context_modules_by_ids(pool, &module_ids).await?;
    // `available_for?` is false for an unpublished module before any progression
    let unpublished: Vec<i64> = modules.iter().filter(|m| m.workflow_state != "active").map(|m| m.id).collect();
    let pending = modules.iter().any(|m| m.workflow_state == "active" && m.unlock_at.is_some_and(|u| u > now));
    if unpublished.is_empty() && !pending && !canvas_db::quizzes_store::modules_can_lock(pool, &module_ids, now).await? {
        return Ok((out, None));
    }
    let items: Vec<progression::ItemTag> = tags
        .iter()
        .map(|t| progression::ItemTag { tag_id: t.0, context_module_id: t.1, position: t.2 })
        .collect();
    // (`gated_tag_locks` skips the unpublished modules' tags, as `all?` does by finding them locked)
    // (a module waiting on `unlock_at` locks through the user's progression)
    let locks = progression::gated_tag_locks_including_pending(ctx, course_id, user_id, &items, deep).await?;
    let all_locked = items
        .iter()
        .all(|t| unpublished.contains(&t.context_module_id) || locks.get(&t.tag_id) == Some(&true));
    if !all_locked {
        return Ok((out, None));
    }
    let Some(cm) = modules.iter().find(|m| m.id == items[0].context_module_id) else {
        return Err(Fallback("quiz module lock module row"));
    };
    let lock = canvas_serializers::locked_for::LockInfo {
        asset_string: format!("quizzes:quiz_{quiz_id}"),
        unlock_at: None,
        lock_at: None,
        can_view: None,
        context_module: Some(canvas_serializers::locked_for::ContextModuleLock {
            id: cm.id,
            name: cm.name.clone(),
            context_type: cm.context_type.clone(),
            context_id: cm.context_id,
            workflow_state: cm.workflow_state.clone(),
            unlock_at: cm.unlock_at,
        }),
        manually_locked: None,
        missing_permission: None,
    };
    Ok((out, Some(lock)))
}
