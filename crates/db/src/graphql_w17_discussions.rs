//! Rows the GraphQL discussion resolvers read in wave 17.
use sqlx::PgPool;

/// `DiscussionTopic.where(id:).pick(:context_type, :context_id)`, any state.
pub async fn topic_context(pool: &PgPool, topic_id: i64) -> Result<Option<(String, i64)>, sqlx::Error> {
    sqlx::query_as("SELECT context_type, context_id FROM public.discussion_topics WHERE id = $1")
        .bind(topic_id)
        .fetch_optional(pool)
        .await
}

/// `Course.active.find`: any state but deleted.
pub async fn course_active(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.courses WHERE id = $1 AND workflow_state <> 'deleted')")
        .bind(course_id)
        .fetch_one(pool)
        .await
}

/// `Group.active.find`: any state but deleted.
pub async fn group_active(pool: &PgPool, group_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.groups WHERE id = $1 AND workflow_state <> 'deleted')")
        .bind(group_id)
        .fetch_one(pool)
        .await
}
