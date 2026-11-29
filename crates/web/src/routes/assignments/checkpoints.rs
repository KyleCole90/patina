//! `Checkpoints::DiscussionCheckpointCreatorService` and `UpdaterService`,
//! with the `DateOverride*Service`s for ADHOC, section and course dates.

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
            only_visible_to_overrides: input.only_visible,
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
    for o in &input.overrides {
        create_checkpoint_override(pool, course_id, root_account_id, id, parent_id, published, o, now).await?;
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
        let attrs = av::load_attrs(pool, parent_id).await.map_err(|_| Fallback("checkpoint parent version yaml"))?;
        let mut tx = pool.begin().await?;
        av::insert_version(&mut tx, parent_id, &attrs.version_yaml(&lead), now).await?;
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
    if c.only_visible_to_overrides != input.only_visible {
        ch.only_visible_to_overrides = Some(input.only_visible);
        lead.push("only_visible_to_overrides");
    }
    // the override services run before the checkpoint's own save
    let published = c.c_workflow_state == "published";
    let touched = replace_checkpoint_overrides(pool, course_id, root_account_id, c.id, parent_id, published, &input.overrides, now).await?;
    let changed = lead.len() > 1;
    // the destroys' `touch_assignment` dirties the checkpoint's `updated_at`
    if touched {
        lead.push("updated_at");
    }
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
    check_new_overrides(pool, course_id, inputs).await?;
    for i in inputs {
        let c = cdb::checkpoint_pair(pool, parent_id, i.tag)
            .await?
            .ok_or(Fallback("checkpoint update creates a checkpoint"))?;
        if i.overrides.iter().any(|o| o.id.is_some()) {
            return Err(Fallback("checkpoint update of an existing override"));
        }
        if !test_mode && i.points_possible.is_some() && i.points_possible != c.points_possible {
            return Err(Fallback("checkpoint points re-save job"));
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
            if ids.is_empty() {
                return Err(Fallback("checkpoint override without students"));
            }
            let title = if ids.len() == 1 { "1 student".to_string() } else { format!("{} students", ids.len()) };
            (None, title, Some(ids))
        }
        "CourseSection" => {
            let sid = o.set_id.ok_or(Fallback("checkpoint override set id"))?;
            let name = cdb::active_section_name(pool, course_id, sid).await?.ok_or(Fallback("checkpoint override section"))?;
            (Some(sid), name, None)
        }
        "Course" => {
            let name: String = canvas_db::checkpoint_writes::course_name(pool, course_id).await?;
            (Some(course_id), name, None)
        }
        _ => return Err(Fallback("checkpoint override set type")),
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
    let due_at = if shell { None } else { o.due_at.map(super::fancy_midnight) };
    let (all_day, all_day_date) = super::all_day_interpretation(due_at, None, false, None);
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
            all_day: Some(all_day),
            all_day_date,
            unlock_at: o.unlock_at,
            lock_at: o.lock_at.map(super::fancy_midnight),
            unassign_item: false,
            now,
        },
    )
    .await?;
    if let Some(ids) = students {
        cdb::insert_override_students(pool, assignment_id, id, ids, root_account_id, now).await?;
    }
    let attrs = av::load_override_attrs(pool, id).await.map_err(|_| Fallback("checkpoint override version yaml"))?;
    let mut tx = pool.begin().await?;
    av::insert_typed_version(&mut tx, "AssignmentOverride", id, &attrs.new_record_version_yaml(), av::OVERRIDE_KEEP, now).await?;
    tx.commit().await?;
    if let Some(d) = due_at.filter(|d| published && *d > now) {
        cdb::upsert_override_smart_alert(pool, id, d, root_account_id, now).await?;
    }
    Ok(id)
}

/// Pre-write checks for the override dates: the services raise on a date
/// with no valid students or a section the course doesn't have.
pub(crate) async fn check_checkpoint_overrides(
    pool: &canvas_db::PgPool,
    course_id: i64,
    inputs: &[CheckpointInput],
) -> Result<(), Fallback> {
    if inputs.iter().flat_map(|i| &i.overrides).any(|o| o.id.is_some()) {
        return Err(Fallback("checkpoint override id on create"));
    }
    check_new_overrides(pool, course_id, inputs).await
}

async fn check_new_overrides(pool: &canvas_db::PgPool, course_id: i64, inputs: &[CheckpointInput]) -> Result<(), Fallback> {
    for o in inputs.iter().flat_map(|i| &i.overrides).filter(|o| o.id.is_none()) {
        match o.set_type {
            "ADHOC" if cdb::course_student_ids(pool, course_id, &o.student_ids).await?.is_empty() => {
                return Err(Fallback("checkpoint override without students"));
            }
            "CourseSection" => {
                let sid = o.set_id.ok_or(Fallback("checkpoint override set id"))?;
                if cdb::active_section_name(pool, course_id, sid).await?.is_none() {
                    return Err(Fallback("checkpoint override section"));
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
async fn destroy_override(pool: &canvas_db::PgPool, override_id: i64, via: Option<&'static str>, now: NaiveDateTime) -> Result<(), Fallback> {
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
    let attrs = av::load_override_attrs(pool, override_id).await.map_err(|_| Fallback("checkpoint override version yaml"))?;
    let mut lead: Vec<&str> = via.into_iter().collect();
    lead.extend(["workflow_state", "assignment_version", "quiz_id"]);
    let mut tx = pool.begin().await?;
    av::insert_typed_version(&mut tx, "AssignmentOverride", override_id, &attrs.version_yaml(&lead), av::OVERRIDE_KEEP, now).await?;
    tx.commit().await?;
    Ok(())
}

/// The updater's override pass: dates without an id replace the
/// checkpoint's overrides (each removed one takes its parent shell with it),
/// then each is created as on create.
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
) -> Result<bool, Fallback> {
    // `checkpoint.assignment_overrides`: deleted ones included
    let existing = cdb::checkpoint_overrides(pool, checkpoint_id).await?;
    for (id, _, _) in &existing {
        destroy_override(pool, *id, Some("assignment_id"), now).await?;
    }
    let mut parents: Vec<i64> = existing.iter().filter_map(|e| e.2).collect();
    parents.sort_unstable();
    parents.dedup();
    for p in parents {
        destroy_override(pool, p, None, now).await?;
    }
    for o in overrides {
        create_checkpoint_override(pool, course_id, root_account_id, checkpoint_id, parent_id, published, o, now).await?;
    }
    Ok(!existing.is_empty())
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
        return Err(Fallback("checkpoints not found"));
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
        super::destroy_assignment_saves(call, course_id, root_account_id, *id, *group, CHECKPOINT_DESTROY_LEAD, now).await?;
    }
    // the last destroy's `sync_parent_has_sub_flag` (the deleter's own
    // `update!` then finds the shared parent already unset)
    parent_has_sub_false(pool, parent_id, parent_lead, now).await?;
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
    let attrs = av::load_attrs(pool, parent_id).await.map_err(|_| Fallback("checkpoint parent version yaml"))?;
    let mut tx = pool.begin().await?;
    av::insert_version(&mut tx, parent_id, &attrs.version_yaml(lead), now).await?;
    tx.commit().await?;
    store::touch_assignment_group_of(pool, parent_id, now).await?;
    Ok(())
}
