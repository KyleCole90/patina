//! Writes for the outcome GraphQL mutations (wave 12, graphql-writes):
//! `UpdateLearningOutcome`, `CreateLearningOutcome`, `CreateLearningOutcomeGroup`,
//! `MoveOutcomeLinks`, `DeleteOutcomeLinks`, `SetOutcomeFriendlyDescription`.

use chrono::NaiveDateTime;
use sqlx::{Error, FromRow, PgPool};

#[derive(Clone, Debug, FromRow)]
pub struct OutcomeLinkRow {
    pub id: i64,
    pub content_id: i64,
    pub context_type: String,
    pub context_id: i64,
    pub associated_asset_id: i64,
}

const LINK_COLS: &str = "id, content_id, context_type, context_id, associated_asset_id";
const LINK_WHERE: &str = "workflow_state = 'active' AND tag_type = 'learning_outcome_association' \
     AND associated_asset_type = 'LearningOutcomeGroup' AND content_type = 'LearningOutcome'";

/// `LearningOutcome.active.find_by(id:)` (the workflow `active` scope).
pub async fn active_outcome_exists(pool: &PgPool, id: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM learning_outcomes WHERE id = $1 AND workflow_state = 'active')",
    )
    .bind(id)
    .fetch_one(pool)
    .await
}

/// `ContentTag.active.learning_outcome_links.where(id: ids)` in `find_each` (id) order,
/// optionally limited to one context.
pub async fn active_links(
    pool: &PgPool,
    ids: &[i64],
    context: Option<(&str, i64)>,
) -> Result<Vec<OutcomeLinkRow>, Error> {
    match context {
        Some((ct, cid)) => {
            let sql = format!(
                "SELECT {LINK_COLS} FROM content_tags WHERE {LINK_WHERE} \
                 AND context_type = $2 AND context_id = $3 AND id = ANY($1) ORDER BY id"
            );
            sqlx::query_as(&sql).bind(ids).bind(ct).bind(cid).fetch_all(pool).await
        }
        None => {
            let sql = format!(
                "SELECT {LINK_COLS} FROM content_tags WHERE {LINK_WHERE} AND id = ANY($1) ORDER BY id"
            );
            sqlx::query_as(&sql).bind(ids).fetch_all(pool).await
        }
    }
}

/// `ContentTag.where(id: ids)` as Rails runs it: no ORDER BY, so rows come back in
/// the same order Postgres gives Rails for the same state.
pub async fn tags_unordered(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, i64)>, Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(associated_asset_id, 0) FROM content_tags WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `ContentTag#touch_context_if_learning_outcome`.
pub async fn touch_context(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    now: NaiveDateTime,
) -> Result<(), Error> {
    let sql = match context_type {
        "Course" => "UPDATE courses SET updated_at = $2 WHERE id = $1",
        "Account" => "UPDATE accounts SET updated_at = $2 WHERE id = $1",
        _ => return Ok(()),
    };
    sqlx::query(sql).bind(context_id).bind(now).execute(pool).await?;
    Ok(())
}

/// `LearningOutcomeGroup#adopt_outcome_link` save (context unchanged, non-global).
pub async fn set_link_group(
    pool: &PgPool,
    tag_id: i64,
    group_id: i64,
    now: NaiveDateTime,
) -> Result<(), Error> {
    sqlx::query("UPDATE content_tags SET associated_asset_id = $2, updated_at = $3 WHERE id = $1")
        .bind(tag_id)
        .bind(group_id)
        .bind(now)
        .execute(pool)
        .await?;
    Ok(())
}

/// The `workflow_state = 'deleted'` save in `ContentTag#destroy`.
pub async fn delete_link(pool: &PgPool, tag_id: i64, now: NaiveDateTime) -> Result<(), Error> {
    sqlx::query("UPDATE content_tags SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1")
        .bind(tag_id)
        .bind(now)
        .execute(pool)
        .await?;
    Ok(())
}

