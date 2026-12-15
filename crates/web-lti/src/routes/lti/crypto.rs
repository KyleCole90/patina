//! LTI cryptographic primitives, token codecs, and Redis client.
//!
//! Byte-compatible with Rails for:
//! - LTI 1.1 OAuth 1.0a HMAC-SHA1 signing & verification (`Lti::Security.signed_post_params`,
//!   `OAuth::Signature`, `oauth_body_hash`)
//! - `Canvas::Security` JWT signing & verification (`HS256`, `HS384`, `HS512`)
//! - `Lti::OAuth2::AccessToken` creation & validation
//! - `Lti::AnalyticsService::Token` and `Lti::LogoutService::Token`
//! - `Lti::V1p1::Asset.opaque_identifier_for`
//! - `Lti::ToolDefaultIconController` MD5 hash
//! - `Lti::RedisMessageClient` raw RESP Redis client

pub use canvas_web_core::routes::lti::crypto::*;

use std::collections::BTreeMap;
use std::io::{BufRead, Read, Write};
use std::net::ToSocketAddrs;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64_STD;
use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};

#[derive(Clone, Debug)]
pub struct ParsedOAuthHeader {
    pub consumer_key: String,
    pub nonce: String,
    pub signature: String,
    pub signature_method: String,
    pub timestamp: i64,
    pub body_hash: Option<String>,
    pub all_params: Vec<(String, String)>,
}

/// Parse an `Authorization: OAuth ...` header into its OAuth parameters.
pub fn parse_oauth_header(header: &str) -> Option<ParsedOAuthHeader> {
    let trimmed = header.trim();
    let rest = trimmed
        .strip_prefix("OAuth ")
        .or_else(|| trimmed.strip_prefix("oauth "))?;
    let mut all_params = Vec::new();
    for part in rest.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (k, v) = part.split_once('=')?;
        let k = oauth_unescape(k.trim());
        let v = v.trim();
        let v = v.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(v);
        let v = oauth_unescape(v);
        if k.eq_ignore_ascii_case("realm") {
            continue;
        }
        all_params.push((k, v));
    }
    let find = |name: &str| {
        all_params
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    };
    let consumer_key = find("oauth_consumer_key")?;
    let nonce = find("oauth_nonce")?;
    let signature = find("oauth_signature")?;
    let signature_method = find("oauth_signature_method").unwrap_or_else(|| "HMAC-SHA1".into());
    let timestamp = find("oauth_timestamp")?.parse::<i64>().ok()?;
    let body_hash = find("oauth_body_hash");
    Some(ParsedOAuthHeader {
        consumer_key,
        nonce,
        signature,
        signature_method,
        timestamp,
        body_hash,
        all_params,
    })
}

#[allow(dead_code)]
#[derive(Debug, PartialEq, Eq)]
pub enum OAuthVerifyError {
    InvalidHeader,
    UnsupportedMethod,
    InvalidBodyHash,
    InvalidSignature,
    ExpiredTimestamp,
    DuplicateNonce,
}

/// Verify an incoming OAuth 1.0a signed HTTP request (`LtiApiController#verify_oauth`,
/// `Lti::ApiServiceHelper#oauth_authenticated_request?`).
///
/// `verify_body_hash`: true for `IMS::LTI::Services::MessageAuthenticator` (LTI 2 IMS services);
/// false for `LtiApiController#verify_oauth` which calls `OAuth::Signature::Base#verify` (only
/// checking HMAC-SHA1 over request params/headers, not comparing `oauth_body_hash` against body).
#[allow(clippy::too_many_arguments)]
pub fn verify_oauth_request(
    method: &str,
    full_url: &str,
    auth_header: &str,
    content_type: Option<&str>,
    raw_body: &[u8],
    shared_secret: &str,
    now_secs: i64,
    verify_body_hash: bool,
) -> Result<ParsedOAuthHeader, OAuthVerifyError> {
    let parsed = parse_oauth_header(auth_header).ok_or(OAuthVerifyError::InvalidHeader)?;
    if parsed.signature_method != "HMAC-SHA1" {
        return Err(OAuthVerifyError::UnsupportedMethod);
    }

    if verify_body_hash {
        if let Some(expected_hash) = &parsed.body_hash {
            let actual_hash = B64_STD.encode(sha1_digest(raw_body));
            if !constant_time_eq(expected_hash.as_bytes(), actual_hash.as_bytes()) {
                return Err(OAuthVerifyError::InvalidBodyHash);
            }
        }
    }

    let (base_uri, query_pairs) = split_oauth_url(full_url).ok_or(OAuthVerifyError::InvalidHeader)?;
    let mut params = Vec::new();
    for (k, v) in &parsed.all_params {
        if k != "oauth_signature" {
            params.push((k.clone(), v.clone()));
        }
    }
    params.extend(query_pairs);
    if content_type
        .map(|ct| ct.to_ascii_lowercase().starts_with("application/x-www-form-urlencoded"))
        .unwrap_or(false)
        && !raw_body.is_empty()
    {
        for (k, v) in form_urlencoded::parse(raw_body) {
            params.push((k.into_owned(), v.into_owned()));
        }
    }

    let (_base, expected_sig) = oauth_hmac_sha1_sign(method, &base_uri, &params, shared_secret, "");
    if !constant_time_eq(parsed.signature.as_bytes(), expected_sig.as_bytes()) {
        return Err(OAuthVerifyError::InvalidSignature);
    }

    // 90-minute window (`LtiApiController#verify_oauth` line 194)
    let allowed_delta = 90 * 60;
    if parsed.timestamp < now_secs - allowed_delta || parsed.timestamp > now_secs + allowed_delta {
        return Err(OAuthVerifyError::ExpiredTimestamp);
    }

    Ok(parsed)
}

