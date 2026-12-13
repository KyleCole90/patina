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
    LogoutTokenError, OAuthVerifyError, RedisClient, parse_analytics_token, parse_logout_token, random_uuid_v4,
    verify_oauth_request,
};
use super::ims_services::{ServiceCall, check_and_store_nonce_redis, serve_lti_service};
use super::Outcome;
use crate::AppState;
use canvas_core::marshal::{self, Encoding, RHash, Value as M};
use std::io::Read;
use std::rc::Rc;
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
    let (parts, body) = req.into_parts();
    serve_lti_service(app, Request::from_parts(parts.clone(), body), move |call| async move {
        if let Some(message) = request_json_error(&call) {
            return malformed_json(&call, &parts, message).await;
        }
        turnitin_action(call, tool_id).await
    }).await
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

/// Token.parse_and_validate resolves both records before OAuth verification.
async fn analytics_token(call: &ServiceCall, raw_token: &str)
    -> Result<Result<(db::ExternalToolRow, i64, db::CourseRow), Response>, Fallback> {
    let tool_id_prefix = raw_token
        .split('-')
        .next()
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let Some(tool) = db::find_external_tool(&call.pool, tool_id_prefix).await? else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    let Some(tok) = parse_analytics_token(raw_token, &call.app.encryption_keys) else {
        return Ok(Err(lti_unauthorized(call, "Invalid analytics service token")));
    };
    let Some(course) = db::find_course(&call.pool, tok.course_id).await? else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    if !canvas_db::submissions_rows::user_exists(&call.pool, tok.user_id).await? {
        return Ok(Err(call.error(ApiError::NotFound)));
    }
    Ok(Ok((tool, tok.user_id, course)))
}

