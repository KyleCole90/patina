//! Reads for the `RequestThrottle` middleware.

use sqlx::PgPool;

/// Every `request_throttle.*` setting row as (name without the prefix, value).
pub async fn settings(pool: &PgPool) -> Result<Vec<(String, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT substr(name, 18), value FROM public.settings WHERE name LIKE 'request_throttle.%'",
    )
    .fetch_all(pool)
    .await
}

/// `ContextExternalTool.find_by(id:).domain`.
pub async fn tool_domain(pool: &PgPool, id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar::<_, Option<String>>("SELECT domain FROM public.context_external_tools WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

/// The access token's (developer key id, developer key `unified_tool_id`).
pub async fn token_developer_key(
    pool: &PgPool,
    crypted_token: &str,
) -> Result<Option<(Option<i64>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT t.developer_key_id, k.unified_tool_id FROM public.access_tokens t
         LEFT JOIN public.developer_keys k ON k.id = t.developer_key_id WHERE t.crypted_token = $1",
    )
    .bind(crypted_token)
    .fetch_optional(pool)
    .await
}

/// Active `oauth_client_configs` matching any (type, identifier) pair under
/// one of `roots`: (type, maximum, high water mark, outflow, upfront cost).
pub async fn client_configs(
    pool: &PgPool,
    types: &[String],
    identifiers: &[String],
    roots: &[i64],
) -> Result<Vec<(String, Option<i32>, Option<i32>, Option<i32>, Option<i32>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT c.type, c.throttle_maximum, c.throttle_high_water_mark, c.throttle_outflow, c.throttle_upfront_cost
         FROM public.oauth_client_configs c
         JOIN unnest($1::text[], $2::text[]) AS w(type, identifier) ON w.type = c.type AND w.identifier = c.identifier
         WHERE c.workflow_state <> 'deleted' AND c.root_account_id = ANY($3)",
    )
    .bind(types)
    .bind(identifiers)
    .bind(roots)
    .fetch_all(pool)
    .await
}
