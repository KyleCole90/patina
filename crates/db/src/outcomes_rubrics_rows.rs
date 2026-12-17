//! Read queries for outcomes and rubrics tables:
//! `learning_outcomes`, `learning_outcome_groups`, `learning_outcome_results`,
//! `outcome_rollups`, `outcome_proficiencies`, `outcome_proficiency_ratings`,
//! `outcome_calculation_methods`, `outcome_imports`, `outcome_import_errors`,
//! `outcome_friendly_descriptions`, `user_lmgb_outcome_orderings`,
//! `rubrics`, `rubric_associations`, `rubric_assessments`, `rubric_imports`,
//! `content_tags` (outcome links and alignments), `live_assessments_*`.

use std::collections::{HashMap, HashSet};

use chrono::NaiveDateTime;
use sqlx::{Error, FromRow, PgPool};

#[derive(Clone, Debug, FromRow)]
pub struct AccountRow {
    pub id: i64,
    pub name: Option<String>,
    pub parent_account_id: Option<i64>,
    pub root_account_id: Option<i64>,
    pub workflow_state: String,
    pub settings: Option<String>,
    pub default_locale: Option<String>,
    pub latest_outcome_import_id: Option<i64>,
}

#[derive(Clone, Debug, FromRow)]
pub struct CourseRow {
    pub id: i64,
    pub name: Option<String>,
    pub account_id: i64,
    pub root_account_id: i64,
    pub workflow_state: String,
    pub settings: Option<String>,
    pub locale: Option<String>,
    pub uuid: Option<String>,
    pub latest_outcome_import_id: Option<i64>,
    pub start_at: Option<NaiveDateTime>,
    pub conclude_at: Option<NaiveDateTime>,
    pub restrict_enrollments_to_course_dates: Option<bool>,
    pub enrollment_term_id: i64,
}

#[derive(Clone, Debug, FromRow)]
pub struct LearningOutcomeRow {
    pub id: i64,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub short_description: String,
    pub context_code: Option<String>,
    pub description: Option<String>,
    pub data: Option<String>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub vendor_guid: Option<String>,
    pub display_name: Option<String>,
    pub calculation_method: Option<String>,
    pub calculation_int: Option<i16>,
    pub root_account_ids: Option<Vec<i64>>,
}

#[derive(Clone, Debug, FromRow)]
pub struct LearningOutcomeGroupRow {
    pub id: i64,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub title: String,
    pub learning_outcome_group_id: Option<i64>,
    pub root_learning_outcome_group_id: Option<i64>,
    pub workflow_state: String,
    pub description: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub vendor_guid: Option<String>,
    pub root_account_id: Option<i64>,
    pub outcome_import_id: Option<i64>,
    pub source_outcome_group_id: Option<i64>,
}

#[derive(Clone, Debug, FromRow)]
pub struct ContentTagRow {
    pub id: i64,
    pub content_id: Option<i64>,
    pub content_type: Option<String>,
    pub context_id: i64,
    pub context_type: String,
    pub title: Option<String>,
    pub tag: Option<String>,
    pub tag_type: Option<String>,
    pub learning_outcome_id: Option<i64>,
    pub context_code: Option<String>,
    pub mastery_score: Option<f64>,
    pub rubric_association_id: Option<i64>,
    pub workflow_state: String,
    pub associated_asset_id: Option<i64>,
    pub associated_asset_type: Option<String>,
    pub root_account_id: i64,
}

#[derive(Clone, Debug, FromRow)]
pub struct OrderedOutcomeLinkRow {
    pub id: i64,
    pub content_id: Option<i64>,
    pub content_type: Option<String>,
    pub context_id: i64,
    pub context_type: String,
    pub title: Option<String>,
    pub tag: Option<String>,
    pub tag_type: Option<String>,
    pub learning_outcome_id: Option<i64>,
    pub context_code: Option<String>,
    pub mastery_score: Option<f64>,
    pub rubric_association_id: Option<i64>,
    pub workflow_state: String,
    pub associated_asset_id: Option<i64>,
    pub associated_asset_type: Option<String>,
    pub root_account_id: i64,
    pub user_position: Option<i32>,
}

