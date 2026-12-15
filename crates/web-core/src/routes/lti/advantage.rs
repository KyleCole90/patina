//! The part of `routes::lti::advantage` other areas use; the rest is in
//! rust/crates/web-lti/src/routes/lti/advantage.rs.

use axum::http::header;
use chrono::{DateTime, Utc};
use serde_json::Value;

use super::crypto::{JwtError, decode_canvas_jwt, json_timestamp};

/// A validated `AdvantageAccessToken`.
pub struct AdvantageToken {
    /// `claim("sub")`: the developer key's global id.
    pub client_id: Value,
    pub scopes: Vec<String>,
}

/// `AdvantageAccessTokenRequestHelper.expected_audience`: the token
/// endpoint on the request's host and the universal grant hosts.
pub fn expected_audience(scheme: &str, host_with_port: &str) -> Vec<String> {
    let mut hosts = vec![host_with_port];
    for h in ["canvas.instructure.com", "sso.canvaslms.com"] {
        if !hosts.contains(&h) {
            hosts.push(h);
        }
    }
    hosts.iter().map(|h| format!("{scheme}://{h}/login/oauth2/token")).collect()
}

/// The `AdvantageClientError` `AdvantageAccessToken#validate!` raises (all
/// of them 401): its `api_message`, and the class and `to_s` (with its
/// causes) `ErrorReport.log_exception` records.
pub struct TokenError {
    pub api_message: String,
    pub report: (&'static str, String),
}

impl TokenError {
    pub fn new(api: &str, report: (&'static str, String)) -> TokenError {
        TokenError { api_message: api.to_string(), report }
    }
}

pub const CLAIMS: &str = "Lti::IMS::AdvantageErrors::InvalidAccessTokenClaims";

/// `AdvantageAccessToken#validate!`
pub fn validate(raw: &str, scheme: &str, host_with_port: &str, now: DateTime<Utc>) -> Result<AdvantageToken, TokenError> {
    let jwt = decode_canvas_jwt(raw, now, false).map_err(|e| match e {
        JwtError::InvalidFormat => {
            use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
            let cause = match raw.split('.').count() {
                3 | 5 => {
                    let mut cause = "Invalid JSON Format".to_owned();
                    for part in raw.split('.').take(2) {
                        let Ok(bytes) = URL_SAFE_NO_PAD.decode(part.trim_end_matches('=')) else {
                            cause.push_str(" caused by invalid base64");
                            break;
                        };
                        if let Err(err) = super::lti_api::parse_json(&bytes) {
                            cause.push_str(&format!(" caused by {}", err.message));
                            break;
                        }
                    }
                    cause
                }
                _ => "Invalid JWT Format. JWT should include 3 or 5 segments.".into(),
            };
            let first = cause.split(" caused by ").next().unwrap_or_default();
            TokenError::new("Invalid access token format", ("Lti::IMS::AdvantageErrors::MalformedAccessToken",
                format!("{first} caused by {first} caused by {cause}")))
        }
        JwtError::UnexpectedAlgorithm => {
            let alg = super::crypto::decode_jwt_unverified(raw).ok()
                .is_some_and(|(header, _)| header["alg"] == "none");
            let msg = if alg { "JSON::JWS::UnexpectedAlgorithm" } else { "Unknown Signature Algorithm" };
            TokenError::new("Access token signature algorithm not allowed", (
                "Lti::IMS::AdvantageErrors::InvalidAccessTokenSignatureType", format!("{msg} caused by {msg} caused by {msg}")))
        }
        JwtError::VerificationFailed | JwtError::InvalidToken(_) => {
            let mut message = "CanvasSecurity::InvalidToken caused by CanvasSecurity::InvalidToken".to_owned();
            if matches!(e, JwtError::InvalidToken(_)) {
                message.push_str(" caused by CanvasSecurity::InvalidToken");
            }
            TokenError::new("Access token invalid - signature likely incorrect", (
                "Lti::IMS::AdvantageErrors::InvalidAccessToken", message))
        }
        JwtError::TokenExpired => TokenError::new(
            "Access token expired",
            (CLAIMS, "CanvasSecurity::TokenExpired caused by CanvasSecurity::TokenExpired".into()),
        ),
    })?;
    // `Canvas::Security::JwtValidator` (require_iss, no jti check, 60 minute iat age)
    let mut errors: Vec<String> = Vec::new();
    let mut missing: Vec<&str> = ["sub", "aud", "exp", "iat", "jti"].into_iter().filter(|k| !jwt.contains_key(*k)).collect();
    if !jwt.contains_key("iss") {
        missing.push("iss");
    }
    if !missing.is_empty() {
        errors.push(format!("the following assertions are missing: {}", missing.join(",")));
    }
    if errors.is_empty() {
        let expected = expected_audience(scheme, host_with_port);
        let aud: Vec<&str> = match jwt.get("aud") {
            Some(Value::String(s)) => vec![s.as_str()],
            Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).collect(),
            _ => vec![],
        };
        if !aud.iter().any(|a| expected.iter().any(|e| e == a)) {
            errors.push("the 'aud' is invalid".into());
        }
    }
    let numeric = |k: &str| jwt.get(k).is_none_or(|v| v.is_number() || v.is_null());
    if !numeric("exp") {
        errors.push("the 'exp' must be a number".into());
    }
    if errors.is_empty() && jwt.get("exp").and_then(json_timestamp).is_some_and(|e| e < now.timestamp()) {
        errors.push("the JWT has expired".into());
    }
    if !numeric("iat") {
        errors.push("the 'iat' must be a number".into());
    }
    if errors.is_empty()
        && let Some(iat) = jwt.get("iat").and_then(json_timestamp)
    {
        if iat < now.timestamp() - 3600 {
            errors.push("the 'iat' must be less than 3600 seconds old".into());
        }
        if iat > now.timestamp() + 30 {
            errors.push("the 'iat' must not be in the future".into());
        }
    }
    if !errors.is_empty() {
        // `InvalidAccessTokenClaims.new(nil, ...)`: its `to_s` is the class name
        return Err(TokenError::new(&format!("Invalid access token field/s: {}", errors.join(" | ")), (CLAIMS, CLAIMS.into())));
    }
    let scopes = match jwt.get("scopes") {
        Some(Value::String(s)) => s.split_whitespace().map(str::to_string).collect(),
        _ => vec![],
    };
    Ok(AdvantageToken { client_id: jwt.get("sub").cloned().unwrap_or(Value::Null), scopes })
}
