//! Delayed::PerformableMethod adapter and persistent MicrosoftSync state machine.
mod graph;
mod steps;
use super::Call;
use canvas_core::yaml::{self, RubyValue as R};
use canvas_jobs::{
    queue::Strand,
    ruby::{self, PerformableMethod, RubyJob, RubyOptions},
    worker::{Env, JobError},
};
use chrono::{Duration, NaiveDateTime};
use serde_json::{Value, json};
use sqlx::Row;

pub(super) const TAGS: &[&str] = &[
    "MicrosoftSync::StateMachineJob#run_later",
    "MicrosoftSync::StateMachineJob#run",
];
type Result<T> = std::result::Result<T, Failure>;

#[derive(Debug)]
struct Failure {
    class: String,
    message: String,
    public: Option<String>,
    status: u16,
    retry: bool,
    delay: Option<i64>,
}
impl Failure {
    fn internal(message: &str) -> Self {
        Self {
            class: "RuntimeError".into(),
            message: message.into(),
            public: None,
            status: 0,
            retry: false,
            delay: None,
        }
    }
    fn cancel(name: &str, public: &str) -> Self {
        let class = format!("MicrosoftSync::{name}");
        Self {
            class: class.clone(),
            public: Some(public.into()),
            ..Self::internal(&class)
        }
    }
    fn retry(message: &str) -> Self {
        Self {
            retry: true,
            ..Self::internal(message)
        }
    }
    fn http(status: u16, after: Option<&str>) -> Self {
        Self {
            status,
            retry: matches!(status, 404 | 408 | 429 | 500..=599),
            delay: after.and_then(|s| s.parse().ok()),
            class: "MicrosoftSync::Errors::HTTPInvalidStatus".into(),
            ..Self::internal(&format!("Microsoft Graph returned HTTP {status}"))
        }
    }
    fn serialize(&self, step: &str) -> String {
        let mut value = json!({"class":self.class,"message":self.message,"extra_metadata":{"step":step}});
        if let Some(msg) = &self.public {
            value["public_message"] = json!(msg);
        }
        value.to_string()
    }
}
impl From<sqlx::Error> for Failure {
    fn from(e: sqlx::Error) -> Self {
        Self::internal(&e.to_string())
    }
}
impl From<Failure> for JobError {
    fn from(e: Failure) -> Self {
        Self::new(e.message)
    }
}

fn text(value: &R) -> Option<&str> {
    match value {
        R::Str(s) | R::Symbol(s) => Some(s),
        _ => None,
    }
}
fn field<'a>(value: &'a R, key: &str) -> Option<&'a R> {
    let pairs = match value {
        R::Object { ivars, .. } | R::Hash(ivars) => ivars,
        _ => return None,
    };
    pairs.iter().find(|(k, _)| text(k) == Some(key)).map(|(_, v)| v)
}
fn sym(key: &str) -> R {
    R::Symbol(key.into())
}
fn decode(raw: Option<&str>) -> Result<R> {
    raw.map(yaml::decode_ruby)
        .transpose()
        .map(|v| v.unwrap_or(R::Nil))
        .map_err(|e| Failure::internal(&format!("Invalid Microsoft sync state: {e:?}")))
}

