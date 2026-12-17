//! Queries for route group `polls-ai`:
//! `polling_polls`, `polling_poll_choices`, `polling_poll_sessions`,
//! `polling_poll_submissions`, `ai_experiences`, `ai_conversations`,
//! `ai_experience_context_files`, plus read-only lookups on `courses`,
//! `course_sections`, and `enrollments`.

use chrono::NaiveDateTime;
use sqlx::{Error, FromRow, PgPool};

#[derive(Clone, Debug, FromRow)]
pub struct PollRow {
    pub id: i64,
    pub question: Option<String>,
    pub description: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub user_id: i64,
}

#[derive(Clone, Debug, FromRow)]
pub struct PollChoiceRow {
    pub id: i64,
    pub text: Option<String>,
    pub is_correct: bool,
    pub poll_id: i64,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub position: Option<i32>,
}

#[derive(Clone, Debug, FromRow)]
pub struct PollSessionRow {
    pub id: i64,
    pub is_published: bool,
    pub has_public_results: bool,
    pub course_id: i64,
    pub course_section_id: Option<i64>,
    pub poll_id: i64,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct PollSubmissionRow {
    pub id: i64,
    pub poll_id: i64,
    pub poll_choice_id: i64,
    pub user_id: i64,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub poll_session_id: i64,
}

#[derive(Clone, Debug, FromRow)]
pub struct CourseRow {
    pub id: i64,
    pub account_id: i64,
    pub root_account_id: i64,
    pub workflow_state: String,
    pub name: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct AiExperienceRow {
    pub id: i64,
    pub root_account_id: i64,
    pub account_id: i64,
    pub course_id: i64,
    pub title: String,
    pub description: Option<String>,
    pub facts: Option<String>,
    pub learning_objective: String,
    pub pedagogical_guidance: String,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub llm_conversation_context_id: Option<String>,
    pub context_index_status: String,
}

#[derive(Clone, Debug, FromRow)]
pub struct AiConversationRow {
    pub id: i64,
    pub root_account_id: i64,
    pub account_id: i64,
    pub course_id: i64,
    pub user_id: i64,
    pub ai_experience_id: i64,
    pub llm_conversation_id: String,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

const POLL_COLS: &str = "id, question, description, created_at, updated_at, user_id";
const CHOICE_COLS: &str = "id, text, is_correct, poll_id, created_at, updated_at, position";
const SESSION_COLS: &str =
    "id, is_published, has_public_results, course_id, course_section_id, poll_id, created_at, updated_at";
const SUBMISSION_COLS: &str =
    "id, poll_id, poll_choice_id, user_id, created_at, updated_at, poll_session_id";
const AI_EXP_COLS: &str = "id, root_account_id, account_id, course_id, title, description, facts, \
    learning_objective, pedagogical_guidance, workflow_state, created_at, updated_at, \
    llm_conversation_context_id, context_index_status";
const AI_CONV_COLS: &str = "id, root_account_id, account_id, course_id, user_id, \
    ai_experience_id, llm_conversation_id, workflow_state, created_at, updated_at";

// ---------------------------------------------------------------------------
// Polls
// ---------------------------------------------------------------------------

pub async fn list_polls_for_user(pool: &PgPool, user_id: i64) -> Result<Vec<PollRow>, Error> {
    sqlx::query_as(&format!(
        "SELECT {POLL_COLS} FROM polling_polls WHERE user_id = $1 ORDER BY created_at DESC"
    ))
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn find_poll(pool: &PgPool, id: i64) -> Result<Option<PollRow>, Error> {
    sqlx::query_as(&format!("SELECT {POLL_COLS} FROM polling_polls WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn create_poll(
    pool: &PgPool,
    user_id: i64,
    question: &str,
    description: Option<&str>,
    now: NaiveDateTime,
) -> Result<PollRow, Error> {
    sqlx::query_as(&format!(
        "INSERT INTO polling_polls (user_id, question, description, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $4) RETURNING {POLL_COLS}"
    ))
    .bind(user_id)
    .bind(question)
    .bind(description)
    .bind(now)
    .fetch_one(pool)
    .await
}

pub async fn update_poll(
    pool: &PgPool,
    id: i64,
    question: Option<&str>,
    description: Option<&str>,
    now: NaiveDateTime,
) -> Result<PollRow, Error> {
    sqlx::query_as(&format!(
        "UPDATE polling_polls SET question = $2, description = $3, updated_at = $4 \
         WHERE id = $1 RETURNING {POLL_COLS}"
    ))
    .bind(id)
    .bind(question)
    .bind(description)
    .bind(now)
    .fetch_one(pool)
    .await
}

pub async fn delete_poll_cascade(pool: &PgPool, id: i64) -> Result<(), Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM polling_poll_submissions WHERE poll_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM polling_poll_sessions WHERE poll_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM polling_poll_choices WHERE poll_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM polling_polls WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

pub async fn poll_total_results(pool: &PgPool, poll_id: i64) -> Result<Vec<(i64, i64)>, Error> {
    sqlx::query_as(
        "SELECT poll_choice_id, COUNT(*)::bigint FROM polling_poll_submissions \
         WHERE poll_id = $1 GROUP BY poll_choice_id ORDER BY poll_choice_id",
    )
    .bind(poll_id)
    .fetch_all(pool)
    .await
}

pub async fn poll_session_course_ids(pool: &PgPool, poll_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar("SELECT DISTINCT course_id FROM polling_poll_sessions WHERE poll_id = $1")
        .bind(poll_id)
        .fetch_all(pool)
        .await
}

pub async fn user_has_active_teacher_enrollment(pool: &PgPool, user_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM enrollments \
         WHERE user_id = $1 AND type = 'TeacherEnrollment' AND workflow_state <> 'deleted')",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn poll_has_session_for_user_enrollments(
    pool: &PgPool,
    poll_id: i64,
    user_id: i64,
) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM polling_poll_sessions \
           WHERE poll_id = $1 \
             AND course_id IN (SELECT course_id FROM enrollments WHERE user_id = $2 AND workflow_state <> 'deleted') \
             AND (course_section_id IS NULL OR course_section_id IN (SELECT course_section_id FROM enrollments WHERE user_id = $2 AND workflow_state <> 'deleted')) \
         )",
    )
    .bind(poll_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn poll_closed_and_viewable_for(
    pool: &PgPool,
    poll_id: i64,
    user_id: i64,
) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM polling_poll_sessions s \
           INNER JOIN polling_poll_submissions sub ON sub.poll_session_id = s.id \
           WHERE s.poll_id = $1 \
             AND sub.user_id = $2 \
             AND s.is_published = FALSE \
             AND s.course_id IN (SELECT course_id FROM enrollments WHERE user_id = $2 AND workflow_state <> 'deleted') \
             AND (s.course_section_id IS NULL OR s.course_section_id IN (SELECT course_section_id FROM enrollments WHERE user_id = $2 AND workflow_state <> 'deleted')) \
         )",
    )
    .bind(poll_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

// ---------------------------------------------------------------------------
// Poll Choices
// ---------------------------------------------------------------------------

pub async fn list_poll_choices(pool: &PgPool, poll_id: i64) -> Result<Vec<PollChoiceRow>, Error> {
    sqlx::query_as(&format!(
        "SELECT {CHOICE_COLS} FROM polling_poll_choices WHERE poll_id = $1 ORDER BY position ASC"
    ))
    .bind(poll_id)
    .fetch_all(pool)
    .await
}

pub async fn find_poll_choice(
    pool: &PgPool,
    poll_id: i64,
    id: i64,
) -> Result<Option<PollChoiceRow>, Error> {
    sqlx::query_as(&format!(
        "SELECT {CHOICE_COLS} FROM polling_poll_choices WHERE poll_id = $1 AND id = $2"
    ))
    .bind(poll_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn create_poll_choice(
    pool: &PgPool,
    poll_id: i64,
    text: &str,
    is_correct: bool,
    position: Option<i32>,
    now: NaiveDateTime,
) -> Result<PollChoiceRow, Error> {
    sqlx::query_as(&format!(
        "INSERT INTO polling_poll_choices (poll_id, text, is_correct, position, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $5) RETURNING {CHOICE_COLS}"
    ))
    .bind(poll_id)
    .bind(text)
    .bind(is_correct)
    .bind(position)
    .bind(now)
    .fetch_one(pool)
    .await
}

pub async fn update_poll_choice(
    pool: &PgPool,
    id: i64,
    text: Option<&str>,
    is_correct: bool,
    position: Option<i32>,
    now: NaiveDateTime,
) -> Result<PollChoiceRow, Error> {
    sqlx::query_as(&format!(
        "UPDATE polling_poll_choices SET text = $2, is_correct = $3, position = $4, updated_at = $5 \
         WHERE id = $1 RETURNING {CHOICE_COLS}"
    ))
    .bind(id)
    .bind(text)
    .bind(is_correct)
    .bind(position)
    .bind(now)
    .fetch_one(pool)
    .await
}

pub async fn delete_poll_choice_cascade(pool: &PgPool, id: i64) -> Result<(), Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM polling_poll_submissions WHERE poll_choice_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM polling_poll_choices WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

// ---------------------------------------------------------------------------
// Poll Sessions
// ---------------------------------------------------------------------------

pub async fn list_poll_sessions(pool: &PgPool, poll_id: i64) -> Result<Vec<PollSessionRow>, Error> {
    sqlx::query_as(&format!(
        "SELECT {SESSION_COLS} FROM polling_poll_sessions WHERE poll_id = $1 ORDER BY id ASC"
    ))
    .bind(poll_id)
    .fetch_all(pool)
    .await
}

pub async fn find_poll_session(
    pool: &PgPool,
    poll_id: i64,
    id: i64,
) -> Result<Option<PollSessionRow>, Error> {
    sqlx::query_as(&format!(
        "SELECT {SESSION_COLS} FROM polling_poll_sessions WHERE poll_id = $1 AND id = $2"
    ))
    .bind(poll_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn list_available_poll_sessions(
    pool: &PgPool,
    user_id: i64,
    is_published: bool,
) -> Result<Vec<PollSessionRow>, Error> {
    sqlx::query_as(&format!(
        "SELECT {SESSION_COLS} FROM polling_poll_sessions \
         WHERE is_published = $2 \
           AND course_id IN (SELECT course_id FROM enrollments WHERE user_id = $1 AND workflow_state <> 'deleted') \
           AND (course_section_id IS NULL OR course_section_id IN (SELECT course_section_id FROM enrollments WHERE user_id = $1 AND workflow_state <> 'deleted')) \
         ORDER BY id ASC"
    ))
    .bind(user_id)
    .bind(is_published)
    .fetch_all(pool)
    .await
}

pub async fn create_poll_session(
    pool: &PgPool,
    poll_id: i64,
    course_id: i64,
    course_section_id: Option<i64>,
    has_public_results: bool,
    now: NaiveDateTime,
) -> Result<PollSessionRow, Error> {
    sqlx::query_as(&format!(
        "INSERT INTO polling_poll_sessions \
         (poll_id, course_id, course_section_id, is_published, has_public_results, created_at, updated_at) \
         VALUES ($1, $2, $3, FALSE, $4, $5, $5) RETURNING {SESSION_COLS}"
    ))
    .bind(poll_id)
    .bind(course_id)
    .bind(course_section_id)
    .bind(has_public_results)
    .bind(now)
    .fetch_one(pool)
    .await
}

pub async fn update_poll_session(
    pool: &PgPool,
    id: i64,
    course_id: i64,
    course_section_id: Option<i64>,
    has_public_results: bool,
    now: NaiveDateTime,
) -> Result<PollSessionRow, Error> {
    sqlx::query_as(&format!(
        "UPDATE polling_poll_sessions \
         SET course_id = $2, course_section_id = $3, has_public_results = $4, updated_at = $5 \
         WHERE id = $1 RETURNING {SESSION_COLS}"
    ))
    .bind(id)
    .bind(course_id)
    .bind(course_section_id)
    .bind(has_public_results)
    .bind(now)
    .fetch_one(pool)
    .await
}

pub async fn set_poll_session_published(
    pool: &PgPool,
    id: i64,
    is_published: bool,
    now: NaiveDateTime,
) -> Result<PollSessionRow, Error> {
    sqlx::query_as(&format!(
        "UPDATE polling_poll_sessions SET is_published = $2, updated_at = $3 \
         WHERE id = $1 RETURNING {SESSION_COLS}"
    ))
    .bind(id)
    .bind(is_published)
    .bind(now)
    .fetch_one(pool)
    .await
}

pub async fn delete_poll_session_cascade(pool: &PgPool, id: i64) -> Result<(), Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM polling_poll_submissions WHERE poll_session_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM polling_poll_sessions WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

pub async fn poll_session_results(
    pool: &PgPool,
    poll_session_id: i64,
) -> Result<Vec<(i64, i64)>, Error> {
    sqlx::query_as(
        "SELECT poll_choice_id, COUNT(*)::bigint FROM polling_poll_submissions \
         WHERE poll_session_id = $1 GROUP BY poll_choice_id ORDER BY poll_choice_id",
    )
    .bind(poll_session_id)
    .fetch_all(pool)
    .await
}

pub async fn poll_session_has_submission_from(
    pool: &PgPool,
    poll_session_id: i64,
    user_id: i64,
) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM polling_poll_submissions WHERE poll_session_id = $1 AND user_id = $2)",
    )
    .bind(poll_session_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

// ---------------------------------------------------------------------------
// Poll Submissions
// ---------------------------------------------------------------------------

pub async fn list_poll_submissions_for_session(
    pool: &PgPool,
    poll_session_id: i64,
    user_id: Option<i64>,
) -> Result<Vec<PollSubmissionRow>, Error> {
    match user_id {
        Some(uid) => {
            sqlx::query_as(&format!(
                "SELECT {SUBMISSION_COLS} FROM polling_poll_submissions \
                 WHERE poll_session_id = $1 AND user_id = $2 ORDER BY id ASC"
            ))
            .bind(poll_session_id)
            .bind(uid)
            .fetch_all(pool)
            .await
        }
        None => {
            sqlx::query_as(&format!(
                "SELECT {SUBMISSION_COLS} FROM polling_poll_submissions \
                 WHERE poll_session_id = $1 ORDER BY id ASC"
            ))
            .bind(poll_session_id)
            .fetch_all(pool)
            .await
        }
    }
}

pub async fn find_poll_submission(
    pool: &PgPool,
    poll_session_id: i64,
    id: i64,
) -> Result<Option<PollSubmissionRow>, Error> {
    sqlx::query_as(&format!(
        "SELECT {SUBMISSION_COLS} FROM polling_poll_submissions \
         WHERE poll_session_id = $1 AND id = $2"
    ))
    .bind(poll_session_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn create_poll_submission(
    pool: &PgPool,
    poll_id: i64,
    poll_session_id: i64,
    poll_choice_id: i64,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<PollSubmissionRow, Error> {
    sqlx::query_as(&format!(
        "INSERT INTO polling_poll_submissions \
         (poll_id, poll_session_id, poll_choice_id, user_id, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $5) RETURNING {SUBMISSION_COLS}"
    ))
    .bind(poll_id)
    .bind(poll_session_id)
    .bind(poll_choice_id)
    .bind(user_id)
    .bind(now)
    .fetch_one(pool)
    .await
}

// ---------------------------------------------------------------------------
// Read-only course / section lookups
// ---------------------------------------------------------------------------

pub async fn find_course(pool: &PgPool, id: i64) -> Result<Option<CourseRow>, Error> {
    sqlx::query_as(
        "SELECT id, account_id, root_account_id, workflow_state, name FROM courses WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// The course of section `section_id`; `None` when there's no such section.
pub async fn course_section_course_id(pool: &PgPool, section_id: i64) -> Result<Option<i64>, Error> {
    sqlx::query_scalar("SELECT course_id FROM course_sections WHERE id = $1")
        .bind(section_id)
        .fetch_optional(pool)
        .await
}

pub async fn course_section_belongs_to_course(
    pool: &PgPool,
    course_id: i64,
    section_id: i64,
) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM course_sections WHERE id = $1 AND course_id = $2)",
    )
    .bind(section_id)
    .bind(course_id)
    .fetch_one(pool)
    .await
}

// ---------------------------------------------------------------------------
// AI Experiences & AI Conversations
// ---------------------------------------------------------------------------

pub async fn list_ai_experiences(
    pool: &PgPool,
    course_id: i64,
    published_only: bool,
    workflow_state: Option<&str>,
) -> Result<Vec<AiExperienceRow>, Error> {
    let mut sql = format!(
        "SELECT {AI_EXP_COLS} FROM ai_experiences \
         WHERE course_id = $1 AND workflow_state <> 'deleted'"
    );
    if published_only {
        sql.push_str(" AND workflow_state = 'published'");
    }
    if workflow_state.is_some() {
        sql.push_str(" AND workflow_state = $2");
    }
    sql.push_str(" ORDER BY id ASC");
    let mut q = sqlx::query_as(&sql).bind(course_id);
    if let Some(ws) = workflow_state {
        q = q.bind(ws);
    }
    q.fetch_all(pool).await
}

pub async fn find_ai_experience(pool: &PgPool, id: i64) -> Result<Option<AiExperienceRow>, Error> {
    sqlx::query_as(&format!("SELECT {AI_EXP_COLS} FROM ai_experiences WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

#[allow(clippy::too_many_arguments)]
pub async fn create_ai_experience(
    pool: &PgPool,
    root_account_id: i64,
    account_id: i64,
    course_id: i64,
    title: &str,
    description: Option<&str>,
    facts: Option<&str>,
    learning_objective: &str,
    pedagogical_guidance: &str,
    workflow_state: &str,
    context_files: Option<&[i64]>,
    sync: ContextSync,
    now: NaiveDateTime,
) -> Result<AiExperienceRow, Error> {
    let mut tx = pool.begin().await?;
    let mut experience: AiExperienceRow = sqlx::query_as(&format!(
        "INSERT INTO ai_experiences \
         (root_account_id, account_id, course_id, title, description, facts, \
          learning_objective, pedagogical_guidance, workflow_state, context_index_status, \
          created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'not_started', $10, $10) \
         RETURNING {AI_EXP_COLS}"
    ))
    .bind(root_account_id)
    .bind(account_id)
    .bind(course_id)
    .bind(title)
    .bind(description)
    .bind(facts)
    .bind(learning_objective)
    .bind(pedagogical_guidance)
    .bind(workflow_state)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;
    if let Some(ids) = context_files {
        sync_context_files(&mut tx, &experience, ids, now).await?;
    }
    apply_context_sync(&mut tx, &mut experience, sync).await?;
    tx.commit().await?;
    Ok(experience)
}

#[allow(clippy::too_many_arguments)]
pub async fn update_ai_experience(
    pool: &PgPool,
    id: i64,
    title: &str,
    description: Option<&str>,
    facts: Option<&str>,
    learning_objective: &str,
    pedagogical_guidance: &str,
    workflow_state: &str,
    context_files: Option<&[i64]>,
    sync: ContextSync,
    now: NaiveDateTime,
) -> Result<AiExperienceRow, Error> {
    let mut tx = pool.begin().await?;
    let mut experience: AiExperienceRow = sqlx::query_as(&format!(
        "UPDATE ai_experiences \
         SET title = $2, description = $3, facts = $4, learning_objective = $5, \
             pedagogical_guidance = $6, workflow_state = $7, \
             updated_at = CASE WHEN (title, description, facts, learning_objective, pedagogical_guidance, workflow_state) \
                 IS DISTINCT FROM ($2, $3, $4, $5, $6, $7) THEN $8 ELSE updated_at END \
         WHERE id = $1 RETURNING {AI_EXP_COLS}"
    ))
    .bind(id)
    .bind(title)
    .bind(description)
    .bind(facts)
    .bind(learning_objective)
    .bind(pedagogical_guidance)
    .bind(workflow_state)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;
    if let Some(ids) = context_files {
        sync_context_files(&mut tx, &experience, ids, now).await?;
    }
    apply_context_sync(&mut tx, &mut experience, sync).await?;
    tx.commit().await?;
    Ok(experience)
}


pub async fn context_attachment_ids(pool: &PgPool, experience_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar("SELECT attachment_id FROM ai_experience_context_files WHERE ai_experience_id = $1 ORDER BY position")
        .bind(experience_id).fetch_all(pool).await
}

/// `AiExperience#sync_context_files` preserves existing rows (and any
/// service document id) on reorder, and updates positions without touching
/// timestamps. New rows are part of the same transaction as the experience.
async fn sync_context_files(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    exp: &AiExperienceRow,
    ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), Error> {
    sqlx::query("DELETE FROM ai_experience_context_files WHERE ai_experience_id = $1 AND NOT attachment_id = ANY($2)")
        .bind(exp.id).bind(ids).execute(&mut **tx).await?;
    sqlx::query(
        "INSERT INTO ai_experience_context_files
         (ai_experience_id, attachment_id, position, root_account_id, created_at, updated_at)
         SELECT $1, entry.id, entry.position, $3, $4, $4
         FROM unnest($2::bigint[]) WITH ORDINALITY AS entry(id, position)
         WHERE NOT EXISTS (SELECT 1 FROM ai_experience_context_files f
                           WHERE f.ai_experience_id = $1 AND f.attachment_id = entry.id)
         ORDER BY entry.position"
    ).bind(exp.id).bind(ids).bind(exp.root_account_id).bind(now).execute(&mut **tx).await?;
    sqlx::query(
        "UPDATE ai_experience_context_files f SET position = entry.position
         FROM unnest($2::bigint[]) WITH ORDINALITY AS entry(id, position)
         WHERE f.ai_experience_id = $1 AND f.attachment_id = entry.id AND f.position IS DISTINCT FROM entry.position"
    ).bind(exp.id).bind(ids).execute(&mut **tx).await?;
    Ok(())
}

pub async fn soft_delete_ai_experience(
    pool: &PgPool,
    id: i64,
) -> Result<Option<AiExperienceRow>, Error> {
    sqlx::query_as(&format!(
        "UPDATE ai_experiences SET workflow_state = 'deleted' \
         WHERE id = $1 AND workflow_state <> 'deleted' RETURNING {AI_EXP_COLS}"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn has_student_conversations(
    pool: &PgPool,
    ai_experience_id: i64,
    course_id: i64,
) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM ai_conversations \
           INNER JOIN enrollments ON enrollments.user_id = ai_conversations.user_id \
           WHERE ai_conversations.ai_experience_id = $1 \
             AND ai_conversations.workflow_state <> 'deleted' \
             AND enrollments.course_id = $2 \
             AND enrollments.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
             AND enrollments.workflow_state NOT IN ('deleted', 'rejected') \
         )",
    )
    .bind(ai_experience_id)
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn has_context_files(pool: &PgPool, ai_experience_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM ai_experience_context_files WHERE ai_experience_id = $1)",
    )
    .bind(ai_experience_id)
    .fetch_one(pool)
    .await
}

pub async fn latest_ai_conversation_for_user(
    pool: &PgPool,
    ai_experience_id: i64,
    user_id: i64,
) -> Result<Option<AiConversationRow>, Error> {
    sqlx::query_as(&format!(
        "SELECT {AI_CONV_COLS} FROM ai_conversations \
         WHERE ai_experience_id = $1 AND user_id = $2 AND workflow_state <> 'deleted' \
         ORDER BY updated_at DESC LIMIT 1"
    ))
    .bind(ai_experience_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn active_ai_conversation_for_user(
    pool: &PgPool,
    ai_experience_id: i64,
    user_id: i64,
) -> Result<Option<AiConversationRow>, Error> {
    sqlx::query_as(&format!(
        "SELECT {AI_CONV_COLS} FROM ai_conversations \
         WHERE ai_experience_id = $1 AND user_id = $2 AND workflow_state = 'active' \
         ORDER BY id ASC LIMIT 1"
    ))
    .bind(ai_experience_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn complete_ai_conversation(pool: &PgPool, id: i64) -> Result<(), Error> {
    sqlx::query(
        "UPDATE ai_conversations SET workflow_state = 'completed' \
         WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(id)
    .execute(pool)
    .await
    .map(drop)
}

pub async fn find_ai_conversation(pool: &PgPool, id: i64) -> Result<Option<AiConversationRow>, Error> {
    sqlx::query_as(&format!("SELECT {AI_CONV_COLS} FROM ai_conversations WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

#[derive(Clone, Debug, FromRow)]
pub struct AiStudentRow {
    pub id: i64,
    pub name: Option<String>,
    pub sortable_name: Option<String>,
    pub short_name: Option<String>,
    pub created_at: Option<NaiveDateTime>,
    pub sis_user_id: Option<String>,
    pub integration_id: Option<String>,
    pub login_id: Option<String>,
}

/// Distinct students in `course_id` (`@context.students.distinct`) with primary pseudonym fields.
pub async fn course_students_for_ai(pool: &PgPool, course_id: i64) -> Result<Vec<AiStudentRow>, Error> {
    sqlx::query_as(
        "SELECT DISTINCT ON (u.id) \
           u.id, u.name, u.sortable_name, u.short_name, u.created_at, \
           p.sis_user_id, p.integration_id, p.unique_id AS login_id \
         FROM public.users u \
         INNER JOIN public.enrollments e ON e.user_id = u.id \
         LEFT JOIN public.pseudonyms p ON p.user_id = u.id AND p.workflow_state <> 'deleted' \
         WHERE e.course_id = $1 \
           AND e.type = 'StudentEnrollment' \
           AND e.workflow_state IN ('active', 'invited', 'creation_pending', 'completed') \
         ORDER BY u.id ASC, p.position ASC NULLS LAST, p.id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Latest non-deleted `ai_conversations` per student for `ai_experience_id`.
pub async fn latest_ai_conversations_for_students(
    pool: &PgPool,
    ai_experience_id: i64,
    student_ids: &[i64],
) -> Result<Vec<AiConversationRow>, Error> {
    if student_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(&format!(
        "SELECT DISTINCT ON (user_id) {AI_CONV_COLS} \
         FROM public.ai_conversations \
         WHERE ai_experience_id = $1 \
           AND user_id = ANY($2) \
           AND workflow_state <> 'deleted' \
         ORDER BY user_id ASC, updated_at DESC"
    ))
    .bind(ai_experience_id)
    .bind(student_ids)
    .fetch_all(pool)
    .await
}

pub async fn create_ai_conversation(
    pool: &PgPool, exp: &AiExperienceRow, user_id: i64, remote_id: &str, now: NaiveDateTime,
) -> Result<i64, Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    sqlx::query_scalar(
        "INSERT INTO ai_conversations
          (ai_experience_id, user_id, course_id, root_account_id, account_id, llm_conversation_id,
           workflow_state, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, 'active', $7, $7) RETURNING id",
    ).bind(scope.stored(exp.id)?).bind(scope.stored(user_id)?).bind(scope.stored(exp.course_id)?).bind(scope.stored(exp.root_account_id)?).bind(scope.stored(exp.account_id)?)
        .bind(remote_id).bind(now).fetch_one(&mut *scope.tx).await

    }?;
    let __res = scope.returned(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}

#[derive(Default)]
pub struct ContextSync {
    pub created_id: Option<String>,
    pub documents: Vec<(i64, Option<String>)>,
}

pub async fn context_documents(pool: &PgPool, experience: i64) -> Result<Vec<(i64, Option<String>)>, Error> {
    sqlx::query_as(
        "SELECT attachment_id, llm_conversation_service_document_id FROM ai_experience_context_files
         WHERE ai_experience_id = $1 ORDER BY id",
    ).bind(experience).fetch_all(pool).await
}

pub async fn set_context_status(
    pool: &PgPool, experience: i64, status: &str, failed: &[String],
) -> Result<Vec<String>, Error> {
    sqlx::query("UPDATE ai_experiences SET context_index_status = $2 WHERE id = $1")
        .bind(experience).bind(status).execute(pool).await?;
    if failed.is_empty() { return Ok(Vec::new()); }
    sqlx::query_scalar(
        "SELECT a.display_name FROM attachments a JOIN ai_experience_context_files f ON a.id = f.attachment_id
         WHERE f.ai_experience_id = $1 AND f.llm_conversation_service_document_id = ANY($2)
           AND a.display_name IS NOT NULL ORDER BY f.id",
    ).bind(experience).bind(failed).fetch_all(pool).await
}

async fn apply_context_sync(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, experience: &mut AiExperienceRow, sync: ContextSync,
) -> Result<(), Error> {
    if let Some(remote) = sync.created_id {
        sqlx::query("UPDATE ai_experiences SET llm_conversation_context_id = $2 WHERE id = $1")
            .bind(experience.id).bind(&remote).execute(&mut **tx).await?;
        experience.llm_conversation_context_id = Some(remote);
    }
    if !sync.documents.is_empty() {
        for (attachment, doc) in sync.documents {
            if let Some(id) = doc {
                sqlx::query(
                    "UPDATE ai_experience_context_files SET llm_conversation_service_document_id = $3
                     WHERE ai_experience_id = $1 AND attachment_id = $2",
                ).bind(experience.id).bind(attachment).bind(id).execute(&mut **tx).await?;
            }
        }
        sqlx::query("UPDATE ai_experiences SET context_index_status = 'in_progress' WHERE id = $1")
            .bind(experience.id).execute(&mut **tx).await?;
        experience.context_index_status = "in_progress".into();
    }
    Ok(())
}

/// The three index scopes in SmartSearch, counting a record once even if
/// several chunks of its text have embeddings.
pub async fn embedding_counts(pool: &PgPool, course: i64) -> Result<(i64, i64), Error> {
    sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE indexed) FROM (
           SELECT EXISTS (SELECT 1 FROM public.assignment_embeddings e
                          WHERE e.assignment_id=a.id AND e.version=2) AS indexed
           FROM public.assignments a
           WHERE a.context_type='Course' AND a.context_id=$1 AND a.workflow_state<>'deleted'
           UNION ALL
           SELECT EXISTS (SELECT 1 FROM public.discussion_topic_embeddings e
                          WHERE e.discussion_topic_id=d.id AND e.version=2)
           FROM public.discussion_topics d
           WHERE d.context_type='Course' AND d.context_id=$1 AND d.workflow_state<>'deleted'
           UNION ALL
           SELECT EXISTS (SELECT 1 FROM public.wiki_page_embeddings e
                          WHERE e.wiki_page_id=w.id AND e.version=2)
           FROM public.wiki_pages w
           WHERE w.context_type='Course' AND w.context_id=$1 AND w.workflow_state<>'deleted'
         ) AS items"
    ).bind(course).fetch_one(pool).await
}

#[derive(Debug, FromRow)]
pub struct SearchMatch {
    pub id: i64,
    pub kind: String,
    pub title: Option<String>,
    pub body: Option<String>,
    pub slug: Option<String>,
    pub state: String,
    pub assignment: Option<i64>,
    pub distance: f64,
}

/// One result per content item, regardless of how many chunks matched.
/// Scope membership (including observed students) is applied before paging.
pub async fn embedding_matches(
    pool: &PgPool, course: i64, version: i64, vector: &str, types: &[String],
) -> Result<Vec<SearchMatch>, Error> {
    sqlx::query_as(
        "SELECT * FROM (
           SELECT a.id, 'Assignment' AS kind, a.title, a.description AS body, NULL::text AS slug,
                  a.workflow_state AS state, a.id AS assignment,
                  MIN(e.embedding OPERATOR(public.<=>) $3::text::public.vector) AS distance
           FROM public.assignments a JOIN public.assignment_embeddings e ON e.assignment_id=a.id
           WHERE a.context_type='Course' AND a.context_id=$1 AND a.workflow_state<>'deleted'
             AND e.version=$2 AND 'assignments'=ANY($4)
           GROUP BY a.id
           UNION ALL
           SELECT d.id, COALESCE(d.type,'DiscussionTopic'), d.title, d.message, NULL,
                  d.workflow_state, d.assignment_id,
                  MIN(e.embedding OPERATOR(public.<=>) $3::text::public.vector)
           FROM public.discussion_topics d JOIN public.discussion_topic_embeddings e ON e.discussion_topic_id=d.id
           WHERE d.context_type='Course' AND d.context_id=$1 AND d.workflow_state<>'deleted'
             AND e.version=$2 AND ((d.type IS NULL AND 'discussion_topics'=ANY($4))
               OR (d.type='Announcement' AND 'announcements'=ANY($4)))
           GROUP BY d.id
           UNION ALL
           SELECT w.id, 'WikiPage', w.title, w.body, w.url, w.workflow_state, w.assignment_id,
                  MIN(e.embedding OPERATOR(public.<=>) $3::text::public.vector)
           FROM public.wiki_pages w JOIN public.wiki_page_embeddings e ON e.wiki_page_id=w.id
           WHERE w.context_type='Course' AND w.context_id=$1 AND w.workflow_state<>'deleted'
             AND e.version=$2 AND 'pages'=ANY($4)
           GROUP BY w.id
         ) AS matches ORDER BY distance, id, kind",
    ).bind(course).bind(version).bind(vector).bind(types).fetch_all(pool).await
}
