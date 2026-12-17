//! `delayed_jobs` as inst-jobs 3.3.2 uses it (rust/docs/foundation-spec.md
//! section 8): enqueue with strands, n_strands and singletons, the claim
//! statement, and what a finished or failed job does to its row.
//!
//! Strand and singleton ordering lives in the table's triggers, so these
//! functions only write the columns the triggers read: `strand`,
//! `max_concurrent`, `singleton`.

use canvas_db::PgPool;
use chrono::{NaiveDateTime, TimeDelta};
use sqlx::{Acquire, PgConnection, Postgres, QueryBuilder};

use crate::job::Job;

/// Rust's queue. inst-jobs claims only `Delayed::Settings.queue`
/// (`canvas_queue`), so Ruby workers and `run_jobs` never see these rows,
/// and registered Ruby jobs are claimed separately.
pub const RUST_QUEUE: &str = "rust_queue";

/// `Delayed::*_PRIORITY`.
pub mod priority {
    pub const HIGH: i32 = 0;
    pub const NORMAL: i32 = 10;
    pub const LOW: i32 = 20;
    pub const LOWER: i32 = 50;
    pub const MIN: i32 = 0;
    pub const MAX: i32 = 1_000_000;
}

/// `Settings.stranded_run_at_grace_period`.
const STRANDED_RUN_AT_GRACE: TimeDelta = TimeDelta::seconds(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Strand {
    None,
    /// `strand:`, one job at a time.
    One(String),
    /// `n_strand: [name, ext]`: strand `name/ext` (or `name`), as many at
    /// once as the `<strand>_num_strands` setting says, else
    /// `<name>_num_strands`, else 1.
    N(String, Option<String>),
}

/// `on_conflict:` for a singleton already queued and not running.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnConflict {
    /// Keep the earlier `run_at` of the two.
    #[default]
    UseEarliest,
    /// Keep the queued job as it is (`:patient` and `:loose`).
    Patient,
    /// Replace the queued job's handler and `run_at`.
    Overwrite,
}

/// `Delayed::Job.enqueue` keyword arguments, with Canvas's defaults.
#[derive(Debug, Clone)]
pub struct Options {
    pub priority: i32,
    pub run_at: Option<NaiveDateTime>,
    pub expires_at: Option<NaiveDateTime>,
    pub strand: Strand,
    pub singleton: Option<String>,
    pub on_conflict: OnConflict,
    /// Canvas sets `Delayed::Settings.max_attempts = 1`.
    pub max_attempts: i32,
    pub queue: &'static str,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            priority: priority::NORMAL,
            run_at: None,
            expires_at: None,
            strand: Strand::None,
            singleton: None,
            on_conflict: OnConflict::default(),
            max_attempts: 1,
            queue: RUST_QUEUE,
        }
    }
}

/// `job.enqueue_result`, with the row id when there is one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Enqueued {
    Inserted(i64),
    /// A queued singleton took this job's `run_at` or handler.
    Updated(i64),
    /// A queued singleton made this job redundant.
    Dropped,
}

impl Enqueued {
    pub fn id(self) -> Option<i64> {
        match self {
            Enqueued::Inserted(id) | Enqueued::Updated(id) => Some(id),
            Enqueued::Dropped => None,
        }
    }
}

