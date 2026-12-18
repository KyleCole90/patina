//! Postgres rows and queries for the `sis-jobs` route group:
//! `Progress` context lookups, `delayed_jobs` / `failed_jobs` (jobs v1 & v2),
//! `sis_batches` / `sis_batch_errors` / `sis_batch_roll_back_data`, and
//! `sis_api` (`sis_assignments`).

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool, Postgres, QueryBuilder};

// ---------------------------------------------------------------------------
// Progress context lookups
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct PolyContext {
    pub context_type: Option<String>,
    pub context_id: Option<i64>,
}

#[derive(Clone, Debug, FromRow)]
pub struct ContentExportRow {
    pub context_type: Option<String>,
    pub context_id: Option<i64>,
    pub export_type: Option<String>,
    pub user_id: Option<i64>,
}

#[derive(Clone, Debug, FromRow)]
pub struct GroupCategoryRow {
    pub context_type: Option<String>,
    pub context_id: Option<i64>,
    pub non_collaborative: bool,
}

#[derive(Clone, Debug, FromRow)]
pub struct EpubExportRow {
    pub course_id: Option<i64>,
    pub user_id: Option<i64>,
}

pub async fn content_migration_context(pool: &PgPool, id: i64) -> Result<Option<PolyContext>, sqlx::Error> {
    sqlx::query_as("SELECT context_type, context_id FROM content_migrations WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn content_export_row(pool: &PgPool, id: i64) -> Result<Option<ContentExportRow>, sqlx::Error> {
    sqlx::query_as("SELECT context_type, context_id, export_type, user_id FROM content_exports WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn user_has_content_share(pool: &PgPool, user_id: i64, content_export_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM content_shares WHERE user_id = $1 AND content_export_id = $2)",
    )
    .bind(user_id)
    .bind(content_export_id)
    .fetch_one(pool)
    .await
}

pub async fn course_pace_course_id(pool: &PgPool, id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT course_id FROM course_paces WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn group_category_row(pool: &PgPool, id: i64) -> Result<Option<GroupCategoryRow>, sqlx::Error> {
    sqlx::query_as("SELECT context_type, context_id, non_collaborative FROM group_categories WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn course_report_user_id(pool: &PgPool, id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT user_id FROM course_reports WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn epub_export_row(pool: &PgPool, id: i64) -> Result<Option<EpubExportRow>, sqlx::Error> {
    sqlx::query_as("SELECT course_id, user_id FROM epub_exports WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn external_tool_context(pool: &PgPool, id: i64) -> Result<Option<PolyContext>, sqlx::Error> {
    sqlx::query_as("SELECT context_type, context_id FROM context_external_tools WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn sis_batch_account_id(pool: &PgPool, id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT account_id FROM sis_batches WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn assignment_course_id(pool: &PgPool, id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT context_id FROM assignments WHERE id = $1 AND context_type = 'Course'")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn submission_course_and_assignment(pool: &PgPool, id: i64) -> Result<Option<(i64, i64)>, sqlx::Error> {
    sqlx::query_as("SELECT course_id, assignment_id FROM submissions WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

// ---------------------------------------------------------------------------
// Delayed::Job and Delayed::Job::Failed (Jobs v1 & v2)
// ---------------------------------------------------------------------------

pub const ON_HOLD_LOCKED_BY: &str = "on hold";
pub const ON_HOLD_COUNT: i32 = 50;
pub const DEFAULT_QUEUE: &str = "canvas_queue";

#[derive(Clone, Debug, FromRow)]
pub struct DelayedJobRow {
    pub id: i64,
    pub priority: Option<i32>,
    pub attempts: Option<i32>,
    pub handler: Option<String>,
    pub last_error: Option<String>,
    pub queue: String,
    pub run_at: NaiveDateTime,
    pub locked_at: Option<NaiveDateTime>,
    pub failed_at: Option<NaiveDateTime>,
    pub locked_by: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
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

#[derive(Clone, Debug, FromRow)]
pub struct FailedJobRow {
    pub id: i64,
    pub priority: Option<i32>,
    pub attempts: Option<i32>,
    pub handler: Option<String>,
    pub last_error: Option<String>,
    pub queue: Option<String>,
    pub run_at: Option<NaiveDateTime>,
    pub locked_at: Option<NaiveDateTime>,
    pub failed_at: Option<NaiveDateTime>,
    pub locked_by: Option<String>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub tag: Option<String>,
    pub max_attempts: Option<i32>,
    pub strand: Option<String>,
    pub shard_id: Option<i64>,
    pub original_job_id: Option<i64>,
    pub source: Option<String>,
    pub expires_at: Option<NaiveDateTime>,
    pub strand_order_override: i32,
    pub singleton: Option<String>,
    pub requeued_job_id: Option<i64>,
}

const JOB_COLS: &str = "id, priority, attempts, handler, last_error, queue, run_at, locked_at, \
    failed_at, locked_by, created_at, updated_at, tag, max_attempts, strand, next_in_strand, \
    shard_id, source, max_concurrent, expires_at, strand_order_override, singleton";

const FAILED_COLS: &str = "id, priority, attempts, handler, last_error, queue, run_at, locked_at, \
    failed_at, locked_by, created_at, updated_at, tag, max_attempts, strand, shard_id, \
    original_job_id, source, expires_at, strand_order_override, singleton, requeued_job_id";

pub async fn running_jobs(pool: &PgPool) -> Result<Vec<DelayedJobRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {JOB_COLS} FROM delayed_jobs WHERE locked_at IS NOT NULL AND locked_by <> 'on hold' ORDER BY locked_at ASC"
    ))
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct TagCountRow {
    pub tag: Option<String>,
    pub count: i64,
}

pub async fn tag_counts(
    pool: &PgPool,
    current_only: bool,
    now: NaiveDateTime,
    limit: i64,
) -> Result<Vec<TagCountRow>, sqlx::Error> {
    if current_only {
        sqlx::query_as(
            "SELECT tag, COUNT(*)::bigint AS count FROM delayed_jobs \
             WHERE run_at <= $1 GROUP BY tag ORDER BY COUNT(tag) DESC LIMIT $2",
        )
        .bind(now)
        .bind(limit)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT tag, COUNT(*)::bigint AS count FROM delayed_jobs \
             GROUP BY tag ORDER BY COUNT(tag) DESC LIMIT $1",
        )
        .bind(limit)
        .fetch_all(pool)
        .await
    }
}

pub async fn find_job(pool: &PgPool, id: i64) -> Result<Option<DelayedJobRow>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {JOB_COLS} FROM delayed_jobs WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn find_failed_job(pool: &PgPool, id: i64) -> Result<Option<FailedJobRow>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {FAILED_COLS} FROM failed_jobs WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum V1Flavor {
    Current,
    Future,
    Failed,
    Strand,
    Tag,
}

pub async fn v1_list_jobs(
    pool: &PgPool,
    flavor: V1Flavor,
    query: Option<&str>,
    now: NaiveDateTime,
    limit: i64,
    offset: i64,
) -> Result<Vec<DelayedJobRow>, sqlx::Error> {
    let mut qb = QueryBuilder::<Postgres>::new(format!("SELECT {JOB_COLS} FROM delayed_jobs WHERE "));
    match flavor {
        V1Flavor::Current => {
            qb.push("run_at <= ").push_bind(now).push(" AND queue = ").push_bind(DEFAULT_QUEUE);
        }
        V1Flavor::Future => {
            qb.push("run_at > ").push_bind(now).push(" AND queue = ").push_bind(DEFAULT_QUEUE);
        }
        V1Flavor::Strand => {
            qb.push("strand = ").push_bind(query.unwrap_or(""));
        }
        V1Flavor::Tag => {
            qb.push("tag = ").push_bind(query.unwrap_or(""));
        }
        V1Flavor::Failed => unreachable!("use v1_list_failed_jobs"),
    }
    if flavor == V1Flavor::Future {
        qb.push(" ORDER BY run_at ASC");
    } else {
        qb.push(" ORDER BY id DESC");
    }
    qb.push(" LIMIT ").push_bind(limit).push(" OFFSET ").push_bind(offset);
    qb.build_query_as().fetch_all(pool).await
}

pub async fn v1_list_failed_jobs(pool: &PgPool, limit: i64, offset: i64) -> Result<Vec<FailedJobRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {FAILED_COLS} FROM failed_jobs ORDER BY id DESC LIMIT $1 OFFSET $2"
    ))
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
}

pub async fn v1_jobs_count(
    pool: &PgPool,
    flavor: V1Flavor,
    query: Option<&str>,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    match flavor {
        V1Flavor::Current => {
            sqlx::query_scalar("SELECT COUNT(*)::bigint FROM delayed_jobs WHERE run_at <= $1 AND queue = $2")
                .bind(now)
                .bind(DEFAULT_QUEUE)
                .fetch_one(pool)
                .await
        }
        V1Flavor::Future => {
            sqlx::query_scalar("SELECT COUNT(*)::bigint FROM delayed_jobs WHERE run_at > $1 AND queue = $2")
                .bind(now)
                .bind(DEFAULT_QUEUE)
                .fetch_one(pool)
                .await
        }
        V1Flavor::Failed => {
            sqlx::query_scalar("SELECT COUNT(*)::bigint FROM failed_jobs")
                .fetch_one(pool)
                .await
        }
        V1Flavor::Strand => {
            sqlx::query_scalar("SELECT COUNT(*)::bigint FROM delayed_jobs WHERE strand = $1")
                .bind(query.unwrap_or(""))
                .fetch_one(pool)
                .await
        }
        V1Flavor::Tag => {
            sqlx::query_scalar("SELECT COUNT(*)::bigint FROM delayed_jobs WHERE tag = $1")
                .bind(query.unwrap_or(""))
                .fetch_one(pool)
                .await
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BulkAction {
    Hold,
    Unhold,
    Destroy,
}

pub enum BulkTarget<'a> {
    Ids { ids: &'a [i64], failed: bool },
    Flavor { flavor: V1Flavor, query: Option<&'a str> },
}

pub async fn bulk_update(
    pool: &PgPool,
    action: BulkAction,
    target: BulkTarget<'_>,
    now: NaiveDateTime,
) -> Result<u64, sqlx::Error> {
    let is_failed = matches!(
        target,
        BulkTarget::Ids { failed: true, .. } | BulkTarget::Flavor { flavor: V1Flavor::Failed, .. }
    );
    if is_failed && action != BulkAction::Destroy {
        return Ok(0);
    }
    let mut qb = match action {
        BulkAction::Hold => {
            let mut q = QueryBuilder::<Postgres>::new("UPDATE delayed_jobs SET locked_by = ");
            q.push_bind(ON_HOLD_LOCKED_BY)
                .push(", locked_at = ")
                .push_bind(now)
                .push(", attempts = ")
                .push_bind(ON_HOLD_COUNT)
                .push(" WHERE locked_by IS NULL AND ");
            q
        }
        BulkAction::Unhold => {
            let mut q = QueryBuilder::<Postgres>::new(
                "UPDATE delayed_jobs SET locked_by = NULL, locked_at = NULL, attempts = 0, \
                 run_at = (CASE WHEN run_at > ",
            );
            q.push_bind(now)
                .push(" THEN run_at ELSE ")
                .push_bind(now)
                .push(" END), failed_at = NULL WHERE locked_by = ")
                .push_bind(ON_HOLD_LOCKED_BY)
                .push(" AND ");
            q
        }
        BulkAction::Destroy => {
            if is_failed {
                QueryBuilder::<Postgres>::new("DELETE FROM failed_jobs WHERE ")
            } else {
                let mut q = QueryBuilder::<Postgres>::new(
                    "DELETE FROM delayed_jobs WHERE (locked_by IS NULL OR locked_by = ",
                );
                q.push_bind(ON_HOLD_LOCKED_BY).push(") AND ");
                q
            }
        }
    };

    match target {
        BulkTarget::Ids { ids, .. } => {
            qb.push("id = ANY(").push_bind(ids.to_vec()).push(")");
        }
        BulkTarget::Flavor { flavor, query } => match flavor {
            V1Flavor::Current => {
                let queue = query.filter(|s| !s.is_empty()).unwrap_or(DEFAULT_QUEUE);
                qb.push("run_at <= ").push_bind(now).push(" AND queue = ").push_bind(queue);
            }
            V1Flavor::Future => {
                let queue = query.filter(|s| !s.is_empty()).unwrap_or(DEFAULT_QUEUE);
                qb.push("run_at > ").push_bind(now).push(" AND queue = ").push_bind(queue);
            }
            V1Flavor::Failed => {
                qb.push("TRUE");
            }
            V1Flavor::Strand => {
                qb.push("strand = ").push_bind(query.unwrap_or(""));
            }
            V1Flavor::Tag => {
                qb.push("tag = ").push_bind(query.unwrap_or(""));
            }
        },
    }

    Ok(qb.build().execute(pool).await?.rows_affected())
}

// ---------------------------------------------------------------------------
// Jobs V2 queries
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bucket {
    Queued,
    Running,
    Future,
    Failed,
}

impl Bucket {
    pub fn parse(s: &str) -> Option<Bucket> {
        match s {
            "queued" => Some(Bucket::Queued),
            "running" => Some(Bucket::Running),
            "future" => Some(Bucket::Future),
            "failed" => Some(Bucket::Failed),
            _ => None,
        }
    }

    fn table(self) -> &'static str {
        match self {
            Bucket::Failed => "failed_jobs",
            _ => "delayed_jobs",
        }
    }

    fn date_col(self) -> &'static str {
        match self {
            Bucket::Failed => "failed_at",
            Bucket::Running => "locked_at",
            Bucket::Queued | Bucket::Future => "run_at",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupBy {
    Tag,
    Strand,
    Singleton,
}

impl GroupBy {
    pub fn parse(s: &str) -> Option<GroupBy> {
        match s {
            "tag" => Some(GroupBy::Tag),
            "strand" => Some(GroupBy::Strand),
            "singleton" => Some(GroupBy::Singleton),
            _ => None,
        }
    }

    pub fn col(self) -> &'static str {
        match self {
            GroupBy::Tag => "tag",
            GroupBy::Strand => "strand",
            GroupBy::Singleton => "singleton",
        }
    }
}

#[derive(Clone, Debug)]
pub struct V2Scope {
    pub bucket: Bucket,
    pub now: NaiveDateTime,
    pub start_date: Option<NaiveDateTime>,
    pub end_date: Option<NaiveDateTime>,
    pub shard_ids: Option<Vec<i64>>,
    pub account_id: Option<i64>,
}

/// Preserve the query on error for the cursor in PG::Error#message.
pub type V2QueryError = (sqlx::Error, String);

fn push_v2_where(qb: &mut QueryBuilder<'_, Postgres>, scope: &V2Scope) {
    // ActiveRecord quotes its hash predicates and groups SQL fragments.
    // Preserve this spelling for the SQL excerpt libpq puts in errors.
    match scope.bucket {
        Bucket::Queued => {
            qb.push("(run_at <= now() AND (locked_by IS NULL OR locked_by = 'on hold'))");
        }
        Bucket::Running => {
            qb.push("(locked_at IS NOT NULL AND locked_by<>'on hold')");
        }
        Bucket::Future => {
            qb.push(format!("(run_at>'{}')", scope.now.format("%Y-%m-%d %H:%M:%S%.f")));
        }
        Bucket::Failed if scope.account_id.is_some() => {
            qb.push(r#""failed_jobs"."account_id" = "#).push_bind(scope.account_id);
        }
        Bucket::Failed => {
            qb.push("TRUE");
        }
    }
    if let Some(s) = scope.start_date {
        qb.push(" AND ").push(scope.bucket.date_col()).push(" >= ").push_bind(s);
    }
    if let Some(e) = scope.end_date {
        qb.push(" AND ").push(scope.bucket.date_col()).push(" <= ").push_bind(e);
    }
    if let Some(id) = scope.account_id.filter(|_| scope.bucket != Bucket::Failed) {
        qb.push(r#" AND "delayed_jobs"."account_id" = "#).push_bind(id);
    }
    if let Some(shards) = &scope.shard_ids {
        qb.push(" AND shard_id = ANY(").push_bind(shards.clone()).push(")");
    }
}

pub async fn cluster_shard_ids_for_shard(pool: &PgPool, shard_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM switchman_shards \
         WHERE database_server_id = (SELECT database_server_id FROM switchman_shards WHERE id = $1)",
    )
    .bind(shard_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct GroupedInfoRow {
    pub count: i64,
    pub group_val: String,
    pub agg_time: Option<NaiveDateTime>,
}

pub async fn v2_grouped_info_count(
    pool: &PgPool,
    scope: &V2Scope,
    group: GroupBy,
) -> Result<i64, V2QueryError> {
    let col = group.col();
    let mut qb = QueryBuilder::<Postgres>::new(format!(
        "SELECT COUNT(DISTINCT {col})::bigint FROM {} WHERE ",
        scope.bucket.table()
    ));
    push_v2_where(&mut qb, scope);
    qb.push(" AND ").push(col).push(" IS NOT NULL");
    if group == GroupBy::Singleton {
        qb.push(" AND (locked_by IS NULL OR locked_by IS NOT NULL)");
    }
    qb.build_query_scalar().fetch_one(pool).await.map_err(|e| (e, qb.sql().to_owned()))
}

pub async fn v2_grouped_info(
    pool: &PgPool,
    scope: &V2Scope,
    group: GroupBy,
    order: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<GroupedInfoRow>, sqlx::Error> {
    let col = group.col();
    let agg = match scope.bucket {
        Bucket::Queued => "MIN(run_at)",
        Bucket::Running => "MIN(locked_at)",
        Bucket::Future => "MIN(run_at)",
        Bucket::Failed => "MAX(failed_at)",
    };
    let mut qb = QueryBuilder::<Postgres>::new(format!(
        "SELECT COUNT(*)::bigint AS count, {col} AS group_val, {agg} AS agg_time FROM {} WHERE ",
        scope.bucket.table()
    ));
    push_v2_where(&mut qb, scope);
    qb.push(" AND ").push(col).push(" IS NOT NULL");
    if group == GroupBy::Singleton {
        qb.push(" AND (locked_by IS NULL OR locked_by IS NOT NULL)");
    }
    qb.push(" GROUP BY ").push(col).push(" ORDER BY ");
    match order {
        Some("tag") => qb.push("LOWER(tag) ASC"),
        Some("strand") => qb.push("LOWER(strand) ASC"),
        Some("singleton") => qb.push("LOWER(singleton) ASC"),
        Some("count") => qb.push("count DESC"),
        Some("group") => qb.push(format!("LOWER({col}) ASC")),
        _ => match scope.bucket {
            Bucket::Queued | Bucket::Running | Bucket::Future => qb.push("agg_time ASC"),
            Bucket::Failed => qb.push("agg_time DESC"),
        },
    };
    qb.push(" LIMIT ").push_bind(limit).push(" OFFSET ").push_bind(offset);
    qb.build_query_as().fetch_all(pool).await
}

pub async fn v2_group_statuses(
    pool: &PgPool,
    group: GroupBy,
    values: &[String],
) -> Result<Vec<(String, bool)>, sqlx::Error> {
    if values.is_empty() {
        return Ok(vec![]);
    }
    let rows: Vec<(String, Option<bool>)> = match group {
        GroupBy::Strand => {
            sqlx::query_as(
                "SELECT strand, BOOL_OR(next_in_strand) FROM delayed_jobs \
                 WHERE strand = ANY($1) GROUP BY strand",
            )
            .bind(values)
            .fetch_all(pool)
            .await?
        }
        GroupBy::Singleton => {
            sqlx::query_as(
                "SELECT singleton, BOOL_OR(next_in_strand) FROM delayed_jobs \
                 WHERE strand IS NULL AND singleton = ANY($1) GROUP BY singleton",
            )
            .bind(values)
            .fetch_all(pool)
            .await?
        }
        GroupBy::Tag => return Ok(vec![]),
    };
    // `orphaned` = `!BOOL_OR(next_in_strand)`
    Ok(rows.into_iter().map(|(k, b)| (k, !b.unwrap_or(false))).collect())
}

#[derive(Clone, Debug, Default)]
pub struct V2ListFilter {
    pub account_id: Option<i64>,
    pub tag: Option<String>,
    pub strand: Option<String>,
    pub singleton: Option<String>,
    pub shard_id: Option<i64>,
}

fn push_v2_list_filters(qb: &mut QueryBuilder<'_, Postgres>, filter: &V2ListFilter, bucket: Bucket) {
    if let Some(id) = filter.account_id {
        qb.push(r#" AND ""#).push(bucket.table()).push(r#""."account_id" = "#).push_bind(id);
    }
    if let Some(v) = &filter.tag {
        qb.push(" AND tag = ").push_bind(v.clone());
    }
    if let Some(v) = &filter.strand {
        qb.push(" AND strand = ").push_bind(v.clone());
    }
    if let Some(v) = &filter.singleton {
        qb.push(" AND singleton = ").push_bind(v.clone());
        qb.push(" AND (locked_by IS NULL OR locked_by IS NOT NULL)");
    }
    if let Some(v) = filter.shard_id {
        qb.push(" AND shard_id = ").push_bind(v);
    }
}

fn push_v2_list_order(qb: &mut QueryBuilder<'_, Postgres>, bucket: Bucket, order: Option<&str>) {
    qb.push(" ORDER BY ");
    match order {
        Some("strand_singleton") => qb.push("LOWER(strand) ASC, LOWER(singleton) ASC"),
        Some("tag") => qb.push("LOWER(tag) ASC"),
        Some("id") => qb.push("id DESC"),
        _ => match bucket {
            Bucket::Queued | Bucket::Future => qb.push("run_at ASC"),
            Bucket::Running => qb.push("locked_at ASC"),
            Bucket::Failed => qb.push("failed_at DESC"),
        },
    };
}

pub async fn v2_list_count(pool: &PgPool, scope: &V2Scope, filter: &V2ListFilter) -> Result<i64, V2QueryError> {
    let mut qb = QueryBuilder::<Postgres>::new(format!(
        r#"SELECT COUNT(*) FROM "public"."{}" WHERE "#,
        scope.bucket.table()
    ));
    push_v2_where(&mut qb, scope);
    push_v2_list_filters(&mut qb, filter, scope.bucket);
    qb.build_query_scalar().fetch_one(pool).await.map_err(|e| (e, qb.sql().to_owned()))
}

pub async fn v2_list_jobs(
    pool: &PgPool,
    scope: &V2Scope,
    filter: &V2ListFilter,
    order: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<DelayedJobRow>, sqlx::Error> {
    let mut qb = QueryBuilder::<Postgres>::new(format!("SELECT {JOB_COLS} FROM delayed_jobs WHERE "));
    push_v2_where(&mut qb, scope);
    push_v2_list_filters(&mut qb, filter, scope.bucket);
    push_v2_list_order(&mut qb, scope.bucket, order);
    qb.push(" LIMIT ").push_bind(limit).push(" OFFSET ").push_bind(offset);
    qb.build_query_as().fetch_all(pool).await
}

pub async fn v2_list_failed_jobs(
    pool: &PgPool,
    scope: &V2Scope,
    filter: &V2ListFilter,
    order: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<FailedJobRow>, sqlx::Error> {
    let mut qb = QueryBuilder::<Postgres>::new(format!("SELECT {FAILED_COLS} FROM failed_jobs WHERE "));
    push_v2_where(&mut qb, scope);
    push_v2_list_filters(&mut qb, filter, scope.bucket);
    push_v2_list_order(&mut qb, scope.bucket, order);
    qb.push(" LIMIT ").push_bind(limit).push(" OFFSET ").push_bind(offset);
    qb.build_query_as().fetch_all(pool).await
}

/// `ActiveRecord::Base.wildcard_pattern`.
pub fn wildcard_pattern(value: &str, case_sensitive: bool, right_only: bool) -> String {
    let base = if case_sensitive {
        value.to_string()
    } else {
        value.to_lowercase()
    };
    let escaped = base.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
    if right_only {
        format!("{escaped}%")
    } else {
        format!("%{escaped}%")
    }
}

pub async fn v2_search(
    pool: &PgPool,
    scope: &V2Scope,
    group: GroupBy,
    term: &str,
    limit: i64,
) -> Result<Vec<(Option<String>, i64)>, V2QueryError> {
    let col = group.col();
    let pat = wildcard_pattern(term, false, false);
    let mut qb = QueryBuilder::<Postgres>::new(format!(
        "SELECT {col}, COUNT(id)::bigint AS count_id FROM {} WHERE ",
        scope.bucket.table()
    ));
    push_v2_where(&mut qb, scope);
    qb.push(format!(" AND (LOWER({col}) LIKE "))
        .push_bind(pat)
        .push(format!(") GROUP BY {col} ORDER BY count_id DESC, {col} ASC LIMIT "))
        .push_bind(limit);
    qb.build_query_as().fetch_all(pool).await.map_err(|e| (e, qb.sql().to_owned()))
}

pub async fn v2_lookup(pool: &PgPool, id: i64) -> Result<(Vec<DelayedJobRow>, Vec<FailedJobRow>), sqlx::Error> {
    let active = sqlx::query_as(&format!("SELECT {JOB_COLS} FROM delayed_jobs WHERE id = $1"))
        .bind(id)
        .fetch_all(pool)
        .await?;
    let failed = sqlx::query_as(&format!(
        "SELECT {FAILED_COLS} FROM failed_jobs WHERE id = $1 OR original_job_id = $1 ORDER BY id ASC"
    ))
    .bind(id)
    .fetch_all(pool)
    .await?;
    Ok((active, failed))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnblockResult {
    Blocked,
    NotFound,
    Unblocked(u64),
}

async fn strand_blocked_by_migrator(tx: &mut sqlx::PgConnection, strand: &str) -> Result<bool, sqlx::Error> {
    let blocker: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM delayed_jobs WHERE strand = $1 AND source = 'JobsMigrator::StrandBlocker') \
         OR EXISTS (SELECT 1 FROM switchman_shards WHERE (block_stranded = true OR jobs_held = true) \
                    AND id IN (SELECT DISTINCT shard_id FROM delayed_jobs WHERE strand = $1 AND shard_id IS NOT NULL))",
    )
    .bind(strand)
    .fetch_one(tx)
    .await?;
    Ok(blocker)
}

async fn singleton_blocked_by_migrator(tx: &mut sqlx::PgConnection, singleton: &str) -> Result<bool, sqlx::Error> {
    let blocker: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM delayed_jobs WHERE strand IS NULL AND singleton = $1 AND source = 'JobsMigrator::StrandBlocker') \
         OR EXISTS (SELECT 1 FROM switchman_shards WHERE (block_stranded = true OR jobs_held = true) \
                    AND id IN (SELECT DISTINCT shard_id FROM delayed_jobs WHERE strand IS NULL AND singleton = $1 AND shard_id IS NOT NULL))",
    )
    .bind(singleton)
    .fetch_one(tx)
    .await?;
    Ok(blocker)
}

async fn unblock_strand_in_tx(
    tx: &mut sqlx::PgConnection,
    strand: &str,
    new_parallelism: Option<i32>,
) -> Result<UnblockResult, sqlx::Error> {
    if strand_blocked_by_migrator(&mut *tx, strand).await? {
        return Ok(UnblockResult::Blocked);
    }
    sqlx::query("SELECT pg_advisory_xact_lock(half_md5_as_bigint($1))")
        .bind(format!("strand:{strand}"))
        .execute(&mut *tx)
        .await?;
    let target = match new_parallelism {
        Some(n) => Some(n),
        None => sqlx::query_scalar("SELECT MAX(max_concurrent) FROM delayed_jobs WHERE strand = $1")
            .bind(strand)
            .fetch_one(&mut *tx)
            .await?,
    };
    let Some(parallelism) = target else {
        return Ok(UnblockResult::NotFound);
    };
    let current: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM delayed_jobs WHERE strand = $1 AND next_in_strand = true",
    )
    .bind(strand)
    .fetch_one(&mut *tx)
    .await?;
    let needed = i64::from(parallelism) - current;
    if needed <= 0 {
        return Ok(UnblockResult::Unblocked(0));
    }
    let updated = sqlx::query(
        "UPDATE delayed_jobs SET next_in_strand = true \
         WHERE id IN (SELECT id FROM delayed_jobs \
                      WHERE strand = $1 AND next_in_strand = false AND locked_by IS NULL AND singleton IS NULL \
                      ORDER BY strand_order_override ASC, id ASC LIMIT $2)",
    )
    .bind(strand)
    .bind(needed)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    Ok(UnblockResult::Unblocked(updated))
}

pub async fn unblock_strand(pool: &PgPool, strand: &str) -> Result<UnblockResult, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let res = unblock_strand_in_tx(&mut tx, strand, None).await?;
    tx.commit().await?;
    Ok(res)
}

pub async fn unblock_singleton(pool: &PgPool, singleton: &str) -> Result<UnblockResult, sqlx::Error> {
    let mut tx = pool.begin().await?;
    if singleton_blocked_by_migrator(&mut tx, singleton).await? {
        tx.rollback().await?;
        return Ok(UnblockResult::Blocked);
    }
    sqlx::query("SELECT pg_advisory_xact_lock(half_md5_as_bigint($1))")
        .bind(format!("singleton:{singleton}"))
        .execute(&mut *tx)
        .await?;
    let row: Option<(Option<i64>, Option<bool>)> = sqlx::query_as(
        "SELECT MIN(id), BOOL_OR(next_in_strand) FROM delayed_jobs \
         WHERE strand IS NULL AND singleton = $1 GROUP BY singleton",
    )
    .bind(singleton)
    .fetch_optional(&mut *tx)
    .await?;
    let res = match row {
        None => UnblockResult::NotFound,
        Some((_, Some(true))) => UnblockResult::Unblocked(0),
        Some((Some(id), _)) => {
            let n = sqlx::query("UPDATE delayed_jobs SET next_in_strand = true WHERE id = $1")
                .bind(id)
                .execute(&mut *tx)
                .await?
                .rows_affected();
            UnblockResult::Unblocked(n)
        }
        Some((None, _)) => UnblockResult::NotFound,
    };
    tx.commit().await?;
    Ok(res)
}

pub async fn manage_strand(
    pool: &PgPool,
    strand: &str,
    max_concurrent: Option<i32>,
    priority: Option<i32>,
) -> Result<Result<u64, ()>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(half_md5_as_bigint($1))")
        .bind(strand)
        .execute(&mut *tx)
        .await?;
    let mut qb = QueryBuilder::<Postgres>::new("UPDATE delayed_jobs SET ");
    let mut sep = qb.separated(", ");
    if let Some(mc) = max_concurrent {
        sep.push("max_concurrent = ").push_bind_unseparated(mc);
    }
    if let Some(p) = priority {
        sep.push("priority = ").push_bind_unseparated(p);
    }
    qb.push(" WHERE strand = ").push_bind(strand);
    let count = qb.build().execute(&mut *tx).await?.rows_affected();
    if let Some(mc) = max_concurrent {
        if matches!(unblock_strand_in_tx(&mut tx, strand, Some(mc)).await?, UnblockResult::Blocked) {
            tx.rollback().await?;
            return Ok(Err(()));
        }
    }
    tx.commit().await?;
    Ok(Ok(count))
}

pub async fn requeue_failed_job(
    pool: &PgPool,
    failed_id: i64,
    now: NaiveDateTime,
) -> Result<Option<DelayedJobRow>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let Some(fj) = sqlx::query_as::<_, FailedJobRow>(&format!(
        "SELECT {FAILED_COLS} FROM failed_jobs WHERE id = $1"
    ))
    .bind(failed_id)
    .fetch_optional(&mut *tx)
    .await?
    else {
        tx.rollback().await?;
        return Ok(None);
    };
    let job: DelayedJobRow = sqlx::query_as(&format!(
        "INSERT INTO delayed_jobs (priority, attempts, handler, queue, run_at, created_at, updated_at, \
         tag, max_attempts, strand, shard_id, source, expires_at, strand_order_override, singleton) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15) \
         RETURNING {JOB_COLS}"
    ))
    .bind(fj.priority.unwrap_or(0))
    .bind(fj.attempts.unwrap_or(0))
    .bind(&fj.handler)
    .bind(fj.queue.as_deref().unwrap_or(DEFAULT_QUEUE))
    .bind(fj.run_at.unwrap_or(now))
    .bind(fj.created_at.unwrap_or(now))
    .bind(fj.updated_at.unwrap_or(now))
    .bind(&fj.tag)
    .bind(fj.max_attempts)
    .bind(&fj.strand)
    .bind(fj.shard_id)
    .bind(&fj.source)
    .bind(fj.expires_at)
    .bind(fj.strand_order_override)
    .bind(&fj.singleton)
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query("UPDATE failed_jobs SET requeued_job_id = $1, updated_at = $2 WHERE id = $3")
        .bind(job.id)
        .bind(now)
        .bind(fj.id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;
    Ok(Some(job))
}

pub async fn throttle_check(
    pool: &PgPool,
    term: &str,
    shard_id: Option<i64>,
) -> Result<(i64, i64), sqlx::Error> {
    let pat = wildcard_pattern(term, true, true);
    let mut qb = QueryBuilder::<Postgres>::new(
        "SELECT COUNT(*)::bigint, COUNT(DISTINCT tag)::bigint FROM delayed_jobs \
         WHERE strand IS NULL AND singleton IS NULL AND locked_by IS NULL AND (tag LIKE ",
    );
    qb.push_bind(pat).push(")");
    if let Some(sid) = shard_id {
        qb.push(" AND shard_id = ").push_bind(sid);
    }
    qb.build_query_as().fetch_one(pool).await
}

pub async fn apply_temp_strand(
    pool: &PgPool,
    term: &str,
    shard_id: Option<i64>,
    max_concurrent: i32,
    new_strand: &str,
) -> Result<u64, sqlx::Error> {
    let pat = wildcard_pattern(term, true, true);
    let mut tx = pool.begin().await?;
    let mut qb = QueryBuilder::<Postgres>::new("UPDATE delayed_jobs SET strand = ");
    qb.push_bind(new_strand)
        .push(", max_concurrent = ")
        .push_bind(max_concurrent)
        .push(", next_in_strand = false WHERE strand IS NULL AND singleton IS NULL AND locked_by IS NULL AND (tag LIKE ")
        .push_bind(pat)
        .push(")");
    if let Some(sid) = shard_id {
        qb.push(" AND shard_id = ").push_bind(sid);
    }
    let count = qb.build().execute(&mut *tx).await?.rows_affected();
    if max_concurrent > 0 && count > 0 {
        sqlx::query(
            "UPDATE delayed_jobs SET next_in_strand = true \
             WHERE id IN (SELECT id FROM delayed_jobs WHERE strand = $1 ORDER BY id ASC LIMIT $2)",
        )
        .bind(new_strand)
        .bind(i64::from(max_concurrent))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(count)
}

// ---------------------------------------------------------------------------
// SIS Imports & SIS Import Errors
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct SisAccountRow {
    pub id: i64,
    pub parent_account_id: Option<i64>,
    pub root_account_id: i64,
    pub workflow_state: String,
    pub allow_sis_import: Option<bool>,
}

impl SisAccountRow {
    pub fn is_root(&self) -> bool {
        self.root_account_id == 0 || self.root_account_id == self.id
    }

    pub fn allow_sis_import(&self) -> bool {
        self.allow_sis_import.unwrap_or(false)
    }
}

pub async fn find_sis_account(pool: &PgPool, id: i64) -> Result<Option<SisAccountRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, parent_account_id, root_account_id, workflow_state, allow_sis_import \
         FROM accounts WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_sis_account_by_sis_id(
    pool: &PgPool,
    col: &str,
    val: &str,
    root_account_id: Option<i64>,
) -> Result<Option<SisAccountRow>, sqlx::Error> {
    let mut qb = QueryBuilder::<Postgres>::new(
        "SELECT id, parent_account_id, root_account_id, workflow_state, allow_sis_import FROM accounts WHERE ",
    );
    qb.push(col).push(" = ").push_bind(val);
    if let Some(root) = root_account_id {
        qb.push(" AND root_account_id = ").push_bind(root);
    }
    qb.push(" AND workflow_state <> 'deleted' LIMIT 1");
    qb.build_query_as().fetch_optional(pool).await
}

#[derive(Clone, Debug, FromRow)]
pub struct SisBatchRow {
    pub id: i64,
    pub account_id: i64,
    pub created_at: NaiveDateTime,
    pub started_at: Option<NaiveDateTime>,
    pub ended_at: Option<NaiveDateTime>,
    pub updated_at: NaiveDateTime,
    pub progress: Option<i32>,
    pub workflow_state: String,
    pub data: Option<String>,
    pub batch_mode: Option<bool>,
    pub batch_mode_term_id: Option<i64>,
    pub options: Option<String>,
    pub user_id: Option<i64>,
    pub diffing_data_set_identifier: Option<String>,
    pub diffing_remaster: Option<bool>,
    pub diffing_threshold_exceeded: bool,
    pub errors_attachment_id: Option<i64>,
    pub change_threshold: Option<i32>,
    pub processing_errors: Option<String>,
    pub processing_warnings: Option<String>,
}

const SIS_BATCH_COLS: &str = "id, account_id, created_at, started_at, ended_at, updated_at, \
    progress, workflow_state, data, batch_mode, batch_mode_term_id, options, user_id, \
    diffing_data_set_identifier, diffing_remaster, diffing_threshold_exceeded, \
    errors_attachment_id, change_threshold, processing_errors, processing_warnings";

pub async fn list_sis_batches(
    pool: &PgPool,
    account_id: i64,
    created_since: Option<NaiveDateTime>,
    created_before: Option<NaiveDateTime>,
    states: Option<&[String]>,
    limit: i64,
    offset: i64,
) -> Result<Vec<SisBatchRow>, sqlx::Error> {
    let mut qb = QueryBuilder::<Postgres>::new(format!(
        "SELECT {SIS_BATCH_COLS} FROM sis_batches WHERE account_id = "
    ));
    qb.push_bind(account_id);
    if let Some(since) = created_since {
        qb.push(" AND created_at > ").push_bind(since);
    }
    if let Some(before) = created_before {
        qb.push(" AND created_at < ").push_bind(before);
    }
    if let Some(s) = states {
        if !s.is_empty() {
            qb.push(" AND workflow_state = ANY(").push_bind(s.to_vec()).push(")");
        }
    }
    // `order(created_at: :desc)` leaves ties in physical order, which
    // varied between Rails runs; newest first is a fixed choice
    qb.push(" ORDER BY created_at DESC, id DESC LIMIT ").push_bind(limit).push(" OFFSET ").push_bind(offset);
    qb.build_query_as().fetch_all(pool).await
}

pub async fn importing_sis_batches(pool: &PgPool, account_id: i64) -> Result<Vec<SisBatchRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {SIS_BATCH_COLS} FROM sis_batches \
         WHERE account_id = $1 AND workflow_state IN ('importing', 'cleanup_batch')"
    ))
    .bind(account_id)
    .fetch_all(pool)
    .await
}

pub async fn find_sis_batch(pool: &PgPool, account_id: i64, id: i64) -> Result<Option<SisBatchRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {SIS_BATCH_COLS} FROM sis_batches WHERE account_id = $1 AND id = $2"
    ))
    .bind(account_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn sis_batch_has_active_term(pool: &PgPool, term_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM enrollment_terms WHERE id = $1)")
        .bind(term_id)
        .fetch_one(pool)
        .await
}

pub async fn find_active_enrollment_term_id(
    pool: &PgPool,
    root_account_id: i64,
    term_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM enrollment_terms \
         WHERE root_account_id = $1 AND id = $2 AND workflow_state <> 'deleted'",
    )
    .bind(root_account_id)
    .bind(term_id)
    .fetch_optional(pool)
    .await
}

/// The first save in SisBatch.create_with_attachment. Even invalid file
/// objects leave this initializing batch in the database.
pub async fn insert_sis_batch(
    pool: &PgPool,
    account_id: i64,
    data: &str,
    user_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<SisBatchRow, sqlx::Error> {
    // saved on the account's shard
    let mut tx = crate::shards::begin_translated(pool, account_id).await?;
    let row = sqlx::query_as(&format!(
        "INSERT INTO sis_batches (account_id, workflow_state, progress, data, user_id, created_at, updated_at)
         VALUES ($1, 'initializing', 0, $2, $3, $4, $4) RETURNING {SIS_BATCH_COLS}"
    ))
    .bind(account_id)
    .bind(data)
    .bind(user_id)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row)
}

pub struct UpdateSisBatch<'a> {
    pub id: i64,
    pub attachment_id: Option<i64>,
    pub workflow_state: &'a str,
    pub options: &'a str,
    pub batch_mode: Option<bool>,
    pub batch_mode_term_id: Option<i64>,
    pub diffing_data_set_identifier: Option<&'a str>,
    pub diffing_remaster: Option<bool>,
    pub change_threshold: Option<i32>,
    pub now: NaiveDateTime,
}

pub async fn update_sis_batch(pool: &PgPool, u: &UpdateSisBatch<'_>) -> Result<SisBatchRow, sqlx::Error> {
    let mut tx = crate::shards::begin_translated(pool, u.id).await?;
    let row = sqlx::query_as(&format!(
        "UPDATE sis_batches SET \
         attachment_id = $2, workflow_state = $3, options = $4, batch_mode = $5, \
         batch_mode_term_id = $6, diffing_data_set_identifier = $7, diffing_remaster = $8, \
         change_threshold = $9, updated_at = $10 \
         WHERE id = $1 RETURNING {SIS_BATCH_COLS}"
    ))
    .bind(u.id)
    .bind(u.attachment_id)
    .bind(u.workflow_state)
    .bind(u.options)
    .bind(u.batch_mode)
    .bind(u.batch_mode_term_id)
    .bind(u.diffing_data_set_identifier)
    .bind(u.diffing_remaster)
    .bind(u.change_threshold)
    .bind(u.now)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row)
}

