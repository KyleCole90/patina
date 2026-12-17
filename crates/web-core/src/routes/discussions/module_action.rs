//! The part of `routes::discussions::module_action` other areas use; the rest is in
//! rust/crates/web-discussions/src/routes/discussions/module_action.rs.

use canvas_db::discussions_store as ddb;
use canvas_db::modules_rows as mdb;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};

use crate::api::Fallback;
use crate::routes::modules::{ModPerm, module_action::ActionEnv};
use crate::routes::modules::progression::{evaluate_existing, evaluate_for};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ModuleAction {
    Read,
    Contributed,
}

impl ModuleAction {
    /// `ContextModule#completion_requirement_for(action, tag)` types.
    pub fn requirement_kinds(self) -> &'static [&'static str] {
        match self {
            ModuleAction::Read => &["must_view"],
            ModuleAction::Contributed => &["must_view", "must_contribute"],
        }
    }
}

/// Runs `tag.context_module_action(user, action)` for each module tag of `contents`
/// (`DiscussionTopic#context_module_action` passes the topic's tags, then its assignment's).
pub async fn context_module_action(
    ctx: &crate::ctx::Ctx,
    course_id: i64,
    user_id: i64,
    contents: &[(&str, i64)],
    action: ModuleAction,
) -> Result<(), Fallback> {
    context_module_action_env(ctx.into(), course_id, user_id, contents, action).await
}

pub async fn context_module_action_env(
    ctx: ActionEnv<'_>,
    course_id: i64,
    user_id: i64,
    contents: &[(&str, i64)],
    action: ModuleAction,
) -> Result<(), Fallback> {
    let pool = ctx.app.db.default_pool();
    let tags = ddb::context_module_tags_for_contents(pool, contents).await?;
    if tags.is_empty() {
        return Ok(());
    }
    // the tag's context is the course (a foreign key), so it is always found
    let Some(course) = mdb::find_course(pool, course_id).await? else {
        return Ok(());
    };
    // Rails walks `context_module_tags` in the order the query returns them (as the
    // grading module actions do); each tag reloads its module, which an earlier pass
    // can have evaluated as a prerequisite
    for (tag_id, module_id) in tags {
        let Some(module_id) = module_id else { continue };
        update_for_env(ctx, &course, course_id, user_id, tag_id, module_id, action).await?;
    }
    Ok(())
}

/// `ContextModule#update_for(user, action, tag)` for one module item.
pub async fn update_for(
    ctx: &crate::ctx::Ctx,
    course: &mdb::CourseRow,
    course_id: i64,
    user_id: i64,
    tag_id: i64,
    module_id: i64,
    action: ModuleAction,
) -> Result<(), Fallback> {
    update_for_env(ctx.into(), course, course_id, user_id, tag_id, module_id, action).await
}

pub async fn update_for_env(
    ctx: ActionEnv<'_>,
    course: &mdb::CourseRow,
    course_id: i64,
    user_id: i64,
    tag_id: i64,
    module_id: i64,
    action: ModuleAction,
) -> Result<(), Fallback> {
    let pool = ctx.app.db.default_pool();
    let Some(cm) = mdb::context_modules_by_ids(pool, &[module_id]).await?.into_iter().next() else {
        return Ok(());
    };
    let scope = GroupScope {
        users: vec![UserId(user_id)],
        courses: vec![CourseId(course_id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load_env(ctx.app, ctx.clock, ctx.domain_root_account_id, scope, None, &[module_id], &[tag_id]).await?;
    let is_student = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course_id)], Some(UserId(user_id)), "participate_as_student"))
        .await?;
    if !is_student {
        return Ok(());
    }
    let now = ctx.clock.now_naive();
    let Some(prog) = evaluate_for(pool, &mut perm, course, &cm, user_id, now).await? else {
        return Ok(());
    };
    if prog.workflow_state == "locked" {
        return Ok(());
    }
    let reqs = mdb::parse_completion_requirements(cm.completion_requirements.as_deref()).map_err(crate::api::raised::stored_yaml)?;
    let Some(req) = reqs
        .iter()
        .find(|r| r.id == tag_id && action.requirement_kinds().contains(&r.kind.as_str()))
    else {
        return Ok(());
    };
    let mut met = mdb::parse_requirements_met(prog.requirements_met.as_deref()).map_err(crate::api::raised::stored_yaml)?;
    if met.iter().any(|m| m.id == req.id && m.kind == req.kind) {
        return Ok(());
    }
    met.push(mdb::RequirementMet { id: req.id, kind: req.kind.clone(), min_score: None, min_percentage: None });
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
    evaluate_existing(pool, &mut perm, course, &cm, updated, now).await?;
    Ok(())
}

/// The course a discussion context belongs to (`None` for an account group).
pub fn context_course_id(ctx: &super::ResolvedContext) -> Option<i64> {
    match ctx {
        super::ResolvedContext::Course(c) => Some(c.id),
        super::ResolvedContext::Group(g) => (g.context_type == "Course").then_some(g.context_id),
    }
}
