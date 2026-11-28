//! `Checkpoints::DiscussionCheckpointCreatorService` for a checkpoint whose
//! dates are one "everyone" date (override dates aren't ported).

use canvas_db::assignment_versions as av;
use canvas_db::assignments_store as store;
use canvas_db::checkpoint_writes as cdb;
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::CourseId;
use chrono::NaiveDateTime;

use crate::api::{Call, Fallback};

use super::CwPerm;

pub(crate) const REPLY_TO_TOPIC: &str = "reply_to_topic";
pub(crate) const REPLY_TO_ENTRY: &str = "reply_to_entry";

/// One checkpoint of a graded topic.
pub(crate) struct CheckpointInput {
    pub tag: &'static str,
    pub points_possible: Option<f64>,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub replies_required: i32,
}

/// What would make the creator service do something the port doesn't:
/// broadcasts (`checkpoints_created`), and the lifecycle manager's edge cases.
pub(crate) async fn check_checkpoints_supported(pool: &canvas_db::PgPool, course_id: i64) -> Result<(), Fallback> {
    if canvas_db::graphql_wave7::has_any_notification(pool, &["Checkpoints Created"]).await? {
        return Err(Fallback("checkpoints created notification"));
    }
    if canvas_db::modules_rows::module_slm_blockers(pool, course_id, &[-1]).await? {
        return Err(Fallback("checkpoints SLM edge case"));
    }
    Ok(())
}

/// `DiscussionCheckpointCreatorService#call` after the parent and topic exist:
/// the topic's required replies, the checkpoint, the parent's unchanged
/// update, then `compute_due_dates_and_create_submissions` and the
/// after-commit aggregate.
pub(crate) async fn create_discussion_checkpoint(
    call: &Call,
    course_id: i64,
    root_account_id: i64,
    parent_id: i64,
    topic_id: i64,
    current_required_replies: i32,
    input: &CheckpointInput,
    now: NaiveDateTime,
) -> Result<i64, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    if input.tag == REPLY_TO_ENTRY && (current_required_replies <= 0 || current_required_replies != input.replies_required) {
        cdb::set_reply_to_entry_required_count(pool, topic_id, input.replies_required, now).await?;
    }
    // `infer_times`
    let due_at = input.due_at.map(super::fancy_midnight);
    let lock_at = input.lock_at.map(super::fancy_midnight);
    let (all_day, all_day_date) = super::all_day_interpretation(due_at, None, false, None);
    let lti = super::random_uuid_v4()?;
    let id = cdb::insert_checkpoint(
        pool,
        &cdb::NewCheckpoint {
            parent_id,
            tag: input.tag,
            points_possible: input.points_possible,
            due_at,
            unlock_at: input.unlock_at,
            lock_at,
            all_day,
            all_day_date,
            lti_context_id: &lti,
            now,
        },
    )
    .await?;
    let attrs = av::load_attrs(pool, id).await.map_err(|_| Fallback("checkpoint version yaml"))?;
    let mut tx = pool.begin().await?;
    av::insert_version(&mut tx, id, &attrs.new_record_version_yaml(), now).await?;
    tx.commit().await?;
    store::touch_assignment_group_of(pool, id, now).await?;
    store::create_default_post_policy(pool, course_id, id, root_account_id, now).await?;
    let published = cdb::assignment_workflow_state(pool, id).await?.as_deref() == Some("published");
    // `update_due_date_smart_alerts`: published and due later
    if let Some(d) = due_at.filter(|d| published && *d > now) {
        cdb::insert_due_date_smart_alert(pool, "SubAssignment", id, d, root_account_id, now).await?;
    }
    // `workflow_change_refresh_content_partication_counts` (the column default is "published")
    if !published {
        super::refresh_participation_counts(pool, course_id, 1, now).await?;
    }
    store::mark_course_progressions_outdated(pool, course_id).await?;
    if call.ctx.app.test_mode {
        let gscope = GroupScope { courses: vec![CourseId(course_id)], ..GroupScope::default() };
        let mut perm = CwPerm::load(call, &gscope, &CourseworkScope::default()).await?;
        let deprioritize = perm
            .ask(|p| p.feature_enabled(p.site_admin(), "deprioritize_section_overrides_for_nonactive_enrollments"))
            .await?;
        canvas_db::modules_rows::recompute_slm_for_module_assignments(
            pool,
            course_id,
            root_account_id,
            &[id, parent_id],
            deprioritize,
            now,
        )
        .await?;
    } else {
        super::enqueue_slm_recompute(pool, course_id, vec![id, parent_id], true, None, "rust:checkpoints#create", now).await?;
    }
    cdb::aggregate_checkpoint_parent(pool, parent_id).await?;
    Ok(id)
}