pub async fn account_current_sis_batch_importing(pool: &PgPool, account_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS ( \
           SELECT 1 FROM accounts a \
           JOIN sis_batches sb ON sb.id = a.current_sis_batch_id \
           WHERE a.id = $1 AND sb.workflow_state IN ('importing', 'cleanup_batch') \
         )",
    )
    .bind(account_id)
    .fetch_one(pool)
    .await
}

pub async fn set_account_current_sis_batch(
    pool: &PgPool,
    account_id: i64,
    batch_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut tx = crate::shards::begin_translated(pool, account_id).await?;
    sqlx::query("UPDATE accounts SET current_sis_batch_id = $2, updated_at = $3 WHERE id = $1")
        .bind(account_id)
        .bind(batch_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

pub async fn abort_sis_batch_in_tx(
    tx: &mut sqlx::PgConnection,
    account_id: i64,
    id: i64,
    now: NaiveDateTime,
) -> Result<Option<(SisBatchRow, bool)>, sqlx::Error> {
    let found: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM sis_batches \
         WHERE account_id = $1 AND id = $2 \
           AND workflow_state IN ('initializing', 'created', 'importing', 'cleanup_batch') \
         FOR UPDATE",
    )
    .bind(account_id)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    if found.is_none() {
        return Ok(None);
    }
    let row: SisBatchRow = sqlx::query_as(&format!(
        "UPDATE sis_batches SET workflow_state = 'aborted', updated_at = $3 \
         WHERE id = $1 AND account_id = $2 RETURNING {SIS_BATCH_COLS}"
    ))
    .bind(id)
    .bind(account_id)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;
    let other_pending: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM sis_batches \
         WHERE account_id = $1 AND id <> $2 AND workflow_state = 'created')",
    )
    .bind(account_id)
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    Ok(Some((row, other_pending)))
}

