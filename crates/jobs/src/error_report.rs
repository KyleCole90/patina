//! `Canvas::Errors.capture` for a failed job: the `ErrorReport` rows that
//! Canvas' `Delayed::Worker.lifecycle.before(:error)` callback
//! (config/initializers/delayed_job.rb) and `Progress::Work#on_permanent_failure`
//! write through `ErrorReport.log_exception_from_canvas_errors`.
use canvas_core::yaml::{self, Value as Y};
use canvas_db::PgPool;
use chrono::NaiveDateTime;

use crate::queue::JobRow;
use crate::worker::{JobError, hostname};

/// `ErrorReport#guess_email` for a report with no user. Its domain comes
/// from the web crates' outgoing mail config; no report is written until
/// the server registers it.
static UNKNOWN_EMAIL: std::sync::OnceLock<fn() -> String> = std::sync::OnceLock::new();

pub fn register_unknown_email(f: fn() -> String) {
    UNKNOWN_EMAIL.get_or_init(|| f);
}

/// `ErrorReport.maximum_text_length`.
const MAX_TEXT: usize = 65_535;

/// `CanvasErrors::JobInfo#to_h` plus `team_context`, as
/// `log_exception_from_canvas_errors` merges tags then extras. `kind` is the
/// `capture_exception` type tag; `worker` is nil when the report comes from
/// `Delayed::Worker.current_job` rather than the worker's error callback.
pub fn job_fields(row: &JobRow, kind: Option<&str>, worker: bool) -> Vec<(Y, Y)> {
    let opt = |s: &Option<String>| s.clone().map_or(Y::Nil, Y::Str);
    let run_at = row
        .run_at
        .and_then(|t| yaml::decode(&yaml::encode_ruby(&crate::ruby::naive_utc_to_time_with_zone(t))).ok())
        .unwrap_or(Y::Nil);
    let mut fields = vec![
        ("inst.team", Y::Str("unknown".into())),
        ("process_type", Y::Str("BackgroundJob".into())),
        ("job_tag", opt(&row.tag)),
    ];
    if let Some(kind) = kind {
        fields.push(("type", Y::Str(kind.into())));
    }
    fields.extend([
        ("id", Y::Int(row.id)),
        ("source", opt(&row.source)),
        ("attempts", Y::Int(row.attempts.into())),
        ("strand", opt(&row.strand)),
        ("priority", Y::Int(row.priority.into())),
        (
            "worker_name",
            if worker { Y::Str(format!("{}:{}", hostname(), std::process::id())) } else { Y::Nil },
        ),
        ("handler", opt(&row.handler)),
        ("run_at", run_at),
        ("max_attempts", row.max_attempts.map_or(Y::Nil, |n| Y::Int(n.into()))),
        ("shard_id", row.shard_id.map_or_else(|| Y::Str("default".into()), Y::Int)),
    ]);
    fields.into_iter().map(|(k, v)| (Y::Str(k.into()), v)).collect()
}

/// `CanvasErrors.capture` inside a job, flattened as `tags.merge(extras)`:
/// the team and job tags, the caller's `type` tag, then `JobInfo`'s extras,
/// `Thread.current[:context]` and the caller's data. Outside a job the
/// fields are returned unchanged.
pub fn with_job_context(fields: Vec<(Y, Y)>) -> Vec<(Y, Y)> {
    let Some(row) = crate::worker::current_job() else { return fields };
    let key = |k: &Y| match k {
        Y::Str(s) => s.clone(),
        _ => String::new(),
    };
    let kind = fields.iter().find(|(k, _)| key(k) == "type").and_then(|(_, v)| match v {
        Y::Str(s) => Some(s.clone()),
        _ => None,
    });
    let mut out = job_fields(&row, kind.as_deref(), false);
    if let Some(id) = crate::worker::perform_context() {
        out.extend([
            (Y::Str("request_id".into()), Y::Str(id.to_string())),
            (Y::Str("session_id".into()), Y::Str(format!("{}:{}", hostname(), std::process::id()))),
        ]);
    }
    // A String `type` is `capture_exception`'s tag; a Symbol one is data.
    out.extend(fields.into_iter().filter(|(k, v)| match key(k).as_str() {
        "inst.team" | "request_id" | "session_id" => false,
        "type" => !matches!(v, Y::Str(_)),
        _ => true,
    }));
    out
}

/// `ActiveSupport` `String#truncate(1024, omission: "...<truncated>")`.
fn truncate_1024(s: &str) -> String {
    const OMISSION: &str = "...<truncated>";
    if s.chars().count() <= 1024 {
        return s.to_string();
    }
    let keep: String = s.chars().take(1024 - OMISSION.len()).collect();
    keep + OMISSION
}

/// `ErrorReport::Reporter#log_exception(category, error, fields)` on the
/// connection's shard; returns the new report's local id.
pub async fn log_exception(
    pool: &PgPool,
    category: &str,
    error: &JobError,
    mut fields: Vec<(Y, Y)>,
    now: NaiveDateTime,
) -> Result<Option<i64>, sqlx::Error> {
    let Some(email) = UNKNOWN_EMAIL.get() else { return Ok(None) };
    // `Reporter#log_exception`: each cause appends " caused by <message>"
    // and a "<Caused>" line between the backtraces.
    let full = match &error.cause {
        Some(cause) => format!("{} caused by {cause}", error.message),
        None => error.message.clone(),
    };
    let message = truncate_1024(&full);
    fields.extend([
        (Y::Str("exception_message".into()), Y::Str(message.clone())),
        (Y::Str("hostname".into()), Y::Str(hostname())),
        (Y::Str("pid".into()), Y::Int(std::process::id().into())),
    ]);
    let backtrace = match error.cause {
        Some(_) => format!("<Caused>\n{}", error.backtrace),
        None => error.backtrace.clone(),
    };
    let backtrace: String = backtrace.chars().take(MAX_TEXT - 1).collect();
    sqlx::query_scalar(
        "INSERT INTO error_reports (backtrace, message, created_at, updated_at, email, data, category) \
         VALUES ($1, $2, $3, $3, $4, $5, $6) RETURNING id",
    )
    .bind(backtrace)
    .bind(message)
    .bind(now)
    .bind(email())
    .bind(yaml::encode(&Y::Hash(fields)))
    .bind(category)
    .fetch_one(pool)
    .await
    .map(Some)
}

/// inst-jobs' `before(:error)` callback: `Canvas::Errors.capture(error,
/// JobInfo.new(job, worker).to_h, level)`. Only `:error` level writes a
/// report; `Delayed::Backend::RecordNotFound` and `Delayed::RetriableError`
/// are `:warn` (`:info` through the `:retry` callback).
pub async fn job_failed(pool: &PgPool, row: &JobRow, error: &JobError, now: NaiveDateTime) {
    if error.record_not_found || error.retriable {
        return;
    }
    if let Err(e) = log_exception(pool, &error.class, error, job_fields(row, None, true), now).await {
        tracing::error!(job = row.id, "Failed creating ErrorReport: {e}");
    }
}
