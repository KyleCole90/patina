//! Queue semantics against a real `delayed_jobs` table, with its triggers:
//! `canvas_rust_test` (rust/scripts/rust-test-db.sh). Each test uses its own
//! queue and strand names, so tests (and other crates' tests) don't meet.

use chrono::{NaiveDateTime, TimeDelta, Utc};
use sqlx::PgPool;

use crate::job::Job;
use crate::progress;
use crate::queue::{self, Enqueued, OnConflict, Options, Strand, priority};
use crate::worker::{self, Env, Outcome};

async fn pool() -> PgPool {
    let url = std::env::var("CANVAS_RUST_TEST_DATABASE_URL")
        .expect("CANVAS_RUST_TEST_DATABASE_URL; run rust/scripts/rust-test-db.sh");
    PgPool::connect(&url).await.unwrap()
}

fn now() -> NaiveDateTime {
    // whole microseconds, as Postgres stores them
    let t = Utc::now().naive_utc();
    t - TimeDelta::nanoseconds(i64::from(t.and_utc().timestamp_subsec_nanos() % 1000))
}

/// A unique name for this test's queue, strands and singletons.
fn unique(label: &str) -> String {
    format!("rust_jobs_test_{label}_{}", Utc::now().timestamp_nanos_opt().unwrap())
}

fn test_job(label: &str) -> Job {
    Job::Test { label: label.into(), fail: None }
}

struct T {
    pool: PgPool,
    queue: &'static str,
    name: String,
}

impl T {
    async fn new(label: &str) -> T {
        let name = unique(label);
        T { pool: pool().await, queue: Box::leak(name.clone().into_boxed_str()), name }
    }

    fn opts(&self) -> Options {
        Options { queue: self.queue, ..Options::default() }
    }

    async fn put(&self, job: &Job, opts: Options) -> Enqueued {
        let mut conn = self.pool.acquire().await.unwrap();
        queue::enqueue(&mut conn, job, &opts, now(), 7).await.unwrap()
    }

    async fn claim(&self, names: &[&str]) -> Vec<(String, queue::JobRow)> {
        queue::claim(&self.pool, names, self.queue, priority::MIN, priority::MAX, now()).await.unwrap()
    }

    async fn claim_ids(&self) -> Vec<i64> {
        self.claim(&["w1", "w2", "w3", "w4"]).await.into_iter().map(|(_, r)| r.id).collect()
    }

    async fn row(&self, id: i64) -> Option<queue::JobRow> {
        sqlx::query_as("SELECT * FROM delayed_jobs WHERE id = $1").bind(id).fetch_optional(&self.pool).await.unwrap()
    }

    async fn unlock_all(&self) {
        sqlx::query("UPDATE delayed_jobs SET locked_by = NULL, locked_at = NULL WHERE queue = $1")
            .bind(self.queue)
            .execute(&self.pool)
            .await
            .unwrap();
    }
}

fn id(e: Enqueued) -> i64 {
    e.id().expect("a row")
}

#[tokio::test]
async fn enqueue_writes_the_columns_inst_jobs_does() {
    let t = T::new("columns").await;
    let job = test_job("a");
    let id = id(t.put(&job, Options { priority: priority::LOW, ..t.opts() }).await);
    let row = t.row(id).await.unwrap();
    assert_eq!(row.handler.as_deref(), Some(job.handler().as_str()));
    assert_eq!(row.tag.as_deref(), Some("Test#perform"));
    assert_eq!((row.priority, row.attempts, row.max_attempts), (20, 0, Some(1)));
    assert_eq!((row.shard_id, row.max_concurrent, row.next_in_strand), (Some(7), 1, true));
    assert_eq!(row.queue, t.queue);
    assert!(row.strand.is_none() && row.singleton.is_none() && row.locked_by.is_none());
}

