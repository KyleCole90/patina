//! Periodic retention jobs. Delete bounded batches, respecting the same
//! strict cutoffs as ActiveRecord's exclusive ranges.
use super::Call;
use super::parse::field;
use crate::ruby::RubyValue as R;
use crate::worker::{Env, JobError};
use chrono::{Months, NaiveDateTime, TimeDelta};

pub(super) const TAGS: &[&str] = &[
    "SessionPersistenceToken.delete_expired",
    "ErrorReport.destroy_error_reports",
    "Delayed::Backend::ActiveRecord::Job::Failed.cleanup_old_jobs",
    "ObserverAlert.clean_up_old_alerts",
    "SisBatchError.cleanup_old_errors",
    "SisBatchRollBackData.cleanup_expired_data",
    "AccountReport.delete_old_rows_and_runners",
    "Ignore.cleanup",
];

async fn purge(env: &Env<'_>, table: &str, column: &str, cutoff: NaiveDateTime) -> Result<(), JobError> {
    // Only constants in this module supply SQL identifiers.
    let extra = if table == "account_report_runners" {
        " AND NOT EXISTS (SELECT 1 FROM account_report_rows r WHERE r.account_report_runner_id=account_report_runners.id)"
    } else {
        ""
    };
    let sql = format!(
        "DELETE FROM {table} WHERE id IN
        (SELECT id FROM {table} WHERE {column} < $1 {extra} ORDER BY id LIMIT 10000)"
    );
    while sqlx::query(&sql).bind(cutoff).execute(env.pool).await?.rows_affected() == 10_000 {}
    Ok(())
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let now = env.now();
    let invalid = || JobError::new("Invalid retention cutoff");
    match call.tag.as_str() {
        "SessionPersistenceToken.delete_expired" => {
            let arg = call.args.first().ok_or_else(invalid)?;
            let R::Int(seconds) = field(arg, "value").unwrap_or(arg) else {
                return Err(invalid());
            };
            let delta = TimeDelta::try_seconds(*seconds).ok_or_else(invalid)?;
            purge(
                env,
                "session_persistence_tokens",
                "updated_at",
                now.checked_sub_signed(delta).ok_or_else(invalid)?,
            )
            .await
        }
        "ErrorReport.destroy_error_reports" | "Delayed::Backend::ActiveRecord::Job::Failed.cleanup_old_jobs" => {
            let arg = call.args.first().ok_or_else(invalid)?;
            let cutoff = super::batch::time(Some(field(arg, "utc").unwrap_or(arg))).ok_or_else(invalid)?;
            if call.tag.starts_with("ErrorReport.") {
                purge(env, "error_reports", "created_at", cutoff).await
            } else {
                purge(env, "failed_jobs", "failed_at", cutoff).await
            }
        }
        "ObserverAlert.clean_up_old_alerts" => purge(env, "observer_alerts", "created_at", now - Months::new(6)).await,
        "SisBatchError.cleanup_old_errors" => {
            purge(env, "sis_batch_errors", "created_at", now - TimeDelta::days(30)).await
        }
        "SisBatchRollBackData.cleanup_expired_data" => {
            purge(env, "sis_batch_roll_back_data", "created_at", now - TimeDelta::days(30)).await
        }
        "AccountReport.delete_old_rows_and_runners" => {
            let cutoff = now - TimeDelta::days(28);
            purge(env, "account_report_rows", "created_at", cutoff).await?;
            purge(env, "account_report_runners", "created_at", cutoff).await
        }
        "Ignore.cleanup" => {
            let sql = "DELETE FROM ignores WHERE id IN (
                SELECT i.id FROM ignores i
                LEFT JOIN assignments a ON a.id=i.asset_id AND i.asset_type='Assignment'
                LEFT JOIN quizzes q ON q.id=i.asset_id AND i.asset_type='Quizzes::Quiz'
                LEFT JOIN assessment_requests ar ON ar.id=i.asset_id AND i.asset_type='AssessmentRequest'
                LEFT JOIN submissions s ON ar.asset_id=s.id AND ar.asset_type='Submission'
                LEFT JOIN assignments ara ON ara.id=s.assignment_id
                WHERE (a.id IS NULL AND q.id IS NULL AND ar.id IS NULL)
                OR (a.workflow_state='deleted' AND a.updated_at < $1)
                OR (q.workflow_state='deleted' AND q.updated_at < $1)
                OR (ar.workflow_state='deleted' AND ar.updated_at < $1)
                OR NOT EXISTS (SELECT 1 FROM enrollments e WHERE e.user_id=i.user_id
                    AND e.course_id IN (a.context_id,q.context_id,ara.context_id)
                    AND (e.workflow_state <> 'deleted' OR e.updated_at > $1))
                ORDER BY i.id LIMIT 1000)";
            while sqlx::query(sql)
                .bind(now - Months::new(1))
                .execute(env.pool)
                .await?
                .rows_affected()
                == 1000
            {}
            Ok(())
        }
        _ => unreachable!("unregistered maintenance job"),
    }
}

pub(super) async fn on_permanent_failure(_: &Env<'_>, _: &Call, _: &JobError) -> Result<(), sqlx::Error> {
    Ok(())
}

#[tokio::test]
async fn retention_keeps_boundary_rows_and_referenced_runners() {
    use crate::ruby::{PerformableMethod, RubyJob, naive_utc_to_time_with_zone};
    // Keep the temporary tables and all deletes on a single connection.
    let url = std::env::var("CANVAS_RUST_TEST_DATABASE_URL").unwrap();
    let pool = sqlx::postgres::PgPoolOptions::new().max_connections(1).connect(&url).await.unwrap();
    sqlx::raw_sql(include_str!("retention.sql")).execute(&pool).await.unwrap();
    let flags = canvas_flags::Registry::load(&[], canvas_flags::Environment::Ci).unwrap();
    let env = Env {
        pool: &pool,
        flags: &flags,
        local: true,
        now: &|| "2026-07-01T00:00:00".parse().unwrap(),
    };
    for tag in TAGS {
        let (class, method) = tag.rsplit_once('.').unwrap();
        let mut pm = PerformableMethod::on_class(class, method);
        match method {
            "delete_expired" => pm = pm.arg(R::Int(30 * 86400)),
            "destroy_error_reports" | "cleanup_old_jobs" => {
                pm = pm.arg(naive_utc_to_time_with_zone("2026-04-01T00:00:00".parse().unwrap()));
            }
            _ => {}
        }
        let yaml = RubyJob::PerformableMethod(pm).handler();
        Call::parse(1, None, tag, &yaml).unwrap().perform(&env).await.unwrap();
    }
    for table in [
        "error_reports", "failed_jobs", "session_persistence_tokens", "sis_batch_errors",
        "sis_batch_roll_back_data", "observer_alerts", "account_report_rows", "account_report_runners", "ignores",
    ] {
        let ids: Vec<i64> = sqlx::query_scalar(&format!("SELECT id FROM {table} ORDER BY id")).fetch_all(&pool).await.unwrap();
        let expected = match table {
            "account_report_runners" => vec![2, 3],
            "ignores" => vec![],
            _ => vec![2],
        };
        assert_eq!(ids, expected, "{table}");
    }
}
