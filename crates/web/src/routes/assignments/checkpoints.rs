//! `Checkpoints::DiscussionCheckpointCreatorService` and `UpdaterService`,
//! with the `DateOverride*Service`s for ADHOC, section and course dates.

use canvas_db::assignment_versions as av;
use canvas_db::assignments_store as store;
use canvas_db::checkpoint_writes as cdb;
use canvas_db::notify_store as ns;
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::CourseId;
use chrono::NaiveDateTime;

use crate::api::{Call, Fallback};

use super::CwPerm;

pub(crate) const REPLY_TO_TOPIC: &str = "reply_to_topic";
pub(crate) const REPLY_TO_ENTRY: &str = "reply_to_entry";

/// Assignment#sync_sub_assignments saves grading changes immediately.
/// Assignment#sync_sub_assignments_after_commit saves availability changes
/// separately. Both set saved_by to :parent_assignment to prevent recursion.
pub(super) async fn sync_from_parent(
    pool: &canvas_db::PgPool,
    parent: &store::AssignmentWriteMeta,
    state: &str,
    grading: &str,
    unlock_at: Option<NaiveDateTime>,
    lock_at: Option<NaiveDateTime>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let save_state = state != parent.workflow_state;
    let save_grading = grading != parent.grading_type.as_deref().unwrap_or("points");
    let save_unlock = unlock_at != parent.unlock_at;
    let save_lock = lock_at != parent.lock_at;
    if !(save_state || save_grading || save_unlock || save_lock) {
        return Ok(());
    }
    let mut dates = Vec::new();
    for tag in [REPLY_TO_TOPIC, REPLY_TO_ENTRY] {
        let Some(c) = cdb::checkpoint_pair(pool, parent.id, tag).await? else {
            continue;
        };
        let mut changes = cdb::CheckpointChanges::default();
        let mut lead = vec!["parent_assignment_id"];
        if save_state && c.c_workflow_state != state {
            changes.workflow_state = Some(state.to_owned());
            lead.push("workflow_state");
        }
        if save_grading && c.c_grading_type.as_deref() != Some(grading) {
            changes.grading_type = Some(Some(grading.to_owned()));
            lead.push("grading_type");
        }
        if lead.len() > 1 {
            lead.extend(PARENT_SAVE_ATTRIBUTES);
            save_checkpoint(pool, c.id, &changes, &lead, now).await?;
        }
        let mut changes = cdb::CheckpointChanges::default();
        let mut lead = vec!["parent_assignment_id"];
        if save_unlock && c.unlock_at != unlock_at {
            changes.unlock_at = Some(unlock_at);
            lead.push("unlock_at");
        }
        if save_lock && c.lock_at != lock_at {
            changes.lock_at = Some(lock_at);
            lead.push("lock_at");
        }
        if lead.len() > 1 {
            lead.extend(PARENT_SAVE_ATTRIBUTES);
            dates.push((c.id, changes, lead));
        }
    }
    for (id, changes, lead) in dates {
        save_checkpoint(pool, id, &changes, &lead, now).await?;
    }
    Ok(())
}

// Fields read by the assignment validations after the parent assigns
// the changed fields. Their order determines the checkpoint version YAML.
const PARENT_SAVE_ATTRIBUTES: [&str; 15] = [
    "workflow_state",
    "final_grader_id",
    "grader_count",
    "grader_names_visible_to_final_grader",
    "grader_comments_visible_to_graders",
    "graders_anonymous_to_graders",
    "group_category_id",
    "turnitin_enabled",
    "vericite_enabled",
    "anonymous_grading",
    "moderated_grading",
    "lti_context_id",
    "title",
    "context_type",
    "points_possible",
];

async fn save_checkpoint(
    pool: &canvas_db::PgPool,
    id: i64,
    changes: &cdb::CheckpointChanges,
    lead: &[&str],
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    cdb::update_checkpoint(pool, id, changes, now).await?;
    let attrs = av::load_attrs(pool, id).await.map_err(Fallback::after_write)?;
    let mut tx = pool.begin().await?;
    av::insert_version(&mut tx, id, &attrs.version_yaml(lead), now).await?;
    tx.commit().await?;
    store::touch_assignment_group_of(pool, id, now).await?;
    Ok(())
}

/// One checkpoint of a graded topic.
pub(crate) struct CheckpointInput {
    pub tag: &'static str,
    pub points_possible: Option<f64>,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub replies_required: i32,
    /// `only_visible_to_overrides?`: no "everyone" date and some override
    pub only_visible: bool,
    pub overrides: Vec<CheckpointOverride>,
}

/// An "override" date of a checkpoint (`Mutations::DiscussionCheckpointDate`).
pub(crate) struct CheckpointOverride {
    pub id: Option<i64>,
    /// "ADHOC", "CourseSection" or "Course"
    pub set_type: &'static str,
    pub set_id: Option<i64>,
    pub student_ids: Vec<i64>,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    /// `unassign_item` (the ADHOC and section creators keep it)
    pub unassign_item: bool,
    /// due, unlock and lock dates the request left out: `apply_overridden_dates`
    /// overrides only the dates given
    pub absent: [bool; 3],
}

/// Preflight delivery for the course before any writes. The exact subset
/// depends on the checkpoint's visibility once its overrides are saved.
pub(crate) async fn check_checkpoints_supported(pool: &canvas_db::PgPool, course_id: i64) -> Result<(), Fallback> {
    if let Some(note) = ns::notification_by_name(pool, "Checkpoints Created").await?
        && ns::course_available(pool, course_id).await?
    {
        let users = ns::course_participants_with_observers_by_date(pool, course_id).await?;
        let root = ns::course_root_account_id(pool, course_id).await?;
        ns::plan_for(pool, &note, &users, &[course_id], Some(root), None, None).await?;
    }
    Ok(())
}

