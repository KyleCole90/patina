//! Database row types and queries for the `lti` route group.
//!
//! Covers `context_external_tools`, `context_external_tool_placements`,
//! `lti_tool_proxies`, `lti_tool_proxy_bindings`, `lti_product_families`,
//! `lti_resource_handlers`, `lti_message_handlers`, `lti_resource_placements`,
//! `lti_resource_links`, `lti_tool_consumer_profiles`, `lti_links`,
//! `originality_reports`, `assignment_configuration_tool_lookups`,
//! `user_past_lti_ids`, and read-only lookups on shared tables.

pub mod messages;

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgExecutor, PgPool};

// ============================================================================
// Context rows (Account, Course, Group)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct AccountRow {
    pub id: i64,
    pub name: String,
    pub parent_account_id: Option<i64>,
    pub root_account_id: Option<i64>,
    pub workflow_state: String,
    pub settings: Option<String>,
    pub lti_guid: Option<String>,
    pub lti_context_id: Option<String>,
    pub default_locale: Option<String>,
}

impl AccountRow {
    pub fn is_root(&self) -> bool {
        self.root_account_id.is_none_or(|r| r == 0)
    }

    pub fn resolved_root_id(&self) -> i64 {
        if self.is_root() {
            self.id
        } else {
            self.root_account_id.unwrap_or(self.id)
        }
    }
}

#[derive(Clone, Debug, FromRow)]
pub struct CourseRow {
    pub id: i64,
    pub name: String,
    pub account_id: i64,
    pub root_account_id: i64,
    pub workflow_state: String,
    pub settings: Option<String>,
    pub tab_configuration: Option<String>,
    pub lti_context_id: Option<String>,
    pub locale: Option<String>,
    pub is_public: Option<bool>,
    pub template: Option<bool>,
    pub allow_student_forum_attachments: Option<bool>,
    pub course_code: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct GroupRow {
    pub id: i64,
    pub name: Option<String>,
    pub context_type: String,
    pub context_id: i64,
    pub account_id: i64,
    pub root_account_id: i64,
    pub workflow_state: String,
}

pub async fn find_account(pool: impl PgExecutor<'_>, id: i64) -> Result<Option<AccountRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(name, '') AS name, parent_account_id, root_account_id,
                workflow_state, settings, lti_guid, lti_context_id, default_locale
         FROM accounts WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_course(pool: impl PgExecutor<'_>, id: i64) -> Result<Option<CourseRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(name, '') AS name, account_id, root_account_id,
                workflow_state, settings, tab_configuration, lti_context_id,
                locale, is_public, template, allow_student_forum_attachments, course_code
         FROM courses WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_courses_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<CourseRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, COALESCE(name, '') AS name, account_id, root_account_id,
                workflow_state, settings, tab_configuration, lti_context_id,
                locale, is_public, template, allow_student_forum_attachments, course_code
         FROM courses WHERE id = ANY($1) AND workflow_state <> 'deleted'",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn find_group(pool: impl PgExecutor<'_>, id: i64) -> Result<Option<GroupRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, context_type, context_id, account_id, root_account_id, workflow_state
         FROM groups WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn is_group_member(pool: &PgPool, group_id: i64, user_id: i64) -> Result<bool, sqlx::Error> {
    let row: Option<(i32,)> = sqlx::query_as(
        "SELECT 1 FROM group_memberships
         WHERE group_id = $1 AND user_id = $2 AND workflow_state = 'accepted' LIMIT 1",
    )
    .bind(group_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.is_some())
}

/// Account chain from `account_id` upward to root (nearest first).
pub async fn account_chain(pool: &PgPool, account_id: i64) -> Result<Vec<AccountRow>, sqlx::Error> {
    sqlx::query_as(
        "WITH RECURSIVE chain(id, depth) AS (
            SELECT id, 0 FROM accounts WHERE id = $1
            UNION ALL
            SELECT a.parent_account_id, c.depth + 1
            FROM accounts a
            JOIN chain c ON c.id = a.id
            WHERE a.parent_account_id IS NOT NULL AND c.depth < 32
         )
         SELECT a.id, COALESCE(a.name, '') AS name, a.parent_account_id, a.root_account_id,
                a.workflow_state, a.settings, a.lti_guid, a.lti_context_id, a.default_locale
         FROM chain c
         JOIN accounts a ON a.id = c.id
         ORDER BY c.depth ASC",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await
}

/// Whether `user_id` is associated with `account_id` (`User#associated_accounts.include?`).
pub async fn user_in_account(pool: &PgPool, user_id: i64, account_id: i64) -> Result<bool, sqlx::Error> {
    // `User#associated_accounts` checks:
    // 1. account_associations (root accounts from pseudonyms/enrollments/etc.)
    // 2. account_users (direct admin roles)
    // 3. pseudonyms (active)
    // 4. courses the user is enrolled in (whose account_id or root_account_id matches)
    let found: Option<(i32,)> = sqlx::query_as(
        "SELECT 1 WHERE
            EXISTS (SELECT 1 FROM user_account_associations WHERE user_id = $1 AND account_id = $2)
         OR EXISTS (SELECT 1 FROM account_users WHERE user_id = $1 AND account_id = $2 AND workflow_state = 'active')
         OR EXISTS (SELECT 1 FROM pseudonyms WHERE user_id = $1 AND account_id = $2 AND workflow_state <> 'deleted')
         OR EXISTS (
                SELECT 1 FROM enrollments e
                JOIN courses c ON c.id = e.course_id
                WHERE e.user_id = $1 AND e.workflow_state NOT IN ('deleted', 'rejected')
                  AND (c.account_id = $2 OR c.root_account_id = $2)
            )",
    )
    .bind(user_id)
    .bind(account_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

pub async fn update_account_settings(
    pool: impl PgExecutor<'_>,
    account_id: i64,
    settings_yaml: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE accounts SET settings = $2, updated_at = $3 WHERE id = $1")
        .bind(account_id)
        .bind(settings_yaml)
        .bind(now)
        .execute(pool)
        .await?;
    Ok(())
}

// ============================================================================
// ContextExternalTool rows & queries
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct ExternalToolRow {
    pub id: i64,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub domain: Option<String>,
    pub url: Option<String>,
    pub shared_secret: String,
    pub consumer_key: String,
    pub name: String,
    pub description: Option<String>,
    pub settings: Option<String>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub tool_id: Option<String>,
    pub not_selectable: bool,
    pub app_center_id: Option<String>,
    pub allow_membership_service_access: bool,
    pub developer_key_id: Option<i64>,
    pub root_account_id: i64,
    pub is_rce_favorite: bool,
    pub identity_hash: Option<String>,
    pub lti_version: String,
    pub unified_tool_id: Option<String>,
    pub lti_registration_id: Option<i64>,
    pub app_id: Option<i64>,
}

const TOOL_COLUMNS: &str = "id, context_id, context_type, domain, url, shared_secret, consumer_key,
    name, description, settings, workflow_state, created_at, updated_at, tool_id, not_selectable,
    app_center_id, allow_membership_service_access, developer_key_id, root_account_id,
    is_rce_favorite, identity_hash, lti_version, unified_tool_id, lti_registration_id, app_id";

pub async fn find_external_tool(pool: impl PgExecutor<'_>, id: i64) -> Result<Option<ExternalToolRow>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {TOOL_COLUMNS} FROM context_external_tools WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn find_external_tools_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<ExternalToolRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(&format!(
        "SELECT {TOOL_COLUMNS} FROM context_external_tools WHERE id = ANY($1)"
    ))
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn find_active_tool_in_context(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    tool_id: i64,
) -> Result<Option<ExternalToolRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {TOOL_COLUMNS} FROM context_external_tools
         WHERE id = $1 AND context_type = $2 AND context_id = $3
           AND workflow_state NOT IN ('deleted', 'disabled')"
    ))
    .bind(tool_id)
    .bind(context_type)
    .bind(context_id)
    .fetch_optional(pool)
    .await
}

/// Active tools directly installed in `(context_type, context_id)`.
pub async fn list_active_tools_only_for(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
) -> Result<Vec<ExternalToolRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {TOOL_COLUMNS} FROM context_external_tools
         WHERE context_type = $1 AND context_id = $2
           AND workflow_state NOT IN ('deleted', 'disabled')
         ORDER BY name, id"
    ))
    .bind(context_type)
    .bind(context_id)
    .fetch_all(pool)
    .await
}

/// Active tools installed across a list of `(context_type, context_id)` contexts.
pub async fn list_active_tools_for_contexts(
    pool: &PgPool,
    course_ids: &[i64],
    account_ids: &[i64],
    group_ids: &[i64],
) -> Result<Vec<ExternalToolRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {TOOL_COLUMNS} FROM context_external_tools
         WHERE workflow_state NOT IN ('deleted', 'disabled')
           AND (
                (context_type = 'Course' AND context_id = ANY($1))
             OR (context_type = 'Account' AND context_id = ANY($2))
             OR (context_type = 'Group' AND context_id = ANY($3))
           )
         ORDER BY lower(name) ASC, id ASC"
    ))
    .bind(course_ids)
    .bind(account_ids)
    .bind(group_ids)
    .fetch_all(pool)
    .await
}

/// All `placement_type` rows for the given tool IDs.
pub async fn placements_for_tools(
    pool: &PgPool,
    tool_ids: &[i64],
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    if tool_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT context_external_tool_id, placement_type
         FROM context_external_tool_placements
         WHERE context_external_tool_id = ANY($1) AND placement_type IS NOT NULL",
    )
    .bind(tool_ids)
    .fetch_all(pool)
    .await
}

/// Active `lti_context_controls` for any of the given deployment IDs (to check if any exist).
pub async fn has_context_controls(pool: &PgPool, tool_ids: &[i64]) -> Result<bool, sqlx::Error> {
    if tool_ids.is_empty() {
        return Ok(false);
    }
    let row: Option<(i32,)> = sqlx::query_as(
        "SELECT 1 FROM lti_context_controls
         WHERE deployment_id = ANY($1) AND workflow_state <> 'deleted' LIMIT 1",
    )
    .bind(tool_ids)
    .fetch_optional(pool)
    .await?;
    Ok(row.is_some())
}

/// Ports `Lti::ContextControl.deployment_ids_for_context` (`app/models/lti/context_control.rb:136,246-257`).
/// `paths` is `self_and_all_parent_paths`, e.g. `["a1.", "a1.a2.", "a1.a2.c3."]`.
pub async fn context_control_available_deployment_ids(
    pool: &PgPool,
    paths: &[String],
) -> Result<Vec<i64>, sqlx::Error> {
    available_deployment_ids(pool, paths, None).await
}

/// `Lti::ContextControl.deployment_ids_for_context` outside a shard
/// activation: Rails reads only the controls on `Shard.current`, the shard
/// of the request's domain root account (`id`'s shard, 0 for the login one).
pub async fn context_control_available_deployment_ids_on(
    pool: &PgPool,
    paths: &[String],
    current_shard_of: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    available_deployment_ids(pool, paths, Some(canvas_core::id::GlobalId(current_shard_of).shard())).await
}

async fn available_deployment_ids(
    pool: &PgPool,
    paths: &[String],
    shard: Option<i64>,
) -> Result<Vec<i64>, sqlx::Error> {
    if paths.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT deployment_id FROM (
             SELECT DISTINCT ON (deployment_id) deployment_id, available
             FROM lti_context_controls
             WHERE workflow_state NOT IN ('deleted', 'deleted_with_context')
               AND path = ANY($1)
               AND ($2::bigint IS NULL OR id / $3 = $2)
             ORDER BY deployment_id, LENGTH(path) DESC
         ) sub
         WHERE available = TRUE",
    )
    .bind(paths)
    .bind(shard)
    .bind(canvas_core::id::IDS_PER_SHARD)
    .fetch_all(pool)
    .await
}