#[derive(Clone, Debug, Default, FromRow)]
pub struct LearningOutcomeResultRow {
    pub id: i64,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub context_code: Option<String>,
    pub association_id: Option<i64>,
    pub association_type: Option<String>,
    pub content_tag_id: Option<i64>,
    pub learning_outcome_id: Option<i64>,
    pub mastery: Option<bool>,
    pub user_id: Option<i64>,
    pub score: Option<f64>,
    pub possible: Option<f64>,
    pub percent: Option<f64>,
    pub title: Option<String>,
    pub submitted_at: Option<NaiveDateTime>,
    pub assessed_at: Option<NaiveDateTime>,
    pub hide_points: Option<bool>,
    pub hidden: Option<bool>,
    pub workflow_state: Option<String>,
    pub artifact_id: Option<i64>,
    pub artifact_type: Option<String>,
    pub associated_asset_id: Option<i64>,
    pub associated_asset_type: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct OutcomeRollupRow {
    pub id: i64,
    pub course_id: i64,
    pub user_id: i64,
    pub outcome_id: i64,
    pub calculation_method: Option<String>,
    pub aggregate_score: Option<f64>,
    pub results_count: Option<i32>,
    pub title: Option<String>,
    pub submitted_at: Option<NaiveDateTime>,
    pub hide_points: Option<bool>,
    pub workflow_state: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct OutcomeProficiencyRow {
    pub id: i64,
    pub context_type: String,
    pub context_id: i64,
    pub root_account_id: i64,
    pub workflow_state: String,
}

#[derive(Clone, Debug, FromRow)]
pub struct OutcomeProficiencyRatingRow {
    pub id: i64,
    pub outcome_proficiency_id: i64,
    pub description: String,
    pub points: f64,
    pub mastery: bool,
    pub color: String,
    pub workflow_state: String,
}

#[derive(Clone, Debug, FromRow)]
pub struct OutcomeCalculationMethodRow {
    pub id: i64,
    pub context_type: String,
    pub context_id: i64,
    pub calculation_method: String,
    pub calculation_int: Option<i16>,
    pub workflow_state: String,
}

#[derive(Clone, Debug, FromRow)]
pub struct OutcomeImportRow {
    pub id: i64,
    pub workflow_state: String,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub user_id: Option<i64>,
    pub attachment_id: Option<i64>,
    pub progress: Option<i32>,
    pub ended_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub data_text: Option<String>,
    pub learning_outcome_group_id: Option<i64>,
}

#[derive(Clone, Debug, FromRow)]
pub struct OutcomeImportErrorRow {
    pub row: Option<i32>,
    pub message: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct FriendlyDescriptionRow {
    pub learning_outcome_id: i64,
    pub context_type: String,
    pub context_id: i64,
    pub description: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct RubricRow {
    pub id: i64,
    pub user_id: Option<i64>,
    pub rubric_id: Option<i64>,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub data: Option<String>,
    pub points_possible: Option<f64>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub reusable: Option<bool>,
    pub public: Option<bool>,
    pub read_only: Option<bool>,
    pub free_form_criterion_comments: Option<bool>,
    pub hide_score_total: Option<bool>,
    pub workflow_state: String,
    pub rating_order: Option<String>,
    pub button_display: Option<String>,
    pub rubric_imports_id: Option<i64>,
}

#[derive(Clone, Debug, FromRow)]
pub struct RubricAssociationRow {
    pub id: i64,
    pub rubric_id: Option<i64>,
    pub association_id: Option<i64>,
    pub association_type: Option<String>,
    pub use_for_grading: Option<bool>,
    pub title: Option<String>,
    pub summary_data: Option<String>,
    pub purpose: Option<String>,
    pub url: Option<String>,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub hide_score_total: Option<bool>,
    pub bookmarked: Option<bool>,
    pub hide_points: Option<bool>,
    pub hide_outcome_results: Option<bool>,
    pub workflow_state: String,
}

#[derive(Clone, Debug, FromRow)]
pub struct RubricAssessmentRow {
    pub id: i64,
    pub user_id: i64,
    pub rubric_id: i64,
    pub rubric_association_id: i64,
    pub score: Option<f64>,
    pub data: Option<String>,
    pub artifact_id: Option<i64>,
    pub artifact_type: Option<String>,
    pub assessment_type: Option<String>,
    pub assessor_id: i64,
    pub artifact_attempt: Option<i32>,
    pub hide_points: Option<bool>,
}

#[derive(Clone, Debug, FromRow)]
pub struct RubricImportRow {
    pub id: i64,
    pub root_account_id: i64,
    pub workflow_state: String,
    pub user_id: Option<i64>,
    pub attachment_id: Option<i64>,
    pub progress: i32,
    pub error_count: i32,
    pub error_data_text: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub account_id: Option<i64>,
    pub course_id: Option<i64>,
}

#[derive(Clone, Debug, FromRow)]
pub struct AttachmentMetaRow {
    pub id: i64,
    pub filename: Option<String>,
    pub size: Option<i64>,
}

#[derive(Clone, Debug, FromRow)]
pub struct UsedLocationRow {
    pub course_id: i64,
    pub course_name: Option<String>,
    pub course_workflow_state: String,
    pub course_conclude_at: Option<NaiveDateTime>,
    pub course_restrict_dates: Option<bool>,
    pub term_end_at: Option<NaiveDateTime>,
    pub assignment_id: i64,
    pub assignment_title: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct StudentRow {
    pub id: i64,
    pub name: Option<String>,
    pub sortable_name: Option<String>,
    pub uuid: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct CourseSectionRow {
    pub id: i64,
    pub name: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct AssignmentBriefRow {
    pub id: i64,
    pub context_id: i64,
    pub title: Option<String>,
    pub submission_types: Option<String>,
    pub workflow_state: String,
}

#[derive(Clone, Debug, FromRow)]
pub struct QuizBriefRow {
    pub id: i64,
    pub context_id: i64,
    pub assignment_id: Option<i64>,
    pub title: Option<String>,
    pub workflow_state: String,
}

#[derive(Clone, Debug, FromRow)]
pub struct QuestionBankBriefRow {
    pub id: i64,
    pub context_id: i64,
    pub title: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct LiveAssessmentRow {
    pub id: i64,
    pub key: String,
    pub title: String,
    pub context_id: i64,
    pub context_type: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct LiveAssessmentResultRow {
    pub id: i64,
    pub user_id: i64,
    pub assessor_id: i64,
    pub assessment_id: i64,
    pub passed: bool,
    pub assessed_at: crate::civil_date::WideTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct AssignmentAlignmentRow {
    pub learning_outcome_id: i64,
    pub title: Option<String>,
    pub assignment_id: i64,
    pub submission_types: Option<String>,
}

pub const OUTCOME_COLS: &str = "id, context_id, context_type, short_description, context_code, \
    description, data, workflow_state, created_at, updated_at, vendor_guid, display_name, \
    calculation_method, calculation_int, root_account_ids";

pub const GROUP_COLS: &str = "id, context_id, context_type, title, learning_outcome_group_id, \
    root_learning_outcome_group_id, workflow_state, description, created_at, updated_at, \
    vendor_guid, root_account_id, outcome_import_id, source_outcome_group_id";

pub const TAG_COLS: &str = "id, content_id, content_type, context_id, context_type, title, tag, \
    tag_type, learning_outcome_id, context_code, mastery_score, rubric_association_id, \
    workflow_state, associated_asset_id, associated_asset_type, root_account_id";

// ---- Context lookups ----

pub async fn find_account(pool: &PgPool, id: i64) -> Result<Option<AccountRow>, Error> {
    sqlx::query_as(
        "SELECT id, name, parent_account_id, root_account_id, workflow_state, settings, \
         default_locale, latest_outcome_import_id FROM accounts WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_course(pool: &PgPool, id: i64) -> Result<Option<CourseRow>, Error> {
    sqlx::query_as(
        "SELECT id, name, account_id, root_account_id, workflow_state, settings, locale, uuid, \
         latest_outcome_import_id, start_at, conclude_at, restrict_enrollments_to_course_dates, \
         enrollment_term_id FROM courses WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Returns `[account_id, parent, ..., root]` in nearest-first order.
pub async fn account_chain_ids(pool: &PgPool, account_id: i64) -> Result<Vec<i64>, Error> {
    let mut chain = Vec::new();
    let mut cur = Some(account_id);
    while let Some(id) = cur {
        if chain.contains(&id) {
            break;
        }
        chain.push(id);
        let parent: Option<(Option<i64>,)> =
            sqlx::query_as("SELECT parent_account_id FROM accounts WHERE id = $1")
                .bind(id)
                .fetch_optional(pool)
                .await?;
        cur = parent.and_then(|(p,)| p);
    }
    Ok(chain)
}

/// Associated accounts for a course (from `course_account_associations`, including crosslisted).
pub async fn course_associated_account_ids(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT account_id FROM course_account_associations WHERE course_id = $1",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

// ---- Learning outcomes & groups & links ----

pub async fn find_active_outcome(
    pool: &PgPool,
    id: i64,
) -> Result<Option<LearningOutcomeRow>, Error> {
    let sql = format!(
        "SELECT {OUTCOME_COLS} FROM learning_outcomes \
         WHERE id = $1 AND workflow_state NOT IN ('deleted', 'archived')"
    );
    sqlx::query_as(&sql).bind(id).fetch_optional(pool).await
}

pub async fn outcomes_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<LearningOutcomeRow>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = format!("SELECT {OUTCOME_COLS} FROM learning_outcomes WHERE id = ANY($1)");
    sqlx::query_as(&sql).bind(ids).fetch_all(pool).await
}

pub async fn find_active_outcome_group(
    pool: &PgPool,
    id: i64,
    context: Option<(&str, i64)>,
) -> Result<Option<LearningOutcomeGroupRow>, Error> {
    match context {
        Some((ct, cid)) => {
            let sql = format!(
                "SELECT {GROUP_COLS} FROM learning_outcome_groups \
                 WHERE id = $1 AND context_type = $2 AND context_id = $3 \
                 AND workflow_state NOT IN ('deleted', 'archived')"
            );
            sqlx::query_as(&sql)
                .bind(id)
                .bind(ct)
                .bind(cid)
                .fetch_optional(pool)
                .await
        }
        None => {
            let sql = format!(
                "SELECT {GROUP_COLS} FROM learning_outcome_groups \
                 WHERE id = $1 AND context_id IS NULL \
                 AND workflow_state NOT IN ('deleted', 'archived')"
            );
            sqlx::query_as(&sql).bind(id).fetch_optional(pool).await
        }
    }
}

pub async fn find_active_outcome_group_any(
    pool: &PgPool,
    id: i64,
) -> Result<Option<LearningOutcomeGroupRow>, Error> {
    let sql = format!(
        "SELECT {GROUP_COLS} FROM learning_outcome_groups \
         WHERE id = $1 AND workflow_state NOT IN ('deleted', 'archived')"
    );
    sqlx::query_as(&sql).bind(id).fetch_optional(pool).await
}

pub async fn outcome_groups_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<LearningOutcomeGroupRow>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = format!("SELECT {GROUP_COLS} FROM learning_outcome_groups WHERE id = ANY($1)");
    sqlx::query_as(&sql).bind(ids).fetch_all(pool).await
}

pub async fn list_context_outcome_groups(
    pool: &PgPool,
    context: Option<(&str, i64)>,
) -> Result<Vec<LearningOutcomeGroupRow>, Error> {
    match context {
        Some((ct, cid)) => {
            let sql = format!(
                "SELECT {GROUP_COLS} FROM learning_outcome_groups \
                 WHERE context_type = $1 AND context_id = $2 \
                 AND workflow_state NOT IN ('deleted', 'archived') \
                 ORDER BY id ASC"
            );
            sqlx::query_as(&sql)
                .bind(ct)
                .bind(cid)
                .fetch_all(pool)
                .await
        }
        None => {
            let sql = format!(
                "SELECT {GROUP_COLS} FROM learning_outcome_groups \
                 WHERE context_id IS NULL \
                 AND workflow_state NOT IN ('deleted', 'archived') \
                 ORDER BY id ASC"
            );
            sqlx::query_as(&sql).fetch_all(pool).await
        }
    }
}

/// Active root outcome group (`learning_outcome_group_id IS NULL`) for context or global.
pub async fn find_root_outcome_group(
    pool: &PgPool,
    context: Option<(&str, i64)>,
) -> Result<Option<LearningOutcomeGroupRow>, Error> {
    match context {
        Some((ct, cid)) => {
            let sql = format!(
                "SELECT {GROUP_COLS} FROM learning_outcome_groups \
                 WHERE context_type = $1 AND context_id = $2 \
                 AND learning_outcome_group_id IS NULL \
                 AND workflow_state NOT IN ('deleted', 'archived') \
                 LIMIT 1"
            );
            sqlx::query_as(&sql)
                .bind(ct)
                .bind(cid)
                .fetch_optional(pool)
                .await
        }
        None => {
            let sql = format!(
                "SELECT {GROUP_COLS} FROM learning_outcome_groups \
                 WHERE context_id IS NULL \
                 AND learning_outcome_group_id IS NULL \
                 AND workflow_state NOT IN ('deleted', 'archived') \
                 LIMIT 1"
            );
            sqlx::query_as(&sql).fetch_optional(pool).await
        }
    }
}

pub async fn child_outcome_groups(
    pool: &PgPool,
    parent_id: i64,
) -> Result<Vec<LearningOutcomeGroupRow>, Error> {
    let sql = format!(
        "SELECT {GROUP_COLS} FROM learning_outcome_groups \
         WHERE learning_outcome_group_id = $1 \
         AND workflow_state NOT IN ('deleted', 'archived') \
         ORDER BY LOWER(title) ASC, id ASC"
    );
    sqlx::query_as(&sql).bind(parent_id).fetch_all(pool).await
}

pub async fn child_outcome_links(
    pool: &PgPool,
    group_id: i64,
) -> Result<Vec<ContentTagRow>, Error> {
    let sql = format!(
        "SELECT ct.id, ct.content_id, ct.content_type, ct.context_id, ct.context_type, \
         ct.title, ct.tag, ct.tag_type, ct.learning_outcome_id, ct.context_code, \
         ct.mastery_score, ct.rubric_association_id, ct.workflow_state, \
         ct.associated_asset_id, ct.associated_asset_type, ct.root_account_id \
         FROM content_tags ct \
         LEFT JOIN learning_outcomes lo ON lo.id = ct.content_id \
         WHERE ct.associated_asset_id = $1 \
           AND ct.associated_asset_type = 'LearningOutcomeGroup' \
           AND ct.tag_type = 'learning_outcome_association' \
           AND ct.content_type = 'LearningOutcome' \
           AND ct.workflow_state <> 'deleted' \
         ORDER BY LOWER(COALESCE(lo.short_description, '')) ASC, ct.id ASC"
    );
    sqlx::query_as(&sql).bind(group_id).fetch_all(pool).await
}

pub async fn context_outcome_links(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
) -> Result<Vec<ContentTagRow>, Error> {
    let sql = format!(
        "SELECT {TAG_COLS} FROM content_tags \
         WHERE context_type = $1 AND context_id = $2 \
           AND tag_type = 'learning_outcome_association' \
           AND content_type = 'LearningOutcome' \
           AND workflow_state <> 'deleted' \
         ORDER BY id ASC"
    );
    sqlx::query_as(&sql)
        .bind(context_type)
        .bind(context_id)
        .fetch_all(pool)
        .await
}

pub async fn find_active_outcome_link(
    pool: &PgPool,
    group_id: i64,
    outcome_id: i64,
) -> Result<Option<ContentTagRow>, Error> {
    let sql = format!(
        "SELECT {TAG_COLS} FROM content_tags \
         WHERE associated_asset_id = $1 \
           AND associated_asset_type = 'LearningOutcomeGroup' \
           AND tag_type = 'learning_outcome_association' \
           AND content_type = 'LearningOutcome' \
           AND content_id = $2 \
           AND workflow_state <> 'deleted' \
         LIMIT 1"
    );
    sqlx::query_as(&sql)
        .bind(group_id)
        .bind(outcome_id)
        .fetch_optional(pool)
        .await
}

pub async fn outcome_has_other_link_outside(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    outcome_id: i64,
    exclude_tag_ids: &[i64],
) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM content_tags \
         WHERE tag_type = 'learning_outcome_association' \
           AND workflow_state <> 'deleted' \
           AND context_type = $1 AND context_id = $2 \
           AND content_id = $3 AND NOT (id = ANY($4)))",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(outcome_id)
    .bind(exclude_tag_ids)
    .fetch_one(pool)
    .await
}

pub async fn outcome_has_other_link(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    outcome_id: i64,
    exclude_tag_id: i64,
) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM content_tags \
         WHERE tag_type = 'learning_outcome_association' \
           AND workflow_state <> 'deleted' \
           AND context_type = $1 AND context_id = $2 \
           AND content_id = $3 AND id <> $4)",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(outcome_id)
    .bind(exclude_tag_id)
    .fetch_one(pool)
    .await
}

pub async fn outcome_has_active_alignments(
    pool: &PgPool,
    outcome_id: i64,
    context_filter: Option<(&str, i64)>,
) -> Result<bool, Error> {
    match context_filter {
        Some((ct, cid)) => {
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM content_tags \
                 WHERE tag_type = 'learning_outcome' \
                   AND workflow_state <> 'deleted' \
                   AND learning_outcome_id = $1 \
                   AND context_type = $2 AND context_id = $3)",
            )
            .bind(outcome_id)
            .bind(ct)
            .bind(cid)
            .fetch_one(pool)
            .await
        }
        None => {
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM content_tags \
                 WHERE tag_type = 'learning_outcome' \
                   AND workflow_state <> 'deleted' \
                   AND learning_outcome_id = $1)",
            )
            .bind(outcome_id)
            .fetch_one(pool)
            .await
        }
    }
}

/// Returns the subset of `outcome_ids` that have at least one active, unassessed
/// rubric aligned to them with at most 1 active grading association.
pub async fn updateable_rubrics_outcome_ids(
    pool: &PgPool,
    outcome_ids: &[i64],
) -> Result<HashSet<i64>, Error> {
    if outcome_ids.is_empty() {
        return Ok(HashSet::new());
    }
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT ct.learning_outcome_id \
         FROM content_tags ct \
         JOIN rubrics r ON r.id = ct.content_id \
         WHERE ct.tag_type = 'learning_outcome' \
           AND ct.content_type = 'Rubric' \
           AND ct.workflow_state = 'active' \
           AND ct.learning_outcome_id = ANY($1) \
           AND r.workflow_state NOT IN ('archived', 'deleted', 'draft') \
           AND (SELECT COUNT(*) FROM rubric_associations ra \
                WHERE ra.rubric_id = r.id AND ra.purpose = 'grading' AND ra.workflow_state = 'active') < 2 \
           AND NOT EXISTS ( \
                SELECT 1 FROM rubric_associations ra2 \
                JOIN rubric_assessments rass ON rass.rubric_association_id = ra2.id \
                WHERE ra2.rubric_id = r.id AND ra2.purpose = 'grading' AND ra2.workflow_state = 'active' \
           )",
    )
    .bind(outcome_ids)
    .fetch_all(pool)
    .await?;
    Ok(ids.into_iter().collect())
}

/// Returns the subset of `outcome_ids` that have active `learning_outcome_results`,
/// optionally restricted to a specific `(context_type, context_id)`.
pub async fn assessed_outcome_ids(
    pool: &PgPool,
    outcome_ids: &[i64],
    context: Option<(&str, i64)>,
) -> Result<HashSet<i64>, Error> {
    if outcome_ids.is_empty() {
        return Ok(HashSet::new());
    }
    let ids: Vec<i64> = match context {
        Some((ct, cid)) => {
            sqlx::query_scalar(
                "SELECT DISTINCT learning_outcome_id FROM learning_outcome_results \
                 WHERE workflow_state <> 'deleted' \
                   AND learning_outcome_id = ANY($1) \
                   AND context_type = $2 AND context_id = $3",
            )
            .bind(outcome_ids)
            .bind(ct)
            .bind(cid)
            .fetch_all(pool)
            .await?
        }
        None => {
            sqlx::query_scalar(
                "SELECT DISTINCT learning_outcome_id FROM learning_outcome_results \
                 WHERE workflow_state <> 'deleted' \
                   AND learning_outcome_id = ANY($1)",
            )
            .bind(outcome_ids)
            .fetch_all(pool)
            .await?
        }
    };
    Ok(ids.into_iter().collect())
}

pub async fn friendly_descriptions_for_outcomes(
    pool: &PgPool,
    account_chain: &[i64],
    course_id: Option<i64>,
    outcome_ids: &[i64],
) -> Result<HashMap<i64, String>, Error> {
    if outcome_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<FriendlyDescriptionRow> = sqlx::query_as(
        "SELECT learning_outcome_id, context_type, context_id, description \
         FROM outcome_friendly_descriptions \
         WHERE workflow_state <> 'deleted' \
           AND learning_outcome_id = ANY($1) \
           AND ((context_type = 'Course' AND context_id = $2) \
             OR (context_type = 'Account' AND context_id = ANY($3)))",
    )
    .bind(outcome_ids)
    .bind(course_id.unwrap_or(-1))
    .bind(account_chain)
    .fetch_all(pool)
    .await?;

    let mut by_outcome: HashMap<i64, Vec<FriendlyDescriptionRow>> = HashMap::new();
    for r in rows {
        by_outcome.entry(r.learning_outcome_id).or_default().push(r);
    }
    let mut out = HashMap::new();
    for (oid, mut list) in by_outcome {
        list.sort_by_key(|r| {
            if r.context_type == "Course" {
                0
            } else {
                account_chain
                    .iter()
                    .position(|&a| a == r.context_id)
                    .map(|p| p + 1)
                    .unwrap_or(usize::MAX)
            }
        });
        if let Some(first) = list.into_iter().next() {
            if let Some(desc) = first.description {
                out.insert(oid, desc);
            }
        }
    }
    Ok(out)
}

/// Checks if `outcome_id` is available to be linked into `(context_type, context_id)`,
/// matching `LearningOutcomeContext#available_outcome(outcome_id, allow_global: true)`.
pub async fn available_outcome_for_context(
    pool: &PgPool,
    outcome_id: i64,
    context: Option<(&str, i64)>,
    associated_accounts: &[i64],
) -> Result<Option<LearningOutcomeRow>, Error> {
    let Some(outcome) = find_active_outcome(pool, outcome_id).await? else {
        return Ok(None);
    };
    let ok = match context {
        None => outcome.context_id.is_none(),
        Some((ct, cid)) => {
            if outcome.context_id.is_none()
                || (outcome.context_type.as_deref() == Some(ct) && outcome.context_id == Some(cid))
                || (outcome.context_type.as_deref() == Some("Account")
                    && outcome
                        .context_id
                        .is_some_and(|aid| associated_accounts.contains(&aid)))
            {
                true
            } else {
                // Also check linked_learning_outcomes in context or associated_accounts
                sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM content_tags \
                     WHERE tag_type = 'learning_outcome_association' \
                       AND content_type = 'LearningOutcome' \
                       AND content_id = $1 AND workflow_state <> 'deleted' \
                       AND ((context_type = $2 AND context_id = $3) \
                         OR (context_type = 'Account' AND context_id = ANY($4))))",
                )
                .bind(outcome_id)
                .bind(ct)
                .bind(cid)
                .bind(associated_accounts)
                .fetch_one(pool)
                .await?
            }
        }
    };
    Ok(ok.then_some(outcome))
}

// ---- Outcome Results & Rollups ----

pub async fn course_outcome_links_with_ordering(
    pool: &PgPool,
    course_id: i64,
    group_ids: &[i64],
    user_id: i64,
) -> Result<Vec<OrderedOutcomeLinkRow>, Error> {
    if group_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT ct.id, ct.content_id, ct.content_type, ct.context_id, ct.context_type, \
         ct.title, ct.tag, ct.tag_type, ct.learning_outcome_id, ct.context_code, \
         ct.mastery_score, ct.rubric_association_id, ct.workflow_state, \
         ct.associated_asset_id, ct.associated_asset_type, ct.root_account_id, \
         u.position AS user_position \
         FROM content_tags ct \
         LEFT OUTER JOIN user_lmgb_outcome_orderings u \
           ON u.learning_outcome_id = ct.content_id \
           AND u.user_id = $2 AND u.course_id = $3 \
         WHERE ct.tag_type = 'learning_outcome_association' \
           AND ct.workflow_state <> 'deleted' \
           AND ct.associated_asset_id = ANY($1) \
         ORDER BY ct.id ASC",
    )
    .bind(group_ids)
    .bind(user_id)
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn course_outcome_links_by_outcome_ids(
    pool: &PgPool,
    course_id: i64,
    outcome_ids: &[i64],
) -> Result<Vec<ContentTagRow>, Error> {
    if outcome_ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = format!(
        "SELECT DISTINCT ON (content_id) {TAG_COLS} \
         FROM content_tags \
         WHERE tag_type = 'learning_outcome_association' \
           AND workflow_state <> 'deleted' \
           AND context_type = 'Course' AND context_id = $1 \
           AND content_id = ANY($2) \
         ORDER BY content_id, id ASC"
    );
    sqlx::query_as(&sql)
        .bind(course_id)
        .bind(outcome_ids)
        .fetch_all(pool)
        .await
}

pub async fn course_outcome_links_by_group_id(
    pool: &PgPool,
    group_id: i64,
) -> Result<Vec<ContentTagRow>, Error> {
    let sql = format!(
        "SELECT {TAG_COLS} FROM content_tags \
         WHERE tag_type = 'learning_outcome_association' \
           AND workflow_state <> 'deleted' \
           AND associated_asset_id = $1 \
         ORDER BY id ASC"
    );
    sqlx::query_as(&sql).bind(group_id).fetch_all(pool).await
}

pub async fn find_outcome_results_for_course(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
    outcome_ids: &[i64],
    include_hidden: bool,
    exclude_muted: bool,
) -> Result<Vec<LearningOutcomeResultRow>, Error> {
    if user_ids.is_empty() || outcome_ids.is_empty() {
        return Ok(vec![]);
    }
    let context_code = format!("course_{course_id}");
    let hidden_clause = if include_hidden {
        ""
    } else {
        " AND lor.hidden = false"
    };
    let muted_joins = if exclude_muted {
        " LEFT JOIN rubric_associations rassoc ON rassoc.id = lor.association_id AND lor.association_type = 'RubricAssociation' \
          LEFT JOIN assignments ra ON ra.id = rassoc.association_id AND rassoc.association_type = 'Assignment' AND rassoc.purpose = 'grading' AND rassoc.workflow_state = 'active' \
          LEFT JOIN quizzes ON quizzes.id = lor.association_id AND lor.association_type = 'Quizzes::Quiz' \
          LEFT JOIN assignments qa ON qa.id = quizzes.assignment_id \
          LEFT JOIN assignments sa ON sa.id = lor.association_id AND lor.association_type = 'Assignment' \
          LEFT JOIN submissions ON submissions.user_id = lor.user_id AND submissions.assignment_id IN (ra.id, qa.id, sa.id) \
          LEFT JOIN post_policies pc ON pc.assignment_id IN (ra.id, qa.id, sa.id)"
    } else {
        ""
    };
    let muted_where = if exclude_muted {
        " AND ((ra.id IS NULL AND qa.id IS NULL AND sa.id IS NULL) \
            OR submissions.posted_at IS NOT NULL \
            OR ra.grading_type = 'not_graded' \
            OR qa.grading_type = 'not_graded' \
            OR sa.grading_type = 'not_graded' \
            OR pc.id IS NULL \
            OR (pc.id IS NOT NULL AND pc.post_manually = false))"
    } else {
        ""
    };
    let sql = format!(
        "SELECT lor.id, lor.context_id, lor.context_type, lor.context_code, \
         lor.association_id, lor.association_type, lor.content_tag_id, lor.learning_outcome_id, \
         lor.mastery, lor.user_id, lor.score, lor.possible, lor.percent, lor.title, \
         lor.submitted_at, lor.assessed_at, lor.hide_points, lor.hidden, lor.workflow_state, \
         lor.artifact_id, lor.artifact_type, lor.associated_asset_id, lor.associated_asset_type \
         FROM learning_outcome_results lor \
         INNER JOIN content_tags ct ON ct.id = lor.content_tag_id \
         INNER JOIN users u ON u.id = lor.user_id \
         {muted_joins} \
         WHERE lor.workflow_state <> 'deleted' \
           AND ct.workflow_state <> 'deleted' \
           AND lor.context_code = $1 \
           AND lor.user_id = ANY($2) \
           AND lor.learning_outcome_id = ANY($3) \
           {hidden_clause} {muted_where} \
         ORDER BY LOWER(COALESCE(u.sortable_name, '')) ASC, u.id ASC, lor.learning_outcome_id ASC, lor.id ASC"
    );
    sqlx::query_as(&sql)
        .bind(&context_code)
        .bind(user_ids)
        .bind(outcome_ids)
        .fetch_all(pool)
        .await
}

pub async fn find_stored_outcome_rollups(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
    outcome_ids: &[i64],
) -> Result<Vec<OutcomeRollupRow>, Error> {
    if user_ids.is_empty() || outcome_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, course_id, user_id, outcome_id, calculation_method, aggregate_score, \
         results_count, title, submitted_at, hide_points, workflow_state \
         FROM outcome_rollups \
         WHERE workflow_state <> 'deleted' \
           AND course_id = $1 AND user_id = ANY($2) AND outcome_id = ANY($3) \
         ORDER BY user_id ASC, outcome_id ASC",
    )
    .bind(course_id)
    .bind(user_ids)
    .bind(outcome_ids)
    .fetch_all(pool)
    .await
}

