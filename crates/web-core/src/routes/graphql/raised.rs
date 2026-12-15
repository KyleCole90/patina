//! The part of `routes::graphql::raised` other areas use; the rest is in
//! rust/crates/web-graphql/src/routes/graphql/raised.rs.

use crate::api::Fallback;

/// `.map_err(db_err)` on a database, policy-load or flag-evaluation call.
pub fn db_err<E: std::fmt::Debug + 'static>(e: E) -> Fallback {
    crate::api::raised::db_err_as(e, "graphql: db error")
}
