//! Dispatch by the persisted inst-jobs tag. Claims use the same lists as
//! execution so a worker never takes a job owned by another deployment.
use crate::ruby::RubyValue;
use crate::worker::{Env, JobError};

pub(crate) mod batch;
mod cleanup;
pub use cleanup::{expire_imports, register_duplicate_reporter};
mod courses;
mod grading;
pub use grading::submission_word_count;
mod maintenance;
mod messaging;
mod parse;
mod partitions;
mod regional;
mod scheduled;
pub use scheduled::MISSING_SUBMISSION;
mod sis_accounts;
pub use sis_accounts::update_course_associations;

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

type HandlerFuture<'a, E> = std::pin::Pin<Box<dyn Future<Output = Result<(), E>> + Send + 'a>>;

pub struct WebHandlers {
    pub tags: &'static [&'static str],
    pub perform: for<'a> fn(&'a Env<'_>, &'a Call) -> HandlerFuture<'a, JobError>,
    pub on_permanent_failure: for<'a> fn(&'a Env<'_>, &'a Call, &'a JobError) -> HandlerFuture<'a, sqlx::Error>,
}

static WEB: std::sync::OnceLock<&'static [WebHandlers]> = std::sync::OnceLock::new();

pub fn register_web(handlers: &'static [WebHandlers]) {
    WEB.get_or_init(|| {
        let mut seen: std::collections::HashSet<_> = native_tags().collect();
        for tag in handlers.iter().flat_map(|area| area.tags) {
            assert!(seen.insert(tag), "multiple handlers for {tag}");
        }
        handlers
    });
}

fn web() -> &'static [WebHandlers] {
    WEB.get().copied().unwrap_or_default()
}

pub fn tags() -> impl Iterator<Item = &'static str> {
    native_tags().chain(web().iter().flat_map(|area| area.tags.iter().copied()))
}

macro_rules! registry {
    ($($area:ident),+) => {
        fn native_tags() -> impl Iterator<Item = &'static str> {
            [$($area::TAGS),+].into_iter().flatten().copied()
        }

        impl Call {
            pub async fn perform(&self, env: &Env<'_>) -> Result<(), JobError> {
                if let Some(msg) = crate::worker::test_fail_job_tag(&self.tag) {
                    return Err(JobError::new(msg));
                }
                $(if $area::TAGS.contains(&self.tag.as_str()) {
                    return $area::perform(env, self).await;
                })+
                if let Some(area) = web().iter().find(|a| a.tags.contains(&self.tag.as_str())) {
                    return (area.perform)(env, self).await;
                }
                if self.tag == "Kernel.raise" {
                    return Err(kernel_raise(&self.args));
                }
                Err(JobError::new(format!("Unregistered job: {}", self.tag)))
            }

            pub async fn on_permanent_failure(&self, env: &Env<'_>, error: &JobError) -> Result<(), sqlx::Error> {
                $(if $area::TAGS.contains(&self.tag.as_str()) {
                    return $area::on_permanent_failure(env, self, error).await;
                })+
                if let Some(area) = web().iter().find(|a| a.tags.contains(&self.tag.as_str())) {
                    return (area.on_permanent_failure)(env, self, error).await;
                }
                Ok(())
            }
        }
    };
}

/// `Kernel.raise(*args)` as a job body: a String raises RuntimeError, an
/// exception class raises itself with the next argument as the message, and
/// anything else is Ruby's TypeError.
fn kernel_raise(args: &[RubyValue]) -> JobError {
    match args {
        [] => JobError::new("unhandled exception"),
        [RubyValue::Str(msg)] => JobError::new(msg.clone()),
        [RubyValue::Class(class)] => JobError::raised(class.clone(), class.clone()),
        [RubyValue::Class(class), RubyValue::Str(msg), ..] => JobError::raised(class.clone(), msg.clone()),
        _ => JobError::raised("TypeError", "exception class/object expected"),
    }
}

registry!(cleanup, courses, grading, maintenance, messaging, partitions, regional, scheduled, sis_accounts);

#[test]
fn every_tag_has_one_owner() {
    let mut owners = std::collections::HashSet::new();
    for tag in tags() {
        assert!(owners.insert(tag), "multiple handlers for {tag}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ruby::{PerformableMethod, RubyJob};

    #[test]
    fn invalid_receivers_and_bad_arguments_do_not_dispatch() {
        for yaml in [
            "--- !ruby/struct:Delayed::PerformableMethod {method: :go, args: []}",
            "--- !ruby/struct:Delayed::PerformableMethod {object: !ruby/class Course, method: :go, args: 4}",
            "--- !ruby/struct:Delayed::PerformableMethod {object: !ruby/class User, method: :go, args: []}",
            "--- *missing",
            "--- []",
        ] {
            assert!(Call::parse(1, None, "Course.go", yaml).is_err(), "{yaml}");
        }
    }

    #[test]
    fn psych_round_trip_retains_records_symbols_and_keywords() {
        let job = RubyJob::PerformableMethod(
            PerformableMethod::on_record("Course", 23, "go")
                .arg(RubyValue::Symbol("all".into()))
                .kwarg("force", RubyValue::Bool(true)),
        );
        let call = Call::parse(7, Some(9), &job.tag(), &job.handler()).unwrap();
        assert_eq!(call.payload, job.to_ruby_value());
        assert_eq!(call.method, "go");
        assert_eq!(call.args, [RubyValue::Symbol("all".into())]);
    }

    #[test]
    fn active_job_wrapper_uses_nested_arguments() {
        let yaml = "--- !ruby/object:ActiveJob::QueueAdapters::DelayedJobAdapter::JobWrapper\njob_data:\n  job_class: ExportJob\n  arguments: [1, &title hi, *title]\n";
        let call = Call::parse(1, None, "ExportJob", yaml).unwrap();
        assert_eq!(
            call.args,
            [
                RubyValue::Int(1),
                RubyValue::Str("hi".into()),
                RubyValue::Str("hi".into())
            ]
        );
    }
}

#[test]
fn kernel_raise_matches_ruby() {
    let s = |v: &str| RubyValue::Str(v.into());
    let e = kernel_raise(&[s("boom")]);
    assert_eq!((e.class.as_ref(), e.message.as_str()), ("RuntimeError", "boom"));
    let e = kernel_raise(&[RubyValue::Class("ArgumentError".into()), s("bad")]);
    assert_eq!((e.class.as_ref(), e.message.as_str()), ("ArgumentError", "bad"));
    let e = kernel_raise(&[RubyValue::ActiveRecord { class: "Progress".into(), id: 1 }, s("x")]);
    assert_eq!((e.class.as_ref(), e.message.as_str()), ("TypeError", "exception class/object expected"));
}