pub async fn set_progress_completion(
    conn: &mut sqlx::PgConnection,
    progress_id: i64,
    completion: f64,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE progresses SET completion = $2 WHERE id = $1")
        .bind(progress_id)
        .bind(completion)
        .execute(conn)
        .await?;
    Ok(())
}

pub enum AbortOutcome {
    NotFound,
    NeedsQueueJob,
    Aborted(SisBatchRow),
}

pub async fn abort_sis_batch(
    pool: &PgPool,
    account_id: i64,
    id: i64,
    now: NaiveDateTime,
) -> Result<AbortOutcome, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let found: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM sis_batches \
         WHERE account_id = $1 AND id = $2 \
           AND workflow_state IN ('initializing', 'created', 'importing', 'cleanup_batch') \
         FOR UPDATE",
    )
    .bind(account_id)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    if found.is_none() {
        tx.rollback().await?;
        return Ok(AbortOutcome::NotFound);
    }
    // If another batch on this account is `created`, abort_batch enqueues a Ruby SisBatch::Work job.
    let other_pending: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM sis_batches \
         WHERE account_id = $1 AND id <> $2 AND workflow_state = 'created')",
    )
    .bind(account_id)
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    if other_pending {
        tx.rollback().await?;
        return Ok(AbortOutcome::NeedsQueueJob);
    }
    let row: SisBatchRow = sqlx::query_as(&format!(
        "UPDATE sis_batches SET workflow_state = 'aborted', updated_at = $3 \
         WHERE id = $1 AND account_id = $2 RETURNING {SIS_BATCH_COLS}"
    ))
    .bind(id)
    .bind(account_id)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(AbortOutcome::Aborted(row))
}

