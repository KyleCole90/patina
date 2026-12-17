//! Rows behind the LTI API controllers Rust ports in wave 18:
//! `Lti::ResourceLinksController`, `Lti::DeploymentsController`,
//! `Lti::ContextControlsController` and `Lti::RegistrationsController`.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool, Row};

/// An `lti_resource_links` row, every column (`api_json` renders them all).
#[derive(Clone, Debug, FromRow)]
pub struct ResourceLinkRow {
    pub id: i64,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub context_external_tool_id: i64,
    pub workflow_state: String,
    pub root_account_id: i64,
    pub context_id: i64,
    pub context_type: String,
    /// jsonb as text
    pub custom: Option<String>,
    pub lookup_uuid: String,
    pub resource_link_uuid: String,
    pub url: Option<String>,
    pub lti_1_1_id: Option<String>,
    pub title: Option<String>,
}

const LINK_COLS: &str = "l.id, l.created_at, l.updated_at, l.context_external_tool_id, l.workflow_state,
    l.root_account_id, l.context_id, l.context_type, l.custom::text AS custom, l.lookup_uuid::text AS lookup_uuid,
    l.resource_link_uuid::text AS resource_link_uuid, l.url, l.lti_1_1_id, l.title";

/// `where(context: [course, course.assignments])`: the course's own rows
/// and its `Assignment`-typed assignments' (any workflow state).
const IN_COURSE: &str = "(l.context_type = 'Course' AND l.context_id = $1
    OR l.context_type = 'Assignment' AND l.context_id IN
       (SELECT a.id FROM public.assignments a WHERE a.type = 'Assignment' AND a.context_id = $1 AND a.context_type = 'Course'))";

/// `Lti::ResourceLinksController#base_scope` ordered by the
/// `SimpleBookmarker(:created_at, :id)`, after `after` (exclusive), `limit` rows.
pub async fn course_links_page(
    pool: &PgPool,
    course_id: i64,
    include_deleted: bool,
    after: Option<(NaiveDateTime, i64)>,
    limit: i64,
) -> Result<Vec<ResourceLinkRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {LINK_COLS} FROM public.lti_resource_links l WHERE {IN_COURSE}
           AND ($2 OR l.workflow_state = 'active')
           AND ($3::timestamp IS NULL OR ((l.created_at > $3 OR l.created_at = $3 AND l.id > $4) AND l.created_at >= $3))
         ORDER BY l.created_at, l.id LIMIT $5"
    );
    sqlx::query_as(&sql)
        .bind(course_id)
        .bind(include_deleted)
        .bind(after.map(|a| a.0))
        .bind(after.map_or(0, |a| a.1))
        .bind(limit)
        .fetch_all(pool)
        .await
}

/// How `#resource_link` finds the `:id` param.
pub enum LinkKey<'a> {
    Id(i64),
    LookupUuid(&'a str),
    ResourceLinkUuid(&'a str),
}

/// `base_scope.find(id)` / `find_by!(lookup_uuid:)` / `find_by!(resource_link_uuid:)`.
/// A uuid that isn't one finds nothing (Postgres would raise on the cast).
pub async fn course_link(
    pool: &PgPool,
    course_id: i64,
    include_deleted: bool,
    key: &LinkKey<'_>,
) -> Result<Option<ResourceLinkRow>, sqlx::Error> {
    let (cond, text, id) = match key {
        LinkKey::Id(id) => ("l.id = $4", "", *id),
        LinkKey::LookupUuid(u) => ("l.lookup_uuid::text = $3", *u, 0),
        LinkKey::ResourceLinkUuid(u) => ("l.resource_link_uuid::text = $3", *u, 0),
    };
    let sql = format!(
        "SELECT {LINK_COLS} FROM public.lti_resource_links l WHERE {IN_COURSE}
           AND ($2 OR l.workflow_state = 'active') AND {cond} AND $3::text IS NOT NULL AND $4::bigint IS NOT NULL
         LIMIT 1"
    );
    sqlx::query_as(&sql)
        .bind(course_id)
        .bind(include_deleted)
        .bind(text)
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// An HTML launch looks only in its own context, excluding assignment links.
pub async fn launch_link(
    pool: &PgPool,
    kind: &str,
    id: i64,
    by_resource_id: bool,
    uuid: &str,
) -> Result<Option<ResourceLinkRow>, sqlx::Error> {
    let column = if by_resource_id { "resource_link_uuid" } else { "lookup_uuid" };
    let sql = format!(
        "SELECT {LINK_COLS} FROM public.lti_resource_links l
         WHERE l.context_type = $1 AND l.context_id = $2 AND l.workflow_state = 'active'
           AND l.{column} = $3::uuid LIMIT 1"
    );
    sqlx::query_as(&sql).bind(kind).bind(id).bind(uuid).fetch_optional(pool).await
}

/// `link_id_to_module_item_id`: `[associated_asset_id, id]` of the course's
/// module item tags on resource links, in `position, id` order.
pub async fn link_module_items(pool: &PgPool, course_id: i64, include_deleted: bool) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT t.associated_asset_id, t.id FROM public.content_tags t
         WHERE t.context_id = $1 AND t.context_type = 'Course' AND t.tag_type = 'context_module'
           AND (t.context_type = 'Course' AND t.context_id = $1
             OR t.context_type = 'Assignment' AND t.context_id IN
                (SELECT a.id FROM public.assignments a WHERE a.type = 'Assignment' AND a.context_id = $1 AND a.context_type = 'Course'))
           AND ($2 OR t.workflow_state = 'active')
           AND t.associated_asset_type = 'Lti::ResourceLink' AND t.associated_asset_id IS NOT NULL
         ORDER BY t.position, t.id",
    )
    .bind(course_id)
    .bind(include_deleted)
    .fetch_all(pool)
    .await
}

/// `collaboration_lookup_uuids`: the course's external tool collaborations'
/// `resource_link_lookup_uuid`s.
pub async fn collaboration_lookup_uuids(pool: &PgPool, course_id: i64, include_deleted: bool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT c.resource_link_lookup_uuid::text FROM public.collaborations c
         WHERE c.type = 'ExternalToolCollaboration' AND c.context_type = 'Course' AND c.context_id = $1
           AND ($2 OR c.workflow_state <> 'deleted') AND c.resource_link_lookup_uuid IS NOT NULL",
    )
    .bind(course_id)
    .bind(include_deleted)
    .fetch_all(pool)
    .await
}

/// An assignment's course, for `course_assignment_url`.
pub async fn assignment_course_id(pool: &PgPool, assignment_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT context_id FROM public.assignments WHERE id = $1 AND context_type = 'Course'")
        .bind(assignment_id)
        .fetch_optional(pool)
        .await
}

/// One new link (`context.lti_resource_links.create!` or a bulk
/// `insert_all` row).
pub struct NewLink<'a> {
    pub tool_id: i64,
    pub root_account_id: i64,
    pub url: Option<&'a str>,
    pub title: Option<&'a str>,
    /// jsonb text
    pub custom: Option<&'a str>,
}

/// Inserts course links in order, all stamped `now`; returns their ids.
pub async fn insert_course_links(pool: &PgPool, course_id: i64, links: &[NewLink<'_>], now: NaiveDateTime) -> Result<Vec<i64>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let mut ids = Vec::with_capacity(links.len());
    for l in links {
        let id = insert_course_link_in(&mut tx, course_id, l, None, now).await?;
        ids.push(id);
    }
    tx.commit().await?;
    Ok(ids)
}

/// A link created as part of the caller's transaction (including module item creation).
pub async fn insert_course_link_in(
    conn: &mut sqlx::PgConnection,
    course_id: i64,
    l: &NewLink<'_>,
    lookup_uuid: Option<&str>,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    insert_context_link_in(conn, "Course", course_id, l, lookup_uuid, None, now).await
}

pub async fn insert_context_link_in(
    conn: &mut sqlx::PgConnection,
    context_type: &str,
    context_id: i64,
    l: &NewLink<'_>,
    lookup_uuid: Option<&str>,
    legacy_id: Option<&str>,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
            "INSERT INTO lti_resource_links
               (created_at, updated_at, context_external_tool_id, workflow_state, root_account_id,
                context_id, context_type, custom, lookup_uuid, resource_link_uuid, url, title, lti_1_1_id)
             VALUES ($1, $1, $2, 'active', $3, $4, $9, $5::jsonb, COALESCE($8::uuid, gen_random_uuid()), gen_random_uuid(), $6, $7, $10)
             RETURNING id",
        )
        .bind(now)
        .bind(l.tool_id)
        .bind(l.root_account_id)
        .bind(context_id)
        .bind(l.custom)
        .bind(l.url)
        .bind(l.title)
        .bind(lookup_uuid)
        .bind(context_type)
        .bind(legacy_id)
        .fetch_one(conn)
        .await
}

