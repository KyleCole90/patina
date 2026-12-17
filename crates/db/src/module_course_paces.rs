//! Rows for `ContentTag#update_course_pace_module_items`
//! (`app/models/content_tag.rb:819`), the module item side of course paces.

use chrono::NaiveDateTime;
use sqlx::PgPool;

/// `course.course_paces.published.find_each`: `(id, root_account_id)` by id.
pub async fn published_paces(pool: &PgPool, course_id: i64) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, root_account_id FROM public.course_paces
         WHERE course_id = $1 AND workflow_state = 'active' AND published_at IS NOT NULL
         ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `ContentTag#assignment`: the assignment of an `Assignment` tag, or the
/// `assignment_id` of a discussion, quiz or page tag, when that row exists.
pub async fn tag_assignment_id(pool: &PgPool, tag_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT a.id FROM public.content_tags t
         LEFT JOIN public.discussion_topics d ON t.content_type = 'DiscussionTopic' AND d.id = t.content_id
         LEFT JOIN public.quizzes q ON t.content_type = 'Quizzes::Quiz' AND q.id = t.content_id
         LEFT JOIN public.wiki_pages w ON t.content_type = 'WikiPage' AND w.id = t.content_id
         JOIN public.assignments a ON a.id = CASE t.content_type
             WHEN 'Assignment' THEN t.content_id
             WHEN 'DiscussionTopic' THEN d.assignment_id
             WHEN 'Quizzes::Quiz' THEN q.assignment_id
             WHEN 'WikiPage' THEN w.assignment_id END
         WHERE t.id = $1",
    )
    .bind(tag_id)
    .fetch_optional(pool)
    .await
}

/// Whether any of `tag_ids`' assignments has an override row, in any state
/// (`assignment.assignment_overrides`).
pub async fn any_tag_assignment_overrides(pool: &PgPool, tag_ids: &[i64]) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.content_tags t
           LEFT JOIN public.discussion_topics d ON t.content_type = 'DiscussionTopic' AND d.id = t.content_id
           LEFT JOIN public.quizzes q ON t.content_type = 'Quizzes::Quiz' AND q.id = t.content_id
           LEFT JOIN public.wiki_pages w ON t.content_type = 'WikiPage' AND w.id = t.content_id
           JOIN public.assignment_overrides o ON o.assignment_id = CASE t.content_type
               WHEN 'Assignment' THEN t.content_id
               WHEN 'DiscussionTopic' THEN d.assignment_id
               WHEN 'Quizzes::Quiz' THEN q.assignment_id
               WHEN 'WikiPage' THEN w.assignment_id END
           WHERE t.id = ANY($1))",
    )
    .bind(tag_ids)
    .fetch_one(pool)
    .await
}

/// `course_pace.course_pace_module_items.find_by(module_item_id:)`.
pub async fn find_pace_item(pool: &PgPool, pace_id: i64, tag_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.course_pace_module_items
         WHERE course_pace_id = $1 AND module_item_id = $2 LIMIT 1",
    )
    .bind(pace_id)
    .bind(tag_id)
    .fetch_optional(pool)
    .await
}

pub async fn insert_pace_item(
    pool: &PgPool,
    pace_id: i64,
    tag_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    let __res = {
    sqlx::query_scalar(
        "INSERT INTO course_pace_module_items
           (course_pace_id, duration, module_item_id, root_account_id, created_at, updated_at)
         VALUES ($1, 0, $2, $3, $4, $4) RETURNING id",
    )
    .bind(scope.stored(pace_id)?)
    .bind(scope.stored(tag_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    let __res = scope.returned(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn delete_pace_item(pool: &PgPool, id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query("DELETE FROM course_pace_module_items WHERE id = $1")
        .bind(scope.stored(id)?)
        .execute(&mut *scope.tx)
        .await
        .map(|_| ())

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `ContentTag.where(context_module_id:).where.not(workflow_state: "deleted")`,
/// in the order Rails loads them (no `ORDER BY`).
pub async fn module_live_tag_ids(pool: &PgPool, module_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.content_tags
         WHERE context_module_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(module_id)
    .fetch_all(pool)
    .await
}
