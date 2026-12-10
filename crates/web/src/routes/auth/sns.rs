//! `DeveloperKey.sns(region:)` and `NotificationEndpoint#create_platform_endpoint`:
//! the AWS SNS Query API call Rails makes through `Aws::SNS::Client`, signed
//! with SigV4 from `Rails.application.credentials.sns_creds`.

use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

use crate::api::Fallback;
use crate::canvas_http;

/// `Rails.application.credentials.sns_creds`, as the client options it holds.
pub(crate) struct SnsCreds {
    access_key_id: String,
    secret_access_key: String,
    session_token: Option<String>,
    endpoint: Option<String>,
}

/// `Rails.application.credentials.sns_creds`, or `None` when it's nil (the
/// client is then nil, and `create_platform_endpoint` raises NoMethodError).
/// Encrypted credentials and an HTTP Vault are sources this port can't
/// read, so either one sends the request to Rails before anything is written.
pub(crate) fn creds(test_mode: bool) -> Result<Option<SnsCreds>, Fallback> {
    let root = std::path::PathBuf::from(std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into()));
    if root.join("config/credentials.yml.enc").exists() {
        return Err(Fallback("SNS credentials in encrypted credentials"));
    }
    if vault_over_http(&root, test_mode) {
        return Err(Fallback("SNS credentials in Vault"));
    }
    let Some(c) = crate::inst_access::credentials_section("sns_creds", test_mode) else {
        return Ok(None);
    };
    let s = |k: &str| c[k].as_str().filter(|v| !v.is_empty()).map(str::to_string);
    Ok(Some(SnsCreds {
        access_key_id: s("access_key_id").unwrap_or_default(),
        secret_access_key: s("secret_access_key").unwrap_or_default(),
        session_token: s("session_token"),
        endpoint: s("endpoint"),
    }))
}

/// `Canvas::Vault.addr` names a real Vault server for this environment.
fn vault_over_http(root: &std::path::Path, test_mode: bool) -> bool {
    let env = crate::dynamic_settings::rails_env(test_mode);
    let cfg = std::fs::read_to_string(root.join("config/vault.yml"))
        .ok()
        .and_then(|t| yaml_rust2::YamlLoader::load_from_str(&t).ok())
        .and_then(|d| d.into_iter().next())
        .map(|d| d[env.as_str()].clone())
        .filter(|c| !c.is_badvalue() && !c.is_null());
    let addr = cfg
        .as_ref()
        .and_then(|c| c["addr_path"].as_str().map(|_| "path".to_string()).or_else(|| c["addr"].as_str().map(str::to_string)))
        .or_else(|| std::env::var("VAULT_ADDR").ok().filter(|s| !s.is_empty()));
    addr.is_some_and(|a| a != "file")
}

/// What an SNS call answered.
pub(crate) enum SnsResult {
    /// `CreatePlatformEndpoint`'s `EndpointArn`.
    Arn(String),
    /// An SNS error response: `Aws::SNS::Errors::<code>` with its message.
    Error { code: String, message: String },
}

/// Outcome of a low-level SNS Query API call when the caller handles every
/// error itself (e.g. after a DB write, where proxying is forbidden).
pub(crate) enum SnsCallError {
    /// An SNS XML `<Error>` response (`Aws::SNS::Errors::<code>`).
    Sns { code: String, message: String },
    /// Transport / socket failure (`Seahorse::Client::NetworkingError`).
    Network(String),
    /// Non-2xx response without an SNS `<Code>` tag.
    Unexpected(String),
}

/// `Aws::ARNParser.parse(arn).region`.
pub(crate) fn arn_region(arn: &str) -> Option<&str> {
    let parts: Vec<&str> = arn.splitn(6, ':').collect();
    (parts.len() == 6 && parts[0] == "arn").then(|| parts[3]).filter(|r| !r.is_empty())
}

/// `sns_client.create_platform_endpoint(platform_application_arn:, token:, custom_user_data:)`.
pub(crate) async fn create_platform_endpoint(
    creds: &SnsCreds,
    region: &str,
    application_arn: &str,
    token: &str,
    custom_user_data: &str,
) -> Result<SnsResult, Fallback> {
    let params = [
        ("Action", "CreatePlatformEndpoint"),
        ("CustomUserData", custom_user_data),
        ("PlatformApplicationArn", application_arn),
        ("Token", token),
        ("Version", "2010-03-31"),
    ];
    match call_raw(creds, region, &params).await {
        Ok(body) => tag(&body, "EndpointArn")
            .map(|a| SnsResult::Arn(xml_unescape(&a)))
            .ok_or(Fallback("SNS response without EndpointArn")),
        Err(SnsCallError::Sns { code, message }) => Ok(SnsResult::Error { code, message }),
        Err(SnsCallError::Network(_)) => Err(Fallback("SNS networking error")),
        Err(SnsCallError::Unexpected(_)) => Err(Fallback("SNS error without a code")),
    }
}

/// `sns_client.get_endpoint_attributes(endpoint_arn:).attributes`.
pub(crate) async fn get_endpoint_attributes(
    creds: &SnsCreds,
    region: &str,
    endpoint_arn: &str,
) -> Result<std::collections::HashMap<String, String>, SnsCallError> {
    let params = [
        ("Action", "GetEndpointAttributes"),
        ("EndpointArn", endpoint_arn),
        ("Version", "2010-03-31"),
    ];
    let body = call_raw(creds, region, &params).await?;
    Ok(parse_attributes_xml(&body))
}

