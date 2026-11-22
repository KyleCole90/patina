//! Shard routing. With no `switchman_shards` row marked default, Switchman's
//! `DefaultShard` owns every id and a global id equals its local id. Only that
//! shard is wired; another shard slots in as one more entry in `pools`.

use std::collections::HashMap;

use canvas_core::id::GlobalId;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

use crate::DbConfig;

#[derive(Clone)]
pub struct Shards {
    /// The `switchman_shards.id` of the default shard, when it has a row.
    default_id: Option<i64>,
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
        Self::from_default_pool(pool).await
    }

    pub async fn from_default_pool(pool: PgPool) -> Result<Shards, sqlx::Error> {
        let default_id: Option<i64> =
            sqlx::query_scalar("SELECT id FROM public.switchman_shards WHERE \"default\" LIMIT 1")
                .fetch_optional(&pool)
                .await?;
        Ok(Shards {
            default_id,
            pools: HashMap::from([(0, pool)]),
        })
    }

    pub fn default_pool(&self) -> &PgPool {
        &self.pools[&0]
    }

    /// `None` for an id on a shard this process has no pool for.
    pub fn locate(&self, id: GlobalId) -> Option<Shard<'_>> {
        let shard = match id.shard() {
            s if Some(s) == self.default_id => 0,
            s => s,
        };
        self.pools.get(&shard).map(|pool| Shard {
            pool,
            local_id: id.local(),
        })
    }
}
