//! LiveEvents::Client records for the scheduler and New Quizzes scan retries.
use super::Call;
use base64::{Engine, engine::general_purpose::STANDARD};
use canvas_jobs::worker::{Env, JobError};
use canvas_web_core::{
    aws_sigv4::{self, Creds},
    canvas_http, dynamic_settings,
    routes::misc::yaml_to_json_simple,
};
use serde_json::{Map, Value, json};

mod scans;
pub(super) const TAGS: &[&str] = &[
    "periodic: Canvas::LiveEvents#heartbeat",
    "Canvas::LiveEvents.heartbeat",
    "YoutubeMigrationService.process_stuck_scans",
];

pub(super) async fn on_permanent_failure(_: &Env<'_>, _: &Call, _: &JobError) -> Result<(), sqlx::Error> {
    Ok(())
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    if call.tag == "YoutubeMigrationService.process_stuck_scans" {
        return scans::process(env, call).await;
    }
    if call.tag == TAGS[0] {
        let job = canvas_jobs::ruby::PerformableMethod::on_module("Canvas::LiveEvents", "heartbeat");
        if !canvas_jobs::periodic::region::send_async(env, job, Some("Canvas::LiveEvents#heartbeat")).await? {
            return Ok(());
        }
    }
    let body = json!({"environment":dynamic_settings::rails_env(env.local),"region_code":"not_configured","region":"not_configured"});
    emit(env, call, "heartbeat", body).await
}

pub(super) async fn emit(env: &Env<'_>, call: &Call, event: &str, body: Value) -> Result<(), JobError> {
    let Some(kinesis) = kinesis(env).await? else { return Ok(()) };
    let context = job_context(env, call).await?;
    kinesis.put(env, vec![record(env, &context, event, body)]).await
}

/// `LiveEvents::Client.config` resolved to a Kinesis stream; `None` when unconfigured or stubbed.
pub(super) struct Kinesis {
    stream: String,
    region: String,
    endpoint: String,
    credentials: Creds,
}

pub(super) async fn kinesis(env: &Env<'_>) -> Result<Option<Kinesis>, JobError> {
    let Some(raw) = dynamic_settings::find(None)
        .tree("private")
        .get_failsafe(Some(env.pool), env.local, "live_events.yml")
        .await
    else {
        return Ok(None);
    };
    let doc = yaml_rust2::YamlLoader::load_from_str(&raw).map_err(|_| JobError::new("Invalid live_events.yml"))?;
    let Some(doc) = doc.first() else { return Ok(None) };
    let config = yaml_to_json_simple(doc);
    let get = |key: &str| config[key].as_str().filter(|s| !s.is_empty());
    if env.local && config["stub_kinesis"] == true {
        tracing::info!("Stubbed Kinesis record");
        return Ok(None);
    }
    let Some(stream) = get("kinesis_stream_name") else {
        return Ok(None);
    };
    if get("aws_region").is_none() && get("aws_endpoint").is_none() {
        return Ok(None);
    }
    let region = get("aws_region").unwrap_or("us-east-1");
    let endpoint = get("aws_endpoint")
        .map(str::to_owned)
        .unwrap_or_else(|| format!("https://kinesis.{region}.amazonaws.com"));
    let credentials = match (get("aws_access_key_id"), get("aws_secret_access_key_dec")) {
        (Some(id), Some(secret)) => Creds {
            access_key_id: id.to_owned(),
            secret_access_key: secret.to_owned(),
            session_token: None,
        },
        _ if config["custom_aws_credentials"] == true && get("vault_credential_path").is_some() => {
            let (id, key, session_token) =
                canvas_web_core::vault::aws_credentials(get("vault_credential_path").unwrap(), env.local)
                    .map_err(|_| JobError::new("Cannot load Kinesis credentials"))?;
            let (Some(access_key_id), Some(secret_access_key)) = (id, key) else {
                return Err(JobError::new("Missing Kinesis credentials"));
            };
            Creds {
                access_key_id,
                secret_access_key,
                session_token,
            }
        }
        _ if env.local && config["custom_aws_credentials"] != true => return Ok(None),
        _ => match Creds::from_env() {
            Some(creds) => creds,
            None => {
                // aws-sdk resolves credentials on the first request, which
                // runs on LiveEvents' async thread: the error is only logged.
                tracing::error!("Exception making LiveEvents async call: unable to sign request without credentials set");
                return Ok(None);
            }
        },
    };
    Ok(Some(Kinesis { stream: stream.to_owned(), region: region.to_owned(), endpoint, credentials }))
}

