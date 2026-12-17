//! Running jobs: `Delayed::Worker#perform` for one claimed row, the drain
//! `run_jobs` uses, and the polling loop a worker process runs.

use std::sync::{Arc, Mutex};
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

/// Test-mode hooks scoped only to `POST /rust_test/run_jobs`.
#[derive(Debug, Default)]
pub struct TestHooks {
    pub job_id_override: Option<i64>,
    pub fail_progress_complete: Option<String>,
    pub fail_job_tag: Option<(String, String)>,
    pub statsd: Mutex<Vec<(&'static str, String)>>,
}

tokio::task_local! {
    static LOGIN_POOL: PgPool;
    static ACTIVE_SHARD: Option<i64>;
    static TEST_HOOKS: Arc<TestHooks>;
}

pub async fn with_test_hooks<F: Future>(hooks: Arc<TestHooks>, fut: F) -> F::Output {
    TEST_HOOKS.scope(hooks, fut).await
}

pub fn record_statsd(op: &'static str, metric: impl Into<String>) {
    let _ = TEST_HOOKS.try_with(|h| {
        if let Ok(mut list) = h.statsd.lock() {
            list.push((op, metric.into()));
        }
    });
}

pub fn test_fail_progress_complete() -> Option<String> {
    TEST_HOOKS
        .try_with(|h| h.fail_progress_complete.clone())
        .ok()
        .flatten()
}

pub(crate) fn test_fail_job_tag(tag: &str) -> Option<String> {
    TEST_HOOKS
        .try_with(|h| {
            h.fail_job_tag
                .as_ref()
                .filter(|(t, _)| t == tag)
                .map(|(_, msg)| msg.clone())
        })
        .ok()
        .flatten()
}

fn effective_job_id(real_id: i64) -> i64 {
    TEST_HOOKS
        .try_with(|h| h.job_id_override.unwrap_or(real_id))
        .unwrap_or(real_id)
}

impl Env<'_> {
    pub fn now(&self) -> NaiveDateTime {
        (self.now)()
    }

    /// The login/default/jobs database pool (`switchman_shards`, `notifications`,
    /// `delayed_jobs`). During a non-default shard job `self.pool` is switched to
    /// the target shard while `login_pool()` still points at the login server.
    pub fn login_pool(&self) -> PgPool {
        LOGIN_POOL
            .try_with(Clone::clone)
            .unwrap_or_else(|_| self.pool.clone())
    }

    /// Active Switchman shard ID when running a non-default shard job.
    pub fn shard_id(&self) -> Option<i64> {
        ACTIVE_SHARD.try_with(|s| *s).ok().flatten()
    }

    /// Current Switchman shard ID: active job shard if set, else default shard on login server.
    pub async fn current_shard_id(&self) -> Result<i64, sqlx::Error> {
        match self.shard_id() {
            Some(id) => Ok(id),
            None => canvas_db::default_shard_id(&self.login_pool()).await,
        }
    }

