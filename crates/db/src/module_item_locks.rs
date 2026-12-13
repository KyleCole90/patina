//! The rows `ContextModulesController#reevaluate_modules_if_locked` reads to
//! answer `tag.content.locked_for?(user)` (`low_level_locked_for?` of each
//! content type, without `check_policies` or `deep_check_if_needed`).

use chrono::NaiveDateTime;
use sqlx::PgPool;

/// An `Assignment`, with the submittable objects `each_submission_type` visits.
#[derive(Debug, sqlx::FromRow)]
pub struct AssignmentLock {
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub could_be_locked: bool,
    pub submission_types: Option<String>,
    /// An active override that moves `unlock_at` or `lock_at`: only these
    /// change `overridden_for(user)`'s dates (`select_override_by_attribute`).
    pub overridden: bool,
    /// `has_one :quiz`
    pub quiz_id: Option<i64>,
    pub wiki_page_id: Option<i64>,
    /// `has_one :discussion_topic` (no root topic, oldest first)
    pub topic_id: Option<i64>,
}

pub async fn assignment(pool: &PgPool, id: i64) -> Result<Option<AssignmentLock>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.unlock_at, a.lock_at, a.could_be_locked IS TRUE AS could_be_locked, a.submission_types,
                EXISTS (SELECT 1 FROM public.assignment_overrides o
                        WHERE o.assignment_id = a.id AND o.workflow_state = 'active'
                        AND (o.unlock_at_overridden OR o.lock_at_overridden)) AS overridden,
                (SELECT q.id FROM public.quizzes q WHERE q.assignment_id = a.id ORDER BY q.id LIMIT 1) AS quiz_id,
                (SELECT w.id FROM public.wiki_pages w WHERE w.assignment_id = a.id LIMIT 1) AS wiki_page_id,
                (SELECT t.id FROM public.discussion_topics t WHERE t.assignment_id = a.id AND t.root_topic_id IS NULL
                 ORDER BY t.created_at, t.id LIMIT 1) AS topic_id
         FROM public.assignments a WHERE a.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// A `Quizzes::Quiz`.
#[derive(Debug, sqlx::FromRow)]
pub struct QuizLock {
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    /// `for_assignment?`: the assignment exists and is an `online_quiz`.
    pub assignment_id: Option<i64>,
    pub only_visible_to_overrides: bool,
    /// An active override on the quiz or its assignment.
    pub overridden: bool,
    /// The user's first quiz submission has `manually_unlocked`.
    pub manually_unlocked: bool,
}

pub async fn quiz(pool: &PgPool, id: i64, user_id: i64) -> Result<Option<QuizLock>, sqlx::Error> {
    sqlx::query_as(
        "SELECT q.unlock_at, q.lock_at, q.only_visible_to_overrides,
                (SELECT a.id FROM public.assignments a
                 WHERE a.id = q.assignment_id AND a.submission_types = 'online_quiz') AS assignment_id,
                EXISTS (SELECT 1 FROM public.assignment_overrides o WHERE o.workflow_state = 'active'
                        AND (o.unlock_at_overridden OR o.lock_at_overridden)
                        AND (o.quiz_id = q.id OR o.assignment_id = q.assignment_id)) AS overridden,
                COALESCE((SELECT s.manually_unlocked IS TRUE FROM public.quiz_submissions s
                          WHERE s.quiz_id = q.id AND s.user_id = $2 ORDER BY s.id LIMIT 1), false) AS manually_unlocked
         FROM public.quizzes q WHERE q.id = $1",
    )
    .bind(id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// A `DiscussionTopic`, its dates already its assignment's when graded.
#[derive(Debug, sqlx::FromRow)]
pub struct TopicLock {
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub could_be_locked: bool,
    pub locked: bool,
    pub root_topic_id: Option<i64>,
    pub in_course: bool,
    /// An active override on the topic, or on its assignment when graded.
    pub overridden: bool,
}

pub async fn topic(pool: &PgPool, id: i64) -> Result<Option<TopicLock>, sqlx::Error> {
    sqlx::query_as(
        "SELECT CASE WHEN a.id IS NULL THEN COALESCE(t.unlock_at, t.delayed_post_at) ELSE a.unlock_at END AS unlock_at,
                CASE WHEN a.id IS NULL THEN t.lock_at ELSE a.lock_at END AS lock_at,
                t.could_be_locked IS TRUE AS could_be_locked, t.locked IS TRUE AS locked, t.root_topic_id,
                t.context_type = 'Course' AS in_course,
                EXISTS (SELECT 1 FROM public.assignment_overrides o WHERE o.workflow_state = 'active'
                        AND (o.unlock_at_overridden OR o.lock_at_overridden)
                        AND CASE WHEN a.id IS NULL THEN o.discussion_topic_id = t.id ELSE o.assignment_id = a.id END)
                  AS overridden
         FROM public.discussion_topics t LEFT JOIN public.assignments a ON a.id = t.assignment_id
         WHERE t.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// A `WikiPage`, its dates its assignment's when it has one.
#[derive(Debug, sqlx::FromRow)]
pub struct PageLock {
    pub assignment_id: Option<i64>,
    pub only_visible_to_overrides: bool,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub could_be_locked: bool,
    pub overridden: bool,
}

pub async fn wiki_page(pool: &PgPool, id: i64) -> Result<Option<PageLock>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id AS assignment_id, w.only_visible_to_overrides,
                CASE WHEN a.id IS NULL THEN w.unlock_at ELSE a.unlock_at END AS unlock_at,
                CASE WHEN a.id IS NULL THEN w.lock_at ELSE a.lock_at END AS lock_at,
                w.could_be_locked IS TRUE AS could_be_locked,
                EXISTS (SELECT 1 FROM public.assignment_overrides o WHERE o.workflow_state = 'active'
                        AND (o.unlock_at_overridden OR o.lock_at_overridden)
                        AND CASE WHEN a.id IS NULL THEN o.wiki_page_id = w.id ELSE o.assignment_id = a.id END)
                  AS overridden
         FROM public.wiki_pages w LEFT JOIN public.assignments a ON a.id = w.assignment_id
         WHERE w.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// An `Attachment`.
#[derive(Debug, sqlx::FromRow)]
pub struct AttachmentLock {
    /// `locked || Folder.is_locked?(folder_id)` at `now`.
    pub manually_locked: bool,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub could_be_locked: bool,
}

pub async fn attachment(pool: &PgPool, id: i64, now: NaiveDateTime) -> Result<Option<AttachmentLock>, sqlx::Error> {
    sqlx::query_as(
        "WITH RECURSIVE chain AS (
            SELECT f.id, f.parent_folder_id, f.locked, f.lock_at, f.unlock_at FROM public.folders f
              WHERE f.id = (SELECT folder_id FROM public.attachments WHERE id = $1)
            UNION ALL
            SELECT f.id, f.parent_folder_id, f.locked, f.lock_at, f.unlock_at FROM public.folders f
              JOIN chain c ON f.id = c.parent_folder_id
         )
         SELECT a.locked IS TRUE OR EXISTS (SELECT 1 FROM chain WHERE locked IS TRUE OR lock_at < $2 OR unlock_at > $2)
                  AS manually_locked,
                a.unlock_at, a.lock_at, a.could_be_locked IS TRUE AS could_be_locked
         FROM public.attachments a WHERE a.id = $1",
    )
    .bind(id)
    .bind(now)
    .fetch_optional(pool)
    .await
}