/// `Delayed::Job#live_events_context`: the running job and `Account.default`.
pub(super) async fn job_context(env: &Env<'_>, call: &Call) -> Result<Map<String, Value>, JobError> {
    // Built in the worker's `around(:perform)`, before `job.current_shard`
    // is activated: the job row's global id is on the jobs (default) shard,
    // and `Account.default` lives on `Shard.birth`.
    let login = env.login_pool();
    let account = canvas_db::accounts::special(&login, "default")
        .await?
        .ok_or_else(|| JobError::not_found("Default account"))?;
    let (uuid, guid): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT uuid,lti_guid FROM accounts WHERE id=$1")
            .bind(account.id)
            .fetch_one(&login)
            .await?;
    let shard = canvas_db::default_shard_id(&login).await?;
    let global = |id| canvas_db::shards::global_id(shard, id).to_string();
    let Value::Object(context) = json!({
        "job_id":global(call.job_id),"job_tag":call.tag,"producer":"canvas",
        "root_account_id":global(account.id),"root_account_uuid":uuid,"root_account_lti_guid":guid,
    }) else {
        unreachable!()
    };
    Ok(context)
}

/// `LiveEvents::Client#post_event`'s record: CONTEXT plus the event name and time.
pub(super) fn record(env: &Env<'_>, context: &Map<String, Value>, event: &str, body: Value) -> Value {
    let mut attributes = context.clone();
    attributes.insert("event_name".into(), event.into());
    let now = env.now().and_utc();
    attributes.insert("event_time".into(), now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true).into());
    json!({"attributes":attributes,"body":body})
}

/// `Canvas::LiveEvents.post_event_stringified`: nil body values dropped and
/// `*_id`/`*_ids` integers turned into strings in BODY and CONTEXT.
pub(super) fn stringified(env: &Env<'_>, context: &Map<String, Value>, event: &str, mut body: Value) -> Value {
    if let Value::Object(map) = &mut body {
        map.retain(|_, v| !v.is_null());
    }
    stringify_ids(&mut body);
    let mut context = Value::Object(context.clone());
    stringify_ids(&mut context);
    let Value::Object(context) = context else { unreachable!() };
    record(env, &context, event, body)
}

