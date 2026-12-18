//! The part of `routes::discussions::entries` other areas use; the rest is in
//! rust/crates/web-discussions/src/routes/discussions/entries.rs.

use crate::api::Fallback;

/// Enqueues `DiscussionTopic::MaterializedView#update_materialized_view(synchronous: true,
/// xlog_location: current_xlog_location)` via `canvas_jobs::ruby`, matching
/// `handle_asynchronously :update_materialized_view`.
/// `sender` is `SelfObject` from `materialized_view_json` and `Other` from
/// `DiscussionTopic#update_materialized_view`.
pub async fn enqueue_materialized_view_update(
    pool: &canvas_db::PgPool,
    topic_id: i64,
    sender: canvas_jobs::ruby::Sender,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let default_shard_id = canvas_db::default_shard_id(pool).await?;
    let gid = canvas_core::id::GlobalId(topic_id);
    let (local_topic_id, job_shard) = if gid.shard() == 0 {
        (topic_id, default_shard_id)
    } else {
        (gid.local(), gid.shard())
    };
    let shard_opt = canvas_jobs::ruby::shard_id_from_default(job_shard);
    // `Shard.birth.activate { discussion_topic_id }`: local on the default
    // (birth) shard, global from any other
    let singleton_topic_id = if job_shard == default_shard_id {
        local_topic_id
    } else {
        canvas_db::shards::global_id(job_shard, local_topic_id)
    };
    let xlog = canvas_db::discussions_store::current_xlog_location(pool).await?;
    let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
        canvas_jobs::ruby::PerformableMethod::on_record(
            "DiscussionTopic::MaterializedView",
            local_topic_id,
            "update_materialized_view",
        )
        .kwargs(vec![
            ("synchronous".into(), canvas_jobs::ruby::RubyValue::Bool(true)),
            ("xlog_location".into(), canvas_jobs::ruby::RubyValue::Str(xlog)),
        ])
        .sender(sender),
    );
    let opts = canvas_jobs::ruby::RubyOptions {
        singleton: Some(format!("materialized_discussion:{singleton_topic_id}")),
        shard_id: shard_opt,
        ..canvas_jobs::ruby::RubyOptions::default()
    };
    let mut tx = canvas_db::shards::job_transaction(pool).await?;
    // write-safety: singleton job; Rails' rerun updates the same row
    canvas_jobs::ruby::enqueue(&mut tx, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    tx.commit().await.map_err(Fallback::after_write)?;
    Ok(())
}