pub async fn abort_all_pending_sis_batches(pool: &PgPool, account_id: i64) -> Result<u64, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM sis_batches \
         WHERE account_id = $1 AND workflow_state IN ('initializing', 'created') \
         ORDER BY id ASC FOR NO KEY UPDATE",
    )
    .bind(account_id)
    .fetch_all(&mut *tx)
    .await?;
    let count = if ids.is_empty() {
        0
    } else {
        sqlx::query("UPDATE sis_batches SET workflow_state = 'aborted', progress = 100 WHERE id = ANY($1)")
            .bind(&ids)
            .execute(&mut *tx)
            .await?
            .rows_affected()
    };
    tx.commit().await?;
    Ok(count)
}

pub async fn has_not_expired_rollback_data(
    pool: &PgPool,
    batch_id: i64,
    cutoff: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM sis_batch_roll_back_data WHERE sis_batch_id = $1 AND created_at >= $2)",
    )
    .bind(batch_id)
    .bind(cutoff)
    .fetch_one(pool)
    .await
}

pub async fn batch_has_any_attachments(pool: &PgPool, batch_id: i64, ids: &[i64]) -> Result<bool, sqlx::Error> {
    if ids.is_empty() {
        return Ok(false);
    }
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM attachments WHERE context_type = 'SisBatch' AND context_id = $1 AND id = ANY($2))",
    )
    .bind(batch_id)
    .bind(ids)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SisBatchErrorRow {
    pub sis_batch_id: i64,
    pub file: Option<String>,
    pub message: String,
    pub row_info: Option<String>,
    pub row: Option<i32>,
}

