//! Postgres queries for `admins`, `role_overrides`, `permissions_help`,
//! `account_notifications`, `csp_settings`, `account_reports`,
//! `shared_brand_configs`, and `alerts`.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

// ============================================================================
// Admins (`account_users`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct AccountUserRow {
    pub id: i64,
    pub account_id: i64,
    pub user_id: i64,
    pub role_id: i64,
    pub role_name: String,
    pub workflow_state: String,
    pub root_account_id: i64,
}

pub async fn list_account_users(
    pool: &PgPool,
    account_id: i64,
    include_deleted: bool,
    user_ids: Option<&[i64]>,
    search_term: Option<&str>,
) -> Result<Vec<AccountUserRow>, sqlx::Error> {
    let mut qb = sqlx::QueryBuilder::new(
        "SELECT au.id, au.account_id, au.user_id, au.role_id, r.name AS role_name,
                au.workflow_state, au.root_account_id
         FROM account_users au
         INNER JOIN users u ON u.id = au.user_id
         INNER JOIN roles r ON r.id = au.role_id
         WHERE au.account_id = ",
    );
    qb.push_bind(account_id);
    if !include_deleted {
        qb.push(" AND au.workflow_state <> 'deleted'");
    }
    if let Some(uids) = user_ids {
        if !uids.is_empty() {
            qb.push(" AND au.user_id = ANY(");
            qb.push_bind(uids.to_vec());
            qb.push(")");
        }
    }
    if let Some(st) = search_term {
        let escaped = escape_like(st);
        let pat = format!("%{escaped}%");
        qb.push(" AND (LOWER(u.name) LIKE LOWER(");
        qb.push_bind(pat.clone());
        qb.push(") ESCAPE '!' OR EXISTS (SELECT 1 FROM pseudonyms p WHERE p.user_id = u.id AND p.workflow_state <> 'deleted' AND (LOWER(p.unique_id) LIKE LOWER(");
        qb.push_bind(pat.clone());
        qb.push(") ESCAPE '!' OR LOWER(p.sis_user_id) LIKE LOWER(");
        qb.push_bind(pat.clone());
        qb.push(") ESCAPE '!')) OR EXISTS (SELECT 1 FROM communication_channels cc WHERE cc.user_id = u.id AND cc.workflow_state <> 'deleted' AND LOWER(cc.path) LIKE LOWER(");
        qb.push_bind(pat);
        qb.push(") ESCAPE '!')");
        if st.bytes().all(|b| b.is_ascii_digit()) {
            if let Ok(uid) = st.parse::<i64>() {
                qb.push(" OR u.id = ");
                qb.push_bind(uid);
            }
        }
        qb.push(")");
    }
    qb.push(" ORDER BY au.id ASC");
    qb.build_query_as().fetch_all(pool).await
}