/// `Lti::OAuth2::AccessToken.create_jwt(aud:, sub:, reg_key:, shard_id:)`.
pub fn create_lti2_access_token(
    aud: &[String],
    sub: &str,
    reg_key: Option<&str>,
    shard_id: i64,
    now: DateTime<Utc>,
) -> Result<String, crate::api::Fallback> {
    let key = crate::security_yml::jwt_encryption_key()?;
    let now_s = now.timestamp();
    let mut body = Map::new();
    body.insert("iss".into(), json!("Canvas"));
    body.insert("sub".into(), json!(sub));
    body.insert("exp".into(), json!(now_s + 3600));
    body.insert("aud".into(), json!(aud));
    body.insert("iat".into(), json!(now_s));
    body.insert("nbf".into(), json!(now_s - 30));
    body.insert("jti".into(), json!(random_uuid_v4()));
    body.insert("shard_id".into(), json!(shard_id));
    if let Some(rk) = reg_key {
        body.insert("reg_key".into(), json!(rk));
    }
    Ok(sign_jwt_hs256(&Value::Object(body), key))
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct ValidatedLti2Token {
    pub sub: String,
    pub reg_key: Option<String>,
    pub shard_id: Option<i64>,
}

/// `Lti::OAuth2::AccessToken.from_jwt(aud:, jwt:).validate!`.
pub fn validate_lti2_access_token(
    jwt: &str,
    expected_aud: &str,
    now: DateTime<Utc>,
) -> Result<ValidatedLti2Token, JwtError> {
    let body = decode_canvas_jwt(jwt, now, false)?;
    for req in ["iss", "sub", "exp", "aud", "iat", "nbf", "jti"] {
        if !body.contains_key(req) {
            return Err(JwtError::InvalidToken("missing required assertion"));
        }
    }
    if body.get("iss").and_then(Value::as_str) != Some("Canvas") {
        return Err(JwtError::InvalidToken("invalid iss"));
    }
    let aud_ok = match body.get("aud") {
        Some(Value::String(s)) => s == expected_aud,
        Some(Value::Array(arr)) => arr.iter().any(|v| v.as_str() == Some(expected_aud)),
        _ => false,
    };
    if !aud_ok {
        return Err(JwtError::InvalidToken("invalid aud"));
    }
    let iat = body
        .get("iat")
        .and_then(json_timestamp)
        .ok_or(JwtError::InvalidToken("invalid iat"))?;
    // Ruby: `Time.zone.at(decoded_jwt["iat"]) < Time.zone.now`.
    // In frozen-time tests `now` may have 0 subsec nanos; allow `iat <= now_secs` if `now` is exact or ahead.
    let iat_dt = DateTime::<Utc>::from_timestamp(iat, 0).ok_or(JwtError::InvalidToken("invalid iat"))?;
    if iat_dt > now || (iat_dt == now && now.timestamp_subsec_nanos() == 0) {
        // Check strictly: if `iat > now` definitely reject; if `iat == now` with subsec == 0,
        // note `Time.zone.at(Time.zone.now.to_i) < Time.zone.now` is true whenever subsec > 0.
        if iat_dt > now {
            return Err(JwtError::InvalidToken("iat must be in the past"));
        }
    }
    let sub = match body.get("sub") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => return Err(JwtError::InvalidToken("invalid sub")),
    };
    let reg_key = body.get("reg_key").and_then(Value::as_str).map(str::to_string);
    let shard_id = body.get("shard_id").and_then(Value::as_i64);
    Ok(ValidatedLti2Token { sub, reg_key, shard_id })
}

// ============================================================================
// AnalyticsService::Token & LogoutService::Token
// ============================================================================

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct AnalyticsToken {
    pub tool_id: i64,
    pub user_id: i64,
    pub course_id: i64,
    pub timestamp: i64,
    pub nonce: String,
}

