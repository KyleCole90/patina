use std::collections::HashSet;
use std::time::Duration;

use chrono::{TimeDelta, Timelike};

use super::Call;
use crate::queue::priority;
use crate::ruby::{self, BatchItem, PerformableMethod, RubyJob, RubyOptions, RubyValue, Sender};
use crate::worker::{Env, JobError};

mod files;
mod notifier;
mod partitions;

pub(super) const TAGS: &[&str] = &[
    "Notifier#send_notification",
    "Attachment.do_notifications",
    "Conversation#reset_unread_counts",
    "DelayedMessageScrubber.scrub",
    "ConversationBatchScrubber.scrub",
    "SummaryMessageConsolidator.process",
    "Messages::Partitioner.process",
    "Messages::Partitioner.prune",
];

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    if call.tag == "Notifier#send_notification" {
        return notifier::send(env, call).await;
    }
    if !call.args.is_empty() {
        return Err(JobError::new(format!(
            "wrong number of arguments (given {}, expected 0)",
            call.args.len()
        )));
    }
    match call.tag.as_str() {
        "Attachment.do_notifications" => files::process(env, call).await,
        "Conversation#reset_unread_counts" => {
            let RubyValue::ActiveRecord { id, .. } = call.receiver else {
                return Err(JobError::new("expected a Conversation"));
            };
            reset_unread_counts(env, id).await
        }
        "DelayedMessageScrubber.scrub" => scrub(env, "delayed_message_scrubber_limit",
            "DELETE FROM delayed_messages WHERE id IN (SELECT id FROM delayed_messages WHERE send_at < $1 LIMIT 1000)").await,
        "ConversationBatchScrubber.scrub" => scrub(env, "conversation_batch_scrubber_limit",
            "DELETE FROM conversation_batches WHERE id IN (SELECT id FROM conversation_batches \
             WHERE workflow_state = 'sent' AND updated_at < $1 LIMIT 1000)").await,
        "SummaryMessageConsolidator.process" => consolidate(env, call.shard_id).await,
        "Messages::Partitioner.process" => partitions::process(env, false).await,
        "Messages::Partitioner.prune" => partitions::process(env, true).await,
        _ => Err(JobError::new(format!("Unregistered job: {}", call.tag))),
    }
}

pub(super) async fn on_permanent_failure(
    _: &Env<'_>,
    _: &Call,
    _: &JobError,
) -> Result<(), sqlx::Error> {
    Ok(())
}

async fn reset_unread_counts(env: &Env<'_>, id: i64) -> Result<(), JobError> {
    if !sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM conversations WHERE id=$1)")
        .bind(id)
        .fetch_one(env.pool)
        .await?
    {
        return Err(JobError::not_found("Conversation"));
    }
    let users: Vec<i64> = sqlx::query_scalar(
        "SELECT user_id FROM conversation_participants \
        WHERE conversation_id=$1 AND user_id IS NOT NULL ORDER BY user_id",
    )
    .bind(id)
    .fetch_all(env.pool)
    .await?;
    for ids in users.chunks(1000) {
        // The conversation selects affected users. Count their entire visible inbox,
        // including users with no unread rows. User#reset_unread_conversations_counter
        // leaves updated_at alone.
        sqlx::query("WITH counts AS (SELECT user_id, count(*) FILTER (WHERE last_message_at IS NOT NULL \
                     AND workflow_state='unread') AS unread FROM conversation_participants \
                     WHERE user_id=ANY($1) GROUP BY user_id) \
                     UPDATE users u SET unread_conversations_count=counts.unread FROM counts \
                     WHERE u.id=counts.user_id AND u.unread_conversations_count IS DISTINCT FROM counts.unread")
            .bind(ids).execute(env.pool).await?;
    }
    Ok(())
}

