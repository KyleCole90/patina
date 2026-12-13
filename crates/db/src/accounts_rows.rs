//! Postgres queries for the `accounts` route group:
//! `accounts`, `sub_accounts`, `admins`, `role_overrides`,
//! `account_notifications`, `account_reports`, `csp_settings`,
//! `shared_brand_configs`, `alerts`, `terms_of_services`.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool, QueryBuilder};

/// Full account row for `accounts` group read/write handlers.
#[derive(Clone, Debug, FromRow)]
pub struct AccountRow {
    pub id: i64,
    pub name: Option<String>,
    pub parent_account_id: Option<i64>,
    pub root_account_id: i64,
    pub workflow_state: String,
    pub sis_source_id: Option<String>,
    pub sis_batch_id: Option<i64>,
    pub integration_id: Option<String>,
    pub default_time_zone: Option<String>,
    pub default_storage_quota: Option<i64>,
    pub default_user_storage_quota: Option<i64>,
    pub default_group_storage_quota: Option<i64>,
    pub allowed_services: Option<String>,
    pub settings: Option<String>,
    pub uuid: Option<String>,
    pub default_locale: Option<String>,
    pub stuck_sis_fields: Option<String>,
    pub lti_guid: Option<String>,
    pub course_template_id: Option<i64>,
    pub brand_config_md5: Option<String>,
    pub allow_sis_import: Option<bool>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

impl AccountRow {
    pub fn is_root(&self) -> bool {
        self.root_account_id == 0
    }

    pub fn resolved_root_account_id(&self) -> i64 {
        if self.root_account_id == 0 {
            self.id
        } else {
            self.root_account_id
        }
    }
}

pub async fn is_multi_shard(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT count(*) > 1 FROM public.switchman_shards")
        .fetch_one(pool)
        .await
}

pub async fn find_account(pool: &PgPool, id: i64) -> Result<Option<AccountRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, parent_account_id, root_account_id, workflow_state,
                sis_source_id, sis_batch_id, integration_id, default_time_zone,
                default_storage_quota, default_user_storage_quota, default_group_storage_quota,
                allowed_services, settings, uuid, default_locale, stuck_sis_fields,
                lti_guid, course_template_id, brand_config_md5, allow_sis_import,
                created_at, updated_at
         FROM public.accounts
         WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_active_account_by_sis(
    pool: &PgPool,
    root_account_id: i64,
    sis_source_id: &str,
) -> Result<Option<AccountRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, parent_account_id, root_account_id, workflow_state,
                sis_source_id, sis_batch_id, integration_id, default_time_zone,
                default_storage_quota, default_user_storage_quota, default_group_storage_quota,
                allowed_services, settings, uuid, default_locale, stuck_sis_fields,
                lti_guid, course_template_id, brand_config_md5, allow_sis_import,
                created_at, updated_at
         FROM public.accounts
         WHERE root_account_id = $1 AND sis_source_id = $2 AND workflow_state <> 'deleted'
         LIMIT 1",
    )
    .bind(root_account_id)
    .bind(sis_source_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_active_account_by_integration_id(
    pool: &PgPool,
    root_account_id: i64,
    integration_id: &str,
) -> Result<Option<AccountRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, parent_account_id, root_account_id, workflow_state,
                sis_source_id, sis_batch_id, integration_id, default_time_zone,
                default_storage_quota, default_user_storage_quota, default_group_storage_quota,
                allowed_services, settings, uuid, default_locale, stuck_sis_fields,
                lti_guid, course_template_id, brand_config_md5, allow_sis_import,
                created_at, updated_at
         FROM public.accounts
         WHERE root_account_id = $1 AND integration_id = $2 AND workflow_state <> 'deleted'
         LIMIT 1",
    )
    .bind(root_account_id)
    .bind(integration_id)
    .fetch_optional(pool)
    .await
}

pub async fn account_chain(pool: &PgPool, id: i64) -> Result<Vec<AccountRow>, sqlx::Error> {
    sqlx::query_as(
        "WITH RECURSIVE c AS (
             SELECT id, name, parent_account_id, root_account_id, workflow_state,
                    sis_source_id, sis_batch_id, integration_id, default_time_zone,
                    default_storage_quota, default_user_storage_quota, default_group_storage_quota,
                    allowed_services, settings, uuid, default_locale, stuck_sis_fields,
                    lti_guid, course_template_id, brand_config_md5, allow_sis_import,
                    created_at, updated_at, 0 AS depth
             FROM public.accounts WHERE id = $1
             UNION ALL
             SELECT a.id, a.name, a.parent_account_id, a.root_account_id, a.workflow_state,
                    a.sis_source_id, a.sis_batch_id, a.integration_id, a.default_time_zone,
                    a.default_storage_quota, a.default_user_storage_quota, a.default_group_storage_quota,
                    a.allowed_services, a.settings, a.uuid, a.default_locale, a.stuck_sis_fields,
                    a.lti_guid, a.course_template_id, a.brand_config_md5, a.allow_sis_import,
                    a.created_at, a.updated_at, c.depth + 1
             FROM public.accounts a
             JOIN c ON a.id = c.parent_account_id
             WHERE c.depth < 64
         )
         SELECT id, name, parent_account_id, root_account_id, workflow_state,
                sis_source_id, sis_batch_id, integration_id, default_time_zone,
                default_storage_quota, default_user_storage_quota, default_group_storage_quota,
                allowed_services, settings, uuid, default_locale, stuck_sis_fields,
                lti_guid, course_template_id, brand_config_md5, allow_sis_import,
                created_at, updated_at
         FROM c ORDER BY depth ASC",
    )
    .bind(id)
    .fetch_all(pool)
    .await
}

pub async fn user_is_fake_student(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT workflow_state = 'fake_student' FROM public.users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .map(|o| o.unwrap_or(false))
}