/// `ContentTag#delete_outcome_friendly_description` (soft delete via save).
pub async fn delete_friendly_description(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    outcome_id: i64,
    now: NaiveDateTime,
) -> Result<(), Error> {
    sqlx::query(
        "UPDATE outcome_friendly_descriptions SET workflow_state = 'deleted', updated_at = $4 \
         WHERE id = (SELECT id FROM outcome_friendly_descriptions WHERE workflow_state = 'active' \
           AND context_type = $1 AND context_id = $2 AND learning_outcome_id = $3 LIMIT 1)",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(outcome_id)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

/// `LearningOutcome#destroy`: `update_all` the remaining links and alignments (no
/// timestamps), then save the outcome as deleted.
pub async fn destroy_outcome(pool: &PgPool, outcome_id: i64, now: NaiveDateTime) -> Result<(), Error> {
    let mut tx = pool.begin().await?;
    let sql = format!(
        "UPDATE content_tags SET workflow_state = 'deleted' WHERE {LINK_WHERE} AND content_id = $1"
    );
    sqlx::query(&sql).bind(outcome_id).execute(&mut *tx).await?;
    sqlx::query(
        "UPDATE content_tags SET workflow_state = 'deleted' WHERE workflow_state = 'active' \
         AND tag_type = 'learning_outcome' AND learning_outcome_id = $1",
    )
    .bind(outcome_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE learning_outcomes SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1")
        .bind(outcome_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// True when the outcome is blueprint-synced content (`MasterCourses::Restrictor`).
pub async fn outcome_is_blueprint_content(pool: &PgPool, outcome_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM master_courses_child_content_tags \
           WHERE content_type = 'LearningOutcome' AND content_id = $1) \
         OR EXISTS(SELECT 1 FROM master_courses_master_content_tags \
           WHERE content_type = 'LearningOutcome' AND content_id = $1)",
    )
    .bind(outcome_id)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct FriendlyDescriptionRow {
    pub id: i64,
    pub workflow_state: String,
    pub description: String,
}

/// `OutcomeFriendlyDescription.find_or_initialize_by(context:, learning_outcome:)`.
pub async fn find_friendly_description(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    outcome_id: i64,
) -> Result<Option<FriendlyDescriptionRow>, Error> {
    sqlx::query_as(
        "SELECT id, workflow_state, description FROM outcome_friendly_descriptions \
         WHERE context_type = $1 AND context_id = $2 AND learning_outcome_id = $3 LIMIT 1",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(outcome_id)
    .fetch_optional(pool)
    .await
}

pub async fn insert_friendly_description(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    outcome_id: i64,
    description: &str,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<i64, Error> {
    sqlx::query_scalar(
        "INSERT INTO outcome_friendly_descriptions \
         (context_type, context_id, learning_outcome_id, description, workflow_state, \
          root_account_id, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, 'active', $5, $6, $6) RETURNING id",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(outcome_id)
    .bind(description)
    .bind(root_account_id)
    .bind(now)
    .fetch_one(pool)
    .await
}

pub async fn update_friendly_description(
    pool: &PgPool,
    id: i64,
    description: &str,
    now: NaiveDateTime,
) -> Result<(), Error> {
    sqlx::query(
        "UPDATE outcome_friendly_descriptions SET workflow_state = 'active', description = $2, \
         updated_at = $3 WHERE id = $1",
    )
    .bind(id)
    .bind(description)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

/// `LearningOutcomeGroup#child_outcome_groups.build(...).save` (no root group id).
#[allow(clippy::too_many_arguments)]
pub async fn insert_child_group(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    parent_id: i64,
    title: &str,
    description: Option<&str>,
    vendor_guid: Option<&str>,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<i64, Error> {
    sqlx::query_scalar(
        "INSERT INTO learning_outcome_groups \
         (context_type, context_id, learning_outcome_group_id, title, description, vendor_guid, \
          root_account_id, workflow_state, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, 'active', $8, $8) RETURNING id",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(parent_id)
    .bind(title)
    .bind(description)
    .bind(vendor_guid)
    .bind(root_account_id)
    .bind(now)
    .fetch_one(pool)
    .await
}