pub async fn count_sis_batch_errors(
    pool: &PgPool,
    account_id: i64,
    batch_id: Option<i64>,
    failure_only: bool,
) -> Result<i64, sqlx::Error> {
    let mut qb = QueryBuilder::<Postgres>::new(
        "SELECT COUNT(*)::bigint FROM sis_batch_errors WHERE root_account_id = ",
    );
    qb.push_bind(account_id);
    if let Some(bid) = batch_id {
        qb.push(" AND sis_batch_id = ").push_bind(bid);
    }
    if failure_only {
        qb.push(" AND failure = true");
    }
    qb.build_query_scalar().fetch_one(pool).await
}

pub async fn list_sis_batch_errors(
    pool: &PgPool,
    account_id: i64,
    batch_id: Option<i64>,
    failure_only: bool,
    limit: i64,
    offset: i64,
) -> Result<Vec<SisBatchErrorRow>, sqlx::Error> {
    let mut qb = QueryBuilder::<Postgres>::new(
        "SELECT sis_batch_id, file, message, row_info, row FROM sis_batch_errors WHERE root_account_id = ",
    );
    qb.push_bind(account_id);
    if let Some(bid) = batch_id {
        qb.push(" AND sis_batch_id = ").push_bind(bid);
    }
    if failure_only {
        qb.push(" AND failure = true");
    }
    qb.push(" ORDER BY created_at DESC LIMIT ").push_bind(limit).push(" OFFSET ").push_bind(offset);
    qb.build_query_as().fetch_all(pool).await
}

