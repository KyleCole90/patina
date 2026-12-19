//! Data fixes shared by canvas-migrate and the registered Canvas worker.
pub mod brand;
pub mod cdn;
mod content;
mod deployments;
mod fixups;
pub mod installer;
pub mod jobs;
mod lti;
mod ranges;
pub use jobs::HANDLERS;
use sqlx::PgConnection;
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub async fn run(db: &mut PgConnection, version: &str, environment: &str) -> Result<()> {
    if environment == "production" && jobs::schedule(db, version).await? {
        return Ok(());
    }
    fixups::run(
        db,
        version,
        environment == "test",
        environment != "production",
        (i64::MIN, i64::MAX),
        None,
    )
    .await
}

mod audit;
mod submissions;

pub fn invalidate(key: &str) -> Result<()> {
    if std::env::var_os("CANVAS_REDIS_HOST").is_some() {
        use canvas_web_core::routes::auth::redis_client::RedisClient;
        let mut redis = RedisClient::connect(false)?;
        redis.cmd(&["DEL", key])?;
    }
    Ok(())
}
