//! The job another region's `send_in_each_region` enqueues for
//! `with_each_shard_by_database`.
use super::Call;
use crate::periodic::region::{FanOut, REGIONAL_TAG};
use crate::worker::{Env, JobError};

pub(super) const TAGS: &[&str] = &[REGIONAL_TAG];

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    FanOut::from_call(call)?.in_region(env).await
}

pub(super) async fn on_permanent_failure(_: &Env<'_>, _: &Call, _: &JobError) -> Result<(), sqlx::Error> {
    Ok(())
}