/// Active accounts where `user_id` has an active `account_users` row,
/// ordered by `name, id` (for `all_paginatable_accounts`) or `id` (for `adminable_accounts`).
pub async fn user_adminable_account_ids(
    pool: &PgPool,
    user_id: i64,
    order_by_name: bool,
) -> Result<Vec<i64>, sqlx::Error> {
    let sql = if order_by_name {
        "SELECT a.id FROM public.accounts a
         WHERE a.workflow_state <> 'deleted'
           AND a.id IN (
               SELECT DISTINCT au.account_id
               FROM public.account_users au
               WHERE au.user_id = $1 AND au.workflow_state = 'active'
           )
         ORDER BY a.name ASC, a.id ASC"
    } else {
        "SELECT a.id FROM public.accounts a
         WHERE a.workflow_state <> 'deleted'
           AND a.id IN (
               SELECT DISTINCT au.account_id
               FROM public.account_users au
               WHERE au.user_id = $1 AND au.workflow_state = 'active'
           )
         ORDER BY a.id ASC"
    };
    sqlx::query_scalar(sql).bind(user_id).fetch_all(pool).await
}

/// Active root accounts for the given account IDs.
pub async fn root_accounts_for_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<AccountRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, parent_account_id, root_account_id, workflow_state,
                sis_source_id, sis_batch_id, integration_id, default_time_zone,
                default_storage_quota, default_user_storage_quota, default_group_storage_quota,
                allowed_services, settings, uuid, default_locale, stuck_sis_fields,
                lti_guid, course_template_id, brand_config_md5, allow_sis_import,
                created_at, updated_at
         FROM public.accounts
         WHERE workflow_state <> 'deleted'
           AND id IN (
               SELECT DISTINCT COALESCE(NULLIF(root_account_id, 0), id)
               FROM public.accounts
               WHERE workflow_state <> 'deleted' AND id = ANY($1)
           )",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn user_has_active_account_user(
    pool: &PgPool,
    user_id: i64,
    account_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM public.account_users
             WHERE user_id = $1 AND account_id = $2 AND workflow_state = 'active'
         )",
    )
    .bind(user_id)
    .bind(account_id)
    .fetch_one(pool)
    .await
}

pub async fn active_account_ids_ordered_by_name(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT id FROM public.accounts
         WHERE workflow_state <> 'deleted' AND id = ANY($1)
         ORDER BY name ASC, id ASC",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// Direct active sub-accounts of `parent_id`, ordered by id or ICU collation of name.
pub async fn sub_accounts_direct(
    pool: &PgPool,
    parent_id: i64,
    order_by_name: bool,
) -> Result<Vec<i64>, sqlx::Error> {
    let sql = if order_by_name {
        "SELECT id FROM public.accounts
         WHERE parent_account_id = $1 AND workflow_state <> 'deleted'
         ORDER BY name COLLATE \"und-x-icu\" ASC, id ASC"
    } else {
        "SELECT id FROM public.accounts
         WHERE parent_account_id = $1 AND workflow_state <> 'deleted'
         ORDER BY id ASC"
    };
    sqlx::query_scalar(sql).bind(parent_id).fetch_all(pool).await
}

/// `Account.active.sub_accounts_recursive(parent_id)` (SQL `UNION`, tier by tier).
pub async fn sub_accounts_recursive_ids(
    pool: &PgPool,
    parent_id: i64,
    offset: i64,
    limit: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE t AS (
             SELECT id, parent_account_id FROM public.accounts
             WHERE workflow_state <> 'deleted' AND parent_account_id = $1
             UNION
             SELECT a.id, a.parent_account_id FROM public.accounts a
             INNER JOIN t ON a.parent_account_id = t.id
             WHERE a.workflow_state <> 'deleted'
         )
         SELECT id FROM t
         OFFSET $2 LIMIT $3",
    )
    .bind(parent_id)
    .bind(offset)
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// All recursive active sub-account IDs under `parent_id` (no limit/offset).
pub async fn all_sub_accounts_recursive_ids(
    pool: &PgPool,
    parent_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE t AS (
             SELECT id, parent_account_id FROM public.accounts
             WHERE workflow_state <> 'deleted' AND parent_account_id = $1
             UNION
             SELECT a.id, a.parent_account_id FROM public.accounts a
             INNER JOIN t ON a.parent_account_id = t.id
             WHERE a.workflow_state <> 'deleted'
         )
         SELECT id FROM t",
    )
    .bind(parent_id)
    .fetch_all(pool)
    .await
}

/// `Account.multi_parent_sub_accounts_recursive(parent_ids)` (`include_parents: true`).
pub async fn multi_parent_sub_accounts_recursive_ids(
    pool: &PgPool,
    parent_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if parent_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "WITH RECURSIVE t AS (
             SELECT id, parent_account_id FROM public.accounts
             WHERE id = ANY($1)
             UNION
             SELECT a.id, a.parent_account_id FROM public.accounts a
             INNER JOIN t ON a.parent_account_id = t.id
         )
         SELECT id FROM t",
    )
    .bind(parent_ids)
    .fetch_all(pool)
    .await
}

/// Accounts accessible through admin course enrollments (`accounts#course_accounts`),
/// ordered by `name, id` for `Account::Bookmarker`.
pub async fn course_accounts_for_user(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name FROM public.accounts
         WHERE id IN (
             SELECT DISTINCT a.id
             FROM public.accounts a
             INNER JOIN public.courses c ON c.account_id = a.id
             INNER JOIN public.enrollments e ON e.course_id = c.id
             WHERE e.user_id = $1
               AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')
               AND (
                   c.workflow_state IN ('created', 'claimed')
                   OR (e.workflow_state = 'active' AND c.workflow_state = 'available')
               )
         )
         ORDER BY name ASC, id ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `TermsOfService` row + content for `acceptable_use_policy`.
#[derive(Clone, Debug, FromRow)]
pub struct TosRow {
    pub id: i64,
    pub terms_type: String,
    pub content: Option<String>,
}

pub async fn find_terms_of_service(
    pool: &PgPool,
    root_account_id: i64,
) -> Result<Option<TosRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT tos.id, tos.terms_type, c.content
         FROM public.terms_of_services tos
         LEFT JOIN public.terms_of_service_contents c ON c.id = tos.terms_of_service_content_id
         WHERE tos.account_id = $1 AND tos.workflow_state <> 'deleted'
         LIMIT 1",
    )
    .bind(root_account_id)
    .fetch_optional(pool)
    .await
}

pub async fn create_default_terms_of_service(
    pool: &PgPool,
    root_account_id: i64,
    passive: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO public.terms_of_services
             (account_id, terms_type, passive, workflow_state, created_at, updated_at)
         VALUES ($1, 'default', $2, 'active', $3, $3)
         ON CONFLICT DO NOTHING",
    )
    .bind(root_account_id)
    .bind(passive)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

