//! Postgres rows and queries for route group `auth`:
//! `access_tokens`, `developer_keys`, `pseudonyms`, `communication_channels`,
//! `authentication_providers`, `accounts` (SSO/auth settings), `users` (login/logout),
//! and `auditor_authentication_records` / `auditor_pseudonym_records`.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

// ============================================================================
// Accounts (auth / SSO / password policy settings)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct AuthAccountRow {
    pub id: i64,
    pub name: Option<String>,
    pub root_account_id: Option<i64>,
    pub parent_account_id: Option<i64>,
    pub workflow_state: String,
    pub settings: Option<String>,
    pub default_time_zone: Option<String>,
    pub default_locale: Option<String>,
    pub uuid: Option<String>,
}

impl AuthAccountRow {
    pub fn is_root_account(&self) -> bool {
        self.parent_account_id.is_none()
    }
}

pub async fn find_account(pool: &PgPool, id: i64) -> Result<Option<AuthAccountRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, root_account_id, parent_account_id, workflow_state, settings,
                default_time_zone, default_locale, uuid
         FROM accounts WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn account_brand_config_md5(
    pool: &PgPool,
    account_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(Option<String>,)> = sqlx::query_as(
        "SELECT brand_config_md5 FROM accounts WHERE id = $1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.and_then(|(m,)| m).filter(|s| !s.is_empty()))
}

pub async fn update_account_settings(
    pool: &PgPool,
    account_id: i64,
    settings_yaml: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, account_id).await?;
    sqlx::query("UPDATE accounts SET settings = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(account_id)?)
        .bind(settings_yaml)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Check if an account has a `user_account_associations` row for `user_id`.
pub async fn has_user_account_association(
    pool: &PgPool,
    account_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM user_account_associations
                       WHERE account_id = $1 AND user_id = $2)",
    )
    .bind(account_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `User.update_account_associations(incremental: true,
/// precalculated_associations: { root_account_id => 0 })`: a missing row is
/// created (`true`), a deeper one moved to depth 0.
pub async fn ensure_user_account_association(
    pool: &PgPool,
    root_account_id: i64,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    ensure_user_account_association_on(&mut *pool.acquire().await?, root_account_id, user_id, now).await
}

pub async fn ensure_user_account_association_on(
    conn: &mut sqlx::PgConnection,
    root_account_id: i64,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let inserted = sqlx::query(
        "INSERT INTO user_account_associations (user_id, account_id, root_account_id, depth, created_at, updated_at)
         VALUES ($1, $2, $2, 0, $3, $3)
         ON CONFLICT (user_id, account_id) DO NOTHING",
    )
    .bind(user_id)
    .bind(root_account_id)
    .bind(now)
    .execute(&mut *conn)
    .await?
    .rows_affected()
        > 0;
    if !inserted {
        sqlx::query("UPDATE user_account_associations SET depth = 0 WHERE user_id = $1 AND account_id = $2 AND depth > 0")
            .bind(user_id)
            .bind(root_account_id)
            .execute(&mut *conn)
            .await?;
    }
    Ok(inserted)
}

/// Check `account_users` existence for `user_id` on `account_id`.
pub async fn has_account_user(
    pool: &PgPool,
    account_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM account_users
                       WHERE account_id = $1 AND user_id = $2 AND workflow_state = 'active')",
    )
    .bind(account_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `StudentEnrollmentHelper#user_has_only_student_enrollments?`.
pub async fn user_has_only_student_enrollments(
    pool: &PgPool,
    root_account_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let is_admin: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM account_users
                       WHERE account_id = $1 AND user_id = $2)",
    )
    .bind(root_account_id)
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    if is_admin {
        return Ok(false);
    }
    let counts: (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COUNT(*) FILTER (WHERE type <> 'StudentEnrollment')
         FROM enrollments
         WHERE user_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(counts.0 > 0 && counts.1 == 0)
}

/// Distinct non-deleted enrollment types for `user_id` in courses under `root_account_id`.
pub async fn user_enrollment_types_in_root(
    pool: &PgPool,
    root_account_id: i64,
    user_id: i64,
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT type FROM enrollments
         WHERE user_id = $1 AND root_account_id = $2 AND workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .bind(root_account_id)
    .fetch_all(pool)
    .await
}

// ============================================================================
// Users (login, logout, OAuth2, registration)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct AuthUserRow {
    pub id: i64,
    pub name: Option<String>,
    pub short_name: Option<String>,
    pub sortable_name: Option<String>,
    pub workflow_state: String,
    pub time_zone: Option<String>,
    pub locale: Option<String>,
    pub uuid: Option<String>,
    pub last_logged_out: Option<NaiveDateTime>,
    pub preferences: Option<String>,
    pub otp_secret_key_enc: Option<String>,
    pub otp_communication_channel_id: Option<i64>,
    pub created_at: NaiveDateTime,
}

pub async fn find_user(pool: &PgPool, id: i64) -> Result<Option<AuthUserRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, short_name, sortable_name, workflow_state, time_zone, locale, uuid,
                last_logged_out, preferences, otp_secret_key_enc, otp_communication_channel_id,
                created_at
         FROM users WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_active_user(pool: &PgPool, id: i64) -> Result<Option<AuthUserRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, short_name, sortable_name, workflow_state, time_zone, locale, uuid,
                last_logged_out, preferences, otp_secret_key_enc, otp_communication_channel_id,
                created_at
         FROM users WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct TermsOfServiceRow {
    pub terms_type: String,
    pub passive: bool,
    pub terms_updated_at: Option<NaiveDateTime>,
}

pub async fn find_terms_of_service(
    pool: &PgPool,
    account_id: i64,
) -> Result<Option<TermsOfServiceRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT t.terms_type, t.passive, c.terms_updated_at
         FROM terms_of_services t
         LEFT JOIN terms_of_service_contents c ON c.id = t.terms_of_service_content_id
         WHERE t.account_id = $1 AND t.workflow_state <> 'deleted'
         LIMIT 1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await
}

pub async fn user_is_fake_student(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM enrollments
                       WHERE user_id = $1 AND type = 'StudentViewEnrollment')",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