/// Rows by id, in id order.
pub async fn links_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<ResourceLinkRow>, sqlx::Error> {
    let sql = format!("SELECT {LINK_COLS} FROM public.lti_resource_links l WHERE l.id = ANY($1) ORDER BY l.id");
    sqlx::query_as(&sql).bind(ids).fetch_all(pool).await
}

/// `resource_link.update!(url:, context_external_tool_id:, custom:)`:
/// `None` leaves a column alone (AR only writes changed columns).
pub async fn update_link(
    pool: &PgPool,
    id: i64,
    url: Option<Option<&str>>,
    tool_id: Option<i64>,
    custom: Option<Option<&str>>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query(
        "UPDATE lti_resource_links SET
           url = CASE WHEN $2 THEN $3 ELSE url END,
           context_external_tool_id = COALESCE($4, context_external_tool_id),
           custom = CASE WHEN $5 THEN $6::jsonb ELSE custom END,
           updated_at = $7
         WHERE id = $1",
    )
    .bind(scope.stored(id)?)
    .bind(url.is_some())
    .bind(url.flatten())
    .bind(scope.stored_opt(tool_id)?)
    .bind(custom.is_some())
    .bind(custom.flatten())
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// ResourceLink#destroy! runs dependent destroys on line items and their
/// results. SoftDeletable skips already deleted parents and their children.
/// Results disable record_timestamps.
pub async fn delete_link(pool: &PgPool, id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query(
        "UPDATE lti_results r SET workflow_state = 'deleted'
         FROM lti_line_items i
         WHERE i.lti_resource_link_id = $1 AND i.workflow_state <> 'deleted'
           AND r.lti_line_item_id = i.id AND r.workflow_state <> 'deleted'",
    )
    .bind(scope.stored(id)?)
    .execute(&mut *scope.tx)
    .await?;
    sqlx::query(
        "UPDATE lti_line_items SET workflow_state = 'deleted', updated_at = $2
         WHERE lti_resource_link_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(scope.stored(id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    sqlx::query("UPDATE lti_resource_links SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await
}

/// An `lti_registrations` row's columns the ported actions read.
#[derive(Clone, Debug, FromRow)]
pub struct RegistrationRow {
    pub id: i64,
    pub account_id: i64,
    pub root_account_id: Option<i64>,
    pub workflow_state: String,
    pub template_registration_id: Option<i64>,
}

pub async fn find_registration(pool: &PgPool, id: i64) -> Result<Option<RegistrationRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, account_id, root_account_id, workflow_state, template_registration_id
         FROM public.lti_registrations WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// A deployment (`context_external_tools` row) with what
/// `lti_deployment_json` reads.
#[derive(Clone, Debug, FromRow)]
pub struct DeploymentRow {
    pub id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub lti_registration_id: Option<i64>,
    pub app_id: Option<i64>,
    pub workflow_state: String,
    pub root_account_id: i64,
    /// `context.name`
    pub context_name: Option<String>,
    /// `context.root_account?`: a local `root_account_id` of 0
    pub context_is_root: bool,
}

const DEPLOYMENT_COLS: &str = "t.id, t.context_id, t.context_type, t.lti_registration_id, t.app_id, t.workflow_state,
    t.root_account_id,
    CASE t.context_type WHEN 'Account' THEN (SELECT a.name FROM public.accounts a WHERE a.id = t.context_id)
                        ELSE (SELECT c.name FROM public.courses c WHERE c.id = t.context_id) END AS context_name,
    (t.context_type = 'Account' AND EXISTS (SELECT 1 FROM public.accounts a WHERE a.id = t.context_id AND a.root_account_id % 10000000000000 = 0)) AS context_is_root";

/// `ContextExternalTool.for_lti_registration(reg, root)` column: `app_id`
/// under `lti_registrations_templates`, else `lti_registration_id`.
fn reg_col(templates: bool) -> &'static str {
    if templates { "app_id" } else { "lti_registration_id" }
}

/// `ContextExternalTool.active.for_lti_registration(...)` by id, after `after`.
pub async fn active_deployments_page(
    pool: &PgPool,
    registration_id: i64,
    templates: bool,
    after: Option<i64>,
    limit: i64,
) -> Result<Vec<DeploymentRow>, sqlx::Error> {
    let col = reg_col(templates);
    let sql = format!(
        "SELECT {DEPLOYMENT_COLS} FROM public.context_external_tools t
         WHERE t.workflow_state NOT IN ('deleted', 'disabled') AND t.{col} = $1
           AND ($2::bigint IS NULL OR (t.id > $2 AND t.id >= $2))
         ORDER BY t.id LIMIT $3"
    );
    sqlx::query_as(&sql).bind(registration_id).bind(after).bind(limit).fetch_all(pool).await
}

/// `for_lti_registration(reg, root).find_by(id:, root_account_id:)` (any state).
pub async fn registration_deployment(
    pool: &PgPool,
    registration_id: i64,
    templates: bool,
    id: i64,
    root_account_id: i64,
) -> Result<Option<DeploymentRow>, sqlx::Error> {
    let col = reg_col(templates);
    let sql = format!(
        "SELECT {DEPLOYMENT_COLS} FROM public.context_external_tools t
         WHERE t.{col} = $1 AND t.id = $2 AND t.root_account_id = $3 LIMIT 1"
    );
    sqlx::query_as(&sql).bind(registration_id).bind(id).bind(root_account_id).fetch_optional(pool).await
}

pub async fn deployments_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<DeploymentRow>, sqlx::Error> {
    let sql = format!("SELECT {DEPLOYMENT_COLS} FROM public.context_external_tools t WHERE t.id = ANY($1)");
    sqlx::query_as(&sql).bind(ids).fetch_all(pool).await
}

/// An `lti_context_controls` row.
#[derive(Clone, Debug, FromRow)]
pub struct ControlRow {
    pub id: i64,
    pub available: bool,
    pub path: String,
    pub deployment_id: i64,
    pub registration_id: i64,
    pub account_id: Option<i64>,
    pub course_id: Option<i64>,
    pub created_by_id: Option<i64>,
    pub updated_by_id: Option<i64>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub root_account_id: i64,
    pub app_id: Option<i64>,
}

const CONTROL_COLS: &str = "c.id, c.available, c.path, c.deployment_id, c.registration_id, c.account_id, c.course_id,
    c.created_by_id, c.updated_by_id, c.workflow_state, c.created_at, c.updated_at, c.root_account_id, c.app_id";

/// `deployment.context_controls.active` by id, after `after`.
pub async fn deployment_controls_page(
    pool: &PgPool,
    deployment_id: i64,
    after: Option<i64>,
    limit: i64,
) -> Result<Vec<ControlRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {CONTROL_COLS} FROM public.lti_context_controls c
         WHERE c.deployment_id = $1 AND c.workflow_state NOT IN ('deleted', 'deleted_with_context')
           AND ($2::bigint IS NULL OR (c.id > $2 AND c.id >= $2))
         ORDER BY c.id LIMIT $3"
    );
    sqlx::query_as(&sql).bind(deployment_id).bind(after).bind(limit).fetch_all(pool).await
}

/// `ContextControlsController#index`'s scope: active controls of the
/// registration in `root`, on deployments that aren't deleted, in the
/// bookmarker's order, after `after` = (deployment sort, deployment id,
/// ordered path).
pub async fn registration_controls_page(
    pool: &PgPool,
    registration_id: i64,
    templates: bool,
    root_account_id: i64,
    after: Option<(i32, i64, &str)>,
    limit: i64,
) -> Result<Vec<ControlRow>, sqlx::Error> {
    let col = if templates { "app_id" } else { "registration_id" };
    let sort = "CASE WHEN t.context_type = 'Account' AND t.context_id = c.root_account_id THEN 0
                     WHEN t.context_type = 'Account' THEN 1 ELSE 2 END";
    let ordered = "REPLACE(REPLACE(c.path, 'a', '1'), 'c', '0')";
    let sql = format!(
        "SELECT {CONTROL_COLS} FROM public.lti_context_controls c
         JOIN public.context_external_tools t ON t.id = c.deployment_id
         WHERE c.workflow_state NOT IN ('deleted', 'deleted_with_context') AND c.{col} = $1
           AND c.root_account_id = $2 AND t.workflow_state <> 'deleted'
           AND ($3::int IS NULL OR ({sort}) > $3 OR ({sort}) = $3 AND c.deployment_id > $4
                OR ({sort}) = $3 AND c.deployment_id = $4 AND {ordered} > $5)
         ORDER BY {sort}, c.deployment_id, {ordered}, c.path LIMIT $6"
    );
    sqlx::query_as(&sql)
        .bind(registration_id)
        .bind(root_account_id)
        .bind(after.map(|a| a.0))
        .bind(after.map_or(0, |a| a.1))
        .bind(after.map_or("", |a| a.2))
        .bind(limit)
        .fetch_all(pool)
        .await
}

/// `Lti::ContextControl.active.for_registration(reg, root).find_by(id:, root_account_id:)`.
pub async fn registration_control(
    pool: &PgPool,
    registration_id: i64,
    templates: bool,
    id: i64,
    root_account_id: i64,
) -> Result<Option<ControlRow>, sqlx::Error> {
    let col = if templates { "app_id" } else { "registration_id" };
    let sql = format!(
        "SELECT {CONTROL_COLS} FROM public.lti_context_controls c
         WHERE c.workflow_state NOT IN ('deleted', 'deleted_with_context') AND c.{col} = $1
           AND c.id = $2 AND c.root_account_id = $3 LIMIT 1"
    );
    sqlx::query_as(&sql).bind(registration_id).bind(id).bind(root_account_id).fetch_optional(pool).await
}

pub async fn controls_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<ControlRow>, sqlx::Error> {
    let sql = format!("SELECT {CONTROL_COLS} FROM public.lti_context_controls c WHERE c.id = ANY($1) ORDER BY c.id");
    sqlx::query_as(&sql).bind(ids).fetch_all(pool).await
}

/// `Lti::ContextControl.where(id: ids)`, in the order Postgres returns
/// them (callers group by first appearance, as Rails does).
pub async fn controls_by_ids_unordered(pool: &PgPool, ids: &[i64]) -> Result<Vec<ControlRow>, sqlx::Error> {
    let sql = format!("SELECT {CONTROL_COLS} FROM public.lti_context_controls c WHERE c.id = ANY($1)");
    sqlx::query_as(&sql).bind(ids).fetch_all(pool).await
}

/// `Account.partitioned_sub_account_ids_recursive(ids)`: each account's
/// active descendants (through active accounts).
pub async fn sub_account_ids_by_parent(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "WITH RECURSIVE t AS (
           SELECT a.id, a.parent_account_id, a.parent_account_id AS original FROM public.accounts a
           WHERE a.workflow_state <> 'deleted' AND a.parent_account_id = ANY($1)
           UNION
           SELECT a.id, a.parent_account_id, t.original FROM public.accounts a
           JOIN t ON a.parent_account_id = t.id WHERE a.workflow_state <> 'deleted'
         )
         SELECT original, id FROM t",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `Course.active.where(account_id: ids).group(:account_id).count`.
pub async fn active_course_counts(pool: &PgPool, account_ids: &[i64]) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT account_id, COUNT(*) FROM public.courses
         WHERE workflow_state <> 'deleted' AND account_id = ANY($1) GROUP BY account_id",
    )
    .bind(account_ids)
    .fetch_all(pool)
    .await
}