/// Find direct sub-account by id or name under `root_account_id` (for `manually_created_courses_account`).
pub async fn find_direct_sub_account_by_id(
    pool: &PgPool,
    parent_id: i64,
    child_id: i64,
) -> Result<Option<AccountRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, parent_account_id, root_account_id, workflow_state,
                sis_source_id, sis_batch_id, integration_id, default_time_zone,
                default_storage_quota, default_user_storage_quota, default_group_storage_quota,
                allowed_services, settings, uuid, default_locale, stuck_sis_fields,
                lti_guid, course_template_id, brand_config_md5, allow_sis_import,
                created_at, updated_at
         FROM public.accounts
         WHERE parent_account_id = $1 AND id = $2 AND workflow_state <> 'deleted'
         LIMIT 1",
    )
    .bind(parent_id)
    .bind(child_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_direct_sub_account_by_name(
    pool: &PgPool,
    parent_id: i64,
    name: &str,
) -> Result<Option<AccountRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, parent_account_id, root_account_id, workflow_state,
                sis_source_id, sis_batch_id, integration_id, default_time_zone,
                default_storage_quota, default_user_storage_quota, default_group_storage_quota,
                allowed_services, settings, uuid, default_locale, stuck_sis_fields,
                lti_guid, course_template_id, brand_config_md5, allow_sis_import,
                created_at, updated_at
         FROM public.accounts
         WHERE parent_account_id = $1 AND name = $2 AND workflow_state <> 'deleted'
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(parent_id)
    .bind(name)
    .fetch_optional(pool)
    .await
}

/// Check if `course_id` is a non-deleted template course in `root_account_id`.
pub async fn find_template_course(
    pool: &PgPool,
    root_account_id: i64,
    course_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.courses
         WHERE id = $1 AND root_account_id = $2 AND template = true AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .bind(root_account_id)
    .fetch_optional(pool)
    .await
}

/// Distinct notification category names from `notifications` table.
pub async fn notification_categories(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT DISTINCT category FROM public.notifications WHERE category IS NOT NULL")
        .fetch_all(pool)
        .await
}

/// Update mutable columns on `accounts` (`account.save`: a save that
/// changes nothing issues no `UPDATE`).
#[allow(clippy::too_many_arguments)]
pub async fn update_account_row(
    pool: &PgPool,
    id: i64,
    name: Option<&str>,
    sis_source_id: Option<&str>,
    default_time_zone: Option<&str>,
    default_storage_quota: Option<i64>,
    default_user_storage_quota: Option<i64>,
    default_group_storage_quota: Option<i64>,
    allowed_services: Option<&str>,
    settings: Option<&str>,
    course_template_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.accounts
         SET name = $2,
             sis_source_id = $3,
             default_time_zone = $4,
             default_storage_quota = $5,
             default_user_storage_quota = $6,
             default_group_storage_quota = $7,
             allowed_services = $8,
             settings = $9,
             course_template_id = $10,
             updated_at = $11
         WHERE id = $1
           AND (name, sis_source_id, default_time_zone, default_storage_quota, default_user_storage_quota,
                default_group_storage_quota, allowed_services, settings, course_template_id)
               IS DISTINCT FROM ($2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(id)
    .bind(name)
    .bind(sis_source_id)
    .bind(default_time_zone)
    .bind(default_storage_quota)
    .bind(default_user_storage_quota)
    .bind(default_group_storage_quota)
    .bind(allowed_services)
    .bind(settings)
    .bind(course_template_id)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

/// Update `accounts.settings` and `updated_at` only.
pub async fn update_account_settings(
    pool: &PgPool,
    id: i64,
    settings: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE public.accounts SET settings = $2, updated_at = $3 WHERE id = $1")
        .bind(id)
        .bind(settings)
        .bind(now)
        .execute(pool)
        .await?;
    Ok(())
}

/// Check if an active account with the given `sis_source_id` already exists in `root_account_id`
/// (excluding `exclude_id`).
pub async fn sis_source_id_taken(
    pool: &PgPool,
    root_account_id: i64,
    sis_source_id: &str,
    exclude_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM public.accounts
             WHERE root_account_id = $1
               AND sis_source_id = $2
               AND workflow_state <> 'deleted'
               AND ($3::bigint IS NULL OR id <> $3)
         )",
    )
    .bind(root_account_id)
    .bind(sis_source_id)
    .bind(exclude_id)
    .fetch_one(pool)
    .await
}

/// Create a new sub-account under `parent_account_id` / `root_account_id`:
/// `ensure_defaults` (`lti_guid` from the uuid, `name` without `\r`) and the
/// SIS stickiness of a save outside a SIS batch.
#[allow(clippy::too_many_arguments)]
pub async fn create_sub_account(
    pool: &PgPool,
    name: &str,
    parent_account_id: i64,
    root_account_id: i64,
    sis_source_id: Option<&str>,
    default_storage_quota: Option<i64>,
    default_user_storage_quota: Option<i64>,
    default_group_storage_quota: Option<i64>,
    uuid: &str,
    lti_context_id: &str,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO public.accounts (
             name, parent_account_id, root_account_id, workflow_state,
             sis_source_id, default_storage_quota, default_user_storage_quota,
             default_group_storage_quota, uuid, lti_context_id, lti_guid,
             stuck_sis_fields, account_calendar_subscription_type, account_calendar_visible,
             created_at, updated_at
         )
         VALUES ($1, $2, $3, 'active', $4, $5, $6, $7, $8, $9, $8 || ':canvas-lms',
                 'name,parent_account_id', 'manual', false, $10, $10)
         RETURNING id",
    )
    .bind(name.replace('\r', ""))
    .bind(parent_account_id)
    .bind(root_account_id)
    .bind(sis_source_id)
    .bind(default_storage_quota)
    .bind(default_user_storage_quota)
    .bind(default_group_storage_quota)
    .bind(uuid)
    .bind(lti_context_id)
    .bind(now)
    .fetch_one(pool)
    .await
}