// write-safety: `user.touch`; Rails' rerun touches it again
pub async fn touch_user(pool: &PgPool, user_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    sqlx::query("UPDATE users SET updated_at = $2 WHERE id = $1")
        .bind(scope.stored(user_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn register_user_and_set_tz(
    pool: &PgPool,
    user_id: i64,
    new_workflow_state: Option<&str>,
    new_time_zone: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if new_workflow_state.is_none() && new_time_zone.is_none() {
        return Ok(());
    }

    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;    sqlx::query(
        "UPDATE users
         SET workflow_state = COALESCE($2, workflow_state),
             time_zone = COALESCE($3, time_zone),
             updated_at = $4
         WHERE id = $1",
    )
    .bind(scope.stored(user_id)?)
    .bind(new_workflow_state)
    .bind(new_time_zone)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn update_user_last_logged_out(
    pool: &PgPool,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    sqlx::query("UPDATE users SET last_logged_out = $2 WHERE id = $1")
        .bind(scope.stored(user_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `User#associated_root_account_ids`: distinct account_ids from non-deleted pseudonyms + user_account_associations.
pub async fn user_associated_root_account_ids(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT account_id FROM (
           SELECT account_id FROM user_account_associations WHERE user_id = $1 AND depth = 0
           UNION
           SELECT account_id FROM pseudonyms WHERE user_id = $1 AND workflow_state <> 'deleted'
         ) t",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

// ============================================================================
// Developer Keys & Access Tokens
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct AuthDeveloperKeyRow {
    pub id: i64,
    pub api_key: Option<String>,
    pub name: Option<String>,
    pub user_name: Option<String>,
    pub email: Option<String>,
    pub icon_url: Option<String>,
    pub account_id: Option<i64>,
    pub root_account_id: i64,
    pub workflow_state: String,
    pub redirect_uri: Option<String>,
    pub redirect_uris: Vec<String>,
    pub trusted: Option<bool>,
    pub auto_expire_tokens: bool,
    pub require_scopes: bool,
    pub scopes: Option<String>,
    pub force_token_reuse: Option<bool>,
    pub replace_tokens: Option<bool>,
    pub internal_service: bool,
    pub test_cluster_only: bool,
    pub client_type: String,
    pub sns_arn: Option<String>,
}

impl AuthDeveloperKeyRow {
    pub fn is_public_client(&self) -> bool {
        self.client_type == "public"
    }

    pub fn app_name(&self) -> String {
        for candidate in [&self.name, &self.user_name, &self.email] {
            if let Some(s) = candidate
                && !s.trim().is_empty()
            {
                return s.clone();
            }
        }
        "Third-Party Application".to_string()
    }
}

pub async fn find_developer_key(
    pool: &PgPool,
    id: i64,
) -> Result<Option<AuthDeveloperKeyRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, api_key, name, user_name, email, icon_url, account_id, root_account_id,
                workflow_state, redirect_uri, redirect_uris, trusted, auto_expire_tokens,
                require_scopes, scopes, force_token_reuse, replace_tokens, internal_service,
                test_cluster_only, client_type, sns_arn
         FROM developer_keys WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn default_developer_key(
    pool: &PgPool,
) -> Result<Option<AuthDeveloperKeyRow>, sqlx::Error> {
    if let Some(id_str) = crate::settings::get(pool, "User-Generated_developer_key_id").await?
        && let Ok(id) = id_str.trim().parse::<i64>()
        && let Some(key) = find_developer_key(pool, id).await?
    {
        return Ok(Some(key));
    }
    sqlx::query_as(
        "SELECT id, api_key, name, user_name, email, icon_url, account_id, root_account_id,
                workflow_state, redirect_uri, redirect_uris, trusted, auto_expire_tokens,
                require_scopes, scopes, force_token_reuse, replace_tokens, internal_service,
                test_cluster_only, client_type, sns_arn
         FROM developer_keys
         WHERE account_id IS NULL AND name = 'User-Generated' AND workflow_state <> 'deleted'
         ORDER BY id ASC LIMIT 1",
    )
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct AuthAccessTokenRow {
    pub id: i64,
    pub developer_key_id: i64,
    pub user_id: Option<i64>,
    pub real_user_id: Option<i64>,
    pub root_account_id: i64,
    pub workflow_state: String,
    pub purpose: Option<String>,
    pub token_hint: Option<String>,
    pub crypted_token: Option<String>,
    pub crypted_refresh_token: Option<String>,
    pub scopes: Option<String>,
    pub remember_access: Option<bool>,
    pub last_used_at: Option<NaiveDateTime>,
    pub expires_at: Option<NaiveDateTime>,
    pub permanent_expires_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub developer_key_name: Option<String>,
}

const ACCESS_TOKEN_SELECT: &str =
    "SELECT t.id, t.developer_key_id, t.user_id, t.real_user_id, t.root_account_id,
            t.workflow_state, t.purpose, t.token_hint, t.crypted_token, t.crypted_refresh_token,
            t.scopes, t.remember_access, t.last_used_at, t.expires_at, t.permanent_expires_at,
            t.created_at, t.updated_at, dk.name AS developer_key_name
     FROM access_tokens t
     LEFT JOIN developer_keys dk ON dk.id = t.developer_key_id";

pub async fn list_user_generated_tokens(
    pool: &PgPool,
    user_id: i64,
    default_dev_key_id: i64,
) -> Result<Vec<AuthAccessTokenRow>, sqlx::Error> {
    list_user_generated_tokens_page(pool, user_id, default_dev_key_id, None).await
}

/// [`list_user_generated_tokens`] with folio's `LIMIT`/`OFFSET`: Postgres
/// rejects a negative limit the way it does for Rails.
pub async fn list_user_generated_tokens_page(
    pool: &PgPool,
    user_id: i64,
    default_dev_key_id: i64,
    limit_offset: Option<(i64, i64)>,
) -> Result<Vec<AuthAccessTokenRow>, sqlx::Error> {
    let page = if limit_offset.is_some() { " LIMIT $3 OFFSET $4" } else { "" };
    let (limit, offset) = limit_offset.unwrap_or_default();
    let sql = format!(
        "{ACCESS_TOKEN_SELECT}
         WHERE t.user_id = $1 AND t.developer_key_id = $2
         ORDER BY t.created_at ASC, t.id ASC{page}"
    );
    let q = sqlx::query_as(&sql).bind(user_id).bind(default_dev_key_id);
    let q = if limit_offset.is_some() { q.bind(limit).bind(offset) } else { q };
    q.fetch_all(pool).await
}

/// `access_token.activate!`: `pending` to `active`.
pub async fn activate_access_token(pool: &PgPool, id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query("UPDATE access_tokens SET workflow_state = 'active', updated_at = $2 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn find_access_token_by_id_for_user(
    pool: &PgPool,
    user_id: i64,
    id: i64,
) -> Result<Option<AuthAccessTokenRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "{ACCESS_TOKEN_SELECT}
         WHERE t.user_id = $1 AND t.id = $2 LIMIT 1"
    ))
    .bind(user_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_access_token_by_hint_for_user(
    pool: &PgPool,
    user_id: i64,
    hint: &str,
) -> Result<Option<AuthAccessTokenRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "{ACCESS_TOKEN_SELECT}
         WHERE t.user_id = $1 AND t.token_hint = $2 LIMIT 1"
    ))
    .bind(user_id)
    .bind(hint)
    .fetch_optional(pool)
    .await
}

pub async fn find_access_token_by_crypted_refresh(
    pool: &PgPool,
    hashes: &[String],
) -> Result<Option<AuthAccessTokenRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "{ACCESS_TOKEN_SELECT}
         WHERE t.workflow_state <> 'deleted' AND t.crypted_refresh_token = ANY($1)
         ORDER BY t.workflow_state = 'active' DESC, t.workflow_state LIMIT 1"
    ))
    .bind(hashes)
    .fetch_optional(pool)
    .await
}

pub async fn list_active_tokens_for_reuse(
    pool: &PgPool,
    user_id: i64,
    developer_key_id: i64,
    purpose: Option<&str>,
    real_user_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<Vec<AuthAccessTokenRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "{ACCESS_TOKEN_SELECT}
         WHERE t.user_id = $1
           AND t.developer_key_id = $2
           AND t.workflow_state <> 'deleted'
           AND (t.permanent_expires_at IS NULL OR t.permanent_expires_at > $5)
           AND t.purpose IS NOT DISTINCT FROM $3
           AND t.real_user_id IS NOT DISTINCT FROM $4
         ORDER BY t.id ASC"
    ))
    .bind(user_id)
    .bind(developer_key_id)
    .bind(purpose)
    .bind(real_user_id)
    .bind(now)
    .fetch_all(pool)
    .await
}

pub struct NewAccessToken<'a> {
    pub developer_key_id: i64,
    pub user_id: i64,
    pub real_user_id: Option<i64>,
    pub root_account_id: i64,
    pub workflow_state: &'a str,
    pub purpose: Option<&'a str>,
    pub crypted_token: &'a str,
    pub token_hint: &'a str,
    pub crypted_refresh_token: &'a str,
    pub scopes: Option<&'a str>,
    pub remember_access: Option<bool>,
    pub expires_at: Option<NaiveDateTime>,
    pub permanent_expires_at: Option<NaiveDateTime>,
    pub now: NaiveDateTime,
}

pub async fn insert_access_token(
    pool: &PgPool,
    new: &NewAccessToken<'_>,
) -> Result<AuthAccessTokenRow, sqlx::Error> {
    let id: i64 = { let mut scope = crate::shards::WriteScope::for_parent(pool, new.user_id).await?; let __raw = sqlx::query_scalar(
        "INSERT INTO access_tokens
           (developer_key_id, user_id, real_user_id, root_account_id, workflow_state,
            purpose, crypted_token, token_hint, crypted_refresh_token, scopes,
            remember_access, expires_at, permanent_expires_at, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $14)
         RETURNING id",
    )
    .bind(scope.stored(new.developer_key_id)?)
    .bind(scope.stored(new.user_id)?)
    .bind(scope.stored_opt(new.real_user_id)?)
    .bind(scope.stored(new.root_account_id)?)
    .bind(new.workflow_state)
    .bind(new.purpose)
    .bind(new.crypted_token)
    .bind(new.token_hint)
    .bind(new.crypted_refresh_token)
    .bind(new.scopes)
    .bind(new.remember_access)
    .bind(new.expires_at)
    .bind(new.permanent_expires_at)
    .bind(new.now)
    .fetch_one(&mut *scope.tx)
    .await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; __r };

    // AccessToken#queue_developer_key_token_count_increment skips keys
    // on Shard.default, which is the pool used here.
    find_access_token_by_id_for_user(pool, new.user_id, id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)
}