/// Whether any non-completed progress exists for the given tool IDs (`ContextExternalTool#migrating?`).
pub async fn migrating_tool_ids(pool: &PgPool, tool_ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    if tool_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT context_id FROM progresses
         WHERE context_type = 'ContextExternalTool' AND context_id = ANY($1)
           AND workflow_state <> 'completed'",
    )
    .bind(tool_ids)
    .fetch_all(pool)
    .await
}

/// Check if an identity hash already exists in `context_external_tools`.
pub async fn identity_hash_exists(
    pool: impl PgExecutor<'_>,
    hash: &str,
) -> Result<bool, sqlx::Error> {
    let row: Option<(i32,)> = sqlx::query_as(
        "SELECT 1 FROM context_external_tools WHERE identity_hash = $1 LIMIT 1",
    )
    .bind(hash)
    .fetch_optional(pool)
    .await?;
    Ok(row.is_some())
}

/// External tool durations may have a null interval when minutes were blank.
pub async fn tool_durations(
    pool: &PgPool,
    tool_ids: &[i64],
) -> Result<Vec<(i64, i64, Option<i64>, NaiveDateTime, NaiveDateTime)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT external_tool_id, id, EXTRACT(EPOCH FROM duration)::bigint, created_at, updated_at
         FROM estimated_durations WHERE external_tool_id = ANY($1)",
    )
    .bind(tool_ids)
    .fetch_all(pool)
    .await
}

pub async fn tool_duration_id(pool: &PgPool, tool_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM estimated_durations WHERE external_tool_id = $1 LIMIT 1")
        .bind(tool_id)
        .fetch_optional(pool)
        .await
}

/// Autosave the nested duration in the same transaction as its deployment.
/// A missing nested id replaces the old object. An id updates it in place.
pub async fn save_tool_duration(
    conn: &mut sqlx::PgConnection,
    existing: Option<i64>,
    replace: bool,
    tool_id: i64,
    root_id: i64,
    seconds: Option<f64>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if let Some(id) = existing {
        if !replace {
            return sqlx::query(
                "UPDATE estimated_durations SET duration = make_interval(secs => $2), updated_at = $3
                 WHERE id = $1 AND duration IS DISTINCT FROM make_interval(secs => $2)",
            ).bind(id).bind(seconds).bind(now).execute(conn).await.map(drop);
        }
        crate::pages_store::delete_wiki_page_estimated_duration(conn, id).await?;
    }
    sqlx::query(
        "INSERT INTO estimated_durations (duration, external_tool_id, root_account_id, created_at, updated_at)
         VALUES (make_interval(secs => $1), $2, $3, $4, $4)",
    ).bind(seconds).bind(tool_id).bind(root_id).bind(now).execute(conn).await.map(drop)
}

/// Check if any course/account has a `Quizzes 2` active tool.
pub async fn has_quiz_lti_tool(
    pool: &PgPool,
    course_id: i64,
    account_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    let row: Option<(i32,)> = sqlx::query_as(
        "SELECT 1 FROM context_external_tools
         WHERE tool_id = 'Quizzes 2'
           AND workflow_state NOT IN ('deleted', 'disabled')
           AND ((context_type = 'Course' AND context_id = $1)
             OR (context_type = 'Account' AND context_id = ANY($2)))
         LIMIT 1",
    )
    .bind(course_id)
    .bind(account_ids)
    .fetch_optional(pool)
    .await?;
    Ok(row.is_some())
}

/// Check if a course is a master course template / child (for `setup_master_course_restrictions`).
pub async fn is_master_course_or_child(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    let row: Option<(i32,)> = sqlx::query_as(
        "SELECT 1 WHERE
            EXISTS (SELECT 1 FROM master_courses_master_templates WHERE course_id = $1 AND workflow_state <> 'deleted')
         OR EXISTS (SELECT 1 FROM master_courses_child_subscriptions WHERE child_course_id = $1 AND workflow_state <> 'deleted')",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.is_some())
}

pub struct NewExternalTool<'a> {
    pub context_type: &'a str,
    pub context_id: i64,
    pub root_account_id: i64,
    pub name: &'a str,
    pub description: Option<&'a str>,
    pub url: Option<&'a str>,
    pub domain: Option<&'a str>,
    pub consumer_key: &'a str,
    pub shared_secret: &'a str,
    pub workflow_state: &'a str,
    pub settings: Option<&'a str>,
    pub not_selectable: bool,
    pub app_center_id: Option<&'a str>,
    pub allow_membership_service_access: bool,
    pub is_rce_favorite: bool,
    pub identity_hash: &'a str,
    pub tool_id: Option<&'a str>,
    pub lti_version: &'a str,
    pub unified_tool_id: Option<&'a str>,
    pub now: NaiveDateTime,
}

pub async fn insert_external_tool(
    pool: impl PgExecutor<'_>,
    t: &NewExternalTool<'_>,
) -> Result<ExternalToolRow, sqlx::Error> {
    sqlx::query_as(&format!(
        "INSERT INTO context_external_tools
         (context_type, context_id, root_account_id, name, description, url, domain,
          consumer_key, shared_secret, workflow_state, settings, not_selectable,
          app_center_id, allow_membership_service_access, is_rce_favorite,
          identity_hash, lti_version, unified_tool_id, created_at, updated_at, tool_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $19, $20)
         RETURNING {TOOL_COLUMNS}"
    ))
    .bind(t.context_type)
    .bind(t.context_id)
    .bind(t.root_account_id)
    .bind(t.name)
    .bind(t.description)
    .bind(t.url)
    .bind(t.domain)
    .bind(t.consumer_key)
    .bind(t.shared_secret)
    .bind(t.workflow_state)
    .bind(t.settings)
    .bind(t.not_selectable)
    .bind(t.app_center_id)
    .bind(t.allow_membership_service_access)
    .bind(t.is_rce_favorite)
    .bind(t.identity_hash)
    .bind(t.lti_version)
    .bind(t.unified_tool_id)
    .bind(t.now)
    .bind(t.tool_id)
    .fetch_one(pool)
    .await
}

pub async fn update_external_tool(
    pool: impl PgExecutor<'_>,
    id: i64,
    t: &NewExternalTool<'_>,
) -> Result<ExternalToolRow, sqlx::Error> {
    sqlx::query_as(&format!(
        "UPDATE context_external_tools
         SET name = $2, description = $3, url = $4, domain = $5,
             consumer_key = $6, shared_secret = $7, workflow_state = $8,
             settings = $9, not_selectable = $10, app_center_id = $11,
             allow_membership_service_access = $12, is_rce_favorite = $13,
             identity_hash = $14, unified_tool_id = $15, updated_at = $16, tool_id = $17, lti_version = $18
         WHERE id = $1
         RETURNING {TOOL_COLUMNS}"
    ))
    .bind(id)
    .bind(t.name)
    .bind(t.description)
    .bind(t.url)
    .bind(t.domain)
    .bind(t.consumer_key)
    .bind(t.shared_secret)
    .bind(t.workflow_state)
    .bind(t.settings)
    .bind(t.not_selectable)
    .bind(t.app_center_id)
    .bind(t.allow_membership_service_access)
    .bind(t.is_rce_favorite)
    .bind(t.identity_hash)
    .bind(t.unified_tool_id)
    .bind(t.now)
    .bind(t.tool_id)
    .bind(t.lti_version)
    .fetch_one(pool)
    .await
}

pub async fn sync_tool_placements(
    tx: &mut sqlx::PgConnection,
    tool_id: i64,
    placements: &[String],
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM context_external_tool_placements
         WHERE context_external_tool_id = $1 AND NOT (placement_type = ANY($2))",
    )
    .bind(tool_id)
    .bind(placements)
    .execute(&mut *tx)
    .await?;

    for p in placements {
        sqlx::query(
            "INSERT INTO context_external_tool_placements (context_external_tool_id, placement_type)
             VALUES ($1, $2)
             ON CONFLICT (placement_type, context_external_tool_id) DO NOTHING",
        )
        .bind(tool_id)
        .bind(p)
        .execute(&mut *tx)
        .await?;
    }
    Ok(())
}

pub async fn touch_context(
    pool: impl PgExecutor<'_>,
    context_type: &str,
    context_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let table = match context_type {
        "Course" => "courses",
        "Account" => "accounts",
        _ => return Ok(()),
    };
    sqlx::query(&format!("UPDATE {table} SET updated_at = $2 WHERE id = $1"))
        .bind(context_id)
        .bind(now)
        .execute(pool)
        .await?;
    Ok(())
}

