//! Writes `Checkpoints::DiscussionCheckpointCreatorService` makes for a
//! discussion checkpoint (a `SubAssignment` of a graded topic's assignment).

use chrono::NaiveDateTime;
use sqlx::{Error, PgPool};

/// The checkpoint's own attributes; the rest it inherits from the parent
/// (`attributes_to_inherit_from_parent`).
pub struct NewCheckpoint<'a> {
    pub parent_id: i64,
    pub tag: &'a str,
    pub points_possible: Option<f64>,
    pub due_at: Option<crate::civil_date::WideTime>,
    pub unlock_at: Option<crate::civil_date::WideTime>,
    pub lock_at: Option<crate::civil_date::WideTime>,
    pub all_day: bool,
    pub all_day_date: Option<crate::civil_date::CivilDate>,
    pub lti_context_id: &'a str,
    pub only_visible_to_overrides: bool,
    pub now: NaiveDateTime,
}

/// `assignment.sub_assignments.create!(checkpoint_attributes)`.
pub async fn insert_checkpoint(pool: &PgPool, c: &NewCheckpoint<'_>) -> Result<i64, Error> {
    sqlx::query_scalar(
        "INSERT INTO assignments (title, description, due_at, unlock_at, lock_at, points_possible, grading_type, \
           submission_types, context_id, context_type, assignment_group_id, grading_standard_id, group_category_id, \
           grade_group_students_individually, position, workflow_state, created_at, updated_at, all_day, all_day_date, \
           muted, lti_context_id, root_account_id, parent_assignment_id, type, sub_assignment_tag, only_visible_to_overrides) \
         SELECT p.title, p.description, $2, $3, $4, $5, p.grading_type, p.submission_types, p.context_id, p.context_type, \
           p.assignment_group_id, p.grading_standard_id, p.group_category_id, p.grade_group_students_individually, \
           p.position, p.workflow_state, $6, $6, $7, $8, TRUE, $9, p.root_account_id, p.id, 'SubAssignment', $10, $11 \
         FROM assignments p WHERE p.id = $1 RETURNING id",
    )
    .bind(c.parent_id)
    .bind(c.due_at)
    .bind(c.unlock_at)
    .bind(c.lock_at)
    .bind(c.points_possible)
    .bind(c.now)
    .bind(c.all_day)
    .bind(c.all_day_date)
    .bind(c.lti_context_id)
    .bind(c.tag)
    .bind(c.only_visible_to_overrides)
    .fetch_one(pool)
    .await
}

/// `discussion_topic.update!(reply_to_entry_required_count:)`.
pub async fn set_reply_to_entry_required_count(pool: &PgPool, topic_id: i64, count: i32, now: NaiveDateTime) -> Result<(), Error> {
    sqlx::query("UPDATE discussion_topics SET reply_to_entry_required_count = $2, updated_at = $3 WHERE id = $1")
        .bind(topic_id)
        .bind(count)
        .bind(now)
        .execute(pool)
        .await
        .map(drop)
}

/// `update_due_date_smart_alerts` for a new published assignment due in the future.
pub async fn insert_due_date_smart_alert(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    due_at: crate::civil_date::WideTime,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;
    sqlx::query(
        "INSERT INTO scheduled_smart_alerts (context_type, alert_type, context_id, due_at, root_account_id, created_at, updated_at) \
         VALUES ($1, 'due_date_reminder', $2, $3, $4, $5, $5)",
    )
    .bind(context_type)
    .bind(scope.stored(context_id)?)
    .bind(due_at)
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await
}

/// `Checkpoints::AssignmentAggregatorService`: the parent's points are its
/// checkpoints' sum, its `updated_at` the latest of them (`update_columns`).
pub async fn aggregate_checkpoint_parent(pool: &PgPool, parent_id: i64) -> Result<(), Error> {
    sqlx::query(
        "UPDATE assignments p SET \
           points_possible = (SELECT SUM(c.points_possible) FROM assignments c WHERE c.parent_assignment_id = p.id AND c.workflow_state <> 'deleted'), \
           updated_at = GREATEST(p.updated_at, (SELECT MAX(c.updated_at) FROM assignments c WHERE c.parent_assignment_id = p.id AND c.workflow_state <> 'deleted')) \
         WHERE p.id = $1",
    )
    .bind(parent_id)
    .execute(pool)
    .await
    .map(drop)
}