pub async fn update_sub_account(
    pool: &PgPool,
    id: i64,
    name: Option<&str>,
    default_storage_quota: Option<i64>,
    default_user_storage_quota: Option<i64>,
    default_group_storage_quota: Option<i64>,
    stuck_sis_fields: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.accounts
         SET name = $2,
             default_storage_quota = $3,
             default_user_storage_quota = $4,
             default_group_storage_quota = $5,
             stuck_sis_fields = $6,
             updated_at = $7
         WHERE id = $1",
    )
    .bind(id)
    .bind(name)
    .bind(default_storage_quota)
    .bind(default_user_storage_quota)
    .bind(default_group_storage_quota)
    .bind(stuck_sis_fields)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn sub_account_has_active_courses(
    pool: &PgPool,
    account_id: i64,
    is_root: bool,
) -> Result<bool, sqlx::Error> {
    let sql = if is_root {
        "SELECT EXISTS(
             SELECT 1 FROM public.courses
             WHERE root_account_id = $1 AND workflow_state <> 'deleted'
         )"
    } else {
        "SELECT EXISTS(
             SELECT 1 FROM public.courses c
             WHERE c.workflow_state <> 'deleted'
               AND EXISTS (
                   SELECT 1 FROM public.course_account_associations caa
                   WHERE caa.account_id = $1 AND caa.course_section_id IS NULL AND caa.course_id = c.id
               )
         )"
    };
    sqlx::query_scalar(sql).bind(account_id).fetch_one(pool).await
}

pub async fn sub_account_has_active_children(
    pool: &PgPool,
    account_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM public.accounts
             WHERE parent_account_id = $1 AND workflow_state <> 'deleted'
         )",
    )
    .bind(account_id)
    .fetch_one(pool)
    .await
}

/// Soft-delete a sub-account (`Account#destroy`), marking its `account_users` deleted
/// and `lti_context_controls` deleted_with_context.
pub async fn destroy_sub_account(
    pool: &PgPool,
    account_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE public.account_users SET workflow_state = 'deleted' WHERE account_id = $1")
        .bind(account_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE public.lti_context_controls
         SET workflow_state = 'deleted_with_context', updated_at = $2
         WHERE account_id = $1 AND workflow_state = 'active'",
    )
    .bind(account_id)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE public.accounts
         SET workflow_state = 'deleted', deleted_at = $2, updated_at = $2
         WHERE id = $1",
    )
    .bind(account_id)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

// ============================================================================
// `accounts#courses_api` query builder
// ============================================================================

/// Source class and destination association from CopiedAssets.
#[derive(Clone, Copy, Debug)]
pub enum CopiedAsset {
    Page,
    Assignment,
    Tool,
    File,
    ModuleItem,
}

impl CopiedAsset {
    fn table(self) -> &'static str {
        match self {
            Self::Page => "wiki_pages",
            Self::Assignment => "assignments",
            Self::Tool => "context_external_tools",
            Self::File => "attachments",
            Self::ModuleItem => "content_tags",
        }
    }

    pub async fn exists(self, pool: &PgPool, id: i64) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(&format!("SELECT EXISTS(SELECT 1 FROM public.{} WHERE id = $1)", self.table()))
            .bind(id).fetch_one(pool).await
    }
}

