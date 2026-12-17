//! What `FeatureFlagsController`'s writes save: `feature_flags` rows, the
//! context `touch` their cache clearing does, and the root account
//! `settings` the early access program POST sets.

use chrono::NaiveDateTime;
use sqlx::{PgConnection, PgPool};

use crate::feature_flags::{ContextRef, FlagRow};

/// `users.root_account_ids`, which a user's flag copies.
pub async fn user_root_account_ids(pool: &PgPool, user: i64) -> Result<Vec<i64>, sqlx::Error> {
    let ids: Option<Vec<i64>> = sqlx::query_scalar("SELECT root_account_ids FROM public.users WHERE id = $1")
        .bind(user)
        .fetch_optional(pool)
        .await?;
    Ok(ids.unwrap_or_default())
}

pub async fn insert(
    conn: &mut PgConnection,
    context: ContextRef,
    feature: &str,
    state: &str,
    root_account_ids: &[i64],
    now: NaiveDateTime,
) -> Result<FlagRow, sqlx::Error> {
    sqlx::query_as(
        "INSERT INTO feature_flags (context_id, context_type, feature, state, created_at, updated_at, root_account_ids)
         VALUES ($1, $2, $3, $4, $5, $5, $6)
         RETURNING id, context_id, context_type, feature, state",
    )
    .bind(context.id())
    .bind(context.type_name())
    .bind(feature)
    .bind(state)
    .bind(now)
    .bind(root_account_ids)
    .fetch_one(conn)
    .await
}

pub async fn update_state(conn: &mut PgConnection, id: i64, state: &str, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE feature_flags SET state = $2, updated_at = $3 WHERE id = $1")
        .bind(id)
        .bind(state)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
}

pub async fn delete(conn: &mut PgConnection, id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM feature_flags WHERE id = $1").bind(id).execute(conn).await.map(drop)
}

/// `context.touch`.
pub async fn touch(conn: &mut PgConnection, context: ContextRef, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let table = match context {
        ContextRef::Account(_) => "accounts",
        ContextRef::Course(_) => "courses",
        ContextRef::User(_) => "users",
    };
    sqlx::query(&format!("UPDATE {table} SET updated_at = $2 WHERE id = $1"))
        .bind(context.id())
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
}

/// `accounts.settings`, the YAML `serialize :settings` stores.
pub async fn account_settings(pool: &PgPool, account: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT settings FROM public.accounts WHERE id = $1")
        .bind(account)
        .fetch_one(pool)
        .await
}

/// Active root accounts other than `excluding` with settings
/// naming `provision` (outcomes service credentials live there).
pub async fn other_roots_provisioned(pool: &PgPool, excluding: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.accounts WHERE workflow_state <> 'deleted'
           AND parent_account_id IS NULL AND id <> $1 AND settings LIKE '%provision%'",
    )
    .bind(excluding)
    .fetch_all(pool)
    .await
}

/// `account.save` after only `settings` changed.
pub async fn set_account_settings(pool: &PgPool, account: i64, yaml: &str, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, account).await?;
    let __res = {
    sqlx::query("UPDATE accounts SET settings = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(account)?)
        .bind(yaml)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Whether any sub-account of `root_account_id` has a `feature_flags` row for
/// any feature in `features`.
pub async fn any_subaccount_flag(
    pool: &PgPool,
    root_account_id: i64,
    features: &[&str],
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM public.feature_flags ff
            JOIN public.accounts a ON a.id = ff.context_id
            WHERE ff.context_type = 'Account'
              AND a.root_account_id = $1
              AND ff.feature = ANY($2)
        )",
    )
    .bind(root_account_id)
    .bind(features)
    .fetch_one(pool)
    .await
}

/// Account#all_courses restricts the rollback to the root account.
pub async fn rollback_assignments(pool: &PgPool, account: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, account).await?;
    sqlx::query(
        "UPDATE assignments SET workflow_state = 'unpublished'
         WHERE workflow_state IN ('outcome_alignment_cloning', 'failed_to_clone_outcome_alignment')
           AND context_type = 'Course'
           AND context_id IN (SELECT id FROM courses WHERE root_account_id = $1)",
    )
    .bind(scope.stored(account)?)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}
