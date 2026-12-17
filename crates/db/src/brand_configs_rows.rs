//! `brand_configs` writes and reads for the theme editor
//! (`BrandConfigsController`), and the progresses its jobs report on.

use chrono::NaiveDateTime;
use sqlx::{PgConnection, PgPool};

use crate::Error as DbError;
use crate::accounts_ext_rows::SharedBrandConfigRow;

/// `row_to_json` of the config with this md5.
pub async fn config_json(pool: &PgPool, md5: &str) -> Result<Option<String>, DbError> {
    Ok(sqlx::query_scalar("SELECT row_to_json(b)::text FROM public.brand_configs b WHERE md5 = $1")
        .bind(md5)
        .fetch_optional(pool)
        .await?)
}

/// `first_parent_brand_config`: the nearest account with a digest, with
/// Site Admin last. A dangling digest returns nil, even if a higher
/// ancestor has a valid config.
pub async fn parent_config(pool: &PgPool, account_id: i64, site_admin_id: i64) -> Result<Option<String>, DbError> {
    Ok(sqlx::query_scalar(
        "WITH RECURSIVE chain AS (
           SELECT id, parent_account_id, brand_config_md5, 0 AS depth FROM public.accounts WHERE id = $1
           UNION ALL SELECT a.id, a.parent_account_id, a.brand_config_md5, c.depth + 1 FROM public.accounts a
           JOIN chain c ON a.id = c.parent_account_id WHERE c.depth < 50
         ), parents AS (
           SELECT brand_config_md5, depth FROM chain WHERE depth > 0
           UNION ALL SELECT brand_config_md5, 51 FROM public.accounts WHERE id = $2 AND id <> $1
         )
         SELECT row_to_json(b)::text FROM public.brand_configs b
         WHERE md5 = (SELECT brand_config_md5 FROM parents WHERE brand_config_md5 IS NOT NULL ORDER BY depth LIMIT 1)",
    )
    .bind(account_id)
    .bind(site_admin_id)
    .fetch_optional(pool)
    .await?)
}

/// `SharedBrandConfig.where(account_id: [account_id, nil])` with each config's row.
pub async fn visible_shared(pool: &PgPool, account_id: i64) -> Result<Vec<(SharedBrandConfigRow, Option<String>)>, DbError> {
    let rows: Vec<(i64, Option<i64>, String, Option<String>, NaiveDateTime, NaiveDateTime, Option<String>)> = sqlx::query_as(
        "SELECT s.id, s.account_id, s.brand_config_md5, s.name, s.created_at, s.updated_at, row_to_json(b)::text \
         FROM public.shared_brand_configs s LEFT JOIN public.brand_configs b ON b.md5 = s.brand_config_md5 \
         WHERE s.account_id = $1 OR s.account_id IS NULL ORDER BY s.id",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, account_id, brand_config_md5, name, created_at, updated_at, bc)| {
            (SharedBrandConfigRow { id, account_id, brand_config_md5, name, created_at, updated_at }, bc)
        })
        .collect())
}

/// `brand_config.save!` for a new config.
pub async fn insert_config(
    conn: &mut PgConnection,
    md5: &str,
    variables: Option<&str>,
    parent_md5: Option<&str>,
    overrides: &[Option<String>],
    now: NaiveDateTime,
) -> Result<(), DbError> {
    sqlx::query(
        "INSERT INTO brand_configs (md5, variables, share, created_at, js_overrides, css_overrides, \
         mobile_js_overrides, mobile_css_overrides, parent_md5) VALUES ($1, $2, false, $3, $4, $5, $6, $7, $8)",
    )
    .bind(md5)
    .bind(variables)
    .bind(now)
    .bind(overrides.first().cloned().flatten())
    .bind(overrides.get(1).cloned().flatten())
    .bind(overrides.get(2).cloned().flatten())
    .bind(overrides.get(3).cloned().flatten())
    .bind(parent_md5)
    .execute(conn)
    .await?;
    Ok(())
}

/// `BrandConfig.destroy_if_unused(md5)`.
pub async fn destroy_if_unused(pool: &PgPool, md5: &str) -> Result<(), DbError> {
    let mut tx = crate::shards::begin_write(pool).await?;
    sqlx::query(
        "DELETE FROM brand_configs b WHERE md5 = $1 \
         AND NOT EXISTS (SELECT 1 FROM accounts WHERE brand_config_md5 = b.md5) \
         AND NOT EXISTS (SELECT 1 FROM shared_brand_configs WHERE brand_config_md5 = b.md5)",
    )
    .bind(md5)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// `Progress.new(context:, tag:, message:)`, `user =`, `reset!`: the new id.
pub async fn create_progress(
    conn: &mut PgConnection,
    context_id: i64,
    context_type: &str,
    user_id: i64,
    tag: &str,
    message: Option<&str>,
    now: NaiveDateTime,
) -> Result<i64, DbError> {
    Ok(sqlx::query_scalar(
        "INSERT INTO progresses (context_id, context_type, user_id, tag, completion, workflow_state, \
         message, created_at, updated_at) VALUES ($1, $2, $3, $4, 0, 'queued', $5, $6, $6) RETURNING id",
    )
    .bind(context_id)
    .bind(context_type)
    .bind(user_id)
    .bind(tag)
    .bind(message)
    .bind(now)
    .fetch_one(conn)
    .await?)
}