pub async fn assignment_workflow_state(pool: &PgPool, id: i64) -> Result<Option<String>, Error> {
    sqlx::query_scalar("SELECT workflow_state FROM assignments WHERE id = $1").bind(id).fetch_optional(pool).await
}

/// A checkpoint's own columns and the parent's it inherits, for
/// `checkpoint_attributes_for_update`.
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct CheckpointPair {
    pub id: i64,
    pub has_active_overrides: bool,
    pub smart_alert_id: Option<i64>,
    pub c_assignment_group_id: Option<i64>,
    pub p_assignment_group_id: Option<i64>,
    pub c_description: Option<String>,
    pub p_description: Option<String>,
    pub c_grade_group_students_individually: Option<bool>,
    pub p_grade_group_students_individually: Option<bool>,
    pub c_grading_type: Option<String>,
    pub p_grading_type: Option<String>,
    pub c_grading_standard_id: Option<i64>,
    pub p_grading_standard_id: Option<i64>,
    pub c_group_category_id: Option<i64>,
    pub p_group_category_id: Option<i64>,
    pub c_position: Option<i32>,
    pub p_position: Option<i32>,
    pub c_submission_types: Option<String>,
    pub p_submission_types: Option<String>,
    pub c_title: Option<String>,
    pub p_title: Option<String>,
    pub c_workflow_state: String,
    pub p_workflow_state: String,
    pub unlock_at: Option<crate::civil_date::WideTime>,
    pub lock_at: Option<crate::civil_date::WideTime>,
    pub p_unlock_at: Option<crate::civil_date::WideTime>,
    pub p_lock_at: Option<crate::civil_date::WideTime>,
    pub points_possible: Option<f64>,
    pub due_at: Option<crate::civil_date::WideTime>,
    pub only_visible_to_overrides: bool,
    pub all_day: bool,
    pub all_day_date: Option<crate::civil_date::CivilDate>,
}

pub async fn checkpoint_pair(pool: &PgPool, parent_id: i64, tag: &str) -> Result<Option<CheckpointPair>, Error> {
    sqlx::query_as(
        "SELECT c.id, \
           EXISTS(SELECT 1 FROM assignment_overrides o WHERE o.assignment_id = c.id AND o.workflow_state = 'active') AS has_active_overrides, \
           (SELECT a.id FROM scheduled_smart_alerts a WHERE a.context_type = 'SubAssignment' AND a.context_id = c.id AND a.alert_type = 'due_date_reminder' ORDER BY a.id LIMIT 1) AS smart_alert_id, \
           c.assignment_group_id AS c_assignment_group_id, p.assignment_group_id AS p_assignment_group_id, \
           c.description AS c_description, p.description AS p_description, \
           c.grade_group_students_individually AS c_grade_group_students_individually, p.grade_group_students_individually AS p_grade_group_students_individually, \
           c.grading_type AS c_grading_type, p.grading_type AS p_grading_type, \
           c.grading_standard_id AS c_grading_standard_id, p.grading_standard_id AS p_grading_standard_id, \
           c.group_category_id AS c_group_category_id, p.group_category_id AS p_group_category_id, \
           c.position AS c_position, p.position AS p_position, \
           c.submission_types AS c_submission_types, p.submission_types AS p_submission_types, \
           c.title AS c_title, p.title AS p_title, c.workflow_state AS c_workflow_state, p.workflow_state AS p_workflow_state, \
           c.unlock_at, c.lock_at, p.unlock_at AS p_unlock_at, p.lock_at AS p_lock_at, \
           c.points_possible, c.due_at, COALESCE(c.only_visible_to_overrides, FALSE) AS only_visible_to_overrides, \
           COALESCE(c.all_day, FALSE) AS all_day, c.all_day_date \
         FROM assignments c JOIN assignments p ON p.id = c.parent_assignment_id \
         WHERE c.parent_assignment_id = $1 AND c.sub_assignment_tag = $2 AND c.workflow_state <> 'deleted' AND c.type = 'SubAssignment' \
         ORDER BY c.id LIMIT 1",
    )
    .bind(parent_id)
    .bind(tag)
    .fetch_optional(pool)
    .await
}