pub(super) async fn broadcast_created(
    call: &Call,
    course_id: i64,
    root_account_id: i64,
    parent_id: i64,
    topic_id: i64,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    use crate::notifications::{self, AssignmentMsg, AssignmentNote};
    let pool = call.ctx.app.db.default_pool();
    if ns::notification_by_name(pool, "Checkpoints Created").await?.is_none()
        || !ns::course_available(pool, course_id).await?
    {
        return Ok(());
    }
    let Some(topic) = cdb::checkpoint_pair(pool, parent_id, REPLY_TO_TOPIC).await? else { return Ok(()) };
    let Some(entry) = cdb::checkpoint_pair(pool, parent_id, REPLY_TO_ENTRY).await? else { return Ok(()) };
    if topic.c_workflow_state != "published" {
        return Ok(());
    }
    let (replies, _) = cdb::topic_checkpoint_context(pool, topic_id, parent_id).await?;
    let users = ns::assignment_participants(pool, course_id, topic.id, &[]).await?;
    let note = AssignmentNote::CheckpointsCreated {
        parent_id, topic_due: topic.due_at, entry_due: entry.due_at, replies: replies.unwrap_or_default(),
    };
    if let Some(plan) = notifications::plan_assignment_override(pool, note, course_id, root_account_id, &users, now).await? {
        let msg = AssignmentMsg {
            course_id, assignment_id: topic.id, title: topic.p_title.unwrap_or_default(), due_at: topic.due_at,
        };
        plan.send(pool, &notifications::base_url(&call.ctx), &msg, now).await?;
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
    // the services assign the dates as given (no `infer_times`)
    let due_at = input.due_at;
    let lock_at = input.lock_at;
    let (zone, _) = super::assignment_zone(call).await.map_err(crate::api::Fallback::after_write)?;
    let (all_day, all_day_date) = super::all_day_interpretation(due_at.map(|d| zone.utc_to_local(d)), None, false, None);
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
            only_visible_to_overrides: input.only_visible,
            now,
        },
    )
    .await?;
    let mut attrs = av::load_attrs(pool, id).await.map_err(crate::api::Fallback::after_write)?;
    if !zone.is_utc() {
        attrs.in_zone(&zone.iana, |t| zone.utc_to_local(t));
    }
    let mut tx = pool.begin().await?;
    av::insert_version(&mut tx, id, &attrs.new_record_version_yaml(), now).await?;
    tx.commit().await?;
    store::touch_assignment_group_of(pool, id, now).await?;
    store::create_default_post_policy(pool, course_id, id, root_account_id, now).await?;
    let published = cdb::assignment_workflow_state(pool, id).await?.as_deref() == Some("published");
    for o in &input.overrides {
        create_checkpoint_override(pool, course_id, root_account_id, id, parent_id, published, o, now).await.map_err(crate::api::Fallback::after_write)?;
    }
    // `update_assignment`: the parent saves when this changes it (a conversion)
    let (ov_was, sub_was, due_was, all_day_was, all_day_date_was) = cdb::parent_checkpoint_fields(pool, parent_id).await?;
    let mut lead: Vec<&str> = Vec::new();
    // a conversion compares with the topic's assignment as loaded before the
    // update, whose `only_visible_to_overrides` is still unset
    if ov_was != Some(input.only_visible) || !sub_was {
        lead.push("only_visible_to_overrides");
    }
    // `UpdateAssignment`'s `for_checkpoints` already set `has_sub_assignments`
    if !sub_was && lead.is_empty() && due_was.is_none() {
        store::set_has_sub_assignments(pool, parent_id).await?;
    }
    let (all_day, all_day_date) = super::all_day_interpretation(None, due_was, all_day_was, all_day_date_was);
    if due_was.is_some() {
        lead.push("due_at");
    }
    if !lead.is_empty() {
        cdb::update_checkpoint_parent(pool, parent_id, input.only_visible, all_day, all_day_date, now).await?;
        let attrs = av::load_attrs(pool, parent_id).await.map_err(crate::api::Fallback::after_write)?;
        let mut tx = pool.begin().await?;
        // DiscussionCheckpointCommonService#assignment_attributes sets
        // these three parent fields together for a restricted checkpoint.
        let leading: &[&str] = if input.only_visible {
            &["only_visible_to_overrides", "has_sub_assignments", "due_at"]
        } else if sub_was && ov_was == Some(true) && due_was.is_none() {
            &[]
        } else {
            &lead
        };
        av::insert_version(&mut tx, parent_id, &attrs.version_yaml(leading), now).await?;
        tx.commit().await?;
        store::touch_assignment_group_of(pool, parent_id, now).await?;
        if due_was.is_some() {
            cdb::delete_assignment_smart_alert(pool, parent_id).await?;
        }
    }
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
        let mut perm = CwPerm::load(call, &gscope, &CourseworkScope::default()).await.map_err(Fallback::after_write)?;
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
    if published {
        broadcast_created(call, course_id, root_account_id, parent_id, topic_id, now).await.map_err(Fallback::after_write)?;
    }
    Ok(id)
}

pub(crate) struct CheckpointUpdateResult {
    pub checkpoint_id: i64,
    pub overrides_changed: bool,
    pub override_destroyed: bool,
    pub points_changed: bool,
    pub parent_visibility_changed: bool,
}

