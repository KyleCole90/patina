//! What a resolver does when a query it runs fails.
//!
//! `GraphQLController#execute` rescues nothing, so when Postgres raises on a
//! statement Rails raises too: `rescue_action_in_api` writes an `ErrorReport`
//! and answers 500 with its id. Rust answers the same 500 itself
//! ([`Fallback::after_write`]), and proxying would only make Rails run the
//! same failing statement again. An error Rust alone hits, decoding a row
//! say, is a port gap Rails doesn't share: that request still goes to Rails.

use crate::api::Fallback;
use canvas_flags::EvalError;

/// `.map_err(db_err)` on a database, policy-load or flag-evaluation call.
pub fn db_err<E: std::fmt::Debug + 'static>(e: E) -> Fallback {
    let mut any: Box<dyn std::any::Any> = Box::new(e);
    if let Some(flag) = any.downcast_mut::<EvalError>() {
        match std::mem::replace(flag, EvalError::Unported("")) {
            EvalError::Unported(why) => return Fallback(why),
            EvalError::Db(e) => any = Box::new(e),
        }
    }
    match any.downcast::<canvas_db::Error>() {
        Ok(e) if raised_in_rails_too(&e) => Fallback::after_write(*e),
        _ => Fallback("graphql: db error"),
    }
}

/// Postgres raised, or the connection failed: Rails' statement fails alike.
fn raised_in_rails_too(e: &canvas_db::Error) -> bool {
    matches!(
        e,
        canvas_db::Error::Database(_)
            | canvas_db::Error::Io(_)
            | canvas_db::Error::PoolTimedOut
            | canvas_db::Error::PoolClosed
    )
}
