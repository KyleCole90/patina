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
        _ => Creds::from_env().ok_or_else(|| JobError::new("Missing Kinesis credentials"))?,
    };
    Ok(Some(Kinesis { stream: stream.to_owned(), region: region.to_owned(), endpoint, credentials }))
}

/// `Delayed::Job#live_events_context`: the running job and `Account.default`.
pub(super) async fn job_context(env: &Env<'_>, call: &Call) -> Result<Map<String, Value>, JobError> {
    let account = canvas_db::accounts::special(env.pool, "default")
        .await?
        .ok_or_else(|| JobError::not_found("Default account"))?;
    let (uuid, guid): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT uuid,lti_guid FROM accounts WHERE id=$1")
            .bind(account.id)
            .fetch_one(env.pool)
            .await?;
    let base = env.current_shard_id().await? * canvas_core::id::IDS_PER_SHARD;
    let Value::Object(context) = json!({
        "job_id":(base+call.job_id).to_string(),"job_tag":call.tag,"producer":"canvas",
        "root_account_id":(base+account.id).to_string(),"root_account_uuid":uuid,"root_account_lti_guid":guid,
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

impl Kinesis {
    /// `PutRecords` in batches, dropping records over the Kinesis size limit.
    pub(super) async fn put(&self, env: &Env<'_>, events: Vec<Value>) -> Result<(), JobError> {
        let mut batch: Vec<Value> = vec![];
        let mut bytes = 0;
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
            if batch.len() == BATCH_RECORDS || bytes + size > BATCH_BYTES {
                self.send(env, std::mem::take(&mut batch)).await?;
                bytes = 0;
            }
            bytes += size;
            batch.push(json!({"Data":STANDARD.encode(data),"PartitionKey":key}));
        }
        if batch.is_empty() { Ok(()) } else { self.send(env, batch).await }
    }

    async fn send(&self, env: &Env<'_>, records: Vec<Value>) -> Result<(), JobError> {
        let payload = json!({"StreamName":self.stream,"Records":records}).to_string();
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
            .map_err(|_| JobError::new("Kinesis request failed"))?;
        if response.status != 200 {
            return Err(JobError::new(format!("Kinesis HTTP {}", response.status)));
        }
        let result: Value =
            serde_json::from_slice(&response.body).map_err(|_| JobError::new("Invalid Kinesis response"))?;
        if result["FailedRecordCount"].as_i64().unwrap_or(0) > 0 {
            return Err(JobError::new("Kinesis record rejected"));
        }
        Ok(())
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
