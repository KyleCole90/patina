//! Running jobs: `Delayed::Worker#perform` for one claimed row, the drain
//! `run_jobs` uses, and the polling loop a worker process runs.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use canvas_db::PgPool;
use chrono::NaiveDateTime;

use crate::job::Job;
use crate::queue::{self, JobRow, RUST_QUEUE, priority};

pub const SIGINT: i32 = 2;
pub const SIGQUIT: i32 = 3;
pub const SIGKILL: i32 = 9;
pub const SIGTERM: i32 = 15;
const ESRCH: i32 = 3;
const RLIMIT_DATA: i32 = 2;

#[repr(C)]
struct Rlimit {
    rlim_cur: u64,
    rlim_max: u64,
}

unsafe extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
    fn getpagesize() -> i32;
    fn setrlimit(resource: i32, rlim: *const Rlimit) -> i32;
}

/// `Delayed::Util.process_running?(pid)` (supports negative `-pid` for process
/// group checks used by `Delayed::Daemon#status` `:draining` detection).
pub fn process_running(pid: i32) -> bool {
    let rc = unsafe { kill(pid, 0) };
    if rc == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() != Some(ESRCH)
}

/// Send a POSIX signal to a PID (or negative process group).
pub fn send_signal(pid: i32, sig: i32) -> std::io::Result<()> {
    let rc = unsafe { kill(pid, sig) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// `Delayed::Worker#start`: apply `Process.setrlimit(:DATA, max, max * 2)`.
/// Ignores `EINVAL` / OS rejection just like inst-jobs.
pub fn apply_memory_rlimit(max_memory_usage: u64) {
    if max_memory_usage == 0 {
        return;
    }
    let lim = Rlimit {
        rlim_cur: max_memory_usage,
        rlim_max: max_memory_usage.saturating_mul(2),
    };
    let _ = unsafe { setrlimit(RLIMIT_DATA, &lim) };
}

/// `Delayed::Worker#sample_memory`: Linux `/proc/<pid>/statm` size in KiB
/// (`pages * page_size / 1024`), matching inst-jobs 3.3.2 verbatim.
pub fn sample_memory_kb() -> u64 {
    let Ok(raw) = std::fs::read_to_string("/proc/self/statm") else {
        return 0;
    };
    let pages: u64 = raw
        .split_whitespace()
        .next()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let page_size = unsafe { getpagesize() };
    let page_size = if page_size > 0 { page_size as u64 } else { 4096 };
    pages.saturating_mul(page_size) / 1024
}

/// System hostname matching Ruby `Socket.gethostname`.
pub fn hostname() -> String {
    if let Ok(h) = std::fs::read_to_string("/proc/sys/kernel/hostname") {
        let trimmed = h.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    std::env::var("HOSTNAME").unwrap_or_else(|_| "X".into())
}

/// Shutdown/interruption signal state passed to an active worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterruptMode {
    None,
    /// `SIGQUIT`: finish the current job, clean up, then exit.
    Graceful,
    /// `SIGTERM`/`SIGINT`: cancel the in-flight job, reschedule it, clean up, exit.
    Immediate,
}

/// Claim options for a configured worker pool.
#[derive(Debug, Clone, Copy)]
pub struct PoolClaimOptions {
    pub min_priority: i32,
    pub max_priority: i32,
    pub select_random_from_batch: bool,
    pub fetch_batch_size: usize,
}

impl Default for PoolClaimOptions {
    fn default() -> Self {
        Self {
            min_priority: priority::MIN,
            max_priority: priority::MAX,
            select_random_from_batch: false,
            fetch_batch_size: 20,
        }
    }
}

struct JobTmpDir {
    dir: PathBuf,
    prev: Option<std::ffi::OsString>,
}

impl JobTmpDir {
    fn enter(job_id: i64, worker_name: &str) -> Option<Self> {
        let sanitized: String = worker_name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '.' { c } else { '.' })
            .collect();
        let base = std::env::temp_dir();
        let dir = base.join(format!("job-{job_id}-{sanitized}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).ok()?;
        let prev = std::env::var_os("TMPDIR");
        // Safety: dedicated single-threaded worker child process.
        unsafe { std::env::set_var("TMPDIR", &dir) };
        Some(Self { dir, prev })
    }
}

impl Drop for JobTmpDir {
    fn drop(&mut self) {
        // Safety: dedicated single-threaded worker child process.
        unsafe {
            match &self.prev {
                Some(v) => std::env::set_var("TMPDIR", v),
                None => std::env::remove_var("TMPDIR"),
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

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
    /// `Delayed::Worker.current_job`, set by `configure_for_job` around
    /// `perform` and its failure handling.
    static CURRENT_JOB: JobRow;
    /// `Thread.current[:context]` (the job id), set only by Canvas'
    /// `lifecycle.around(:perform)`.
    static PERFORM_CONTEXT: i64;
}

pub fn current_job() -> Option<JobRow> {
    CURRENT_JOB.try_with(Clone::clone).ok()
}

/// `Thread.current[:context]` inside `around(:perform)`: the job id.
pub fn perform_context() -> Option<i64> {
    PERFORM_CONTEXT.try_with(|id| *id).ok()
}

/// `shard.activate { ... }` inside a job: `fut` (built on an `Env` whose
/// pool is that shard's) sees `shard_id` as the active shard.
pub async fn on_shard<F: Future>(login: PgPool, shard_id: i64, fut: F) -> F::Output {
    LOGIN_POOL.scope(login, ACTIVE_SHARD.scope(Some(shard_id), fut)).await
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

/// A job's default account is on the login shard. Return its ID relative
/// to the active shard, including for attachment writers with only a pool.
pub async fn job_root_account(pool: &PgPool) -> Result<Option<i64>, sqlx::Error> {
    let login = LOGIN_POOL.try_with(Clone::clone).unwrap_or_else(|_| pool.clone());
    let Some(account) = canvas_db::accounts::special(&login, "default").await? else {
        return Ok(None);
    };
    let Some(active) = ACTIVE_SHARD.try_with(|id| *id).ok().flatten() else {
        return Ok(Some(account.id));
    };
    let source = canvas_db::default_shard_id(&login).await?;
    canvas_db::shards::relative_to(account.id, source, active).map(Some)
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

/// Why a job raised: the Ruby exception a Rails worker would have rescued.
#[derive(Debug)]
pub struct JobError {
    pub message: String,
    /// The Ruby exception class: `ErrorReport#category` and inst-jobs' log line.
    pub class: std::borrow::Cow<'static, str>,
    /// Ruby-shaped backtrace lines (`file:line:in 'label'`) for `last_error`
    /// and `ErrorReport#backtrace`, captured where the error was raised.
    pub backtrace: String,
    /// `Delayed::Backend::RecordNotFound`: Canvas's `on_max_failures`
    /// deletes such a job instead of keeping it in `failed_jobs`.
    pub record_not_found: bool,
    /// `Delayed::RetriableError`: inst-jobs runs the `:retry` callback while
    /// attempts remain and `:error` after; Canvas captures both below
    /// `:error`, so the job itself writes no ErrorReport.
    pub retriable: bool,
    /// The message of the exception rescued when this one was raised
    /// (Ruby's `cause`); reports append it as ` caused by <message>`.
    pub cause: Option<String>,
}

impl JobError {
    /// A `RuntimeError`, as Ruby's `raise "message"`.
    pub fn new(message: impl Into<String>) -> JobError {
        JobError::raised("RuntimeError", message)
    }

    /// `raise CLASS, message`.
    pub fn raised(class: impl Into<std::borrow::Cow<'static, str>>, message: impl Into<String>) -> JobError {
        JobError {
            message: message.into(),
            class: class.into(),
            backtrace: ruby_backtrace(&std::backtrace::Backtrace::force_capture().to_string()),
            record_not_found: false,
            retriable: false,
            cause: None,
        }
    }

    /// `raise Delayed::RetriableError, message`.
    pub fn retriable(message: impl Into<String>) -> JobError {
        JobError {
            retriable: true,
            ..JobError::raised("Delayed::RetriableError", message)
        }
    }

    /// Raised while rescuing `cause` (Ruby sets `$!` as the new error's cause).
    pub fn caused_by(self, cause: &JobError) -> JobError {
        JobError {
            cause: Some(cause.message.clone()),
            ..self
        }
    }

    pub fn not_found(what: &str) -> JobError {
        JobError {
            record_not_found: true,
            ..JobError::raised("Delayed::Backend::RecordNotFound", format!("{what} not found"))
        }
    }

    /// `handle_failed_job`'s `last_error`: the message, then the backtrace.
    pub fn last_error(&self) -> String {
        format!("{}\n{}", self.message, self.backtrace)
    }
}

/// The caller's backtrace as Ruby backtrace lines, for reports written
/// outside a job failure (`Canvas::Errors.capture_exception`).
pub fn current_ruby_backtrace() -> String {
    ruby_backtrace(&std::backtrace::Backtrace::force_capture().to_string())
}

/// A Rust backtrace as Ruby backtrace lines. The Canvas frames are kept
/// (all frames when there are none), outermost last as in Ruby; a frame
/// without debug info names its crate as the file.
fn ruby_backtrace(rust: &str) -> String {
    let mut frames: Vec<(String, Option<String>)> = vec![];
    for line in rust.lines() {
        let t = line.trim_start();
        if let Some(at) = t.strip_prefix("at ") {
            if let Some(last) = frames.last_mut() {
                // `path:line:col` -> `path:line`
                let loc = at.rsplit_once(':').map_or(at, |(head, _)| head);
                last.1 = Some(loc.to_string());
            }
        } else if let Some((n, sym)) = t.split_once(": ")
            && n.bytes().all(|b| b.is_ascii_digit())
        {
            let sym = sym.trim();
            let sym = match sym.rsplit_once("::h") {
                Some((head, hash)) if hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()) => head,
                _ => sym,
            };
            // drop `{{closure}}` / `{closure#0}` segments: the enclosing fn names the frame
            let named: Vec<&str> = sym.split("::").filter(|seg| !seg.starts_with('{')).collect();
            frames.push((named.join("::"), None));
        }
    }
    let ours = |s: &str| s.starts_with("canvas_") && !s.starts_with("canvas_jobs::worker::JobError::") && !s.starts_with("canvas_jobs::worker::ruby_backtrace");
    let keep: Vec<_> = if frames.iter().any(|(s, _)| ours(s)) {
        frames.iter().filter(|(s, _)| ours(s)).collect()
    } else {
        frames.iter().collect()
    };
    let mut out: Vec<String> = vec![];
    for (sym, loc) in keep {
        let line = match loc {
            Some(loc) => format!("{loc}:in '{sym}'"),
            None => format!("{}:0:in '{sym}'", sym.split("::").next().unwrap_or("rust")),
        };
        // async state machines repeat a frame per poll
        if out.last() != Some(&line) {
            out.push(line);
        }
    }
    out.join("\n")
}

impl From<sqlx::Error> for JobError {
    fn from(e: sqlx::Error) -> JobError {
        if let Some(message) = canvas_db::retriable::message(&e) {
            return JobError::retriable(message);
        }
        JobError::raised("ActiveRecord::StatementInvalid", format!("database: {e}"))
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
    perform_on_counted(env, row, registered).await.map(|(o, _)| o)
}

async fn perform_on_counted(
    env: &Env<'_>,
    row: JobRow,
    registered: bool,
) -> Result<(Outcome, usize), sqlx::Error> {
    CURRENT_JOB
        .scope(row.clone(), perform_current_job(env, row, registered))
        .await
}

async fn perform_current_job(
    env: &Env<'_>,
    mut row: JobRow,
    registered: bool,
) -> Result<(Outcome, usize), sqlx::Error> {
    let handler = row.handler.as_deref().unwrap_or_default();
    let job = Job::parse(handler);
    let tag = row.tag.as_deref().unwrap_or_default();
    let periodic = registered && tag.starts_with("periodic: ");
    let batch = registered && tag == crate::registry::batch::TAG;
    let mut call = if registered && !periodic && !batch {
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
    let job_shard_pool = match row.shard_id {
        Some(sid) if !expired => canvas_db::shards::shard_pool(env.pool, sid).await?,
        _ => None,
    };
    // The shard the body runs on: the job's, or its record's.
    let mut run_shard = row.shard_id;
    let mut shard_override = job_shard_pool.clone();
    if let Some(Ok(c)) = call.as_mut()
        && !expired
        && let Some(sid) = c.retarget_to_record_shard()
    {
        run_shard = Some(sid);
        shard_override = Some(match canvas_db::shards::shard_pool(env.pool, sid).await? {
            Some(p) => p,
            None => env.pool.clone(),
        });
    }
    let result: Result<usize, JobError> = PERFORM_CONTEXT.scope(effective_job_id(row.id), async {
    if let Some(ref spool) = shard_override {
        let shard_env = Env {
            pool: spool,
            flags: env.flags,
            local: env.local,
            now: env.now,
        };
        LOGIN_POOL
            .scope(env.pool.clone(), ACTIVE_SHARD.scope(run_shard, async {
                match (&job, &call) {
                    (_, Some(Ok(call))) => call.perform_with_progress(&shard_env).await.map(|()| 1),
                    (_, Some(Err(e))) => Err(JobError::new(e.message.clone())),
                    (_, None) if batch => crate::registry::batch::perform(&shard_env, &row).await,
                    (_, None) if periodic => {
                        crate::periodic::perform(&shard_env, row.id, tag, handler, row.shard_id)
                            .await
                            .map(|()| 1)
                    }
                    (None, None) => Err(JobError::new("Job failed to load: not a Rust handler")),
                    (Some(job), None) => job.perform(&shard_env).await.map(|()| 1),
                }
            }))
            .await
    } else {
        match (&job, &call, expired) {
            (_, _, true) => Err(JobError::raised(
                "Delayed::Backend::JobExpired",
                format!(
                    "job expired at {}",
                    row.expires_at.map(|t| t.format("%Y-%m-%d %H:%M:%S UTC").to_string()).unwrap_or_default()
                ),
            )),
            (_, Some(Ok(call)), false) => call.perform_with_progress(env).await.map(|()| 1),
            (_, Some(Err(e)), false) => Err(JobError::new(e.message.clone())),
            (_, None, false) if batch => crate::registry::batch::perform(env, &row).await,
            (_, None, false) if periodic => {
                crate::periodic::perform(env, row.id, tag, handler, row.shard_id)
                    .await
                    .map(|()| 1)
            }
            (None, None, false) => Err(JobError::new("Job failed to load: not a Rust handler")),
            (Some(job), None, false) => job.perform(env).await.map(|()| 1),
        }
    }
    }).await;
    let count = match result {
        Ok(c) => {
            queue::destroy(env.pool, row.id).await?;
            return Ok((Outcome::Completed, c));
        }
        Err(error) => {
            tracing::error!(
                job = row.id,
                tag = row.tag.as_deref().unwrap_or(""),
                "Failed with {} [{}] ({} attempts)",
                error.class,
                error.message,
                row.attempts
            );
            {
                // `before(:error)`: `(job.current_shard || Shard.default).activate { Canvas::Errors.capture }`
                let report_pool = job_shard_pool.as_ref().unwrap_or(env.pool);
                crate::error_report::job_failed(report_pool, &row, &error, env.now()).await;
            }
            row.last_error = Some(error.last_error());
            row.attempts += 1;
            let now = env.now();
            let expired = row.expires_at.is_some_and(|t| now >= t);
            if row.attempts < row.max_attempts.unwrap_or(1) && !expired {
                queue::retry_later(env.pool, &row, now).await?;
                return Ok((Outcome::Retrying, 1));
            }
            // `reschedule` counted the attempt before `permanent_failure` runs.
            CURRENT_JOB.scope(row.clone(), async {
                if let Some(ref spool) = shard_override {
                    let shard_env = Env {
                        pool: spool,
                        flags: env.flags,
                        local: env.local,
                        now: env.now,
                    };
                    LOGIN_POOL
                        .scope(env.pool.clone(), ACTIVE_SHARD.scope(run_shard, async {
                            if let Some(job) = &job {
                                job.on_permanent_failure(&shard_env, &error).await?;
                            } else if let Some(Ok(call)) = &call {
                                if let Some(id) = call.progress_id() {
                                    let pid_shard = canvas_core::id::GlobalId(id).shard();
                                    let local_pid = if pid_shard == 0 { id } else { canvas_core::id::GlobalId(id).local() };
                                    let message = progress_failure_message(&shard_env, &row, &error).await;
                                    if pid_shard > 0 {
                                        let mut scope = canvas_db::shards::WriteScope::for_shard(&shard_env.login_pool(), pid_shard).await?;
                                        crate::progress::set_message(&mut scope.tx, local_pid, &message, shard_env.now()).await?;
                                        crate::progress::fire(&mut scope.tx, local_pid, crate::progress::Event::Fail, shard_env.now()).await?;
                                        scope.tx.commit().await?;
                                    } else {
                                        let mut conn = shard_env.pool.acquire().await?;
                                        crate::progress::set_message(&mut conn, local_pid, &message, shard_env.now()).await?;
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
                        let message = progress_failure_message(env, &row, &error).await;
                        let mut conn = env.pool.acquire().await?;
                        crate::progress::set_message(&mut conn, id, &message, env.now()).await?;
                        crate::progress::fire(&mut conn, id, crate::progress::Event::Fail, env.now()).await?;
                    }
                    call.on_permanent_failure(env, &error).await?;
                }
                Ok::<_, sqlx::Error>(())
            }).await?;
            if error.record_not_found {
                queue::destroy(env.pool, row.id).await?;
                return Ok((Outcome::Dropped, 1));
            }
            return queue::fail(env.pool, &row, now).await.map(|id| (Outcome::Failed(id), 1));
        }
    };
    #[allow(unreachable_code)]
    Ok((Outcome::Completed, count))
}

/// `Progress::Work#on_permanent_failure`: `Canvas::Errors.capture_exception(
/// "Progress::Work", error)` with the running job's context, then the
/// progress message names the report's global id.
async fn progress_failure_message(env: &Env<'_>, row: &JobRow, error: &JobError) -> String {
    let fields = crate::error_report::job_fields(row, Some("Progress::Work"), false);
    let id = match crate::error_report::log_exception(env.pool, "Progress::Work", error, fields, env.now()).await {
        Ok(Some(id)) => match env.current_shard_id().await {
            Ok(shard) => Some(canvas_db::shards::global_id(shard, id)),
            Err(_) => None,
        },
        Ok(None) => None,
        Err(e) => {
            tracing::error!(job = row.id, "Failed creating ErrorReport: {e}");
            None
        }
    };
    format!("Unexpected error, ID: {}", id.map_or_else(|| "unknown".to_string(), |id| id.to_string()))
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
    let work = perform_on_counted(env, row, !matches!(mode, ClaimMode::RustNative));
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

/// Claim and execute at most one job in a configured pool with per-job TMPDIR
/// isolation, heartbeat renewal, and `SIGTERM`/`SIGINT` immediate interruption
/// (`reschedule("SystemExit")`). Returns `Ok(Some(count))` when a job ran
/// (`count` = 1 or serial batch size) or `Ok(None)` when the queue was idle.
pub async fn run_in_pool_interruptible(
    env: &Env<'_>,
    name: &str,
    queue: &str,
    opts: PoolClaimOptions,
    interrupt: &mut tokio::sync::watch::Receiver<InterruptMode>,
) -> Result<Option<usize>, sqlx::Error> {
    let registered = queue != RUST_QUEUE;
    let claimed = queue::claim_batch(
        env.pool,
        &[name],
        queue,
        opts.min_priority,
        opts.max_priority,
        env.now(),
        registered,
        0,
        None,
        None,
        opts.select_random_from_batch,
        opts.fetch_batch_size,
    )
    .await?;
    let Some((_, row)) = claimed.into_iter().next() else {
        return Ok(None);
    };
    let count = perform_claimed_interruptible(env, name, row, registered, interrupt).await?;
    Ok(Some(count))
}

/// Execute an already-claimed row (used by both `in_process` and `parent_process`
/// work queues) with TMPDIR isolation, heartbeat renewal, and immediate
/// interruption rescheduling.
pub async fn perform_claimed_interruptible(
    env: &Env<'_>,
    name: &str,
    row: JobRow,
    registered: bool,
    interrupt: &mut tokio::sync::watch::Receiver<InterruptMode>,
) -> Result<usize, sqlx::Error> {
    let _tmpdir = JobTmpDir::enter(row.id, name);
    let id = row.id;
    let row_backup = row.clone();
    let mut heartbeat = tokio::time::interval(Duration::from_secs(30));
    heartbeat.tick().await;
    let work = perform_on_counted(env, row, registered);
    tokio::pin!(work);
    loop {
        if *interrupt.borrow() == InterruptMode::Immediate {
            drop(work);
            let _ = queue::reschedule_row(env, &row_backup, Some("SystemExit")).await;
            return Ok(1);
        }
        tokio::select! {
            result = &mut work => return result.map(|(_, count)| count),
            _ = heartbeat.tick() => {
                if let Err(e) = sqlx::query("UPDATE delayed_jobs SET locked_at=$1 WHERE id=$2 AND locked_by=$3")
                    .bind(env.now()).bind(id).bind(name).execute(env.pool).await {
                    tracing::warn!(job = id, "job heartbeat: {e}");
                }
            }
            changed = interrupt.changed() => {
                if changed.is_ok() && *interrupt.borrow() == InterruptMode::Immediate {
                    drop(work);
                    let _ = queue::reschedule_row(env, &row_backup, Some("SystemExit")).await;
                    return Ok(1);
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

#[cfg(test)]
mod backtrace_tests {
    use super::*;

    #[test]
    fn rust_frames_become_ruby_backtrace_lines() {
        let rust = "   0: std::backtrace::Backtrace::force_capture
   1: canvas_jobs::worker::JobError::raised::h0123456789abcdef
   2: canvas_web::job_handlers::live::Kinesis::send::{{closure}}::{{closure}}
             at ./crates/web/src/job_handlers/live.rs:216:14
   3: canvas_web::job_handlers::live::Kinesis::send::{{closure}}
             at ./crates/web/src/job_handlers/live.rs:216:14
   4: canvas_jobs::worker::perform_on_counted::{{closure}}::h00112233aabbccdd
   5: tokio::runtime::task::raw::poll";
        assert_eq!(
            ruby_backtrace(rust),
            "./crates/web/src/job_handlers/live.rs:216:in 'canvas_web::job_handlers::live::Kinesis::send'\n\
             canvas_jobs:0:in 'canvas_jobs::worker::perform_on_counted'"
        );
    }

    #[test]
    fn last_error_is_the_message_then_the_backtrace() {
        let e = JobError::raised("ArgumentError", "bad arg");
        assert_eq!(e.class, "ArgumentError");
        let last = e.last_error();
        assert_eq!(last.lines().next(), Some("bad arg"));
        assert!(last.lines().skip(1).all(|l| l.contains(":in '")), "{last}");
        assert_eq!(JobError::not_found("x").class, "Delayed::Backend::RecordNotFound");
    }
}
