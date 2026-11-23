//! Postgres access for the Canvas schema: the pool, shard routing, and one
//! module per table with its row struct and queries.

pub mod access_tokens;
pub mod accounts;
pub mod config;
pub mod developer_keys;
pub mod feature_flags;
pub mod grants;
pub mod pseudonyms;
pub mod settings;
mod shards;
pub mod users;

pub use config::DbConfig;
pub use shards::{Shard, Shards};
pub use sqlx::{Error, PgPool};

/// `connection.verify!`: one round trip.
pub async fn ping(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT 1").execute(pool).await.map(drop)
}
