//! The part of `routes::quizzes::show_page` other areas use; the rest is in
//! rust/crates/web-quizzes/src/routes/quizzes/show_page.rs.

use std::fmt::Write as _;
use std::hash::{BuildHasher, Hasher};
use canvas_db::feature_flags::ContextRef;
use canvas_db::page_env_store as penv;
use canvas_flags::{Env as FlagEnv, Target};
use serde_json::{Map, Value, json};
use crate::api::Fallback;
use crate::page::{CourseShell, Req, Shell};

pub use crate::page::dates::{date as date_string_local, event as datetime_string_local};

/// `enhanced_rubrics_assignments_js_env(@assignment)` for the quiz's
/// assignment, then `enhanced_rubrics_context_js_env(assignment)`: a quiz
/// isn't a self-assessment type (nor is a discussion topic's).
pub async fn insert_enhanced_rubrics_env(
    req: &Req,
    shell: &Shell,
    ctx: &CourseShell,
    fenv: &FlagEnv<'_>,
    course_env: &penv::CourseEnvRow,
    aid: i64,
    env: &mut Map<String, Value>,
) -> Result<(), Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let course_id = ctx.course.id;
    let Some(a_row) = canvas_db::serializer_assignment_rows::assignments(pool, &[aid]).await?.into_iter().next() else {
        return Ok(());
    };
    let course_target = Target::existing(fenv, ContextRef::Course(course_id)).await?;
    let root_target = Target::existing(fenv, ContextRef::Account(course_env.root_account_id)).await?;
    let active = crate::routes::assignments::rubric_views::load_active_rubric(req, shell, pool, ctx, course_id, aid).await?;
    env.insert("ASSIGNMENT_ID".into(), json!(aid));
    let ai_rubrics = fenv.feature_enabled(&course_target, "ai_rubrics").await?;
    crate::routes::assignments::rubric_views::insert_enhanced_rubrics_env(
        env,
        pool,
        &a_row,
        active.as_ref(),
        req.ctx.clock.now_naive(),
        ai_rubrics,
        false,
    )
    .await?;
    let mastery_scales = fenv.feature_enabled(&root_target, "account_level_mastery_scales").await?;
    env.insert("ACCOUNT_LEVEL_MASTERY_SCALES".into(), json!(mastery_scales));
    // a new COURSE_ID lands right after the mastery flag, as in Ruby's hash
    if let Some(v) = env.get_mut("COURSE_ID") {
        *v = json!(course_id);
    } else {
        let at = env.keys().position(|k| k == "ACCOUNT_LEVEL_MASTERY_SCALES").map_or(env.len(), |i| i + 1);
        env.shift_insert(at, "COURSE_ID".into(), json!(course_id));
    }
    let root_group = super::question_banks::root_outcome_group_json(
        req,
        "Course",
        course_id,
        course_env.name.as_deref().unwrap_or(""),
        course_env.root_account_id,
        ctx.can("manage_outcomes"),
    )
    .await?;
    env.insert("ROOT_OUTCOME_GROUP".into(), root_group);
    Ok(())
}
