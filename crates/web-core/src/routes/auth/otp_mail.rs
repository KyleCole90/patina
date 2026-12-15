//! The part of `routes::auth::otp_mail` other areas use; the rest is in
//! rust/crates/web-auth/src/routes/auth/otp_mail.rs.

use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

use crate::api::Fallback;

/// A Ruby exception from the SMTP exchange.
pub fn raised(class: &'static str, message: String) -> Fallback {
    Fallback::raised(class, message)
}

/// Also used by LTI platform notices, which authenticate a tool without a user session.
#[allow(clippy::too_many_arguments)]
pub async fn send_notification(
    app: &crate::AppState, now: chrono::DateTime<chrono::Utc>, request_id: &str,
    global_id: &str, body: &str, kind: &str, to: &str, priority: bool,
) -> Result<(), Fallback> {
    use yaml_rust2::Yaml;
    // `Canvas.load_config_file_or_consul("notification_service", failsafe_cache: true)`
    let conf = match config_file("notification_service") {
        Some(c) => c,
        None => {
            let pool = app.db.default_pool();
            let raw = crate::dynamic_settings::find(None)
                .tree("private")
                .fetch(Some(pool), app.test_mode, "notification_service.yml", Some(None))
                .await
                .ok()
                .flatten()
                .unwrap_or_default();
            yaml_rust2::YamlLoader::load_from_str(&raw).ok().and_then(|d| d.into_iter().next()).unwrap_or(Yaml::Null)
        }
    };
    let blank = match &conf {
        Yaml::Hash(h) => h.is_empty(),
        Yaml::Null | Yaml::BadValue => true,
        Yaml::String(s) => s.trim().is_empty(),
        _ => false,
    };
    if blank {
        return Ok(());
    }
    let s = |k: &str| match &conf[k] {
        Yaml::String(v) => Some(v.clone()).filter(|v| !v.is_empty()),
        Yaml::Integer(i) => Some(i.to_string()),
        _ => None,
    };
    let queue = if priority { s("notification_service_priority_queue_name").or_else(|| s("notification_service_queue_name")) } else { s("notification_service_queue_name") };
    let Some(queue) = queue else { return Ok(()) };
    let region = s("region").unwrap_or_else(|| "us-east-1".into());
    let endpoint = s("endpoint").unwrap_or_else(|| format!("https://sqs.{region}.amazonaws.com"));
    let (key, secret, token) = match (s("access_key_id"), s("secret_access_key")) {
        (Some(k), Some(sec)) => (Some(k), Some(sec), s("session_token")),
        _ => crate::vault::aws_credentials(&s("vault_credential_path").unwrap_or_default(), app.test_mode)?,
    };
    let creds = match (key.filter(|k| !k.is_empty()), secret.filter(|s| !s.is_empty())) {
        (Some(access_key_id), Some(secret_access_key)) => crate::aws_sigv4::Creds { access_key_id, secret_access_key, session_token: token },
        _ => return Err(raised("Aws::Errors::MissingCredentialsError", "unable to sign request without credentials set".into())),
    };
    let url = sqs_call(&creds, &region, &endpoint, "GetQueueUrl", &serde_json::json!({ "QueueName": queue }), now).await?;
    let queue_url = url["QueueUrl"].as_str().unwrap_or_default().to_string();
    let message = serde_json::json!({
        "global_id": global_id,
        "type": kind,
        "message": body,
        "target": to,
        "request_id": request_id,
    });
    sqs_call(&creds, &region, &endpoint, "SendMessage", &serde_json::json!({ "QueueUrl": queue_url, "MessageBody": message.to_string() }), now).await?;
    Ok(())
}

/// One `AmazonSQS.<op>` call (aws-sdk-sqs' JSON protocol).
pub async fn sqs_call(
    creds: &crate::aws_sigv4::Creds,
    region: &str,
    endpoint: &str,
    op: &str,
    body: &serde_json::Value,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<serde_json::Value, Fallback> {
    let body = body.to_string();
    let target = format!("AmazonSQS.{op}");
    let signed = crate::aws_sigv4::sign_post(
        creds,
        "sqs",
        region,
        endpoint,
        &[("content-type", "application/x-amz-json-1.0"), ("x-amz-target", &target)],
        body.as_bytes(),
        now,
    );
    let headers: Vec<(&str, &str)> = signed.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let res = crate::canvas_http::post_with_headers(endpoint, &headers, body.as_bytes())
        .await
        .map_err(|e| raised("Seahorse::Client::NetworkingError", format!("{e:?}")))?;
    let parsed: serde_json::Value = serde_json::from_slice(&res.body).unwrap_or(serde_json::Value::Null);
    if (200..300).contains(&res.status) {
        return Ok(parsed);
    }
    let message = parsed["message"].as_str().or(parsed["Message"].as_str()).unwrap_or_default().to_string();
    Err(raised("Aws::SQS::Errors::ServiceError", message))
}

/// `ConfigFile.load(name)`: the Rails environment's section of
/// `config/<name>.yml`, if any.
pub fn config_file(name: &str) -> Option<yaml_rust2::Yaml> {
    let root = std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into());
    let text = std::fs::read_to_string(std::path::Path::new(&root).join(format!("config/{name}.yml"))).ok()?;
    let doc = yaml_rust2::YamlLoader::load_from_str(&text).ok()?.into_iter().next()?;
    let section = doc[crate::api::outgoing_mail::rails_env().as_str()].clone();
    (!section.is_badvalue() && !section.is_null()).then_some(section)
}