async fn xapi_action(call: ServiceCall, raw_token: String) -> Outcome {
    let (tool, user, course) = match analytics_token(&call, &raw_token).await? {
        Ok(data) => data,
        Err(res) => return Ok(res),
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
    log_analytics_page_view(&call, &tool, user, &course, duration_str, url).await?;
    Ok((StatusCode::OK, [(axum::http::header::CONTENT_TYPE, "application/json")]).into_response())
}

async fn caliper_action(call: ServiceCall, raw_token: String) -> Outcome {
    let (tool, user, course) = match analytics_token(&call, &raw_token).await? {
        Ok(data) => data,
        Err(res) => return Ok(res),
    };
    if let Err(res) = verify_tool_oauth(&call, &tool, true)? {
        return Ok(res);
    }

    if call.params.get("@type") == Some("http://purl.imsglobal.org/caliper/v1/ViewEvent") {
        let duration_str = call.params.get("duration");
        let url = call.params.get("object[@id]");
        log_analytics_page_view(&call, &tool, user, &course, duration_str, url)
            .await?;
    }
    Ok((StatusCode::OK, [(axum::http::header::CONTENT_TYPE, "application/json")]).into_response())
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

    // `register_logout_callback`. `Rails.cache` is `:null_store` in the test
    // environment: the read is always `{}` and the write is a no-op.
    let callback = call.params.get("callback").unwrap_or("");
    if callback.trim().is_empty() || call.app.test_mode {
        return Ok(StatusCode::OK.into_response());
    }
    // RedisCacheStore fails safe: a lost connection reads nil and skips the write.
    let Some(mut redis) = RedisClient::connect() else {
        return Ok(StatusCode::OK.into_response());
    };
    let key = format!("rails80:logout_service_callbacks_2/{}", tok.pseudonym_id);
    let now = call.now();
    let now = now.timestamp() as f64 + f64::from(now.timestamp_subsec_micros()) / 1e6;
    let mut callbacks = redis.get_bytes(&key).and_then(|e| logout_callbacks(&e, now)).unwrap_or_default();
    if callbacks.iter().any(|(nonce, _)| matches!(nonce, M::Str(s) if s.bytes == tok.nonce.as_bytes())) {
        return Ok(lti_unauthorized(&call, "Logout service token has already been used"));
    }
    callbacks.push((M::str(&tok.nonce, Encoding::Utf8), M::str(callback, Encoding::Utf8)));
    let entry = rails70_cache_entry(&M::Hash(Rc::new(RHash { entries: callbacks, default: None })), now + 86400.0);
    let _ = redis.set_ex(&key, &entry, 86400);
    Ok(StatusCode::OK.into_response())
}

/// `Marshal70WithFallback`: a mark byte (`\x01` when zlib-deflated), then
/// Marshal of `[value, expires_at]`. The shared reader has no Float, so the
/// trailing float is read here. An expired or unreadable entry is a miss.
fn logout_callbacks(entry: &[u8], now: f64) -> Option<Vec<(M, M)>> {
    let dumped = match entry.split_first()? {
        (0, rest) => rest.to_vec(),
        (1, rest) => {
            let mut out = Vec::new();
            flate2::read::ZlibDecoder::new(rest).read_to_end(&mut out).ok()?;
            out
        }
        _ => return None,
    };
    let body = dumped.strip_prefix(b"\x04\x08[\x07")?;
    let at = body.iter().rposition(|&c| c == b'f')?;
    let digits = body.get(at + 2..)?;
    if usize::from(body.get(at + 1)?.checked_sub(5)?) != digits.len() || std::str::from_utf8(digits).ok()?.parse::<f64>().ok()? <= now {
        return None;
    }
    match marshal::decode(&[b"\x04\x08".as_slice(), &body[..at]].concat()).ok()? {
        M::Hash(h) => Some(h.entries.clone()),
        _ => None,
    }
}

/// The uncompressed `Marshal70WithFallback` dump of `[value, expires_at]`,
/// which Rails reads at any size.
fn rails70_cache_entry(value: &M, expires_at: f64) -> Vec<u8> {
    let at = format!("{expires_at}");
    let mut out = b"\x00\x04\x08[\x07".to_vec();
    out.extend_from_slice(&marshal::encode(value)[2..]);
    out.push(b'f');
    out.push(at.len() as u8 + 5);
    out.extend_from_slice(at.as_bytes());
    out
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
    let raw = super::grade_passback::source_param(&call, "lis_result_sourcedid")?;
    use super::grade_passback::Invalid;
    let (_, assignment, user_id, turnitin_enabled) = match super::grade_passback::decode_source_id(&call, &tool, raw).await? {
        Ok(source) => source,
        Err(Invalid::Token) => return Ok(Invalid::token_error(&call)),
        Err(Invalid::Source(_, message)) => return Err(Fallback::raised("BasicLTI::Errors::InvalidSourceId", message.into())),
    };
    let assignment_id = assignment.id;
    let now = call.now().naive_utc();
    if turnitin_enabled {
        // `update_attribute` saves the record: updated_at and a version
        canvas_db::lti13_sourcedid::disable_turnitin(&call.pool, assignment_id, now).await?;
        let post = canvas_db::assignment_versions::load_attrs(&call.pool, assignment_id)
            .await
            .map_err(Fallback::after_write)?;
        let mut tx = call.pool.begin().await.map_err(Fallback::after_write)?;
        // the lazy attribute set lists attributes in the order this path read them
        let read_first = ["context_id", "turnitin_enabled", "context_type", "title", "points_possible", "workflow_state", "id"];
        canvas_db::assignment_versions::insert_version(&mut tx, assignment_id, &post.version_yaml(&read_first), now).await.map_err(Fallback::after_write)?;
        tx.commit().await.map_err(Fallback::after_write)?;
    }
    let body = parse_json(&call.raw_body).map_err(|err| {
        if turnitin_enabled { Fallback::after_write(err) } else { crate::api::raised::before_write(err) }
    })?;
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
    let shard = canvas_db::default_shard_id(&call.pool).await.map_err(Fallback::after_write)?;
    let opts = RubyOptions {
        priority: canvas_jobs::queue::priority::LOW,
        max_attempts: 14,
        shard_id: canvas_jobs::ruby::shard_id_from_default(shard),
        ..RubyOptions::default()
    };
    let mut conn = call.pool.acquire().await.map_err(Fallback::after_write)?;
    canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(call.json(StatusCode::OK, json!({})))
}

/// JSON.parse on the raw body (independent of ActionDispatch parameters).
/// Oj's compatibility parser supplies the cause recorded by Rails for
/// malformed request bodies. EOF points at the final byte already read.
pub(super) fn parse_json(body: &[u8]) -> Result<serde_json::Value, crate::after_write::RubyError> {
    serde_json::from_slice(body).map_err(|err| {
        let json_error = |message| crate::after_write::RubyError { class: "JSON::ParserError", message };
        if body.is_empty() {
            return json_error("An empty string is not a valid JSON string.".into());
        }
        let text = String::from_utf8_lossy(body);
        let line = err.line();
        let mut col = err.column().max(1);
        let trimmed = text.trim_start();
        let mut after = "";
        let (what, code) = if err.to_string().starts_with("trailing characters") {
            col = text.lines().nth(line.saturating_sub(1)).unwrap_or_default().get(..col-1)
                .unwrap_or_default().trim_end().len() + 1;
            ("unexpected characters after the JSON document", 870)
        } else if !trimmed.starts_with(['{', '[', '"', '-']) && !trimmed.as_bytes().first().is_some_and(u8::is_ascii_digit) {
            col = 1;
            ("Empty input", 1239)
        } else if err.to_string().starts_with("key must be a string") {
            ("unexpected character", 931)
        } else {
            if trimmed.starts_with('[') {
                after = "[0]";
            } else if let Some((prefix, _)) = text.rsplit_once(':') {
                after = prefix.trim_end().trim_end_matches('"').rsplit('"').next().unwrap_or_default();
            }
            if trimmed.ends_with('}') && trimmed.trim_end_matches('}').trim_end().ends_with(':') {
                ("expected hash value, not a hash close", 810)
            } else {
                ("unexpected character", 863)
            }
        };
        json_error(format!("{what} (after {after}) at line {line}, column {col} [parse.c:{code}] in '{text}"))
    })
}

/// Action Dispatch parses application/json before the controller runs.
/// Vendor JSON media types are parsed by the individual LTI services.
pub(super) fn request_json_error(call: &ServiceCall) -> Option<String> {
    if call.raw_body.is_empty() || !call.content_type.as_deref().unwrap_or_default()
        .split(';').next().unwrap_or_default().trim().eq_ignore_ascii_case("application/json") {
        return None;
    }
    let Err(cause) = parse_json(&call.raw_body) else { return None };
    let detail = format!("Error occurred while parsing request parameters caused by {}", cause.message);
    Some(format!("{detail} caused by {detail}"))
}

pub(super) async fn malformed_json(call: &ServiceCall, parts: &axum::http::request::Parts, message: String) -> Outcome {
    crate::api::error_report::capture_at(
        &call.pool, call.now_naive(), parts, "ActionDispatch::Http::Parameters::ParseError",
        &message, vec![], None, Some(String::new()),
    ).await?;
    Ok((StatusCode::BAD_REQUEST, [(axum::http::header::CONTENT_TYPE, "text/html")], "").into_response())
}

/// `JSON.parse` as Ruby holds it.
pub(super) fn ruby_json(v: &serde_json::Value) -> canvas_jobs::ruby::RubyValue {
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

async fn log_analytics_page_view(
    call: &ServiceCall,
    tool: &db::ExternalToolRow,
    user_id: i64,
    course: &db::CourseRow,
    duration_str: Option<&str>,
    url: Option<&str>,
) -> Result<(), Fallback> {
    let seconds = duration_str.and_then(parse_iso8601_duration_seconds);
    if let Some(sec) = seconds {
        db::increment_enrollment_activity_time(&call.pool, course.id, user_id, sec).await.map_err(Fallback::after_write)?;
    }
    let now = call.now_naive();
    let asset_code = format!("context_external_tool_{}", tool.id);
    db::log_asset_access_with_context(
        &call.pool,
        user_id,
        "Course",
        course.id,
        course.root_account_id,
        &asset_code,
        "external_tools",
        "external_tools",
        Some(tool.name.as_str()),
        false,
        now,
    )
    .await.map_err(Fallback::after_write)?;

    let pv_setting = canvas_db::settings::get(&call.pool, "enable_page_views").await.map_err(Fallback::after_write)?;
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
        .await.map_err(Fallback::after_write)?;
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

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    /// Bytes from `SerializerWithFallback[:marshal_7_0]` in Rails 8.0.
    #[test]
    fn logout_callbacks_match_rails_cache_entries() {
        let plain = hex("0004085b077b0649220961623132063a06455449221e68747470733a2f2f742e6578616d706c652f6f75743f783d31063b00546612313739373234373333352e3235");
        let hash = M::Hash(Rc::new(RHash { entries: logout_callbacks(&plain, 0.0).unwrap(), default: None }));
        assert_eq!(rails70_cache_entry(&hash, 1797247335.25), plain);
        assert!(logout_callbacks(&plain, 1797247335.25).is_none(), "expired");

        let deflated = hex("01789c63e18866af66f354e24c4c323462b362730df154623ac59d515252506ca5af5fa2975a91985b9093aa5f390a46c1281805a360148c8251300a46c12818f480cd9a21244dc8d0dcd2dcc8c4dcd8d854cfc814005ca29928");
        let entries = logout_callbacks(&deflated, 0.0).unwrap();
        assert!(matches!(&entries[..], [(M::Str(k), M::Str(v))] if k.bytes == b"ab12" && v.bytes.len() == 3018));
    }
}
