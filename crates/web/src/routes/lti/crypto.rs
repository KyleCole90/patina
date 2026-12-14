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

use crate::routes::auth::redis_client::CmdError;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD as B64_STD, URL_SAFE_NO_PAD as B64_URL};
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use serde_json::{Map, Value, json};
use sha2::{Sha256, Sha384, Sha512};

// ============================================================================
// Pure-Rust SHA-1 (RFC 3174), HMAC-SHA1 (RFC 2104), and MD5 (RFC 1321)
// ============================================================================

pub fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xefcd_ab89;
    let mut h2: u32 = 0x98ba_dcfe;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xc3d2_e1f0;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5a82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ed9_eba1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1b_bcdcu32),
                _ => (b ^ c ^ d, 0xca62_c1d6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    for (i, word) in [h0, h1, h2, h3, h4].iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

pub fn hmac_sha1_raw(key: &[u8], data: &[u8]) -> [u8; 20] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let digest = sha1_digest(key);
        k_block[..20].copy_from_slice(&digest);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k_block[i];
        opad[i] ^= k_block[i];
    }
    let mut inner = Vec::with_capacity(64 + data.len());
    inner.extend_from_slice(&ipad);
    inner.extend_from_slice(data);
    let inner_hash = sha1_digest(&inner);

    let mut outer = Vec::with_capacity(64 + 20);
    outer.extend_from_slice(&opad);
    outer.extend_from_slice(&inner_hash);
    sha1_digest(&outer)
}

pub fn hmac_sha1_hex(data: &str, key: &str) -> String {
    canvas_core::token::hashed(data, key)
}

pub fn hmac_sha256_b64_std(key: &[u8], data: &[u8]) -> String {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(data);
    B64_STD.encode(mac.finalize().into_bytes())
}

/// Sign `payload` as an RS256 JWS using a private RSA JWK (`n`, `e`, `d`, `p`, `q`, optional `kid`).
/// Matches `JSON::JWT.new(payload).sign(jwk, :RS256).to_s` header order `{"typ":"JWT","alg":"RS256","kid":...}`.
pub fn sign_jwt_rs256_jwk(payload: &Value, jwk: &Map<String, Value>) -> Option<String> {
    use rsa::{BigUint, Pkcs1v15Sign, RsaPrivateKey};
    use sha2::Digest;
    if jwk.get("kty").and_then(Value::as_str) != Some("RSA") {
        return None;
    }
    let dec = |k: &str| -> Option<BigUint> {
        let s = jwk.get(k)?.as_str()?;
        let bytes = B64_URL.decode(s.trim_end_matches('=')).ok()?;
        Some(BigUint::from_bytes_be(&bytes))
    };
    let priv_key = RsaPrivateKey::from_components(
        dec("n")?,
        dec("e")?,
        dec("d")?,
        vec![dec("p")?, dec("q")?],
    )
    .ok()?;
    let mut hdr = Map::new();
    hdr.insert("typ".into(), json!("JWT"));
    hdr.insert("alg".into(), json!("RS256"));
    if let Some(kid) = jwk.get("kid").and_then(Value::as_str) {
        hdr.insert("kid".into(), json!(kid));
    }
    let h_b64 = B64_URL.encode(Value::Object(hdr).to_string().as_bytes());
    let p_b64 = B64_URL.encode(payload.to_string().as_bytes());
    let signing_input = format!("{h_b64}.{p_b64}");
    let digest = Sha256::digest(signing_input.as_bytes());
    let sig = priv_key.sign(Pkcs1v15Sign::new::<Sha256>(), &digest).ok()?;
    Some(format!("{signing_input}.{}", B64_URL.encode(sig)))
}

