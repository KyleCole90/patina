//! The part of `routes::submissions` other areas use; the rest is in
//! rust/crates/web-submissions/src/routes/submissions.rs.

pub mod canvadoc_links;
pub mod checkpoints;
pub mod files_and_comments;
pub mod pending;
pub mod previews;
pub mod reads;
pub mod turnitin_resubmit;
pub use previews::assignment_attributes_json;
pub use reads::{render_submissions_batch, render_submissions_batch_as};
pub mod updates;
pub use updates::ensure_provisional_grade;
pub use files_and_comments::{ZipSource, submission_zip, zip_attachment_json};

pub use pending::{Pending, PendingContext, create_pending_intent, find_assignment as pending_assignment};
pub use updates::enqueue_submission_save_jobs;
use canvas_flags::Env;
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Facts;
use canvas_policy::files_facts::{FilesScope, load_files};
use canvas_policy::ids::AccountId;
use crate::api::{Call, Fallback};
use crate::policy_flags::PolicyFlags;

pub fn value_to_boolean(raw: Option<&str>) -> bool {
    match raw.map(str::trim) {
        Some(s) => matches!(
            s.to_ascii_lowercase().as_str(),
            "1" | "true" | "t" | "yes" | "y" | "on"
        ),
        None => false,
    }
}

pub fn has_str(list: &[String], name: &str) -> bool {
    list.iter().any(|s| s == name)
}

/// Policy loader with coursework + files facts for submission endpoints.
pub struct SubPerm<'a> {
    pub facts: Facts,
    pub flags: PolicyFlags<'a>,
    pub env: Env<'a>,
    pub now: chrono::NaiveDateTime,
}

impl<'a> SubPerm<'a> {
    pub async fn load(
        call: &'a Call,
        scope: &GroupScope,
        cw: &CourseworkScope,
        files: Option<&FilesScope>,
    ) -> Result<SubPerm<'a>, Fallback> {
        let app = &call.ctx.app;
        let pool = app.db.default_pool();
        let site_admin = crate::site_admin::id(&call.ctx).await?;
        let mut scope = scope.clone();
        scope
            .accounts
            .extend([AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)]);
        let mut facts = load_groups(pool, &scope).await?;
        coursework_facts::load(pool, &mut facts, cw).await?;
        if let Some(fs) = files {
            facts.files = load_files(pool, fs).await?.files;
        }
        Ok(SubPerm {
            facts,
            flags: PolicyFlags::new(&app.flags),
            env: Env {
                pool,
                registry: &app.flags,
                site_admin_id: Some(site_admin),
                domain_root_account_id: Some(call.ctx.domain_root_account.id),
                local: app.test_mode,
            },
            now: call.ctx.clock.now_naive(),
        })
    }

    pub async fn ask<T>(&mut self, mut ask: impl FnMut(&Policy) -> T) -> Result<T, Fallback> {
        let (facts, now) = (&self.facts, self.now);
        Ok(self
            .flags
            .settle(&self.env, |features| ask(&Policy::new(facts, features, now)))
            .await?)
    }

    pub async fn course_feature_enabled(
        &self,
        course_id: i64,
        feature: &str,
    ) -> Result<bool, Fallback> {
        let Some(target) =
            canvas_flags::Target::load(&self.env, canvas_db::feature_flags::ContextRef::Course(course_id))
                .await?
        else {
            return Ok(false);
        };
        Ok(self.env.feature_enabled(&target, feature).await?)
    }

    pub async fn account_feature_enabled(
        &self,
        account_id: i64,
        feature: &str,
    ) -> Result<bool, Fallback> {
        let Some(target) =
            canvas_flags::Target::load(&self.env, canvas_db::feature_flags::ContextRef::Account(account_id))
                .await?
        else {
            return Ok(false);
        };
        Ok(self.env.feature_enabled(&target, feature).await?)
    }
}

pub fn sub_encryption_key(call: &Call) -> Result<&str, Fallback> {
    Ok(call.ctx.app.encryption_keys.current())
}

pub use crate::security_yml::jwt_encryption_key as sub_jwt_key;
