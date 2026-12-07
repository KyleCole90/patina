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

pub(super) fn verify_tool_oauth(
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

pub(super) fn lti_unauthorized(call: &ServiceCall, msg: &str) -> Response {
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

    // `register_logout_callback` keeps callbacks in `Rails.cache`, which is
    // `:null_store` in the test environment: the read is always `{}` (no
    // reused-token error) and the write is a no-op, then `head :ok`.
    if has_callback && !call.app.test_mode {
        return Err(Fallback("logout_service Rails.cache callback store"));
    }
    Ok(StatusCode::OK.into_response())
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
    // `BasicLTI::BasicOutcomes.decode_source_id`, all reads before any write
    let raw = call.params.get("lis_result_sourcedid").unwrap_or_default();
    let (course_id, assignment_id, user_id) = load_legacy_sourcedid(&call, &tool, raw).await?;
    let found = canvas_db::lti13_sourcedid::load(&call.pool, course_id, assignment_id, user_id).await?;
    let (true, true, Some(turnitin_enabled), Some(tag_url)) = (found.course, found.student, found.assignment_turnitin, found.tag_url) else {
        return Err(Fallback("turnitin_outcomes_placement invalid sourcedid"));
    };
    // `validate!`: the tag still points at the tool
    let tag_url = tag_url.unwrap_or_default();
    let matches = tool.url.as_deref() == Some(tag_url.as_str()) || super::settings::tool_matches_domain(&tool, &tag_url);
    if !matches || tool.workflow_state == "deleted" {
        return Err(Fallback("turnitin_outcomes_placement tool mismatch"));
    }
    let body: serde_json::Value =
        serde_json::from_slice(&call.raw_body).map_err(|_| Fallback("turnitin_outcomes_placement non-JSON body"))?;
    let now = call.now().naive_utc();
    if turnitin_enabled {
        // `update_attribute` saves the record: updated_at and a version
        canvas_db::lti13_sourcedid::disable_turnitin(&call.pool, assignment_id, now).await?;
        let post = canvas_db::assignment_versions::load_attrs(&call.pool, assignment_id)
            .await
            .map_err(|_| Fallback::after_write(Fallback("turnitin_outcomes_placement version yaml")))?;
        let mut tx = call.pool.begin().await?;
        // the lazy attribute set lists attributes in the order this path read them
        let read_first = ["context_id", "turnitin_enabled", "context_type", "title", "points_possible", "workflow_state", "id"];
        canvas_db::assignment_versions::insert_version(&mut tx, assignment_id, &post.version_yaml(&read_first), now).await?;
        tx.commit().await?;
    }
    // `Turnitin::OutcomeResponseProcessor.new(...).delay(max_attempts:, priority: LOW).process`
    use canvas_jobs::ruby::{PerformableMethod, RubyJob, RubyOptions, RubyValue as R};
    let ar = |class: &str, id: i64| R::ActiveRecord { class: class.into(), id };
    let ivars = vec![
        (R::Str("tool".into()), ar("ContextExternalTool", tool.id)),
        (R::Str("assignment".into()), ar("Assignment", assignment_id)),
        (R::Str("user".into()), ar("User", user_id)),
        (R::Str("outcomes_response_json".into()), ruby_json(&body)),
    ];
    let job = RubyJob::PerformableMethod(PerformableMethod::on_object("Turnitin::OutcomeResponseProcessor", ivars, "process")
        // `delay` from the controller, outside production
        .sender(canvas_jobs::ruby::Sender::Other));
    let shard = canvas_db::default_shard_id(&call.pool).await?;
    let opts = RubyOptions {
        priority: canvas_jobs::queue::priority::LOW,
        max_attempts: 14,
        shard_id: canvas_jobs::ruby::shard_id_from_default(shard),
        ..RubyOptions::default()
    };
    let mut conn = call.pool.acquire().await?;
    canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(call.json(StatusCode::OK, json!({})))
}

/// `JSON.parse` as Ruby holds it.
fn ruby_json(v: &serde_json::Value) -> canvas_jobs::ruby::RubyValue {
    use canvas_jobs::ruby::RubyValue as R;
    use serde_json::Value as V;
    match v {
        V::Null => R::Nil,
        V::Bool(b) => R::Bool(*b),
        V::Number(n) => n.as_i64().map(R::Int).unwrap_or_else(|| R::Float(n.as_f64().unwrap_or_default())),
        V::String(s) => R::Str(s.clone()),
        V::Array(a) => R::Array(a.iter().map(ruby_json).collect()),
        V::Object(o) => R::Hash(o.iter().map(|(k, v)| (R::Str(k.clone()), ruby_json(v))).collect()),
    }
}

/// `Sourcedid.load_from_legacy_sourcedid!`: `tool-course-assignment-user-hmac`,
/// signed with any of the encryption keys, from the tool in the path
/// (`decode_source_id` refuses another). Returns course, assignment and user ids.
async fn load_legacy_sourcedid(call: &ServiceCall, tool: &db::ExternalToolRow, raw: &str) -> Result<(i64, i64, i64), Fallback> {
    const FB: Fallback = Fallback("turnitin_outcomes_placement non-legacy sourcedid");
    let parts: Vec<&str> = raw.split('-').collect();
    let [t, c, a, u, sig] = parts.as_slice() else { return Err(FB) };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if ![t, c, a, u].iter().all(|s| digits(s)) || sig.is_empty() || !sig.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Err(FB);
    }
    let payload = format!("{t}-{c}-{a}-{u}");
    let signed = call.app.encryption_keys.iter().any(|k| super::crypto::hmac_sha1_hex(&payload, k) == *sig);
    let parse = |s: &str| s.parse::<i64>().map_err(|_| FB);
    if !signed || parse(t)? != tool.id {
        return Err(Fallback("turnitin_outcomes_placement invalid sourcedid"));
    }
    Ok((parse(c)?, parse(a)?, parse(u)?))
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
        Some(tool.name.as_str()),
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
