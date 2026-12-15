//! The part of `routes::sis_jobs::sis_imports` other areas use; the rest is in
//! rust/crates/web-accounts/src/routes/sis_jobs/sis_imports.rs.

use canvas_core::yaml::RubyValue;
use canvas_jobs::queue::priority;
use canvas_jobs::ruby as ruby_jobs;
use canvas_jobs::ruby::{PerformableMethod, RubyJob, RubyOptions};
use crate::api::Fallback;

pub async fn enqueue_sis_batch_job(
    conn: &mut canvas_db::PgConnection,
    account_id: i64,
    run_at: Option<chrono::NaiveDateTime>,
    shard_id: Option<i64>,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let job = RubyJob::SisBatchWork(
        PerformableMethod::on_class("SisBatch", "process_all_for_account").arg(
            RubyValue::ActiveRecord {
                class: "Account".into(),
                id: account_id,
            },
        ),
    );
    let opts = RubyOptions {
        priority: priority::LOW,
        max_attempts: 1,
        singleton: Some(format!("sis_batch:account:{account_id}")),
        run_at,
        shard_id,
        ..RubyOptions::default()
    };
    ruby_jobs::enqueue(conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(())
}
