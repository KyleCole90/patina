//! HTTP callback, AI provisioning, LTI logout, and CourseProgress LiveEvents jobs.
use super::service;
use crate::job_handlers::Call;
use base64::{Engine, engine::general_purpose::STANDARD};
use canvas_jobs::ruby::RubyValue as R;
use canvas_jobs::worker::{Env, JobError};
use canvas_web_core::{
    aws_sigv4::{self, Creds},
    canvas_http, dynamic_settings,
    routes::{courses, misc::yaml_to_json_simple},
};
use serde_json::{Value, json};

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    match call.tag.as_str() {
        "CanvasHttp.post" => canvas_http_post(env, call).await,
        "CanvasHttp.delete" => canvas_http_delete(env, call).await,
        "AiExperiences::Jobs::AiExperienceProvisionJob.provision_account_for_ai_experiences" => {
            provision_ai_experiences(env, call).await
        }
        "CourseProgress.dispatch_live_event" => course_progress_live_event(env, call).await,
        "Lti::LogoutService::Runner#perform" => lti_logout_runner(env, call).await,
        _ => Err(JobError::new(format!("Unhandled http job: {}", call.tag))),
    }
}

async fn canvas_http_post(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let Some(R::Str(url)) = call.args.first() else {
        return Err(JobError::new("Expected a URL for CanvasHttp.post"));
    };
    let body = match call.keyword("body") {
        Some(R::Str(s)) => s.as_bytes(),
        Some(R::Nil) | None => &[],
        _ => return Err(JobError::new("Expected string body for CanvasHttp.post")),
    };
    let content_type = match call.keyword("content_type") {
        Some(R::Str(s)) => Some(s.as_str()),
        Some(R::Nil) | None => None,
        _ => return Err(JobError::new("Expected string content_type for CanvasHttp.post")),
    };
    if let Some(ct) = content_type {
        canvas_http::post_with_headers(url, &[("Content-Type", ct)], body)
            .await
            .map_err(|error| JobError::new(format!("{error:?}")))?;
    } else if !body.is_empty() {
        canvas_http::post_with_headers(url, &[], body)
            .await
            .map_err(|error| JobError::new(format!("{error:?}")))?;
    } else {
        canvas_http::request_full("POST", url, 4, env.local)
            .await
            .map_err(|error| JobError::new(format!("{error:?}")))?;
    }
    Ok(())
}

async fn canvas_http_delete(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let Some(R::Str(url)) = call.args.first() else {
        return Err(JobError::new("Expected a URL for CanvasHttp.delete"));
    };
    canvas_http::request_full("DELETE", url, 4, env.local)
        .await
        .map_err(|error| JobError::new(format!("{error:?}")))?;
    Ok(())
}