/// All students in the course (matching `Course#all_students`: StudentEnrollment / StudentViewEnrollment,
/// non-deleted, non-rejected, non-invited/creation_pending? Wait: Rails `all_students` is
/// `enrollments.where(type: ['StudentEnrollment', 'StudentViewEnrollment'], workflow_state: ['active', 'completed', 'inactive', 'invited', 'creation_pending'])`
/// — actually `where.not(workflow_state: ['deleted', 'rejected'])`? Let's match Rails `all_student_enrollments`).
pub async fn course_all_students(
    pool: &PgPool,
    course_id: i64,
    section_id: Option<i64>,
) -> Result<Vec<StudentRow>, Error> {
    course_visible_students(pool, course_id, section_id.as_slice(), None, true).await
}

#[derive(Clone, Debug, FromRow)]
pub struct SectionVisibilityRow {
    pub course_section_id: i64,
    pub limit_privileges_to_course_section: bool,
    pub r#type: String,
    pub associated_user_id: Option<i64>,
}

/// `Course#section_visibilities_for(user)` (with `include_concluded: true`).
pub async fn user_course_section_visibilities(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<SectionVisibilityRow>, Error> {
    sqlx::query_as(
        "SELECT e.course_section_id, \
                COALESCE(e.limit_privileges_to_course_section, false) AS limit_privileges_to_course_section, \
                e.type, \
                e.associated_user_id \
         FROM enrollments e \
         WHERE e.course_id = $1 AND e.user_id = $2 \
           AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive') \
           AND (e.temporary_enrollment_source_user_id IS NULL \
                OR EXISTS (SELECT 1 FROM enrollment_states es WHERE es.enrollment_id = e.id AND es.state = 'active'))",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `Course#students_visible_to(user, include: :priors)` / `Course#all_students`.
pub async fn course_visible_students(
    pool: &PgPool,
    course_id: i64,
    section_ids: &[i64],
    restrict_user_ids: Option<&[i64]>,
    include_student_view: bool,
) -> Result<Vec<StudentRow>, Error> {
    let types: &[&str] = if include_student_view {
        &["StudentEnrollment", "StudentViewEnrollment"]
    } else {
        &["StudentEnrollment"]
    };
    if let Some(uids) = restrict_user_ids {
        if uids.is_empty() {
            return Ok(vec![]);
        }
        if section_ids.is_empty() {
            sqlx::query_as(
                "SELECT DISTINCT u.id, u.name, u.sortable_name, u.uuid \
                 FROM users u \
                 INNER JOIN enrollments e ON e.user_id = u.id \
                 WHERE e.course_id = $1 \
                   AND e.user_id = ANY($2) \
                   AND e.type = ANY($3) \
                   AND e.workflow_state <> 'deleted' \
                   AND u.workflow_state NOT IN ('deleted') \
                 ORDER BY u.id ASC",
            )
            .bind(course_id)
            .bind(uids)
            .bind(types)
            .fetch_all(pool)
            .await
        } else {
            sqlx::query_as(
                "SELECT DISTINCT u.id, u.name, u.sortable_name, u.uuid \
                 FROM users u \
                 INNER JOIN enrollments e ON e.user_id = u.id \
                 WHERE e.course_id = $1 \
                   AND e.course_section_id = ANY($2) \
                   AND e.user_id = ANY($3) \
                   AND e.type = ANY($4) \
                   AND e.workflow_state <> 'deleted' \
                   AND u.workflow_state NOT IN ('deleted') \
                 ORDER BY u.id ASC",
            )
            .bind(course_id)
            .bind(section_ids)
            .bind(uids)
            .bind(types)
            .fetch_all(pool)
            .await
        }
    } else if section_ids.is_empty() {
        sqlx::query_as(
            "SELECT DISTINCT u.id, u.name, u.sortable_name, u.uuid \
             FROM users u \
             INNER JOIN enrollments e ON e.user_id = u.id \
             WHERE e.course_id = $1 \
               AND e.type = ANY($2) \
               AND e.workflow_state <> 'deleted' \
               AND u.workflow_state NOT IN ('deleted') \
             ORDER BY u.id ASC",
        )
        .bind(course_id)
        .bind(types)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT DISTINCT u.id, u.name, u.sortable_name, u.uuid \
             FROM users u \
             INNER JOIN enrollments e ON e.user_id = u.id \
             WHERE e.course_id = $1 \
               AND e.course_section_id = ANY($2) \
               AND e.type = ANY($3) \
               AND e.workflow_state <> 'deleted' \
               AND u.workflow_state NOT IN ('deleted') \
             ORDER BY u.id ASC",
        )
        .bind(course_id)
        .bind(section_ids)
        .bind(types)
        .fetch_all(pool)
        .await
    }
}

pub async fn course_filtered_student_ids(
    pool: &PgPool,
    course_id: i64,
    section_id: Option<i64>,
    excluded_states: &[String],
) -> Result<HashSet<i64>, Error> {
    let ids: Vec<i64> = match section_id {
        Some(sid) => {
            sqlx::query_scalar(
                "SELECT DISTINCT u.id FROM users u \
                 INNER JOIN enrollments e ON e.user_id = u.id \
                 WHERE e.course_id = $1 AND e.course_section_id = $2 \
                   AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
                   AND NOT (e.workflow_state = ANY($3))",
            )
            .bind(course_id)
            .bind(sid)
            .bind(excluded_states)
            .fetch_all(pool)
            .await?
        }
        None => {
            sqlx::query_scalar(
                "SELECT DISTINCT u.id FROM users u \
                 INNER JOIN enrollments e ON e.user_id = u.id \
                 WHERE e.course_id = $1 \
                   AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
                   AND NOT (e.workflow_state = ANY($2))",
            )
            .bind(course_id)
            .bind(excluded_states)
            .fetch_all(pool)
            .await?
        }
    };
    Ok(ids.into_iter().collect())
}

/// Returns `(user_id, course_section_id, workflow_state)` for `all_student_enrollments`.
pub async fn course_student_enrollments(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
    section_id: Option<i64>,
) -> Result<Vec<(i64, i64, String)>, Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    match section_id {
        Some(sid) => {
            sqlx::query_as(
                "SELECT user_id, course_section_id, workflow_state FROM enrollments \
                 WHERE course_id = $1 AND user_id = ANY($2) AND course_section_id = $3 \
                   AND type IN ('StudentEnrollment', 'StudentViewEnrollment') \
                   AND workflow_state NOT IN ('deleted', 'rejected') \
                 ORDER BY id ASC",
            )
            .bind(course_id)
            .bind(user_ids)
            .bind(sid)
            .fetch_all(pool)
            .await
        }
        None => {
            sqlx::query_as(
                "SELECT user_id, course_section_id, workflow_state FROM enrollments \
                 WHERE course_id = $1 AND user_id = ANY($2) \
                   AND type IN ('StudentEnrollment', 'StudentViewEnrollment') \
                   AND workflow_state NOT IN ('deleted', 'rejected') \
                 ORDER BY id ASC",
            )
            .bind(course_id)
            .bind(user_ids)
            .fetch_all(pool)
            .await
        }
    }
}

/// Returns `(enrollment_id, user_id)` for all non-deleted enrollments of `user_ids` in `course_id`.
pub async fn course_user_enrollments(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<Vec<(i64, i64)>, Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, user_id FROM enrollments \
         WHERE course_id = $1 AND user_id = ANY($2) AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

pub async fn find_course_section(
    pool: &PgPool,
    course_id: i64,
    section_id: i64,
) -> Result<Option<CourseSectionRow>, Error> {
    sqlx::query_as(
        "SELECT id, name FROM course_sections WHERE course_id = $1 AND id = $2 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .bind(section_id)
    .fetch_optional(pool)
    .await
}

/// Assignment.exclude_muted_associations_for_user for New Quizzes.
pub async fn unmuted_quiz_ids(pool: &PgPool, ids: &[i64], user: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT a.id FROM public.assignments a
         LEFT JOIN public.submissions s ON s.user_id = $2 AND s.assignment_id = a.id
         LEFT JOIN public.post_policies p ON p.assignment_id = a.id
         WHERE a.id = ANY($1) AND (s.posted_at IS NOT NULL OR a.grading_type = 'not_graded'
                                   OR p.id IS NULL OR p.post_manually = false)",
    )
    .bind(ids)
    .bind(user)
    .fetch_all(pool)
    .await
}

/// OutcomeResultResolverHelper#rubric_result? uses all active rubric
/// results, including results hidden from the current gradebook.
pub async fn rubric_result_keys(pool: &PgPool, course: i64) -> Result<Vec<(String, i64, i64)>, Error> {
    sqlx::query_as(
        "SELECT r.user_uuid, r.learning_outcome_id, ra.association_id
         FROM public.learning_outcome_results r
         JOIN public.rubric_assessments a ON r.artifact_type = 'RubricAssessment' AND a.id = r.artifact_id
         JOIN public.rubric_associations ra ON ra.id = a.rubric_association_id
         WHERE r.context_type = 'Course' AND r.context_id = $1 AND r.workflow_state <> 'deleted'
           AND r.association_type = 'RubricAssociation' AND r.user_uuid IS NOT NULL
           AND r.learning_outcome_id IS NOT NULL AND ra.association_id IS NOT NULL",
    )
    .bind(course)
    .fetch_all(pool)
    .await
}

/// Polymorphic page URLs use WikiPage#to_param, the page slug.
#[derive(FromRow)]
pub struct AlignmentPage {
    pub id: i64,
    pub title: Option<String>,
    pub url: Option<String>,
    pub context_type: String,
    pub context_id: i64,
}

pub async fn alignment_pages(pool: &PgPool, ids: &[i64]) -> Result<Vec<AlignmentPage>, Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as("SELECT id, title, url, context_type, context_id FROM public.wiki_pages WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

pub async fn direct_outcome_alignments(
    pool: &PgPool,
    course_id: i64,
    outcome_ids: &[i64],
) -> Result<Vec<ContentTagRow>, Error> {
    if outcome_ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = format!(
        "SELECT {TAG_COLS} FROM content_tags \
         WHERE tag_type = 'learning_outcome' \
           AND workflow_state <> 'deleted' \
           AND context_type = 'Course' AND context_id = $1 \
           AND learning_outcome_id = ANY($2) \
           AND content_type IN ('Rubric', 'Assignment', 'AssessmentQuestionBank')"
    );
    sqlx::query_as(&sql)
        .bind(course_id)
        .bind(outcome_ids)
        .fetch_all(pool)
        .await
}

pub async fn all_outcome_alignments_tags(
    pool: &PgPool,
    outcome_ids: &[i64],
) -> Result<Vec<ContentTagRow>, Error> {
    if outcome_ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = format!(
        "SELECT {TAG_COLS} FROM content_tags \
         WHERE tag_type = 'learning_outcome' \
           AND workflow_state <> 'deleted' \
           AND learning_outcome_id = ANY($1)"
    );
    sqlx::query_as(&sql).bind(outcome_ids).fetch_all(pool).await
}

pub async fn content_tags_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<ContentTagRow>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = format!("SELECT {TAG_COLS} FROM content_tags WHERE id = ANY($1)");
    sqlx::query_as(&sql).bind(ids).fetch_all(pool).await
}

pub async fn assignments_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<AssignmentBriefRow>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, context_id, title, submission_types, workflow_state \
         FROM assignments WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn find_active_course_assignment(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
) -> Result<Option<AssignmentBriefRow>, Error> {
    sqlx::query_as(
        "SELECT id, context_id, title, submission_types, workflow_state \
         FROM assignments \
         WHERE context_type = 'Course' AND context_id = $1 AND id = $2 \
           AND workflow_state NOT IN ('deleted', 'deleting', 'duplicating', 'failed_to_duplicate', 'migrating')",
    )
    .bind(course_id)
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

pub async fn quizzes_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<QuizBriefRow>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, context_id, assignment_id, title, workflow_state FROM quizzes WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn question_banks_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<QuestionBankBriefRow>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, context_id, title FROM assessment_question_banks WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn indirect_quiz_assignments_for_banks(
    pool: &PgPool,
    course_id: i64,
    bank_ids: &[i64],
) -> Result<Vec<AssignmentBriefRow>, Error> {
    if bank_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT DISTINCT a.id, a.context_id, a.title, a.submission_types, a.workflow_state \
         FROM assignments a \
         INNER JOIN quizzes q ON q.assignment_id = a.id \
         INNER JOIN quiz_questions qq ON qq.quiz_id = q.id \
         INNER JOIN assessment_questions aq ON aq.id = qq.assessment_question_id \
         INNER JOIN assessment_question_banks aqb ON aqb.id = aq.assessment_question_bank_id \
         WHERE aqb.id = ANY($1) AND aqb.context_type = 'Course' AND aqb.context_id = $2 \
           AND aq.workflow_state <> 'deleted' AND qq.workflow_state <> 'deleted' \
           AND a.context_type = 'Course' AND a.context_id = $2 \
           AND a.workflow_state NOT IN ('deleted', 'deleting', 'duplicating', 'failed_to_duplicate', 'migrating')",
    )
    .bind(bank_ids)
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn rubric_assessment_association_objects(
    pool: &PgPool,
    rubric_assessment_ids: &[i64],
) -> Result<HashMap<i64, (String, i64)>, Error> {
    if rubric_assessment_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, Option<String>, Option<i64>)> = sqlx::query_as(
        "SELECT ra.id, rassoc.association_type, rassoc.association_id \
         FROM rubric_assessments ra \
         INNER JOIN rubric_associations rassoc ON rassoc.id = ra.rubric_association_id \
         WHERE ra.id = ANY($1)",
    )
    .bind(rubric_assessment_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, t, aid)| Some((id, (t?, aid?))))
        .collect())
}

