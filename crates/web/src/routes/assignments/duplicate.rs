//! `AbstractAssignment#duplicate`, for the callers that copy an assignment along
//! with what it belongs to (a wiki page's `duplicate`). The clone keeps every
//! column but the ones `duplicate` resets; the new row then gets what its first
//! save does: a default post policy, version 1, submissions and the participation
//! count refresh. Cases with side tables `duplicate` also copies stay on Rails.

use chrono::NaiveDateTime;

use crate::api::{Call, Fallback};
use canvas_db::assignment_versions as av;

/// `assignment.duplicate(copy_title:, duplicate_wiki_page: false)` for `src_id` in
/// `course_id`; returns the new assignment's id. Checks run before any write.
pub(crate) async fn duplicate_assignment(
    call: &Call,
    course_id: i64,
    root_account_id: i64,
    src_id: i64,
    copy_title: &str,
    now: NaiveDateTime,
) -> Result<i64, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    if let Some(why) = canvas_db::assignments_store::duplicate_unsupported(pool, src_id).await? {
        return Err(Fallback(why));
    }
    let has_students = canvas_db::assignments_store::course_has_student_enrollments(pool, course_id).await?;
    let deprioritize = if has_students && call.ctx.app.test_mode {
        if canvas_db::modules_rows::module_slm_blockers(pool, course_id, &[-1]).await? {
            return Err(Fallback("assignment duplicate test_mode sync SLM edge case"));
        }
        let gscope = canvas_policy::enrollment_facts::GroupScope {
            courses: vec![canvas_policy::ids::CourseId(course_id)],
            ..Default::default()
        };
        let mut perm = super::CwPerm::load(call, &gscope, &canvas_policy::coursework_facts::CourseworkScope::default()).await?;
        perm.ask(|p| p.feature_enabled(p.site_admin(), "deprioritize_section_overrides_for_nonactive_enrollments")).await?
    } else {
        false
    };

    let new_id = canvas_db::assignments_store::insert_duplicate_assignment(pool, src_id, copy_title, now).await?;
    canvas_db::assignments_store::create_default_post_policy(pool, course_id, new_id, root_account_id, now).await?;
    // version 1: a new record's yaml (`created_at` and `updated_at` one `Time`)
    let attrs = av::load_attrs(pool, new_id).await.map_err(|_| Fallback("assignment duplicate version yaml"))?;
    let mut tx = pool.begin().await?;
    av::insert_version(&mut tx, new_id, &attrs.new_record_version_yaml(), now).await?;
    tx.commit().await?;
    // `update_cached_due_dates` on a new record
    if has_students && call.ctx.app.test_mode {
        canvas_db::modules_rows::recompute_slm_for_module_assignments(pool, course_id, root_account_id, &[new_id], deprioritize, now).await?;
    } else if has_students {
        super::enqueue_slm_recompute(pool, course_id, vec![new_id], false, call.ctx.login.as_ref().map(|l| l.user.id), "rust:assignment#duplicate", now).await?;
    }
    // the copy is unpublished: `workflow_change_refresh_content_partication_counts`
    super::refresh_participation_counts(pool, course_id, 1, now).await?;
    Ok(new_id)
}
