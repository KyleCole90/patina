use sqlx::PgPool;

/// `Setting.get(name)` without the cache: the row's value, if any.
pub async fn get(pool: &PgPool, name: &str) -> Result<Option<String>, sqlx::Error> {
    get_raw(pool, name).await.map(Option::flatten)
}

/// Like [`get`], distinguishing a missing row (`None`) from a NULL value (`Some(None)`).
pub async fn get_raw(pool: &PgPool, name: &str) -> Result<Option<Option<String>>, sqlx::Error> {
    sqlx::query_scalar("SELECT value FROM public.settings WHERE name = $1")
        .bind(name)
        .fetch_optional(pool)
        .await
}

/// `PluginSetting.find_by_name(name)`: `(settings, disabled)` if a row exists.
pub async fn plugin_setting(
    pool: &PgPool,
    name: &str,
) -> Result<Option<(Option<String>, Option<bool>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT settings, disabled FROM public.plugin_settings WHERE name = $1 ORDER BY id ASC LIMIT 1",
    )
    .bind(name)
    .fetch_optional(pool)
    .await
}
