//! `lti_resource_links` rows an assignment update touches
//! (`AbstractAssignment#update_line_items`).

use chrono::NaiveDateTime;
use sqlx::PgPool;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct PrimaryLink {
    pub id: i64,
    /// `custom` as jsonb text
    pub custom: Option<String>,
    pub url: Option<String>,
    pub title: Option<String>,
}

/// `assignment.lti_resource_links.empty?` (every workflow state).
pub async fn assignment_has_links(pool: &PgPool, assignment_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.lti_resource_links WHERE context_type = 'Assignment' AND context_id = $1)",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

/// `primary_resource_link`: `find_by(resource_link_uuid: lti_context_id, context: self)`.
pub async fn primary_link(pool: &PgPool, assignment_id: i64) -> Result<Option<PrimaryLink>, sqlx::Error> {
    sqlx::query_as(
        "SELECT l.id, l.custom::text AS custom, l.url, l.title FROM public.lti_resource_links l
         JOIN public.assignments a ON a.id = $1
         WHERE l.resource_link_uuid::text = a.lti_context_id
           AND l.context_type = 'Assignment' AND l.context_id = $1 LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

/// `primary_resource_link.update!(options)`: only the changed columns, as AR does.
pub async fn update_link(
    pool: &PgPool,
    id: i64,
    custom: Option<&str>,
    url: Option<&str>,
    title: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query(
        "UPDATE lti_resource_links SET
           custom = CASE WHEN $2 THEN $3::jsonb ELSE custom END,
           url = COALESCE($4, url), title = COALESCE($5, title), updated_at = $6
         WHERE id = $1",
    )
    .bind(scope.stored(id)?)
    .bind(custom.is_some())
    .bind(custom)
    .bind(url)
    .bind(title)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// The columns `update_line_items` sets on the primary line item.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct LineItem {
    pub id: i64,
    pub label: String,
    pub score_maximum: f64,
    pub start_date_time: Option<crate::civil_date::WideTime>,
    pub end_date_time: Option<crate::civil_date::WideTime>,
}

/// `assignment.line_items.order(:created_at).first`
pub async fn assignment_line_item(pool: &PgPool, assignment_id: i64) -> Result<Option<LineItem>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, label, score_maximum, start_date_time, end_date_time FROM public.lti_line_items
         WHERE assignment_id = $1 ORDER BY created_at LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

pub async fn update_line_item(pool: &PgPool, li: &LineItem, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, li.id).await?;
    sqlx::query(
        "UPDATE lti_line_items SET label = $2, score_maximum = $3, start_date_time = $4,
           end_date_time = $5, updated_at = $6 WHERE id = $1",
    )
    .bind(scope.stored(li.id)?)
    .bind(&li.label)
    .bind(li.score_maximum)
    .bind(li.start_date_time)
    .bind(li.end_date_time)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}
