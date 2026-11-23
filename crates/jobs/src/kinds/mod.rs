//! What each [`Job`] kind does. One module per kind.

pub mod accessibility_course_scan;

use crate::job::Job;
use crate::worker::{Env, JobError};

impl Job {
    /// `payload_object.perform`.
    pub async fn perform(&self, env: &Env<'_>) -> Result<(), JobError> {
        match self {
            Job::AccessibilityCourseScan { progress_id } => accessibility_course_scan::perform(env, *progress_id).await,
            #[cfg(test)]
            Job::Test { fail: Some(message), .. } => Err(JobError::new(message.clone())),
            #[cfg(test)]
            Job::Test { .. } => Ok(()),
        }
    }

    /// `payload_object.on_permanent_failure(error)`, before the row moves
    /// to `failed_jobs`.
    pub async fn on_permanent_failure(&self, env: &Env<'_>, error: &JobError) -> Result<(), sqlx::Error> {
        match self {
            Job::AccessibilityCourseScan { progress_id } => {
                accessibility_course_scan::on_permanent_failure(env, *progress_id, error).await
            }
            #[cfg(test)]
            Job::Test { .. } => Ok(()),
        }
    }
}
