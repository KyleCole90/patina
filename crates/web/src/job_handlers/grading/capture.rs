//! Canvas::Errors.capture outside an HTTP request.
use super::{Env, JobError};
use canvas_core::yaml::{self, Value as Y};
use canvas_web_core::api::error_report::{hostname, unknown_email};

pub(in crate::job_handlers) async fn capture(
    env: &Env<'_>,
    category: &str,
    message: &str,
    fields: Vec<(Y, Y)>,
) -> Result<i64, JobError> {
    let fields = canvas_jobs::error_report::with_job_context(fields);
    capture_in_thread(env, category, message, fields).await
}

/// `Canvas::Errors.capture` from a thread of the job's own
/// (`Parallel.each(in_threads:)`), which has no job or request context.
pub(in crate::job_handlers) async fn capture_in_thread(
    env: &Env<'_>,
    category: &str,
    message: &str,
    mut fields: Vec<(Y, Y)>,
) -> Result<i64, JobError> {
    fields.extend([
        (Y::Str("exception_message".into()), Y::Str(message.into())),
        (Y::Str("hostname".into()), Y::Str(hostname())),
        (Y::Str("pid".into()), Y::Int(std::process::id().into())),
    ]);
    let trace = canvas_jobs::worker::current_ruby_backtrace();
    sqlx::query_scalar(
        "INSERT INTO error_reports (backtrace,message,created_at,updated_at,email,data,category)
         VALUES ($1,$2,$3,$3,$4,$5,$6) RETURNING id"
    )
    .bind(trace)
    .bind(message)
    .bind(env.now())
    .bind(unknown_email())
    .bind(yaml::encode(&Y::Hash(fields)))
    .bind(category)
    .fetch_one(env.pool)
    .await.map_err(JobError::from)
}

pub(super) async fn doc_error(
    env: &Env<'_>,
    job: i64,
    attachment: i64,
    annotation: Option<bool>,
    category: &str,
    message: &str,
) -> Result<(), JobError> {
    let fields = vec![
        (Y::Str("inst.team".into()), Y::Str("unknown".into())),
        (Y::Str("request_id".into()), Y::Str(job.to_string())),
        (
            Y::Str("session_id".into()),
            Y::Str(format!("{}:{}", hostname(), std::process::id())),
        ),
        (Y::Str("type".into()), Y::Symbol("canvadocs".into())),
        (Y::Str("attachment_id".into()), Y::Int(attachment)),
        (
            Y::Str("annotatable".into()),
            annotation.map_or(Y::Nil, Y::Bool),
        ),
    ];
    capture(env, category, message, fields).await.map(|_| ())
}
pub(super) async fn background(
    env: &Env<'_>,
    call: &super::Call,
    team: &str,
    category: &str,
    message: &str,
) -> Result<(), JobError> {
    use canvas_jobs::ruby;
    use sqlx::Row;
    let row=sqlx::query("SELECT source,attempts,strand,priority,handler,run_at,max_attempts FROM delayed_jobs WHERE id=$1").bind(call.job_id).fetch_one(env.pool).await?;
    let run_at = ruby::naive_utc_to_time_with_zone(row.try_get("run_at")?);
    let fields = vec![
        ("inst.team", Y::Str(team.into())),
        ("process_type", Y::Str("BackgroundJob".into())),
        ("job_tag", Y::Str(call.tag.clone())),
        ("id", Y::Int(call.job_id)),
        (
            "source",
            row.try_get::<Option<String>, _>("source")?
                .map_or(Y::Nil, Y::Str),
        ),
        (
            "attempts",
            Y::Int(row.try_get::<i32, _>("attempts")?.into()),
        ),
        (
            "strand",
            row.try_get::<Option<String>, _>("strand")?
                .map_or(Y::Nil, Y::Str),
        ),
        (
            "priority",
            Y::Int(row.try_get::<i32, _>("priority")?.into()),
        ),
        (
            "worker_name",
            Y::Str(format!("{}:{}", hostname(), std::process::id())),
        ),
        ("handler", Y::Str(row.try_get("handler")?)),
        (
            "run_at",
            yaml::decode(&yaml::encode_ruby(&run_at))
                .map_err(|e| JobError::new(e.ruby_message()))?,
        ),
        (
            "max_attempts",
            row.try_get::<Option<i32>, _>("max_attempts")?
                .map_or(Y::Nil, |n| Y::Int(n.into())),
        ),
        (
            "shard_id",
            call.shard_id
                .map_or_else(|| Y::Str("default".into()), Y::Int),
        ),
    ];
    capture(
        env,
        category,
        message,
        fields
            .into_iter()
            .map(|(k, v)| (Y::Str(k.into()), v))
            .collect(),
    )
    .await
    .map(|_| ())
}