pub async fn course_passback_status(
    pool: &PgPool, course_id: i64,
) -> Result<Option<crate::enrollments_store::PassbackStatusRow>, sqlx::Error> {
    sqlx::query_as("SELECT id, course_id, course_section_id, status, message, grades_posted_at
                    FROM public.sis_post_grades_statuses WHERE course_id = $1 ORDER BY id DESC LIMIT 1")
        .bind(course_id).fetch_optional(pool).await
}

#[derive(Clone, Debug)]
pub struct CoursesApiFilter {
    pub account_id: i64,
    pub is_root: bool,
    pub include_crosslisted: bool,
    pub states: Vec<String>,
    pub with_enrollments: Option<bool>,
    pub enrollment_workflow_states: Option<Vec<String>>,
    pub enrollment_types: Option<Vec<String>>,
    pub completed: Option<bool>,
    pub blueprint: Option<bool>,
    pub blueprint_associated: Option<bool>,
    pub public: Option<bool>,
    pub homeroom: bool,
    pub career_learning_library_only: Option<bool>,
    pub starts_before: Option<NaiveDateTime>,
    pub ends_after: Option<NaiveDateTime>,
    pub by_teachers: Option<Vec<i64>>,
    pub by_subaccounts: Option<Vec<i64>>,
    pub enrollment_term_ids: Option<Vec<i64>>,
    pub search_term: Option<String>,
    pub search_by_teacher: bool,
    pub search_can_read_sis: bool,
    pub search_id: Option<i64>,
    pub copied_asset: Option<(CopiedAsset, String)>,
    pub sort: Option<String>,
    pub order_desc: Option<bool>,
    pub now: NaiveDateTime,
}

fn push_courses_from_and_where(qb: &mut QueryBuilder<'_, sqlx::Postgres>, f: &CoursesApiFilter) {
    qb.push(" FROM public.courses");
    if let Some((kind, key)) = &f.copied_asset {
        qb.push(" INNER JOIN public.").push(kind.table())
            .push(" AS copied ON copied.context_id = public.courses.id AND copied.context_type = 'Course' AND copied.migration_id = ")
            .push_bind(key.clone());
        if matches!(kind, CopiedAsset::ModuleItem) {
            qb.push(" AND copied.tag_type = 'context_module'");
        }
    }
    if f.completed.is_some() || f.starts_before.is_some() || f.ends_after.is_some() {
        qb.push(" INNER JOIN public.enrollment_terms ON public.enrollment_terms.id = public.courses.enrollment_term_id");
    }
    if let Some(bp) = f.blueprint {
        if bp {
            qb.push(" INNER JOIN public.master_courses_master_templates ON public.master_courses_master_templates.course_id = public.courses.id");
        } else {
            qb.push(" LEFT OUTER JOIN public.master_courses_master_templates ON public.master_courses_master_templates.course_id = public.courses.id");
        }
    }
    if let Some(bpa) = f.blueprint_associated {
        if bpa {
            qb.push(" INNER JOIN public.master_courses_child_subscriptions ON public.master_courses_child_subscriptions.child_course_id = public.courses.id");
        } else {
            qb.push(" LEFT OUTER JOIN public.master_courses_child_subscriptions ON public.master_courses_child_subscriptions.child_course_id = public.courses.id");
        }
    }

    qb.push(" WHERE ");
    if f.is_root {
        qb.push("public.courses.root_account_id = ");
        qb.push_bind(f.account_id);
    } else if f.include_crosslisted {
        qb.push("EXISTS (SELECT 1 FROM public.course_account_associations WHERE course_account_associations.account_id = ");
        qb.push_bind(f.account_id);
        qb.push(" AND course_account_associations.course_id = public.courses.id)");
    } else {
        qb.push("EXISTS (SELECT 1 FROM public.course_account_associations WHERE course_account_associations.account_id = ");
        qb.push_bind(f.account_id);
        qb.push(" AND course_account_associations.course_section_id IS NULL AND course_account_associations.course_id = public.courses.id)");
    }

    qb.push(" AND public.courses.workflow_state = ANY(");
    qb.push_bind(f.states.clone());
    qb.push(")");

    if let Some(with_e) = f.with_enrollments {
        if with_e {
            qb.push(" AND EXISTS (SELECT 1 FROM public.enrollments WHERE enrollments.workflow_state = 'active' AND enrollments.course_id = public.courses.id)");
        } else {
            qb.push(" AND NOT EXISTS (SELECT 1 FROM public.enrollments WHERE enrollments.workflow_state = 'active' AND enrollments.course_id = public.courses.id)");
        }
    }

    if f.enrollment_workflow_states.is_some() || f.enrollment_types.is_some() {
        qb.push(" AND EXISTS (SELECT 1 FROM public.enrollments WHERE enrollments.course_id = public.courses.id");
        if let Some(states) = &f.enrollment_workflow_states {
            if !states.is_empty() {
                qb.push(" AND enrollments.workflow_state = ANY(");
                qb.push_bind(states.clone());
                qb.push(")");
            }
        }
        if let Some(types) = &f.enrollment_types {
            if !types.is_empty() {
                qb.push(" AND enrollments.type = ANY(");
                qb.push_bind(types.clone());
                qb.push(")");
            }
        }
        qb.push(")");
    }

    if let Some(completed) = f.completed {
        if completed {
            qb.push(" AND (public.courses.workflow_state = 'completed' OR public.courses.conclude_at < ");
            qb.push_bind(f.now);
            qb.push(" OR (public.courses.conclude_at IS NULL AND public.enrollment_terms.end_at < ");
            qb.push_bind(f.now);
            qb.push("))");
        } else {
            qb.push(" AND public.courses.workflow_state <> 'completed' AND (public.courses.conclude_at IS NULL OR public.courses.conclude_at >= ");
            qb.push_bind(f.now);
            qb.push(") AND (public.courses.conclude_at IS NOT NULL OR public.enrollment_terms.end_at IS NULL OR public.enrollment_terms.end_at >= ");
            qb.push_bind(f.now);
            qb.push(")");
        }
    }

    if let Some(bp) = f.blueprint {
        if bp {
            qb.push(" AND public.master_courses_master_templates.workflow_state <> 'deleted'");
        } else {
            qb.push(" AND (public.master_courses_master_templates.id IS NULL OR public.master_courses_master_templates.workflow_state = 'deleted')");
        }
    }

    if let Some(bpa) = f.blueprint_associated {
        if bpa {
            qb.push(" AND public.master_courses_child_subscriptions.workflow_state <> 'deleted'");
        } else {
            qb.push(" AND (public.master_courses_child_subscriptions.id IS NULL OR public.master_courses_child_subscriptions.workflow_state = 'deleted')");
        }
    }

    if let Some(pub_flag) = f.public {
        qb.push(" AND public.courses.is_public = ");
        qb.push_bind(pub_flag);
    }

    if f.homeroom {
        qb.push(" AND public.courses.homeroom_course = true");
    }

    if let Some(cll) = f.career_learning_library_only {
        qb.push(" AND public.courses.career_learning_library_only = ");
        qb.push_bind(cll);
    }

    if let Some(sb) = f.starts_before {
        qb.push(" AND ((public.courses.start_at IS NULL AND public.enrollment_terms.start_at IS NULL) OR public.courses.start_at <= ");
        qb.push_bind(sb);
        qb.push(" OR public.enrollment_terms.start_at <= ");
        qb.push_bind(sb);
        qb.push(")");
    }

    if let Some(ea) = f.ends_after {
        qb.push(" AND ((public.courses.conclude_at IS NULL AND public.enrollment_terms.end_at IS NULL) OR public.courses.conclude_at >= ");
        qb.push_bind(ea);
        qb.push(" OR public.enrollment_terms.end_at >= ");
        qb.push_bind(ea);
        qb.push(")");
    }

    if let Some(teachers) = &f.by_teachers {
        if teachers.is_empty() {
            qb.push(" AND 1 = 0");
        } else {
            qb.push(" AND EXISTS (SELECT 1 FROM public.enrollments WHERE enrollments.workflow_state <> 'deleted' AND enrollments.course_id = public.courses.id AND enrollments.type = 'TeacherEnrollment' AND enrollments.user_id = ANY(");
            qb.push_bind(teachers.clone());
            qb.push("))");
        }
    }

    if let Some(subaccounts) = &f.by_subaccounts {
        if subaccounts.is_empty() {
            qb.push(" AND 1 = 0");
        } else {
            qb.push(" AND EXISTS (SELECT 1 FROM public.course_account_associations WHERE course_account_associations.course_id = public.courses.id AND course_account_associations.account_id = ANY(");
            qb.push_bind(subaccounts.clone());
            qb.push("))");
        }
    }

    if let Some(terms) = &f.enrollment_term_ids {
        qb.push(" AND public.courses.enrollment_term_id = ANY(");
        qb.push_bind(terms.clone());
        qb.push(")");
    }

    if let Some(term) = &f.search_term {
        let escaped = escape_like(term);
        let pat = format!("%{escaped}%");
        if f.search_by_teacher {
            qb.push(" AND EXISTS (SELECT 1 FROM public.enrollments INNER JOIN public.users ON public.users.id = public.enrollments.user_id WHERE public.enrollments.type = 'TeacherEnrollment' AND public.enrollments.workflow_state IN ('active', 'invited', 'creation_pending') AND public.enrollments.course_id = public.courses.id AND LOWER(public.users.name) LIKE LOWER(");
            qb.push_bind(pat);
            qb.push(") ESCAPE '!')");
        } else {
            qb.push(" AND (LOWER(public.courses.course_code) LIKE LOWER(");
            qb.push_bind(pat.clone());
            qb.push(") ESCAPE '!' OR LOWER(public.courses.name) LIKE LOWER(");
            qb.push_bind(pat.clone());
            qb.push(") ESCAPE '!'");
            if let Some(cid) = f.search_id {
                qb.push(" OR public.courses.id = ");
                qb.push_bind(cid);
            }
            if f.search_can_read_sis {
                qb.push(" OR LOWER(public.courses.sis_source_id) LIKE LOWER(");
                qb.push_bind(pat);
                qb.push(") ESCAPE '!'");
            }
            qb.push(")");
        }
    }
}

fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '!' | '%' | '_' => {
                out.push('!');
                out.push(ch);
            }
            c => out.push(c),
        }
    }
    out
}