/// The changed checkpoint columns the updater saves (`None` leaves a column).
#[derive(Default)]
pub struct CheckpointChanges {
    pub assignment_group_id: Option<Option<i64>>,
    pub description: Option<Option<String>>,
    pub grade_group_students_individually: Option<Option<bool>>,
    pub grading_type: Option<Option<String>>,
    pub grading_standard_id: Option<Option<i64>>,
    pub group_category_id: Option<Option<i64>>,
    pub position: Option<Option<i32>>,
    pub submission_types: Option<Option<String>>,
    pub title: Option<Option<String>>,
    pub workflow_state: Option<String>,
    pub unlock_at: Option<Option<crate::civil_date::WideTime>>,
    pub lock_at: Option<Option<crate::civil_date::WideTime>>,
    pub points_possible: Option<Option<f64>>,
    pub due_at: Option<(Option<crate::civil_date::WideTime>, bool, Option<crate::civil_date::CivilDate>)>,
    pub only_visible_to_overrides: Option<bool>,
}

pub async fn update_checkpoint(pool: &PgPool, id: i64, ch: &CheckpointChanges, now: NaiveDateTime) -> Result<(), Error> {
    let mut sets: Vec<String> = Vec::new();
    let mut n = 1;
    let mut next = |col: &str, sets: &mut Vec<String>| {
        n += 1;
        sets.push(format!("{col} = ${n}"));
    };
    if ch.assignment_group_id.is_some() { next("assignment_group_id", &mut sets); }
    if ch.description.is_some() { next("description", &mut sets); }
    if ch.grade_group_students_individually.is_some() { next("grade_group_students_individually", &mut sets); }
    if ch.grading_type.is_some() { next("grading_type", &mut sets); }
    if ch.grading_standard_id.is_some() { next("grading_standard_id", &mut sets); }
    if ch.group_category_id.is_some() { next("group_category_id", &mut sets); }
    if ch.position.is_some() { next("position", &mut sets); }
    if ch.submission_types.is_some() { next("submission_types", &mut sets); }
    if ch.title.is_some() { next("title", &mut sets); }
    if ch.workflow_state.is_some() { next("workflow_state", &mut sets); }
    if ch.unlock_at.is_some() { next("unlock_at", &mut sets); }
    if ch.lock_at.is_some() { next("lock_at", &mut sets); }
    if ch.points_possible.is_some() { next("points_possible", &mut sets); }
    if ch.due_at.is_some() {
        next("due_at", &mut sets);
        next("all_day", &mut sets);
        next("all_day_date", &mut sets);
    }
    if ch.only_visible_to_overrides.is_some() { next("only_visible_to_overrides", &mut sets); }
    next("updated_at", &mut sets);
    let sql = format!("UPDATE assignments SET {} WHERE id = $1", sets.join(", "));
    let mut q = sqlx::query(&sql).bind(id);
    if let Some(v) = &ch.assignment_group_id { q = q.bind(*v); }
    if let Some(v) = &ch.description { q = q.bind(v.clone()); }
    if let Some(v) = &ch.grade_group_students_individually { q = q.bind(*v); }
    if let Some(v) = &ch.grading_type { q = q.bind(v.clone()); }
    if let Some(v) = &ch.grading_standard_id { q = q.bind(*v); }
    if let Some(v) = &ch.group_category_id { q = q.bind(*v); }
    if let Some(v) = &ch.position { q = q.bind(*v); }
    if let Some(v) = &ch.submission_types { q = q.bind(v.clone()); }
    if let Some(v) = &ch.title { q = q.bind(v.clone()); }
    if let Some(v) = &ch.workflow_state { q = q.bind(v.clone()); }
    if let Some(v) = &ch.unlock_at { q = q.bind(*v); }
    if let Some(v) = &ch.lock_at { q = q.bind(*v); }
    if let Some(v) = &ch.points_possible { q = q.bind(*v); }
    if let Some((d, ad, add)) = &ch.due_at {
        q = q.bind(*d).bind(*ad).bind(*add);
    }
    if let Some(v) = &ch.only_visible_to_overrides { q = q.bind(*v); }
    q.bind(now).execute(pool).await.map(drop)
}

