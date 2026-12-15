//! The part of `routes::discussions::llm_summary` other areas use; the rest is in
//! rust/crates/web-discussions/src/routes/discussions/llm_summary.rs.

use hmac::{Hmac, Mac};
use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::api::{Fallback, raised};
use crate::canvas_http;

pub type HmacSha256 = Hmac<Sha256>;

pub struct BedrockCreds {
    pub access_key_id: String,
    pub secret_access_key: String,
    pub session_token: Option<String>,
    pub region: String,
    /// `Canvas::AwsCredentialProvider#set?`
    pub set: bool,
}

pub enum CredsLookup {
    /// `Rails.application.credentials.bedrock_creds` is nil (no Vault path)
    Missing,
    Present(BedrockCreds),
}

/// `false` where `SmartSearch.bedrock_client` is nil: the credentials
/// aren't `set?`.
pub async fn bedrock_creds_missing(test_mode: bool) -> Result<bool, Fallback> {
    Ok(match load_bedrock_creds(test_mode).await? {
        CredsLookup::Missing => true,
        CredsLookup::Present(c) => !c.set,
    })
}

/// Read `bedrock.yml` dynamic setting and `Rails.application.credentials.bedrock_creds`
/// the way `InstLLMHelper.client` + `Canvas::AwsCredentialProvider` read them:
/// Vault's AWS secret when `bedrock.yml` names a `vault_credential_path`.
pub async fn load_bedrock_creds(test_mode: bool) -> Result<CredsLookup, Fallback> {
    let raw = crate::dynamic_settings::find(None).tree("private")
        .fetch(None, test_mode, "bedrock.yml", None).await
        .map_err(crate::dynamic_settings::ConsulError::raised)?;
    let settings = raised::yaml_json(&raised::yaml(raw.as_deref().unwrap_or("{}"))?)?;
    let region = settings["bedrock_region"].as_str().unwrap_or("us-west-2").to_string();
    if let Some(path) = settings["vault_credential_path"].as_str() {
        let (key, secret, token) = crate::vault::aws_credentials(path, test_mode)?;
        let set = key.as_deref().is_some_and(|k| !k.is_empty()) && secret.as_deref().is_some_and(|s| !s.is_empty());
        return Ok(CredsLookup::Present(BedrockCreds {
            access_key_id: key.unwrap_or_default(),
            secret_access_key: secret.unwrap_or_default(),
            session_token: token,
            region,
            set,
        }));
    }
    let Some(bc) = crate::vault::credential("bedrock_creds", test_mode)? else {
        return Ok(CredsLookup::Missing);
    };
    let has = |k: &str| bc.as_hash().is_some_and(|h| h.contains_key(&yaml_rust2::Yaml::String(k.into())));
    let set = has("aws_access_key_id") && has("aws_secret_access_key");
    let access_key_id = bc["aws_access_key_id"].as_str().unwrap_or("").to_string();
    let secret_access_key = bc["aws_secret_access_key"].as_str().unwrap_or("").to_string();
    let session_token = bc["aws_security_token"].as_str().map(str::to_string);
    Ok(CredsLookup::Present(BedrockCreds { access_key_id, secret_access_key, session_token, region, set }))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// `HtmlTextHelper.strip_tags` removes named references and decodes
/// decimal ones before truncation or word counting.
pub fn strip_tags(html: &str) -> String {
    use regex::Regex;
    use std::sync::LazyLock;
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"</?[^<>\n]*>?").unwrap());
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"&#([0-9]+);").unwrap());
    static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"&[a-zA-Z0-9_]+;").unwrap());
    let text = TAG.replace_all(html, "");
    let text = NUMBER.replace_all(&text, |m: &regex::Captures<'_>| {
        m[1].parse().ok().and_then(char::from_u32).map(|c| c.to_string()).unwrap_or_default()
    });
    NAME.replace_all(&text, "").into_owned()
}

// ============================================================================
// AWS Bedrock Runtime SigV4 `InvokeModel` call
// ============================================================================

pub fn sigv4_uri_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(key).expect("hmac key");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

