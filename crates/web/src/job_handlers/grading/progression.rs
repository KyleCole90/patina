//! Deferred progression evaluation reuses the module engine, including
//! dependent invalidation. Rails compares the optional argument's id.
use super::{ActionEnv, Call, Clock, Env, JobError, R, modules};
use canvas_policy::{
    enrollment_facts::GroupScope,
    ids::{CourseId, UserId},
};
use canvas_web_core::routes::modules::progression::evaluate_progression;

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let R::ActiveRecord { id, class } = &call.receiver else {
        return Err(JobError::new("Expected progression receiver"));
    };
    let skip = match call.args.as_slice() {
        [] | [R::Nil] => None,
        [R::ActiveRecord { id, .. }] => Some(*id),
        _ => return Err(JobError::new("Expected an optional prerequisite")),
    };
    let pool = env.pool;
    let prog: modules::ProgressionRow =
        sqlx::query_as("SELECT * FROM public.context_module_progressions WHERE id=$1")
            .bind(id)
            .fetch_optional(pool)
            .await?
            .ok_or_else(|| JobError::not_found(class))?;
    let mid = prog
        .context_module_id
        .ok_or_else(|| JobError::not_found("ContextModule"))?;
    let uid = prog.user_id.ok_or_else(|| JobError::not_found("User"))?;
    let cm = modules::context_modules_by_ids(pool, &[mid])
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| JobError::not_found("ContextModule"))?;
    let course = modules::find_course(pool, cm.context_id)
        .await?
        .ok_or_else(|| JobError::not_found("Course"))?;
    let clock = Clock::Frozen(env.now().and_utc());
    let ctx = ActionEnv {
        app: super::super::app(),
        clock: &clock,
        domain_root_account_id: course.root_account_id,
    };
    let scope = GroupScope {
        users: vec![UserId(uid)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ctx
        .perm(scope, &[mid])
        .await
        .map_err(|e| JobError::new(e.0))?;
    evaluate_progression(pool, &mut perm, &course, &cm, prog, skip, env.now())
        .await
        .map_err(|e| JobError::new(e.0))?;
    Ok(())
}
