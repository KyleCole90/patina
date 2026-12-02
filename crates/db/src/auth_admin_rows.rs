//! SQL queries for Wave 16 auth/admin/info/jobs_v2/rate_limiting routes.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

// ---- info.rs ----

pub async fn brand_config_variables_for_account(
    pool: &PgPool,
    account_id: i64,
) -> Option<String> {
    sqlx::query_scalar(
        "SELECT bc.variables FROM accounts a JOIN brand_configs bc ON bc.md5 = a.brand_config_md5 WHERE a.id = $1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
}

pub async fn current_database_name(pool: &PgPool) -> Result<String, sqlx::Error> {
    sqlx::query_scalar("SELECT current_database()")
        .fetch_one(pool)
        .await
}

pub async fn partition_table_names(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT tablename FROM pg_tables WHERE schemaname = 'public' AND \
         (tablename LIKE 'messages_%' OR tablename LIKE 'quiz_submission_events_%' OR tablename LIKE 'versions_%')",
    )
    .fetch_all(pool)
    .await
}

pub async fn version_partition_has_row(pool: &PgPool, table: &str) -> bool {
    sqlx::query_scalar(&format!("SELECT EXISTS (SELECT 1 FROM \"{table}\")"))
        .fetch_one(pool)
        .await
        .unwrap_or(true)
}

pub async fn message_url_by_id(pool: &PgPool, msg_id: i64) -> Option<String> {
    let url: Option<Option<String>> =
        sqlx::query_scalar("SELECT url FROM messages WHERE id = $1 LIMIT 1")
            .bind(msg_id)
            .fetch_optional(pool)
            .await
            .ok();
    url.flatten().filter(|s| !s.is_empty())
}

// ---- jobs_v2.rs ----

#[derive(Clone, Debug, FromRow)]
pub struct DjShardRow {
    pub id: i64,
    pub database_server_id: Option<String>,
}

pub async fn list_delayed_job_shards(pool: &PgPool) -> Result<Vec<DjShardRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, database_server_id
         FROM switchman_shards
         WHERE id IN (
           SELECT DISTINCT COALESCE(
             delayed_jobs_shard_id,
             (SELECT id FROM switchman_shards WHERE \"default\" = true LIMIT 1)
           )
           FROM switchman_shards
         )
         ORDER BY id ASC",
    )
    .fetch_all(pool)
    .await
}

pub async fn shard_ids_block_stranded(pool: &PgPool, dj_shard_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM switchman_shards WHERE delayed_jobs_shard_id = $1 AND block_stranded = true ORDER BY id",
    )
    .bind(dj_shard_id)
    .fetch_all(pool)
    .await
}

pub async fn shard_ids_jobs_held(pool: &PgPool, dj_shard_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM switchman_shards WHERE delayed_jobs_shard_id = $1 AND jobs_held = true ORDER BY id",
    )
    .bind(dj_shard_id)
    .fetch_all(pool)
    .await
}

pub async fn first_active_account_domain(pool: &PgPool) -> Option<String> {
    sqlx::query_scalar(
        "SELECT ad.host FROM accounts a
         JOIN account_domains ad ON ad.account_id = a.id AND ad.workflow_state = 'active'
         WHERE a.parent_account_id IS NULL AND a.workflow_state = 'active'
         ORDER BY a.id ASC, ad.id ASC LIMIT 1",
    )
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
}

pub struct DjClusterCounts {
    pub queued: i64,
    pub running: i64,
    pub future: i64,
    pub blocked: i64,
}

