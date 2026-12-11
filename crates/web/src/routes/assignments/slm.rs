//! `SubmissionLifecycleManager.recompute` for the assignment routes
//! (`canvas_db::assignment_slm`), and its checkpoint flag.

use chrono::NaiveDateTime;

use crate::api::Fallback;

pub(super) use canvas_db::assignment_slm::SlmRun;

/// Runs after the caller's writes: any error answers Rails' 500.
pub(super) async fn recompute(pool: &canvas_db::PgPool, run: &SlmRun<'_>, now: NaiveDateTime) -> Result<(), Fallback> {
    canvas_db::assignment_slm::recompute(pool, run, now).await.map_err(Fallback::after_write)
}

/// `create_sub_assignment_submissions` and `checkpoints_parent?` for a
/// recompute of `ids`: a checkpointed parent among them and
/// `course.account.discussion_checkpoints_enabled?`. Read before any write.
pub(super) async fn checkpoints(call: &crate::api::Call, course_id: i64, ids: &[i64]) -> Result<bool, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let account_id = canvas_db::assignment_slm::checkpointed_parent_account(pool, course_id, ids).await?;
    let Some(account_id) = account_id else {
        return Ok(false);
    };
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let fenv = canvas_flags::Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let target = canvas_flags::Target::existing(&fenv, canvas_db::feature_flags::ContextRef::Account(account_id)).await?;
    Ok(fenv.feature_enabled(&target, "discussion_checkpoints").await?)
}