#[tokio::test]
async fn claim_orders_by_priority_run_at_id_and_skips_future_jobs() {
    let t = T::new("order").await;
    let late = id(t.put(&test_job("late"), Options { priority: 10, ..t.opts() }).await);
    let early = id(t.put(&test_job("early"), Options { priority: 10, run_at: Some(now() - TimeDelta::minutes(5)), ..t.opts() }).await);
    let urgent = id(t.put(&test_job("urgent"), Options { priority: 0, ..t.opts() }).await);
    let _future = t.put(&test_job("future"), Options { run_at: Some(now() + TimeDelta::hours(1)), ..t.opts() }).await;
    let _low = t.put(&test_job("low"), Options { priority: 50, ..t.opts() }).await;

    // the priority range filters
    let none = queue::claim(&t.pool, &["w"], t.queue, 1, 9, now()).await.unwrap();
    assert!(none.is_empty());

    let got = t.claim(&["w1", "w2", "w3"]).await;
    let pairs: Vec<(String, i64)> = got.iter().map(|(w, r)| (w.clone(), r.id)).collect();
    assert_eq!(pairs, vec![("w1".into(), urgent), ("w2".into(), early), ("w3".into(), late)]);
    let locked = t.row(urgent).await.unwrap();
    assert_eq!(locked.locked_by.as_deref(), Some("w1"));
    assert!(locked.locked_at.is_some());
    // locked jobs are not claimed again; the future one waits
    let next: Vec<i64> = t.claim_ids().await;
    assert_eq!(next.len(), 1, "only the priority-50 job is left ready");
}

#[tokio::test]
async fn a_strand_runs_one_job_at_a_time_in_order() {
    let t = T::new("strand").await;
    let strand = Strand::One(t.name.clone());
    let a = id(t.put(&test_job("a"), Options { strand: strand.clone(), ..t.opts() }).await);
    let b = id(t.put(&test_job("b"), Options { strand: strand.clone(), ..t.opts() }).await);
    let c = id(t.put(&test_job("c"), Options { strand, ..t.opts() }).await);
    assert!(t.row(a).await.unwrap().next_in_strand);
    assert!(!t.row(b).await.unwrap().next_in_strand);
    assert_eq!(t.claim_ids().await, vec![a]);
    queue::destroy(&t.pool, a).await.unwrap();
    assert_eq!(t.claim_ids().await, vec![b]);
    queue::destroy(&t.pool, b).await.unwrap();
    assert_eq!(t.claim_ids().await, vec![c]);
}

#[tokio::test]
async fn an_n_strand_runs_num_strands_at_once() {
    let t = T::new("nstrand").await;
    sqlx::query("INSERT INTO settings (name, value, created_at, updated_at) VALUES ($1, '2', now(), now())")
        .bind(format!("{}_num_strands", t.name))
        .execute(&t.pool)
        .await
        .unwrap();
    let strand = Strand::N(t.name.clone(), Some("42".into()));
    let ids: Vec<i64> =
        futures_seq(&t, 3, |i| (test_job(&i.to_string()), Options { strand: strand.clone(), ..t.opts() })).await;
    let row = t.row(ids[0]).await.unwrap();
    assert_eq!(row.strand.as_deref(), Some(format!("{}/42", t.name).as_str()));
    assert_eq!(row.max_concurrent, 2);
    assert_eq!(t.claim_ids().await, vec![ids[0], ids[1]]);
    queue::destroy(&t.pool, ids[0]).await.unwrap();
    assert_eq!(t.claim_ids().await, vec![ids[2]]);
    sqlx::query("DELETE FROM settings WHERE name = $1")
        .bind(format!("{}_num_strands", t.name))
        .execute(&t.pool)
        .await
        .unwrap();
}

/// An n_strand with no setting runs one at a time.
#[tokio::test]
async fn an_n_strand_without_a_setting_is_a_strand() {
    let t = T::new("nstrand1").await;
    let strand = Strand::N(t.name.clone(), None);
    let ids = futures_seq(&t, 2, |i| (test_job(&i.to_string()), Options { strand: strand.clone(), ..t.opts() })).await;
    assert_eq!(t.row(ids[0]).await.unwrap().strand.as_deref(), Some(t.name.as_str()));
    assert_eq!(t.claim_ids().await, vec![ids[0]]);
}

async fn futures_seq(t: &T, n: usize, f: impl Fn(usize) -> (Job, Options)) -> Vec<i64> {
    let mut out = Vec::new();
    for i in 0..n {
        let (job, opts) = f(i);
        out.push(id(t.put(&job, opts).await));
    }
    out
}

