//! `developer_keys` and `developer_key_account_bindings` as the dev-keys
//! routes read and write them (`DeveloperKey`, `DeveloperKeyAccountBinding`).

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgExecutor, PgPool};

/// The columns `developer_key_json` prints, plus what the routes decide on.
#[derive(Clone, Debug, FromRow, PartialEq, Eq)]
pub struct Key {
    pub id: i64,
    pub account_id: Option<i64>,
    pub root_account_id: i64,
    pub name: Option<String>,
    pub created_at: NaiveDateTime,
    pub email: Option<String>,
    pub user_id: Option<i64>,
    pub user_name: Option<String>,
    pub icon_url: Option<String>,
    pub notes: Option<String>,
    pub workflow_state: String,
    /// `serialize :scopes`: Psych YAML.
    pub scopes: Option<String>,
    pub require_scopes: bool,
    pub client_credentials_audience: Option<String>,
    pub lti_registration_id: Option<i64>,
    pub api_key: Option<String>,
    pub redirect_uri: Option<String>,
    pub redirect_uris: Vec<String>,
    pub access_token_count: i32,
    pub unified_tool_id: Option<String>,
    pub vendor_code: Option<String>,
    /// jsonb as text, keys in Postgres order.
    pub public_jwk: Option<String>,
    pub public_jwk_url: Option<String>,
    pub oidc_initiation_url: Option<String>,
    pub allow_includes: bool,
    pub visible: bool,
    pub is_lti_key: bool,
    pub test_cluster_only: bool,
    pub auto_expire_tokens: bool,
    pub force_token_reuse: Option<bool>,
    pub authorized_flows: Vec<String>,
    pub client_type: String,
    /// `key.account.name`.
    pub account_name: Option<String>,
    /// `access_tokens.where(workflow_state: "active").maximum(:last_used_at)`.
    pub last_used_at: Option<NaiveDateTime>,
    /// An `lti_ims_registrations` or `lti_tool_configurations` row names the key.
    pub lti_attached: bool,
}

const KEY_COLUMNS: &str = "k.id, k.account_id, k.root_account_id, k.name, k.created_at, k.email, k.user_id,
    k.user_name, k.icon_url, k.notes, k.workflow_state, k.scopes, k.require_scopes,
    k.client_credentials_audience, k.lti_registration_id, k.api_key, k.redirect_uri,
    k.redirect_uris::text[] AS redirect_uris, k.access_token_count, k.unified_tool_id, k.vendor_code,
    k.public_jwk::text AS public_jwk, k.public_jwk_url, k.oidc_initiation_url, k.allow_includes,
    k.visible, k.is_lti_key, k.test_cluster_only, k.auto_expire_tokens, k.force_token_reuse,
    k.authorized_flows::text[] AS authorized_flows, k.client_type,
    (SELECT a.name FROM public.accounts a WHERE a.id = k.account_id) AS account_name,
    (SELECT max(t.last_used_at) FROM public.access_tokens t
      WHERE t.developer_key_id = k.id AND t.workflow_state = 'active') AS last_used_at,
    (EXISTS (SELECT 1 FROM public.lti_ims_registrations r WHERE r.developer_key_id = k.id)
      OR EXISTS (SELECT 1 FROM public.lti_tool_configurations c WHERE c.developer_key_id = k.id)) AS lti_attached";

/// Which keys `DeveloperKeysController#index_scope` lists.
#[derive(Clone, Copy, Debug)]
pub enum Owner {
    /// `DeveloperKey.site_admin`, optionally `.visible`.
    SiteAdmin { visible_only: bool },
    Account(i64),
}

/// `scope.nondeleted.order("developer_keys.id DESC")`, optionally `.where(id:)`.
pub async fn list(pool: &PgPool, owner: Owner, id: Option<i64>) -> Result<Vec<Key>, sqlx::Error> {
    let (site_admin, visible_only, account) = match owner {
        Owner::SiteAdmin { visible_only } => (true, visible_only, None),
        Owner::Account(a) => (false, false, Some(a)),
    };
    sqlx::query_as(&format!(
        "SELECT {KEY_COLUMNS} FROM public.developer_keys k
         WHERE k.workflow_state <> 'deleted'
           AND (CASE WHEN $1 THEN k.account_id IS NULL ELSE k.account_id = $3 END)
           AND (NOT $2 OR k.visible)
           AND ($4::int8 IS NULL OR k.id = $4)
         ORDER BY k.id DESC"
    ))
    .bind(site_admin)
    .bind(visible_only)
    .bind(account)
    .bind(id)
    .fetch_all(pool)
    .await
}