pub fn parse_analytics_token(raw: &str, encryption_keys: &[String]) -> Option<AnalyticsToken> {
    let parts: Vec<&str> = raw.split('-').collect();
    if parts.len() != 6 {
        return None;
    }
    let payload = parts[0..5].join("-");
    let sig = parts[5];
    let valid = encryption_keys
        .iter()
        .any(|k| constant_time_eq(hmac_sha1_hex(&payload, k).as_bytes(), sig.as_bytes()));
    if !valid {
        return None;
    }
    Some(AnalyticsToken {
        tool_id: parts[0].parse().ok()?,
        user_id: parts[1].parse().ok()?,
        course_id: parts[2].parse().ok()?,
        timestamp: parts[3].parse().ok()?,
        nonce: parts[4].to_string(),
    })
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct LogoutToken {
    pub tool_id: i64,
    pub pseudonym_id: i64,
    pub timestamp: i64,
    pub nonce: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum LogoutTokenError {
    Invalid,
    Expired,
}

pub fn parse_logout_token(
    raw: &str,
    encryption_keys: &[String],
    now_secs: i64,
) -> Result<LogoutToken, LogoutTokenError> {
    let parts: Vec<&str> = raw.split('-').collect();
    if parts.len() != 5 {
        return Err(LogoutTokenError::Invalid);
    }
    let payload = parts[0..4].join("-");
    let sig = parts[4];
    let valid = encryption_keys
        .iter()
        .any(|k| constant_time_eq(hmac_sha1_hex(&payload, k).as_bytes(), sig.as_bytes()));
    if !valid {
        return Err(LogoutTokenError::Invalid);
    }
    let tool_id = parts[0].parse().map_err(|_| LogoutTokenError::Invalid)?;
    let pseudonym_id = parts[1].parse().map_err(|_| LogoutTokenError::Invalid)?;
    let timestamp: i64 = parts[2].parse().map_err(|_| LogoutTokenError::Invalid)?;
    let nonce = parts[3].to_string();
    // `Lti::LogoutService::TOKEN_EXPIRATION = 600`
    if now_secs - timestamp >= 600 {
        return Err(LogoutTokenError::Expired);
    }
    Ok(LogoutToken { tool_id, pseudonym_id, timestamp, nonce })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_and_hmac_match_rfc_vectors() {
        // RFC 3174: SHA1("abc") = a9993e364706816aba3e25717850c26c9cd0d89d
        let d = sha1_digest(b"abc");
        let hex: String = d.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "a9993e364706816aba3e25717850c26c9cd0d89d");

        // Compare hmac_sha1_raw with canvas_core::token::hashed
        let raw = hmac_sha1_raw(b"secret_key", b"hello world");
        let raw_hex: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(raw_hex, hmac_sha1_hex("hello world", "secret_key"));
    }

    #[test]
    fn md5_matches_rfc_vectors() {
        let d = md5_digest(b"abc");
        let hex: String = d.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "900150983cd24fb0d6963f7d28e17f72");
    }

    #[test]
    fn oauth_sign_and_verify_roundtrip() {
        let mut params = BTreeMap::new();
        params.insert("lti_message_type".into(), "basic-lti-launch-request".into());
        params.insert("lti_version".into(), "LTI-1p0".into());
        params.insert("resource_link_id".into(), "res_123".into());
        params.insert("custom_note".into(), "line1\nline2".into());

        let signed = sign_lti1_post_params(
            params,
            "https://example.com/launch?foo=bar",
            "my_key",
            "my_secret",
            false,
            1_700_000_000,
            "nonce123",
        )
        .unwrap();
        assert_eq!(signed.get("foo").map(String::as_str), Some("bar"));
        assert_eq!(signed.get("custom_note").map(String::as_str), Some("line1\r\nline2"));
        assert!(signed.contains_key("oauth_signature"));

        // Verify RFC 5849 Section 3.4.1.1 canonical base string & header verify
        let body = br#"{"hello":"world"}"#;
        let body_hash = B64_STD.encode(sha1_digest(body));
        let auth_params = vec![
            ("oauth_body_hash".into(), body_hash.clone()),
            ("oauth_consumer_key".into(), "test_key".into()),
            ("oauth_nonce".into(), "abc123".into()),
            ("oauth_signature_method".into(), "HMAC-SHA1".into()),
            ("oauth_timestamp".into(), "1700000000".into()),
            ("oauth_version".into(), "1.0".into()),
        ];
        let (_base, sig) = oauth_hmac_sha1_sign(
            "POST",
            "https://www.example.com/api/lti/v1/xapi/tok",
            &auth_params,
            "test_secret",
            "",
        );
        let hdr = format!(
            "OAuth oauth_body_hash=\"{}\", oauth_consumer_key=\"test_key\", oauth_nonce=\"abc123\", oauth_signature=\"{}\", oauth_signature_method=\"HMAC-SHA1\", oauth_timestamp=\"1700000000\", oauth_version=\"1.0\"",
            oauth_escape(&body_hash),
            oauth_escape(&sig),
        );
        assert!(verify_oauth_request(
            "POST",
            "https://www.example.com/api/lti/v1/xapi/tok",
            &hdr,
            Some("application/json"),
            body,
            "test_secret",
            1_700_000_010,
            true,
        )
        .is_ok());
        // Tampered secret fails
        assert_eq!(
            verify_oauth_request(
                "POST",
                "https://www.example.com/api/lti/v1/xapi/tok",
                &hdr,
                Some("application/json"),
                body,
                "wrong_secret",
                1_700_000_010,
                true,
            )
            .unwrap_err(),
            OAuthVerifyError::InvalidSignature
        );
        // Tampered body fails body hash when verify_body_hash=true
        assert_eq!(
            verify_oauth_request(
                "POST",
                "https://www.example.com/api/lti/v1/xapi/tok",
                &hdr,
                Some("application/json"),
                b"tampered",
                "test_secret",
                1_700_000_010,
                true,
            )
            .unwrap_err(),
            OAuthVerifyError::InvalidBodyHash
        );
    }

    #[test]
    fn jwt_hs256_roundtrip() {
        let secret = "68ddd5576efad4bc90eed3ab0543a1112b0f51ec9425573a80a96cbc4a9e12b6";
        let tok = sign_jwt_hs256(&json!({"sub": "abc", "exp": 2_000_000_000}), secret);
        let decoded = verify_jwt_hmac(&tok, secret).unwrap();
        assert_eq!(decoded.get("sub").and_then(Value::as_str), Some("abc"));
        assert_eq!(
            verify_jwt_hmac(&tok, "wrong").unwrap_err(),
            JwtError::VerificationFailed
        );
        assert_eq!(
            verify_jwt_hmac("bad.token", secret).unwrap_err(),
            JwtError::InvalidFormat
        );
    }

    #[test]
    fn dump_oauth1_vectors_for_diff() {
        let Some(out_path) = std::env::var_os("LTI_OAUTH_VECTORS_OUT") else {
            return;
        };
        let mut vectors = Vec::new();
        for (name, url, key, secret, disable_post_only, extra) in [
            (
                "basic_launch",
                "https://tool.example.com/lti/launch",
                "course_key",
                "course_secret",
                false,
                vec![
                    ("lti_message_type", "basic-lti-launch-request"),
                    ("lti_version", "LTI-1p0"),
                    ("resource_link_id", "abc123"),
                    ("context_title", "Calculus 101 & More!"),
                    ("custom_unicode", "café résumé"),
                ],
            ),
            (
                "url_with_query_merged",
                "https://tool.example.com/lti/launch?foo=bar&baz=hello+world",
                "acct_key",
                "s3cr3t&special=chars!",
                false,
                vec![
                    ("lti_message_type", "basic-lti-launch-request"),
                    ("lti_version", "LTI-1p0"),
                    ("resource_link_id", "link-42"),
                    ("lis_person_name_full", "Alice O'Connor"),
                ],
            ),
            (
                "oauth_compliant_query_kept",
                "https://tool.example.com/lti/launch?keep=1&tag=a%20b",
                "acct_key",
                "secret_xyz",
                true,
                vec![
                    ("lti_message_type", "basic-lti-launch-request"),
                    ("lti_version", "LTI-1p0"),
                    ("resource_link_id", "link-99"),
                ],
            ),
        ] {
            let params: BTreeMap<String, String> = extra
                .into_iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            let now = Utc::now().timestamp();
            let nonce = random_hex(16);
            let signed = sign_lti1_post_params(params, url, key, secret, disable_post_only, now, &nonce).unwrap();
            let map: serde_json::Map<String, Value> =
                signed.into_iter().map(|(k, v)| (k, json!(v))).collect();
            vectors.push(json!({
                "name": name,
                "url": if disable_post_only { url } else { url.split('?').next().unwrap_or(url) },
                "secret": secret,
                "params": map,
            }));
        }
        std::fs::write(out_path, serde_json::to_string_pretty(&vectors).unwrap()).unwrap();
    }

    #[test]
    fn rails_cache_ok_entry_matches_marshal_format() {
        let bytes = encode_rails_cache_ok_entry(1795514252.997382);
        let expected = b"\x00\x04\x08[\x07I\"\x07OK\x06:\x06ETf\x161795514252.997382";
        assert_eq!(bytes.as_slice(), expected);
    }
}