    /// Open a write transaction on the Switchman delayed_jobs shard (via login server).
    pub async fn job_tx(&self) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, sqlx::Error> {
        canvas_db::shards::job_transaction(&self.login_pool()).await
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

impl crate::registry::Call {
    fn progress_id(&self) -> Option<i64> {
        use crate::ruby::RubyValue as R;
        match &self.payload {
            R::Struct { class, .. } if class == "Progress::Work" => match self.field("progress") {
                Some(R::ActiveRecord { class, id }) if class == "Progress" => Some(*id),
                _ => None,
            },
            _ => None,
        }
    }

    async fn perform_with_progress(&self, env: &Env<'_>) -> Result<(), JobError> {
        use crate::progress::{self, Event};
        let Some(id) = self.progress_id() else { return self.perform(env).await };
        let pid_shard = canvas_core::id::GlobalId(id).shard();
        let local_pid = if pid_shard == 0 { id } else { canvas_core::id::GlobalId(id).local() };
        {
            if pid_shard > 0 {
                let mut scope = canvas_db::shards::WriteScope::for_shard(&env.login_pool(), pid_shard).await?;
                if progress::find(&mut scope.tx, local_pid).await?.is_none() {
                    return Err(JobError::not_found("progress"));
                }
                progress::fire(&mut scope.tx, local_pid, Event::Start, env.now()).await?;
                scope.tx.commit().await?;
            } else {
                let mut conn = env.pool.acquire().await?;
                if progress::find(&mut conn, local_pid).await?.is_none() {
                    return Err(JobError::not_found("progress"));
                }
                progress::fire(&mut conn, local_pid, Event::Start, env.now()).await?;
            }
        }
        self.perform(env).await?;
        if pid_shard > 0 {
            let mut scope = canvas_db::shards::WriteScope::for_shard(&env.login_pool(), pid_shard).await?;
            if progress::find(&mut scope.tx, local_pid).await?.is_some_and(|p| p.workflow_state == "running") {
                progress::fire(&mut scope.tx, local_pid, Event::Complete, env.now()).await?;
            }
            scope.tx.commit().await?;
        } else {
            let mut conn = env.pool.acquire().await?;
            if progress::find(&mut conn, local_pid).await?.is_some_and(|p| p.workflow_state == "running") {
                progress::fire(&mut conn, local_pid, Event::Complete, env.now()).await?;
            }
        }
        Ok(())
    }
}

/// `Delayed::Worker#perform(job)`: run it, then delete the row, or record
/// the failure as `handle_failed_job` and `reschedule` do.
pub async fn perform(env: &Env<'_>, row: JobRow) -> Result<Outcome, sqlx::Error> {
    let registered = row.queue == crate::ruby::CANVAS_QUEUE;
    perform_on(env, row, registered).await
}

async fn perform_on(env: &Env<'_>, mut row: JobRow, registered: bool) -> Result<Outcome, sqlx::Error> {
    let handler = row.handler.as_deref().unwrap_or_default();
    let job = Job::parse(handler);
    let tag = row.tag.as_deref().unwrap_or_default();
    let periodic = registered && tag.starts_with("periodic: ");
    let batch = registered && tag == crate::registry::batch::TAG;
    let call = if registered && !periodic && !batch {
        Some(crate::registry::Call::parse(
            effective_job_id(row.id),
            row.shard_id,
            tag,
            handler,
        ))
    } else {
        None
    };
    let expired = row.expires_at.is_some_and(|t| env.now() >= t);
    let shard_override = match row.shard_id {
        Some(sid) if !expired => canvas_db::shards::shard_pool(env.pool, sid).await?,
        _ => None,
    };
    let result = if let Some(ref spool) = shard_override {
        let shard_env = Env {
            pool: spool,
            flags: env.flags,
            local: env.local,
            now: env.now,
        };
        LOGIN_POOL
            .scope(env.pool.clone(), ACTIVE_SHARD.scope(row.shard_id, async {
                match (&job, &call) {
                    (_, Some(Ok(call))) => call.perform_with_progress(&shard_env).await,
                    (_, Some(Err(e))) => Err(JobError::new(e.message.clone())),
                    (_, None) if batch => crate::registry::batch::perform(&shard_env, &row).await,
                    (_, None) if periodic => {
                        crate::periodic::perform(&shard_env, row.id, tag, handler, row.shard_id)
                            .await
                    }
                    (None, None) => Err(JobError::new("Job failed to load: not a Rust handler")),
                    (Some(job), None) => job.perform(&shard_env).await,
                }
            }))
            .await
    } else {
        match (&job, &call, expired) {
            (_, _, true) => Err(JobError::new(format!("job expired at {:?}", row.expires_at))),
            (_, Some(Ok(call)), false) => call.perform_with_progress(env).await,
            (_, Some(Err(e)), false) => Err(JobError::new(e.message.clone())),
            (_, None, false) if batch => crate::registry::batch::perform(env, &row).await,
            (_, None, false) if periodic => {
                crate::periodic::perform(env, row.id, tag, handler, row.shard_id).await
            }
            (None, None, false) => Err(JobError::new("Job failed to load: not a Rust handler")),
            (Some(job), None, false) => job.perform(env).await,
        }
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
    if let Some(ref spool) = shard_override {
        let shard_env = Env {
            pool: spool,
            flags: env.flags,
            local: env.local,
            now: env.now,
        };
        LOGIN_POOL
            .scope(env.pool.clone(), ACTIVE_SHARD.scope(row.shard_id, async {
                if let Some(job) = &job {
                    job.on_permanent_failure(&shard_env, &error).await?;
                } else if let Some(Ok(call)) = &call {
                    if let Some(id) = call.progress_id() {
                        let pid_shard = canvas_core::id::GlobalId(id).shard();
                        let local_pid = if pid_shard == 0 { id } else { canvas_core::id::GlobalId(id).local() };
                        if pid_shard > 0 {
                            let mut scope = canvas_db::shards::WriteScope::for_shard(&shard_env.login_pool(), pid_shard).await?;
                            crate::progress::set_message(&mut scope.tx, local_pid, "Unexpected error, ID: unknown", shard_env.now()).await?;
                            crate::progress::fire(&mut scope.tx, local_pid, crate::progress::Event::Fail, shard_env.now()).await?;
                            scope.tx.commit().await?;
                        } else {
                            let mut conn = shard_env.pool.acquire().await?;
                            crate::progress::set_message(&mut conn, local_pid, "Unexpected error, ID: unknown", shard_env.now()).await?;
                            crate::progress::fire(&mut conn, local_pid, crate::progress::Event::Fail, shard_env.now()).await?;
                        }
                    }
                    call.on_permanent_failure(&shard_env, &error).await?;
                }
                Ok::<_, sqlx::Error>(())
            }))
            .await?;
    } else if let Some(job) = &job {
        job.on_permanent_failure(env, &error).await?;
    } else if let Some(Ok(call)) = &call {
        if let Some(id) = call.progress_id() {
            let mut conn = env.pool.acquire().await?;
            crate::progress::set_message(&mut conn, id, "Unexpected error, ID: unknown", env.now()).await?;
            crate::progress::fire(&mut conn, id, crate::progress::Event::Fail, env.now()).await?;
        }
        call.on_permanent_failure(env, &error).await?;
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
    let rust = drain_queue(env, name, RUST_QUEUE).await?;
    Ok(rust + drain_queue(env, name, crate::ruby::CANVAS_QUEUE).await?)
}

/// Drain both `rust_queue` and every ready local-shard job on `canvas_queue`,
/// including unregistered/test handlers (which fail with inst-jobs semantics).
pub async fn drain_all(env: &Env<'_>, name: &str) -> Result<usize, sqlx::Error> {
    let rust = drain_queue(env, name, RUST_QUEUE).await?;
    let mut canvas = 0;
    while run_in_range_mode(
        env,
        name,
        crate::ruby::CANVAS_QUEUE,
        ClaimMode::AllCanvas,
        priority::MIN,
        priority::MAX,
    )
    .await?
    {
        canvas += 1;
    }
    Ok(rust + canvas)
}

/// Drain only recognized handlers on an operator-selected queue. Custom
/// Rails queues can also contain jobs the Rust registry cannot handle.
pub async fn drain_registered_queue(env: &Env<'_>, name: &str, queue: &str) -> Result<usize, sqlx::Error> {
    if queue == RUST_QUEUE {
        return drain_queue(env, name, queue).await;
    }
    let mut ran = 0;
    while run_one_on(env, name, queue, true).await? {
        ran += 1;
    }
    Ok(ran)
}

pub(crate) async fn drain_queue(env: &Env<'_>, name: &str, queue: &str) -> Result<usize, sqlx::Error> {
    let mut ran = 0;
    while run_one(env, name, queue).await? {
        ran += 1;
    }
    Ok(ran)
}

/// Finish the current job before checking for daemon shutdown.
pub async fn run_one(env: &Env<'_>, name: &str, queue: &str) -> Result<bool, sqlx::Error> {
    run_one_on(env, name, queue, queue == crate::ruby::CANVAS_QUEUE).await
}

async fn run_one_on(env: &Env<'_>, name: &str, queue: &str, registered: bool) -> Result<bool, sqlx::Error> {
    run_in_range(env, name, queue, registered, priority::MIN, priority::MAX).await
}

/// Process at most one eligible row in a configured pool. Only the native
/// Rust queue can claim jobs without a registry match.
pub async fn run_in_pool(env: &Env<'_>, name: &str, queue: &str, min: i32, max: i32) -> Result<bool, sqlx::Error> {
    run_in_range(env, name, queue, queue != RUST_QUEUE, min, max).await
}

#[derive(Clone, Copy)]
enum ClaimMode {
    RustNative,
    RegisteredCanvas,
    AllCanvas,
}

async fn run_in_range(
    env: &Env<'_>,
    name: &str,
    queue: &str,
    registered: bool,
    min: i32,
    max: i32,
) -> Result<bool, sqlx::Error> {
    let mode = if registered {
        ClaimMode::RegisteredCanvas
    } else {
        ClaimMode::RustNative
    };
    run_in_range_mode(env, name, queue, mode, min, max).await
}

async fn run_in_range_mode(
    env: &Env<'_>,
    name: &str,
    queue: &str,
    mode: ClaimMode,
    min: i32,
    max: i32,
) -> Result<bool, sqlx::Error> {
    let claimed = match mode {
        ClaimMode::RegisteredCanvas => {
            queue::claim_registered_on(env.pool, &[name], queue, min, max, env.now()).await?
        }
        ClaimMode::AllCanvas => {
            queue::claim_all_on(env.pool, &[name], queue, min, max, env.now()).await?
        }
        ClaimMode::RustNative => queue::claim(env.pool, &[name], queue, min, max, env.now()).await?,
    };
    let Some((_, row)) = claimed.into_iter().next() else {
        return Ok(false);
    };
    let id = row.id;
    let mut heartbeat = tokio::time::interval(Duration::from_secs(30));
    heartbeat.tick().await;
    let work = perform_on(env, row, !matches!(mode, ClaimMode::RustNative));
    tokio::pin!(work);
    loop {
        tokio::select! {
            result = &mut work => return result.map(|_| true),
            _ = heartbeat.tick() => {
                // A transient heartbeat failure must not cancel work in progress.
                if let Err(e) = sqlx::query("UPDATE delayed_jobs SET locked_at=$1 WHERE id=$2 AND locked_by=$3")
                    .bind(env.now()).bind(id).bind(name).execute(env.pool).await {
                    tracing::warn!(job = id, "job heartbeat: {e}");
                }
            }
        }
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
