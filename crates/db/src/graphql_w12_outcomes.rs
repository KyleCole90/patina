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
    sqlx::query(
        "UPDATE content_tags SET associated_asset_id = $2, comments = COALESCE(comments, ''), updated_at = $3 WHERE id = $1",
    )
        .bind(tag_id)
        .bind(group_id)
        .bind(now)
        .execute(pool)
        .await?;
    Ok(())
}

/// The `workflow_state = 'deleted'` save in `ContentTag#destroy`.
pub async fn delete_link(pool: &PgPool, tag_id: i64, now: NaiveDateTime) -> Result<(), Error> {
    sqlx::query(
        "UPDATE content_tags SET workflow_state = 'deleted', comments = COALESCE(comments, ''), updated_at = $2 WHERE id = $1",
    )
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

/// `LearningOutcomeGroup#child_outcome_groups.build(...).save` (contextual or global).
#[allow(clippy::too_many_arguments)]
pub async fn insert_child_group(
    pool: &PgPool,
    context_type: Option<&str>,
    context_id: Option<i64>,
    parent_id: i64,
    title: &str,
    description: Option<&str>,
    vendor_guid: Option<&str>,
    root_account_id: Option<i64>,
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

/// `ContentTag.active.learning_outcome_links.where(id: ids, context_type: "LearningOutcomeGroup")`.
pub async fn active_global_links(pool: &PgPool, ids: &[i64]) -> Result<Vec<OutcomeLinkRow>, Error> {
    let sql = format!(
        "SELECT {LINK_COLS} FROM content_tags WHERE {LINK_WHERE} \
         AND context_type = 'LearningOutcomeGroup' AND id = ANY($1) ORDER BY id"
    );
    sqlx::query_as(&sql).bind(ids).fetch_all(pool).await
}

/// Global outcome link (`LearningOutcomeGroup#add_outcome` when `group.context` is nil).
pub async fn create_global_outcome_link(
    pool: &PgPool,
    group_id: i64,
    outcome_id: i64,
    outcome_title: &str,
    now: NaiveDateTime,
) -> Result<(), Error> {
    let code = format!("learning_outcome_group_{group_id}");
    sqlx::query(
        "INSERT INTO content_tags \
         (tag_type, content_id, content_type, associated_asset_id, associated_asset_type, \
          context_id, context_type, context_code, title, comments, root_account_id, \
          workflow_state, created_at, updated_at) \
         VALUES ('learning_outcome_association', $1, 'LearningOutcome', $2, 'LearningOutcomeGroup', \
                 $2, 'LearningOutcomeGroup', $3, $4, '', NULL, 'active', $5, $5)",
    )
    .bind(outcome_id)
    .bind(group_id)
    .bind(&code)
    .bind(outcome_title)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

/// Distinct resolved root_account_ids for Account/Course contexts linked to `outcome_id`.
pub async fn outcome_linked_root_account_ids(pool: &PgPool, outcome_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT rid FROM (
           SELECT CASE WHEN a.root_account_id IS NULL OR a.root_account_id = 0 THEN a.id ELSE a.root_account_id END AS rid
           FROM public.content_tags ct
           JOIN public.accounts a ON a.id = ct.context_id
           WHERE ct.content_id = $1 AND ct.content_type = 'LearningOutcome'
             AND ct.tag_type = 'learning_outcome_association' AND ct.context_type = 'Account'
           UNION
           SELECT c.root_account_id AS rid
           FROM public.content_tags ct
           JOIN public.courses c ON c.id = ct.context_id
           WHERE ct.content_id = $1 AND ct.content_type = 'LearningOutcome'
             AND ct.tag_type = 'learning_outcome_association' AND ct.context_type = 'Course'
         ) t WHERE rid IS NOT NULL ORDER BY rid",
    )
    .bind(outcome_id)
    .fetch_all(pool)
    .await
}

/// Updates `root_account_ids` on a `learning_outcomes` row (from `infer_root_account_ids`).
pub async fn set_outcome_root_account_ids(pool: &PgPool, outcome_id: i64, root_account_ids: &[i64]) -> Result<(), Error> {
    sqlx::query("UPDATE learning_outcomes SET root_account_ids = $2 WHERE id = $1")
        .bind(outcome_id)
        .bind(root_account_ids)
        .execute(pool)
        .await?;
    Ok(())
}

/// Full `LearningOutcome#destroy` (`update_all` links/alignments + save with callbacks).
#[allow(clippy::too_many_arguments)]
pub async fn destroy_outcome_with_callbacks(
    pool: &PgPool,
    outcome_id: i64,
    calculation_method: &str,
    calculation_int: Option<i16>,
    data: Option<&str>,
    context_code: Option<&str>,
    root_account_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), Error> {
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
    sqlx::query(
        "UPDATE learning_outcomes \
         SET workflow_state = 'deleted', calculation_method = $2, calculation_int = $3, \
             data = $4, context_code = $5, root_account_ids = $6, updated_at = $7 \
         WHERE id = $1",
    )
    .bind(outcome_id)
    .bind(calculation_method)
    .bind(calculation_int)
    .bind(data)
    .bind(context_code)
    .bind(root_account_ids)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

pub async fn delete_friendly_description_by_id(
    pool: &PgPool,
    id: i64,
    now: NaiveDateTime,
) -> Result<(), Error> {
    sqlx::query(
        "UPDATE outcome_friendly_descriptions SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1",
    )
    .bind(id)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

/// Active students in `course_id` (`course.students` for `StudentOutcomeRollupCalculationService.calculate_for_course`).
pub async fn active_course_student_ids(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.user_id FROM public.enrollments e
         WHERE e.course_id = $1 AND e.type = 'StudentEnrollment' AND e.workflow_state = 'active'
         ORDER BY e.user_id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Unassessed active rubrics aligned to `outcome_id` with at most one association.
#[derive(Clone, Debug, FromRow)]
pub struct UpdateableRubricRow {
    pub id: i64,
    pub data: Option<String>,
    pub context_type: Option<String>,
    pub context_id: Option<i64>,
    pub root_account_id: Option<i64>,
}

/// Rubric.aligned_to_outcomes.unassessed_and_with_at_most_one_association.
/// Only active grading associations count, never bookmarks. A proficiency
/// change reaches its context and the accounts and courses below it.
pub async fn updateable_rubrics(
    pool: &PgPool,
    outcome_id: Option<i64>,
    scope: Option<(&str, i64)>,
) -> Result<Vec<UpdateableRubricRow>, Error> {
    sqlx::query_as(
        "WITH RECURSIVE sub AS (
           SELECT id FROM public.accounts WHERE $2::text = 'Account' AND id = $3
           UNION ALL
           SELECT a.id FROM public.accounts a JOIN sub ON a.parent_account_id = sub.id
         )
         SELECT r.id, r.data, r.context_type, r.context_id, r.root_account_id
         FROM public.rubrics r
         WHERE r.workflow_state = 'active'
           AND ($2 IS NULL OR (r.context_type = $2 AND r.context_id = $3)
             OR (r.context_type = 'Account' AND r.context_id IN (SELECT id FROM sub))
             OR (r.context_type = 'Course' AND r.context_id IN (
               SELECT id FROM public.courses WHERE account_id IN (SELECT id FROM sub))))
           AND EXISTS (
             SELECT 1 FROM public.content_tags ct
             WHERE ($1::bigint IS NULL OR ct.learning_outcome_id = $1)
               AND ct.content_type = 'Rubric' AND ct.content_id = r.id
               AND ct.workflow_state = 'active' AND ct.tag_type = 'learning_outcome'
           )
           AND (SELECT COUNT(*) FROM public.rubric_associations ra
                WHERE ra.rubric_id = r.id AND ra.workflow_state = 'active' AND ra.purpose = 'grading') <= 1
           AND NOT EXISTS (
             SELECT 1 FROM public.rubric_assessments ras
             INNER JOIN public.rubric_associations ra ON ra.id = ras.rubric_association_id
             WHERE ra.rubric_id = r.id AND ra.workflow_state = 'active' AND ra.purpose = 'grading'
           )
         ORDER BY r.id ASC",
    )
    .bind(outcome_id)
    .bind(scope.map(|s| s.0))
    .bind(scope.map(|s| s.1))
    .fetch_all(pool)
    .await
}

pub async fn update_rubric_data(
    pool: &PgPool,
    rubric_id: i64,
    data: &str,
    points_possible: f64,
    now: NaiveDateTime,
) -> Result<(), crate::assignment_versions::VersionError> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, rubric_id).await?;
    sqlx::query("UPDATE rubrics SET data = $2, points_possible = $3, updated_at = $4 WHERE id = $1")
        .bind(scope.stored(rubric_id)?)
        .bind(data)
        .bind(points_possible)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    crate::outcomes_rubrics_writes::version_rubric(
        &mut scope.tx,
        rubric_id,
        &["data", "points_possible", "workflow_state", "context_code"],
        now,
    )
    .await?;
    scope.tx.commit().await?;
    Ok(())
}
