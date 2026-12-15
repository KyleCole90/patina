//! The part of `routes::pacing` other areas use; the rest is in
//! rust/crates/web-modules/src/routes/pacing.rs.

pub mod writes;
pub use writes::{enqueue_course_pace_publish, run_publish_progress};
use canvas_db::pacing_rows::AccountRow;
