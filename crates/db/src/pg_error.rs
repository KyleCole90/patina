//! The parts of a Postgres error that Rails' `PG::Error` message carries.

/// SQLSTATE and the fields libpq prints for an error the server raised.
pub struct PgErrorParts {
    pub code: String,
    pub message: String,
    pub position: Option<usize>,
    pub detail: Option<String>,
    pub hint: Option<String>,
    pub context: Option<String>,
}

/// `None` unless the server raised `e` (not a decode or connection error).
pub fn parts(e: &sqlx::Error) -> Option<PgErrorParts> {
    let sqlx::Error::Database(db) = e else { return None };
    let pg = db.try_downcast_ref::<sqlx::postgres::PgDatabaseError>()?;
    Some(PgErrorParts {
        code: pg.code().to_string(),
        message: pg.message().to_string(),
        position: match pg.position() {
            Some(sqlx::postgres::PgErrorPosition::Original(p)) => Some(p),
            _ => None,
        },
        detail: pg.detail().map(str::to_string),
        hint: pg.hint().map(str::to_string),
        context: pg.r#where().map(str::to_string),
    })
}
