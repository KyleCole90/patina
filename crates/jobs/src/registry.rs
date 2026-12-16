//! Dispatch by the persisted inst-jobs tag. Claims use the same lists as
//! execution so a worker never takes a job owned by another deployment.
use crate::ruby::RubyValue;
use crate::worker::{Env, JobError};

mod courses;
mod grading;
mod messaging;
mod sis_accounts;

#[derive(Debug)]
pub struct Call {
    pub tag: String,
    pub receiver: RubyValue,
    pub method: String,
    pub args: Vec<RubyValue>,
    pub payload: RubyValue,
    pub shard_id: Option<i64>,
    pub job_id: i64,
}

macro_rules! registry {
    ($($area:ident),+) => {
        pub fn tags() -> impl Iterator<Item = &'static str> {
            [$($area::TAGS),+].into_iter().flatten().copied()
        }

        impl Call {
            pub async fn perform(&self, env: &Env<'_>) -> Result<(), JobError> {
                $(if $area::TAGS.contains(&self.tag.as_str()) {
                    return $area::perform(env, self).await;
                })+
                Err(JobError::new(format!("Unregistered job: {}", self.tag)))
            }

            pub async fn on_permanent_failure(&self, env: &Env<'_>, error: &JobError) -> Result<(), sqlx::Error> {
                $(if $area::TAGS.contains(&self.tag.as_str()) {
                    return $area::on_permanent_failure(env, self, error).await;
                })+
                Ok(())
            }
        }
    };
}

registry!(courses, grading, messaging, sis_accounts);

#[test]
fn every_tag_has_one_owner() {
    let mut owners = std::collections::HashSet::new();
    for tag in tags() {
        assert!(owners.insert(tag), "multiple handlers for {tag}");
    }
}