struct Job<'a> {
    env: &'a Env<'a>,
    group: i64,
    shard: i64,
    strand: String,
}
impl Job<'_> {
    async fn enqueue(&self, step: R, initial: R, run_at: Option<NaiveDateTime>) -> Result<()> {
        let target = canvas_web_core::routes::groups_collab::microsoft_sync_job(self.group, Some(self.strand.clone()));
        let job = PerformableMethod::new(target, "run")
            .arg(step)
            .arg(initial)
            .sender(ruby::Sender::SelfObject);
        let opts = RubyOptions {
            strand: Strand::One(self.strand.clone()),
            shard_id: ruby::shard_id_from_default(self.shard),
            run_at,
            ..Default::default()
        };
        let mut conn = self.env.pool.acquire().await?;
        ruby::enqueue(&mut conn, &RubyJob::PerformableMethod(job), &opts, self.env.now())
            .await
            .map_err(|e| Failure::internal(&format!("sync enqueue: {e:?}")))?;
        Ok(())
    }
    async fn update(&self, state: &str, data: Option<String>) -> Result<bool> {
        Ok(sqlx::query(
            "UPDATE microsoft_sync_groups SET workflow_state=$2,job_state=$3,
            last_error=CASE WHEN $2='completed' THEN NULL ELSE last_error END
            WHERE id=$1 AND workflow_state<>'deleted'",
        )
        .bind(self.group)
        .bind(state)
        .bind(data)
        .execute(self.env.pool)
        .await?
        .rows_affected()
            > 0)
    }
    async fn postpone(&self, id: i64, waiting: &str, initial: &R) -> Result<bool> {
        let jobs = sqlx::query("SELECT id,handler,run_at FROM delayed_jobs WHERE strand=$1 AND id<>$2 ORDER BY id")
            .bind(&self.strand)
            .bind(id)
            .fetch_all(self.env.pool)
            .await?;
        let mut retry = None;
        let mut duplicate = false;
        for row in jobs {
            let Ok(call) = Call::parse(row.try_get("id")?, None, TAGS[1], row.try_get("handler")?) else {
                continue;
            };
            if retry.is_none() && call.args.first().and_then(text) == Some(waiting) {
                retry = Some(row.try_get::<NaiveDateTime, _>("run_at")?);
            }
            if call.args == [R::Nil, initial.clone()] {
                duplicate = true;
            }
        }
        let now = self.env.now();
        if let Some(at) = retry
            && at >= now - Duration::days(1)
            && at <= now + Duration::hours(6)
        {
            if !duplicate {
                self.enqueue(R::Nil, initial.clone(), Some(at + Duration::seconds(1)))
                    .await?;
            }
            return Ok(true);
        }
        self.update("running", None).await?;
        Ok(false)
    }
    async fn delay(&self, step: &str, data: R, retries: R, error: Option<&Failure>, seconds: i64) -> Result<()> {
        let mut fields = vec![
            (sym("step"), sym(step)),
            (sym("data"), data),
            (sym("retries_by_step"), retries),
        ];
        if let Some(e) = error {
            fields.push((sym("retried_on_error"), R::Str(format!("{}: {}", e.class, e.message))));
        }
        let now = self.env.now();
        fields.push((sym("updated_at"), ruby::naive_utc_to_time_with_zone(now)));
        if self
            .update("retrying", Some(yaml::encode_ruby(&R::Hash(fields))))
            .await?
        {
            self.enqueue(
                sym(step),
                R::Nil,
                Some(now + Duration::seconds(seconds.clamp(0, 21600))),
            )
            .await?;
        }
        Ok(())
    }
    async fn run(&self, call: &Call, step: &R, initial: &R, row: sqlx::postgres::PgRow) -> Result<()> {
        if row.try_get::<&str, _>("workflow_state")? == "deleted" {
            return Ok(());
        }
        let mut state = decode(row.try_get("job_state")?)?;
        let waiting = field(&state, "step").and_then(text);
        if text(step) != waiting {
            if step != &R::Nil {
                if field(&state, "restored") == Some(&R::Bool(true)) {
                    return Ok(());
                }
                return Err(Failure::internal("Microsoft sync job step does not match group state"));
            }
            if self.postpone(call.job_id, waiting.unwrap_or_default(), initial).await? {
                return Ok(());
            }
            state = R::Nil;
        }
        if sqlx::query(
            "UPDATE microsoft_sync_groups SET workflow_state='running' WHERE id=$1 AND workflow_state<>'deleted'",
        )
        .bind(self.group)
        .execute(self.env.pool)
        .await?
        .rows_affected()
            == 0
        {
            return Ok(());
        }
        let mut sync = steps::Sync::load(self, &row).await?;
        let mut current = text(step).unwrap_or(if text(initial) == Some("partial") {
            "step_partial_sync"
        } else {
            "step_full_sync_prerequisites"
        });
        let mut data = field(&state, "data").cloned().unwrap_or(R::Nil);
        let retries = field(&state, "retries_by_step").cloned().unwrap_or(R::Nil);
        loop {
            match sync.step(current, &data).await {
                Ok(steps::Next::Continue(next)) => {
                    current = next;
                    data = R::Nil;
                }
                Ok(steps::Next::Delay(next, seconds, value)) => {
                    return self.delay(next, value, retries, None, seconds).await;
                }
                Ok(steps::Next::Ignore) => {
                    self.update("errored", None).await?;
                    return Ok(());
                }
                Ok(steps::Next::Done) => {
                    if self.update("completed", None).await? {
                        sqlx::query("UPDATE microsoft_sync_groups SET last_synced_at=$2,updated_at=$2 WHERE id=$1 AND workflow_state='completed'")
                            .bind(self.group).bind(self.env.now()).execute(self.env.pool).await?;
                    }
                    return Ok(());
                }
                Err(e) => {
                    if current == "step_partial_sync" && e.status == 429 {
                        return self
                            .delay(
                                "step_full_sync_prerequisites",
                                R::Nil,
                                retries,
                                None,
                                e.delay.unwrap_or(15),
                            )
                            .await;
                    }
                    let retry_step = if current == "step_execute_diff" {
                        "step_generate_diff"
                    } else {
                        current
                    };
                    let count = match field(&retries, retry_step) {
                        Some(R::Int(n)) => *n,
                        _ => 0,
                    };
                    if e.retry && (0..3).contains(&count) {
                        let mut items = match retries {
                            R::Hash(items) => items,
                            _ => vec![],
                        };
                        items.retain(|(k, _)| text(k) != Some(retry_step));
                        items.push((R::Str(retry_step.into()), R::Int(count + 1)));
                        let delays =
                            if current == "step_create_team" && (e.status == 404 || e.message == "GroupHasNoOwners") {
                                [30, 90, 270]
                            } else {
                                [15, 60, 300]
                            };
                        return self
                            .delay(
                                retry_step,
                                data,
                                R::Hash(items),
                                Some(&e),
                                e.delay.unwrap_or(delays[count as usize]),
                            )
                            .await;
                    }
                    sqlx::query("UPDATE microsoft_sync_groups SET workflow_state='errored',job_state=NULL,last_error=$2,last_error_report_id=NULL
                        WHERE id=$1 AND workflow_state<>'deleted'").bind(self.group).bind(e.serialize(current)).execute(self.env.pool).await?;
                    return if e.public.is_some() { Ok(()) } else { Err(e) };
                }
            }
        }
    }
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> std::result::Result<(), JobError> {
    let invalid = || JobError::new("Invalid Microsoft sync payload");
    let Some(R::ActiveRecord { class, id }) = field(&call.receiver, "job_state_record") else {
        return Err(invalid());
    };
    if class != "MicrosoftSync::Group"
        || field(&call.receiver, "steps_object").and_then(|s| field(s, "group"))
            != field(&call.receiver, "job_state_record")
    {
        return Err(invalid());
    }
    let row = sqlx::query("SELECT * FROM microsoft_sync_groups WHERE id=$1")
        .bind(id)
        .fetch_optional(env.pool)
        .await?
        .ok_or_else(|| JobError::not_found("MicrosoftSync::Group"))?;
    let shard = call.shard_id.unwrap_or(canvas_db::default_shard_id(env.pool).await?);
    let global = shard * canvas_core::id::IDS_PER_SHARD + id;
    let job = Job {
        env,
        group: *id,
        shard,
        strand: format!("MicrosoftSync::StateMachineJob:MicrosoftSync::Group:{global}"),
    };
    match (call.method.as_str(), call.args.as_slice()) {
        ("run_later", [] | [_]) => {
            job.enqueue(R::Nil, call.args.first().cloned().unwrap_or(R::Nil), None)
                .await?
        }
        ("run", [step, initial]) => job.run(call, step, initial, row).await?,
        _ => return Err(invalid()),
    }
    Ok(())
}
pub(super) async fn on_permanent_failure(_: &Env<'_>, _: &Call, _: &JobError) -> std::result::Result<(), sqlx::Error> {
    Ok(())
}
