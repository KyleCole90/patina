//! The part of `routes::pacing::writes` other areas use; the rest is in
//! rust/crates/web-modules/src/routes/pacing/writes.rs.

use crate::api::Fallback;

pub async fn enqueue_course_pace_publish(
    pool: &canvas_db::PgPool,
    pace_id: i64,
    enrollment_ids: Option<Vec<i64>>,
    run_at: chrono::NaiveDateTime,
    now: chrono::NaiveDateTime,
) -> Result<canvas_jobs::progress::Progress, Fallback> {
    let shard = canvas_db::default_shard_id(pool).await?;
    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    let progress = canvas_jobs::progress::create(
        &mut tx,
        "course_pace_publish",
        "CoursePace",
        pace_id,
        None,
        now,
    )
    .await?;
    run_publish_progress(&mut tx, shard, &progress, pace_id, enrollment_ids, run_at, now).await?;
    tx.commit().await?;
    Ok(progress)
}

/// `CoursePace#run_publish_progress`: `progress.process_job(pace, :publish)`
/// as the pace's publish singleton.
pub async fn run_publish_progress(
    conn: &mut canvas_db::PgConnection,
    shard: i64,
    progress: &canvas_jobs::progress::Progress,
    pace_id: i64,
    enrollment_ids: Option<Vec<i64>>,
    run_at: chrono::NaiveDateTime,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_jobs::queue::OnConflict;
    use canvas_jobs::ruby::{
        RubyValue, Target, progress_job_options, progress_process_job, shard_id_from_default,
    };

    let global_id = canvas_db::shards::global_id(shard, pace_id);
    let mut opts = progress_job_options(shard_id_from_default(shard));
    opts.run_at = Some(run_at);
    opts.singleton = Some(format!("course_pace_publish:{global_id}"));
    opts.on_conflict = Some(OnConflict::Overwrite);
    let enr_val = match enrollment_ids {
        Some(ids) => RubyValue::Array(ids.into_iter().map(RubyValue::Int).collect()),
        None => RubyValue::Nil,
    };
    progress_process_job(
        conn,
        progress,
        Target::ActiveRecord {
            class: "CoursePace".into(),
            id: pace_id,
        },
        "publish",
        vec![],
        vec![("enrollment_ids".into(), enr_val)],
        opts,
        false,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    Ok(())
}