pub fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// Shared SigV4 request for Bedrock Runtime's InvokeModel API.
pub async fn post_model(
    creds: &BedrockCreds, model_id: &str, body_bytes: &[u8],
) -> Result<canvas_http::HttpFullResponse, canvas_http::HttpError> {
    let endpoint_base = std::env::var("AWS_ENDPOINT_URL_BEDROCK_RUNTIME")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("AWS_ENDPOINT_URL").ok().filter(|s| !s.is_empty()))
        .unwrap_or_else(|| format!("https://bedrock-runtime.{}.amazonaws.com", creds.region));
    let endpoint_base = endpoint_base.trim_end_matches('/');
    let encoded_model = sigv4_uri_encode(model_id);
    let url = format!("{endpoint_base}/model/{encoded_model}/invoke");
    let canonical_uri = format!("/model/{}/invoke", sigv4_uri_encode(&encoded_model));

    // Extract Host header from endpoint_base
    let host_header = endpoint_base
        .strip_prefix("https://")
        .or_else(|| endpoint_base.strip_prefix("http://"))
        .unwrap_or(endpoint_base)
        .split('/')
        .next()
        .unwrap_or(endpoint_base)
        .to_string();

    let now_utc = chrono::Utc::now();
    let amz_date = now_utc.format("%Y%m%dT%H%M%SZ").to_string();
    let date_stamp = now_utc.format("%Y%m%d").to_string();
    let payload_hash = sha256_hex(body_bytes);

    let mut sig_headers: Vec<(&str, &str)> = vec![
        ("content-type", "application/json"),
        ("host", host_header.as_str()),
        ("x-amz-content-sha256", payload_hash.as_str()),
        ("x-amz-date", amz_date.as_str()),
    ];
    if let Some(tok) = creds.session_token.as_deref().filter(|t| !t.is_empty()) {
        sig_headers.push(("x-amz-security-token", tok));
    }
    sig_headers.sort_by_key(|(k, _)| *k);

    let canonical_headers: String = sig_headers.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let signed_headers: String = sig_headers.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(";");
    let canonical_request = format!("POST\n{canonical_uri}\n\n{canonical_headers}\n{signed_headers}\n{payload_hash}");
    let credential_scope = format!("{date_stamp}/{}/bedrock/aws4_request", creds.region);
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{credential_scope}\n{}",
        sha256_hex(canonical_request.as_bytes())
    );
    let k_date = hmac_sha256(format!("AWS4{}", creds.secret_access_key).as_bytes(), date_stamp.as_bytes());
    let k_region = hmac_sha256(&k_date, creds.region.as_bytes());
    let k_service = hmac_sha256(&k_region, b"bedrock");
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let signature = hex_lower(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));
    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential={}/{credential_scope}, SignedHeaders={signed_headers}, Signature={signature}",
        creds.access_key_id
    );

    let mut req_headers: Vec<(&str, &str)> = vec![
        ("Content-Type", "application/json"),
        ("Accept", "application/json"),
        ("X-Amz-Date", amz_date.as_str()),
        ("X-Amz-Content-Sha256", payload_hash.as_str()),
        ("Authorization", authorization.as_str()),
    ];
    if let Some(tok) = creds.session_token.as_deref().filter(|t| !t.is_empty()) {
        req_headers.push(("X-Amz-Security-Token", tok));
    }

    tracing::info!(url = %url, "bedrock invoke_model call");
    canvas_http::post_with_headers(&url, &req_headers, body_bytes).await
}

pub async fn embed_search_query(input: &str, test_mode: bool) -> Result<Value, Fallback> {
    let CredsLookup::Present(creds) = load_bedrock_creds(test_mode).await? else {
        return Err(Fallback::UNAUTHORIZED);
    };
    let body = json!({"texts":[input], "input_type":"search_query"}).to_string();
    let res = post_model(&creds, "cohere.embed-multilingual-v3", body.as_bytes()).await
        .map_err(|e| Fallback::raised("Seahorse::Client::NetworkingError", format!("{e:?}")))?;
    let response: Value = serde_json::from_slice(&res.body)
        .map_err(|e| Fallback::raised("JSON::ParserError", e.to_string()))?;
    if !(200..300).contains(&res.status) {
        return Err(Fallback::raised("Aws::BedrockRuntime::Errors::ServiceError",
            response["message"].as_str().unwrap_or_default().to_owned()));
    }
    if !response["embeddings"][0].is_array() {
        return Err(Fallback::raised("SmartSearch::EmbeddingError",
            format!("bedrock response missing embeddings: {}", String::from_utf8_lossy(&res.body))));
    }
    Ok(response["embeddings"][0].clone())
}
