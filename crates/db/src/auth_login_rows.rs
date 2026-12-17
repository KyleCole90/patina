//! Rows for the login flows that finish in `Login::Shared#successful_login`:
//! OTP setup and verification, and the providers' lookups.

use chrono::NaiveDateTime;
use sqlx::PgPool;

/// `account.authentication_providers.active.first`'s `auth_type`
/// (`ordered`: by position).
pub async fn first_active_auth_provider_type(pool: &PgPool, account_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT auth_type FROM public.authentication_providers
         WHERE account_id = $1 AND workflow_state <> 'deleted'
         ORDER BY position, id LIMIT 1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await
}

/// What `mfa_settings(pseudonym_hint:)` and `otp_via_sms_provider?` read
/// from `@current_pseudonym`.
#[derive(sqlx::FromRow)]
pub struct PseudonymHint {
    pub account_id: i64,
    pub account_settings: Option<String>,
    pub unique_id: String,
    pub provider_id: Option<i64>,
    pub provider_settings: Option<String>,
    pub provider_account_settings: Option<String>,
}

pub async fn pseudonym_hint(pool: &PgPool, pseudonym_id: i64) -> Result<Option<PseudonymHint>, sqlx::Error> {
    sqlx::query_as(
        "SELECT p.account_id, a.settings AS account_settings, p.unique_id,
                ap.id AS provider_id, ap.settings::text AS provider_settings, apa.settings AS provider_account_settings
         FROM public.pseudonyms p
         JOIN public.accounts a ON a.id = p.account_id
         LEFT JOIN public.authentication_providers ap ON ap.id = p.authentication_provider_id
         LEFT JOIN public.accounts apa ON apa.id = ap.account_id
         WHERE p.id = $1",
    )
    .bind(pseudonym_id)
    .fetch_optional(pool)
    .await
}

/// `account.canvas_authentication_provider`'s settings, when the account
/// has an active canvas provider.
pub async fn canvas_provider_settings(pool: &PgPool, account_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT settings::text FROM public.authentication_providers
         WHERE account_id = $1 AND auth_type = 'canvas' AND workflow_state <> 'deleted'
         ORDER BY position, id LIMIT 1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await
}

/// A communication channel's id, path, type and state.
#[derive(sqlx::FromRow, Clone)]
pub struct Channel {
    pub id: i64,
    pub path: String,
    pub path_type: String,
    pub workflow_state: String,
}

const CC: &str = "SELECT id, path, path_type, workflow_state FROM public.communication_channels";