pub async fn find_account_user(
    pool: &PgPool,
    account_id: i64,
    user_id: i64,
    role_id: i64,
) -> Result<Option<AccountUserRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT au.id, au.account_id, au.user_id, au.role_id, r.name AS role_name,
                au.workflow_state, au.root_account_id
         FROM account_users au
         INNER JOIN roles r ON r.id = au.role_id
         WHERE au.account_id = $1 AND au.user_id = $2 AND au.role_id = $3
         ORDER BY au.id ASC
         LIMIT 1",
    )
    .bind(account_id)
    .bind(user_id)
    .bind(role_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_account_user_by_id(
    pool: &PgPool,
    account_id: i64,
    id: i64,
) -> Result<Option<AccountUserRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT au.id, au.account_id, au.user_id, au.role_id, r.name AS role_name,
                au.workflow_state, au.root_account_id
         FROM account_users au
         INNER JOIN roles r ON r.id = au.role_id
         WHERE au.account_id = $1 AND au.id = $2
         LIMIT 1",
    )
    .bind(account_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_user_by_id(pool: &PgPool, id: i64) -> Result<Option<(i64, String)>, sqlx::Error> {
    sqlx::query_as("SELECT id, workflow_state FROM users WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn find_user_by_sis(
    pool: &PgPool,
    root_account_id: i64,
    sis_user_id: &str,
) -> Result<Option<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT u.id, u.workflow_state
         FROM users u
         INNER JOIN pseudonyms p ON p.user_id = u.id
         WHERE p.account_id = $1 AND p.sis_user_id = $2 AND p.workflow_state <> 'deleted'
         ORDER BY p.position ASC, p.id ASC
         LIMIT 1",
    )
    .bind(root_account_id)
    .bind(sis_user_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_existing_user_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar("SELECT id FROM users WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

/// Check if user has a non-deleted pseudonym in `root_account_id` or `site_admin_id`
/// (implicit SisPseudonym check for `admins#create`).
pub async fn user_has_pseudonym_in_accounts(
    pool: &PgPool,
    user_id: i64,
    account_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM pseudonyms
             WHERE user_id = $1 AND account_id = ANY($2) AND workflow_state <> 'deleted'
         )",
    )
    .bind(user_id)
    .bind(account_ids)
    .fetch_one(pool)
    .await
}

pub async fn user_has_any_active_pseudonym(
    pool: &PgPool,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM pseudonyms
             WHERE user_id = $1 AND workflow_state <> 'deleted'
         )",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn create_or_reactivate_account_user(
    pool: &PgPool,
    account_id: i64,
    user_id: i64,
    role_id: i64,
    root_account_id: i64,
    account_chain_ids: &[i64],
    user_workflow_state: &str,
    now: NaiveDateTime,
) -> Result<(i64, bool), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, account_id).await?;
    let local_account = scope.stored(account_id)?;
    let local_user = scope.stored(user_id)?;
    let local_role = scope.stored(role_id)?;
    let local_root = scope.stored(root_account_id)?;
    let local_chain: Vec<i64> = account_chain_ids
        .iter()
        .map(|&a| scope.stored(a))
        .collect::<Result<_, _>>()?;
    let mut root_changed = false;
    let mut touched = false;
    // `update_account_associations` runs over `associated_shards`, which is
    // only the default shard here: an account user on another shard adds no
    // associations.
    let associate = canvas_core::id::GlobalId(account_id).shard() == 0;
    let existing: Option<(i64, String)> = sqlx::query_as(
        "SELECT id, workflow_state FROM account_users
         WHERE account_id = $1 AND user_id = $2 AND role_id = $3
         ORDER BY id ASC LIMIT 1",
    )
    .bind(local_account)
    .bind(local_user)
    .bind(local_role)
    .fetch_optional(&mut *scope.tx)
    .await?;

    let id = if let Some((existing_id, state)) = existing {
        if state != "active" {
            sqlx::query(
                "UPDATE account_users SET workflow_state = 'active', updated_at = $2 WHERE id = $1",
            )
            .bind(existing_id)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
            // `update_account_associations_later` (inline outside production):
            // the account chain joins the user's associations
            if associate {
                root_changed = insert_chain_associations(&mut scope.tx, local_user, local_root, &local_chain, user_workflow_state, now).await?;
            }
            if canvas_core::id::GlobalId(local_user).shard() == 0 {
                sqlx::query("UPDATE users SET updated_at = $2 WHERE id = $1")
                    .bind(local_user)
                    .bind(now)
                    .execute(&mut *scope.tx)
                    .await?;
            } else {
                touched = true;
            }
        }
        existing_id
    } else {
        let active_shard = scope.active_shard();
        crate::enrollments_store::ensure_user_shadow(pool, &mut scope.tx, user_id, local_user, active_shard).await?;
        let new_id: i64 = sqlx::query_scalar(
            "INSERT INTO account_users
                 (account_id, user_id, role_id, root_account_id, workflow_state, created_at, updated_at)
             VALUES ($1, $2, $3, $4, 'active', $5, $5)
             RETURNING id",
        )
        .bind(local_account)
        .bind(local_user)
        .bind(local_role)
        .bind(local_root)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await?;

        if associate {
            root_changed = insert_chain_associations(&mut scope.tx, local_user, local_root, &local_chain, user_workflow_state, now).await?;
        }
        if canvas_core::id::GlobalId(local_user).shard() == 0 {
            sqlx::query("UPDATE users SET updated_at = $2 WHERE id = $1")
                .bind(local_user)
                .bind(now)
                .execute(&mut *scope.tx)
                .await?;
        } else {
            touched = true;
        }
        new_id
    };

    let returned_id = scope.returned(id)?;
    scope.tx.commit().await?;
    if touched {
        crate::enrollments_store::touch_home_user(pool, user_id, now).await?;
    }
    Ok((returned_id, root_changed))
}