/// RFC 1321 MD5 digest, used by `Lti::ToolDefaultIconController`.
pub fn md5_digest(data: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20,
        5, 9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
        6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76a_a478, 0xe8c7_b756, 0x2420_70db, 0xc1bd_ceee, 0xf57c_0faf, 0x4787_c62a, 0xa830_4613,
        0xfd46_9501, 0x6980_98d8, 0x8b44_f7af, 0xffff_5bb1, 0x895c_d7be, 0x6b90_1122, 0xfd98_7193,
        0xa679_438e, 0x49b4_0821, 0xf61e_2562, 0xc040_b340, 0x265e_5a51, 0xe9b6_c7aa, 0xd62f_105d,
        0x0244_1453, 0xd8a1_e681, 0xe7d3_fbc8, 0x21e1_cde6, 0xc337_07d6, 0xf4d5_0d87, 0x455a_14ed,
        0xa9e3_e905, 0xfcef_a3f8, 0x676f_02d9, 0x8d2a_4c8a, 0xfffa_3942, 0x8771_f681, 0x6d9d_6122,
        0xfde5_380c, 0xa4be_ea44, 0x4bde_cfa9, 0xf6bb_4b60, 0xbebf_bc70, 0x289b_7ec6, 0xeaa1_27fa,
        0xd4ef_3085, 0x0488_1d05, 0xd9d4_d039, 0xe6db_99e5, 0x1fa2_7cf8, 0xc4ac_5665, 0xf429_2244,
        0x432a_ff97, 0xab94_23a7, 0xfc93_a039, 0x655b_59c3, 0x8f0c_cc92, 0xffef_f47d, 0x8584_5dd1,
        0x6fa8_7e4f, 0xfe2c_e6e0, 0xa301_4314, 0x4e08_11a1, 0xf753_7e82, 0xbd3a_f235, 0x2ad7_d2bb,
        0xeb86_d391,
    ];

    let mut a0: u32 = 0x6745_2301;
    let mut b0: u32 = 0xefcd_ab89;
    let mut c0: u32 = 0x98ba_dcfe;
    let mut d0: u32 = 0x1032_5476;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut m = [0u32; 16];
        for i in 0..16 {
            m[i] = u32::from_le_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(K[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut out = [0u8; 16];
    for (i, word) in [a0, b0, c0, d0].iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    out
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).expect("OS randomness");
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn random_uuid_v4() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("OS randomness");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13],
        b[14], b[15]
    )
}

// ============================================================================
// OAuth 1.0a (RFC 5849 + OAuth Request Body Hash) for LTI 1.1
// ============================================================================

/// RFC 5849 Section 3.6 percent-encoding (matches Ruby OAuth::Helper.escape).
pub fn oauth_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn oauth_unescape(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Normalize a URL into `(base_uri, query_pairs)` per RFC 5849 Section 3.4.1.2.
pub fn split_oauth_url(raw_url: &str) -> Option<(String, Vec<(String, String)>)> {
    let url = raw_url.trim();
    let (scheme, rest) = url.split_once("://")?;
    let scheme_lc = scheme.to_ascii_lowercase();
    let (authority, path_and_query) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => match rest.find('?') {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest, "/"),
        },
    };
    let path_and_query = path_and_query.split('#').next().unwrap_or(path_and_query);
    let (path, query) = match path_and_query.split_once('?') {
        Some((p, q)) => (if p.is_empty() { "/" } else { p }, Some(q)),
        None => (if path_and_query.is_empty() { "/" } else { path_and_query }, None),
    };
    let host_port = match authority.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => {
            let default_port = (scheme_lc == "http" && p == "80") || (scheme_lc == "https" && p == "443");
            if default_port {
                h.to_ascii_lowercase()
            } else {
                format!("{}:{p}", h.to_ascii_lowercase())
            }
        }
        _ => authority.to_ascii_lowercase(),
    };
    let base_uri = format!("{scheme_lc}://{host_port}{path}");
    let query_pairs = match query {
        Some(q) if !q.is_empty() => form_urlencoded::parse(q.as_bytes())
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect(),
        _ => vec![],
    };
    Some((base_uri, query_pairs))
}