/// The due date reminder follows the due date (`update_due_date_smart_alerts`).
pub async fn update_smart_alert(pool: &PgPool, alert_id: i64, due_at: Option<crate::civil_date::WideTime>, now: NaiveDateTime) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, alert_id).await?;
    let local_id = scope.stored(alert_id)?;
    match due_at {
        Some(d) => {
            sqlx::query("UPDATE scheduled_smart_alerts SET due_at = $2, updated_at = $3 WHERE id = $1")
                .bind(local_id)
                .bind(d)
                .bind(now)
                .execute(&mut *scope.tx)
                .await?;
        }
        None => {
            sqlx::query("DELETE FROM scheduled_smart_alerts WHERE id = $1")
                .bind(local_id)
                .execute(&mut *scope.tx)
                .await?;
        }
    }
    scope.tx.commit().await
}

/// One `assignment_overrides` row a checkpoint date writes: the checkpoint's
/// own (with `parent_override_id`) or the parent's "shell" (no due date).
/// Both are saved with `dont_touch_assignment`.
pub struct CheckpointOverrideRow<'a> {
    pub assignment_id: i64,
    pub assignment_version: i32,
    pub root_account_id: i64,
    pub parent_override_id: Option<i64>,
    pub set_type: &'a str,
    pub set_id: Option<i64>,
    pub title: &'a str,
    pub due_at: Option<crate::civil_date::WideTime>,
    pub all_day: Option<bool>,
    pub all_day_date: Option<crate::civil_date::CivilDate>,
    pub unlock_at: Option<crate::civil_date::WideTime>,
    pub lock_at: Option<crate::civil_date::WideTime>,
    /// due, unlock and lock `*_overridden`
    pub overridden: [bool; 3],
    pub unassign_item: bool,
    pub now: NaiveDateTime,
}

/// `apply_overridden_dates` then `save!` on a new override: every date is
/// overridden (`override_due_at(nil)` for a shell).
pub async fn insert_checkpoint_override(pool: &PgPool, o: &CheckpointOverrideRow<'_>) -> Result<i64, Error> {
    sqlx::query_scalar(
        "INSERT INTO assignment_overrides (assignment_id, assignment_version, root_account_id, parent_override_id, \
           set_type, set_id, title, workflow_state, due_at_overridden, due_at, all_day, all_day_date, \
           unlock_at_overridden, unlock_at, lock_at_overridden, lock_at, unassign_item, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, 'active', $15, $8, $9, $10, $16, $11, $17, $12, $13, $14, $14) RETURNING id",
    )
    .bind(o.assignment_id)
    .bind(o.assignment_version)
    .bind(o.root_account_id)
    .bind(o.parent_override_id)
    .bind(o.set_type)
    .bind(o.set_id)
    .bind(o.title)
    .bind(o.due_at)
    .bind(o.all_day)
    .bind(o.all_day_date)
    .bind(o.unlock_at)
    .bind(o.lock_at)
    .bind(o.unassign_item)
    .bind(o.now)
    .bind(o.overridden[0])
    .bind(o.overridden[1])
    .bind(o.overridden[2])
    .fetch_one(pool)
    .await
}

