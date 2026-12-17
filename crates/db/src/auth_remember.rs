//! `SessionPersistenceToken`: the "remember me" token row (`persist_by_cookie`,
//! `save_cookie`, `destroy_cookie`).

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

#[derive(Clone, Debug, FromRow)]
pub struct RememberTokenRow {
    pub id: i64,
    pub pseudonym_id: i64,
    pub crypted_token: String,
    pub token_salt: String,
    pub persistence_token: String,
    pub workflow_state: String,
    pub current_login_at: Option<NaiveDateTime>,
    pub current_login_ip: Option<String>,
    pub last_request_at: Option<NaiveDateTime>,
}

pub async fn insert_session_persistence_token(
    pool: &PgPool,
    pseudonym_id: i64,
    crypted_token: &str,
    token_salt: &str,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, pseudonym_id).await?;
    let __res = {
    sqlx::query_scalar(
        "INSERT INTO session_persistence_tokens (token_salt, crypted_token, pseudonym_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $4) RETURNING id",
    )
    .bind(token_salt)
    .bind(crypted_token)
    .bind(scope.stored(pseudonym_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    let __res = scope.returned(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `SessionPersistenceToken.where(id: token_id).first` joined with its pseudonym.
pub async fn find_token_with_pseudonym(
    pool: &PgPool,
    token_id: i64,
) -> Result<Option<RememberTokenRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT t.id, t.pseudonym_id, t.crypted_token, t.token_salt,
                p.persistence_token, p.workflow_state,
                p.current_login_at, p.current_login_ip, p.last_request_at
         FROM public.session_persistence_tokens t
         INNER JOIN public.pseudonyms p ON p.id = t.pseudonym_id
         WHERE t.id = $1",
    )
    .bind(token_id)
    .fetch_optional(pool)
    .await
}

/// `SessionPersistenceToken#destroy` (hard delete; not SoftDeletable).
pub async fn delete_session_persistence_token(
    pool: &PgPool,
    token_id: i64,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, token_id).await?;
    sqlx::query("DELETE FROM session_persistence_tokens WHERE id = $1")
        .bind(scope.stored(token_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `PseudonymSession#persist_by_cookie` -> `save!` magic columns update.
pub async fn record_remember_me_login(
    pool: &PgPool,
    pseudonym_id: i64,
    prev_login_at: Option<NaiveDateTime>,
    prev_login_ip: Option<&str>,
    remote_ip: Option<&str>,
    update_last_request_at: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, pseudonym_id).await?;
    sqlx::query(
        "UPDATE pseudonyms
         SET login_count = login_count + 1,
             last_login_at = $2,
             current_login_at = $3,
             last_login_ip = $4,
             current_login_ip = $5,
             last_request_at = CASE WHEN $6 THEN $3 ELSE last_request_at END,
             updated_at = $3
         WHERE id = $1",
    )
    .bind(scope.stored(pseudonym_id)?)
    .bind(prev_login_at)
    .bind(now)
    .bind(prev_login_ip)
    .bind(remote_ip)
    .bind(update_last_request_at)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}
