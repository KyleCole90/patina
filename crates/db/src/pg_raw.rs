//! Queries the port issues with Rails' exact SQL text, where the error
//! Postgres answers is what Rails reports.

use sqlx::PgPool;

/// The parts of a Postgres error `PG::Error#message` is built from.
pub struct PgErr {
    pub code: String,
    pub is_error: bool,
    pub message: String,
    /// 1-based character position in the query.
    pub position: Option<usize>,
}

/// `SELECT COUNT(*) ...`: the count, or the error Postgres answered.
pub async fn count(pool: &PgPool, sql: &str) -> Result<Result<i64, PgErr>, sqlx::Error> {
    match sqlx::query_scalar::<_, i64>(sql).fetch_one(pool).await {
        Ok(n) => Ok(Ok(n)),
        Err(sqlx::Error::Database(e)) => {
            let pg = e.downcast_ref::<sqlx::postgres::PgDatabaseError>();
            let position = match pg.position() {
                Some(sqlx::postgres::PgErrorPosition::Original(p)) => Some(p),
                _ => None,
            };
            Ok(Err(PgErr {
                code: pg.code().to_string(),
                is_error: pg.severity().is_error(),
                message: pg.message().to_string(),
                position,
            }))
        }
        Err(e) => Err(e),
    }
}
