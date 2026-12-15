//! The part of `routes::dev_keys` other areas use; the rest is in
//! rust/crates/web-accounts/src/routes/dev_keys.rs.

pub mod input;
pub mod json;
pub mod lti_config;
pub mod scopes;
use serde_json::json;