/// `user.update_account_associations` with the account chain precalculated:
/// each chain account at its depth (skipped for creation-pending or deleted users).
async fn insert_chain_associations(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user_id: i64,
    root_account_id: i64,
    account_chain_ids: &[i64],
    user_workflow_state: &str,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    if user_workflow_state == "creation_pending" || user_workflow_state == "deleted" {
        return Ok(false);
    }
    let mut root_changed = false;
    for (depth, &aid) in account_chain_ids.iter().enumerate() {
        // Rails inserts only the missing rows: an `ON CONFLICT` insert would
        // still take a sequence value for each existing one.
        let current: Option<i32> = sqlx::query_scalar(
            "SELECT depth FROM user_account_associations WHERE user_id = $1 AND account_id = $2",
        )
        .bind(user_id)
        .bind(aid)
        .fetch_optional(&mut **tx)
        .await?;
        let written = match current {
            None => sqlx::query(
                "INSERT INTO user_account_associations
                     (user_id, account_id, depth, root_account_id, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, $5, $5)",
            ),
            Some(d) if d > depth as i32 => sqlx::query(
                "UPDATE user_account_associations SET depth = $3, updated_at = $5
                  WHERE user_id = $1 AND account_id = $2 AND $4::bigint IS NOT NULL",
            ),
            Some(_) => continue,
        }
        .bind(user_id)
        .bind(aid)
        .bind(depth as i32)
        .bind(root_account_id)
        .bind(now)
        .execute(&mut **tx)
        .await?;
        root_changed |= aid == root_account_id && written.rows_affected() != 0;
    }
    Ok(root_changed)
}

