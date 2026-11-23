//! The job registry: every kind of job Rust runs is a variant of [`Job`],
//! carrying its arguments.
//!
//! # Handler format
//!
//! The `handler` column holds `--- !rust ` followed by the job as one line of
//! JSON, tagged by `kind`:
//!
//! ```text
//! --- !rust {"kind":"accessibility_course_scan","progress_id":12}
//! ```
//!
//! That is a YAML document whose root is a flow mapping with the local tag
//! `!rust`. Psych loads it as a plain `Hash`, which has no `perform`, so a
//! Ruby worker that ever claimed one would raise `DeserializationError`
//! instead of running anything. Ruby workers never claim one, though: Rust
//! jobs go on their own queue ([`crate::queue::RUST_QUEUE`]), and inst-jobs
//! claims by queue (`Delayed::Settings.queue`, `canvas_queue`).
//!
//! The `tag` column keeps the name Ruby would have written for the same work,
//! so job listings and `expects_job_with_tag` read the same.

use serde::{Deserialize, Serialize};

pub const HANDLER_PREFIX: &str = "--- !rust ";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Job {
    /// `progress.process_job(Accessibility::CourseScanService, :scan, ...)`.
    AccessibilityCourseScan { progress_id: i64 },
    /// For the queue tests: succeeds, or fails with `fail` as its message.
    #[cfg(test)]
    Test { label: String, fail: Option<String> },
}

impl Job {
    pub fn handler(&self) -> String {
        let json = serde_json::to_string(self).expect("a job serializes");
        format!("{HANDLER_PREFIX}{json}")
    }

    /// `None` for a handler Rust didn't write (Ruby YAML) or a kind this
    /// build doesn't know.
    pub fn parse(handler: &str) -> Option<Job> {
        serde_json::from_str(handler.strip_prefix(HANDLER_PREFIX)?).ok()
    }

    /// `Delayed::PerformableMethod#tag` for the Ruby call this job replaces.
    pub fn tag(&self) -> &'static str {
        match self {
            Job::AccessibilityCourseScan { .. } => "Accessibility::CourseScanService.scan",
            #[cfg(test)]
            Job::Test { .. } => "Test#perform",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handler_round_trips() {
        let job = Job::AccessibilityCourseScan { progress_id: 12 };
        assert_eq!(job.handler(), r#"--- !rust {"kind":"accessibility_course_scan","progress_id":12}"#);
        assert_eq!(Job::parse(&job.handler()), Some(job));
    }

    #[test]
    fn ruby_yaml_is_not_a_rust_job() {
        let ruby = "--- !ruby/struct:Delayed::PerformableMethod\nobject: !ruby/ActiveRecord:User 5221\n";
        assert_eq!(Job::parse(ruby), None);
        assert_eq!(Job::parse(r#"--- !rust {"kind":"no_such_kind"}"#), None);
    }
}
