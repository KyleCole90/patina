//! The part of `routes::speedgrader` other areas use; the rest is in
//! rust/crates/web-submissions/src/routes/speedgrader.rs.

pub mod common;
pub mod json;
pub mod page;
pub mod rubric_assessments;
pub mod rubric_assessments_extra;
pub mod submission_text;
pub use rubric_assessments::{calculate_outcome_percent, parse_outcome_scoring, proficiency_scoring, write_result_version};
pub use rubric_assessments_extra::enqueue_student_outcome_rollup;

// Legacy `Submission#as_json` pieces, shared with `submissions#update` (web).
pub use json::submission_word_count_pub as submission_word_count;
pub use rubric_assessments::{format_points_grade, submission_attrs_map};