/// Lookup `context_names` for a batch of `(context_type, context_id)`.
pub async fn account_names(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as("SELECT id, name FROM accounts WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

pub async fn course_names(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as("SELECT id, name FROM courses WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

// ============================================================================
// LTI 2 ToolProxy, ProductFamily, ResourceHandler, MessageHandler, TCP
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct ToolProxyRow {
    pub id: i64,
    pub shared_secret: String,
    pub guid: String,
    pub product_version: String,
    pub lti_version: String,
    pub product_family_id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub workflow_state: String,
    pub raw_data: String,
    pub name: Option<String>,
    pub description: Option<String>,
    pub update_payload: Option<String>,
    pub registration_url: Option<String>,
    pub subscription_id: Option<String>,
    pub migrated_to_context_external_tool_id: Option<i64>,
    pub vendor_code: String,
    pub product_code: String,
    pub developer_key_id: Option<i64>,
}

const TOOL_PROXY_SELECT: &str = "SELECT tp.id, tp.shared_secret, tp.guid, tp.product_version,
    tp.lti_version, tp.product_family_id, tp.context_id, tp.context_type, tp.workflow_state,
    tp.raw_data, tp.name, tp.description, tp.update_payload, tp.registration_url,
    tp.subscription_id, tp.migrated_to_context_external_tool_id,
    pf.vendor_code, pf.product_code, pf.developer_key_id
    FROM lti_tool_proxies tp
    JOIN lti_product_families pf ON pf.id = tp.product_family_id";

pub async fn find_tool_proxy_by_id(pool: &PgPool, id: i64) -> Result<Option<ToolProxyRow>, sqlx::Error> {
    sqlx::query_as(&format!("{TOOL_PROXY_SELECT} WHERE tp.id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// Lti::MessageController#resource looks up links across contexts.
pub async fn has_resource_link(pool: &PgPool, id: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM lti_links WHERE resource_link_id = $1)")
        .bind(id)
        .fetch_one(pool)
        .await
}

pub async fn find_tool_proxy_by_guid(pool: &PgPool, guid: &str) -> Result<Option<ToolProxyRow>, sqlx::Error> {
    sqlx::query_as(&format!("{TOOL_PROXY_SELECT} WHERE tp.guid = $1 LIMIT 1"))
        .bind(guid)
        .fetch_optional(pool)
        .await
}

/// `Lti::ToolProxy.find_all_proxies_for_context(context)` filtered by `workflow_state`.
/// `account_ids` must be nearest-first (`context.account_chain`).
pub async fn find_proxies_for_context(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    account_ids: &[i64],
    active_only: bool,
) -> Result<Vec<ToolProxyRow>, sqlx::Error> {
    // Build ordering in Rust over bindings to stay clean and safe with bind params.
    #[derive(FromRow)]
    struct BindingRow {
        tool_proxy_id: i64,
        context_type: String,
        context_id: i64,
        enabled: bool,
    }
    let bindings: Vec<BindingRow> = sqlx::query_as(
        "SELECT tool_proxy_id, context_type, context_id, enabled
         FROM lti_tool_proxy_bindings
         WHERE (context_type = $1 AND context_id = $2)
            OR (context_type = 'Account' AND context_id = ANY($3))",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(account_ids)
    .fetch_all(pool)
    .await?;

    if bindings.is_empty() {
        return Ok(vec![]);
    }

    // Closest context wins per tool_proxy_id (same DISTINCT ON ... ORDER BY x.ordering).
    let rank = |ct: &str, cid: i64| -> usize {
        if ct == context_type && cid == context_id {
            0
        } else {
            account_ids.iter().position(|&a| a == cid).map(|i| i + 1).unwrap_or(usize::MAX)
        }
    };
    let mut best: std::collections::HashMap<i64, (usize, bool)> = std::collections::HashMap::new();
    for b in bindings {
        let r = rank(&b.context_type, b.context_id);
        best.entry(b.tool_proxy_id)
            .and_modify(|cur| {
                if r < cur.0 {
                    *cur = (r, b.enabled);
                }
            })
            .or_insert((r, b.enabled));
    }
    let enabled_ids: Vec<i64> = best
        .into_iter()
        .filter_map(|(id, (_, en))| en.then_some(id))
        .collect();
    if enabled_ids.is_empty() {
        return Ok(vec![]);
    }

    let state_clause = if active_only {
        "tp.workflow_state = 'active'"
    } else {
        "tp.workflow_state <> 'deleted'"
    };
    sqlx::query_as(&format!(
        "{TOOL_PROXY_SELECT} WHERE tp.id = ANY($1) AND {state_clause} ORDER BY lower(COALESCE(tp.name, '')) ASC, tp.id ASC"
    ))
    .bind(&enabled_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct MessageHandlerLaunchRow {
    pub id: i64,
    pub message_type: String,
    pub launch_path: String,
    pub resource_handler_id: i64,
    pub resource_name: String,
    pub resource_description: Option<String>,
    pub tool_proxy_id: i64,
    pub migrated_to_context_external_tool_id: Option<i64>,
}

pub async fn find_message_handlers_for_proxies(
    pool: &PgPool,
    tool_proxy_ids: &[i64],
    placements: &[String],
    exclude_migrated: bool,
) -> Result<Vec<MessageHandlerLaunchRow>, sqlx::Error> {
    if tool_proxy_ids.is_empty() || placements.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT mh.id, mh.message_type, mh.launch_path, mh.resource_handler_id,
                rh.name AS resource_name, rh.description AS resource_description,
                rh.tool_proxy_id, tp.migrated_to_context_external_tool_id
         FROM lti_message_handlers mh
         JOIN lti_resource_handlers rh ON rh.id = mh.resource_handler_id
         JOIN lti_tool_proxies tp ON tp.id = rh.tool_proxy_id
         WHERE rh.tool_proxy_id = ANY($1)
           AND mh.message_type = 'basic-lti-launch-request'
           AND (NOT $3 OR tp.migrated_to_context_external_tool_id IS NULL)
           AND EXISTS (
               SELECT 1 FROM lti_resource_placements rp
               WHERE rp.message_handler_id = mh.id AND rp.placement = ANY($2)
           )
         ORDER BY lower(rh.name) ASC, mh.id ASC",
    )
    .bind(tool_proxy_ids)
    .bind(placements)
    .bind(exclude_migrated)
    .fetch_all(pool)
    .await
}

pub async fn placements_for_message_handlers(
    pool: &PgPool,
    mh_ids: &[i64],
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    if mh_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT message_handler_id, placement
         FROM lti_resource_placements
         WHERE message_handler_id = ANY($1)",
    )
    .bind(mh_ids)
    .fetch_all(pool)
    .await
}

pub async fn resource_type_codes_for_tool_proxy(
    pool: &PgPool,
    tool_proxy_id: i64,
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT resource_type_code FROM lti_resource_handlers WHERE tool_proxy_id = $1",
    )
    .bind(tool_proxy_id)
    .fetch_all(pool)
    .await
}

pub async fn tool_proxy_has_reregistration_handler(
    pool: &PgPool,
    tool_proxy_id: i64,
) -> Result<bool, sqlx::Error> {
    let row: Option<(i32,)> = sqlx::query_as(
        "SELECT 1 FROM lti_resource_handlers rh
         JOIN lti_message_handlers mh ON mh.resource_handler_id = rh.id
         WHERE rh.tool_proxy_id = $1
           AND rh.resource_type_code = 'instructure.com:default'
           AND mh.message_type = 'ToolProxyUpdateRequest'
         LIMIT 1",
    )
    .bind(tool_proxy_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.is_some())
}

pub async fn tool_proxy_has_nav_placements(
    pool: &PgPool,
    tool_proxy_id: i64,
) -> Result<bool, sqlx::Error> {
    let row: Option<(i32,)> = sqlx::query_as(
        "SELECT 1 FROM lti_resource_handlers rh
         JOIN lti_message_handlers mh ON mh.resource_handler_id = rh.id
         JOIN lti_resource_placements rp ON rp.message_handler_id = mh.id
         WHERE rh.tool_proxy_id = $1
           AND rp.placement IN ('course_navigation', 'account_navigation')
         LIMIT 1",
    )
    .bind(tool_proxy_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.is_some())
}

pub async fn update_tool_proxy_workflow_state(
    pool: &PgPool,
    id: i64,
    workflow_state: &str,
    subscription: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE lti_tool_proxies SET workflow_state = $2, updated_at = CASE WHEN workflow_state IS DISTINCT FROM $2 THEN $3 ELSE updated_at END, subscription_id = $4 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(workflow_state)
        .bind(now).bind(subscription)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `lti/tool_proxy#dismiss_update`: `update_payload = nil; save!`.
pub async fn clear_tool_proxy_update_payload(
    pool: &PgPool,
    id: i64,
    subscription: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE lti_tool_proxies SET update_payload = NULL, updated_at = $2, subscription_id = $3 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(now)
        .bind(subscription)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn tool_proxy_has_message_handler_for_type_code(
    pool: &PgPool,
    tool_proxy_id: i64,
    resource_type_code: &str,
) -> Result<bool, sqlx::Error> {
    let row: Option<(i32,)> = sqlx::query_as(
        "SELECT 1 FROM lti_resource_handlers rh
         JOIN lti_message_handlers mh ON mh.resource_handler_id = rh.id
         WHERE rh.tool_proxy_id = $1 AND rh.resource_type_code = $2
         LIMIT 1",
    )
    .bind(tool_proxy_id)
    .bind(resource_type_code)
    .fetch_optional(pool)
    .await?;
    Ok(row.is_some())
}

#[derive(Clone, Debug, FromRow)]
pub struct ToolConsumerProfileRow {
    pub id: i64,
    pub services: Option<String>,
    pub capabilities: Option<String>,
    pub uuid: String,
    pub developer_key_id: i64,
}

pub async fn find_tcp_by_developer_key(
    pool: &PgPool,
    developer_key_id: i64,
) -> Result<Option<ToolConsumerProfileRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, services, capabilities, uuid, developer_key_id
         FROM lti_tool_consumer_profiles
         WHERE developer_key_id = $1 LIMIT 1",
    )
    .bind(developer_key_id)
    .fetch_optional(pool)
    .await
}

// ============================================================================
// Developer keys & LTI tool configurations (read-only)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct DevKeyRow {
    pub id: i64,
    pub account_id: Option<i64>,
    pub workflow_state: String,
    pub api_key: Option<String>,
    pub test_cluster_only: bool,
    pub is_lti_key: bool,
    pub oidc_initiation_url: Option<String>,
    pub redirect_uris: Vec<String>,
    pub lti_registration_id: Option<i64>,
}

pub async fn find_developer_key(pool: &PgPool, id: i64) -> Result<Option<DevKeyRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, account_id, workflow_state, api_key, test_cluster_only, is_lti_key,
                oidc_initiation_url, redirect_uris::text[] AS redirect_uris, lti_registration_id
         FROM developer_keys WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

// ============================================================================
// Originality Reports, Lti::Link, Assignments, Submissions, Attachments
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct OriginalityReportRow {
    pub id: i64,
    pub attachment_id: Option<i64>,
    pub originality_score: Option<f64>,
    pub originality_report_attachment_id: Option<i64>,
    pub originality_report_url: Option<String>,
    pub originality_report_lti_url: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub submission_id: i64,
    pub workflow_state: String,
    pub link_id: Option<String>,
    pub error_message: Option<String>,
    pub submission_time: Option<NaiveDateTime>,
    pub root_account_id: i64,
}

#[derive(Clone, Debug, FromRow)]
pub struct LtiLinkRow {
    pub id: i64,
    pub resource_link_id: String,
    pub vendor_code: String,
    pub product_code: String,
    pub resource_type_code: String,
    pub linkable_id: Option<i64>,
    pub linkable_type: Option<String>,
    pub resource_url: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct AssignmentLookupRow {
    pub id: i64,
    pub title: Option<String>,
    pub description: Option<String>,
    pub points_possible: Option<f64>,
    pub due_at: Option<NaiveDateTime>,
    pub context_id: i64,
    pub context_type: String,
    pub lti_context_id: Option<String>,
    pub submission_types: Option<String>,
    pub workflow_state: String,
    pub root_account_id: i64,
    pub turnitin_enabled: Option<bool>,
}

#[derive(Clone, Debug, FromRow)]
pub struct ToolConfigLookupRow {
    pub id: i64,
    pub assignment_id: i64,
    pub tool_id: Option<i64>,
    pub tool_type: String,
    pub tool_product_code: Option<String>,
    pub tool_vendor_code: Option<String>,
    pub tool_resource_type_code: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct SubmissionLookupRow {
    pub id: i64,
    pub assignment_id: i64,
    pub user_id: i64,
    pub course_id: i64,
    pub group_id: Option<i64>,
    pub submitted_at: Option<NaiveDateTime>,
    pub attachment_ids: Option<String>,
    pub attachment_id: Option<i64>,
    pub body: Option<String>,
    pub url: Option<String>,
    pub submission_type: Option<String>,
    pub turnitin_data: Option<String>,
    pub workflow_state: String,
    pub root_account_id: i64,
    pub attempt: Option<i32>,
}

const OR_COLUMNS: &str = "id, attachment_id, originality_score, originality_report_attachment_id,
    originality_report_url, originality_report_lti_url, created_at, updated_at, submission_id,
    workflow_state, link_id, error_message, submission_time, root_account_id";

pub async fn find_assignment_by_id(pool: &PgPool, id: i64) -> Result<Option<AssignmentLookupRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, title, description, points_possible, due_at, context_id, context_type,
                lti_context_id, submission_types, workflow_state, root_account_id, turnitin_enabled
         FROM assignments WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_assignment_by_lti_context_id(
    pool: &PgPool,
    lti_id: &str,
) -> Result<Option<AssignmentLookupRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, title, description, points_possible, due_at, context_id, context_type,
                lti_context_id, submission_types, workflow_state, root_account_id, turnitin_enabled
         FROM assignments WHERE lti_context_id = $1 LIMIT 1",
    )
    .bind(lti_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_assignment_tool_lookup(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<ToolConfigLookupRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, assignment_id, tool_id, tool_type, tool_product_code,
                tool_vendor_code, tool_resource_type_code
         FROM assignment_configuration_tool_lookups
         WHERE assignment_id = $1 LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_active_submission(
    pool: &PgPool,
    id: i64,
) -> Result<Option<SubmissionLookupRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, assignment_id, user_id, course_id, group_id,
                CASE WHEN submission_type IS NOT NULL THEN COALESCE(submitted_at, updated_at) END AS submitted_at,
                attachment_ids, attachment_id, body, url, submission_type, turnitin_data,
                workflow_state, root_account_id, attempt
         FROM submissions WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_submission_by_attachment_association(
    pool: &PgPool,
    attachment_id: i64,
) -> Result<Option<SubmissionLookupRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.id, s.assignment_id, s.user_id, s.course_id, s.group_id,
                CASE WHEN s.submission_type IS NOT NULL THEN COALESCE(s.submitted_at, s.updated_at) END AS submitted_at,
                s.attachment_ids, s.attachment_id, s.body, s.url, s.submission_type, s.turnitin_data,
                s.workflow_state, s.root_account_id, s.attempt
         FROM attachment_associations aa
         JOIN submissions s ON s.id = aa.context_id AND aa.context_type = 'Submission'
         WHERE aa.attachment_id = $1
         LIMIT 1",
    )
    .bind(attachment_id)
    .fetch_optional(pool)
    .await
}

pub async fn attachment_exists(pool: &PgPool, id: i64) -> Result<bool, sqlx::Error> {
    let row: Option<(i32,)> =
        sqlx::query_as("SELECT 1 FROM attachments WHERE id = $1")
            .bind(id)
            .fetch_optional(pool)
            .await?;
    Ok(row.is_some())
}

/// All `versions.yaml` payloads for a submission (`submission.versions`).
pub async fn submission_versions_yaml(
    pool: &PgPool,
    submission_id: i64,
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT yaml FROM versions
         WHERE versionable_type = 'Submission' AND versionable_id = $1 AND yaml IS NOT NULL
         ORDER BY number ASC",
    )
    .bind(submission_id)
    .fetch_all(pool)
    .await
}

pub async fn find_originality_report_by_id(
    pool: &PgPool,
    id: i64,
) -> Result<Option<OriginalityReportRow>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {OR_COLUMNS} FROM originality_reports WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn find_originality_report_by_attachment(
    pool: &PgPool,
    attachment_id: i64,
    submission_id: Option<i64>,
) -> Result<Option<OriginalityReportRow>, sqlx::Error> {
    match submission_id {
        Some(sid) => {
            sqlx::query_as(&format!(
                "SELECT {OR_COLUMNS} FROM originality_reports
                 WHERE attachment_id = $1 AND submission_id = $2 LIMIT 1"
            ))
            .bind(attachment_id)
            .bind(sid)
            .fetch_optional(pool)
            .await
        }
        None => {
            sqlx::query_as(&format!(
                "SELECT {OR_COLUMNS} FROM originality_reports
                 WHERE attachment_id = $1 LIMIT 1"
            ))
            .bind(attachment_id)
            .fetch_optional(pool)
            .await
        }
    }
}

pub async fn find_originality_report_by_submission_time(
    pool: &PgPool,
    submission_id: i64,
    submission_time: Option<NaiveDateTime>,
) -> Result<Option<OriginalityReportRow>, sqlx::Error> {
    match submission_time {
        Some(ts) => {
            sqlx::query_as(&format!(
                "SELECT {OR_COLUMNS} FROM originality_reports
                 WHERE submission_id = $1 AND submission_time = $2 LIMIT 1"
            ))
            .bind(submission_id)
            .bind(ts)
            .fetch_optional(pool)
            .await
        }
        None => {
            sqlx::query_as(&format!(
                "SELECT {OR_COLUMNS} FROM originality_reports
                 WHERE submission_id = $1 AND submission_time IS NULL LIMIT 1"
            ))
            .bind(submission_id)
            .fetch_optional(pool)
            .await
        }
    }
}

pub async fn find_originality_report_without_attachment(
    pool: &PgPool,
    submission_id: i64,
) -> Result<Option<OriginalityReportRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {OR_COLUMNS} FROM originality_reports
         WHERE submission_id = $1 AND attachment_id IS NULL LIMIT 1"
    ))
    .bind(submission_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_lti_link_for_report(
    pool: impl PgExecutor<'_>,
    report_id: i64,
) -> Result<Option<LtiLinkRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, resource_link_id, vendor_code, product_code, resource_type_code,
                linkable_id, linkable_type, resource_url
         FROM lti_links
         WHERE linkable_type = 'OriginalityReport' AND linkable_id = $1 LIMIT 1",
    )
    .bind(report_id)
    .fetch_optional(pool)
    .await
}

pub struct UpsertOriginalityReport<'a> {
    pub attachment_id: Option<i64>,
    pub originality_score: Option<f64>,
    pub originality_report_attachment_id: Option<i64>,
    pub originality_report_url: Option<&'a str>,
    pub submission_id: i64,
    pub workflow_state: &'a str,
    pub error_message: Option<&'a str>,
    pub submission_time: Option<NaiveDateTime>,
    pub root_account_id: i64,
    pub now: NaiveDateTime,
}

pub async fn insert_originality_report(
    pool: impl PgExecutor<'_>,
    r: &UpsertOriginalityReport<'_>,
) -> Result<OriginalityReportRow, sqlx::Error> {
    sqlx::query_as(&format!(
        "INSERT INTO originality_reports
         (attachment_id, originality_score, originality_report_attachment_id,
          originality_report_url, submission_id, workflow_state, error_message,
          submission_time, root_account_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $10)
         RETURNING {OR_COLUMNS}"
    ))
    .bind(r.attachment_id)
    .bind(r.originality_score)
    .bind(r.originality_report_attachment_id)
    .bind(r.originality_report_url)
    .bind(r.submission_id)
    .bind(r.workflow_state)
    .bind(r.error_message)
    .bind(r.submission_time)
    .bind(r.root_account_id)
    .bind(r.now)
    .fetch_one(pool)
    .await
}

pub async fn update_originality_report(
    pool: impl PgExecutor<'_>,
    id: i64,
    r: &UpsertOriginalityReport<'_>,
) -> Result<OriginalityReportRow, sqlx::Error> {
    sqlx::query_as(&format!(
        "UPDATE originality_reports
         SET originality_score = $2, originality_report_attachment_id = $3,
             originality_report_url = $4, workflow_state = $5, error_message = $6,
             updated_at = $7
         WHERE id = $1
         RETURNING {OR_COLUMNS}"
    ))
    .bind(id)
    .bind(r.originality_score)
    .bind(r.originality_report_attachment_id)
    .bind(r.originality_report_url)
    .bind(r.workflow_state)
    .bind(r.error_message)
    .bind(r.now)
    .fetch_one(pool)
    .await
}

pub async fn touch_originality_report(
    pool: impl PgExecutor<'_>,
    id: i64,
    now: NaiveDateTime,
) -> Result<OriginalityReportRow, sqlx::Error> {
    sqlx::query_as(&format!(
        "UPDATE originality_reports SET updated_at = $2 WHERE id = $1 RETURNING {OR_COLUMNS}"
    ))
    .bind(id)
    .bind(now)
    .fetch_one(pool)
    .await
}

pub async fn upsert_lti_link_for_report(
    pool: impl PgExecutor<'_>,
    report_id: i64,
    existing_id: Option<i64>,
    resource_link_id: &str,
    vendor_code: &str,
    product_code: &str,
    resource_type_code: &str,
    resource_url: Option<&str>,
    now: NaiveDateTime,
) -> Result<LtiLinkRow, sqlx::Error> {
    if let Some(id) = existing_id {
        sqlx::query_as(
            "UPDATE lti_links
             SET vendor_code = $2, product_code = $3, resource_type_code = $4,
                 resource_url = $5, updated_at = $6
             WHERE id = $1
             RETURNING id, resource_link_id, vendor_code, product_code, resource_type_code,
                       linkable_id, linkable_type, resource_url",
        )
        .bind(id)
        .bind(vendor_code)
        .bind(product_code)
        .bind(resource_type_code)
        .bind(resource_url)
        .bind(now)
        .fetch_one(pool)
        .await
    } else {
        sqlx::query_as(
            "INSERT INTO lti_links
             (resource_link_id, vendor_code, product_code, resource_type_code,
              linkable_id, linkable_type, resource_url, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, 'OriginalityReport', $6, $7, $7)
             RETURNING id, resource_link_id, vendor_code, product_code, resource_type_code,
                       linkable_id, linkable_type, resource_url",
        )
        .bind(resource_link_id)
        .bind(vendor_code)
        .bind(product_code)
        .bind(resource_type_code)
        .bind(report_id)
        .bind(resource_url)
        .bind(now)
        .fetch_one(pool)
        .await
    }
}

pub async fn delete_lti_link_for_report(
    pool: impl PgExecutor<'_>,
    report_id: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM lti_links WHERE linkable_type = 'OriginalityReport' AND linkable_id = $1",
    )
    .bind(report_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Peer group submissions (`assignment.submissions.where.not(id: sub.id).where(group_id: group_id)`).
pub async fn peer_group_submissions(
    pool: &PgPool,
    assignment_id: i64,
    group_id: i64,
    exclude_submission_id: i64,
) -> Result<Vec<SubmissionLookupRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, assignment_id, user_id, course_id, group_id,
                CASE WHEN submission_type IS NOT NULL THEN COALESCE(submitted_at, updated_at) END AS submitted_at,
                attachment_ids, attachment_id, body, url, submission_type, turnitin_data,
                workflow_state, root_account_id, attempt
         FROM submissions
         WHERE assignment_id = $1 AND group_id = $2 AND id <> $3",
    )
    .bind(assignment_id)
    .bind(group_id)
    .bind(exclude_submission_id)
    .fetch_all(pool)
    .await
}

