//! Database row types and queries for the `quizzes` route group.
//!
//! Reads and writes quiz tables (`quizzes`, `quiz_groups`, `quiz_questions`,
//! `quiz_submissions`, `quiz_submission_events`, `quiz_statistics`,
//! `assessment_question_banks`, `assessment_questions`) and reads supporting
//! core tables without modifying other groups' db files.

use crate::civil_date::WideTime;
use std::collections::{HashMap, HashSet};

use chrono::{NaiveDateTime, Timelike};
use sqlx::{FromRow, PgPool};

/// Full row from `public.quizzes`.
#[derive(Debug, Clone, FromRow)]
pub struct QuizRow {
    pub id: i64,
    pub title: Option<String>,
    pub description: Option<String>,
    pub quiz_data: Option<String>,
    pub points_possible: Option<f64>,
    pub context_id: i64,
    pub context_type: String,
    pub assignment_id: Option<i64>,
    pub workflow_state: String,
    pub shuffle_answers: bool,
    pub show_correct_answers: bool,
    pub time_limit: Option<i32>,
    pub allowed_attempts: Option<i32>,
    pub scoring_policy: Option<String>,
    pub quiz_type: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub lock_at: Option<WideTime>,
    pub unlock_at: Option<WideTime>,
    pub deleted_at: Option<NaiveDateTime>,
    pub could_be_locked: bool,
    pub cloned_item_id: Option<i64>,
    pub access_code: Option<String>,
    pub migration_id: Option<String>,
    pub unpublished_question_count: Option<i32>,
    pub due_at: Option<WideTime>,
    pub question_count: Option<i32>,
    pub last_assignment_id: Option<i64>,
    pub published_at: Option<NaiveDateTime>,
    pub last_edited_at: Option<NaiveDateTime>,
    pub anonymous_submissions: bool,
    pub assignment_group_id: Option<i64>,
    pub hide_results: Option<String>,
    pub ip_filter: Option<String>,
    pub require_lockdown_browser: bool,
    pub require_lockdown_browser_for_results: bool,
    pub one_question_at_a_time: bool,
    pub cant_go_back: bool,
    pub show_correct_answers_at: Option<WideTime>,
    pub hide_correct_answers_at: Option<WideTime>,
    pub require_lockdown_browser_monitor: bool,
    pub lockdown_browser_monitor_data: Option<String>,
    pub only_visible_to_overrides: bool,
    pub one_time_results: bool,
    pub show_correct_answers_last_attempt: bool,
    pub root_account_id: Option<i64>,
    pub disable_timer_autosubmission: bool,
}

impl QuizRow {
    pub fn is_published(&self) -> bool {
        self.workflow_state == "available"
    }

    pub fn is_deleted(&self) -> bool {
        self.workflow_state == "deleted"
    }

    pub fn is_survey(&self) -> bool {
        matches!(self.quiz_type.as_deref(), Some("survey" | "graded_survey"))
    }

    pub fn is_graded_survey(&self) -> bool {
        self.quiz_type.as_deref() == Some("graded_survey")
    }

    pub fn is_assignment(&self) -> bool {
        self.quiz_type.as_deref() == Some("assignment")
    }

    pub fn is_graded(&self) -> bool {
        matches!(
            self.quiz_type.as_deref(),
            Some("assignment" | "graded_survey")
        )
    }

    pub fn available_question_count(&self) -> i32 {
        if self.is_published() {
            self.question_count.unwrap_or(0)
        } else {
            self.unpublished_question_count.unwrap_or(0)
        }
    }
}

const QUIZ_COLS: &str = "\
    id, title, description, quiz_data, points_possible, context_id, context_type, \
    assignment_id, workflow_state, shuffle_answers, show_correct_answers, time_limit, \
    allowed_attempts, scoring_policy, quiz_type, created_at, updated_at, lock_at, \
    unlock_at, deleted_at, could_be_locked, cloned_item_id, access_code, migration_id, \
    unpublished_question_count, due_at, question_count, last_assignment_id, published_at, \
    last_edited_at, anonymous_submissions, assignment_group_id, hide_results, ip_filter, \
    require_lockdown_browser, require_lockdown_browser_for_results, one_question_at_a_time, \
    cant_go_back, show_correct_answers_at, hide_correct_answers_at, \
    require_lockdown_browser_monitor, lockdown_browser_monitor_data, \
    only_visible_to_overrides, one_time_results, show_correct_answers_last_attempt, \
    root_account_id, disable_timer_autosubmission";

/// `@context.quizzes.find(id)` — includes deleted quizzes (matches Rails `require_quiz`).
pub async fn find_course_quiz(
    pool: &PgPool,
    course_id: i64,
    quiz_id: i64,
) -> Result<Option<QuizRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {QUIZ_COLS} FROM quizzes \
         WHERE id = $1 AND context_id = $2 AND context_type = 'Course'"
    );
    sqlx::query_as(&sql)
        .bind(quiz_id)
        .bind(course_id)
        .fetch_optional(pool)
        .await
}

/// `Quizzes::Quiz.find(id)` (used when quiz is resolved from a quiz_submission).
pub async fn find_quiz_by_id(pool: &PgPool, quiz_id: i64) -> Result<Option<QuizRow>, sqlx::Error> {
    let sql = format!("SELECT {QUIZ_COLS} FROM quizzes WHERE id = $1");
    sqlx::query_as(&sql)
        .bind(quiz_id)
        .fetch_optional(pool)
        .await
}

/// Active quizzes in a course, optionally filtered to available-only and/or search_term and/or ids.
pub async fn list_course_quizzes(
    pool: &PgPool,
    course_id: i64,
    only_available: bool,
    search_term: Option<&str>,
    ids: Option<&[i64]>,
) -> Result<Vec<QuizRow>, sqlx::Error> {
    let mut sql = format!(
        "SELECT {QUIZ_COLS} FROM quizzes \
         WHERE context_id = $1 AND context_type = 'Course' AND workflow_state <> 'deleted'"
    );
    if only_available {
        sql.push_str(" AND workflow_state = 'available'");
    }
    if search_term.is_some() {
        sql.push_str(" AND LOWER(COALESCE(title, '')) LIKE $2");
    }
    if ids.is_some() {
        let param_idx = if search_term.is_some() { 3 } else { 2 };
        sql.push_str(&format!(" AND id = ANY(${param_idx})"));
    }
    sql.push_str(" ORDER BY lock_at ASC, title ASC, id ASC");

    let mut q = sqlx::query_as::<_, QuizRow>(&sql).bind(course_id);
    if let Some(term) = search_term {
        let escaped = escape_like(&term.to_lowercase());
        q = q.bind(format!("%{escaped}%"));
    }
    if let Some(id_list) = ids {
        q = q.bind(id_list);
    }
    q.fetch_all(pool).await
}

fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// `Quizzes::Quiz.mark_quiz_edited(quiz_id)`
pub async fn mark_quiz_edited(
    pool: &PgPool,
    quiz_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?;
    sqlx::query(
        "UPDATE quizzes SET last_edited_at = $2, updated_at = $2 WHERE id = $1",
    )
    .bind(scope.stored(quiz_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// The version a submission was taken against, for the pending-review warning.
pub async fn quiz_version_yaml(
    pool: &PgPool,
    quiz_id: i64,
    number: i32,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT yaml FROM versions WHERE versionable_type = 'Quizzes::Quiz' \
         AND versionable_id = $1 AND number = $2 LIMIT 1",
    )
    .bind(quiz_id)
    .bind(number)
    .fetch_optional(pool)
    .await
}

pub async fn insert_quiz_version(
    pool: &PgPool,
    quiz_id: i64,
    yaml_body: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?;
    let __res = {
    sqlx::query(
        &format!(
        "INSERT INTO {table} (versionable_id, versionable_type, number, yaml, created_at) \
         VALUES ($1, 'Quizzes::Quiz', \
                 COALESCE((SELECT MAX(number) FROM versions \
                           WHERE versionable_id = $1 AND versionable_type = 'Quizzes::Quiz'), 0) + 1, \
                 $2, $3)",
        table = crate::assignment_versions::versions_table(quiz_id),
    ),
    )
    .bind(scope.stored(quiz_id)?)
    .bind(yaml_body)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Soft-delete a quiz (`workflow_state = 'deleted'`, `deleted_at = now`), its
/// `after_save :touch_context` and version. `leading`: the attributes the
/// caller's Rails object had loaded first, which lead the version yaml.
pub async fn soft_delete_quiz(
    pool: &PgPool,
    quiz_id: i64,
    now: NaiveDateTime,
    leading: &[&str],
) -> Result<(), sqlx::Error> {
    let before = crate::quiz_versions::snapshot(pool, quiz_id).await?;
    { let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?; let __r = sqlx::query(
        "UPDATE quizzes \
         SET workflow_state = 'deleted', deleted_at = $2, updated_at = $2 \
         WHERE id = $1",
    )
    .bind(scope.stored(quiz_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };
    crate::quiz_versions::after_save_leading(pool, Some(&before), quiz_id, now, leading).await?;
    { let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?; let __r = sqlx::query(
        "UPDATE courses SET updated_at = $2 \
         WHERE id = (SELECT context_id FROM quizzes WHERE id = $1 AND context_type = 'Course')",
    )
    .bind(scope.stored(quiz_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };
    Ok(())
}

/// ContentTag.delete_for on a quiz or its linked assignment.
pub async fn quiz_delete_for_tags(
    pool: &PgPool,
    kind: &str, id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    // ContentTag.delete_for enumerates the content side before the context
    // side. UNION ALL keeps both callbacks if a tag is on both sides.
    sqlx::query_scalar(
        "SELECT id FROM (
           SELECT 1 AS side, id FROM content_tags
           WHERE content_type=$2 AND content_id=$1
           UNION ALL
           SELECT 2, id FROM content_tags
           WHERE context_type=$2 AND context_id=$1
         ) t ORDER BY side, id",
    ).bind(id).bind(kind).fetch_all(pool).await
}

/// Row from `public.quiz_groups`.
#[derive(Debug, Clone, FromRow)]
pub struct QuizGroupRow {
    pub id: i64,
    pub quiz_id: i64,
    pub name: Option<String>,
    pub pick_count: Option<i32>,
    pub question_points: Option<f64>,
    pub position: Option<i32>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub migration_id: Option<String>,
    pub assessment_question_bank_id: Option<i64>,
    pub root_account_id: Option<i64>,
}

const GROUP_COLS: &str = "\
    id, quiz_id, name, pick_count, question_points, position, \
    created_at, updated_at, migration_id, assessment_question_bank_id, root_account_id";

pub async fn list_quiz_groups(
    pool: &PgPool,
    quiz_id: i64,
) -> Result<Vec<QuizGroupRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {GROUP_COLS} FROM quiz_groups WHERE quiz_id = $1 ORDER BY position ASC NULLS LAST, id ASC"
    );
    sqlx::query_as(&sql).bind(quiz_id).fetch_all(pool).await
}

pub async fn find_quiz_group(
    pool: &PgPool,
    quiz_id: i64,
    group_id: i64,
) -> Result<Option<QuizGroupRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {GROUP_COLS} FROM quiz_groups WHERE id = $1 AND quiz_id = $2"
    );
    sqlx::query_as(&sql)
        .bind(group_id)
        .bind(quiz_id)
        .fetch_optional(pool)
        .await
}

pub async fn root_entries_max_position(pool: &PgPool, quiz_id: i64) -> Result<i32, sqlx::Error> {
    let q_max: Option<i32> = sqlx::query_scalar(
        "SELECT MAX(position) FROM quiz_questions \
         WHERE quiz_id = $1 AND quiz_group_id IS NULL \
           AND (workflow_state = 'active' OR workflow_state IS NULL)",
    )
    .bind(quiz_id)
    .fetch_one(pool)
    .await?;
    let g_max: Option<i32> = sqlx::query_scalar(
        "SELECT MAX(position) FROM quiz_groups WHERE quiz_id = $1",
    )
    .bind(quiz_id)
    .fetch_one(pool)
    .await?;
    Ok(q_max.unwrap_or(0).max(g_max.unwrap_or(0)))
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_quiz_group(
    pool: &PgPool,
    quiz_id: i64,
    name: Option<&str>,
    pick_count: Option<i32>,
    question_points: Option<f64>,
    position: i32,
    assessment_question_bank_id: Option<i64>,
    root_account_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<QuizGroupRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id.unwrap_or(0)).await?;
    let mut __res: QuizGroupRow = {
    let sql = format!(
        "INSERT INTO quiz_groups \
         (quiz_id, name, pick_count, question_points, position, \
          assessment_question_bank_id, root_account_id, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $8) \
         RETURNING {GROUP_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(scope.stored(quiz_id)?)
        .bind(name)
        .bind(pick_count)
        .bind(question_points)
        .bind(position)
        .bind(scope.stored_opt(assessment_question_bank_id)?)
        .bind(scope.stored_opt(root_account_id)?)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.quiz_id = scope.returned(__res.quiz_id)?;
    __res.assessment_question_bank_id = scope.returned_opt(__res.assessment_question_bank_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn update_quiz_group(
    pool: &PgPool,
    group_id: i64,
    name: Option<&str>,
    pick_count: Option<i32>,
    question_points: Option<f64>,
    now: NaiveDateTime,
) -> Result<QuizGroupRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, group_id).await?;
    let mut __res: QuizGroupRow = {
    let sql = format!(
        "UPDATE quiz_groups \
         SET name = $2, pick_count = $3, question_points = $4, updated_at = $5 \
         WHERE id = $1 \
         RETURNING {GROUP_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(scope.stored(group_id)?)
        .bind(name)
        .bind(pick_count)
        .bind(question_points)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.quiz_id = scope.returned(__res.quiz_id)?;
    __res.assessment_question_bank_id = scope.returned_opt(__res.assessment_question_bank_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn delete_quiz_group(pool: &PgPool, group_id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, group_id).await?;
    sqlx::query("DELETE FROM quiz_groups WHERE id = $1")
        .bind(scope.stored(group_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn update_quiz_group_positions(
    pool: &PgPool,
    updates: &[(i64, i32)],
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, updates.first().map(|x| x.0).unwrap_or(0)).await?;
    for &(id, pos) in updates {
        sqlx::query("UPDATE quiz_groups SET position = $2 WHERE id = $1")
            .bind(id)
            .bind(pos)
            .execute(&mut *scope.tx)
            .await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

pub async fn count_active_questions_in_group(
    pool: &PgPool,
    group_id: i64,
) -> Result<i64, sqlx::Error> {
    let cnt: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM quiz_questions \
         WHERE quiz_group_id = $1 AND (workflow_state = 'active' OR workflow_state IS NULL)",
    )
    .bind(group_id)
    .fetch_one(pool)
    .await?;
    Ok(cnt)
}

pub async fn count_active_questions_in_bank(
    pool: &PgPool,
    bank_id: i64,
) -> Result<i64, sqlx::Error> {
    let cnt: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM assessment_questions \
         WHERE assessment_question_bank_id = $1 AND workflow_state = 'active'",
    )
    .bind(bank_id)
    .fetch_one(pool)
    .await?;
    Ok(cnt)
}

/// Row from `public.quiz_questions`.
#[derive(Debug, Clone, FromRow)]
pub struct QuizQuestionRow {
    pub id: i64,
    pub quiz_id: Option<i64>,
    pub quiz_group_id: Option<i64>,
    pub assessment_question_id: Option<i64>,
    pub question_data: Option<String>,
    pub assessment_question_version: Option<i32>,
    pub position: Option<i32>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub migration_id: Option<String>,
    pub workflow_state: Option<String>,
    pub duplicate_index: Option<i32>,
    pub root_account_id: Option<i64>,
}

const QUESTION_COLS: &str = "\
    id, quiz_id, quiz_group_id, assessment_question_id, question_data, \
    assessment_question_version, position, created_at, updated_at, \
    migration_id, workflow_state, duplicate_index, root_account_id";

/// `@quiz.active_quiz_questions.order(:id)` (`ORDER BY position ASC, id ASC`).
pub async fn list_active_quiz_questions(
    pool: &PgPool,
    quiz_id: i64,
) -> Result<Vec<QuizQuestionRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {QUESTION_COLS} FROM quiz_questions \
         WHERE quiz_id = $1 AND (workflow_state = 'active' OR workflow_state IS NULL) \
         ORDER BY position ASC NULLS LAST, id ASC"
    );
    sqlx::query_as(&sql).bind(quiz_id).fetch_all(pool).await
}

pub async fn find_active_quiz_question(
    pool: &PgPool,
    quiz_id: i64,
    question_id: i64,
) -> Result<Option<QuizQuestionRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {QUESTION_COLS} FROM quiz_questions \
         WHERE id = $1 AND quiz_id = $2 \
           AND (workflow_state = 'active' OR workflow_state IS NULL)"
    );
    sqlx::query_as(&sql)
        .bind(question_id)
        .bind(quiz_id)
        .fetch_optional(pool)
        .await
}

pub async fn find_quiz_question_any_state(
    pool: &PgPool,
    quiz_id: i64,
    question_id: i64,
) -> Result<Option<QuizQuestionRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {QUESTION_COLS} FROM quiz_questions \
         WHERE id = $1 AND quiz_id = $2"
    );
    sqlx::query_as(&sql)
        .bind(question_id)
        .bind(quiz_id)
        .fetch_optional(pool)
        .await
}

pub async fn list_quiz_questions_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<QuizQuestionRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!(
        "SELECT {QUESTION_COLS} FROM quiz_questions WHERE id = ANY($1) ORDER BY id ASC"
    );
    sqlx::query_as(&sql).bind(ids).fetch_all(pool).await
}

pub async fn update_quiz_question_positions(
    pool: &PgPool,
    updates: &[(i64, i32)],
    quiz_group_id: Option<i64>,
) -> Result<(), sqlx::Error> {
    let parent = quiz_group_id.or_else(|| updates.first().map(|(id, _)| *id)).unwrap_or(0);
    let mut scope = crate::shards::WriteScope::for_parent(pool, parent).await?;
    for &(id, pos) in updates {
        sqlx::query(
            "UPDATE quiz_questions SET quiz_group_id = $2, position = $3 WHERE id = $1",
        )
        .bind(scope.stored(id)?)
        .bind(scope.stored_opt(quiz_group_id)?)
        .bind(pos)
        .execute(&mut *scope.tx)
        .await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

pub async fn soft_delete_quiz_question(
    pool: &PgPool,
    question_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, question_id).await?;
    sqlx::query(
        "UPDATE quiz_questions SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1",
    )
    .bind(scope.stored(question_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn soft_delete_quiz_questions_in_group(
    pool: &PgPool,
    group_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, group_id).await?;
    sqlx::query(
        "UPDATE quiz_questions SET workflow_state = 'deleted', updated_at = $2 \
         WHERE quiz_group_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(scope.stored(group_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Map `assessment_question_id -> assessment_question_bank_id` for `ams_add_question_bank_to_quiz_question`.
pub async fn assessment_question_bank_ids(
    pool: &PgPool,
    aq_ids: &[i64],
) -> Result<HashMap<i64, i64>, sqlx::Error> {
    if aq_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, Option<i64>)> = sqlx::query_as(
        "SELECT id, assessment_question_bank_id FROM assessment_questions WHERE id = ANY($1)",
    )
    .bind(aq_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, bid)| bid.map(|b| (id, b)))
        .collect())
}

/// Fetch `question_data` YAML strings for all assessment questions in a bank (for `Quiz#question_types`).
pub async fn bank_assessment_question_data(
    pool: &PgPool,
    bank_id: i64,
) -> Result<Vec<Option<String>>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT question_data FROM assessment_questions \
         WHERE assessment_question_bank_id = $1",
    )
    .bind(bank_id)
    .fetch_all(pool)
    .await
}

/// Row from `public.quiz_submissions`.
#[derive(Debug, Clone, FromRow)]
pub struct QuizSubmissionRow {
    pub id: i64,
    pub quiz_id: i64,
    pub quiz_version: Option<i32>,
    pub user_id: Option<i64>,
    pub submission_data: Option<String>,
    pub submission_id: Option<i64>,
    pub score: Option<f64>,
    pub kept_score: Option<f64>,
    pub quiz_data: Option<String>,
    pub started_at: Option<NaiveDateTime>,
    pub end_at: Option<WideTime>,
    pub finished_at: Option<WideTime>,
    pub attempt: Option<i32>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub fudge_points: Option<f64>,
    pub quiz_points_possible: Option<f64>,
    pub extra_attempts: Option<i32>,
    pub temporary_user_code: Option<String>,
    pub extra_time: Option<i32>,
    pub manually_unlocked: Option<bool>,
    pub manually_scored: Option<bool>,
    pub validation_token: Option<String>,
    pub score_before_regrade: Option<f64>,
    pub was_preview: Option<bool>,
    pub has_seen_results: Option<bool>,
    pub question_references_fixed: Option<bool>,
    pub root_account_id: Option<i64>,
}

impl QuizSubmissionRow {
    pub fn is_completed(&self) -> bool {
        matches!(self.workflow_state.as_str(), "complete" | "pending_review")
    }

    pub fn is_untaken(&self) -> bool {
        self.workflow_state == "untaken"
    }

    pub fn is_preview(&self) -> bool {
        self.workflow_state == "preview"
    }

    pub fn is_settings_only(&self) -> bool {
        self.workflow_state == "settings_only"
    }
}

const QS_COLS: &str = "\
    id, quiz_id, quiz_version, user_id, submission_data, submission_id, \
    score, kept_score, quiz_data, started_at, end_at, finished_at, attempt, \
    workflow_state, created_at, updated_at, fudge_points, quiz_points_possible, \
    extra_attempts, temporary_user_code, extra_time, manually_unlocked, \
    manually_scored, validation_token, score_before_regrade, was_preview, \
    has_seen_results, question_references_fixed, root_account_id";

pub async fn find_quiz_submission(
    pool: &PgPool,
    quiz_id: Option<i64>,
    id: i64,
    exclude_settings_only: bool,
) -> Result<Option<QuizSubmissionRow>, sqlx::Error> {
    let mut sql = format!("SELECT {QS_COLS} FROM quiz_submissions WHERE id = $1");
    if quiz_id.is_some() {
        sql.push_str(" AND quiz_id = $2");
    }
    if exclude_settings_only {
        sql.push_str(" AND workflow_state <> 'settings_only'");
    }
    let mut q = sqlx::query_as::<_, QuizSubmissionRow>(&sql).bind(id);
    if let Some(qid) = quiz_id {
        q = q.bind(qid);
    }
    q.fetch_optional(pool).await
}

/// `quiz.quiz_submissions.where(id: ids)`: no ORDER BY and `IN (...)`, matching
/// Rails' SQL so Postgres picks the same scan order.
pub async fn quiz_submissions_by_ids(
    pool: &PgPool,
    quiz_id: i64,
    ids: &[i64],
) -> Result<Vec<QuizSubmissionRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let placeholders: Vec<String> = (0..ids.len()).map(|i| format!("${}", i + 2)).collect();
    let sql = format!(
        "SELECT {QS_COLS} FROM quiz_submissions WHERE quiz_id = $1 AND id IN ({})",
        placeholders.join(", ")
    );
    let mut q = sqlx::query_as(&sql).bind(quiz_id);
    for &id in ids {
        q = q.bind(id);
    }
    q.fetch_all(pool).await
}

/// `course.enrollments.for_user(user).active_by_date.maximum("enrollment_states.state_valid_until")`:
/// fallback end_at in `Quizzes::Quiz#build_submission_end_at(..., with_time_limit: false)`.
pub async fn course_user_active_enrollment_valid_until(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<WideTime>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT MAX(es.state_valid_until) \
         FROM enrollments e \
         INNER JOIN enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_id = $1 AND e.user_id = $2 AND es.state = 'active'",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn find_quiz_submission_for_user(
    pool: &PgPool,
    quiz_id: i64,
    user_id: i64,
    exclude_settings_only: bool,
) -> Result<Option<QuizSubmissionRow>, sqlx::Error> {
    let mut sql = format!(
        "SELECT {QS_COLS} FROM quiz_submissions WHERE quiz_id = $1 AND user_id = $2"
    );
    if exclude_settings_only {
        sql.push_str(" AND workflow_state <> 'settings_only'");
    }
    sql.push_str(" ORDER BY id ASC LIMIT 1");
    sqlx::query_as(&sql)
        .bind(quiz_id)
        .bind(user_id)
        .fetch_optional(pool)
        .await
}

pub async fn list_quiz_submissions_for_users(
    pool: &PgPool,
    quiz_id: i64,
    user_ids: &[i64],
) -> Result<Vec<QuizSubmissionRow>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!(
        "SELECT {QS_COLS} FROM quiz_submissions \
         WHERE quiz_id = $1 AND user_id = ANY($2) ORDER BY id ASC"
    );
    sqlx::query_as(&sql)
        .bind(quiz_id)
        .bind(user_ids)
        .fetch_all(pool)
        .await
}

pub async fn list_outstanding_quiz_submissions(
    pool: &PgPool,
    quiz_id: i64,
    now: NaiveDateTime,
) -> Result<Vec<QuizSubmissionRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {QS_COLS} FROM quiz_submissions \
         WHERE quiz_id = $1 \
           AND ((workflow_state = 'untaken' AND end_at < $2) \
             OR (workflow_state = 'completed' AND submission_data IS NOT NULL)) \
         ORDER BY id ASC"
    );
    sqlx::query_as(&sql)
        .bind(quiz_id)
        .bind(now)
        .fetch_all(pool)
        .await
}