// ---------------------------------------------------------------------------
// SisApiController (GET /api/sis/{accounts,courses}/:id/assignments)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct SisCourseRow {
    pub id: i64,
    pub account_id: i64,
    pub root_account_id: i64,
    pub name: Option<String>,
    pub sis_source_id: Option<String>,
    pub integration_id: Option<String>,
    pub workflow_state: String,
}

pub async fn find_sis_course(pool: &PgPool, id: i64) -> Result<Option<SisCourseRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, account_id, root_account_id, name, sis_source_id, integration_id, workflow_state \
         FROM courses WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_sis_course_by_sis_id(
    pool: &PgPool,
    col: &str,
    val: &str,
    root_account_id: Option<i64>,
) -> Result<Option<SisCourseRow>, sqlx::Error> {
    let mut qb = QueryBuilder::<Postgres>::new(
        "SELECT id, account_id, root_account_id, name, sis_source_id, integration_id, workflow_state FROM courses WHERE ",
    );
    qb.push(col).push(" = ").push_bind(val);
    if let Some(root) = root_account_id {
        qb.push(" AND root_account_id = ").push_bind(root);
    }
    qb.push(" LIMIT 1");
    qb.build_query_as().fetch_optional(pool).await
}

pub async fn account_chain_ids(pool: &PgPool, account_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE c AS ( \
           SELECT id, parent_account_id FROM accounts WHERE id = $1 \
           UNION ALL \
           SELECT a.id, a.parent_account_id FROM accounts a JOIN c ON a.id = c.parent_account_id \
         ) SELECT id FROM c",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await
}