pub async fn has_newer_report(
    pool: impl PgExecutor<'_>,
    submission_id: i64,
    attachment_id: Option<i64>,
    since: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let row: Option<(i32,)> = match attachment_id {
        Some(aid) => {
            sqlx::query_as(
                "SELECT 1 FROM originality_reports
                 WHERE submission_id = $1 AND attachment_id = $2 AND updated_at >= $3 LIMIT 1",
            )
            .bind(submission_id)
            .bind(aid)
            .bind(since)
            .fetch_optional(pool)
            .await?
        }
        None => {
            sqlx::query_as(
                "SELECT 1 FROM originality_reports
                 WHERE submission_id = $1 AND attachment_id IS NULL AND updated_at >= $2 LIMIT 1",
            )
            .bind(submission_id)
            .bind(since)
            .fetch_optional(pool)
            .await?
        }
    };
    Ok(row.is_some())
}

pub async fn delete_older_reports(
    tx: &mut sqlx::PgConnection,
    submission_id: i64,
    attachment_id: Option<i64>,
    before: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let ids: Vec<i64> = match attachment_id {
        Some(aid) => {
            sqlx::query_scalar(
                "SELECT id FROM originality_reports
                 WHERE submission_id = $1 AND attachment_id = $2 AND updated_at < $3",
            )
            .bind(submission_id)
            .bind(aid)
            .bind(before)
            .fetch_all(&mut *tx)
            .await?
        }
        None => {
            sqlx::query_scalar(
                "SELECT id FROM originality_reports
                 WHERE submission_id = $1 AND attachment_id IS NULL AND updated_at < $2",
            )
            .bind(submission_id)
            .bind(before)
            .fetch_all(&mut *tx)
            .await?
        }
    };
    if !ids.is_empty() {
        sqlx::query(
            "DELETE FROM lti_links WHERE linkable_type = 'OriginalityReport' AND linkable_id = ANY($1)",
        )
        .bind(&ids)
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM originality_reports WHERE id = ANY($1)")
            .bind(&ids)
            .execute(&mut *tx)
            .await?;
    }
    Ok(())
}