pub async fn quiz_has_student_submissions(
    pool: &PgPool,
    quiz_id: i64,
) -> Result<bool, sqlx::Error> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM quiz_submissions \
           WHERE quiz_id = $1 AND workflow_state <> 'settings_only' AND user_id IS NOT NULL \
         )",
    )
    .bind(quiz_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

pub async fn quiz_ids_with_student_submissions(
    pool: &PgPool,
    quiz_ids: &[i64],
) -> Result<HashSet<i64>, sqlx::Error> {
    if quiz_ids.is_empty() {
        return Ok(HashSet::new());
    }
    let rows: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT quiz_id FROM quiz_submissions \
         WHERE quiz_id = ANY($1) AND workflow_state <> 'settings_only' AND user_id IS NOT NULL",
    )
    .bind(quiz_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

pub async fn update_quiz_submission_data(
    pool: &PgPool,
    id: i64,
    user_id: Option<i64>,
    submission_data_yaml: &str,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    // `update_all(user_id:)` binds the reader's value, relative to the
    // request (login) shard, untranslated: a login user's local id lands
    // as is on a remote shard.
    sqlx::query(
        "UPDATE quiz_submissions \
         SET user_id = $2, submission_data = $3 \
         WHERE id = $1 AND workflow_state NOT IN ('complete', 'pending_review')",
    )
    .bind(scope.stored(id)?)
    .bind(user_id)
    .bind(submission_data_yaml)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn upsert_quiz_extension_submission(
    pool: &PgPool,
    quiz_id: i64,
    user_id: i64,
    quiz_points_possible: Option<f64>,
    root_account_id: Option<i64>,
    validation_token: &str,
    extra_attempts: Option<i32>,
    extra_time: Option<i32>,
    manually_unlocked: Option<bool>,
    end_at: Option<WideTime>,
    submission_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<QuizSubmissionRow, sqlx::Error> {
    // `update_assignment_submission` links the assignment submission on save

    let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?;
    let local_quiz_id = scope.stored(quiz_id)?;
    let local_user_id = scope.stored(user_id)?;
    let local_root_account_id = scope.stored_opt(root_account_id)?;
    let map_row = |mut r: QuizSubmissionRow, s: &crate::shards::WriteScope| -> Result<QuizSubmissionRow, sqlx::Error> {
        r.id = s.returned(r.id)?;
        r.quiz_id = s.returned(r.quiz_id)?;
        r.user_id = s.returned_opt(r.user_id)?;
        r.submission_id = s.returned_opt(r.submission_id)?;
        r.root_account_id = s.returned_opt(r.root_account_id)?;
        Ok(r)
    };
    if let Some(existing) = find_quiz_submission_for_user(pool, quiz_id, user_id, false).await? {
        let sql = format!(
            "UPDATE quiz_submissions \
             SET extra_attempts = $2, extra_time = $3, manually_unlocked = $4, \
                 end_at = $5, quiz_points_possible = $6, updated_at = $7, \
                 submission_id = COALESCE(submission_id, $8) \
             WHERE id = $1 \
             RETURNING {QS_COLS}"
        );
        let row: QuizSubmissionRow = sqlx::query_as(&sql)
            .bind(scope.stored(existing.id)?)
            .bind(extra_attempts)
            .bind(extra_time)
            .bind(manually_unlocked)
            .bind(end_at)
            .bind(quiz_points_possible)
            .bind(now)
            .bind(scope.stored_opt(submission_id)?)
            .fetch_one(&mut *scope.tx)
            .await?;
        let row = map_row(row, &scope)?;
        scope.tx.commit().await?;
        return Ok(row);
    }

    let sql = format!(
        "INSERT INTO quiz_submissions \
         (quiz_id, user_id, workflow_state, extra_attempts, extra_time, manually_unlocked, \
          end_at, quiz_points_possible, validation_token, root_account_id, created_at, updated_at, submission_id) \
         VALUES ($1, $2, 'settings_only', $3, $4, $5, $6, $7, $8, $9, $10, $10, $11) \
         RETURNING {QS_COLS}"
    );
    let row: QuizSubmissionRow = sqlx::query_as(&sql)
        .bind(local_quiz_id)
        .bind(local_user_id)
        .bind(extra_attempts)
        .bind(extra_time)
        .bind(manually_unlocked)
        .bind(end_at)
        .bind(quiz_points_possible)
        .bind(validation_token)
        .bind(local_root_account_id)
        .bind(now)
        .bind(scope.stored_opt(submission_id)?)
        .fetch_one(&mut *scope.tx)
        .await?;
    let row = map_row(row, &scope)?;
    scope.tx.commit().await?;
    Ok(row)
}

/// Row from `public.quiz_submission_events`.
#[derive(Debug, Clone, FromRow)]
pub struct QuizSubmissionEventRow {
    pub id: i64,
    pub attempt: i32,
    pub event_type: String,
    pub quiz_submission_id: i64,
    pub event_data: Option<String>,
    pub created_at: NaiveDateTime,
    pub client_timestamp: Option<NaiveDateTime>,
    pub root_account_id: Option<i64>,
}

pub async fn insert_quiz_submission_event(
    pool: &PgPool,
    quiz_submission_id: i64,
    attempt: i32,
    event_type: &str,
    event_data: Option<&str>,
    client_timestamp: Option<NaiveDateTime>,
    root_account_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    use chrono::Datelike as _;
    let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_submission_id).await?;
    let part = format!("quiz_submission_events_{}_{}", now.year(), now.month());
    let has_part: bool = sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
        .bind(&part)
        .fetch_one(&mut *scope.tx)
        .await?;
    let table = if has_part {
        part.as_str()
    } else {
        "quiz_submission_events"
    };
    let sql = format!(
        "INSERT INTO {table} \
         (quiz_submission_id, attempt, event_type, event_data, client_timestamp, root_account_id, created_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) \
         RETURNING id"
    );
    let raw_id: i64 = sqlx::query_scalar(&sql)
        .bind(scope.stored(quiz_submission_id)?)
        .bind(attempt)
        .bind(event_type)
        .bind(event_data)
        .bind(client_timestamp)
        .bind(scope.stored_opt(root_account_id)?)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await?;
    let id = scope.returned(raw_id)?;
    scope.tx.commit().await?;
    Ok(id)
}

pub async fn list_quiz_submission_events(
    pool: &PgPool,
    quiz_submission_id: i64,
    attempt: i32,
    started_at: NaiveDateTime,
) -> Result<Vec<QuizSubmissionEventRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, attempt, event_type, quiz_submission_id, event_data, \
                created_at, client_timestamp, root_account_id \
         FROM quiz_submission_events \
         WHERE quiz_submission_id = $1 AND attempt = $2 AND created_at > $3 \
         ORDER BY created_at ASC",
    )
    .bind(quiz_submission_id)
    .bind(attempt)
    .bind(started_at)
    .fetch_all(pool)
    .await
}

/// Row from `public.quiz_statistics`.
#[derive(Debug, Clone, FromRow)]
pub struct QuizStatisticsRow {
    pub id: i64,
    pub quiz_id: Option<i64>,
    pub includes_all_versions: Option<bool>,
    pub anonymous: Option<bool>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub report_type: Option<String>,
    pub includes_sis_ids: Option<bool>,
}

pub async fn find_quiz_statistics_by_id(
    pool: &PgPool,
    quiz_id: i64,
    stats_id: i64,
) -> Result<Option<QuizStatisticsRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, quiz_id, includes_all_versions, anonymous, created_at, updated_at, \
                report_type, includes_sis_ids \
         FROM quiz_statistics \
         WHERE id = $1 AND quiz_id = $2",
    )
    .bind(stats_id)
    .bind(quiz_id)
    .fetch_optional(pool)
    .await
}

/// Latest `versions` row number for a `versionable_type` + `versionable_id`.
pub async fn version_number(
    pool: &PgPool,
    versionable_type: &str,
    versionable_id: i64,
) -> Result<i64, sqlx::Error> {
    let n: Option<i64> = sqlx::query_scalar(
        "SELECT MAX(number)::BIGINT FROM versions \
         WHERE versionable_type = $1 AND versionable_id = $2",
    )
    .bind(versionable_type)
    .bind(versionable_id)
    .fetch_one(pool)
    .await?;
    Ok(n.unwrap_or(0))
}

pub async fn version_numbers_batch(
    pool: &PgPool,
    versionable_type: &str,
    ids: &[i64],
) -> Result<HashMap<i64, i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT versionable_id, COALESCE(MAX(number), 0)::BIGINT \
         FROM versions \
         WHERE versionable_type = $1 AND versionable_id = ANY($2) \
         GROUP BY versionable_id",
    )
    .bind(versionable_type)
    .bind(ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

/// Active section count in a course (`Course#active_section_count`).
pub async fn course_active_section_count(
    pool: &PgPool,
    course_id: i64,
) -> Result<i64, sqlx::Error> {
    let cnt: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM course_sections \
         WHERE course_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    Ok(cnt)
}

/// Minimal linked assignment metadata needed by `QuizSerializer` & `Quiz#set_policy`.
#[derive(Debug, Clone, FromRow)]
pub struct QuizAssignmentMeta {
    pub id: i64,
    pub title: Option<String>,
    pub workflow_state: String,
    pub points_possible: Option<f64>,
    pub important_dates: bool,
    pub post_to_sis: Option<bool>,
    pub anonymous_grading: Option<bool>,
    pub moderated_grading: bool,
    pub final_grader_id: Option<i64>,
    pub grader_count: i32,
    pub assignment_group_id: Option<i64>,
    pub group_category_id: Option<i64>,
}

pub async fn quiz_assignments_meta(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<HashMap<i64, QuizAssignmentMeta>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<QuizAssignmentMeta> = sqlx::query_as(
        "SELECT id, title, workflow_state, points_possible, important_dates, post_to_sis, \
                anonymous_grading, moderated_grading, final_grader_id, grader_count, \
                assignment_group_id, group_category_id \
         FROM assignments WHERE id = ANY($1)",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r)).collect())
}

/// Whether an assignment has student submissions that prevent unpublishing (`Assignment#can_unpublish?`).
pub async fn assignment_ids_with_submissions(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<HashSet<i64>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(HashSet::new());
    }
    let rows: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT s.assignment_id \
         FROM submissions s \
         WHERE s.assignment_id = ANY($1) \
           AND (s.workflow_state <> 'unsubmitted' OR s.score IS NOT NULL OR s.grade IS NOT NULL)",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

/// Whether `user_id` has an excused submission on `assignment_id`.
pub async fn submission_excused_for_student(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let excused: Option<bool> = sqlx::query_scalar(
        "SELECT excused FROM submissions \
         WHERE assignment_id = $1 AND user_id = $2 LIMIT 1",
    )
    .bind(assignment_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?
    .flatten();
    Ok(excused.unwrap_or(false))
}

/// Whether `submission_id` is excused.
pub async fn submission_is_excused(
    pool: &PgPool,
    submission_id: i64,
) -> Result<bool, sqlx::Error> {
    let excused: Option<bool> = sqlx::query_scalar(
        "SELECT excused FROM submissions WHERE id = $1",
    )
    .bind(submission_id)
    .fetch_optional(pool)
    .await?
    .flatten();
    Ok(excused.unwrap_or(false))
}

/// Whether `observer_id` has an active observer enrollment in `course_id` for `student_id`.
pub async fn has_active_observer_enrollment(
    pool: &PgPool,
    course_id: i64,
    observer_id: i64,
    student_id: i64,
) -> Result<bool, sqlx::Error> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM enrollments \
           WHERE course_id = $1 AND type = 'ObserverEnrollment' \
             AND user_id = $2 AND associated_user_id = $3 \
             AND workflow_state = 'active' \
         )",
    )
    .bind(course_id)
    .bind(observer_id)
    .bind(student_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// Whether `user_id` has a non-deleted observer enrollment in `course_id`.
pub async fn is_course_observer(pool: &PgPool, course_id: i64, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM enrollments \
           WHERE course_id = $1 AND user_id = $2 AND type = 'ObserverEnrollment' \
             AND workflow_state NOT IN ('deleted', 'rejected', 'inactive') \
         )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Account row for `Quiz#available_ip_filters` (account chain id, name, parent_account_id, settings).
#[derive(Debug, Clone, FromRow)]
pub struct AccountIpFilterRow {
    pub id: i64,
    pub name: Option<String>,
    pub parent_account_id: Option<i64>,
    pub settings: Option<String>,
}

/// Walk `context.account.account_chain` from `account_id` up to root.
pub async fn account_chain_for_ip_filters(
    pool: &PgPool,
    start_account_id: i64,
) -> Result<Vec<AccountIpFilterRow>, sqlx::Error> {
    let mut chain = Vec::new();
    let mut cur = Some(start_account_id);
    let mut seen = HashSet::new();
    while let Some(id) = cur {
        if !seen.insert(id) {
            break;
        }
        let row: Option<AccountIpFilterRow> = sqlx::query_as(
            "SELECT id, name, parent_account_id, settings FROM accounts WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(pool)
        .await?;
        let Some(r) = row else { break };
        cur = r.parent_account_id;
        chain.push(r);
    }
    Ok(chain)
}

/// Minimal `AssignmentOverride` row for quizzes and new quizzes.
#[derive(Debug, Clone, FromRow)]
pub struct QuizOverrideRow {
    pub id: i64,
    pub assignment_id: Option<i64>,
    pub quiz_id: Option<i64>,
    pub set_type: String,
    pub set_id: Option<i64>,
    pub title: Option<String>,
    pub due_at: Option<WideTime>,
    pub due_at_overridden: bool,
    pub unlock_at: Option<WideTime>,
    pub unlock_at_overridden: bool,
    pub lock_at: Option<WideTime>,
    pub lock_at_overridden: bool,
    pub workflow_state: String,
    pub unassign_item: bool,
    pub context_module_id: Option<i64>,
}

pub async fn active_overrides_for_quizzes(
    pool: &PgPool,
    quiz_ids: &[i64],
    assignment_ids: &[i64],
) -> Result<Vec<QuizOverrideRow>, sqlx::Error> {
    if quiz_ids.is_empty() && assignment_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT id, assignment_id, quiz_id, set_type, set_id, title, \
                due_at, due_at_overridden, unlock_at, unlock_at_overridden, \
                lock_at, lock_at_overridden, workflow_state, unassign_item, context_module_id \
         FROM assignment_overrides \
         WHERE workflow_state = 'active' \
           AND (quiz_id = ANY($1) OR assignment_id = ANY($2)) \
         ORDER BY id ASC",
    )
    .bind(quiz_ids)
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

/// Student override links (`assignment_override_students`) for a set of override IDs.
pub async fn override_student_ids(
    pool: &PgPool,
    override_ids: &[i64],
) -> Result<HashMap<i64, Vec<i64>>, sqlx::Error> {
    if override_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT assignment_override_id, user_id \
         FROM assignment_override_students \
         WHERE assignment_override_id = ANY($1) AND workflow_state = 'active'",
    )
    .bind(override_ids)
    .fetch_all(pool)
    .await?;
    let mut map: HashMap<i64, Vec<i64>> = HashMap::new();
    for (oid, uid) in rows {
        map.entry(oid).or_default().push(uid);
    }
    Ok(map)
}

/// Course sections for a user in a course (non-deleted/non-rejected/non-inactive student enrollments).
pub async fn user_student_section_ids(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT course_section_id FROM enrollments \
         WHERE course_id = $1 AND user_id = $2 \
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment') \
           AND workflow_state NOT IN ('deleted', 'rejected', 'inactive') \
           AND course_section_id IS NOT NULL",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Visible student IDs in a course for `QuizSubmissionsApiController#index` & `QuizUserFinder`.
pub async fn course_student_user_ids(
    pool: &PgPool,
    course_id: i64,
    limit_section_ids: Option<&[i64]>,
) -> Result<Vec<i64>, sqlx::Error> {
    if let Some(secs) = limit_section_ids {
        sqlx::query_scalar(
            "SELECT DISTINCT user_id FROM enrollments \
             WHERE course_id = $1 \
               AND type IN ('StudentEnrollment', 'StudentViewEnrollment') \
               AND workflow_state IN ('active', 'completed', 'invited', 'creation_pending') \
               AND course_section_id = ANY($2) \
             ORDER BY user_id ASC",
        )
        .bind(course_id)
        .bind(secs)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_scalar(
            "SELECT DISTINCT user_id FROM enrollments \
             WHERE course_id = $1 \
               AND type IN ('StudentEnrollment', 'StudentViewEnrollment') \
               AND workflow_state IN ('active', 'completed', 'invited', 'creation_pending') \
             ORDER BY user_id ASC",
        )
        .bind(course_id)
        .fetch_all(pool)
        .await
    }
}

/// Check if course has a blueprint/master course template or child subscription.
pub async fn course_has_master_course(
    pool: &PgPool,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM master_courses_master_templates \
           WHERE course_id = $1 AND workflow_state = 'active' \
         ) OR EXISTS( \
           SELECT 1 FROM master_courses_child_subscriptions \
           WHERE child_course_id = $1 AND workflow_state = 'active' \
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// Check whether a quiz is a module item (`context_module_tags.present?`).
pub async fn quiz_ids_in_modules(
    pool: &PgPool,
    course_id: i64,
    quiz_ids: &[i64],
) -> Result<HashSet<i64>, sqlx::Error> {
    if quiz_ids.is_empty() {
        return Ok(HashSet::new());
    }
    let rows: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT ct.content_id \
         FROM content_tags ct \
         JOIN context_modules cm ON cm.id = ct.context_module_id \
         WHERE ct.context_id = $1 AND ct.context_type = 'Course' \
           AND ct.tag_type = 'context_module' \
           AND ct.content_type = 'Quizzes::Quiz' \
           AND ct.content_id = ANY($2) \
           AND ct.workflow_state <> 'deleted' \
           AND cm.workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .bind(quiz_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

/// Whether the course has `enable_course_paces` enabled (stored in `courses.settings` YAML).
pub async fn course_enable_paces(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    let raw: Option<Option<String>> = sqlx::query_scalar(
        "SELECT settings FROM courses WHERE id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    let Some(s) = raw.flatten() else {
        return Ok(false);
    };
    Ok(s.contains(":enable_course_paces: true") || s.contains("enable_course_paces: true"))
}

/// Check if a course has `quiz_lti` assignments (for `new_quizzes/assignment_overrides` and `all_quizzes`).
#[derive(Debug, Clone, FromRow)]
pub struct NewQuizAssignmentRow {
    pub id: i64,
    pub context_id: i64,
    pub title: Option<String>,
    pub due_at: Option<WideTime>,
    pub lock_at: Option<WideTime>,
    pub unlock_at: Option<WideTime>,
    pub workflow_state: String,
    pub only_visible_to_overrides: bool,
}

pub async fn list_course_new_quiz_assignments(
    pool: &PgPool,
    course_id: i64,
    only_published: bool,
    search_term: Option<&str>,
    ids: Option<&[i64]>,
) -> Result<Vec<NewQuizAssignmentRow>, sqlx::Error> {
    let mut sql = String::from(
        "SELECT a.id, a.context_id, a.title, a.due_at, a.lock_at, a.unlock_at, \
                a.workflow_state, a.only_visible_to_overrides \
         FROM assignments a \
         WHERE a.context_id = $1 AND a.context_type = 'Course' \
           AND a.workflow_state <> 'deleted' \
           AND a.submission_types = 'external_tool' \
           AND EXISTS ( \
             SELECT 1 FROM content_tags ct \
             JOIN context_external_tools cet ON cet.id = ct.content_id \
             WHERE ct.context_type = 'Assignment' \
               AND ct.context_id = a.id \
               AND ct.content_type = 'ContextExternalTool' \
               AND cet.tool_id = 'Quizzes 2' \
           )",
    );
    if only_published {
        sql.push_str(" AND a.workflow_state = 'published'");
    }
    if search_term.is_some() {
        sql.push_str(" AND LOWER(COALESCE(a.title, '')) LIKE $2");
    }
    if ids.is_some() {
        let param_idx = if search_term.is_some() { 3 } else { 2 };
        sql.push_str(&format!(" AND a.id = ANY(${param_idx})"));
    }
    sql.push_str(" ORDER BY a.id ASC");

    let mut q = sqlx::query_as::<_, NewQuizAssignmentRow>(&sql).bind(course_id);
    if let Some(term) = search_term {
        let escaped = escape_like(&term.to_lowercase());
        q = q.bind(format!("%{escaped}%"));
    }
    if let Some(id_list) = ids {
        q = q.bind(id_list);
    }
    q.fetch_all(pool).await
}

/// Find a non-deleted question bank by ID (for quiz_groups#create).
pub async fn find_active_question_bank(
    pool: &PgPool,
    bank_id: i64,
) -> Result<Option<(i64, Option<i64>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_id, context_type FROM assessment_question_banks \
         WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(bank_id)
    .fetch_optional(pool)
    .await
}

/// Check if any grading periods exist for this course (to guard closed grading period checks).
pub async fn course_has_grading_periods(
    pool: &PgPool,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM grading_periods gp \
           JOIN grading_period_groups gpg ON gpg.id = gp.grading_period_group_id \
           WHERE gp.workflow_state <> 'deleted' AND gpg.workflow_state <> 'deleted' \
             AND (gpg.course_id = $1 OR gpg.id = ( \
               SELECT et.grading_period_group_id FROM courses c \
               JOIN enrollment_terms et ON et.id = c.enrollment_term_id \
               WHERE c.id = $1 \
             )) \
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

pub async fn course_tab_configuration(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    let val: Option<Option<String>> = sqlx::query_scalar(
        "SELECT tab_configuration FROM courses WHERE id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    Ok(val.flatten())
}

pub async fn user_admin_section_limits(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<(bool, Option<i64>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT COALESCE(limit_privileges_to_course_section, false), course_section_id \
         FROM enrollments \
         WHERE course_id = $1 AND user_id = $2 \
           AND type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment') \
           AND workflow_state NOT IN ('deleted', 'rejected', 'inactive')",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn latest_completed_submission_updated_at(
    pool: &PgPool,
    quiz_id: i64,
) -> Result<Option<NaiveDateTime>, sqlx::Error> {
    let ts: Option<Option<NaiveDateTime>> = sqlx::query_scalar(
        "SELECT updated_at FROM quiz_submissions \
         WHERE quiz_id = $1 AND workflow_state IN ('complete', 'pending_review') \
         ORDER BY updated_at DESC NULLS LAST LIMIT 1",
    )
    .bind(quiz_id)
    .fetch_optional(pool)
    .await?;
    Ok(ts.flatten())
}

pub async fn find_current_quiz_statistics(
    pool: &PgPool,
    quiz_id: i64,
    report_type: &str,
    includes_all_versions: bool,
    includes_sis_ids: bool,
    anonymous: bool,
) -> Result<Option<QuizStatisticsRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, quiz_id, includes_all_versions, anonymous, created_at, updated_at, \
                report_type, includes_sis_ids \
         FROM quiz_statistics \
         WHERE quiz_id = $1 AND report_type = $2 \
           AND COALESCE(includes_all_versions, false) = $3 \
           AND COALESCE(includes_sis_ids, false) = $4 \
           AND COALESCE(anonymous, false) = $5 \
         ORDER BY id DESC LIMIT 1",
    )
    .bind(quiz_id)
    .bind(report_type)
    .bind(includes_all_versions)
    .bind(includes_sis_ids)
    .bind(anonymous)
    .fetch_optional(pool)
    .await
}

pub async fn insert_quiz_statistics(
    pool: &PgPool,
    quiz_id: i64,
    report_type: &str,
    includes_all_versions: bool,
    includes_sis_ids: bool,
    anonymous: bool,
    now: NaiveDateTime,
) -> Result<QuizStatisticsRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?;
    let mut __res: QuizStatisticsRow = {
    sqlx::query_as(
        "INSERT INTO quiz_statistics \
           (quiz_id, report_type, includes_all_versions, includes_sis_ids, anonymous, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $6) \
         RETURNING id, quiz_id, includes_all_versions, anonymous, created_at, updated_at, \
                   report_type, includes_sis_ids",
    )
    .bind(scope.stored(quiz_id)?)
    .bind(report_type)
    .bind(includes_all_versions)
    .bind(includes_sis_ids)
    .bind(anonymous)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.quiz_id = scope.returned_opt(__res.quiz_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn find_quiz_statistics_attachment_id(
    pool: &PgPool,
    stats_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM attachments \
         WHERE context_type = 'Quizzes::QuizStatistics' AND context_id = $1 \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(stats_id)
    .fetch_optional(pool)
    .await
}

pub async fn set_progress_completion_zero(
    pool: &PgPool,
    progress_id: i64,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, progress_id).await?;
    sqlx::query("UPDATE progresses SET completion = 0.0 WHERE id = $1")
        .bind(scope.stored(progress_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn delete_progress_and_strand_jobs(
    pool: &PgPool,
    progress_id: i64,
    strand: &str,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, progress_id).await?;
    let local_progress_id = scope.stored(progress_id)?;
    sqlx::query("DELETE FROM progresses WHERE id = $1")
        .bind(local_progress_id)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    let mut job_tx = crate::shards::job_transaction(pool).await?;
    sqlx::query("DELETE FROM delayed_jobs WHERE strand = $1")
        .bind(strand)
        .execute(&mut *job_tx)
        .await?;
    job_tx.commit().await?;
    Ok(())
}

pub async fn get_setting_i64(
    pool: &PgPool,
    name: &str,
    default: i64,
) -> Result<i64, sqlx::Error> {
    let val: Option<Option<String>> = sqlx::query_scalar(
        "SELECT value FROM public.settings WHERE name = $1 ORDER BY id DESC LIMIT 1",
    )
    .bind(name)
    .fetch_optional(pool)
    .await?;
    Ok(val
        .flatten()
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(default))
}

pub async fn count_active_quiz_questions(
    pool: &PgPool,
    quiz_id: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM quiz_questions \
         WHERE quiz_id = $1 AND workflow_state = 'active'",
    )
    .bind(quiz_id)
    .fetch_one(pool)
    .await
}

pub async fn count_quiz_submissions(pool: &PgPool, quiz_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT COUNT(*) FROM quiz_submissions WHERE quiz_id = $1")
        .bind(quiz_id)
        .fetch_one(pool)
        .await
}

pub async fn quiz_lti_tool_url(
    pool: &PgPool,
    course_id: i64,
    account_ids: &[i64],
) -> Result<Option<String>, sqlx::Error> {
    let url: Option<Option<String>> = sqlx::query_scalar(
        "SELECT url FROM context_external_tools \
         WHERE workflow_state <> 'deleted' \
           AND ((context_type = 'Course' AND context_id = $1) \
                OR (context_type = 'Account' AND context_id = ANY($2))) \
           AND (tool_id = 'Quizzes 2' OR settings LIKE '%quiz_lti%') \
         ORDER BY CASE WHEN context_type = 'Course' THEN 0 ELSE 1 END, id ASC \
         LIMIT 1",
    )
    .bind(course_id)
    .bind(account_ids)
    .fetch_optional(pool)
    .await?;
    Ok(url.flatten())
}

pub async fn has_post_grades_lti_tool(
    pool: &PgPool,
    course_id: i64,
    account_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM context_external_tools \
           WHERE workflow_state <> 'deleted' \
             AND ((context_type = 'Course' AND context_id = $1) \
                  OR (context_type = 'Account' AND context_id = ANY($2))) \
             AND settings LIKE '%post_grades%' \
         )",
    )
    .bind(course_id)
    .bind(account_ids)
    .fetch_one(pool)
    .await
}

/// `quizzes#new`: `@context.quizzes.build` with the params, then `save!` (a
/// `created` quiz with its first version; a draft builds no assignment).
pub async fn insert_draft_quiz(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    title: &str,
    due_at: Option<WideTime>,
    assignment_group_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let quiz_id: i64 = { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __raw = sqlx::query_scalar(
        "INSERT INTO quizzes \
           (title, context_id, context_type, root_account_id, quiz_type, \
            workflow_state, scoring_policy, allowed_attempts, show_correct_answers, \
            shuffle_answers, one_question_at_a_time, cant_go_back, anonymous_submissions, \
            require_lockdown_browser, require_lockdown_browser_for_results, \
            require_lockdown_browser_monitor, one_time_results, only_visible_to_overrides, \
            due_at, assignment_group_id, created_at, updated_at) \
         VALUES ($1, $2, 'Course', $3, 'assignment', \
                 'created', 'keep_highest', 1, true, \
                 false, false, false, false, \
                 false, false, false, false, false, \
                 $5, $6, $4, $4) \
         RETURNING id",
    )
    .bind(title)
    .bind(scope.stored(course_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .bind(due_at)
    .bind(scope.stored_opt(assignment_group_id)?)
    .fetch_one(&mut *scope.tx)
    .await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; __r };
    crate::quiz_versions::after_save(pool, None, quiz_id, now).await?;
    Ok(quiz_id)
}

#[allow(clippy::too_many_arguments)]
// write-safety: deferred until Rust answers (`asset_access::after_answer`)
pub async fn log_asset_user_access(
    pool: &PgPool,
    user_id: i64,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    asset_code: &str,
    asset_category: &str,
    asset_group_code: &str,
    display_name: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    log_asset_user_access_level(
        pool, user_id, context_type, context_id, root_account_id, asset_code, asset_category,
        asset_group_code, display_name, false, now,
    )
    .await
}

/// [`log_asset_user_access`] at the `"participate"` level when `participate`:
/// `log_action` bumps both scores and sets `action_level`.
#[allow(clippy::too_many_arguments)]
// write-safety: deferred until Rust answers (`asset_access::after_answer`)
pub async fn log_asset_user_access_level(
    pool: &PgPool,
    user_id: i64,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    asset_code: &str,
    asset_category: &str,
    asset_group_code: &str,
    display_name: Option<&str>,
    participate: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let pool = pool.clone();
    let context_type = context_type.to_owned();
    let asset_code = asset_code.to_owned();
    let asset_category = asset_category.to_owned();
    let asset_group_code = asset_group_code.to_owned();
    let display_name = display_name.map(str::to_owned);
    crate::asset_access::after_answer(async move {
        let pool = &pool;
        let context_type = context_type.as_str();
        let asset_code = crate::asset_access::local_asset_code(&asset_code);
        let asset_code = asset_code.as_str();
        let asset_category = asset_category.as_str();
        let asset_group_code = asset_group_code.as_str();
        let display_name = display_name.as_deref();
        let existing: Option<(i64, Option<f64>)> = sqlx::query_as(
            "SELECT id, view_score FROM asset_user_accesses \
             WHERE user_id = $1 AND context_id = $2 AND context_type = $3 AND asset_code = $4 \
             ORDER BY id ASC LIMIT 1",
        )
        .bind(user_id)
        .bind(context_id)
        .bind(context_type)
        .bind(asset_code)
        .fetch_optional(pool)
        .await?;

        // `membership_type ||= @context_membership.class`
        let membership_type = match context_type {
            "Course" => crate::courses_rows::first_course_enrollment_type(pool, context_id, user_id).await?,
            _ => None,
        };
        if let Some((id, view_score)) = existing {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, 0).await?; let __r = sqlx::query(
                "UPDATE asset_user_accesses \
                 SET view_score = $2, last_access = $3, updated_at = $3, \
                     membership_type = COALESCE(membership_type, $4), \
                     participate_score = CASE WHEN $5 THEN COALESCE(participate_score, 0) + 1 ELSE participate_score END, \
                     action_level = CASE WHEN $5 THEN 'participate' ELSE action_level END \
                 WHERE id = $1",
            )
            .bind(id)
            .bind(view_score.unwrap_or(0.0) + 1.0)
            .bind(now)
            .bind(membership_type.as_deref())
            .bind(participate)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; Ok(__r) }
            .map(|_| crate::asset_access::record(id, participate))
        } else {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, 0).await?; let __r = sqlx::query_scalar::<_, i64>(
                "INSERT INTO asset_user_accesses \
                 (asset_code, asset_group_code, user_id, context_id, context_type, \
                  last_access, created_at, updated_at, asset_category, view_score, \
                  action_level, display_name, root_account_id, membership_type, participate_score) \
                 VALUES ($1, $2, $3, $4, $5, $6, $6, $6, $7, 1.0, \
                   CASE WHEN $11 THEN 'participate' ELSE 'view' END, $8, $9, $10, \
                   CASE WHEN $11 THEN 1.0 END) RETURNING id",
            )
            .bind(asset_code)
            .bind(asset_group_code)
            .bind(scope.stored(user_id)?)
            .bind(scope.stored(context_id)?)
            .bind(context_type)
            .bind(now)
            .bind(asset_category)
            .bind(crate::asset_access::display_name(asset_code, crate::asset_access::default_shard_display_name(context_id, display_name)))
            .bind(scope.stored(root_account_id)?)
            .bind(membership_type.as_deref())
            .bind(participate)
            .fetch_one(&mut *scope.tx)
            .await?; scope.tx.commit().await?; Ok(__r) }
            .map(|id| crate::asset_access::record(id, participate))
        }
    })
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn update_quiz_simple_fields(
    pool: &PgPool,
    quiz_id: i64,
    title: Option<&str>,
    description: Option<&str>,
    time_limit: Option<i32>,
    disable_timer_autosubmission: bool,
    shuffle_answers: bool,
    hide_results: Option<&str>,
    show_correct_answers: bool,
    show_correct_answers_last_attempt: bool,
    show_correct_answers_at: Option<WideTime>,
    hide_correct_answers_at: Option<WideTime>,
    allowed_attempts: Option<i32>,
    scoring_policy: Option<&str>,
    one_question_at_a_time: bool,
    cant_go_back: bool,
    access_code: Option<&str>,
    ip_filter: Option<&str>,
    one_time_results: bool,
    only_visible_to_overrides: bool,
    anonymous_submissions: bool,
    require_lockdown_browser: bool,
    require_lockdown_browser_for_results: bool,
    require_lockdown_browser_monitor: bool,
    lockdown_browser_monitor_data: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let before = crate::quiz_versions::snapshot(pool, quiz_id).await?;
    { let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?; let __r = sqlx::query(
        "UPDATE quizzes SET \
           title = $2, description = $3, time_limit = $4, \
           disable_timer_autosubmission = $5, shuffle_answers = $6, \
           hide_results = $7, show_correct_answers = $8, \
           show_correct_answers_last_attempt = $9, \
           show_correct_answers_at = $10, hide_correct_answers_at = $11, \
           allowed_attempts = $12, scoring_policy = $13, \
           one_question_at_a_time = $14, cant_go_back = $15, \
           access_code = $16, ip_filter = $17, one_time_results = $18, \
           only_visible_to_overrides = $19, anonymous_submissions = $20, \
           require_lockdown_browser = $21, \
           require_lockdown_browser_for_results = $22, \
           require_lockdown_browser_monitor = $23, \
           lockdown_browser_monitor_data = $24, \
           updated_at = $25 \
         WHERE id = $1",
    )
    .bind(scope.stored(quiz_id)?)
    .bind(title)
    .bind(description)
    .bind(time_limit)
    .bind(disable_timer_autosubmission)
    .bind(shuffle_answers)
    .bind(hide_results)
    .bind(show_correct_answers)
    .bind(show_correct_answers_last_attempt)
    .bind(show_correct_answers_at)
    .bind(hide_correct_answers_at)
    .bind(allowed_attempts)
    .bind(scoring_policy)
    .bind(one_question_at_a_time)
    .bind(cant_go_back)
    .bind(access_code)
    .bind(ip_filter)
    .bind(one_time_results)
    .bind(only_visible_to_overrides)
    .bind(anonymous_submissions)
    .bind(require_lockdown_browser)
    .bind(require_lockdown_browser_for_results)
    .bind(require_lockdown_browser_monitor)
    .bind(lockdown_browser_monitor_data)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };
    crate::quiz_versions::after_save(pool, Some(&before), quiz_id, now).await?;
    Ok(())
}

pub async fn course_has_closed_grading_periods(
    pool: &PgPool,
    course_id: i64,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM grading_periods gp \
           JOIN grading_period_groups gpg ON gpg.id = gp.grading_period_group_id \
           WHERE gp.workflow_state <> 'deleted' AND gpg.workflow_state <> 'deleted' \
             AND COALESCE(gp.close_date, gp.end_date) <= $2 \
             AND (gpg.course_id = $1 OR gpg.id = ( \
               SELECT et.grading_period_group_id FROM courses c \
               JOIN enrollment_terms et ON et.id = c.enrollment_term_id \
               WHERE c.id = $1 \
             )) \
         )",
    )
    .bind(course_id)
    .bind(now)
    .fetch_one(pool)
    .await
}

pub async fn quiz_has_active_overrides(
    pool: &PgPool,
    quiz_id: i64,
    assignment_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM assignment_overrides \
           WHERE workflow_state = 'active' \
             AND (quiz_id = $1 OR ($2 IS NOT NULL AND assignment_id = $2)) \
         )",
    )
    .bind(quiz_id)
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

pub async fn assignment_group_name(
    pool: &PgPool,
    group_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT name FROM assignment_groups WHERE id = $1")
        .bind(group_id)
        .fetch_optional(pool)
        .await
        .map(|o| o.flatten())
}

pub async fn quiz_has_file_upload_question(
    pool: &PgPool,
    quiz_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM quiz_questions \
           WHERE quiz_id = $1 \
             AND (workflow_state = 'active' OR workflow_state IS NULL) \
             AND question_data LIKE '%file_upload_question%' \
         )",
    )
    .bind(quiz_id)
    .fetch_one(pool)
    .await
}

