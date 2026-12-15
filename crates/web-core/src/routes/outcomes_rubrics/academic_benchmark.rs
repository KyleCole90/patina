//! The part of `routes::outcomes_rubrics::academic_benchmark` other areas use; the rest is in
//! rust/crates/web-grading/src/routes/outcomes_rubrics/academic_benchmark.rs.

use crate::api::Fallback;

/// An exception the AcademicBenchmarks gem raises: `available` answers its
/// 500, `create` rescues it into its `error`.
pub struct Raised(pub &'static str, pub String);

impl From<Raised> for Fallback {
    fn from(Raised(class, message): Raised) -> Fallback {
        Fallback::raised(class, message)
    }
}