pub async fn sub_account_ids_recursive(pool: &PgPool, parent_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE t AS ( \
           SELECT id, parent_account_id FROM accounts WHERE parent_account_id = $1 AND workflow_state <> 'deleted' \
           UNION \
           SELECT a.id, a.parent_account_id FROM accounts a JOIN t ON a.parent_account_id = t.id WHERE a.workflow_state <> 'deleted' \
         ) SELECT id FROM t",
    )
    .bind(parent_id)
    .fetch_all(pool)
    .await
}

/// Checks if an active `ContextExternalTool` with placement `post_grades` is installed
/// on the context (course + its account chain, or account + its parent chain).
pub async fn has_post_grades_lti1_tool(
    pool: &PgPool,
    course_id: Option<i64>,
    account_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS ( \
           SELECT 1 FROM context_external_tools t \
           JOIN context_external_tool_placements p ON p.context_external_tool_id = t.id \
           WHERE t.workflow_state NOT IN ('deleted', 'disabled') \
             AND p.placement_type = 'post_grades' \
             AND ((t.context_type = 'Course' AND t.context_id = $1) \
                  OR (t.context_type = 'Account' AND t.context_id = ANY($2))) \
         )",
    )
    .bind(course_id.unwrap_or(-1))
    .bind(account_ids)
    .fetch_one(pool)
    .await
}

pub async fn any_lti2_message_handlers(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM lti_message_handlers WHERE message_type = 'basic-lti-launch-request')")
        .fetch_one(pool)
        .await
}