/// Counts of students who submitted (`submitted_student_count`, `any_pending_review`),
/// matching `Quizzes::QuizzesController#submission_counts`.
pub async fn quiz_submission_counts(
    pool: &PgPool,
    course_id: i64,
    quiz_id: i64,
    visible_section_ids: Option<&[i64]>,
) -> Result<(i64, bool), sqlx::Error> {
    let (student_count, pending_count): (i64, i64) = if let Some(sec_ids) = visible_section_ids {
        sqlx::query_as(
            "SELECT \
               COUNT(DISTINCT e.user_id)::bigint, \
               COUNT(DISTINCT CASE WHEN qs.workflow_state = 'pending_review' THEN e.user_id END)::bigint \
             FROM enrollments e \
             JOIN quiz_submissions qs \
               ON qs.user_id = e.user_id AND qs.quiz_id = $2 AND qs.workflow_state <> 'settings_only' \
             WHERE e.course_id = $1 \
               AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
               AND e.workflow_state NOT IN ('deleted', 'rejected') \
               AND e.course_section_id = ANY($3)",
        )
        .bind(course_id)
        .bind(quiz_id)
        .bind(sec_ids)
        .fetch_one(pool)
        .await?
    } else {
        sqlx::query_as(
            "SELECT \
               COUNT(DISTINCT e.user_id)::bigint, \
               COUNT(DISTINCT CASE WHEN qs.workflow_state = 'pending_review' THEN e.user_id END)::bigint \
             FROM enrollments e \
             JOIN quiz_submissions qs \
               ON qs.user_id = e.user_id AND qs.quiz_id = $2 AND qs.workflow_state <> 'settings_only' \
             WHERE e.course_id = $1 \
               AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
               AND e.workflow_state NOT IN ('deleted', 'rejected')",
        )
        .bind(course_id)
        .bind(quiz_id)
        .fetch_one(pool)
        .await?
    };

    let logged_out_count: i64 = sqlx::query_scalar(
        // `quiz_submissions.logged_out.not_settings_only`
        "SELECT COUNT(*)::bigint FROM quiz_submissions \
         WHERE quiz_id = $1 AND temporary_user_code IS NOT NULL AND NOT was_preview \
           AND workflow_state <> 'settings_only'",
    )
    .bind(quiz_id)
    .fetch_one(pool)
    .await?;

    Ok((student_count + logged_out_count, pending_count > 0))
}

pub async fn submission_is_posted(
    pool: &PgPool,
    submission_id: i64,
) -> Result<bool, sqlx::Error> {
    let posted: Option<bool> = sqlx::query_scalar(
        "SELECT posted_at IS NOT NULL FROM submissions WHERE id = $1",
    )
    .bind(submission_id)
    .fetch_optional(pool)
    .await?;
    Ok(posted.unwrap_or(false))
}

pub async fn quiz_submission_versions_raw(
    pool: &PgPool,
    quiz_submission_id: i64,
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT number::bigint, COALESCE(yaml, '') \
         FROM versions \
         WHERE versionable_type = 'Quizzes::QuizSubmission' AND versionable_id = $1 \
         ORDER BY number ASC",
    )
    .bind(quiz_submission_id)
    .fetch_all(pool)
    .await
}

pub async fn quiz_submission_attachments(
    pool: &PgPool,
    quiz_submission_id: i64,
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(display_name, '') \
         FROM attachments \
         WHERE context_id = $1 AND context_type = 'Quizzes::QuizSubmission' \
           AND workflow_state <> 'deleted' \
         ORDER BY id ASC",
    )
    .bind(quiz_submission_id)
    .fetch_all(pool)
    .await
}

pub async fn override_current_student_counts(
    pool: &PgPool,
    course_id: i64,
    override_ids: &[i64],
) -> Result<HashMap<i64, i64>, sqlx::Error> {
    if override_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT aos.assignment_override_id, COUNT(DISTINCT aos.user_id)::bigint \
         FROM assignment_override_students aos \
         JOIN enrollments e \
           ON e.user_id = aos.user_id AND e.course_id = $1 \
           AND e.workflow_state IN ('active', 'invited', 'creation_pending') \
         WHERE aos.assignment_override_id = ANY($2) AND aos.workflow_state = 'active' \
         GROUP BY aos.assignment_override_id",
    )
    .bind(course_id)
    .bind(override_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

pub async fn user_all_enrollments_inactive(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let has_non_inactive: bool = sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM enrollments \
           WHERE course_id = $1 AND user_id = $2 \
             AND workflow_state <> 'inactive' \
         )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(!has_non_inactive)
}

pub async fn user_workflow_state(
    pool: &PgPool,
    user_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT workflow_state FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .map(|o| o.flatten())
}

pub async fn course_is_horizon(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    let val: Option<bool> = sqlx::query_scalar(
        "SELECT COALESCE(horizon_course, false) FROM courses WHERE id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    Ok(val.unwrap_or(false))
}

pub async fn course_time_zone(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT time_zone FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
        .map(|o| o.flatten())
}

pub async fn quiz_conditional_release_triggers_mastery(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM conditional_release_rules \
           WHERE trigger_assignment_id = $1 AND deleted_at IS NULL \
         )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

/// `context_module_overrides`: the active overrides of the modules the quiz
/// sits in (`assignment_context_modules` reads the quiz's tags).
pub async fn quiz_module_overrides(
    pool: &PgPool,
    course_id: i64,
    quiz_id: i64,
) -> Result<Vec<QuizOverrideRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT ao.id, ao.assignment_id, ao.quiz_id, ao.set_type, ao.set_id, ao.title, \
                ao.due_at, ao.due_at_overridden, ao.unlock_at, ao.unlock_at_overridden, \
                ao.lock_at, ao.lock_at_overridden, ao.workflow_state, ao.unassign_item, ao.context_module_id \
         FROM assignment_overrides ao \
         WHERE ao.workflow_state = 'active' AND ao.context_module_id IN ( \
           SELECT ct.context_module_id FROM content_tags ct \
           JOIN context_modules cm ON cm.id = ct.context_module_id AND cm.workflow_state <> 'deleted' \
           WHERE ct.context_id = $1 AND ct.context_type = 'Course' AND ct.tag_type = 'context_module' \
             AND ct.content_type = 'Quizzes::Quiz' AND ct.content_id = $2 AND ct.workflow_state <> 'deleted') \
         ORDER BY ao.id",
    )
    .bind(course_id)
    .bind(quiz_id)
    .fetch_all(pool)
    .await
}

/// `get_student_ids(override, visible_users_ids)` for a teacher who sees the
/// whole course: each override's students with a current enrollment.
pub async fn override_current_student_ids(
    pool: &PgPool,
    course_id: i64,
    override_ids: &[i64],
) -> Result<HashMap<i64, Vec<i64>>, sqlx::Error> {
    if override_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT aos.assignment_override_id, aos.user_id \
         FROM assignment_override_students aos \
         WHERE aos.assignment_override_id = ANY($2) AND aos.workflow_state = 'active' \
           AND EXISTS (SELECT 1 FROM enrollments e WHERE e.user_id = aos.user_id AND e.course_id = $1 \
             AND e.workflow_state IN ('active', 'invited', 'creation_pending')) \
         ORDER BY aos.id",
    )
    .bind(course_id)
    .bind(override_ids)
    .fetch_all(pool)
    .await?;
    let mut out: HashMap<i64, Vec<i64>> = HashMap::new();
    for (oid, uid) in rows {
        out.entry(oid).or_default().push(uid);
    }
    Ok(out)
}

/// `modules_without_overrides?`: a live module holding the item
/// (`context_module_tags`) has no active override.
pub async fn in_module_without_overrides(
    pool: &PgPool,
    content_type: &str,
    content_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM content_tags ct \
           JOIN context_modules cm ON cm.id = ct.context_module_id AND cm.workflow_state <> 'deleted' \
           WHERE ct.tag_type = 'context_module' AND ct.content_type = $1 AND ct.content_id = $2 \
             AND ct.workflow_state <> 'deleted' \
             AND NOT EXISTS (SELECT 1 FROM assignment_overrides ao \
               WHERE ao.context_module_id = cm.id AND ao.workflow_state = 'active'))",
    )
    .bind(content_type)
    .bind(content_id)
    .fetch_one(pool)
    .await
}

pub async fn quiz_has_module_overrides(
    pool: &PgPool,
    course_id: i64,
    quiz_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM content_tags ct \
           JOIN assignment_overrides ao \
             ON ao.context_module_id = ct.context_module_id \
           WHERE ct.context_id = $1 AND ct.context_type = 'Course' \
             AND ct.content_type = 'Quizzes::Quiz' AND ct.content_id = $2 \
             AND ct.workflow_state <> 'deleted' \
             AND ao.workflow_state = 'active' \
         )",
    )
    .bind(course_id)
    .bind(quiz_id)
    .fetch_one(pool)
    .await
}