#[allow(clippy::too_many_arguments)]
pub async fn update_access_token(
    pool: &PgPool,
    id: i64,
    user_id: i64,
    purpose: Option<&str>,
    permanent_expires_at: Option<NaiveDateTime>,
    expires_at: Option<NaiveDateTime>,
    scopes: Option<&str>,
    workflow_state: &str,
    crypted_token: Option<&str>,
    token_hint: Option<&str>,
    crypted_refresh_token: Option<&str>,
    now: NaiveDateTime,
) -> Result<AuthAccessTokenRow, sqlx::Error> {
    { let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?; let __r = sqlx::query(
        "UPDATE access_tokens
         SET purpose = $2,
             permanent_expires_at = $3,
             expires_at = $4,
             scopes = $5,
             workflow_state = $6,
             crypted_token = COALESCE($7, crypted_token),
             token_hint = COALESCE($8, token_hint),
             crypted_refresh_token = COALESCE($9, crypted_refresh_token),
             updated_at = $10
         WHERE id = $1",
    )
    .bind(scope.stored(id)?)
    .bind(purpose)
    .bind(permanent_expires_at)
    .bind(expires_at)
    .bind(scopes)
    .bind(workflow_state)
    .bind(crypted_token)
    .bind(token_hint)
    .bind(crypted_refresh_token)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };

    find_access_token_by_id_for_user(pool, user_id, id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)
}

pub async fn soft_delete_access_token(
    pool: &PgPool,
    id: i64,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<AuthAccessTokenRow, sqlx::Error> {
    { let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?; let __r = sqlx::query(
        "UPDATE access_tokens SET workflow_state = 'deleted', updated_at = $2
         WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(scope.stored(id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };
    // Retire any active notification endpoints attached to this token
    let _ = { let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?; let __r = sqlx::query(
        "DELETE FROM notification_endpoints WHERE access_token_id = $1 AND workflow_state = 'active'",
    )
    .bind(scope.stored(id)?)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };

    find_access_token_by_id_for_user(pool, user_id, id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)
}

pub async fn soft_delete_tokens_for_dev_key(
    pool: &PgPool,
    user_id: i64,
    developer_key_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    sqlx::query(
        "UPDATE access_tokens SET workflow_state = 'deleted', updated_at = $3
         WHERE user_id = $1 AND developer_key_id = $2 AND workflow_state <> 'deleted'",
    )
    .bind(scope.stored(user_id)?)
    .bind(scope.stored(developer_key_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

// ============================================================================
// Pseudonyms
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct AuthPseudonymRow {
    pub id: i64,
    pub user_id: i64,
    pub account_id: i64,
    pub workflow_state: String,
    pub unique_id: String,
    pub unique_id_normalized: String,
    pub crypted_password: String,
    pub password_salt: String,
    pub persistence_token: String,
    pub single_access_token: String,
    pub perishable_token: String,
    pub login_count: i32,
    pub failed_login_count: i32,
    pub last_request_at: Option<NaiveDateTime>,
    pub last_login_at: Option<NaiveDateTime>,
    pub current_login_at: Option<NaiveDateTime>,
    pub last_login_ip: Option<String>,
    pub current_login_ip: Option<String>,
    pub position: Option<i32>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub password_auto_generated: Option<bool>,
    pub deleted_at: Option<NaiveDateTime>,
    pub sis_user_id: Option<String>,
    pub sis_ssha: Option<String>,
    pub communication_channel_id: Option<i64>,
    pub sis_communication_channel_id: Option<i64>,
    pub stuck_sis_fields: Option<String>,
    pub integration_id: Option<String>,
    pub authentication_provider_id: Option<i64>,
    pub declared_user_type: Option<String>,
    pub authentication_provider_type: Option<String>,
}

pub(crate) const PSEUDONYM_SELECT: &str =
    "SELECT p.id, p.user_id, p.account_id, p.workflow_state, p.unique_id, p.unique_id_normalized,
            p.crypted_password, p.password_salt, p.persistence_token, p.single_access_token,
            p.perishable_token, p.login_count, p.failed_login_count, p.last_request_at,
            p.last_login_at, p.current_login_at, p.last_login_ip, p.current_login_ip,
            p.position, p.created_at, p.updated_at, p.password_auto_generated, p.deleted_at,
            p.sis_user_id, p.sis_ssha, p.communication_channel_id, p.sis_communication_channel_id,
            p.stuck_sis_fields, p.integration_id, p.authentication_provider_id,
            p.declared_user_type, ap.auth_type AS authentication_provider_type
     FROM pseudonyms p
     LEFT JOIN authentication_providers ap ON ap.id = p.authentication_provider_id";

pub async fn find_pseudonym_active(
    pool: &PgPool,
    id: i64,
) -> Result<Option<AuthPseudonymRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "{PSEUDONYM_SELECT} WHERE p.id = $1 AND p.workflow_state <> 'deleted'"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_pseudonym_by_id(
    pool: &PgPool,
    id: i64,
) -> Result<Option<AuthPseudonymRow>, sqlx::Error> {
    sqlx::query_as(&format!("{PSEUDONYM_SELECT} WHERE p.id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn list_pseudonyms_for_account(
    pool: &PgPool,
    account_id: i64,
    user_id: i64,
) -> Result<Vec<AuthPseudonymRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "{PSEUDONYM_SELECT}
         WHERE p.account_id = $1 AND p.user_id = $2 AND p.workflow_state <> 'deleted'
         ORDER BY p.id ASC"
    ))
    .bind(account_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `user.pseudonyms.shard(user).active`: only the default (login) shard,
/// the one `associated_shards` returns in OSS, even for a remote user.
pub async fn list_default_shard_pseudonyms_for_user(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<AuthPseudonymRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "{PSEUDONYM_SELECT}
         WHERE p.user_id = $1 AND p.workflow_state <> 'deleted' AND p.id BETWEEN 0 AND $2 - 1
         ORDER BY p.id ASC"
    ))
    .bind(user_id)
    .bind(canvas_core::id::IDS_PER_SHARD)
    .fetch_all(pool)
    .await
}

pub async fn list_pseudonyms_for_user(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<AuthPseudonymRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "{PSEUDONYM_SELECT}
         WHERE p.user_id = $1 AND p.workflow_state <> 'deleted'
         ORDER BY p.id ASC"
    ))
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `Pseudonym.custom_find_by_unique_id` scoped to `account_id`:
/// active_only, matching `unique_id_normalized`, where `authentication_provider_id IS NULL`
/// or the active provider has `auth_type IN ('canvas', 'ldap')`, ordered `authentication_provider_id NULLS LAST`.
pub async fn find_pseudonym_for_canvas_login(
    pool: &PgPool,
    account_id: i64,
    unique_id_normalized: &str,
) -> Result<Option<AuthPseudonymRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "{PSEUDONYM_SELECT}
         WHERE p.account_id = $1
           AND p.workflow_state = 'active'
           AND p.unique_id_normalized = $2
           AND (p.authentication_provider_id IS NULL
                OR (ap.workflow_state <> 'deleted' AND ap.auth_type IN ('canvas', 'ldap')))
         ORDER BY p.authentication_provider_id NULLS LAST
         LIMIT 1"
    ))
    .bind(account_id)
    .bind(unique_id_normalized)
    .fetch_optional(pool)
    .await
}

/// `Pseudonym.find_all_by_arbitrary_credentials` lookup across `account_ids`.
pub async fn find_pseudonyms_in_accounts_by_unique_id(
    pool: &PgPool,
    account_ids: &[i64],
    unique_id_normalized: &str,
) -> Result<Vec<AuthPseudonymRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "{PSEUDONYM_SELECT}
         WHERE p.account_id = ANY($1)
           AND p.workflow_state = 'active'
           AND p.unique_id_normalized = $2
         ORDER BY p.id ASC"
    ))
    .bind(account_ids)
    .bind(unique_id_normalized)
    .fetch_all(pool)
    .await
}

/// `user.all_active_pseudonyms.length`: `pseudonyms.shard(user)` reads
/// `associated_shards`, which is only the default (login) shard in OSS.
pub async fn count_active_pseudonyms_for_user(
    pool: &PgPool,
    user_id: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM pseudonyms
         WHERE user_id = $1 AND workflow_state <> 'deleted' AND id BETWEEN 0 AND $2 - 1",
    )
    .bind(user_id)
    .bind(canvas_core::id::IDS_PER_SHARD)
    .fetch_one(pool)
    .await
}

