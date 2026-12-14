//! What a resolver does when a query it runs fails.
//!
//! `GraphQLController#execute` rescues nothing, so when Postgres raises on a
//! statement Rails raises too: `rescue_action_in_api` writes an `ErrorReport`
//! and answers 500 with its id. Rust answers the same 500 itself
//! ([`Fallback::after_write`]), and proxying would only make Rails run the
//! same failing statement again. An error Rust alone hits, decoding a row
//! say, is a port gap Rails doesn't share: that request still goes to Rails.

use crate::api::Fallback;

/// `.map_err(db_err)` on a database, policy-load or flag-evaluation call.
pub fn db_err<E: std::fmt::Debug + 'static>(e: E) -> Fallback {
    crate::api::raised::db_err_as(e, "graphql: db error")
}

/// `CreateDiscussionEntry` raising: the report belongs to the mutation
/// file's team and carries the topic's context (the other entry
/// mutations leave `@context` unset).
pub fn note_entry_raise(context_type: &str, context_id: i64) {
    crate::after_write::note_team("vice");
    crate::after_write::note_context(context_type, context_id);
}
