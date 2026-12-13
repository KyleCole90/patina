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