#[tokio::test]
async fn a_queued_singleton_absorbs_new_copies() {
    let t = T::new("singleton").await;
    let single = |c| Options { singleton: Some(t.name.clone()), on_conflict: c, ..t.opts() };
    let later = Options { run_at: Some(now() + TimeDelta::minutes(1)), ..single(OnConflict::UseEarliest) };
    let first = id(t.put(&test_job("first"), later).await);
    // use_earliest: an earlier run_at wins and keeps the row
    let earlier = Options { run_at: Some(now() - TimeDelta::minutes(1)), ..single(OnConflict::UseEarliest) };
    assert_eq!(t.put(&test_job("second"), earlier.clone()).await, Enqueued::Updated(first));
    let row = t.row(first).await.unwrap();
    assert_eq!(row.run_at, earlier.run_at);
    assert_eq!(Job::parse(row.handler.as_deref().unwrap()), Some(test_job("first")));
    // a later run_at changes nothing
    assert_eq!(t.put(&test_job("third"), single(OnConflict::UseEarliest)).await, Enqueued::Dropped);
    assert_eq!(t.put(&test_job("fourth"), single(OnConflict::Patient)).await, Enqueued::Dropped);
    assert_eq!(t.put(&test_job("fifth"), single(OnConflict::Overwrite)).await, Enqueued::Updated(first));
    let row = t.row(first).await.unwrap();
    assert_eq!(Job::parse(row.handler.as_deref().unwrap()), Some(test_job("fifth")));
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM delayed_jobs WHERE singleton = $1")
        .bind(&t.name)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn a_running_singleton_queues_one_copy_behind_it() {
    let t = T::new("singleton_running").await;
    let single = Options { singleton: Some(t.name.clone()), ..t.opts() };
    let running = id(t.put(&test_job("a"), single.clone()).await);
    assert_eq!(t.claim_ids().await, vec![running]);
    let queued = id(t.put(&test_job("b"), single.clone()).await);
    assert_ne!(queued, running);
    assert!(!t.row(queued).await.unwrap().next_in_strand, "waits for the running copy");
    assert!(t.claim_ids().await.is_empty());
    // a third copy folds into the queued one
    assert_eq!(t.put(&test_job("c"), single).await, Enqueued::Dropped);
    queue::destroy(&t.pool, running).await.unwrap();
    assert_eq!(t.claim_ids().await, vec![queued]);
}

/// `course_scan`'s shape: an n_strand and a singleton on the same job.
#[tokio::test]
async fn an_n_strand_singleton_runs_once_per_singleton() {
    let t = T::new("nstrand_singleton").await;
    let opts = |s: &str| Options {
        strand: Strand::N(t.name.clone(), Some("1".into())),
        singleton: Some(format!("{}_{s}", t.name)),
        ..t.opts()
    };
    let a = id(t.put(&test_job("a"), opts("x")).await);
    assert_eq!(t.put(&test_job("a2"), opts("x")).await, Enqueued::Dropped);
    let b = id(t.put(&test_job("b"), opts("y")).await);
    assert_eq!(t.claim_ids().await, vec![a]);
    queue::destroy(&t.pool, a).await.unwrap();
    assert_eq!(t.claim_ids().await, vec![b]);
}

#[tokio::test]
async fn run_at_far_ahead_on_a_strand_is_refused() {
    let t = T::new("strand_run_at").await;
    let mut conn = t.pool.acquire().await.unwrap();
    let opts = Options { strand: Strand::One(t.name.clone()), run_at: Some(now() + TimeDelta::minutes(1)), ..t.opts() };
    let r = queue::enqueue(&mut conn, &test_job("a"), &opts, now(), 7).await;
    assert!(matches!(r, Err(queue::EnqueueError::Invalid(_))));
}

#[tokio::test]
async fn enqueue_inside_a_rolled_back_transaction_leaves_nothing() {
    let t = T::new("rollback").await;
    let mut tx = t.pool.begin().await.unwrap();
    let e = queue::enqueue(&mut tx, &test_job("a"), &t.opts(), now(), 7).await.unwrap();
    tx.rollback().await.unwrap();
    assert!(t.row(id(e)).await.is_none());
}

fn env<'a>(pool: &'a PgPool, flags: &'a canvas_flags::Registry, clock: &'a (dyn Fn() -> NaiveDateTime + Send + Sync)) -> Env<'a> {
    Env { pool, flags, local: true, now: clock }
}

