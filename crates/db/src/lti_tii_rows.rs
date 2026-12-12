//! The rows `Lti::AssetProcessorTiiMigrationsApiController` reads: accounts
//! with an enabled Turnitin LTI 2 tool proxy, and their migration progresses.

use sqlx::{FromRow, PgPool};

/// `Lti::AssetProcessorTiiMigrationWorker::TII_TOOL_VENDOR_CODE` and
/// `TII_TOOL_PRODUCT_CODE` outside development.
pub const TII_VENDOR_CODE: &str = "turnitin.com";
pub const TII_PRODUCT_CODE: &str = "turnitin-lti";
pub const PROGRESS_TAG: &str = "lti_tii_ap_migration";
pub const COORDINATOR_TAG: &str = "lti_tii_ap_migration_coordinator";

/// `find_account_ids_with_tii_tool_proxies(root_account_id)`: account-level
/// bindings, then the accounts of course-level bindings, `uniq`.
pub async fn account_ids_with_tii_proxies(pool: &PgPool, root_account_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    let joins = "FROM public.lti_tool_proxy_bindings b
         JOIN public.lti_tool_proxies tp ON tp.id = b.tool_proxy_id
         JOIN public.lti_product_families pf ON pf.id = tp.product_family_id";
    let filters = "b.enabled = TRUE AND tp.workflow_state = 'active' AND pf.vendor_code = $2 AND pf.product_code = $3";
    let mut ids: Vec<i64> = sqlx::query_scalar(&format!(
        "SELECT DISTINCT a.id {joins}
         JOIN public.accounts a ON b.context_type = 'Account' AND b.context_id = a.id
         WHERE {filters} AND a.workflow_state <> 'deleted' AND (a.id = $1 OR a.root_account_id = $1)"
    ))
    .bind(root_account_id)
    .bind(TII_VENDOR_CODE)
    .bind(TII_PRODUCT_CODE)
    .fetch_all(pool)
    .await?;
    let course_level: Vec<i64> = sqlx::query_scalar(&format!(
        "SELECT DISTINCT c.account_id {joins}
         JOIN public.courses c ON b.context_type = 'Course' AND b.context_id = c.id
         WHERE {filters} AND c.workflow_state <> 'deleted' AND c.root_account_id = $1"
    ))
    .bind(root_account_id)
    .bind(TII_VENDOR_CODE)
    .bind(TII_PRODUCT_CODE)
    .fetch_all(pool)
    .await?;
    for id in course_level {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// `Account.where(id: ids).find_each`: `(id, name)` in id order.
pub async fn accounts_by_id(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as("SELECT id, name FROM public.accounts WHERE id = ANY($1) ORDER BY id")
        .bind(ids)
        .fetch_all(pool)
        .await
}

#[derive(Clone, Debug, FromRow)]
pub struct TiiProgress {
    pub id: i64,
    pub context_id: i64,
    pub workflow_state: String,
    pub completion: Option<f64>,
    pub message: Option<String>,
    /// `serialize :results` (Psych YAML).
    pub results: Option<String>,
}

const COLUMNS: &str = "id, context_id, workflow_state, completion::float8 AS completion, message, results";

/// `Progress.where(context_type: "Account", context_id: ids, tag:).order(created_at: :asc)`.
pub async fn account_progresses(pool: &PgPool, ids: &[i64], tag: &str) -> Result<Vec<TiiProgress>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM public.progresses
         WHERE context_type = 'Account' AND context_id = ANY($1) AND tag = $2 ORDER BY created_at, id"
    ))
    .bind(ids)
    .bind(tag)
    .fetch_all(pool)
    .await
}

/// `Progress.where(context: account, tag:).order(created_at: :desc).first`,
/// only pending (`is_pending`) when `pending`.
pub async fn latest_progress(pool: &PgPool, account_id: i64, tag: &str, pending: bool) -> Result<Option<TiiProgress>, sqlx::Error> {
    let state = if pending { "AND workflow_state IN ('queued', 'running', 'waiting_for_external_tool')" } else { "" };
    sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM public.progresses
         WHERE context_type = 'Account' AND context_id = $1 AND tag = $2 {state} ORDER BY created_at DESC, id DESC LIMIT 1"
    ))
    .bind(account_id)
    .bind(tag)
    .fetch_optional(pool)
    .await
}
