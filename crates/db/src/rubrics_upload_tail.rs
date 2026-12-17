//! DB helpers for Batch 4 (rubrics upload/import, question_banks reorder,
//! account default grading scheme write + recompute).

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

use crate::outcomes_rubrics_rows::{RubricImportRow, RubricRow};

pub async fn create_rubric_import(
    pool: &PgPool,
    root_account_id: i64,
    ctx_type: &str,
    ctx_id: i64,
    user_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<RubricImportRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    let mut __res = {
    let (account_id, course_id) = match ctx_type {
        "Account" => (Some(ctx_id), None),
        "Course" => (None, Some(ctx_id)),
        _ => (None, None),
    };
    sqlx::query_as::<_, RubricImportRow>(
        "INSERT INTO rubric_imports \
             (root_account_id, workflow_state, user_id, attachment_id, progress, \
              error_count, error_data, created_at, updated_at, account_id, course_id) \
         VALUES ($1, 'initializing', $2, NULL, 0, 0, '[]'::jsonb, $3, $3, $4, $5) \
         RETURNING id, root_account_id, workflow_state, user_id, attachment_id, \
                   progress, error_count, error_data::text AS error_data_text, \
                   created_at, updated_at, account_id, course_id",
    )
    .bind(scope.stored(root_account_id)?)
    .bind(scope.stored_opt(user_id)?)
    .bind(now)
    .bind(account_id)
    .bind(course_id)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.root_account_id = scope.returned(__res.root_account_id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.attachment_id = scope.returned_opt(__res.attachment_id)?;
    __res.account_id = scope.returned_opt(__res.account_id)?;
    __res.course_id = scope.returned_opt(__res.course_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn finalize_rubric_import(
    pool: &PgPool,
    id: i64,
    attachment_id: i64,
    now: NaiveDateTime,
) -> Result<RubricImportRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res = {
    sqlx::query_as::<_, RubricImportRow>(
        "UPDATE rubric_imports \
         SET attachment_id = $2, workflow_state = 'created', updated_at = $3 \
         WHERE id = $1 \
         RETURNING id, root_account_id, workflow_state, user_id, attachment_id, \
                   progress, error_count, error_data::text AS error_data_text, \
                   created_at, updated_at, account_id, course_id",
    )
    .bind(scope.stored(id)?)
    .bind(scope.stored(attachment_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.root_account_id = scope.returned(__res.root_account_id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.attachment_id = scope.returned_opt(__res.attachment_id)?;
    __res.account_id = scope.returned_opt(__res.account_id)?;
    __res.course_id = scope.returned_opt(__res.course_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn rubrics_by_import_id(
    pool: &PgPool,
    ctx_type: &str,
    ctx_id: i64,
    import_id: i64,
) -> Result<Vec<RubricRow>, sqlx::Error> {
    sqlx::query_as::<_, RubricRow>(
        "SELECT id, user_id, rubric_id, context_id, context_type, data, \
                points_possible, title, description, reusable, public, read_only, \
                free_form_criterion_comments, hide_score_total, workflow_state, \
                rating_order, button_display, rubric_imports_id \
         FROM public.rubrics \
         WHERE context_type = $1 AND context_id = $2 AND rubric_imports_id = $3 \
         ORDER BY id ASC",
    )
    .bind(ctx_type)
    .bind(ctx_id)
    .bind(import_id)
    .fetch_all(pool)
    .await
}

pub async fn find_question_bank_in_context(
    pool: &PgPool,
    ctx_type: &str,
    ctx_id: i64,
    bank_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar::<_, i64>(
        "SELECT id FROM public.assessment_question_banks \
         WHERE context_type = $1 AND context_id = $2 AND id = $3",
    )
    .bind(ctx_type)
    .bind(ctx_id)
    .bind(bank_id)
    .fetch_optional(pool)
    .await
}

/// Returns true if the bank has at least one active question.
pub async fn question_bank_has_active_question(
    pool: &PgPool,
    bank_id: i64,
) -> Result<bool, sqlx::Error> {
    let exists: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM public.assessment_questions \
         WHERE assessment_question_bank_id = $1 AND workflow_state = 'active' \
         LIMIT 1",
    )
    .bind(bank_id)
    .fetch_optional(pool)
    .await?;
    Ok(exists.is_some())
}

/// Matches `acts_as_list`'s `update_order(ids)` scoped to `assessment_question_bank_id`.
pub async fn reorder_question_bank_questions(
    pool: &PgPool,
    bank_id: i64,
    raw_ids: &[i64],
) -> Result<(), sqlx::Error> {
    let mut done_ids: Vec<i64> = Vec::new();
    for &id in raw_ids {
        if id > 0 && !done_ids.contains(&id) {
            done_ids.push(id);
        }
    }
    if done_ids.is_empty() {
        return Ok(());
    }

    let mut scope = crate::shards::WriteScope::for_parent(pool, bank_id).await?;
    let moving_positions: Vec<Option<i32>> = sqlx::query_scalar(
        "SELECT position FROM assessment_questions \
         WHERE assessment_question_bank_id = $1 AND id = ANY($2) \
         ORDER BY position ASC NULLS LAST, id ASC",
    )
    .bind(scope.stored(bank_id)?)
    .bind(&done_ids)
    .fetch_all(&mut *scope.tx)
    .await?;

    let mut case_parts: Vec<String> = Vec::new();
    for (idx, id) in done_ids.iter().enumerate() {
        case_parts.push(format!("WHEN id = {id} THEN {}", idx + 1));
    }
    let mlen = moving_positions.len();
    for (idx, pos) in moving_positions.iter().enumerate() {
        if let Some(p) = pos {
            case_parts.push(format!("WHEN position <= {p} THEN position + {}", mlen - idx));
        }
    }
    let sql = format!(
        "UPDATE assessment_questions \
         SET position = CASE {} ELSE position END \
         WHERE assessment_question_bank_id = $1",
        case_parts.join(" ")
    );
    sqlx::query(&sql).bind(scope.stored(bank_id)?).execute(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn update_account_grading_standard(
    pool: &PgPool,
    account_id: i64,
    grading_standard_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, account_id).await?;
    sqlx::query(
        "UPDATE accounts SET grading_standard_id = $2, updated_at = $3 WHERE id = $1",
    )
    .bind(scope.stored(account_id)?)
    .bind(scope.stored_opt(grading_standard_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn sub_accounts_without_grading_standard(
    pool: &PgPool,
    parent_account_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar::<_, i64>(
        "SELECT id FROM public.accounts \
         WHERE parent_account_id = $1 AND grading_standard_id IS NULL \
           AND workflow_state <> 'deleted' \
         ORDER BY id ASC",
    )
    .bind(parent_account_id)
    .fetch_all(pool)
    .await
}

pub async fn courses_using_account_default_grading(
    pool: &PgPool,
    account_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar::<_, i64>(
        "SELECT id FROM public.courses \
         WHERE account_id = $1 AND grading_standard_id IS NULL \
           AND workflow_state NOT IN ('completed', 'deleted') \
         ORDER BY id ASC",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct RegradeSubRow {
    pub id: i64,
    pub score: Option<f64>,
    pub grade: Option<String>,
    pub published_grade: Option<String>,
    pub points_possible: Option<f64>,
}

pub async fn affected_assignment_ids_for_course(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar::<_, i64>(
        "SELECT id FROM public.assignments \
         WHERE context_type = 'Course' AND context_id = $1 \
           AND grading_type IN ('letter_grade', 'gpa_scale') \
           AND grading_standard_id IS NULL \
         ORDER BY id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn graded_submissions_for_assignments(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<RegradeSubRow>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as::<_, RegradeSubRow>(
        "SELECT s.id, s.score, s.grade, s.published_grade, a.points_possible \
         FROM public.submissions s \
         JOIN public.assignments a ON a.id = s.assignment_id \
         WHERE s.assignment_id = ANY($1) AND s.grade IS NOT NULL \
         ORDER BY s.id ASC",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

pub async fn update_submission_grades_bulk(
    pool: &PgPool,
    updates: &[(i64, String)],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if updates.is_empty() {
        return Ok(());
    }
    let mut scope = crate::shards::WriteScope::for_parent(pool, updates.first().map(|x| x.0).unwrap_or(0)).await?;
    for (sub_id, new_grade) in updates {
        sqlx::query(
            "UPDATE submissions \
             SET grade = $2, published_grade = $2, updated_at = $3 \
             WHERE id = $1",
        )
        .bind(*sub_id)
        .bind(new_grade)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

#[derive(Clone, Debug, FromRow)]
pub struct RegradeVersionRow {
    pub id: i64,
    pub versionable_id: i64,
    pub yaml: Option<String>,
    pub points_possible: Option<f64>,
}

pub async fn latest_submission_versions_for_assignments(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<RegradeVersionRow>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as::<_, RegradeVersionRow>(
        "SELECT DISTINCT ON (v.versionable_id) \
                v.id, v.versionable_id, v.yaml, a.points_possible \
         FROM public.versions v \
         JOIN public.submissions s ON s.id = v.versionable_id \
         JOIN public.assignments a ON a.id = s.assignment_id \
         WHERE v.versionable_type = 'Submission' AND s.assignment_id = ANY($1) \
         ORDER BY v.versionable_id ASC, v.number DESC",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

pub async fn submission_attribute_names(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT attname::text FROM pg_attribute WHERE attrelid = 'public.submissions'::regclass
         AND attnum > 0 AND NOT attisdropped ORDER BY attnum",
    ).fetch_all(pool).await
}

pub async fn update_version_yaml(
    conn: &mut sqlx::PgConnection,
    version_id: i64,
    yaml: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE versions SET yaml = $2 WHERE id = $1")
        .bind(version_id)
        .bind(yaml)
        .execute(conn)
        .await?;
    Ok(())
}

/// A `rubric_assessment_imports` row, columns in table order.
#[derive(Clone, Debug, FromRow)]
pub struct RubricAssessmentImportRow {
    pub id: i64,
    pub root_account_id: i64,
    pub workflow_state: String,
    pub user_id: Option<i64>,
    pub assignment_id: i64,
    pub attachment_id: Option<i64>,
    pub course_id: i64,
    pub progress: i32,
    pub error_count: i32,
    pub error_data_text: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

const RAI_COLS: &str = "id, root_account_id, workflow_state, user_id, assignment_id, attachment_id, course_id, \
     progress, error_count, error_data::text AS error_data_text, created_at, updated_at";

/// `RubricAssessmentImport.find(id)`.
pub async fn rubric_assessment_import(pool: &PgPool, id: i64) -> Result<Option<RubricAssessmentImportRow>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {RAI_COLS} FROM public.rubric_assessment_imports WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `RubricAssessmentImport.create!(.., workflow_state: :initializing)`.
pub async fn create_rubric_assessment_import(
    pool: &PgPool,
    root_account_id: i64,
    user_id: Option<i64>,
    assignment_id: i64,
    course_id: i64,
    now: NaiveDateTime,
) -> Result<RubricAssessmentImportRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let mut __res: RubricAssessmentImportRow = {
    sqlx::query_as(&format!(
        "INSERT INTO rubric_assessment_imports \
             (root_account_id, workflow_state, user_id, assignment_id, course_id, progress, error_count, error_data, \
              created_at, updated_at) \
         VALUES ($1, 'initializing', $2, $3, $4, 0, 0, '[]'::json, $5, $5) RETURNING {RAI_COLS}"
    ))
    .bind(scope.stored(root_account_id)?)
    .bind(scope.stored_opt(user_id)?)
    .bind(scope.stored(assignment_id)?)
    .bind(scope.stored(course_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.root_account_id = scope.returned(__res.root_account_id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.assignment_id = scope.returned(__res.assignment_id)?;
    __res.attachment_id = scope.returned_opt(__res.attachment_id)?;
    __res.course_id = scope.returned(__res.course_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `import.attachment = att; import.workflow_state = :created; import.save!`.
pub async fn finalize_rubric_assessment_import(
    pool: &PgPool,
    id: i64,
    attachment_id: i64,
    now: NaiveDateTime,
) -> Result<RubricAssessmentImportRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: RubricAssessmentImportRow = {
    sqlx::query_as(&format!(
        "UPDATE rubric_assessment_imports SET attachment_id = $2, workflow_state = 'created', updated_at = $3 \
         WHERE id = $1 RETURNING {RAI_COLS}"
    ))
    .bind(scope.stored(id)?)
    .bind(scope.stored(attachment_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.root_account_id = scope.returned(__res.root_account_id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.assignment_id = scope.returned(__res.assignment_id)?;
    __res.attachment_id = scope.returned_opt(__res.attachment_id)?;
    __res.course_id = scope.returned(__res.course_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `assignment.rubric_association`: the first grading association by
/// `created_at`, in any workflow state, as (id, context_type, context_id).
pub async fn assignment_grading_rubric_association(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<(i64, String, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_type, context_id FROM public.rubric_associations \
         WHERE association_type = 'Assignment' AND association_id = $1 AND purpose = 'grading' \
         ORDER BY created_at, id LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

/// An attachment's `id`, `filename` and `size`.
pub async fn attachment_slice(pool: &PgPool, id: i64) -> Result<Option<(i64, Option<String>, Option<i64>)>, sqlx::Error> {
    sqlx::query_as("SELECT id, filename, size FROM public.attachments WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}
