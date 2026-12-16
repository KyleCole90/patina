use super::Call;
use canvas_jobs::worker::{Env, JobError};

pub(super) const TAGS: &[&str] = &[];

pub(super) async fn perform(_: &Env<'_>, call: &Call) -> Result<(), JobError> {
    Err(JobError::new(format!("Unregistered job: {}", call.tag)))
}

pub(super) async fn on_permanent_failure(_: &Env<'_>, _: &Call, _: &JobError) -> Result<(), sqlx::Error> {
    Ok(())
}