/// `[deployment_id, path]` of active controls on `deployment_ids`.
pub async fn active_control_paths(pool: &PgPool, deployment_ids: &[i64]) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT deployment_id, path FROM public.lti_context_controls
         WHERE deployment_id = ANY($1) AND workflow_state NOT IN ('deleted', 'deleted_with_context')",
    )
    .bind(deployment_ids)
    .fetch_all(pool)
    .await
}

/// `Account.multi_account_chain_ids(ids)` with each account's name.
pub async fn account_chain_names(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "WITH RECURSIVE t AS (
           SELECT * FROM public.accounts WHERE id = ANY($1)
           UNION
           SELECT accounts.* FROM public.accounts JOIN t ON accounts.id = t.parent_account_id
         )
         SELECT id, name FROM t",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `[id, account_id, name]` of courses.
pub async fn course_accounts_names(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as("SELECT id, account_id, name FROM public.courses WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

pub async fn user_exists(pool: &PgPool, id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM public.users WHERE id = $1)").bind(id).fetch_one(pool).await
}

/// `Some(name)` for an existing account.
pub async fn account_name(pool: &PgPool, id: i64) -> Result<Option<Option<String>>, sqlx::Error> {
    sqlx::query_scalar("SELECT name FROM public.accounts WHERE id = $1").bind(id).fetch_optional(pool).await
}

/// `control.update!(available:)`.
pub async fn set_control_available(pool: &PgPool, id: i64, available: Option<bool>, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE lti_context_controls SET available = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(available)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `control.destroy` (soft) and `soft_delete_child_controls`: the active
/// controls under its path on the same deployment and registration column.
pub async fn delete_control(pool: &PgPool, c: &ControlRow, templates: bool, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, c.id).await?;
    sqlx::query("UPDATE lti_context_controls SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1")
        .bind(scope.stored(c.id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    let (col, reg) = if templates { ("app_id", c.app_id) } else { ("registration_id", Some(c.registration_id)) };
    let sql = format!(
        "UPDATE lti_context_controls SET workflow_state = 'deleted', updated_at = $1, updated_by_id = $2
         WHERE workflow_state NOT IN ('deleted', 'deleted_with_context') AND path LIKE $3 || '%'
           AND deployment_id = $4 AND {col} IS NOT DISTINCT FROM $5 AND id <> $6"
    );
    sqlx::query(&sql)
        .bind(now)
        .bind(scope.stored_opt(c.updated_by_id)?)
        .bind(&c.path)
        .bind(scope.stored(c.deployment_id)?)
        .bind(reg)
        .bind(scope.stored(c.id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await
}

/// One `Lti::RegistrationHistoryEntry.create!` of `control_edit` (jsonb as text).
pub struct NewHistoryEntry<'a> {
    pub root_account_id: i64,
    pub lti_registration_id: i64,
    pub app_id: Option<i64>,
    pub created_by_id: Option<i64>,
    pub update_type: &'a str,
    pub comment: Option<&'a str>,
    pub diff: &'a str,
    pub old_context_controls: Option<&'a str>,
    pub new_context_controls: Option<&'a str>,
    pub old_configuration: Option<&'a str>,
    pub new_configuration: Option<&'a str>,
}

pub async fn insert_history_entry(pool: &PgPool, h: &NewHistoryEntry<'_>, now: NaiveDateTime) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, h.root_account_id).await?;
    let __res = {
    sqlx::query_scalar(
        "INSERT INTO lti_registration_history_entries
           (root_account_id, lti_registration_id, created_by_id, diff, update_type, comment, created_at, updated_at,
            old_configuration, new_configuration, old_context_controls, new_context_controls, app_id)
         VALUES ($1, $2, $3, $4::jsonb, $5, $6, $7, $7, $8::jsonb, $9::jsonb, $10::jsonb, $11::jsonb, $12)
         RETURNING id",
    )
    .bind(scope.stored(h.root_account_id)?)
    .bind(scope.stored(h.lti_registration_id)?)
    .bind(scope.stored_opt(h.created_by_id)?)
    .bind(h.diff)
    .bind(h.update_type)
    .bind(h.comment)
    .bind(now)
    .bind(h.old_configuration)
    .bind(h.new_configuration)
    .bind(h.old_context_controls)
    .bind(h.new_context_controls)
    .bind(scope.stored_opt(h.app_id)?)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    let __res = scope.returned(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Whether a tool has a `course_navigation`, `account_navigation` or
/// `user_navigation` placement (`uses_cached_placements?`).
pub async fn tool_uses_cached_placements(pool: &PgPool, tool_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.context_external_tool_placements
         WHERE context_external_tool_id = $1 AND placement_type IN ('course_navigation', 'account_navigation', 'user_navigation'))",
    )
    .bind(tool_id)
    .fetch_one(pool)
    .await
}

/// The registration's owning account's `root_account_id` and whether that
/// owner is Site Admin's (for `sync_app_id`).
pub async fn registration_owner_root(pool: &PgPool, registration_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT account_id FROM public.lti_registrations WHERE id = $1")
        .bind(registration_id)
        .fetch_optional(pool)
        .await
}

/// An `lti_registrations` row as `lti_registration_json` reads it.
#[derive(Clone, Debug, FromRow)]
pub struct RegistrationFull {
    pub id: i64,
    pub internal_service: bool,
    pub account_id: i64,
    pub root_account_id: i64,
    pub created_by_id: Option<i64>,
    pub updated_by_id: Option<i64>,
    pub name: String,
    pub admin_nickname: Option<String>,
    pub vendor: Option<String>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub description: Option<String>,
    pub template_registration_id: Option<i64>,
    pub lock_deploying: bool,
    /// the creator's and updater's `name`, for the list sorts
    pub created_by_name: Option<String>,
    pub updated_by_name: Option<String>,
}

const REG_FULL_COLS: &str = "r.id, r.internal_service, r.account_id, r.root_account_id, r.created_by_id, r.updated_by_id,
    r.name, r.admin_nickname, r.vendor, r.workflow_state, r.created_at, r.updated_at, r.description,
    r.template_registration_id, r.lock_deploying,
    (SELECT u.name FROM public.users u WHERE u.id = r.created_by_id) AS created_by_name,
    (SELECT u.name FROM public.users u WHERE u.id = r.updated_by_id) AS updated_by_name";

/// `Lti::Registration.active.find(id)`.
pub async fn active_registration_full(pool: &PgPool, id: i64) -> Result<Option<RegistrationFull>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {REG_FULL_COLS} FROM public.lti_registrations r WHERE r.id = $1 AND r.workflow_state <> 'deleted'"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `Lti::Registration.active.where(account:)`, in table order (matching Rails
/// without an extra `ORDER BY`); `template_registration_id IS NULL` unless `with_copies`.
pub async fn account_registrations_full(pool: &PgPool, account_id: i64, with_copies: bool) -> Result<Vec<RegistrationFull>, sqlx::Error> {
    let copies = if with_copies { "" } else { " AND r.template_registration_id IS NULL" };
    sqlx::query_as(&format!(
        "SELECT {REG_FULL_COLS} FROM public.lti_registrations r
         WHERE r.account_id = $1 AND r.workflow_state <> 'deleted'{copies}"
    ))
    .bind(account_id)
    .fetch_all(pool)
    .await
}

/// Ids of `lti_registration_account_bindings` in `account_id` for
/// registrations not in `exclude`, `on` or (`not_deleted`) any but `deleted`.
pub async fn inherited_binding_registration_ids(
    pool: &PgPool,
    account_id: i64,
    exclude: &[i64],
    not_deleted: bool,
) -> Result<Vec<i64>, sqlx::Error> {
    let state = if not_deleted { "b.workflow_state <> 'deleted'" } else { "b.workflow_state = 'on'" };
    sqlx::query_scalar(&format!(
        "SELECT DISTINCT b.registration_id FROM public.lti_registration_account_bindings b
         WHERE b.account_id = $1 AND NOT (b.registration_id = ANY($2)) AND {state}"
    ))
    .bind(account_id)
    .bind(exclude)
    .fetch_all(pool)
    .await
}

/// Whether Site Admin forces any active registration of its own `on`.
pub async fn site_admin_forced_on(pool: &PgPool, site_admin: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.lti_registrations r
           JOIN public.lti_registration_account_bindings b ON b.registration_id = r.id
           WHERE r.account_id = $1 AND r.workflow_state <> 'deleted' AND b.workflow_state = 'on' AND b.account_id = $1)",
    )
    .bind(site_admin)
    .fetch_one(pool)
    .await
}

/// The ids of a registration's `has_one` rows: developer keys, IMS
/// registrations and manual configurations. Rails reads one unordered row
/// per association even if older data has duplicates.
#[derive(Clone, Debug, Default)]
pub struct RegistrationParts {
    pub developer_keys: Vec<i64>,
    pub ims: Vec<(i64, Option<String>, i64, Option<bool>)>,
    pub manual: Vec<i64>,
}

pub async fn registration_parts(pool: &PgPool, id: i64) -> Result<RegistrationParts, sqlx::Error> {
    let developer_keys = sqlx::query_scalar("SELECT id FROM public.developer_keys WHERE lti_registration_id = $1 LIMIT 1")
        .bind(id)
        .fetch_all(pool)
        .await?;
    let ims = sqlx::query_as(
        "SELECT id, registration_url, root_account_id,
           (lti_tool_configuration -> 'https://canvas.instructure.com/lti/disable_reinstall') = 'true'::jsonb
         FROM public.lti_ims_registrations WHERE lti_registration_id = $1 LIMIT 1",
    )
    .bind(id)
    .fetch_all(pool)
    .await?;
    let manual = sqlx::query_scalar("SELECT id FROM public.lti_tool_configurations WHERE lti_registration_id = $1 LIMIT 1")
        .bind(id)
        .fetch_all(pool)
        .await?;
    Ok(RegistrationParts { developer_keys, ims, manual })
}

/// An `lti_overlays` row, `data` as text (Postgres' key order).
#[derive(Clone, Debug, FromRow)]
pub struct OverlayRow {
    pub id: i64,
    pub registration_id: i64,
    pub account_id: i64,
    pub updated_by_id: Option<i64>,
    pub workflow_state: String,
    pub root_account_id: i64,
    pub data: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

/// `Lti::Overlay.where(registration:, account:)` (two at most).
pub async fn overlays_for(pool: &PgPool, registration_id: i64, account_id: i64) -> Result<Vec<OverlayRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, registration_id, account_id, updated_by_id, workflow_state, root_account_id, data::text AS data,
           created_at, updated_at
         FROM public.lti_overlays WHERE registration_id = $1 AND account_id = $2 LIMIT 2",
    )
    .bind(registration_id)
    .bind(account_id)
    .fetch_all(pool)
    .await
}

/// An `lti_registration_account_bindings` row.
#[derive(Clone, Debug, FromRow)]
pub struct BindingRow {
    pub id: i64,
    pub registration_id: i64,
    pub account_id: i64,
    pub created_by_id: Option<i64>,
    pub updated_by_id: Option<i64>,
    pub workflow_state: String,
    pub root_account_id: i64,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

/// `RegistrationAccountBinding.where(registration:, account:)`, `active`
/// (not `deleted`) when asked (two at most).
pub async fn bindings_for(pool: &PgPool, registration_id: i64, account_id: i64, active: bool) -> Result<Vec<BindingRow>, sqlx::Error> {
    let state = if active { " AND workflow_state <> 'deleted'" } else { "" };
    sqlx::query_as(&format!(
        "SELECT id, registration_id, account_id, created_by_id, updated_by_id, workflow_state, root_account_id,
           created_at, updated_at
         FROM public.lti_registration_account_bindings WHERE registration_id = $1 AND account_id = $2{state} LIMIT 2"
    ))
    .bind(registration_id)
    .bind(account_id)
    .fetch_all(pool)
    .await
}

/// A registration's two newest `lti_registration_update_requests`:
/// `(id, created_at, pending)`.
pub async fn latest_update_requests(pool: &PgPool, registration_id: i64) -> Result<Vec<(i64, NaiveDateTime, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, created_at, (accepted_at IS NULL AND rejected_at IS NULL)
         FROM public.lti_registration_update_requests WHERE lti_registration_id = $1
         ORDER BY created_at DESC LIMIT 2",
    )
    .bind(registration_id)
    .fetch_all(pool)
    .await
}

/// `DeveloperKey.find(id)` as `show_by_client_id` reads it:
/// `(lti_registration_id)`.
pub async fn developer_key_registration(pool: &PgPool, id: i64) -> Result<Option<Option<i64>>, sqlx::Error> {
    sqlx::query_scalar("SELECT lti_registration_id FROM public.developer_keys WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `Lti::ToolConfiguration.find_by(unified_tool_id:)`, else
/// `Lti::IMS::Registration.find_by(unified_tool_id:)`: the found row's
/// `lti_registration_id`, `None` when neither matches. `SELECT *` and
/// `LIMIT 1` as Rails, so duplicates resolve to the same row.
pub async fn utid_registration(pool: &PgPool, utid: &str) -> Result<Option<Option<i64>>, sqlx::Error> {
    for table in ["lti_tool_configurations", "lti_ims_registrations"] {
        let row = sqlx::query(&format!("SELECT * FROM public.{table} WHERE unified_tool_id = $1 LIMIT 1"))
            .bind(utid)
            .fetch_optional(pool)
            .await?;
        if let Some(row) = row {
            return Ok(Some(row.try_get("lti_registration_id")?));
        }
    }
    Ok(None)
}

/// An account's active registrations (local copies included) in the
/// database's exact query order for `ListRegistrationService#apply_database_sort`
/// (same joins, search `WHERE`, and `ORDER BY` as Rails so ties match Postgres heap order).
pub async fn registration_ids_ordered(
    pool: &PgPool,
    account_id: i64,
    sort: &str,
    desc: bool,
    dr_update: bool,
    terms: Option<&[String]>,
) -> Result<Vec<i64>, sqlx::Error> {
    let dir = if desc { "DESC" } else { "ASC" };
    let mut sql = String::from("SELECT r.id FROM public.lti_registrations r");
    match sort {
        "installed_by" => {
            sql.push_str(" LEFT OUTER JOIN public.users AS created_by_users ON created_by_users.id = r.created_by_id");
        }
        "updated_by" => {
            sql.push_str(" LEFT OUTER JOIN public.users AS updated_by_users ON updated_by_users.id = r.updated_by_id");
        }
        "status" if dr_update => {
            sql.push_str(
                " LEFT OUTER JOIN (SELECT DISTINCT ON (lti_registration_id) lti_registration_id, id, accepted_at, rejected_at \
                 FROM public.lti_registration_update_requests ORDER BY lti_registration_id, created_at DESC) AS pending_updates \
                 ON pending_updates.lti_registration_id = r.id",
            );
        }
        _ => {}
    }
    sql.push_str(" WHERE r.workflow_state <> 'deleted' AND r.account_id = $1");
    let mut patterns: Vec<String> = Vec::new();
    if let Some(ts) = terms {
        for t in ts {
            let escaped = t.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
            patterns.push(format!("%{escaped}%"));
            let idx = patterns.len() + 1;
            sql.push_str(&format!(
                " AND (LOWER(r.name) LIKE ${idx} OR LOWER(r.admin_nickname) LIKE ${idx} OR LOWER(r.vendor) LIKE ${idx})"
            ));
        }
    }
    match sort {
        "lti_version" => {}
        "status" if dr_update => {
            sql.push_str(&format!(
                " ORDER BY CASE WHEN pending_updates.id IS NOT NULL AND pending_updates.accepted_at IS NULL \
                 AND pending_updates.rejected_at IS NULL THEN 1 ELSE 0 END {dir}"
            ));
        }
        "name" => sql.push_str(&format!(" ORDER BY LOWER(r.name) {dir}")),
        "nickname" => sql.push_str(&format!(" ORDER BY LOWER(COALESCE(r.admin_nickname, '')) {dir}")),
        "updated" => sql.push_str(&format!(" ORDER BY r.updated_at {dir}")),
        "installed_by" => sql.push_str(&format!(" ORDER BY LOWER(created_by_users.name) {dir} NULLS FIRST")),
        "updated_by" => sql.push_str(&format!(" ORDER BY LOWER(updated_by_users.name) {dir} NULLS FIRST")),
        "on" => sql.push_str(&format!(" ORDER BY r.workflow_state {dir}")),
        _ => sql.push_str(&format!(" ORDER BY r.created_at {dir}")),
    }
    let mut q = sqlx::query_scalar(&sql).bind(account_id);
    for p in &patterns {
        q = q.bind(p);
    }
    q.fetch_all(pool).await
}

/// `Lti::Overlay.where(account:, registration: ids)`.
pub async fn overlays_for_list(pool: &PgPool, account_id: i64, ids: &[i64]) -> Result<Vec<OverlayRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, registration_id, account_id, updated_by_id, workflow_state, root_account_id, data::text AS data,
           created_at, updated_at
         FROM public.lti_overlays WHERE account_id = $1 AND registration_id = ANY($2)",
    )
    .bind(account_id)
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `Lti::RegistrationAccountBinding.active.where(account:, registration: ids)`.
pub async fn bindings_for_list(pool: &PgPool, account_id: i64, ids: &[i64]) -> Result<Vec<BindingRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, registration_id, account_id, created_by_id, updated_by_id, workflow_state, root_account_id,
           created_at, updated_at
         FROM public.lti_registration_account_bindings
         WHERE account_id = $1 AND registration_id = ANY($2) AND workflow_state <> 'deleted'",
    )
    .bind(account_id)
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `template.local_copies.active.find_by(account:)`'s id.
pub async fn local_copy(pool: &PgPool, template_id: i64, account_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.lti_registrations
         WHERE template_registration_id = $1 AND account_id = $2 AND workflow_state <> 'deleted' LIMIT 1",
    )
    .bind(template_id)
    .bind(account_id)
    .fetch_optional(pool)
    .await
}

/// `Account.sub_account_ids_recursive(id)`: active descendants.
pub async fn sub_account_ids_recursive(pool: &PgPool, id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE t AS (
           SELECT id FROM public.accounts WHERE workflow_state <> 'deleted' AND parent_account_id = $1
           UNION
           SELECT a.id FROM public.accounts a JOIN t ON a.parent_account_id = t.id WHERE a.workflow_state <> 'deleted'
         ) SELECT id FROM t",
    )
    .bind(id)
    .fetch_all(pool)
    .await
}

