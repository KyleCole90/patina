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
    let shard_opt = canvas_jobs::ruby::shard_id_from_default(default_shard_id);
    let global_topic_id = if default_shard_id == 0 {
        topic_id
    } else {
        default_shard_id * 10_000_000_000_000 + topic_id
    };
    let xlog = canvas_db::discussions_store::current_xlog_location(pool).await?;
    let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
        canvas_jobs::ruby::PerformableMethod::on_record(
            "DiscussionTopic::MaterializedView",
            topic_id,
            "update_materialized_view",
        )
        .kwargs(vec![
            ("synchronous".into(), canvas_jobs::ruby::RubyValue::Bool(true)),
            ("xlog_location".into(), canvas_jobs::ruby::RubyValue::Str(xlog)),
        ])
        .sender(sender),
    );
    let opts = canvas_jobs::ruby::RubyOptions {
        singleton: Some(format!("materialized_discussion:{global_topic_id}")),
        shard_id: shard_opt,
        ..canvas_jobs::ruby::RubyOptions::default()
    };
    let mut conn = pool.acquire().await?;
    // write-safety: singleton job; Rails' rerun updates the same row
    canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(())
}
