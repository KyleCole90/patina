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
