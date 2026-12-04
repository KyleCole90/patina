use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

#[derive(Clone, Debug, FromRow, PartialEq, Eq)]
pub struct Account {
    pub id: i64,
    pub root_account_id: Option<i64>,
    pub workflow_state: String,
}

pub async fn find(pool: &PgPool, id: i64) -> Result<Option<Account>, sqlx::Error> {
    sqlx::query_as("SELECT id, root_account_id, workflow_state FROM public.accounts WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn uuid(pool: &PgPool, id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT uuid FROM public.accounts WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

/// The account a `{default,site_admin}_account_id` setting names
/// (`Account.get_special_account`), without creating it when missing.
pub async fn special(pool: &PgPool, kind: &str) -> Result<Option<Account>, sqlx::Error> {
    let Some(id) = crate::settings::get(pool, &format!("{kind}_account_id")).await? else {
        return Ok(None);
    };
    match id.parse() {
        Ok(id) => find(pool, id).await,
        Err(_) => Ok(None),
    }
}

/// `Account.get_special_account(kind, name)` with creation when missing:
/// creates the special root account, its default enrollment term, Canvas auth
/// provider, 8 built-in roles, and `{kind}_account_id`
/// setting in a single serialized transaction.
///
/// Like Rails, it creates only when no `{kind}_account_id` setting exists: a
/// setting naming a missing account gives `None`. The setting's unique name
/// index is the guard Rails relies on, so a setting another process wrote
/// first rolls this transaction back instead of leaving a second account.
// write-safety: `Account.get_special_account`; Rails' rerun finds the account
pub async fn ensure_special(
    pool: &PgPool,
    kind: &str,
    name: &str,
    uuid: &str,
    dummy_uuid: &str,
    now: NaiveDateTime,
) -> Result<Option<Account>, sqlx::Error> {
    if let Some(acc) = special(pool, kind).await? {
        return Ok(Some(acc));
    }
    let setting_name = format!("{kind}_account_id");
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(73829104)")
        .execute(&mut *tx)
        .await?;
    let existing_id: Option<Option<String>> =
        sqlx::query_scalar("SELECT value FROM public.settings WHERE name = $1")
            .bind(&setting_name)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some(value) = existing_id.flatten() {
        tx.commit().await?;
        return match value.trim().parse::<i64>() {
            Ok(id) => find(pool, id).await,
            Err(_) => Ok(None),
        };
    }
    let dummy_lti_guid = format!("{dummy_uuid}:canvas-lms");
    sqlx::query(
        "INSERT INTO public.accounts (
            id, name, created_at, updated_at, workflow_state, root_account_id,
            external_status, show_section_name_as_course_name, allow_sis_import,
            uuid, stuck_sis_fields, lti_guid, account_calendar_subscription_type,
            account_calendar_visible
         ) VALUES (
            0, 'Dummy Root Account', $1, $1, 'deleted', 0,
            'active', false, true,
            $2, 'name', $3, 'manual', false
         ) ON CONFLICT (id) DO NOTHING",
    )
    .bind(now)
    .bind(dummy_uuid)
    .bind(&dummy_lti_guid)
    .execute(&mut *tx)
    .await?;

    let lti_guid = format!("{uuid}:canvas-lms");
    let acc: Account = sqlx::query_as(
        "INSERT INTO public.accounts (
            name, created_at, updated_at, workflow_state, root_account_id,
            external_status, show_section_name_as_course_name, allow_sis_import,
            uuid, stuck_sis_fields, lti_guid, account_calendar_subscription_type,
            account_calendar_visible
         ) VALUES (
            $1, $2, $2, 'active', 0,
            'active', false, true,
            $3, 'name', $4, 'manual', false
         ) RETURNING id, root_account_id, workflow_state",
    )
    .bind(name)
    .bind(now)
    .bind(uuid)
    .bind(&lti_guid)
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO public.enrollment_terms (
            root_account_id, name, created_at, updated_at, workflow_state, stuck_sis_fields
         ) VALUES ($1, 'Default Term', $2, $2, 'active', 'name')",
    )
    .bind(acc.id)
    .bind(now)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO public.authentication_providers (
            account_id, auth_type, auth_over_tls, created_at, updated_at,
            position, parent_registration, workflow_state, jit_provisioning,
            settings, verify_tls_cert_opt_in
         ) VALUES (
            $1, 'canvas', 'start_tls', $2, $2,
            1, false, 'active', false,
            '{\"federated_attributes\": {}}'::jsonb, false
         )",
    )
    .bind(acc.id)
    .bind(now)
    .execute(&mut *tx)
    .await?;

    // no terms of service: the test-mode Rails server sets
    // `TermsOfService.skip_automatic_terms_creation` (rust/harness/rails_test_mode.rb)

    for base_type in [
        "AccountAdmin",
        "AccountMembership",
        "StudentEnrollment",
        "TeacherEnrollment",
        "TaEnrollment",
        "DesignerEnrollment",
        "ObserverEnrollment",
        "NoPermissions",
    ] {
        sqlx::query(
            "INSERT INTO public.roles (
                name, base_role_type, workflow_state, created_at, updated_at, root_account_id
             ) VALUES ($1, $1, 'built_in', $2, $2, $3)",
        )
        .bind(base_type)
        .bind(now)
        .bind(acc.id)
        .execute(&mut *tx)
        .await?;
    }

    let inserted = sqlx::query(
        "INSERT INTO public.settings (name, value, created_at, updated_at, secret)
         VALUES ($1, $2, $3, $3, false)
         ON CONFLICT (name) DO NOTHING",
    )
    .bind(&setting_name)
    .bind(acc.id.to_string())
    .bind(now)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if inserted == 0 {
        tx.rollback().await?;
        return special(pool, kind).await;
    }

    tx.commit().await?;
    Ok(Some(acc))
}

/// The columns the page layout reads about the domain root account.
#[derive(Clone, Debug, FromRow, PartialEq, Eq)]
pub struct Layout {
    pub id: i64,
    pub name: Option<String>,
    pub uuid: Option<String>,
    /// `serialize :settings`: Psych YAML with symbol keys.
    pub settings: Option<String>,
    pub allowed_services: Option<String>,
    pub default_locale: Option<String>,
    pub default_time_zone: Option<String>,
}

pub async fn layout(pool: &PgPool, id: i64) -> Result<Option<Layout>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, uuid, settings, allowed_services, default_locale, default_time_zone
         FROM public.accounts WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Whether any account has a theme (`brand_config_md5`). With none, every
/// page uses the default brand variables.
pub async fn any_brand_config(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.accounts WHERE brand_config_md5 IS NOT NULL)")
        .fetch_one(pool)
        .await
}

/// Whether any account turns on the K-5 (elementary) experience.
pub async fn any_k5(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.accounts WHERE settings LIKE '%enable_as_k5_account%')",
    )
    .fetch_one(pool)
    .await
}
