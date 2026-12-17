use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

#[derive(Clone, Debug, FromRow, PartialEq, Eq)]
pub struct AccessToken {
    pub id: i64,
    pub developer_key_id: i64,
    pub user_id: Option<i64>,
    pub real_user_id: Option<i64>,
    pub workflow_state: String,
    pub expires_at: Option<NaiveDateTime>,
    pub permanent_expires_at: Option<NaiveDateTime>,
    pub last_used_at: Option<NaiveDateTime>,
    /// `serialize :scopes, type: Array` (YAML).
    pub scopes: Option<String>,
    pub filter_includes: bool,
}

/// `AccessToken.authenticate(..., load_pseudonym_from_access_token: true)`:
/// any row whose `crypted_token` is one of `hashes`, active rows first.
pub async fn find_by_crypted(
    pool: &PgPool,
    hashes: &[String],
) -> Result<Option<AccessToken>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, developer_key_id, user_id, real_user_id, workflow_state, expires_at,
                permanent_expires_at, last_used_at, scopes,
                COALESCE((SELECT require_scopes AND NOT COALESCE(allow_includes, false)
                          FROM public.developer_keys WHERE id = access_tokens.developer_key_id), false) AS filter_includes
         FROM public.access_tokens WHERE crypted_token = ANY($1)
         ORDER BY workflow_state = 'active' DESC, workflow_state LIMIT 1",
    )
    .bind(hashes)
    .fetch_optional(pool)
    .await
}

/// `AccessToken#used!`: at most one write per 10 minutes, and none when
/// another request already moved `last_used_at`.
// write-safety: Rails' rerun finds `last_used_at` fresh and skips its own
pub async fn touch(
    pool: &PgPool,
    token: &AccessToken,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    touch_at(pool, token.id, token.last_used_at, now, now).await
}

/// A delayed cross-region use has two times. Throttle at execution, then
/// persist the time of the original request when the row is still current.
pub async fn touch_at(
    pool: &PgPool,
    id: i64,
    last_used_at: Option<NaiveDateTime>,
    now: NaiveDateTime,
    at: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if last_used_at.is_some_and(|t| t >= now - chrono::Duration::minutes(10)) {
        return Ok(());
    }

    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;    sqlx::query(
        "UPDATE access_tokens SET last_used_at = $2, updated_at = $2
         WHERE id IN (SELECT id FROM access_tokens
                      WHERE id = $1 AND last_used_at IS NOT DISTINCT FROM $3
                      FOR UPDATE SKIP LOCKED)",
    )
    .bind(scope.stored(id)?)
    .bind(at)
    .bind(last_used_at)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}