pub async fn exists_pseudonym_unique_id(
    pool: &PgPool,
    account_id: i64,
    unique_id_normalized: &str,
    auth_provider_id: Option<i64>,
    legacy_provider_filter: bool,
    exclude_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    if auth_provider_id.is_none() || legacy_provider_filter {
        // Legacy providers (nil, canvas, cas, ldap, saml) collide with nil or matching provider
        sqlx::query_scalar(
            "SELECT EXISTS(
               SELECT 1 FROM pseudonyms p
               LEFT JOIN authentication_providers ap ON ap.id = p.authentication_provider_id
               WHERE p.account_id = $1
                 AND p.unique_id_normalized = $2
                 AND p.workflow_state <> 'deleted'
                 AND ($3::bigint IS NULL OR p.id <> $3)
                 AND (
                   ($4::bigint IS NULL AND (p.authentication_provider_id IS NULL OR ap.auth_type IN ('canvas', 'cas', 'ldap', 'saml')))
                   OR ($4::bigint IS NOT NULL AND (p.authentication_provider_id IS NULL OR p.authentication_provider_id = $4))
                 )
             )",
        )
        .bind(account_id)
        .bind(unique_id_normalized)
        .bind(exclude_id)
        .bind(auth_provider_id)
        .fetch_one(pool)
        .await
    } else {
        sqlx::query_scalar(
            "SELECT EXISTS(
               SELECT 1 FROM pseudonyms p
               WHERE p.account_id = $1
                 AND p.unique_id_normalized = $2
                 AND p.workflow_state <> 'deleted'
                 AND ($3::bigint IS NULL OR p.id <> $3)
                 AND p.authentication_provider_id = $4
             )",
        )
        .bind(account_id)
        .bind(unique_id_normalized)
        .bind(exclude_id)
        .bind(auth_provider_id)
        .fetch_one(pool)
        .await
    }
}

pub async fn exists_pseudonym_sis_user_id(
    pool: &PgPool,
    account_id: i64,
    sis_user_id: &str,
    exclude_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM pseudonyms
           WHERE account_id = $1 AND sis_user_id = $2
             AND ($3::bigint IS NULL OR id <> $3)
         )",
    )
    .bind(account_id)
    .bind(sis_user_id)
    .bind(exclude_id)
    .fetch_one(pool)
    .await
}

pub async fn exists_pseudonym_integration_id(
    pool: &PgPool,
    account_id: i64,
    integration_id: &str,
    exclude_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM pseudonyms
           WHERE account_id = $1 AND integration_id = $2
             AND ($3::bigint IS NULL OR id <> $3)
         )",
    )
    .bind(account_id)
    .bind(integration_id)
    .bind(exclude_id)
    .fetch_one(pool)
    .await
}

pub struct NewPseudonym<'a> {
    pub user_id: i64,
    pub account_id: i64,
    pub workflow_state: &'a str,
    pub unique_id: &'a str,
    pub unique_id_normalized: &'a str,
    pub crypted_password: &'a str,
    pub password_salt: &'a str,
    pub persistence_token: &'a str,
    pub single_access_token: &'a str,
    pub perishable_token: &'a str,
    pub password_auto_generated: Option<bool>,
    pub sis_user_id: Option<&'a str>,
    pub integration_id: Option<&'a str>,
    pub authentication_provider_id: Option<i64>,
    pub declared_user_type: Option<&'a str>,
    pub now: NaiveDateTime,
}

/// A new login: `are_sis_sticky :unique_id, :workflow_state` sticks both,
/// as a save outside a SIS import sets them.
pub async fn insert_pseudonym(
    pool: &PgPool,
    new: &NewPseudonym<'_>,
) -> Result<AuthPseudonymRow, sqlx::Error> {
    let id = insert_pseudonym_on(&mut *pool.acquire().await?, new).await?;
    find_pseudonym_by_id(pool, id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)
}

/// `@account.pseudonyms.build(user:).save`: saved on the account's shard,
/// with `update_account_associations_if_account_changed` (`associate`) in the
/// same transaction there. The bool is whether an association was created.
pub async fn insert_pseudonym_for_account(
    pool: &PgPool,
    new: &NewPseudonym<'_>,
    associate: bool,
) -> Result<(AuthPseudonymRow, bool), sqlx::Error> {
    let mut tx = crate::shards::begin_translated(pool, new.account_id).await?;
    let id = insert_pseudonym_on(&mut tx, new).await?;
    let created = if associate {
        let depth: Option<i32> = sqlx::query_scalar(
            "SELECT depth FROM user_account_associations WHERE user_id = $1 AND account_id = $2",
        )
        .bind(new.user_id)
        .bind(new.account_id)
        .fetch_optional(&mut *tx)
        .await?;
        match depth {
            None => {
                sqlx::query(
                    "INSERT INTO user_account_associations (user_id, account_id, root_account_id, depth, created_at, updated_at)
                     VALUES ($1, $2, $2, 0, $3, $3)",
                )
                .bind(new.user_id)
                .bind(new.account_id)
                .bind(new.now)
                .execute(&mut *tx)
                .await?;
            }
            Some(d) if d > 0 => {
                sqlx::query("UPDATE user_account_associations SET depth = 0 WHERE user_id = $1 AND account_id = $2")
                    .bind(new.user_id)
                    .bind(new.account_id)
                    .execute(&mut *tx)
                    .await?;
            }
            Some(_) => {}
        }
        depth.is_none()
    } else {
        false
    };
    tx.commit().await?;
    let row = find_pseudonym_by_id(pool, id).await?.ok_or(sqlx::Error::RowNotFound)?;
    Ok((row, created))
}

/// The same insert in a model callback's enclosing transaction.
pub async fn insert_pseudonym_on(
    conn: &mut sqlx::PgConnection,
    new: &NewPseudonym<'_>,
) -> Result<i64, sqlx::Error> {
    let next_pos: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(position), 0) + 1 FROM pseudonyms WHERE user_id = $1",
    )
    .bind(new.user_id)
    .fetch_one(&mut *conn)
    .await?;

    let id: i64 = sqlx::query_scalar(
        "INSERT INTO pseudonyms
           (user_id, account_id, workflow_state, unique_id, unique_id_normalized,
            crypted_password, password_salt, persistence_token, single_access_token,
            perishable_token, login_count, failed_login_count, reset_password_token,
            position, password_auto_generated, sis_user_id, integration_id,
            authentication_provider_id, declared_user_type, created_at, updated_at, stuck_sis_fields)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, 0, 0, '', $11, $12, $13, $14, $15, $16, $17, $17,
                 'unique_id,workflow_state')
         RETURNING id",
    )
    .bind(new.user_id)
    .bind(new.account_id)
    .bind(new.workflow_state)
    .bind(new.unique_id)
    .bind(new.unique_id_normalized)
    .bind(new.crypted_password)
    .bind(new.password_salt)
    .bind(new.persistence_token)
    .bind(new.single_access_token)
    .bind(new.perishable_token)
    .bind(next_pos)
    .bind(new.password_auto_generated)
    .bind(new.sis_user_id)
    .bind(new.integration_id)
    .bind(new.authentication_provider_id)
    .bind(new.declared_user_type)
    .bind(new.now)
    .fetch_one(&mut *conn)
    .await?;

    Ok(id)
}

#[allow(clippy::too_many_arguments)]
pub async fn update_pseudonym(
    pool: &PgPool,
    id: i64,
    unique_id: &str,
    unique_id_normalized: &str,
    workflow_state: &str,
    sis_user_id: Option<&str>,
    integration_id: Option<&str>,
    authentication_provider_id: Option<i64>,
    declared_user_type: Option<&str>,
    new_password: Option<(&str, &str, &str, bool)>, // (crypted, salt, persistence_token, auto_gen)
    now: NaiveDateTime,
) -> Result<AuthPseudonymRow, sqlx::Error> {
    if let Some((crypted, salt, persistence, auto_gen)) = new_password {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?; let __r = sqlx::query(
            "UPDATE pseudonyms
             SET unique_id = $2,
                 unique_id_normalized = $3,
                 workflow_state = $4,
                 sis_user_id = $5,
                 integration_id = $6,
                 authentication_provider_id = $7,
                 declared_user_type = $8,
                 crypted_password = $9,
                 password_salt = $10,
                 persistence_token = $11,
                 password_auto_generated = $12,
                 updated_at = $13
             WHERE id = $1",
        )
        .bind(scope.stored(id)?)
        .bind(unique_id)
        .bind(unique_id_normalized)
        .bind(workflow_state)
        .bind(sis_user_id)
        .bind(integration_id)
        .bind(scope.stored_opt(authentication_provider_id)?)
        .bind(declared_user_type)
        .bind(crypted)
        .bind(salt)
        .bind(persistence)
        .bind(auto_gen)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
    } else {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?; let __r = sqlx::query(
            "UPDATE pseudonyms
             SET unique_id = $2,
                 unique_id_normalized = $3,
                 workflow_state = $4,
                 sis_user_id = $5,
                 integration_id = $6,
                 authentication_provider_id = $7,
                 declared_user_type = $8,
                 updated_at = $9
             WHERE id = $1",
        )
        .bind(scope.stored(id)?)
        .bind(unique_id)
        .bind(unique_id_normalized)
        .bind(workflow_state)
        .bind(sis_user_id)
        .bind(integration_id)
        .bind(scope.stored_opt(authentication_provider_id)?)
        .bind(declared_user_type)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
    }

    find_pseudonym_by_id(pool, id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)
}