/// `DeveloperKey.find_by(id:)`, deleted or not.
pub async fn find(pool: impl PgExecutor<'_>, id: i64) -> Result<Option<Key>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {KEY_COLUMNS} FROM public.developer_keys k WHERE k.id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// Ids of nondeleted keys owned by any of `accounts`.
pub async fn nondeleted_ids_in(pool: &PgPool, accounts: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.developer_keys WHERE workflow_state <> 'deleted' AND account_id = ANY($1)",
    )
    .bind(accounts)
    .fetch_all(pool)
    .await
}

/// An active access token of a key, as `invalidate_access_tokens!` reads it.
#[derive(Clone, Debug, FromRow, PartialEq, Eq)]
pub struct ActiveToken {
    pub id: i64,
    pub purpose: Option<String>,
    /// It has an active `notification_endpoints` row (`dependent: :destroy`).
    pub has_endpoints: bool,
}

/// The key's `access_tokens` association (`workflow_state = 'active'`).
pub async fn active_tokens(pool: impl PgExecutor<'_>, key: i64) -> Result<Vec<ActiveToken>, sqlx::Error> {
    sqlx::query_as(
        "SELECT t.id, t.purpose, EXISTS (SELECT 1 FROM public.notification_endpoints n
           WHERE n.access_token_id = t.id AND n.workflow_state = 'active') AS has_endpoints
         FROM public.access_tokens t WHERE t.developer_key_id = $1 AND t.workflow_state = 'active'",
    )
    .bind(key)
    .fetch_all(pool)
    .await
}

/// Active endpoints destroyed with the access token during a key save.
pub async fn notification_endpoints(
    pool: &PgPool,
    token_ids: &[i64],
) -> Result<Vec<crate::comm_channels_extra::UserNotificationEndpointRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT n.id, n.access_token_id, n.arn, k.sns_arn
         FROM public.notification_endpoints n
         JOIN public.access_tokens t ON t.id = n.access_token_id
         JOIN public.developer_keys k ON k.id = t.developer_key_id
         WHERE n.access_token_id = ANY($1) AND n.workflow_state = 'active'",
    )
    .bind(token_ids)
    .fetch_all(pool)
    .await
}

/// `AccessToken#destroy` (soft): `workflow_state` and `updated_at`, and the
/// `purpose` its `before_validation` fills in when it was nil.
pub async fn soft_delete_token(
    db: impl PgExecutor<'_>,
    id: i64,
    purpose: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.access_tokens SET workflow_state = 'deleted', purpose = COALESCE(purpose, $2), updated_at = $3
         WHERE id = $1",
    )
    .bind(id)
    .bind(purpose)
    .bind(now)
    .execute(db)
    .await
    .map(drop)
}

/// The columns a developer key write sets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fields {
    pub name: Option<String>,
    pub email: Option<String>,
    pub icon_url: Option<String>,
    pub notes: Option<String>,
    pub redirect_uri: Option<String>,
    pub redirect_uris: Vec<String>,
    pub unified_tool_id: Option<String>,
    pub vendor_code: Option<String>,
    pub client_credentials_audience: Option<String>,
    /// Psych YAML; NULL for `[]`.
    pub scopes: Option<String>,
    pub auto_expire_tokens: Option<bool>,
    pub visible: Option<bool>,
    pub test_cluster_only: Option<bool>,
    pub require_scopes: Option<bool>,
    pub allow_includes: Option<bool>,
    pub workflow_state: String,
}

/// `INSERT` a key with Rails' attribute set; the other columns take their defaults.
pub async fn insert(
    db: impl PgExecutor<'_>,
    f: &Fields,
    account_id: Option<i64>,
    root_account_id: i64,
    api_key: &str,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO public.developer_keys (name, email, icon_url, notes, redirect_uri, redirect_uris,
           unified_tool_id, vendor_code, client_credentials_audience, scopes, auto_expire_tokens, visible,
           test_cluster_only, require_scopes, allow_includes, workflow_state, account_id, root_account_id,
           api_key, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $20)
         RETURNING id",
    )
    .bind(&f.name)
    .bind(&f.email)
    .bind(&f.icon_url)
    .bind(&f.notes)
    .bind(&f.redirect_uri)
    .bind(&f.redirect_uris)
    .bind(&f.unified_tool_id)
    .bind(&f.vendor_code)
    .bind(&f.client_credentials_audience)
    .bind(&f.scopes)
    .bind(f.auto_expire_tokens)
    .bind(f.visible)
    .bind(f.test_cluster_only)
    .bind(f.require_scopes)
    .bind(f.allow_includes)
    .bind(&f.workflow_state)
    .bind(account_id)
    .bind(root_account_id)
    .bind(api_key)
    .bind(now)
    .fetch_one(db)
    .await
}