#[derive(Debug)]
pub enum EnqueueError {
    Db(sqlx::Error),
    /// The same checks `enqueue` raises `ArgumentError` for.
    Invalid(&'static str),
}

impl From<sqlx::Error> for EnqueueError {
    fn from(e: sqlx::Error) -> EnqueueError {
        EnqueueError::Db(e)
    }
}

/// `Delayed::Job.enqueue(job, **opts)` inside the caller's transaction, or
/// its own when `conn` has none. `shard_id` is `Shard.current.id`, which
/// Canvas's `default_job_options` stores on every job.
pub async fn enqueue(
    conn: &mut PgConnection,
    job: &Job,
    opts: &Options,
    now: NaiveDateTime,
    shard_id: i64,
) -> Result<Enqueued, EnqueueError> {
    if opts.queue.is_empty() {
        return Err(EnqueueError::Invalid("queue name can't be blank"));
    }
    let stranded = opts.strand != Strand::None;
    if stranded && opts.run_at.is_some_and(|t| t > now + STRANDED_RUN_AT_GRACE) {
        return Err(EnqueueError::Invalid("Do not use run_at with strand"));
    }
    let mut tx = conn.begin().await?;
    let (strand, max_concurrent) = match &opts.strand {
        Strand::None => (None, None),
        Strand::One(s) => (Some(s.clone()), None),
        Strand::N(name, ext) => {
            let full = match ext {
                Some(ext) => format!("{name}/{ext}"),
                None => name.clone(),
            };
            let mut n = None;
            if ext.is_some() {
                n = num_strands(&mut tx, &full).await?;
            }
            if n.is_none() {
                n = num_strands(&mut tx, name).await?;
            }
            (Some(full), Some(n.unwrap_or(1)))
        }
    };
    if let Some(s) = &strand {
        sqlx::query("SELECT pg_advisory_xact_lock(half_md5_as_bigint($1))").bind(s).execute(&mut *tx).await?;
    }

    let mut q = QueryBuilder::<Postgres>::new(
        "INSERT INTO delayed_jobs (priority, handler, queue, run_at, created_at, updated_at, tag, \
         max_attempts, strand, shard_id, expires_at, singleton",
    );
    if max_concurrent.is_some() {
        q.push(", max_concurrent");
    }
    q.push(") VALUES (");
    let mut v = q.separated(", ");
    v.push_bind(opts.priority)
        .push_bind(job.handler())
        .push_bind(opts.queue)
        .push_bind(opts.run_at.unwrap_or(now))
        .push_bind(now)
        .push_bind(now)
        .push_bind(job.tag())
        .push_bind(opts.max_attempts)
        .push_bind(strand)
        .push_bind(shard_id)
        .push_bind(opts.expires_at)
        .push_bind(opts.singleton.clone());
    if let Some(n) = max_concurrent {
        v.push_bind(n);
    }
    q.push(")");
    if opts.singleton.is_some() {
        q.push(" ON CONFLICT (singleton) WHERE singleton IS NOT NULL AND locked_by IS NULL DO ");
        q.push(match opts.on_conflict {
            OnConflict::Patient => "NOTHING",
            OnConflict::Overwrite => "UPDATE SET run_at=EXCLUDED.run_at, handler=EXCLUDED.handler",
            OnConflict::UseEarliest => "UPDATE SET run_at=EXCLUDED.run_at WHERE EXCLUDED.run_at<delayed_jobs.run_at",
        });
    }
    q.push(" RETURNING id, (xmax = 0) AS inserted");
    let row: Option<(i64, bool)> = q.build_query_as().fetch_optional(&mut *tx).await?;
    tx.commit().await?;
    Ok(match row {
        Some((id, true)) => Enqueued::Inserted(id),
        Some((id, false)) => Enqueued::Updated(id),
        None => Enqueued::Dropped,
    })
}

/// `Setting.get("#{strand}_num_strands", nil)&.to_i`.
async fn num_strands(conn: &mut PgConnection, strand: &str) -> Result<Option<i32>, sqlx::Error> {
    let value: Option<Option<String>> = sqlx::query_scalar("SELECT value FROM settings WHERE name = $1")
        .bind(format!("{strand}_num_strands"))
        .fetch_optional(conn)
        .await?;
    Ok(value.flatten().map(|v| ruby_to_i(&v)))
}

/// `String#to_i`, clamped to `i32`.
fn ruby_to_i(s: &str) -> i32 {
    let t = s.trim_start();
    let (sign, digits) = match t.as_bytes().first() {
        Some(b'-') => (-1i64, &t[1..]),
        Some(b'+') => (1, &t[1..]),
        _ => (1, t),
    };
    let n: i64 = digits
        .bytes()
        .take_while(u8::is_ascii_digit)
        .fold(0i64, |acc, d| acc.saturating_mul(10).saturating_add(i64::from(d - b'0')));
    (sign * n).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// A `delayed_jobs` row.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct JobRow {
    pub id: i64,
    pub priority: i32,
    pub attempts: i32,
    pub handler: Option<String>,
    pub last_error: Option<String>,
    pub queue: String,
    pub run_at: Option<NaiveDateTime>,
    pub locked_at: Option<NaiveDateTime>,
    pub failed_at: Option<NaiveDateTime>,
    pub locked_by: Option<String>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub tag: Option<String>,
    pub max_attempts: Option<i32>,
    pub strand: Option<String>,
    pub next_in_strand: bool,
    pub shard_id: Option<i64>,
    pub source: Option<String>,
    pub max_concurrent: i32,
    pub expires_at: Option<NaiveDateTime>,
    pub strand_order_override: i32,
    pub singleton: Option<String>,
}

const COLUMNS: &str = "id, priority, attempts, handler, last_error, queue, run_at, locked_at, failed_at, \
     locked_by, created_at, updated_at, tag, max_attempts, strand, next_in_strand, shard_id, source, \
     max_concurrent, expires_at, strand_order_override, singleton";

/// `get_and_lock_next_available(worker_names, queue, min, max)`: lock up to
/// one ready job per name, in priority, run_at, id order, in one statement.
/// Returns `(worker name, job)` pairs.
pub async fn claim(
    pool: &PgPool,
    names: &[&str],
    queue: &str,
    min_priority: i32,
    max_priority: i32,
    now: NaiveDateTime,
) -> Result<Vec<(String, JobRow)>, sqlx::Error> {
    claim_filtered(pool, names, queue, min_priority, max_priority, now, None, false, 0, None, None).await
}

/// Restrict the SELECT before LIMIT and FOR UPDATE so unsupported jobs
/// never starve registered work. Only claim rows on this pool's shard.
pub async fn claim_registered(
    pool: &PgPool,
    names: &[&str],
    min_priority: i32,
    max_priority: i32,
    now: NaiveDateTime,
) -> Result<Vec<(String, JobRow)>, sqlx::Error> {
    claim_registered_on(pool, names, crate::ruby::CANVAS_QUEUE, min_priority, max_priority, now).await
}

pub(crate) async fn claim_registered_on(
    pool: &PgPool,
    names: &[&str],
    queue: &str,
    min_priority: i32,
    max_priority: i32,
    now: NaiveDateTime,
) -> Result<Vec<(String, JobRow)>, sqlx::Error> {
    let tags: Vec<_> = crate::registry::tags().chain(crate::periodic::tags()).collect();
    if tags.is_empty() {
        return Ok(vec![]);
    }
    claim_filtered(pool, names, queue, min_priority, max_priority, now, Some(&tags), true, 0, None, None).await
}

/// Claim any ready job on `queue` belonging to a local/configured shard,
/// regardless of whether its tag is registered. Used when Rust is the sole
/// job worker so unknown/test handlers (e.g. `Kernel.raise`) are claimed
/// and failed with inst-jobs semantics.
pub(crate) async fn claim_all_on(
    pool: &PgPool,
    names: &[&str],
    queue: &str,
    min_priority: i32,
    max_priority: i32,
    now: NaiveDateTime,
) -> Result<Vec<(String, JobRow)>, sqlx::Error> {
    claim_filtered(pool, names, queue, min_priority, max_priority, now, None, true, 0, None, None).await
}

/// Full `get_and_lock_next_available` with optional `prefetch`, `prefetch_owner`,
/// `forced_latency`, and `select_random_from_batch` + `fetch_batch_size`.
#[allow(clippy::too_many_arguments)]
pub async fn claim_batch(
    pool: &PgPool,
    names: &[&str],
    queue: &str,
    min_priority: i32,
    max_priority: i32,
    now: NaiveDateTime,
    registered: bool,
    prefetch: usize,
    prefetch_owner: Option<&str>,
    forced_latency: Option<TimeDelta>,
    select_random_from_batch: bool,
    fetch_batch_size: usize,
) -> Result<Vec<(String, JobRow)>, sqlx::Error> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let tags_vec: Vec<&str> = if registered {
        let t: Vec<_> = crate::registry::tags().chain(crate::periodic::tags()).collect();
        if t.is_empty() {
            return Ok(Vec::new());
        }
        t
    } else {
        Vec::new()
    };
    let tags = registered.then_some(tags_vec.as_slice());
    if select_random_from_batch && prefetch == 0 {
        return claim_random_from_batch(
            pool,
            names,
            queue,
            min_priority,
            max_priority,
            now,
            tags,
            forced_latency,
            fetch_batch_size.max(1),
        )
        .await;
    }
    claim_filtered(
        pool,
        names,
        queue,
        min_priority,
        max_priority,
        now,
        tags,
        registered,
        prefetch,
        prefetch_owner,
        forced_latency,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn claim_random_from_batch(
    pool: &PgPool,
    names: &[&str],
    queue: &str,
    min_priority: i32,
    max_priority: i32,
    now: NaiveDateTime,
    tags: Option<&[&str]>,
    forced_latency: Option<TimeDelta>,
    batch_size: usize,
) -> Result<Vec<(String, JobRow)>, sqlx::Error> {
    let effective_now = forced_latency.map_or(now, |d| now - d);
    let batches = if tags.is_some() {
        let handlers: Vec<_> = crate::registry::tags().collect();
        crate::registry::batch::eligible(pool, queue, effective_now, &handlers).await?
    } else {
        Vec::new()
    };
    let limit = (batch_size * names.len()) as i64;
    let mut q = QueryBuilder::<Postgres>::new("SELECT ");
    q.push(qualified_columns())
        .push(" FROM delayed_jobs WHERE (run_at<=")
        .push_bind(effective_now)
        .push(" AND locked_at IS NULL AND next_in_strand=true) AND delayed_jobs.priority BETWEEN ")
        .push_bind(min_priority)
        .push(" AND ")
        .push_bind(max_priority)
        .push(" AND delayed_jobs.queue = ")
        .push_bind(queue.to_string());
    if let Some(tags) = tags {
        push_tag_filter(&mut q, tags, &batches);
        push_shard_filter(&mut q);
    }
    q.push(" ORDER BY delayed_jobs.priority ASC, delayed_jobs.run_at ASC, delayed_jobs.id ASC LIMIT ")
        .push_bind(limit);
    let mut candidates: Vec<JobRow> = q.build_query_as().fetch_all(pool).await?;
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    // Fisher-Yates shuffle seeded from current time + pid (no extra crate needed)
    let mut seed = now.and_utc().timestamp_nanos_opt().unwrap_or(1) as u64
        ^ (u64::from(std::process::id()) << 32);
    for i in (1..candidates.len()).rev() {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let j = (seed as usize) % (i + 1);
        candidates.swap(i, j);
    }
    let mut locked = Vec::new();
    let mut name_idx = 0usize;
    for mut job in candidates {
        if name_idx >= names.len() {
            break;
        }
        let worker_name = names[name_idx];
        let affected = sqlx::query(
            "UPDATE delayed_jobs SET locked_at = $1, locked_by = $2 WHERE id = $3 AND locked_at IS NULL AND run_at <= $4",
        )
        .bind(now)
        .bind(worker_name)
        .bind(job.id)
        .bind(now)
        .execute(pool)
        .await?
        .rows_affected();
        if affected == 1 {
            job.locked_at = Some(now);
            job.locked_by = Some(worker_name.to_string());
            locked.push((worker_name.to_string(), job));
            name_idx += 1;
        }
    }
    Ok(locked)
}

fn push_tag_filter<'a>(q: &mut QueryBuilder<'a, Postgres>, tags: &[&'a str], batches: &'a [i64]) {
    q.push(" AND (tag = ANY(")
        .push_bind(tags.to_vec())
        .push(") OR (tag='Delayed::Batch.serial' AND id=ANY(")
        .push_bind(batches)
        .push(")))");
}

/// Only claim rows on a shard this worker serves, skipping held shards
/// and stranded jobs on `block_stranded` shards.
fn push_shard_filter(q: &mut QueryBuilder<'_, Postgres>) {
    let local_srv = canvas_db::shards::local_server();
    let remote_srvs = canvas_db::shards::configured_remote_servers();
    q.push(
        r#" AND (shard_id IS NULL OR EXISTS (
            SELECT 1 FROM public.switchman_shards s
            LEFT JOIN public.switchman_shards d ON d."default"
            WHERE s.id = delayed_jobs.shard_id
            AND (s."default"
                 OR s.database_server_id IS NOT DISTINCT FROM d.database_server_id
                 OR s.database_server_id = "#,
    )
    .push_bind(local_srv)
    .push(" OR s.database_server_id = ANY(")
    .push_bind(remote_srvs)
    .push(
        r#"))
            AND NOT COALESCE(s.jobs_held, false)
            AND (NOT COALESCE(s.block_stranded, false)
                 OR (delayed_jobs.strand IS NULL AND delayed_jobs.singleton IS NULL))))"#,
    );
}

#[allow(clippy::too_many_arguments)]
async fn claim_filtered(
    pool: &PgPool,
    names: &[&str],
    queue: &str,
    min_priority: i32,
    max_priority: i32,
    now: NaiveDateTime,
    tags: Option<&[&str]>,
    check_shards: bool,
    prefetch: usize,
    prefetch_owner: Option<&str>,
    forced_latency: Option<TimeDelta>,
) -> Result<Vec<(String, JobRow)>, sqlx::Error> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let effective_now = forced_latency.map_or(now, |d| now - d);
    let batches = if tags.is_some() {
        let handlers: Vec<_> = crate::registry::tags().collect();
        crate::registry::batch::eligible(pool, queue, effective_now, &handlers).await?
    } else {
        Vec::new()
    };
    let limit = (names.len() + prefetch) as i64;
    loop {
        let mut q = QueryBuilder::<Postgres>::new(
            "WITH limited_jobs AS (SELECT id, ROW_NUMBER() OVER () AS row_number FROM (SELECT delayed_jobs.* \
             FROM delayed_jobs WHERE (run_at<=",
        );
        q.push_bind(effective_now)
            .push(" AND locked_at IS NULL AND next_in_strand=true) AND delayed_jobs.priority BETWEEN ")
            .push_bind(min_priority)
            .push(" AND ")
            .push_bind(max_priority)
            .push(" AND delayed_jobs.queue = ")
            .push_bind(queue.to_string());
        if let Some(tags) = tags {
            push_tag_filter(&mut q, tags, &batches);
        }
        if check_shards {
            push_shard_filter(&mut q);
        }
        q.push(" ORDER BY delayed_jobs.priority ASC, delayed_jobs.run_at ASC, delayed_jobs.id ASC LIMIT ")
            .push_bind(limit)
            .push(" FOR UPDATE SKIP LOCKED) subquery) UPDATE delayed_jobs SET locked_by = CASE row_number ");
        for (i, name) in names.iter().enumerate() {
            q.push(format_args!("WHEN {} THEN ", i + 1)).push_bind(name.to_string()).push(" ");
        }
        if let Some(owner) = prefetch_owner {
            q.push("ELSE ").push_bind(owner.to_string()).push(" ");
        }
        q.push("END, locked_at = ")
            .push_bind(now)
            .push(" FROM limited_jobs WHERE limited_jobs.id=delayed_jobs.id RETURNING ")
            .push(qualified_columns());
        match q.build_query_as::<JobRow>().fetch_all(pool).await {
            Ok(rows) => {
                return Ok(rows.into_iter().map(|r| (r.locked_by.clone().unwrap_or_default(), r)).collect());
            }
            Err(e) if running_singleton_conflict(&e).is_some() => {
                let singleton = running_singleton_conflict(&e).expect("checked");
                repair_singleton(pool, &singleton).await?;
            }
            Err(e) => return Err(e),
        }
    }
}

