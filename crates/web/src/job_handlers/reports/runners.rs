//! Parallel grade exports persist each batch before the last runner assembles the file.
use super::{Result, grades};
use crate::job_handlers::Call;
use canvas_jobs::{
    queue::{Strand, priority},
    ruby::{self, PerformableMethod, RubyJob, RubyOptions, RubyValue as R, Target},
    worker::{Env, JobError},
};
use chrono::NaiveDateTime;
use sqlx::PgPool;

pub(super) const TAG: &str = "AccountReports::GradeReports#run_account_report_runner";

fn record(class: &str, id: i64) -> R {
    R::ActiveRecord {
        class: class.into(),
        id,
    }
}
fn strings(items: &[String]) -> R {
    R::Array(items.iter().cloned().map(R::Str).collect())
}

pub(super) async fn schedule(
    pool: &PgPool,
    report: i64,
    account: i64,
    root: i64,
    shard: i64,
    now: NaiveDateTime,
    plan: grades::Plan,
    multi: bool,
    include_deleted: bool,
    params: &str,
) -> Result<()> {
    let mut tx = pool.begin().await?;
    let n = sqlx::query(
        "UPDATE account_reports SET total_lines=$2,parameters=$3,updated_at=$4
        WHERE id=$1 AND workflow_state='running'",
    )
    .bind(report)
    .bind(plan.batches.len() as i32)
    .bind(params)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    if n.rows_affected() == 0 {
        return Ok(());
    }
    let opts = RubyOptions {
        priority: priority::LOW,
        strand: Strand::N(
            "account_report_runner".into(),
            Some((shard * canvas_core::id::IDS_PER_SHARD + root).to_string()),
        ),
        max_attempts: 2,
        shard_id: ruby::shard_id_from_default(shard),
        ..Default::default()
    };
    let mut ivars = vec![
        (R::Str("account_report".into()), record("AccountReport", report)),
        (R::Str("include_deleted".into()), R::Bool(include_deleted)),
        (R::Str("account".into()), record("Account", account)),
        (R::Str("domain_root_account".into()), record("Account", root)),
    ];
    let mut ids = vec![];
    for batch in &plan.batches {
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO account_report_runners
        (account_report_id,workflow_state,batch_items,created_at,updated_at,ended_at)
        VALUES($1,$2,$3,$4,$4,CASE WHEN $2='completed' THEN $4 END) RETURNING id",
        )
        .bind(report)
        .bind(if batch.is_empty() { "completed" } else { "created" })
        .bind(batch)
        .bind(now)
        .fetch_one(&mut *tx)
        .await?;
        if batch.is_empty() {
            ivars.push((R::Str("runner".into()), record("AccountReportRunner", id)));
        }
        ids.push(id);
    }
    if !multi || plan.batches.iter().any(|b| !b.is_empty()) {
        ivars.push((R::Str("include_integration_id".into()), R::Bool(plan.integration)));
    }
    let (headers, files) = if multi {
        (
            R::Array(vec![]),
            R::Hash(
                plan.headers
                    .iter()
                    .map(|(k, v)| (R::Str(k.clone()), strings(v)))
                    .collect(),
            ),
        )
    } else {
        (strings(&plan.headers[0].1), R::Nil)
    };
    for id in ids {
        let mut job = PerformableMethod::new(
            Target::Object {
                class: "AccountReports::GradeReports".into(),
                ivars: ivars.clone(),
            },
            "run_account_report_runner",
        )
        .arg(record("AccountReportRunner", id))
        .arg(headers.clone())
        .kwarg("files", files.clone())
        .sender(ruby::Sender::SelfObject);
        job.permanent_fail_cb = Some("fail_with_error".into());
        ruby::enqueue(&mut tx, &RubyJob::PerformableMethod(job), &opts, now)
            .await
            .map_err(|e| format!("grade runner: {e:?}"))?;
    }
    tx.commit().await?;
    Ok(())
}

