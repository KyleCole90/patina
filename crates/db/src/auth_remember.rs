//! `SessionPersistenceToken.generate`: the "remember me" token row.

use sqlx::PgPool;

pub async fn insert_session_persistence_token(
    pool: &PgPool,
    pseudonym_id: i64,
    crypted_token: &str,
    token_salt: &str,
    now: chrono::NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO public.session_persistence_tokens (token_salt, crypted_token, pseudonym_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $4) RETURNING id",
    )
    .bind(token_salt)
    .bind(crypted_token)
    .bind(pseudonym_id)
    .bind(now)
    .fetch_one(pool)
    .await
}