pub async fn delayed_job_cluster_counts(
    pool: &PgPool,
    now: NaiveDateTime,
    on_hold_locked_by: &str,
) -> Result<DjClusterCounts, sqlx::Error> {
    let queued: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM delayed_jobs WHERE run_at <= $1 AND (locked_by IS NULL OR locked_by = $2)",
    )
    .bind(now)
    .bind(on_hold_locked_by)
    .fetch_one(pool)
    .await?;
    let running: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM delayed_jobs WHERE locked_at IS NOT NULL AND locked_by IS NOT NULL AND locked_by <> $1",
    )
    .bind(on_hold_locked_by)
    .fetch_one(pool)
    .await?;
    let future: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM delayed_jobs WHERE run_at > $1 AND locked_by IS NULL",
    )
    .bind(now)
    .fetch_one(pool)
    .await?;
    let blocked: i64 = sqlx::query_scalar(
        "SELECT
           COALESCE((SELECT SUM(cnt) FROM (SELECT COUNT(id) AS cnt FROM delayed_jobs WHERE strand IS NOT NULL GROUP BY strand HAVING NOT BOOL_OR(next_in_strand)) s), 0)::bigint
         + COALESCE((SELECT SUM(cnt) FROM (SELECT COUNT(id) AS cnt FROM delayed_jobs WHERE strand IS NULL AND singleton IS NOT NULL GROUP BY singleton HAVING NOT BOOL_OR(next_in_strand)) g), 0)::bigint
         + (SELECT COUNT(*) FROM delayed_jobs WHERE strand IS NULL AND singleton IS NULL AND next_in_strand = false)::bigint",
    )
    .fetch_one(pool)
    .await?;
    Ok(DjClusterCounts { queued, running, future, blocked })
}

pub async fn stuck_strands(pool: &PgPool) -> Result<Vec<(String, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT strand, COUNT(*)::bigint AS count
         FROM delayed_jobs
         WHERE strand IS NOT NULL
         GROUP BY strand
         HAVING NOT BOOL_OR(next_in_strand)
         ORDER BY strand ASC",
    )
    .fetch_all(pool)
    .await
}

pub async fn stuck_singletons(pool: &PgPool) -> Result<Vec<(String, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT singleton, COUNT(*)::bigint AS count
         FROM delayed_jobs
         WHERE strand IS NULL AND singleton IS NOT NULL
         GROUP BY singleton
         HAVING NOT BOOL_OR(next_in_strand)
         ORDER BY singleton ASC",
    )
    .fetch_all(pool)
    .await
}

pub async fn default_shard_meta(
    pool: &PgPool,
) -> Result<Option<(Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT name, database_server_id FROM switchman_shards WHERE \"default\" = true LIMIT 1",
    )
    .fetch_optional(pool)
    .await
}

// ---- rate_limiting.rs ----