/// Writes every column in `f` and bumps `updated_at`.
pub async fn update(db: impl PgExecutor<'_>, id: i64, f: &Fields, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.developer_keys SET name = $2, email = $3, icon_url = $4, notes = $5, redirect_uri = $6,
           redirect_uris = $7, unified_tool_id = $8, vendor_code = $9, client_credentials_audience = $10,
           scopes = $11, auto_expire_tokens = $12, visible = $13, test_cluster_only = $14,
           require_scopes = $15, allow_includes = $16, workflow_state = $17, updated_at = $18
         WHERE id = $1",
    )
    .bind(id)
    .bind(&f.name)
    .bind(&f.email)
    .bind(&f.icon_url)
    .bind(&f.notes)
    .bind(&f.redirect_uri)
    .bind(&f.redirect_uris)
    .bind(&f.unified_tool_id)
    .bind(&f.vendor_code)
    .bind(&f.client_credentials_audience)
    .bind(&f.scopes)
    .bind(f.auto_expire_tokens)
    .bind(f.visible)
    .bind(f.test_cluster_only)
    .bind(f.require_scopes)
    .bind(f.allow_includes)
    .bind(&f.workflow_state)
    .bind(now)
    .execute(db)
    .await
    .map(drop)
}

#[derive(Clone, Debug, FromRow, PartialEq, Eq)]
pub struct Binding {
    pub id: i64,
    pub account_id: i64,
    pub developer_key_id: i64,
    pub workflow_state: String,
}

/// `DeveloperKey#account_binding_for`, for an account chain given root
/// first: the site admin binding that isn't `allow` for a global key, then
/// the first explicit (not `allow`) binding from the top of the chain, then
/// the first binding of any state from the bottom.
pub async fn binding_for(
    pool: &PgPool,
    key: &Key,
    site_admin: i64,
    chain_root_first: &[i64],
) -> Result<Option<Binding>, sqlx::Error> {
    let first = |accounts: Vec<i64>, explicit_only: bool| async move {
        sqlx::query_as::<_, Binding>(
            "SELECT b.id, b.account_id, b.developer_key_id, b.workflow_state
             FROM public.developer_key_account_bindings b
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
    if key.account_id.is_none()
        && let Some(b) = first(vec![site_admin], true).await?
    {
        return Ok(Some(b));
    }
    if let Some(b) = first(chain_root_first.to_vec(), true).await? {
        return Ok(Some(b));
    }
    first(chain_root_first.iter().rev().copied().collect(), false).await
}

/// `account.developer_key_account_bindings.find_by(developer_key_id:)`.
pub async fn find_binding(db: impl PgExecutor<'_>, account: i64, key: i64) -> Result<Option<Binding>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, account_id, developer_key_id, workflow_state FROM public.developer_key_account_bindings
         WHERE account_id = $1 AND developer_key_id = $2 ORDER BY id LIMIT 1",
    )
    .bind(account)
    .bind(key)
    .fetch_optional(db)
    .await
}

/// Every binding of a key (`developer_key_account_bindings.find_each`).
pub async fn bindings_of(db: impl PgExecutor<'_>, key: i64) -> Result<Vec<Binding>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, account_id, developer_key_id, workflow_state FROM public.developer_key_account_bindings
         WHERE developer_key_id = $1 ORDER BY id",
    )
    .bind(key)
    .fetch_all(db)
    .await
}

pub async fn insert_binding(
    db: impl PgExecutor<'_>,
    account: i64,
    key: i64,
    workflow_state: &str,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO public.developer_key_account_bindings
           (account_id, developer_key_id, workflow_state, root_account_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $5) RETURNING id",
    )
    .bind(account)
    .bind(key)
    .bind(workflow_state)
    .bind(root_account_id)
    .bind(now)
    .fetch_one(db)
    .await
}

pub async fn set_binding_state(
    db: impl PgExecutor<'_>,
    id: i64,
    workflow_state: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE public.developer_key_account_bindings SET workflow_state = $2, updated_at = $3 WHERE id = $1")
        .bind(id)
        .bind(workflow_state)
        .bind(now)
        .execute(db)
        .await
        .map(drop)
}

/// An account and its parents, the account first (`Account#account_chain`).
pub async fn account_chain(pool: &PgPool, account: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE chain (id, parent, depth) AS (
           SELECT id, parent_account_id, 0 FROM public.accounts WHERE id = $1
           UNION ALL
           SELECT a.id, a.parent_account_id, c.depth + 1 FROM public.accounts a JOIN chain c ON a.id = c.parent
         ) SELECT id FROM chain ORDER BY depth",
    )
    .bind(account)
    .fetch_all(pool)
    .await
}

/// The account row fields the routes branch on.
#[derive(Clone, Debug, FromRow, PartialEq, Eq)]
pub struct AccountRow {
    pub id: i64,
    pub name: Option<String>,
    pub root_account_id: Option<i64>,
    pub parent_account_id: Option<i64>,
    pub workflow_state: String,
}

pub async fn account(pool: &PgPool, id: i64) -> Result<Option<AccountRow>, sqlx::Error> {
    sqlx::query_as("SELECT id, name, root_account_id, parent_account_id, workflow_state FROM public.accounts WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}
