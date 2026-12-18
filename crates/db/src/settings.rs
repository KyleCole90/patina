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

/// `Setting.get(name, default, set_if_nx: true)`: the row's value, else
/// `default`, stored first. A concurrent writer's row wins, and its value
/// is returned, so every process agrees on it.
pub async fn get_or_set_nx(pool: &PgPool, name: &str, default: &str) -> Result<Option<String>, sqlx::Error> {
    if let Some(v) = get_raw(pool, name).await? {
        return Ok(v);
    }
    { let mut tx = crate::shards::begin_write(pool).await?; let __r = sqlx::query(
        "INSERT INTO settings (name, value, created_at, updated_at) \
         VALUES ($1, $2, now() AT TIME ZONE 'UTC', now() AT TIME ZONE 'UTC') ON CONFLICT (name) DO NOTHING",
    )
    .bind(name)
    .bind(default)
    .execute(&mut *tx)
    .await?; tx.commit().await?; __r };
    get(pool, name).await
}

/// `Setting.set(name, value)` in the database: update the row, else insert
/// it.
pub async fn set(pool: &PgPool, name: &str, value: &str) -> Result<(), sqlx::Error> {
    let mut tx = crate::shards::begin_write(pool).await?;
    let updated = sqlx::query(
        "UPDATE settings SET value = $2, updated_at = now() AT TIME ZONE 'UTC' \
         WHERE name = $1 AND value IS DISTINCT FROM $2",
    )
    .bind(name)
    .bind(value)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        sqlx::query(
            "INSERT INTO settings (name, value, created_at, updated_at) \
             SELECT $1, $2, now() AT TIME ZONE 'UTC', now() AT TIME ZONE 'UTC' \
             WHERE NOT EXISTS (SELECT 1 FROM settings WHERE name = $1)",
        )
        .bind(name)
        .bind(value)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// `PluginSetting.find_by_name(name)`: `(settings, disabled)` if a row exists.
pub async fn plugin_setting(
    pool: &PgPool,
    name: &str,
) -> Result<Option<(Option<String>, Option<bool>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT settings, disabled FROM plugin_settings WHERE name = $1 ORDER BY id ASC LIMIT 1",
    )
    .bind(name)
    .fetch_optional(pool)
    .await
}