#[derive(Clone, Debug, FromRow)]
pub struct OAuthClientConfigRow {
    pub id: i64,
    #[sqlx(rename = "type")]
    pub client_type: String,
    pub identifier: String,
    pub client_name: Option<String>,
    pub comment: Option<String>,
    pub root_account_id: i64,
    pub throttle_maximum: Option<i32>,
    pub throttle_high_water_mark: Option<i32>,
    pub throttle_outflow: Option<i32>,
    pub throttle_upfront_cost: Option<i32>,
    pub updated_by_id: i64,
    pub updated_by_name: Option<String>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

pub async fn list_oauth_client_configs(
    pool: &PgPool,
    account_id: i64,
    order_by: &str,
    asc: bool,
) -> Result<Vec<OAuthClientConfigRow>, sqlx::Error> {
    let dir = if asc { "ASC" } else { "DESC" };
    let order_sql = match order_by {
        "updated_by" => format!("u.name {dir}, c.id {dir}"),
        "type" => format!("c.type {dir}, c.id {dir}"),
        "identifier" => format!("c.identifier {dir}, c.id {dir}"),
        "client_name" => format!("c.client_name {dir}, c.id {dir}"),
        "throttle_high_water_mark" => format!("c.throttle_high_water_mark {dir}, c.id {dir}"),
        "throttle_outflow" => format!("c.throttle_outflow {dir}, c.id {dir}"),
        "comment" => format!("c.comment {dir}, c.id {dir}"),
        "updated_at" => format!("c.updated_at {dir}, c.id {dir}"),
        _ => format!("c.created_at {dir}, c.id {dir}"),
    };
    let join_kind = if order_by == "updated_by" { "INNER JOIN" } else { "LEFT JOIN" };
    let sql = format!(
        "SELECT c.id, c.type, c.identifier, c.client_name, c.comment, c.root_account_id, \
         c.throttle_maximum, c.throttle_high_water_mark, c.throttle_outflow, c.throttle_upfront_cost, \
         c.updated_by_id, u.name AS updated_by_name, c.workflow_state, c.created_at, c.updated_at \
         FROM oauth_client_configs c {join_kind} users u ON u.id = c.updated_by_id \
         WHERE c.root_account_id = $1 AND c.workflow_state = 'active' \
         ORDER BY {order_sql}"
    );
    sqlx::query_as(&sql).bind(account_id).fetch_all(pool).await
}

pub async fn find_oauth_client_config(
    pool: &PgPool,
    account_id: i64,
    id: i64,
) -> Result<Option<OAuthClientConfigRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT c.id, c.type, c.identifier, c.client_name, c.comment, c.root_account_id, \
         c.throttle_maximum, c.throttle_high_water_mark, c.throttle_outflow, c.throttle_upfront_cost, \
         c.updated_by_id, u.name AS updated_by_name, c.workflow_state, c.created_at, c.updated_at \
         FROM oauth_client_configs c LEFT JOIN users u ON u.id = c.updated_by_id \
         WHERE c.root_account_id = $1 AND c.id = $2",
    )
    .bind(account_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn oauth_client_config_exists(
    pool: &PgPool,
    account_id: i64,
    client_type: &str,
    identifier: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM oauth_client_configs WHERE root_account_id = $1 AND type = $2 AND identifier = $3)",
    )
    .bind(account_id)
    .bind(client_type)
    .bind(identifier)
    .fetch_one(pool)
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_oauth_client_config(
    pool: &PgPool,
    client_type: &str,
    identifier: &str,
    client_name: Option<&str>,
    comment: Option<&str>,
    account_id: i64,
    max: Option<i32>,
    hwm: Option<i32>,
    outflow: Option<i32>,
    updated_by_id: i64,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO oauth_client_configs \
         (type, identifier, client_name, comment, root_account_id, throttle_maximum, \
          throttle_high_water_mark, throttle_outflow, updated_by_id, workflow_state, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'active', $10, $10) RETURNING id",
    )
    .bind(client_type)
    .bind(identifier)
    .bind(client_name)
    .bind(comment)
    .bind(account_id)
    .bind(max)
    .bind(hwm)
    .bind(outflow)
    .bind(updated_by_id)
    .bind(now)
    .fetch_one(pool)
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn update_oauth_client_config(
    pool: &PgPool,
    id: i64,
    account_id: i64,
    max: Option<i32>,
    hwm: Option<i32>,
    outflow: Option<i32>,
    client_name: Option<&str>,
    comment: Option<&str>,
    updated_by_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE oauth_client_configs \
         SET throttle_maximum = $1, throttle_high_water_mark = $2, throttle_outflow = $3, \
             client_name = $4, comment = $5, updated_by_id = $6, updated_at = $7 \
         WHERE id = $8 AND root_account_id = $9",
    )
    .bind(max)
    .bind(hwm)
    .bind(outflow)
    .bind(client_name)
    .bind(comment)
    .bind(updated_by_id)
    .bind(now)
    .bind(id)
    .bind(account_id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn soft_delete_oauth_client_config(
    pool: &PgPool,
    id: i64,
    account_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE oauth_client_configs SET workflow_state = 'deleted', updated_at = $1 \
         WHERE id = $2 AND root_account_id = $3",
    )
    .bind(now)
    .bind(id)
    .bind(account_id)
    .execute(pool)
    .await?;
    Ok(())
}