// ---- OutcomesApi#outcome_alignments ----

pub async fn assignment_alignments_for_course(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
) -> Result<Vec<AssignmentAlignmentRow>, Error> {
    sqlx::query_as(
        "SELECT ct.learning_outcome_id, ct.title, ct.content_id AS assignment_id, a.submission_types \
         FROM content_tags ct \
         INNER JOIN assignments a ON a.id = ct.content_id AND ct.content_type = 'Assignment' \
         WHERE ct.workflow_state <> 'deleted' \
           AND ct.context_type = 'Course' AND ct.context_id = $1 \
           AND ct.tag_type = 'learning_outcome' \
           AND a.id = $2 AND a.workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .bind(assignment_id)
    .fetch_all(pool)
    .await
}

pub async fn student_assignment_alignments(
    pool: &PgPool,
    course_id: i64,
    student_id: i64,
    assignment_id: Option<i64>,
    exclude_unpublished: bool,
) -> Result<Vec<AssignmentAlignmentRow>, Error> {
    let excluded: &[&str] = if exclude_unpublished {
        &["deleted", "unpublished"]
    } else {
        &["deleted"]
    };
    let assign_clause = if assignment_id.is_some() {
        " AND a.id = $4"
    } else {
        ""
    };
    let sql = format!(
        "SELECT ct.learning_outcome_id, ct.title, ct.content_id AS assignment_id, a.submission_types \
         FROM content_tags ct \
         INNER JOIN assignments a ON a.id = ct.content_id AND ct.content_type = 'Assignment' \
         INNER JOIN submissions s ON s.assignment_id = a.id AND s.user_id = $2 AND s.workflow_state <> 'deleted' \
         WHERE ct.workflow_state <> 'deleted' \
           AND ct.context_type = 'Course' AND ct.context_id = $1 \
           AND ct.tag_type = 'learning_outcome' \
           AND NOT (a.workflow_state = ANY($3)) {assign_clause}"
    );
    let mut q = sqlx::query_as(&sql)
        .bind(course_id)
        .bind(student_id)
        .bind(excluded);
    if let Some(aid) = assignment_id {
        q = q.bind(aid);
    }
    q.fetch_all(pool).await
}

#[derive(Clone, Debug, FromRow)]
pub struct StudentQuizAlignmentRow {
    pub learning_outcome_id: i64,
    pub quiz_id: i64,
    pub quiz_title: Option<String>,
    pub assignment_id: Option<i64>,
}

pub async fn student_quiz_alignments(
    pool: &PgPool,
    course_id: i64,
    student_id: i64,
    assignment_id: Option<i64>,
    published_only: bool,
) -> Result<Vec<StudentQuizAlignmentRow>, Error> {
    let pub_clause = if published_only {
        " AND q.workflow_state IN ('active', 'available')"
    } else {
        ""
    };
    let assign_clause = if assignment_id.is_some() {
        " AND q.assignment_id = $3"
    } else {
        ""
    };
    let sql = format!(
        "SELECT ct.learning_outcome_id, q.id AS quiz_id, q.title AS quiz_title, q.assignment_id \
         FROM quizzes q \
         INNER JOIN assignments a ON a.id = q.assignment_id \
         INNER JOIN submissions s ON s.assignment_id = a.id AND s.user_id = $2 AND s.workflow_state <> 'deleted' \
         INNER JOIN quiz_questions qq ON qq.quiz_id = q.id \
         INNER JOIN assessment_questions aq ON aq.id = qq.assessment_question_id \
         INNER JOIN content_tags ct ON ct.content_id = aq.assessment_question_bank_id \
           AND ct.content_type = 'AssessmentQuestionBank' \
           AND ct.tag = 'explicit_mastery' AND ct.workflow_state <> 'deleted' \
         WHERE q.context_type = 'Course' AND q.context_id = $1 \
           AND q.workflow_state <> 'deleted' {pub_clause} {assign_clause}"
    );
    let mut q = sqlx::query_as(&sql).bind(course_id).bind(student_id);
    if let Some(aid) = assignment_id {
        q = q.bind(aid);
    }
    q.fetch_all(pool).await
}

#[derive(Clone, Debug, FromRow)]
pub struct StudentLiveAssessmentAlignmentRow {
    pub learning_outcome_id: i64,
    pub title: Option<String>,
    pub assessment_id: i64,
}

pub async fn student_live_assessment_alignments(
    pool: &PgPool,
    course_id: i64,
    student_id: i64,
) -> Result<Vec<StudentLiveAssessmentAlignmentRow>, Error> {
    sqlx::query_as(
        "SELECT ct.learning_outcome_id, ct.title, la.id AS assessment_id \
         FROM live_assessments_assessments la \
         INNER JOIN live_assessments_submissions las ON las.assessment_id = la.id \
         INNER JOIN content_tags ct ON ct.content_id = la.id \
           AND ct.content_type = 'LiveAssessments::Assessment' \
           AND ct.tag_type = 'learning_outcome' AND ct.workflow_state <> 'deleted' \
         WHERE la.context_type = 'Course' AND la.context_id = $1 \
           AND las.user_id = $2",
    )
    .bind(course_id)
    .bind(student_id)
    .fetch_all(pool)
    .await
}

// ---- Outcome Proficiency & Calculation Method ----

pub async fn find_outcome_proficiency(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    active_only: bool,
) -> Result<Option<OutcomeProficiencyRow>, Error> {
    let clause = if active_only {
        " AND workflow_state = 'active'"
    } else {
        ""
    };
    let sql = format!(
        "SELECT id, context_type, context_id, root_account_id, workflow_state \
         FROM outcome_proficiencies \
         WHERE context_type = $1 AND context_id = $2 {clause} LIMIT 1"
    );
    sqlx::query_as(&sql)
        .bind(context_type)
        .bind(context_id)
        .fetch_optional(pool)
        .await
}

pub async fn proficiency_ratings(
    pool: &PgPool,
    proficiency_id: i64,
) -> Result<Vec<OutcomeProficiencyRatingRow>, Error> {
    sqlx::query_as(
        "SELECT id, outcome_proficiency_id, description, points, mastery, color, workflow_state \
         FROM outcome_proficiency_ratings \
         WHERE outcome_proficiency_id = $1 AND workflow_state <> 'deleted' \
         ORDER BY points DESC, id ASC",
    )
    .bind(proficiency_id)
    .fetch_all(pool)
    .await
}

pub async fn find_outcome_calculation_method(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
) -> Result<Option<OutcomeCalculationMethodRow>, Error> {
    sqlx::query_as(
        "SELECT id, context_type, context_id, calculation_method, calculation_int, workflow_state \
         FROM outcome_calculation_methods \
         WHERE context_type = $1 AND context_id = $2 AND workflow_state = 'active' LIMIT 1",
    )
    .bind(context_type)
    .bind(context_id)
    .fetch_optional(pool)
    .await
}

// ---- Outcome Imports ----

pub async fn find_outcome_import(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    import_id: i64,
) -> Result<Option<OutcomeImportRow>, Error> {
    sqlx::query_as(
        "SELECT id, workflow_state, context_id, context_type, user_id, attachment_id, \
         progress, ended_at, created_at, updated_at, data::text AS data_text, \
         learning_outcome_group_id \
         FROM outcome_imports \
         WHERE id = $1 AND context_type = $2 AND context_id = $3",
    )
    .bind(import_id)
    .bind(context_type)
    .bind(context_id)
    .fetch_optional(pool)
    .await
}

pub async fn outcome_import_errors(
    pool: &PgPool,
    import_id: i64,
) -> Result<Vec<OutcomeImportErrorRow>, Error> {
    sqlx::query_as(
        "SELECT row, message FROM outcome_import_errors \
         WHERE outcome_import_id = $1 ORDER BY row ASC LIMIT 25",
    )
    .bind(import_id)
    .fetch_all(pool)
    .await
}

pub async fn created_group_ids_for_import(
    pool: &PgPool,
    import_id: i64,
) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT id FROM learning_outcome_groups WHERE outcome_import_id = $1 ORDER BY id ASC",
    )
    .bind(import_id)
    .fetch_all(pool)
    .await
}

