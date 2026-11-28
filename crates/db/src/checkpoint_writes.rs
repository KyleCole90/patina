//! Writes `Checkpoints::DiscussionCheckpointCreatorService` makes for a
//! discussion checkpoint (a `SubAssignment` of a graded topic's assignment).

use chrono::{NaiveDate, NaiveDateTime};
use sqlx::{Error, PgPool};

/// The checkpoint's own attributes; the rest it inherits from the parent
/// (`attributes_to_inherit_from_parent`).
pub struct NewCheckpoint<'a> {
    pub parent_id: i64,
    pub tag: &'a str,
    pub points_possible: Option<f64>,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub all_day: bool,
    pub all_day_date: Option<NaiveDate>,
    pub lti_context_id: &'a str,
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
           p.position, p.workflow_state, $6, $6, $7, $8, TRUE, $9, p.root_account_id, p.id, 'SubAssignment', $10, FALSE \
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
    due_at: NaiveDateTime,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO scheduled_smart_alerts (context_type, alert_type, context_id, due_at, root_account_id, created_at, updated_at) \
         VALUES ($1, 'due_date_reminder', $2, $3, $4, $5, $5)",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(due_at)
    .bind(root_account_id)
    .bind(now)
    .execute(pool)
    .await
    .map(drop)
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
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub points_possible: Option<f64>,
    pub due_at: Option<NaiveDateTime>,
    pub only_visible_to_overrides: bool,
    pub all_day: bool,
    pub all_day_date: Option<NaiveDate>,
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
           c.unlock_at, c.lock_at, c.points_possible, c.due_at, COALESCE(c.only_visible_to_overrides, FALSE) AS only_visible_to_overrides, \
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
    pub unlock_at: Option<Option<NaiveDateTime>>,
    pub lock_at: Option<Option<NaiveDateTime>>,
    pub points_possible: Option<Option<f64>>,
    pub due_at: Option<(Option<NaiveDateTime>, bool, Option<NaiveDate>)>,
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
pub async fn update_smart_alert(pool: &PgPool, alert_id: i64, due_at: Option<NaiveDateTime>, now: NaiveDateTime) -> Result<(), Error> {
    match due_at {
        Some(d) => sqlx::query("UPDATE scheduled_smart_alerts SET due_at = $2, updated_at = $3 WHERE id = $1")
            .bind(alert_id)
            .bind(d)
            .bind(now)
            .execute(pool)
            .await
            .map(drop),
        None => sqlx::query("DELETE FROM scheduled_smart_alerts WHERE id = $1").bind(alert_id).execute(pool).await.map(drop),
    }
}