fn registry() -> canvas_flags::Registry {
    canvas_flags::Registry::load(&[], canvas_flags::Environment::Ci).unwrap()
}

/// `last_error`'s message line; the backtrace follows it.
fn first_line(last_error: &Option<String>) -> Option<&str> {
    last_error.as_deref().and_then(|e| e.lines().next())
}

#[tokio::test]
async fn a_finished_job_is_deleted_and_a_failed_one_moves_to_failed_jobs() {
    let t = T::new("finish").await;
    let flags = registry();
    let env = env(&t.pool, &flags, &now);
    let ok = id(t.put(&test_job("ok"), t.opts()).await);
    let bad = id(t.put(&Job::Test { label: "bad".into(), fail: Some("boom".into()) }, t.opts()).await);
    assert_eq!(worker::drain_queue(&env, "spec run_jobs", t.queue).await.unwrap(), 2);
    assert!(t.row(ok).await.is_none());
    assert!(t.row(bad).await.is_none());
    let (attempts, last_error, locked_by, failed_at): (i32, Option<String>, Option<String>, Option<NaiveDateTime>) =
        sqlx::query_as("SELECT attempts, last_error, locked_by, failed_at FROM failed_jobs WHERE original_job_id = $1")
            .bind(bad)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!((attempts, first_line(&last_error), locked_by.as_deref()), (1, Some("boom"), Some("spec run_jobs")));
    assert!(failed_at.is_some());
}

#[tokio::test]
async fn a_job_with_attempts_left_backs_off() {
    let t = T::new("retry").await;
    let flags = registry();
    let env = env(&t.pool, &flags, &now);
    let job = Job::Test { label: "flaky".into(), fail: Some("try again".into()) };
    let id = id(t.put(&job, Options { max_attempts: 3, ..t.opts() }).await);
    let (_, row) = t.claim(&["w"]).await.pop().unwrap();
    let before = now();
    assert_eq!(worker::perform(&env, row).await.unwrap(), Outcome::Retrying);
    let row = t.row(id).await.unwrap();
    assert_eq!((row.attempts, row.locked_by.as_deref()), (1, None));
    assert_eq!(first_line(&row.last_error), Some("try again"));
    // attempts^4 + 5 seconds
    let wait = row.run_at.unwrap() - before;
    assert!(wait >= TimeDelta::seconds(6) && wait < TimeDelta::seconds(8), "{wait:?}");
}

#[tokio::test]
async fn an_expired_job_fails_without_running() {
    let t = T::new("expired").await;
    let flags = registry();
    let env = env(&t.pool, &flags, &now);
    let id = id(t.put(&test_job("old"), Options { expires_at: Some(now() - TimeDelta::seconds(1)), max_attempts: 5, ..t.opts() }).await);
    let (_, row) = t.claim(&["w"]).await.pop().unwrap();
    assert!(matches!(worker::perform(&env, row).await.unwrap(), Outcome::Failed(_)));
    assert!(t.row(id).await.is_none());
}

/// A Ruby tag without a registered handler stays on canvas_queue.
/// The private Rust queue accepts only the native payload format.
#[tokio::test]
async fn unknown_ruby_tags_stay_unclaimed() {
    let t = T::new("separation").await;
    let ruby: i64 = sqlx::query_scalar(
        "INSERT INTO delayed_jobs (priority, handler, queue, run_at, created_at, updated_at, tag, strand) \
         VALUES (0, $1, 'canvas_queue', now() - interval '1 minute', now(), now(), 'User#unregistered_test_method', $2) \
         RETURNING id",
    )
    .bind("--- !ruby/struct:Delayed::PerformableMethod\nobject: !ruby/ActiveRecord:User 1\nmethod: :unregistered_test_method\n")
    .bind(&t.name)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    let flags = registry();
    let env = env(&t.pool, &flags, &now);
    worker::drain(&env, "rust").await.unwrap();
    let row = t.row(ruby).await.unwrap();
    assert!(row.locked_by.is_none());
    queue::destroy(&t.pool, ruby).await.unwrap();

    // a non-Rust handler on a Rust queue: fails, never runs
    let stray: i64 = sqlx::query_scalar(
        "INSERT INTO delayed_jobs (handler, queue, run_at, created_at, updated_at) \
         VALUES ('--- !ruby/object:Foo {}', $1, now(), now(), now()) RETURNING id",
    )
    .bind(t.queue)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    worker::drain_queue(&env, "rust", t.queue).await.unwrap();
    let err: Option<String> = sqlx::query_scalar("SELECT last_error FROM failed_jobs WHERE original_job_id = $1")
        .bind(stray)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(first_line(&err), Some("Job failed to load: not a Rust handler"));
}