/// The filters of `Lti::RegistrationsController#context_search`.
pub struct ContextSearch<'a> {
    pub deployment_context: i64,
    pub within: &'a [i64],
    pub only_children_of: Option<i64>,
    /// `%term%` for ILIKE
    pub pattern: Option<String>,
    pub id: Option<i64>,
}

/// An account hit: `(id, name, sis_source_id, parent_account_id)`.
pub type AccountHit = (i64, Option<String>, Option<String>, Option<i64>);
/// A course hit: `(id, name, sis_source_id, course_code, account_id)`.
pub type CourseHit = (i64, Option<String>, Option<String>, Option<String>, i64);

/// The account scope ordered by name: `limit` rows.
pub async fn context_search_accounts(pool: &PgPool, s: &ContextSearch<'_>, limit: i64) -> Result<Vec<AccountHit>, sqlx::Error> {
    let mut main = "workflow_state <> 'deleted' AND id = ANY($1)".to_string();
    if s.only_children_of.is_some() {
        main.push_str(" AND parent_account_id = $2");
    }
    if s.pattern.is_some() {
        main.push_str(" AND (name ILIKE $3 OR sis_source_id ILIKE $3)");
    }
    let mut cond = format!("({main})");
    if s.id.is_some() {
        cond.push_str(" OR (workflow_state <> 'deleted' AND id = $4)");
    }
    sqlx::query_as(&format!(
        "SELECT id, name, sis_source_id, parent_account_id FROM public.accounts WHERE {cond} ORDER BY name LIMIT $5"
    ))
    .bind(s.within)
    .bind(s.only_children_of)
    .bind(s.pattern.as_deref())
    .bind(s.id)
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// The course scope ordered by name: `limit` rows.
pub async fn context_search_courses(pool: &PgPool, s: &ContextSearch<'_>, limit: i64) -> Result<Vec<CourseHit>, sqlx::Error> {
    let mut main = match s.only_children_of {
        Some(_) => "workflow_state <> 'deleted' AND account_id = $2".to_string(),
        None => "((workflow_state <> 'deleted' AND account_id IN (SELECT id FROM public.accounts WHERE workflow_state <> 'deleted' AND id = ANY($1)))
                  OR (workflow_state <> 'deleted' AND account_id = $6))"
            .to_string(),
    };
    if s.pattern.is_some() {
        main = format!("({main}) AND (name ILIKE $3 OR sis_source_id ILIKE $3 OR course_code ILIKE $3)");
    }
    let mut cond = format!("({main})");
    if s.id.is_some() {
        cond.push_str(" OR (workflow_state <> 'deleted' AND id = $4)");
    }
    sqlx::query_as(&format!(
        "SELECT id, name, sis_source_id, course_code, account_id FROM public.courses WHERE {cond} ORDER BY name LIMIT $5"
    ))
    .bind(s.within)
    .bind(s.only_children_of)
    .bind(s.pattern.as_deref())
    .bind(s.id)
    .bind(limit)
    .bind(s.deployment_context)
    .fetch_all(pool)
    .await
}

