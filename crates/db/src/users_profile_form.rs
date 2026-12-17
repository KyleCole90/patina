//! Rows `profile#update` (the profile settings form) reads and writes.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

/// The columns the form edits that `users_rows::UserRow` doesn't carry.
pub async fn form_preferences(pool: &PgPool, user_id: i64) -> Result<(Option<bool>, Option<bool>), sqlx::Error> {
    sqlx::query_as("SELECT subscribe_to_emails, show_user_services FROM public.users WHERE id = $1")
        .bind(user_id)
        .fetch_one(pool)
        .await
}

#[allow(clippy::too_many_arguments)]
pub async fn update_user(
    pool: &PgPool,
    user_id: i64,
    name: Option<&str>,
    short_name: Option<&str>,
    sortable_name: Option<&str>,
    time_zone: Option<&str>,
    locale: Option<&str>,
    pronouns: Option<&str>,
    subscribe_to_emails: Option<bool>,
    show_user_services: Option<bool>,
    clear_avatar: bool,
    preferences: &str,
    stuck_sis_fields: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE users
         SET name = $2, short_name = $3, sortable_name = $4, time_zone = $5, locale = $6,
             pronouns = $7, subscribe_to_emails = $8, stuck_sis_fields = $9, updated_at = $10,
             preferences = $11, show_user_services = $12,
             avatar_image_source = CASE WHEN $13 THEN 'no_pic' ELSE avatar_image_source END,
             avatar_image_url = CASE WHEN $13 THEN NULL ELSE avatar_image_url END,
             avatar_state = CASE WHEN $13 THEN 'approved' ELSE avatar_state END
         WHERE id = $1",
    )
    .bind(scope.stored(user_id)?)
    .bind(name)
    .bind(short_name)
    .bind(sortable_name)
    .bind(time_zone)
    .bind(locale)
    .bind(pronouns)
    .bind(subscribe_to_emails)
    .bind(stuck_sis_fields)
    .bind(now)
    .bind(preferences)
    .bind(show_user_services)
    .bind(clear_avatar)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `@user.communication_channels.email.active.where(id:).first`.
pub async fn active_email_channel(pool: &PgPool, user_id: i64, cc_id: i64) -> Result<Option<(i64, i32)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, position FROM public.communication_channels
         WHERE user_id = $1 AND id = $2 AND path_type = 'email' AND workflow_state = 'active'
         ORDER BY position, id LIMIT 1",
    )
    .bind(user_id)
    .bind(cc_id)
    .fetch_optional(pool)
    .await
}

/// acts_as_list `move_to_top`: `insert_at(top_position)` shifts the rows
/// between the top and the channel's old position down by one.
pub async fn move_channel_to_top(
    pool: &PgPool,
    user_id: i64,
    cc_id: i64,
    position: i32,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let top: Option<i32> = sqlx::query_scalar("SELECT MIN(position) FROM communication_channels WHERE user_id = $1")
        .bind(scope.stored(user_id)?)
        .fetch_one(&mut *scope.tx)
        .await?;
    if let Some(top) = top.filter(|t| *t < position) {
        sqlx::query(
            "UPDATE communication_channels SET position = position + 1
             WHERE user_id = $1 AND position BETWEEN $2 AND $3",
        )
        .bind(scope.stored(user_id)?)
        .bind(top)
        .bind(position - 1)
        .execute(&mut *scope.tx)
        .await?;
        sqlx::query("UPDATE communication_channels SET position = $1, updated_at = $2 WHERE id = $3")
            .bind(top)
            .bind(now)
            .bind(scope.stored(cc_id)?)
            .execute(&mut *scope.tx)
            .await?;
    }
    scope.tx.commit().await
}

#[derive(Debug, Clone, FromRow)]
pub struct PasswordPseudonym {
    pub id: i64,
    pub account_id: i64,
    pub unique_id: String,
    pub workflow_state: String,
    pub crypted_password: Option<String>,
    pub password_salt: Option<String>,
    pub password_auto_generated: Option<bool>,
    pub sis_ssha: Option<String>,
    pub authentication_provider_id: Option<i64>,
    pub auth_type: Option<String>,
}

/// `@user.pseudonyms.find(id)`, with its provider's type.
pub async fn user_pseudonym(pool: &PgPool, user_id: i64, id: i64) -> Result<Option<PasswordPseudonym>, sqlx::Error> {
    sqlx::query_as(
        "SELECT p.id, p.account_id, p.unique_id, p.workflow_state, p.crypted_password, p.password_salt,
                p.password_auto_generated, p.sis_ssha, p.authentication_provider_id, ap.auth_type
         FROM public.pseudonyms p
         LEFT JOIN public.authentication_providers ap ON ap.id = p.authentication_provider_id
         WHERE p.user_id = $1 AND p.id = $2",
    )
    .bind(user_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `account.authentication_providers.active.where(auth_type:)`, in list order.
pub async fn active_provider_ids(pool: &PgPool, account_id: i64, auth_type: &str) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.authentication_providers
         WHERE account_id = $1 AND auth_type = $2 AND workflow_state = 'active'
         ORDER BY position, id",
    )
    .bind(account_id)
    .bind(auth_type)
    .fetch_all(pool)
    .await
}

