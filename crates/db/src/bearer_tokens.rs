//! `AccessToken.authenticate`'s lookup: whether any `access_tokens` row has
//! one of the token's hashes (`all_hashed_tokens`), in any state.

use sqlx::PgPool;

pub async fn any_with_crypted_token(pool: &PgPool, hashes: &[String]) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM public.access_tokens WHERE crypted_token = ANY($1))")
        .bind(hashes)
        .fetch_one(pool)
        .await
}
