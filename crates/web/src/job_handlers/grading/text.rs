//! Submission#extract_text uses the same indexer as synchronous grading.
use super::{Call, Env, JobError, R};

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let R::ActiveRecord { id, class } = &call.receiver else {
        return Err(JobError::new("Invalid submission"));
    };
    canvas_web_core::routes::speedgrader::submission_text::extract(env, *id, class).await
}