/// Pseudonym#infer_auth_provider saves a newly inferred provider on
/// successful verification before validating the proposed login changes.
pub async fn set_inferred_provider(pool: &PgPool, id: i64, provider: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE pseudonyms SET authentication_provider_id = $2, updated_at = $3
                 WHERE id = $1 AND authentication_provider_id IS NULL")
        .bind(scope.stored(id)?).bind(scope.stored(provider)?).bind(now).execute(&mut *scope.tx).await?;
    scope.tx.commit().await
}

/// Authlogic's `password=` (new hash and salt, reset persistence token).
pub async fn set_pseudonym_password(
    pool: &PgPool,
    id: i64,
    crypted: &str,
    salt: &str,
    persistence_token: &str,
    inferred_provider: Option<i64>,
    login: Option<(&str, &str)>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query(
        "UPDATE pseudonyms
         SET crypted_password = $2, password_salt = $3, persistence_token = $4,
             password_auto_generated = false, updated_at = $5,
             authentication_provider_id = COALESCE(authentication_provider_id, $6),
             unique_id = COALESCE($7, unique_id), unique_id_normalized = COALESCE($8, unique_id_normalized)
         WHERE id = $1",
    )
    .bind(scope.stored(id)?)
    .bind(crypted)
    .bind(salt)
    .bind(persistence_token)
    .bind(now)
    .bind(scope.stored_opt(inferred_provider)?)
    .bind(login.map(|l| l.0))
    .bind(login.map(|l| l.1))
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `user.communication_channel`: the first unretired channel.
pub async fn primary_channel(pool: &PgPool, user_id: i64) -> Result<Option<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, path FROM public.communication_channels
         WHERE user_id = $1 AND workflow_state <> 'retired'
         ORDER BY position, id LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// `user.pseudonym`: the first login not deleted.
pub async fn primary_pseudonym(pool: &PgPool, user_id: i64) -> Result<Option<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, unique_id FROM public.pseudonyms
         WHERE user_id = $1 AND workflow_state <> 'deleted'
         ORDER BY position, id LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// The settings of each active login's account (`pseudonyms.active.map(&:account)`).
pub async fn active_login_account_settings(pool: &PgPool, user_id: i64) -> Result<Vec<Option<String>>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT a.settings FROM public.pseudonyms p JOIN public.accounts a ON a.id = p.account_id
         WHERE p.user_id = $1 AND p.workflow_state = 'active'
         ORDER BY p.position, p.id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

#[derive(Debug, Clone, FromRow)]
pub struct SettingsToken {
    pub id: i64,
    pub workflow_state: String,
    pub purpose: Option<String>,
    pub permanent_expires_at: Option<NaiveDateTime>,
    pub last_used_at: Option<NaiveDateTime>,
    pub token_hint: Option<String>,
    pub app_name: Option<String>,
}

/// `AccessToken.visible_tokens(user.access_tokens)` for the settings page.
/// `user.access_tokens` has no ORDER BY: scan the table the way Rails does
/// (scalar subqueries leave its scan alone), so rows come in Rails' order.
pub async fn settings_tokens(pool: &PgPool, user_id: i64) -> Result<Vec<SettingsToken>, sqlx::Error> {
    let rows: Vec<(SettingsToken, bool)> = sqlx::query_as::<_, (i64, String, Option<String>, Option<NaiveDateTime>, Option<NaiveDateTime>, Option<String>, Option<String>, bool)>(
        "SELECT t.id, t.workflow_state, t.purpose, t.permanent_expires_at, t.last_used_at, t.token_hint,
                (SELECT dk.name FROM public.developer_keys dk WHERE dk.id = t.developer_key_id),
                COALESCE((SELECT dk.internal_service FROM public.developer_keys dk WHERE dk.id = t.developer_key_id), false)
         FROM public.access_tokens t
         WHERE t.user_id = $1 AND t.workflow_state IN ('active', 'pending')",
    )
    .bind(user_id)
    .persistent(false)
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|(id, workflow_state, purpose, permanent_expires_at, last_used_at, token_hint, app_name, internal)| {
        (SettingsToken { id, workflow_state, purpose, permanent_expires_at, last_used_at, token_hint, app_name }, internal)
    })
    .collect();
    Ok(rows.into_iter().filter(|(_, internal)| !internal).map(|(t, _)| t).collect())
}
