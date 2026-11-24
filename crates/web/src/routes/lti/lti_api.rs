//! `LtiApiController` OAuth 1.0a signed service endpoints:
//! - `POST /api/lti/v1/xapi/{token}` (`lti_api#xapi_service`)
//! - `POST /api/lti/v1/caliper/{token}` (`lti_api#caliper_service`)
//! - `POST /api/lti/v1/logout_service/{token}` (`lti_api#logout_service`)
//! - `POST /api/lti/v1/turnitin/outcomes_placement/{tool_id}` (`lti_api#turnitin_outcomes_placement`)

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use canvas_db::lti_rows as db;
use serde_json::json;

use super::crypto::{
    LogoutTokenError, OAuthVerifyError, parse_analytics_token, parse_logout_token, random_uuid_v4,
    verify_oauth_request,
};
use super::ims_services::{ServiceCall, check_and_store_nonce_redis, serve_lti_service};
use super::Outcome;
use crate::AppState;
use crate::api::{ApiError, Fallback};

pub async fn xapi_service(
    State(app): State<AppState>,
    Path(token): Path<String>,
    req: Request,
) -> Response {
    serve_lti_service(app, req, move |call| xapi_action(call, token)).await
}

pub async fn caliper_service(
    State(app): State<AppState>,
    Path(token): Path<String>,
    req: Request,
) -> Response {
    serve_lti_service(app, req, move |call| caliper_action(call, token)).await
}

pub async fn logout_service(
    State(app): State<AppState>,
    Path(token): Path<String>,
    req: Request,
) -> Response {
    serve_lti_service(app, req, move |call| logout_action(call, token)).await
}

pub async fn turnitin_outcomes_placement(
    State(app): State<AppState>,
    Path(tool_id): Path<String>,
    req: Request,
) -> Response {
    serve_lti_service(app, req, move |call| turnitin_action(call, tool_id)).await
}

fn verify_tool_oauth(
    call: &ServiceCall,
    tool: &db::ExternalToolRow,
    consume_nonce: bool,
) -> Result<Result<(), Response>, Fallback> {
    let Some(auth) = call.authorization.as_deref() else {
        return Ok(Err(lti_unauthorized(call, "Invalid authorization header")));
    };
    let now_s = call.now().timestamp();
    let parsed = match verify_oauth_request(
        &call.method,
        &call.full_url,
        auth,
        call.content_type.as_deref(),
        &call.raw_body,
        &tool.shared_secret,
        now_s,
        false,
    ) {
        Ok(p) => p,
        Err(OAuthVerifyError::ExpiredTimestamp) => {
            return Ok(Err(lti_unauthorized(
                call,
                "Timestamp too old or too far in the future, request has expired",
            )));
        }
        Err(_) => {
            return Ok(Err(lti_unauthorized(call, "Invalid authorization header")));
        }
    };
    if consume_nonce {
        let cache_key = format!("nonce:context_external_tool_{}:{}", tool.id, parsed.nonce);
        if !check_and_store_nonce_redis(&cache_key, parsed.timestamp, 90 * 60, now_s)? {
            return Ok(Err(lti_unauthorized(call, "Duplicate nonce detected")));
        }
    }
    Ok(Ok(()))
}

fn lti_unauthorized(call: &ServiceCall, msg: &str) -> Response {
    // Matches `ApplicationController#rescue_expected_error_type` for `BasicLTI::BasicOutcomes::Unauthorized`
    call.json(
        StatusCode::UNAUTHORIZED,
        json!({ "errors": [{ "message": msg }] }),
    )
}

async fn xapi_action(call: ServiceCall, raw_token: String) -> Outcome {
    let tool_id_prefix = raw_token
        .split('-')
        .next()
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let Some(tool) = db::find_external_tool(&call.pool, tool_id_prefix).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(tok) = parse_analytics_token(&raw_token, &call.app.encryption_keys) else {
        return Ok(lti_unauthorized(&call, "Invalid analytics service token"));
    };
    if let Err(res) = verify_tool_oauth(&call, &tool, true)? {
        return Ok(res);
    }

    let media_type = call
        .content_type
        .as_deref()
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if media_type != "application/json" {
        return Ok(StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response());
    }

    let duration_str = call.params.get("result[duration]");
    let url = call.params.get("object[id]");
    log_analytics_page_view(&call, &tool, tok.user_id, tok.course_id, duration_str, url).await?;
    Ok(StatusCode::OK.into_response())
}

async fn caliper_action(call: ServiceCall, raw_token: String) -> Outcome {
    let tool_id_prefix = raw_token
        .split('-')
        .next()
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let Some(tool) = db::find_external_tool(&call.pool, tool_id_prefix).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(tok) = parse_analytics_token(&raw_token, &call.app.encryption_keys) else {
        return Ok(lti_unauthorized(&call, "Invalid analytics service token"));
    };
    if let Err(res) = verify_tool_oauth(&call, &tool, true)? {
        return Ok(res);
    }

    if call.params.get("@type") == Some("http://purl.imsglobal.org/caliper/v1/ViewEvent") {
        let duration_str = call.params.get("duration");
        let url = call.params.get("object[@id]");
        log_analytics_page_view(&call, &tool, tok.user_id, tok.course_id, duration_str, url)
            .await?;
    }
    Ok(StatusCode::OK.into_response())
}