pub async fn published_course_ids_for_accounts(
    pool: &PgPool,
    account_ids: &[i64],
    starts_before: Option<NaiveDateTime>,
    ends_after: Option<NaiveDateTime>,
) -> Result<Vec<i64>, sqlx::Error> {
    let mut qb = QueryBuilder::<Postgres>::new("SELECT courses.id FROM courses");
    if starts_before.is_some() || ends_after.is_some() {
        qb.push(" INNER JOIN enrollment_terms ON enrollment_terms.id = courses.enrollment_term_id");
    }
    qb.push(" WHERE courses.workflow_state IN ('available', 'completed') AND courses.account_id = ANY(")
        .push_bind(account_ids.to_vec())
        .push(")");
    if let Some(sb) = starts_before {
        qb.push(" AND ((courses.start_at IS NULL AND enrollment_terms.start_at IS NULL) OR courses.start_at < ")
            .push_bind(sb)
            .push(" OR enrollment_terms.start_at < ")
            .push_bind(sb)
            .push(")");
    }
    if let Some(ea) = ends_after {
        qb.push(" AND ((courses.conclude_at IS NULL AND enrollment_terms.end_at IS NULL) OR courses.conclude_at > ")
            .push_bind(ea)
            .push(" OR enrollment_terms.end_at > ")
            .push_bind(ea)
            .push(")");
    }
    qb.build_query_scalar().fetch_all(pool).await
}

#[derive(Clone, Debug, FromRow)]
pub struct SisAssignmentRow {
    pub id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub title: Option<String>,
    pub created_at: Option<NaiveDateTime>,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub points_possible: Option<f64>,
    pub sis_source_id: Option<String>,
    pub integration_id: Option<String>,
    pub integration_data: Option<String>,
    pub submission_types: Option<String>,
    pub omit_from_final_grade: bool,
    pub grading_type: Option<String>,
    pub only_visible_to_overrides: bool,
    pub assignment_group_id: Option<i64>,
}

pub async fn count_sis_assignments(pool: &PgPool, course_ids: &[i64]) -> Result<i64, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(0);
    }
    sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM assignments \
         WHERE workflow_state = 'published' AND post_to_sis = true \
           AND context_type = 'Course' AND context_id = ANY($1)",
    )
    .bind(course_ids)
    .fetch_one(pool)
    .await
}

pub async fn list_sis_assignments(
    pool: &PgPool,
    course_ids: &[i64],
    limit: i64,
    offset: i64,
) -> Result<Vec<SisAssignmentRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, context_id, context_type, title, created_at, due_at, unlock_at, lock_at, \
                points_possible, sis_source_id, integration_id, integration_data, submission_types, \
                omit_from_final_grade, grading_type, only_visible_to_overrides, assignment_group_id \
         FROM assignments \
         WHERE workflow_state = 'published' AND post_to_sis = true \
           AND context_type = 'Course' AND context_id = ANY($1) \
         ORDER BY context_id ASC, id ASC LIMIT $2 OFFSET $3",
    )
    .bind(course_ids)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SisAssignmentGroupRow {
    pub id: i64,
    pub name: Option<String>,
    pub sis_source_id: Option<String>,
    pub integration_data: Option<String>,
    pub group_weight: Option<f64>,
}

pub async fn assignment_groups_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<SisAssignmentGroupRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, sis_source_id, integration_data, group_weight \
         FROM assignment_groups WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SisSectionRow {
    pub id: i64,
    pub course_id: i64,
    pub nonxlist_course_id: Option<i64>,
    pub name: String,
    pub sis_source_id: Option<String>,
    pub integration_id: Option<String>,
}

pub async fn active_sections_for_courses(pool: &PgPool, course_ids: &[i64]) -> Result<Vec<SisSectionRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, course_id, nonxlist_course_id, name, sis_source_id, integration_id \
         FROM course_sections WHERE course_id = ANY($1) AND workflow_state <> 'deleted' ORDER BY id ASC",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

pub async fn sis_courses_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<SisCourseRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, account_id, root_account_id, name, sis_source_id, integration_id, workflow_state \
         FROM courses WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SisOverrideRow {
    pub id: i64,
    pub assignment_id: Option<i64>,
    pub set_type: Option<String>,
    pub set_id: Option<i64>,
    pub title: String,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
}

pub async fn active_overrides_for_assignments(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<SisOverrideRow>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, assignment_id, set_type, set_id, title, due_at, unlock_at, lock_at \
         FROM assignment_overrides WHERE assignment_id = ANY($1) AND workflow_state = 'active' ORDER BY id ASC",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SisOverrideStudentRow {
    pub assignment_override_id: i64,
    pub user_id: i64,
}

pub async fn active_override_students(
    pool: &PgPool,
    override_ids: &[i64],
) -> Result<Vec<SisOverrideStudentRow>, sqlx::Error> {
    if override_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT assignment_override_id, user_id FROM assignment_override_students \
         WHERE assignment_override_id = ANY($1) AND workflow_state = 'active' ORDER BY id ASC",
    )
    .bind(override_ids)
    .fetch_all(pool)
    .await
}

// ---------------------------------------------------------------------------
// DisablePostToSisApiController
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct GradingPeriodDates {
    pub id: i64,
    pub start_date: NaiveDateTime,
    pub end_date: NaiveDateTime,
}

/// `GradingPeriod.for(course, inherit: true).find_by(id: gp_id)`:
/// uses the course's own active grading periods if any exist; otherwise inherits
/// active grading periods from the course's enrollment term.
pub async fn find_grading_period_for_course(
    pool: &PgPool,
    course_id: i64,
    gp_id: i64,
) -> Result<Option<GradingPeriodDates>, sqlx::Error> {
    let course_gps: Vec<GradingPeriodDates> = sqlx::query_as(
        "SELECT gp.id, gp.start_date, gp.end_date \
         FROM grading_periods gp \
         JOIN grading_period_groups gpg ON gpg.id = gp.grading_period_group_id \
         WHERE gpg.course_id = $1 AND gp.workflow_state = 'active'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    if !course_gps.is_empty() {
        return Ok(course_gps.into_iter().find(|gp| gp.id == gp_id));
    }
    sqlx::query_as(
        "SELECT gp.id, gp.start_date, gp.end_date \
         FROM grading_periods gp \
         JOIN enrollment_terms et ON et.grading_period_group_id = gp.grading_period_group_id \
         JOIN courses c ON c.enrollment_term_id = et.id \
         WHERE c.id = $1 AND gp.workflow_state = 'active' AND gp.id = $2 \
         LIMIT 1",
    )
    .bind(course_id)
    .bind(gp_id)
    .fetch_optional(pool)
    .await
}

/// `Assignment.published.for_course(course)[.where("due_at BETWEEN ? AND ? OR due_at IS NULL", ...)].where(post_to_sis: true).update_all(post_to_sis: false)`.
pub async fn disable_post_to_sis_assignments(
    pool: &PgPool,
    course_id: i64,
    dates: Option<(NaiveDateTime, NaiveDateTime)>,
) -> Result<u64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let res = if let Some((start, end)) = dates {
        sqlx::query(
            "UPDATE assignments SET post_to_sis = false \
             WHERE context_type = 'Course' AND context_id = $1 \
               AND workflow_state = 'published' AND post_to_sis = true \
               AND (due_at BETWEEN $2 AND $3 OR due_at IS NULL)",
        )
        .bind(scope.stored(course_id)?)
        .bind(start)
        .bind(end)
        .execute(&mut *scope.tx)
        .await?
    } else {
        sqlx::query(
            "UPDATE assignments SET post_to_sis = false \
             WHERE context_type = 'Course' AND context_id = $1 \
               AND workflow_state = 'published' AND post_to_sis = true",
        )
        .bind(scope.stored(course_id)?)
        .execute(&mut *scope.tx)
        .await?
    };
    let __res = res.rows_affected();
    scope.tx.commit().await?;
    Ok(__res)
}

/// Switchman::Shard.find followed by Shard#delayed_jobs_shard_id.
pub async fn job_shard(pool: &PgPool, id: i64) -> Result<Option<Option<i64>>, sqlx::Error> {
    sqlx::query_scalar("SELECT delayed_jobs_shard_id FROM switchman_shards WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}
