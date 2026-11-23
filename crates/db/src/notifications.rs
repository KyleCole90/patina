use sqlx::PgPool;

/// `Notification.where(category:).first`: the lowest id in the category.
pub async fn first_in_category(pool: &PgPool, category: &str) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM public.notifications WHERE category = $1 ORDER BY id LIMIT 1")
        .bind(category)
        .fetch_optional(pool)
        .await
}
