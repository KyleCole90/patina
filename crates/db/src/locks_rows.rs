//! Rows for `CoursesController#locks` quiz and discussion topic assets.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

/// `@context.discussion_topics.active.where(id: ids)`, in the association's
/// `position DESC, created_at DESC` order: `(id, position, created_at)`.
pub async fn course_active_topics(
    pool: &PgPool,
    course_id: i64,
    ids: &[i64],
) -> Result<Vec<(i64, Option<i32>, NaiveDateTime)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, position, created_at FROM public.discussion_topics
         WHERE context_type = 'Course' AND context_id = $1
           AND workflow_state <> 'deleted' AND id = ANY($2)
         ORDER BY position DESC, created_at DESC",
    )
    .bind(course_id)
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Debug, FromRow)]
pub struct QuizLockRow {
    pub id: i64,
    pub assignment_id: Option<i64>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    /// active overrides on the quiz or its assignment (`overridden_for`)
    pub has_overrides: bool,
    /// a live module item for the quiz (`locked_by_module_item?`, module overrides)
    pub has_module_tags: bool,
    /// `quiz_submissions.where(user_id:).first&.manually_unlocked`
    pub manually_unlocked: Option<bool>,
}

/// `@context.quizzes.active.include_assignment.where(id: ids)`, in the
/// association's `lock_at, title, id` order.
pub async fn course_active_quizzes(
    pool: &PgPool,
    course_id: i64,
    ids: &[i64],
    user_id: i64,
) -> Result<Vec<QuizLockRow>, sqlx::Error> {
    course_active_quizzes_opt(pool, course_id, ids, Some(user_id)).await
}

/// Like [`course_active_quizzes`], also supporting an anonymous viewer (`user_id = None`).
pub async fn course_active_quizzes_opt(
    pool: &PgPool,
    course_id: i64,
    ids: &[i64],
    user_id: Option<i64>,
) -> Result<Vec<QuizLockRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT q.id, q.assignment_id, q.unlock_at, q.lock_at,
                EXISTS (SELECT 1 FROM public.assignment_overrides o
                        WHERE o.workflow_state = 'active'
                          AND (o.quiz_id = q.id OR o.assignment_id = q.assignment_id)) AS has_overrides,
                EXISTS (SELECT 1 FROM public.content_tags t
                        WHERE t.tag_type = 'context_module' AND t.workflow_state <> 'deleted'
                          AND ((t.content_type = 'Quizzes::Quiz' AND t.content_id = q.id)
                            OR (t.content_type = 'Assignment' AND t.content_id = q.assignment_id))) AS has_module_tags,
                CASE WHEN $3::bigint IS NULL THEN NULL
                     ELSE (SELECT s.manually_unlocked FROM public.quiz_submissions s
                           WHERE s.quiz_id = q.id AND s.user_id = $3 ORDER BY s.id LIMIT 1)
                END AS manually_unlocked
         FROM public.quizzes q
         WHERE q.context_type = 'Course' AND q.context_id = $1
           AND q.workflow_state <> 'deleted' AND q.id = ANY($2)
         ORDER BY q.lock_at, q.title, q.id",
    )
    .bind(course_id)
    .bind(ids)
    .bind(user_id)
    .fetch_all(pool)
    .await
}