fn qualified_columns() -> String {
    COLUMNS.split(", ").map(|c| format!("delayed_jobs.{c}")).collect::<Vec<_>>().join(", ")
}

/// The singleton in a unique violation of `index_delayed_jobs_on_singleton_running`.
fn running_singleton_conflict(e: &sqlx::Error) -> Option<String> {
    let db = e.as_database_error()?;
    if db.constraint() != Some("index_delayed_jobs_on_singleton_running") {
        return None;
    }
    let pg = db.try_downcast_ref::<sqlx::postgres::PgDatabaseError>()?;
    let detail = pg.detail()?;
    let rest = detail.strip_prefix("Key (singleton)=(")?;
    Some(rest.strip_suffix(") already exists.")?.to_string())
}

/// The claim's repair when a queued singleton is next in strand while
/// another copy runs: mark the queued one not next, then retry.
async fn repair_singleton(pool: &PgPool, singleton: &str) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(half_md5_as_bigint($1))")
        .bind(format!("singleton:{singleton}"))
        .execute(&mut *tx)
        .await?;
    let locked: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM delayed_jobs WHERE singleton = $1 AND locked_by IS NOT NULL FOR UPDATE")
            .bind(singleton)
            .fetch_all(&mut *tx)
            .await?;
    if locked.len() == 1 {
        let updated = sqlx::query(
            "UPDATE delayed_jobs SET next_in_strand = false \
             WHERE singleton = $1 AND next_in_strand = true AND locked_by IS NULL",
        )
        .bind(singleton)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if updated == 0 {
            return Err(sqlx::Error::Protocol("singleton repair updated no row".into()));
        }
    }
    tx.commit().await
}

