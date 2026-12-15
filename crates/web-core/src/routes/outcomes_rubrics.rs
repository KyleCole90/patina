//! The part of `routes::outcomes_rubrics` other areas use; the rest is in
//! rust/crates/web-grading/src/routes/outcomes_rubrics.rs.

pub mod academic_benchmark;
pub mod callbacks;
pub mod common;
pub mod html;
pub mod outcomes_api;
pub mod outcomes_service;
pub use outcomes_api::ruby_to_f;
pub mod rubrics_api;
pub mod rubrics_writes;