// MessageScrubber fixes the cutoff once, then pauses even after the final nonempty batch.
async fn scrub(env: &Env<'_>, setting: &str, delete: &str) -> Result<(), JobError> {
    let limit = canvas_db::settings::get_raw(env.pool, setting)
        .await?
        .unwrap_or_else(|| Some("90".into()))
        .unwrap_or_default();
    let cutoff = limit
        .trim()
        .parse()
        .ok()
        .and_then(TimeDelta::try_days)
        .and_then(|days| env.now().checked_sub_signed(days))
        .ok_or_else(|| JobError::new(format!("invalid value for Integer(): {limit:?}")))?;
    while sqlx::query(delete)
        .bind(cutoff)
        .execute(env.pool)
        .await?
        .rows_affected()
        > 0
    {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    Ok(())
}

async fn consolidate(env: &Env<'_>, shard_id: Option<i64>) -> Result<(), JobError> {
    // Rails formats the due time with to_fs(:db), dropping fractional seconds.
    let due = || env.now().with_nanosecond(0).unwrap();
    let keys: Vec<(Option<i64>, Option<i64>)> = sqlx::query_as(
        "SELECT DISTINCT communication_channel_id, root_account_id FROM delayed_messages \
         WHERE workflow_state='pending' AND send_at <= $1",
    )
    .bind(due())
    .fetch_all(env.pool)
    .await?;
    let mut groups = Vec::with_capacity(keys.len());
    for (channel, root) in keys {
        let ids: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM delayed_messages WHERE workflow_state='pending' AND send_at <= $1 \
             AND communication_channel_id IS NOT DISTINCT FROM $2 AND root_account_id IS NOT DISTINCT FROM $3")
            .bind(due()).bind(channel).bind(root).fetch_all(env.pool).await?;
        groups.push(ids);
    }
    let size = canvas_db::settings::get(env.pool, "summary_message_consolidator_batch_size")
        .await?
        .unwrap_or_else(|| "500".into());
    let size = size
        .trim()
        .parse::<usize>()
        .ok()
        .filter(|&n| n > 0)
        .ok_or_else(|| JobError::new("Group size must be a positive integer"))?;
    for batch in groups.chunks(size) {
        // A competing consolidator may have marked a subset sent since the read.
        // Only enqueue the rows won by this UPDATE, in original pluck order.
        let ids: Vec<i64> = batch.iter().flatten().copied().collect();
        let mut tx = env.pool.begin().await?;
        sqlx::query("SELECT set_config('inst.max_update_limit', $1, true)")
            .bind(ids.len().to_string())
            .execute(&mut *tx)
            .await?;
        let updated: HashSet<i64> = sqlx::query_scalar::<_, i64>(
            "UPDATE delayed_messages SET workflow_state='sent', updated_at=$1, batched_at=$2 \
             WHERE workflow_state='pending' AND id=ANY($3) RETURNING id",
        )
        .bind(env.now())
        .bind(env.now())
        .bind(&ids)
        .fetch_all(&mut *tx)
        .await?
        .into_iter()
        .collect();
        tx.commit().await?;
        let items = batch
            .iter()
            .filter_map(|group| {
                let ids: Vec<_> = group
                    .iter()
                    .copied()
                    .filter(|id| updated.contains(id))
                    .map(RubyValue::Int)
                    .collect();
                if ids.is_empty() {
                    return None;
                }
                let method = PerformableMethod::on_class("DelayedMessage", "summarize")
                    .arg(RubyValue::Array(ids))
                    .sender(if env.local {
                        Sender::Other
                    } else {
                        Sender::Bypass
                    });
                Some(BatchItem {
                    job: RubyJob::PerformableMethod(method),
                    opts: RubyOptions {
                        priority: priority::LOWER,
                        shard_id,
                        ..Default::default()
                    },
                })
            })
            .collect();
        let mut conn = env.pool.acquire().await?;
        ruby::enqueue_serial_batch(&mut conn, items, None, env.now(), shard_id)
            .await
            .map_err(|e| JobError::new(format!("enqueue summaries: {e:?}")))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
