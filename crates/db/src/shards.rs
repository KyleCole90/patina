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