/// A job that finished: `job.destroy`, which the delete trigger follows by
/// promoting the next job in its strand or singleton.
pub async fn destroy(pool: &PgPool, id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM delayed_jobs WHERE id = $1").bind(id).execute(pool).await.map(drop)
}

/// `job.reschedule(error)` after `last_error` is set, for a job whose
/// permanent failure is already decided against (`attempts` below
/// `max_attempts` and not expired): back off `attempts^4 + 5` seconds and
/// unlock.
pub async fn retry_later(pool: &PgPool, job: &JobRow, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let attempts = i64::from(job.attempts);
    let run_at = now + TimeDelta::seconds(attempts.pow(4) + 5);
    sqlx::query(
        "UPDATE delayed_jobs SET attempts = $2, last_error = $3, run_at = $4, locked_at = NULL, \
         locked_by = NULL, updated_at = $5 WHERE id = $1",
    )
    .bind(job.id)
    .bind(job.attempts)
    .bind(&job.last_error)
    .bind(run_at)
    .bind(now)
    .execute(pool)
    .await
    .map(drop)
}

/// `fail!`: copy the job, as it is in memory, to `failed_jobs` and delete it,
/// in one transaction. Returns the `failed_jobs` id.
pub async fn fail(pool: &PgPool, job: &JobRow, now: NaiveDateTime) -> Result<i64, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO failed_jobs (priority, attempts, handler, last_error, queue, run_at, locked_at, \
         failed_at, locked_by, created_at, updated_at, tag, max_attempts, strand, shard_id, source, \
         expires_at, strand_order_override, singleton, original_job_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20) \
         RETURNING id",
    )
    .bind(job.priority)
    .bind(job.attempts)
    .bind(&job.handler)
    .bind(&job.last_error)
    .bind(&job.queue)
    .bind(job.run_at)
    .bind(job.locked_at)
    .bind(job.failed_at.unwrap_or(now))
    .bind(&job.locked_by)
    .bind(job.created_at)
    .bind(job.updated_at)
    .bind(&job.tag)
    .bind(job.max_attempts)
    .bind(&job.strand)
    .bind(job.shard_id)
    .bind(&job.source)
    .bind(job.expires_at)
    .bind(job.strand_order_override)
    .bind(&job.singleton)
    .bind(job.id)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM delayed_jobs WHERE id = $1").bind(job.id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(id)
}

