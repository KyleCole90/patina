//! The part of `routes::lti::service_gates` other areas use; the rest is in
//! rust/crates/web-lti/src/routes/lti/service_gates.rs.

pub mod submissions;
pub use submissions::attachment_ids;
