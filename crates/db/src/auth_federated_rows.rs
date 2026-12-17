//! Rows `AuthenticationProvider#provision_user` and
//! `#apply_federated_attributes` read and write.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

/// The user columns federated attributes set, plus what their save reads.
#[derive(Clone, Debug, Default, FromRow, PartialEq)]
pub struct FedUser {
    pub name: Option<String>,
    pub short_name: Option<String>,
    pub sortable_name: Option<String>,
    pub time_zone: Option<String>,
    pub locale: Option<String>,
    pub preferences: Option<String>,
    pub stuck_sis_fields: Option<String>,
}

pub async fn user(pool: &PgPool, id: i64) -> Result<Option<FedUser>, sqlx::Error> {
    sqlx::query_as(
        "SELECT name, short_name, sortable_name, time_zone, locale, preferences, stuck_sis_fields
         FROM public.users WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn update_user(pool: &PgPool, id: i64, u: &FedUser, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query(
        "UPDATE users SET name = $2, short_name = $3, sortable_name = $4, time_zone = $5, locale = $6,
         preferences = $7, stuck_sis_fields = $8, updated_at = $9 WHERE id = $1",
    )
    .bind(scope.stored(id)?)
    .bind(&u.name)
    .bind(&u.short_name)
    .bind(&u.sortable_name)
    .bind(&u.time_zone)
    .bind(&u.locale)
    .bind(&u.preferences)
    .bind(&u.stuck_sis_fields)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// A provisioned login: the pseudonym columns `provision_user` sets, and
/// the login Authlogic's session maintenance counts when it saves.
pub struct NewLogin<'a> {
    pub account_id: i64,
    pub provider_id: i64,
    pub unique_id: &'a str,
    pub unique_ids: Option<&'a str>,
    pub unique_id_normalized: &'a str,
    pub sis_user_id: Option<&'a str>,
    pub integration_id: Option<&'a str>,
    pub crypted_password: &'a str,
    pub password_salt: &'a str,
    pub persistence_token: &'a str,
    pub single_access_token: &'a str,
    pub perishable_token: &'a str,
    pub remote_ip: Option<&'a str>,
}

/// `user.save!` and `pseudonym.save!` for a new user: returns the user's
/// and the pseudonym's ids.
pub async fn insert_user_and_login(
    pool: &PgPool,
    u: &FedUser,
    uuid: &str,
    lti_id: &str,
    login: &NewLogin<'_>,
    now: NaiveDateTime,
) -> Result<(i64, i64), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, login.account_id).await?;
    let user_id: i64 = sqlx::query_scalar(
        "INSERT INTO users (name, short_name, sortable_name, time_zone, locale, preferences, stuck_sis_fields,
                                   workflow_state, uuid, lti_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, 'registered', $8, $9, $10, $10) RETURNING id",
    )
    .bind(&u.name)
    .bind(&u.short_name)
    .bind(&u.sortable_name)
    .bind(&u.time_zone)
    .bind(&u.locale)
    .bind(&u.preferences)
    .bind(&u.stuck_sis_fields)
    .bind(uuid)
    .bind(lti_id)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?;
    let login_id: i64 = sqlx::query_scalar(
        "INSERT INTO pseudonyms (user_id, account_id, workflow_state, unique_id, unique_id_normalized, sis_user_id,
                                        integration_id, crypted_password, password_salt, password_auto_generated,
                                        persistence_token, single_access_token, perishable_token, position,
                                        stuck_sis_fields, unique_ids, login_count, failed_login_count, last_request_at,
                                        current_login_at, current_login_ip, authentication_provider_id,
                                        created_at, updated_at)
         VALUES ($1, $2, 'active', $3, $4, $5, $6, $7, $8, true, $9, $10, $11, 1, 'unique_id,workflow_state', COALESCE($15::text::jsonb, '{}'),
                 1, 0, $12, $12, $13, $14, $12, $12) RETURNING id",
    )
    .bind(user_id)
    .bind(scope.stored(login.account_id)?)
    .bind(login.unique_id)
    .bind(login.unique_id_normalized)
    .bind(login.sis_user_id)
    .bind(login.integration_id)
    .bind(login.crypted_password)
    .bind(login.password_salt)
    .bind(login.persistence_token)
    .bind(login.single_access_token)
    .bind(login.perishable_token)
    .bind(now)
    .bind(login.remote_ip)
    .bind(scope.stored(login.provider_id)?)
    .bind(login.unique_ids)
    .fetch_one(&mut *scope.tx)
    .await?;
    let user_id = scope.returned(user_id)?;
    let login_id = scope.returned(login_id)?;
    scope.tx.commit().await?;
    Ok((user_id, login_id))
}