pub async fn count_account_courses(
    pool: &PgPool,
    f: &CoursesApiFilter,
) -> Result<i64, sqlx::Error> {
    let mut qb = QueryBuilder::new("SELECT count(*)");
    push_courses_from_and_where(&mut qb, f);
    qb.build_query_scalar().fetch_one(pool).await
}

pub async fn query_account_courses(
    pool: &PgPool,
    f: &CoursesApiFilter,
    offset: i64,
    limit: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    let mut qb = QueryBuilder::new("SELECT public.courses.id");
    push_courses_from_and_where(&mut qb, f);

    let order_expr = match f.sort.as_deref() {
        Some("a11y_active_issue_count") => {
            "(SELECT CASE acs.workflow_state WHEN 'active' THEN 1 WHEN 'in_progress' THEN 2
               WHEN 'queued' THEN 3 WHEN 'failed' THEN 4 ELSE 5 END
               FROM public.accessibility_course_statistics acs
               WHERE acs.course_id = public.courses.id AND acs.workflow_state <> 'deleted' LIMIT 1),
             (SELECT COALESCE(acs.active_issue_count, 0) FROM public.accessibility_course_statistics acs
               WHERE acs.course_id = public.courses.id AND acs.workflow_state = 'active' LIMIT 1)"
        }
        Some("a11y_resolved_issue_count") => {
            "(SELECT CASE WHEN acs.resolved_issue_count IS NULL THEN 1 ELSE 0 END
               FROM public.accessibility_course_statistics acs
               WHERE acs.course_id = public.courses.id AND acs.workflow_state <> 'deleted' LIMIT 1),
             (SELECT COALESCE(acs.resolved_issue_count, 0) FROM public.accessibility_course_statistics acs
               WHERE acs.course_id = public.courses.id AND acs.workflow_state <> 'deleted' LIMIT 1)"
        }
        Some("course_status") => {
            "(CASE WHEN public.courses.workflow_state = 'available' THEN 1 WHEN public.courses.workflow_state = 'completed' THEN 2 ELSE 0 END)"
        }
        Some("course_name") => "public.courses.name COLLATE \"und-x-icu\"",
        Some("sis_course_id") => "public.courses.sis_source_id",
        Some("teacher") => {
            "(SELECT public.users.sortable_name COLLATE \"und-x-icu\" FROM public.users \
              JOIN public.enrollments ON public.users.id = public.enrollments.user_id \
              WHERE public.enrollments.workflow_state <> 'deleted' \
                AND public.enrollments.type = 'TeacherEnrollment' \
                AND public.enrollments.course_id = public.courses.id \
              ORDER BY public.users.sortable_name COLLATE \"und-x-icu\" LIMIT 1)"
        }
        Some("subaccount" | "account_name") => {
            "(SELECT public.accounts.name COLLATE \"und-x-icu\" FROM public.accounts WHERE public.accounts.id = public.courses.account_id)"
        }
        Some("term") => {
            "(SELECT public.enrollment_terms.name COLLATE \"und-x-icu\" FROM public.enrollment_terms WHERE public.enrollment_terms.id = public.courses.enrollment_term_id)"
        }
        _ => "public.courses.id",
    };

    qb.push(" ORDER BY ");
    qb.push(order_expr);
    if f.sort.is_some() {
        if let Some(desc) = f.order_desc {
            if desc {
                qb.push(" DESC, public.courses.id DESC");
            } else {
                qb.push(", public.courses.id");
            }
        }
    }

    qb.push(" OFFSET ");
    qb.push_bind(offset);
    qb.push(" LIMIT ");
    qb.push_bind(limit);

    qb.build_query_scalar().fetch_all(pool).await
}

/// Find active enrollment terms in `root_account_id` matching `ids`.
pub async fn find_enrollment_terms(
    pool: &PgPool,
    root_account_id: i64,
    ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT id FROM public.enrollment_terms
         WHERE root_account_id = $1 AND id = ANY($2) AND workflow_state <> 'deleted'",
    )
    .bind(root_account_id)
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// Find enrollment term by `sis_source_id` in `root_account_id`.
pub async fn find_enrollment_term_by_sis(
    pool: &PgPool,
    root_account_id: i64,
    sis_source_id: &str,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.enrollment_terms
         WHERE root_account_id = $1 AND sis_source_id = $2 AND workflow_state <> 'deleted'
         LIMIT 1",
    )
    .bind(root_account_id)
    .bind(sis_source_id)
    .fetch_optional(pool)
    .await
}

/// Resolve a user id from `sis_user_id:` / `sis_login_id:` / `sis_integration_id:`
/// on `root_account_id` (`Api.map_ids(..., User, ...)`).
pub async fn resolve_user_id_by_sis(
    pool: &PgPool,
    root_account_id: i64,
    kind: &str,
    value: &str,
) -> Result<Option<i64>, sqlx::Error> {
    let sql = match kind {
        "sis_user_id" => {
            "SELECT user_id FROM public.pseudonyms
             WHERE account_id = $1 AND sis_user_id = $2 AND workflow_state <> 'deleted'
             ORDER BY id LIMIT 1"
        }
        "sis_login_id" => {
            "SELECT user_id FROM public.pseudonyms
             WHERE account_id = $1 AND LOWER(unique_id) = LOWER($2) AND workflow_state <> 'deleted'
             ORDER BY id LIMIT 1"
        }
        "sis_integration_id" => {
            "SELECT user_id FROM public.pseudonyms
             WHERE account_id = $1 AND integration_id = $2 AND workflow_state <> 'deleted'
             ORDER BY id LIMIT 1"
        }
        _ => return Ok(None),
    };
    sqlx::query_scalar(sql)
        .bind(root_account_id)
        .bind(value)
        .fetch_optional(pool)
        .await
}