/// `AccountUser#destroy` plus its `Auditors::AccountUser` record, both on
/// the account user's shard.
#[allow(clippy::too_many_arguments)]
pub async fn soft_delete_account_user(
    pool: &PgPool,
    id: i64,
    user_id: i64,
    root_account_id: i64,
    performing_user_id: i64,
    was_deleted: bool,
    audit_uuid: &str,
    hostname: &str,
    request_id: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    use canvas_core::id::GlobalId;
    let mut tx = crate::shards::begin_translated(pool, id).await?;
    sqlx::query("UPDATE account_users SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1")
        .bind(id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    let foreign_user = GlobalId(user_id).shard() != GlobalId(id).shard();
    if !foreign_user {
        sqlx::query("UPDATE users SET updated_at = $2 WHERE id = $1")
            .bind(user_id)
            .bind(now)
            .execute(&mut *tx)
            .await?;
    }
    if !was_deleted {
        let table = crate::auditors::partition("auditor_account_user_records", now);
        let target = if sqlx::query_scalar::<_, bool>("SELECT to_regclass($1) IS NOT NULL")
            .bind(&table)
            .fetch_one(&mut *tx)
            .await?
        {
            table
        } else {
            "auditor_account_user_records".to_string()
        };
        sqlx::query(&format!(
            "INSERT INTO {target}
                 (performing_user_id, root_account_id, account_user_id, action, hostname, uuid, event_type,
                  request_id, created_at)
             VALUES ($1, $2, $3, 'deleted', $4, $5, 'account_user', $6, $7)"
        ))
        .bind(performing_user_id)
        .bind(root_account_id)
        .bind(id)
        .bind(hostname)
        .bind(audit_uuid)
        .bind(request_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    if foreign_user {
        crate::enrollments_store::touch_home_user(pool, user_id, now).await?;
    }
    Ok(())
}

// ============================================================================
// Roles & RoleOverrides
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct RoleRow {
    pub id: i64,
    pub name: String,
    pub base_role_type: String,
    pub account_id: Option<i64>,
    pub workflow_state: String,
    pub root_account_id: i64,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub deleted_at: Option<NaiveDateTime>,
}

impl RoleRow {
    pub fn is_built_in(&self) -> bool {
        self.workflow_state == "built_in"
    }

    pub fn is_account_role(&self) -> bool {
        matches!(self.base_role_type.as_str(), "AccountAdmin" | "AccountMembership")
    }

    pub fn is_course_role(&self) -> bool {
        matches!(
            self.base_role_type.as_str(),
            "StudentEnrollment"
                | "TeacherEnrollment"
                | "TaEnrollment"
                | "DesignerEnrollment"
                | "ObserverEnrollment"
        )
    }

    pub fn is_visible_built_in(&self) -> bool {
        self.is_built_in() && !matches!(self.name.as_str(), "AccountMembership" | "NoPermissions")
    }
}

pub async fn find_role_by_id(pool: &PgPool, id: i64) -> Result<Option<RoleRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, base_role_type, account_id, workflow_state, root_account_id,
                created_at, updated_at, deleted_at
         FROM roles WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn built_in_roles(
    pool: &PgPool,
    root_account_id: i64,
) -> Result<Vec<RoleRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, base_role_type, account_id, workflow_state, root_account_id,
                created_at, updated_at, deleted_at
         FROM roles
         WHERE workflow_state = 'built_in' AND root_account_id = $1
         ORDER BY id ASC",
    )
    .bind(root_account_id)
    .fetch_all(pool)
    .await
}

pub async fn custom_roles_in_accounts(
    pool: &PgPool,
    account_ids: &[i64],
    states: &[&str],
) -> Result<Vec<RoleRow>, sqlx::Error> {
    if account_ids.is_empty() || states.is_empty() {
        return Ok(vec![]);
    }
    let st: Vec<String> = states.iter().map(|s| (*s).to_string()).collect();
    sqlx::query_as(
        "SELECT id, name, base_role_type, account_id, workflow_state, root_account_id,
                created_at, updated_at, deleted_at
         FROM roles
         WHERE account_id = ANY($1) AND workflow_state = ANY($2)
         ORDER BY id ASC",
    )
    .bind(account_ids)
    .bind(&st)
    .fetch_all(pool)
    .await
}

pub async fn find_custom_roles_by_name(
    pool: &PgPool,
    account_ids: &[i64],
    name: &str,
) -> Result<Vec<RoleRow>, sqlx::Error> {
    if account_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, base_role_type, account_id, workflow_state, root_account_id,
                created_at, updated_at, deleted_at
         FROM roles
         WHERE account_id = ANY($1) AND name = $2 AND workflow_state IN ('active', 'inactive')
         ORDER BY id ASC",
    )
    .bind(account_ids)
    .bind(name)
    .fetch_all(pool)
    .await
}

pub async fn active_role_with_name_exists(
    pool: &PgPool,
    account_id: i64,
    name: &str,
    exclude_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM roles
             WHERE account_id = $1 AND name = $2 AND workflow_state = 'active'
               AND ($3::bigint IS NULL OR id <> $3)
         )",
    )
    .bind(account_id)
    .bind(name)
    .bind(exclude_id)
    .fetch_one(pool)
    .await
}

