//! Running jobs: `Delayed::Worker#perform` for one claimed row, the drain
//! `run_jobs` uses, and the polling loop a worker process runs.

use std::time::Duration;

use canvas_db::PgPool;
use chrono::NaiveDateTime;

use crate::job::Job;
use crate::queue::{self, JobRow, RUST_QUEUE, priority};

/// What a job runs against.
pub struct Env<'a> {
    pub pool: &'a PgPool,
    pub flags: &'a canvas_flags::Registry,
    /// `Rails.env.local?`, for flag lookups.
    pub local: bool,
    /// `Time.now.utc`; the spec harness's clock in test mode.
    pub now: &'a (dyn Fn() -> NaiveDateTime + Send + Sync),
}

impl Env<'_> {
    pub fn now(&self) -> NaiveDateTime {
        (self.now)()
    }
}

/// Why a job raised.
#[derive(Debug)]
pub struct JobError {
    pub message: String,
    /// `Delayed::Backend::RecordNotFound`: Canvas's `on_max_failures`
    /// deletes such a job instead of keeping it in `failed_jobs`.
    pub record_not_found: bool,
}

impl JobError {
    pub fn new(message: impl Into<String>) -> JobError {
        JobError { message: message.into(), record_not_found: false }
    }

    pub fn not_found(what: &str) -> JobError {
        JobError { message: format!("{what} not found"), record_not_found: true }
    }
}

impl From<sqlx::Error> for JobError {
    fn from(e: sqlx::Error) -> JobError {
        JobError::new(format!("database: {e}"))
    }
}

impl From<canvas_flags::EvalError> for JobError {
    fn from(e: canvas_flags::EvalError) -> JobError {
        JobError::new(format!("feature flags: {e:?}"))
    }
}

/// How a claimed job ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    /// Back on the queue for a later attempt.
    Retrying,
    /// Copied to `failed_jobs`, with that row's id.
    Failed(i64),
    /// Deleted after a permanent failure (`on_max_failures`).
    Dropped,
}

/// `Delayed::Worker#perform(job)`: run it, then delete the row, or record
/// the failure as `handle_failed_job` and `reschedule` do.
pub async fn perform(env: &Env<'_>, mut row: JobRow) -> Result<Outcome, sqlx::Error> {
    let job = row.handler.as_deref().and_then(Job::parse);
    let expired = row.expires_at.is_some_and(|t| env.now() >= t);
    let result = match (&job, expired) {
        (_, true) => Err(JobError::new(format!("job expired at {:?}", row.expires_at))),
        (None, _) => Err(JobError::new("Job failed to load: not a Rust handler")),
        (Some(job), false) => job.perform(env).await,
    };
    let Err(error) = result else {
        queue::destroy(env.pool, row.id).await?;
        return Ok(Outcome::Completed);
    };
    tracing::error!(job = row.id, tag = row.tag.as_deref().unwrap_or(""), "job failed: {}", error.message);
    row.last_error = Some(error.message.clone());
    row.attempts += 1;
    let now = env.now();
    let expired = row.expires_at.is_some_and(|t| now >= t);
    if row.attempts < row.max_attempts.unwrap_or(1) && !expired {
        queue::retry_later(env.pool, &row, now).await?;
        return Ok(Outcome::Retrying);
    }
    if let Some(job) = &job {
        job.on_permanent_failure(env, &error).await?;
    }
    if error.record_not_found {
        queue::destroy(env.pool, row.id).await?;
        return Ok(Outcome::Dropped);
    }
    queue::fail(env.pool, &row, now).await.map(Outcome::Failed)
}

/// `Delayed::Testing.drain` for Rust's queue: claim and run one job at a
/// time until none is ready. Returns how many ran.
pub async fn drain(env: &Env<'_>, name: &str) -> Result<usize, sqlx::Error> {
    drain_queue(env, name, RUST_QUEUE).await
}

pub(crate) async fn drain_queue(env: &Env<'_>, name: &str, queue: &str) -> Result<usize, sqlx::Error> {
    let mut ran = 0;
    loop {
        let claimed = queue::claim(env.pool, &[name], queue, priority::MIN, priority::MAX, env.now()).await?;
        let Some((_, row)) = claimed.into_iter().next() else { return Ok(ran) };
        perform(env, row).await?;
        ran += 1;
    }
}

/// A worker process: drain, then sleep `Delayed::Settings.sleep_delay`
/// (2 s) when there was nothing to do. Runs until the future is dropped.
pub async fn run(env: &Env<'_>, name: &str) {
    loop {
        match drain(env, name).await {
            Ok(0) => tokio::time::sleep(Duration::from_secs(2)).await,
            Ok(_) => {}
            Err(e) => {
                tracing::error!("job worker {name}: {e}");
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }
}