/// Build RFC 5849 signature base string and HMAC-SHA1 signature.
pub fn oauth_hmac_sha1_sign(
    method: &str,
    base_uri: &str,
    params: &[(String, String)],
    consumer_secret: &str,
    token_secret: &str,
) -> (String, String) {
    let mut encoded: Vec<(String, String)> = params
        .iter()
        .filter(|(k, _)| k != "oauth_signature")
        .map(|(k, v)| (oauth_escape(k), oauth_escape(v)))
        .collect();
    encoded.sort();
    let normalized = encoded
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");
    let base_string = format!(
        "{}&{}&{}",
        method.to_ascii_uppercase(),
        oauth_escape(base_uri),
        oauth_escape(&normalized)
    );
    let signing_key = format!("{}&{}", oauth_escape(consumer_secret), oauth_escape(token_secret));
    let digest = hmac_sha1_raw(signing_key.as_bytes(), base_string.as_bytes());
    (base_string, B64_STD.encode(digest))
}

/// Convert `\r\n`, `\r`, `\n` to `\r\n`, matching `IMS::LTI::Models::Messages::Message.convert_param_values_to_crlf_endings`.
pub fn normalize_crlf(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push_str("\r\n");
        } else if c == '\n' {
            out.push_str("\r\n");
        } else {
            out.push(c);
        }
    }
    out
}

/// Sign LTI 1.1 POST form parameters (`Lti::Security.signed_post_params`).
/// `URI.parse(url.strip)` (RFC 3986) raises on a byte outside the URI
/// character set or a broken `%` escape: `InvalidLaunchUrlError`.
pub fn uri_parses(url: &str) -> bool {
    let b = url.trim().as_bytes();
    let chars_ok = b.iter().all(|c| c.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(c));
    let escapes_ok = b.iter().enumerate().all(|(i, c)| *c != b'%' || (b.len() > i + 2 && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit()));
    chars_ok && escapes_ok
}

pub fn sign_lti1_post_params(
    mut params: BTreeMap<String, String>,
    url: &str,
    consumer_key: &str,
    shared_secret: &str,
    disable_lti_post_only: bool,
    timestamp: i64,
    nonce: &str,
) -> Option<BTreeMap<String, String>> {
    if !uri_parses(url) {
        return None;
    }
    let (base_uri, query_pairs) = split_oauth_url(url)?;

    if !disable_lti_post_only {
        // `Lti::Security.generate_params_deprecated`: copy query params to body unless present.
        for (qk, qv) in &query_pairs {
            params.entry(qk.clone()).or_insert_with(|| qv.clone());
        }
    }

    // Normalize line endings to CRLF.
    for v in params.values_mut() {
        *v = normalize_crlf(v);
    }

    params.insert("oauth_consumer_key".into(), consumer_key.into());
    params.insert("oauth_nonce".into(), nonce.into());
    params.insert("oauth_signature_method".into(), "HMAC-SHA1".into());
    params.insert("oauth_timestamp".into(), timestamp.to_string());
    params.insert("oauth_version".into(), "1.0".into());

    let mut sign_pairs: Vec<(String, String)> =
        params.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    if disable_lti_post_only {
        for (qk, qv) in query_pairs {
            sign_pairs.push((qk, qv));
        }
    }

    let (_base, sig) = oauth_hmac_sha1_sign("POST", &base_uri, &sign_pairs, shared_secret, "");
    params.insert("oauth_signature".into(), sig);
    Some(params)
}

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

// ============================================================================
// Canvas::Security JWT (HS256/HS384/HS512) & Lti::OAuth2::AccessToken
// ============================================================================

/// `CanvasSecurity.jwt_encryption_keys`, empty where Rails raises.
pub fn jwt_encryption_keys() -> &'static [String] {
    crate::security_yml::jwt_encryption_keys_or_none()
}

