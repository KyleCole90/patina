//! AWS Signature Version 4 (`Aws::Sigv4::Signer`) for a POST to an AWS
//! JSON or Query API endpoint.

use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

/// `Aws::Credentials`.
pub struct Creds {
    pub access_key_id: String,
    pub secret_access_key: String,
    pub session_token: Option<String>,
}

impl Creds {
    pub fn from_env() -> Option<Self> {
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let a = env("AWS_ACCESS_KEY_ID").or_else(|| env("AMAZON_ACCESS_KEY_ID"))?;
        let s = env("AWS_SECRET_ACCESS_KEY").or_else(|| env("AMAZON_SECRET_ACCESS_KEY"))?;
        Some(Self { access_key_id: a, secret_access_key: s, session_token: env("AWS_SESSION_TOKEN") })
    }
}

/// The object URL aws-sdk-s3 builds for a bucket without an explicit
/// `endpoint:` option: `AWS_ENDPOINT_URL_S3`, else `AWS_ENDPOINT_URL`
/// (virtual-hosted), else the regional AWS host.
pub fn s3_object_url(bucket: &str, region: &str, key: &str) -> String {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    match env("AWS_ENDPOINT_URL_S3").or_else(|| env("AWS_ENDPOINT_URL")) {
        Some(endpoint) => {
            let (scheme, host) = endpoint.split_once("://").unwrap_or(("https", endpoint.as_str()));
            format!("{scheme}://{bucket}.{}/{key}", host.trim_end_matches('/'))
        }
        None => format!("https://{bucket}.s3.{region}.amazonaws.com/{key}"),
    }
}

/// The headers that sign a POST of `body` to `url` (path `/`, no query):
/// `headers` (lowercase names) plus host, x-amz-date,
/// x-amz-content-sha256, the session token and `authorization`.
pub fn sign_post(
    creds: &Creds,
    service: &str,
    region: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    now: DateTime<Utc>,
) -> Vec<(String, String)> {
    let host = url.split_once("://").map_or(url, |(_, rest)| rest).split('/').next().unwrap_or_default();
    let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
    let date = now.format("%Y%m%d").to_string();
    let payload_hash = hex(&Sha256::digest(body));
    let mut signed: Vec<(String, String)> = headers.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_string())).collect();
    signed.push(("host".into(), host.to_string()));
    signed.push(("x-amz-content-sha256".into(), payload_hash.clone()));
    signed.push(("x-amz-date".into(), amz_date.clone()));
    if let Some(t) = &creds.session_token {
        signed.push(("x-amz-security-token".into(), t.clone()));
    }
    signed.sort();
    let canonical_headers: String = signed.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let names = signed.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(";");
    let canonical = format!("POST\n/\n\n{canonical_headers}\n{names}\n{payload_hash}");
    let scope = format!("{date}/{region}/{service}/aws4_request");
    let to_sign = format!("AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}", hex(&Sha256::digest(canonical.as_bytes())));
    let auth = format!(
        "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={names}, Signature={}",
        creds.access_key_id,
        signature(&creds.secret_access_key, &date, region, service, &to_sign)
    );
    signed.retain(|(k, _)| k != "host");
    signed.push(("authorization".into(), auth));
    signed
}

/// The headers that sign an arbitrary HTTP request to `url` (extracts host,
/// path, and query): `headers` (lowercase names) plus x-amz-date,
/// x-amz-content-sha256, optional session token, and `authorization`.
pub fn sign_request(
    method: &str,
    creds: &Creds,
    service: &str,
    region: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    now: DateTime<Utc>,
) -> Vec<(String, String)> {
    let without_scheme = url.split_once("://").map_or(url, |(_, rest)| rest);
    let (host, path_and_query) = match without_scheme.find('/') {
        Some(idx) => (&without_scheme[..idx], &without_scheme[idx..]),
        None => (without_scheme, "/"),
    };
    let (path, query) = path_and_query.split_once('?').unwrap_or((path_and_query, ""));
    let mut query_parts: Vec<&str> = if query.is_empty() {
        Vec::new()
    } else {
        query.split('&').collect()
    };
    query_parts.sort();
    let canonical_query = query_parts.join("&");
    let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
    let date = now.format("%Y%m%d").to_string();
    let payload_hash = hex(&Sha256::digest(body));
    let mut signed: Vec<(String, String)> =
        headers.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_string())).collect();
    signed.push(("host".into(), host.to_string()));
    signed.push(("x-amz-content-sha256".into(), payload_hash.clone()));
    signed.push(("x-amz-date".into(), amz_date.clone()));
    if let Some(t) = &creds.session_token {
        signed.push(("x-amz-security-token".into(), t.clone()));
    }
    signed.sort();
    let canonical_headers: String = signed.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let names = signed.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(";");
    let canonical = format!("{method}\n{path}\n{canonical_query}\n{canonical_headers}\n{names}\n{payload_hash}");
    let scope = format!("{date}/{region}/{service}/aws4_request");
    let to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
        hex(&Sha256::digest(canonical.as_bytes()))
    );
    let auth = format!(
        "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={names}, Signature={}",
        creds.access_key_id,
        signature(&creds.secret_access_key, &date, region, service, &to_sign)
    );
    signed.retain(|(k, _)| k != "host");
    signed.push(("authorization".into(), auth));
    signed
}

/// The headers that sign a GET to `url` (extracts host, path, and query):
/// `headers` (lowercase names) plus x-amz-date, x-amz-content-sha256,
/// optional session token, and `authorization`.
pub fn sign_get(
    creds: &Creds,
    service: &str,
    region: &str,
    url: &str,
    headers: &[(&str, &str)],
    now: DateTime<Utc>,
) -> Vec<(String, String)> {
    sign_request("GET", creds, service, region, url, headers, b"", now)
}

/// Shared by request headers, presigned URLs and S3 form policies.
pub fn signature(secret: &str, date: &str, region: &str, service: &str, data: &str) -> String {
    let mut key = hmac(format!("AWS4{}", secret).as_bytes(), date.as_bytes());
    for part in [region, service, "aws4_request"] {
        key = hmac(&key, part.as_bytes());
    }
    hex(&hmac(&key, data.as_bytes()))
}

fn hmac(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("hmac key");
    m.update(data);
    m.finalize().into_bytes().to_vec()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_like_the_sdk() {
        let creds = Creds {
            access_key_id: "AKIDEXAMPLE".into(),
            secret_access_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(),
            session_token: None,
        };
        let now = DateTime::parse_from_rfc3339("2015-08-30T12:36:00Z").unwrap().with_timezone(&Utc);
        let h = sign_post(&creds, "service", "us-east-1", "https://example.amazonaws.com", &[("Content-Type", "application/x-www-form-urlencoded")], b"Param1=value1", now);
        let auth = &h.iter().find(|(k, _)| k == "authorization").unwrap().1;
        // `Aws::Sigv4::Signer#sign_request` (aws-sigv4 with aws-sdk-core 3.245) on the same input
        assert_eq!(
            auth,
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, SignedHeaders=content-type;host;x-amz-content-sha256;x-amz-date, Signature=3ae685fb42e386f9c46ad18dc31b73536a1fc7867dc5cdc8e34e4b1ee1fe5c50"
        );
        assert!(!h.iter().any(|(k, _)| k == "host"));
    }
}
