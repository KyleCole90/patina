//! inst-jobs serial batches create and lock each child just before it runs.
//! Resolve the whole batch before claiming so an older worker cannot consume
//! the registered prefix of a mixed deployment's batch.
use super::parse::{field, text};
use crate::queue::JobRow;
use crate::ruby::{RubyValue as R, yaml};
use crate::worker::{self, Env, JobError};
use chrono::{NaiveDate, NaiveDateTime, TimeDelta};
use sqlx::PgPool;

pub(crate) const TAG: &str = "Delayed::Batch.serial";

pub(super) fn time(value: Option<&R>) -> Option<NaiveDateTime> {
    let R::Time(t) = value? else { return None };
    let date = NaiveDate::from_ymd_opt(t.year, t.month.into(), t.day.into())?;
    date.and_hms_nano_opt(t.hour.into(), t.min.into(), t.sec.into(), t.nsec)?
        .checked_sub_signed(TimeDelta::seconds(t.utc_offset.into()))
}

struct Item {
    tag: String,
    handler: String,
    attempts: i32,
    priority: i32,
    run_at: Option<NaiveDateTime>,
    expires_at: Option<NaiveDateTime>,
}

fn items(handler: &str, shard_id: Option<i64>, tags: &[&str]) -> Option<Vec<Item>> {
    let root = yaml::decode_job(handler).ok()?;
    if !matches!(&root, R::Struct {class, ..} if class == "Delayed::Batch::PerformableBatch")
        || field(&root, "mode").and_then(text) != Some("serial")
    {
        return None;
    }
    let R::Hash(entries) = field(field(&root, "items")?, "hash")? else {
        return None;
    };
    entries
        .iter()
        .map(|(opts, _)| {
            match field(opts, "current_shard") {
                Some(R::ActiveRecord { class, id }) if class == "Switchman::Shard" && Some(*id) == shard_id => {}
                Some(R::Object { class, .. }) if class == "Switchman::DefaultShard" && shard_id.is_none() => {}
                None => {}
                _ => return None,
            }
            let payload = field(opts, "payload_object")?;
            let tag = match (field(payload, "object"), field(payload, "method").and_then(text)) {
                (Some(R::Class(name) | R::Module(name)), Some(method)) => format!("{name}.{method}"),
                (
                    Some(R::Object { class, .. } | R::ActiveRecord { class, .. } | R::ActiveRecordKey { class, .. }),
                    Some(method),
                ) => format!("{class}#{method}"),
                _ => match payload {
                    R::Object { class, .. } | R::Struct { class, .. } => format!("{class}#perform"),
                    _ => return None,
                },
            };
            if !tags.contains(&tag.as_str()) {
                return None;
            }
            let int = |key, default| match field(opts, key) {
                Some(R::Int(i)) => i32::try_from(*i).ok(),
                None | Some(R::Nil) => Some(default),
                _ => None,
            };
            Some(Item {
                tag,
                handler: yaml::encode_ruby(payload),
                attempts: int("max_attempts", 1)?,
                priority: int("priority", 10)?,
                run_at: time(field(opts, "run_at")),
                expires_at: time(field(opts, "expires_at")),
            })
        })
        .collect()
}

pub(crate) async fn eligible(pool: &PgPool, queue: &str, now: NaiveDateTime, tags: &[&str]) -> Result<Vec<i64>, sqlx::Error> {
    let batches: Vec<(i64, String, Option<i64>)> = sqlx::query_as(
        "SELECT id, handler, shard_id FROM delayed_jobs WHERE tag=$1 AND queue=$2 AND handler IS NOT NULL
         AND run_at <= $3 AND next_in_strand AND locked_at IS NULL ORDER BY priority, run_at, id",
    )
    .bind(TAG)
    .bind(queue)
    .bind(now)
    .fetch_all(pool)
    .await?;
    Ok(batches
        .into_iter()
        .filter_map(|(id, handler, shard)| items(&handler, shard, tags).map(|_| id))
        .collect())
}

pub(crate) async fn perform(env: &Env<'_>, row: &JobRow) -> Result<usize, JobError> {
    let children = items(
        row.handler.as_deref().unwrap_or_default(),
        row.shard_id,
        &super::tags().collect::<Vec<_>>(),
    )
    .ok_or_else(|| JobError::new("Invalid serial batch"))?;
    let count = children.len();
    for item in children {
        let now = env.now();
        let child: JobRow = sqlx::query_as("INSERT INTO delayed_jobs
            (handler, queue, tag, priority, max_attempts, shard_id, run_at, expires_at, locked_by, locked_at, created_at, updated_at, source)
            VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$10,$10,$11) RETURNING *")
            .bind(item.handler).bind(&row.queue).bind(item.tag).bind(item.priority).bind(item.attempts)
            .bind(row.shard_id).bind(item.run_at.unwrap_or(now)).bind(item.expires_at)
            .bind(&row.locked_by).bind(now).bind(&row.source).fetch_one(env.pool).await?;
        Box::pin(worker::perform(env, child)).await?;
    }
    Ok(count)
}

#[test]
fn mixed_batches_require_all_handlers() {
    use crate::ruby::{BatchItem, PerformableMethod, RubyJob};
    let batch = RubyJob::SerialBatch(
        ["first", "second"]
            .map(|method| BatchItem {
                job: RubyJob::PerformableMethod(PerformableMethod::on_record("Course", 1, method)),
                opts: Default::default(),
            })
            .into(),
    );
    assert!(items(&batch.handler(), None, &["Course#first"]).is_none());
    let jobs = items(&batch.handler(), None, &["Course#first", "Course#second"]).unwrap();
    assert_eq!(
        jobs.iter().map(|i| i.tag.as_str()).collect::<Vec<_>>(),
        ["Course#first", "Course#second"]
    );
}
