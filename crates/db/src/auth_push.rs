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

/// `@access_token.notification_endpoints.create!(token:)` after its
/// `before_create` set `arn`.
pub async fn insert_endpoint(
    pool: &PgPool,
    access_token_id: i64,
    token: &str,
    arn: Option<&str>,
    now: chrono::NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, access_token_id).await?;
    let __res = {
    sqlx::query_scalar(
        "INSERT INTO notification_endpoints (access_token_id, token, arn, workflow_state, created_at, updated_at)
         VALUES ($1, $2, $3, 'active', $4, $4) RETURNING id",
    )
    .bind(scope.stored(access_token_id)?)
    .bind(token)
    .bind(arn)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    let __res = scope.returned(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}