/// `Account.account_chain_ids_for_multiple_accounts(ids)`: each id's
/// chain, itself first, then names of every account on the chains.
pub async fn account_chains(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, i64, i32, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "WITH RECURSIVE c AS (
           SELECT id, parent_account_id, id AS original_account_id, 0 AS level FROM public.accounts WHERE id = ANY($1)
           UNION
           SELECT a.id, a.parent_account_id, c.original_account_id, c.level + 1
           FROM public.accounts a JOIN c ON a.id = c.parent_account_id
         )
         SELECT c.original_account_id, c.id, c.level, a.name FROM c JOIN public.accounts a ON a.id = c.id
         ORDER BY c.original_account_id, c.level",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `forced_on_in_site_admin`: `Lti::Registration.active.joins(:lti_registration_account_bindings)
/// .where(account: Account.site_admin).where(bindings: {workflow_state: "on", account_id: site_admin})`.
pub async fn site_admin_forced_on_registrations(pool: &PgPool, site_admin: i64) -> Result<Vec<RegistrationFull>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {REG_FULL_COLS} FROM public.lti_registrations r
         INNER JOIN public.lti_registration_account_bindings b ON b.registration_id = r.id
         WHERE r.workflow_state <> 'deleted' AND r.account_id = $1 AND b.workflow_state = 'on' AND b.account_id = $1"
    ))
    .bind(site_admin)
    .fetch_all(pool)
    .await
}