/// `Delayed::Job.clear_locks!(worker_name)`: release locks owned by a worker
/// on exit. Never touches `on hold` jobs.
pub async fn clear_locks(pool: &PgPool, worker_name: &str) -> Result<u64, sqlx::Error> {
    if worker_name == "on hold" {
        return Ok(0);
    }
    sqlx::query("UPDATE delayed_jobs SET locked_by = NULL, locked_at = NULL WHERE locked_by = $1")
        .bind(worker_name)
        .execute(pool)
        .await
        .map(|r| r.rows_affected())
}

/// `Delayed::Job.unlock(jobs)`: release locks by row ID.
pub async fn unlock_ids(pool: &PgPool, ids: &[i64]) -> Result<u64, sqlx::Error> {
    if ids.is_empty() {
        return Ok(0);
    }
    sqlx::query("UPDATE delayed_jobs SET locked_at = NULL, locked_by = NULL WHERE id = ANY($1)")
        .bind(ids)
        .execute(pool)
        .await
        .map(|r| r.rows_affected())
}

/// `Delayed::Job#transfer_lock!(from:, to:)`.
pub async fn transfer_lock(
    pool: &PgPool,
    id: i64,
    from: &str,
    to: &str,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let rows = sqlx::query(
        "UPDATE delayed_jobs SET locked_at = $1, locked_by = $2 WHERE id = $3 AND locked_by = $4",
    )
    .bind(now)
    .bind(to)
    .bind(id)
    .bind(from)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(rows == 1)
}

/// `Delayed::Job.unlock_orphaned_prefetched_jobs`.
pub async fn unlock_orphaned_prefetched_jobs(
    pool: &PgPool,
    prefetched_timeout_secs: f64,
    now: NaiveDateTime,
) -> Result<u64, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let acquired: bool = sqlx::query_scalar(
        "SELECT pg_try_advisory_xact_lock(half_md5_as_bigint('Delayed::Job.unlock_orphaned_prefetched_jobs'))",
    )
    .fetch_one(&mut *tx)
    .await?;
    if !acquired {
        tx.commit().await?;
        return Ok(0);
    }
    let horizon = now - TimeDelta::milliseconds((prefetched_timeout_secs * 4.0 * 1000.0) as i64);
    let rows = sqlx::query(
        "UPDATE delayed_jobs SET locked_at = NULL, locked_by = NULL WHERE locked_by LIKE 'prefetch:%' AND locked_at < $1",
    )
    .bind(horizon)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;
    Ok(rows)
}