/// Resolve an account id from `sis_account_id:` / `sis_integration_id:`
/// on `root_account_id` (`Api.map_ids(..., Account, ...)`).
pub async fn resolve_account_id_by_sis(
    pool: &PgPool,
    root_account_id: i64,
    kind: &str,
    value: &str,
) -> Result<Option<i64>, sqlx::Error> {
    let sql = match kind {
        "sis_account_id" => {
            "SELECT id FROM public.accounts
             WHERE root_account_id = $1 AND sis_source_id = $2 AND workflow_state <> 'deleted'
             ORDER BY id LIMIT 1"
        }
        "sis_integration_id" => {
            "SELECT id FROM public.accounts
             WHERE root_account_id = $1 AND integration_id = $2 AND workflow_state <> 'deleted'
             ORDER BY id LIMIT 1"
        }
        _ => return Ok(None),
    };
    sqlx::query_scalar(sql)
        .bind(root_account_id)
        .bind(value)
        .fetch_optional(pool)
        .await
}

/// Check if user is associated with `account_id` via `user_account_associations`.
pub async fn user_in_root_account(
    pool: &PgPool,
    account_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM public.user_account_associations
             WHERE account_id = $1 AND user_id = $2
         )",
    )
    .bind(account_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

#[derive(Debug, Clone, FromRow)]
pub struct AccessibilityCourseStatRow {
    pub id: i64,
    pub course_id: i64,
    pub active_issue_count: Option<i32>,
    pub resolved_issue_count: Option<i32>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

/// Load `accessibility_course_statistics` rows for the given courses.
pub async fn accessibility_course_statistics_for_courses(
    pool: &PgPool,
    course_ids: &[i64],
) -> Result<Vec<AccessibilityCourseStatRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as::<_, AccessibilityCourseStatRow>(
        "SELECT id, course_id, active_issue_count, resolved_issue_count,
                workflow_state, created_at, updated_at
         FROM public.accessibility_course_statistics
         WHERE course_id = ANY($1)",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// Complete `accounts` row for `AccountsController#update` (web form + ActiveRecord `as_json`).
#[derive(Clone, Debug, FromRow)]
pub struct AccountFullRow {
    pub id: i64,
    pub name: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub workflow_state: String,
    pub deleted_at: Option<NaiveDateTime>,
    pub parent_account_id: Option<i64>,
    pub sis_source_id: Option<String>,
    pub sis_batch_id: Option<i64>,
    pub current_sis_batch_id: Option<i64>,
    pub root_account_id: i64,
    pub last_successful_sis_batch_id: Option<i64>,
    pub membership_types: Option<String>,
    pub default_time_zone: Option<String>,
    pub external_status: Option<String>,
    pub storage_quota: Option<i64>,
    pub default_storage_quota: Option<i64>,
    pub allowed_services: Option<String>,
    pub turnitin_pledge: Option<String>,
    pub turnitin_comments: Option<String>,
    pub turnitin_account_id: Option<String>,
    pub turnitin_salt: Option<String>,
    pub turnitin_crypted_secret: Option<String>,
    pub show_section_name_as_course_name: Option<bool>,
    pub allow_sis_import: Option<bool>,
    pub settings: Option<String>,
    pub uuid: Option<String>,
    pub default_locale: Option<String>,
    pub stuck_sis_fields: Option<String>,
    pub default_user_storage_quota: Option<i64>,
    pub lti_guid: Option<String>,
    pub default_group_storage_quota: Option<i64>,
    pub turnitin_host: Option<String>,
    pub integration_id: Option<String>,
    pub lti_context_id: Option<String>,
    pub brand_config_md5: Option<String>,
    pub turnitin_originality: Option<String>,
    pub account_calendar_subscription_type: String,
    pub latest_outcome_import_id: Option<i64>,
    pub course_template_id: Option<i64>,
    pub account_calendar_visible: bool,
    pub grading_standard_id: Option<i64>,
}

pub async fn find_account_full(
    pool: &PgPool,
    id: i64,
) -> Result<Option<AccountFullRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, created_at, updated_at, workflow_state, deleted_at,
                parent_account_id, sis_source_id, sis_batch_id, current_sis_batch_id,
                root_account_id, last_successful_sis_batch_id, membership_types,
                default_time_zone, external_status, storage_quota, default_storage_quota,
                allowed_services, turnitin_pledge, turnitin_comments, turnitin_account_id,
                turnitin_salt, turnitin_crypted_secret, show_section_name_as_course_name,
                allow_sis_import, settings, uuid, default_locale, stuck_sis_fields,
                default_user_storage_quota, lti_guid, default_group_storage_quota,
                turnitin_host, integration_id, lti_context_id, brand_config_md5,
                turnitin_originality, account_calendar_subscription_type,
                latest_outcome_import_id, course_template_id, account_calendar_visible,
                grading_standard_id
         FROM public.accounts
         WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Update mutable columns on `accounts` for `AccountsController#update`.
#[allow(clippy::too_many_arguments)]
pub async fn update_account_web_row(
    pool: &PgPool,
    id: i64,
    name: Option<&str>,
    sis_source_id: Option<&str>,
    default_time_zone: Option<&str>,
    default_locale: Option<&str>,
    storage_quota: Option<i64>,
    default_storage_quota: Option<i64>,
    default_user_storage_quota: Option<i64>,
    default_group_storage_quota: Option<i64>,
    allowed_services: Option<&str>,
    settings: Option<&str>,
    course_template_id: Option<i64>,
    allow_sis_import: Option<bool>,
    integration_id: Option<&str>,
    brand_config_md5: Option<&str>,
    turnitin_account_id: Option<&str>,
    turnitin_host: Option<&str>,
    turnitin_comments: Option<&str>,
    turnitin_pledge: Option<&str>,
    turnitin_originality: Option<&str>,
    stuck_sis_fields: Option<&str>,
    // `turnitin_shared_secret=`: `(crypted, salt)`, kept when `None`
    turnitin_secret: Option<(&str, &str)>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.accounts
         SET name = $2,
             sis_source_id = $3,
             default_time_zone = $4,
             default_locale = $5,
             storage_quota = $6,
             default_storage_quota = $7,
             default_user_storage_quota = $8,
             default_group_storage_quota = $9,
             allowed_services = $10,
             settings = $11,
             course_template_id = $12,
             allow_sis_import = $13,
             integration_id = $14,
             brand_config_md5 = $15,
             turnitin_account_id = $16,
             turnitin_host = $17,
             turnitin_comments = $18,
             turnitin_pledge = $19,
             turnitin_originality = $20,
             stuck_sis_fields = $21,
             turnitin_crypted_secret = COALESCE($23, turnitin_crypted_secret),
             turnitin_salt = COALESCE($24, turnitin_salt),
             -- ActiveRecord skips the save (and the timestamp) when nothing changed
             updated_at = CASE WHEN (name, sis_source_id, default_time_zone, default_locale, storage_quota,
                 default_storage_quota, default_user_storage_quota, default_group_storage_quota,
                 allowed_services, settings, course_template_id, allow_sis_import, integration_id,
                 brand_config_md5, turnitin_account_id, turnitin_host, turnitin_comments,
                 turnitin_pledge, turnitin_originality, stuck_sis_fields)
               IS DISTINCT FROM ($2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16,
                 $17, $18, $19, $20, $21) OR $23 IS NOT NULL
               THEN $22 ELSE updated_at END
         WHERE id = $1",
    )
    .bind(id)
    .bind(name)
    .bind(sis_source_id)
    .bind(default_time_zone)
    .bind(default_locale)
    .bind(storage_quota)
    .bind(default_storage_quota)
    .bind(default_user_storage_quota)
    .bind(default_group_storage_quota)
    .bind(allowed_services)
    .bind(settings)
    .bind(course_template_id)
    .bind(allow_sis_import)
    .bind(integration_id)
    .bind(brand_config_md5)
    .bind(turnitin_account_id)
    .bind(turnitin_host)
    .bind(turnitin_comments)
    .bind(turnitin_pledge)
    .bind(turnitin_originality)
    .bind(stuck_sis_fields)
    .bind(now)
    .bind(turnitin_secret.map(|t| t.0))
    .bind(turnitin_secret.map(|t| t.1))
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(Clone, Debug, FromRow)]
pub struct TermsOfServiceRow {
    pub id: i64,
    pub terms_type: String,
    pub passive: bool,
    pub terms_of_service_content_id: Option<i64>,
    pub account_id: i64,
}

pub async fn find_terms_of_service_full(
    pool: &PgPool,
    account_id: i64,
) -> Result<Option<TermsOfServiceRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, terms_type, passive, terms_of_service_content_id, account_id
         FROM public.terms_of_services
         WHERE account_id = $1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await
}

pub async fn insert_terms_of_service(
    pool: &PgPool,
    account_id: i64,
    terms_type: &str,
    passive: bool,
    content_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<TermsOfServiceRow, sqlx::Error> {
    sqlx::query_as(
        "INSERT INTO public.terms_of_services
            (account_id, terms_type, passive, terms_of_service_content_id, workflow_state, created_at, updated_at)
         VALUES ($1, $2, $3, $4, 'active', $5, $5)
         RETURNING id, terms_type, passive, terms_of_service_content_id, account_id",
    )
    .bind(account_id)
    .bind(terms_type)
    .bind(passive)
    .bind(content_id)
    .bind(now)
    .fetch_one(pool)
    .await
}

pub async fn update_terms_of_service_row(
    pool: &PgPool,
    id: i64,
    terms_type: &str,
    passive: bool,
    content_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.terms_of_services
         SET terms_type = $2,
             passive = $3,
             terms_of_service_content_id = $4,
             updated_at = $5
         WHERE id = $1",
    )
    .bind(id)
    .bind(terms_type)
    .bind(passive)
    .bind(content_id)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(Clone, Debug, FromRow)]
pub struct TermsOfServiceContentRow {
    pub id: i64,
    pub content: String,
    pub account_id: Option<i64>,
}

pub async fn find_terms_of_service_content(
    pool: &PgPool,
    account_id: i64,
) -> Result<Option<TermsOfServiceContentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, content, account_id
         FROM public.terms_of_service_contents
         WHERE account_id = $1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await
}