/// `Lti::Registration.active.where(id: ids)`.
pub async fn active_registrations_full(pool: &PgPool, ids: &[i64]) -> Result<Vec<RegistrationFull>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(&format!("SELECT {REG_FULL_COLS} FROM public.lti_registrations r WHERE r.workflow_state <> 'deleted' AND r.id = ANY($1)"))
        .bind(ids)
        .fetch_all(pool)
        .await
}

/// `Lti::RegistrationAccountBinding.find_all_in_site_admin(registrations)`:
/// `where.not(workflow_state: :allow).where(account: Account.site_admin, registration:)`.
pub async fn site_admin_bindings_for_list(pool: &PgPool, site_admin: i64, ids: &[i64]) -> Result<Vec<BindingRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, registration_id, account_id, created_by_id, updated_by_id, workflow_state, root_account_id,
           created_at, updated_at
         FROM public.lti_registration_account_bindings
         WHERE workflow_state <> 'allow' AND account_id = $1 AND registration_id = ANY($2)",
    )
    .bind(site_admin)
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// CanvasErrors.capture with a message and comments, without an exception.
pub async fn capture_invalid_parent(
    pool: &PgPool, email: &str, message: &str, comments: &str, data: &str, now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut tx = crate::shards::begin_write(pool).await?;
    sqlx::query(
        "INSERT INTO error_reports (backtrace, message, comments, created_at, updated_at, email, data, category)
         VALUES ('', $1, $2, $3, $3, $4, $5, 'invalid_parent_frame_context')",
    )
    .bind(message)
    .bind(comments)
    .bind(now)
    .bind(email)
    .bind(data)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Lti::MessageAuthenticator uses the first installation for the consumer
/// key, including older installations. This is distinct from LtiApi's
/// root-account-scoped active tool lookup.
pub async fn message_secret(pool: &PgPool, consumer_key: &str) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT shared_secret FROM public.context_external_tools WHERE consumer_key = $1 ORDER BY id LIMIT 1",
    )
    .bind(consumer_key)
    .fetch_optional(pool)
    .await
}

/// The version an LTI asset refers to, or the latest version of the most
/// recent post with the given attachment in the submitter's discussion.
pub async fn discussion_claim_version(
    pool: &PgPool, version: Option<i64>, submission: i64, attachment: Option<i64>,
) -> Result<Option<(i64, Option<i64>)>, sqlx::Error> {
    if let Some(version) = version {
        return sqlx::query_as(
            "SELECT v.id, e.attachment_id FROM public.discussion_entry_versions v
             JOIN public.discussion_entries e ON e.id = v.discussion_entry_id WHERE v.id = $1",
        )
        .bind(version)
        .fetch_optional(pool)
        .await;
    }
    sqlx::query_as(
        "SELECT v.id, e.attachment_id FROM (
           SELECT de.id, de.attachment_id FROM public.submissions s
           JOIN public.discussion_topics t ON t.assignment_id = s.assignment_id
           JOIN public.discussion_entries de ON de.discussion_topic_id = t.id AND de.user_id = s.user_id
           WHERE s.id = $1 AND de.attachment_id = $2 ORDER BY de.id DESC LIMIT 1
         ) e JOIN public.discussion_entry_versions v ON v.discussion_entry_id = e.id
         ORDER BY v.version DESC LIMIT 1",
    )
    .bind(submission)
    .bind(attachment)
    .fetch_optional(pool)
    .await
}

/// AbstractAssignment#update_line_items only creates the coupled item
/// when *no* line items exist, including soft-deleted ones. Serialize
/// concurrent first launches on the assignment, then recheck that condition.
pub async fn couple_launch_item(
    pool: &PgPool,
    assignment: i64,
    tool: i64,
    client: i64,
    legacy: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT id FROM public.assignments WHERE id = $1 FOR UPDATE")
        .bind(assignment)
        .fetch_one(&mut *tx)
        .await?;
    insert_coupled_item(&mut tx, assignment, tool, client, Some(legacy), None, None, None, now).await?;
    tx.commit().await
}

async fn insert_assignment_link(
    tx: &mut sqlx::PgConnection,
    assignment: i64,
    tool: i64,
    legacy: Option<&str>,
    custom: Option<&str>,
    now: NaiveDateTime,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "
           INSERT INTO lti_resource_links
             (context_type, context_id, context_external_tool_id, root_account_id, lookup_uuid,
              resource_link_uuid, lti_1_1_id, custom, workflow_state, created_at, updated_at)
           SELECT 'Assignment', a.id, $2, a.root_account_id, gen_random_uuid(),
                  COALESCE(a.lti_context_id::uuid, gen_random_uuid()), $3, $5::jsonb, 'active', $4, $4
           FROM assignments a WHERE a.id = $1 AND NOT EXISTS
             (SELECT 1 FROM lti_line_items WHERE assignment_id = a.id)
           RETURNING id",
    )
    .bind(assignment)
    .bind(tool)
    .bind(legacy)
    .bind(now)
    .bind(custom)
    .fetch_optional(tx)
    .await
}

/// Migration rescues RecordInvalid outside the transaction. The link
/// insert precedes validation of the coupled line item's score and label.
pub async fn migrate_launch_item(
    pool: &PgPool,
    assignment: i64,
    tool: i64,
    client: i64,
    legacy: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    let valid: bool = sqlx::query_scalar(
        "SELECT points_possible IS NOT NULL AND COALESCE(btrim(title), '') <> ''
         FROM public.assignments WHERE id = $1 FOR UPDATE",
    )
    .bind(assignment)
    .fetch_one(&mut *tx)
    .await?;
    if !valid {
        insert_assignment_link(&mut tx, assignment, tool, Some(legacy), None, now).await?;
        return tx.rollback().await;
    }
    insert_coupled_item(
        &mut tx,
        assignment,
        tool,
        client,
        Some(legacy),
        None,
        None,
        None,
        now,
    )
    .await?;
    tx.commit().await
}