/// `Delayed::Backend::Base#reschedule(error)` on an existing connection/tx.
/// Used by `unlock_orphaned_jobs`, `reschedule_abandoned_jobs`, and `SystemExit`
/// interruption (`--with-prejudice`).
pub(crate) async fn reschedule_row_on(
    conn: &mut PgConnection,
    env: &crate::worker::Env<'_>,
    row: &JobRow,
    _error: Option<&str>,
) -> Result<crate::worker::Outcome, sqlx::Error> {
    let mut updated = row.clone();
    updated.attempts += 1;
    let now = env.now();
    let max_attempts = updated.max_attempts.unwrap_or(1);
    let expired = updated.expires_at.is_some_and(|t| now >= t);
    if updated.attempts < max_attempts && !expired {
        let attempts = i64::from(updated.attempts);
        let run_at = now + TimeDelta::seconds(attempts.pow(4) + 5);
        sqlx::query(
            "UPDATE delayed_jobs SET attempts = $2, run_at = $3, locked_at = NULL, locked_by = NULL, updated_at = $4 WHERE id = $1",
        )
        .bind(updated.id)
        .bind(updated.attempts)
        .bind(run_at)
        .bind(now)
        .execute(&mut *conn)
        .await?;
        return Ok(crate::worker::Outcome::Retrying);
    }
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO failed_jobs (priority, attempts, handler, last_error, queue, run_at, locked_at, \
         failed_at, locked_by, created_at, updated_at, tag, max_attempts, strand, shard_id, source, \
         expires_at, strand_order_override, singleton, original_job_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20) \
         RETURNING id",
    )
    .bind(updated.priority)
    .bind(updated.attempts)
    .bind(&updated.handler)
    .bind(&updated.last_error)
    .bind(&updated.queue)
    .bind(updated.run_at)
    .bind(updated.locked_at)
    .bind(updated.failed_at.unwrap_or(now))
    .bind(&updated.locked_by)
    .bind(updated.created_at)
    .bind(updated.updated_at)
    .bind(&updated.tag)
    .bind(updated.max_attempts)
    .bind(&updated.strand)
    .bind(updated.shard_id)
    .bind(&updated.source)
    .bind(updated.expires_at)
    .bind(updated.strand_order_override)
    .bind(&updated.singleton)
    .bind(updated.id)
    .fetch_one(&mut *conn)
    .await?;
    sqlx::query("DELETE FROM delayed_jobs WHERE id = $1")
        .bind(updated.id)
        .execute(&mut *conn)
        .await?;
    Ok(crate::worker::Outcome::Failed(id))
}

/// `Delayed::Backend::Base#reschedule(error)` in its own transaction.
pub async fn reschedule_row(
    env: &crate::worker::Env<'_>,
    row: &JobRow,
    error: Option<&str>,
) -> Result<crate::worker::Outcome, sqlx::Error> {
    let mut tx = env.pool.begin().await?;
    let outcome = reschedule_row_on(&mut tx, env, row, error).await?;
    tx.commit().await?;
    Ok(outcome)
}

/// `Delayed::Backend::Base.unlock_orphaned_jobs(pid = nil, name = hostname)`.
///
/// Finds running jobs (`locked_at IS NOT NULL AND locked_by <> 'on hold'`)
/// locked by `{hostname}:{pid}` (or any dead local PID when `pid` is `None`)
/// and reschedules each with `"process died"`.
pub async fn unlock_orphaned_jobs(
    env: &crate::worker::Env<'_>,
    hostname: &str,
    pid: Option<u32>,
    is_alive: impl Fn(u32) -> bool,
) -> Result<usize, sqlx::Error> {
    let prefix = format!("{hostname}:");
    let like = format!(
        "{}:%",
        hostname
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    );
    let mut ignores: Vec<i64> = Vec::new();
    let mut unlocked = 0usize;

    loop {
        let mut q = QueryBuilder::<Postgres>::new("SELECT ");
        q.push(qualified_columns())
            .push(" FROM delayed_jobs WHERE locked_at IS NOT NULL AND locked_by <> 'on hold'");
        if let Some(p) = pid {
            q.push(" AND locked_by = ").push_bind(format!("{hostname}:{p}"));
        } else {
            q.push(" AND locked_by LIKE ").push_bind(like.clone());
        }
        if !ignores.is_empty() {
            q.push(" AND NOT (id = ANY(").push_bind(ignores.clone()).push("))");
        }
        q.push(" ORDER BY locked_at ASC LIMIT 100");
        let batch: Vec<JobRow> = q.build_query_as().fetch_all(env.pool).await?;
        if batch.is_empty() {
            break;
        }
        for job in batch {
            let locked_by = job.locked_by.as_deref().unwrap_or_default();
            let Some(pid_part) = locked_by.strip_prefix(&prefix) else {
                ignores.push(job.id);
                continue;
            };
            let Ok(job_pid) = pid_part.parse::<u32>() else {
                ignores.push(job.id);
                continue;
            };
            if let Some(target) = pid {
                if job_pid != target {
                    ignores.push(job.id);
                    continue;
                }
            } else if is_alive(job_pid) {
                ignores.push(job.id);
                continue;
            }
            reschedule_row(env, &job, Some("process died")).await?;
            unlocked += 1;
        }
    }
    Ok(unlocked)
}