// ============================================================================
// Users API & Plagiarism Assignments API lookups
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct LtiUserRow {
    pub id: i64,
    pub name: Option<String>,
    pub sortable_name: Option<String>,
    pub short_name: Option<String>,
    pub created_at: NaiveDateTime,
    pub lti_context_id: Option<String>,
    pub workflow_state: String,
    pub email: Option<String>,
}

const LTI_USER_SELECT: &str = "SELECT u.id, u.name, u.sortable_name, u.short_name,
    u.created_at, u.lti_context_id, u.workflow_state,
    (SELECT cc.path FROM communication_channels cc
     WHERE cc.user_id = u.id AND cc.path_type = 'email' AND cc.workflow_state <> 'deleted'
     ORDER BY cc.position ASC, cc.id ASC LIMIT 1) AS email
    FROM users u";

pub async fn find_user_by_past_lti_id(pool: &PgPool, lti_id: &str) -> Result<Option<LtiUserRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "{LTI_USER_SELECT}
         JOIN user_past_lti_ids p ON p.user_id = u.id
         WHERE p.user_lti_context_id = $1 LIMIT 1"
    ))
    .bind(lti_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_active_user_by_lti_context_id(
    pool: &PgPool,
    lti_id: &str,
) -> Result<Option<LtiUserRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "{LTI_USER_SELECT}
         WHERE u.lti_context_id = $1 AND u.workflow_state NOT IN ('deleted', 'rejected') LIMIT 1"
    ))
    .bind(lti_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_active_user_by_id(pool: &PgPool, id: i64) -> Result<Option<LtiUserRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "{LTI_USER_SELECT}
         WHERE u.id = $1 AND u.workflow_state NOT IN ('deleted', 'rejected') LIMIT 1"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_past_lti_id(
    pool: &PgPool,
    user_id: i64,
    context_type: &str,
    context_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT user_lti_context_id FROM user_past_lti_ids
         WHERE user_id = $1 AND context_type = $2 AND context_id = $3 LIMIT 1",
    )
    .bind(user_id)
    .bind(context_type)
    .bind(context_id)
    .fetch_optional(pool)
    .await
    .map(|opt| opt.flatten())
}

pub async fn set_user_lti_context_id(
    pool: &PgPool,
    user_id: i64,
    lti_context_id: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    sqlx::query("UPDATE users SET lti_context_id = $2, updated_at = $3 WHERE id = $1 AND lti_context_id IS NULL")
        .bind(scope.stored(user_id)?)
        .bind(lti_context_id)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn set_course_lti_context_id(
    pool: &PgPool,
    course_id: i64,
    lti_context_id: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    sqlx::query("UPDATE courses SET lti_context_id = $2, updated_at = $3 WHERE id = $1 AND lti_context_id IS NULL")
        .bind(scope.stored(course_id)?)
        .bind(lti_context_id)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn set_account_lti_context_id(
    pool: &PgPool,
    account_id: i64,
    lti_context_id: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, account_id).await?;
    sqlx::query("UPDATE accounts SET lti_context_id = $2, updated_at = $3 WHERE id = $1 AND lti_context_id IS NULL")
        .bind(scope.stored(account_id)?)
        .bind(lti_context_id)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `Course#students.find_by(id: user_id)`: active/invited/completed StudentEnrollment.
pub async fn user_is_student_in_course(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let row: Option<(i32,)> = sqlx::query_as(
        "SELECT 1 FROM enrollments
         WHERE course_id = $1 AND user_id = $2
           AND type = 'StudentEnrollment'
           AND workflow_state IN ('active', 'invited', 'creation_pending', 'completed')
         LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.is_some())
}

/// Whether `user_id` is enrolled in any active course with an active assignment linked to `tool_proxy`.
pub async fn user_visible_to_tool_proxy(
    pool: &PgPool,
    user_id: i64,
    vendor_code: &str,
    product_code: &str,
    resource_type_codes: &[String],
) -> Result<bool, sqlx::Error> {
    if resource_type_codes.is_empty() {
        return Ok(false);
    }
    let row: Option<(i32,)> = sqlx::query_as(
        "SELECT 1 FROM enrollments e
         JOIN courses c ON c.id = e.course_id
         JOIN assignments a ON a.context_id = c.id AND a.context_type = 'Course'
         JOIN assignment_configuration_tool_lookups actl ON actl.assignment_id = a.id
         WHERE e.user_id = $1
           AND c.workflow_state NOT IN ('deleted')
           AND a.workflow_state NOT IN ('deleted', 'deleting', 'failed_to_duplicate')
           AND actl.tool_vendor_code = $2
           AND actl.tool_product_code = $3
           AND actl.tool_resource_type_code = ANY($4)
         LIMIT 1",
    )
    .bind(user_id)
    .bind(vendor_code)
    .bind(product_code)
    .bind(resource_type_codes)
    .fetch_optional(pool)
    .await?;
    Ok(row.is_some())
}

/// `group.participating_users` for `Lti::UsersApiController#group_index`.
pub async fn group_participating_users(
    pool: &PgPool,
    group_id: i64,
) -> Result<Vec<LtiUserRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "{LTI_USER_SELECT}
         JOIN group_memberships gm ON gm.user_id = u.id
         WHERE gm.group_id = $1 AND gm.workflow_state = 'accepted'
           AND u.workflow_state NOT IN ('deleted', 'rejected')
         ORDER BY u.id ASC"
    ))
    .bind(group_id)
    .fetch_all(pool)
    .await
}

/// Check if an assignment has any active assignment_overrides.
pub async fn assignment_has_overrides(pool: &PgPool, assignment_id: i64) -> Result<bool, sqlx::Error> {
    let row: Option<(i32,)> = sqlx::query_as(
        "SELECT 1 FROM assignment_overrides
         WHERE assignment_id = $1 AND workflow_state = 'active' LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.is_some())
}

// ============================================================================
// LTI Analytics (xAPI, Caliper), Logout, Turnitin, ErrorReport
// ============================================================================

pub async fn increment_enrollment_activity_time(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
    seconds: i64,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    sqlx::query(
        "UPDATE enrollments
         SET total_activity_time = COALESCE(total_activity_time, 0) + $3
         WHERE course_id = $1 AND user_id = $2",
    )
    .bind(scope.stored(course_id)?)
    .bind(scope.stored(user_id)?)
    .bind(seconds as i32)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

// write-safety: deferred until Rust answers (`asset_access::after_answer`)
#[allow(clippy::too_many_arguments)]
pub async fn log_asset_user_access(
    pool: &PgPool,
    user_id: i64,
    course_id: i64,
    root_account_id: i64,
    asset_code: &str,
    asset_group_code: &str,
    asset_category: &str,
    display_name: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    log_asset_user_access_in(pool, user_id, "Course", course_id, root_account_id, asset_code, asset_group_code, asset_category, display_name, now)
        .await
}

/// [`log_asset_user_access`] in any context (`Account`, `User`).
// write-safety: deferred until Rust answers (`asset_access::after_answer`)
#[allow(clippy::too_many_arguments)]
pub async fn log_asset_user_access_in(
    pool: &PgPool,
    user_id: i64,
    context_type: &'static str,
    course_id: i64,
    root_account_id: i64,
    asset_code: &str,
    asset_group_code: &str,
    asset_category: &str,
    display_name: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    log_asset_access_with_context(pool, user_id, context_type, course_id, root_account_id, asset_code,
        asset_group_code, asset_category, display_name, true, now).await
}

/// LTI analytics requests bring the user in a signed token. They never
/// set @context_membership, even for an enrolled student.
#[allow(clippy::too_many_arguments)]
pub async fn log_asset_access_with_context(
    pool: &PgPool,
    user_id: i64,
    context_type: &'static str,
    course_id: i64,
    root_account_id: i64,
    asset_code: &str,
    asset_group_code: &str,
    asset_category: &str,
    display_name: Option<&str>,
    loaded_membership: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let pool = pool.clone();
    let asset_code = asset_code.to_owned();
    let asset_group_code = crate::asset_access::local_asset_code(asset_group_code);
    let asset_category = asset_category.to_owned();
    let display_name = crate::asset_access::default_shard_display_name(course_id, display_name).map(str::to_owned);
    crate::asset_access::after_answer(async move {
        let pool = &pool;
        let asset_code = crate::asset_access::local_asset_code(&asset_code);
        let asset_code = asset_code.as_str();
        let asset_group_code = asset_group_code.as_str();
        let asset_category = asset_category.as_str();
        let display_name = display_name.as_deref();
        // `AssetUserAccess#log`'s `membership_type ||=` from `@context_membership`
        let membership_type = if loaded_membership {
            crate::calendar_web_rows::context_membership_type(pool, context_type, course_id, user_id).await?
        } else {
            None
        };
        let existing: Option<(i64,)> = sqlx::query_as(
            "SELECT id FROM asset_user_accesses
             WHERE user_id = $1 AND context_type = $4 AND context_id = $2
               AND asset_code = $3 LIMIT 1",
        )
        .bind(user_id)
        .bind(course_id)
        .bind(asset_code)
        .bind(context_type)
        .fetch_optional(pool)
        .await?;

        if let Some((id,)) = existing {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, 0).await?; let __r = sqlx::query(
                "UPDATE asset_user_accesses
                 SET view_score = COALESCE(view_score, 0) + 1, updated_at = $2, last_access = $2,
                     action_level = COALESCE(action_level, 'view'),
                     membership_type = COALESCE(membership_type, $3), display_name = $4
                 WHERE id = $1",
            )
            .bind(id)
            .bind(now)
            .bind(membership_type.as_deref())
            .bind(display_name)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
            crate::asset_access::record(id, false);
        } else {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, 0).await?; let __r = sqlx::query_scalar::<_, i64>(
                "INSERT INTO asset_user_accesses
                 (user_id, context_type, context_id, root_account_id, asset_code,
                  asset_group_code, asset_category, view_score, participate_score,
                  last_access, created_at, updated_at, action_level, membership_type, display_name)
                 VALUES ($1, $10, $2, $3, $4, $5, $6, 1, NULL, $7, $7, $7, 'view', $8, $9) RETURNING id",
            )
            .bind(scope.stored(user_id)?)
            .bind(scope.stored(course_id)?)
            .bind(scope.stored(root_account_id)?)
            .bind(asset_code)
            .bind(asset_group_code)
            .bind(asset_category)
            .bind(now)
            .bind(membership_type.as_deref())
            .bind(display_name)
            .bind(context_type)
            .fetch_one(&mut *scope.tx)
            .await?; scope.tx.commit().await?; Ok::<_, sqlx::Error>(__r) }
            .map(|id| crate::asset_access::record(id, false))?;
        }
        Ok(())
    })
    .await
}

