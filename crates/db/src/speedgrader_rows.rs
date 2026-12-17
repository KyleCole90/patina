//! Postgres queries for the `speedgrader` route group:
//! - `gradebooks#speed_grader` (HTML + `.json`)
//! - `gradebooks#speed_grader_settings`
//! - `provisional_grades#{status,select,bulk_select,publish}`
//! - `anonymous_provisional_grades#status`
//! - `moderation_set#{index,create}`
//! - `rubric_assessments#create`

use chrono::{Datelike, NaiveDateTime};
use sqlx::{FromRow, PgPool};

// ============================================================================
// Courses, late policies, custom grade statuses, post policies
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct SgCourse {
    pub id: i64,
    pub name: Option<String>,
    pub course_code: Option<String>,
    pub account_id: i64,
    pub root_account_id: i64,
    pub workflow_state: String,
    pub settings: Option<String>,
    pub conclude_at: Option<NaiveDateTime>,
    pub restrict_enrollments_to_course_dates: Option<bool>,
    pub enrollment_term_id: Option<i64>,
    pub sis_source_id: Option<String>,
    pub grading_standard_id: Option<i64>,
    pub group_weighting_scheme: Option<String>,
    pub time_zone: Option<String>,
    pub locale: Option<String>,
}

pub async fn course_by_id(pool: &PgPool, id: i64) -> Result<Option<SgCourse>, sqlx::Error> {
    sqlx::query_as::<_, SgCourse>(
        "SELECT id, name, course_code, account_id, root_account_id, workflow_state, settings,
                conclude_at, restrict_enrollments_to_course_dates, enrollment_term_id,
                sis_source_id, grading_standard_id, group_weighting_scheme, time_zone, locale
         FROM courses
         WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn term_end_at(pool: &PgPool, term_id: i64) -> Result<Option<NaiveDateTime>, sqlx::Error> {
    sqlx::query_scalar::<_, Option<NaiveDateTime>>(
        "SELECT end_at FROM enrollment_terms WHERE id = $1",
    )
    .bind(term_id)
    .fetch_optional(pool)
    .await
    .map(|opt| opt.flatten())
}

#[derive(Clone, Debug, FromRow)]
pub struct LatePolicyRow {
    pub id: i64,
    pub course_id: i64,
    pub missing_submission_deduction_enabled: bool,
    pub missing_submission_deduction: Option<String>,
    pub late_submission_deduction_enabled: bool,
    pub late_submission_deduction: Option<String>,
    pub late_submission_interval: Option<String>,
    pub late_submission_minimum_percent_enabled: bool,
    pub late_submission_minimum_percent: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

pub async fn course_late_policy(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<LatePolicyRow>, sqlx::Error> {
    sqlx::query_as::<_, LatePolicyRow>(
        "SELECT id, course_id, missing_submission_deduction_enabled,
                missing_submission_deduction::text AS missing_submission_deduction,
                late_submission_deduction_enabled,
                late_submission_deduction::text AS late_submission_deduction,
                late_submission_interval,
                late_submission_minimum_percent_enabled,
                late_submission_minimum_percent::text AS late_submission_minimum_percent,
                created_at, updated_at
         FROM late_policies
         WHERE course_id = $1
         LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct CustomGradeStatusRow {
    pub id: i64,
    pub color: Option<String>,
    pub name: Option<String>,
    pub workflow_state: Option<String>,
    pub root_account_id: Option<i64>,
    pub created_by_id: Option<i64>,
    pub deleted_by_id: Option<i64>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub applies_to_submissions: Option<bool>,
    pub applies_to_final_grade: Option<bool>,
    pub allow_final_grade_value: Option<bool>,
    pub icon: Option<String>,
}

pub async fn active_custom_grade_statuses(
    pool: &PgPool,
    root_account_id: i64,
) -> Result<Vec<CustomGradeStatusRow>, sqlx::Error> {
    sqlx::query_as::<_, CustomGradeStatusRow>(
        "SELECT id, color, name, workflow_state, root_account_id, created_by_id, deleted_by_id,
                created_at, updated_at, applies_to_submissions, applies_to_final_grade,
                allow_final_grade_value, icon
         FROM custom_grade_statuses
         WHERE root_account_id = $1 AND workflow_state = 'active'
         ORDER BY id",
    )
    .bind(root_account_id)
    .fetch_all(pool)
    .await
}

pub async fn assignment_post_manually(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    let asg_policy = sqlx::query_scalar::<_, bool>(
        "SELECT post_manually FROM post_policies WHERE assignment_id = $1 LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await?;
    if let Some(v) = asg_policy {
        return Ok(v);
    }
    let course_policy = sqlx::query_scalar::<_, bool>(
        "SELECT post_manually FROM post_policies
         WHERE course_id = $1 AND assignment_id IS NULL
         LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    Ok(course_policy.unwrap_or(false))
}

// ============================================================================
// Assignments
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct SgAssignment {
    pub id: i64,
    pub title: Option<String>,
    pub description: Option<String>,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub points_possible: Option<f64>,
    pub min_score: Option<f64>,
    pub max_score: Option<f64>,
    pub mastery_score: Option<f64>,
    pub grading_type: Option<String>,
    pub submission_types: Option<String>,
    pub workflow_state: String,
    pub context_id: i64,
    pub context_type: String,
    pub assignment_group_id: Option<i64>,
    pub grading_standard_id: Option<i64>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub submissions_downloads: Option<i32>,
    pub peer_review_count: Option<i32>,
    pub peer_reviews_due_at: Option<NaiveDateTime>,
    pub peer_reviews_assigned: Option<bool>,
    pub peer_reviews: Option<bool>,
    pub automatic_peer_reviews: Option<bool>,
    pub all_day: Option<bool>,
    pub all_day_date: Option<chrono::NaiveDate>,
    pub could_be_locked: Option<bool>,
    pub cloned_item_id: Option<i64>,
    pub position: Option<i32>,
    pub migration_id: Option<String>,
    pub grade_group_students_individually: Option<bool>,
    pub anonymous_peer_reviews: Option<bool>,
    pub time_zone_edited: Option<String>,
    pub turnitin_enabled: Option<bool>,
    pub allowed_extensions: Option<String>,
    pub turnitin_settings: Option<String>,
    pub muted: Option<bool>,
    pub group_category_id: Option<i64>,
    pub freeze_on_copy: Option<bool>,
    pub copied: Option<bool>,
    pub only_visible_to_overrides: Option<bool>,
    pub post_to_sis: Option<bool>,
    pub integration_id: Option<String>,
    pub integration_data: Option<String>,
    pub turnitin_id: Option<i64>,
    pub moderated_grading: bool,
    pub grades_published_at: Option<NaiveDateTime>,
    pub omit_from_final_grade: Option<bool>,
    pub vericite_enabled: Option<bool>,
    pub intra_group_peer_reviews: Option<bool>,
    pub lti_context_id: Option<String>,
    pub anonymous_instructor_annotations: Option<bool>,
    pub duplicate_of_id: Option<i64>,
    pub anonymous_grading: bool,
    pub graders_anonymous_to_graders: bool,
    pub grader_count: i32,
    pub grader_comments_visible_to_graders: bool,
    pub grader_section_id: Option<i64>,
    pub final_grader_id: Option<i64>,
    pub grader_names_visible_to_final_grader: bool,
    pub duplication_started_at: Option<NaiveDateTime>,
    pub importing_started_at: Option<NaiveDateTime>,
    pub allowed_attempts: Option<i32>,
    pub root_account_id: Option<i64>,
    pub sis_source_id: Option<String>,
    pub migrate_from_id: Option<i64>,
    pub settings: Option<String>,
    pub annotatable_attachment_id: Option<i64>,
    pub important_dates: Option<bool>,
    pub hide_in_gradebook: Option<bool>,
    pub ab_guid: Option<Vec<String>>,
    pub parent_assignment_id: Option<i64>,
    pub r#type: Option<String>,
    pub sub_assignment_tag: Option<String>,
    pub has_sub_assignments: Option<bool>,
    pub rubric_self_assessment_enabled: Option<bool>,
    pub suppress_assignment: Option<bool>,
    pub peer_review_submission_required: Option<bool>,
    pub peer_review_across_sections: Option<bool>,
}

const SG_ASSIGNMENT_COLS: &str = "
    id, title, description, due_at, unlock_at, lock_at, points_possible, min_score, max_score,
    mastery_score, grading_type, submission_types, workflow_state, context_id, context_type,
    assignment_group_id, grading_standard_id, created_at, updated_at, submissions_downloads,
    peer_review_count, peer_reviews_due_at, peer_reviews_assigned, peer_reviews,
    automatic_peer_reviews, all_day, all_day_date, could_be_locked, cloned_item_id, position,
    migration_id, grade_group_students_individually, anonymous_peer_reviews, time_zone_edited,
    turnitin_enabled, allowed_extensions, turnitin_settings, muted, group_category_id,
    freeze_on_copy, copied, only_visible_to_overrides, post_to_sis, integration_id,
    integration_data, turnitin_id, COALESCE(moderated_grading, false) AS moderated_grading,
    grades_published_at, omit_from_final_grade, vericite_enabled, intra_group_peer_reviews,
    lti_context_id, anonymous_instructor_annotations, duplicate_of_id,
    COALESCE(anonymous_grading, false) AS anonymous_grading,
    COALESCE(graders_anonymous_to_graders, false) AS graders_anonymous_to_graders,
    COALESCE(grader_count, 0) AS grader_count,
    COALESCE(grader_comments_visible_to_graders, false) AS grader_comments_visible_to_graders,
    grader_section_id, final_grader_id,
    COALESCE(grader_names_visible_to_final_grader, false) AS grader_names_visible_to_final_grader,
    duplication_started_at, importing_started_at, allowed_attempts, root_account_id, sis_source_id,
    migrate_from_id, settings::text AS settings, annotatable_attachment_id, important_dates, hide_in_gradebook,
    ab_guid, parent_assignment_id, type, sub_assignment_tag, has_sub_assignments,
    rubric_self_assessment_enabled, suppress_assignment, peer_review_submission_required,
    peer_review_across_sections
";

pub async fn assignment_in_course(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
    active_only: bool,
) -> Result<Option<SgAssignment>, sqlx::Error> {
    let state_clause = if active_only {
        "AND workflow_state NOT IN ('deleted', 'deleting', 'failed_to_duplicate')"
    } else {
        ""
    };
    let sql = format!(
        "SELECT {SG_ASSIGNMENT_COLS}
         FROM assignments
         WHERE id = $1 AND context_id = $2 AND context_type = 'Course' {state_clause}"
    );
    sqlx::query_as::<_, SgAssignment>(&sql)
        .bind(assignment_id)
        .bind(course_id)
        .fetch_optional(pool)
        .await
}

pub async fn assignment_by_id(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<SgAssignment>, sqlx::Error> {
    let sql = format!("SELECT {SG_ASSIGNMENT_COLS} FROM assignments WHERE id = $1");
    sqlx::query_as::<_, SgAssignment>(&sql)
        .bind(assignment_id)
        .fetch_optional(pool)
        .await
}

pub async fn mark_assignment_grades_published(
    pool: &PgPool,
    assignment_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    sqlx::query("UPDATE assignments SET grades_published_at = $1, updated_at = $1 WHERE id = $2")
        .bind(now)
        .bind(scope.stored(assignment_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

// ============================================================================
// Moderation graders, provisional grades, selections, audit events
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct ModerationGraderRow {
    pub id: i64,
    pub anonymous_id: String,
    pub assignment_id: i64,
    pub user_id: i64,
    pub slot_taken: bool,
    pub user_name: Option<String>,
}

pub async fn moderation_graders_for_assignment(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Vec<ModerationGraderRow>, sqlx::Error> {
    sqlx::query_as::<_, ModerationGraderRow>(
        "SELECT mg.id, mg.anonymous_id, mg.assignment_id, mg.user_id, mg.slot_taken,
                u.name AS user_name
         FROM moderation_graders mg
         LEFT JOIN users u ON u.id = mg.user_id
         WHERE mg.assignment_id = $1
         ORDER BY mg.anonymous_id ASC",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await
}

pub async fn find_moderation_grader(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
) -> Result<Option<ModerationGraderRow>, sqlx::Error> {
    sqlx::query_as::<_, ModerationGraderRow>(
        "SELECT mg.id, mg.anonymous_id, mg.assignment_id, mg.user_id, mg.slot_taken,
                u.name AS user_name
         FROM moderation_graders mg
         LEFT JOIN users u ON u.id = mg.user_id
         WHERE mg.assignment_id = $1 AND mg.user_id = $2
         LIMIT 1",
    )
    .bind(assignment_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn create_moderation_grader(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
    anonymous_id: &str,
    slot_taken: bool,
    now: NaiveDateTime,
) -> Result<ModerationGraderRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    let mut __res = {
    sqlx::query_as::<_, ModerationGraderRow>(
        "INSERT INTO moderation_graders
            (assignment_id, user_id, anonymous_id, slot_taken, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $5)
         RETURNING id, anonymous_id, assignment_id, user_id, slot_taken, NULL::varchar AS user_name",
    )
    .bind(scope.stored(assignment_id)?)
    .bind(scope.stored(user_id)?)
    .bind(anonymous_id)
    .bind(slot_taken)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.assignment_id = scope.returned(__res.assignment_id)?;
    __res.user_id = scope.returned(__res.user_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn update_moderation_grader_slot(
    pool: &PgPool,
    id: i64,
    slot_taken: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE moderation_graders SET slot_taken = $1, updated_at = $2 WHERE id = $3")
        .bind(slot_taken)
        .bind(now)
        .bind(scope.stored(id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

#[derive(Clone, Debug, FromRow)]
pub struct ProvisionalGradeRow {
    pub id: i64,
    pub grade: Option<String>,
    pub score: Option<f64>,
    pub graded_at: Option<NaiveDateTime>,
    pub scorer_id: i64,
    pub submission_id: i64,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub r#final: bool,
    pub source_provisional_grade_id: Option<i64>,
    pub graded_anonymously: Option<bool>,
}

pub async fn provisional_grades_for_submission(
    pool: &PgPool,
    submission_id: i64,
) -> Result<Vec<ProvisionalGradeRow>, sqlx::Error> {
    sqlx::query_as::<_, ProvisionalGradeRow>(
        "SELECT id, grade, score, graded_at, scorer_id, submission_id, created_at, updated_at,
                final, source_provisional_grade_id, graded_anonymously
         FROM moderated_grading_provisional_grades
         WHERE submission_id = $1
         ORDER BY id ASC",
    )
    .bind(submission_id)
    .fetch_all(pool)
    .await
}

pub async fn provisional_grades_for_assignment(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Vec<ProvisionalGradeRow>, sqlx::Error> {
    sqlx::query_as::<_, ProvisionalGradeRow>(
        "SELECT pg.id, pg.grade, pg.score, pg.graded_at, pg.scorer_id, pg.submission_id,
                pg.created_at, pg.updated_at, pg.final, pg.source_provisional_grade_id,
                pg.graded_anonymously
         FROM moderated_grading_provisional_grades pg
         INNER JOIN submissions s ON s.id = pg.submission_id
         WHERE s.assignment_id = $1
         ORDER BY pg.id ASC",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await
}

pub async fn provisional_grades_by_ids_for_assignment(
    pool: &PgPool,
    assignment_id: i64,
    ids: &[i64],
) -> Result<Vec<ProvisionalGradeRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as::<_, ProvisionalGradeRow>(
        "SELECT pg.id, pg.grade, pg.score, pg.graded_at, pg.scorer_id, pg.submission_id,
                pg.created_at, pg.updated_at, pg.final, pg.source_provisional_grade_id,
                pg.graded_anonymously
         FROM moderated_grading_provisional_grades pg
         INNER JOIN submissions s ON s.id = pg.submission_id
         WHERE s.assignment_id = $1 AND pg.id = ANY($2)",
    )
    .bind(assignment_id)
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn find_provisional_grade_in_assignment(
    pool: &PgPool,
    assignment_id: i64,
    pg_id: i64,
) -> Result<Option<ProvisionalGradeRow>, sqlx::Error> {
    sqlx::query_as::<_, ProvisionalGradeRow>(
        "SELECT pg.id, pg.grade, pg.score, pg.graded_at, pg.scorer_id, pg.submission_id,
                pg.created_at, pg.updated_at, pg.final, pg.source_provisional_grade_id,
                pg.graded_anonymously
         FROM moderated_grading_provisional_grades pg
         INNER JOIN submissions s ON s.id = pg.submission_id
         WHERE s.assignment_id = $1 AND pg.id = $2
         LIMIT 1",
    )
    .bind(assignment_id)
    .bind(pg_id)
    .fetch_optional(pool)
    .await
}

pub async fn insert_provisional_grade(
    pool: &PgPool,
    submission_id: i64,
    scorer_id: i64,
    is_final: bool,
    score: Option<f64>,
    grade: Option<&str>,
    graded_at: Option<NaiveDateTime>,
    graded_anonymously: Option<bool>,
    now: NaiveDateTime,
) -> Result<ProvisionalGradeRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, submission_id).await?;
    let mut __res = {
    sqlx::query_as::<_, ProvisionalGradeRow>(
        "INSERT INTO moderated_grading_provisional_grades
            (submission_id, scorer_id, final, score, grade, graded_at, graded_anonymously, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $8)
         RETURNING id, grade, score, graded_at, scorer_id, submission_id, created_at, updated_at,
                   final, source_provisional_grade_id, graded_anonymously",
    )
    .bind(scope.stored(submission_id)?)
    .bind(scope.stored(scorer_id)?)
    .bind(is_final)
    .bind(score)
    .bind(grade)
    .bind(graded_at)
    .bind(graded_anonymously)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.scorer_id = scope.returned(__res.scorer_id)?;
    __res.submission_id = scope.returned(__res.submission_id)?;
    __res.source_provisional_grade_id = scope.returned_opt(__res.source_provisional_grade_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn update_provisional_grade_score(
    pool: &PgPool,
    pg_id: i64,
    score: Option<f64>,
    grade: Option<&str>,
    graded_at: Option<NaiveDateTime>,
    now: NaiveDateTime,
) -> Result<ProvisionalGradeRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, pg_id).await?;
    let mut __res = {
    sqlx::query_as::<_, ProvisionalGradeRow>(
        "UPDATE moderated_grading_provisional_grades
         SET score = $1, grade = $2, graded_at = $3, updated_at = $4
         WHERE id = $5
         RETURNING id, grade, score, graded_at, scorer_id, submission_id, created_at, updated_at,
                   final, source_provisional_grade_id, graded_anonymously",
    )
    .bind(score)
    .bind(grade)
    .bind(graded_at)
    .bind(now)
    .bind(scope.stored(pg_id)?)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.scorer_id = scope.returned(__res.scorer_id)?;
    __res.submission_id = scope.returned(__res.submission_id)?;
    __res.source_provisional_grade_id = scope.returned_opt(__res.source_provisional_grade_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn delete_non_permanent_moderation_ignores(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    sqlx::query(
        "DELETE FROM ignores
         WHERE asset_type = 'Assignment' AND asset_id = $1
           AND purpose = 'moderation' AND (permanent = false OR permanent IS NULL)",
    )
    .bind(scope.stored(assignment_id)?)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

#[derive(Clone, Debug, FromRow)]
pub struct ModerationSelectionRow {
    pub id: i64,
    pub assignment_id: i64,
    pub student_id: i64,
    pub selected_provisional_grade_id: Option<i64>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

pub async fn selections_for_assignment(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Vec<ModerationSelectionRow>, sqlx::Error> {
    sqlx::query_as::<_, ModerationSelectionRow>(
        "SELECT id, assignment_id, student_id, selected_provisional_grade_id, created_at, updated_at
         FROM moderated_grading_selections
         WHERE assignment_id = $1
         ORDER BY id ASC",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await
}

pub async fn selection_for_student(
    pool: &PgPool,
    assignment_id: i64,
    student_id: i64,
) -> Result<Option<ModerationSelectionRow>, sqlx::Error> {
    sqlx::query_as::<_, ModerationSelectionRow>(
        "SELECT id, assignment_id, student_id, selected_provisional_grade_id, created_at, updated_at
         FROM moderated_grading_selections
         WHERE assignment_id = $1 AND student_id = $2
         LIMIT 1",
    )
    .bind(assignment_id)
    .bind(student_id)
    .fetch_optional(pool)
    .await
}

pub async fn selections_for_students(
    pool: &PgPool,
    assignment_id: i64,
    student_ids: &[i64],
) -> Result<Vec<ModerationSelectionRow>, sqlx::Error> {
    if student_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as::<_, ModerationSelectionRow>(
        "SELECT id, assignment_id, student_id, selected_provisional_grade_id, created_at, updated_at
         FROM moderated_grading_selections
         WHERE assignment_id = $1 AND student_id = ANY($2)",
    )
    .bind(assignment_id)
    .bind(student_ids)
    .fetch_all(pool)
    .await
}

pub async fn create_selection(
    pool: &PgPool,
    assignment_id: i64,
    student_id: i64,
    now: NaiveDateTime,
) -> Result<ModerationSelectionRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    let mut __res = {
    sqlx::query_as::<_, ModerationSelectionRow>(
        "INSERT INTO moderated_grading_selections
            (assignment_id, student_id, created_at, updated_at)
         VALUES ($1, $2, $3, $3)
         RETURNING id, assignment_id, student_id, selected_provisional_grade_id, created_at, updated_at",
    )
    .bind(scope.stored(assignment_id)?)
    .bind(scope.stored(student_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.assignment_id = scope.returned(__res.assignment_id)?;
    __res.student_id = scope.returned(__res.student_id)?;
    __res.selected_provisional_grade_id = scope.returned_opt(__res.selected_provisional_grade_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn update_selection_grade<'e, E>(
    exec: E,
    selection_id: i64,
    selected_provisional_grade_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error>
where
    E: sqlx::Executor<'e, Database = sqlx::Postgres>,
{
    sqlx::query(
        "UPDATE moderated_grading_selections
         SET selected_provisional_grade_id = $1, updated_at = $2
         WHERE id = $3",
    )
    .bind(selected_provisional_grade_id)
    .bind(now)
    .bind(selection_id)
    .execute(exec)
    .await?;
    Ok(())
}

/// GraphQL can select a provisional grade without first adding the student
/// to the moderation set. Reselecting the same grade leaves the selection
/// timestamp alone and still records a new event.
pub async fn select_provisional_grade(
    pool: &PgPool,
    assignment_id: i64,
    student_id: i64,
    submission_id: i64,
    grade_id: i64,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let selection = selection_for_student(pool, assignment_id, student_id).await?;
    let parent = assignment_id;
    let mut scope = crate::shards::WriteScope::for_parent(pool, parent).await?;
    let assignment_id = scope.stored(assignment_id)?;
    let student_id = scope.stored(student_id)?;
    let submission_id = scope.stored(submission_id)?;
    let grade_id = scope.stored(grade_id)?;
    let user_id = scope.stored(user_id)?;
    if let Some(selection) = selection {
        let selected = scope.stored_opt(selection.selected_provisional_grade_id)?;
        if selected != Some(grade_id) {
            let selection_id = scope.stored(selection.id)?;
            update_selection_grade(&mut *scope.tx, selection_id, grade_id, now).await?;
        }
    } else {
        sqlx::query(
            "INSERT INTO moderated_grading_selections
                (assignment_id, student_id, selected_provisional_grade_id, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $4)
             ON CONFLICT (assignment_id, student_id) DO UPDATE
             SET selected_provisional_grade_id = $3, updated_at = $4
             WHERE moderated_grading_selections.selected_provisional_grade_id IS DISTINCT FROM $3",
        )
        .bind(assignment_id)
        .bind(student_id)
        .bind(grade_id)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    }
    scope.tx.commit().await?;

    let mut scope = crate::shards::WriteScope::for_parent(pool, parent).await?;
    let payload = format!(r#"{{"id":{grade_id},"student_id":{student_id}}}"#);
    create_moderation_event(
        &mut *scope.tx,
        assignment_id,
        Some(submission_id),
        user_id,
        "provisional_grade_selected",
        &payload,
        now,
    )
    .await?;
    scope.tx.commit().await
}

pub async fn create_moderation_event<'e, E>(
    exec: E,
    assignment_id: i64,
    submission_id: Option<i64>,
    user_id: i64,
    event_type: &str,
    payload_json: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error>
where
    E: sqlx::Executor<'e, Database = sqlx::Postgres>,
{
    sqlx::query(
        "INSERT INTO anonymous_or_moderation_events
            (assignment_id, submission_id, user_id, event_type, payload, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5::jsonb, $6, $6)",
    )
    .bind(assignment_id)
    .bind(submission_id)
    .bind(user_id)
    .bind(event_type)
    .bind(payload_json)
    .bind(now)
    .execute(exec)
    .await?;
    Ok(())
}

// ============================================================================
// Submissions & submission comments
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct SgSubmission {
    pub id: i64,
    pub assignment_id: i64,
    pub user_id: i64,
    pub course_id: Option<i64>,
    pub body: Option<String>,
    pub url: Option<String>,
    pub attachment_id: Option<i64>,
    pub attachment_ids: Option<String>,
    pub grade: Option<String>,
    pub score: Option<f64>,
    pub submitted_at: Option<NaiveDateTime>,
    pub submission_type: Option<String>,
    pub workflow_state: String,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub group_id: Option<i64>,
    pub processed: Option<bool>,
    pub grade_matches_current_submission: Option<bool>,
    pub published_score: Option<f64>,
    pub published_grade: Option<String>,
    pub graded_at: Option<NaiveDateTime>,
    pub student_entered_score: Option<f64>,
    pub grader_id: Option<i64>,
    pub media_comment_id: Option<String>,
    pub media_comment_type: Option<String>,
    pub quiz_submission_id: Option<i64>,
    pub submission_comments_count: Option<i32>,
    pub attempt: Option<i32>,
    pub media_object_id: Option<i64>,
    pub turnitin_data: Option<String>,
    pub cached_due_date: Option<NaiveDateTime>,
    pub excused: Option<bool>,
    pub graded_anonymously: Option<bool>,
    pub late_policy_status: Option<String>,
    pub points_deducted: Option<f64>,
    pub grading_period_id: Option<i64>,
    pub seconds_late_override: Option<i64>,
    pub anonymous_id: Option<String>,
    pub posted_at: Option<NaiveDateTime>,
    pub posted_comments_at: Option<NaiveDateTime>,
    pub cached_quiz_lti: Option<bool>,
    pub cached_tardiness: Option<String>,
    pub redo_request: Option<bool>,
    pub resource_link_lookup_uuid: Option<String>,
    pub proxy_submitter_id: Option<i64>,
    pub custom_grade_status_id: Option<i64>,
    pub sticker: Option<String>,
    pub body_word_count: Option<i32>,
    pub extra_attempts: Option<i32>,
    pub lti_user_id: Option<String>,
    pub last_comment_at: Option<NaiveDateTime>,
    pub root_account_id: Option<i64>,
    pub lti_id: Option<String>,
    pub real_submitter_id: Option<i64>,
}

const SG_SUBMISSION_COLS: &str = "
    id, assignment_id, user_id, course_id, body, url, attachment_id, attachment_ids,
    grade, score, submitted_at, submission_type, workflow_state, created_at, updated_at,
    group_id, processed, grade_matches_current_submission, published_score, published_grade,
    graded_at, student_entered_score, grader_id, media_comment_id, media_comment_type,
    quiz_submission_id, submission_comments_count, attempt, media_object_id, turnitin_data,
    cached_due_date, excused, graded_anonymously, late_policy_status,
    points_deducted::float8 AS points_deducted, grading_period_id, seconds_late_override,
    anonymous_id, posted_at, posted_comments_at, cached_quiz_lti, cached_tardiness,
    redo_request, resource_link_lookup_uuid::text AS resource_link_lookup_uuid,
    proxy_submitter_id, custom_grade_status_id, sticker, body_word_count, extra_attempts,
    lti_user_id, last_comment_at, root_account_id, lti_id::text AS lti_id, real_submitter_id
";

pub async fn find_submission_by_user(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
) -> Result<Option<SgSubmission>, sqlx::Error> {
    let sql = format!(
        "SELECT {SG_SUBMISSION_COLS}
         FROM submissions
         WHERE assignment_id = $1 AND user_id = $2
           AND workflow_state <> 'deleted'
         LIMIT 1"
    );
    sqlx::query_as::<_, SgSubmission>(&sql)
        .bind(assignment_id)
        .bind(user_id)
        .fetch_optional(pool)
        .await
}

pub async fn find_submission_by_anonymous_id(
    pool: &PgPool,
    assignment_id: i64,
    anonymous_id: &str,
) -> Result<Option<SgSubmission>, sqlx::Error> {
    let sql = format!(
        "SELECT {SG_SUBMISSION_COLS}
         FROM submissions
         WHERE assignment_id = $1 AND anonymous_id = $2
           AND workflow_state <> 'deleted'
         LIMIT 1"
    );
    sqlx::query_as::<_, SgSubmission>(&sql)
        .bind(assignment_id)
        .bind(anonymous_id)
        .fetch_optional(pool)
        .await
}

pub async fn find_submission_by_id(
    pool: &PgPool,
    submission_id: i64,
) -> Result<Option<SgSubmission>, sqlx::Error> {
    let sql = format!("SELECT {SG_SUBMISSION_COLS} FROM submissions WHERE id = $1");
    sqlx::query_as::<_, SgSubmission>(&sql)
        .bind(submission_id)
        .fetch_optional(pool)
        .await
}

pub async fn submissions_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<SgSubmission>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = format!(
        "SELECT {SG_SUBMISSION_COLS} FROM submissions WHERE id = ANY($1)"
    );
    sqlx::query_as::<_, SgSubmission>(&sql)
        .bind(ids)
        .fetch_all(pool)
        .await
}

pub async fn submissions_for_assignment(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Vec<SgSubmission>, sqlx::Error> {
    let sql = format!(
        "SELECT {SG_SUBMISSION_COLS}
         FROM submissions
         WHERE assignment_id = $1 AND workflow_state <> 'deleted'"
    );
    sqlx::query_as::<_, SgSubmission>(&sql)
        .bind(assignment_id)
        .fetch_all(pool)
        .await
}

pub async fn submissions_for_assignment_and_users(
    pool: &PgPool,
    assignment_id: i64,
    user_ids: &[i64],
) -> Result<Vec<SgSubmission>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = format!(
        "SELECT {SG_SUBMISSION_COLS}
         FROM submissions
         WHERE assignment_id = $1 AND user_id = ANY($2) AND workflow_state <> 'deleted'"
    );
    sqlx::query_as::<_, SgSubmission>(&sql)
        .bind(assignment_id)
        .bind(user_ids)
        .fetch_all(pool)
        .await
}

/// [`touch_submissions`] on the submissions' shard.
pub async fn touch_submissions_on_shard(pool: &PgPool, submission_ids: &[i64], now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut tx = crate::shards::begin_translated_any(pool, submission_ids).await?;
    touch_submissions(&mut *tx, submission_ids, now).await?;
    tx.commit().await
}

pub async fn touch_submissions<'e, E>(
    exec: E,
    submission_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error>
where
    E: sqlx::Executor<'e, Database = sqlx::Postgres>,
{
    if submission_ids.is_empty() {
        return Ok(());
    }
    sqlx::query("UPDATE submissions SET updated_at = $1 WHERE id = ANY($2)")
        .bind(now)
        .bind(submission_ids)
        .execute(exec)
        .await?;
    Ok(())
}

/// `AbstractAssignment#anonymous_student_identities`:
/// `all_submissions.active.order('anonymous_id COLLATE "C" ASC, md5(id::text) ASC')`
#[derive(Clone, Debug, FromRow)]
pub struct AnonStudentIdentityRow {
    pub id: i64,
    pub user_id: i64,
    pub anonymous_id: Option<String>,
}

pub async fn anonymous_student_identity_rows(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Vec<AnonStudentIdentityRow>, sqlx::Error> {
    sqlx::query_as::<_, AnonStudentIdentityRow>(
        r#"SELECT id, user_id, anonymous_id
           FROM submissions
           WHERE assignment_id = $1 AND workflow_state <> 'deleted'
           ORDER BY anonymous_id COLLATE "C" ASC, md5(id::text) ASC"#,
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await
}

/// `Assignment.preload_unposted_anonymous_submissions` for a single assignment:
/// true if any active non-deleted submission for a student with an active/inactive/completed
/// (non-deleted/rejected/fake) enrollment is unposted (`posted_at IS NULL`).
pub async fn unposted_anonymous_submissions_exists(
    pool: &PgPool,
    assignment_id: i64,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    // Matches Assignment.preload_unposted_anonymous_submissions:
    // Submission.active.where(assignment_id:).where(posted_at: nil)
    //   .joins("INNER JOIN enrollments ON enrollments.user_id = submissions.user_id AND enrollments.course_id = ...")
    //   .where(enrollments: { type: 'StudentEnrollment', workflow_state: ['active', 'invited', 'creation_pending'] })
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(
            SELECT 1
            FROM submissions s
            INNER JOIN enrollments e
                ON e.user_id = s.user_id
               AND e.course_id = $2
               AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
               AND e.workflow_state IN ('active', 'invited', 'creation_pending')
            WHERE s.assignment_id = $1
              AND s.workflow_state <> 'deleted'
              AND s.posted_at IS NULL
        )",
    )
    .bind(assignment_id)
    .bind(course_id)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SgCommentRow {
    pub id: i64,
    pub submission_id: Option<i64>,
    pub author_id: Option<i64>,
    pub author_name: Option<String>,
    pub comment: Option<String>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub edited_at: Option<NaiveDateTime>,
    pub attachment_ids: Option<String>,
    pub cached_attachments: Option<String>,
    pub group_comment_id: Option<String>,
    pub assessment_request_id: Option<i64>,
    pub media_comment_id: Option<String>,
    pub media_comment_type: Option<String>,
    pub anonymous: Option<bool>,
    pub hidden: bool,
    pub provisional_grade_id: Option<i64>,
    pub draft: bool,
    pub attempt: Option<i32>,
    pub root_account_id: Option<i64>,
}

pub async fn all_comments_for_submissions(
    pool: &PgPool,
    submission_ids: &[i64],
) -> Result<Vec<SgCommentRow>, sqlx::Error> {
    if submission_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as::<_, SgCommentRow>(
        "SELECT id, submission_id, author_id, author_name, comment, created_at, updated_at,
                edited_at, attachment_ids, cached_attachments, group_comment_id,
                assessment_request_id, media_comment_id, media_comment_type, anonymous,
                COALESCE(hidden, false) AS hidden, provisional_grade_id,
                COALESCE(draft, false) AS draft, attempt, root_account_id
         FROM submission_comments
         WHERE submission_id = ANY($1)
           AND (workflow_state IS NULL OR workflow_state <> 'deleted')
         ORDER BY created_at ASC, id ASC",
    )
    .bind(submission_ids)
    .fetch_all(pool)
    .await
}

pub async fn group_comments_for_submissions(
    pool: &PgPool,
    submission_ids: &[i64],
) -> Result<Vec<SgCommentRow>, sqlx::Error> {
    if submission_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as::<_, SgCommentRow>(
        "SELECT id, submission_id, author_id, author_name, comment, created_at, updated_at,
                edited_at, attachment_ids, cached_attachments, group_comment_id,
                assessment_request_id, media_comment_id, media_comment_type, anonymous,
                COALESCE(hidden, false) AS hidden, provisional_grade_id,
                COALESCE(draft, false) AS draft, attempt, root_account_id
         FROM submission_comments
         WHERE submission_id = ANY($1)
           AND (workflow_state IS NULL OR workflow_state <> 'deleted')
           AND group_comment_id IS NOT NULL
         ORDER BY created_at ASC, id ASC",
    )
    .bind(submission_ids)
    .fetch_all(pool)
    .await
}

// ============================================================================
// Students, enrollments, sections, groups, instructors
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct SgUserRow {
    pub id: i64,
    pub name: Option<String>,
    pub short_name: Option<String>,
    pub sortable_name: Option<String>,
    pub uuid: Option<String>,
    pub preferences: Option<String>,
    pub avatar_image_url: Option<String>,
    pub avatar_image_source: Option<String>,
    pub avatar_state: Option<String>,
}

pub async fn users_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<SgUserRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as::<_, SgUserRow>(
        "SELECT id, name, short_name, sortable_name, uuid, preferences,
                avatar_image_url, avatar_image_source, avatar_state
         FROM users
         WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn active_course_instructor_user_ids(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    // Course#instructors.where.not(enrollments: { workflow_state: %w[inactive completed deleted invited] })
    sqlx::query_scalar::<_, i64>(
        "SELECT DISTINCT e.user_id
         FROM enrollments e
         WHERE e.course_id = $1
           AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')
           AND e.workflow_state NOT IN ('inactive', 'completed', 'deleted', 'invited')",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Active/invited/inactive (or completed) student enrollments for a course.
#[derive(Clone, Debug, FromRow)]
pub struct SgEnrollmentRow {
    pub id: i64,
    pub user_id: i64,
    pub course_id: i64,
    pub course_section_id: i64,
    pub r#type: String,
    pub workflow_state: String,
    pub limit_privileges_to_course_section: Option<bool>,
}

pub async fn course_student_enrollments(
    pool: &PgPool,
    course_id: i64,
    states: &[&str],
) -> Result<Vec<SgEnrollmentRow>, sqlx::Error> {
    let states_vec: Vec<String> = states.iter().map(|s| (*s).to_string()).collect();
    sqlx::query_as::<_, SgEnrollmentRow>(
        "SELECT id, user_id, course_id, course_section_id, type, workflow_state,
                limit_privileges_to_course_section
         FROM enrollments
         WHERE course_id = $1
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND workflow_state = ANY($2)
         ORDER BY id ASC",
    )
    .bind(course_id)
    .bind(&states_vec)
    .fetch_all(pool)
    .await
}

pub async fn user_course_enrollments(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<SgEnrollmentRow>, sqlx::Error> {
    sqlx::query_as::<_, SgEnrollmentRow>(
        "SELECT id, user_id, course_id, course_section_id, type, workflow_state,
                limit_privileges_to_course_section
         FROM enrollments
         WHERE course_id = $1 AND user_id = $2 AND workflow_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SgSectionRow {
    pub id: i64,
    pub name: Option<String>,
    pub course_id: i64,
}

pub async fn active_course_sections(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<SgSectionRow>, sqlx::Error> {
    sqlx::query_as::<_, SgSectionRow>(
        "SELECT id, name, course_id
         FROM course_sections
         WHERE course_id = $1 AND workflow_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn valid_active_section_ids(
    pool: &PgPool,
    course_id: i64,
    section_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if section_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar::<_, i64>(
        "SELECT id
         FROM course_sections
         WHERE course_id = $1 AND workflow_state <> 'deleted' AND id = ANY($2)
         ORDER BY id ASC",
    )
    .bind(course_id)
    .bind(section_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SgGroupRow {
    pub id: i64,
    pub name: Option<String>,
    pub group_category_id: Option<i64>,
    pub context_id: i64,
    pub context_type: String,
    pub workflow_state: String,
}

pub async fn active_groups_in_category(
    pool: &PgPool,
    group_category_id: i64,
) -> Result<Vec<SgGroupRow>, sqlx::Error> {
    sqlx::query_as::<_, SgGroupRow>(
        "SELECT id, name, group_category_id, context_id, context_type, workflow_state
         FROM groups
         WHERE group_category_id = $1 AND workflow_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(group_category_id)
    .fetch_all(pool)
    .await
}

pub async fn group_members_for_groups(
    pool: &PgPool,
    group_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if group_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as::<_, (i64, i64)>(
        "SELECT group_id, user_id
         FROM group_memberships
         WHERE group_id = ANY($1) AND workflow_state = 'accepted'
         ORDER BY id ASC",
    )
    .bind(group_ids)
    .fetch_all(pool)
    .await
}

pub async fn active_group_exists(pool: &PgPool, group_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM groups WHERE id = $1 AND workflow_state <> 'deleted')",
    )
    .bind(group_id)
    .fetch_one(pool)
    .await
}

pub async fn group_member_user_ids(pool: &PgPool, group_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar::<_, i64>(
        "SELECT user_id FROM group_memberships
         WHERE group_id = $1 AND workflow_state = 'accepted'",
    )
    .bind(group_id)
    .fetch_all(pool)
    .await
}

// ============================================================================
// User preferences with sub_key (`gradebook_settings`)
// ============================================================================

pub async fn get_user_pref_sub_key(
    pool: &PgPool,
    user_id: i64,
    key: &str,
    sub_key_json: &str,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar::<_, Option<String>>(
        "SELECT value
         FROM user_preference_values
         WHERE user_id = $1 AND key = $2 AND sub_key = $3
         LIMIT 1",
    )
    .bind(user_id)
    .bind(key)
    .bind(sub_key_json)
    .fetch_optional(pool)
    .await
    .map(|opt| opt.flatten())
}

pub async fn upsert_user_pref_sub_key(
    pool: &PgPool,
    user_id: i64,
    key: &str,
    sub_key_json: &str,
    value: &str,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    sqlx::query(
        "INSERT INTO user_preference_values (user_id, key, sub_key, value)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (user_id, key, sub_key) DO UPDATE SET value = EXCLUDED.value",
    )
    .bind(scope.stored(user_id)?)
    .bind(key)
    .bind(sub_key_json)
    .bind(value)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn update_user_preferences_yaml(
    pool: &PgPool,
    user_id: i64,
    preferences_yaml: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    sqlx::query("UPDATE users SET preferences = $1, updated_at = $2 WHERE id = $3")
        .bind(preferences_yaml)
        .bind(now)
        .bind(scope.stored(user_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

// ============================================================================
// Rubrics, rubric associations, rubric assessments, assessment requests
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct SgRubricAssociation {
    pub id: i64,
    pub rubric_id: i64,
    pub association_id: i64,
    pub association_type: String,
    pub use_for_grading: Option<bool>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub title: Option<String>,
    pub summary_data: Option<String>,
    pub purpose: Option<String>,
    pub url: Option<String>,
    pub context_id: i64,
    pub context_type: String,
    pub hide_score_total: Option<bool>,
    pub bookmarked: Option<bool>,
    pub context_code: Option<String>,
    pub hide_points: Option<bool>,
    pub hide_outcome_results: Option<bool>,
    pub root_account_id: Option<i64>,
    pub workflow_state: String,
}

pub async fn active_rubric_association_for_assignment(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<SgRubricAssociation>, sqlx::Error> {
    sqlx::query_as::<_, SgRubricAssociation>(
        "SELECT id, rubric_id, association_id, association_type, use_for_grading, created_at,
                updated_at, title, summary_data, purpose, url, context_id, context_type,
                hide_score_total, bookmarked, context_code, hide_points, hide_outcome_results,
                root_account_id, workflow_state
         FROM rubric_associations
         WHERE association_id = $1 AND association_type = 'Assignment'
           AND purpose = 'grading' AND workflow_state <> 'deleted'
         ORDER BY id DESC
         LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_rubric_association_in_course(
    pool: &PgPool,
    course_id: i64,
    association_id: i64,
) -> Result<Option<SgRubricAssociation>, sqlx::Error> {
    sqlx::query_as::<_, SgRubricAssociation>(
        "SELECT id, rubric_id, association_id, association_type, use_for_grading, created_at,
                updated_at, title, summary_data, purpose, url, context_id, context_type,
                hide_score_total, bookmarked, context_code, hide_points, hide_outcome_results,
                root_account_id, workflow_state
         FROM rubric_associations
         WHERE id = $1 AND context_id = $2 AND context_type = 'Course'
         LIMIT 1",
    )
    .bind(association_id)
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SgRubric {
    pub id: i64,
    pub user_id: Option<i64>,
    pub rubric_id: Option<i64>,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub data: Option<String>,
    pub points_possible: Option<f64>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub reusable: Option<bool>,
    pub public: Option<bool>,
    pub read_only: Option<bool>,
    pub association_count: Option<i32>,
    pub free_form_criterion_comments: Option<bool>,
    pub context_code: Option<String>,
    pub hide_score_total: Option<bool>,
    pub workflow_state: String,
    pub root_account_id: Option<i64>,
    pub hide_points: Option<bool>,
    pub rating_order: Option<String>,
    pub button_display: Option<String>,
}

pub async fn find_rubric(pool: &PgPool, rubric_id: i64) -> Result<Option<SgRubric>, sqlx::Error> {
    sqlx::query_as::<_, SgRubric>(
        "SELECT id, user_id, rubric_id, context_id, context_type, data, points_possible, title,
                description, created_at, updated_at, reusable, public, read_only,
                association_count, free_form_criterion_comments, context_code, hide_score_total,
                workflow_state, root_account_id, hide_points, rating_order, button_display
         FROM rubrics
         WHERE id = $1",
    )
    .bind(rubric_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SgRubricAssessment {
    pub id: i64,
    pub user_id: Option<i64>,
    pub rubric_id: i64,
    pub rubric_association_id: Option<i64>,
    pub score: Option<f64>,
    pub data: Option<String>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub artifact_id: i64,
    pub artifact_type: String,
    pub assessment_type: String,
    pub assessor_id: i64,
    pub artifact_attempt: Option<i32>,
    pub hide_points: Option<bool>,
    pub root_account_id: Option<i64>,
}

pub async fn rubric_assessments_for_association(
    pool: &PgPool,
    rubric_association_id: i64,
    artifact_type: &str,
    assessor_id: Option<i64>,
) -> Result<Vec<SgRubricAssessment>, sqlx::Error> {
    if let Some(aid) = assessor_id {
        sqlx::query_as::<_, SgRubricAssessment>(
            "SELECT id, user_id, rubric_id, rubric_association_id, score, data, created_at,
                    updated_at, artifact_id, artifact_type, assessment_type, assessor_id,
                    artifact_attempt, hide_points, root_account_id
             FROM rubric_assessments
             WHERE rubric_association_id = $1 AND artifact_type = $2 AND assessor_id = $3
             ORDER BY id ASC",
        )
        .bind(rubric_association_id)
        .bind(artifact_type)
        .bind(aid)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as::<_, SgRubricAssessment>(
            "SELECT id, user_id, rubric_id, rubric_association_id, score, data, created_at,
                    updated_at, artifact_id, artifact_type, assessment_type, assessor_id,
                    artifact_attempt, hide_points, root_account_id
             FROM rubric_assessments
             WHERE rubric_association_id = $1 AND artifact_type = $2
             ORDER BY id ASC",
        )
        .bind(rubric_association_id)
        .bind(artifact_type)
        .fetch_all(pool)
        .await
    }
}

pub async fn rubric_assessments_for_provisional_grade(
    pool: &PgPool,
    pg_id: i64,
) -> Result<Vec<SgRubricAssessment>, sqlx::Error> {
    sqlx::query_as::<_, SgRubricAssessment>(
        "SELECT id, user_id, rubric_id, rubric_association_id, score, data, created_at,
                updated_at, artifact_id, artifact_type, assessment_type, assessor_id,
                artifact_attempt, hide_points, root_account_id
         FROM rubric_assessments
         WHERE artifact_type = 'ModeratedGrading::ProvisionalGrade' AND artifact_id = $1
         ORDER BY id ASC",
    )
    .bind(pg_id)
    .fetch_all(pool)
    .await
}

pub async fn rubric_assessment_count_for_association(
    pool: &PgPool,
    rubric_association_id: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM rubric_assessments WHERE rubric_association_id = $1",
    )
    .bind(rubric_association_id)
    .fetch_one(pool)
    .await
}

pub async fn find_rubric_assessment_by_key(
    pool: &PgPool,
    rubric_association_id: i64,
    artifact_id: i64,
    artifact_type: &str,
    assessment_type: &str,
    assessor_id: Option<i64>,
) -> Result<Option<SgRubricAssessment>, sqlx::Error> {
    if let Some(aid) = assessor_id {
        sqlx::query_as::<_, SgRubricAssessment>(
            "SELECT id, user_id, rubric_id, rubric_association_id, score, data, created_at,
                    updated_at, artifact_id, artifact_type, assessment_type, assessor_id,
                    artifact_attempt, hide_points, root_account_id
             FROM rubric_assessments
             WHERE rubric_association_id = $1 AND artifact_id = $2 AND artifact_type = $3
               AND assessment_type = $4 AND assessor_id = $5
             ORDER BY id ASC
             LIMIT 1",
        )
        .bind(rubric_association_id)
        .bind(artifact_id)
        .bind(artifact_type)
        .bind(assessment_type)
        .bind(aid)
        .fetch_optional(pool)
        .await
    } else {
        sqlx::query_as::<_, SgRubricAssessment>(
            "SELECT id, user_id, rubric_id, rubric_association_id, score, data, created_at,
                    updated_at, artifact_id, artifact_type, assessment_type, assessor_id,
                    artifact_attempt, hide_points, root_account_id
             FROM rubric_assessments
             WHERE rubric_association_id = $1 AND artifact_id = $2 AND artifact_type = $3
               AND assessment_type = $4
             ORDER BY id ASC
             LIMIT 1",
        )
        .bind(rubric_association_id)
        .bind(artifact_id)
        .bind(artifact_type)
        .bind(assessment_type)
        .fetch_optional(pool)
        .await
    }
}

fn returned_sg_rubric_assessment(
    scope: &crate::shards::WriteScope,
    mut r: SgRubricAssessment,
) -> Result<SgRubricAssessment, sqlx::Error> {
    r.id = scope.returned(r.id)?;
    r.user_id = scope.returned_opt(r.user_id)?;
    r.rubric_id = scope.returned(r.rubric_id)?;
    r.rubric_association_id = scope.returned_opt(r.rubric_association_id)?;
    r.artifact_id = scope.returned(r.artifact_id)?;
    r.assessor_id = scope.returned(r.assessor_id)?;
    r.root_account_id = scope.returned_opt(r.root_account_id)?;
    Ok(r)
}

pub async fn insert_rubric_assessment(
    pool: &PgPool,
    user_id: i64,
    rubric_id: i64,
    rubric_association_id: i64,
    score: Option<f64>,
    data_yaml: Option<&str>,
    artifact_id: i64,
    artifact_type: &str,
    assessment_type: &str,
    assessor_id: i64,
    artifact_attempt: Option<i32>,
    hide_points: bool,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<SgRubricAssessment, sqlx::Error> {
    let row = { let mut scope = crate::shards::WriteScope::for_parent(pool, rubric_association_id).await?; let __raw = sqlx::query_as::<_, SgRubricAssessment>(
        "INSERT INTO rubric_assessments
            (user_id, rubric_id, rubric_association_id, score, data, artifact_id, artifact_type,
             assessment_type, assessor_id, artifact_attempt, hide_points, root_account_id,
             created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $13)
         RETURNING id, user_id, rubric_id, rubric_association_id, score, data, created_at,
                   updated_at, artifact_id, artifact_type, assessment_type, assessor_id,
                   artifact_attempt, hide_points, root_account_id",
    )
    .bind(scope.stored(user_id)?)
    .bind(scope.stored(rubric_id)?)
    .bind(scope.stored(rubric_association_id)?)
    .bind(score)
    .bind(data_yaml)
    .bind(scope.stored(artifact_id)?)
    .bind(artifact_type)
    .bind(assessment_type)
    .bind(scope.stored(assessor_id)?)
    .bind(artifact_attempt)
    .bind(hide_points)
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?; let __r = returned_sg_rubric_assessment(&scope, __raw)?; scope.tx.commit().await?; __r };
    version_rubric_assessment(pool, row.id, None, now).await?;
    Ok(row)
}

/// `RubricAssociation#assess`'s save of a found assessment. `ratings_replaced`:
/// it assigned `score` and `data` (the criteria params had ratings).
#[allow(clippy::too_many_arguments)]
pub async fn update_rubric_assessment(
    pool: &PgPool,
    id: i64,
    ratings_replaced: bool,
    assessor_id: i64,
    score: Option<f64>,
    data_yaml: Option<&str>,
    artifact_attempt: Option<i32>,
    hide_points: bool,
    now: NaiveDateTime,
) -> Result<SgRubricAssessment, sqlx::Error> {
    let before = rubric_assessment_attrs(pool, id).await?;
    let row = { let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?; let __raw = sqlx::query_as::<_, SgRubricAssessment>(
        "UPDATE rubric_assessments
         SET assessor_id = $1, score = $2, data = $3, artifact_attempt = $4,
             hide_points = $5, updated_at = $6
         WHERE id = $7
         RETURNING id, user_id, rubric_id, rubric_association_id, score, data, created_at,
                   updated_at, artifact_id, artifact_type, assessment_type, assessor_id,
                   artifact_attempt, hide_points, root_account_id",
    )
    .bind(scope.stored(assessor_id)?)
    .bind(score)
    .bind(data_yaml)
    .bind(artifact_attempt)
    .bind(hide_points)
    .bind(now)
    .bind(scope.stored(id)?)
    .fetch_one(&mut *scope.tx)
    .await?; let __r = returned_sg_rubric_assessment(&scope, __raw)?; scope.tx.commit().await?; __r };
    // `check_if_changes_are_worth_versioning` runs before `htmlify_rating_comments`,
    // so assigned ratings with comments differ from the stored ones (which
    // carry `comments_html`).
    let force = ratings_replaced && data_yaml.is_some_and(ratings_have_comments);
    let lead: &[&str] = if ratings_replaced {
        &["rubric_association_id", "assessor_id", "score", "data", "hide_points"]
    } else {
        &["rubric_association_id", "assessor_id", "hide_points"]
    };
    version_rubric_assessment(pool, id, Some((&before, lead, force)), now).await?;
    Ok(row)
}

fn ratings_have_comments(data_yaml: &str) -> bool {
    use canvas_core::yaml::Value as Y;
    let Ok(Y::Array(ratings)) = canvas_core::yaml::decode(data_yaml) else {
        return false;
    };
    ratings.iter().any(|r| match r {
        Y::Hash(h) => h.iter().any(|(k, v)| {
            matches!(k, Y::Symbol(k) if k == "comments") && matches!(v, Y::Str(c) if !c.trim().is_empty())
        }),
        _ => false,
    })
}

fn version_error(e: crate::assignment_versions::VersionError) -> sqlx::Error {
    match e {
        crate::assignment_versions::VersionError::Db(e) => e,
        crate::assignment_versions::VersionError::Unsupported(r) => sqlx::Error::Protocol(r.into()),
    }
}

async fn rubric_assessment_attrs(pool: &PgPool, id: i64) -> Result<crate::assignment_versions::RowAttrs, sqlx::Error> {
    crate::assignment_versions::load_table_attrs(pool, "rubric_assessments", id).await.map_err(version_error)
}

/// `simply_versioned` on `RubricAssessment`: a version on create, and on an
/// update that changed more than `updated_at`.
async fn version_rubric_assessment(
    pool: &PgPool,
    id: i64,
    before: Option<(&crate::assignment_versions::RowAttrs, &[&str], bool)>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    use crate::assignment_versions as av;
    let mut after = rubric_assessment_attrs(pool, id).await?;
    after.set("updated_at", av::yaml_time(now));
    let yaml = match before {
        None => {
            after.set("created_at", av::yaml_time(now));
            after.new_record_version_yaml()
        }
        Some((b, _, false)) if b.same_except_updated_at(&after) => return Ok(()),
        Some((_, lead, _)) => after.version_yaml(lead),
    };
    let mut tx = crate::shards::begin_translated(pool, id).await?;
    // `simply_versioned` with no `keep`
    av::insert_typed_version(&mut tx, "RubricAssessment", id, &yaml, i32::MAX, now).await?;
    tx.commit().await
}

pub async fn incomplete_assessment_request_assessor_ids(
    pool: &PgPool,
    rubric_association_id: i64,
    assessee_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar::<_, i64>(
        "SELECT assessor_id
         FROM assessment_requests
         WHERE rubric_association_id = $1 AND user_id = $2
           AND workflow_state = 'assigned'",
    )
    .bind(rubric_association_id)
    .bind(assessee_id)
    .fetch_all(pool)
    .await
}

pub async fn has_self_assessment_for_user(
    pool: &PgPool,
    rubric_association_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(
             SELECT 1 FROM rubric_assessments
             WHERE rubric_association_id = $1
               AND assessment_type = 'self_assessment'
               AND user_id = $2
         )",
    )
    .bind(rubric_association_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct AssessmentRequestCompletionRow {
    pub id: i64,
    pub workflow_state: String,
    pub assessor_id: i64,
    pub peer_review_sub_assignment_id: Option<i64>,
}

pub async fn assessment_requests_for_completion(
    pool: &PgPool,
    rubric_association_id: Option<i64>,
    existing_ra_id: Option<i64>,
    assessor_id: i64,
    asset_id: i64,
    asset_type: &str,
) -> Result<Vec<AssessmentRequestCompletionRow>, sqlx::Error> {
    sqlx::query_as::<_, AssessmentRequestCompletionRow>(
        "SELECT DISTINCT id, workflow_state, assessor_id, peer_review_sub_assignment_id
         FROM assessment_requests
         WHERE ($1::bigint IS NOT NULL AND rubric_assessment_id = $1)
            OR ($2::bigint IS NOT NULL AND rubric_association_id = $2
                AND assessor_id = $3 AND asset_id = $4 AND asset_type = $5)
         ORDER BY id ASC",
    )
    .bind(existing_ra_id)
    .bind(rubric_association_id)
    .bind(assessor_id)
    .bind(asset_id)
    .bind(asset_type)
    .fetch_all(pool)
    .await
}

pub async fn complete_assessment_request(
    pool: &PgPool,
    ar_id: i64,
    rubric_assessment_id: i64,
    assessor_id: i64,
    was_assigned: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, rubric_assessment_id).await?;
    sqlx::query(
        "UPDATE assessment_requests
         SET rubric_assessment_id = $1,
             assessor_id = $2,
             workflow_state = 'completed',
             updated_at = $3
         WHERE id = $4",
    )
    .bind(scope.stored(rubric_assessment_id)?)
    .bind(scope.stored(assessor_id)?)
    .bind(now)
    .bind(scope.stored(ar_id)?)
    .execute(&mut *scope.tx)
    .await?;

    sqlx::query(
        "DELETE FROM ignores
         WHERE asset_type = 'AssessmentRequest' AND asset_id = $1 AND user_id = $2",
    )
    .bind(scope.stored(ar_id)?)
    .bind(scope.stored(assessor_id)?)
    .execute(&mut *scope.tx)
    .await?;

    if was_assigned {
        sqlx::query(
            "UPDATE planner_overrides
             SET marked_complete = true, updated_at = $1
             WHERE plannable_type = 'AssessmentRequest'
               AND plannable_id = $2
               AND user_id = $3",
        )
        .bind(now)
        .bind(scope.stored(ar_id)?)
        .bind(scope.stored(assessor_id)?)
        .execute(&mut *scope.tx)
        .await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

#[derive(Clone, Debug, FromRow)]
pub struct OutcomeAlignmentRow {
    pub id: i64,
    pub learning_outcome_id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub mastery_score: Option<f64>,
}

pub async fn assignment_outcome_alignments(
    pool: &PgPool,
    assignment_id: i64,
    outcome_ids: &[i64],
) -> Result<Vec<OutcomeAlignmentRow>, sqlx::Error> {
    if outcome_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as::<_, OutcomeAlignmentRow>(
        "SELECT id, learning_outcome_id, context_id, context_type, mastery_score
         FROM content_tags
         WHERE content_type = 'Assignment'
           AND content_id = $1
           AND tag_type = 'learning_outcome'
           AND workflow_state <> 'deleted'
           AND learning_outcome_id = ANY($2)
         ORDER BY id ASC",
    )
    .bind(assignment_id)
    .bind(outcome_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct LearningOutcomeScoringRow {
    pub id: i64,
    pub data: Option<String>,
}

pub async fn learning_outcomes_scoring_by_ids(
    pool: &PgPool,
    outcome_ids: &[i64],
) -> Result<Vec<LearningOutcomeScoringRow>, sqlx::Error> {
    if outcome_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as::<_, LearningOutcomeScoringRow>(
        "SELECT id, data
         FROM learning_outcomes
         WHERE id = ANY($1)",
    )
    .bind(outcome_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ExistingLorRow {
    pub id: i64,
    pub attempt: Option<i32>,
}

pub async fn find_rubric_outcome_result(
    pool: &PgPool,
    content_tag_id: i64,
    rubric_association_id: i64,
    user_id: i64,
) -> Result<Option<ExistingLorRow>, sqlx::Error> {
    sqlx::query_as::<_, ExistingLorRow>(
        "SELECT id, attempt
         FROM learning_outcome_results
         WHERE content_tag_id = $1
           AND association_type = 'RubricAssociation'
           AND association_id = $2
           AND user_id = $3
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(content_tag_id)
    .bind(rubric_association_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn has_conflicting_assignment_lor(
    pool: &PgPool,
    assignment_id: i64,
    learning_outcome_id: i64,
    user_id: i64,
    rubric_association_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(
             SELECT 1
             FROM learning_outcome_results lor
             INNER JOIN content_tags ct ON ct.id = lor.content_tag_id
             WHERE lor.learning_outcome_id = $1
               AND lor.user_id = $2
               AND lor.workflow_state <> 'deleted'
               AND lor.associated_asset_type IS NULL
               AND lor.associated_asset_id IS NULL
               AND ct.content_type = 'Assignment'
               AND ct.content_id = $3
               AND (lor.association_type IS DISTINCT FROM 'RubricAssociation'
                    OR lor.association_id IS DISTINCT FROM $4)
         )",
    )
    .bind(learning_outcome_id)
    .bind(user_id)
    .bind(assignment_id)
    .bind(rubric_association_id)
    .fetch_one(pool)
    .await
}

pub struct RubricOutcomeResultInput<'a> {
    pub content_tag_id: i64,
    pub learning_outcome_id: i64,
    pub user_id: i64,
    pub user_uuid: Option<&'a str>,
    pub title: &'a str,
    pub context_id: i64,
    pub context_type: &'a str,
    pub association_id: i64,
    pub artifact_id: i64,
    pub score: Option<f64>,
    pub possible: Option<f64>,
    pub percent: Option<f64>,
    pub mastery: Option<bool>,
    pub attempt: i32,
    pub submitted_at: Option<NaiveDateTime>,
    pub assessed_at: NaiveDateTime,
    pub hide_points: bool,
    pub hidden: bool,
    pub root_account_id: i64,
    pub now: NaiveDateTime,
}

pub async fn upsert_rubric_outcome_result(
    pool: &PgPool,
    existing_id: Option<i64>,
    r: &RubricOutcomeResultInput<'_>,
) -> Result<i64, sqlx::Error> {
    if let Some(id) = existing_id {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, r.context_id).await?; let local_ctx = scope.stored(r.context_id)?; let context_code = format!("{}_{}", r.context_type.to_lowercase(), local_ctx); let __r = sqlx::query(
            "UPDATE learning_outcome_results
             SET workflow_state = 'active',
                 learning_outcome_id = $2,
                 user_uuid = COALESCE($3, user_uuid),
                 title = $4,
                 context_type = $5,
                 context_id = $6,
                 context_code = $7,
                 artifact_type = 'RubricAssessment',
                 artifact_id = $8,
                 score = $9,
                 possible = $10,
                 percent = $11,
                 mastery = $12,
                 original_score = COALESCE(original_score, $9),
                 original_possible = COALESCE(original_possible, $10),
                 original_mastery = COALESCE(original_mastery, $12),
                 attempt = $13,
                 submitted_at = $14,
                 assessed_at = $15,
                 hide_points = $16,
                 hidden = $17,
                 root_account_id = COALESCE(root_account_id, $18),
                 updated_at = $19
             WHERE id = $1",
        )
        .bind(scope.stored(id)?)
        .bind(scope.stored(r.learning_outcome_id)?)
        .bind(r.user_uuid)
        .bind(r.title)
        .bind(r.context_type)
        .bind(local_ctx)
        .bind(&context_code)
        .bind(scope.stored(r.artifact_id)?)
        .bind(r.score)
        .bind(r.possible)
        .bind(r.percent)
        .bind(r.mastery)
        .bind(r.attempt)
        .bind(r.submitted_at)
        .bind(r.assessed_at)
        .bind(r.hide_points)
        .bind(r.hidden)
        .bind(scope.stored(r.root_account_id)?)
        .bind(r.now)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
        Ok(id)
    } else {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, r.context_id).await?; let local_ctx = scope.stored(r.context_id)?; let context_code = format!("{}_{}", r.context_type.to_lowercase(), local_ctx); let __raw = sqlx::query_scalar::<_, i64>(
            "INSERT INTO learning_outcome_results (
                 content_tag_id, learning_outcome_id, user_id, user_uuid, title,
                 context_type, context_id, context_code,
                 association_type, association_id,
                 artifact_type, artifact_id,
                 score, possible, percent, mastery,
                 original_score, original_possible, original_mastery,
                 attempt, submitted_at, assessed_at,
                 hide_points, hidden, root_account_id, workflow_state,
                 created_at, updated_at
             ) VALUES (
                 $1, $2, $3, $4, $5,
                 $6, $7, $8,
                 'RubricAssociation', $9,
                 'RubricAssessment', $10,
                 $11, $12, $13, $14,
                 $11, $12, $14,
                 $15, $16, $17,
                 $18, $19, $20, 'active',
                 $21, $21
             )
             RETURNING id",
        )
        .bind(scope.stored(r.content_tag_id)?)
        .bind(scope.stored(r.learning_outcome_id)?)
        .bind(scope.stored(r.user_id)?)
        .bind(r.user_uuid)
        .bind(r.title)
        .bind(r.context_type)
        .bind(local_ctx)
        .bind(&context_code)
        .bind(scope.stored(r.association_id)?)
        .bind(scope.stored(r.artifact_id)?)
        .bind(r.score)
        .bind(r.possible)
        .bind(r.percent)
        .bind(r.mastery)
        .bind(r.attempt)
        .bind(r.submitted_at)
        .bind(r.assessed_at)
        .bind(r.hide_points)
        .bind(r.hidden)
        .bind(scope.stored(r.root_account_id)?)
        .bind(r.now)
        .fetch_one(&mut *scope.tx)
        .await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; Ok(__r) }
    }
}

pub async fn clear_submissions_graded_anonymously(
    pool: &PgPool,
    submission_ids: &[i64],
) -> Result<(), sqlx::Error> {
    if submission_ids.is_empty() {
        return Ok(());
    }
    { let mut scope = crate::shards::WriteScope::for_any(pool, submission_ids).await?; let __r = sqlx::query("UPDATE submissions SET graded_anonymously = NULL WHERE id = ANY($1)")
        .bind(scope.stored_slice(submission_ids)?)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
    // Match `SimplyVersioned` updating the latest version in-place when grading
    // without explicit versioning (first grade) and reflecting `graded_anonymously: nil`.
    for &sub_id in submission_ids {
        if let Some(full) = crate::submissions_grading::load_submission_by_id(pool, sub_id).await? {
            let yaml_body = full.to_version_yaml();
            { let mut scope = crate::shards::WriteScope::for_any(pool, submission_ids).await?; let __r = sqlx::query(
                "UPDATE versions
                 SET yaml = $2
                 WHERE id = (
                     SELECT id FROM versions
                     WHERE versionable_type = 'Submission' AND versionable_id = $1
                     ORDER BY number DESC, id DESC
                     LIMIT 1
                 )",
            )
            .bind(sub_id)
            .bind(&yaml_body)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
        }
    }
    Ok(())
}

pub async fn can_grade_submission_in_rust(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
    submission: &SgSubmission,
    grader_is_account_admin: bool,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    if submission.quiz_submission_id.is_some() || submission.workflow_state == "deleted" {
        return Ok(false);
    }
    if any_submission_notifications_exist(pool).await? {
        return Ok(false);
    }
    let audit_part = crate::auditors::partition("auditor_grade_change_records", now);
    let mut conn = pool.acquire().await?;
    let has_part = crate::auditors::partition_exists(&mut conn, &audit_part).await?;
    drop(conn);
    if !has_part {
        return Ok(false);
    }
    if !crate::submissions_grading::is_admin_visible_student(pool, course_id, submission.user_id)
        .await?
    {
        return Ok(false);
    }
    if !grader_is_account_admin
        && crate::submissions_grading::grading_period_is_closed(
            pool,
            submission.grading_period_id,
            now,
        )
        .await?
    {
        return Ok(false);
    }
    let blocked: bool = sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM conditional_release_rules
             WHERE trigger_assignment_id = $1 AND deleted_at IS NULL
         ) OR EXISTS(
             SELECT 1 FROM content_tags ct
             INNER JOIN context_modules cm ON cm.id = ct.context_module_id
             WHERE ct.content_type = 'Assignment' AND ct.content_id = $1
               AND ct.tag_type = 'context_module' AND ct.workflow_state <> 'deleted'
               AND cm.workflow_state <> 'deleted'
               AND cm.completion_requirements IS NOT NULL
               AND cm.completion_requirements <> ''
               AND cm.completion_requirements <> E'--- []\\n'
         ) OR EXISTS(
             SELECT 1 FROM lti_line_items
             WHERE assignment_id = $1 AND workflow_state <> 'deleted'
         ) OR EXISTS(
             SELECT 1 FROM lti_results
             WHERE submission_id = $2 AND workflow_state <> 'deleted'
         ) OR EXISTS(
             SELECT 1 FROM observer_alert_thresholds
             WHERE user_id = $3 AND workflow_state = 'active'
               AND alert_type IN ('assignment_grade_high', 'assignment_grade_low')
         )",
    )
    .bind(assignment_id)
    .bind(submission.id)
    .bind(submission.user_id)
    .fetch_one(pool)
    .await?;
    Ok(!blocked)
}

// ============================================================================
// Quiz / Discussion / Overrides / Attachments / Versions / Originality
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct SgQuizRow {
    pub id: i64,
    pub assignment_id: Option<i64>,
    pub anonymous_submissions: Option<bool>,
    pub quiz_type: Option<String>,
    pub due_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
}

pub async fn quiz_for_assignment(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<SgQuizRow>, sqlx::Error> {
    sqlx::query_as::<_, SgQuizRow>(
        "SELECT id, assignment_id, anonymous_submissions, quiz_type, due_at, lock_at
         FROM quizzes
         WHERE assignment_id = $1 AND workflow_state <> 'deleted'
         LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

pub async fn discussion_entries_for_assignment(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Vec<(Option<i64>, i64)>, sqlx::Error> {
    sqlx::query_as::<_, (Option<i64>, i64)>(
        "SELECT de.user_id, de.id
         FROM discussion_entries de
         INNER JOIN discussion_topics dt ON dt.id = de.discussion_topic_id
         WHERE dt.assignment_id = $1 AND dt.workflow_state <> 'deleted'
         ORDER BY de.id ASC",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SgOverrideRow {
    pub id: i64,
    pub set_type: String,
    pub set_id: Option<i64>,
    pub due_at: Option<NaiveDateTime>,
    pub due_at_overridden: bool,
    pub all_day: Option<bool>,
    pub workflow_state: String,
}

pub async fn active_overrides_for_assignment(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Vec<SgOverrideRow>, sqlx::Error> {
    sqlx::query_as::<_, SgOverrideRow>(
        "SELECT id, set_type, set_id, due_at,
                COALESCE(due_at_overridden, false) AS due_at_overridden,
                all_day, workflow_state
         FROM assignment_overrides
         WHERE assignment_id = $1 AND workflow_state = 'active'
         ORDER BY id ASC",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await
}

pub async fn assignment_override_student_ids(
    pool: &PgPool,
    override_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if override_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as::<_, (i64, i64)>(
        "SELECT assignment_override_id, user_id
         FROM assignment_override_students
         WHERE assignment_override_id = ANY($1) AND workflow_state <> 'deleted'",
    )
    .bind(override_ids)
    .fetch_all(pool)
    .await
}

pub async fn has_non_migrated_plagiarism_tool(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(
            SELECT 1
            FROM assignment_configuration_tool_lookups
            WHERE assignment_id = $1
        )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

pub async fn any_originality_reports_for_submissions(
    pool: &PgPool,
    submission_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    if submission_ids.is_empty() {
        return Ok(false);
    }
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(
            SELECT 1 FROM originality_reports
            WHERE submission_id = ANY($1)
        )",
    )
    .bind(submission_ids)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SgVersionRow {
    pub id: i64,
    pub versionable_id: i64,
    pub versionable_type: String,
    pub number: i32,
    pub yaml: Option<String>,
    pub created_at: Option<NaiveDateTime>,
}

pub async fn versions_for_submissions(
    pool: &PgPool,
    submission_ids: &[i64],
) -> Result<Vec<SgVersionRow>, sqlx::Error> {
    if submission_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as::<_, SgVersionRow>(
        "SELECT id, versionable_id, versionable_type, number, yaml, created_at
         FROM versions
         WHERE versionable_type = 'Submission' AND versionable_id = ANY($1)
         ORDER BY number ASC, id ASC",
    )
    .bind(submission_ids)
    .fetch_all(pool)
    .await
}

pub async fn quiz_submission_versions(
    pool: &PgPool,
    quiz_submission_ids: &[i64],
) -> Result<Vec<SgVersionRow>, sqlx::Error> {
    if quiz_submission_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as::<_, SgVersionRow>(
        "SELECT id, versionable_id, versionable_type, number, yaml, created_at
         FROM versions
         WHERE versionable_type = 'Quizzes::QuizSubmission' AND versionable_id = ANY($1)
         ORDER BY number ASC",
    )
    .bind(quiz_submission_ids)
    .fetch_all(pool)
    .await
}

pub async fn quiz_submission_version_count_capped(
    pool: &PgPool,
    quiz_submission_ids: &[i64],
    limit: i64,
) -> Result<i64, sqlx::Error> {
    if quiz_submission_ids.is_empty() {
        return Ok(0);
    }
    sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM (
            SELECT 1 FROM versions
            WHERE versionable_type = 'Quizzes::QuizSubmission' AND versionable_id = ANY($1)
            LIMIT $2
        ) sub",
    )
    .bind(quiz_submission_ids)
    .bind(limit)
    .fetch_one(pool)
    .await
}

pub async fn has_external_tool_tag(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(
            SELECT 1 FROM content_tags
            WHERE content_type = 'Assignment' AND content_id = $1
              AND tag_type = 'context_external_tool' AND workflow_state <> 'deleted'
        )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

pub async fn canvadoc_exists_for_attachments(
    pool: &PgPool,
    attachment_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    if attachment_ids.is_empty() {
        return Ok(false);
    }
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(
            SELECT 1 FROM canvadocs WHERE attachment_id = ANY($1)
        )",
    )
    .bind(attachment_ids)
    .fetch_one(pool)
    .await
}

pub async fn has_active_outcome_proficiency(
    pool: &PgPool,
    course_id: i64,
    account_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar::<_, bool>(
        "WITH RECURSIVE chain AS (
            SELECT id, parent_account_id FROM accounts WHERE id = $2
            UNION ALL
            SELECT a.id, a.parent_account_id FROM accounts a
            INNER JOIN chain c ON a.id = c.parent_account_id
        )
        SELECT EXISTS(
            SELECT 1 FROM outcome_proficiencies
            WHERE workflow_state = 'active'
              AND (
                (context_type = 'Course' AND context_id = $1)
                OR (context_type = 'Account' AND context_id IN (SELECT id FROM chain))
              )
        )",
    )
    .bind(course_id)
    .bind(account_id)
    .fetch_one(pool)
    .await
}

pub async fn active_instructor_user_ids(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar::<_, i64>(
        "SELECT DISTINCT user_id
         FROM enrollments
         WHERE course_id = $1
           AND type IN ('TaEnrollment', 'TeacherEnrollment')
           AND workflow_state NOT IN ('inactive', 'completed', 'deleted', 'invited')",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn rubric_assessments_count_for_association(
    pool: &PgPool,
    rubric_association_id: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM rubric_assessments WHERE rubric_association_id = $1",
    )
    .bind(rubric_association_id)
    .fetch_one(pool)
    .await
}

pub async fn rubric_assessments_for_submission(
    pool: &PgPool,
    submission_id: i64,
) -> Result<Vec<SgRubricAssessment>, sqlx::Error> {
    sqlx::query_as::<_, SgRubricAssessment>(
        "SELECT id, user_id, rubric_id, rubric_association_id, score, data, created_at,
                updated_at, artifact_id, artifact_type, assessment_type, assessor_id,
                artifact_attempt, hide_points, root_account_id
         FROM rubric_assessments
         WHERE artifact_type = 'Submission'
           AND artifact_id = $1
           AND rubric_association_id IS NOT NULL
         ORDER BY id ASC",
    )
    .bind(submission_id)
    .fetch_all(pool)
    .await
}

pub async fn has_active_grading_periods(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM grading_periods WHERE workflow_state = 'active')",
    )
    .fetch_one(pool)
    .await
}

/// Users with at least one submitted discussion_topic sub_assignment submission
/// for `parent_assignment_id` (`Submission#partially_submitted?`).
pub async fn partially_submitted_user_ids_for_sub_assignments(
    pool: &PgPool,
    parent_assignment_id: i64,
    user_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar::<_, i64>(
        "SELECT DISTINCT s.user_id
         FROM submissions s
         INNER JOIN assignments a ON a.id = s.assignment_id
         WHERE a.parent_assignment_id = $1
           AND a.workflow_state <> 'deleted'
           AND s.user_id = ANY($2)
           AND s.submission_type = 'discussion_topic'
           AND s.submitted_at IS NOT NULL",
    )
    .bind(parent_assignment_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SgLearningOutcomeRow {
    pub id: i64,
    pub display_name: Option<String>,
}

pub async fn learning_outcomes_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<SgLearningOutcomeRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as::<_, SgLearningOutcomeRow>(
        "SELECT id, display_name
         FROM learning_outcomes
         WHERE id = ANY($1)
         ORDER BY id ASC",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SgAttachmentRow {
    pub id: i64,
    pub content_type: Option<String>,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub user_id: Option<i64>,
    pub display_name: Option<String>,
    pub filename: Option<String>,
    pub size: Option<i64>,
    pub workflow_state: Option<String>,
    pub file_state: Option<String>,
    pub viewed_at: Option<NaiveDateTime>,
    pub word_count: Option<i32>,
    pub locked: Option<bool>,
    pub lock_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
}

pub async fn attachments_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<SgAttachmentRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as::<_, SgAttachmentRow>(
        "SELECT id, content_type, context_id, context_type, user_id, display_name, filename,
                size, workflow_state, file_state, viewed_at, word_count, locked, lock_at, unlock_at
         FROM attachments
         WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `(submission_id, attachment_id)` pairs linked via `attachment_associations`.
pub async fn submission_attachment_associations(
    pool: &PgPool,
    submission_ids: &[i64],
    attachment_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if submission_ids.is_empty() || attachment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as::<_, (i64, i64)>(
        "SELECT context_id, attachment_id
         FROM attachment_associations
         WHERE context_type = 'Submission'
           AND context_id = ANY($1)
           AND attachment_id = ANY($2)",
    )
    .bind(submission_ids)
    .bind(attachment_ids)
    .fetch_all(pool)
    .await
}

pub async fn failed_upload_attachment_ids(
    pool: &PgPool,
    attachment_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if attachment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar::<_, i64>(
        "SELECT DISTINCT attachment_id
         FROM attachment_upload_statuses
         WHERE attachment_id = ANY($1)",
    )
    .bind(attachment_ids)
    .fetch_all(pool)
    .await
}

pub async fn canvadocs_plugin_enabled(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(
             SELECT 1 FROM plugin_settings
             WHERE name = 'canvadocs' AND (disabled IS NULL OR disabled = false)
         )",
    )
    .fetch_one(pool)
    .await
}

pub async fn user_group_memberships(
    pool: &PgPool,
    user_ids: &[i64],
    group_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if user_ids.is_empty() || group_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as::<_, (i64, i64)>(
        "SELECT user_id, group_id
         FROM group_memberships
         WHERE user_id = ANY($1)
           AND group_id = ANY($2)
           AND workflow_state = 'accepted'",
    )
    .bind(user_ids)
    .bind(group_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SgQuizVersionRow {
    pub versionable_id: i64,
    pub number: Option<i32>,
    pub yaml: Option<String>,
}

pub async fn quiz_submission_versions_for_ids(
    pool: &PgPool,
    quiz_submission_ids: &[i64],
) -> Result<Vec<SgQuizVersionRow>, sqlx::Error> {
    if quiz_submission_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as::<_, SgQuizVersionRow>(
        "SELECT versionable_id, number, yaml
         FROM versions
         WHERE versionable_type = 'Quizzes::QuizSubmission'
           AND versionable_id = ANY($1)
         ORDER BY number ASC, id ASC",
    )
    .bind(quiz_submission_ids)
    .fetch_all(pool)
    .await
}

pub async fn count_quiz_submission_versions_capped(
    pool: &PgPool,
    quiz_submission_ids: &[i64],
    limit: i64,
) -> Result<i64, sqlx::Error> {
    if quiz_submission_ids.is_empty() {
        return Ok(0);
    }
    sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM (
             SELECT 1 FROM versions
             WHERE versionable_type = 'Quizzes::QuizSubmission'
               AND versionable_id = ANY($1)
             LIMIT $2
         ) t",
    )
    .bind(quiz_submission_ids)
    .bind(limit)
    .fetch_one(pool)
    .await
}

pub async fn has_late_policy_for_course(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM late_policies WHERE course_id = $1)",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn any_notifications_exist(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM public.notifications LIMIT 1)")
        .fetch_one(pool)
        .await
}

/// Notifications dispatched by `Submission`'s `set_broadcast_policy`.
/// Unrelated notifications (e.g., `Rubric Assessment Submission Reminder`) do not
/// fire on submission grading.
pub async fn any_submission_notifications_exist(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(
             SELECT 1 FROM public.notifications
             WHERE name = ANY($1)
             LIMIT 1
         )",
    )
    .bind(&[
        "Assignment Submitted Late",
        "Assignment Submitted",
        "Assignment Resubmitted",
        "Group Assignment Submitted Late",
        "Submission Graded",
        "Submission Grade Changed",
        "Submission Posted",
        "Submission Comment",
        "Submission Comment For Teacher",
    ][..])
    .fetch_one(pool)
    .await
}

pub async fn has_complex_grade_side_effects(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(
             SELECT 1 FROM conditional_release_rules
             WHERE trigger_assignment_id = $1 AND deleted_at IS NULL
         ) OR EXISTS(
             SELECT 1 FROM lti_line_items
             WHERE assignment_id = $1 AND workflow_state <> 'deleted'
         ) OR EXISTS(
             SELECT 1 FROM observer_alert_thresholds
             WHERE workflow_state = 'active'
         )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn apply_provisional_grade_to_submission(
    pool: &PgPool,
    sub_id: i64,
    grade: Option<&str>,
    score: Option<f64>,
    graded_anonymously: Option<bool>,
    scorer_id: i64,
    workflow_state: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, sub_id).await?;
    sqlx::query(
        "UPDATE submissions
         SET grade = $2,
             score = $3,
             published_grade = $2,
             published_score = $3,
             graded_anonymously = $4,
             grader_id = $5,
             graded_at = $6,
             grade_matches_current_submission = TRUE,
             workflow_state = $7,
             updated_at = $6
         WHERE id = $1",
    )
    .bind(scope.stored(sub_id)?)
    .bind(grade)
    .bind(score)
    .bind(graded_anonymously)
    .bind(scope.stored(scorer_id)?)
    .bind(now)
    .bind(workflow_state)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn apply_rubric_grade_to_submission(
    pool: &PgPool,
    sub_id: i64,
    grade: Option<&str>,
    score: Option<f64>,
    grader_id: i64,
    graded_anonymously: bool,
    workflow_state: &str,
    set_posted_at: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, sub_id).await?;
    sqlx::query(
        "UPDATE submissions
         SET grade = $2,
             score = $3,
             published_grade = $2,
             published_score = $3,
             grader_id = $4,
             graded_anonymously = CASE WHEN $5 THEN TRUE ELSE graded_anonymously END,
             graded_at = CASE WHEN $3 IS NOT NULL THEN $6 ELSE graded_at END,
             posted_at = CASE WHEN $8 AND $3 IS NOT NULL THEN COALESCE(posted_at, $6) ELSE posted_at END,
             grade_matches_current_submission = CASE WHEN $3 IS NOT NULL THEN TRUE ELSE grade_matches_current_submission END,
             excused = FALSE,
             workflow_state = $7,
             updated_at = $6
         WHERE id = $1",
    )
    .bind(scope.stored(sub_id)?)
    .bind(grade)
    .bind(score)
    .bind(scope.stored(grader_id)?)
    .bind(graded_anonymously)
    .bind(now)
    .bind(workflow_state)
    .bind(set_posted_at)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn insert_submission_version(
    pool: &PgPool,
    sub_id: i64,
    yaml_body: &str,
    now: NaiveDateTime,
) -> Result<i32, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, sub_id).await?;
    let __res = {
    sqlx::query_scalar::<_, i32>(
        &format!(
        "INSERT INTO {table} (versionable_id, versionable_type, number, yaml, created_at)
         VALUES ($1, 'Submission',
                 COALESCE((SELECT MAX(number) FROM versions
                           WHERE versionable_id = $1 AND versionable_type = 'Submission'), 0) + 1,
                 $2, $3)
         RETURNING number",
        table = crate::assignment_versions::versions_table(sub_id),
    ),
    )
    .bind(scope.stored(sub_id)?)
    .bind(yaml_body)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn max_submission_version_number(
    pool: &PgPool,
    sub_id: i64,
) -> Result<i32, sqlx::Error> {
    sqlx::query_scalar::<_, i32>(
        "SELECT COALESCE(MAX(number), 0)::int FROM versions
         WHERE versionable_id = $1 AND versionable_type = 'Submission'",
    )
    .bind(sub_id)
    .fetch_one(pool)
    .await
}

pub async fn publish_provisional_comments(
    pool: &PgPool,
    provisional_grade_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, provisional_grade_id).await?;
    sqlx::query(
        "INSERT INTO submission_comments (
             comment, submission_id, author_id, author_name, group_comment_id,
             created_at, updated_at, attachment_ids, assessment_request_id,
             media_comment_id, media_comment_type, context_id, context_type,
             cached_attachments, anonymous, teacher_only_comment, hidden,
             provisional_grade_id, draft, edited_at, attempt, root_account_id, workflow_state
         )
         SELECT
             comment, submission_id, author_id, author_name, group_comment_id,
             $2, $2, attachment_ids, assessment_request_id,
             media_comment_id, media_comment_type, context_id, context_type,
             cached_attachments, anonymous, teacher_only_comment, hidden,
             NULL, draft, edited_at, attempt, root_account_id, workflow_state
         FROM submission_comments
         WHERE provisional_grade_id = $1",
    )
    .bind(scope.stored(provisional_grade_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn publish_provisional_rubric_assessments(
    pool: &PgPool,
    provisional_grade_id: i64,
    submission_id: i64,
    student_id: i64,
    now: NaiveDateTime,
) -> Result<Vec<PublishedRubricAssessment>, sqlx::Error> {
    let mut published = Vec::new();
    let ras: Vec<SgRubricAssessment> = sqlx::query_as::<_, SgRubricAssessment>(
        "SELECT ra.id, ra.user_id, ra.rubric_id, ra.rubric_association_id, ra.score, ra.data,
                ra.created_at, ra.updated_at, ra.artifact_id, ra.artifact_type,
                ra.assessment_type, ra.assessor_id, ra.artifact_attempt, ra.hide_points,
                ra.root_account_id
         FROM rubric_assessments ra
         INNER JOIN rubric_associations assoc ON assoc.id = ra.rubric_association_id
         WHERE ra.artifact_type = 'ModeratedGrading::ProvisionalGrade'
           AND ra.artifact_id = $1
           AND assoc.workflow_state = 'active'
         ORDER BY ra.id ASC",
    )
    .bind(provisional_grade_id)
    .fetch_all(pool)
    .await?;

    for ra in ras {
        let existing: Option<(i64, bool)> = sqlx::query_as::<_, (i64, bool)>(
            "SELECT id, hide_points FROM rubric_assessments
             WHERE rubric_association_id = $1
               AND artifact_type = 'Submission'
               AND artifact_id = $2
               AND assessment_type = $3
             ORDER BY id ASC
             LIMIT 1",
        )
        .bind(ra.rubric_association_id)
        .bind(submission_id)
        .bind(&ra.assessment_type)
        .fetch_optional(pool)
        .await?;

        if let Some((eid, hide_points)) = existing {
            let before = rubric_assessment_attrs(pool, eid).await?;
            { let mut scope = crate::shards::WriteScope::for_parent(pool, submission_id).await?; let __r = sqlx::query(
                "UPDATE rubric_assessments
                 SET score = $2, data = $3, updated_at = $4
                 WHERE id = $1",
            )
            .bind(eid)
            .bind(ra.score)
            .bind(&ra.data)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
            // `publish_rubric_assessments!` assigns `score` and `data`
            version_rubric_assessment(pool, eid, Some((&before, &["score", "data"], false)), now).await?;
            published.push(PublishedRubricAssessment {
                provisional_id: ra.id,
                id: eid,
                hide_points,
            });
        } else {
            let id: i64 = { let mut scope = crate::shards::WriteScope::for_parent(pool, submission_id).await?; let __raw = sqlx::query_scalar(
                "INSERT INTO rubric_assessments (
                     user_id, rubric_id, rubric_association_id, score, data,
                     created_at, updated_at, artifact_id, artifact_type,
                     assessment_type, assessor_id, artifact_attempt, hide_points, root_account_id
                 ) VALUES ($1, $2, $3, $4, $5, $6, $6, $7, 'Submission', $8, $9, $10, false, $11)
                 RETURNING id",
            )
            .bind(scope.stored(student_id)?)
            .bind(ra.rubric_id)
            .bind(ra.rubric_association_id)
            .bind(ra.score)
            .bind(&ra.data)
            .bind(now)
            .bind(scope.stored(submission_id)?)
            .bind(&ra.assessment_type)
            .bind(ra.assessor_id)
            .bind(ra.artifact_attempt)
            .bind(ra.root_account_id)
            .fetch_one(&mut *scope.tx)
            .await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; __r };
            version_rubric_assessment(pool, id, None, now).await?;
            // `rubric_assessments.build` leaves `hide_points` at its default
            published.push(PublishedRubricAssessment {
                provisional_id: ra.id,
                id,
                hide_points: false,
            });
        }
    }
    Ok(published)
}

/// A submission's rubric assessment written from a provisional one.
pub struct PublishedRubricAssessment {
    pub provisional_id: i64,
    pub id: i64,
    pub hide_points: bool,
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_grade_change_record(
    pool: &PgPool,
    uuid: &str,
    account_id: i64,
    root_account_id: i64,
    assignment_id: i64,
    course_id: i64,
    student_id: i64,
    submission_id: i64,
    version_number: i32,
    grader_id: Option<i64>,
    graded_anonymously: bool,
    grade_before: Option<&str>,
    grade_after: Option<&str>,
    score_before: Option<f64>,
    score_after: Option<f64>,
    excused_before: bool,
    excused_after: bool,
    points_possible: Option<f64>,
    grading_period_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    sqlx::query(
        "INSERT INTO auditor_grade_change_records (
             uuid, account_id, root_account_id, assignment_id, context_id, context_type,
             event_type, excused_after, excused_before, grade_after, grade_before,
             graded_anonymously, grader_id, points_possible_after, points_possible_before,
             request_id, score_after, score_before, student_id, submission_id,
             submission_version_number, created_at, grading_period_id
         ) VALUES (
             $1, $2, $3, $4, $5, 'Course',
             'grade_change', $6, $7, $8, $9,
             $10, $11, $12, $12,
             'MISSING', $13, $14, $15, $16,
             $17, $18, $19
         )",
    )
    .bind(uuid)
    .bind(scope.stored(account_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(scope.stored(assignment_id)?)
    .bind(scope.stored(course_id)?)
    .bind(excused_after)
    .bind(excused_before)
    .bind(grade_after)
    .bind(grade_before)
    .bind(graded_anonymously)
    .bind(scope.stored_opt(grader_id)?)
    .bind(points_possible)
    .bind(score_after)
    .bind(score_before)
    .bind(scope.stored(student_id)?)
    .bind(scope.stored(submission_id)?)
    .bind(version_number)
    .bind(now)
    .bind(scope.stored_opt(grading_period_id)?)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

// ============================================================================
// Submissions#show & Submissions::Downloads#show helpers
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct ShowAssessmentRequestRow {
    pub id: i64,
    pub assessor_id: i64,
    pub user_id: i64,
    pub workflow_state: String,
    pub rubric_association_id: Option<i64>,
    pub asset_id: i64,
}

pub async fn assessment_requests_for_submission(
    pool: &PgPool,
    submission_id: i64,
) -> Result<Vec<ShowAssessmentRequestRow>, sqlx::Error> {
    sqlx::query_as::<_, ShowAssessmentRequestRow>(
        "SELECT id, assessor_id, user_id, workflow_state, rubric_association_id, asset_id
         FROM assessment_requests
         WHERE asset_type = 'Submission' AND asset_id = $1
           AND workflow_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(submission_id)
    .fetch_all(pool)
    .await
}

pub async fn assessment_requests_for_rubric_assoc_and_user(
    pool: &PgPool,
    rubric_association_id: i64,
    user_id: i64,
) -> Result<Vec<ShowAssessmentRequestRow>, sqlx::Error> {
    sqlx::query_as::<_, ShowAssessmentRequestRow>(
        "SELECT id, assessor_id, user_id, workflow_state, rubric_association_id, asset_id
         FROM assessment_requests
         WHERE rubric_association_id = $1 AND user_id = $2
           AND workflow_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(rubric_association_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct FullUserRow {
    pub id: i64,
    pub name: Option<String>,
    pub sortable_name: Option<String>,
    pub workflow_state: String,
    pub time_zone: Option<String>,
    pub uuid: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub avatar_image_url: Option<String>,
    pub avatar_image_source: Option<String>,
    pub avatar_image_updated_at: Option<NaiveDateTime>,
    pub phone: Option<String>,
    pub school_name: Option<String>,
    pub school_position: Option<String>,
    pub short_name: Option<String>,
    pub deleted_at: Option<NaiveDateTime>,
    pub show_user_services: Option<bool>,
    pub reminder_time_for_due_dates: Option<i32>,
    pub reminder_time_for_grading: Option<i32>,
    pub storage_quota: Option<i64>,
    pub visible_inbox_types: Option<String>,
    pub subscribe_to_emails: Option<bool>,
    pub features_used: Option<String>,
    pub preferences: Option<String>,
    pub avatar_state: Option<String>,
    pub locale: Option<String>,
    pub browser_locale: Option<String>,
    pub unread_conversations_count: Option<i32>,
    pub stuck_sis_fields: Option<String>,
    pub public: Option<bool>,
    pub otp_secret_key_enc: Option<String>,
    pub otp_secret_key_salt: Option<String>,
    pub otp_communication_channel_id: Option<i64>,
    pub initial_enrollment_type: Option<String>,
    pub crocodoc_id: Option<i32>,
    pub last_logged_out: Option<NaiveDateTime>,
    pub lti_context_id: Option<String>,
    pub turnitin_id: Option<i64>,
    pub lti_id: Option<String>,
    pub pronouns: Option<String>,
    pub root_account_ids: Vec<i64>,
    pub merged_into_user_id: Option<i64>,
    pub instructure_identity_id: Option<String>,
}

pub async fn full_users_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<FullUserRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as::<_, FullUserRow>(
        "SELECT id, name, sortable_name, workflow_state, time_zone, uuid, created_at, updated_at,
                avatar_image_url, avatar_image_source, avatar_image_updated_at, phone, school_name,
                school_position, short_name, deleted_at, show_user_services,
                reminder_time_for_due_dates, reminder_time_for_grading, storage_quota,
                visible_inbox_types, subscribe_to_emails, features_used, preferences, avatar_state,
                locale, browser_locale, unread_conversations_count, stuck_sis_fields, public,
                otp_secret_key_enc, otp_secret_key_salt, otp_communication_channel_id,
                initial_enrollment_type, crocodoc_id, last_logged_out, lti_context_id, turnitin_id,
                lti_id, pronouns, root_account_ids, merged_into_user_id, instructure_identity_id
         FROM users
         WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct DownloadAttachmentRow {
    pub id: i64,
    pub context_type: String,
    pub context_id: i64,
    pub uuid: Option<String>,
    pub root_account_id: Option<i64>,
    pub display_name: Option<String>,
    pub filename: Option<String>,
    pub content_type: Option<String>,
    pub workflow_state: String,
}

pub async fn attachments_for_download_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<DownloadAttachmentRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as::<_, DownloadAttachmentRow>(
        "SELECT id, context_type, context_id, uuid, root_account_id,
                display_name, filename, content_type, workflow_state
         FROM attachments
         WHERE id = ANY($1)
           AND workflow_state <> 'deleted'",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn submission_comment_by_id_for_submission(
    pool: &PgPool,
    submission_id: i64,
    comment_id: i64,
) -> Result<Option<SgCommentRow>, sqlx::Error> {
    sqlx::query_as::<_, SgCommentRow>(
        "SELECT id, submission_id, author_id, author_name, comment, created_at, updated_at,
                edited_at, attachment_ids, cached_attachments, group_comment_id,
                assessment_request_id, media_comment_id, media_comment_type, anonymous,
                COALESCE(hidden, false) AS hidden, provisional_grade_id,
                COALESCE(draft, false) AS draft, attempt, root_account_id
         FROM submission_comments
         WHERE submission_id = $1 AND id = $2
           AND (workflow_state IS NULL OR workflow_state <> 'deleted')
         LIMIT 1",
    )
    .bind(submission_id)
    .bind(comment_id)
    .fetch_optional(pool)
    .await
}

/// Active overrides of an assignment (direct + module overrides) as
/// `AssignmentOverrideApplicator` & `DatesOverridable` read them.
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct SgOverrideDueRow {
    pub id: i64,
    pub set_type: String,
    pub set_id: Option<i64>,
    pub due_at: Option<NaiveDateTime>,
    pub due_at_overridden: bool,
    pub context_module_id: Option<i64>,
    pub unassign_item: bool,
}

pub async fn all_override_due_dates_for_assignment(
    pool: &PgPool,
    assignment_id: i64,
    module_ids: &[i64],
) -> Result<Vec<SgOverrideDueRow>, sqlx::Error> {
    sqlx::query_as::<_, SgOverrideDueRow>(
        "SELECT id, set_type, set_id, due_at,
                COALESCE(due_at_overridden, false) AS due_at_overridden,
                context_module_id,
                COALESCE(unassign_item, false) AS unassign_item
         FROM assignment_overrides
         WHERE workflow_state = 'active'
           AND (assignment_id = $1 OR ($2::bigint[] <> '{}'::bigint[] AND context_module_id = ANY($2)))
         ORDER BY id ASC",
    )
    .bind(assignment_id)
    .bind(module_ids)
    .fetch_all(pool)
    .await
}

/// Active `context_module_id`s containing the assignment (or its quiz/discussion/wiki_page).
pub async fn assignment_module_ids(
    pool: &PgPool,
    assignment_id: i64,
    submission_types: Option<&str>,
) -> Result<Vec<i64>, sqlx::Error> {
    let (ctype, cid) = match submission_types {
        Some("online_quiz") => {
            if let Some(qid) = sqlx::query_scalar::<_, i64>(
                "SELECT id FROM quizzes WHERE assignment_id = $1 ORDER BY id LIMIT 1",
            )
            .bind(assignment_id)
            .fetch_optional(pool)
            .await?
            {
                ("Quizzes::Quiz", qid)
            } else {
                ("Assignment", assignment_id)
            }
        }
        Some("discussion_topic") => {
            if let Some(did) = sqlx::query_scalar::<_, i64>(
                "SELECT id FROM discussion_topics WHERE assignment_id = $1 AND root_topic_id IS NULL ORDER BY id LIMIT 1",
            )
            .bind(assignment_id)
            .fetch_optional(pool)
            .await?
            {
                ("DiscussionTopic", did)
            } else {
                ("Assignment", assignment_id)
            }
        }
        Some("wiki_page") => {
            if let Some(wid) = sqlx::query_scalar::<_, i64>(
                "SELECT id FROM wiki_pages WHERE assignment_id = $1 ORDER BY id LIMIT 1",
            )
            .bind(assignment_id)
            .fetch_optional(pool)
            .await?
            {
                ("WikiPage", wid)
            } else {
                ("Assignment", assignment_id)
            }
        }
        _ => ("Assignment", assignment_id),
    };
    sqlx::query_scalar(
        "SELECT DISTINCT cm.id
         FROM context_modules cm
         JOIN content_tags ct ON ct.context_module_id = cm.id
         WHERE cm.workflow_state <> 'deleted'
           AND ct.workflow_state <> 'deleted'
           AND ct.tag_type = 'context_module'
           AND ct.content_type = $1 AND ct.content_id = $2",
    )
    .bind(ctype)
    .bind(cid)
    .fetch_all(pool)
    .await
}

/// The viewer's non-deleted enrollments in a course: `(type, limit_privileges_to_course_section)`.
pub async fn viewer_enrollment_types(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<(String, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT type, COALESCE(limit_privileges_to_course_section, false)
         FROM enrollments
         WHERE course_id = $1 AND user_id = $2 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// The viewer's non-deleted enrollments in a course:
/// `(type, limit_privileges_to_course_section, course_section_id, associated_user_id)`.
pub async fn viewer_enrollments_full(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<(String, bool, Option<i64>, Option<i64>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT type, COALESCE(limit_privileges_to_course_section, false),
                course_section_id, associated_user_id
         FROM enrollments
         WHERE course_id = $1 AND user_id = $2 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Distinct `user_id`s of non-deleted enrollments in `course_id`, optionally restricted to `section_ids`.
pub async fn visible_enrollment_user_ids(
    pool: &PgPool,
    course_id: i64,
    section_ids: Option<&[i64]>,
) -> Result<Vec<i64>, sqlx::Error> {
    match section_ids {
        Some(secs) => {
            if secs.is_empty() {
                return Ok(vec![]);
            }
            sqlx::query_scalar(
                "SELECT DISTINCT user_id FROM enrollments
                 WHERE course_id = $1 AND workflow_state <> 'deleted'
                   AND course_section_id = ANY($2)",
            )
            .bind(course_id)
            .bind(secs)
            .fetch_all(pool)
            .await
        }
        None => {
            sqlx::query_scalar(
                "SELECT DISTINCT user_id FROM enrollments
                 WHERE course_id = $1 AND workflow_state <> 'deleted'",
            )
            .bind(course_id)
            .fetch_all(pool)
            .await
        }
    }
}

/// Active `course_sections.id`s for a course.
pub async fn active_course_section_ids(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM course_sections
         WHERE course_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Active sub-assignments' `due_at`s for a checkpointed parent assignment.
pub async fn active_sub_assignment_due_ats(
    pool: &PgPool,
    parent_assignment_id: i64,
) -> Result<Vec<Option<NaiveDateTime>>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT due_at FROM assignments
         WHERE parent_assignment_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(parent_assignment_id)
    .fetch_all(pool)
    .await
}

/// `originality_reports` of submissions, by id, with whether each has an `Lti::Link`.
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct SgOriginalityRow {
    pub id: i64,
    pub submission_id: i64,
    pub attachment_id: Option<i64>,
    pub originality_score: Option<f64>,
    pub originality_report_url: Option<String>,
    pub workflow_state: String,
    pub error_message: Option<String>,
    pub submission_time: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub has_lti_link: bool,
}

pub async fn originality_reports_for_submissions(
    pool: &PgPool,
    submission_ids: &[i64],
) -> Result<Vec<SgOriginalityRow>, sqlx::Error> {
    if submission_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as::<_, SgOriginalityRow>(
        "SELECT o.id, o.submission_id, o.attachment_id, o.originality_score, o.originality_report_url,
                o.workflow_state, o.error_message, o.submission_time, o.created_at, o.updated_at,
                EXISTS (SELECT 1 FROM lti_links l
                        WHERE l.linkable_type = 'OriginalityReport' AND l.linkable_id = o.id) AS has_lti_link
         FROM originality_reports o
         WHERE o.submission_id = ANY($1)
         ORDER BY o.id",
    )
    .bind(submission_ids)
    .fetch_all(pool)
    .await
}

/// `Group.active.where(group_category_id:).exists?`
pub async fn category_has_active_groups(pool: &PgPool, group_category_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM groups WHERE group_category_id = $1 AND workflow_state <> 'deleted')",
    )
    .bind(group_category_id)
    .fetch_one(pool)
    .await
}

/// `assignment.assigned_students`: users with an active submission row.
pub async fn assigned_student_ids(pool: &PgPool, assignment_id: i64) -> Result<std::collections::HashSet<i64>, sqlx::Error> {
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM submissions WHERE assignment_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await?;
    Ok(ids.into_iter().collect())
}

/// `active_course_sections.joins(:student_enrollments).where(enrollments:
/// { user_id:, type: "StudentEnrollment" }).distinct.reorder("name")`.
pub async fn sections_with_student_enrollments(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<Vec<SgSectionRow>, sqlx::Error> {
    sqlx::query_as::<_, SgSectionRow>(
        "SELECT DISTINCT cs.id, cs.name, cs.course_id
         FROM course_sections cs
         JOIN enrollments e ON e.course_section_id = cs.id AND e.type = 'StudentEnrollment'
           AND e.workflow_state NOT IN ('deleted', 'completed', 'rejected', 'inactive')
         WHERE cs.course_id = $1 AND cs.workflow_state = 'active' AND e.user_id = ANY($2)
         ORDER BY cs.name",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// `PeerReview::SubmissionCommonService`: the assessor's completed requests on
/// the parent assignment, and their rubric assessments' `created_at`, ascending
/// (`peer_reviews_submitted_at` for an assignment with a rubric).
pub async fn completed_review_rubric_times(
    pool: &PgPool,
    parent_id: i64,
    assessor_id: i64,
) -> Result<(i64, Vec<NaiveDateTime>), sqlx::Error> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM assessment_requests ar JOIN submissions s ON s.id = ar.asset_id
         WHERE ar.workflow_state = 'completed' AND ar.assessor_id = $1 AND s.assignment_id = $2",
    )
    .bind(assessor_id)
    .bind(parent_id)
    .fetch_one(pool)
    .await?;
    let times: Vec<NaiveDateTime> = sqlx::query_scalar(
        "SELECT ra.created_at FROM assessment_requests ar JOIN submissions s ON s.id = ar.asset_id
         JOIN rubric_assessments ra ON ra.id = ar.rubric_assessment_id
         WHERE ar.workflow_state = 'completed' AND ar.assessor_id = $1 AND s.assignment_id = $2
         ORDER BY ra.created_at ASC",
    )
    .bind(assessor_id)
    .bind(parent_id)
    .fetch_all(pool)
    .await?;
    Ok((count, times))
}

/// `PeerReview::SubmissionCommonService`: completed peer review count and
/// earliest comment time per completed request when the parent has no rubric.
pub async fn completed_review_comment_times(
    pool: &PgPool,
    parent_id: i64,
    assessor_id: i64,
) -> Result<(i64, Vec<NaiveDateTime>), sqlx::Error> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM assessment_requests ar JOIN submissions s ON s.id = ar.asset_id
         WHERE ar.workflow_state = 'completed' AND ar.assessor_id = $1 AND s.assignment_id = $2",
    )
    .bind(assessor_id)
    .bind(parent_id)
    .fetch_one(pool)
    .await?;
    let times: Vec<NaiveDateTime> = sqlx::query_scalar(
        "SELECT MIN(sc.created_at)
         FROM assessment_requests ar
         JOIN submissions s ON s.id = ar.asset_id
         JOIN submission_comments sc ON sc.submission_id = s.id AND sc.author_id = ar.assessor_id
         WHERE ar.workflow_state = 'completed' AND ar.assessor_id = $1 AND s.assignment_id = $2
         GROUP BY ar.id
         ORDER BY MIN(sc.created_at) ASC",
    )
    .bind(assessor_id)
    .bind(parent_id)
    .fetch_all(pool)
    .await?;
    Ok((count, times))
}

pub async fn update_rubric_association_summary_data(
    pool: &PgPool,
    assoc_id: i64,
    summary_data_yaml: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assoc_id).await?;
    sqlx::query("UPDATE rubric_associations SET summary_data = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(assoc_id)?)
        .bind(summary_data_yaml)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Ensure the monthly `auditor_grade_change_records_<year>_<month>` partition
/// exists (`CanvasPartman::PartitionManager#create_partition`), matching Rails'
/// `LIKE public.auditor_grade_change_records INCLUDING ALL` + `CHECK` + `INHERITS`.
pub async fn ensure_grade_change_partition(
    pool: &PgPool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let table = crate::auditors::partition("auditor_grade_change_records", now);
    let mut tx = crate::shards::begin_write(pool).await?;
    if crate::auditors::partition_exists(&mut tx, &table).await? {
        return Ok(());
    }
    let y = now.year();
    let m = now.month();
    let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    let ddl = format!(
        "CREATE TABLE IF NOT EXISTS {table} (
            LIKE auditor_grade_change_records INCLUDING ALL,
            CHECK (created_at >= TIMESTAMP '{y:04}-{m:02}-01 00:00:00'
                   AND created_at < TIMESTAMP '{ny:04}-{nm:02}-01 00:00:00')
        ) INHERITS (auditor_grade_change_records)"
    );
    sqlx::query(&ddl).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}

#[derive(Clone, Debug, FromRow)]
struct ActlRow {
    pub tool_id: Option<i64>,
    pub tool_type: String,
    pub tool_product_code: Option<String>,
    pub tool_vendor_code: Option<String>,
    pub tool_resource_type_code: Option<String>,
}

/// `AbstractAssignment#has_non_migrated_tool?` + `#tool_settings_tool_name`.
/// Returns `Ok(None)` when the assignment has no non-migrated CPF plagiarism
/// tool, or `Ok(Some(tool_name))` when `has_non_migrated_tool?` is true.
pub async fn non_migrated_plagiarism_tool_name(
    pool: &PgPool,
    assignment_id: i64,
    course_id: i64,
    account_chain: &[i64],
) -> Result<Option<String>, sqlx::Error> {
    let rows = sqlx::query_as::<_, ActlRow>(
        "SELECT tool_id, tool_type, tool_product_code, tool_vendor_code, tool_resource_type_code
         FROM assignment_configuration_tool_lookups
         WHERE assignment_id = $1
         ORDER BY id ASC",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await?;
    let Some(first) = rows.first() else {
        return Ok(None);
    };

    // Check `associated_tool_proxy` for the first lookup (`migration_started?` / `migrated?`)
    let mut proxy_id: Option<i64> = None;
    let mut proxy_name: Option<String> = None;
    let mut migration_started = false;
    if let (Some(vc), Some(pc), Some(rtc)) = (
        first.tool_vendor_code.as_deref(),
        first.tool_product_code.as_deref(),
        first.tool_resource_type_code.as_deref(),
    ) {
        let proxy: Option<(i64, Option<String>, Option<i64>)> = sqlx::query_as(
            "SELECT tp.id, tp.name, tp.migrated_to_context_external_tool_id
             FROM lti_tool_proxies tp
             JOIN lti_product_families pf ON pf.id = tp.product_family_id
             JOIN lti_resource_handlers rh ON rh.tool_proxy_id = tp.id
             WHERE pf.vendor_code = $1 AND pf.product_code = $2 AND rh.resource_type_code = $3
               AND tp.workflow_state <> 'deleted'
               AND ((tp.context_type = 'Course' AND tp.context_id = $4)
                    OR (tp.context_type = 'Account' AND tp.context_id = ANY($5)))
             ORDER BY CASE WHEN tp.context_type = 'Course' THEN 0 ELSE 1 END, tp.id ASC
             LIMIT 1",
        )
        .bind(vc)
        .bind(pc)
        .bind(rtc)
        .bind(course_id)
        .bind(account_chain)
        .fetch_optional(pool)
        .await?;
        if let Some((pid, pname, migrated_cet)) = proxy {
            proxy_id = Some(pid);
            proxy_name = pname;
            migration_started = migrated_cet.is_some();
        }
    }

    if migration_started {
        let migrated: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM lti_asset_processors
                WHERE assignment_id = $1 AND custom->>'migrated_from_cpf' = 'true'
            )",
        )
        .bind(assignment_id)
        .fetch_one(pool)
        .await?;
        if migrated {
            return Ok(None);
        }
    }

    // `tool_settings_tools = tool_settings_context_external_tools + tool_settings_message_handlers`
    if let Some(cet_row) = rows
        .iter()
        .find(|r| r.tool_type == "ContextExternalTool" && r.tool_id.is_some())
    {
        if let Some(tid) = cet_row.tool_id {
            let name: Option<String> = sqlx::query_scalar(
                "SELECT name FROM context_external_tools WHERE id = $1",
            )
            .bind(tid)
            .fetch_optional(pool)
            .await?
            .flatten();
            return Ok(Some(name.unwrap_or_default()));
        }
    }

    if let Some(mh_row) = rows.iter().find(|r| r.tool_type == "Lti::MessageHandler") {
        if migration_started {
            return Ok(Some(String::new()));
        }
        if let Some(tid) = mh_row.tool_id {
            let name: Option<String> = sqlx::query_scalar(
                "SELECT tp.name
                 FROM lti_message_handlers mh
                 JOIN lti_resource_handlers rh ON rh.id = mh.resource_handler_id
                 JOIN lti_tool_proxies tp ON tp.id = rh.tool_proxy_id
                 WHERE mh.id = $1",
            )
            .bind(tid)
            .fetch_optional(pool)
            .await?
            .flatten();
            return Ok(Some(name.unwrap_or_default()));
        }
        if proxy_id.is_some() {
            return Ok(Some(proxy_name.unwrap_or_default()));
        }
    }

    Ok(Some(String::new()))
}

pub async fn group_has_active_member(
    pool: &PgPool,
    group_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM group_memberships
            WHERE group_id = $1 AND user_id = $2
              AND workflow_state IN ('accepted', 'invited')
        )",
    )
    .bind(group_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Active member user IDs of an active group (`Group.active.where(id: group_id)`).
/// Returns `Ok(None)` if the group does not exist or is deleted.
pub async fn active_group_member_ids(
    pool: &PgPool,
    group_id: i64,
) -> Result<Option<Vec<i64>>, sqlx::Error> {
    let active: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM groups
            WHERE id = $1 AND workflow_state <> 'deleted'
        )",
    )
    .bind(group_id)
    .fetch_one(pool)
    .await?;
    if !active {
        return Ok(None);
    }
    let ids = sqlx::query_scalar(
        "SELECT user_id FROM group_memberships
         WHERE group_id = $1 AND workflow_state IN ('accepted', 'invited')",
    )
    .bind(group_id)
    .fetch_all(pool)
    .await?;
    Ok(Some(ids))
}

pub async fn group_has_active_non_moderator_member(
    pool: &PgPool,
    group_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM group_memberships
            WHERE group_id = $1
              AND workflow_state IN ('accepted', 'invited')
              AND moderator IS NOT TRUE
        )",
    )
    .bind(group_id)
    .fetch_one(pool)
    .await
}

pub async fn first_course_group_for_student(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT g.id
         FROM groups g
         JOIN group_memberships gm ON gm.group_id = g.id
         WHERE g.context_type = 'Course' AND g.context_id = $1
           AND g.workflow_state <> 'deleted'
           AND gm.user_id = $2
           AND gm.workflow_state IN ('accepted', 'invited')
         ORDER BY g.id ASC
         LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn first_course_group_with_students(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT g.id
         FROM groups g
         WHERE g.context_type = 'Course' AND g.context_id = $1
           AND g.workflow_state <> 'deleted'
           AND EXISTS(
               SELECT 1 FROM group_memberships gm
               WHERE gm.group_id = g.id
                 AND gm.workflow_state IN ('accepted', 'invited')
                 AND gm.moderator IS NOT TRUE
           )
         ORDER BY g.id ASC
         LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_submission_user_by_anonymous_id(
    pool: &PgPool,
    assignment_id: i64,
    anonymous_id: &str,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT user_id FROM submissions
         WHERE assignment_id = $1 AND anonymous_id = $2
         LIMIT 1",
    )
    .bind(assignment_id)
    .bind(anonymous_id)
    .fetch_optional(pool)
    .await
}

/// `PeerReview::SubmissionUpdaterService#call` after deleting a completed
/// `AssessmentRequest` linked to a `PeerReviewSubAssignment`.
pub async fn update_peer_review_submission_after_destroy(
    pool: &PgPool,
    pr_sub_id: i64,
    assessor_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let parent_row: Option<(i64, Option<i32>, bool, i64)> = sqlx::query_as(
        "SELECT parent.id, parent.peer_review_count,
                EXISTS(
                    SELECT 1 FROM rubric_associations ra
                    WHERE ra.association_type = 'Assignment'
                      AND ra.association_id = parent.id
                      AND ra.workflow_state = 'active'
                ) AS has_rubric,
                parent.context_id
         FROM assignments pr
         JOIN assignments parent ON parent.id = pr.parent_assignment_id
         WHERE pr.id = $1 AND pr.workflow_state <> 'deleted'",
    )
    .bind(pr_sub_id)
    .fetch_optional(pool)
    .await?;
    let Some((parent_id, peer_review_count, has_rubric, course_id)) = parent_row else {
        return Ok(());
    };
    let assessor_active: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM enrollments
            WHERE course_id = $1 AND user_id = $2
              AND type = 'StudentEnrollment'
              AND workflow_state = 'active'
        )",
    )
    .bind(course_id)
    .bind(assessor_id)
    .fetch_one(pool)
    .await?;
    if !assessor_active {
        return Ok(());
    }
    let pr_sub: Option<(i64, String, Option<NaiveDateTime>)> = sqlx::query_as(
        "SELECT id, workflow_state, submitted_at
         FROM submissions
         WHERE assignment_id = $1 AND user_id = $2 AND workflow_state <> 'deleted'
         LIMIT 1",
    )
    .bind(pr_sub_id)
    .bind(assessor_id)
    .fetch_optional(pool)
    .await?;
    let Some((sub_id, wf, cur_submitted_at)) = pr_sub else {
        return Ok(());
    };
    if wf == "unsubmitted" {
        return Ok(());
    }
    let required = i64::from(peer_review_count.unwrap_or(0));
    let (completed_count, times) = if has_rubric {
        completed_review_rubric_times(pool, parent_id, assessor_id).await?
    } else {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM assessment_requests ar
             JOIN submissions s ON s.id = ar.asset_id
             WHERE ar.workflow_state = 'completed' AND ar.assessor_id = $1 AND s.assignment_id = $2",
        )
        .bind(assessor_id)
        .bind(parent_id)
        .fetch_one(pool)
        .await?;
        let ts: Vec<NaiveDateTime> = sqlx::query_scalar(
            "SELECT MIN(sc.created_at)
             FROM assessment_requests ar
             JOIN submissions s ON s.id = ar.asset_id
             JOIN submission_comments sc ON sc.submission_id = s.id AND sc.author_id = ar.assessor_id
             WHERE ar.workflow_state = 'completed' AND ar.assessor_id = $1 AND s.assignment_id = $2
             GROUP BY ar.id
             ORDER BY MIN(sc.created_at) ASC",
        )
        .bind(assessor_id)
        .bind(parent_id)
        .fetch_all(pool)
        .await?;
        (count, ts)
    };
    if completed_count < required {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, pr_sub_id).await?; let __r = sqlx::query(
            "UPDATE submissions
             SET workflow_state = 'unsubmitted', submitted_at = NULL, submission_type = NULL, updated_at = $2
             WHERE id = $1",
        )
        .bind(sub_id)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
    } else if required > 0 {
        if let Some(correct_ts) = times.iter().take(required as usize).max().copied() {
            if cur_submitted_at != Some(correct_ts) {
                { let mut scope = crate::shards::WriteScope::for_parent(pool, pr_sub_id).await?; let __r = sqlx::query(
                    "UPDATE submissions SET submitted_at = $2, updated_at = $3 WHERE id = $1",
                )
                .bind(sub_id)
                .bind(correct_ts)
                .bind(now)
                .execute(&mut *scope.tx)
                .await?; scope.tx.commit().await?; __r };
            }
        }
    }
    Ok(())
}

pub async fn learning_outcome_result_versions(
    pool: &PgPool,
    lor_id: i64,
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(yaml, '') FROM versions \
         WHERE versionable_type = 'LearningOutcomeResult' AND versionable_id = $1 \
         ORDER BY created_at DESC, id DESC",
    )
    .bind(lor_id)
    .fetch_all(pool)
    .await
}

pub async fn update_version_yaml(
    pool: &PgPool,
    version_id: i64,
    yaml: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, version_id).await?;
    sqlx::query("UPDATE versions SET yaml = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(version_id)?)
        .bind(yaml)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn find_conflicting_assignment_lor_id(
    pool: &PgPool,
    assignment_id: i64,
    learning_outcome_id: i64,
    user_id: i64,
    rubric_association_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT lor.id
         FROM learning_outcome_results lor
         INNER JOIN content_tags ct ON ct.id = lor.content_tag_id
         WHERE lor.learning_outcome_id = $1
           AND lor.user_id = $2
           AND lor.workflow_state <> 'deleted'
           AND lor.associated_asset_type IS NULL
           AND lor.associated_asset_id IS NULL
           AND ct.content_type = 'Assignment'
           AND ct.content_id = $3
           AND (lor.association_type IS DISTINCT FROM 'RubricAssociation'
                OR lor.association_id IS DISTINCT FROM $4)
         ORDER BY lor.id
         LIMIT 1",
    )
    .bind(learning_outcome_id)
    .bind(user_id)
    .bind(assignment_id)
    .bind(rubric_association_id)
    .fetch_optional(pool)
    .await
}

pub async fn update_conflicting_lor_score(
    pool: &PgPool,
    lor_id: i64,
    score: Option<f64>,
    possible: Option<f64>,
    percent: Option<f64>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, lor_id).await?;
    sqlx::query(
        "UPDATE learning_outcome_results \
         SET score = $2, possible = $3, percent = $4, updated_at = $5 \
         WHERE id = $1",
    )
    .bind(scope.stored(lor_id)?)
    .bind(score)
    .bind(possible)
    .bind(percent)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn insert_deleted_rubric_outcome_result(
    pool: &PgPool,
    r: &RubricOutcomeResultInput<'_>,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, r.context_id).await?;
    let __res = {
    let context_code = format!("{}_{}", r.context_type.to_lowercase(), r.context_id);
    sqlx::query_scalar(
        "INSERT INTO learning_outcome_results (
             content_tag_id, learning_outcome_id, user_id, user_uuid, title,
             context_id, context_type, context_code,
             association_id, association_type, artifact_id, artifact_type,
             score, possible, percent, mastery,
             original_score, original_possible, original_mastery,
             attempt, submitted_at, assessed_at, hide_points, hidden,
             workflow_state, root_account_id, created_at, updated_at
         ) VALUES (
             $1, $2, $3, $4, $5,
             $6, $7, $8,
             $9, 'RubricAssociation', $10, 'RubricAssessment',
             $11, $12, $13, $14,
             $11, $12, $14,
             $15, $16, $17, $18, $19,
             'deleted', $20, $21, $21
         ) RETURNING id",
    )
    .bind(scope.stored(r.content_tag_id)?)
    .bind(scope.stored(r.learning_outcome_id)?)
    .bind(scope.stored(r.user_id)?)
    .bind(r.user_uuid)
    .bind(r.title)
    .bind(scope.stored(r.context_id)?)
    .bind(r.context_type)
    .bind(&context_code)
    .bind(scope.stored(r.association_id)?)
    .bind(scope.stored(r.artifact_id)?)
    .bind(r.score)
    .bind(r.possible)
    .bind(r.percent)
    .bind(r.mastery)
    .bind(r.attempt)
    .bind(r.submitted_at)
    .bind(r.assessed_at)
    .bind(r.hide_points)
    .bind(r.hidden)
    .bind(scope.stored(r.root_account_id)?)
    .bind(r.now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    let __res = scope.returned(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn set_submissions_graded_anonymously(
    pool: &PgPool,
    submission_ids: &[i64],
    val: bool,
) -> Result<(), sqlx::Error> {
    if submission_ids.is_empty() {
        return Ok(());
    }

    let mut scope = crate::shards::WriteScope::for_any(pool, submission_ids).await?;    sqlx::query("UPDATE submissions SET graded_anonymously = $2 WHERE id = ANY($1)")
        .bind(scope.stored_slice(submission_ids)?)
        .bind(val)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}
