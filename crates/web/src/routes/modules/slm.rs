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
    test_mode: bool,
}

impl Recompute {
    /// `None` without assignments. Outside test mode the recompute enqueues the
    /// delayed job; in test mode [`mdb::module_slm_blockers`] names what the
    /// inline port doesn't cover.
    pub(super) async fn plan(call: &Call, course_id: i64, assignment_ids: Vec<i64>) -> Result<Option<Self>, Fallback> {
        if assignment_ids.is_empty() {
            return Ok(None);
        }
        if !call.ctx.app.test_mode {
            return Ok(Some(Self { assignment_ids, deprioritize: false, test_mode: false }));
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
        Ok(Some(Self { assignment_ids, deprioritize, test_mode: true }))
    }

    /// The same plan for other assignments: a copy, checked through its
    /// source, which shares what the blockers read.
    pub(super) fn retarget(self, assignment_ids: Vec<i64>) -> Self {
        Self { assignment_ids, ..self }
    }

    pub(super) async fn run(self, call: &Call, course_id: i64, root_account_id: i64) -> Result<(), Fallback> {
        let pool = call.ctx.app.db.default_pool();
        let now = call.ctx.clock.now_naive();
        if !self.test_mode {
            let default_shard = canvas_db::default_shard_id(pool).await.map_err(Fallback::after_write)?;
            let shard_opt = canvas_jobs::ruby::shard_id_from_default(default_shard);
            let course_gid = default_shard * 10_000_000_000_000 + course_id;
            let me = call.ctx.login.as_ref().map(|l| l.user.id);
            let (slm_job, slm_opts) = canvas_jobs::ruby::submission_lifecycle_manager_recompute_course(
                course_id,
                course_gid,
                self.assignment_ids.clone(),
                self.assignment_ids,
                true,
                me,
                "rust:modules:slm",
                true,
                shard_opt,
            );
            let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
            canvas_jobs::ruby::enqueue(&mut conn, &slm_job, &slm_opts, now)
                .await
                .map_err(Fallback::after_write)?;
            return Ok(());
        }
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
