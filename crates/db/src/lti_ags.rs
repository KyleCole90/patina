//! LTI Advantage Assignment and Grade Services rows: line items and the
//! course facts the AGS controllers check.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

#[derive(Clone, Debug, FromRow)]
pub struct LineItem {
    pub id: i64,
    pub score_maximum: f64,
    pub label: Option<String>,
    pub resource_id: Option<String>,
    pub tag: Option<String>,
    pub start_date_time: Option<NaiveDateTime>,
    pub end_date_time: Option<NaiveDateTime>,
    pub assignment_id: i64,
    pub client_id: Option<i64>,
    /// jsonb as text, keys in Postgres order
    pub extensions: Option<String>,
    pub resource_link_uuid: Option<String>,
    pub assignment_context_id: i64,
    pub assignment_workflow_state: String,
}

const COLUMNS: &str = "li.id, li.score_maximum, li.label, li.resource_id, li.tag,
    li.start_date_time, li.end_date_time, li.assignment_id, li.client_id, li.extensions::text AS extensions,
    rl.resource_link_uuid::text AS resource_link_uuid, a.context_id AS assignment_context_id, a.workflow_state AS assignment_workflow_state
    FROM public.lti_line_items li
    LEFT JOIN public.lti_resource_links rl ON rl.id = li.lti_resource_link_id
    JOIN public.assignments a ON a.id = li.assignment_id";

/// `LineItemsController#index`'s scope: active line items of the course's
/// active assignments that have one of the key's line items, optionally by
/// resource link, tag and resource id, `ORDER BY id` (`Api.paginate`).
pub async fn index(
    pool: &PgPool,
    course_id: i64,
    client_id: i64,
    resource_link_uuid: Option<&str>,
    tag: Option<&str>,
    resource_id: Option<&str>,
) -> Result<Vec<LineItem>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {COLUMNS}
         WHERE li.workflow_state = 'active'
           AND li.assignment_id IN (
             SELECT a2.id FROM public.assignments a2
             JOIN public.lti_line_items li2 ON li2.assignment_id = a2.id
             LEFT JOIN public.lti_resource_links rl2 ON rl2.id = li2.lti_resource_link_id
             WHERE a2.type = 'Assignment' AND a2.workflow_state <> 'deleted'
               AND a2.context_type = 'Course' AND a2.context_id = $1 AND li2.client_id = $2
               AND ($3::text IS NULL OR rl2.resource_link_uuid::text = $3))
           AND ($4::text IS NULL OR li.tag = $4)
           AND ($5::text IS NULL OR li.resource_id = $5)
         ORDER BY li.id ASC"
    ))
    .bind(course_id)
    .bind(client_id)
    .bind(resource_link_uuid)
    .bind(tag)
    .bind(resource_id)
    .fetch_all(pool)
    .await
}

/// `Lti::LineItem.active.where(id:).take!`
pub async fn active(pool: &PgPool, id: i64) -> Result<Option<LineItem>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {COLUMNS} WHERE li.id = $1 AND li.workflow_state = 'active'"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `assignment.external_tool_tag&.url` (`has_one`, no conditions or order)
pub async fn assignment_tool_tag_url(pool: &PgPool, assignment_id: i64) -> Result<Option<Option<String>>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT url FROM public.content_tags WHERE context_type = 'Assignment' AND context_id = $1 LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

/// What `course.completed? || course.soft_concluded_for_all?(types)` reads.
#[derive(Clone, Debug, FromRow)]
pub struct Conclusion {
    pub workflow_state: String,
    pub conclude_at: Option<NaiveDateTime>,
    pub restrict_enrollments_to_course_dates: Option<bool>,
    pub term_end_at: Option<NaiveDateTime>,
    pub override_end_at: Option<NaiveDateTime>,
}

pub async fn conclusion(pool: &PgPool, course_id: i64, types: &[&str]) -> Result<Option<Conclusion>, sqlx::Error> {
    sqlx::query_as(
        "SELECT c.workflow_state, c.conclude_at, c.restrict_enrollments_to_course_dates, t.end_at AS term_end_at,
           (SELECT max(o.end_at) FROM public.enrollment_dates_overrides o
             WHERE o.enrollment_term_id = c.enrollment_term_id AND o.enrollment_type = ANY($2)) AS override_end_at
         FROM public.courses c LEFT JOIN public.enrollment_terms t ON t.id = c.enrollment_term_id WHERE c.id = $1",
    )
    .bind(course_id)
    .bind(types)
    .fetch_optional(pool)
    .await
}

/// `Shard.default.database_server_id`, the LTI Advantage throttle bucket's
/// cluster: `nil` for Switchman's `DefaultShard` (no default row).
pub async fn default_database_server_id(pool: &PgPool) -> Result<Option<String>, sqlx::Error> {
    Ok(sqlx::query_scalar::<_, Option<String>>(r#"SELECT database_server_id FROM public.switchman_shards WHERE "default" LIMIT 1"#)
        .fetch_optional(pool)
        .await?
        .flatten())
}

#[derive(Clone, Debug, FromRow)]
pub struct ResultRow {
    pub id: i64,
    pub lti_line_item_id: i64,
    pub user_lti_id: Option<String>,
    pub result_score: Option<f64>,
    pub result_maximum: Option<f64>,
    pub comment: Option<String>,
    /// jsonb as text
    pub extensions: Option<String>,
}

const RESULT_COLUMNS: &str = "r.id, r.lti_line_item_id, u.lti_id AS user_lti_id, r.result_score, r.result_maximum, r.comment,
    r.extensions::text AS extensions FROM public.lti_results r LEFT JOIN public.users u ON u.id = r.user_id";

/// `Lti::Result.active.where(line_item:)`, `ORDER BY id` (`Api.paginate`).
pub async fn results(pool: &PgPool, line_item_id: i64) -> Result<Vec<ResultRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {RESULT_COLUMNS} WHERE r.lti_line_item_id = $1 AND r.workflow_state = 'active' ORDER BY r.id ASC"
    ))
    .bind(line_item_id)
    .fetch_all(pool)
    .await
}

/// `Lti::Result.active.find(id)`
pub async fn active_result(pool: &PgPool, id: i64) -> Result<Option<ResultRow>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {RESULT_COLUMNS} WHERE r.id = $1 AND r.workflow_state = 'active'"))
        .bind(id)
        .fetch_optional(pool)
        .await
}