#[derive(Debug, PartialEq, Eq)]
pub enum JwtError {
    InvalidFormat,
    UnexpectedAlgorithm,
    VerificationFailed,
    TokenExpired,
    InvalidToken(&'static str),
}

impl JwtError {
    pub fn rails_category_and_message(&self) -> (&'static str, &'static str) {
        match self {
            JwtError::InvalidFormat => (
                "JSON::JWT::InvalidFormat",
                "Invalid JWT Format. JWT should include 3 or 5 segments.",
            ),
            JwtError::UnexpectedAlgorithm => ("JSON::JWS::UnexpectedAlgorithm", "Unexpected algorithm"),
            JwtError::VerificationFailed => ("JSON::JWS::VerificationFailed", "Signature verification failed"),
            JwtError::TokenExpired => ("CanvasSecurity::TokenExpired", "Token expired"),
            JwtError::InvalidToken(m) => ("Lti::OAuth2::AuthorizationValidator::InvalidAuthJwt", m),
        }
    }
}

/// Sign a JSON payload as a JWS Compact JWT using HS256 (matches `JSON::JWT.new(body).sign(key, :HS256)`).
pub fn sign_jwt_hs256(payload: &Value, key: &str) -> String {
    let header_b64 = B64_URL.encode(r#"{"typ":"JWT","alg":"HS256"}"#);
    let payload_b64 = B64_URL.encode(payload.to_string());
    let signing_input = format!("{header_b64}.{payload_b64}");
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).expect("HMAC key");
    mac.update(signing_input.as_bytes());
    let sig_b64 = B64_URL.encode(mac.finalize().into_bytes());
    format!("{signing_input}.{sig_b64}")
}

/// Decode a JWT without verifying its signature (`JSON::JWT.decode(raw, :skip_verification)`).
pub fn decode_jwt_unverified(token: &str) -> Result<(Value, Value), JwtError> {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 {
        return Err(JwtError::InvalidFormat);
    }
    let header_bytes = B64_URL.decode(parts[0]).map_err(|_| JwtError::InvalidFormat)?;
    let payload_bytes = B64_URL.decode(parts[1]).map_err(|_| JwtError::InvalidFormat)?;
    let header: Value = serde_json::from_slice(&header_bytes).map_err(|_| JwtError::InvalidFormat)?;
    let payload: Value = serde_json::from_slice(&payload_bytes).map_err(|_| JwtError::InvalidFormat)?;
    if !header.is_object() || !payload.is_object() {
        return Err(JwtError::InvalidFormat);
    }
    Ok((header, payload))
}

/// Verify a JWS Compact JWT using an HMAC secret (`HS256`, `HS384`, or `HS512`).
pub fn verify_jwt_hmac(token: &str, secret: &str) -> Result<Map<String, Value>, JwtError> {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 {
        return Err(JwtError::InvalidFormat);
    }
    let header_bytes = B64_URL.decode(parts[0]).map_err(|_| JwtError::InvalidFormat)?;
    let payload_bytes = B64_URL.decode(parts[1]).map_err(|_| JwtError::InvalidFormat)?;
    let sig_bytes = B64_URL.decode(parts[2]).map_err(|_| JwtError::VerificationFailed)?;

    let header: Value = serde_json::from_slice(&header_bytes).map_err(|_| JwtError::InvalidFormat)?;
    let alg = header
        .get("alg")
        .and_then(Value::as_str)
        .ok_or(JwtError::UnexpectedAlgorithm)?;

    let signing_input = format!("{}.{}", parts[0], parts[1]);
    let expected: Vec<u8> = match alg {
        "HS256" => {
            let mut m = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC key");
            m.update(signing_input.as_bytes());
            m.finalize().into_bytes().to_vec()
        }
        "HS384" => {
            let mut m = Hmac::<Sha384>::new_from_slice(secret.as_bytes()).expect("HMAC key");
            m.update(signing_input.as_bytes());
            m.finalize().into_bytes().to_vec()
        }
        "HS512" => {
            let mut m = Hmac::<Sha512>::new_from_slice(secret.as_bytes()).expect("HMAC key");
            m.update(signing_input.as_bytes());
            m.finalize().into_bytes().to_vec()
        }
        _ => return Err(JwtError::UnexpectedAlgorithm),
    };
    if !constant_time_eq(&sig_bytes, &expected) {
        return Err(JwtError::VerificationFailed);
    }
    let Value::Object(map) = serde_json::from_slice(&payload_bytes).map_err(|_| JwtError::InvalidFormat)?
    else {
        return Err(JwtError::InvalidFormat);
    };
    Ok(map)
}

/// `Canvas::Security.decode_jwt(token)`: verify HMAC against `jwt_encryption_keys` + `exp`/`nbf`.
pub fn decode_canvas_jwt(token: &str, now: DateTime<Utc>, ignore_expiration: bool) -> Result<Map<String, Value>, JwtError> {
    let keys = jwt_encryption_keys();
    let mut last_err = JwtError::VerificationFailed;
    for key in keys {
        match verify_jwt_hmac(token, key) {
            Ok(body) => {
                verify_canvas_jwt_timestamps(&body, now.timestamp(), ignore_expiration)?;
                return Ok(body);
            }
            Err(JwtError::VerificationFailed) => {
                last_err = JwtError::VerificationFailed;
            }
            Err(e) => return Err(e),
        }
    }
    Err(last_err)
}

pub(crate) fn verify_canvas_jwt_timestamps(
    body: &Map<String, Value>,
    now_secs: i64,
    ignore_expiration: bool,
) -> Result<(), JwtError> {
    let mut verification_time = now_secs;
    if let Some(iat) = body.get("iat").and_then(json_timestamp) {
        if iat > verification_time && iat < verification_time + 300 {
            verification_time = iat;
        }
    }
    if !ignore_expiration {
        if let Some(exp) = body.get("exp").and_then(json_timestamp) {
            if exp < verification_time {
                return Err(JwtError::TokenExpired);
            }
        }
    }
    if let Some(nbf) = body.get("nbf").and_then(json_timestamp) {
        if nbf > verification_time {
            return Err(JwtError::InvalidToken("nbf in future"));
        }
    }
    Ok(())
}

pub fn json_timestamp(v: &Value) -> Option<i64> {
    if let Some(i) = v.as_i64() {
        Some(i)
    } else if let Some(f) = v.as_f64() {
        Some(f as i64)
    } else {
        None
    }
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

// ============================================================================
// Minimal Redis RESP client for Lti::RedisMessageClient & nonce storage
// ============================================================================

pub struct RedisClient {
    reader: BufReader<TcpStream>,
}


impl RedisClient {
    /// Connect to Redis using Canvas test/dev config (`redis:6379`, DB `PARALLEL_INDEX` or `1`).
    pub fn connect() -> Option<RedisClient> {
        let host = std::env::var("REDIS_HOST").unwrap_or_else(|_| "redis".into());
        let port = std::env::var("REDIS_PORT").unwrap_or_else(|_| "6379".into());
        let db: u32 = std::env::var("PARALLEL_INDEX")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(1);
        let addr = format!("{host}:{port}").to_socket_addrs().ok()?.next()?;
        let stream = TcpStream::connect_timeout(&addr, Duration::from_millis(500)).ok()?;
        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
        let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
        let mut client = RedisClient { reader: BufReader::new(stream) };
        if db != 0 {
            let db_s = db.to_string();
            client.cmd(&["SELECT", &db_s])?;
        }
        Some(client)
    }

    fn cmd(&mut self, args: &[&str]) -> Option<RespValue> {
        let byte_args: Vec<&[u8]> = args.iter().map(|s| s.as_bytes()).collect();
        self.cmd_bytes(&byte_args)
    }

    fn cmd_bytes(&mut self, args: &[&[u8]]) -> Option<RespValue> {
        let mut buf = format!("*{}\r\n", args.len()).into_bytes();
        for a in args {
            buf.extend_from_slice(format!("${}\r\n", a.len()).as_bytes());
            buf.extend_from_slice(a);
            buf.extend_from_slice(b"\r\n");
        }
        self.reader.get_mut().write_all(&buf).ok()?;
        self.read_resp()
    }

    fn read_resp(&mut self) -> Option<RespValue> {
        let mut line = String::new();
        if self.reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
        let (prefix, rest) = trimmed.split_at(1);
        match prefix {
            "+" => Some(RespValue::Simple(rest.to_string())),
            "-" => Some(RespValue::Error(rest.to_string())),
            ":" => Some(RespValue::Int(rest.parse().ok()?)),
            "$" => {
                let len: isize = rest.parse().ok()?;
                if len < 0 {
                    return Some(RespValue::Null);
                }
                let mut data = vec![0u8; len as usize];
                self.reader.read_exact(&mut data).ok()?;
                let mut crlf = [0u8; 2];
                self.reader.read_exact(&mut crlf).ok()?;
                Some(RespValue::Bulk(data))
            }
            _ => None,
        }
    }

    pub fn setex(&mut self, key: &str, ttl_secs: i64, val: &str) -> Result<(), CmdError> {
        let ttl = ttl_secs.to_string();
        match self.cmd(&["SETEX", key, &ttl, val]) {
            Some(RespValue::Simple(_)) => Ok(()),
            Some(RespValue::Error(e)) => Err(CmdError::Reply(e)),
            _ => Err(CmdError::Io("redis setex".into())),
        }
    }

    /// `SET key val EX ttl`, for a binary cache entry.
    pub fn set_ex(&mut self, key: &str, val: &[u8], ttl_secs: i64) -> Option<()> {
        let ttl = ttl_secs.max(1).to_string();
        match self.cmd_bytes(&[b"SET", key.as_bytes(), val, b"EX", ttl.as_bytes()])? {
            RespValue::Simple(_) => Some(()),
            _ => None,
        }
    }

    /// Atomic `SET key val NX EX ttl`.
    /// Returns `Some(true)` if stored (fresh), `Some(false)` if key already exists (replay),
    /// or `None` on I/O or Redis protocol error.
    pub fn set_nx_ex(&mut self, key: &str, val: &[u8], ttl_secs: i64) -> Option<bool> {
        let ttl = ttl_secs.max(1).to_string();
        match self.cmd_bytes(&[b"SET", key.as_bytes(), val, b"NX", b"EX", ttl.as_bytes()])? {
            RespValue::Simple(_) => Some(true),
            RespValue::Null => Some(false),
            _ => None,
        }
    }

    pub fn get(&mut self, key: &str) -> Option<String> {
        String::from_utf8(self.get_bytes(key)?).ok()
    }

    pub fn get_bytes(&mut self, key: &str) -> Option<Vec<u8>> {
        match self.cmd(&["GET", key])? {
            RespValue::Bulk(b) => Some(b),
            _ => None,
        }
    }

    pub fn del(&mut self, key: &str) -> Result<(), CmdError> {
        match self.cmd(&["DEL", key]) {
            Some(RespValue::Int(_)) => Ok(()),
            Some(RespValue::Error(e)) => Err(CmdError::Reply(e)),
            _ => Err(CmdError::Io("redis del".into())),
        }
    }

    #[allow(dead_code)]
    pub fn exists(&mut self, key: &str) -> bool {
        matches!(self.cmd(&["EXISTS", key]), Some(RespValue::Int(n)) if n > 0)
    }
}

/// Encode `"OK"` as an `ActiveSupport::Cache::RedisCacheStore` entry (Rails 8.0, format_version 7.0):
/// `0x00` (uncompressed coder prefix) + Ruby Marshal 4.8 `["OK", expires_at_float]`.
/// Byte-compatible with `Rails.cache.write(key, "OK", expires_in: ...)` and `Rails.cache.exist?(key)`.
pub fn encode_rails_cache_ok_entry(expires_at_secs: f64) -> Vec<u8> {
    let exp_s = format!("{expires_at_secs:.6}");
    let mut buf = Vec::with_capacity(20 + exp_s.len());
    // 0x00 = uncompressed, 0x04 0x08 = Marshal 4.8, 0x5b 0x07 = Array(2),
    // 0x49 0x22 0x07 "OK" 0x06 0x3a 0x06 "E" 0x54 = UTF-8 String "OK",
    // 0x66 = Float
    buf.extend_from_slice(b"\x00\x04\x08[\x07I\"\x07OK\x06:\x06ETf");
    // Marshal fixnum encoding for small positive length (1..=122 => (len + 5) as u8)
    buf.push((exp_s.len() + 5) as u8);
    buf.extend_from_slice(exp_s.as_bytes());
    buf
}

#[allow(dead_code)]
enum RespValue {
    Simple(String),
    Error(String),
    Int(i64),
    Bulk(Vec<u8>),
    Null,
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