pub async fn insert_page_view(
    pool: &PgPool,
    request_id: &str,
    user_id: i64,
    course_id: i64,
    account_id: i64,
    url: Option<&str>,
    interaction_seconds: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    sqlx::query(
        "INSERT INTO page_views
         (request_id, user_id, context_type, context_id, account_id, url,
          interaction_seconds, created_at, updated_at)
         VALUES ($1, $2, 'Course', $3, $4, $5, $6, $7, $7)",
    )
    .bind(request_id)
    .bind(scope.stored(user_id)?)
    .bind(scope.stored(course_id)?)
    .bind(scope.stored(account_id)?)
    .bind(url)
    .bind(interaction_seconds.map(|s| s as f64))
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn insert_error_report(
    pool: &PgPool,
    category: &str,
    message: &str,
    subject: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut tx = crate::shards::begin_write(pool).await?;
    sqlx::query(
        "INSERT INTO error_reports (category, message, subject, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $4)",
    )
    .bind(category)
    .bind(message)
    .bind(subject)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn pseudonym_exists(pool: &PgPool, id: i64) -> Result<bool, sqlx::Error> {
    let row: Option<(i32,)> =
        sqlx::query_as("SELECT 1 FROM pseudonyms WHERE id = $1")
            .bind(id)
            .fetch_optional(pool)
            .await?;
    Ok(row.is_some())
}

pub async fn disable_assignment_turnitin(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    sqlx::query("UPDATE assignments SET turnitin_enabled = false WHERE id = $1")
        .bind(scope.stored(assignment_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

// ============================================================================
// ContentTag / Lti::ResourceLink (for sessionless launch & launches)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct ContentTagRow {
    pub id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub content_id: Option<i64>,
    pub content_type: Option<String>,
    pub context_module_id: Option<i64>,
    pub tag_type: String,
    pub title: Option<String>,
    pub url: Option<String>,
    pub workflow_state: String,
}

pub async fn find_content_tag(pool: &PgPool, id: i64) -> Result<Option<ContentTagRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_id, context_type, content_id, content_type,
                context_module_id, tag_type, title, url, workflow_state
         FROM content_tags WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `content_tags.new_tab` (nil reads as false).
pub async fn content_tag_new_tab(pool: &PgPool, tag_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT COALESCE(new_tab, false) FROM content_tags WHERE id = $1")
        .bind(tag_id)
        .fetch_one(pool)
        .await
}

pub async fn find_assignment_external_tool_tag(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<ContentTagRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_id, context_type, content_id, content_type,
                context_module_id, tag_type, title, url, workflow_state
         FROM content_tags
         WHERE context_type = 'Assignment' AND context_id = $1
           AND tag_type = 'learning_outcomes' IS FALSE
           AND workflow_state <> 'deleted'
           AND content_type IN ('ContextExternalTool', 'Lti::MessageHandler')
         ORDER BY id DESC LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ResourceLinkRow {
    pub id: i64,
    pub context_external_tool_id: i64,
    pub workflow_state: String,
    pub root_account_id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub lookup_uuid: String,
    pub resource_link_uuid: String,
    pub url: Option<String>,
    pub lti_1_1_id: Option<String>,
    pub title: Option<String>,
}

pub async fn find_resource_link_by_lookup_uuid(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    lookup_uuid: &str,
) -> Result<Option<ResourceLinkRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_external_tool_id, workflow_state, root_account_id,
                context_id, context_type, lookup_uuid::text, resource_link_uuid::text,
                url, lti_1_1_id, title
         FROM lti_resource_links
         WHERE lookup_uuid::text = $1 AND context_type = $2 AND context_id = $3
           AND workflow_state = 'active'
         LIMIT 1",
    )
    .bind(lookup_uuid)
    .bind(context_type)
    .bind(context_id)
    .fetch_optional(pool)
    .await
}

// ============================================================================
// LTI launch role facts (`Lti::SubstitutionsHelper#current_lis_roles` & `#all_roles`)
// ============================================================================

#[derive(Clone, Debug, Default)]
pub struct UserLtiRoleFacts {
    /// `course.current_enrollments.where(user_id:)` types (non-rejected/completed/deleted/inactive).
    pub course_enrollment_types: Vec<String>,
    /// Whether the user has any active `AccountUser` in `context.account_chain`.
    pub has_context_account_admin: bool,
    /// Whether the user has any active `AccountUser` in `Account.site_admin`.
    pub is_site_admin: bool,
    /// Distinct active enrollment types for `user_id` across `root_account_id`.
    pub root_active_enrollment_types: Vec<String>,
    /// Whether the user has any active `AccountUser` in an active account under `root_account_id`.
    pub has_root_account_admin: bool,
}

pub async fn user_lti_role_facts(
    pool: &PgPool,
    user_id: i64,
    course_id: Option<i64>,
    context_account_ids: &[i64],
    root_account_id: i64,
) -> Result<UserLtiRoleFacts, sqlx::Error> {
    let course_enrollment_types: Vec<String> = if let Some(cid) = course_id {
        sqlx::query_scalar(
            "SELECT type
             FROM enrollments
             WHERE course_id = $1 AND user_id = $2
               AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
             ORDER BY id",
        )
        .bind(cid)
        .bind(user_id)
        .fetch_all(pool)
        .await?
    } else {
        Vec::new()
    };

    let has_context_account_admin: bool = if context_account_ids.is_empty() {
        false
    } else {
        sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM account_users
                WHERE user_id = $1 AND account_id = ANY($2) AND workflow_state = 'active'
            )",
        )
        .bind(user_id)
        .bind(context_account_ids)
        .fetch_one(pool)
        .await?
    };

    let is_site_admin: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1
            FROM account_users au
            INNER JOIN accounts a ON a.id = au.account_id
            WHERE au.user_id = $1 AND au.workflow_state = 'active'
              AND a.name = 'Site Admin' AND a.workflow_state = 'active'
              AND a.parent_account_id IS NULL AND (a.root_account_id IS NULL OR a.root_account_id = 0)
        )",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await?;

    // `user.enrollments` spans `associated_shards`, only the default shard
    // in OSS (as `user_associated_accounts`)
    let root_active_enrollment_types: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT type
         FROM enrollments
         WHERE root_account_id = $1 AND user_id = $2 AND workflow_state = 'active'
           AND id < $3",
    )
    .bind(root_account_id)
    .bind(user_id)
    .bind(canvas_core::id::IDS_PER_SHARD)
    .fetch_all(pool)
    .await?;

    let has_root_account_admin: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1
            FROM account_users au
            INNER JOIN accounts a ON a.id = au.account_id
            WHERE au.user_id = $1 AND au.workflow_state = 'active'
              AND a.workflow_state = 'active'
              AND (a.id = $2 OR a.root_account_id = $2)
        )",
    )
    .bind(user_id)
    .bind(root_account_id)
    .fetch_one(pool)
    .await?;

    Ok(UserLtiRoleFacts {
        course_enrollment_types,
        has_context_account_admin,
        is_site_admin,
        root_active_enrollment_types,
        has_root_account_admin: has_root_account_admin || is_site_admin,
    })
}

// ============================================================================
// LTI 2 Tool Settings (`lti_tool_settings`)
// ============================================================================

#[derive(Debug, Clone, FromRow)]
pub struct ToolSettingRow {
    pub id: i64,
    pub tool_proxy_id: i64,
    pub context_type: Option<String>,
    pub context_id: Option<i64>,
    pub resource_link_id: Option<String>,
    pub custom: Option<String>,
}

pub async fn find_tool_setting_by_id(
    pool: &PgPool,
    tool_proxy_id: i64,
    id: i64,
) -> Result<Option<ToolSettingRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(tool_proxy_id, 0) AS tool_proxy_id,
                context_type, context_id, resource_link_id, custom
         FROM lti_tool_settings
         WHERE tool_proxy_id = $1 AND id = $2
         LIMIT 1",
    )
    .bind(tool_proxy_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_tool_setting_by_scope(
    pool: &PgPool,
    tool_proxy_id: i64,
    context_type: Option<&str>,
    context_id: Option<i64>,
    resource_link_id: Option<&str>,
) -> Result<Option<ToolSettingRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(tool_proxy_id, 0) AS tool_proxy_id,
                context_type, context_id, resource_link_id, custom
         FROM lti_tool_settings
         WHERE tool_proxy_id = $1
           AND context_type IS NOT DISTINCT FROM $2
           AND context_id IS NOT DISTINCT FROM $3
           AND resource_link_id IS NOT DISTINCT FROM $4
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(tool_proxy_id)
    .bind(context_type)
    .bind(context_id)
    .bind(resource_link_id)
    .fetch_optional(pool)
    .await
}

pub async fn update_tool_setting_custom(
    pool: &PgPool,
    id: i64,
    custom: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query(
        "UPDATE lti_tool_settings
         SET custom = $2, updated_at = $3
         WHERE id = $1",
    )
    .bind(scope.stored(id)?)
    .bind(custom)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `context_external_tools.migration_id` for blueprint child restrictions.
pub async fn tool_migration_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as("SELECT id, migration_id FROM context_external_tools WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

/// `DeveloperKey.last.id`.
pub async fn last_developer_key_id(pool: &PgPool) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM developer_keys ORDER BY id DESC LIMIT 1")
        .fetch_optional(pool)
        .await
}

/// `AssignmentOverrideApplicator.assignment_overridden_for(assignment, user).due_at`
/// when every active override is ADHOC: `Err(())` for anything else.
/// `Ok(None)`: no override for the user sets a due date.
pub async fn adhoc_overridden_due_at(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
) -> Result<Result<Option<Option<NaiveDateTime>>, ()>, sqlx::Error> {
    let rows: Vec<(i64, Option<String>, Option<NaiveDateTime>, bool, bool)> = sqlx::query_as(
        "SELECT id, set_type, due_at, COALESCE(due_at_overridden, false), COALESCE(unassign_item, false)
         FROM assignment_overrides WHERE assignment_id = $1 AND workflow_state = 'active'",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await?;
    if rows.iter().any(|r| r.1.as_deref() != Some("ADHOC") || r.4) {
        return Ok(Err(()));
    }
    let module_overrides: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM assignment_overrides ao
           JOIN content_tags ct ON ct.context_module_id = ao.context_module_id
          WHERE ct.content_type = 'Assignment' AND ct.content_id = $1 AND ct.workflow_state <> 'deleted'
            AND ao.workflow_state = 'active')",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await?;
    if module_overrides {
        return Ok(Err(()));
    }
    let mine: Vec<i64> = sqlx::query_scalar(
        "SELECT assignment_override_id FROM assignment_override_students
         WHERE assignment_id = $1 AND user_id = $2 AND workflow_state = 'active'",
    )
    .bind(assignment_id)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    let dues: Vec<Option<NaiveDateTime>> =
        rows.iter().filter(|r| r.3 && mine.contains(&r.0)).map(|r| r.2).collect();
    if dues.is_empty() {
        return Ok(Ok(None));
    }
    // the most lenient date: no due date beats any date
    if dues.iter().any(Option::is_none) {
        return Ok(Ok(Some(None)));
    }
    Ok(Ok(Some(dues.into_iter().flatten().max())))
}

/// `users.lti_id` and `users.lti_context_id`.
pub async fn user_lti_ids(pool: &PgPool, user_id: i64) -> Result<(Option<String>, Option<String>), sqlx::Error> {
    let row: Option<(Option<String>, Option<String>)> =
        sqlx::query_as("SELECT lti_id, lti_context_id FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_optional(pool)
            .await?;
    Ok(row.unwrap_or((None, None)))
}

/// `user.past_lti_ids.find_by(context:)&.user_lti_id` (`User#lookup_lti_id`).
pub async fn find_past_lti_user_id(
    pool: &PgPool,
    user_id: i64,
    context_type: &str,
    context_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT user_lti_id FROM user_past_lti_ids
         WHERE user_id = $1 AND context_type = $2 AND context_id = $3 LIMIT 1",
    )
    .bind(user_id)
    .bind(context_type)
    .bind(context_id)
    .fetch_optional(pool)
    .await
}

/// A condition chained onto `Lti::ToolFinder#potential_matching_tools`, in
/// the order Rails chains it.
#[derive(Clone, Debug)]
pub enum ToolWhere {
    /// `.active`
    Active,
    /// `filter_by_unavailable_context_controls`:
    /// `scope.where(id: deployment_ids).or(scope.lti_1_1)`
    AvailableOr11(Vec<i64>),
    /// `.where(developer_key_id: id)`
    DeveloperKey(i64),
    /// `.where.not(id: id)`
    NotId(i64),
    /// `.where(lti_version: v)`
    Version(&'static str),
}

/// `Lti::ToolFinder#potential_matching_tools` and the scopes callers chain
/// onto it, as the exact SQL Rails sends. Rails' ORDER BY leaves ties
/// between equally ranked tools to PostgreSQL, so the same statement is the
/// only way to get the tool Rails picks.
#[derive(Clone, Debug)]
pub struct MatchingTools<'a> {
    /// `contexts_to_search`, closest first: (polymorphic name, id).
    pub contexts: &'a [(&'static str, i64)],
    pub prefer_1_1: bool,
    pub preferred_tool_id: Option<i64>,
    pub original_client_id: Option<i64>,
    pub wheres: Vec<ToolWhere>,
}

