//! The Google Drive rows `GoogleDocsCollaboration#google_drive_for_user` reads.

use sqlx::PgPool;

/// `user.user_services.where(service: "google_drive").first`: its `token`
/// (the refresh token) and `secret` (the access token). No ORDER BY, as Rails.
pub async fn google_drive_tokens(pool: &PgPool, user_id: i64) -> Result<Option<(Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT token, secret FROM public.user_services WHERE user_id = $1 AND service = 'google_drive' LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// The `google_drive` plugin setting's `settings` YAML and `disabled`.
pub async fn google_drive_plugin(pool: &PgPool) -> Result<Option<(Option<String>, Option<bool>)>, sqlx::Error> {
    sqlx::query_as("SELECT settings, disabled FROM public.plugin_settings WHERE name = 'google_drive' LIMIT 1")
        .fetch_optional(pool)
        .await
}

/// A collaboration's `save!` from `collaborations#update`: the form's fields
/// when one changed (with `updated_at`), then `touch_context`.
pub async fn save_collaboration(
    pool: &PgPool,
    id: i64,
    fields: Option<(&str, Option<&str>, Option<&str>)>,
    context_type: &str,
    context_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if let Some((title, description, url)) = fields {
        sqlx::query("UPDATE public.collaborations SET title = $2, description = $3, url = $4, updated_at = $5 WHERE id = $1")
            .bind(id)
            .bind(title)
            .bind(description)
            .bind(url)
            .bind(now)
            .execute(pool)
            .await?;
    }
    let table = if context_type == "Group" { "public.groups" } else { "public.courses" };
    sqlx::query(&format!("UPDATE {table} SET updated_at = $2 WHERE id = $1"))
        .bind(context_id)
        .bind(now)
        .execute(pool)
        .await
        .map(drop)
}
