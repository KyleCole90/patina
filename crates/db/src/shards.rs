//! Shard routing. With no `switchman_shards` row marked default, Switchman's
//! `DefaultShard` owns every id and a global id equals its local id. Only that
//! shard is wired; another shard slots in as one more entry in `pools`.
//! Nothing read from `switchman_shards` is cached, so a row specs create or
//! delete takes effect on the next lookup (test-mode contract, Reset).

use std::collections::HashMap;

use canvas_core::id::GlobalId;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

use crate::DbConfig;

#[derive(Clone)]
pub struct Shards {
    /// Key 0 is the default shard.
    pools: HashMap<i64, PgPool>,
}

/// Where a record lives: the pool to query and the id as stored there.
#[derive(Clone, Copy)]
pub struct Shard<'a> {
    pub pool: &'a PgPool,
    pub local_id: i64,
}

impl Shards {
    pub async fn connect(cfg: &DbConfig) -> Result<Shards, sqlx::Error> {
        let pool = PgPoolOptions::new()
            .max_connections(10)
            .connect(&cfg.url)
            .await?;
        Ok(Self::from_default_pool(pool))
    }

    pub fn from_default_pool(pool: PgPool) -> Shards {
        Shards {
            pools: HashMap::from([(0, pool)]),
        }
    }

    pub fn default_pool(&self) -> &PgPool {
        &self.pools[&0]
    }

    /// `None` for an id on a shard this process has no pool for.
    pub async fn locate(&self, id: GlobalId) -> Result<Option<Shard<'_>>, sqlx::Error> {
        let shard = match id.shard() {
            0 => 0,
            s => {
                let default_id: Option<i64> = sqlx::query_scalar(
                    "SELECT id FROM public.switchman_shards WHERE \"default\" LIMIT 1",
                )
                .fetch_optional(self.default_pool())
                .await?;
                if Some(s) == default_id { 0 } else { s }
            }
        };
        Ok(self.pools.get(&shard).map(|pool| Shard {
            pool,
            local_id: id.local(),
        }))
    }
}

/// The id of the `switchman_shards` row marked default, or 0 without one.
/// Global ids are `shard * 10^13 + local id`.
pub async fn default_shard_id(pool: &PgPool) -> Result<i64, sqlx::Error> {
    let id: Option<i64> =
        sqlx::query_scalar("SELECT id FROM public.switchman_shards WHERE \"default\" LIMIT 1")
            .fetch_optional(pool)
            .await?;
    Ok(id.unwrap_or(0))
}

/// Where Switchman's `Shard.local_id_for` puts an id a request names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Home {
    /// A local id, or a global id on the default shard (as its local id).
    Default(i64),
    /// A global id on another shard that exists.
    Other,
    /// A global id whose shard doesn't exist: `relative_id_for` leaves it
    /// whole, and it matches no row.
    Nowhere,
}

pub async fn home(pool: &PgPool, id: i64) -> Result<Home, sqlx::Error> {
    let gid = GlobalId(id.abs());
    if gid.shard() == 0 {
        return Ok(Home::Default(id));
    }
    let default: Option<bool> = sqlx::query_scalar("SELECT \"default\" FROM public.switchman_shards WHERE id = $1")
        .bind(gid.shard())
        .fetch_optional(pool)
        .await?;
    Ok(match default {
        None => Home::Nowhere,
        Some(true) => Home::Default(id.signum() * gid.local()),
        Some(false) => Home::Other,
    })
}

/// The ids of every `switchman_shards` row but the default one.
pub async fn other_shard_ids(pool: &PgPool) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM public.switchman_shards WHERE NOT \"default\"")
        .fetch_all(pool)
        .await
}

/// The `switchman_shards` row marked default, for `Shard#as_json`.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ShardRow {
    pub id: i64,
    pub name: Option<String>,
    pub database_server_id: Option<String>,
    pub settings: Option<String>,
    pub delayed_jobs_shard_id: Option<i64>,
    pub created_at: chrono::NaiveDateTime,
    pub updated_at: chrono::NaiveDateTime,
    pub block_stranded: Option<bool>,
    pub jobs_held: Option<bool>,
    pub migrate_from_delayed_jobs_shard_id: Option<i64>,
}

pub async fn default_shard_row(pool: &PgPool) -> Result<Option<ShardRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, database_server_id, settings, delayed_jobs_shard_id, created_at, updated_at,
                block_stranded, jobs_held, migrate_from_delayed_jobs_shard_id
           FROM public.switchman_shards WHERE \"default\" LIMIT 1",
    )
    .fetch_optional(pool)
    .await
}

/// Activate a schema for a read-only group of unqualified queries. Never
/// inherit public tables on a missing shard, or leave search_path on a
/// pooled connection after the request.
pub async fn read_on(pool: &PgPool, id: Option<i64>) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION READ ONLY").execute(&mut *tx).await?;
    activate(&mut tx, id).await?;
    Ok(tx)
}

/// SwitchmanInstJobs resolves the default shard's explicit destination
/// first, then the first configured job shard, then the default itself.
pub async fn job_transaction(pool: &PgPool) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let id: Option<i64> = sqlx::query_scalar(
        r#"SELECT delayed_jobs_shard_id FROM public.switchman_shards
           WHERE delayed_jobs_shard_id IS NOT NULL
           ORDER BY "default" DESC, delayed_jobs_shard_id LIMIT 1"#,
    ).fetch_optional(&mut *tx).await?;
    activate(&mut tx, id).await?;
    Ok(tx)
}

async fn activate(conn: &mut sqlx::PgConnection, id: Option<i64>) -> Result<(), sqlx::Error> {
    if let Some(id) = id {
        let schema: String = sqlx::query_scalar(
            r#"SELECT quote_ident(n.nspname) FROM public.switchman_shards s
               JOIN pg_namespace n ON n.nspname = CASE WHEN s."default" THEN 'public' ELSE s.name END
               WHERE s.id=$1"#,
        ).bind(id).fetch_one(&mut *conn).await?;
        sqlx::query("SELECT set_config('search_path', $1, true)").bind(schema).execute(&mut *conn).await?;
    }
    Ok(())
}