/// The primary assignment resource link, coupled line item, and prior scores.
pub async fn insert_coupled_item(
    tx: &mut sqlx::PgConnection,
    assignment: i64,
    tool: i64,
    client: i64,
    legacy: Option<&str>,
    custom: Option<&str>,
    resource_id: Option<&str>,
    tag: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let Some(link) = insert_assignment_link(tx, assignment, tool, legacy, custom, now).await? else {
        return Ok(());
    };
    let line: Option<i64> = sqlx::query_scalar(
        "
         INSERT INTO lti_line_items
           (assignment_id, lti_resource_link_id, root_account_id, client_id, label, score_maximum,
            start_date_time, end_date_time, resource_id, tag, coupled, workflow_state, created_at, updated_at)
         SELECT a.id, $2, a.root_account_id, $3, a.title, a.points_possible, a.unlock_at,
                a.due_at, $5, $6, true, 'active', $4, $4
         FROM assignments a WHERE a.id = $1 RETURNING id",
    )
    .bind(assignment)
    .bind(link)
    .bind(client)
    .bind(now)
    .bind(resource_id)
    .bind(tag)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(line) = line {
        sqlx::query(
            "INSERT INTO lti_results
               (lti_line_item_id, user_id, submission_id, root_account_id, result_score,
                result_maximum, extensions, workflow_state, created_at, updated_at)
             SELECT $1, s.user_id, s.id, a.root_account_id, s.score, COALESCE(a.points_possible, 0),
                    jsonb_build_object('https://canvas.instructure.com/lti/submission',
                      jsonb_build_object('submitted_at', to_char(s.submitted_at, 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'))),
                    'active', $3, s.graded_at
             FROM submissions s JOIN assignments a ON a.id = s.assignment_id
             WHERE a.id = $2 AND s.score IS NOT NULL ORDER BY s.id",
        )
        .bind(line)
        .bind(assignment)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    Ok(())
}

/// ContentTag#migrate_to_1_3_if_needed! attaches a course-owned resource
/// link to a legacy external tool module item.
pub async fn migrate_module_launch(
    pool: &PgPool,
    tag: i64,
    tool: i64,
    legacy: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, tag).await?;
    sqlx::query(
        "WITH link AS (
           INSERT INTO lti_resource_links
             (context_type, context_id, context_external_tool_id, root_account_id, lookup_uuid,
              resource_link_uuid, lti_1_1_id, url, workflow_state, created_at, updated_at)
           SELECT 'Course', t.context_id, e.id, e.root_account_id, gen_random_uuid(),
                  gen_random_uuid(), $3, t.url, 'active', $4, $4
           FROM content_tags t JOIN context_external_tools e ON e.id = $2
           WHERE t.id = $1 AND t.content_type = 'ContextExternalTool' AND t.context_module_id IS NOT NULL
           RETURNING id
         )
         , saved AS (UPDATE content_tags SET associated_asset_type = 'Lti::ResourceLink',
           associated_asset_id = link.id, content_id = $2, updated_at = $4 FROM link WHERE content_tags.id = $1
           RETURNING context_module_id)
         UPDATE context_modules SET updated_at = $4 WHERE id IN (SELECT context_module_id FROM saved)",
    )
    .bind(scope.stored(tag)?)
    .bind(scope.stored(tool)?)
    .bind(legacy)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// The export selection is a set of IDs from the context's association,
/// not a listing of published or non-deleted content.
pub async fn export_items(
    pool: &PgPool,
    course: i64,
    kind: &str,
    ids: &[i64],
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    let sql = match kind {
        "assignments" => "SELECT id, title FROM public.assignments WHERE context_type = 'Course' AND context_id = $1 AND id = ANY($2)",
        "discussion_topics" => "SELECT id, title FROM public.discussion_topics WHERE context_type = 'Course' AND context_id = $1 AND id = ANY($2)",
        "modules" => "SELECT id, name FROM public.context_modules WHERE context_type = 'Course' AND context_id = $1 AND id = ANY($2)",
        "module_items" => "SELECT id, title FROM public.content_tags WHERE context_type = 'Course' AND context_id = $1 AND tag_type = 'context_module' AND id = ANY($2)",
        "pages" => "SELECT id, title FROM public.wiki_pages WHERE context_type = 'Course' AND context_id = $1 AND id = ANY($2)",
        "quizzes" => "SELECT id, title FROM public.quizzes WHERE context_type = 'Course' AND context_id = $1 AND id = ANY($2)",
        _ => return Ok(Vec::new()),
    };
    sqlx::query_as(sql).bind(course).bind(ids).fetch_all(pool).await
}

/// ContextModule#add_item creates and attaches the LTI link in the same save.
pub async fn link_deep_item(
    conn: &mut sqlx::PgConnection,
    tag: i64,
    custom: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "WITH link AS (
           INSERT INTO lti_resource_links
             (context_type, context_id, context_external_tool_id, root_account_id,
              lookup_uuid, resource_link_uuid, custom, url, workflow_state, created_at, updated_at)
           SELECT 'Course', t.context_id, t.content_id, t.root_account_id,
                  gen_random_uuid(), gen_random_uuid(), $2::jsonb, t.url, 'active', $3, $3
           FROM content_tags t WHERE t.id = $1 RETURNING id
         )
         UPDATE content_tags SET associated_asset_type = 'Lti::ResourceLink',
           associated_asset_id = link.id FROM link WHERE content_tags.id = $1",
    )
    .bind(tag)
    .bind(custom)
    .bind(now)
    .execute(conn)
    .await?;
    Ok(())
}

/// Context and enrollment data shared by custom fields on 1.1 and 1.3 launches.
#[derive(FromRow)]
pub struct Substitutions {
    pub account_uuid: Option<String>,
    pub root_uuid: Option<String>,
    pub account_name: String,
    pub account_sis: Option<String>,
    pub root_sis: Option<String>,
    pub account_settings: Option<String>,
    pub course_uuid: Option<String>,
    pub course_sis: Option<String>,
    pub course_code: Option<String>,
    pub integration: Option<String>,
    pub course_settings: Option<String>,
    pub workflow: Option<String>,
    pub start_at: Option<NaiveDateTime>,
    pub conclude_at: Option<NaiveDateTime>,
    pub passback: Option<String>,
    pub term_id: Option<i64>,
    pub term_name: Option<String>,
    pub term_start: Option<NaiveDateTime>,
    pub term_end: Option<NaiveDateTime>,
    pub user_uuid: Option<String>,
    pub short_name: Option<String>,
    pub pronouns: Option<String>,
    pub preferences: Option<String>,
    pub login: Option<String>,
    pub sis_user: Option<String>,
    pub sis_integration: Option<String>,
    pub sis_email: Option<String>,
    pub sections: Vec<i64>,
    pub section_sis: Vec<String>,
    pub section_names: Vec<String>,
    pub restricted: bool,
    pub roles: Vec<String>,
    pub prior_courses: Vec<i64>,
    pub prior_contexts: Vec<String>,
    pub groups: Vec<i64>,
}

pub async fn substitutions(
    pool: &PgPool,
    root: i64,
    account: i64,
    course: Option<i64>,
    user: i64,
    pseudonym: Option<i64>,
) -> Result<Substitutions, sqlx::Error> {
    sqlx::query_as(
        "WITH enrolled AS (
           SELECT e.*, s.name AS section_name, s.sis_source_id AS section_sis
           FROM public.enrollments e JOIN public.course_sections s ON s.id = e.course_section_id
           WHERE e.course_id = $3 AND e.user_id = $4
             AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
         ), prior AS (
           SELECT id, lti_context_id FROM public.courses WHERE id IN
             (SELECT source_course_id FROM public.content_migrations
              WHERE context_id = $3 AND workflow_state = 'imported')
         )
         SELECT a.uuid AS account_uuid, r.uuid AS root_uuid, a.name AS account_name,
           a.sis_source_id AS account_sis, r.sis_source_id AS root_sis, a.settings AS account_settings,
           c.uuid AS course_uuid, c.sis_source_id AS course_sis, c.course_code,
           c.integration_id AS integration, c.settings AS course_settings, c.workflow_state AS workflow,
           c.start_at, c.conclude_at, c.grade_passback_setting::text AS passback,
           t.id AS term_id, t.name AS term_name, t.start_at AS term_start, t.end_at AS term_end,
           u.uuid AS user_uuid, u.short_name, u.pronouns, u.preferences,
           p.unique_id AS login, p.sis_user_id AS sis_user, p.integration_id AS sis_integration,
           ch.path AS sis_email,
           ARRAY(SELECT DISTINCT course_section_id FROM enrolled ORDER BY 1) AS sections,
           ARRAY(SELECT DISTINCT section_sis FROM enrolled WHERE section_sis IS NOT NULL ORDER BY 1) AS section_sis,
           ARRAY(SELECT section_name FROM enrolled WHERE section_name IS NOT NULL AND workflow_state = 'active'
                 ORDER BY course_section_id) AS section_names,
           COALESCE((SELECT bool_and(limit_privileges_to_course_section) FROM enrolled), false) AS restricted,
           ARRAY(SELECT COALESCE(ro.name,e.type) FROM enrolled e LEFT JOIN public.roles ro ON ro.id=e.role_id ORDER BY e.id) AS roles,
           ARRAY(SELECT id FROM prior ORDER BY id) AS prior_courses,
           ARRAY(SELECT lti_context_id FROM prior WHERE lti_context_id IS NOT NULL ORDER BY id) AS prior_contexts,
           ARRAY(SELECT id FROM public.groups WHERE context_type = 'Course' AND context_id = $3 AND workflow_state = 'available' ORDER BY id) AS groups
         FROM public.accounts a JOIN public.accounts r ON r.id = $1
         LEFT JOIN public.courses c ON c.id = $3
         LEFT JOIN public.enrollment_terms t ON t.id = c.enrollment_term_id
         LEFT JOIN public.users u ON u.id = $4
         LEFT JOIN public.pseudonyms p ON p.id = $5 AND p.user_id = $4
         LEFT JOIN public.communication_channels ch ON ch.id = p.sis_communication_channel_id
         WHERE a.id = $2",
    )
    .bind(root)
    .bind(account)
    .bind(course)
    .bind(user)
    .bind(pseudonym)
    .fetch_one(pool)
    .await
}