#[tokio::test]
async fn process_job_links_the_progress_to_its_job() {
    let t = T::new("progress").await;
    let mut conn = t.pool.acquire().await.unwrap();
    let p = progress::create(&mut conn, &t.name, "Course", 1, None, now()).await.unwrap();
    assert_eq!(p.workflow_state, "queued");
    let opts = Options { singleton: Some(t.name.clone()), ..progress::job_options() };
    let opts = Options { queue: t.queue, ..opts };
    let e = progress::process_job(&mut conn, &p, &test_job("p"), opts, now(), 7).await.unwrap();
    let job = t.row(id(e)).await.unwrap();
    assert_eq!((job.priority, job.max_attempts), (priority::LOW, Some(1)));
    let p = progress::find(&mut conn, p.id).await.unwrap().unwrap();
    assert_eq!(p.delayed_job_id, Some(id(e).to_string()));
    assert!(progress::fire(&mut conn, p.id, progress::Event::Start, now()).await.unwrap());
    assert!(!progress::fire(&mut conn, p.id, progress::Event::Start, now()).await.unwrap());
    assert!(progress::fire(&mut conn, p.id, progress::Event::Complete, now()).await.unwrap());
    let p = progress::find(&mut conn, p.id).await.unwrap().unwrap();
    assert_eq!((p.workflow_state.as_str(), p.completion), ("completed", Some(100.0)));
    let last = progress::last(&mut conn, &t.name, "Course", 1).await.unwrap().unwrap();
    assert_eq!(last.id, p.id);
    t.unlock_all().await;
}

