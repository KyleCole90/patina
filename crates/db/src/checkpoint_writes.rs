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
