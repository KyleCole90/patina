//! The part of `routes::submissions::turnitin_resubmit` other areas use; the rest is in
//! rust/crates/web-submissions/src/routes/submissions/turnitin_resubmit.rs.

use canvas_db::turnitin_rows as tdb;
use canvas_jobs::queue::{Strand, priority};
use canvas_jobs::ruby::{PerformableMethod, RubyJob, RubyOptions, Sender, enqueue};

use crate::api::Fallback;

use tdb::Service;

pub async fn enqueue_plagiarism_job(
    pool: &canvas_db::PgPool,
    service: Service,
    submission_id: i64,
    shard_id: Option<i64>,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let (setting_name, method_name, strand_name) = match service {
        Service::Turnitin => ("turnitin_submission_delay_seconds", "submit_to_turnitin", "turnitin"),
        Service::VeriCite => ("vericite_submission_delay_seconds", "submit_to_vericite", "vericite"),
    };
    let delay: i64 = canvas_db::settings::get(pool, setting_name)
        .await?
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(60);
    let mut conn = pool.acquire().await?;
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_record("Submission", submission_id, method_name).sender(Sender::SelfObject),
    );
    let opts = RubyOptions {
        run_at: Some(now + chrono::TimeDelta::seconds(delay)),
        strand: Strand::N(strand_name.into(), None),
        priority: priority::LOW,
        max_attempts: 2,
        shard_id,
        ..RubyOptions::default()
    };
    enqueue(&mut conn, &job, &opts, now).await.map_err(Fallback::after_write)?;
    Ok(())
}