// ---- Rubrics API ----

const RUBRIC_COLS: &str = "id, user_id, rubric_id, context_id, context_type, data, \
    points_possible, title, description, reusable, public, read_only, \
    free_form_criterion_comments, hide_score_total, workflow_state, rating_order, \
    button_display, rubric_imports_id";

pub async fn list_context_rubrics(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
) -> Result<Vec<RubricRow>, Error> {
    let sql = format!(
        "SELECT {RUBRIC_COLS} FROM rubrics \
         WHERE context_type = $1 AND context_id = $2 \
           AND workflow_state NOT IN ('archived', 'deleted', 'draft') \
         ORDER BY id ASC"
    );
    sqlx::query_as(&sql)
        .bind(context_type)
        .bind(context_id)
        .fetch_all(pool)
        .await
}

pub async fn find_bookmarked_rubric(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    rubric_id: i64,
) -> Result<Option<RubricRow>, Error> {
    let sql = format!(
        "SELECT r.id, r.user_id, r.rubric_id, r.context_id, r.context_type, r.data, \
         r.points_possible, r.title, r.description, r.reusable, r.public, r.read_only, \
         r.free_form_criterion_comments, r.hide_score_total, r.workflow_state, \
         r.rating_order, r.button_display, r.rubric_imports_id \
         FROM rubric_associations ra \
         INNER JOIN rubrics r ON r.id = ra.rubric_id \
         WHERE ra.context_type = $1 AND ra.context_id = $2 \
           AND ra.workflow_state = 'active' AND ra.bookmarked = true \
           AND ra.rubric_id = $3 \
         LIMIT 1"
    );
    sqlx::query_as(&sql)
        .bind(context_type)
        .bind(context_id)
        .bind(rubric_id)
        .fetch_optional(pool)
        .await
}

