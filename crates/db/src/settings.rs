use sqlx::PgPool;

/// `Setting.get(name)` without the cache: the row's value, if any.
pub async fn get(pool: &PgPool, name: &str) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT value FROM public.settings WHERE name = $1")
        .bind(name)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}
