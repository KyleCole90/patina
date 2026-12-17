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
    claim_filtered(pool, names, queue, min_priority, max_priority, now, None, false).await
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
    claim_filtered(pool, names, queue, min_priority, max_priority, now, Some(&tags), true).await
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
    claim_filtered(pool, names, queue, min_priority, max_priority, now, None, true).await
}

async fn claim_filtered(
    pool: &PgPool,
    names: &[&str],
    queue: &str,
    min_priority: i32,
    max_priority: i32,
    now: NaiveDateTime,
    tags: Option<&[&str]>,
    check_shards: bool,
) -> Result<Vec<(String, JobRow)>, sqlx::Error> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let batches = if tags.is_some() {
        let handlers: Vec<_> = crate::registry::tags().collect();
        crate::registry::batch::eligible(pool, queue, now, &handlers).await?
    } else {
        Vec::new()
    };
    loop {
        let mut q = QueryBuilder::<Postgres>::new(
            "WITH limited_jobs AS (SELECT id, ROW_NUMBER() OVER () AS row_number FROM (SELECT delayed_jobs.* \
             FROM delayed_jobs WHERE (run_at<=",
        );
        q.push_bind(now)
            .push(" AND locked_at IS NULL AND next_in_strand=true) AND delayed_jobs.priority BETWEEN ")
            .push_bind(min_priority)
            .push(" AND ")
            .push_bind(max_priority)
            .push(" AND delayed_jobs.queue = ")
            .push_bind(queue.to_string());
        if let Some(tags) = tags {
            q.push(" AND (tag = ANY(")
                .push_bind(tags.to_vec())
                .push(") OR (tag='Delayed::Batch.serial' AND id=ANY(")
                .push_bind(&batches)
                .push(")))");
        }
        if check_shards {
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
        q.push(" ORDER BY delayed_jobs.priority ASC, delayed_jobs.run_at ASC, delayed_jobs.id ASC LIMIT ")
            .push_bind(names.len() as i64)
            .push(" FOR UPDATE SKIP LOCKED) subquery) UPDATE delayed_jobs SET locked_by = CASE row_number ");
        for (i, name) in names.iter().enumerate() {
            q.push(format_args!("WHEN {} THEN ", i + 1)).push_bind(name.to_string()).push(" ");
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