pub async fn rubrics_for_context_by_ids(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    ids: &[i64],
) -> Result<Vec<RubricRow>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = format!(
        "SELECT {RUBRIC_COLS} FROM rubrics \
         WHERE context_type = $1 AND context_id = $2 AND id = ANY($3) \
         ORDER BY id ASC"
    );
    sqlx::query_as(&sql)
        .bind(context_type)
        .bind(context_id)
        .bind(ids)
        .fetch_all(pool)
        .await
}

pub async fn rubrics_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<RubricRow>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = format!(
        "SELECT {RUBRIC_COLS} FROM rubrics \
         WHERE id = ANY($1) \
         ORDER BY id ASC"
    );
    sqlx::query_as(&sql)
        .bind(ids)
        .fetch_all(pool)
        .await
}

/// Active `rubric_associations` by id with full `row_to_json` (for `rubric_assessment_json style=full`).
pub async fn active_rubric_associations_json_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<(i64, Option<bool>, String, Option<NaiveDateTime>, Option<NaiveDateTime>)>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, hide_points, row_to_json(ra.*)::text, created_at, updated_at
         FROM public.rubric_associations ra
         WHERE id = ANY($1) AND workflow_state <> 'deleted'",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// The course of each association whose `assignment` is set
/// (`association_type = 'Assignment'`): id, settings, root account, account.
pub async fn rubric_association_assignment_courses(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<(i64, Option<String>, i64, i64)>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT ra.id, c.settings, c.root_account_id, c.account_id
         FROM public.rubric_associations ra
         JOIN public.assignments a ON a.id = ra.association_id
         JOIN public.courses c ON c.id = a.context_id AND a.context_type = 'Course'
         WHERE ra.id = ANY($1) AND ra.association_type = 'Assignment'",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn rubric_associations_for_rubric(
    pool: &PgPool,
    rubric_id: i64,
    association_type: Option<&str>,
) -> Result<Vec<RubricAssociationRow>, Error> {
    let type_clause = if association_type.is_some() {
        " AND association_type = $2"
    } else {
        ""
    };
    let sql = format!(
        "SELECT id, rubric_id, association_id, association_type, use_for_grading, title, \
         summary_data, purpose, url, context_id, context_type, hide_score_total, bookmarked, \
         hide_points, hide_outcome_results, workflow_state \
         FROM rubric_associations \
         WHERE rubric_id = $1 AND workflow_state = 'active' {type_clause} \
         ORDER BY id ASC"
    );
    let mut q = sqlx::query_as(&sql).bind(rubric_id);
    if let Some(t) = association_type {
        q = q.bind(t);
    }
    q.fetch_all(pool).await
}

