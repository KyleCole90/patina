//! Rows the LDAP login steps read and write.

use chrono::NaiveDateTime;
use sqlx::PgPool;

use crate::auth_rows::{AuthPseudonymRow, PSEUDONYM_SELECT};

/// `account.pseudonyms.for_auth_configuration(unique_id, ldap_provider)`:
/// active, the provider's or none, the provider's first.
pub async fn find_pseudonym_for_auth_configuration(
    pool: &PgPool,
    account_id: i64,
    provider_id: i64,
    unique_id_normalized: &str,
) -> Result<Option<AuthPseudonymRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "{PSEUDONYM_SELECT}
         WHERE p.account_id = $1
           AND p.workflow_state = 'active'
           AND (p.authentication_provider_id IS NULL OR p.authentication_provider_id = $2)
           AND p.unique_id_normalized = $3
         ORDER BY p.authentication_provider_id NULLS LAST
         LIMIT 1"
    ))
    .bind(account_id)
    .bind(provider_id)
    .bind(unique_id_normalized)
    .fetch_optional(pool)
    .await
}

/// `update_attribute(:last_timeout_failure, Time.zone.now)`
pub async fn set_auth_provider_last_timeout_failure(pool: &PgPool, id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE authentication_providers SET last_timeout_failure = $2, updated_at = $2 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `infer_auth_provider`'s `save!` when inferred providers persist.
pub async fn set_pseudonym_auth_provider(pool: &PgPool, id: i64, provider_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE pseudonyms SET authentication_provider_id = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(scope.stored(provider_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `add_ldap_channel`'s `save_without_session_maintenance`.
pub async fn set_pseudonym_communication_channel(pool: &PgPool, id: i64, cc_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE pseudonyms SET communication_channel_id = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(scope.stored(cc_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `account.canvas_authentication_provider`'s `settings` JSON: the first
/// active canvas provider, or `None` without one.
pub async fn canvas_provider_settings(pool: &PgPool, account_id: i64) -> Result<Option<Option<String>>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT settings::text FROM public.authentication_providers
         WHERE account_id = $1 AND workflow_state = 'active' AND auth_type = 'canvas'
         ORDER BY position ASC NULLS LAST, id ASC LIMIT 1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await
}

/// A channel `add_ldap_channel` builds leaves `build_pseudonym_on_confirm`
/// unset (`insert_comm_channel` writes a boolean).
pub async fn unset_build_pseudonym_on_confirm(pool: &PgPool, cc_id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, cc_id).await?;
    sqlx::query("UPDATE communication_channels SET build_pseudonym_on_confirm = NULL WHERE id = $1")
        .bind(scope.stored(cc_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}
