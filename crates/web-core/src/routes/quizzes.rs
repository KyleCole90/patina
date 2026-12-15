//! The part of `routes::quizzes` other areas use; the rest is in
//! rust/crates/web-quizzes/src/routes/quizzes.rs.

pub mod classic_writes;
pub use classic_writes::{build_quiz_data_for_publish, build_quiz_data_for_publish_in};
pub mod common;
pub mod module_action;
pub mod overrides_api;
pub use overrides_api::new_quiz_json_by_id;
pub mod question_banks;
pub mod show_page;
pub mod take_page;