/// `pseudonym.account.pseudonyms.where(attribute => value).exists?`
pub async fn login_id_taken(pool: &PgPool, account_id: i64, column: &str, value: &str) -> Result<bool, sqlx::Error> {
    let column = if column == "integration_id" { "integration_id" } else { "sis_user_id" };
    sqlx::query_scalar(&format!(
        "SELECT EXISTS (SELECT 1 FROM public.pseudonyms WHERE account_id = $1 AND {column} = $2)"
    ))
    .bind(account_id)
    .bind(value)
    .fetch_one(pool)
    .await
}

pub async fn update_login_ids(
    pool: &PgPool,
    id: i64,
    sis_user_id: Option<&str>,
    integration_id: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query("UPDATE pseudonyms SET sis_user_id = $2, integration_id = $3, updated_at = $4 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(sis_user_id)
        .bind(integration_id)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `Account#get_role_by_name`: a built-in role by name, else the
/// not-deleted role of that name lowest in the chain, active first.
/// Returns the role's id and base role type.
pub async fn role_by_name(
    pool: &PgPool,
    root_account_id: i64,
    account_chain_ids: &[i64],
    name: &str,
) -> Result<Option<(i64, String)>, sqlx::Error> {
    let built_in: Option<(i64, String)> = sqlx::query_as(
        "SELECT id, base_role_type FROM public.roles
         WHERE workflow_state = 'built_in' AND root_account_id = $1 AND name = $2 ORDER BY id LIMIT 1",
    )
    .bind(root_account_id)
    .bind(name)
    .fetch_optional(pool)
    .await?;
    if built_in.is_some() {
        return Ok(built_in);
    }
    sqlx::query_as(
        "SELECT id, base_role_type FROM public.roles
         WHERE workflow_state <> 'deleted' AND name = $2 AND account_id = ANY($1)
         ORDER BY (CASE WHEN workflow_state = 'active' THEN 0 ELSE 1 END) * cardinality($1)
                  + COALESCE(array_position($1, account_id), cardinality($1)), id
         LIMIT 1",
    )
    .bind(account_chain_ids)
    .bind(name)
    .fetch_optional(pool)
    .await
}

/// The user's account users on one account: id, role id, workflow state.
pub async fn account_users(pool: &PgPool, account_id: i64, user_id: i64) -> Result<Vec<(i64, i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, role_id, workflow_state FROM public.account_users WHERE account_id = $1 AND user_id = $2 ORDER BY id",
    )
    .bind(account_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `user.communication_channels.email.by_path(path).first`: id and state.
pub async fn email_channel(pool: &PgPool, user_id: i64, path: &str) -> Result<Option<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, workflow_state FROM public.communication_channels
         WHERE user_id = $1 AND path_type IN ('email', 'personal_email') AND LOWER(path) = LOWER($2)
         ORDER BY id LIMIT 1",
    )
    .bind(user_id)
    .bind(path)
    .fetch_optional(pool)
    .await
}

/// An autoconfirmed channel's save: active, with its notification policies.
pub async fn activate_channel(pool: &PgPool, id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE communication_channels SET workflow_state = 'active', updated_at = $2 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    crate::registration_rows::build_policies_for_channel(&mut scope.tx, id, now).await?;
    scope.tx.commit().await
}
