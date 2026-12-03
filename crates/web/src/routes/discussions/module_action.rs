//! `ContentTag#context_module_action(user, action)` for the module items of a topic or
//! page: `ContextModule#update_for` evaluates the user's progression and, when the tag
//! has a matching completion requirement, marks it met and re-evaluates.

use canvas_db::discussions_store as ddb;
use canvas_db::modules_rows as mdb;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};

use crate::api::Fallback;
use crate::routes::modules::ModPerm;
use crate::routes::modules::progression::{evaluate_existing, evaluate_for};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModuleAction {
    Read,
    Contributed,
}

impl ModuleAction {
    /// `ContextModule#completion_requirement_for(action, tag)` types.
    fn requirement_kinds(self) -> &'static [&'static str] {
        match self {
            ModuleAction::Read => &["must_view"],
            ModuleAction::Contributed => &["must_view", "must_contribute"],
        }
    }
}

/// Runs `tag.context_module_action(user, action)` for each module tag of `contents`
/// (`DiscussionTopic#context_module_action` passes the topic's tags, then its assignment's).
pub(crate) async fn context_module_action(
    ctx: &crate::ctx::Ctx,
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
    if tags.len() > 1 {
        // Rails walks `context_module_tags` with no ORDER BY; each pass can evaluate the
        // other's module as a prerequisite.
        return Err(Fallback("context_module_action multiple module items"));
    }
    let (tag_id, Some(module_id)) = tags[0] else {
        return Ok(());
    };
    let course = mdb::find_course(pool, course_id).await?.ok_or(Fallback("context_module_action course"))?;
    let Some(cm) = mdb::context_modules_by_ids(pool, &[module_id]).await?.into_iter().next() else {
        return Ok(());
    };
    let scope = GroupScope {
        users: vec![UserId(user_id)],
        courses: vec![CourseId(course_id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load_ctx(ctx, scope, None, &[module_id], &[tag_id]).await?;
    let is_student = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course_id)], Some(UserId(user_id)), "participate_as_student"))
        .await?;
    if !is_student {
        return Ok(());
    }
    let now = ctx.clock.now_naive();
    let Some(prog) = evaluate_for(pool, &mut perm, &course, &cm, user_id, now).await? else {
        return Ok(());
    };
    if prog.workflow_state == "locked" {
        return Ok(());
    }
    let reqs = mdb::parse_completion_requirements(cm.completion_requirements.as_deref())
        .map_err(|_| Fallback("completion_requirements yaml"))?;
    let Some(req) = reqs
        .iter()
        .find(|r| r.id == tag_id && action.requirement_kinds().contains(&r.kind.as_str()))
    else {
        return Ok(());
    };
    let mut met = mdb::parse_requirements_met(prog.requirements_met.as_deref())
        .map_err(|_| Fallback("progression requirements_met yaml"))?;
    if met.iter().any(|m| m.id == req.id && m.kind == req.kind) {
        return Ok(());
    }
    met.push(mdb::RequirementMet { id: req.id, kind: req.kind.clone(), min_score: None, min_percentage: None });
    let inc = mdb::parse_incomplete_requirements(prog.incomplete_requirements.as_deref())
        .map_err(|_| Fallback("progression incomplete_requirements yaml"))?;
    // write-safety: outdated progression re-evaluated; Rails' rerun finds it current
    let updated = mdb::update_progression_requirements_outdated(
        pool,
        prog.id,
        &mdb::dump_requirements_met(&met),
        &mdb::dump_incomplete_requirements(&inc),
        now,
    )
    .await?;
    evaluate_existing(pool, &mut perm, &course, &cm, updated, now).await?;
    Ok(())
}

/// `DiscussionTopic#context_module_action(user, action)`: a child topic defers to its
/// root; a graded topic adds its assignment's module items. `course_id` is the course
/// the topic (or its group) belongs to.
pub(crate) async fn topic_module_action(
    ctx: &crate::ctx::Ctx,
    course_id: i64,
    user_id: i64,
    topic: &ddb::TopicRow,
    action: ModuleAction,
) -> Result<(), Fallback> {
    let pool = ctx.app.db.default_pool();
    let (topic_id, assignment_id) = match topic.root_topic_id {
        Some(rt) => {
            let root = ddb::find_topic(pool, "Course", course_id, rt, false)
                .await?
                .ok_or(Fallback("context_module_action root topic"))?;
            (root.id, root.assignment_id)
        }
        None => (topic.id, topic.assignment_id),
    };
    let mut contents = vec![("DiscussionTopic", topic_id)];
    contents.extend(assignment_id.map(|a| ("Assignment", a)));
    context_module_action(ctx, course_id, user_id, &contents, action).await
}

/// The course a discussion context belongs to (`None` for an account group).
pub(crate) fn context_course_id(ctx: &super::ResolvedContext) -> Option<i64> {
    match ctx {
        super::ResolvedContext::Course(c) => Some(c.id),
        super::ResolvedContext::Group(g) => (g.context_type == "Course").then_some(g.context_id),
    }
}
