//! Downstream jobs from config/initializers/periodic_jobs.rb.
use super::{Call, grading::periods::flag};
use crate::queue::Strand;
use crate::ruby::{self, PerformableMethod, RubyJob, RubyOptions, RubyValue, Sender};
use crate::worker::{Env, JobError};
use canvas_core::yaml::{self, Value};
use chrono::TimeDelta;

mod access_logs;
mod counts;
mod missing;
pub use missing::MISSING as MISSING_SUBMISSION;

pub(super) const TAGS: &[&str] = &[
    "AssetUserAccessLog.compact",
    "ObserverAlert.create_assignment_missing_alerts",
    "ScheduledSmartAlert.queue_current_jobs",
    "Assignment.disable_post_to_sis_if_grading_period_closed",
    "Reporting::CountsReport.process_shard",
];

pub(super) async fn on_permanent_failure(_: &Env<'_>, _: &Call, _: &JobError) -> Result<(), sqlx::Error> {
    Ok(())
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    if !call.args.is_empty() {
        return Err(JobError::new(format!(
            "wrong number of arguments (given {}, expected 0)",
            call.args.len()
        )));
    }
    match call.tag.as_str() {
        "AssetUserAccessLog.compact" => access_logs::run(env, call.shard_id).await,
        "ObserverAlert.create_assignment_missing_alerts" => missing::alerts(env).await,
        "ScheduledSmartAlert.queue_current_jobs" => alerts(env, call.shard_id).await,
        "Assignment.disable_post_to_sis_if_grading_period_closed" => closed_periods(env, call.shard_id).await,
        "Reporting::CountsReport.process_shard" => counts::run(env).await,
        _ => Err(JobError::new(format!("Unregistered job: {}", call.tag))),
    }
}

fn settings(raw: Option<&str>) -> Result<Value, JobError> {
    yaml::decode(raw.unwrap_or("--- {}")).map_err(|e| JobError::new(e.ruby_message()))
}

async fn enqueue(env: &Env<'_>, method: PerformableMethod, opts: RubyOptions) -> Result<(), JobError> {
    let sender = if !env.local {
        Sender::Bypass
    } else if method.method == "process_due_date_reminder" {
        Sender::SameClass
    } else {
        Sender::Other
    };
    let mut conn = env.pool.acquire().await?;
    ruby::enqueue(
        &mut conn,
        &RubyJob::PerformableMethod(method.sender(sender)),
        &opts,
        env.now(),
    )
    .await
    .map_err(|e| JobError::new(format!("{e:?}")))?;
    Ok(())
}

async fn alerts(env: &Env<'_>, shard_id: Option<i64>) -> Result<(), JobError> {
    let roots: Vec<i64> = sqlx::query_scalar("SELECT DISTINCT root_account_id FROM scheduled_smart_alerts")
        .fetch_all(env.pool)
        .await?;
    for root in roots {
        let raw: Option<String> = sqlx::query_scalar("SELECT settings FROM accounts WHERE id=$1")
            .bind(root)
            .fetch_optional(env.pool)
            .await?
            .ok_or_else(|| JobError::not_found("Account"))?;
        let hours = settings(raw.as_deref())?
            .get("smart_alerts_threshold")
            .and_then(Value::as_i64)
            .unwrap_or(36);
        let cutoff = TimeDelta::try_hours(hours)
            .and_then(|offset| env.now().checked_add_signed(offset))
            .ok_or_else(|| JobError::new("Invalid smart alerts threshold"))?;
        let enabled = flag(env, root, "smart_alerts").await?;
        loop {
            let rows: Vec<(i64, String, i64)> = sqlx::query_as(
                "SELECT id,context_type,context_id FROM scheduled_smart_alerts
                 WHERE root_account_id=$1 AND due_at<$2 ORDER BY id LIMIT 1000",
            )
            .bind(root)
            .bind(cutoff)
            .fetch_all(env.pool)
            .await?;
            if rows.is_empty() {
                break;
            }
            for (id, kind, context) in rows {
                if enabled {
                    let method = PerformableMethod::on_module("AssignmentUtil", "process_due_date_reminder")
                        .arg(RubyValue::Str(kind))
                        .arg(RubyValue::Int(context));
                    enqueue(
                        env,
                        method,
                        RubyOptions {
                            shard_id,
                            ..Default::default()
                        },
                    )
                    .await?;
                }
                sqlx::query("DELETE FROM scheduled_smart_alerts WHERE id=$1")
                    .bind(id)
                    .execute(env.pool)
                    .await?;
            }
        }
    }
    Ok(())
}

async fn closed_periods(env: &Env<'_>, shard_id: Option<i64>) -> Result<(), JobError> {
    let now = env.now();
    let periods: Vec<(i64, i64, i64, Option<String>)> = sqlx::query_as(
        "SELECT p.id,p.root_account_id,a.id,a.settings FROM grading_periods p
         JOIN grading_period_groups g ON g.id=p.grading_period_group_id
         JOIN accounts a ON a.id=g.account_id
         WHERE a.root_account_id=0 AND a.id<>0 AND a.workflow_state<>'deleted'
         AND p.workflow_state='active' AND p.close_date BETWEEN $1 AND $2 ORDER BY p.id",
    )
    .bind(now - TimeDelta::hours(1))
    .bind(now)
    .fetch_all(env.pool)
    .await?;
    let base = shard_id.unwrap_or(0) * canvas_core::id::IDS_PER_SHARD;
    for (id, root, account, raw) in periods {
        if settings(raw.as_deref())?
            .get("disable_post_to_sis_when_grading_period_closed")
            .and_then(Value::as_bool)
            != Some(true)
            || !flag(env, account, "disable_post_to_sis_when_grading_period_closed").await?
            || !flag(env, account, "new_sis_integrations").await?
        {
            continue;
        }
        let opts = RubyOptions {
            strand: Strand::N(
                "Assignment#disable_post_to_sis_if_grading_period_closed".into(),
                Some((base + root).to_string()),
            ),
            singleton: Some(format!("disable_post_to_sis_on_grading_period_{}", base + id)),
            shard_id,
            ..Default::default()
        };
        enqueue(
            env,
            PerformableMethod::on_record("GradingPeriod", id, "disable_post_to_sis"),
            opts,
        )
        .await?;
    }
    Ok(())
}