/// Rails' `where(column: ids)`: `= id` for one id, `IN (..)` for more,
/// `1=0` for none.
fn in_list(column: &str, ids: &[i64]) -> String {
    match ids {
        [] => "1=0".into(),
        [id] => format!("{column} = {id}"),
        _ => format!("{column} IN ({})", ids.iter().map(i64::to_string).collect::<Vec<_>>().join(", ")),
    }
}

impl MatchingTools<'_> {
    /// The relation's SQL, with `.not_duplicate` when `not_duplicate`.
    pub fn sql(&self, not_duplicate: bool) -> String {
        const T: &str = r#""context_external_tools""#;
        let values = self
            .contexts
            .iter()
            .enumerate()
            .map(|(i, (ty, id))| format!("({id},'{ty}',{i})"))
            .collect::<Vec<_>>()
            .join(",");
        // `where(context: [...])` groups the records by type, in order of
        // first appearance
        let mut types: Vec<(&str, Vec<i64>)> = Vec::new();
        for (ty, id) in self.contexts {
            match types.iter_mut().find(|(t, _)| t == ty) {
                Some((_, ids)) => ids.push(*id),
                None => types.push((ty, vec![*id])),
            }
        }
        let by_type: Vec<String> = types
            .iter()
            .map(|(ty, ids)| format!("{T}.\"context_type\" = '{ty}' AND {}", in_list(&format!("{T}.\"context_id\""), ids)))
            .collect();
        let mut wheres = vec![match by_type.as_slice() {
            [] => "1=0".to_string(),
            [one] => one.clone(),
            _ => format!("({})", by_type.join(" OR ")),
        }];
        for w in &self.wheres {
            wheres.push(match w {
                ToolWhere::Active => format!("{T}.\"workflow_state\" NOT IN ('deleted', 'disabled')"),
                ToolWhere::AvailableOr11(ids) => {
                    format!("({} OR {T}.\"lti_version\" = '1.1')", in_list(&format!("{T}.\"id\""), ids))
                }
                ToolWhere::DeveloperKey(id) => format!("{T}.\"developer_key_id\" = {id}"),
                ToolWhere::NotId(id) => format!("{T}.\"id\" != {id}"),
                ToolWhere::Version(v) => format!("{T}.\"lti_version\" = '{v}'"),
            });
        }
        if not_duplicate {
            wheres.push(format!("{T}.\"identity_hash\" != 'duplicate'"));
        }
        let mut order = vec![
            format!("CASE WHEN lti_version = '{}' THEN 1 ELSE 2 END", if self.prefer_1_1 { "1.1" } else { "1.3" }),
            "CASE WHEN identity_hash != 'duplicate' THEN 1 ELSE 2 END".to_string(),
            "context_order.ordering".to_string(),
            "CASE WHEN domain IS NOT NULL THEN 25 - ARRAY_LENGTH(STRING_TO_ARRAY(domain, '.'), 1) \
             ELSE CASE WHEN url IS NOT NULL THEN 25 ELSE 26 END END"
                .to_string(),
        ];
        if let Some(id) = self.preferred_tool_id {
            order.push(format!("CASE WHEN \"public\".\"context_external_tools\".id = {id} THEN 1 ELSE 2 END"));
        }
        if let Some(id) = self.original_client_id {
            order.insert(0, format!("CASE WHEN developer_key_id = {id} THEN 1 ELSE 2 END"));
        }
        format!(
            "SELECT {T}.* FROM \"public\".\"context_external_tools\" INNER JOIN (values {values}) as context_order \
             (context_id, class, ordering) ON \"public\".\"context_external_tools\".context_id = context_order.context_id \
             AND \"public\".\"context_external_tools\".context_type = context_order.class WHERE {} ORDER BY {}",
            wheres.join(" AND "),
            order.join(",")
        )
    }

    /// The relation's rows in the order PostgreSQL returns them to Rails.
    pub async fn load(&self, pool: &PgPool, not_duplicate: bool) -> Result<Vec<ExternalToolRow>, sqlx::Error> {
        if self.contexts.is_empty() {
            return Ok(Vec::new());
        }
        let sql = self.sql(not_duplicate);
        sqlx::query_as(&sql).fetch_all(pool).await
    }
}

/// Every tool (any workflow_state) in the given courses and accounts, for
/// `Lti::ToolFinder#potential_matching_tools`, which keeps deleted tools.
pub async fn tools_in_contexts_any_state(
    pool: &PgPool,
    course_ids: &[i64],
    account_ids: &[i64],
) -> Result<Vec<ExternalToolRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {TOOL_COLUMNS} FROM context_external_tools
         WHERE (context_type = 'Course' AND context_id = ANY($1))
            OR (context_type = 'Account' AND context_id = ANY($2))
         ORDER BY id"
    ))
    .bind(course_ids)
    .bind(account_ids)
    .fetch_all(pool)
    .await
}

/// The columns `Lti::LtiAssignmentCreator#convert` reads, for
/// `@context.assignments.active.find(id)`.
#[derive(Debug, Clone, FromRow)]
pub struct HomeworkAssignmentRow {
    pub id: i64,
    pub title: Option<String>,
    pub points_possible: Option<f64>,
    pub submission_types: Option<String>,
    pub allowed_extensions: Option<String>,
}

pub async fn find_active_course_assignment(
    pool: &PgPool,
    course_id: i64,
    id: i64,
) -> Result<Option<HomeworkAssignmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, title, points_possible, submission_types, allowed_extensions
         FROM assignments
         WHERE id = $1 AND context_type = 'Course' AND context_id = $2
           AND type = 'Assignment' AND workflow_state <> 'deleted'",
    )
    .bind(id)
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// `tool.progresses.where.not(workflow_state: "completed").first`: its `results` YAML.
pub async fn tool_running_progress_results(pool: &PgPool, tool_id: i64) -> Result<Option<Option<String>>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT results FROM progresses WHERE context_type = 'ContextExternalTool' AND context_id = $1
           AND workflow_state <> 'completed' ORDER BY id ASC LIMIT 1",
    )
    .bind(tool_id)
    .fetch_optional(pool)
    .await
}

/// `Delayed::Job.where(strand:).count`
pub async fn delayed_job_count_for_strand(pool: &PgPool, strand: &str) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT count(*) FROM public.delayed_jobs WHERE strand = $1")
        .bind(strand)
        .fetch_one(pool)
        .await
}

/// The `context_external_tools` columns `ContextExternalTool#as_json` prints
/// (every column but `shared_secret` and `settings`), in table order.
#[derive(Clone, Debug, FromRow)]
pub struct ToolModelRow {
    pub id: i64,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub domain: Option<String>,
    pub url: Option<String>,
    pub consumer_key: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub settings: Option<String>,
    pub workflow_state: Option<String>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub migration_id: Option<String>,
    pub cloned_item_id: Option<i64>,
    pub tool_id: Option<String>,
    pub not_selectable: Option<bool>,
    pub app_center_id: Option<String>,
    pub allow_membership_service_access: Option<bool>,
    pub developer_key_id: Option<i64>,
    pub root_account_id: Option<i64>,
    pub is_rce_favorite: Option<bool>,
    pub identity_hash: Option<String>,
    pub lti_version: Option<String>,
    pub unified_tool_id: Option<String>,
    pub unified_tool_id_needs_update: Option<bool>,
    pub unified_tool_id_last_updated_at: Option<NaiveDateTime>,
    pub lti_registration_id: Option<i64>,
    pub asset_processor_eula_required: Option<bool>,
    pub app_id: Option<i64>,
}

pub async fn tool_model_row(pool: &PgPool, id: i64) -> Result<Option<ToolModelRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_id, context_type, domain, url, consumer_key, name, description, settings, workflow_state,
           created_at, updated_at, migration_id, cloned_item_id, tool_id, not_selectable, app_center_id,
           allow_membership_service_access, developer_key_id, root_account_id, is_rce_favorite, identity_hash,
           lti_version, unified_tool_id, unified_tool_id_needs_update, unified_tool_id_last_updated_at,
           lti_registration_id, asset_processor_eula_required, app_id
         FROM context_external_tools WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// What a public 1.1 launch reads from the user beyond its name:
/// `avatar_image_url`, `avatar_image_source`, and the login's `sis_user_id`
/// (`LtiUserCreator`'s `sis_source_id`).
pub async fn user_public_launch_facts(
    pool: &PgPool,
    user_id: i64,
    pseudonym_id: Option<i64>,
) -> Result<(Option<String>, Option<String>, Option<String>), sqlx::Error> {
    let row: Option<(Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT u.avatar_image_url, u.avatar_image_source,
                (SELECT p.sis_user_id FROM pseudonyms p WHERE p.id = $2)
         FROM users u WHERE u.id = $1",
    )
    .bind(user_id)
    .bind(pseudonym_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.unwrap_or((None, None, None)))
}

