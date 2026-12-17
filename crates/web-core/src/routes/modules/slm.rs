//! The part of `routes::modules::slm` other areas use; the rest is in
//! rust/crates/web-modules/src/routes/modules/slm.rs.

use crate::routes::assignments::slm;
use canvas_flags::{Env, Target};

use crate::api::{Call, Fallback};

/// The assignments to recompute after the writes, checked before them.
pub struct Recompute {
    pub assignment_ids: Vec<i64>,
    pub deprioritize: bool,
    pub test_mode: bool,
    pub checkpoints: bool,
    pub update_grades: bool,
}

impl Recompute {
    /// `None` without assignments. Outside test mode the recompute enqueues the
    /// delayed job. The inline path uses the same callbacks as assignments.
    pub async fn plan(call: &Call, course_id: i64, assignment_ids: Vec<i64>) -> Result<Option<Self>, Fallback> {
        if assignment_ids.is_empty() {
            return Ok(None);
        }
        if !call.ctx.app.test_mode {
            return Ok(Some(Self {
                assignment_ids,
                deprioritize: false,
                test_mode: false,
                checkpoints: false,
                update_grades: true,
            }));
        }
        let pool = call.ctx.app.db.default_pool();
        let checkpoints = slm::checkpoints(call, course_id, &assignment_ids).await?;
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
        Ok(Some(Self { assignment_ids, deprioritize, test_mode: true, checkpoints, update_grades: true }))
    }

    /// AssignmentOverride#update_cached_due_dates uses the default
    /// update_grades: false rather than the module callback's true.
    pub fn due_dates_only(self) -> Self {
        Self {
            update_grades: false,
            ..self
        }
    }

    /// The same plan for other assignments: a copy, checked through its
    /// source, which shares what the blockers read.
    pub fn retarget(self, assignment_ids: Vec<i64>) -> Self {
        Self { assignment_ids, ..self }
    }

    pub async fn run(self, call: &Call, course_id: i64, root_account_id: i64) -> Result<(), Fallback> {
        let pool = call.ctx.app.db.default_pool();
        let now = call.ctx.clock.now_naive();
        if !self.test_mode {
            let default_shard = canvas_db::default_shard_id(pool).await.map_err(Fallback::after_write)?;
            let shard_opt = canvas_jobs::ruby::shard_id_from_default(default_shard);
            let course_gid = canvas_db::shards::global_id(default_shard, course_id);
            let me = call.ctx.login.as_ref().map(|l| l.user.id);
            let (slm_job, slm_opts) = canvas_jobs::ruby::submission_lifecycle_manager_recompute_course(
                course_id,
                course_gid,
                self.assignment_ids.clone(),
                self.assignment_ids,
                self.update_grades,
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
        slm::recompute(
            pool,
            &slm::SlmRun {
                course_id,
                root_account_id,
                assignment_ids: &self.assignment_ids,
                update_grades: self.update_grades,
                deprioritize_nonactive: self.deprioritize,
                checkpoints: self.checkpoints,
                executing_user: call.ctx.login.as_ref().map(|l| l.user.id),
                late_policy: true,
            },
            now,
        )
        .await
    }
}