pub async fn create_role(
    pool: &PgPool,
    name: &str,
    base_role_type: &str,
    account_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<RoleRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, account_id).await?;
    let mut row: RoleRow = sqlx::query_as(
        "INSERT INTO roles
             (name, base_role_type, account_id, root_account_id, workflow_state, deleted_at, created_at, updated_at)
         VALUES ($1, $2, $3, $4, 'active', NULL, $5, $5)
         RETURNING id, name, base_role_type, account_id, workflow_state, root_account_id,
                   created_at, updated_at, deleted_at",
    )
    .bind(name)
    .bind(base_role_type)
    .bind(scope.stored(account_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?;
    row.id = scope.returned(row.id)?;
    row.account_id = row.account_id.map(|a| scope.returned(a)).transpose()?;
    row.root_account_id = scope.returned(row.root_account_id)?;
    scope.tx.commit().await?;
    Ok(row)
}

pub async fn update_role_name(
    pool: &PgPool,
    id: i64,
    name: &str,
    now: NaiveDateTime,
) -> Result<RoleRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut row: RoleRow = sqlx::query_as(
        "UPDATE roles SET name = $2, updated_at = $3 WHERE id = $1
         RETURNING id, name, base_role_type, account_id, workflow_state, root_account_id,
                   created_at, updated_at, deleted_at",
    )
    .bind(scope.stored(id)?)
    .bind(name)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?;
    row.id = scope.returned(row.id)?;
    row.account_id = row.account_id.map(|a| scope.returned(a)).transpose()?;
    row.root_account_id = scope.returned(row.root_account_id)?;
    scope.tx.commit().await?;
    Ok(row)
}

pub async fn update_role_state(
    pool: &PgPool,
    id: i64,
    state: &str,
    now: NaiveDateTime,
) -> Result<RoleRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut row: RoleRow = sqlx::query_as(
        "UPDATE roles SET workflow_state = $2, updated_at = $3 WHERE id = $1
         RETURNING id, name, base_role_type, account_id, workflow_state, root_account_id,
                   created_at, updated_at, deleted_at",
    )
    .bind(scope.stored(id)?)
    .bind(state)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?;
    row.id = scope.returned(row.id)?;
    row.account_id = row.account_id.map(|a| scope.returned(a)).transpose()?;
    row.root_account_id = scope.returned(row.root_account_id)?;
    scope.tx.commit().await?;
    Ok(row)
}

pub async fn touch_role(pool: &PgPool, id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE roles SET updated_at = $2 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await
}

#[derive(Clone, Debug, FromRow)]
pub struct RoleOverrideRow {
    pub id: i64,
    pub permission: String,
    pub enabled: bool,
    pub locked: bool,
    pub context_id: i64,
    pub applies_to_self: bool,
    pub applies_to_descendants: bool,
    pub role_id: i64,
}

pub async fn load_role_overrides(
    pool: &PgPool,
    account_ids: &[i64],
    role_ids: &[i64],
) -> Result<Vec<RoleOverrideRow>, sqlx::Error> {
    if account_ids.is_empty() || role_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, permission, enabled, locked, context_id,
                applies_to_self, applies_to_descendants, role_id
         FROM role_overrides
         WHERE context_type = 'Account'
           AND context_id = ANY($1)
           AND role_id = ANY($2)",
    )
    .bind(account_ids)
    .bind(role_ids)
    .fetch_all(pool)
    .await
}

