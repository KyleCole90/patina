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
