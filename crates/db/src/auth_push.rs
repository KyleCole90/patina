//! `NotificationEndpoint` reads for push communication channels.

use sqlx::PgPool;

/// `@access_token.notification_endpoints.where("lower(token) = lower(?)", token).exists?`
pub async fn endpoint_exists(pool: &PgPool, access_token_id: i64, token: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.notification_endpoints
                        WHERE access_token_id = $1 AND lower(token) = lower($2) AND workflow_state = 'active')",
    )
    .bind(access_token_id)
    .bind(token)
    .fetch_one(pool)
    .await
}