pub async fn insert_terms_of_service_content(
    pool: &PgPool,
    account_id: i64,
    content: &str,
    now: NaiveDateTime,
) -> Result<TermsOfServiceContentRow, sqlx::Error> {
    sqlx::query_as(
        "INSERT INTO public.terms_of_service_contents
            (account_id, content, terms_updated_at, workflow_state, created_at, updated_at)
         VALUES ($1, $2, $3, 'active', $3, $3)
         RETURNING id, content, account_id",
    )
    .bind(account_id)
    .bind(content)
    .bind(now)
    .fetch_one(pool)
    .await
}

pub async fn update_terms_of_service_content_row(
    pool: &PgPool,
    id: i64,
    content: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.terms_of_service_contents
         SET content = $2,
             terms_updated_at = $3,
             updated_at = $3
         WHERE id = $1",
    )
    .bind(id)
    .bind(content)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

/// `account.as_json(only: [:id, :name], methods: [:course_count, :sub_account_count])`'s values.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AccountCounts {
    pub id: i64,
    pub name: Option<String>,
    pub course_count: i64,
    pub sub_account_count: i64,
}

const ACCOUNT_COUNTS: &str = "SELECT a.id, a.name,
        (SELECT COUNT(*) FROM public.courses c WHERE c.account_id = a.id AND c.workflow_state <> 'deleted') AS course_count,
        (SELECT COUNT(*) FROM public.accounts s WHERE s.parent_account_id = a.id AND s.workflow_state <> 'deleted') AS sub_account_count
     FROM public.accounts a";

pub async fn account_counts(pool: &PgPool, id: i64) -> Result<Option<AccountCounts>, sqlx::Error> {
    sqlx::query_as(&format!("{ACCOUNT_COUNTS} WHERE a.id = $1")).bind(id).fetch_optional(pool).await
}

/// `account.sub_accounts.order(Account.best_unicode_collation_key("accounts.name"))`
/// with the same counts; ties keep Postgres' order, as in Rails.
pub async fn sub_account_counts(pool: &PgPool, parent_id: i64) -> Result<Vec<AccountCounts>, sqlx::Error> {
    sqlx::query_as(&format!(
        "{ACCOUNT_COUNTS} WHERE a.parent_account_id = $1 AND a.workflow_state <> 'deleted'
         ORDER BY (a.name COLLATE public.\"und-u-kn-true\")"
    ))
    .bind(parent_id)
    .fetch_all(pool)
    .await
}
