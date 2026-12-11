//! The external tools CSP reads (`Lti::ContextToolFinder.all_tools_for(...,
//! order_in_scope: false)` and a course's own): no `ORDER BY`, as Rails
//! issues it, so rows come back in the order Rails sees.

use sqlx::{FromRow, PgPool};

#[derive(Debug, Clone, FromRow)]
pub struct CspTool {
    pub id: i64,
    pub name: Option<String>,
    pub context_id: i64,
    pub domain: Option<String>,
    pub url: Option<String>,
    pub lti_version: Option<String>,
}

/// Active (not deleted or disabled) tools of one context type, in the order
/// Rails' unordered scope returns them.
pub async fn tools_for(pool: &PgPool, context_type: &str, context_ids: &[i64]) -> Result<Vec<CspTool>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, context_id, domain, url, lti_version FROM public.context_external_tools
         WHERE context_type = $1 AND context_id = ANY($2) AND workflow_state NOT IN ('deleted', 'disabled')",
    )
    .bind(context_type)
    .bind(context_ids)
    .fetch_all(pool)
    .await
}
