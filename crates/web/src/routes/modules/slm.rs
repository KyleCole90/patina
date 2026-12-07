//! `ContentTag#update_module_item_submissions` and the module destroy's
//! `SubmissionLifecycleManager.recompute(..., update_grades: true)` when a
//! graded item enters or leaves a module with active overrides, run inline
//! as test mode's `delay_if_production` does.

use canvas_db::modules_rows as mdb;
use canvas_flags::{Env, Target};

use crate::api::{Call, Fallback};

/// The assignments to recompute after the writes, checked before them.
pub(super) struct Recompute {
    assignment_ids: Vec<i64>,
    deprioritize: bool,
}

impl Recompute {
    /// `None` without assignments. Outside test mode the recompute is a job,
    /// and [`mdb::module_slm_blockers`] names what the inline port doesn't
    /// cover; both go to Rails before anything is written.
    pub(super) async fn plan(call: &Call, course_id: i64, assignment_ids: Vec<i64>) -> Result<Option<Self>, Fallback> {
        if assignment_ids.is_empty() {
            return Ok(None);
        }
        if !call.ctx.app.test_mode {
            return Err(Fallback("module item SubmissionLifecycleManager job"));
        }
        let pool = call.ctx.app.db.default_pool();
        if mdb::module_slm_blockers(pool, course_id, &assignment_ids).await? {
            return Err(Fallback("module item SubmissionLifecycleManager edge case"));
        }
        let site_admin = crate::site_admin::id(&call.ctx).await?;
        let env = Env {
            pool,
            registry: &call.ctx.app.flags,
            site_admin_id: Some(site_admin),
            domain_root_account_id: Some(call.ctx.domain_root_account.id),
            local: true,
        };
        let target = Target::account(&env, site_admin).await?;
        let deprioritize = env.feature_enabled(&target, "deprioritize_section_overrides_for_nonactive_enrollments").await?;
        Ok(Some(Self { assignment_ids, deprioritize }))
    }

    /// The same plan for other assignments: a copy, checked through its
    /// source, which shares what the blockers read.
    pub(super) fn retarget(self, assignment_ids: Vec<i64>) -> Self {
        Self { assignment_ids, ..self }
    }

    pub(super) async fn run(self, call: &Call, course_id: i64, root_account_id: i64) -> Result<(), Fallback> {
        let pool = call.ctx.app.db.default_pool();
        let now = call.ctx.clock.now_naive();
        mdb::recompute_slm_for_module_assignments(pool, course_id, root_account_id, &self.assignment_ids, self.deprioritize, now)
            .await
            .map_err(Fallback::after_write)
    }
}

/// `content.assignment` for a graded item, as one recompute plan: `None`
/// when the item has none.
pub(super) async fn plan_item(call: &Call, course_id: i64, content_type: &str, content_id: i64) -> Result<Option<Recompute>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let ids = mdb::item_assignment_id(pool, content_type, content_id).await?.into_iter().collect();
    Recompute::plan(call, course_id, ids).await
}
