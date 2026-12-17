//! LiveEvents::Client records for the scheduler and New Quizzes scan retries.
use super::Call;
use base64::{Engine, engine::general_purpose::STANDARD};
use canvas_jobs::worker::{Env, JobError};
use canvas_web_core::{
    aws_sigv4::{self, Creds},
    canvas_http, dynamic_settings,
    routes::misc::yaml_to_json_simple,
};
use serde_json::{Value, json};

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
    let Some(raw) = dynamic_settings::find(None)
        .tree("private")
        .get_failsafe(Some(env.pool), env.local, "live_events.yml")
        .await
    else {
        return Ok(());
    };
    let doc = yaml_rust2::YamlLoader::load_from_str(&raw).map_err(|_| JobError::new("Invalid live_events.yml"))?;
    let Some(doc) = doc.first() else { return Ok(()) };
    let config = yaml_to_json_simple(doc);
    let get = |key: &str| config[key].as_str().filter(|s| !s.is_empty());
    if env.local && config["stub_kinesis"] == true {
        tracing::info!(event, "Stubbed Kinesis record");
        return Ok(());
    }
    let Some(stream) = get("kinesis_stream_name") else {
        return Ok(());
    };
    if get("aws_region").is_none() && get("aws_endpoint").is_none() {
        return Ok(());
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
        _ if env.local && config["custom_aws_credentials"] != true => return Ok(()),
        _ => Creds::from_env().ok_or_else(|| JobError::new("Missing Kinesis credentials"))?,
    };
    let account = canvas_db::accounts::special(env.pool, "default")
        .await?
        .ok_or_else(|| JobError::not_found("Default account"))?;
    let (uuid, guid): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT uuid,lti_guid FROM accounts WHERE id=$1")
            .bind(account.id)
            .fetch_one(env.pool)
            .await?;
    let base = canvas_db::default_shard_id(env.pool).await? * canvas_core::id::IDS_PER_SHARD;
    let now = env.now().and_utc();
    let data = json!({"attributes":{
        "job_id":(base+call.job_id).to_string(),"job_tag":call.tag,"producer":"canvas",
        "root_account_id":(base+account.id).to_string(),"root_account_uuid":uuid,"root_account_lti_guid":guid,
        "event_name":event,"event_time":now.to_rfc3339_opts(chrono::SecondsFormat::Millis,true)
    },"body":body});
    let mut random = [0; 4];
    getrandom::fill(&mut random).map_err(|_| JobError::new("Cannot generate partition key"))?;
    let payload=json!({"StreamName":stream,"Records":[{"Data":STANDARD.encode(data.to_string()),"PartitionKey":(u32::from_le_bytes(random)%1000).to_string()}]}).to_string();
    let headers = aws_sigv4::sign_post(
        &credentials,
        "kinesis",
        region,
        &endpoint,
        &[
            ("content-type", "application/x-amz-json-1.1"),
            ("x-amz-target", "Kinesis_20131202.PutRecords"),
        ],
        payload.as_bytes(),
        now,
    );
    let headers: Vec<_> = headers.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let response = canvas_http::service_request("POST", &endpoint, &headers, payload.as_bytes())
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