/// `DiscussionCheckpointUpdaterService#call`: only the attributes that changed
/// are assigned (`checkpoint_attributes_for_update`), overrides updated, parent
/// updated if visibility changed, `compute_due_dates_and_create_submissions`
/// runs before the checkpoint's save (matching Rails' order so `points_possible`
/// re-saves see created submissions), then the checkpoint saves and versions.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn update_discussion_checkpoint(
    call: &Call,
    course_id: i64,
    root_account_id: i64,
    parent_id: i64,
    topic_id: i64,
    current_required_replies: i32,
    input: &CheckpointInput,
    now: NaiveDateTime,
) -> Result<CheckpointUpdateResult, Fallback> {
    update_discussion_checkpoint_with_parent(
        call,
        course_id,
        root_account_id,
        parent_id,
        topic_id,
        current_required_replies,
        input,
        [true; 3],
        None,
        now,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn update_discussion_checkpoint_with_parent(
    call: &Call,
    course_id: i64,
    root_account_id: i64,
    parent_id: i64,
    topic_id: i64,
    current_required_replies: i32,
    input: &CheckpointInput,
    dates_present: [bool; 3],
    parent_submittable: Option<&super::submittable::Plan>,
    now: NaiveDateTime,
) -> Result<CheckpointUpdateResult, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    if input.tag == REPLY_TO_ENTRY && (current_required_replies <= 0 || current_required_replies != input.replies_required) {
        cdb::set_reply_to_entry_required_count(pool, topic_id, input.replies_required, now).await?;
    }
    let c = cdb::checkpoint_pair(pool, parent_id, input.tag)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    // `attribute_changed?`: blank equals blank
    let blank_s = |v: &Option<String>| v.as_deref().is_none_or(|s| s.trim().is_empty());
    let differs_s = |a: &Option<String>, b: &Option<String>| a != b && !(blank_s(a) && blank_s(b));
    let secs = |t: Option<NaiveDateTime>| t.map(|t| t.and_utc().timestamp());
    let [has_due, has_unlock, has_lock] = dates_present;
    let due_at = if has_due { input.due_at } else { c.due_at };
    let unlock_at = if has_unlock { input.unlock_at } else { c.p_unlock_at };
    let lock_at = if has_lock { input.lock_at } else { c.p_lock_at };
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
    if secs(c.unlock_at) != secs(unlock_at) {
        ch.unlock_at = Some(unlock_at);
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
    let due_changed = has_due && secs(c.due_at) != secs(due_at);
    if due_changed {
        let (zone, _) = super::assignment_zone(call).await.map_err(crate::api::Fallback::after_write)?;
        let (all_day, all_day_date) = super::all_day_interpretation(
            due_at.map(|d| zone.utc_to_local(d)),
            c.due_at.map(|d| zone.utc_to_local(d)),
            c.all_day,
            c.all_day_date,
        );
        ch.due_at = Some((due_at, all_day, all_day_date));
        lead.push("due_at");
    }
    if c.only_visible_to_overrides != input.only_visible {
        ch.only_visible_to_overrides = Some(input.only_visible);
        lead.push("only_visible_to_overrides");
    }
    // the override services run before the checkpoint's own save
    let published = c.c_workflow_state == "published";
    let (touched, overrides_changed) =
        replace_checkpoint_overrides(pool, course_id, root_account_id, c.id, parent_id, published, &input.overrides, now).await.map_err(Fallback::after_write)?;
    // `update_assignment`: saves parent when `only_visible_to_overrides` changes
    let (ov_was, sub_was, due_was, all_day_was, all_day_date_was) = cdb::parent_checkpoint_fields(pool, parent_id).await?;
    let parent_visibility_changed = ov_was != Some(input.only_visible);
    if parent_visibility_changed || !sub_was || due_was.is_some() {
        let (all_day, date) = super::all_day_interpretation(None, due_was, all_day_was, all_day_date_was);
        cdb::update_checkpoint_parent(pool, parent_id, input.only_visible, all_day, date, now).await?;
        if due_was.is_some() {
            cdb::delete_assignment_smart_alert(pool, parent_id).await?;
        }
        let attrs = av::load_attrs(pool, parent_id).await.map_err(crate::api::Fallback::after_write)?;
        let mut tx = pool.begin().await?;
        let lead: &[&str] = if parent_visibility_changed {
            &["only_visible_to_overrides", "has_sub_assignments", "due_at"]
        } else {
            &["parent_assignment_id"]
        };
        av::insert_version(&mut tx, parent_id, &attrs.version_yaml(lead), now).await?;
        tx.commit().await?;
        store::touch_assignment_group_of(pool, parent_id, now).await?;
        if let Some(plan) = parent_submittable {
            super::submittable::apply(call, plan, now).await.map_err(Fallback::after_write)?;
        }
        store::mark_course_progressions_outdated(pool, course_id).await?;
        recompute_slm_for_checkpoint_call(call, course_id, root_account_id, &[parent_id], true, true, now).await.map_err(Fallback::after_write)?;
    }
    // `compute_due_dates_and_create_submissions` runs before `checkpoint.save!`
    recompute_checkpoint_due_dates(call, course_id, root_account_id, c.id, parent_id, now).await.map_err(Fallback::after_write)?;
    let changed = lead.len() > 1;
    // the destroys' `touch_assignment` dirties the checkpoint's `updated_at`
    if touched {
        lead.push("updated_at");
    }
    if changed {
        save_checkpoint(pool, c.id, &ch, &lead, now).await?;
    }
    // `update_grading_period_grades`
    if due_changed {
        let cmeta = store::course_write_meta(pool, course_id).await?;
        if store::course_has_grading_periods(pool, course_id, cmeta.enrollment_term_id).await? {
            let recomputes_anyway = points_changed
                || ch.workflow_state.is_some()
                || ch.only_visible_to_overrides.is_some();
            super::grading_periods::update_grading_period_grades(call, course_id, c.due_at, due_at, recomputes_anyway, now)
                .await
                .map_err(Fallback::after_write)?;
        }
    }
    // `update_submissions_later`
    if points_changed && call.ctx.app.test_mode {
        let post_manually = store::assignment_post_manually(pool, course_id, c.id).await?;
        for sid in store::assignment_submission_ids(pool, c.id).await? {
            canvas_db::submissions_grading::resave_submission(pool, sid, post_manually, true, "MISSING", now)
                .await
                .map_err(crate::api::Fallback::after_write)?;
        }
    } else if points_changed {
        super::api_crud::enqueue_update_submissions(pool, "SubAssignment", c.id, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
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
        if call.ctx.app.test_mode {
            recompute_slm_for_checkpoint_call(call, course_id, root_account_id, &[c.id], true, false, now).await.map_err(Fallback::after_write)?;
        }
    }
    if input.tag == REPLY_TO_TOPIC && ch.workflow_state.as_deref() == Some("published") {
        broadcast_created(call, course_id, root_account_id, parent_id, topic_id, now).await.map_err(Fallback::after_write)?;
    }
    Ok(CheckpointUpdateResult {
        checkpoint_id: c.id,
        overrides_changed,
        override_destroyed: touched,
        points_changed,
        parent_visibility_changed,
    })
}

/// `SubmissionLifecycleManager.recompute` / `recompute_course` inline in test
/// mode (or enqueued outside test mode).
async fn recompute_slm_for_checkpoint_call(
    call: &Call,
    course_id: i64,
    root_account_id: i64,
    assignment_ids: &[i64],
    update_grades: bool,
    create_sub_assignment_submissions: bool,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    if call.ctx.app.test_mode {
        let gscope = GroupScope { courses: vec![CourseId(course_id)], ..GroupScope::default() };
        let mut perm = CwPerm::load(call, &gscope, &CourseworkScope::default()).await?;
        let deprioritize = perm
            .ask(|p| p.feature_enabled(p.site_admin(), "deprioritize_section_overrides_for_nonactive_enrollments"))
            .await?;
        // a single-assignment recompute runs `LatePolicyApplicator.for_assignment`
        super::slm::recompute(
            pool,
            &super::slm::SlmRun {
                course_id,
                root_account_id,
                assignment_ids,
                update_grades,
                deprioritize_nonactive: deprioritize,
                checkpoints: create_sub_assignment_submissions,
                executing_user: None,
                late_policy: true,
            },
            now,
        )
        .await?;
    } else {
        super::enqueue_slm_recompute(
            pool,
            course_id,
            assignment_ids.to_vec(),
            update_grades,
            None,
            "rust:checkpoints#update",
            now,
        )
        .await?;
    }
    Ok(())
}

/// `AssignmentOverride#after_commit :update_cached_due_dates` for checkpoint
/// overrides changed during a request (inline in test mode).
pub(crate) async fn finish_checkpoint_overrides_slm(
    call: &Call,
    course_id: i64,
    root_account_id: i64,
    parent_id: i64,
    changed_checkpoint_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    if !call.ctx.app.test_mode || changed_checkpoint_ids.is_empty() {
        return Ok(());
    }
    recompute_slm_for_checkpoint_call(call, course_id, root_account_id, &[parent_id], false, true, now).await?;
    for &cid in changed_checkpoint_ids {
        recompute_slm_for_checkpoint_call(call, course_id, root_account_id, &[cid], false, false, now).await.map_err(Fallback::after_write)?;
    }
    Ok(())
}

/// `compute_due_dates_and_create_submissions`: SubmissionLifecycleManager for
/// the checkpoint and its parent (inline in test mode,
/// `create_sub_assignment_submissions: false`).
async fn recompute_checkpoint_due_dates(
    call: &Call,
    course_id: i64,
    root_account_id: i64,
    checkpoint_id: i64,
    parent_id: i64,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    recompute_slm_for_checkpoint_call(call, course_id, root_account_id, &[checkpoint_id, parent_id], true, false, now).await
}

/// DiscussionCheckpointUpdaterService#find_checkpoint never creates a
/// missing checkpoint. Validate both labels before saving either one.
pub(super) async fn required_checkpoint(
    pool: &canvas_db::PgPool, parent_id: i64, tag: &str,
) -> Result<cdb::CheckpointPair, Fallback> {
    cdb::checkpoint_pair(pool, parent_id, tag).await?.ok_or_else(|| {
        Fallback::raised("Checkpoints::CheckpointNotFoundError", format!("Checkpoint '{tag}' not found"))
    })
}

pub(crate) async fn check_checkpoint_update_supported(
    pool: &canvas_db::PgPool,
    course_id: i64,
    parent_id: i64,
    inputs: &[CheckpointInput],
    _test_mode: bool,
) -> Result<(), Fallback> {
    check_checkpoints_supported(pool, course_id).await?;
    check_new_overrides(pool, course_id, inputs).await?;
    for i in inputs {
        let c = required_checkpoint(pool, parent_id, i.tag).await?;
        for o in i.overrides.iter().filter(|o| o.id.is_some()) {
            updatable_override(pool, course_id, c.id, parent_id, o).await?;
        }
    }
    Ok(())
}

/// `DateOverrideCreatorService` for one date: the parent's shell override
/// (found or created), then the checkpoint's own pointing at it.
#[allow(clippy::too_many_arguments)]
async fn create_checkpoint_override(
    pool: &canvas_db::PgPool,
    course_id: i64,
    root_account_id: i64,
    checkpoint_id: i64,
    parent_id: i64,
    published: bool,
    o: &CheckpointOverride,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let (set_id, title, students) = match o.set_type {
        "ADHOC" => {
            let ids = cdb::course_student_ids(pool, course_id, &o.student_ids).await?;
            if o.student_ids.is_empty() {
                return Err(Fallback::raised(
                    "Checkpoints::StudentIdsRequiredError",
                    "student_ids is required, but was not provided".to_string(),
                ));
            }
            let title = if ids.len() == 1 { "1 student".to_string() } else { format!("{} students", ids.len()) };
            (None, title, Some(ids))
        }
        "CourseSection" => {
            let sid = o.set_id.ok_or_else(|| {
                Fallback::raised("Checkpoints::SetIdRequiredError", "set_id is required, but was not provided".to_string())
            })?;
            let name = cdb::active_section_name(pool, course_id, sid).await?.ok_or(Fallback::NOT_FOUND)?;
            (Some(sid), name, None)
        }
        "Course" => {
            let name: String = canvas_db::checkpoint_writes::course_name(pool, course_id).await?;
            (Some(course_id), name, None)
        }
        "Group" => {
            let gid = o.set_id.ok_or_else(|| {
                Fallback::raised("Checkpoints::SetIdRequiredError", "set_id is required, but was not provided".to_string())
            })?;
            let (name, ..) = cdb::course_group(pool, course_id, gid).await?.ok_or(Fallback::NOT_FOUND)?;
            (Some(gid), name, None)
        }
        other => {
            return Err(Fallback::raised(
                "Checkpoints::SetTypeNotSupportedError",
                format!("set_type of '{other}' not supported"),
            ));
        }
    };
    let existing = match (&students, set_id) {
        (Some(ids), _) => cdb::parent_adhoc_override(pool, parent_id, ids).await?,
        (None, Some(sid)) => cdb::parent_set_override(pool, parent_id, o.set_type, sid).await?,
        _ => None,
    };
    let parent_override = match existing {
        Some(id) => id,
        None => {
            insert_override(pool, root_account_id, parent_id, None, o, set_id, &title, students.as_deref(), true, published, now)
                .await?
        }
    };
    insert_override(pool, root_account_id, checkpoint_id, Some(parent_override), o, set_id, &title, students.as_deref(), false, published, now)
        .await?;
    Ok(())
}

/// One override's `save!`: the row, its students, its new-record version and
/// `update_due_date_smart_alerts`.
#[allow(clippy::too_many_arguments)]
async fn insert_override(
    pool: &canvas_db::PgPool,
    root_account_id: i64,
    assignment_id: i64,
    parent_override_id: Option<i64>,
    o: &CheckpointOverride,
    set_id: Option<i64>,
    title: &str,
    students: Option<&[i64]>,
    shell: bool,
    published: bool,
    now: NaiveDateTime,
) -> Result<i64, Fallback> {
    let [no_due, no_unlock, no_lock] = o.absent;
    let due_at = if shell || no_due { None } else { o.due_at.map(super::fancy_midnight) };
    // a due date never assigned leaves `all_day` unset
    let (all_day, all_day_date) = if no_due {
        (None, None)
    } else {
        let (d, dd) = super::all_day_interpretation(due_at, None, false, None);
        (Some(d), dd)
    };
    let version = av::max_version_number(pool, "Assignment", assignment_id).await?;
    let id = cdb::insert_checkpoint_override(
        pool,
        &cdb::CheckpointOverrideRow {
            assignment_id,
            assignment_version: version,
            root_account_id,
            parent_override_id,
            set_type: o.set_type,
            set_id,
            title,
            due_at,
            all_day,
            all_day_date,
            unlock_at: o.unlock_at.filter(|_| !no_unlock),
            lock_at: o.lock_at.map(super::fancy_midnight).filter(|_| !no_lock),
            overridden: [!no_due, !no_unlock, !no_lock],
            unassign_item: o.unassign_item && matches!(o.set_type, "ADHOC" | "CourseSection"),
            now,
        },
    )
    .await?;
    if let Some(ids) = students {
        cdb::insert_override_students(pool, assignment_id, id, ids, root_account_id, now).await?;
    }
    let attrs = av::load_override_attrs(pool, id).await.map_err(crate::api::Fallback::after_write)?;
    let mut tx = pool.begin().await?;
    av::insert_typed_version(&mut tx, "AssignmentOverride", id, &attrs.new_record_version_yaml(), av::OVERRIDE_KEEP, now).await?;
    tx.commit().await?;
    if let Some(d) = due_at.filter(|d| published && *d > now) {
        cdb::upsert_override_smart_alert(pool, id, d, root_account_id, now).await?;
    }
    Ok(id)
}

/// Pre-write checks for the override dates: the services raise on a date
/// with no supplied students or a section the course doesn't have.
pub(crate) async fn check_checkpoint_overrides(
    pool: &canvas_db::PgPool,
    course_id: i64,
    inputs: &[CheckpointInput],
) -> Result<(), Fallback> {
    if inputs.iter().flat_map(|i| &i.overrides).any(|o| o.id.is_some()) {
        return Err(Fallback::raised(
            "Checkpoints::OverrideNotFoundError",
            "Checkpoints::OverrideNotFoundError".to_string(),
        ));
    }
    check_new_overrides(pool, course_id, inputs).await
}

async fn check_new_overrides(pool: &canvas_db::PgPool, course_id: i64, inputs: &[CheckpointInput]) -> Result<(), Fallback> {
    for o in inputs.iter().flat_map(|i| &i.overrides).filter(|o| o.id.is_none()) {
        match o.set_type {
            "ADHOC" if o.student_ids.is_empty() => {
                return Err(Fallback::raised(
                    "Checkpoints::StudentIdsRequiredError",
                    "student_ids is required, but was not provided".to_string(),
                ));
            }
            "CourseSection" => {
                let sid = o.set_id.ok_or_else(|| {
                    Fallback::raised("Checkpoints::SetIdRequiredError", "set_id is required, but was not provided".to_string())
                })?;
                if cdb::active_section_name(pool, course_id, sid).await?.is_none() {
                    return Err(Fallback::NOT_FOUND);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// `AssignmentOverride#destroy`, which runs on deleted overrides too: the
/// students and children, then a save that versions only when the state or
/// `assignment_version` changes. `via` is the association it was loaded
/// through, whose key leads the version (`assignment_id` from the
/// checkpoint, `parent_override_id` from a parent, none when found by id).
pub(crate) async fn destroy_override(
    pool: &canvas_db::PgPool,
    override_id: i64,
    via: Option<&'static str>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let Some((assignment_id, active, version_was)) = cdb::override_state(pool, override_id).await? else {
        return Ok(());
    };
    for child in cdb::child_override_ids(pool, override_id).await? {
        Box::pin(destroy_override(pool, child, Some("parent_override_id"), now)).await?;
    }
    let version = av::max_version_number(pool, "Assignment", assignment_id).await?;
    if !active && version_was == Some(version) {
        cdb::touch_assignment(pool, assignment_id, now).await?;
        return Ok(());
    }
    cdb::soft_delete_override(pool, override_id, assignment_id, version, now).await?;
    let attrs = av::load_override_attrs(pool, override_id).await.map_err(crate::api::Fallback::after_write)?;
    let mut lead: Vec<&str> = via.into_iter().collect();
    lead.extend(["workflow_state", "assignment_version", "quiz_id"]);
    // `set_title_if_needed` reads a set's name
    if cdb::override_dates(pool, override_id).await?.is_some_and(|o| o.set_type.as_deref() != Some("ADHOC")) {
        lead.push("title");
    }
    let mut tx = pool.begin().await?;
    av::insert_typed_version(&mut tx, "AssignmentOverride", override_id, &attrs.version_yaml(&lead), av::OVERRIDE_KEEP, now).await?;
    tx.commit().await?;
    Ok(())
}

/// The updater's override pass: the checkpoint's overrides not named by a
/// date's id are destroyed (each takes its parent shell with it), the named
/// ones updated, and dates without an id created as on create.
#[allow(clippy::too_many_arguments)]
async fn replace_checkpoint_overrides(
    pool: &canvas_db::PgPool,
    course_id: i64,
    root_account_id: i64,
    checkpoint_id: i64,
    parent_id: i64,
    published: bool,
    overrides: &[CheckpointOverride],
    now: NaiveDateTime,
) -> Result<(bool, bool), Fallback> {
    let keep: Vec<i64> = overrides.iter().filter_map(|o| o.id).collect();
    // `checkpoint.assignment_overrides`: deleted ones included
    let doomed: Vec<(i64, String, Option<i64>)> =
        cdb::checkpoint_overrides(pool, checkpoint_id).await?.into_iter().filter(|e| !keep.contains(&e.0)).collect();
    for (id, _, _) in &doomed {
        destroy_override(pool, *id, Some("assignment_id"), now).await?;
    }
    let mut parents: Vec<i64> = doomed.iter().filter_map(|e| e.2).collect();
    parents.sort_unstable();
    parents.dedup();
    for p in parents {
        destroy_override(pool, p, None, now).await?;
    }
    let mut touched = !doomed.is_empty();
    let mut created = false;
    for o in overrides.iter().filter(|o| o.id.is_some()) {
        touched |= update_checkpoint_override(pool, course_id, root_account_id, checkpoint_id, parent_id, published, o, now).await.map_err(Fallback::after_write)?;
    }
    for o in overrides.iter().filter(|o| o.id.is_none()) {
        create_checkpoint_override(pool, course_id, root_account_id, checkpoint_id, parent_id, published, o, now).await.map_err(crate::api::Fallback::after_write)?;
        created = true;
    }
    Ok((touched, touched || created))
}

/// What an override updater changes besides its dates.
enum OverrideSetUpdate {
    None,
    AdhocStudents {
        valid_ids: Vec<i64>,
        title: String,
        child_changed: bool,
        parent_changed: bool,
    },
    SetChange {
        set_id: i64,
        title: String,
    },
}

/// The override a date's id names, its parent shell, and any student/set update,
/// for `*OverrideUpdaterService`; checked before any write.
async fn updatable_override(
    pool: &canvas_db::PgPool,
    course_id: i64,
    checkpoint_id: i64,
    parent_id: i64,
    o: &CheckpointOverride,
) -> Result<(cdb::OverrideDates, cdb::OverrideDates, OverrideSetUpdate), Fallback> {
    let not_found_err = || {
        Fallback::raised(
            "Checkpoints::OverrideNotFoundError",
            "Checkpoints::OverrideNotFoundError".to_string(),
        )
    };
    let id = o.id.expect("callers pass an override with an id");
    let row = cdb::override_dates(pool, id).await?.ok_or_else(not_found_err)?;
    if row.assignment_id != Some(checkpoint_id) || row.set_type.as_deref() != Some(o.set_type) || row.workflow_state != "active" {
        return Err(not_found_err());
    }
    let (parent_id_opt, set_update) = match o.set_type {
        "ADHOC" => {
            let have_child = cdb::override_student_ids(pool, id).await?;
            let desired: Vec<i64> = if o.student_ids.is_empty() {
                have_child.clone()
            } else {
                o.student_ids.clone()
            };
            if desired.is_empty() {
                return Err(Fallback::raised(
                    "Checkpoints::StudentIdsRequiredError",
                    "student_ids is required, but was not provided".to_string(),
                ));
            }
            let valid = cdb::course_student_ids(pool, course_id, &desired).await?;
            let mut s_have = have_child;
            let mut s_want = valid.clone();
            s_have.sort_unstable();
            s_want.sort_unstable();
            s_want.dedup();
            let child_changed = s_have != s_want;
            let title = if valid.len() == 1 {
                "1 student".to_string()
            } else {
                format!("{} students", valid.len())
            };
            (
                row.parent_override_id,
                OverrideSetUpdate::AdhocStudents {
                    valid_ids: valid,
                    title,
                    child_changed,
                    parent_changed: false,
                },
            )
        }
        "CourseSection" | "Group" | "Course" => {
            let target_set_id = if o.set_type == "Course" {
                Some(course_id)
            } else {
                o.set_id.or(row.set_id)
            };
            let Some(sid) = target_set_id else {
                return Err(Fallback::raised(
                    "Checkpoints::SetIdRequiredError",
                    "set_id is required, but was not provided".to_string(),
                ));
            };
            let update = if Some(sid) != row.set_id {
                let title = match o.set_type {
                    "CourseSection" => cdb::active_section_name(pool, course_id, sid)
                        .await?
                        .ok_or(Fallback::NOT_FOUND)?,
                    "Group" => cdb::course_group(pool, course_id, sid)
                        .await?
                        .map(|(n, ..)| n)
                        .ok_or(Fallback::NOT_FOUND)?,
                    _ => cdb::course_name(pool, course_id).await?,
                };
                OverrideSetUpdate::SetChange { set_id: sid, title }
            } else {
                OverrideSetUpdate::None
            };
            let p_opt = cdb::parent_set_override(pool, parent_id, o.set_type, row.set_id.unwrap_or_default()).await?;
            (p_opt, update)
        }
        other => {
            return Err(Fallback::raised(
                "Checkpoints::SetTypeNotSupportedError",
                format!("set_type of '{other}' not supported"),
            ));
        }
    };
    let parent = match parent_id_opt {
        Some(p) => cdb::override_dates(pool, p).await?.ok_or_else(not_found_err)?,
        None => return Err(not_found_err()),
    };
    if parent.assignment_id != Some(parent_id) || parent.workflow_state != "active" {
        return Err(not_found_err());
    }
    let set_update = match set_update {
        OverrideSetUpdate::AdhocStudents {
            valid_ids,
            title,
            child_changed,
            ..
        } => {
            let mut p_have = cdb::override_student_ids(pool, parent.id).await?;
            let mut want = valid_ids.clone();
            p_have.sort_unstable();
            want.sort_unstable();
            want.dedup();
            OverrideSetUpdate::AdhocStudents {
                valid_ids,
                title,
                child_changed,
                parent_changed: p_have != want,
            }
        }
        other => other,
    };
    Ok((row, parent, set_update))
}

/// An updater service for one date with an id: the checkpoint's override,
/// then its parent shell (no due date), each `apply_overridden_dates` and
/// saved (the ADHOC updater saves only a changed override). Returns whether
/// the checkpoint was touched.
#[allow(clippy::too_many_arguments)]
async fn update_checkpoint_override(
    pool: &canvas_db::PgPool,
    course_id: i64,
    root_account_id: i64,
    checkpoint_id: i64,
    parent_id: i64,
    published: bool,
    o: &CheckpointOverride,
    now: NaiveDateTime,
) -> Result<bool, Fallback> {
    let (row, parent, set_update) = updatable_override(pool, course_id, checkpoint_id, parent_id, o).await?;
    let (child_force_save, parent_force_save) = match &set_update {
        OverrideSetUpdate::None => (false, false),
        OverrideSetUpdate::AdhocStudents {
            valid_ids,
            title,
            child_changed,
            parent_changed,
        } => {
            if *child_changed {
                store::replace_override_students(
                    pool,
                    row.assignment_id.unwrap_or_default(),
                    row.id,
                    valid_ids,
                    root_account_id,
                    now,
                )
                .await?;
            }
            if *parent_changed {
                store::replace_override_students(
                    pool,
                    parent.assignment_id.unwrap_or_default(),
                    parent.id,
                    valid_ids,
                    root_account_id,
                    now,
                )
                .await
                .map_err(crate::api::Fallback::after_write)?;
            }
            // Update ADHOC titles when student count changed.
            if *child_changed {
                let _ = store::update_assignment_override(
                    pool,
                    row.id,
                    &store::OverrideWrite {
                        assignment_id: row.assignment_id.unwrap_or_default(),
                        assignment_version: row.assignment_version.unwrap_or(0),
                        quiz_id: None,
                        quiz_version: None,
                        root_account_id: Some(root_account_id),
                        set_type: "ADHOC",
                        set_id: None,
                        title,
                        due_at_overridden: row.due_at_overridden,
                        due_at: row.due_at,
                        all_day: row.all_day,
                        all_day_date: row.all_day_date,
                        unlock_at_overridden: row.unlock_at_overridden,
                        unlock_at: row.unlock_at,
                        lock_at_overridden: row.lock_at_overridden,
                        lock_at: row.lock_at,
                        unassign_item: o.unassign_item,
                        student_ids: None,
                        now,
                    },
                )
                .await
                .map_err(crate::api::Fallback::after_write)?;
            }
            if *parent_changed {
                let _ = store::update_assignment_override(
                    pool,
                    parent.id,
                    &store::OverrideWrite {
                        assignment_id: parent.assignment_id.unwrap_or_default(),
                        assignment_version: parent.assignment_version.unwrap_or(0),
                        quiz_id: None,
                        quiz_version: None,
                        root_account_id: Some(root_account_id),
                        set_type: "ADHOC",
                        set_id: None,
                        title,
                        due_at_overridden: parent.due_at_overridden,
                        due_at: parent.due_at,
                        all_day: parent.all_day,
                        all_day_date: parent.all_day_date,
                        unlock_at_overridden: parent.unlock_at_overridden,
                        unlock_at: parent.unlock_at,
                        lock_at_overridden: parent.lock_at_overridden,
                        lock_at: parent.lock_at,
                        unassign_item: o.unassign_item,
                        student_ids: None,
                        now,
                    },
                )
                .await
                .map_err(crate::api::Fallback::after_write)?;
            }
            (*child_changed, *parent_changed)
        }
        OverrideSetUpdate::SetChange { set_id, title } => {
            store::update_override_set(pool, row.id, *set_id, title, now).await?;
            store::update_override_set(pool, parent.id, *set_id, title, now)
                .await
                .map_err(crate::api::Fallback::after_write)?;
            (true, true)
        }
    };
    let touched = save_override_dates(pool, root_account_id, &row, o, false, published, child_force_save, now).await?;
    save_override_dates(pool, root_account_id, &parent, o, true, published, parent_force_save, now)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    Ok(touched)
}

/// `apply_overridden_dates(override, dates, shell_override:)` and the save.
#[allow(clippy::too_many_arguments)]
async fn save_override_dates(
    pool: &canvas_db::PgPool,
    root_account_id: i64,
    row: &cdb::OverrideDates,
    o: &CheckpointOverride,
    shell: bool,
    published: bool,
    force_save: bool,
    now: NaiveDateTime,
) -> Result<bool, Fallback> {
    let assignment_id = row.assignment_id.unwrap_or_default();
    let [no_due, no_unlock, no_lock] = o.absent;
    let due_at = if no_due { row.due_at } else if shell { None } else { o.due_at.map(super::fancy_midnight) };
    let (all_day, all_day_date) = if no_due {
        (row.all_day.unwrap_or(false), row.all_day_date)
    } else {
        super::all_day_interpretation(due_at, row.due_at, row.all_day.unwrap_or(false), row.all_day_date)
    };
    let unlock_at = if no_unlock { row.unlock_at } else { o.unlock_at };
    let lock_at = if no_lock { row.lock_at } else { o.lock_at.map(super::fancy_midnight) };
    let overridden = [
        if no_due { row.due_at_overridden } else { true },
        if no_unlock { row.unlock_at_overridden } else { true },
        if no_lock { row.lock_at_overridden } else { true },
    ];
    let secs = |t: Option<NaiveDateTime>| t.map(|t| t.and_utc().timestamp_micros());
    let due_changed = row.due_at_overridden != overridden[0] || secs(row.due_at) != secs(due_at);
    let dates_changed = due_changed
        || (!no_due && row.all_day.unwrap_or(false) != all_day)
        || row.all_day_date != all_day_date
        || row.unlock_at_overridden != overridden[1]
        || secs(row.unlock_at) != secs(unlock_at)
        || row.lock_at_overridden != overridden[2]
        || secs(row.lock_at) != secs(lock_at);
    // the ADHOC updater saves only a changed override
    if o.set_type == "ADHOC" && !dates_changed && !force_save {
        return Ok(false);
    }
    let version = av::max_version_number(pool, "Assignment", assignment_id).await?;
    let before = av::load_override_attrs(pool, row.id).await.map_err(crate::api::Fallback::after_write)?;
    if dates_changed || force_save || row.assignment_version != Some(version) {
        cdb::update_override_dates(pool, row.id, overridden, due_at, all_day, all_day_date, unlock_at, lock_at, version, now).await?;
        let after = av::load_override_attrs(pool, row.id).await.map_err(crate::api::Fallback::after_write)?;
        if force_save || !before.same_except_updated_at(&after) {
            let mut tx = pool.begin().await?;
            let lead = override_update_lead(o.set_type, shell, o.absent);
            av::insert_typed_version(&mut tx, "AssignmentOverride", row.id, &after.version_yaml(&lead), av::OVERRIDE_KEEP, now).await?;
            tx.commit().await?;
        }
    }
    // `touch_assignment`
    cdb::touch_assignment(pool, assignment_id, now).await?;
    // `update_due_date_smart_alerts`
    if due_changed && published {
        match due_at.filter(|d| *d >= now) {
            Some(d) => cdb::upsert_override_smart_alert(pool, row.id, d, root_account_id, now).await?,
            None => cdb::delete_override_smart_alert(pool, row.id).await?,
        }
    }
    Ok(true)
}

const OVERRIDE_DATES: [&str; 8] = [
    "due_at_overridden",
    "due_at",
    "all_day",
    "all_day_date",
    "unlock_at_overridden",
    "unlock_at",
    "lock_at_overridden",
    "lock_at",
];

/// What an updater's save reads and assigns first: the ADHOC services set
/// the title before the dates (a parent loaded through `parent_override`
/// has no `assignment_id` read); the others validate the set after.
fn override_update_lead(set_type: &str, shell: bool, absent: [bool; 3]) -> Vec<&'static str> {
    // `apply_overridden_dates` assigns only the dates given (`override_due_at`
    // sets `all_day` and `all_day_date` too)
    let groups: [&[&'static str]; 3] = [&OVERRIDE_DATES[0..4], &OVERRIDE_DATES[4..6], &OVERRIDE_DATES[6..8]];
    let dates: Vec<&'static str> = groups.iter().zip(absent).filter(|(_, a)| !a).flat_map(|(g, _)| g.iter().copied()).collect();
    let mut lead = Vec::new();
    if set_type == "ADHOC" {
        if !shell {
            lead.push("assignment_id");
        }
        lead.push("title");
        lead.extend(dates);
    } else {
        lead.push("assignment_id");
        lead.extend(dates);
        lead.extend(["workflow_state", "assignment_version", "quiz_id", "title", "set_type", "set_id"]);
    }
    lead
}

/// Pre-write checks for the learning object dates updater: the dates with
/// ids name live overrides with their parent shells and unchanged sets, and
/// new dates are valid.
pub(crate) async fn check_lod_checkpoint_overrides(
    pool: &canvas_db::PgPool,
    course_id: i64,
    parent_id: i64,
    effective_group_category_id: Option<i64>,
    diff_tags_allowed: bool,
    inputs: &[CheckpointInput],
) -> Result<(), Fallback> {
    check_checkpoints_supported(pool, course_id).await?;
    check_new_overrides(pool, course_id, inputs).await?;
    for i in inputs {
        let c = required_checkpoint(pool, parent_id, i.tag).await?;
        for o in &i.overrides {
            if o.id.is_some() {
                updatable_override(pool, course_id, c.id, parent_id, o).await?;
            }
            if o.set_type == "Group" {
                let gid = o.set_id.ok_or_else(|| {
                    Fallback::raised(
                        "Checkpoints::SetIdRequiredError",
                        "set_id is required, but was not provided".to_string(),
                    )
                })?;
                let Some((_, non_collab, active, gc)) = cdb::course_group(pool, course_id, gid).await? else {
                    return Err(Fallback::NOT_FOUND);
                };
                let tag = diff_tags_allowed && non_collab;
                if !tag && (effective_group_category_id.is_none() || non_collab || !active || gc != effective_group_category_id) {
                    if effective_group_category_id.is_none() {
                        return Err(Fallback::raised(
                            "Checkpoints::GroupAssignmentRequiredError",
                            "must be a group assignment in order to create group overrides".to_string(),
                        ));
                    }
                    return Err(Fallback::NOT_FOUND);
                }
            }
        }
    }
    Ok(())
}

/// `DiscussionCheckpointDeleterService#call`: the checkpoints' and parent's
/// overrides, then each checkpoint's `destroy` (the last one's after-commit
/// `sync_parent_has_sub_flag` clears the parent's flag) and the topic's
/// required replies.
pub(crate) async fn delete_discussion_checkpoints(
    call: &Call,
    course_id: i64,
    root_account_id: i64,
    parent_id: i64,
    topic_id: i64,
    parent_lead: &[&str],
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let checkpoints = cdb::active_checkpoints(pool, parent_id).await?;
    if checkpoints.is_empty() {
        return Err(Fallback::raised(
            "Checkpoints::NoCheckpointsFoundError",
            "Checkpoints not found".to_string(),
        ));
    }
    for (id, _) in &checkpoints {
        for o in cdb::active_override_ids(pool, *id).await? {
            destroy_override(pool, o, Some("assignment_id"), now).await?;
        }
    }
    for o in cdb::active_override_ids(pool, parent_id).await? {
        destroy_override(pool, o, Some("assignment_id"), now).await?;
    }
    for (id, group) in &checkpoints {
        // the checkpoint loaded through `sub_assignments`: its parent and
        // grader defaults read first
        super::destroy_assignment_saves(call, course_id, root_account_id, *id, *group, CHECKPOINT_DESTROY_LEAD, now).await.map_err(crate::api::Fallback::after_write)?;
    }
    // the last destroy's `sync_parent_has_sub_flag` (the deleter's own
    // `update!` then finds the shared parent already unset)
    parent_has_sub_false(pool, parent_id, parent_lead, now)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    cdb::set_reply_to_entry_required_count(pool, topic_id, 0, now).await?;
    Ok(())
}

const CHECKPOINT_DESTROY_LEAD: &[&str] = &[
    "parent_assignment_id",
    "workflow_state",
    "id",
    "final_grader_id",
    "grader_count",
    "grader_names_visible_to_final_grader",
    "grader_comments_visible_to_graders",
    "graders_anonymous_to_graders",
];

async fn parent_has_sub_false(pool: &canvas_db::PgPool, parent_id: i64, lead: &[&str], now: NaiveDateTime) -> Result<(), Fallback> {
    cdb::clear_has_sub_assignments(pool, parent_id, now).await?;
    let attrs = av::load_attrs(pool, parent_id).await.map_err(crate::api::Fallback::after_write)?;
    let mut tx = pool.begin().await?;
    av::insert_version(&mut tx, parent_id, &attrs.version_yaml(lead), now).await?;
    tx.commit().await?;
    store::touch_assignment_group_of(pool, parent_id, now).await?;
    Ok(())
}

/// `CheckpointedDiscussionOverrideConverter`: each differentiation tag
/// override on the parent becomes an ADHOC date on both checkpoints (with
/// that checkpoint's tag dates) for the tag's students not already in an
/// ADHOC override, then every tag override is destroyed. Students in multiple
/// tags share an override only when all four effective dates match.
pub(crate) async fn convert_checkpointed_tag_overrides(
    call: &Call,
    course_id: i64,
    root_account_id: i64,
    parent_id: i64,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let tag_ovs = store::find_tag_overrides_for_object(pool, "assignment_id", parent_id).await?;
    if tag_ovs.is_empty() {
        return Ok(());
    }
    check_checkpoints_supported(pool, course_id).await?;
    let topic = required_checkpoint(pool, parent_id, REPLY_TO_TOPIC).await?;
    let entry = required_checkpoint(pool, parent_id, REPLY_TO_ENTRY).await?;
    let topic_dates = store::find_tag_overrides_for_object(pool, "assignment_id", topic.id).await?;
    let entry_dates = store::find_tag_overrides_for_object(pool, "assignment_id", entry.id).await?;
    let overridden = store::adhoc_overridden_student_ids(pool, "assignment_id", parent_id).await?;
    let mut members: Vec<(i64, Vec<i64>)> = Vec::new();
    for t in &tag_ovs {
        let Some(gid) = t.set_id else { continue };
        members.push((gid, store::accepted_group_member_ids(pool, gid).await?));
    }
    let mut tags = std::collections::BTreeMap::<i64, Vec<i64>>::new();
    for (group, students) in &members {
        for &student in students.iter().filter(|id| !overridden.contains(id)) {
            tags.entry(student).or_default().push(*group);
        }
    }
    let mut dates = Vec::new();
    for (gid, m) in &members {
        let students: Vec<i64> = m.iter().copied().filter(|u| tags.get(u).is_some_and(|ids| ids.len() == 1)).collect();
        if students.is_empty() {
            continue;
        }
        let mut pair = Vec::new();
        for rows in [&topic_dates, &entry_dates] {
            let t = rows.iter().find(|t| t.set_id == Some(*gid));
            pair.push(CheckpointOverride {
                id: None,
                set_type: "ADHOC",
                set_id: None,
                student_ids: students.clone(),
                due_at: t.and_then(|t| t.due_at),
                unlock_at: t.and_then(|t| t.unlock_at),
                lock_at: t.and_then(|t| t.lock_at),
                unassign_item: t.is_some_and(|t| t.unassign_item),
                absent: [false; 3],
            });
        }
        dates.push(pair);
    }
    let singles = dates.len();
    for (student, groups) in tags.into_iter().filter(|(_, groups)| groups.len() > 1) {
        // TagOverrideConverter#sort_overrides places nil ahead of the
        // latest date. Availability comes from the parent assignment.
        let latest = |rows: &[store::TagOverrideRow], field: fn(&store::TagOverrideRow) -> Option<NaiveDateTime>, name: &str| {
            rows.iter().filter(|row| row.set_id.is_some_and(|g| groups.contains(&g)))
                .map(field).max_by_key(|date| (date.is_none(), *date)).ok_or_else(|| Fallback::nil_method(name))
        };
        let unlock_at = latest(&tag_ovs, |o| o.unlock_at, "unlock_at")?;
        let lock_at = latest(&tag_ovs, |o| o.lock_at, "lock_at")?;
        let due = [latest(&topic_dates, |o| o.due_at, "due_at")?, latest(&entry_dates, |o| o.due_at, "due_at")?];
        if let Some(pair) = dates[singles..].iter_mut().find(|pair| {
            pair[0].unlock_at == unlock_at && pair[0].lock_at == lock_at && [pair[0].due_at, pair[1].due_at] == due
        }) {
            for o in pair {
                o.student_ids.push(student);
            }
        } else {
            dates.push(due.into_iter().map(|due_at| CheckpointOverride {
                id: None, set_type: "ADHOC", set_id: None, student_ids: vec![student],
                due_at, unlock_at, lock_at, unassign_item: false, absent: [false; 3],
            }).collect());
        }
    }
    let check = [CheckpointInput {
        tag: REPLY_TO_TOPIC,
        points_possible: None,
        due_at: None,
        unlock_at: None,
        lock_at: None,
        replies_required: 1,
        only_visible: false,
        overrides: dates.iter().flatten().map(clone_override).collect(),
    }];
    check_new_overrides(pool, course_id, &check).await?;
    for pair in &dates {
        for (c, o) in [&topic, &entry].into_iter().zip(pair) {
            let published = c.c_workflow_state == "published";
            create_checkpoint_override(pool, course_id, root_account_id, c.id, parent_id, published, o, now).await?;
        }
    }
    // the parent's, then each checkpoint's (a parent's destroy takes its children)
    for owner in [parent_id, topic.id, entry.id] {
        for t in store::find_tag_overrides_for_object(pool, "assignment_id", owner).await? {
            destroy_override(pool, t.id, Some("assignment_id"), now).await?;
        }
    }
    recompute_checkpoint_due_dates(call, course_id, root_account_id, topic.id, parent_id, now).await.map_err(Fallback::after_write)?;
    recompute_checkpoint_due_dates(call, course_id, root_account_id, entry.id, parent_id, now).await.map_err(Fallback::after_write)
}

fn clone_override(o: &CheckpointOverride) -> CheckpointOverride {
    CheckpointOverride {
        id: o.id,
        set_type: o.set_type,
        set_id: o.set_id,
        student_ids: o.student_ids.clone(),
        due_at: o.due_at,
        unlock_at: o.unlock_at,
        lock_at: o.lock_at,
        unassign_item: o.unassign_item,
        absent: o.absent,
    }
}
