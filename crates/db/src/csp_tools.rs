//! The external tools CSP reads (`Lti::ContextToolFinder.all_tools_for(...,
//! order_in_scope: false)`): no `ORDER BY`, as Rails issues it, so rows come
//! back in the order Rails sees.

use sqlx::{FromRow, PgPool};

#[derive(Debug, Clone, FromRow)]
pub struct CspTool {
    pub id: i64,
    pub name: Option<String>,
    pub context_id: i64,
    pub domain: Option<String>,
    pub url: Option<String>,
    pub lti_version: Option<String>,
    pub settings: Option<String>,
}

/// Active (not deleted or disabled) LTI 1.1 tools of the given contexts, in
/// Rails' SQL (`1=0` stands for no LTI 1.3 deployments: see
/// [`has_lti13_tools`]). The account ids keep Rails' order (the context first,
/// then its parents).
pub async fn tools_for(pool: &PgPool, course_id: Option<i64>, account_ids: &[i64]) -> Result<Vec<CspTool>, sqlx::Error> {
    let ids = account_ids.iter().map(i64::to_string).collect::<Vec<_>>().join(", ");
    let sql = format!(
        "SELECT id, name, context_id, domain, url, lti_version, settings FROM public.context_external_tools
         WHERE context_type = 'Account' AND context_id IN ({ids}) AND workflow_state NOT IN ('deleted', 'disabled') AND (1=0 OR lti_version = '1.1')"
    );
    let mut rows: Vec<CspTool> = sqlx::query_as(&sql).fetch_all(pool).await?;
    if let Some(cid) = course_id {
        let mut course: Vec<CspTool> = sqlx::query_as(
            "SELECT id, name, context_id, domain, url, lti_version, settings FROM public.context_external_tools
             WHERE context_type = 'Course' AND context_id = $1 AND workflow_state NOT IN ('deleted', 'disabled') AND (1=0 OR lti_version = '1.1')",
        )
        .bind(cid)
        .fetch_all(pool)
        .await?;
        rows.append(&mut course);
    }
    Ok(rows)
}

/// Any active tool other than LTI 1.1 in the contexts: Rails then adds the
/// deployments of available registrations to the scope.
pub async fn has_lti13_tools(pool: &PgPool, course_id: Option<i64>, account_ids: &[i64]) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.context_external_tools
           WHERE ((context_type = 'Account' AND context_id = ANY($1)) OR (context_type = 'Course' AND context_id = $2))
             AND workflow_state NOT IN ('deleted', 'disabled') AND lti_version IS DISTINCT FROM '1.1')",
    )
    .bind(account_ids)
    .bind(course_id.unwrap_or(0))
    .fetch_one(pool)
    .await
}
