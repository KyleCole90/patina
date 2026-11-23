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