/// `account.sis_source_id` for `$Canvas.account.sisSourceId`.
pub async fn account_sis_source_id(pool: &PgPool, account_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT sis_source_id FROM accounts WHERE id = $1")
        .bind(account_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

/// `Lti::Registration#lock_deploying?`.
pub async fn registration_locks_deploying(pool: &PgPool, id: i64) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query_scalar("SELECT lock_deploying FROM lti_registrations WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .unwrap_or(false))
}

/// `ContextExternalTool.active.where(root_account: root).find_by(consumer_key: key)&.shared_secret`.
pub async fn find_active_tool_secret_by_consumer_key(
    pool: &PgPool,
    root_account_id: i64,
    consumer_key: &str,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT shared_secret FROM context_external_tools
         WHERE workflow_state <> 'deleted' AND root_account_id = $1 AND consumer_key = $2
         LIMIT 1",
    )
    .bind(root_account_id)
    .bind(consumer_key)
    .fetch_optional(pool)
    .await
}

/// `Account#uuid` for `SiteAdminClientCredentialsProvider`.
pub async fn account_uuid(pool: &PgPool, account_id: i64) -> Result<Option<String>, sqlx::Error> {
    Ok(sqlx::query_scalar::<_, Option<String>>(
        "SELECT uuid FROM accounts WHERE id = $1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await?
    .flatten())
}

/// `DeveloperKey#internal_service` for `Lti::Concerns::ParentFrame`.
pub async fn developer_key_is_internal_service(pool: &PgPool, id: i64) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query_scalar::<_, bool>(
        "SELECT internal_service FROM developer_keys WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?
    .unwrap_or(false))
}

/// `Lti::MessageHandler.find(id).tool_proxy` -> `Option<Option<guid>>`.
pub async fn tool_proxy_guid_by_message_handler(
    pool: &PgPool,
    handler_id: i64,
) -> Result<Option<Option<String>>, sqlx::Error> {
    sqlx::query_scalar::<_, Option<String>>(
        "SELECT tp.guid FROM lti_message_handlers mh
         LEFT JOIN lti_tool_proxies tp ON tp.id = mh.tool_proxy_id
         WHERE mh.id = $1",
    )
    .bind(handler_id)
    .fetch_optional(pool)
    .await
}

/// `Lti::ToolProxy.find(id).guid`.
pub async fn tool_proxy_guid_by_id(pool: &PgPool, id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT guid FROM lti_tool_proxies WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `Lti::ResourceLink.create_with(context, tool, custom, url, title)` returning `lookup_uuid::text`.
#[allow(clippy::too_many_arguments)]
pub async fn insert_context_link(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    tool_id: i64,
    root_account_id: i64,
    url: Option<&str>,
    title: Option<&str>,
    custom: Option<&str>,
    now: NaiveDateTime,
) -> Result<String, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;
    let __res = {
    sqlx::query_scalar(
        "INSERT INTO lti_resource_links
           (created_at, updated_at, context_external_tool_id, workflow_state, root_account_id,
            context_id, context_type, custom, lookup_uuid, resource_link_uuid, url, title)
         VALUES ($1, $1, $2, 'active', $3, $4, $5, $6::jsonb, gen_random_uuid(), gen_random_uuid(), $7, $8)
         RETURNING lookup_uuid::text",
    )
    .bind(now)
    .bind(scope.stored(tool_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(scope.stored(context_id)?)
    .bind(context_type)
    .bind(custom)
    .bind(url)
    .bind(title)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `Lti::QuizzesNextHelper.unavailable_for_students?` enrollment check (returns true if launch IS allowed).
pub async fn quizzes_next_has_allowed_enrollment(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
    allow_completed: bool,
) -> Result<bool, sqlx::Error> {
    if allow_completed {
        sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM enrollments e
                WHERE e.course_id = $1 AND e.user_id = $2 AND e.workflow_state <> 'deleted'
                  AND (
                    e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')
                    OR (
                      e.type IN ('StudentEnrollment', 'StudentViewEnrollment', 'ObserverEnrollment')
                      AND e.workflow_state IN ('active', 'completed')
                    )
                  )
            )",
        )
        .bind(course_id)
        .bind(user_id)
        .fetch_one(pool)
        .await
    } else {
        sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM enrollments e
                LEFT JOIN enrollment_states es ON es.enrollment_id = e.id
                WHERE e.course_id = $1 AND e.user_id = $2 AND e.workflow_state <> 'deleted'
                  AND (
                    e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')
                    OR (
                      e.type IN ('StudentEnrollment', 'StudentViewEnrollment', 'ObserverEnrollment')
                      AND es.state = 'active'
                    )
                  )
            )",
        )
        .bind(course_id)
        .bind(user_id)
        .fetch_one(pool)
        .await
    }
}

/// `User#roles(root_account).include?("admin")` (`AccountUser` on root, subaccount, or site_admin).
pub async fn has_account_admin_role(
    pool: &PgPool,
    user_id: i64,
    root_account_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1
            FROM account_users au
            INNER JOIN accounts a ON a.id = au.account_id
            WHERE au.user_id = $1 AND au.workflow_state = 'active'
              AND (
                a.id = $2 OR a.root_account_id = $2
                OR (a.name = 'Site Admin' AND a.workflow_state = 'active'
                    AND a.parent_account_id IS NULL AND a.root_account_id IS NULL)
              )
        )",
    )
    .bind(user_id)
    .bind(root_account_id)
    .fetch_one(pool)
    .await
}

/// The three Lti::Migratable relations. Indirect batches include all
/// candidates before ToolFinder checks their URL.
#[derive(sqlx::FromRow)]
pub struct UpgradeCandidate {
    pub kind: String,
    pub direct: bool,
    pub id: i64,
    pub course_id: i64,
    pub migrated: bool,
    pub url: Option<String>,
}

pub async fn upgrade_candidates(
    pool: &PgPool, legacy: i64, course: Option<i64>, account: i64, root: i64,
) -> Result<Vec<UpgradeCandidate>, sqlx::Error> {
    sqlx::query_as(
        "WITH items AS (
           SELECT 'assignment' AS kind, t.content_id IS NOT NULL AS direct, a.id, a.context_id AS course_id,
                  a.root_account_id, false AS migrated, t.url
           FROM assignments a JOIN content_tags t ON t.context_type = 'Assignment' AND t.context_id = a.id
           WHERE a.context_type = 'Course' AND a.type = 'Assignment' AND a.workflow_state <> 'deleted'
             AND (t.content_id IS NULL OR (t.content_type = 'ContextExternalTool' AND t.content_id = $1))
           UNION ALL
           SELECT 'module', t.content_id IS NOT NULL, t.id, t.context_id, t.root_account_id, false, t.url
           FROM content_tags t WHERE t.context_type = 'Course' AND t.tag_type = 'context_module'
             AND t.workflow_state <> 'deleted'
             AND (t.content_id IS NULL OR (t.content_type = 'ContextExternalTool' AND t.content_id = $1))
           UNION ALL
           SELECT 'collaboration', false, c.id, c.context_id, c.root_account_id,
                  c.resource_link_lookup_uuid IS NOT NULL, c.url
           FROM collaborations c WHERE c.type = 'ExternalToolCollaboration'
             AND c.context_type = 'Course' AND c.workflow_state <> 'deleted'
         )
         SELECT kind, direct, id, course_id, migrated, url FROM items
         WHERE CASE WHEN $2::bigint IS NOT NULL THEN course_id = $2
                    WHEN $3::bigint = $4::bigint THEN root_account_id = $4
                    ELSE course_id IN (SELECT c.id FROM course_account_associations ca
                       JOIN courses c ON c.id = ca.course_id WHERE ca.account_id = $3 AND c.workflow_state <> 'deleted') END
         ORDER BY CASE kind WHEN 'assignment' THEN 0 WHEN 'module' THEN 1 ELSE 2 END, direct DESC, id",
    )
    .bind(legacy).bind(course).bind(account).bind(root)
    .fetch_all(pool).await
}

/// `migrate_to_1_3_if_needed!` reads `external_tool?` off the assignment.
pub async fn assignment_submission_types(pool: &PgPool, assignment: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT submission_types FROM assignments WHERE id = $1")
        .bind(assignment)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

/// A module item as `ContentTag#migrate_to_1_3_if_needed!` reads it.
#[derive(Clone, Debug, FromRow)]
pub struct ModuleTagMigration {
    pub url: Option<String>,
    pub content_type: Option<String>,
    pub context_module_id: Option<i64>,
    pub migration_id: Option<String>,
    /// `associated_asset_lti_resource_link&.lti_1_1_id`
    pub link_lti_1_1_id: Option<String>,
}

pub async fn module_tag_migration(pool: &PgPool, tag: i64) -> Result<Option<ModuleTagMigration>, sqlx::Error> {
    sqlx::query_as(
        "SELECT t.url, t.content_type, t.context_module_id, t.migration_id,
                (SELECT l.lti_1_1_id FROM lti_resource_links l
                  WHERE t.associated_asset_type = 'Lti::ResourceLink' AND l.id = t.associated_asset_id) AS link_lti_1_1_id
         FROM content_tags t WHERE t.id = $1",
    )
    .bind(tag)
    .fetch_optional(pool)
    .await
}

/// `update!(associated_asset: rl, content: tool)` with `default_values`
/// and the URL `validates_as_url` keeps.
pub async fn migrate_module_tag(
    pool: &PgPool, tag: i64, link: i64, tool: i64, tool_name: &str, url: Option<&str>, now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, link).await?;
    sqlx::query(
        "UPDATE content_tags SET associated_asset_type = 'Lti::ResourceLink', associated_asset_id = $2,
                content_type = 'ContextExternalTool', content_id = $3, url = $4, title = COALESCE(title, $5),
                comments = CASE WHEN comments IS NULL OR comments = 'Comments' THEN '' ELSE comments END,
                updated_at = $6
         WHERE id = $1",
    )
    .bind(scope.stored(tag)?).bind(scope.stored(link)?).bind(scope.stored(tool)?).bind(url).bind(tool_name).bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn set_collaboration_lookup(
    pool: &PgPool, collaboration: i64, link: i64, now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE collaborations c SET resource_link_lookup_uuid = l.lookup_uuid, updated_at = $3
         FROM lti_resource_links l WHERE c.id = $1 AND l.id = $2",
    )
    .bind(collaboration).bind(link).bind(now).execute(pool).await?;
    Ok(())
}

/// mark_migration_completed updates workflow_state directly, without
/// firing Progress#complete (which also sets completion to 100).
pub async fn complete_upgrade(
    conn: &mut sqlx::PgConnection, progress_id: i64, now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE progresses SET workflow_state = 'completed', updated_at = $2 WHERE id = $1")
        .bind(progress_id).bind(now).execute(conn).await?;
    Ok(())
}

/// ContextExternalTool#destroy runs the dependent callbacks before save!.
/// EstimatedDuration is hard deleted. The four LTI associations instead
/// use Canvas::SoftDeletable, including each processor's reports.
pub async fn destroy_tool_dependents(
    conn: &mut sqlx::PgConnection,
    tool_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "WITH handlers AS (
           UPDATE lti_notice_handlers SET workflow_state = 'deleted', updated_at = $2
           WHERE context_external_tool_id = $1 AND workflow_state <> 'deleted'
         ), processors AS (
           UPDATE lti_asset_processors SET workflow_state = 'deleted', updated_at = $2
           WHERE context_external_tool_id = $1 AND workflow_state <> 'deleted' RETURNING id
         ), reports AS (
           UPDATE lti_asset_reports SET workflow_state = 'deleted', updated_at = $2
           WHERE lti_asset_processor_id IN (SELECT id FROM processors) AND workflow_state <> 'deleted'
         ), acceptances AS (
           UPDATE lti_asset_processor_eula_acceptances SET workflow_state = 'deleted', updated_at = $2
           WHERE context_external_tool_id = $1 AND workflow_state <> 'deleted'
         )
         DELETE FROM estimated_durations WHERE external_tool_id = $1",
    )
    .bind(tool_id)
    .bind(now)
    .execute(conn)
    .await?;
    Ok(())
}

/// `Account.find_by(uuid:)`, any account.
pub async fn account_id_by_uuid(pool: &PgPool, uuid: &str) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM accounts WHERE uuid = $1 LIMIT 1").bind(uuid).fetch_optional(pool).await
}

/// The course of `Assignment.find(id)`.
pub async fn assignment_course_id(pool: &PgPool, id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT context_id FROM assignments WHERE id = $1 AND context_type = 'Course'")
        .bind(id)
        .fetch_optional(pool)
        .await
}