/// `sns_client.delete_endpoint(endpoint_arn:)`.
pub(crate) async fn delete_endpoint(
    creds: &SnsCreds,
    region: &str,
    endpoint_arn: &str,
) -> Result<(), SnsCallError> {
    let params = [
        ("Action", "DeleteEndpoint"),
        ("EndpointArn", endpoint_arn),
        ("Version", "2010-03-31"),
    ];
    let _ = call_raw(creds, region, &params).await?;
    Ok(())
}

/// One signed Query API request (`Aws::Query::Handler`, params sorted by
/// name, `Seahorse::Util.uri_escape`d). `Ok(body)` on 2xx.
async fn call_raw(creds: &SnsCreds, region: &str, params: &[(&str, &str)]) -> Result<String, SnsCallError> {
    let mut sorted: Vec<&(&str, &str)> = params.iter().collect();
    sorted.sort_by_key(|(k, _)| *k);
    let body = sorted.iter().map(|(k, v)| format!("{}={}", uri_escape(k), uri_escape(v))).collect::<Vec<_>>().join("&");
    let endpoint = creds
        .endpoint
        .clone()
        .or_else(|| std::env::var("AWS_ENDPOINT_URL_SNS").ok().filter(|s| !s.is_empty()))
        .or_else(|| std::env::var("AWS_ENDPOINT_URL").ok().filter(|s| !s.is_empty()))
        .unwrap_or_else(|| format!("https://sns.{region}.amazonaws.com"));
    let endpoint = endpoint.trim_end_matches('/');
    let host = endpoint
        .split_once("://")
        .map_or(endpoint, |(_, rest)| rest)
        .split('/')
        .next()
        .unwrap_or_default()
        .to_string();
    let now = chrono::Utc::now();
    let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
    let date = now.format("%Y%m%d").to_string();
    let payload_hash = hex(&Sha256::digest(body.as_bytes()));
    let content_type = "application/x-www-form-urlencoded; charset=utf-8";
    let mut signed: Vec<(&str, &str)> = vec![
        ("content-type", content_type),
        ("host", &host),
        ("x-amz-content-sha256", &payload_hash),
        ("x-amz-date", &amz_date),
    ];
    if let Some(t) = creds.session_token.as_deref() {
        signed.push(("x-amz-security-token", t));
    }
    signed.sort_by_key(|(k, _)| *k);
    let canonical_headers: String = signed.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let signed_names = signed.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(";");
    let canonical = format!("POST\n/\n\n{canonical_headers}\n{signed_names}\n{payload_hash}");
    let scope = format!("{date}/{region}/sns/aws4_request");
    let to_sign = format!("AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}", hex(&Sha256::digest(canonical.as_bytes())));
    let mut key = hmac(format!("AWS4{}", creds.secret_access_key).as_bytes(), date.as_bytes());
    for part in [region.as_bytes(), b"sns", b"aws4_request"] {
        key = hmac(&key, part);
    }
    let auth = format!(
        "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_names}, Signature={}",
        creds.access_key_id,
        hex(&hmac(&key, to_sign.as_bytes()))
    );
    let mut headers: Vec<(&str, &str)> = vec![
        ("Content-Type", content_type),
        ("Host", &host),
        ("X-Amz-Date", &amz_date),
        ("X-Amz-Content-Sha256", &payload_hash),
        ("Authorization", &auth),
    ];
    if let Some(t) = creds.session_token.as_deref() {
        headers.push(("X-Amz-Security-Token", t));
    }
    tracing::info!(url = %endpoint, action = params[0].1, "sns call");
    let res = canvas_http::post_with_headers(&format!("{endpoint}/"), &headers, body.as_bytes())
        .await
        .map_err(|e| SnsCallError::Network(format!("{e:?}")))?;
    let text = String::from_utf8_lossy(&res.body).into_owned();
    if (200..300).contains(&res.status) {
        return Ok(text);
    }
    let (Some(code), message) = (tag(&text, "Code"), tag(&text, "Message")) else {
        return Err(SnsCallError::Unexpected(format!("HTTP {} without SNS error code", res.status)));
    };
    Err(SnsCallError::Sns { code, message: xml_unescape(&message.unwrap_or_default()) })
}

fn parse_attributes_xml(xml: &str) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    let mut rest = xml;
    while let Some(i) = rest.find("<entry>") {
        let after = &rest[i + "<entry>".len()..];
        let Some(end) = after.find("</entry>") else {
            break;
        };
        let entry = &after[..end];
        if let (Some(k), Some(v)) = (tag(entry, "key"), tag(entry, "value")) {
            out.insert(xml_unescape(&k), xml_unescape(&v));
        }
        rest = &after[end + "</entry>".len()..];
    }
    out
}

fn tag(xml: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&format!("</{name}>"))? + start;
    Some(xml[start..end].to_string())
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// `Seahorse::Util.uri_escape`: RFC 3986 unreserved characters stay.
fn uri_escape(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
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
    fn region_and_escape() {
        assert_eq!(arn_region("arn:aws:sns:us-west-2:123:app/GCM/x"), Some("us-west-2"));
        assert_eq!(arn_region("nope"), None);
        assert_eq!(uri_escape("a b/c~"), "a%20b%2Fc~");
        let xml = "<Attributes><entry><key>CustomUserData</key><value>10000000000042</value></entry><entry><key>Enabled</key><value>true</value></entry></Attributes>";
        let attrs = parse_attributes_xml(xml);
        assert_eq!(attrs.get("CustomUserData").map(String::as_str), Some("10000000000042"));
        assert_eq!(attrs.get("Enabled").map(String::as_str), Some("true"));
    }
}