pub async fn rubric_assessments_for_rubric(
    pool: &PgPool,
    rubric_id: i64,
    course_context_id: Option<i64>,
    assessment_type: Option<&str>,
) -> Result<Vec<RubricAssessmentRow>, Error> {
    let join = if course_context_id.is_some() {
        " INNER JOIN rubric_associations rassoc ON rassoc.id = ra.rubric_association_id \
          AND rassoc.context_type = 'Course' AND rassoc.context_id = $2"
    } else {
        ""
    };
    let type_clause = match (course_context_id.is_some(), assessment_type.is_some()) {
        (true, true) => " AND ra.assessment_type = $3",
        (false, true) => " AND ra.assessment_type = $2",
        _ => "",
    };
    let sql = format!(
        "SELECT ra.id, ra.user_id, ra.rubric_id, ra.rubric_association_id, ra.score, ra.data, \
         ra.artifact_id, ra.artifact_type, ra.assessment_type, ra.assessor_id, \
         ra.artifact_attempt, ra.hide_points \
         FROM rubric_assessments ra {join} \
         WHERE ra.rubric_id = $1 {type_clause} \
         ORDER BY ra.id ASC"
    );
    let mut q = sqlx::query_as(&sql).bind(rubric_id);
    if let Some(cid) = course_context_id {
        q = q.bind(cid);
    }
    if let Some(t) = assessment_type {
        q = q.bind(t);
    }
    q.fetch_all(pool).await
}

pub async fn rubric_used_locations(
    pool: &PgPool,
    rubric_id: i64,
) -> Result<Vec<UsedLocationRow>, Error> {
    sqlx::query_as(
        "SELECT c.id AS course_id, c.name AS course_name, c.workflow_state AS course_workflow_state, \
         c.conclude_at AS course_conclude_at, c.restrict_enrollments_to_course_dates AS course_restrict_dates, \
         t.end_at AS term_end_at, a.id AS assignment_id, a.title AS assignment_title \
         FROM assignments a \
         INNER JOIN rubric_associations ra ON ra.association_id = a.id AND ra.association_type = 'Assignment' \
         INNER JOIN courses c ON a.context_id = c.id AND a.context_type = 'Course' \
         LEFT JOIN enrollment_terms t ON t.id = c.enrollment_term_id \
         WHERE ra.rubric_id = $1 AND ra.workflow_state = 'active' \
           AND a.workflow_state NOT IN ('deleted', 'deleting', 'duplicating', 'failed_to_duplicate', 'migrating') \
           AND c.workflow_state <> 'deleted' \
         ORDER BY c.name ASC, a.title ASC",
    )
    .bind(rubric_id)
    .fetch_all(pool)
    .await
}

pub async fn find_rubric_import(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    import_id: Option<i64>,
) -> Result<Option<RubricImportRow>, Error> {
    let col = if context_type == "Account" {
        "account_id"
    } else {
        "course_id"
    };
    match import_id {
        Some(id) => {
            let sql = format!(
                "SELECT id, root_account_id, workflow_state, user_id, attachment_id, progress, \
                 error_count, error_data::text AS error_data_text, created_at, updated_at, \
                 account_id, course_id \
                 FROM rubric_imports WHERE {col} = $1 AND id = $2 LIMIT 1"
            );
            sqlx::query_as(&sql)
                .bind(context_id)
                .bind(id)
                .fetch_optional(pool)
                .await
        }
        None => {
            let sql = format!(
                "SELECT id, root_account_id, workflow_state, user_id, attachment_id, progress, \
                 error_count, error_data::text AS error_data_text, created_at, updated_at, \
                 account_id, course_id \
                 FROM rubric_imports WHERE {col} = $1 ORDER BY id DESC LIMIT 1"
            );
            sqlx::query_as(&sql)
                .bind(context_id)
                .fetch_optional(pool)
                .await
        }
    }
}

pub async fn find_attachment_meta(
    pool: &PgPool,
    attachment_id: i64,
) -> Result<Option<AttachmentMetaRow>, Error> {
    sqlx::query_as("SELECT id, filename, size FROM attachments WHERE id = $1")
        .bind(attachment_id)
        .fetch_optional(pool)
        .await
}

// ---- LMGB User Details & Settings ----