async fn logout_action(call: ServiceCall, raw_token: String) -> Outcome {
    let tool_id_prefix = raw_token
        .split('-')
        .next()
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let Some(tool) = db::find_external_tool(&call.pool, tool_id_prefix).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let tok = match parse_logout_token(&raw_token, &call.app.encryption_keys, call.now().timestamp()) {
        Ok(t) => t,
        Err(LogoutTokenError::Invalid) => {
            return Ok(lti_unauthorized(&call, "Invalid logout service token"));
        }
        Err(LogoutTokenError::Expired) => {
            return Ok(lti_unauthorized(&call, "Logout service token has expired"));
        }
    };
    if !db::pseudonym_exists(&call.pool, tok.pseudonym_id).await? {
        return Ok(call.error(ApiError::NotFound));
    }
    let has_callback = call.params.get("callback").is_some_and(|s| !s.is_empty());
    if let Err(res) = verify_tool_oauth(&call, &tool, !has_callback)? {
        return Ok(res);
    }

    // Storing/reading logout callbacks uses `Rails.cache` (Ruby Marshal `ActiveSupport::Cache::Entry`),
    // which specs read directly via `Lti::LogoutService.get_logout_callbacks`. Fall back to Rails
    // once token + OAuth signature have been verified, unless `callback` is empty.
    if !has_callback {
        return Ok(StatusCode::OK.into_response());
    }
    Err(Fallback("logout_service Rails.cache callback store"))
}

async fn turnitin_action(call: ServiceCall, raw_tool_id: String) -> Outcome {
    let shard = call.default_shard().await?;
    let tid = call.local_id(&raw_tool_id, shard)?;
    let Some(tool) = db::find_external_tool(&call.pool, tid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if let Err(res) = verify_tool_oauth(&call, &tool, false)? {
        return Ok(res);
    }
    // `BasicLTI::BasicOutcomes.decode_source_id` uses `BasicLTI::Sourcedid` encrypted JWT
    // (which specs stub with `allow(BasicLTI::Sourcedid).to receive(...)`) and enqueues
    // `Turnitin::OutcomeResponseProcessor`. After verifying OAuth, fall back to Rails.
    Err(Fallback("turnitin_outcomes_placement sourcedid + processor"))
}

async fn log_analytics_page_view(
    call: &ServiceCall,
    tool: &db::ExternalToolRow,
    user_id: i64,
    course_id: i64,
    duration_str: Option<&str>,
    url: Option<&str>,
) -> Result<(), Fallback> {
    let Some(course) = db::find_course(&call.pool, course_id).await? else {
        return Err(Fallback("analytics course not found"));
    };
    let seconds = duration_str.and_then(parse_iso8601_duration_seconds);
    if let Some(sec) = seconds {
        db::increment_enrollment_activity_time(&call.pool, course.id, user_id, sec).await?;
    }
    let now = call.now_naive();
    let asset_code = format!("context_external_tool_{}", tool.id);
    db::log_asset_user_access(
        &call.pool,
        user_id,
        course.id,
        course.root_account_id,
        &asset_code,
        "external_tools",
        "external_tools",
        now,
    )
    .await?;

    let pv_setting = canvas_db::settings::get(&call.pool, "enable_page_views").await?;
    if pv_setting.as_deref() == Some("db") {
        db::insert_page_view(
            &call.pool,
            &random_uuid_v4(),
            user_id,
            course.id,
            course.account_id,
            url,
            seconds,
            now,
        )
        .await?;
    }
    Ok(())
}

/// Parse ISO 8601 duration (e.g. `"PT10M0S"`, `"PT1H30M"`, `"P1DT2H"`) into total seconds,
/// matching Ruby `Duration.new(str).to_i`.
pub fn parse_iso8601_duration_seconds(s: &str) -> Option<i64> {
    let rest = s.trim().strip_prefix('P')?;
    let mut total: i64 = 0;
    let mut in_time = false;
    let mut num = String::new();
    for ch in rest.chars() {
        if ch == 'T' {
            in_time = true;
            continue;
        }
        if ch.is_ascii_digit() {
            num.push(ch);
            continue;
        }
        let n: i64 = num.parse().ok()?;
        num.clear();
        let mult = match (in_time, ch) {
            (false, 'Y') => 365 * 86_400,
            (false, 'M') => 30 * 86_400,
            (false, 'W') => 7 * 86_400,
            (false, 'D') => 86_400,
            (true, 'H') => 3_600,
            (true, 'M') => 60,
            (true, 'S') => 1,
            _ => return None,
        };
        total += n * mult;
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_iso8601_durations() {
        assert_eq!(parse_iso8601_duration_seconds("PT10M0S"), Some(600));
        assert_eq!(parse_iso8601_duration_seconds("PT1H2M3S"), Some(3723));
        assert_eq!(parse_iso8601_duration_seconds("P2DT1H"), Some(2 * 86400 + 3600));
        assert_eq!(parse_iso8601_duration_seconds("invalid"), None);
    }
}