fn headers(value: &R) -> Result<Vec<String>> {
    let R::Array(values) = value else {
        return Err("invalid grade headers".into());
    };
    values
        .iter()
        .map(|v| match v {
            R::Str(s) => Ok(s.clone()),
            _ => Err("invalid grade field".into()),
        })
        .collect()
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> std::result::Result<(), JobError> {
    let [R::ActiveRecord { class, id }, fields] = call.args.as_slice() else {
        return Err(JobError::new("invalid grade runner"));
    };
    if class != "AccountReportRunner" {
        return Err(JobError::new("invalid grade runner record"));
    }
    let Some((report, state, batch)) = sqlx::query_as::<_, (i64, String, Vec<String>)>(
        "SELECT account_report_id,workflow_state,batch_items FROM account_report_runners WHERE id=$1",
    )
    .bind(id)
    .fetch_optional(env.pool)
    .await?
    else {
        return Err(JobError::not_found("AccountReportRunner"));
    };
    if state == "aborted" {
        return Ok(());
    }
    let (account, user, kind, start, status): (i64, i64, String, Option<NaiveDateTime>, String) = sqlx::query_as(
        "SELECT account_id,user_id,report_type,start_at,workflow_state FROM account_reports WHERE id=$1",
    )
    .bind(report)
    .fetch_one(env.pool)
    .await?;
    let now = env.now();
    if matches!(status.as_str(), "aborted" | "deleted" | "error") {
        sqlx::query("UPDATE account_report_runners SET workflow_state='aborted',ended_at=$2,updated_at=$2 WHERE id=$1")
            .bind(id)
            .bind(now)
            .execute(env.pool)
            .await?;
        return Ok(());
    }
    let multi = kind == "mgp_grade_export_csv";
    let result: Result<()> = async {
        let mut rows = vec![];
        if state != "completed" {
            let started = sqlx::query(
                "UPDATE account_report_runners SET workflow_state='running',started_at=$2,updated_at=$2,
                job_ids=CASE WHEN $3=ANY(job_ids) THEN job_ids ELSE array_append(job_ids,$3) END
                WHERE id=$1 AND workflow_state IN ('created','running')",
            )
            .bind(id)
            .bind(now)
            .bind(call.job_id)
            .execute(env.pool)
            .await?;
            if started.rows_affected() == 0 {
                return Ok(());
            }
            let root = canvas_db::accounts_rows::find_account(env.pool, account)
                .await?
                .ok_or("missing account")?
                .resolved_root_account_id();
            let ids = batch.iter().map(|s| s.parse()).collect::<std::result::Result<Vec<i64>, _>>()?;
            let parameters = super::parameters::Parameters::load(env.pool, account, root, user, Some(report), None).await?;
            rows = grades::plan(env.pool, account, root, multi, env.flags, grades::Mode::Batch(&ids), &parameters)
                .await?
                .rows;
        }
        let mut tx = env.pool.begin().await?;
        // Serialize progress and the transition to compiling, so only one runner uploads.
        let running: bool = sqlx::query_scalar("SELECT workflow_state='running' FROM account_reports WHERE id=$1 FOR UPDATE")
            .bind(report)
            .fetch_one(&mut *tx)
            .await?;
        if !running {
            return Ok(());
        }
        if state != "completed" {
            sqlx::query("DELETE FROM account_report_rows WHERE account_report_runner_id=$1")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            for (index, (file, values)) in rows.iter().enumerate() {
                sqlx::query(
                    "INSERT INTO account_report_rows (account_report_id,account_report_runner_id,row_number,row,created_at,file)
                    VALUES($1,$2,$3,$4,$5,$6)",
                )
                .bind(report)
                .bind(id)
                .bind(index as i32)
                .bind(values)
                .bind(now)
                .bind(multi.then_some(file))
                .execute(&mut *tx)
                .await?;
            }
        }
        sqlx::query("UPDATE account_report_runners SET workflow_state='completed',ended_at=$2,updated_at=$2 WHERE id=$1")
            .bind(id)
            .bind(env.now())
            .execute(&mut *tx)
            .await?;
        let (complete, total): (i64, i64) = sqlx::query_as(
            "SELECT count(*) FILTER (WHERE workflow_state='completed'),count(*)
            FROM account_report_runners WHERE account_report_id=$1",
        )
        .bind(report)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE account_reports SET progress=$2,current_line=(SELECT count(*) FROM account_report_rows WHERE account_report_id=$1)
            WHERE id=$1 AND progress < $2",
        )
        .bind(report)
        .bind((100 * complete / total).min(99) as i32)
        .execute(&mut *tx)
        .await?;
        if complete != total {
            tx.commit().await?;
            return Ok(());
        }
        sqlx::query("UPDATE account_reports SET workflow_state='compiling',updated_at=$2 WHERE id=$1")
            .bind(report)
            .bind(env.now())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        let files = match call.keyword("files") {
            Some(R::Hash(pairs)) => pairs
                .iter()
                .map(|(key, value)| {
                    let R::Str(file) = key else { return Err("invalid grade file".into()) };
                    Ok((file.clone(), headers(value)?))
                })
                .collect::<Result<Vec<_>>>()?,
            _ => vec![(String::new(), headers(fields)?)],
        };
        let rows = sqlx::query_as(
            "SELECT COALESCE(file,''),array_replace(row,NULL,'') FROM account_report_rows
            WHERE account_report_id=$1 ORDER BY account_report_runner_id,row_number",
        )
        .bind(report)
        .fetch_all(env.pool)
        .await?;
        let export = grades::compile(
            grades::Plan {
                batches: vec![],
                headers: files,
                integration: false,
                rows,
            },
            multi,
        )?;
        let shard = call.shard_id.unwrap_or(env.current_shard_id().await?);
        super::generate(
            env.pool,
            account,
            user,
            &kind,
            env.flags,
            shard,
            start.unwrap_or(now),
            Some(report),
            Some(export),
            None,
        )
        .await?;
        sqlx::query("DELETE FROM account_report_rows WHERE account_report_id=$1")
            .bind(report)
            .execute(env.pool)
            .await?;
        Ok(())
    }
    .await;
    if let Err(e) = result {
        tracing::error!(runner=id,error=%e,"Grade runner failed");
        sqlx::query("UPDATE account_report_runners SET workflow_state='error',ended_at=$2,updated_at=$2 WHERE id=$1")
            .bind(id)
            .bind(env.now())
            .execute(env.pool)
            .await?;
        super::worker::fail(env, report, call.shard_id).await?;
    }
    Ok(())
}