async fn provision_ai_experiences(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let Some(R::ActiveRecord { id, .. }) = call.args.first() else {
        return Err(JobError::new("Expected an account"));
    };
    let root = sqlx::query_scalar::<_, i64>(
        "SELECT COALESCE(NULLIF(root_account_id, 0), id) FROM public.accounts WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(env.pool)
    .await?
    .ok_or_else(|| JobError::not_found("Account"))?;
    let svc = service(env, root).await?;
    canvas_web_submissions::routes::polls_ai::provision_account(&svc.ctx, *id)
        .await
        .map_err(JobError::new)
}

async fn lti_logout_runner(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let Some(R::Hash(entries) | R::HashWithIndifferentAccess(entries)) = call.field("callbacks")
    else {
        return Ok(());
    };
    for (_, val) in entries {
        let R::Str(url) = val else { continue };
        if let Err(err) = canvas_http::get(url, 4, env.local).await {
            tracing::error!(callback = %url, error = ?err, "Failed to call logout callback");
        }
    }
    Ok(())
}

async fn course_progress_live_event(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let Some(R::ActiveRecord { id: prog_id, .. }) = call.args.first() else {
        return Err(JobError::new("Expected a ContextModuleProgression"));
    };
    let row: Option<(i64, i64, String, i64, Option<String>, i64, String, Option<String>)> =
        sqlx::query_as(
            "SELECT c.id, c.account_id, c.name, c.root_account_id, c.sis_source_id,
                    u.id, u.name,
                    (SELECT cc.path FROM public.communication_channels cc
                     WHERE cc.user_id = u.id AND cc.path_type = 'email' AND cc.workflow_state <> 'deleted'
                     ORDER BY cc.position ASC NULLS LAST, cc.id ASC LIMIT 1)
             FROM public.context_module_progressions p
             JOIN public.context_modules cm ON cm.id = p.context_module_id
             JOIN public.courses c ON c.id = cm.context_id AND cm.context_type = 'Course'
             JOIN public.users u ON u.id = p.user_id
             WHERE p.id = $1",
        )
        .bind(prog_id)
        .fetch_optional(env.pool)
        .await?;
    let Some((course_id, account_id, course_name, root_id, sis_source_id, user_id, user_name, email)) =
        row
    else {
        return Err(JobError::not_found("ContextModuleProgression"));
    };
    let svc = service(env, root_id).await?;
    let progress = courses::misc::student_progress(&svc, course_id, user_id, false)
        .await
        .map_err(|e| JobError::new(e.0))?;
    let completed = progress
        .get("completed_at")
        .and_then(Value::as_str)
        .is_some();
    let event_name = if completed {
        "course_completed"
    } else {
        "course_progress"
    };
    let body = json!({
        "progress": progress,
        "user": { "id": user_id, "name": user_name, "email": email },
        "course": {
            "id": course_id,
            "name": course_name,
            "account_id": account_id,
            "sis_source_id": sis_source_id,
        }
    });
    emit_live_event(env, call, root_id, event_name, body).await
}

async fn emit_live_event(
    env: &Env<'_>,
    call: &Call,
    root_account_id: i64,
    event: &str,
    body: Value,
) -> Result<(), JobError> {
    let Some(raw) = dynamic_settings::find(None)
        .tree("private")
        .get_failsafe(Some(env.pool), env.local, "live_events.yml")
        .await
    else {
        return Ok(());
    };
    let doc = yaml_rust2::YamlLoader::load_from_str(&raw)
        .map_err(|_| JobError::new("Invalid live_events.yml"))?;
    let Some(doc) = doc.first() else {
        return Ok(());
    };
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
            let (id, key, session_token) = canvas_web_core::vault::aws_credentials(
                get("vault_credential_path").unwrap(),
                env.local,
            )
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
    let (uuid, guid): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT uuid, lti_guid FROM public.accounts WHERE id = $1")
            .bind(root_account_id)
            .fetch_one(env.pool)
            .await?;
    let base = canvas_db::default_shard_id(env.pool).await? * canvas_core::id::IDS_PER_SHARD;
    let now = env.now().and_utc();
    let data = json!({
        "attributes": {
            "job_id": (base + call.job_id).to_string(),
            "job_tag": call.tag,
            "producer": "canvas",
            "root_account_id": (base + root_account_id).to_string(),
            "root_account_uuid": uuid,
            "root_account_lti_guid": guid,
            "event_name": event,
            "event_time": now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        },
        "body": body,
    });
    let mut random = [0u8; 4];
    getrandom::fill(&mut random).map_err(|_| JobError::new("Cannot generate partition key"))?;
    let payload = json!({
        "StreamName": stream,
        "Records": [{
            "Data": STANDARD.encode(data.to_string()),
            "PartitionKey": (u32::from_le_bytes(random) % 1000).to_string(),
        }]
    })
    .to_string();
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
    let result: Value = serde_json::from_slice(&response.body)
        .map_err(|_| JobError::new("Invalid Kinesis response"))?;
    if result["FailedRecordCount"].as_i64().unwrap_or(0) > 0 {
        return Err(JobError::new("Kinesis record rejected"));
    }
    Ok(())
}