/// Upsert or delete one `role_overrides` row (`RoleOverride.manage_role_override`).
#[allow(clippy::too_many_arguments)]
pub async fn manage_role_override(
    pool: &PgPool,
    account_id: i64,
    root_account_id: i64,
    role_id: i64,
    permission: &str,
    override_val: Option<bool>,
    locked: Option<bool>,
    applies_to_self: Option<bool>,
    applies_to_descendants: Option<bool>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, account_id).await?;
    let local_account = scope.stored(account_id)?;
    let local_root = scope.stored(root_account_id)?;
    let local_role = scope.stored(role_id)?;
    let existing: Option<RoleOverrideRow> = sqlx::query_as(
        "SELECT id, permission, enabled, locked, context_id,
                applies_to_self, applies_to_descendants, role_id
         FROM role_overrides
         WHERE context_type = 'Account' AND context_id = $1 AND role_id = $2 AND permission = $3
         LIMIT 1",
    )
    .bind(local_account)
    .bind(local_role)
    .bind(permission)
    .fetch_optional(&mut *scope.tx)
    .await?;

    let mut touched = false;
    if override_val.is_some() || locked == Some(true) {
        if let Some(row) = existing {
            let new_enabled = override_val.unwrap_or(row.enabled);
            let new_locked = locked.unwrap_or(row.locked);
            let new_self = applies_to_self.unwrap_or(row.applies_to_self);
            let new_desc = applies_to_descendants.unwrap_or(row.applies_to_descendants);
            sqlx::query(
                "UPDATE role_overrides
                 SET enabled = $2, locked = $3, applies_to_self = $4, applies_to_descendants = $5, updated_at = $6
                 WHERE id = $1",
            )
            .bind(row.id)
            .bind(new_enabled)
            .bind(new_locked)
            .bind(new_self)
            .bind(new_desc)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
        } else {
            let new_enabled = override_val.unwrap_or(true);
            let new_locked = locked.unwrap_or(false);
            let new_self = applies_to_self.unwrap_or(true);
            let new_desc = applies_to_descendants.unwrap_or(true);
            sqlx::query(
                "INSERT INTO role_overrides
                     (permission, enabled, locked, context_id, context_type,
                      applies_to_self, applies_to_descendants, role_id, root_account_id,
                      created_at, updated_at)
                 VALUES ($1, $2, $3, $4, 'Account', $5, $6, $7, $8, $9, $9)",
            )
            .bind(permission)
            .bind(new_enabled)
            .bind(new_locked)
            .bind(local_account)
            .bind(new_self)
            .bind(new_desc)
            .bind(local_role)
            .bind(local_root)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
        }
        touched = true;
    } else if let Some(row) = existing {
        sqlx::query("DELETE FROM role_overrides WHERE id = $1")
            .bind(row.id)
            .execute(&mut *scope.tx)
            .await?;
        touched = true;
    }
    scope.tx.commit().await?;
    if touched {
        touch_role(pool, role_id, now).await?;
    }
    Ok(())
}

pub async fn enabled_plugins(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT name FROM plugin_settings WHERE disabled IS NOT TRUE",
    )
    .fetch_all(pool)
    .await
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

/// `account.active_account_users`: each active admin's user and role.
pub async fn active_account_user_roles(pool: &PgPool, account_id: i64) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT user_id, role_id FROM account_users
         WHERE account_id = $1 AND workflow_state = 'active' ORDER BY id",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await
}

/// What the new-admin messages read off the admin: `user.name`, `user.email`
/// (`email_channel`), `user.pseudonym.unique_id` and
/// `user.communication_channel.confirmation_code` (any type, by position).
#[derive(Debug, FromRow)]
pub struct AdminNoticeUser {
    pub name: Option<String>,
    pub workflow_state: String,
    pub email: Option<String>,
    pub login: Option<String>,
    pub cc_code: Option<String>,
}

pub async fn admin_notice_user(pool: &PgPool, user_id: i64) -> Result<Option<AdminNoticeUser>, sqlx::Error> {
    sqlx::query_as(
        "SELECT u.name, u.workflow_state,
                (SELECT path FROM communication_channels
                 WHERE user_id = u.id AND path_type = 'email' AND workflow_state <> 'retired'
                 ORDER BY position, id LIMIT 1) AS email,
                (SELECT unique_id FROM pseudonyms
                 WHERE user_id = u.id AND workflow_state <> 'deleted'
                 ORDER BY position, id LIMIT 1) AS login,
                (SELECT confirmation_code FROM communication_channels
                 WHERE user_id = u.id AND workflow_state <> 'retired'
                 ORDER BY position, id LIMIT 1) AS cc_code
         FROM users u WHERE u.id = $1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}
