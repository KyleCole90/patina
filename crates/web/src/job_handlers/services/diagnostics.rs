//! Optional Sentry dispatch for failed assignment duplications. Diagnostics
//! must never prevent the timeout transition.
use super::{Env, JobError};
use super::super::periodic::site_feature;
use canvas_web_core::{canvas_http, routes::auth::otp_mail::config_file};
use serde_json::json;
use std::collections::BTreeMap;

pub(super) fn register() {
    let Some(config) = config_file("sentry") else { return };
    if config["dsn"].as_str().is_some_and(|s| !s.is_empty()) {
        canvas_jobs::registry::register_duplicate_reporter(|env, counts| {
            Box::pin(async move {
                if let Err(e) = capture(env, counts).await {
                    tracing::warn!("Failed to report failed duplicates to Sentry: {}", e.message);
                }
            })
        });
    }
}

async fn capture(env: &Env<'_>, counts: BTreeMap<String, usize>) -> Result<(), JobError> {
    if !site_feature(env, "new_quizzes_report_failed_duplicates").await? {
        return Ok(());
    }
    let Some(config) = config_file("sentry") else {
        return Ok(());
    };
    let Some(dsn) = config["dsn"].as_str() else {
        return Ok(());
    };
    let invalid = || JobError::new("invalid Sentry DSN");
    let (scheme, rest) = dsn.split_once("://").ok_or_else(invalid)?;
    let (token, host) = rest.split_once('@').ok_or_else(invalid)?;
    let key = token.split(':').next().ok_or_else(invalid)?;
    let (server, project) = host.trim_end_matches('/').rsplit_once('/').ok_or_else(invalid)?;
    if !matches!(scheme, "https" | "http")
        || key.is_empty()
        || !key.bytes().all(|b| b.is_ascii_alphanumeric())
        || project.parse::<u64>().is_err()
    {
        return Err(invalid());
    }
    let url = format!("{scheme}://{server}/api/{project}/store/");
    let auth = format!("Sentry sentry_version=7, sentry_key={key}");
    let payload = json!({"level":"info","message":"Failed to duplicate assignments","timestamp":env.now().and_utc().timestamp(),
 "environment":crate::dynamic_settings::rails_env(env.local),"contexts":{"context":counts}});
    let response = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        canvas_http::service_request(
            "POST",
            &url,
            &[("Content-Type", "application/json"), ("X-Sentry-Auth", &auth)],
            &serde_json::to_vec(&payload).unwrap(),
        ),
    )
    .await
    .map_err(|_| JobError::new("Sentry timeout"))?
    .map_err(|_| JobError::new("Sentry request failed"))?;
    if !(200..300).contains(&response.status) {
        return Err(JobError::new(format!("Sentry returned {}", response.status)));
    }
    Ok(())
}