#[derive(FromRow)]
pub struct AssignmentVariables {
    pub settings: Option<String>,
    pub submission_types: Option<String>,
    pub allowed_extensions: Option<String>,
    pub due_dates: Vec<Option<NaiveDateTime>>,
    pub user_due: Option<NaiveDateTime>,
    pub group_id: Option<i64>,
    pub group_name: Option<String>,
    pub id: i64,
    pub title: Option<String>,
    pub description: Option<String>,
    pub points_possible: Option<f64>,
    pub lti_context_id: Option<String>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub due_at: Option<NaiveDateTime>,
    pub published: bool,
    pub hide_in_gradebook: bool,
    pub omit_from_final_grade: bool,
    pub anonymous_grading: bool,
    pub allowed_attempts: Option<i32>,
    pub attempt: Option<i32>,
    pub resource_link_id: Option<String>,
}

/// Only pass the assignment selected and authorized by the launch adapter.
pub async fn assignment_variables(pool: &PgPool, id: i64, user: i64) -> Result<AssignmentVariables, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id, a.title, a.description, a.points_possible, a.lti_context_id,
           a.settings::text AS settings, a.submission_types, a.allowed_extensions,
           ARRAY(SELECT s.cached_due_date FROM public.submissions s WHERE s.assignment_id=a.id ORDER BY s.id) AS due_dates,
           (SELECT s.cached_due_date FROM public.submissions s WHERE s.assignment_id=a.id AND s.user_id=$2 LIMIT 1) AS user_due,
           g.id AS group_id, g.name AS group_name,
           a.unlock_at, a.lock_at, a.due_at, a.workflow_state = 'published' AS published,
           a.hide_in_gradebook, a.omit_from_final_grade, a.anonymous_grading, a.allowed_attempts,
           (SELECT s.attempt FROM public.submissions s WHERE s.assignment_id=a.id AND s.user_id=$2 LIMIT 1) AS attempt,
           (SELECT l.resource_link_uuid::text FROM public.lti_line_items li JOIN public.lti_resource_links l
              ON l.id=li.lti_resource_link_id WHERE li.assignment_id=a.id ORDER BY li.created_at LIMIT 1) AS resource_link_id
         FROM public.assignments a
         LEFT JOIN LATERAL (
            SELECT gr.id, gr.name FROM public.groups gr
            JOIN public.group_memberships gm ON gm.group_id=gr.id AND gm.workflow_state='accepted'
            WHERE gr.group_category_id=a.group_category_id AND gm.user_id=$2 ORDER BY gr.id LIMIT 1
         ) g ON true
         WHERE a.id=$1",
    )
    .bind(id)
    .bind(user)
    .fetch_one(pool)
    .await
}

pub async fn user_id_history(pool: &PgPool, user: i64) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT user_lti_context_id FROM public.user_past_lti_ids
         WHERE user_id = $1 AND coalesce(user_lti_context_id,'') <> '' ORDER BY id",
    )
    .bind(user)
    .fetch_all(pool)
    .await
}

/// Follow course imports transitively, visiting each migration once even
/// for courses copied back into their origin.
pub async fn prior_contexts(pool: &PgPool, course_id: i64) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE prior AS (
           SELECT source_course_id, created_at FROM public.content_migrations
           WHERE context_id=$1 AND workflow_state='imported' AND source_course_id IS NOT NULL
           UNION
           SELECT m.source_course_id, m.created_at FROM public.content_migrations m
           JOIN prior p ON p.source_course_id=m.context_id
           WHERE m.workflow_state='imported' AND m.source_course_id IS NOT NULL
         )
         SELECT c.lti_context_id FROM prior p JOIN public.courses c ON c.id=p.source_course_id
         WHERE c.lti_context_id IS NOT NULL GROUP BY c.lti_context_id ORDER BY max(p.created_at) DESC LIMIT 1000",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn available_assignment_groups(pool: &PgPool, course: i64) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name FROM public.assignment_groups
         WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'
         ORDER BY position, id",
    )
    .bind(course)
    .fetch_all(pool)
    .await
}

/// The starting accounts are subaccounts in this root where the user
/// is an admin. Root-level memberships have a NULL root_account_id.
pub async fn administered_accounts(pool: &PgPool, root: i64, user: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE adminable AS (
           SELECT a.id FROM public.accounts a JOIN public.account_users au ON au.account_id = a.id
           WHERE au.user_id=$2 AND au.workflow_state='active' AND a.root_account_id=$1
           UNION
           SELECT a.id FROM public.accounts a JOIN adminable ON adminable.id=a.parent_account_id
         ) SELECT a.id FROM public.accounts a JOIN adminable ON adminable.id=a.id WHERE a.workflow_state<>'deleted'",
    )
    .bind(root)
    .bind(user)
    .fetch_all(pool)
    .await
}


/// Lti::ImportHistory.recursive_import_history, in breadth-first order.
pub async fn activity_history(pool: &PgPool, target: &str) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE history AS (
           SELECT id, source_lti_id, created_at FROM public.lti_import_histories WHERE target_lti_id=$1
           UNION ALL
           SELECT i.id, i.source_lti_id, i.created_at FROM public.lti_import_histories i
           JOIN history h ON h.source_lti_id=i.target_lti_id
         ) SEARCH BREADTH FIRST BY id SET ordercol CYCLE id SET is_cycle USING path
         SELECT source_lti_id FROM history WHERE NOT is_cycle
         ORDER BY ordercol, source_lti_id, created_at DESC LIMIT 1001",
    )
    .bind(target)
    .fetch_all(pool)
    .await
}


pub async fn user_course_groups(pool: &PgPool, cid: i64, user: i64) -> Result<Vec<(i64,Option<String>)>,sqlx::Error> {
    sqlx::query_as(
        "SELECT g.id, g.lti_context_id FROM public.groups g JOIN public.group_memberships gm ON gm.group_id=g.id
         WHERE g.context_type='Course' AND g.context_id=$1 AND g.workflow_state='available'
           AND gm.user_id=$2 AND gm.workflow_state='accepted' ORDER BY g.id",
    )
    .bind(cid)
    .bind(user)
    .fetch_all(pool)
    .await
}
