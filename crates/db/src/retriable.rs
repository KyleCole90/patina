//! `rescue ActiveRecord::Deadlocked` (or `RecordNotUnique`) around a write,
//! then `raise Delayed::RetriableError, message`. The job worker turns the
//! marker into a retriable `JobError` (no BackgroundJob ErrorReport, a retry
//! while attempts remain).

/// The message a write's rescue raises `Delayed::RetriableError` with.
#[derive(Debug)]
pub struct Retriable(pub &'static str);

impl std::fmt::Display for Retriable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Retriable {}

/// Postgres SQLSTATEs Rails maps to `ActiveRecord::Deadlocked` and
/// `ActiveRecord::RecordNotUnique`.
pub const DEADLOCK: &str = "40P01";
pub const UNIQUE: &str = "23505";

/// `e` as a retriable error when its SQLSTATE is one of `rescues`.
pub fn on(e: sqlx::Error, rescues: &[(&str, &'static str)]) -> sqlx::Error {
    let code = e.as_database_error().and_then(|d| d.code()).map(|c| c.into_owned());
    match rescues.iter().find(|(c, _)| code.as_deref() == Some(*c)) {
        Some((_, message)) => sqlx::Error::AnyDriverError(Box::new(Retriable(message))),
        None => e,
    }
}

/// The retriable message `on` put in `e`, if any.
pub fn message(e: &sqlx::Error) -> Option<&'static str> {
    match e {
        sqlx::Error::AnyDriverError(b) => b.downcast_ref::<Retriable>().map(|r| r.0),
        _ => None,
    }
}
