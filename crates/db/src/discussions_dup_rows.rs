//! Reads and writes for `discussion_topics_api#duplicate` of a graded topic
//! beyond what the module duplicate shares: checkpoints whose overrides the
//! copy drops, and the copy's `insert_at` in its assignment group.

use chrono::NaiveDateTime;
use sqlx::PgPool;

use crate::modules_rows::PlainCheckpoint;

/// A checkpointed parent's `sub_assignments` for `duplicate`, which recreates
/// each from its own dates (`type: "everyone"`) and copies no override. `None`
/// when a child or the parent carries what the copy doesn't model (a peer
/// review sub, other children, an estimated duration).
pub async fn duplicable_checkpoints(pool: &PgPool, parent_id: i64) -> Result<Option<Vec<PlainCheckpoint>>, sqlx::Error> {
    let blocked: bool = sqlx::query_scalar(
        "SELECT NOT COALESCE((SELECT has_sub_assignments FROM public.assignments WHERE id = $1), false)
           OR EXISTS (SELECT 1 FROM public.assignments WHERE parent_assignment_id = $1 AND workflow_state <> 'deleted'
                      AND (type <> 'SubAssignment' OR sub_assignment_tag NOT IN ('reply_to_topic', 'reply_to_entry')))
           OR EXISTS (SELECT 1 FROM public.estimated_durations WHERE assignment_id IN
                      (SELECT id FROM public.assignments WHERE id = $1 OR parent_assignment_id = $1))",
    )
    .bind(parent_id)
    .fetch_one(pool)
    .await?;
    if blocked {
        return Ok(None);
    }
    // `sub_assignments.each`: the association's SQL, no ORDER BY
    let rows = sqlx::query_as(
        "SELECT id, sub_assignment_tag AS tag, points_possible, due_at, unlock_at, lock_at FROM public.assignments
         WHERE type = 'SubAssignment' AND parent_assignment_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(parent_id)
    .fetch_all(pool)
    .await?;
    Ok(Some(rows))
}

/// An assignment's `position`.
pub async fn assignment_list_position(pool: &PgPool, id: i64) -> Result<Option<i32>, sqlx::Error> {
    sqlx::query_scalar::<_, Option<i32>>("SELECT position FROM public.assignments WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

/// acts_as_list `insert_at(position)` for an assignment in its group's list
/// (every row of the table with the same `assignment_group_id`, any type or
/// state): shift the rows between, then `update_attribute(:position)`.
/// Returns false when the assignment is already there (no save).
pub async fn assignment_insert_at(pool: &PgPool, id: i64, position: i32, now: NaiveDateTime) -> Result<bool, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let (group, current): (Option<i64>, Option<i32>) =
        sqlx::query_as("SELECT assignment_group_id, position FROM assignments WHERE id = $1")
            .bind(scope.stored(id)?)
            .fetch_one(&mut *scope.tx)
            .await?;
    let Some(group) = group else {
        return Ok(false);
    };
    if current == Some(position) {
        return Ok(false);
    }
    match current {
        Some(cur) if position < cur => {
            sqlx::query(
                "UPDATE assignments SET position = position + 1 \
                 WHERE assignment_group_id = $1 AND position BETWEEN $2 AND $3",
            )
            .bind(group)
            .bind(position)
            .bind(cur - 1)
            .execute(&mut *scope.tx)
            .await?;
        }
        Some(cur) => {
            sqlx::query(
                "UPDATE assignments SET position = position - 1 \
                 WHERE assignment_group_id = $1 AND position BETWEEN $2 AND $3",
            )
            .bind(group)
            .bind(cur + 1)
            .bind(position)
            .execute(&mut *scope.tx)
            .await?;
        }
        None => {
            sqlx::query("UPDATE assignments SET position = position + 1 WHERE assignment_group_id = $1 AND position >= $2")
                .bind(group)
                .bind(position)
                .execute(&mut *scope.tx)
                .await?;
        }
    }
    sqlx::query("UPDATE assignments SET position = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(position)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(true)
}
