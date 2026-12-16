//! Switchman reads return ids relative to the default shard. Keep foreign
//! ids global through lookup, policy and rendering. Localizing them in a
//! handler would conflate e.g. two accounts with the same primary key.

use std::sync::{Arc, Mutex};

use canvas_core::id::{GlobalId, IDS_PER_SHARD};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

use crate::DbConfig;

#[derive(Clone)]
pub struct Shards {
    pool: PgPool,
    // Bound the cache even when requests name arbitrary sets of shards.
    last: Arc<Mutex<Option<Selection>>>,
}

struct Selection {
    default: i64,
    schemas: Vec<(i64, String, i64)>,
    pool: PgPool,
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
        Shards { pool, last: Arc::default() }
    }

    pub fn default_pool(&self) -> &PgPool {
        &self.pool
    }

    /// Build a read scope including the requested schemas and the default
    /// shard (login, site admin, domain root). Recheck registration and
    /// namespace OIDs every request: specs drop and recreate shard schemas.
    /// Only connections in this pool see the temporary, read-only views.
    pub async fn including(&self, ids: &[i64]) -> Result<Option<Self>, sqlx::Error> {
        if ids.is_empty() {
            return Ok(None);
        }
        let schemas: Vec<(i64, String, i64)> = sqlx::query_as(
            r#"SELECT s.id, s.name, n.oid::bigint
               FROM public.switchman_shards s JOIN pg_namespace n ON n.nspname = s.name
               WHERE NOT s."default" AND s.id = ANY($1) AND s.name <> 'public'
               ORDER BY s.id"#,
        ).bind(ids).fetch_all(&self.pool).await?;
        if schemas.is_empty() {
            return Ok(None);
        }
        let default = default_shard_id(&self.pool).await?;
        let mut last = self.last.lock().unwrap();
        if let Some(cached) = last.as_ref()
            && cached.default == default && cached.schemas == schemas
        {
            return Ok(Some(Self::from_default_pool(cached.pool.clone())));
        }
        let selected: Vec<i64> = schemas.iter().map(|s| s.0).collect();
        let pool = PgPoolOptions::new()
            .max_connections(4)
            .after_connect(move |conn, _| {
                let selected = selected.clone();
                Box::pin(async move {
                    let views: Vec<String> = sqlx::query_scalar(include_str!("shard_views.sql"))
                        .bind(&selected)
                        .bind(IDS_PER_SHARD)
                        .bind(default)
                        .fetch_all(&mut *conn).await?;
                    // Only allow a remote lookup on connections that carry
                    // the matching projections, never on public shadow rows.
                    sqlx::query("SELECT set_config('canvas.read_shards', $1::bigint[]::text, false)")
                        .bind(&selected).execute(&mut *conn).await?;
                    for view in views {
                        sqlx::query(&view).persistent(false).execute(&mut *conn).await?;
                    }
                    Ok(())
                })
            })
            .connect_lazy_with((*self.pool.connect_options()).clone());
        *last = Some(Selection { default, schemas, pool: pool.clone() });
        Ok(Some(Self::from_default_pool(pool)))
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

/// Shard.relative_id_for in the request's default-relative read scope.
pub async fn relative_id(pool: &PgPool, id: i64) -> Result<Option<i64>, sqlx::Error> {
    match home(pool, id).await? {
        Home::Default(local) => Ok(Some(local)),
        Home::Nowhere => Ok(None),
        Home::Other => {
            let selected: bool = sqlx::query_scalar(
                "SELECT COALESCE($1 = ANY(current_setting('canvas.read_shards', true)::bigint[]), false)",
            ).bind(GlobalId(id).shard()).fetch_one(pool).await?;
            Ok(selected.then_some(id))
        }
    }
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
