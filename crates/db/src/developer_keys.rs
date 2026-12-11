use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

#[derive(Clone, Debug, FromRow, PartialEq, Eq)]
pub struct DeveloperKey {
    pub id: i64,
    pub account_id: Option<i64>,
    pub workflow_state: String,
    pub auto_expire_tokens: bool,
    pub require_scopes: bool,
}

pub async fn find(pool: &PgPool, id: i64) -> Result<Option<DeveloperKey>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, account_id, workflow_state, auto_expire_tokens, require_scopes FROM public.developer_keys WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn allowed_audiences(pool: &PgPool, id: i64) -> Result<Vec<String>, sqlx::Error> {
    let row: Option<Vec<String>> = sqlx::query_scalar(
        "SELECT allowed_audiences FROM public.developer_keys WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.unwrap_or_default())
}

pub async fn find_context_id_by_uuid(
    pool: &PgPool,
    context_type: &str,
    uuid: &str,
) -> Result<Option<i64>, sqlx::Error> {
    let sql = match context_type {
        "Course" => "SELECT id FROM public.courses WHERE uuid = $1 ORDER BY id LIMIT 1",
        "User" => "SELECT id FROM public.users WHERE uuid = $1 ORDER BY id LIMIT 1",
        "Account" => "SELECT id FROM public.accounts WHERE uuid = $1 ORDER BY id LIMIT 1",
        _ => return Ok(None),
    };
    sqlx::query_scalar(sql).bind(uuid).fetch_optional(pool).await
}

#[derive(Clone, Debug, FromRow, PartialEq, Eq)]
pub struct InstAccessKey {
    pub id: i64,
    pub account_id: Option<i64>,
    pub workflow_state: String,
    pub test_cluster_only: bool,
    pub is_lti_key: bool,
    pub lti_registration_id: Option<i64>,
}

pub async fn find_for_inst_access(
    pool: &PgPool,
    id: i64,
) -> Result<Option<InstAccessKey>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, account_id, workflow_state, COALESCE(test_cluster_only, false) AS test_cluster_only,
                COALESCE(is_lti_key, false) AS is_lti_key, lti_registration_id
         FROM public.developer_keys WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// The `workflow_state` of the binding `DeveloperKey#account_binding_for`
/// picks, for an account chain given root first. A site admin binding that
/// isn't `allow` wins for a global key; then the first explicit (not `allow`)
/// binding from the top of the chain; then the first `allow` from the bottom.
pub async fn binding_state(
    pool: &PgPool,
    key: &DeveloperKey,
    site_admin_id: Option<i64>,
    chain_root_first: &[i64],
) -> Result<Option<String>, sqlx::Error> {
    let explicit = |accounts: Vec<i64>, explicit_only: bool| async move {
        sqlx::query_scalar::<_, String>(
            "SELECT b.workflow_state FROM public.developer_key_account_bindings b
             JOIN unnest($2::int8[]) WITH ORDINALITY AS i (id, ord) ON i.id = b.account_id
             WHERE b.developer_key_id = $1 AND (NOT $3 OR b.workflow_state <> 'allow')
             ORDER BY i.ord LIMIT 1",
        )
        .bind(key.id)
        .bind(accounts)
        .bind(explicit_only)
        .fetch_optional(pool)
        .await
    };
    if let (None, Some(site_admin)) = (key.account_id, site_admin_id)
        && let Some(state) = explicit(vec![site_admin], true).await?
    {
        return Ok(Some(state));
    }
    if let Some(state) = explicit(chain_root_first.to_vec(), true).await? {
        return Ok(Some(state));
    }
    explicit(chain_root_first.iter().rev().copied().collect(), false).await
}

/// `DeveloperKey.default(create_if_missing: true)`: returns the
/// `User-Generated` developer key's id, creating `Account.site_admin`, the key,
/// its `on` site-admin binding, and the `User-Generated_developer_key_id`
/// setting when missing.
// write-safety: a lazy find-or-create; Rails' rerun finds the row
pub async fn ensure_default(
    pool: &PgPool,
    api_key: &str,
    site_admin_uuid: &str,
    dummy_uuid: &str,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    if let Some(id_str) = crate::settings::get(pool, "User-Generated_developer_key_id").await?
        && let Ok(id) = id_str.trim().parse::<i64>()
        && find(pool, id).await?.is_some()
    {
        return Ok(id);
    }
    let site_admin = crate::accounts::ensure_special(
        pool,
        "site_admin",
        "Site Admin",
        site_admin_uuid,
        dummy_uuid,
        now,
    )
    .await?
    .ok_or(sqlx::Error::RowNotFound)?;

    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(73829105)")
        .execute(&mut *tx)
        .await?;
    let existing_id: Option<Option<String>> = sqlx::query_scalar(
        "SELECT value FROM public.settings WHERE name = 'User-Generated_developer_key_id'",
    )
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(id) = existing_id.flatten().and_then(|s| s.trim().parse::<i64>().ok())
        && sqlx::query_scalar::<_, i64>("SELECT id FROM public.developer_keys WHERE id = $1")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .is_some()
    {
        tx.commit().await?;
        return Ok(id);
    }

    let key_id: i64 = sqlx::query_scalar(
        "INSERT INTO public.developer_keys (
            api_key, created_at, updated_at, name, workflow_state,
            auto_expire_tokens, redirect_uris, access_token_count, visible,
            require_scopes, test_cluster_only, internal_service, is_lti_key,
            allow_includes, root_account_id, client_type, allowed_audiences,
            authorized_flows
         ) VALUES (
            $1, $2, $2, 'User-Generated', 'active',
            false, '{}'::varchar[], 0, false,
            false, false, false, false,
            false, $3, 'confidential', '{}'::varchar[],
            '{}'::varchar[]
         ) RETURNING id",
    )
    .bind(api_key)
    .bind(now)
    .bind(site_admin.id)
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO public.developer_key_account_bindings (
            account_id, developer_key_id, workflow_state, created_at, updated_at, root_account_id
         ) VALUES ($1, $2, 'on', $3, $3, $1)",
    )
    .bind(site_admin.id)
    .bind(key_id)
    .bind(now)
    .execute(&mut *tx)
    .await?;

    sqlx::query("DELETE FROM public.settings WHERE name = 'User-Generated_developer_key_id'")
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO public.settings (name, value, created_at, updated_at, secret)
         VALUES ('User-Generated_developer_key_id', $1, $2, $2, false)",
    )
    .bind(key_id.to_string())
    .bind(now)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(key_id)
}