pub async fn soft_delete_pseudonym(
    pool: &PgPool,
    id: i64,
    now: NaiveDateTime,
) -> Result<AuthPseudonymRow, sqlx::Error> {
    // `before_destroy :retire_channels`
    let _ = { let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?; let __r = sqlx::query(
        "UPDATE communication_channels SET workflow_state = 'retired', updated_at = $2
         WHERE pseudonym_id = $1 AND workflow_state <> 'retired'",
    )
    .bind(scope.stored(id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };

    { let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?; let __r = sqlx::query(
        "UPDATE pseudonyms SET workflow_state = 'deleted', deleted_at = $2, updated_at = $2
         WHERE id = $1",
    )
    .bind(scope.stored(id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };

    find_pseudonym_by_id(pool, id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)
}

pub async fn record_pseudonym_successful_login(
    pool: &PgPool,
    p: &AuthPseudonymRow,
    remote_ip: Option<&str>,
    new_persistence_token: Option<&str>,
    rehashed_password: Option<(&str, &str)>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, p.id).await?;
    let last_login_at = p.current_login_at;
    let last_login_ip = p.current_login_ip.as_deref();
    sqlx::query(
        "UPDATE pseudonyms
         SET login_count = login_count + 1,
             failed_login_count = 0,
             last_request_at = $2,
             last_login_at = $3,
             current_login_at = $2,
             last_login_ip = $4,
             current_login_ip = $5,
             persistence_token = COALESCE($6, persistence_token),
             crypted_password = COALESCE($7, crypted_password),
             password_salt = COALESCE($8, password_salt),
             updated_at = $2
         WHERE id = $1",
    )
    .bind(scope.stored(p.id)?)
    .bind(now)
    .bind(last_login_at)
    .bind(last_login_ip)
    .bind(remote_ip)
    .bind(new_persistence_token)
    .bind(rehashed_password.map(|(c, _)| c))
    .bind(rehashed_password.map(|(_, s)| s))
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn increment_pseudonym_failed_login(
    pool: &PgPool,
    id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query(
        "UPDATE pseudonyms
         SET failed_login_count = failed_login_count + 1, updated_at = $2
         WHERE id = $1",
    )
    .bind(scope.stored(id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn suspend_pseudonym(
    pool: &PgPool,
    id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query(
        "UPDATE pseudonyms SET workflow_state = 'suspended', updated_at = $2 WHERE id = $1",
    )
    .bind(scope.stored(id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Insert into `auditor_authentication_records_<year>_<month>` if partition exists.
pub async fn insert_authentication_audit(
    pool: &PgPool,
    uuid: &str,
    account_id: i64,
    event_type: &str,
    pseudonym_id: i64,
    request_id: &str,
    user_id: i64,
    created_at: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let table = crate::auditors::partition("auditor_authentication_records", created_at);
    let mut scope = crate::shards::WriteScope::for_parent(pool, account_id).await?;
    let target = if crate::auditors::partition_exists(&mut scope.tx, &table).await? {
        table
    } else {
        "auditor_authentication_records".to_string()
    };
    sqlx::query(&format!(
        "INSERT INTO {target}
           (uuid, account_id, event_type, pseudonym_id, request_id, user_id, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7)"
    ))
    .bind(uuid)
    .bind(scope.stored(account_id)?)
    .bind(event_type)
    .bind(scope.stored(pseudonym_id)?)
    .bind(request_id)
    .bind(scope.stored(user_id)?)
    .bind(created_at)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Insert into `auditor_pseudonym_records_<year>_<month>` if partition exists.
#[allow(clippy::too_many_arguments)]
pub async fn insert_pseudonym_audit(
    pool: &PgPool,
    pseudonym_id: i64,
    root_account_id: i64,
    performing_user_id: i64,
    action: &str,
    hostname: &str,
    pid: &str,
    uuid: &str,
    request_id: Option<&str>,
    created_at: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    // `Auditors::Pseudonym` writes on the pseudonym's shard
    let mut tx = crate::shards::begin_translated(pool, pseudonym_id).await?;
    insert_pseudonym_audit_on(
        &mut tx, pseudonym_id, root_account_id, performing_user_id, action,
        hostname, pid, uuid, request_id, created_at,
    ).await?;
    tx.commit().await
}

/// Keep a console state transition and its audit in the same transaction.
pub async fn insert_pseudonym_audit_on(
    conn: &mut sqlx::PgConnection,
    pseudonym_id: i64,
    root_account_id: i64,
    performing_user_id: i64,
    action: &str,
    hostname: &str,
    pid: &str,
    uuid: &str,
    request_id: Option<&str>,
    created_at: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let table = crate::auditors::partition("auditor_pseudonym_records", created_at);
    let target = if sqlx::query_scalar::<_, bool>("SELECT to_regclass($1) IS NOT NULL").bind(&table).fetch_one(&mut *conn).await? {
        table
    } else {
        "auditor_pseudonym_records".to_string()
    };
    sqlx::query(&format!(
        "INSERT INTO {target}
           (pseudonym_id, root_account_id, performing_user_id, action, hostname, pid, uuid,
            event_type, request_id, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, 'pseudonym', $8, $9)"
    ))
    .bind(pseudonym_id)
    .bind(root_account_id)
    .bind(performing_user_id)
    .bind(action)
    .bind(hostname)
    .bind(pid)
    .bind(uuid)
    .bind(request_id)
    .bind(created_at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

// ============================================================================
// Communication Channels
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct AuthCommChannelRow {
    pub id: i64,
    pub path: String,
    pub path_type: String,
    pub position: Option<i32>,
    pub user_id: i64,
    pub pseudonym_id: Option<i64>,
    pub bounce_count: Option<i32>,
    pub workflow_state: String,
    pub confirmation_code: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub build_pseudonym_on_confirm: Option<bool>,
    pub last_bounce_at: Option<NaiveDateTime>,
    pub last_bounce_details: Option<String>,
    pub last_suppression_bounce_at: Option<NaiveDateTime>,
    pub last_transient_bounce_at: Option<NaiveDateTime>,
    pub last_transient_bounce_details: Option<String>,
    pub confirmation_code_expires_at: Option<NaiveDateTime>,
    pub confirmation_sent_count: i32,
    pub root_account_ids: Option<Vec<i64>>,
    pub confirmation_redirect: Option<String>,
}

const CC_COLS: &str =
    "id, path, path_type, position, user_id, pseudonym_id, bounce_count, workflow_state,
     confirmation_code, created_at, updated_at, build_pseudonym_on_confirm, last_bounce_at,
     last_bounce_details, last_suppression_bounce_at, last_transient_bounce_at,
     last_transient_bounce_details, confirmation_code_expires_at, confirmation_sent_count,
     root_account_ids, confirmation_redirect";

pub async fn list_unretired_comm_channels(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<AuthCommChannelRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {CC_COLS} FROM communication_channels
         WHERE user_id = $1 AND workflow_state <> 'retired'
         ORDER BY position ASC NULLS LAST, id ASC"
    ))
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn find_comm_channel_by_id_for_user(
    pool: &PgPool,
    user_id: i64,
    id: i64,
    unretired_only: bool,
) -> Result<Option<AuthCommChannelRow>, sqlx::Error> {
    let filter = if unretired_only {
        "AND workflow_state <> 'retired'"
    } else {
        ""
    };
    sqlx::query_as(&format!(
        "SELECT {CC_COLS} FROM communication_channels
         WHERE user_id = $1 AND id = $2 {filter} LIMIT 1"
    ))
    .bind(user_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_comm_channel_by_path_type(
    pool: &PgPool,
    user_id: i64,
    path: &str,
    path_type: &str,
    unretired_only: bool,
) -> Result<Option<AuthCommChannelRow>, sqlx::Error> {
    let filter = if unretired_only {
        "AND workflow_state <> 'retired'"
    } else {
        ""
    };
    let type_clause = if path_type == "email" {
        "path_type IN ('email', 'personal_email')"
    } else {
        "path_type = $3"
    };
    sqlx::query_as(&format!(
        "SELECT {CC_COLS} FROM communication_channels
         WHERE user_id = $1 AND lower(path) = lower($2) AND {type_clause} {filter}
         ORDER BY id ASC LIMIT 1"
    ))
    .bind(user_id)
    .bind(path)
    .bind(path_type)
    .fetch_optional(pool)
    .await
}

pub async fn count_comm_channels_for_user(
    pool: &PgPool,
    user_id: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM communication_channels WHERE user_id = $1",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn count_unretired_comm_channels_for_user(
    pool: &PgPool,
    user_id: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM communication_channels
         WHERE user_id = $1 AND workflow_state <> 'retired'",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn comm_channel_is_imported(pool: &PgPool, cc_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM pseudonyms WHERE sis_communication_channel_id = $1)",
    )
    .bind(cc_id)
    .fetch_one(pool)
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_comm_channel(
    pool: &PgPool,
    user_id: i64,
    path: &str,
    path_type: &str,
    workflow_state: &str,
    confirmation_code: &str,
    build_pseudonym_on_confirm: bool,
    root_account_ids: &[i64],
    now: NaiveDateTime,
) -> Result<AuthCommChannelRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let next_pos: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(position), 0) + 1 FROM communication_channels WHERE user_id = $1",
    )
    .bind(scope.stored(user_id)?)
    .fetch_one(&mut *scope.tx)
    .await?;

    let cc: AuthCommChannelRow = sqlx::query_as(&format!(
        "INSERT INTO communication_channels
           (user_id, path, path_type, position, bounce_count, workflow_state,
            confirmation_code, build_pseudonym_on_confirm, confirmation_sent_count,
            root_account_ids, created_at, updated_at)
         VALUES ($1, $2, $3, $4, 0, $5, $6, $7, 0, $8, $9, $9)
         RETURNING {CC_COLS}"
    ))
    .bind(scope.stored(user_id)?)
    .bind(path)
    .bind(path_type)
    .bind(next_pos)
    .bind(workflow_state)
    .bind(confirmation_code)
    .bind(build_pseudonym_on_confirm)
    .bind(scope.stored_slice(root_account_ids)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?;
    if workflow_state == "active" {
        crate::registration_rows::build_policies_for_channel(&mut scope.tx, cc.id, now).await?;
    }
    let mut __res = cc;
    __res.id = scope.returned(__res.id)?;
    __res.user_id = scope.returned(__res.user_id)?;
    __res.pseudonym_id = scope.returned_opt(__res.pseudonym_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

#[allow(clippy::too_many_arguments)]
pub async fn update_comm_channel_reactivate(
    pool: &PgPool,
    id: i64,
    path: &str,
    workflow_state: &str,
    confirmation_code: Option<&str>,
    build_pseudonym_on_confirm: bool,
    root_account_ids: &[i64],
    now: NaiveDateTime,
) -> Result<AuthCommChannelRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let cc: AuthCommChannelRow = sqlx::query_as(&format!(
        "UPDATE communication_channels
         SET path = $2,
             workflow_state = $3,
             confirmation_code = COALESCE($4, confirmation_code),
             build_pseudonym_on_confirm = $5,
             root_account_ids = $6,
             updated_at = $7
         WHERE id = $1
         RETURNING {CC_COLS}"
    ))
    .bind(scope.stored(id)?)
    .bind(path)
    .bind(workflow_state)
    .bind(confirmation_code)
    .bind(build_pseudonym_on_confirm)
    .bind(scope.stored_slice(root_account_ids)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?;
    if workflow_state == "active" {
        crate::registration_rows::build_policies_for_channel(&mut scope.tx, cc.id, now).await?;
    }
    let mut __res = cc;
    __res.id = scope.returned(__res.id)?;
    __res.user_id = scope.returned(__res.user_id)?;
    __res.pseudonym_id = scope.returned_opt(__res.pseudonym_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn retire_comm_channel(
    pool: &PgPool,
    id: i64,
    now: NaiveDateTime,
) -> Result<AuthCommChannelRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: AuthCommChannelRow = {
    sqlx::query_as(&format!(
        "UPDATE communication_channels
         SET workflow_state = 'retired', updated_at = $2
         WHERE id = $1
         RETURNING {CC_COLS}"
    ))
    .bind(scope.stored(id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.user_id = scope.returned(__res.user_id)?;
    __res.pseudonym_id = scope.returned_opt(__res.pseudonym_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn increment_cc_confirmation_sent_count(
    pool: &PgPool,
    id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query(
        "UPDATE communication_channels
         SET confirmation_sent_count = confirmation_sent_count + 1, updated_at = $2
         WHERE id = $1",
    )
    .bind(scope.stored(id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn update_cc_forgot_password_code(
    pool: &PgPool,
    id: i64,
    confirmation_code: &str,
    expires_at: NaiveDateTime,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query(
        "UPDATE communication_channels
         SET confirmation_code = $2,
             confirmation_code_expires_at = $3,
             updated_at = $4
         WHERE id = $1",
    )
    .bind(scope.stored(id)?)
    .bind(confirmation_code)
    .bind(expires_at)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn find_active_email_channels_by_path(
    pool: &PgPool,
    email: &str,
) -> Result<Vec<AuthCommChannelRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {CC_COLS} FROM communication_channels
         WHERE path_type IN ('email', 'personal_email')
           AND lower(path) = lower($1)
           AND workflow_state = 'active'
         ORDER BY id ASC"
    ))
    .bind(email)
    .fetch_all(pool)
    .await
}

pub async fn find_default_comm_channel_for_user(
    pool: &PgPool,
    user_id: i64,
) -> Result<Option<AuthCommChannelRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {CC_COLS} FROM communication_channels
         WHERE user_id = $1 AND workflow_state <> 'retired'
         ORDER BY position ASC NULLS LAST, id ASC LIMIT 1"
    ))
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

// ============================================================================
// Authentication Providers
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct AuthProviderRow {
    pub id: i64,
    pub account_id: i64,
    pub auth_type: Option<String>,
    pub workflow_state: String,
    pub position: Option<i32>,
    pub auth_port: Option<i32>,
    pub auth_host: Option<String>,
    pub auth_base: Option<String>,
    pub auth_username: Option<String>,
    pub auth_crypted_password: Option<String>,
    pub auth_password_salt: Option<String>,
    pub auth_over_tls: Option<String>,
    pub log_in_url: Option<String>,
    pub log_out_url: Option<String>,
    pub identifier_format: Option<String>,
    pub certificate_fingerprint: Option<String>,
    pub entity_id: Option<String>,
    pub auth_filter: Option<String>,
    pub requested_authn_context: Option<String>,
    pub login_attribute: Option<String>,
    pub idp_entity_id: Option<String>,
    pub parent_registration: bool,
    pub jit_provisioning: bool,
    pub metadata_uri: Option<String>,
    pub settings: String,
    pub internal_ca: Option<String>,
    pub verify_tls_cert_opt_in: bool,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

const AP_COLS: &str =
    "id, account_id, auth_type, workflow_state, position, auth_port, auth_host, auth_base,
     auth_username, auth_crypted_password, auth_password_salt, auth_over_tls, log_in_url,
     log_out_url, identifier_format, certificate_fingerprint, entity_id, auth_filter,
     requested_authn_context, login_attribute, idp_entity_id, parent_registration,
     jit_provisioning, metadata_uri, settings::text AS settings, internal_ca, verify_tls_cert_opt_in,
     created_at, updated_at";

/// Account#parent_registration? checks the ordered association without
/// applying the active provider scope.
pub async fn parent_registration(pool: &PgPool, account_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM authentication_providers
                        WHERE account_id = $1 AND parent_registration)",
    )
    .bind(account_id)
    .fetch_one(pool)
    .await
}

pub async fn list_active_auth_providers(
    pool: &PgPool,
    account_id: i64,
) -> Result<Vec<AuthProviderRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {AP_COLS} FROM authentication_providers
         WHERE account_id = $1 AND workflow_state <> 'deleted'
         ORDER BY position ASC NULLS LAST, id ASC"
    ))
    .bind(account_id)
    .fetch_all(pool)
    .await
}

pub async fn find_active_auth_provider_by_id(
    pool: &PgPool,
    account_id: i64,
    id: i64,
) -> Result<Option<AuthProviderRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {AP_COLS} FROM authentication_providers
         WHERE account_id = $1 AND id = $2 AND workflow_state <> 'deleted' LIMIT 1"
    ))
    .bind(account_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_active_auth_provider_by_type(
    pool: &PgPool,
    account_id: i64,
    auth_type: &str,
) -> Result<Option<AuthProviderRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {AP_COLS} FROM authentication_providers
         WHERE account_id = $1 AND auth_type = $2 AND workflow_state <> 'deleted'
         ORDER BY position ASC NULLS LAST, id ASC LIMIT 1"
    ))
    .bind(account_id)
    .bind(auth_type)
    .fetch_optional(pool)
    .await
}

/// `account.authentication_providers.active.where(auth_type:, idp_entity_id:).take!`
/// (the association's `ordered` scope: by position).
pub async fn find_active_auth_provider_by_type_and_issuer(
    pool: &PgPool,
    account_id: i64,
    auth_type: &str,
    issuer: &str,
) -> Result<Option<AuthProviderRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {AP_COLS} FROM authentication_providers
         WHERE account_id = $1 AND auth_type = $2 AND idp_entity_id = $3 AND workflow_state <> 'deleted'
         ORDER BY position ASC NULLS LAST, id ASC LIMIT 1"
    ))
    .bind(account_id)
    .bind(auth_type)
    .bind(issuer)
    .fetch_optional(pool)
    .await
}

pub async fn find_auth_provider_by_id_any(
    pool: &PgPool,
    id: i64,
) -> Result<Option<AuthProviderRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {AP_COLS} FROM authentication_providers WHERE id = $1 LIMIT 1"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn account_has_canvas_auth(pool: &PgPool, account_id: i64) -> Result<bool, sqlx::Error> {
    let active = list_active_auth_providers(pool, account_id).await?;
    // In Canvas, an account with no active auth providers defaults to Canvas auth,
    // or has an active 'canvas' provider.
    Ok(active.is_empty() || active.iter().any(|p| p.auth_type.as_deref() == Some("canvas")))
}

pub async fn account_has_non_canvas_auth(
    pool: &PgPool,
    account_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM authentication_providers
           WHERE account_id = $1 AND workflow_state <> 'deleted' AND auth_type <> 'canvas'
         )",
    )
    .bind(account_id)
    .fetch_one(pool)
    .await
}

pub async fn deselect_parent_registration(
    pool: &PgPool,
    account_id: i64,
    exclude_id: Option<i64>,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, account_id).await?;
    sqlx::query(
        "UPDATE authentication_providers SET parent_registration = FALSE
         WHERE account_id = $1 AND ($2::bigint IS NULL OR id <> $2)",
    )
    .bind(scope.stored(account_id)?)
    .bind(scope.stored_opt(exclude_id)?)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn soft_delete_auth_provider(
    pool: &PgPool,
    account_id: i64,
    id: i64,
    now: NaiveDateTime,
) -> Result<AuthProviderRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    // `remove_from_list_for_destroy`: the rows below move up; the deleted
    // row keeps its position
    let old_pos: Option<i32> = sqlx::query_scalar(
        "SELECT position FROM authentication_providers WHERE id = $1",
    )
    .bind(scope.stored(id)?)
    .fetch_optional(&mut *scope.tx)
    .await?
    .flatten();

    let row: AuthProviderRow = sqlx::query_as(&format!(
        "UPDATE authentication_providers
         SET workflow_state = 'deleted', updated_at = $2
         WHERE id = $1
         RETURNING {AP_COLS}"
    ))
    .bind(scope.stored(id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?;

    if let Some(pos) = old_pos {
        let _ = sqlx::query(
            "UPDATE authentication_providers
             SET position = position - 1
             WHERE account_id = $1 AND workflow_state <> 'deleted' AND position > $2",
        )
        .bind(scope.stored(account_id)?)
        .bind(pos)
        .execute(&mut *scope.tx)
        .await;
    }

    let mut __res = row;
    __res.id = scope.returned(__res.id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn move_auth_provider_to_position(
    pool: &PgPool,
    account_id: i64,
    id: i64,
    target_pos: i32,
    now: NaiveDateTime,
) -> Result<AuthProviderRow, sqlx::Error> {
    let mut active = list_active_auth_providers(pool, account_id).await?;
    let Some(cur_idx) = active.iter().position(|p| p.id == id) else {
        return find_auth_provider_by_id_any(pool, id)
            .await?
            .ok_or(sqlx::Error::RowNotFound);
    };
    let item = active.remove(cur_idx);
    let insert_idx = if target_pos <= 1 {
        0
    } else {
        ((target_pos - 1) as usize).min(active.len())
    };
    active.insert(insert_idx, item);
    for (i, p) in active.iter().enumerate() {
        let new_pos = (i + 1) as i32;
        if p.position != Some(new_pos) {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?; let __r = sqlx::query(
                "UPDATE authentication_providers SET position = $2, updated_at = $3 WHERE id = $1",
            )
            .bind(p.id)
            .bind(new_pos)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
        }
    }
    find_auth_provider_by_id_any(pool, id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)
}

/// Saves run `validate_federated_attributes`, whose reader stores
/// `federated_attributes: {}` when unset; both writers below do the same.
pub async fn insert_auth_provider(
    pool: &PgPool,
    p: &AuthProviderRow,
    now: NaiveDateTime,
) -> Result<AuthProviderRow, sqlx::Error> {
    // a new provider is saved on its account's shard
    let mut tx = crate::shards::begin_translated(pool, p.account_id).await?;
    let res: AuthProviderRow = {
    let next_pos: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(position), 0) + 1 FROM authentication_providers
         WHERE account_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(p.account_id)
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query_as(&format!(
        "INSERT INTO authentication_providers
           (account_id, auth_type, workflow_state, position, auth_port, auth_host, auth_base,
            auth_username, auth_crypted_password, auth_password_salt, auth_over_tls, log_in_url,
            log_out_url, identifier_format, certificate_fingerprint, entity_id, auth_filter,
            requested_authn_context, login_attribute, idp_entity_id, parent_registration,
            jit_provisioning, metadata_uri, settings, internal_ca, verify_tls_cert_opt_in,
            created_at, updated_at)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,$23,'{{\"federated_attributes\": {{}}}}'::jsonb || $24::jsonb,$25,$26,$27,$27)
         RETURNING {AP_COLS}"
    ))
    .bind(p.account_id)
    .bind(&p.auth_type)
    .bind(&p.workflow_state)
    .bind(next_pos)
    .bind(p.auth_port)
    .bind(&p.auth_host)
    .bind(&p.auth_base)
    .bind(&p.auth_username)
    .bind(&p.auth_crypted_password)
    .bind(&p.auth_password_salt)
    .bind(&p.auth_over_tls)
    .bind(&p.log_in_url)
    .bind(&p.log_out_url)
    .bind(&p.identifier_format)
    .bind(&p.certificate_fingerprint)
    .bind(&p.entity_id)
    .bind(&p.auth_filter)
    .bind(&p.requested_authn_context)
    .bind(&p.login_attribute)
    .bind(&p.idp_entity_id)
    .bind(p.parent_registration)
    .bind(p.jit_provisioning)
    .bind(&p.metadata_uri)
    .bind(&p.settings)
    .bind(&p.internal_ca)
    .bind(p.verify_tls_cert_opt_in)
    .bind(now)
    .fetch_one(&mut *tx)
    .await

    }?;
    tx.commit().await?;
    Ok(res)
}

pub async fn update_auth_provider(
    pool: &PgPool,
    p: &AuthProviderRow,
    now: NaiveDateTime,
) -> Result<AuthProviderRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, p.id).await?;
    let mut __res: AuthProviderRow = {
    sqlx::query_as(&format!(
        "UPDATE authentication_providers
         SET auth_port = $2, auth_host = $3, auth_base = $4, auth_username = $5,
             auth_crypted_password = $6, auth_password_salt = $7, auth_over_tls = $8,
             log_in_url = $9, log_out_url = $10, identifier_format = $11,
             certificate_fingerprint = $12, entity_id = $13, auth_filter = $14,
             requested_authn_context = $15, login_attribute = $16, idp_entity_id = $17,
             parent_registration = $18, jit_provisioning = $19, metadata_uri = $20,
             settings = '{{\"federated_attributes\": {{}}}}'::jsonb || $21::jsonb, internal_ca = $22, verify_tls_cert_opt_in = $23,
             updated_at = $24
         WHERE id = $1
         RETURNING {AP_COLS}"
    ))
    .bind(scope.stored(p.id)?)
    .bind(p.auth_port)
    .bind(&p.auth_host)
    .bind(&p.auth_base)
    .bind(&p.auth_username)
    .bind(&p.auth_crypted_password)
    .bind(&p.auth_password_salt)
    .bind(&p.auth_over_tls)
    .bind(&p.log_in_url)
    .bind(&p.log_out_url)
    .bind(&p.identifier_format)
    .bind(&p.certificate_fingerprint)
    .bind(&p.entity_id)
    .bind(&p.auth_filter)
    .bind(&p.requested_authn_context)
    .bind(&p.login_attribute)
    .bind(&p.idp_entity_id)
    .bind(p.parent_registration)
    .bind(p.jit_provisioning)
    .bind(&p.metadata_uri)
    .bind(&p.settings)
    .bind(&p.internal_ca)
    .bind(p.verify_tls_cert_opt_in)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn soft_delete_pseudonyms_for_auth_provider(
    pool: &PgPool,
    auth_provider_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, auth_provider_id).await?;
    sqlx::query(
        "UPDATE pseudonyms
         SET workflow_state = 'deleted', deleted_at = $2, updated_at = $2
         WHERE authentication_provider_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(scope.stored(auth_provider_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `User#all_courses` ids (`has_many through: :enrollments`, no state filter).
pub async fn all_course_ids(pool: &PgPool, user_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT DISTINCT course_id FROM enrollments WHERE user_id = $1 ORDER BY course_id")
        .bind(user_id)
        .fetch_all(pool)
        .await
}

/// `users.sortable_name`, which `users#masquerade`'s act-as data reads.
pub async fn user_sortable_name(pool: &PgPool, user_id: i64) -> Result<Option<Option<String>>, sqlx::Error> {
    sqlx::query_scalar("SELECT sortable_name FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
}

/// `User#all_active_pseudonyms` (`pseudonyms.active`, `acts_as_list`
/// order): (position, unique_id, sis_user_id, integration_id).
pub async fn active_pseudonyms_by_position(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<(Option<i32>, String, Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT position, unique_id, sis_user_id, integration_id FROM pseudonyms
         WHERE user_id = $1 AND workflow_state <> 'deleted' ORDER BY position",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `TermsOfService.ensure_terms_for_account`: the root account's row (any
/// `workflow_state`, as `has_one :terms_of_service` reads it), created with
/// the default type when there is none. Returns (terms_type, passive).
// write-safety: a lazy find-or-create; Rails' rerun finds the row
pub async fn ensure_terms_of_service(
    pool: &PgPool,
    account_id: i64,
    passive: bool,
    now: NaiveDateTime,
) -> Result<(String, bool), sqlx::Error> {
    { let mut scope = crate::shards::WriteScope::for_parent(pool, account_id).await?; let __r = sqlx::query(
        "INSERT INTO terms_of_services (terms_type, passive, account_id, workflow_state, created_at, updated_at)
         VALUES ('default', $2, $1, 'active', $3, $3)
         ON CONFLICT (account_id) DO NOTHING",
    )
    .bind(scope.stored(account_id)?)
    .bind(passive)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };
    sqlx::query_as("SELECT terms_type, passive FROM terms_of_services WHERE account_id = $1")
        .bind(account_id)
        .fetch_one(pool)
        .await
}

/// What `User#mfa_settings` reads for each active pseudonym: its account
/// (settings, active root?) and its authentication provider (settings and
/// that provider's account settings).
#[derive(Clone, Debug, FromRow)]
pub struct MfaPseudonymRow {
    pub account_id: i64,
    pub account_settings: Option<String>,
    pub active_root: bool,
    pub provider_settings: Option<String>,
    pub provider_account_settings: Option<String>,
}

pub async fn mfa_pseudonyms(pool: &PgPool, user_id: i64) -> Result<Vec<MfaPseudonymRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id AS account_id, a.settings AS account_settings,
                (a.root_account_id = 0 AND a.id <> 0 AND a.workflow_state <> 'deleted') AS active_root,
                ap.settings::text AS provider_settings, apa.settings AS provider_account_settings
         FROM pseudonyms p
         JOIN accounts a ON a.id = p.account_id
         LEFT JOIN authentication_providers ap ON ap.id = p.authentication_provider_id
         LEFT JOIN accounts apa ON apa.id = ap.account_id
         WHERE p.user_id = $1 AND p.workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `!root.all_account_users_for(user).empty?`: an active `AccountUser` of
/// the user on the root account, site admin, or an account under either.
pub async fn has_account_users_for(pool: &PgPool, user_id: i64, root: i64, site_admin: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM account_users au JOIN accounts a ON a.id = au.account_id
           WHERE au.user_id = $1 AND au.workflow_state <> 'deleted'
             AND (a.root_account_id IN ($2, $3) OR au.account_id IN ($2, $3))
         )",
    )
    .bind(user_id)
    .bind(root)
    .bind(site_admin)
    .fetch_one(pool)
    .await
}

/// `users.otp_secret_key_enc` and `otp_secret_key_salt`.
pub async fn user_otp_secret(pool: &PgPool, user_id: i64) -> Result<Option<(Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as("SELECT otp_secret_key_enc, otp_secret_key_salt FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
}

/// `authentication_providers.settings` (JSON text).
pub async fn find_auth_provider_settings(pool: &PgPool, id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT settings::text FROM authentication_providers WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// The settings of the account that owns an authentication provider.
pub async fn find_auth_provider_account_settings(pool: &PgPool, id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT a.settings FROM authentication_providers ap JOIN accounts a ON a.id = ap.account_id WHERE ap.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
    .map(Option::flatten)
}

/// `users.merged_into_user_id`.
pub async fn user_merged_into(pool: &PgPool, user_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT merged_into_user_id FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

#[derive(Clone, Debug, FromRow)]
pub struct OneTimePasswordRow {
    pub id: i64,
    pub user_id: i64,
    pub code: String,
    pub used: bool,
}

pub async fn list_one_time_passwords(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<OneTimePasswordRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, code, used FROM one_time_passwords WHERE user_id = $1 ORDER BY id ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn delete_one_time_passwords(pool: &PgPool, user_id: i64) -> Result<u64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let r = sqlx::query("DELETE FROM one_time_passwords WHERE user_id = $1")
        .bind(scope.stored(user_id)?)
        .execute(&mut *scope.tx)
        .await?;
    let __res = r.rows_affected();
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn insert_one_time_password(
    pool: &PgPool,
    user_id: i64,
    code: &str,
    now: NaiveDateTime,
) -> Result<OneTimePasswordRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let mut __res: OneTimePasswordRow = {
    sqlx::query_as(
        "INSERT INTO one_time_passwords (user_id, code, used, created_at, updated_at)
         VALUES ($1, $2, false, $3, $3)
         RETURNING id, user_id, code, used",
    )
    .bind(scope.stored(user_id)?)
    .bind(code)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.user_id = scope.returned(__res.user_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `user.otp_secret_key = nil; user.otp_communication_channel = nil; user.save!`
pub async fn clear_user_mfa(
    pool: &PgPool,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let r = sqlx::query(
        "UPDATE users
         SET otp_secret_key_enc = NULL, otp_secret_key_salt = NULL,
             otp_communication_channel_id = NULL,
             preferences = COALESCE(preferences, E'--- {}\n'),
             updated_at = $2
         WHERE id = $1
           AND (otp_secret_key_enc IS NOT NULL OR otp_secret_key_salt IS NOT NULL OR otp_communication_channel_id IS NOT NULL)",
    )
    .bind(scope.stored(user_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    let __res = r.rows_affected() > 0;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn find_comm_channel_by_confirmation_code(
    pool: &PgPool,
    user_id: i64,
    code: &str,
) -> Result<Option<AuthCommChannelRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {CC_COLS} FROM communication_channels
         WHERE user_id = $1 AND confirmation_code = $2
         ORDER BY id ASC LIMIT 1"
    ))
    .bind(user_id)
    .bind(code)
    .fetch_optional(pool)
    .await
}

pub async fn exists_active_pseudonym_by_unique_id(
    pool: &PgPool,
    account_id: i64,
    unique_id_normalized: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM pseudonyms
                       WHERE account_id = $1 AND workflow_state = 'active'
                         AND unique_id_normalized = $2)",
    )
    .bind(account_id)
    .bind(unique_id_normalized)
    .fetch_one(pool)
    .await
}

pub async fn find_active_auth_provider_by_entity_and_issuer(
    pool: &PgPool,
    account_id: i64,
    auth_type: &str,
    entity_id: &str,
    idp_entity_id: &str,
) -> Result<Option<AuthProviderRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {AP_COLS} FROM authentication_providers
         WHERE account_id = $1 AND workflow_state <> 'deleted' AND auth_type = $2
           AND entity_id = $3 AND idp_entity_id = $4
         ORDER BY position ASC NULLS LAST, id ASC LIMIT 1"
    ))
    .bind(account_id)
    .bind(auth_type)
    .bind(entity_id)
    .bind(idp_entity_id)
    .fetch_optional(pool)
    .await
}

/// `AuthenticationProvider#save!` after `settings` changed in memory (a
/// login's forced JWKS download).
pub async fn update_auth_provider_settings(pool: &PgPool, id: i64, settings: &str, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE authentication_providers SET settings = $2::jsonb, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(settings)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// DeveloperKey.service_user, preserving a deleted service for validation.
pub async fn service_user(pool: &PgPool, key: i64) -> Result<Option<(i64, String, String, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT u.id, u.uuid, u.workflow_state, COALESCE(k.internal_service, false)
         FROM developer_keys k JOIN users u ON u.id = k.service_user_id
         WHERE k.id = $1",
    )
    .bind(key)
    .fetch_optional(pool)
    .await
}