/// Operational flavor matching `Delayed::Backend::ActiveRecord::Job.scope_for_flavor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobFlavor {
    Current,
    Future,
    Failed,
    Strand,
    Tag,
    Running,
}

impl JobFlavor {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "current" => Ok(Self::Current),
            "future" => Ok(Self::Future),
            "failed" => Ok(Self::Failed),
            "strand" => Ok(Self::Strand),
            "tag" => Ok(Self::Tag),
            "running" => Ok(Self::Running),
            other => Err(format!("invalid flavor: {other}")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BulkAction {
    Hold,
    Unhold,
    Destroy,
}

pub const ON_HOLD_LOCKED_BY: &str = "on hold";
pub const ON_HOLD_COUNT: i32 = 50;

fn ser_opt_dt<S: serde::Serializer>(v: &Option<NaiveDateTime>, s: S) -> Result<S::Ok, S::Error> {
    match v {
        Some(dt) => s.serialize_str(&dt.format("%Y-%m-%dT%H:%M:%S%.6fZ").to_string()),
        None => s.serialize_none(),
    }
}

/// Summary row for CLI `list` output.
#[derive(Debug, Clone, serde::Serialize, sqlx::FromRow)]
pub struct JobSummary {
    pub id: i64,
    pub queue: String,
    pub priority: i32,
    pub attempts: i32,
    pub tag: Option<String>,
    pub strand: Option<String>,
    pub singleton: Option<String>,
    pub locked_by: Option<String>,
    #[serde(serialize_with = "ser_opt_dt")]
    pub locked_at: Option<NaiveDateTime>,
    #[serde(serialize_with = "ser_opt_dt")]
    pub run_at: Option<NaiveDateTime>,
    #[serde(serialize_with = "ser_opt_dt")]
    pub failed_at: Option<NaiveDateTime>,
}

/// Fetch a single `delayed_jobs` row by ID.
pub async fn find_row(pool: &PgPool, id: i64) -> Result<Option<JobRow>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {COLUMNS} FROM delayed_jobs WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `Delayed::Job.list_jobs(flavor, limit, offset, query)`.
pub async fn list_jobs(
    pool: &PgPool,
    flavor: JobFlavor,
    limit: i64,
    offset: i64,
    query: Option<&str>,
    now: NaiveDateTime,
) -> Result<Vec<JobSummary>, sqlx::Error> {
    let table = if flavor == JobFlavor::Failed { "failed_jobs" } else { "delayed_jobs" };
    let mut q = QueryBuilder::<Postgres>::new(format!(
        "SELECT id, queue, priority, attempts, tag, strand, singleton, locked_by, locked_at, run_at, failed_at FROM {table} WHERE TRUE"
    ));
    push_flavor_where(&mut q, flavor, query, now);
    match flavor {
        JobFlavor::Future => q.push(" ORDER BY run_at ASC"),
        JobFlavor::Running => q.push(" ORDER BY locked_at ASC"),
        _ => q.push(" ORDER BY id DESC"),
    };
    q.push(" LIMIT ").push_bind(limit).push(" OFFSET ").push_bind(offset);
    q.build_query_as().fetch_all(pool).await
}

/// `Delayed::Job.jobs_count(flavor, query)`.
pub async fn jobs_count(
    pool: &PgPool,
    flavor: JobFlavor,
    query: Option<&str>,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let table = if flavor == JobFlavor::Failed { "failed_jobs" } else { "delayed_jobs" };
    let mut q = QueryBuilder::<Postgres>::new(format!("SELECT COUNT(*) FROM {table} WHERE TRUE"));
    push_flavor_where(&mut q, flavor, query, now);
    q.build_query_scalar().fetch_one(pool).await
}

/// `Delayed::Job.tag_counts(flavor, limit, offset)` where `current_only` selects
/// `:current` vs `:all`.
pub async fn tag_counts(
    pool: &PgPool,
    current_only: bool,
    limit: i64,
    offset: i64,
    now: NaiveDateTime,
) -> Result<Vec<(Option<String>, i64)>, sqlx::Error> {
    let mut q = QueryBuilder::<Postgres>::new("SELECT tag, COUNT(*) AS cnt FROM delayed_jobs");
    if current_only {
        q.push(" WHERE run_at <= ").push_bind(now);
    }
    q.push(" GROUP BY tag ORDER BY COUNT(tag) DESC LIMIT ")
        .push_bind(limit)
        .push(" OFFSET ")
        .push_bind(offset);
    q.build_query_as().fetch_all(pool).await
}

fn push_flavor_where<'a>(
    q: &mut QueryBuilder<'a, Postgres>,
    flavor: JobFlavor,
    query: Option<&'a str>,
    now: NaiveDateTime,
) {
    match flavor {
        JobFlavor::Current => {
            q.push(" AND run_at <= ").push_bind(now);
            let queue = query.filter(|s| !s.is_empty()).unwrap_or(crate::ruby::CANVAS_QUEUE);
            q.push(" AND queue = ").push_bind(queue.to_string());
        }
        JobFlavor::Future => {
            q.push(" AND run_at > ").push_bind(now);
            let queue = query.filter(|s| !s.is_empty()).unwrap_or(crate::ruby::CANVAS_QUEUE);
            q.push(" AND queue = ").push_bind(queue.to_string());
        }
        JobFlavor::Failed => {}
        JobFlavor::Strand => {
            q.push(" AND strand = ").push_bind(query.unwrap_or_default().to_string());
        }
        JobFlavor::Tag => {
            q.push(" AND tag = ").push_bind(query.unwrap_or_default().to_string());
        }
        JobFlavor::Running => {
            q.push(" AND locked_at IS NOT NULL AND locked_by <> 'on hold'");
        }
    }
}

/// `Delayed::Job.bulk_update(action, opts)` by IDs or flavor.
pub async fn bulk_update(
    pool: &PgPool,
    action: BulkAction,
    ids: Option<&[i64]>,
    flavor: Option<JobFlavor>,
    query: Option<&str>,
    now: NaiveDateTime,
) -> Result<u64, String> {
    if flavor == Some(JobFlavor::Failed) && action != BulkAction::Destroy {
        return Err(format!("Can't {action:?} failed jobs"));
    }
    let table = if flavor == Some(JobFlavor::Failed) { "failed_jobs" } else { "delayed_jobs" };
    let mut q = match action {
        BulkAction::Hold => {
            let mut qb = QueryBuilder::<Postgres>::new(
                "UPDATE delayed_jobs SET locked_by = 'on hold', locked_at = ",
            );
            qb.push_bind(now)
                .push(", attempts = ")
                .push_bind(ON_HOLD_COUNT)
                .push(" WHERE locked_by IS NULL");
            qb
        }
        BulkAction::Unhold => {
            let mut qb = QueryBuilder::<Postgres>::new(
                "UPDATE delayed_jobs SET locked_by = NULL, locked_at = NULL, attempts = 0, run_at = CASE WHEN run_at > ",
            );
            qb.push_bind(now)
                .push(" THEN run_at ELSE ")
                .push_bind(now)
                .push(" END, failed_at = NULL WHERE locked_by = 'on hold'");
            qb
        }
        BulkAction::Destroy => {
            let mut qb = QueryBuilder::<Postgres>::new(format!("DELETE FROM {table} WHERE TRUE"));
            if flavor != Some(JobFlavor::Failed) {
                qb.push(" AND (locked_by IS NULL OR locked_by = 'on hold')");
            }
            qb
        }
    };
    if let Some(ids) = ids {
        if ids.is_empty() {
            return Ok(0);
        }
        q.push(" AND id = ANY(").push_bind(ids.to_vec()).push(")");
    } else if let Some(fl) = flavor {
        push_flavor_where(&mut q, fl, query, now);
    } else {
        return Ok(0);
    }
    q.build()
        .execute(pool)
        .await
        .map(|r| r.rows_affected())
        .map_err(|e| e.to_string())
}

/// `Delayed::Job::Failed#requeue!`: re-insert a failed job into `delayed_jobs`
/// and record `requeued_job_id` on the `failed_jobs` row.
pub async fn requeue_failed(pool: &PgPool, failed_id: i64, now: NaiveDateTime) -> Result<Option<i64>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let row: Option<(
        i32,
        Option<String>,
        String,
        Option<NaiveDateTime>,
        Option<String>,
        Option<i32>,
        Option<String>,
        Option<i64>,
        Option<String>,
        Option<NaiveDateTime>,
        i32,
        Option<String>,
    )> = sqlx::query_as(
        "SELECT priority, handler, queue, run_at, tag, max_attempts, strand, shard_id, source,
                expires_at, strand_order_override, singleton
           FROM failed_jobs WHERE id = $1",
    )
    .bind(failed_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((
        priority,
        handler,
        queue_name,
        run_at,
        tag,
        max_attempts,
        strand,
        shard_id,
        source,
        expires_at,
        strand_order_override,
        singleton,
    )) = row
    else {
        tx.commit().await?;
        return Ok(None);
    };
    if let Some(ref s) = strand {
        sqlx::query("SELECT pg_advisory_xact_lock(half_md5_as_bigint($1))")
            .bind(s)
            .execute(&mut *tx)
            .await?;
    }
    let new_id: i64 = sqlx::query_scalar(
        "INSERT INTO delayed_jobs (priority, attempts, handler, queue, run_at, created_at, updated_at,
                tag, max_attempts, strand, shard_id, source, expires_at, strand_order_override, singleton)
         VALUES ($1, 0, $2, $3, $4, $5, $5, $6, $7, $8, $9, $10, $11, $12, $13)
         RETURNING id",
    )
    .bind(priority)
    .bind(handler)
    .bind(queue_name)
    .bind(run_at.unwrap_or(now))
    .bind(now)
    .bind(tag)
    .bind(max_attempts)
    .bind(strand)
    .bind(shard_id)
    .bind(source)
    .bind(expires_at)
    .bind(strand_order_override)
    .bind(singleton)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query("UPDATE failed_jobs SET requeued_job_id = $1, updated_at = $2 WHERE id = $3")
        .bind(new_id)
        .bind(now)
        .bind(failed_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Some(new_id))
}

#[cfg(test)]
mod tests {
    use super::ruby_to_i;

    #[test]
    fn to_i_like_ruby() {
        assert_eq!(ruby_to_i("4"), 4);
        assert_eq!(ruby_to_i(" 3x"), 3);
        assert_eq!(ruby_to_i("abc"), 0);
        assert_eq!(ruby_to_i("-2"), -2);
    }
}