pub async fn user_course_sections(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<CourseSectionRow>, Error> {
    sqlx::query_as(
        "SELECT DISTINCT cs.id, cs.name \
         FROM course_sections cs \
         INNER JOIN enrollments e ON e.course_section_id = cs.id \
         WHERE cs.course_id = $1 \
           AND e.workflow_state <> 'deleted' \
           AND e.user_id = $2 \
         ORDER BY cs.name ASC",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn user_last_login(
    pool: &PgPool,
    user_id: i64,
) -> Result<Option<NaiveDateTime>, Error> {
    sqlx::query_scalar(
        "SELECT last_login_at FROM pseudonyms \
         WHERE user_id = $1 AND last_login_at IS NOT NULL \
         ORDER BY last_login_at DESC LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn user_exists(pool: &PgPool, user_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE id = $1)")
        .bind(user_id)
        .fetch_one(pool)
        .await
}

pub async fn user_preferences(pool: &PgPool, user_id: i64) -> Result<Option<String>, Error> {
    let row: Option<(Option<String>,)> =
        sqlx::query_as("SELECT preferences FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_optional(pool)
            .await?;
    Ok(row.and_then(|(p,)| p))
}

pub async fn user_preference_value(
    pool: &PgPool,
    user_id: i64,
    key: &str,
    sub_key: &str,
) -> Result<Option<String>, Error> {
    let row: Option<(Option<String>,)> = sqlx::query_as(
        "SELECT value FROM public.user_preference_values \
         WHERE user_id = $1 AND key = $2 AND sub_key = $3",
    )
    .bind(user_id)
    .bind(key)
    .bind(sub_key)
    .fetch_optional(pool)
    .await?;
    Ok(row.and_then(|(v,)| v))
}

pub async fn user_course_enrollment_types(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<String>, Error> {
    sqlx::query_scalar(
        "SELECT type FROM enrollments WHERE course_id = $1 AND user_id = $2 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

// ---- Live Assessments ----

pub async fn list_live_assessments(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
) -> Result<Vec<LiveAssessmentRow>, Error> {
    sqlx::query_as(
        "SELECT id, key, title, context_id, context_type, created_at, updated_at \
         FROM live_assessments_assessments \
         WHERE context_type = $1 AND context_id = $2 ORDER BY id ASC",
    )
    .bind(context_type)
    .bind(context_id)
    .fetch_all(pool)
    .await
}

pub async fn find_live_assessment(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    id: i64,
) -> Result<Option<LiveAssessmentRow>, Error> {
    sqlx::query_as(
        "SELECT id, key, title, context_id, context_type, created_at, updated_at \
         FROM live_assessments_assessments \
         WHERE context_type = $1 AND context_id = $2 AND id = $3",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn live_assessments_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<LiveAssessmentRow>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, key, title, context_id, context_type, created_at, updated_at \
         FROM live_assessments_assessments WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn list_live_assessment_results(
    pool: &PgPool,
    assessment_id: i64,
    user_id: Option<i64>,
) -> Result<Vec<LiveAssessmentResultRow>, Error> {
    match user_id {
        Some(uid) => {
            sqlx::query_as(
                "SELECT id, user_id, assessor_id, assessment_id, passed, assessed_at \
                 FROM live_assessments_results \
                 WHERE assessment_id = $1 AND user_id = $2 ORDER BY id ASC",
            )
            .bind(assessment_id)
            .bind(uid)
            .fetch_all(pool)
            .await
        }
        None => {
            sqlx::query_as(
                "SELECT id, user_id, assessor_id, assessment_id, passed, assessed_at \
                 FROM live_assessments_results \
                 WHERE assessment_id = $1 ORDER BY id ASC",
            )
            .bind(assessment_id)
            .fetch_all(pool)
            .await
        }
    }
}

pub async fn user_in_course(pool: &PgPool, course_id: i64, user_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM enrollments \
         WHERE course_id = $1 AND user_id = $2 \
           AND workflow_state NOT IN ('deleted', 'rejected'))",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Active pseudonym `sis_user_id` per user in a root account (`pseudonyms.active`).
pub async fn active_sis_user_ids(
    pool: &PgPool,
    root_account_id: i64,
    user_ids: &[i64],
) -> Result<HashMap<i64, String>, Error> {
    if user_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT DISTINCT ON (user_id) user_id, sis_user_id \
         FROM public.pseudonyms \
         WHERE account_id = $1 AND workflow_state = 'active' \
           AND sis_user_id IS NOT NULL AND user_id = ANY($2) \
         ORDER BY user_id, id ASC",
    )
    .bind(root_account_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

/// `plugin_settings` row for a named plugin (`AcademicBenchmark.config`).
pub async fn plugin_settings_by_name(
    pool: &PgPool,
    name: &str,
) -> Result<Option<(Option<String>, Option<bool>)>, Error> {
    sqlx::query_as("SELECT settings, disabled FROM public.plugin_settings WHERE name = $1 LIMIT 1")
        .bind(name)
        .fetch_optional(pool)
        .await
}

/// Bookmarked rubric associations with their rubric rows for legacy `rubrics#index` HTML.
pub async fn list_bookmarked_rubrics(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
) -> Result<Vec<RubricRow>, Error> {
    sqlx::query_as(
        "SELECT r.id, r.user_id, r.rubric_id, r.context_id, r.context_type, r.data, \
         r.points_possible, r.title, r.description, r.reusable, r.public, r.read_only, \
         r.free_form_criterion_comments, r.hide_score_total, r.workflow_state, \
         r.rating_order, r.button_display, r.rubric_imports_id \
         FROM public.rubric_associations ra \
         INNER JOIN public.rubrics r ON r.id = ra.rubric_id \
         WHERE ra.context_type = $1 AND ra.context_id = $2 \
           AND ra.workflow_state = 'active' AND ra.bookmarked = true \
         ORDER BY ra.id ASC",
    )
    .bind(context_type)
    .bind(context_id)
    .fetch_all(pool)
    .await
}

/// Count of active `purpose = 'grading'` rubric associations per rubric ID.
pub async fn rubric_for_grading_association_counts(
    pool: &PgPool,
    rubric_ids: &[i64],
) -> Result<Vec<(i64, i64)>, Error> {
    if rubric_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT rubric_id, COUNT(*) \
         FROM public.rubric_associations \
         WHERE rubric_id = ANY($1) AND workflow_state = 'active' AND purpose = 'grading' \
         GROUP BY rubric_id",
    )
    .bind(rubric_ids)
    .fetch_all(pool)
    .await
}

/// Distinct `learning_outcome_id`s that already have results for `rubric_id`
/// (`Rubric#learning_outcome_ids_from_results`).
pub async fn rubric_learning_outcome_ids_from_results(
    pool: &PgPool,
    rubric_id: i64,
) -> Result<Vec<i64>, Error> {
    let has_alignments: bool = sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM public.content_tags \
           WHERE content_type = 'Rubric' AND content_id = $1 \
             AND tag_type = 'learning_outcome' AND workflow_state <> 'deleted' \
         )",
    )
    .bind(rubric_id)
    .fetch_one(pool)
    .await?;
    if !has_alignments {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT lor.learning_outcome_id \
         FROM public.learning_outcome_results lor \
         INNER JOIN public.rubric_assessments ra \
           ON lor.associated_asset_type = 'RubricAssessment' AND lor.associated_asset_id = ra.id \
         WHERE ra.rubric_id = $1 AND lor.workflow_state <> 'deleted'",
    )
    .bind(rubric_id)
    .fetch_all(pool)
    .await
}

/// `AcademicBenchmark.queue_migration_for`'s `cm.save!`: a site admin
/// migration with `root_account_id = 0` and no `migration_type` column.
pub async fn insert_global_migration(
    pool: &PgPool,
    site_admin_id: i64,
    user_id: i64,
    settings: &str,
    now: chrono::NaiveDateTime,
) -> Result<i64, Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    sqlx::query_scalar(
        "INSERT INTO content_migrations
            (context_id, context_type, user_id, workflow_state, migration_settings, root_account_id, created_at, updated_at)
         VALUES ($1, 'Account', $2, 'created', $3, 0, $4, $4) RETURNING id",
    )
    .bind(scope.stored(site_admin_id)?)
    .bind(scope.stored(user_id)?)
    .bind(settings)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    let __res = scope.returned(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn course_uuid(pool: &PgPool, course_id: i64) -> Result<Option<String>, Error> {
    sqlx::query_scalar("SELECT uuid FROM public.courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

pub async fn user_uuid(pool: &PgPool, user_id: i64) -> Result<Option<String>, Error> {
    sqlx::query_scalar("SELECT uuid FROM public.users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

/// `ContentTag.active.where(context: course).learning_outcome_links.pluck(:content_id)`.
pub async fn course_outcome_link_ids(pool: &PgPool, course_id: i64, not_deleted: bool) -> Result<Vec<i64>, Error> {
    // `ContentTag.active` is `workflow_state = 'active'`; `not_deleted` is `<> 'deleted'`
    let state = if not_deleted { "workflow_state <> 'deleted'" } else { "workflow_state = 'active'" };
    sqlx::query_scalar(&format!(
        "SELECT content_id FROM public.content_tags
         WHERE context_type = 'Course' AND context_id = $1 AND {state}
           AND tag_type = 'learning_outcome_association' AND associated_asset_type = 'LearningOutcomeGroup'
           AND content_type = 'LearningOutcome'
         ORDER BY id"
    ))
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `Assignment.active.where(context: course, submission_types: "external_tool").pluck(:id)`.
pub async fn active_external_tool_assignment_ids(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.assignments
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'
           AND submission_types = 'external_tool'
         ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

#[derive(FromRow, Clone)]
pub struct QuizLtiAssignment {
    pub id: i64,
    pub title: Option<String>,
    pub submission_types: Option<String>,
}

/// `Assignment.active.where(context: course).quiz_lti` (one id when `only`).
pub async fn quiz_lti_assignments(pool: &PgPool, course_id: i64, only: Option<i64>) -> Result<Vec<QuizLtiAssignment>, Error> {
    sqlx::query_as(
        "SELECT a.id, a.title, a.submission_types FROM public.assignments a
         WHERE a.context_type = 'Course' AND a.context_id = $1 AND a.workflow_state <> 'deleted'
           AND a.submission_types = 'external_tool'
           AND EXISTS (SELECT 1 FROM public.content_tags ct
                       WHERE ct.context_id = a.id AND ct.context_type = 'Assignment'
                         AND ct.content_type = 'ContextExternalTool'
                         AND EXISTS (SELECT 1 FROM public.context_external_tools t
                                     WHERE t.id = ct.content_id AND t.tool_id = 'Quizzes 2'))
           AND ($2::bigint IS NULL OR a.id = $2)
         ORDER BY a.id",
    )
    .bind(course_id)
    .bind(only)
    .fetch_all(pool)
    .await
}