pub async fn list_course_assignment_groups(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(name, '') \
         FROM assignment_groups \
         WHERE context_id = $1 AND context_type = 'Course' \
           AND workflow_state <> 'deleted' \
         ORDER BY position ASC NULLS LAST, id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `Course#require_assignment_group`: creates default `"Assignments"` group if none active.
pub async fn create_default_course_assignment_group(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(i64, String), sqlx::Error> {
    let id: i64 = {
        let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
        let local_course = scope.stored(course_id)?;
        let context_code = format!("course_{local_course}");
        let __raw = sqlx::query_scalar(
            "INSERT INTO assignment_groups ( \
               name, default_assignment_name, position, group_weight, context_id, context_type, \
               context_code, root_account_id, workflow_state, created_at, updated_at \
             ) VALUES ('Assignments', 'Assignment', 1, 0.0, $1, 'Course', $2, $3, 'available', $4, $4) \
             RETURNING id",
        )
        .bind(local_course)
        .bind(&context_code)
        .bind(scope.stored(root_account_id)?)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await?;
        let __r = scope.returned(__raw)?;
        scope.tx.commit().await?;
        __r
    };
    Ok((id, "Assignments".to_string()))
}

pub async fn find_course_assignment_group_id(
    pool: &PgPool,
    course_id: i64,
    group_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM assignment_groups \
         WHERE id = $1 AND context_id = $2 AND context_type = 'Course' \
           AND workflow_state <> 'deleted' \
         LIMIT 1",
    )
    .bind(group_id)
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

pub async fn user_names_by_ids(
    pool: &PgPool,
    user_ids: &[i64],
) -> Result<HashMap<i64, String>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, COALESCE(name, '') FROM users WHERE id = ANY($1)",
    )
    .bind(user_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_api_quiz(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    title: &str,
    description: Option<&str>,
    quiz_type: &str,
    assignment_group_id: Option<i64>,
    time_limit: Option<i32>,
    disable_timer_autosubmission: bool,
    shuffle_answers: bool,
    hide_results: Option<&str>,
    show_correct_answers: bool,
    show_correct_answers_last_attempt: bool,
    show_correct_answers_at: Option<WideTime>,
    hide_correct_answers_at: Option<WideTime>,
    allowed_attempts: i32,
    scoring_policy: &str,
    one_question_at_a_time: bool,
    cant_go_back: bool,
    access_code: Option<&str>,
    ip_filter: Option<&str>,
    due_at: Option<WideTime>,
    lock_at: Option<WideTime>,
    unlock_at: Option<WideTime>,
    one_time_results: bool,
    only_visible_to_overrides: bool,
    anonymous_submissions: bool,
    points_possible: Option<f64>,
    now: NaiveDateTime,
) -> Result<QuizRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let mut __res: QuizRow = {
    let sql = format!(
        "INSERT INTO quizzes ( \
           title, description, context_id, context_type, root_account_id, \
           quiz_type, workflow_state, assignment_group_id, time_limit, \
           disable_timer_autosubmission, shuffle_answers, hide_results, \
           show_correct_answers, show_correct_answers_last_attempt, \
           show_correct_answers_at, hide_correct_answers_at, allowed_attempts, \
           scoring_policy, one_question_at_a_time, cant_go_back, access_code, \
           ip_filter, due_at, lock_at, unlock_at, one_time_results, \
           only_visible_to_overrides, anonymous_submissions, points_possible, \
           question_count, unpublished_question_count, could_be_locked, \
           require_lockdown_browser, require_lockdown_browser_for_results, \
           require_lockdown_browser_monitor, created_at, updated_at \
         ) VALUES ( \
           $1, $2, $3, 'Course', $4, \
           $5, 'created', $6, $7, \
           $8, $9, $10, \
           $11, $12, \
           $13, $14, $15, \
           $16, $17, $18, $19, \
           $20, $21, $22, $23, $24, \
           $25, $26, $27, \
           0, 0, false, \
           false, false, \
           false, $28, $28 \
         ) RETURNING {QUIZ_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(title)
        .bind(description)
        .bind(scope.stored(course_id)?)
        .bind(scope.stored(root_account_id)?)
        .bind(quiz_type)
        .bind(scope.stored_opt(assignment_group_id)?)
        .bind(time_limit)
        .bind(disable_timer_autosubmission)
        .bind(shuffle_answers)
        .bind(hide_results)
        .bind(show_correct_answers)
        .bind(show_correct_answers_last_attempt)
        .bind(show_correct_answers_at)
        .bind(hide_correct_answers_at)
        .bind(allowed_attempts)
        .bind(scoring_policy)
        .bind(one_question_at_a_time)
        .bind(cant_go_back)
        .bind(access_code)
        .bind(ip_filter)
        .bind(due_at)
        .bind(lock_at)
        .bind(unlock_at)
        .bind(one_time_results)
        .bind(only_visible_to_overrides)
        .bind(anonymous_submissions)
        .bind(points_possible)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.context_id = scope.returned(__res.context_id)?;
    __res.assignment_id = scope.returned_opt(__res.assignment_id)?;
    __res.cloned_item_id = scope.returned_opt(__res.cloned_item_id)?;
    __res.last_assignment_id = scope.returned_opt(__res.last_assignment_id)?;
    __res.assignment_group_id = scope.returned_opt(__res.assignment_group_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

#[allow(clippy::too_many_arguments)]
pub async fn create_or_start_first_quiz_submission(
    pool: &PgPool,
    existing_settings_only_id: Option<i64>,
    quiz_id: i64,
    user_id: Option<i64>,
    temporary_user_code: Option<&str>,
    was_preview: Option<bool>,
    quiz_points_possible: Option<f64>,
    root_account_id: Option<i64>,
    quiz_version: i32,
    quiz_data_yaml: &str,
    validation_token: &str,
    end_at: Option<WideTime>,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    // `submission.submission_data = {}`: a plain Hash on every attempt
    let empty_sub_data = "--- {}\n";
    if let Some(id) = existing_settings_only_id {
        // `generate_submission` on a settings-only or completed submission
        // (a retake): the next attempt; the token stays (`before_create` only).
        { let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id.unwrap_or(0)).await?; let __r = sqlx::query(
            "UPDATE quiz_submissions \
             SET workflow_state = 'untaken', attempt = COALESCE(attempt, 0) + 1, quiz_version = $2, \
                 quiz_data = $3, quiz_points_possible = $4, \
                 validation_token = COALESCE(validation_token, $5), \
                 started_at = $6, end_at = $7, finished_at = NULL, \
                 score = NULL, fudge_points = NULL, score_before_regrade = NULL, \
                 submission_data = $8, was_preview = $9, \
                 question_references_fixed = true, updated_at = $6 \
             WHERE id = $1",
        )
        .bind(scope.stored(id)?)
        .bind(quiz_version)
        .bind(quiz_data_yaml)
        .bind(quiz_points_possible)
        .bind(validation_token)
        .bind(now)
        .bind(end_at)
        .bind(empty_sub_data)
        .bind(was_preview)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
        return Ok(id);
    }
    { let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id.unwrap_or(0)).await?; let __r: i64 = sqlx::query_scalar(
        "INSERT INTO quiz_submissions ( \
           quiz_id, user_id, temporary_user_code, workflow_state, attempt, quiz_version, \
           quiz_data, submission_data, quiz_points_possible, validation_token, \
           started_at, end_at, fudge_points, was_preview, \
           question_references_fixed, root_account_id, created_at, updated_at \
         ) VALUES ( \
           $1, $2, $11, 'untaken', 1, $3, \
           $4, $10, $5, $6, \
           $7, $8, NULL, $12, \
           true, $9, $7, $7 \
         ) RETURNING id",
    )
    .bind(scope.stored(quiz_id)?)
    .bind(scope.stored_opt(user_id)?)
    .bind(quiz_version)
    .bind(quiz_data_yaml)
    .bind(quiz_points_possible)
    .bind(validation_token)
    .bind(now)
    .bind(end_at)
    .bind(scope.stored_opt(root_account_id)?)
    .bind(empty_sub_data)
    .bind(temporary_user_code)
    .bind(was_preview)
    .fetch_one(&mut *scope.tx)
    .await?; let __r = scope.returned(__r)?; scope.tx.commit().await?; Ok(__r) }
}

/// `belongs_to :submission, touch: true`: each quiz submission save
/// touches the linked submission.
pub async fn touch_submission(pool: &PgPool, submission_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, submission_id).await?;
    sqlx::query("UPDATE submissions SET updated_at = $2 WHERE id = $1")
        .bind(scope.stored(submission_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn insert_quiz_submission_snapshot(
    pool: &PgPool,
    quiz_submission_id: i64,
    attempt: impl Into<Option<i32>>,
    data_yaml: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, 0).await?;
    sqlx::query(
        "INSERT INTO quiz_submission_snapshots \
           (quiz_submission_id, attempt, data, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $4)",
    )
    .bind(scope.stored(quiz_submission_id)?)
    .bind(attempt.into())
    .bind(data_yaml)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

// ============================================================================
// Wave 6 additions: grading periods, observers, new quizzes, versions, banks
// ============================================================================

#[derive(Debug, Clone, FromRow)]
pub struct GradingPeriodRow {
    pub id: i64,
    pub start_date: NaiveDateTime,
    pub end_date: NaiveDateTime,
    pub close_date: Option<NaiveDateTime>,
}

/// Active grading periods for a course, matching `GradingPeriod.for(course)`.
/// Uses course-level grading periods if any exist; otherwise inherits from the
/// course's enrollment term.
pub async fn course_grading_periods(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<GradingPeriodRow>, sqlx::Error> {
    let course_gps: Vec<GradingPeriodRow> = sqlx::query_as(
        "SELECT gp.id, gp.start_date, gp.end_date, gp.close_date \
         FROM grading_periods gp \
         JOIN grading_period_groups gpg ON gpg.id = gp.grading_period_group_id \
         WHERE gpg.course_id = $1 \
           AND gp.workflow_state <> 'deleted' \
           AND gpg.workflow_state <> 'deleted' \
         ORDER BY gp.start_date ASC, gp.id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    if !course_gps.is_empty() {
        return Ok(course_gps);
    }
    sqlx::query_as(
        "SELECT gp.id, gp.start_date, gp.end_date, gp.close_date \
         FROM grading_periods gp \
         JOIN grading_period_groups gpg ON gpg.id = gp.grading_period_group_id \
         JOIN enrollment_terms et ON et.grading_period_group_id = gpg.id \
         JOIN courses c ON c.enrollment_term_id = et.id \
         WHERE c.id = $1 \
           AND gp.workflow_state <> 'deleted' \
           AND gpg.workflow_state <> 'deleted' \
         ORDER BY gp.start_date ASC, gp.id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Student user IDs observed by `observer_user_id` in `course_id`
/// (`ObserverEnrollment.observed_student_ids(course, user)`).
pub async fn observed_student_ids_for_observer(
    pool: &PgPool,
    course_id: i64,
    observer_user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT associated_user_id \
         FROM enrollments \
         WHERE course_id = $1 \
           AND user_id = $2 \
           AND type = 'ObserverEnrollment' \
           AND workflow_state NOT IN ('deleted', 'rejected', 'inactive') \
           AND associated_user_id IS NOT NULL",
    )
    .bind(course_id)
    .bind(observer_user_id)
    .fetch_all(pool)
    .await
}

/// Active student user IDs observed by `observer_user_id` in `course_id`
/// (`ObserverEnrollment.observed_students(course, user)`).
pub async fn observed_active_student_ids_for_observer(
    pool: &PgPool,
    course_id: i64,
    observer_user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.associated_user_id \
         FROM enrollments e \
         WHERE e.course_id = $1 \
           AND e.user_id = $2 \
           AND e.type = 'ObserverEnrollment' \
           AND e.workflow_state IN ('active', 'invited', 'creation_pending', 'completed') \
           AND e.associated_user_id IS NOT NULL \
           AND EXISTS ( \
             SELECT 1 FROM enrollments e2 \
             WHERE e2.course_id = e.course_id \
               AND e2.user_id = e.associated_user_id \
               AND e2.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
               AND e2.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
           )",
    )
    .bind(course_id)
    .bind(observer_user_id)
    .fetch_all(pool)
    .await
}

/// Active student section IDs grouped by `user_id` for a set of users in a course.
pub async fn user_student_section_ids_multi(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<HashMap<i64, Vec<i64>>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT DISTINCT user_id, course_section_id \
         FROM enrollments \
         WHERE course_id = $1 \
           AND user_id = ANY($2) \
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment') \
           AND workflow_state NOT IN ('deleted', 'rejected', 'inactive') \
           AND course_section_id IS NOT NULL",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await?;
    let mut map: HashMap<i64, Vec<i64>> = HashMap::new();
    for (uid, sid) in rows {
        map.entry(uid).or_default().push(sid);
    }
    Ok(map)
}

/// Full `Assignment` row for `QuizzesNext::QuizSerializer` (`all_quizzes` & `quizzes#index`).
#[derive(Debug, Clone, FromRow)]
pub struct NewQuizFullRow {
    pub id: i64,
    pub context_id: i64,
    pub title: Option<String>,
    pub description: Option<String>,
    pub due_at: Option<WideTime>,
    pub lock_at: Option<WideTime>,
    pub unlock_at: Option<WideTime>,
    pub workflow_state: String,
    pub points_possible: Option<f64>,
    pub assignment_group_id: Option<i64>,
    pub migration_id: Option<String>,
    pub only_visible_to_overrides: bool,
    pub post_to_sis: bool,
    pub allowed_attempts: Option<i32>,
    pub duplicate_of_id: Option<i64>,
    pub duplicate_of_context_id: Option<i64>,
    pub duplicate_of_title: Option<String>,
    pub migrate_from_id: Option<i64>,
    pub settings: Option<String>,
    pub moderated_grading: bool,
    pub final_grader_id: Option<i64>,
}

pub async fn list_course_new_quiz_assignments_full(
    pool: &PgPool,
    course_id: i64,
    only_published: bool,
    search_term: Option<&str>,
) -> Result<Vec<NewQuizFullRow>, sqlx::Error> {
    let mut sql = String::from(
        "SELECT a.id, a.context_id, a.title, a.description, a.due_at, a.lock_at, a.unlock_at, \
                a.workflow_state, a.points_possible, a.assignment_group_id, a.migration_id, \
                a.only_visible_to_overrides, a.post_to_sis, a.allowed_attempts, \
                a.duplicate_of_id, orig.context_id AS duplicate_of_context_id, \
                orig.title AS duplicate_of_title, a.migrate_from_id, \
                a.settings::text AS settings, a.moderated_grading, a.final_grader_id \
         FROM assignments a \
         LEFT JOIN assignments orig ON orig.id = a.duplicate_of_id \
         WHERE a.context_id = $1 AND a.context_type = 'Course' \
           AND a.workflow_state <> 'deleted' \
           AND a.submission_types = 'external_tool' \
           AND EXISTS ( \
             SELECT 1 FROM content_tags ct \
             JOIN context_external_tools cet ON cet.id = ct.content_id \
             WHERE ct.context_type = 'Assignment' \
               AND ct.context_id = a.id \
               AND ct.content_type = 'ContextExternalTool' \
               AND cet.tool_id = 'Quizzes 2' \
           )",
    );
    if only_published {
        sql.push_str(" AND a.workflow_state = 'published'");
    }
    if search_term.is_some() {
        sql.push_str(" AND LOWER(COALESCE(a.title, '')) LIKE $2");
    }
    sql.push_str(" ORDER BY a.position ASC NULLS LAST, a.id ASC");

    let mut q = sqlx::query_as::<_, NewQuizFullRow>(&sql).bind(course_id);
    if let Some(term) = search_term {
        let escaped = escape_like(&term.to_lowercase());
        q = q.bind(format!("%{escaped}%"));
    }
    q.fetch_all(pool).await
}

/// One assignment as a `NewQuizFullRow`, whatever its submission types
/// (`ContentExport`'s `migrated_quiz`, before the assignment has its tool).
pub async fn new_quiz_assignment_full_by_id(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
) -> Result<Option<NewQuizFullRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id, a.context_id, a.title, a.description, a.due_at, a.lock_at, a.unlock_at, \
                a.workflow_state, a.points_possible, a.assignment_group_id, a.migration_id, \
                a.only_visible_to_overrides, a.post_to_sis, a.allowed_attempts, \
                a.duplicate_of_id, orig.context_id AS duplicate_of_context_id, \
                orig.title AS duplicate_of_title, a.migrate_from_id, \
                a.settings::text AS settings, a.moderated_grading, a.final_grader_id \
         FROM assignments a \
         LEFT JOIN assignments orig ON orig.id = a.duplicate_of_id \
         WHERE a.id = $2 AND a.context_id = $1 AND a.context_type = 'Course'",
    )
    .bind(course_id)
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

/// All `versions` rows for a `Quizzes::QuizSubmission` ordered by `number ASC`.
pub async fn list_quiz_submission_versions(
    pool: &PgPool,
    quiz_submission_id: i64,
) -> Result<Vec<(i32, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT number, yaml FROM versions \
         WHERE versionable_type = 'Quizzes::QuizSubmission' \
           AND versionable_id = $1 \
         ORDER BY number ASC",
    )
    .bind(quiz_submission_id)
    .fetch_all(pool)
    .await
}

/// Group metadata for `ASSIGNMENT_OVERRIDES` (`Group` overrides).
#[derive(Debug, Clone, FromRow)]
pub struct GroupOverrideMeta {
    pub id: i64,
    pub name: Option<String>,
    pub group_category_id: Option<i64>,
    pub non_collaborative: bool,
}

pub async fn groups_override_meta(
    pool: &PgPool,
    group_ids: &[i64],
) -> Result<HashMap<i64, GroupOverrideMeta>, sqlx::Error> {
    if group_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<GroupOverrideMeta> = sqlx::query_as(
        "SELECT id, name, group_category_id, non_collaborative \
         FROM groups WHERE id = ANY($1)",
    )
    .bind(group_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r)).collect())
}

/// Check if user has a bookmarked question bank entry.
pub async fn user_has_bookmarked_bank(
    pool: &PgPool,
    bank_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM assessment_question_bank_users \
           WHERE assessment_question_bank_id = $1 AND user_id = $2 \
         )",
    )
    .bind(bank_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Check if a quiz's context modules have any lock (unlock_at or prerequisites or sequential progress).
pub async fn quiz_modules_have_locks(
    pool: &PgPool,
    course_id: i64,
    quiz_id: i64,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM content_tags ct \
           JOIN context_modules cm ON cm.id = ct.context_module_id \
           WHERE ct.context_id = $1 AND ct.context_type = 'Course' \
             AND ct.content_type = 'Quizzes::Quiz' AND ct.content_id = $2 \
             AND ct.workflow_state <> 'deleted' AND cm.workflow_state = 'active' \
             AND ( \
               (cm.unlock_at IS NOT NULL AND cm.unlock_at > $3) \
               OR (cm.prerequisites IS NOT NULL AND cm.prerequisites <> '' AND cm.prerequisites <> '--- []\n') \
               OR cm.require_sequential_progress = true \
             ) \
         )",
    )
    .bind(course_id)
    .bind(quiz_id)
    .bind(now)
    .fetch_one(pool)
    .await
}

/// Update quiz dates, workflow_state, published_at, assignment_group_id, quiz_type, points_possible,
/// and all standard quiz attributes in one query.
#[allow(clippy::too_many_arguments)]
pub async fn update_quiz_full_fields(
    pool: &PgPool,
    quiz_id: i64,
    title: Option<&str>,
    description: Option<&str>,
    quiz_type: Option<&str>,
    assignment_group_id: Option<i64>,
    assignment_id: Option<i64>,
    workflow_state: &str,
    published_at: Option<NaiveDateTime>,
    points_possible: Option<f64>,
    due_at: Option<WideTime>,
    lock_at: Option<WideTime>,
    unlock_at: Option<WideTime>,
    time_limit: Option<i32>,
    disable_timer_autosubmission: bool,
    shuffle_answers: bool,
    hide_results: Option<&str>,
    show_correct_answers: bool,
    show_correct_answers_last_attempt: bool,
    show_correct_answers_at: Option<WideTime>,
    hide_correct_answers_at: Option<WideTime>,
    allowed_attempts: Option<i32>,
    scoring_policy: Option<&str>,
    one_question_at_a_time: bool,
    cant_go_back: bool,
    access_code: Option<&str>,
    ip_filter: Option<&str>,
    one_time_results: bool,
    only_visible_to_overrides: bool,
    anonymous_submissions: bool,
    require_lockdown_browser: bool,
    require_lockdown_browser_for_results: bool,
    require_lockdown_browser_monitor: bool,
    lockdown_browser_monitor_data: Option<&str>,
    quiz_data: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id.unwrap_or(0)).await?;
    sqlx::query(
        "UPDATE quizzes SET \
           title = $2, description = $3, quiz_type = $4, \
           assignment_group_id = $5, assignment_id = $6, \
           workflow_state = $7, published_at = $8, points_possible = $9, \
           due_at = $10, lock_at = $11, unlock_at = $12, \
           time_limit = $13, disable_timer_autosubmission = $14, \
           shuffle_answers = $15, hide_results = $16, \
           show_correct_answers = $17, show_correct_answers_last_attempt = $18, \
           show_correct_answers_at = $19, hide_correct_answers_at = $20, \
           allowed_attempts = $21, scoring_policy = $22, \
           one_question_at_a_time = $23, cant_go_back = $24, \
           access_code = $25, ip_filter = $26, one_time_results = $27, \
           only_visible_to_overrides = $28, anonymous_submissions = $29, \
           require_lockdown_browser = $30, \
           require_lockdown_browser_for_results = $31, \
           require_lockdown_browser_monitor = $32, \
           lockdown_browser_monitor_data = $33, \
           quiz_data = COALESCE($34, quiz_data), \
           updated_at = $35 \
         WHERE id = $1",
    )
    .bind(scope.stored(quiz_id)?)
    .bind(title)
    .bind(description)
    .bind(quiz_type)
    .bind(scope.stored_opt(assignment_group_id)?)
    .bind(scope.stored_opt(assignment_id)?)
    .bind(workflow_state)
    .bind(published_at)
    .bind(points_possible)
    .bind(due_at)
    .bind(lock_at)
    .bind(unlock_at)
    .bind(time_limit)
    .bind(disable_timer_autosubmission)
    .bind(shuffle_answers)
    .bind(hide_results)
    .bind(show_correct_answers)
    .bind(show_correct_answers_last_attempt)
    .bind(show_correct_answers_at)
    .bind(hide_correct_answers_at)
    .bind(allowed_attempts)
    .bind(scoring_policy)
    .bind(one_question_at_a_time)
    .bind(cant_go_back)
    .bind(access_code)
    .bind(ip_filter)
    .bind(one_time_results)
    .bind(only_visible_to_overrides)
    .bind(anonymous_submissions)
    .bind(require_lockdown_browser)
    .bind(require_lockdown_browser_for_results)
    .bind(require_lockdown_browser_monitor)
    .bind(lockdown_browser_monitor_data)
    .bind(quiz_data)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Sync updated quiz fields to its linked Assignment row (`Quizzes::Quiz#update_assignment`).
#[allow(clippy::too_many_arguments)]
pub async fn sync_quiz_linked_assignment(
    pool: &PgPool,
    assignment_id: i64,
    title: Option<&str>,
    description: Option<&str>,
    due_at: Option<WideTime>,
    lock_at: Option<WideTime>,
    unlock_at: Option<WideTime>,
    points_possible: Option<f64>,
    assignment_group_id: Option<i64>,
    workflow_state: &str,
    only_visible_to_overrides: bool,
    allowed_attempts: Option<i32>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    sqlx::query(
        "UPDATE assignments SET \
           title = $2, description = $3, due_at = $4, lock_at = $5, unlock_at = $6, \
           points_possible = $7, \
           assignment_group_id = COALESCE($8, assignment_group_id), \
           workflow_state = $9, only_visible_to_overrides = $10, \
           allowed_attempts = $11, updated_at = $12 \
         WHERE id = $1 AND (title, description, due_at, lock_at, unlock_at, points_possible, \
           assignment_group_id, workflow_state, only_visible_to_overrides, allowed_attempts) \
           IS DISTINCT FROM ($2, $3, $4, $5, $6, $7, COALESCE($8, assignment_group_id), $9, $10, $11)",
    )
    .bind(scope.stored(assignment_id)?)
    .bind(title)
    .bind(description)
    .bind(due_at)
    .bind(lock_at)
    .bind(unlock_at)
    .bind(points_possible)
    .bind(scope.stored_opt(assignment_group_id)?)
    .bind(workflow_state)
    .bind(only_visible_to_overrides)
    .bind(allowed_attempts)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Create a linked Assignment for a newly created graded quiz (`Quizzes::Quiz#build_assignment`).
#[allow(clippy::too_many_arguments)]
pub async fn insert_quiz_linked_assignment(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    assignment_group_id: i64,
    title: &str,
    description: Option<&str>,
    due_at: Option<WideTime>,
    lock_at: Option<WideTime>,
    unlock_at: Option<WideTime>,
    points_possible: Option<f64>,
    workflow_state: &str,
    only_visible_to_overrides: bool,
    allowed_attempts: Option<i32>,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    insert_quiz_linked_assignment_in_zone(
        pool, course_id, root_account_id, assignment_group_id, title, description, due_at,
        lock_at, unlock_at, points_possible, workflow_state, only_visible_to_overrides,
        allowed_attempts, now, due_at,
    ).await
}

/// Assignment#due_at= records all_day_date in the course time zone.
pub async fn insert_quiz_linked_assignment_in_zone(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    assignment_group_id: i64,
    title: &str,
    description: Option<&str>,
    due_at: Option<WideTime>,
    lock_at: Option<WideTime>,
    unlock_at: Option<WideTime>,
    points_possible: Option<f64>,
    workflow_state: &str,
    only_visible_to_overrides: bool,
    allowed_attempts: Option<i32>,
    now: NaiveDateTime,
    local_due_at: Option<WideTime>,
) -> Result<i64, sqlx::Error> {
    let pos: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(position), 0) + 1 FROM assignments \
         WHERE context_id = $1 AND context_type = 'Course' AND assignment_group_id = $2 \
           AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .bind(assignment_group_id)
    .fetch_one(pool)
    .await?;
    let id: i64 = { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __raw = sqlx::query_scalar(
        "INSERT INTO assignments \
           (context_id, context_type, root_account_id, assignment_group_id, \
            title, description, due_at, lock_at, unlock_at, points_possible, \
            submission_types, grading_type, workflow_state, muted, \
            only_visible_to_overrides, allowed_attempts, position, \
            lti_context_id, created_at, updated_at) \
         VALUES ($1, 'Course', $2, $3, \
                 $4, $5, $6, $7, $8, $9, \
                 'online_quiz', 'points', $10, true, \
                 $11, $12, $13, \
                 gen_random_uuid()::text, $14, $14) \
         RETURNING id",
    )
    .bind(scope.stored(course_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(scope.stored(assignment_group_id)?)
    .bind(title)
    .bind(description)
    .bind(due_at)
    .bind(lock_at)
    .bind(unlock_at)
    .bind(points_possible)
    .bind(workflow_state)
    .bind(only_visible_to_overrides)
    .bind(allowed_attempts)
    .bind(pos)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; __r };
    if let Some(local) = local_due_at {
        set_assignment_all_day(pool, id, local.representative.hour() == 23 && local.representative.minute() == 59, Some(local.civil_date())).await?;
    }
    // `Quiz#build_assignment`'s save versions it (title, due date, group,
    // workflow), before the quiz's `update_assignment` syncs the rest unversioned
    let mut attrs = crate::assignment_versions::load_attrs(pool, id).await.map_err(|e| match e {
        crate::assignment_versions::VersionError::Db(e) => e,
        crate::assignment_versions::VersionError::Unsupported(r) => sqlx::Error::Protocol(r.into()),
    })?;
    for synced in ["points_possible", "description", "lock_at", "unlock_at"] {
        attrs.set(synced, canvas_core::yaml::Value::Nil);
    }
    crate::assignment_versions::insert_version_now(pool, id, &attrs.new_record_version_yaml(), now).await?;
    Ok(id)
}

/// First active assignment group ID for a course, creating a default "Assignments" group if none exists.
// write-safety: a lazy find-or-create; Rails' rerun finds the row
pub async fn ensure_default_assignment_group_id(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    if let Some(id) = sqlx::query_scalar::<_, i64>(
        "SELECT id FROM assignment_groups \
         WHERE context_id = $1 AND context_type = 'Course' \
           AND workflow_state <> 'deleted' \
         ORDER BY position ASC NULLS LAST, id ASC LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?
    {
        return Ok(id);
    }
    let grp = create_default_course_assignment_group(pool, course_id, root_account_id, now).await?;
    Ok(grp.0)
}

/// Look up an active `AssessmentQuestionBank`'s `(context_type, context_id)`.
/// A bank's context and whether it is active, in any workflow state.
pub async fn find_assessment_question_bank_ctx(
    pool: &PgPool,
    bank_id: i64,
) -> Result<Option<(String, i64, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT COALESCE(context_type, ''), COALESCE(context_id, 0), \
                workflow_state = 'active' \
         FROM assessment_question_banks \
         WHERE id = $1 LIMIT 1",
    )
    .bind(bank_id)
    .fetch_optional(pool)
    .await
}

/// Ordered student user IDs in a course including inactive enrollments, matching
/// `Course#students_visible_to(user, include: :inactive).order_by_sortable_name`
/// (`collation` is `best_unicode_collation_key`'s, a fixed name).
pub async fn course_students_ordered_with_inactive(
    pool: &PgPool,
    course_id: i64,
    limited_section_ids: Option<&[i64]>,
    collation: &'static str,
) -> Result<Vec<i64>, sqlx::Error> {
    if let Some(secs) = limited_section_ids {
        sqlx::query_scalar(&format!(
            "SELECT u.id FROM users u \
             JOIN enrollments e ON e.user_id = u.id \
             WHERE e.course_id = $1 \
               AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
               AND e.workflow_state IN ('active', 'invited', 'creation_pending', 'completed', 'inactive') \
               AND e.course_section_id = ANY($2) \
             GROUP BY u.id, u.sortable_name \
             ORDER BY (u.sortable_name COLLATE public.\"{collation}\") ASC, u.id ASC",
        ))
        .bind(course_id)
        .bind(secs)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_scalar(&format!(
            "SELECT u.id FROM users u \
             JOIN enrollments e ON e.user_id = u.id \
             WHERE e.course_id = $1 \
               AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
               AND e.workflow_state IN ('active', 'invited', 'creation_pending', 'completed', 'inactive') \
             GROUP BY u.id, u.sortable_name \
             ORDER BY (u.sortable_name COLLATE public.\"{collation}\") ASC, u.id ASC",
        ))
        .bind(course_id)
        .fetch_all(pool)
        .await
    }
}

/// Set `assignment_id` on an existing quiz row.
pub async fn set_quiz_assignment_id(
    pool: &PgPool,
    quiz_id: i64,
    assignment_id: i64,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    sqlx::query("UPDATE quizzes SET assignment_id = $2 WHERE id = $1")
        .bind(scope.stored(quiz_id)?)
        .bind(scope.stored(assignment_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Soft-delete a linked assignment when destroying a quiz (`Quizzes::Quiz#destroy`).
pub async fn soft_delete_assignment(
    pool: &PgPool,
    assignment_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    sqlx::query(
        "UPDATE assignments SET workflow_state = 'deleted', updated_at = $2 \
         WHERE id = $1",
    )
    .bind(scope.stored(assignment_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Read raw `users.preferences` YAML for a user.
pub async fn user_preferences_raw(
    pool: &PgPool,
    user_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(Option<String>,)> = sqlx::query_as(
        "SELECT preferences FROM users WHERE id = $1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.and_then(|(p,)| p))
}

/// `Quizzes::QuizzesController#lock_results`: sets `has_seen_results = true`
/// via `update_all` (does not touch `updated_at`).
pub async fn mark_quiz_submission_results_seen(
    pool: &PgPool,
    quiz_submission_id: i64,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_submission_id).await?;
    sqlx::query("UPDATE quiz_submissions SET has_seen_results = true WHERE id = $1")
        .bind(scope.stored(quiz_submission_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Returns true if `Submission#mark_read(user)` would change state (i.e. `read_state(user) != 'read'`).
pub async fn submission_needs_mark_read(
    pool: &PgPool,
    submission_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    // Check explicit ContentParticipation first
    let cp_states: Vec<(String,)> = sqlx::query_as(
        "SELECT workflow_state FROM content_participations
         WHERE content_type = 'Submission' AND content_id = $1 AND user_id = $2",
    )
    .bind(submission_id)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    if !cp_states.is_empty() {
        return Ok(cp_states.iter().any(|(s,)| s != "read"));
    }

    let row: Option<(Option<NaiveDateTime>, Option<String>, Option<f64>, Option<i64>, String)> =
        sqlx::query_as(
            "SELECT s.posted_at, s.grade, s.score, s.user_id, a.workflow_state
             FROM submissions s
             JOIN assignments a ON a.id = s.assignment_id
             WHERE s.id = $1",
        )
        .bind(submission_id)
        .fetch_optional(pool)
        .await?;
    let Some((posted_at, grade, score, sub_uid, asg_ws)) = row else {
        return Ok(false);
    };
    if asg_ws == "deleted" || posted_at.is_none() || sub_uid.is_none() {
        return Ok(false);
    }
    if grade.is_some() || score.is_some() {
        return Ok(true);
    }
    let has_other_comment: (bool,) = sqlx::query_as(
        "SELECT EXISTS(
           SELECT 1 FROM submission_comments
           WHERE submission_id = $1 AND author_id IS DISTINCT FROM $2 AND hidden IS NOT TRUE
         )",
    )
    .bind(submission_id)
    .bind(sub_uid)
    .fetch_one(pool)
    .await?;
    Ok(has_other_comment.0)
}

// ============================================================================
// Quiz Questions CRUD & AssessmentQuestion helpers
// ============================================================================

/// Row from `public.assessment_questions`.
#[derive(Debug, Clone, FromRow)]
pub struct AssessmentQuestionRow {
    pub id: i64,
    pub name: Option<String>,
    pub question_data: Option<String>,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub workflow_state: Option<String>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub assessment_question_bank_id: Option<i64>,
    pub deleted_at: Option<NaiveDateTime>,
    pub migration_id: Option<String>,
    pub position: Option<i32>,
    pub root_account_id: Option<i64>,
}

const AQ_COLS: &str = "\
    id, name, question_data, context_id, context_type, workflow_state, \
    created_at, updated_at, assessment_question_bank_id, deleted_at, \
    migration_id, position, root_account_id";

pub async fn max_question_position_in_group(
    pool: &PgPool,
    quiz_group_id: i64,
) -> Result<i32, sqlx::Error> {
    let m: Option<i32> = sqlx::query_scalar(
        "SELECT MAX(position) FROM quiz_questions \
         WHERE quiz_group_id = $1 AND (workflow_state = 'active' OR workflow_state IS NULL)",
    )
    .bind(quiz_group_id)
    .fetch_one(pool)
    .await?;
    Ok(m.unwrap_or(0))
}

// write-safety: a lazy find-or-create; Rails' rerun finds the row
pub async fn find_or_create_unfiled_bank(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    if let Some(id) = sqlx::query_scalar::<_, i64>(
        "SELECT id FROM assessment_question_banks \
         WHERE context_type = $1 AND context_id = $2 \
           AND title = 'Unfiled Questions' AND workflow_state = 'active' \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(context_type)
    .bind(context_id)
    .fetch_optional(pool)
    .await?
    {
        return Ok(id);
    }
    { let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?; let __r = sqlx::query_scalar(
        "INSERT INTO assessment_question_banks \
           (context_type, context_id, title, workflow_state, created_at, updated_at, root_account_id) \
         VALUES ($1, $2, 'Unfiled Questions', 'active', $3, $3, $4) \
         RETURNING id",
    )
    .bind(context_type)
    .bind(scope.stored(context_id)?)
    .bind(now)
    .bind(scope.stored(root_account_id)?)
    .fetch_one(&mut *scope.tx)
    .await?; let __r = scope.returned(__r)?; scope.tx.commit().await?; Ok(__r) }
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_assessment_question(
    pool: &PgPool,
    bank_id: i64,
    _context_type: &str,
    _context_id: i64,
    name: &str,
    question_data: &str,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<AssessmentQuestionRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    let max_pos: Option<i32> = sqlx::query_scalar(
        "SELECT MAX(position) FROM assessment_questions WHERE assessment_question_bank_id = $1",
    )
    .bind(scope.stored(bank_id)?)
    .fetch_one(&mut *scope.tx)
    .await?;
    let next_pos = max_pos.unwrap_or(0) + 1;
    let sql = format!(
        "INSERT INTO assessment_questions \
           (assessment_question_bank_id, name, question_data, workflow_state, position, \
            root_account_id, created_at, updated_at) \
         VALUES ($1, $2, $3, 'active', $4, $5, $6, $6) \
         RETURNING {AQ_COLS}"
    );
    let row: AssessmentQuestionRow = sqlx::query_as(&sql)
        .bind(scope.stored(bank_id)?)
        .bind(name)
        .bind(question_data)
        .bind(next_pos)
        .bind(scope.stored(root_account_id)?)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await?;
    let _ = sqlx::query(
        "UPDATE assessment_question_banks SET updated_at = $2 WHERE id = $1",
    )
    .bind(scope.stored(bank_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await;
    let mut __res = row;
    __res.id = scope.returned(__res.id)?;
    __res.context_id = scope.returned_opt(__res.context_id)?;
    __res.assessment_question_bank_id = scope.returned_opt(__res.assessment_question_bank_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_quiz_question(
    pool: &PgPool,
    quiz_id: i64,
    quiz_group_id: Option<i64>,
    assessment_question_id: Option<i64>,
    assessment_question_version: Option<i32>,
    position: i32,
    question_data: &str,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<QuizQuestionRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    let mut __res: QuizQuestionRow = {
    let sql = format!(
        "INSERT INTO quiz_questions \
           (quiz_id, quiz_group_id, assessment_question_id, assessment_question_version, \
            position, question_data, workflow_state, root_account_id, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, 'active', $7, $8, $8) \
         RETURNING {QUESTION_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(scope.stored(quiz_id)?)
        .bind(scope.stored_opt(quiz_group_id)?)
        .bind(scope.stored_opt(assessment_question_id)?)
        .bind(assessment_question_version)
        .bind(position)
        .bind(question_data)
        .bind(scope.stored(root_account_id)?)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.quiz_id = scope.returned_opt(__res.quiz_id)?;
    __res.quiz_group_id = scope.returned_opt(__res.quiz_group_id)?;
    __res.assessment_question_id = scope.returned_opt(__res.assessment_question_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Quiz#link_assignment_overrides updates even deleted overrides. Only
/// active membership rows follow the assignment link.
pub async fn linked_override_ids(pool: &PgPool, quiz: i64, assignment: Option<i64>) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM assignment_overrides WHERE quiz_id = $1 OR assignment_id = $2 ORDER BY id",
    ).bind(quiz).bind(assignment).fetch_all(pool).await
}

pub async fn link_quiz_overrides(
    pool: &PgPool, quiz: i64, assignment: Option<i64>, quiz_version: i32, assignment_version: Option<i32>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment.unwrap_or(0)).await?;
    sqlx::query(
        "UPDATE assignment_overrides
             SET quiz_id = $1, assignment_id = $2, quiz_version = $3, assignment_version = $4, updated_at = $5
           WHERE (quiz_id = $1 OR assignment_id = $2)
             AND (quiz_id, assignment_id, quiz_version, assignment_version) IS DISTINCT FROM ($1, $2, $3, $4)",
    ).bind(scope.stored(quiz)?).bind(scope.stored_opt(assignment)?).bind(quiz_version).bind(assignment_version).bind(now)
        .execute(&mut *scope.tx).await?;
    sqlx::query(
        "UPDATE assignment_override_students SET quiz_id = $1, assignment_id = $2
          WHERE workflow_state = 'active' AND (quiz_id = $1 OR assignment_id = $2)",
    ).bind(scope.stored(quiz)?).bind(scope.stored_opt(assignment)?).execute(&mut *scope.tx).await?;
    scope.tx.commit().await
}

/// Links a newly built assignment to its quiz, before `did_edit`'s save.
pub async fn set_quiz_assignment(pool: &PgPool, quiz_id: i64, assignment_id: i64, assignment_group_id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    sqlx::query("UPDATE quizzes SET assignment_id = $2, assignment_group_id = $3 WHERE id = $1")
        .bind(scope.stored(quiz_id)?)
        .bind(scope.stored(assignment_id)?)
        .bind(scope.stored(assignment_group_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// QuizzesController#update saves did_edit without versioning before
/// attempting the override batch, even if that batch is later rejected.
pub async fn did_edit_without_version(pool: &PgPool, id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE quizzes SET workflow_state = 'edited', updated_at = $2 WHERE id = $1 AND workflow_state = 'created'")
        .bind(scope.stored(id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `built`: the assignment and group `build_assignment` gave this save.
/// `assignment.points_possible`, for `Quiz#current_points_possible`.
pub async fn assignment_points_possible(pool: &PgPool, assignment_id: i64) -> Result<Option<f64>, sqlx::Error> {
    sqlx::query_scalar::<_, Option<f64>>("SELECT points_possible FROM assignments WHERE id = $1")
        .bind(assignment_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

pub async fn mark_quiz_did_edit(
    pool: &PgPool,
    before: &crate::assignment_versions::RowAttrs,
    built: Option<(i64, i64)>,
    points_possible: Option<f64>,
    unpublished_question_count: i32,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    use canvas_core::yaml::Value as Y;
    let quiz_id = before.id;
    let changed = { let mut scope = crate::shards::WriteScope::for_parent(pool, before.id).await?; let __r = sqlx::query(
        "UPDATE quizzes SET workflow_state = 'edited', points_possible = $3, \
           unpublished_question_count = $4, updated_at = $2 \
         WHERE id = $1 AND workflow_state = 'created'",
    )
    .bind(scope.stored(quiz_id)?)
    .bind(now)
    .bind(points_possible)
    .bind(unpublished_question_count)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r }
    .rows_affected();
    if changed == 0 {
        return Ok(());
    }
    crate::quiz_versions::set_last_assignment_id(pool, before).await?;
    let last_assignment_id = match before.get("assignment_id") {
        Some(Y::Int(a)) => Some(*a),
        _ => None,
    };
    let assignment_id = built.map(|(a, _)| a).or(last_assignment_id);
    if let Some(aid) = assignment_id {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, before.id).await?; let __r = sqlx::query("UPDATE assignments SET points_possible = $2, updated_at = $3 WHERE id = $1")
            .bind(scope.stored(aid)?)
            .bind(points_possible)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
    }
    let mut saved = before.clone();
    saved.set("workflow_state", Y::Str("edited".into()));
    saved.set("updated_at", crate::assignment_versions::yaml_time(now));
    saved.set("points_possible", points_possible.map_or(Y::Nil, Y::Float));
    saved.set("unpublished_question_count", Y::Int(unpublished_question_count.into()));
    if let Some((aid, group_id)) = built {
        let local_aid = crate::shards::relative_id_for_parent(pool, aid, quiz_id).await?;
        let local_gid = crate::shards::relative_id_for_parent(pool, group_id, quiz_id).await?;
        saved.set("assignment_id", Y::Int(local_aid));
        saved.set("assignment_group_id", Y::Int(local_gid));
    }
    if let Some(aid) = last_assignment_id {
        saved.set("last_assignment_id", Y::Int(aid));
    }
    // `did_edit`'s save callbacks read these attributes before SimplyVersioned
    // enumerates the rest in schema order (Rails' lazy attribute set).
    let leading: &[&str] = if built.is_some() {
        &[
            "context_id", "workflow_state", "context_type", "title", "points_possible", "description",
            "assignment_id", "cant_go_back", "show_correct_answers_last_attempt",
            "require_lockdown_browser_for_results", "assignment_group_id", "question_count", "quiz_type",
            "due_at", "lock_at", "unlock_at",
        ]
    } else if last_assignment_id.is_some() {
        &[
            "context_id", "workflow_state", "context_type", "title", "points_possible", "description",
            "cant_go_back", "assignment_id", "last_assignment_id", "require_lockdown_browser_for_results",
            "question_count", "quiz_type", "due_at", "lock_at", "unlock_at",
        ]
    } else {
        &[]
    };
    insert_quiz_version(pool, quiz_id, &saved.version_yaml(leading), now).await?;
    Ok(())
}

pub async fn find_assessment_question(
    pool: &PgPool,
    id: i64,
) -> Result<Option<AssessmentQuestionRow>, sqlx::Error> {
    let sql = format!("SELECT {AQ_COLS} FROM assessment_questions WHERE id = $1");
    sqlx::query_as(&sql).bind(id).fetch_optional(pool).await
}

pub async fn find_assessment_questions_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<AssessmentQuestionRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!("SELECT {AQ_COLS} FROM assessment_questions WHERE id = ANY($1)");
    sqlx::query_as(&sql).bind(ids).fetch_all(pool).await
}

pub async fn find_assessment_question_bank_title(
    pool: &PgPool,
    bank_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(Option<String>,)> = sqlx::query_as(
        "SELECT title FROM assessment_question_banks WHERE id = $1",
    )
    .bind(bank_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.and_then(|(t,)| t))
}

pub async fn count_quiz_questions_for_aq(
    pool: &PgPool,
    aq_id: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM quiz_questions WHERE assessment_question_id = $1",
    )
    .bind(aq_id)
    .fetch_one(pool)
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn update_quiz_question(
    pool: &PgPool,
    id: i64,
    quiz_group_id: Option<i64>,
    assessment_question_id: Option<i64>,
    assessment_question_version: Option<i32>,
    position: i32,
    question_data: &str,
    now: NaiveDateTime,
) -> Result<QuizQuestionRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: QuizQuestionRow = {
    let sql = format!(
        "UPDATE quiz_questions \
         SET quiz_group_id = $2, assessment_question_id = $3, \
             assessment_question_version = $4, position = $5, \
             question_data = $6, updated_at = $7 \
         WHERE id = $1 RETURNING {QUESTION_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(scope.stored(id)?)
        .bind(scope.stored_opt(quiz_group_id)?)
        .bind(scope.stored_opt(assessment_question_id)?)
        .bind(assessment_question_version)
        .bind(position)
        .bind(question_data)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.quiz_id = scope.returned_opt(__res.quiz_id)?;
    __res.quiz_group_id = scope.returned_opt(__res.quiz_group_id)?;
    __res.assessment_question_id = scope.returned_opt(__res.assessment_question_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}


// ============================================================================
// Question Banks & Assessment Questions CRUD helpers
// ============================================================================

/// Row from `public.assessment_question_banks`.
#[derive(Debug, Clone, FromRow)]
pub struct AssessmentQuestionBankRow {
    pub id: i64,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub title: Option<String>,
    pub workflow_state: String,
    pub deleted_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub migration_id: Option<String>,
    pub root_account_id: Option<i64>,
}

/// Row from `public.assessment_question_bank_users`.
#[derive(Debug, Clone, FromRow)]
pub struct AssessmentQuestionBankUserRow {
    pub id: i64,
    pub assessment_question_bank_id: i64,
    pub user_id: i64,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

const AQB_COLS: &str = "\
    id, context_id, context_type, title, workflow_state, deleted_at, \
    created_at, updated_at, migration_id, root_account_id";

pub async fn find_assessment_question_bank(
    pool: &PgPool,
    bank_id: i64,
) -> Result<Option<AssessmentQuestionBankRow>, sqlx::Error> {
    let sql = format!("SELECT {AQB_COLS} FROM assessment_question_banks WHERE id = $1");
    sqlx::query_as(&sql).bind(bank_id).fetch_optional(pool).await
}

pub async fn list_active_banks_for_context(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
) -> Result<Vec<AssessmentQuestionBankRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {AQB_COLS} FROM assessment_question_banks \
         WHERE context_type = $1 AND context_id = $2 AND workflow_state <> 'deleted'"
    );
    sqlx::query_as(&sql)
        .bind(context_type)
        .bind(context_id)
        .fetch_all(pool)
        .await
}

pub async fn list_inherited_banks(
    pool: &PgPool, parents: &[i64],
) -> Result<Vec<AssessmentQuestionBankRow>, sqlx::Error> {
    if !parents.is_empty() {
        return list_active_banks_for_accounts(pool, parents).await;
    }
    let sql = format!("SELECT {AQB_COLS} FROM assessment_question_banks WHERE workflow_state <> 'deleted'");
    sqlx::query_as(&sql).fetch_all(pool).await
}

pub async fn list_active_banks_for_accounts(
    pool: &PgPool,
    account_ids: &[i64],
) -> Result<Vec<AssessmentQuestionBankRow>, sqlx::Error> {
    if account_ids.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!(
        "SELECT {AQB_COLS} FROM assessment_question_banks \
         WHERE context_type = 'Account' AND context_id = ANY($1) AND workflow_state <> 'deleted'"
    );
    sqlx::query_as(&sql)
        .bind(account_ids)
        .fetch_all(pool)
        .await
}

pub async fn list_bookmarked_banks_for_user(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<AssessmentQuestionBankRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT b.id, b.context_id, b.context_type, b.title, b.workflow_state, \
                b.deleted_at, b.created_at, b.updated_at, b.migration_id, b.root_account_id \
         FROM assessment_question_banks b \
         JOIN assessment_question_bank_users u ON u.assessment_question_bank_id = b.id \
         WHERE u.user_id = $1 AND b.workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn user_bookmarked_bank_ids(
    pool: &PgPool,
    user_id: i64,
    bank_ids: &[i64],
) -> Result<HashSet<i64>, sqlx::Error> {
    if bank_ids.is_empty() {
        return Ok(HashSet::new());
    }
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT assessment_question_bank_id FROM assessment_question_bank_users \
         WHERE user_id = $1 AND assessment_question_bank_id = ANY($2)",
    )
    .bind(user_id)
    .bind(bank_ids)
    .fetch_all(pool)
    .await?;
    Ok(ids.into_iter().collect())
}

pub async fn count_active_questions_by_bank_ids(
    pool: &PgPool,
    bank_ids: &[i64],
) -> Result<HashMap<i64, i64>, sqlx::Error> {
    if bank_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT assessment_question_bank_id, COUNT(*) \
         FROM assessment_questions \
         WHERE assessment_question_bank_id = ANY($1) \
           AND (workflow_state IS NULL OR workflow_state <> 'deleted') \
         GROUP BY assessment_question_bank_id",
    )
    .bind(bank_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

pub async fn course_short_names(
    pool: &PgPool,
    course_ids: &[i64],
) -> Result<HashMap<i64, String>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, COALESCE(course_code, '') \
         FROM courses WHERE id = ANY($1)",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

pub async fn account_short_names(
    pool: &PgPool,
    account_ids: &[i64],
) -> Result<HashMap<i64, String>, sqlx::Error> {
    if account_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, COALESCE(name, '') \
         FROM accounts WHERE id = ANY($1)",
    )
    .bind(account_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

pub async fn list_active_assessment_questions(
    pool: &PgPool,
    bank_id: i64,
) -> Result<Vec<AssessmentQuestionRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {AQ_COLS} FROM assessment_questions \
         WHERE assessment_question_bank_id = $1 \
           AND (workflow_state IS NULL OR workflow_state <> 'deleted') \
         ORDER BY name, position, created_at"
    );
    sqlx::query_as(&sql).bind(bank_id).fetch_all(pool).await
}

/// `bank.assessment_questions.active.count`
pub async fn count_active_assessment_questions(pool: &PgPool, bank_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM assessment_questions \
         WHERE assessment_question_bank_id = $1 AND (assessment_questions.workflow_state<>'deleted')",
    )
    .bind(bank_id)
    .fetch_one(pool)
    .await
}

/// One page of `bank.assessment_questions.active.order(:position)`: the
/// association's own order, then `position`, with Rails' LIMIT and OFFSET
/// (ties sort as Postgres sorts that query).
pub async fn page_active_assessment_questions(
    pool: &PgPool,
    bank_id: i64,
    limit: i64,
    offset: i64,
) -> Result<Vec<AssessmentQuestionRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {AQ_COLS} FROM assessment_questions \
         WHERE assessment_question_bank_id = $1 AND (assessment_questions.workflow_state<>'deleted') \
         ORDER BY assessment_questions.name, assessment_questions.position, assessment_questions.created_at, \
           assessment_questions.position ASC LIMIT $2 OFFSET $3"
    );
    sqlx::query_as(&sql).bind(bank_id).bind(limit).bind(offset).fetch_all(pool).await
}

pub async fn insert_assessment_question_bank(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    title: &str,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<AssessmentQuestionBankRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;
    let mut __res: AssessmentQuestionBankRow = {
    let sql = format!(
        "INSERT INTO assessment_question_banks \
           (context_type, context_id, title, workflow_state, root_account_id, created_at, updated_at) \
         VALUES ($1, $2, $3, 'active', $4, $5, $5) \
         RETURNING {AQB_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(context_type)
        .bind(scope.stored(context_id)?)
        .bind(title)
        .bind(scope.stored(root_account_id)?)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.context_id = scope.returned_opt(__res.context_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn update_assessment_question_bank_title(
    pool: &PgPool,
    bank_id: i64,
    title: &str,
    now: NaiveDateTime,
) -> Result<AssessmentQuestionBankRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, bank_id).await?;
    let mut __res: AssessmentQuestionBankRow = {
    let sql = format!(
        "UPDATE assessment_question_banks \
         SET title = $2, updated_at = $3 \
         WHERE id = $1 \
         RETURNING {AQB_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(scope.stored(bank_id)?)
        .bind(title)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.context_id = scope.returned_opt(__res.context_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn soft_delete_assessment_question_bank(
    pool: &PgPool,
    bank_id: i64,
    now: NaiveDateTime,
) -> Result<AssessmentQuestionBankRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, bank_id).await?;
    let mut __res: AssessmentQuestionBankRow = {
    let sql = format!(
        "UPDATE assessment_question_banks \
         SET workflow_state = 'deleted', deleted_at = $2, updated_at = $2 \
         WHERE id = $1 \
         RETURNING {AQB_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(scope.stored(bank_id)?)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.context_id = scope.returned_opt(__res.context_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn bookmark_bank_for_user(
    pool: &PgPool,
    bank_id: i64,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<AssessmentQuestionBankUserRow, sqlx::Error> {
    if let Some(existing) = sqlx::query_as::<_, AssessmentQuestionBankUserRow>(
        "SELECT id, assessment_question_bank_id, user_id, created_at, updated_at \
         FROM assessment_question_bank_users \
         WHERE assessment_question_bank_id = $1 AND user_id = $2 \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(bank_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?
    {
        return Ok(existing);
    }
    { let mut scope = crate::shards::WriteScope::for_parent(pool, bank_id).await?; let mut __r: AssessmentQuestionBankUserRow = sqlx::query_as(
        "INSERT INTO assessment_question_bank_users \
           (assessment_question_bank_id, user_id, created_at, updated_at) \
         VALUES ($1, $2, $3, $3) \
         RETURNING id, assessment_question_bank_id, user_id, created_at, updated_at",
    )
    .bind(scope.stored(bank_id)?)
    .bind(scope.stored(user_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?;
    __r.id = scope.returned(__r.id)?;
    __r.assessment_question_bank_id = scope.returned(__r.assessment_question_bank_id)?;
    __r.user_id = scope.returned(__r.user_id)?;
    scope.tx.commit().await?; Ok(__r) }
}

pub async fn unbookmark_bank_for_user(
    pool: &PgPool,
    bank_id: i64,
    user_id: i64,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let res = sqlx::query(
        "DELETE FROM assessment_question_bank_users \
         WHERE assessment_question_bank_id = $1 AND user_id = $2",
    )
    .bind(scope.stored(bank_id)?)
    .bind(scope.stored(user_id)?)
    .execute(&mut *scope.tx)
    .await?;
    let __res = res.rows_affected() as i64;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn bank_has_learning_outcome_alignments(
    pool: &PgPool,
    bank_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM content_tags \
           WHERE content_type = 'AssessmentQuestionBank' AND content_id = $1 \
             AND tag_type = 'learning_outcome' AND workflow_state <> 'deleted' \
         )",
    )
    .bind(bank_id)
    .fetch_one(pool)
    .await
}

pub async fn move_assessment_questions_to_bank(
    pool: &PgPool,
    from_bank_id: i64,
    ids: &[i64],
    to_bank_id: i64,
) -> Result<(), sqlx::Error> {
    if ids.is_empty() {
        return Ok(());
    }

    let mut scope = crate::shards::WriteScope::for_parent(pool, from_bank_id).await?;    sqlx::query(
        "UPDATE assessment_questions \
         SET assessment_question_bank_id = $3 \
         WHERE assessment_question_bank_id = $1 AND id = ANY($2)",
    )
    .bind(scope.stored(from_bank_id)?)
    .bind(scope.stored_slice(ids)?)
    .bind(scope.stored(to_bank_id)?)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn copy_assessment_questions_to_bank(
    pool: &PgPool,
    from_bank_id: i64,
    ids: &[i64],
    to_bank_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if ids.is_empty() {
        return Ok(());
    }

    let mut scope = crate::shards::WriteScope::for_parent(pool, from_bank_id).await?;    let sql = format!(
        "SELECT {AQ_COLS} FROM assessment_questions \
         WHERE assessment_question_bank_id = $1 AND id = ANY($2) \
         ORDER BY name, position, created_at"
    );
    let rows: Vec<AssessmentQuestionRow> = sqlx::query_as(&sql)
        .bind(scope.stored(from_bank_id)?)
        .bind(scope.stored_slice(ids)?)
        .fetch_all(&mut *scope.tx)
        .await?;
    let mut pos: i32 = sqlx::query_scalar::<_, Option<i32>>(
        "SELECT MAX(position) FROM assessment_questions \
         WHERE assessment_question_bank_id = $1",
    )
    .bind(scope.stored(to_bank_id)?)
    .fetch_one(&mut *scope.tx)
    .await?
    .unwrap_or(0);
    for r in rows {
        pos += 1;
        sqlx::query(
            "INSERT INTO assessment_questions \
               (name, question_data, context_id, context_type, workflow_state, \
                assessment_question_bank_id, deleted_at, migration_id, position, \
                root_account_id, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $11)",
        )
        .bind(r.name)
        .bind(r.question_data)
        .bind(r.context_id)
        .bind(r.context_type)
        .bind(r.workflow_state.unwrap_or_else(|| "active".into()))
        .bind(scope.stored(to_bank_id)?)
        .bind(r.deleted_at)
        .bind(r.migration_id)
        .bind(pos)
        .bind(r.root_account_id)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

pub async fn touch_assessment_question_banks(
    pool: &PgPool,
    bank_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if bank_ids.is_empty() {
        return Ok(());
    }

    let mut scope = crate::shards::WriteScope::for_any(pool, bank_ids).await?;    sqlx::query(
        "UPDATE assessment_question_banks SET updated_at = $2 WHERE id = ANY($1)",
    )
    .bind(scope.stored_slice(bank_ids)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn update_assessment_question_independent(
    pool: &PgPool,
    aq_id: i64,
    name: &str,
    question_data: &str,
    now: NaiveDateTime,
) -> Result<AssessmentQuestionRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, aq_id).await?;
    let mut __res: AssessmentQuestionRow = {
    let sql = format!(
        "UPDATE assessment_questions \
         SET name = $2, question_data = $3, workflow_state = 'independently_edited', updated_at = $4 \
         WHERE id = $1 \
         RETURNING {AQ_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(scope.stored(aq_id)?)
        .bind(name)
        .bind(question_data)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.context_id = scope.returned_opt(__res.context_id)?;
    __res.assessment_question_bank_id = scope.returned_opt(__res.assessment_question_bank_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn insert_assessment_question_version(
    pool: &PgPool,
    aq_id: i64,
    yaml: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, aq_id).await?;
    let next_num: i32 = sqlx::query_scalar::<_, Option<i32>>(
        "SELECT MAX(number) FROM versions \
         WHERE versionable_type = 'AssessmentQuestion' AND versionable_id = $1",
    )
    .bind(scope.stored(aq_id)?)
    .fetch_one(&mut *scope.tx)
    .await?
    .unwrap_or(0)
        + 1;
    sqlx::query(
        &format!(
        "INSERT INTO {table} (versionable_id, versionable_type, number, yaml, created_at) \
         VALUES ($1, 'AssessmentQuestion', $2, $3, $4)",
        table = crate::assignment_versions::versions_table(aq_id),
    ),
    )
    .bind(scope.stored(aq_id)?)
    .bind(next_num)
    .bind(yaml)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn soft_delete_assessment_question(
    pool: &PgPool,
    aq_id: i64,
    now: NaiveDateTime,
) -> Result<AssessmentQuestionRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, aq_id).await?;
    let mut __res: AssessmentQuestionRow = {
    let sql = format!(
        "UPDATE assessment_questions \
         SET workflow_state = 'deleted', deleted_at = $2, updated_at = $2 \
         WHERE id = $1 \
         RETURNING {AQ_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(scope.stored(aq_id)?)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.context_id = scope.returned_opt(__res.context_id)?;
    __res.assessment_question_bank_id = scope.returned_opt(__res.assessment_question_bank_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

// ============================================================================
// Classic Quiz Web Writes helpers
// ============================================================================

#[derive(Debug, Clone, FromRow)]
pub struct AssignmentGroupArRow {
    pub id: i64,
    pub name: Option<String>,
    pub rules: Option<String>,
    pub default_assignment_name: Option<String>,
    pub position: Option<i32>,
    pub assignment_weighting_scheme: Option<String>,
    pub group_weight: Option<f64>,
    pub context_id: i64,
    pub context_type: String,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub cloned_item_id: Option<i64>,
    pub context_code: Option<String>,
    pub migration_id: Option<String>,
    pub sis_source_id: Option<String>,
    pub integration_data: Option<String>,
    pub root_account_id: Option<i64>,
}

pub async fn find_assignment_group_ar(
    pool: &PgPool,
    group_id: i64,
) -> Result<Option<AssignmentGroupArRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, rules, default_assignment_name, position, \
                assignment_weighting_scheme, group_weight, context_id, context_type, \
                workflow_state, created_at, updated_at, cloned_item_id, context_code, \
                migration_id, sis_source_id, integration_data, root_account_id \
         FROM assignment_groups WHERE id = $1 LIMIT 1",
    )
    .bind(group_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_active_course_assignment_group_id(
    pool: &PgPool,
    course_id: i64,
    group_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM assignment_groups \
         WHERE context_id = $1 AND context_type = 'Course' AND id = $2 \
           AND workflow_state <> 'deleted' LIMIT 1",
    )
    .bind(course_id)
    .bind(group_id)
    .fetch_optional(pool)
    .await
}

#[derive(Debug, Clone, FromRow)]
pub struct AssignmentArRow {
    pub id: i64,
    pub title: Option<String>,
    pub description: Option<String>,
    pub due_at: Option<WideTime>,
    pub unlock_at: Option<WideTime>,
    pub lock_at: Option<WideTime>,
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
    pub peer_reviews_assigned: bool,
    pub peer_reviews: bool,
    pub automatic_peer_reviews: bool,
    pub all_day: bool,
    pub all_day_date: Option<chrono::NaiveDate>,
    pub could_be_locked: bool,
    pub cloned_item_id: Option<i64>,
    pub position: Option<i32>,
    pub migration_id: Option<String>,
    pub grade_group_students_individually: bool,
    pub anonymous_peer_reviews: bool,
    pub time_zone_edited: Option<String>,
    pub turnitin_enabled: bool,
    pub allowed_extensions: Option<String>,
    pub turnitin_settings: Option<String>,
    pub muted: bool,
    pub group_category_id: Option<i64>,
    pub freeze_on_copy: bool,
    pub copied: bool,
    pub only_visible_to_overrides: bool,
    pub post_to_sis: bool,
    pub integration_id: Option<String>,
    pub integration_data: Option<String>,
    pub turnitin_id: Option<i64>,
    pub moderated_grading: bool,
    pub grades_published_at: Option<NaiveDateTime>,
    pub omit_from_final_grade: bool,
    pub vericite_enabled: bool,
    pub intra_group_peer_reviews: bool,
    pub lti_context_id: Option<String>,
    pub anonymous_instructor_annotations: bool,
    pub duplicate_of_id: Option<i64>,
    pub anonymous_grading: Option<bool>,
    pub graders_anonymous_to_graders: Option<bool>,
    pub grader_count: Option<i32>,
    pub grader_comments_visible_to_graders: Option<bool>,
    pub grader_section_id: Option<i64>,
    pub final_grader_id: Option<i64>,
    pub grader_names_visible_to_final_grader: Option<bool>,
    pub duplication_started_at: Option<NaiveDateTime>,
    pub importing_started_at: Option<NaiveDateTime>,
    pub allowed_attempts: Option<i32>,
    pub root_account_id: i64,
    pub sis_source_id: Option<String>,
    pub migrate_from_id: Option<i64>,
    pub settings: Option<String>,
    pub annotatable_attachment_id: Option<i64>,
    pub important_dates: bool,
    pub hide_in_gradebook: bool,
    pub ab_guid: Vec<String>,
    pub parent_assignment_id: Option<i64>,
    pub sub_assignment_tag: Option<String>,
    pub has_sub_assignments: bool,
    pub rubric_self_assessment_enabled: bool,
    pub suppress_assignment: bool,
    pub peer_review_submission_required: bool,
    pub peer_review_across_sections: bool,
}

pub async fn find_assignment_ar(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<AssignmentArRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, title, description, due_at, unlock_at, lock_at, points_possible, \
                min_score, max_score, mastery_score, grading_type, submission_types, \
                workflow_state, context_id, context_type, assignment_group_id, \
                grading_standard_id, created_at, updated_at, submissions_downloads, \
                peer_review_count, peer_reviews_due_at, peer_reviews_assigned, peer_reviews, \
                automatic_peer_reviews, all_day, all_day_date, could_be_locked, \
                cloned_item_id, position, migration_id, grade_group_students_individually, \
                anonymous_peer_reviews, time_zone_edited, turnitin_enabled, \
                allowed_extensions, turnitin_settings, muted, group_category_id, \
                freeze_on_copy, copied, only_visible_to_overrides, post_to_sis, \
                integration_id, integration_data, turnitin_id, moderated_grading, \
                grades_published_at, omit_from_final_grade, vericite_enabled, \
                intra_group_peer_reviews, lti_context_id, anonymous_instructor_annotations, \
                duplicate_of_id, anonymous_grading, graders_anonymous_to_graders, \
                grader_count, grader_comments_visible_to_graders, grader_section_id, \
                final_grader_id, grader_names_visible_to_final_grader, \
                duplication_started_at, importing_started_at, allowed_attempts, \
                root_account_id, sis_source_id, migrate_from_id, settings::text AS settings, \
                annotatable_attachment_id, important_dates, hide_in_gradebook, ab_guid, \
                parent_assignment_id, sub_assignment_tag, has_sub_assignments, \
                rubric_self_assessment_enabled, suppress_assignment, \
                peer_review_submission_required, peer_review_across_sections \
         FROM assignments WHERE id = $1 LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

pub async fn update_assignment_post_sis_and_important_dates(
    pool: &PgPool,
    assignment_id: i64,
    post_to_sis: Option<bool>,
    important_dates: Option<bool>,
    suppress_assignment: Option<bool>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    sqlx::query(
        "UPDATE assignments \
         SET post_to_sis = COALESCE($2, post_to_sis), \
             important_dates = COALESCE($3, important_dates), \
             suppress_assignment = COALESCE($5, suppress_assignment), \
             updated_at = $4 \
         WHERE id = $1 AND (post_to_sis, important_dates, suppress_assignment) IS DISTINCT FROM \
           (COALESCE($2, post_to_sis), COALESCE($3, important_dates), COALESCE($5, suppress_assignment))",
    )
    .bind(scope.stored(assignment_id)?)
    .bind(post_to_sis)
    .bind(important_dates)
    .bind(now)
    .bind(suppress_assignment)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn update_quiz_counts_and_last_edited(
    pool: &PgPool,
    quiz_id: i64,
    question_count: i32,
    unpublished_question_count: i32,
    last_edited_at: Option<NaiveDateTime>,
    last_assignment_id: Option<i64>,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?;
    sqlx::query(
        "UPDATE quizzes \
         SET question_count = $2, \
             unpublished_question_count = $3, \
             last_edited_at = COALESCE($4, last_edited_at), \
             last_assignment_id = COALESCE($5, last_assignment_id) \
         WHERE id = $1",
    )
    .bind(scope.stored(quiz_id)?)
    .bind(question_count)
    .bind(unpublished_question_count)
    .bind(last_edited_at)
    .bind(scope.stored_opt(last_assignment_id)?)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn is_current_course_student(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM enrollments \
           WHERE course_id = $1 AND user_id = $2 \
             AND type IN ('StudentEnrollment', 'StudentViewEnrollment') \
             AND workflow_state IN ('active', 'invited', 'creation_pending', 'completed', 'inactive') \
         )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn insert_settings_only_quiz_submission(
    pool: &PgPool,
    quiz_id: i64,
    user_id: i64,
    submission_id: Option<i64>,
    quiz_points_possible: Option<f64>,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<QuizSubmissionRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    let mut __res: QuizSubmissionRow = {
    let sql = format!(
        "INSERT INTO quiz_submissions \
           (quiz_id, user_id, submission_id, quiz_points_possible, workflow_state, \
            root_account_id, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, 'settings_only', $5, $6, $6) \
         RETURNING {QS_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(scope.stored(quiz_id)?)
        .bind(scope.stored(user_id)?)
        .bind(scope.stored_opt(submission_id)?)
        .bind(quiz_points_possible)
        .bind(scope.stored(root_account_id)?)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.quiz_id = scope.returned(__res.quiz_id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.submission_id = scope.returned_opt(__res.submission_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

#[derive(Debug, Clone, FromRow)]
pub struct BankOutcomeAlignmentRow {
    pub learning_outcome_id: i64,
    pub short_description: String,
    pub mastery_score: Option<f64>,
}

pub async fn list_bank_outcome_alignments(
    pool: &PgPool,
    bank_id: i64,
) -> Result<Vec<BankOutcomeAlignmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT ct.learning_outcome_id, \
                COALESCE(lo.short_description, '') AS short_description, \
                ct.mastery_score \
         FROM content_tags ct \
         INNER JOIN learning_outcomes lo ON lo.id = ct.learning_outcome_id \
         WHERE ct.content_type = 'AssessmentQuestionBank' \
           AND ct.content_id = $1 \
           AND ct.tag_type = 'learning_outcome' \
           AND ct.workflow_state <> 'deleted' \
           AND ct.learning_outcome_id IS NOT NULL \
         ORDER BY LOWER(COALESCE(lo.short_description, '')) ASC, ct.id ASC",
    )
    .bind(bank_id)
    .fetch_all(pool)
    .await
}

pub async fn list_completed_quiz_submissions_for_quiz(
    pool: &PgPool,
    quiz_id: i64,
) -> Result<Vec<QuizSubmissionRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {QS_COLS} FROM quiz_submissions \
         WHERE quiz_id = $1 AND workflow_state IN ('complete', 'pending_review') \
         ORDER BY id ASC"
    );
    sqlx::query_as(&sql).bind(quiz_id).fetch_all(pool).await
}

#[allow(clippy::too_many_arguments)]
pub async fn update_quiz_submission_extension(
    pool: &PgPool,
    qs_id: i64,
    extra_attempts: i32,
    extra_time: Option<i32>,
    manually_unlocked: Option<bool>,
    has_seen_results: Option<bool>,
    end_at: Option<WideTime>,
    now: NaiveDateTime,
) -> Result<QuizSubmissionRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, qs_id).await?;
    let mut __res: QuizSubmissionRow = {
    let sql = format!(
        "UPDATE quiz_submissions \
         SET extra_attempts = $2, extra_time = $3, manually_unlocked = $4, \
             has_seen_results = $5, end_at = $6, updated_at = $7 \
         WHERE id = $1 \
         RETURNING {QS_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(scope.stored(qs_id)?)
        .bind(extra_attempts)
        .bind(extra_time)
        .bind(manually_unlocked)
        .bind(has_seen_results)
        .bind(end_at)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.quiz_id = scope.returned(__res.quiz_id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.submission_id = scope.returned_opt(__res.submission_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

#[allow(clippy::too_many_arguments)]
/// The `UPDATE` `SubmissionGrader#grade_submission`'s save issues (changed
/// attributes only; `mark_completed` already set `has_seen_results`).
pub async fn complete_quiz_submission_row(
    pool: &PgPool,
    qs_id: i64,
    submission_id: Option<i64>,
    score: f64,
    kept_score: f64,
    submission_data: &str,
    workflow_state: &str,
    finished_at: WideTime,
    quiz_points_possible: Option<f64>,
    now: NaiveDateTime,
) -> Result<QuizSubmissionRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, submission_id.unwrap_or(0)).await?;
    let mut __res: QuizSubmissionRow = {
    let sql = format!(
        "UPDATE quiz_submissions \
         SET submission_id = $2, score = $3, kept_score = $4, submission_data = $5, \
             workflow_state = $6, finished_at = $7, quiz_points_possible = $8, \
             manually_scored = false, score_before_regrade = NULL, manually_unlocked = NULL, \
             updated_at = $9 \
         WHERE id = $1 \
         RETURNING {QS_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(scope.stored(qs_id)?)
        .bind(scope.stored_opt(submission_id)?)
        .bind(score)
        .bind(kept_score)
        .bind(submission_data)
        .bind(workflow_state)
        .bind(finished_at)
        .bind(quiz_points_possible)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.quiz_id = scope.returned(__res.quiz_id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.submission_id = scope.returned_opt(__res.submission_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `QuizSubmission#mark_completed` (`update_all`, no callbacks).
pub async fn mark_quiz_submission_completed(pool: &PgPool, qs_id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, qs_id).await?;
    sqlx::query(
        "UPDATE quiz_submissions SET workflow_state = 'complete', has_seen_results = false \
         WHERE id = $1",
    )
    .bind(scope.stored(qs_id)?)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Whether the quiz or its assignment is a module item (`Quiz#context_module_action`
/// would touch progressions).
pub async fn quiz_in_any_module(
    pool: &PgPool,
    quiz_id: i64,
    assignment_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM content_tags \
           WHERE tag_type = 'context_module' AND workflow_state <> 'deleted' \
             AND ((content_type IN ('Quizzes::Quiz', 'Quiz') AND content_id = $1) \
               OR (content_type = 'Assignment' AND content_id = $2)))",
    )
    .bind(quiz_id)
    .bind(assignment_id.unwrap_or(0))
    .fetch_one(pool)
    .await
}

/// Quiz#current_quiz_question_regrades uses the first regrade for this
/// version with a non-disabled option and eagerly loads just those options.
pub async fn current_regrade_options(
    pool: &PgPool, quiz_id: i64, version: i64,
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT o.quiz_question_id, o.regrade_option
           FROM quiz_question_regrades o
          WHERE o.regrade_option != 'disabled' AND o.quiz_regrade_id = (
                SELECT qr.id FROM quiz_regrades qr
                  JOIN quiz_question_regrades q ON q.quiz_regrade_id = qr.id
                 WHERE qr.quiz_id = $1 AND qr.quiz_version = $2 AND q.regrade_option != 'disabled'
                 ORDER BY qr.id LIMIT 1)
          ORDER BY o.id",
    ).bind(quiz_id).bind(version).fetch_all(pool).await
}

pub async fn current_regrade_run(
    pool: &PgPool, quiz_id: i64, version: i64,
) -> Result<Option<(i64, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT qr.id, NOT EXISTS(SELECT 1 FROM quiz_regrade_runs r WHERE r.quiz_regrade_id = qr.id)
           FROM quiz_regrades qr
           JOIN quiz_question_regrades q ON q.quiz_regrade_id = qr.id
          WHERE qr.quiz_id = $1 AND qr.quiz_version = $2 AND q.regrade_option != 'disabled'
          ORDER BY qr.id LIMIT 1",
    ).bind(quiz_id).bind(version).fetch_optional(pool).await
}

pub async fn regrade_teacher_ids(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM enrollments
          WHERE course_id = $1 AND type = 'TeacherEnrollment' AND workflow_state IN ('active', 'invited')
          ORDER BY user_id",
    ).bind(course_id).fetch_all(pool).await
}

pub async fn start_regrade_run(pool: &PgPool, regrade_id: i64, now: NaiveDateTime) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, regrade_id).await?;
    let __res = {
    sqlx::query_scalar(
        "INSERT INTO quiz_regrade_runs (quiz_regrade_id, started_at, created_at, updated_at)
         VALUES ($1, $2, $2, $2) RETURNING id",
    ).bind(scope.stored(regrade_id)?).bind(now).fetch_one(&mut *scope.tx).await

    }?;
    let __res = scope.returned(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn finish_regrade_run(pool: &PgPool, id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE quiz_regrade_runs SET finished_at = $2, updated_at = $2 WHERE id = $1")
        .bind(scope.stored(id)?).bind(now).execute(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn save_regraded_attempt(
    pool: &PgPool, id: i64, data: &str, questions: &str, score: f64, kept: f64, now: NaiveDateTime,
) -> Result<QuizSubmissionRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: QuizSubmissionRow = {
    let sql = format!(
        "UPDATE quiz_submissions SET score_before_regrade = COALESCE(score_before_regrade, score),
             score = $2, kept_score = $3, submission_data = $4, quiz_data = $5, updated_at = $6
         WHERE id = $1 RETURNING {QS_COLS}"
    );
    sqlx::query_as(&sql).bind(scope.stored(id)?).bind(score).bind(kept).bind(data).bind(questions).bind(now)
        .fetch_one(&mut *scope.tx).await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.quiz_id = scope.returned(__res.quiz_id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.submission_id = scope.returned_opt(__res.submission_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// SubmissionGrader#questions_and_alignments uses the submitted assessment
/// question IDs, including generated questions in a random group.
#[derive(FromRow)]
pub struct QuizAlignment {
    pub tag_id: i64,
    pub outcome_id: i64,
    pub mastery_score: Option<f64>,
    pub outcome_data: Option<String>,
    pub questions: Vec<i64>,
}

pub async fn quiz_alignments(pool: &PgPool, ids: &[i64]) -> Result<Vec<QuizAlignment>, sqlx::Error> {
    if ids.is_empty() { return Ok(Vec::new()); }
    sqlx::query_as(
        "SELECT ct.id AS tag_id, ct.learning_outcome_id AS outcome_id, ct.mastery_score,
                lo.data AS outcome_data, array_agg(aq.id ORDER BY aq.id) AS questions
           FROM assessment_questions aq
           JOIN content_tags ct ON ct.content_id = aq.assessment_question_bank_id
           JOIN learning_outcomes lo ON lo.id = ct.learning_outcome_id
          WHERE aq.id = ANY($1) AND ct.content_type = 'AssessmentQuestionBank'
            AND ct.tag_type = 'learning_outcome' AND ct.workflow_state <> 'deleted'
          GROUP BY ct.id, ct.learning_outcome_id, ct.mastery_score, lo.id, lo.data ORDER BY ct.id",
    ).bind(ids).fetch_all(pool).await
}

pub struct QuizOutcomeScore {
    pub title: String,
    pub score: f64,
    pub possible: f64,
    pub percent: Option<f64>,
    pub mastery: Option<bool>,
}

pub struct QuizOutcomeAttempt {
    pub submission: i64,
    pub quiz: i64,
    pub course: i64,
    pub root_account: i64,
    pub user: i64,
    pub attempt: i32,
    pub finished: Option<NaiveDateTime>,
}

pub async fn save_quiz_result(
    pool: &PgPool, attempt: &QuizOutcomeAttempt, key: &QuizAlignment,
    grade: &QuizOutcomeScore, now: NaiveDateTime,
) -> Result<Option<(i64, bool, bool)>, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, attempt.course).await?;
    let local_tag_id = scope.stored(key.tag_id)?;
    let local_outcome_id = scope.stored(key.outcome_id)?;
    let local_user = scope.stored(attempt.user)?;
    let local_course = scope.stored(attempt.course)?;
    let local_quiz = scope.stored(attempt.quiz)?;
    let local_submission = scope.stored(attempt.submission)?;
    let local_root = scope.stored(attempt.root_account)?;
    let existing: Option<(i64, Option<i32>)> = sqlx::query_as(
        "SELECT id, attempt FROM learning_outcome_results
          WHERE content_tag_id = $1 AND user_id = $2 AND association_type = 'Quizzes::Quiz'
            AND association_id = $3 AND associated_asset_type = 'Quizzes::Quiz' AND associated_asset_id = $3
          ORDER BY id LIMIT 1",
    ).bind(local_tag_id).bind(local_user).bind(local_quiz).fetch_optional(&mut *scope.tx).await?;
    if let Some((id, Some(last))) = existing && last > attempt.attempt {
        return Ok(Some((scope.returned(id)?, false, true)));
    }
    if grade.possible == 0.0 {
        if let Some((id, _)) = existing {
            sqlx::query("DELETE FROM learning_outcome_question_results WHERE learning_outcome_result_id = $1")
                .bind(id).execute(&mut *scope.tx).await?;
            sqlx::query("DELETE FROM learning_outcome_results WHERE id = $1")
                .bind(id).execute(&mut *scope.tx).await?;
            scope.tx.commit().await?;
        }
        return Ok(None);
    }
    let id = if let Some((id, _)) = existing {
        sqlx::query(
            "UPDATE learning_outcome_results
                SET workflow_state = 'active', title = $2, score = $3, possible = $4, percent = $5,
                    mastery = $6, attempt = $7, submitted_at = $8, assessed_at = $9, updated_at = $9,
                    original_mastery = COALESCE(original_mastery, $6), artifact_id = $10,
                    artifact_type = 'Quizzes::QuizSubmission'
              WHERE id = $1",
        ).bind(id).bind(&grade.title).bind(grade.score).bind(grade.possible).bind(grade.percent)
            .bind(grade.mastery).bind(attempt.attempt).bind(attempt.finished).bind(now).bind(local_submission)
            .execute(&mut *scope.tx).await?;
        id
    } else {
        sqlx::query_scalar(
            "INSERT INTO learning_outcome_results
             (content_tag_id, learning_outcome_id, user_id, user_uuid, title, context_type, context_id,
              context_code, association_type, association_id, associated_asset_type, associated_asset_id,
              artifact_type, artifact_id, score, possible, percent, mastery, attempt, original_score,
              original_possible, original_mastery, submitted_at, assessed_at, created_at, updated_at,
              workflow_state, root_account_id, hide_points, hidden)
             SELECT $1, $2, users.id, users.uuid, $4, 'Course', $5, $6, 'Quizzes::Quiz', $7,
                    'Quizzes::Quiz', $7, 'Quizzes::QuizSubmission', $8, $9, $10, $11, $12, $13, $9,
                    $10, $12, $14, $15, $15, $15, 'active', $16, false, false
               FROM users WHERE users.id = $3 RETURNING id",
        ).bind(local_tag_id).bind(local_outcome_id).bind(local_user).bind(&grade.title)
            .bind(local_course).bind(format!("course_{}", attempt.course)).bind(local_quiz)
            .bind(local_submission).bind(grade.score).bind(grade.possible).bind(grade.percent)
            .bind(grade.mastery).bind(attempt.attempt).bind(attempt.finished).bind(now).bind(local_root)
            .fetch_one(&mut *scope.tx).await?
    };
    let returned_id = scope.returned(id)?;
    scope.tx.commit().await?;
    Ok(Some((returned_id, existing.is_none(), false)))
}

pub async fn save_question_result(
    pool: &PgPool, attempt: &QuizOutcomeAttempt, result: i64, outcome: i64, question: i64,
    grade: &QuizOutcomeScore, now: NaiveDateTime,
) -> Result<Option<(i64, bool)>, sqlx::Error> {
    let existing: Option<(i64, Option<i32>)> = sqlx::query_as(
        "SELECT id, attempt FROM learning_outcome_question_results
          WHERE learning_outcome_result_id = $1 AND associated_asset_type = 'AssessmentQuestion'
            AND associated_asset_id = $2 ORDER BY id LIMIT 1",
    ).bind(result).bind(question).fetch_optional(pool).await?;
    if let Some((id, last)) = existing {
        if grade.possible == 0.0 {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, outcome).await?; let __r = sqlx::query("DELETE FROM learning_outcome_question_results WHERE id = $1")
                .bind(id).execute(&mut *scope.tx).await?; scope.tx.commit().await?; __r };
            return Ok(None);
        }
        if last.is_some_and(|a| a > attempt.attempt) {
            // LearningOutcomeQuestionResult#update_version_data changes
            // earlier versions in place without changing the current row.
            use canvas_core::yaml::{self, Value as Y};
            let versions: Vec<(i64, String)> = sqlx::query_as(
                "SELECT id, yaml FROM versions
                  WHERE versionable_type = 'LearningOutcomeQuestionResult' AND versionable_id = $1",
            ).bind(id).fetch_all(pool).await?;
            for (vid, raw) in versions {
                let mut v = yaml::decode(&raw).map_err(|e| sqlx::Error::Protocol(e.to_string()))?;
                if v.get("attempt").and_then(Y::as_i64) != Some(i64::from(attempt.attempt)) {
                    continue;
                }
                if let Y::Hash(attrs) = &mut v {
                    for (key, value) in attrs {
                        match key.as_str() {
                            Some("score") => *value = Y::Float(grade.score),
                            Some("mastery") => *value = grade.mastery.map_or(Y::Nil, Y::Bool),
                            Some("possible") => *value = Y::Float(grade.possible),
                            Some("title") => *value = Y::Str(grade.title.clone()),
                            _ => {}
                        }
                    }
                }
                { let mut scope = crate::shards::WriteScope::for_parent(pool, outcome).await?; let __r = sqlx::query("UPDATE versions SET yaml = $2 WHERE id = $1")
                    .bind(vid).bind(yaml::encode(&v)).execute(&mut *scope.tx).await?; scope.tx.commit().await?; __r };
            }
            return Ok(None);
        }
        let saved = { let mut scope = crate::shards::WriteScope::for_parent(pool, outcome).await?; let __r = sqlx::query(
            "UPDATE learning_outcome_question_results
                SET title = $2, score = $3, possible = $4, percent = $5, mastery = $6, attempt = $7,
                    original_mastery = COALESCE(original_mastery, $6), submitted_at = $8,
                    assessed_at = $9, updated_at = $9 WHERE id = $1
                  AND (title, score, possible, percent, mastery, attempt, submitted_at, assessed_at)
                      IS DISTINCT FROM ($2, $3, $4, $5, $6, $7, $8, $9)",
        ).bind(id).bind(&grade.title).bind(grade.score).bind(grade.possible).bind(grade.percent)
            .bind(grade.mastery).bind(attempt.attempt).bind(attempt.finished).bind(now).execute(&mut *scope.tx).await?; scope.tx.commit().await?; __r };
        return Ok((saved.rows_affected() != 0).then_some((id, false)));
    }
    if grade.possible == 0.0 { return Ok(None); }
    let id = { let mut scope = crate::shards::WriteScope::for_parent(pool, outcome).await?; let __raw = sqlx::query_scalar(
        "INSERT INTO learning_outcome_question_results
         (learning_outcome_result_id, learning_outcome_id, associated_asset_type, associated_asset_id,
          score, possible, mastery, percent, attempt, title, original_score, original_possible, original_mastery,
          submitted_at, assessed_at, created_at, updated_at, root_account_id)
         VALUES ($1, $2, 'AssessmentQuestion', $3, $4, $5, $6, $7, $8, $9, $4, $5, $6, $10, $11, $11, $11, $12)
         RETURNING id",
    ).bind(scope.stored(result)?).bind(scope.stored(outcome)?).bind(scope.stored(question)?).bind(grade.score).bind(grade.possible)
        .bind(grade.mastery).bind(grade.percent).bind(attempt.attempt).bind(&grade.title)
        .bind(attempt.finished).bind(now).bind(attempt.root_account).fetch_one(&mut *scope.tx).await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; __r };
    Ok(Some((id, true)))
}

/// `Quiz#for_assignment?` (the assignment's `submission_types == "online_quiz"`).
pub async fn assignment_is_online_quiz(pool: &PgPool, assignment_id: i64) -> Result<bool, sqlx::Error> {
    let st: Option<Option<String>> =
        sqlx::query_scalar("SELECT submission_types FROM assignments WHERE id = $1")
            .bind(assignment_id)
            .fetch_optional(pool)
            .await?;
    Ok(st.flatten().as_deref() == Some("online_quiz"))
}

pub async fn submission_workflow_state(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT workflow_state FROM submissions WHERE assignment_id = $1 AND user_id = $2",
    )
    .bind(assignment_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// `question_answered` events an extractor compares against, newest first.
pub async fn question_answered_events(
    pool: &PgPool,
    qs_id: i64,
    attempt: i32,
    started_at: NaiveDateTime,
    created_at: NaiveDateTime,
) -> Result<Vec<Option<String>>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT event_data FROM quiz_submission_events \
         WHERE created_at >= $3 AND created_at <= $4 AND quiz_submission_id = $1 \
           AND attempt = $2 AND event_type = 'question_answered' \
         ORDER BY created_at DESC",
    )
    .bind(qs_id)
    .bind(attempt)
    .bind(started_at)
    .bind(created_at)
    .fetch_all(pool)
    .await
}

/// `PlannerHelper.complete_planner_override_for_quiz_submission`.
pub async fn complete_quiz_planner_override(
    pool: &PgPool,
    quiz_id: i64,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    sqlx::query(
        "INSERT INTO planner_overrides \
           (plannable_type, plannable_id, user_id, workflow_state, marked_complete, created_at, updated_at) \
         VALUES ('Quizzes::Quiz', $1, $2, 'active', true, $3, $3) \
         ON CONFLICT (plannable_type, plannable_id, user_id) DO UPDATE \
           SET marked_complete = true, \
               updated_at = CASE WHEN planner_overrides.marked_complete THEN planner_overrides.updated_at ELSE $3 END",
    )
    .bind(scope.stored(quiz_id)?)
    .bind(scope.stored(user_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `PlannerHelper.complete_planner_override_for_submission` for an
/// `online_quiz` submission: the quiz's override, else the assignment's.
pub async fn complete_existing_planner_override(
    pool: &PgPool,
    quiz_id: i64,
    assignment_id: i64,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM planner_overrides WHERE user_id = $3 AND \
           ((plannable_type = 'Quizzes::Quiz' AND plannable_id = $1) \
            OR (plannable_type = 'Assignment' AND plannable_id = $2)) \
         ORDER BY (plannable_type = 'Quizzes::Quiz') DESC LIMIT 1",
    )
    .bind(scope.stored(quiz_id)?)
    .bind(scope.stored(assignment_id)?)
    .bind(scope.stored(user_id)?)
    .fetch_optional(&mut *scope.tx)
    .await?;
    if let Some(id) = id {
        sqlx::query(
            "UPDATE planner_overrides SET marked_complete = true, updated_at = $2 \
             WHERE id = $1 AND NOT marked_complete",
        )
        .bind(id)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

/// `QuizSubmission#delete_ignores`.
pub async fn delete_quiz_submitting_ignores(
    pool: &PgPool,
    quiz_id: i64,
    user_id: i64,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    sqlx::query(
        "DELETE FROM ignores WHERE asset_type = 'Quizzes::Quiz' AND asset_id = $1 \
           AND user_id = $2 AND purpose = 'submitting'",
    )
    .bind(scope.stored(quiz_id)?)
    .bind(scope.stored(user_id)?)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn insert_quiz_submission_version(
    pool: &PgPool,
    qs_id: i64,
    yaml: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, qs_id).await?;
    let next_num: i32 = sqlx::query_scalar::<_, Option<i32>>(
        "SELECT MAX(number) FROM versions \
         WHERE versionable_type = 'Quizzes::QuizSubmission' AND versionable_id = $1",
    )
    .bind(scope.stored(qs_id)?)
    .fetch_one(&mut *scope.tx)
    .await?
    .unwrap_or(0)
        + 1;
    sqlx::query(
        &format!(
        "INSERT INTO {table} (versionable_id, versionable_type, number, yaml, created_at) \
         VALUES ($1, 'Quizzes::QuizSubmission', $2, $3, $4)",
        table = crate::assignment_versions::versions_table(qs_id),
    ),
    )
    .bind(scope.stored(qs_id)?)
    .bind(next_num)
    .bind(local_top_level_ids(qs_id, yaml))
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// SimplyVersioned writes `attributes.to_yaml`, whose ids are local to the
/// record's shard (`quiz_data` is stored local already).
fn local_top_level_ids(record_id: i64, yaml: &str) -> String {
    let shard = canvas_core::id::GlobalId(record_id).shard();
    if shard == 0 {
        return yaml.to_owned();
    }
    let mut out = String::with_capacity(yaml.len());
    for line in yaml.split_inclusive('\n') {
        let local = line.split_once(": ").and_then(|(key, val)| {
            let top_id = !key.starts_with([' ', '-']) && (key == "id" || key.ends_with("_id"));
            let id = canvas_core::id::GlobalId(val.trim_end().parse().ok().filter(|_| top_id)?);
            (id.shard() == shard).then(|| format!("{key}: {}{}", id.local(), if line.ends_with('\n') { "\n" } else { "" }))
        });
        out.push_str(local.as_deref().unwrap_or(line));
    }
    out
}

/// Whether `Time.zone` for a request is UTC: the user's `time_zone`, else the
/// domain root account's `default_time_zone`.
pub async fn request_time_zone_is_utc(
    pool: &PgPool,
    user_id: Option<i64>,
    root_account_id: i64,
) -> Result<bool, sqlx::Error> {
    let tz: Option<String> = sqlx::query_scalar(
        "SELECT COALESCE((SELECT NULLIF(time_zone, '') FROM users WHERE id = $1), \
                         (SELECT NULLIF(default_time_zone, '') FROM accounts WHERE id = $2))",
    )
    .bind(user_id.unwrap_or(0))
    .bind(root_account_id)
    .fetch_one(pool)
    .await?;
    Ok(matches!(tz.as_deref(), None | Some("UTC" | "Etc/UTC")))
}

/// The preview submission keyed by the session's `temporary_user_code`.
pub async fn find_preview_quiz_submission(
    pool: &PgPool,
    quiz_id: i64,
    code: &str,
) -> Result<Option<QuizSubmissionRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {QS_COLS} FROM quiz_submissions \
         WHERE quiz_id = $1 AND temporary_user_code = $2 AND user_id IS NULL ORDER BY id LIMIT 1"
    );
    sqlx::query_as(&sql).bind(quiz_id).bind(code).fetch_optional(pool).await
}

/// `Quiz#generate_submission(temporary_user_code, preview: true)`: find the
/// session's preview submission or build one, then restart it as a preview.
#[allow(clippy::too_many_arguments)]
pub async fn start_preview_quiz_submission(
    pool: &PgPool,
    existing: Option<&QuizSubmissionRow>,
    quiz_id: i64,
    code: &str,
    quiz_points_possible: Option<f64>,
    root_account_id: Option<i64>,
    quiz_version: i32,
    quiz_data_yaml: &str,
    validation_token: &str,
    end_at: Option<WideTime>,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let empty = "--- !ruby/hash:ActiveSupport::HashWithIndifferentAccess {}\n";
    if let Some(s) = existing {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?; let __r = sqlx::query(
            "UPDATE quiz_submissions \
             SET workflow_state = 'preview', attempt = COALESCE(attempt, 0) + 1, quiz_version = $2, \
                 quiz_data = $3, quiz_points_possible = $4, started_at = $5, end_at = $6, \
                 finished_at = NULL, score = NULL, fudge_points = NULL, score_before_regrade = NULL, \
                 submission_data = $7, was_preview = true, question_references_fixed = true, \
                 updated_at = $5 \
             WHERE id = $1",
        )
        .bind(scope.stored(s.id)?)
        .bind(quiz_version)
        .bind(quiz_data_yaml)
        .bind(quiz_points_possible)
        .bind(now)
        .bind(end_at)
        .bind(empty)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
        return Ok(s.id);
    }
    { let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?; let __raw = sqlx::query_scalar(
        "INSERT INTO quiz_submissions ( \
           quiz_id, temporary_user_code, workflow_state, attempt, quiz_version, \
           quiz_data, submission_data, quiz_points_possible, validation_token, \
           started_at, end_at, was_preview, question_references_fixed, root_account_id, \
           fudge_points, created_at, updated_at \
         ) VALUES ($1, $2, 'preview', 1, $3, $4, $5, $6, $7, $8, $9, true, true, $10, NULL, $8, $8) \
         RETURNING id",
    )
    .bind(scope.stored(quiz_id)?)
    .bind(code)
    .bind(quiz_version)
    .bind(quiz_data_yaml)
    // a new record's `submission_data = {}` serializes as a plain Hash
    .bind("--- {}\n")
    .bind(quiz_points_possible)
    .bind(validation_token)
    .bind(now)
    .bind(end_at)
    .bind(scope.stored_opt(root_account_id)?)
    .fetch_one(&mut *scope.tx)
    .await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; Ok(__r) }
}

/// `quiz.context_module_tags + assignment.context_module_tags`: (tag id, module id).
pub async fn quiz_module_tags(
    pool: &PgPool,
    quiz_id: i64,
    assignment_id: Option<i64>,
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT ct.id, ct.context_module_id FROM content_tags ct \
         WHERE ct.tag_type = 'context_module' AND ct.workflow_state <> 'deleted' \
           AND ct.context_module_id IS NOT NULL \
           AND ((ct.content_type IN ('Quizzes::Quiz', 'Quiz') AND ct.content_id = $1) \
             OR (ct.content_type = 'Assignment' AND ct.content_id = $2)) \
         ORDER BY (ct.content_type = 'Assignment'), ct.id",
    )
    .bind(quiz_id)
    .bind(assignment_id.unwrap_or(0))
    .fetch_all(pool)
    .await
}

/// Whether any of these modules could lock their items for a student:
/// unpublished or deleted, a future `unlock_at`, prerequisites, or sequential progress.
pub async fn modules_can_lock(
    pool: &PgPool,
    module_ids: &[i64],
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM context_modules cm WHERE cm.id = ANY($1) AND ( \
           cm.workflow_state <> 'active' \
           OR (cm.unlock_at IS NOT NULL AND cm.unlock_at > $2) \
           OR (cm.prerequisites IS NOT NULL AND cm.prerequisites <> '' AND cm.prerequisites <> E'--- []\\n') \
           OR cm.require_sequential_progress = true))",
    )
    .bind(module_ids)
    .bind(now)
    .fetch_one(pool)
    .await
}

pub async fn assignment_muted_points(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<(bool, Option<f64>), sqlx::Error> {
    let row: Option<(Option<bool>, Option<f64>)> = sqlx::query_as(
        "SELECT muted, points_possible::float8 FROM assignments WHERE id = $1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(m, p)| (m.unwrap_or(false), p)).unwrap_or((false, None)))
}

/// `ContextModuleProgression#update_requirement_met!`'s `save!`: new
/// requirements, `mark_as_outdated`.
pub async fn save_progression_requirements_met(
    pool: &PgPool,
    progression_id: i64,
    requirements_met: &str,
    now: NaiveDateTime,
) -> Result<crate::modules_rows::ProgressionRow, sqlx::Error> {
    { let mut scope = crate::shards::WriteScope::for_parent(pool, progression_id).await?; let __raw: crate::modules_rows::ProgressionRow = sqlx::query_as(
        "UPDATE context_module_progressions \
         SET requirements_met = $2, current = false, lock_version = lock_version + 1, updated_at = $3 \
         WHERE id = $1 \
         RETURNING id, context_module_id, user_id, requirements_met, workflow_state, \
                   created_at, updated_at, collapsed, current_position, completed_at, \
                   current, lock_version, evaluated_at, incomplete_requirements, root_account_id",
    )
    .bind(scope.stored(progression_id)?)
    .bind(requirements_met)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?; let __r = crate::modules_rows::returned_progression(&scope, __raw)?; scope.tx.commit().await?; Ok(__r) }
}

/// `QuizSubmission#update_submission_version`: rewrite one version in place.
pub async fn update_quiz_submission_version_yaml(
    pool: &PgPool,
    qs_id: i64,
    number: i64,
    yaml: &str,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, qs_id).await?;
    sqlx::query(
        "UPDATE versions SET yaml = $3 \
         WHERE versionable_type = 'Quizzes::QuizSubmission' AND versionable_id = $1 AND number = $2",
    )
    .bind(scope.stored(qs_id)?)
    .bind(number as i32)
    .bind(yaml)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// The `without_versioning(&:save)` of `update_scores`.
#[allow(clippy::too_many_arguments)]
pub async fn save_quiz_submission_scores(
    pool: &PgPool,
    qs_id: i64,
    submission_data: &str,
    score: f64,
    fudge_points: Option<f64>,
    workflow_state: &str,
    kept_score: f64,
    quiz_points_possible: Option<f64>,
    now: NaiveDateTime,
) -> Result<QuizSubmissionRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, qs_id).await?;
    let mut __res: QuizSubmissionRow = {
    let sql = format!(
        "UPDATE quiz_submissions \
         SET submission_data = $2, score = $3, fudge_points = $4, workflow_state = $5, \
             kept_score = $6, quiz_points_possible = $7, manually_scored = false, updated_at = $8 \
         WHERE id = $1 RETURNING {QS_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(scope.stored(qs_id)?)
        .bind(submission_data)
        .bind(score)
        .bind(fudge_points)
        .bind(workflow_state)
        .bind(kept_score)
        .bind(quiz_points_possible)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.quiz_id = scope.returned(__res.quiz_id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.submission_id = scope.returned_opt(__res.submission_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn submission_posted_and_root(
    pool: &PgPool,
    submission_id: i64,
) -> Result<(bool, i64), sqlx::Error> {
    let row: (Option<NaiveDateTime>, Option<i64>) = sqlx::query_as(
        "SELECT posted_at, root_account_id FROM submissions WHERE id = $1",
    )
    .bind(submission_id)
    .fetch_one(pool)
    .await?;
    Ok((row.0.is_some(), row.1.unwrap_or(0)))
}

pub async fn set_quiz_submission_submission_id(
    pool: &PgPool,
    qs_id: i64,
    submission_id: i64,
) -> Result<QuizSubmissionRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, submission_id).await?;
    let mut __res: QuizSubmissionRow = {
    let sql = format!(
        "UPDATE quiz_submissions SET submission_id = $2 WHERE id = $1 RETURNING {QS_COLS}"
    );
    sqlx::query_as(&sql).bind(scope.stored(qs_id)?).bind(scope.stored(submission_id)?).fetch_one(&mut *scope.tx).await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.quiz_id = scope.returned(__res.quiz_id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.submission_id = scope.returned_opt(__res.submission_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `@quiz.quiz_groups.exists?`
pub async fn quiz_has_groups(pool: &PgPool, quiz_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM quiz_groups WHERE quiz_id = $1)")
        .bind(quiz_id)
        .fetch_one(pool)
        .await
}

/// [`quiz_module_tags`] with each tag's position.
pub async fn quiz_module_tags_positioned(
    pool: &PgPool,
    quiz_id: i64,
    assignment_id: Option<i64>,
) -> Result<Vec<(i64, i64, Option<i32>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT ct.id, ct.context_module_id, ct.position FROM content_tags ct \
         WHERE ct.tag_type = 'context_module' AND ct.workflow_state <> 'deleted' \
           AND ct.context_module_id IS NOT NULL \
           AND ((ct.content_type IN ('Quizzes::Quiz', 'Quiz') AND ct.content_id = $1) \
             OR (ct.content_type = 'Assignment' AND ct.content_id = $2)) \
         ORDER BY (ct.content_type = 'Assignment'), ct.id",
    )
    .bind(quiz_id)
    .bind(assignment_id.unwrap_or(0))
    .fetch_all(pool)
    .await
}

/// Quiz submissions for `Quizzes::QuizStatistics` reports: `quiz.quiz_submissions.for_students(quiz)`
/// (not previews, by `course.all_real_student_ids`), or `.logged_out` when `logged_out`, narrowed
/// to `Enrollment.active.where(course_section_id: section_ids)` users when sections are given
/// (`section_course` adds the item analysis `course_id` condition). No `ORDER BY`, like Rails.
pub async fn statistics_quiz_submissions(
    pool: &PgPool,
    quiz_id: i64,
    course_id: i64,
    section_ids: Option<&[i64]>,
    section_course: bool,
    logged_out: bool,
) -> Result<Vec<QuizSubmissionRow>, sqlx::Error> {
    let who = if logged_out {
        "temporary_user_code IS NOT NULL AND NOT was_preview".to_string()
    } else {
        "(was_preview IS NULL OR NOT was_preview) AND user_id = ANY(ARRAY(\
         SELECT user_id FROM enrollments WHERE course_id = $2 \
         AND type = 'StudentEnrollment' AND workflow_state <> 'deleted'))"
            .to_string()
    };
    let sections = match section_ids {
        Some(_) if section_course => " AND user_id = ANY(ARRAY(SELECT DISTINCT user_id FROM enrollments \
             WHERE workflow_state <> 'deleted' AND course_section_id = ANY($3) AND course_id = $2))",
        Some(_) => " AND user_id = ANY(ARRAY(SELECT user_id FROM enrollments \
             WHERE workflow_state <> 'deleted' AND course_section_id = ANY($3)))",
        None => "",
    };
    let sql = format!(
        "SELECT {QS_COLS} FROM quiz_submissions WHERE quiz_id = $1 AND {who}{sections} \
         AND $2::bigint IS NOT NULL AND $3::bigint[] IS NOT NULL"
    );
    sqlx::query_as(&sql)
        .bind(quiz_id)
        .bind(course_id)
        .bind(section_ids.unwrap_or(&[]))
        .fetch_all(pool)
        .await
}

/// `User#name` for these ids.
pub async fn user_names(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as("SELECT id, name FROM users WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

/// `Course#active_now?`: started and not concluded, by the course's own
/// dates when it restricts enrollments to them, else by its term's.
pub async fn course_active_now(pool: &PgPool, course_id: i64, now: NaiveDateTime) -> Result<bool, sqlx::Error> {
    let row: Option<(bool, bool)> = sqlx::query_as(
        "SELECT \
           CASE WHEN COALESCE(c.restrict_enrollments_to_course_dates, false) \
                THEN c.start_at IS NULL OR c.start_at <= $2 ELSE t.start_at IS NULL OR t.start_at <= $2 END, \
           CASE WHEN COALESCE(c.restrict_enrollments_to_course_dates, false) \
                THEN c.conclude_at IS NULL OR c.conclude_at > $2 ELSE t.end_at IS NULL OR t.end_at > $2 END \
         FROM courses c LEFT JOIN enrollment_terms t ON t.id = c.enrollment_term_id WHERE c.id = $1",
    )
    .bind(course_id)
    .bind(now)
    .fetch_optional(pool)
    .await?;
    Ok(row.is_some_and(|(started, open)| started && open))
}

/// `Assignment#update_due_date_smart_alerts` for a published assignment in an
/// active course: `ScheduledSmartAlert.upsert` for a future due date, else
/// destroy the reminder.
pub async fn sync_due_date_smart_alert(
    pool: &PgPool,
    assignment_id: i64,
    due_at: Option<impl Into<WideTime>>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    match due_at.map(Into::into).filter(|d| *d >= now.into()) {
        None => {
            sqlx::query(
                "DELETE FROM scheduled_smart_alerts WHERE id = (SELECT id FROM scheduled_smart_alerts \
                 WHERE context_type = 'Assignment' AND context_id = $1 AND alert_type = 'due_date_reminder' ORDER BY id LIMIT 1)",
            )
            .bind(scope.stored(assignment_id)?)
            .execute(&mut *scope.tx)
            .await?;
        }
        Some(due) => {
            let updated = sqlx::query(
                "UPDATE scheduled_smart_alerts s SET due_at = $2, updated_at = CASE WHEN s.due_at = $2 THEN s.updated_at ELSE $3 END \
                 WHERE s.id = (SELECT x.id FROM scheduled_smart_alerts x JOIN assignments a ON a.id = $1 \
                   WHERE x.context_type = 'Assignment' AND x.context_id = $1 AND x.alert_type = 'due_date_reminder' \
                     AND x.root_account_id = a.root_account_id ORDER BY x.id LIMIT 1)",
            )
            .bind(scope.stored(assignment_id)?)
            .bind(due)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?
            .rows_affected();
            if updated == 0 {
                sqlx::query(
                    "INSERT INTO scheduled_smart_alerts (context_type, alert_type, context_id, due_at, root_account_id, created_at, updated_at) \
                     SELECT 'Assignment', 'due_date_reminder', a.id, $2, a.root_account_id, $3, $3 FROM assignments a WHERE a.id = $1",
                )
                .bind(scope.stored(assignment_id)?)
                .bind(due)
                .bind(now)
                .execute(&mut *scope.tx)
                .await?;
            }
        }
    }
    scope.tx.commit().await?;
    Ok(())
}

/// `assignment.assignment_overrides.exists?` (any workflow state).
pub async fn assignment_has_any_overrides(pool: &PgPool, assignment_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM assignment_overrides WHERE assignment_id = $1)")
        .bind(assignment_id)
        .fetch_one(pool)
        .await
}

/// `quiz.questions_regraded_since(created_at)`: distinct regraded questions
/// (not `disabled`) in the quiz's regrades made after `created_at`.
pub async fn questions_regraded_since(pool: &PgPool, quiz_id: i64, created_at: NaiveDateTime) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(DISTINCT qqr.quiz_question_id)::bigint FROM quiz_regrades qr \
         JOIN quiz_question_regrades qqr ON qqr.quiz_regrade_id = qr.id \
         WHERE qr.quiz_id = $1 AND qr.created_at > $2 AND qqr.regrade_option <> 'disabled'",
    )
    .bind(quiz_id)
    .bind(created_at)
    .fetch_one(pool)
    .await
}

/// `(number, created_at, yaml)` of every version of a quiz submission, oldest first.
pub async fn quiz_submission_versions_with_times(
    pool: &PgPool,
    quiz_submission_id: i64,
) -> Result<Vec<(i32, NaiveDateTime, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT number, created_at, yaml FROM versions \
         WHERE versionable_type = 'Quizzes::QuizSubmission' AND versionable_id = $1 ORDER BY number ASC",
    )
    .bind(quiz_submission_id)
    .fetch_all(pool)
    .await
}

/// `submission.posted_at`.
pub async fn submission_posted_at(pool: &PgPool, submission_id: i64) -> Result<Option<NaiveDateTime>, sqlx::Error> {
    Ok(sqlx::query_scalar::<_, Option<NaiveDateTime>>("SELECT posted_at FROM submissions WHERE id = $1")
        .bind(submission_id)
        .fetch_optional(pool)
        .await?
        .flatten())
}

/// `get_banks(quiz)`: active banks linked from the quiz's groups, with
/// `assessment_question_count` (active questions):
/// `(id, title, context_type, context_id, count)`.
pub async fn quiz_group_banks(
    pool: &PgPool,
    bank_ids: &[i64],
) -> Result<Vec<(i64, Option<String>, String, i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT b.id, b.title, b.context_type, b.context_id, \
                (SELECT COUNT(*) FROM assessment_questions q \
                  WHERE q.assessment_question_bank_id = b.id AND q.workflow_state <> 'deleted')::bigint \
         FROM assessment_question_banks b \
         WHERE b.id = ANY($1) AND b.workflow_state <> 'deleted'",
    )
    .bind(bank_ids)
    .fetch_all(pool)
    .await
}

async fn regrade_for_quiz_version(
    pool: &PgPool, quiz_id: i64, quiz_version: i32,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM quiz_regrades WHERE quiz_id = $1 AND quiz_version = $2 ORDER BY id LIMIT 1",
    )
    .bind(quiz_id)
    .bind(quiz_version)
    .fetch_optional(pool)
    .await
}

/// `QuizQuestion#update_question_regrade`: the regrade for `quiz_version`
/// (created by `user_id` when new), then the question's option on it.
pub async fn record_question_regrade(
    pool: &PgPool,
    quiz_id: i64,
    quiz_version: i32,
    user_id: i64,
    quiz_question_id: i64,
    option: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let existing = regrade_for_quiz_version(pool, quiz_id, quiz_version).await?;
    let regrade_id = match existing {
        Some(id) => id,
        None => {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?; let __raw = sqlx::query_scalar(
                "INSERT INTO quiz_regrades (user_id, quiz_id, quiz_version, created_at, updated_at) \
                 VALUES ($1, $2, $3, $4, $4) RETURNING id",
            )
            .bind(scope.stored(user_id)?)
            .bind(scope.stored(quiz_id)?)
            .bind(quiz_version)
            .bind(now)
            .fetch_one(&mut *scope.tx)
            .await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; __r }
        }
    };
    let qr: Option<(i64, String)> = sqlx::query_as(
        "SELECT id, regrade_option FROM quiz_question_regrades \
         WHERE quiz_question_id = $1 AND quiz_regrade_id = $2 ORDER BY id LIMIT 1",
    )
    .bind(quiz_question_id)
    .bind(regrade_id)
    .fetch_optional(pool)
    .await?;
    match qr {
        // `save!` on an unchanged record writes nothing
        Some((_, old)) if old == option => {}
        Some((id, _)) => {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?; let __r = sqlx::query("UPDATE quiz_question_regrades SET regrade_option = $2, updated_at = $3 WHERE id = $1")
                .bind(id)
                .bind(option)
                .bind(now)
                .execute(&mut *scope.tx)
                .await?; scope.tx.commit().await?; __r };
        }
        None => {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?; let __r = sqlx::query(
                "INSERT INTO quiz_question_regrades (quiz_regrade_id, quiz_question_id, regrade_option, created_at, updated_at) \
                 VALUES ($1, $2, $3, $4, $4)",
            )
            .bind(regrade_id)
            .bind(scope.stored(quiz_question_id)?)
            .bind(option)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
        }
    }
    Ok(())
}

/// `Assignment#due_at=`'s `all_day` and `all_day_date`.
pub async fn set_assignment_all_day(
    pool: &PgPool,
    assignment_id: i64,
    all_day: bool,
    all_day_date: Option<crate::civil_date::CivilDate>,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    sqlx::query("UPDATE assignments SET all_day = $2, all_day_date = $3 WHERE id = $1")
        .bind(scope.stored(assignment_id)?)
        .bind(all_day)
        .bind(all_day_date)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `quiz.quiz_submissions.logged_out.not_settings_only`: (id) in id order.
pub async fn logged_out_quiz_submission_ids(pool: &PgPool, quiz_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM quiz_submissions WHERE quiz_id = $1 AND temporary_user_code IS NOT NULL \
           AND NOT was_preview AND workflow_state <> 'settings_only' ORDER BY id",
    )
    .bind(quiz_id)
    .fetch_all(pool)
    .await
}

/// `row_to_json` text for rows of `table` (`as_json`'s attribute dump, in column order).
pub async fn rows_as_json(
    pool: &PgPool,
    table: &str,
    where_sql: &str,
    order_sql: &str,
    ids: &[i64],
) -> Result<Vec<String>, sqlx::Error> {
    // `order_sql` empty: an association read without an ORDER BY, which comes back in index order
    let sql = format!("SELECT row_to_json(t)::text FROM {table} t WHERE {where_sql} {order_sql}");
    sqlx::query_scalar(&sql).bind(ids).fetch_all(pool).await
}

/// `context.linked_learning_outcomes.where(id: ids)`: the ids linked into the context.
pub async fn linked_outcome_ids(
    pool: &PgPool,
    ctx_type: &str,
    ctx_id: i64,
    ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT o.id FROM content_tags ct JOIN learning_outcomes o ON o.id = ct.content_id \
         WHERE ct.context_type = $1 AND ct.context_id = $2 AND ct.tag_type = 'learning_outcome_association' \
           AND ct.content_type = 'LearningOutcome' AND ct.workflow_state <> 'deleted' AND o.workflow_state <> 'deleted' \
           AND o.id = ANY($3)",
    )
    .bind(ctx_type)
    .bind(ctx_id)
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `AssessmentQuestionBank#alignments=`'s delete: `update_all(workflow_state: "deleted")`
/// on the bank's alignments outside `keep` (all of them when `keep` is empty).
pub async fn delete_bank_alignments_except(pool: &PgPool, bank_id: i64, keep: &[i64]) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, bank_id).await?;
    sqlx::query(
        "UPDATE content_tags SET workflow_state = 'deleted' \
         WHERE content_type = 'AssessmentQuestionBank' AND content_id = $1 AND tag_type = 'learning_outcome' \
           AND workflow_state <> 'deleted' AND (cardinality($2::bigint[]) = 0 OR learning_outcome_id IS NULL \
             OR NOT (learning_outcome_id = ANY($2)))",
    )
    .bind(scope.stored(bank_id)?)
    .bind(scope.stored_slice(keep)?)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `LearningOutcome#align(bank, context, mastery_score:)`: `find_or_create_tag`, then
/// `tag = "explicit_mastery"` and the score (when given) saved, then the
/// `touch_context_if_learning_outcome` touch of the context.
#[allow(clippy::too_many_arguments)]
pub async fn align_outcome_to_bank(
    pool: &PgPool,
    bank_id: i64,
    bank_title: &str,
    ctx_type: &str,
    ctx_id: i64,
    root_account_id: Option<i64>,
    outcome_id: i64,
    mastery_score: Option<Option<f64>>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id.unwrap_or(0)).await?;
    let existing: Option<(i64, Option<String>, Option<f64>)> = sqlx::query_as(
        "SELECT id, tag, mastery_score FROM content_tags \
         WHERE learning_outcome_id = $1 AND tag_type = 'learning_outcome' AND workflow_state <> 'deleted' \
           AND content_type = 'AssessmentQuestionBank' AND content_id = $2 AND context_type = $3 AND context_id = $4 \
         ORDER BY id LIMIT 1",
    )
    .bind(scope.stored(outcome_id)?)
    .bind(scope.stored(bank_id)?)
    .bind(ctx_type)
    .bind(scope.stored(ctx_id)?)
    .fetch_optional(&mut *scope.tx)
    .await?;
    let code = format!("{}_{ctx_id}", if ctx_type == "Course" { "course" } else { "account" });
    match existing {
        None => {
            sqlx::query(
                "INSERT INTO content_tags (content_id, content_type, context_id, context_type, title, tag, comments, \
                   tag_type, learning_outcome_id, context_code, mastery_score, workflow_state, root_account_id, created_at, updated_at) \
                 VALUES ($1, 'AssessmentQuestionBank', $2, $3, $4, 'explicit_mastery', '', 'learning_outcome', $5, $6, $7, \
                   'active', $8, $9, $9)",
            )
            .bind(scope.stored(bank_id)?)
            .bind(scope.stored(ctx_id)?)
            .bind(ctx_type)
            .bind(bank_title)
            .bind(scope.stored(outcome_id)?)
            .bind(&code)
            .bind(mastery_score.flatten())
            .bind(scope.stored_opt(root_account_id)?)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
        }
        Some((id, tag, score)) => {
            let new_score = mastery_score.unwrap_or(score);
            if tag.as_deref() != Some("explicit_mastery") || new_score != score {
                sqlx::query("UPDATE content_tags SET tag = 'explicit_mastery', mastery_score = $2, updated_at = $3 WHERE id = $1")
                    .bind(id)
                    .bind(new_score)
                    .bind(now)
                    .execute(&mut *scope.tx)
                    .await?;
            }
        }
    }
    let touch = if ctx_type == "Course" {
        "UPDATE courses SET updated_at = $2 WHERE id = $1"
    } else {
        "UPDATE accounts SET updated_at = $2 WHERE id = $1"
    };
    sqlx::query(touch).bind(scope.stored(ctx_id)?).bind(now).execute(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `user.differentiation_tags`: non-collaborative groups the user has a
/// membership (not deleted) in.
pub async fn user_differentiation_tag_ids(pool: &PgPool, user_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT g.id FROM group_memberships gm JOIN groups g ON g.id = gm.group_id \
         WHERE gm.user_id = $1 AND gm.workflow_state <> 'deleted' AND g.non_collaborative ORDER BY g.id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `statistics.progress&.destroy`: the stats' progresses (`has_one`: at most one is expected).
pub async fn quiz_statistics_progress_ids(pool: &PgPool, stats_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM progresses WHERE context_type = 'Quizzes::QuizStatistics' AND context_id = $1 ORDER BY id",
    )
    .bind(stats_id)
    .fetch_all(pool)
    .await
}

pub async fn delete_progress_row(pool: &PgPool, id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("DELETE FROM progresses WHERE id = $1").bind(scope.stored(id)?).execute(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    Ok(())
}

/// What `Exporters::Quizzes2Exporter` reads from the quiz and its course.
#[derive(Debug, Clone, FromRow)]
pub struct Quizzes2Source {
    pub title: Option<String>,
    pub points_possible: Option<f64>,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub quiz_type: Option<String>,
    pub anonymous_submissions: Option<bool>,
    pub course_name: Option<String>,
    pub course_uuid: Option<String>,
}

pub async fn quizzes2_source(pool: &PgPool, course_id: i64, quiz_id: i64) -> Result<Option<Quizzes2Source>, sqlx::Error> {
    sqlx::query_as(
        "SELECT q.title, q.points_possible, q.due_at, q.unlock_at, q.lock_at, q.quiz_type, q.anonymous_submissions, \
                c.name AS course_name, c.uuid AS course_uuid \
         FROM quizzes q JOIN courses c ON c.id = q.context_id \
         WHERE q.id = $2 AND q.context_id = $1 AND q.context_type = 'Course'",
    )
    .bind(course_id)
    .bind(quiz_id)
    .fetch_optional(pool)
    .await
}

/// Folder.find_attachment_in_context_with_path searches active folders
/// (including duplicate paths), preferring the display name in each folder.
pub async fn visible_files_in_folder(
    pool: &PgPool, kind: &str, context: i64, folder: &str,
) -> Result<Vec<(i64, Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id, a.display_name, a.filename FROM folders f
           JOIN attachments a ON a.folder_id = f.id
          WHERE f.context_type = $1 AND f.context_id = $2 AND f.full_name = $3
            AND f.workflow_state <> 'deleted' AND a.file_state IN ('available', 'public')
          ORDER BY f.id, a.id",
    )
    .bind(kind).bind(context).bind(folder).fetch_all(pool).await
}

/// `translate_links`' `save!` of the rewritten question data (no version:
/// `simply_versioned automatic: false`).
pub async fn update_assessment_question_data(
    pool: &PgPool,
    id: i64,
    question_data: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE assessment_questions SET question_data = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(question_data)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `QuizSubmission#update_attachment_associations` for answers that link no
/// files: drop the submission's associations, then
/// `clone_quiz_attachment_associations` (the active questions of `quiz_data`
/// and the quiz itself, by id; none when no question is active).
pub async fn clear_quiz_submission_associations(pool: &PgPool, quiz_submission_id: i64) -> Result<(), sqlx::Error> {
    let mut tx = crate::shards::begin_translated(pool, quiz_submission_id).await?;
    sqlx::query("DELETE FROM attachment_associations WHERE context_type = 'Quizzes::QuizSubmission' AND context_id = $1")
        .bind(quiz_submission_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn clone_quiz_submission_attachment_associations(
    pool: &PgPool,
    quiz_submission_id: i64,
    quiz_id: i64,
    quiz_data_ids: &[i64],
    root_account_id: Option<i64>,
) -> Result<(), sqlx::Error> {
    // a remote quiz's data holds shard-local ids; the callback runs on its shard
    let quiz_data_ids: Vec<i64> = quiz_data_ids.iter().map(|&id| canvas_core::id::GlobalId(quiz_id).with_local(id)).collect();
    let question_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM quiz_questions WHERE quiz_id = $1 AND id = ANY($2) AND workflow_state = 'active'",
    )
    .bind(quiz_id)
    .bind(&quiz_data_ids)
    .fetch_all(pool)
    .await?;
    if question_ids.is_empty() {
        return Ok(());
    }
    let mut tx = crate::shards::begin_translated(pool, quiz_submission_id).await?;
    // `insert_all` stamps the database clock
    sqlx::query(
        "INSERT INTO attachment_associations (context_type, context_id, attachment_id, user_id, context_concern, root_account_id, created_at, updated_at) \
         SELECT 'Quizzes::QuizSubmission', $1, attachment_id, user_id, NULL, $4, now(), now() FROM attachment_associations \
         WHERE (context_type = 'Quizzes::QuizQuestion' AND context_id = ANY($2)) OR (context_type = 'Quizzes::Quiz' AND context_id = $3) \
         ORDER BY id",
    )
    .bind(quiz_submission_id)
    .bind(&question_ids)
    .bind(quiz_id)
    .bind(root_account_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Inserts a template `conversation_messages` row for `QuizUserMessager` where `body` may be NULL.
pub async fn insert_quiz_conversation_message(
    pool: &PgPool,
    author_id: i64,
    body: Option<&str>,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    let __res = {
    sqlx::query_scalar(
        "INSERT INTO conversation_messages \
         (conversation_id, author_id, created_at, generated, body, forwarded_message_ids, \
          attachment_ids, media_comment_id, media_comment_type, \
          context_id, context_type, has_attachments, has_media_objects, root_account_ids, \
          automated, updated_at) \
         VALUES (NULL, $1, $4, false, $2, NULL, NULL, NULL, NULL, $3, 'Account', false, false, NULL, false, $4) \
         RETURNING id",
    )
    .bind(scope.stored(author_id)?)
    .bind(body)
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    let __res = scope.returned(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `Course#users_visible_to(user, include_inactive: true)` membership check for
/// one target user (`limited_section_ids = Some(secs)` when the caller is
/// section-limited).
pub async fn user_visible_in_course(
    pool: &PgPool,
    course_id: i64,
    target_user_id: i64,
    limited_section_ids: Option<&[i64]>,
) -> Result<bool, sqlx::Error> {
    let exists: bool = match limited_section_ids {
        Some(secs) => {
            if secs.is_empty() {
                return Ok(false);
            }
            sqlx::query_scalar(
                "SELECT EXISTS( \
                    SELECT 1 FROM enrollments \
                    WHERE course_id = $1 AND user_id = $2 \
                      AND course_section_id = ANY($3) \
                      AND workflow_state IN ('active', 'completed', 'inactive') \
                 )",
            )
            .bind(course_id)
            .bind(target_user_id)
            .bind(secs)
            .fetch_one(pool)
            .await?
        }
        None => {
            sqlx::query_scalar(
                "SELECT EXISTS( \
                    SELECT 1 FROM enrollments \
                    WHERE course_id = $1 AND user_id = $2 \
                      AND workflow_state IN ('active', 'completed', 'inactive') \
                 )",
            )
            .bind(course_id)
            .bind(target_user_id)
            .fetch_one(pool)
            .await?
        }
    };
    Ok(exists)
}


#[derive(Clone, Copy)]
pub enum MathTarget {
    Quiz(i64),
    Bank(i64),
    Submission,
}

pub async fn save_quiz_math(
    pool: &PgPool,
    target: MathTarget,
    id: i64,
    data: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    match target {
        MathTarget::Quiz(quiz_id) => {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?; let __r = sqlx::query("UPDATE quiz_questions SET question_data = $2, updated_at = $3 WHERE id = $1")
                .bind(scope.stored(id)?).bind(data).bind(now).execute(&mut *scope.tx).await?; scope.tx.commit().await?; __r };
            mark_quiz_edited(pool, quiz_id, now).await?;
        }
        MathTarget::Bank(bank_id) => {
            update_assessment_question_data(pool, id, data, now).await?;
            touch_assessment_question_banks(pool, &[bank_id], now).await?;
        }
        MathTarget::Submission => {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?; let __r = sqlx::query("UPDATE quiz_submissions SET quiz_data = $2, updated_at = $3 WHERE id = $1")
                .bind(scope.stored(id)?).bind(data).bind(now).execute(&mut *scope.tx).await?; scope.tx.commit().await?; __r };
        }
    }
    Ok(())
}

/// Quiz#check_if_submissions_need_review runs after versioning.
pub async fn completed_attempt_versions(
    pool: &PgPool, quiz_id: i64, current: i64,
) -> Result<Vec<i32>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT quiz_version FROM quiz_submissions
         WHERE quiz_id = $1 AND workflow_state = 'complete' AND quiz_version < $2"
    ).bind(quiz_id).bind(current).fetch_all(pool).await
}

pub async fn mark_quiz_attempts_pending_review(
    pool: &PgPool, quiz_id: i64, versions: &[i32], now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?;
    sqlx::query(
        "UPDATE quiz_submissions SET workflow_state = 'pending_review', updated_at = $3
         WHERE quiz_id = $1 AND workflow_state = 'complete' AND quiz_version = ANY($2)"
    ).bind(scope.stored(quiz_id)?).bind(versions).bind(now).execute(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Increasing the limit only affects unfinished attempts that gain time.
pub async fn extend_quiz_attempts(
    pool: &PgPool, quiz_id: i64, minutes: i32,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?;
    sqlx::query(
        "UPDATE quiz_submissions SET end_at = started_at + make_interval(mins => $2)
         WHERE quiz_id = $1 AND started_at IS NOT NULL AND finished_at IS NULL
           AND started_at + make_interval(mins => $2) > end_at"
    ).bind(scope.stored(quiz_id)?).bind(minutes).execute(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    Ok(())
}

/// One draw by AssessmentQuestionBank#select_for_submission.
pub struct BankPick {
    pub group_id: i64,
    pub duplicate: i32,
    pub source: AssessmentQuestionRow,
}

/// AssessmentQuestion.find_or_create_quiz_questions. Process a draw in id
/// order under the parent row lock so simultaneous submissions reuse rows.
pub async fn materialize_bank_questions(
    pool: &PgPool, quiz_id: i64, root: Option<i64>, picks: &[BankPick],
    copy_files: bool, now: NaiveDateTime,
) -> Result<Vec<QuizQuestionRow>, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?;
    sqlx::query("SELECT id FROM quizzes WHERE id = $1 FOR UPDATE")
        .bind(scope.stored(quiz_id)?).execute(&mut *scope.tx).await?;
    let mut result = Vec::with_capacity(picks.len());
    for pick in picks {
        let source = &pick.source;
        let version: i64 = sqlx::query_scalar(
            "SELECT COALESCE(max(number), 0)::bigint FROM versions
             WHERE versionable_type = 'AssessmentQuestion' AND versionable_id = $1"
        ).bind(source.id).fetch_one(&mut *scope.tx).await?;
        let sql = format!(
            "SELECT {QUESTION_COLS} FROM quiz_questions
             WHERE quiz_id = $1 AND workflow_state = 'generated'
               AND assessment_question_id = $2 AND (quiz_group_id IS NULL OR quiz_group_id = $3)
               AND (duplicate_index IS NULL OR duplicate_index = $4)
             ORDER BY id, quiz_group_id NULLS LAST LIMIT 1 FOR UPDATE"
        );
        let found: Option<QuizQuestionRow> = sqlx::query_as(&sql)
            .bind(scope.stored(quiz_id)?).bind(source.id).bind(pick.group_id).bind(pick.duplicate)
            .fetch_optional(&mut *scope.tx).await?;
        let row = if let Some(row) = found {
            let refresh = row.assessment_question_version.is_none_or(|v| i64::from(v) < version);
            if !refresh && row.quiz_group_id == Some(pick.group_id) && row.duplicate_index == Some(pick.duplicate) {
                result.push(row);
                continue;
            }
            let sql = format!(
                "UPDATE quiz_questions SET quiz_group_id = $2, duplicate_index = $3,
                    assessment_question_version = $4, question_data = $5, updated_at = $6,
                    position = COALESCE(position, (SELECT COALESCE(max(position), 0) + 1
                        FROM quiz_questions WHERE quiz_group_id = $2 AND workflow_state = 'active'))
                 WHERE id = $1 RETURNING {QUESTION_COLS}"
            );
            let updated = sqlx::query_as(&sql)
                .bind(row.id).bind(pick.group_id).bind(pick.duplicate)
                .bind(if refresh { Some(version as i32) } else { row.assessment_question_version })
                .bind(if refresh { &source.question_data } else { &row.question_data })
                .bind(now).fetch_one(&mut *scope.tx).await?;
            sqlx::query("UPDATE quizzes SET last_edited_at = $2, updated_at = $2 WHERE id = $1")
                .bind(scope.stored(quiz_id)?).bind(now).execute(&mut *scope.tx).await?;
            updated
        } else {
            let sql = format!(
                "INSERT INTO quiz_questions
                 (quiz_id, quiz_group_id, duplicate_index, assessment_question_id, assessment_question_version,
                  question_data, workflow_state, root_account_id, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, $5, $6, 'generated', $7, $8, $8) RETURNING {QUESTION_COLS}"
            );
            let created: QuizQuestionRow = sqlx::query_as(&sql)
                .bind(scope.stored(quiz_id)?).bind(pick.group_id).bind(pick.duplicate).bind(source.id)
                .bind(version as i32).bind(&source.question_data).bind(scope.stored_opt(root)?).bind(now)
                .fetch_one(&mut *scope.tx).await?;
            if copy_files {
                sqlx::query(
                    "INSERT INTO attachment_associations
                     (context_type, context_id, attachment_id, user_id, context_concern, root_account_id, created_at, updated_at)
                     SELECT 'Quizzes::QuizQuestion', $1, attachment_id, user_id, context_concern, $2, now(), now()
                     FROM attachment_associations
                     WHERE context_type = 'AssessmentQuestion' AND context_id = $3 ORDER BY id"
                ).bind(created.id).bind(scope.stored_opt(root)?).bind(source.id).execute(&mut *scope.tx).await?;
            }
            created
        };
        result.push(row);
    }
    let mut __res = result;
    for __r in &mut __res {
        __r.id = scope.returned(__r.id)?;
        __r.quiz_id = scope.returned_opt(__r.quiz_id)?;
        __r.quiz_group_id = scope.returned_opt(__r.quiz_group_id)?;
        __r.assessment_question_id = scope.returned_opt(__r.assessment_question_id)?;
        __r.root_account_id = scope.returned_opt(__r.root_account_id)?;
    }
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn save_quiz_kept_score(
    pool: &PgPool, id: i64, score: f64, now: NaiveDateTime,
) -> Result<QuizSubmissionRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: QuizSubmissionRow = {
    let sql = format!(
        "UPDATE quiz_submissions SET kept_score = $2,
           updated_at = CASE WHEN kept_score IS DISTINCT FROM $2 THEN $3 ELSE updated_at END
         WHERE id = $1 RETURNING {QS_COLS}"
    );
    sqlx::query_as(&sql).bind(scope.stored(id)?).bind(score).bind(now).fetch_one(&mut *scope.tx).await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.quiz_id = scope.returned(__res.quiz_id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.submission_id = scope.returned_opt(__res.submission_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// LearningOutcome.ensure_presence_in_context after adding bank questions.
/// A preexisting link in any subgroup counts. Only missing active outcomes
/// require creating the root group and touching the context.
pub async fn ensure_bank_outcomes(
    pool: &PgPool,
    bank_id: i64,
    course_id: i64,
    root_account_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    use crate::{outcomes_rubrics_rows as rows, outcomes_rubrics_writes as writes};
    let alignments = list_bank_outcome_alignments(pool, bank_id).await?;
    if alignments.is_empty() {
        return Ok(());
    }
    let linked = rows::context_outcome_links(pool, "Course", course_id).await?;
    let ids = alignments.into_iter().map(|a| a.learning_outcome_id)
        .filter(|id| !linked.iter().any(|l| l.content_id == Some(*id)))
        .collect::<Vec<_>>();
    let outcomes = rows::outcomes_by_ids(pool, &ids).await?;
    let mut active = outcomes.into_iter()
        .filter(|o| !matches!(o.workflow_state.as_str(), "deleted" | "archived")).peekable();
    if active.peek().is_none() {
        return Ok(());
    }
    let context = Some(("Course", course_id));
    let group = match rows::find_root_outcome_group(pool, context).await? {
        Some(group) => group,
        None => {
            let name = crate::submissions_rows::course_name(pool, course_id).await?;
            writes::create_outcome_group(pool, context, None, name.as_deref().unwrap_or("ROOT"),
                                         None, None, root_account_id, now).await?
        }
    };
    let code = format!("course_{course_id}");
    for outcome in active {
        writes::create_outcome_link(pool, group.id, outcome.id, &outcome.short_description,
                                    "Course", course_id, &code, root_account_id, now).await?;
    }
    writes::touch_outcome_group_chain(pool, group.id, now).await?;
    crate::assignments_store::touch_course(pool, course_id, now).await
}

/// Quiz#update_existing_submissions saves even incomplete attempts, linking
/// them to an unsubmitted gradebook row without posting a grade.
pub async fn submissions_to_relink(pool: &PgPool, quiz_id: i64) -> Result<Vec<QuizSubmissionRow>, sqlx::Error> {
    let sql = format!("SELECT {QS_COLS} FROM quiz_submissions
                       WHERE quiz_id=$1 AND user_id IS NOT NULL AND NOT COALESCE(manually_scored,false)
                       ORDER BY id");
    sqlx::query_as(&sql).bind(quiz_id).fetch_all(pool).await
}

/// Quiz#destroy_related_submissions. Return the submissions whose comment
/// read states changed, including peers sharing a group comment.
pub async fn destroy_related_submissions(
    pool: &PgPool, quiz_id: i64, assignment_id: i64, now: NaiveDateTime,
) -> Result<Vec<(i64, i64, bool, bool)>, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?;
    let local_quiz_id = scope.stored(quiz_id)?;
    let local_assignment_id = scope.stored(assignment_id)?;
    let ids: Vec<i64> = sqlx::query_scalar("SELECT q.submission_id FROM quiz_submissions q
        JOIN submissions s ON s.id=q.submission_id AND s.assignment_id=$2
        WHERE q.quiz_id=$1 ORDER BY q.id FOR UPDATE OF q,s")
        .bind(local_quiz_id).bind(local_assignment_id).fetch_all(&mut *scope.tx).await?;
    sqlx::query("UPDATE quiz_submissions SET submission_id=NULL, updated_at=$2,
                 quiz_points_possible=(SELECT points_possible FROM quizzes WHERE id=$1)
                 WHERE quiz_id=$1 AND submission_id IS NOT NULL")
        .bind(local_quiz_id).bind(now).execute(&mut *scope.tx).await?;
    sqlx::query("DELETE FROM stream_item_instances WHERE stream_item_id IN
                (SELECT id FROM stream_items WHERE asset_type='Submission' AND asset_id=ANY($1))")
        .bind(&ids).execute(&mut *scope.tx).await?;
    sqlx::query("DELETE FROM stream_items WHERE asset_type='Submission' AND asset_id=ANY($1)")
        .bind(&ids).execute(&mut *scope.tx).await?;
    sqlx::query("DELETE FROM versions WHERE versionable_type='Submission' AND versionable_id=ANY($1)")
        .bind(&ids).execute(&mut *scope.tx).await?;
    // all_submission_comments includes drafts and provisional comments.
    let comments: Vec<i64> = sqlx::query_scalar(
        "SELECT c.id FROM submission_comments c JOIN submissions s ON s.id=c.submission_id
         WHERE s.assignment_id=$1 AND (s.id=ANY($2) OR c.group_comment_id IN
           (SELECT group_comment_id FROM submission_comments WHERE submission_id=ANY($2)))
         ORDER BY c.created_at,c.id")
        .bind(local_assignment_id).bind(&ids).fetch_all(&mut *scope.tx).await?;
    let affected: Vec<(i64, i64, bool, bool)> = sqlx::query_as(
        "SELECT s.id,s.user_id,s.posted_at IS NOT NULL,s.id=ANY($2)
         FROM submissions s WHERE s.id IN
           (SELECT submission_id FROM submission_comments WHERE id=ANY($1)) ORDER BY s.id")
        .bind(&comments).bind(&ids).fetch_all(&mut *scope.tx).await?;
    for sql in [
        "DELETE FROM messages WHERE context_type='SubmissionComment' AND context_id=ANY($1)",
        "DELETE FROM viewed_submission_comments WHERE submission_comment_id=ANY($1)",
        "DELETE FROM submission_comments WHERE id=ANY($1)",
    ] {
        sqlx::query(sql).bind(&comments).execute(&mut *scope.tx).await?;
    }
    for sql in [
        "UPDATE lti_assets SET submission_id=NULL WHERE submission_id=ANY($1)",
        "DELETE FROM observer_alerts WHERE context_type='Submission' AND context_id=ANY($1)",
        "DELETE FROM submission_draft_attachments WHERE submission_draft_id IN
           (SELECT id FROM submission_drafts WHERE submission_id=ANY($1))",
    ] {
        sqlx::query(sql).bind(&ids).execute(&mut *scope.tx).await?;
    }
    for table in ["auditor_grade_change_records", "submission_texts", "auto_grade_results",
        "lti_results", "submission_drafts", "canvadocs_annotation_contexts", "canvadocs_submissions"] {
        sqlx::query(&format!("DELETE FROM {table} WHERE submission_id=ANY($1)"))
            .bind(&ids).execute(&mut *scope.tx).await?;
    }
    sqlx::query("DELETE FROM submissions WHERE assignment_id=$1 AND id=ANY($2)")
        .bind(local_assignment_id).bind(&ids).execute(&mut *scope.tx).await?;
    let affected = affected
        .into_iter()
        .map(|(s, u, a, b)| Ok((scope.returned(s)?, scope.returned(u)?, a, b)))
        .collect::<Result<Vec<_>, sqlx::Error>>()?;
    scope.tx.commit().await?;
    Ok(affected)
}

pub async fn touch_linked_quiz_submission(pool: &PgPool, id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    // QuizSubmission belongs_to :submission, touch: true. Saving the
    // newly linked attempt also fills a missing root account.
    sqlx::query(
        "WITH linked AS (
           UPDATE quiz_submissions qs SET updated_at = $2,
               quiz_points_possible = q.points_possible,
               root_account_id = COALESCE(qs.root_account_id, q.root_account_id)
           FROM quizzes q WHERE qs.id = $1 AND q.id = qs.quiz_id
           RETURNING qs.submission_id
         ) UPDATE submissions SET updated_at = $2 WHERE id IN (SELECT submission_id FROM linked)",
    )
    .bind(scope.stored(id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Quiz#set_unpublished_question_count uses update_all, without touching updated_at.
pub async fn set_unpublished_question_count(pool: &PgPool, id: i64, count: i32) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE quizzes SET unpublished_question_count = $2 WHERE id = $1")
        .bind(scope.stored(id)?).bind(count).execute(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    Ok(())
}
