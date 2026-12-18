//! `Progress`: the row a long job reports through, which the frontend polls.
//! Its workflow is `queued -> running -> completed | failed`, plus
//! `canceled` and `waiting_for_external_tool`.

use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};
use sqlx::PgConnection;

use crate::job::Job;
use crate::queue::{self, EnqueueError, Enqueued, Options, priority};

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Progress {
    pub id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub user_id: Option<i64>,
    pub tag: String,
    pub completion: Option<f64>,
    pub delayed_job_id: Option<String>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub message: Option<String>,
    /// `serialize :results`: YAML.
    pub results: Option<String>,
}

impl Progress {
    /// `pending?`.
    pub fn pending(&self) -> bool {
        matches!(self.workflow_state.as_str(), "queued" | "running" | "waiting_for_external_tool")
    }

    /// `progress_json` (`Api::V1::Progress`), given `results` decoded from
    /// its YAML and the request's `protocol://host`.
    pub fn json(&self, results: Option<Value>, origin: &str) -> Value {
        let mut h = Map::new();
        h.insert("id".into(), json!(self.id));
        h.insert("context_id".into(), json!(self.context_id));
        h.insert("context_type".into(), json!(self.context_type));
        h.insert("user_id".into(), json!(self.user_id));
        h.insert("tag".into(), json!(self.tag));
        h.insert("completion".into(), json!(self.completion));
        h.insert("workflow_state".into(), json!(self.workflow_state));
        h.insert("created_at".into(), json!(iso8601(self.created_at)));
        h.insert("updated_at".into(), json!(iso8601(self.updated_at)));
        h.insert("message".into(), json!(self.message));
        h.insert("url".into(), json!(format!("{origin}/api/v1/progress/{}", canvas_core::id::GlobalId(self.id).to_param())));
        if let (false, Some(r)) = (self.pending(), results) {
            h.insert("results".into(), r);
        }
        Value::Object(h)
    }
}

fn iso8601(t: NaiveDateTime) -> String {
    t.and_utc().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

const COLUMNS: &str = "id, context_id, context_type, user_id, tag, completion, delayed_job_id, \
     workflow_state, created_at, updated_at, message, results";

/// `Progress.create!(tag:, context:)`.
pub async fn create(
    conn: &mut PgConnection,
    tag: &str,
    context_type: &str,
    context_id: i64,
    user_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<Progress, sqlx::Error> {
    sqlx::query_as(&format!(
        "INSERT INTO progresses (context_id, context_type, user_id, tag, workflow_state, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, 'queued', $5, $5) RETURNING {COLUMNS}"
    ))
    .bind(context_id)
    .bind(context_type)
    .bind(user_id)
    .bind(tag)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn find(conn: &mut PgConnection, id: i64) -> Result<Option<Progress>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {COLUMNS} FROM progresses WHERE id = $1"))
        .bind(id)
        .fetch_optional(conn)
        .await
}

/// `Progress.where(tag:, context_type:, context_id:).last`.
pub async fn last(
    conn: &mut PgConnection,
    tag: &str,
    context_type: &str,
    context_id: i64,
) -> Result<Option<Progress>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM progresses WHERE tag = $1 AND context_type = $2 AND context_id = $3 \
         ORDER BY id DESC LIMIT 1"
    ))
    .bind(tag)
    .bind(context_type)
    .bind(context_id)
    .fetch_optional(conn)
    .await
}

/// A workflow event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Start,
    Complete,
    Fail,
}

impl Event {
    /// The states the event leaves from, and where it goes.
    fn edge(self) -> (&'static [&'static str], &'static str) {
        match self {
            Event::Start => (&["queued"], "running"),
            Event::Complete => (&["running", "waiting_for_external_tool"], "completed"),
            Event::Fail => (&["queued", "running", "waiting_for_external_tool"], "failed"),
        }
    }
}

/// Fire `event` (`progress.start`, `complete`, `fail`). `complete` also
/// sets `completion` to 100. Returns false, changing nothing, when the
/// current state has no such event.
pub async fn fire(conn: &mut PgConnection, id: i64, event: Event, now: NaiveDateTime) -> Result<bool, sqlx::Error> {
    let (from, to) = event.edge();
    let completion = if event == Event::Complete { ", completion = 100.0" } else { "" };
    let done = sqlx::query(&format!(
        "UPDATE progresses SET workflow_state = $2, updated_at = $3{completion} \
         WHERE id = $1 AND workflow_state = ANY($4)"
    ))
    .bind(id)
    .bind(to)
    .bind(now)
    .bind(from)
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// `set_results(results)` for results already written as YAML.
pub async fn set_results(conn: &mut PgConnection, id: i64, yaml: &str, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE progresses SET results = $2, updated_at = $3 WHERE id = $1 AND results IS DISTINCT FROM $2")
        .bind(id)
        .bind(yaml)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
}

/// `update!(workflow_state: "failed", message:)`: a no-op save when nothing changes.
pub async fn cancel(conn: &mut PgConnection, id: i64, message: Option<&str>, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE progresses SET workflow_state = 'failed', message = $2, updated_at = $3 \
         WHERE id = $1 AND (workflow_state <> 'failed' OR message IS DISTINCT FROM $2)",
    )
    .bind(id)
    .bind(message)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

/// `message=` then `save`.
pub async fn set_message(conn: &mut PgConnection, id: i64, message: &str, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE progresses SET message = $2, updated_at = $3 WHERE id = $1 AND message IS DISTINCT FROM $2")
        .bind(id)
        .bind(message)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
}

/// `progress.process_job(target, method, opts)`: enqueue `job` with
/// `max_attempts: 1` and low priority unless `opts` says otherwise, then
/// store the job id on the progress. Rails enqueues after the surrounding
/// transaction commits; a caller that wants that runs this after its commit.
pub async fn process_job(
    conn: &mut PgConnection,
    progress: &Progress,
    job: &Job,
    opts: Options,
    now: NaiveDateTime,
    shard_id: i64,
) -> Result<Enqueued, EnqueueError> {
    let result = queue::enqueue(conn, job, &opts, now, shard_id).await?;
    let job_id = result.id().map(|id| id.to_string());
    if job_id != progress.delayed_job_id {
        sqlx::query("UPDATE progresses SET delayed_job_id = $2, updated_at = $3 WHERE id = $1")
            .bind(progress.id)
            .bind(&job_id)
            .bind(now)
            .execute(&mut *conn)
            .await?;
    }
    if opts.on_conflict == queue::OnConflict::Overwrite && matches!(result, Enqueued::Updated(_)) {
        // `cancel_orphaned_progresses`
        sqlx::query(
            "UPDATE progresses SET workflow_state = 'canceled' \
             WHERE delayed_job_id = $1 AND workflow_state = 'queued' AND id <> $2",
        )
        .bind(&job_id)
        .bind(progress.id)
        .execute(&mut *conn)
        .await?;
    }
    Ok(result)
}

/// `process_job`'s defaults over `Options::default()`.
pub fn job_options() -> Options {
    Options { priority: priority::LOW, max_attempts: 1, ..Options::default() }
}