/// `user.communication_channels.find(id)` (any state).
pub async fn user_channel(pool: &PgPool, user_id: i64, id: i64) -> Result<Option<Channel>, sqlx::Error> {
    sqlx::query_as(&format!("{CC} WHERE user_id = $1 AND id = $2"))
        .bind(user_id)
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `CommunicationChannel.find_by(id:)` for `user.otp_communication_channel`.
pub async fn channel(pool: &PgPool, id: i64) -> Result<Option<Channel>, sqlx::Error> {
    sqlx::query_as(&format!("{CC} WHERE id = $1")).bind(id).fetch_optional(pool).await
}

/// `user.communication_channels.sms.unretired` (in position order).
pub async fn unretired_sms_channels(pool: &PgPool, user_id: i64) -> Result<Vec<Channel>, sqlx::Error> {
    sqlx::query_as(&format!(
        "{CC} WHERE user_id = $1 AND path_type = 'sms' AND workflow_state <> 'retired' ORDER BY position, id"
    ))
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `user.communication_channels.sms.by_path(path).first`.
pub async fn sms_channel_by_path(pool: &PgPool, user_id: i64, path: &str) -> Result<Option<Channel>, sqlx::Error> {
    sqlx::query_as(&format!(
        "{CC} WHERE user_id = $1 AND path_type = 'sms' AND lower(path) = lower($2) ORDER BY position, id LIMIT 1"
    ))
    .bind(user_id)
    .bind(path)
    .fetch_optional(pool)
    .await
}

/// `User#email_channel`: the first unretired email channel.
pub async fn email_channel(pool: &PgPool, user_id: i64) -> Result<Option<Channel>, sqlx::Error> {
    sqlx::query_as(&format!(
        "{CC} WHERE user_id = $1 AND path_type = 'email' AND workflow_state <> 'retired' ORDER BY position, id LIMIT 1"
    ))
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// `retired` to `unconfirmed` (`cc.workflow_state = "unconfirmed"; cc.save!`).
pub async fn unretire_channel(pool: &PgPool, cc_id: i64, user_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    sqlx::query(
        "UPDATE communication_channels SET workflow_state = 'unconfirmed', updated_at = $2,
             root_account_ids = (SELECT root_account_ids FROM users WHERE id = $3)
         WHERE id = $1",
    )
    .bind(scope.stored(cc_id)?)
    .bind(now)
    .bind(scope.stored(user_id)?)
    .execute(&mut *scope.tx)
    .await?;
    // `clear_user_email_cache` touches the user
    sqlx::query("UPDATE users SET updated_at = $2 WHERE id = $1").bind(scope.stored(user_id)?).bind(now).execute(&mut *scope.tx).await?;
    scope.tx.commit().await
}

/// `user.authenticate_one_time_password(code)`: marks an unused backup
/// code used, atomically.
pub async fn use_one_time_password(pool: &PgPool, user_id: i64, code: &str, now: NaiveDateTime) -> Result<bool, sqlx::Error> {
    let id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM public.one_time_passwords WHERE user_id = $1 AND code = $2 AND NOT used LIMIT 1",
    )
    .bind(user_id)
    .bind(code)
    .fetch_optional(pool)
    .await?;
    let Some(id) = id else { return Ok(false) };
    let r = { let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?; let __r = sqlx::query("UPDATE one_time_passwords SET used = TRUE, updated_at = $3 WHERE user_id = $1 AND NOT used AND id = $2")
        .bind(scope.stored(user_id)?)
        .bind(id)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
    Ok(r.rows_affected() == 1)
}

/// `Login::OtpController#create` finishing setup: the backup codes go,
/// the channel (if any) is confirmed, and the user saves its new secret.
pub async fn configure_otp(
    pool: &PgPool,
    user_id: i64,
    secret: (&str, &str),
    channel: Option<(i64, bool)>,
    notifications_disabled: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    sqlx::query("DELETE FROM one_time_passwords WHERE user_id = $1").bind(scope.stored(user_id)?).execute(&mut *scope.tx).await?;
    if let Some((cc_id, true)) = channel {
        crate::registration_rows::activate_channel(&mut scope.tx, cc_id, user_id, notifications_disabled, now).await?;
    }
    sqlx::query(
        "UPDATE users
         SET otp_secret_key_enc = $2, otp_secret_key_salt = $3, otp_communication_channel_id = $4,
             preferences = COALESCE(preferences, E'--- {}\\n'), updated_at = $5
         WHERE id = $1",
    )
    .bind(scope.stored(user_id)?)
    .bind(secret.0)
    .bind(secret.1)
    .bind(channel.map(|c| c.0))
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await
}

/// `account.pseudonyms.for_auth_configuration(unique_id, aac)`: active, by
/// `unique_id_normalized`, of this provider, or (`unattached`, a `[nil, self]`
/// filter) of none, preferring this provider's.
pub async fn provider_pseudonym(
    pool: &PgPool,
    account_id: i64,
    provider_id: i64,
    unattached: bool,
    unique_id_normalized: &str,
) -> Result<Option<crate::auth_rows::AuthPseudonymRow>, sqlx::Error> {
    find_provider_login(pool, account_id, provider_id, unattached, unique_id_normalized, false).await
}

/// SAML includes suspended logins to prevent JIT provisioning a new one.
pub async fn find_provider_login(
    pool: &PgPool,
    account_id: i64,
    provider_id: i64,
    unattached: bool,
    unique_id_normalized: &str,
    include_suspended: bool,
) -> Result<Option<crate::auth_rows::AuthPseudonymRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "{} WHERE p.account_id = $1 AND (p.workflow_state = 'active' OR ($5 AND p.workflow_state = 'suspended')) AND p.unique_id_normalized = $3
           AND (p.authentication_provider_id = $2 OR ($4 AND p.authentication_provider_id IS NULL))
         ORDER BY p.authentication_provider_id NULLS LAST
         LIMIT 1",
        crate::auth_rows::PSEUDONYM_SELECT
    ))
    .bind(account_id)
    .bind(provider_id)
    .bind(unique_id_normalized)
    .bind(unattached)
    .bind(include_suspended)
    .fetch_optional(pool)
    .await
}

/// `sms.create!(path:)` leaves `build_pseudonym_on_confirm` nil, where
/// `auth_rows::insert_comm_channel` writes a boolean.
pub async fn clear_build_pseudonym_on_confirm(pool: &PgPool, id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query("UPDATE communication_channels SET build_pseudonym_on_confirm = NULL WHERE id = $1")
        .bind(scope.stored(id)?)
        .execute(&mut *scope.tx)
        .await
        .map(|_| ())

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}
