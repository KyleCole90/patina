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

/// `DiscussionCheckpointUpdaterService#call` for a checkpoint with no
/// overrides and one "everyone" date: only the attributes that changed are
/// assigned (`checkpoint_attributes_for_update`), then saved and versioned.
pub(crate) async fn update_discussion_checkpoint(
    call: &Call,
    course_id: i64,
    root_account_id: i64,
    parent_id: i64,
    topic_id: i64,
    current_required_replies: i32,
    input: &CheckpointInput,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    if input.tag == REPLY_TO_ENTRY && (current_required_replies <= 0 || current_required_replies != input.replies_required) {
        cdb::set_reply_to_entry_required_count(pool, topic_id, input.replies_required, now).await?;
    }
    let c = cdb::checkpoint_pair(pool, parent_id, input.tag)
        .await?
        .ok_or(Fallback("checkpoint update missing checkpoint"))?;
    // `attribute_changed?`: blank equals blank
    let blank_s = |v: &Option<String>| v.as_deref().is_none_or(|s| s.trim().is_empty());
    let differs_s = |a: &Option<String>, b: &Option<String>| a != b && !(blank_s(a) && blank_s(b));
    let secs = |t: Option<NaiveDateTime>| t.map(|t| t.and_utc().timestamp());
    let due_at = input.due_at.map(super::fancy_midnight);
    let lock_at = input.lock_at.map(super::fancy_midnight);
    let mut ch = cdb::CheckpointChanges::default();
    let mut lead: Vec<&str> = vec!["parent_assignment_id"];
    if c.c_assignment_group_id != c.p_assignment_group_id {
        ch.assignment_group_id = Some(c.p_assignment_group_id);
        lead.push("assignment_group_id");
    }
    if differs_s(&c.c_description, &c.p_description) {
        ch.description = Some(c.p_description.clone());
        lead.push("description");
    }
    if c.c_grade_group_students_individually.unwrap_or(false) != c.p_grade_group_students_individually.unwrap_or(false) {
        ch.grade_group_students_individually = Some(c.p_grade_group_students_individually);
        lead.push("grade_group_students_individually");
    }
    if differs_s(&c.c_grading_type, &c.p_grading_type) {
        ch.grading_type = Some(c.p_grading_type.clone());
        lead.push("grading_type");
    }
    if c.c_grading_standard_id != c.p_grading_standard_id {
        ch.grading_standard_id = Some(c.p_grading_standard_id);
        lead.push("grading_standard_id");
    }
    if c.c_group_category_id != c.p_group_category_id {
        ch.group_category_id = Some(c.p_group_category_id);
        lead.push("group_category_id");
    }
    if c.c_position != c.p_position {
        ch.position = Some(c.p_position);
        lead.push("position");
    }
    if differs_s(&c.c_submission_types, &c.p_submission_types) {
        ch.submission_types = Some(c.p_submission_types.clone());
        lead.push("submission_types");
    }
    if differs_s(&c.c_title, &c.p_title) {
        ch.title = Some(c.p_title.clone());
        lead.push("title");
    }
    if c.c_workflow_state != c.p_workflow_state {
        ch.workflow_state = Some(c.p_workflow_state.clone());
        lead.push("workflow_state");
    }
    if secs(c.unlock_at) != secs(input.unlock_at) {
        ch.unlock_at = Some(input.unlock_at);
        lead.push("unlock_at");
    }
    if secs(c.lock_at) != secs(lock_at) {
        ch.lock_at = Some(lock_at);
        lead.push("lock_at");
    }
    let points_changed = input.points_possible.is_some() && input.points_possible != c.points_possible;
    if points_changed {
        ch.points_possible = Some(input.points_possible);
        lead.push("points_possible");
    }
    let due_changed = secs(c.due_at) != secs(due_at);
    if due_changed {
        let (all_day, all_day_date) = super::all_day_interpretation(due_at, c.due_at, c.all_day, c.all_day_date);
        ch.due_at = Some((due_at, all_day, all_day_date));
        lead.push("due_at");
    }
    if c.only_visible_to_overrides {
        ch.only_visible_to_overrides = Some(false);
        lead.push("only_visible_to_overrides");
    }
    let changed = lead.len() > 1;
    if changed {
        cdb::update_checkpoint(pool, c.id, &ch, now).await?;
        let attrs = av::load_attrs(pool, c.id).await.map_err(|_| Fallback("checkpoint version yaml"))?;
        let mut tx = pool.begin().await?;
        av::insert_version(&mut tx, c.id, &attrs.version_yaml(&lead), now).await?;
        tx.commit().await?;
        store::touch_assignment_group_of(pool, c.id, now).await?;
    }
    // `update_submissions_later`
    if points_changed && call.ctx.app.test_mode {
        let post_manually = store::assignment_post_manually(pool, course_id, c.id).await?;
        for sid in store::assignment_submission_ids(pool, c.id).await? {
            canvas_db::submissions_grading::resave_submission(pool, sid, post_manually, true, "MISSING", now)
                .await
                .map_err(|_| Fallback("checkpoint submission re-save"))?;
        }
    } else if points_changed {
        return Err(Fallback("checkpoint points re-save job"));
    }
    let workflow = ch.workflow_state.clone().unwrap_or_else(|| c.c_workflow_state.clone());
    if due_changed {
        match (c.smart_alert_id, due_at.filter(|d| workflow == "published" && *d > now)) {
            (Some(alert), d) => cdb::update_smart_alert(pool, alert, d, now).await?,
            (None, Some(d)) => cdb::insert_due_date_smart_alert(pool, "SubAssignment", c.id, d, root_account_id, now).await?,
            (None, None) => {}
        }
    }
    if due_changed || ch.workflow_state.is_some() || ch.only_visible_to_overrides.is_some() {
        store::mark_course_progressions_outdated(pool, course_id).await?;
    }
    recompute_checkpoint_due_dates(call, course_id, root_account_id, c.id, parent_id, now).await
}

/// `compute_due_dates_and_create_submissions`: SubmissionLifecycleManager for
/// the checkpoint and its parent (inline in test mode).
async fn recompute_checkpoint_due_dates(
    call: &Call,
    course_id: i64,
    root_account_id: i64,
    checkpoint_id: i64,
    parent_id: i64,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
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
            &[checkpoint_id, parent_id],
            deprioritize,
            now,
        )
        .await?;
    } else {
        super::enqueue_slm_recompute(pool, course_id, vec![checkpoint_id, parent_id], true, None, "rust:checkpoints#update", now)
            .await?;
    }
    Ok(())
}

/// Pre-write checks for [`update_discussion_checkpoint`]: both checkpoints
/// exist without overrides, and the parent is the plain checkpointed parent.
pub(crate) async fn check_checkpoint_update_supported(
    pool: &canvas_db::PgPool,
    course_id: i64,
    parent_id: i64,
    inputs: &[CheckpointInput],
    test_mode: bool,
) -> Result<(), Fallback> {
    check_checkpoints_supported(pool, course_id).await?;
    for i in inputs {
        let c = cdb::checkpoint_pair(pool, parent_id, i.tag)
            .await?
            .ok_or(Fallback("checkpoint update creates a checkpoint"))?;
        if c.has_active_overrides {
            return Err(Fallback("checkpoint update with overrides"));
        }
        if !test_mode && i.points_possible.is_some() && i.points_possible != c.points_possible {
            return Err(Fallback("checkpoint points re-save job"));
        }
    }
    Ok(())
}
