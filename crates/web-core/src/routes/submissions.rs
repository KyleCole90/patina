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
pub use updates::{enqueue_repeat_submission_save_jobs, enqueue_submission_save_jobs};
use std::collections::HashSet;
use canvas_db::submissions_rows::CourseEnrollmentRow;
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

pub use crate::security_yml::assignment_key as sub_jwt_key;

/// Student enrollment scope filter matching `Course#student_enrollments`,
/// `Course#all_student_enrollments`, `Course#all_accepted_student_enrollments`, etc.
#[derive(Clone, Copy, Debug)]
pub enum StudentScopeKind {
    /// `student_enrollments` (`workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')`)
    Current,
    /// `all_student_enrollments` (`workflow_state <> 'deleted'`)
    All,
    /// `all_accepted_student_enrollments` with optional `inactive` / `completed` inclusion
    Accepted { include_inactive: bool, include_completed: bool },
}

/// Computes `Course#apply_enrollment_visibility(scope, viewer, section_ids)` in memory over
/// the course's non-deleted enrollments.
pub fn visible_student_enrollments<'a>(
    all_enrollments: &'a [CourseEnrollmentRow],
    viewer_id: i64,
    viewer_is_account_admin: bool,
    section_filter: Option<i64>,
    scope: StudentScopeKind,
) -> Vec<&'a CourseEnrollmentRow> {
    // 1. Determine viewer's visibility level in the course (`section_visibilities_for`).
    let viewer_enrolls: Vec<&CourseEnrollmentRow> = all_enrollments
        .iter()
        .filter(|e| {
            e.user_id == viewer_id
                && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive")
        })
        .collect();

    let visibility_limited = !viewer_enrolls.is_empty()
        && viewer_enrolls
            .iter()
            .all(|e| e.limit_privileges_to_course_section);

    let has_full_admin_enroll = viewer_enrolls.iter().any(|e| {
        matches!(
            e.kind.as_str(),
            "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment"
        ) && !e.limit_privileges_to_course_section
            && matches!(e.workflow_state.as_str(), "active" | "invited" | "creation_pending" | "completed")
    });
    let is_full = !visibility_limited && (viewer_is_account_admin || has_full_admin_enroll);

    let admin_sections: HashSet<i64> = viewer_enrolls
        .iter()
        .filter(|e| {
            matches!(
                e.kind.as_str(),
                "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment"
            ) && matches!(e.workflow_state.as_str(), "active" | "invited" | "creation_pending" | "completed")
        })
        .map(|e| e.course_section_id)
        .collect();

    let is_sections = visibility_limited && !admin_sections.is_empty();
    let has_student_view = viewer_enrolls
        .iter()
        .any(|e| e.kind == "StudentViewEnrollment");
    let non_admin_sections: HashSet<i64> = viewer_enrolls
        .iter()
        .filter(|e| e.limit_privileges_to_course_section)
        .map(|e| e.course_section_id)
        .collect();
    let any_unlimited = viewer_enrolls
        .iter()
        .any(|e| !e.limit_privileges_to_course_section);
    let only_observer = !is_full
        && !is_sections
        && !viewer_enrolls.is_empty()
        && viewer_enrolls
            .iter()
            .all(|e| e.kind == "ObserverEnrollment");
    let observed_ids: HashSet<i64> = viewer_enrolls
        .iter()
        .filter_map(|e| e.associated_user_id)
        .collect();

    let mut out = Vec::new();
    for e in all_enrollments {
        // Must be student enrollment type
        if !matches!(e.kind.as_str(), "StudentEnrollment" | "StudentViewEnrollment") {
            continue;
        }
        // Scope filter
        match scope {
            StudentScopeKind::Current => {
                if matches!(
                    e.workflow_state.as_str(),
                    "rejected" | "completed" | "deleted" | "inactive"
                ) {
                    continue;
                }
            }
            StudentScopeKind::All => {
                if e.workflow_state == "deleted" {
                    continue;
                }
            }
            StudentScopeKind::Accepted {
                include_inactive,
                include_completed,
            } => {
                if matches!(e.workflow_state.as_str(), "rejected" | "deleted") {
                    continue;
                }
                if !include_inactive && e.workflow_state == "inactive" {
                    continue;
                }
                if !include_completed && e.workflow_state == "completed" {
                    continue;
                }
                // `apply_enrollment_visibility` drops inactive/completed unless `:full` or `:sections`
                if include_inactive && !(is_full || is_sections) && e.workflow_state == "inactive" {
                    continue;
                }
                if include_completed && !(is_full || is_sections) && e.workflow_state == "completed"
                {
                    continue;
                }
            }
        }
        // Section route filter
        if let Some(sec_id) = section_filter {
            if e.course_section_id != sec_id {
                continue;
            }
        }
        // StudentViewEnrollment visibility
        if e.kind == "StudentViewEnrollment" && !(is_full || is_sections || has_student_view) {
            continue;
        }
        // Section-limited & observer visibility
        if is_full {
            out.push(e);
        } else if is_sections {
            if admin_sections.contains(&e.course_section_id) {
                out.push(e);
            }
        } else if only_observer {
            if e.user_id == viewer_id || observed_ids.contains(&e.user_id) {
                out.push(e);
            }
        } else if !any_unlimited && !non_admin_sections.is_empty() {
            if non_admin_sections.contains(&e.course_section_id) {
                out.push(e);
            }
        } else {
            out.push(e);
        }
    }
    out
}