#[tokio::test]
async fn registered_jobs_skip_unknown_tags_and_reschedule_after_fan_out() {
    let pool = pool().await;
    let flags = registry();
    let at = || "2001-03-01T12:01:00".parse::<NaiveDateTime>().unwrap();
    let env = env(&pool, &flags, &at);
    let unknown = unique("missing");
    let tag = "periodic: ExternalFeedAggregator.process";
    let mut conn = pool.acquire().await.unwrap();
    let insert = "INSERT INTO delayed_jobs (queue, handler, tag, run_at, priority, created_at, updated_at)
        VALUES ('canvas_queue', $1, $2, $3, 20, $3, $3) RETURNING id";
    let _first: i64 = sqlx::query_scalar(insert).bind("--- !ruby/object:Unknown {}").bind(&unknown)
        .bind(at()).fetch_one(&mut *conn).await.unwrap();
    let second: i64 = sqlx::query_scalar(insert).bind("--- !ruby/Delayed::Periodic ExternalFeedAggregator.process\n")
        .bind(tag).bind(at()).fetch_one(&mut *conn).await.unwrap();
    let (_, row) = queue::claim_registered(&pool, &["spec"], 20, 20, at()).await.unwrap().pop().unwrap();
    assert_eq!(row.id, second);
    assert_eq!(worker::perform(&env, row).await.unwrap(), Outcome::Completed);
    let rows: Vec<(String, i32, NaiveDateTime, Option<String>)> = sqlx::query_as(
        "DELETE FROM delayed_jobs WHERE created_at=$1 AND tag IN ($2, $3, 'ExternalFeedAggregator.process')
         RETURNING tag, priority, run_at, locked_by")
        .bind(at()).bind(&unknown).bind(tag).fetch_all(&mut *conn).await.unwrap();
    assert_eq!(rows.len(), 3);
    assert!(rows.contains(&(unknown, 20, at(), None)));
    assert!(rows.contains(&(tag.into(), 20, at() + TimeDelta::minutes(29), None)));
    assert!(rows.contains(&("ExternalFeedAggregator.process".into(), 40, at(), None)));
}

#[tokio::test]
async fn drain_all_claims_and_fails_kernel_raise_and_unknown_handlers() {
    let pool = pool().await;
    let flags = registry();
    let at = || "1999-03-02T10:00:00".parse::<NaiveDateTime>().unwrap();
    let env1 = env(&pool, &flags, &at);
    let mut conn = pool.acquire().await.unwrap();
    let kernel_yaml = "--- !ruby/struct:Delayed::PerformableMethod\nobject: !ruby/module Kernel\nmethod: :raise\nargs:\n- uh oh\n";
    let unknown_yaml = "--- !ruby/struct:Delayed::PerformableMethod\nobject: !ruby/class UnknownJobClass\nmethod: :boom\nargs: []\n";
    let k_id: i64 = sqlx::query_scalar(
        "INSERT INTO delayed_jobs (priority, handler, queue, run_at, created_at, updated_at, tag, max_attempts)
         VALUES (0, $1, 'canvas_queue', $2, $2, $2, 'Kernel.raise', 1) RETURNING id",
    )
    .bind(kernel_yaml)
    .bind(at())
    .fetch_one(&mut *conn)
    .await
    .unwrap();
    let u_id: i64 = sqlx::query_scalar(
        "INSERT INTO delayed_jobs (priority, handler, queue, run_at, created_at, updated_at, tag, max_attempts)
         VALUES (0, $1, 'canvas_queue', $2, $2, $2, 'UnknownJobClass.boom', 2) RETURNING id",
    )
    .bind(unknown_yaml)
    .bind(at())
    .fetch_one(&mut *conn)
    .await
    .unwrap();
    drop(conn);

    let ran = worker::drain_all(&env1, "spec run_jobs").await.unwrap();
    assert!(ran >= 2, "expected at least 2 jobs drained, got {ran}");

    // Kernel.raise (max_attempts=1) moved to failed_jobs with attempts=1, last_error="uh oh"
    let failed: (String, i32, Option<String>, Option<NaiveDateTime>) = sqlx::query_as(
        "SELECT tag, attempts, last_error, failed_at FROM failed_jobs WHERE original_job_id = $1",
    )
    .bind(k_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(failed.0, "Kernel.raise");
    assert_eq!(failed.1, 1);
    assert_eq!(first_line(&failed.2), Some("uh oh"));
    assert_eq!(failed.3, Some(at()));
    sqlx::query("DELETE FROM failed_jobs WHERE original_job_id = $1")
        .bind(k_id)
        .execute(&pool)
        .await
        .unwrap();

    // UnknownJobClass.boom (max_attempts=2) retried once with backoff and attempts=1
    let retry: (i32, Option<String>, Option<NaiveDateTime>, Option<String>) = sqlx::query_as(
        "SELECT attempts, last_error, run_at, locked_by FROM delayed_jobs WHERE id = $1",
    )
    .bind(u_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(retry.0, 1);
    assert_eq!(first_line(&retry.1), Some("Unregistered job: UnknownJobClass.boom"));
    assert!(retry.2.unwrap() > at());
    assert!(retry.3.is_none());

    // Advance clock past backoff -> second attempt fails permanently to failed_jobs
    let later = || "1999-03-02T10:01:00".parse::<NaiveDateTime>().unwrap();
    let env2 = env(&pool, &flags, &later);
    worker::drain_all(&env2, "spec run_jobs").await.unwrap();
    let failed2: (String, i32, Option<String>, Option<NaiveDateTime>) = sqlx::query_as(
        "SELECT tag, attempts, last_error, failed_at FROM failed_jobs WHERE original_job_id = $1",
    )
    .bind(u_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(failed2.0, "UnknownJobClass.boom");
    assert_eq!(failed2.1, 2);
    assert_eq!(first_line(&failed2.2), Some("Unregistered job: UnknownJobClass.boom"));
    assert_eq!(failed2.3, Some(later()));
    sqlx::query("DELETE FROM failed_jobs WHERE original_job_id = $1")
        .bind(u_id)
        .execute(&pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn unlock_orphaned_and_clear_locks_preserve_held_jobs() {
    let t = T::new("orphan").await;
    let flags = registry();
    let clock = now();
    let at = || clock;
    let env = env(&t.pool, &flags, &at);

    // 1. Dead worker job with max_attempts = 3 -> unlocked + backed off
    let dead_retry = id(t.put(&test_job("dead_retry"), Options { max_attempts: 3, ..t.opts() }).await);
    // 2. Dead worker job with max_attempts = 1 -> moved to failed_jobs
    let dead_fail = id(t.put(&test_job("dead_fail"), Options { max_attempts: 1, ..t.opts() }).await);
    // 3. Alive worker job -> untouched
    let alive = id(t.put(&test_job("alive"), Options { max_attempts: 3, ..t.opts() }).await);
    // 4. Held job -> untouched
    let held = id(t.put(&test_job("held"), Options { max_attempts: 1, ..t.opts() }).await);

    let host = format!("host-{}", t.name);
    for (jid, owner) in [
        (dead_retry, format!("{host}:99991")),
        (dead_fail, format!("{host}:99992")),
        (alive, format!("{host}:42424")),
        (held, "on hold".to_string()),
    ] {
        sqlx::query("UPDATE delayed_jobs SET locked_by = $1, locked_at = $2 WHERE id = $3")
            .bind(owner)
            .bind(clock)
            .bind(jid)
            .execute(&t.pool)
            .await
            .unwrap();
    }

    let unlocked = queue::unlock_orphaned_jobs(&env, &host, None, |pid| pid == 42424)
        .await
        .unwrap();
    assert_eq!(unlocked, 2);

    let r1 = t.row(dead_retry).await.unwrap();
    assert_eq!(r1.attempts, 1);
    assert!(r1.locked_by.is_none() && r1.locked_at.is_none());
    assert!(r1.run_at.unwrap() > clock);

    assert!(t.row(dead_fail).await.is_none());
    let failed_orig: i64 = sqlx::query_scalar("SELECT original_job_id FROM failed_jobs WHERE original_job_id = $1")
        .bind(dead_fail)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(failed_orig, dead_fail);

    assert_eq!(t.row(alive).await.unwrap().locked_by.as_deref(), Some(format!("{host}:42424").as_str()));
    assert_eq!(t.row(held).await.unwrap().locked_by.as_deref(), Some("on hold"));

    // clear_locks releases alive worker, never 'on hold'
    assert_eq!(queue::clear_locks(&t.pool, &format!("{host}:42424")).await.unwrap(), 1);
    assert_eq!(queue::clear_locks(&t.pool, "on hold").await.unwrap(), 0);
    assert!(t.row(alive).await.unwrap().locked_by.is_none());
    assert_eq!(t.row(held).await.unwrap().locked_by.as_deref(), Some("on hold"));
}

#[tokio::test]
async fn abandoned_cleanup_uses_consul_live_workers_and_ignores_prefetch_and_held() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let t = T::new("abandoned").await;
    let flags = registry();
    let clock = now();
    let at = || clock;
    let env = env(&t.pool, &flags, &at);

    let old = clock - TimeDelta::minutes(10);
    let recent = clock - TimeDelta::minutes(1);

    let abandoned = id(t.put(&test_job("abandoned"), Options { max_attempts: 3, ..t.opts() }).await);
    let live_old = id(t.put(&test_job("live_old"), Options { max_attempts: 3, ..t.opts() }).await);
    let dead_recent = id(t.put(&test_job("dead_recent"), Options { max_attempts: 3, ..t.opts() }).await);
    let prefetched = id(t.put(&test_job("prefetched"), Options { max_attempts: 3, ..t.opts() }).await);
    let held = id(t.put(&test_job("held"), Options { max_attempts: 3, ..t.opts() }).await);

    let live_name = format!("live-{}", t.name);
    let dead_name = format!("dead-{}", t.name);
    for (jid, owner, locked_at) in [
        (abandoned, dead_name.as_str(), old),
        (live_old, live_name.as_str(), old),
        (dead_recent, dead_name.as_str(), recent),
        (prefetched, "prefetch:box", old),
        (held, "on hold", old),
    ] {
        sqlx::query("UPDATE delayed_jobs SET locked_by = $1, locked_at = $2 WHERE id = $3")
            .bind(owner)
            .bind(locked_at)
            .bind(jid)
            .execute(&t.pool)
            .await
            .unwrap();
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let resp_body = format!(r#"[{{"Service":{{"ID":"{live_name}"}}}}]"#);
    let srv = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 4096];
        let _ = sock.read(&mut buf).await;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            resp_body.len(),
            resp_body
        );
        sock.write_all(resp.as_bytes()).await.unwrap();
    });

    let cfg = crate::config::HealthCheckConfig::Consul(crate::config::ConsulHealthCheckConfig {
        service_name: "canvas_jobs_test".into(),
        url: Some(format!("http://{addr}")),
        ..Default::default()
    });
    let count = crate::health_check::reschedule_abandoned_jobs(&env, &cfg).await.unwrap();
    srv.await.unwrap();
    assert!(count >= 1);

    // Abandoned job was unlocked and attempt incremented
    let r = t.row(abandoned).await.unwrap();
    assert_eq!(r.attempts, 1);
    assert!(r.locked_by.is_none());
    // Live, recent, prefetched, and held jobs remain locked
    assert_eq!(t.row(live_old).await.unwrap().locked_by.as_deref(), Some(live_name.as_str()));
    assert_eq!(t.row(dead_recent).await.unwrap().locked_by.as_deref(), Some(dead_name.as_str()));
    assert_eq!(t.row(prefetched).await.unwrap().locked_by.as_deref(), Some("prefetch:box"));
    assert_eq!(t.row(held).await.unwrap().locked_by.as_deref(), Some("on hold"));

    // Orphaned prefetch unlock clears old prefetch locks (> 4 * timeout)
    let unlocked_pre = queue::unlock_orphaned_prefetched_jobs(&t.pool, 30.0, clock).await.unwrap();
    assert!(unlocked_pre >= 1);
    assert!(t.row(prefetched).await.unwrap().locked_by.is_none());
}

#[tokio::test]
async fn ops_hold_unhold_list_counts_requeue_and_prefetch_claim() {
    let t = T::new("ops").await;
    let j1 = id(t.put(&test_job("o1"), t.opts()).await);
    let j2 = id(t.put(&test_job("o2"), t.opts()).await);
    let clock = now() + TimeDelta::seconds(1);

    // Hold j1
    assert_eq!(
        queue::bulk_update(&t.pool, queue::BulkAction::Hold, Some(&[j1]), None, None, clock)
            .await
            .unwrap(),
        1
    );
    let r1 = t.row(j1).await.unwrap();
    assert_eq!(r1.locked_by.as_deref(), Some("on hold"));
    assert_eq!(r1.attempts, 50);

    // Count & list current jobs on queue
    assert_eq!(queue::jobs_count(&t.pool, queue::JobFlavor::Current, Some(t.queue), clock).await.unwrap(), 2);
    let listed = queue::list_jobs(&t.pool, queue::JobFlavor::Current, 10, 0, Some(t.queue), clock)
        .await
        .unwrap();
    assert_eq!(listed.len(), 2);

    // Unhold j1
    assert_eq!(
        queue::bulk_update(&t.pool, queue::BulkAction::Unhold, Some(&[j1]), None, None, clock)
            .await
            .unwrap(),
        1
    );
    assert!(t.row(j1).await.unwrap().locked_by.is_none());

    // Prefetch claim: 1 worker + 1 prefetch
    let claimed = queue::claim_batch(
        &t.pool,
        &["w1"],
        t.queue,
        priority::MIN,
        priority::MAX,
        clock,
        false,
        1,
        Some("prefetch:testbox"),
        None,
        false,
        20,
    )
    .await
    .unwrap();
    assert_eq!(claimed.len(), 2);
    assert_eq!(claimed[0].0, "w1");
    assert_eq!(claimed[1].0, "prefetch:testbox");
    let prefetched_id = claimed[1].1.id;
    assert!(queue::transfer_lock(&t.pool, prefetched_id, "prefetch:testbox", "w2", clock).await.unwrap());
    assert_eq!(t.row(prefetched_id).await.unwrap().locked_by.as_deref(), Some("w2"));

    // Fail prefetched job then requeue it
    let failed_id = queue::fail(&t.pool, &t.row(prefetched_id).await.unwrap(), clock).await.unwrap();
    let requeued_id = queue::requeue_failed(&t.pool, failed_id, clock).await.unwrap().unwrap();
    assert!(t.row(requeued_id).await.unwrap().locked_by.is_none());
    let _ = j2;
}