/// `override.assignment_override_students.build(user_id:)` saved with the override.
pub async fn insert_override_students(
    pool: &PgPool,
    assignment_id: i64,
    override_id: i64,
    user_ids: &[i64],
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(), Error> {
    for uid in user_ids {
        sqlx::query(
            "INSERT INTO assignment_override_students (assignment_id, assignment_override_id, user_id, workflow_state, \
               root_account_id, created_at, updated_at) VALUES ($1, $2, $3, 'active', $4, $5, $5)",
        )
        .bind(assignment_id)
        .bind(override_id)
        .bind(uid)
        .bind(root_account_id)
        .bind(now)
        .execute(pool)
        .await?;
    }
    Ok(())
}

/// `course.all_students.where(id:).pluck(:id).uniq`.
pub async fn course_student_ids(pool: &PgPool, course_id: i64, ids: &[i64]) -> Result<Vec<i64>, Error> {
    let rows: Vec<i64> = sqlx::query_scalar(
        "SELECT u.id FROM users u JOIN enrollments e ON e.user_id = u.id \
         WHERE e.course_id = $1 AND e.workflow_state <> 'deleted' \
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') AND u.id = ANY($2)",
    )
    .bind(course_id)
    .bind(ids)
    .fetch_all(pool)
    .await?;
    let mut out = Vec::new();
    for r in rows {
        if !out.contains(&r) {
            out.push(r);
        }
    }
    Ok(out)
}

/// `existing_parent_override`: the parent's first active ADHOC override
/// holding every one of `student_ids`.
pub async fn parent_adhoc_override(pool: &PgPool, parent_id: i64, student_ids: &[i64]) -> Result<Option<i64>, Error> {
    sqlx::query_scalar(
        "SELECT o.id FROM assignment_overrides o WHERE o.assignment_id = $1 AND o.workflow_state = 'active' \
           AND o.set_type = 'ADHOC' AND o.id IN (SELECT assignment_override_id FROM assignment_override_students \
             WHERE user_id = ANY($2) AND assignment_id = $1 GROUP BY assignment_override_id \
             HAVING COUNT(DISTINCT user_id) = $3) ORDER BY o.id LIMIT 1",
    )
    .bind(parent_id)
    .bind(student_ids)
    .bind(student_ids.len() as i64)
    .fetch_optional(pool)
    .await
}

/// `parent_assignment.active_assignment_overrides.find_by(set:)`.
pub async fn parent_set_override(pool: &PgPool, parent_id: i64, set_type: &str, set_id: i64) -> Result<Option<i64>, Error> {
    sqlx::query_scalar(
        "SELECT id FROM assignment_overrides WHERE assignment_id = $1 AND workflow_state = 'active' \
           AND set_type = $2 AND set_id = $3 ORDER BY id LIMIT 1",
    )
    .bind(parent_id)
    .bind(set_type)
    .bind(set_id)
    .fetch_optional(pool)
    .await
}

/// `active_course_sections.find(id)`: the section's name.
pub async fn active_section_name(pool: &PgPool, course_id: i64, section_id: i64) -> Result<Option<String>, Error> {
    sqlx::query_scalar("SELECT name FROM course_sections WHERE id = $1 AND course_id = $2 AND workflow_state <> 'deleted'")
        .bind(section_id)
        .bind(course_id)
        .fetch_optional(pool)
        .await
}

/// `ScheduledSmartAlert.upsert` for an override (`update_due_date_smart_alerts`).
pub async fn upsert_override_smart_alert(
    pool: &PgPool,
    override_id: i64,
    due_at: crate::civil_date::WideTime,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, override_id).await?;
    let local_ov = scope.stored(override_id)?;
    let n = sqlx::query(
        "UPDATE scheduled_smart_alerts SET due_at = $2, updated_at = $3 \
         WHERE context_type = 'AssignmentOverride' AND context_id = $1 AND alert_type = 'due_date_reminder'",
    )
    .bind(local_ov)
    .bind(due_at)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?
    .rows_affected();
    if n == 0 {
        sqlx::query(
            "INSERT INTO scheduled_smart_alerts (context_type, alert_type, context_id, due_at, root_account_id, created_at, updated_at) \
             VALUES ('AssignmentOverride', 'due_date_reminder', $1, $2, $3, $4, $4)",
        )
        .bind(local_ov)
        .bind(due_at)
        .bind(scope.stored(root_account_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    }
    scope.tx.commit().await
}

/// The parent's `only_visible_to_overrides` (`update_assignment` compares it).
pub async fn only_visible_to_overrides(pool: &PgPool, assignment_id: i64) -> Result<bool, Error> {
    let v: Option<bool> = sqlx::query_scalar("SELECT only_visible_to_overrides FROM assignments WHERE id = $1")
        .bind(assignment_id)
        .fetch_one(pool)
        .await?;
    Ok(v.unwrap_or(false))
}

/// All the checkpoint's overrides, deleted ones too: (id, set_type, parent_override_id).
pub async fn checkpoint_overrides(pool: &PgPool, checkpoint_id: i64) -> Result<Vec<(i64, String, Option<i64>)>, Error> {
    sqlx::query_as(
        "SELECT id, set_type, parent_override_id FROM assignment_overrides \
         WHERE assignment_id = $1 ORDER BY id",
    )
    .bind(checkpoint_id)
    .fetch_all(pool)
    .await
}

/// The course's name (a "Course" override's title).
pub async fn course_name(pool: &PgPool, course_id: i64) -> Result<String, Error> {
    let n: Option<String> = sqlx::query_scalar("SELECT name FROM courses WHERE id = $1").bind(course_id).fetch_one(pool).await?;
    Ok(n.unwrap_or_default())
}

/// An override's assignment, state and `assignment_version`.
pub async fn override_state(pool: &PgPool, override_id: i64) -> Result<Option<(i64, bool, Option<i32>)>, Error> {
    let row: Option<(Option<i64>, String, Option<i32>)> =
        sqlx::query_as("SELECT assignment_id, workflow_state, assignment_version FROM assignment_overrides WHERE id = $1")
            .bind(override_id)
            .fetch_optional(pool)
            .await?;
    Ok(row.and_then(|(a, w, v)| a.map(|a| (a, w == "active", v))))
}

/// `touch_assignment` without a change to the override itself.
pub async fn touch_assignment(pool: &PgPool, assignment_id: i64, now: NaiveDateTime) -> Result<(), Error> {
    sqlx::query("UPDATE assignments SET updated_at = $2 WHERE id = $1").bind(assignment_id).bind(now).execute(pool).await.map(drop)
}

/// `child_overrides`: every override pointing at this one.
pub async fn child_override_ids(pool: &PgPool, override_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar("SELECT id FROM assignment_overrides WHERE parent_override_id = $1 ORDER BY id")
        .bind(override_id)
        .fetch_all(pool)
        .await
}

/// `AssignmentOverride#destroy`'s writes for one active override: its
/// students and the row soft-deleted, its smart alerts removed, and the
/// assignment touched (`touch_assignment`).
pub async fn soft_delete_override(
    pool: &PgPool,
    override_id: i64,
    assignment_id: i64,
    assignment_version: i32,
    now: NaiveDateTime,
) -> Result<(), Error> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "UPDATE assignment_override_students SET workflow_state = 'deleted', updated_at = $2 \
         WHERE assignment_override_id = $1 AND workflow_state = 'active'",
    )
    .bind(override_id)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE assignment_overrides SET workflow_state = 'deleted', assignment_version = $2, updated_at = $3 WHERE id = $1")
        .bind(override_id)
        .bind(assignment_version)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM scheduled_smart_alerts WHERE context_type = 'AssignmentOverride' AND context_id = $1")
        .bind(override_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE assignments SET updated_at = $2 WHERE id = $1")
        .bind(assignment_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// The parent's fields `update_assignment` sets: (only_visible_to_overrides,
/// has_sub_assignments, due_at, all_day, all_day_date).
pub async fn parent_checkpoint_fields(
    pool: &PgPool,
    parent_id: i64,
) -> Result<(Option<bool>, bool, Option<crate::civil_date::WideTime>, bool, Option<crate::civil_date::CivilDate>), Error> {
    let r: (Option<bool>, Option<bool>, Option<crate::civil_date::WideTime>, Option<bool>, Option<crate::civil_date::CivilDate>) = sqlx::query_as(
        "SELECT only_visible_to_overrides, has_sub_assignments, due_at, all_day, all_day_date FROM assignments WHERE id = $1",
    )
    .bind(parent_id)
    .fetch_one(pool)
    .await?;
    Ok((r.0, r.1.unwrap_or(false), r.2, r.3.unwrap_or(false), r.4))
}

/// `@assignment.save!` after `update_assignment`'s attributes.
pub async fn update_checkpoint_parent(
    pool: &PgPool,
    parent_id: i64,
    only_visible: bool,
    all_day: bool,
    all_day_date: Option<crate::civil_date::CivilDate>,
    now: NaiveDateTime,
) -> Result<(), Error> {
    sqlx::query(
        "UPDATE assignments SET only_visible_to_overrides = $2, has_sub_assignments = TRUE, due_at = NULL, \
           all_day = $3, all_day_date = $4, updated_at = $5 WHERE id = $1",
    )
    .bind(parent_id)
    .bind(only_visible)
    .bind(all_day)
    .bind(all_day_date)
    .bind(now)
    .execute(pool)
    .await
    .map(drop)
}

/// `update_due_date_smart_alerts` for an assignment that lost its due date.
pub async fn delete_assignment_smart_alert(pool: &PgPool, assignment_id: i64) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    sqlx::query("DELETE FROM scheduled_smart_alerts WHERE context_type = 'Assignment' AND context_id = $1 AND alert_type = 'due_date_reminder'")
        .bind(scope.stored(assignment_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await
}

/// `assignment.sub_assignments` (active) with their groups. Rails imposes no order here,
/// so keep the database order for the checkpoint destroy versions.
pub async fn active_checkpoints(pool: &PgPool, parent_id: i64) -> Result<Vec<(i64, Option<i64>)>, Error> {
    sqlx::query_as(
        "SELECT id, assignment_group_id FROM assignments WHERE parent_assignment_id = $1 AND type = 'SubAssignment' \
           AND workflow_state <> 'deleted'",
    )
    .bind(parent_id)
    .fetch_all(pool)
    .await
}

/// `active_assignment_overrides` ids.
pub async fn active_override_ids(pool: &PgPool, assignment_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar("SELECT id FROM assignment_overrides WHERE assignment_id = $1 AND workflow_state = 'active' ORDER BY id")
        .bind(assignment_id)
        .fetch_all(pool)
        .await
}

/// `update!(has_sub_assignments: false)`.
pub async fn clear_has_sub_assignments(pool: &PgPool, parent_id: i64, now: NaiveDateTime) -> Result<(), Error> {
    sqlx::query("UPDATE assignments SET has_sub_assignments = FALSE, updated_at = $2 WHERE id = $1")
        .bind(parent_id)
        .bind(now)
        .execute(pool)
        .await
        .map(drop)
}

/// One override's columns the checkpoint updater services read and write.
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct OverrideDates {
    pub id: i64,
    pub assignment_id: Option<i64>,
    pub set_type: Option<String>,
    pub set_id: Option<i64>,
    pub workflow_state: String,
    pub parent_override_id: Option<i64>,
    pub due_at: Option<crate::civil_date::WideTime>,
    pub due_at_overridden: bool,
    pub all_day: Option<bool>,
    pub all_day_date: Option<crate::civil_date::CivilDate>,
    pub unlock_at: Option<crate::civil_date::WideTime>,
    pub unlock_at_overridden: bool,
    pub lock_at: Option<crate::civil_date::WideTime>,
    pub lock_at_overridden: bool,
    pub assignment_version: Option<i32>,
}

pub async fn override_dates(pool: &PgPool, id: i64) -> Result<Option<OverrideDates>, Error> {
    sqlx::query_as(
        "SELECT id, assignment_id, set_type, set_id, workflow_state, parent_override_id, due_at, due_at_overridden, \
           all_day, all_day_date, unlock_at, unlock_at_overridden, lock_at, lock_at_overridden, assignment_version \
         FROM assignment_overrides WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `parent_override.child_overrides` (no order, as Rails loads them) with
/// each child's assignment's `sub_assignment_tag`.
pub async fn child_overrides_with_tags(pool: &PgPool, parent_override_id: i64) -> Result<Vec<(i64, Option<String>)>, Error> {
    let kids: Vec<(i64, Option<i64>)> =
        sqlx::query_as("SELECT id, assignment_id FROM assignment_overrides WHERE parent_override_id = $1")
            .bind(parent_override_id)
            .fetch_all(pool)
            .await?;
    let mut out = Vec::with_capacity(kids.len());
    for (id, asg) in kids {
        let tag: Option<String> = match asg {
            Some(a) => sqlx::query_scalar("SELECT sub_assignment_tag FROM assignments WHERE id = $1")
                .bind(a)
                .fetch_optional(pool)
                .await?
                .flatten(),
            None => None,
        };
        out.push((id, tag));
    }
    Ok(out)
}

/// An override's active students' user ids.
pub async fn override_student_ids(pool: &PgPool, override_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT user_id FROM assignment_override_students WHERE assignment_override_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(override_id)
    .fetch_all(pool)
    .await
}

/// A course group for a "Group" override: (name, non_collaborative,
/// active, group_category_id).
pub async fn course_group(pool: &PgPool, course_id: i64, group_id: i64) -> Result<Option<(String, bool, bool, Option<i64>)>, Error> {
    let row: Option<(Option<String>, Option<bool>, String, Option<i64>)> = sqlx::query_as(
        "SELECT name, non_collaborative, workflow_state, group_category_id FROM groups \
         WHERE id = $1 AND context_type = 'Course' AND context_id = $2",
    )
    .bind(group_id)
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(n, nc, w, gc)| (n.unwrap_or_default(), nc.unwrap_or(false), w != "deleted", gc)))
}

/// `apply_overridden_dates` then `save!` on a loaded override: every date
/// overridden, the assignment's current version stamped.
#[allow(clippy::too_many_arguments)]
pub async fn update_override_dates(
    pool: &PgPool,
    id: i64,
    overridden: [bool; 3],
    due_at: Option<crate::civil_date::WideTime>,
    all_day: bool,
    all_day_date: Option<crate::civil_date::CivilDate>,
    unlock_at: Option<crate::civil_date::WideTime>,
    lock_at: Option<crate::civil_date::WideTime>,
    assignment_version: i32,
    now: NaiveDateTime,
) -> Result<(), Error> {
    sqlx::query(
        "UPDATE assignment_overrides SET due_at_overridden = $9, due_at = $2, all_day = $3, all_day_date = $4, \
           unlock_at_overridden = $10, unlock_at = $5, lock_at_overridden = $11, lock_at = $6, assignment_version = $7, \
           updated_at = $8 WHERE id = $1",
    )
    .bind(id)
    .bind(due_at)
    .bind(all_day)
    .bind(all_day_date)
    .bind(unlock_at)
    .bind(lock_at)
    .bind(assignment_version)
    .bind(now)
    .bind(overridden[0])
    .bind(overridden[1])
    .bind(overridden[2])
    .execute(pool)
    .await
    .map(drop)
}

/// `ScheduledSmartAlert.find_by(...)&.destroy` for an override.
pub async fn delete_override_smart_alert(pool: &PgPool, override_id: i64) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, override_id).await?;
    sqlx::query("DELETE FROM scheduled_smart_alerts WHERE context_type = 'AssignmentOverride' AND context_id = $1 AND alert_type = 'due_date_reminder'")
        .bind(scope.stored(override_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await
}

/// The topic's `reply_to_entry_required_count` and the parent assignment's
/// `effective_group_category_id` (its own, else the topic's).
pub async fn topic_checkpoint_context(pool: &PgPool, topic_id: i64, parent_id: i64) -> Result<(Option<i32>, Option<i64>), Error> {
    sqlx::query_as(
        "SELECT t.reply_to_entry_required_count, COALESCE(a.group_category_id, t.group_category_id) \
         FROM discussion_topics t, assignments a WHERE t.id = $1 AND a.id = $2",
    )
    .bind(topic_id)
    .bind(parent_id)
    .fetch_one(pool)
    .await
}

/// `update_from_sub_assignment`: the parent takes the checkpoint's
/// availability dates.
pub async fn set_parent_availability(
    pool: &PgPool,
    parent_id: i64,
    unlock_at: Option<crate::civil_date::WideTime>,
    lock_at: Option<crate::civil_date::WideTime>,
    now: NaiveDateTime,
) -> Result<(), Error> {
    sqlx::query("UPDATE assignments SET unlock_at = $2, lock_at = $3, updated_at = $4 WHERE id = $1")
        .bind(parent_id)
        .bind(unlock_at)
        .bind(lock_at)
        .bind(now)
        .execute(pool)
        .await
        .map(drop)
}

pub async fn rename_override(pool: &PgPool, id: i64, title: &str, now: NaiveDateTime) -> Result<(), Error> {
    sqlx::query(
        "WITH changed AS (
             UPDATE assignment_overrides SET title = $2, updated_at = $3 WHERE id = $1
             RETURNING assignment_id
         ) UPDATE assignments SET updated_at = $3 WHERE id IN (SELECT assignment_id FROM changed)",
    )
    .bind(id)
    .bind(title)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}