/// `StringifyIds.recursively_stringify_ids`.
pub(super) fn stringify_ids(value: &mut Value) {
    fn id_key(key: &str, suffix: &str) -> bool {
        let key = key.to_ascii_lowercase();
        key == suffix || key.ends_with(&format!("_{suffix}"))
    }
    let string = |v: &mut Value| {
        if v.is_i64() || v.is_u64() {
            *v = Value::String(v.to_string());
        }
    };
    match value {
        Value::Object(map) => {
            for (key, v) in map.iter_mut() {
                if id_key(key, "id") {
                    string(v);
                } else if id_key(key, "ids") && let Value::Array(ids) = v {
                    ids.iter_mut().for_each(string);
                }
                if v.is_object() || v.is_array() {
                    stringify_ids(v);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(stringify_ids),
        _ => {}
    }
}

/// `LiveEvents::AsyncWorker`'s limits.
const RECORD_SIZE_LIMIT: usize = 1_000_000;
const BATCH_BYTES: usize = 5_000_000;
const BATCH_RECORDS: usize = 500;
const RETRY_LIMIT: u32 = 3;
/// aws-sdk-core's legacy retry mode: 3 retries, `2**n * 0.3s` apart.
const SDK_RETRIES: u32 = 3;

struct Pending {
    data: String,
    key: String,
    size: usize,
    event: String,
    retries: u32,
}

/// Why a `PutRecords` call raised after the SDK's own retries.
enum SendError {
    Network(String),
    Service(u16, String),
}

impl Kinesis {
    /// `LiveEvents::Client#post_event` for each event, then the
    /// `AsyncWorker` thread's sends. Rails posts from that thread, so a
    /// Kinesis failure never fails the job: it is logged and the records are
    /// retried or dropped as `AsyncWorker#process_results` does.
    pub(super) async fn put(&self, env: &Env<'_>, events: Vec<Value>) -> Result<(), JobError> {
        let mut queue = std::collections::VecDeque::new();
        for event in events {
            let data = event.to_string();
            let mut random = [0; 4];
            getrandom::fill(&mut random).map_err(|_| JobError::new("Cannot generate partition key"))?;
            let key = (u32::from_le_bytes(random) % 1000).to_string();
            let size = data.len() + key.len();
            if size > RECORD_SIZE_LIMIT {
                tracing::error!("Record size greater than {RECORD_SIZE_LIMIT}");
                continue;
            }
            let name = event["attributes"]["event_name"].as_str().unwrap_or("event_name_not_found").to_string();
            queue.push_back(Pending { data, key, size, event: name, retries: 0 });
        }
        while !queue.is_empty() {
            let mut batch = vec![];
            let mut bytes = 0;
            while let Some(next) = queue.front() {
                if batch.len() == BATCH_RECORDS || (!batch.is_empty() && bytes + next.size > BATCH_BYTES) {
                    break;
                }
                bytes += next.size;
                batch.push(queue.pop_front().unwrap());
            }
            let results = match self.send(env, &batch).await {
                Ok(results) => results,
                Err(SendError::Network(e) | SendError::Service(_, e)) => {
                    tracing::error!("Exception making LiveEvents async call: {e}");
                    continue;
                }
            };
            for (mut record, result) in batch.into_iter().zip(results) {
                let Some(code) = result["ErrorCode"].as_str().filter(|c| !c.is_empty()) else { continue };
                // `next unless @retry_throttled_events`: Canvas sets it to
                // `Setting.get(..., true) == true`, and Setting.get returns a
                // String, so throttled records are always dropped.
                if code == "ProvisionedThroughputExceededException" {
                    continue;
                }
                record.retries += 1;
                if record.retries <= RETRY_LIMIT {
                    queue.push_back(record);
                } else {
                    tracing::error!(
                        "Error posting event {} with partition key {}. Error Code: {code} | Error Message: This record has failed too many times an will no longer be retried. {}",
                        record.event,
                        record.key,
                        result["ErrorMessage"].as_str().unwrap_or_default()
                    );
                }
            }
        }
        Ok(())
    }

    /// One `PutRecords` call with the SDK's retries; returns its per-record results.
    async fn send(&self, env: &Env<'_>, batch: &[Pending]) -> Result<Vec<Value>, SendError> {
        let records: Vec<Value> =
            batch.iter().map(|r| json!({"Data":STANDARD.encode(&r.data),"PartitionKey":r.key})).collect();
        let payload = json!({"StreamName":self.stream,"Records":records}).to_string();
        let mut attempt = 0;
        loop {
            let error = match self.request(env, &payload).await {
                Ok(results) => return Ok(results),
                Err(e) => e,
            };
            let retryable = match &error {
                SendError::Network(_) => true,
                SendError::Service(status, _) => *status >= 500 || *status == 429,
            };
            if !retryable || attempt == SDK_RETRIES {
                return Err(error);
            }
            tokio::time::sleep(std::time::Duration::from_millis(300 << attempt)).await;
            attempt += 1;
        }
    }

    async fn request(&self, env: &Env<'_>, payload: &str) -> Result<Vec<Value>, SendError> {
        let headers = aws_sigv4::sign_post(
            &self.credentials,
            "kinesis",
            &self.region,
            &self.endpoint,
            &[
                ("content-type", "application/x-amz-json-1.1"),
                ("x-amz-target", "Kinesis_20131202.PutRecords"),
            ],
            payload.as_bytes(),
            env.now().and_utc(),
        );
        let headers: Vec<_> = headers.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let response = canvas_http::service_request("POST", &self.endpoint, &headers, payload.as_bytes())
            .await
            .map_err(|e| SendError::Network(format!("{e:?}")))?;
        let result: Value = serde_json::from_slice(&response.body).unwrap_or(Value::Null);
        if response.status != 200 {
            let message = result["message"].as_str().or(result["Message"].as_str()).unwrap_or_default();
            return Err(SendError::Service(response.status, message.to_string()));
        }
        Ok(result["Records"].as_array().cloned().unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stringify_ids_matches_ruby() {
        let mut v = json!({"id":1,"user_id":2,"ID":3,"paid":4,"attachment_ids":[5,"6"],"attempt":7,
            "nested":{"course_id":8,"list":[{"group_id":9}]},"root_account_id":null});
        stringify_ids(&mut v);
        assert_eq!(v, json!({"id":"1","user_id":"2","ID":"3","paid":4,"attachment_ids":["5","6"],"attempt":7,
            "nested":{"course_id":"8","list":[{"group_id":"9"}]},"root_account_id":null}));
    }
}
