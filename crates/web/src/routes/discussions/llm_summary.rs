//! `DiscussionTopicsApiController#find_or_create_summary` and
//! `DiscussionTopicInsight#needs_processing?` / `#student_ids_needs_processing`:
//!
//! - Ports `DiscussionTopic::PromptPresenter` (`content_for_summary`, `content_for_insight`,
//!   `focus_for_summary`, `raw_summary_for_refinement`) and ActiveSupport's JSON + SHA-256
//!   dynamic content hashing.
//! - Reuses matching `discussion_topic_summaries` rows (raw and refined) without calling an LLM.
//! - Handles `discussion_summary_with_cedar` (OSS `CedarClient` has no `.prompt`, so rate-limit
//!   INCR/EXPIRE/DECR + `capture_exception(:discussion_summary)` + 422).
//! - When `bedrock_creds` exist, signs and posts the AWS Bedrock Runtime `InvokeModel` call
//!   (SigV4) as `InstLLM::Client` does, maps Bedrock error types to Rails' HTTP responses,
//!   persists generated `discussion_topic_summaries` rows, and sets `summary_enabled = true`.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use axum::http::StatusCode;
use canvas_db::llm_rows::{self as ldb, NewSummary, SummaryEntryRow, TopicForLlm};
use hmac::{Hmac, Mac};
use indexmap::IndexMap;
use regex::Regex;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::api::{Call, Fallback, raised};
use crate::canvas_http;
use crate::routes::auth::redis_client::{RedisClient, Resp};
use crate::routes::courses::Outcome;

type HmacSha256 = Hmac<Sha256>;

const RAW_CONFIG: &str = "discussion_topic_summary_raw";
const REFINED_CONFIG: &str = "discussion_topic_summary_refined";
const INSIGHT_INFERENCE_CONFIG_VERSION: &str = "insights-V3_A";
const UNABLE: &str = "Sorry, we are unable to summarize this discussion at this time. Please try again later.";

/// `LocaleSelection#available_locales` display names.
fn pretty_locale(locale: &str) -> &'static str {
    match locale {
        "en" => "English (United States)",
        "ar" => "العربية",
        "ca" => "Català",
        "cy" => "Cymraeg",
        "da-x-k12" => "Dansk (GR/GY)",
        "da" => "Dansk (Danmark)",
        "de" => "Deutsch",
        "el" => "Ελληνικά",
        "en-AU" => "English (Australia)",
        "en-CA" => "English (Canada)",
        "en-GB" => "English (United Kingdom)",
        "es-ES" => "Español (España)",
        "es" => "Español (Latinoamérica)",
        "fa" => "فارسی",
        "fi" => "Suomi",
        "fr-CA" => "Français (Canada)",
        "fr" => "Français (France)",
        "ga" => "Gaeilge (Irish) - under development",
        "he" => "עברית",
        "hi" => "हिन्दी (Hindi)",
        "ht" => "Kreyòl Ayisyen",
        "hu" => "Magyar",
        "hy" => "Հայերեն",
        "id" => "Bahasa Indonesia",
        "is" => "Íslenska",
        "it" => "Italiano",
        "ja" => "日本語",
        "ko" => "한국어",
        "mi" => "Te reo Māori",
        "ms" => "Bahasa Melayu",
        "nb-x-k12" => "Norsk bokmål (GS/VGS)",
        "nb" => "Norsk bokmål (Norge)",
        "nl" => "Nederlands",
        "nn" => "Norsk nynorsk",
        "pl" => "Polski",
        "pt-BR" => "Português (Brasil)",
        "pt" => "Português (Portugal)",
        "ru" => "Русский",
        "sl" => "Slovenščina",
        "sv-x-k12" => "Svenska (GR/GY)",
        "sv" => "Svenska (Sverige)",
        "th" => "ไทย",
        "tr" => "Türkçe",
        "uk" => "Українська",
        "vi" => "Tiếng Việt",
        "zh-Hans" => "简体中文",
        "zh-Hant" => "繁體中文",
        _ => "English",
    }
}

/// An `LLMConfig` loaded from `config/llm_configs/<name>.yml`.
struct LlmConfig {
    name: String,
    model_id: String,
    limit: Option<i64>,
    daily_limit: bool,
    template: String,
    options: Map<String, Value>,
}

fn canvas_root() -> String {
    std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into())
}

/// `LLMConfigs.config_for(name)`: `config/llm_configs/<name>.yml`, or nil.
fn llm_config(name: &str) -> Result<Option<LlmConfig>, Fallback> {
    let Ok(raw) = std::fs::read_to_string(format!("{}/config/llm_configs/{name}.yml", canvas_root())) else {
        return Ok(None);
    };
    let doc = raised::yaml_json(&raised::yaml(&raw)?)?;
    let invalid = |message: &str| {
        Fallback::raised("ArgumentError", format!("Error in LLM config {name}: {message}"))
    };
    let cfg_name = doc["name"].as_str().ok_or_else(|| invalid("Name must be a string"))?.to_owned();
    let model_id = doc["model_id"].as_str().ok_or_else(|| invalid("Model ID must be a string"))?.to_owned();
    let (limit, daily_limit) = match &doc["rate_limit"] {
        Value::Null => (None, false),
        Value::Object(r) if r.keys().map(String::as_str).eq(["limit", "period"]) => {
            (r["limit"].as_i64(), r["period"] == "day")
        }
        _ => return Err(invalid("Rate limit must be either nil, or hash with :limit and :period keys")),
    };
    let template = doc["template"].as_str().ok_or_else(|| invalid("Template must be a string"))?.to_owned();
    let options = match &doc["options"] {
        Value::Object(m) => m.clone(),
        Value::Null | Value::Bool(false) => Map::new(),
        _ => return Err(invalid("Options must be a hash")),
    };
    Ok(Some(LlmConfig { name: cfg_name, model_id, limit, daily_limit, template, options }))
}

impl LlmConfig {
    /// `LLMConfig#generate_prompt_and_options(substitutions:)`.
    fn generate_prompt_and_options(&self, subs: &[(&str, &str)]) -> Result<(String, Map<String, Value>), String> {
        let mut prompt = self.template.clone();
        for (k, v) in subs {
            prompt = prompt.replace(&format!("<{k}_PLACEHOLDER>"), v);
        }
        let placeholder_re = placeholder_regex();
        if let Some(remaining) = placeholder_re.find(&prompt) {
            return Err(format!("Template still contains placeholder: {}", remaining.as_str()));
        }
        let mut opts = self.options.clone();
        for val in opts.values_mut() {
            if let Value::String(s) = val {
                // The Ruby loop always starts from the original option value.
                if let Some(&(k, v)) = subs.last() {
                    *s = s.replace(&format!("<{k}_PLACEHOLDER>"), v);
                }
                if let Some(remaining) = placeholder_re.find(s) {
                    return Err(format!("Options still contain placeholder: {}", remaining.as_str()));
                }
            }
        }
        Ok((prompt, opts))
    }
}

fn placeholder_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"<\w+_PLACEHOLDER>").expect("regex"))
}

struct BedrockCreds {
    access_key_id: String,
    secret_access_key: String,
    session_token: Option<String>,
    region: String,
}

enum CredsLookup {
    Missing,
    Present(BedrockCreds),
}

/// `false` where `SmartSearch.bedrock_client` is nil: no `bedrock_creds`
/// in the Rails credentials. Present credentials are left to Rails.
pub(crate) fn bedrock_creds_missing() -> Result<bool, Fallback> {
    Ok(matches!(load_bedrock_creds()?, CredsLookup::Missing))
}

/// Read `bedrock.yml` dynamic setting and `Rails.application.credentials.bedrock_creds`
/// the way `InstLLMHelper.client` + `Canvas::AwsCredentialProvider` read them.
fn load_bedrock_creds() -> Result<CredsLookup, Fallback> {
    let root = canvas_root();
    let read = |name: &str| std::fs::read_to_string(format!("{root}/config/{name}")).ok();
    let mut region = "us-west-2".to_string();
    if let Some(ds) = read("dynamic_settings.yml") {
        if ds.lines().any(|l| !l.trim_start().starts_with('#') && l.contains("bedrock.yml")) {
            // Parse dynamic_settings.yml to inspect bedrock.yml if present
            if let Ok(docs) = yaml_rust2::YamlLoader::load_from_str(&ds) {
                let env_name = std::env::var("RAILS_ENV").unwrap_or_else(|_| "development".into());
                let raw_bedrock = docs
                    .first()
                    .and_then(|d| d[env_name.as_str()]["tree"]["private"]["bedrock.yml"].as_str())
                    .or_else(|| docs.first().and_then(|d| d["development"]["tree"]["private"]["bedrock.yml"].as_str()));
                if let Some(rb) = raw_bedrock {
                    if let Ok(bdocs) = yaml_rust2::YamlLoader::load_from_str(rb) {
                        if let Some(bd) = bdocs.first() {
                            if !bd["vault_credential_path"].is_badvalue() && !bd["vault_credential_path"].is_null() {
                                return Err(Fallback("discussion summary Vault credentials"));
                            }
                            if let Some(r) = bd["bedrock_region"].as_str() {
                                region = r.to_string();
                            }
                        }
                    }
                }
            }
        }
    }
    if std::path::Path::new(&format!("{root}/config/credentials.yml.enc")).exists() {
        return Err(Fallback("discussion summary encrypted credentials"));
    }
    let creds_file = if std::env::var("RAILS_ENV").as_deref() == Ok("test") {
        "credentials.test.yml"
    } else {
        "credentials.yml"
    };
    let Some(raw) = read(creds_file) else {
        return Ok(CredsLookup::Missing);
    };
    let doc = raised::yaml_json(&raised::yaml(&raw)?)?;
    let bc = &doc["bedrock_creds"];
    if bc.is_null() {
        return Ok(CredsLookup::Missing);
    }
    let access_key_id = bc["aws_access_key_id"].as_str().unwrap_or("").to_string();
    let secret_access_key = bc["aws_secret_access_key"].as_str().unwrap_or("").to_string();
    let session_token = bc["aws_security_token"].as_str().map(str::to_string);
    Ok(CredsLookup::Present(BedrockCreds { access_key_id, secret_access_key, session_token, region }))
}

// ============================================================================
// `DiscussionTopic::PromptPresenter` + ActiveSupport JSON/SHA-256 hashing
// ============================================================================

/// `Builder::XmlMarkup` text escaping: `&`, `<`, `>` only.
fn xml_escape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

/// `Builder::XmlMarkup` attribute escaping.
fn xml_escape_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

/// ActiveSupport `Hash#to_json` string escaping (with `escape_html_entities_in_json = true`).
fn active_support_json_string(s: &str) -> String {
    let raw = serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into());
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            _ => out.push(ch),
        }
    }
    out
}

/// Serialize ordered `(key, value)` string pairs the way ActiveSupport's `Hash#to_json` does.
fn active_support_json_object(pairs: &[(&str, &str)]) -> String {
    let mut out = String::from("{");
    for (i, (k, v)) in pairs.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&active_support_json_string(k));
        out.push(':');
        out.push_str(&active_support_json_string(v));
    }
    out.push('}');
    out
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn mention_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"<span class="mceNonEditable mention" data-mention="(\d+)".*?>.*?</span>"#).expect("mention regex"))
}

fn anonymize_mentions(content: &str, anonymized: &HashMap<i64, String>) -> String {
    mention_regex()
        .replace_all(content, |caps: &regex::Captures<'_>| {
            let uid: i64 = caps.get(1).and_then(|m| m.as_str().parse().ok()).unwrap_or(0);
            format!("@{}", anonymized.get(&uid).map_or("unknown", String::as_str))
        })
        .into_owned()
}

/// `PromptPresenter#get_anonymized_user_ids(with_index:)`.
fn anonymized_user_ids(enrollments: &[(i64, String)], with_index: bool) -> HashMap<i64, String> {
    let mut by_user: IndexMap<i64, bool> = IndexMap::new();
    for (uid, kind) in enrollments {
        let is_inst = matches!(kind.as_str(), "TeacherEnrollment" | "TaEnrollment");
        by_user.entry(*uid).and_modify(|v| *v |= is_inst).or_insert(is_inst);
    }
    let mut out = HashMap::with_capacity(by_user.len());
    let mut inst_count = 0usize;
    let mut student_count = 0usize;
    for (uid, is_inst) in by_user {
        let label = if is_inst {
            inst_count += 1;
            if with_index { format!("instructor_{inst_count}") } else { "instructor".to_string() }
        } else {
            student_count += 1;
            if with_index { format!("student_{student_count}") } else { "student".to_string() }
        };
        out.insert(uid, label);
    }
    out
}

fn parts_for_summary(
    parent_id: Option<i64>,
    by_parent: &HashMap<Option<i64>, Vec<&SummaryEntryRow>>,
    anon: &HashMap<i64, String>,
    prefix: &str,
    mut level: usize,
) -> String {
    let mut out = String::new();
    if let Some(entries) = by_parent.get(&parent_id) {
        for entry in entries {
            let user_ident = entry.user_id.and_then(|u| anon.get(&u)).map_or("", String::as_str);
            let current_level = if prefix.is_empty() { level.to_string() } else { format!("{prefix}.{level}") };
            let msg = anonymize_mentions(entry.message.as_deref().unwrap_or(""), anon);
            out.push_str(&format!(
                "<entry user=\"{}\" index=\"{}\">\n{}</entry>\n",
                xml_escape_attr(user_ident),
                xml_escape_attr(&current_level),
                xml_escape_text(&msg),
            ));
            out.push_str(&parts_for_summary(Some(entry.id), by_parent, anon, &current_level, 1));
            level += 1;
        }
    }
    out
}

/// `PromptPresenter#content_for_summary`.
fn content_for_summary(topic: &TopicForLlm, enrollments: &[(i64, String)], entries: &[SummaryEntryRow]) -> String {
    let anon = anonymized_user_ids(enrollments, true);
    let mut by_parent: HashMap<Option<i64>, Vec<&SummaryEntryRow>> = HashMap::new();
    for e in entries {
        by_parent.entry(e.parent_id).or_default().push(e);
    }
    let topic_user = topic.user_id.and_then(|u| anon.get(&u)).map_or("", String::as_str);
    let title = xml_escape_text(topic.title.as_deref().unwrap_or(""));
    let message = xml_escape_text(topic.message.as_deref().unwrap_or(""));
    let entries_xml = parts_for_summary(None, &by_parent, &anon, "", 1);
    format!(
        "<discussion>\n  <topic user=\"{}\">\n    <title>\n{title}    </title>\n    <message>\n{message}    </message>\n  </topic>\n  <entries>\n{entries_xml}  </entries>\n</discussion>\n",
        xml_escape_attr(topic_user),
    )
}

/// `PromptPresenter.focus_for_summary(user_input:)`.
fn focus_for_summary(user_input: Option<&str>) -> String {
    let val = user_input.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("general summary");
    format!("<focus>{}</focus>\n", xml_escape_text(val))
}

/// `PromptPresenter.raw_summary_for_refinement(raw_summary:)`.
fn raw_summary_for_refinement(raw_summary: &str) -> String {
    format!("<raw_summary>{}</raw_summary>\n", xml_escape_text(raw_summary))
}

/// `HtmlTextHelper.strip_tags` removes named references and decodes
/// decimal ones before truncation or word counting.
pub(crate) fn strip_tags(html: &str) -> String {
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

fn message_word_count(message: Option<&str>) -> usize {
    strip_tags(message.unwrap_or_default()).split_ascii_whitespace().count()
}

/// `Attachment#mimetype` from filename extension, falling back to stored `content_type` or `"unknown/unknown"`.
fn attachment_mimetype(filename: Option<&str>, content_type: Option<&str>) -> String {
    if let Some(ext) = filename.and_then(|f| f.rsplit('.').next()).filter(|_| filename.is_some_and(|f| f.contains('.'))) {
        let lower = ext.to_ascii_lowercase();
        let by_ext = match lower.as_str() {
            "pdf" => Some("application/pdf"),
            "txt" => Some("text/plain"),
            "html" | "htm" => Some("text/html"),
            "csv" => Some("text/csv"),
            "json" => Some("application/json"),
            "xml" => Some("application/xml"),
            "png" => Some("image/png"),
            "jpg" | "jpeg" => Some("image/jpeg"),
            "gif" => Some("image/gif"),
            "svg" => Some("image/svg+xml"),
            "doc" => Some("application/msword"),
            "docx" => Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
            "ppt" => Some("application/vnd.ms-powerpoint"),
            "pptx" => Some("application/vnd.openxmlformats-officedocument.presentationml.presentation"),
            "xls" => Some("application/vnd.ms-excel"),
            "xlsx" => Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
            "mp4" => Some("video/mp4"),
            "mp3" => Some("audio/mpeg"),
            "zip" => Some("application/zip"),
            _ => None,
        };
        if let Some(m) = by_ext {
            return m.to_string();
        }
    }
    content_type.filter(|c| !c.is_empty()).unwrap_or("unknown/unknown").to_string()
}

/// `PromptPresenter#content_for_insight(entries: [entry])`.
fn content_for_insight_single(
    topic: &TopicForLlm,
    entry: &ldb::InsightCandidateEntry,
    anon: &HashMap<i64, String>,
) -> String {
    let title = xml_escape_text(topic.title.as_deref().unwrap_or(""));
    let message = xml_escape_text(topic.message.as_deref().unwrap_or(""));
    let role_tag = match anon.get(&entry.user_id) {
        Some(r) => format!("    <user_enrollment_type>{}</user_enrollment_type>\n", xml_escape_text(r)),
        None => "    <user_enrollment_type/>\n".to_string(),
    };
    let wc = message_word_count(entry.message.as_deref());
    let mut att_xml = String::new();
    if entry.attachment_id.is_some() && entry.att_filename.is_some() {
        let fname = match entry.att_display_name.as_deref() {
            Some(n) => format!("          <filename>{}</filename>\n", xml_escape_text(n)),
            None => "          <filename/>\n".to_string(),
        };
        let mime = attachment_mimetype(entry.att_filename.as_deref(), entry.att_content_type.as_deref());
        let att_wc = entry
            .att_word_count
            .map_or(String::new(), |w| format!("          <word_count>{w}</word_count>\n"));
        att_xml = format!(
            "    <attachments>\n      <attachment>\n{fname}          <content_type>{}</content_type>\n{att_wc}      </attachment>\n    </attachments>\n",
            xml_escape_text(&mime),
        );
    }
    let content = xml_escape_text(&anonymize_mentions(entry.message.as_deref().unwrap_or(""), anon));
    let item_xml = format!(
        "<item id=\"0\">\n  <metadata>\n{role_tag}    <word_count>{wc}</word_count>\n{att_xml}  </metadata>\n  <content>\n{content}  </content>\n</item>\n"
    );
    format!(
        "<discussion>\n  <topic>\n    <title>\n{title}    </title>\n    <message>\n{message}    </message>\n  </topic>\n  <chunk>\n    <items>\n{item_xml}    </items>\n  </chunk>\n</discussion>\n"
    )
}

// ============================================================================
// AWS Bedrock Runtime SigV4 `InvokeModel` call
// ============================================================================

fn sigv4_uri_encode(s: &str) -> String {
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

fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(key).expect("hmac key");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

enum BedrockResult {
    Ok {
        text: String,
        input_tokens: i32,
        output_tokens: i32,
    },
    ServiceQuotaExceeded,
    Throttled,
    ValidationTooLong,
    ValidationError,
    OtherError(String),
}

/// Shared SigV4 request for Bedrock Runtime's InvokeModel API.
async fn post_model(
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

pub(crate) async fn embed_search_query(input: &str) -> Result<Value, Fallback> {
    let CredsLookup::Present(creds) = load_bedrock_creds()? else {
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

async fn invoke_bedrock(creds: &BedrockCreds, model_id: &str, prompt: &str, options: &Map<String, Value>) -> BedrockResult {
    // Build body per `InstLLM::Client` / `ClaudeParameters`
    let mut payload = Map::new();
    if model_id.starts_with("anthropic.") {
        payload.insert("messages".into(), json!([{ "role": "user", "content": prompt }]));
        payload.insert("anthropic_version".into(), json!("bedrock-2023-05-31"));
        payload.insert("max_tokens".into(), json!(2000));
        for key in ["anthropic_version", "max_tokens", "stop_sequences", "temperature", "top_k", "top_p", "system"] {
            if let Some(v) = options.get(key).filter(|v| !v.is_null()) {
                payload.insert(key.into(), v.clone());
            }
        }
    } else if model_id.starts_with("meta.llama3") {
        let p = format!(
            "<|begin_of_text|><|start_header_id|>user<|end_header_id|>\n\n{prompt}<|eot_id|><|start_header_id|>assistant<|end_header_id|>\n\n"
        );
        payload.insert("prompt".into(), json!(p));
        for key in ["max_gen_len", "temperature", "top_p"] {
            if let Some(v) = options.get(key).filter(|v| !v.is_null()) {
                payload.insert(key.into(), v.clone());
            }
        }
    } else if model_id.starts_with("mistral.") {
        payload.insert("prompt".into(), json!(format!("<s>[INST] {prompt} [/INST]")));
        for key in ["max_tokens", "stop", "temperature", "top_p", "top_k"] {
            if let Some(v) = options.get(key).filter(|v| !v.is_null()) {
                payload.insert(key.into(), v.clone());
            }
        }
    } else {
        return BedrockResult::OtherError(format!("InstLLM::UnknownArgumentError: {model_id}"));
    }
    let body_bytes = match serde_json::to_vec(&Value::Object(payload)) {
        Ok(b) => b,
        Err(e) => return BedrockResult::OtherError(e.to_string()),
    };

    let res = match post_model(creds, model_id, &body_bytes).await {
        Ok(r) => r,
        Err(e) => return BedrockResult::OtherError(format!("Bedrock HTTP error: {e:?}")),
    };

    if (200..300).contains(&res.status) {
        let Ok(v) = serde_json::from_slice::<Value>(&res.body) else {
            return BedrockResult::OtherError("Bedrock response JSON parse error".into());
        };
        if model_id.starts_with("anthropic.") {
            let text = v.get("content").and_then(|c| c.get(0)).and_then(|c| c.get("text")).and_then(Value::as_str);
            let in_tok = v.get("usage").and_then(|u| u.get("input_tokens")).and_then(Value::as_i64);
            let out_tok = v.get("usage").and_then(|u| u.get("output_tokens")).and_then(Value::as_i64);
            match (text, in_tok, out_tok) {
                (Some(t), Some(i), Some(o)) => {
                    return BedrockResult::Ok { text: t.to_string(), input_tokens: i as i32, output_tokens: o as i32 };
                }
                _ => return BedrockResult::OtherError("Bedrock Claude response missing fields".into()),
            }
        } else if model_id.starts_with("meta.llama3") {
            let text = v.get("generation").and_then(Value::as_str);
            let in_tok = v.get("prompt_token_count").and_then(Value::as_i64).unwrap_or(0);
            let out_tok = v.get("generation_token_count").and_then(Value::as_i64).unwrap_or(0);
            if let Some(t) = text {
                return BedrockResult::Ok { text: t.to_string(), input_tokens: in_tok as i32, output_tokens: out_tok as i32 };
            }
            return BedrockResult::OtherError("Bedrock Llama3 response missing generation".into());
        } else {
            let text = v.get("outputs").and_then(|o| o.get(0)).and_then(|o| o.get("text")).and_then(Value::as_str);
            if let Some(t) = text {
                return BedrockResult::Ok { text: t.to_string(), input_tokens: -1, output_tokens: -1 };
            }
            return BedrockResult::OtherError("Bedrock Mistral response missing text".into());
        }
    }

    // Error response mapping matching `InstLLM::Client#map_error_type`
    let parsed_err = serde_json::from_slice::<Value>(&res.body).ok();
    let err_type = res
        .header("x-amzn-errortype")
        .map(|s| s.split(':').next().unwrap_or(s).to_string())
        .or_else(|| {
            parsed_err
                .as_ref()
                .and_then(|v| v.get("__type").or_else(|| v.get("code")).and_then(Value::as_str))
                .map(|s| s.rsplit('#').next().unwrap_or(s).to_string())
        })
        .unwrap_or_default();
    let err_msg = parsed_err
        .as_ref()
        .and_then(|v| v.get("message").or_else(|| v.get("Message")).and_then(Value::as_str))
        .map(str::to_string)
        .unwrap_or_else(|| String::from_utf8_lossy(&res.body).into_owned());

    match err_type.as_str() {
        "ServiceQuotaExceededException" => BedrockResult::ServiceQuotaExceeded,
        "ThrottlingException" => BedrockResult::Throttled,
        "ValidationException" => {
            if err_msg.contains("too long") {
                BedrockResult::ValidationTooLong
            } else {
                BedrockResult::ValidationError
            }
        }
        _ => {
            let m = if err_msg.is_empty() { format!("HTTP {}", res.status) } else { err_msg };
            BedrockResult::OtherError(format!("{m} caused by {m}"))
        }
    }
}

fn error_json(call: &Call, status: StatusCode, message: &str) -> axum::response::Response {
    call.enc.render(status, json!({ "error": message }))
}

async fn capture_summary_error(call: &Call, message: &str) -> Result<(), Fallback> {
    use canvas_core::yaml::Value as Y;
    let pool = call.ctx.app.db.default_pool();
    let s = |v: &str| Y::Str(v.to_string());
    let rc = call.ctx.request_context.as_ref();
    let data = Y::Hash(vec![
        (s("inst.team"), s("vice")),
        (s("type"), s("discussion_summary")),
        (s("request_id"), rc.map_or(Y::Nil, |rc| Y::Str(rc.id()))),
        (s("session_id"), rc.and_then(|rc| rc.session_id()).map_or(Y::Nil, Y::Str)),
        (s("meta_headers"), rc.map_or(Y::Nil, |rc| Y::Str(rc.meta()))),
        (s("exception_message"), s(message)),
        (s("hostname"), s(&std::env::var("HOSTNAME").unwrap_or_default())),
        (s("pid"), Y::Int(std::process::id().into())),
    ]);
    let email = crate::api::error_report::unknown_email();
    let now = call.ctx.clock.now_naive();
    ldb::insert_captured_error_report(pool, "discussion_summary", message, &email, &canvas_core::yaml::encode(&data), now).await?;
    Ok(())
}

enum GenOutcome {
    Generated { text: String, input_tokens: i32, output_tokens: i32, generation_time: f64 },
    Response(axum::response::Response),
}

async fn run_llm_step(
    call: &Call,
    cfg: &LlmConfig,
    user_uuid: &str,
    use_cedar: bool,
    substitutions: &[(&str, &str)],
) -> Result<GenOutcome, Fallback> {
    let (prompt, options) = match cfg.generate_prompt_and_options(substitutions) {
        Ok(result) => result,
        Err(message) => {
            capture_summary_error(call, &message).await?;
            return Ok(GenOutcome::Response(error_json(call, StatusCode::UNPROCESSABLE_ENTITY, UNABLE)));
        }
    };
    let mut creds = None;
    let mut redis_key: Option<String> = None;
    let mut redis_opt: Option<RedisClient> = None;

    if let Some(limit) = cfg.limit {
        // `with_rate_limit`'s GET raises without Redis, and the action
        // rescues it: `capture_exception(:discussion_summary)` and a 422
        let mut redis = match RedisClient::open(call.ctx.app.test_mode) {
            Ok(r) => r,
            Err(e) => {
                let message = e.rails_message().unwrap_or_else(|| e.to_string());
                capture_summary_error(call, &message).await?;
                return Ok(GenOutcome::Response(error_json(call, StatusCode::UNPROCESSABLE_ENTITY, UNABLE)));
            }
        };
        if !cfg.daily_limit {
            return Err(Fallback::raised("NotImplementedError", "Only 'day' is supported as a rate limit period.".to_owned()));
        }
        let key = rate_key(call, user_uuid, cfg);
        let current = match redis.cmd(&["GET", &key]) {
            Ok(Resp::Error(message)) | Err(message) => {
                capture_summary_error(call, &message).await?;
                return Ok(GenOutcome::Response(error_json(call, StatusCode::UNPROCESSABLE_ENTITY, UNABLE)));
            }
            Ok(value) => value.into_i64().unwrap_or(0),
        };
        if current >= limit {
            let msg = format!(
                "Sorry, you have reached the maximum number of summary generations allowed ({limit}) for now. Please try again later."
            );
            return Ok(GenOutcome::Response(error_json(call, StatusCode::TOO_MANY_REQUESTS, &msg)));
        }
        // Resolve credentials before INCR. A credential provider the
        // server cannot use must not consume a limit twice on a retry.
        if !use_cedar {
            creds = Some(load_bedrock_creds()?);
        }
        for args in [&["INCR", key.as_str()][..], &["EXPIRE", key.as_str(), "86400"][..]] {
            if let Ok(Resp::Error(message)) | Err(message) = redis.cmd(args) {
                capture_summary_error(call, &message).await.map_err(Fallback::after_write)?;
                return Ok(GenOutcome::Response(error_json(call, StatusCode::UNPROCESSABLE_ENTITY, UNABLE)));
            }
        }
        redis_key = Some(key);
        redis_opt = Some(redis);
    }

    let decr = |redis_opt: &mut Option<RedisClient>, redis_key: &Option<String>| {
        if let (Some(r), Some(k)) = (redis_opt.as_mut(), redis_key.as_deref()) {
            let _ = r.cmd(&["DECR", k]);
        }
    };

    if use_cedar {
        // OSS `CedarClient` only defines `.enabled?` (no `.prompt`), so `CedarClient.prompt` raises NoMethodError
        decr(&mut redis_opt, &redis_key);
        capture_summary_error(call, "undefined method 'prompt' for class CedarClient").await?;
        return Ok(GenOutcome::Response(error_json(call, StatusCode::UNPROCESSABLE_ENTITY, UNABLE)));
    }

    let creds = match if let Some(c) = creds { c } else { load_bedrock_creds()? } {
        CredsLookup::Missing => {
            decr(&mut redis_opt, &redis_key);
            capture_summary_error(call, "undefined method '[]' for nil").await?;
            return Ok(GenOutcome::Response(error_json(call, StatusCode::UNPROCESSABLE_ENTITY, UNABLE)));
        }
        CredsLookup::Present(c) => c,
    };

    let started = std::time::Instant::now();
    let res = invoke_bedrock(&creds, &cfg.model_id, &prompt, &options).await;
    let elapsed = (started.elapsed().as_secs_f64() * 100.0).round() / 100.0;

    match res {
        BedrockResult::Ok { text, input_tokens, output_tokens } => {
            Ok(GenOutcome::Generated { text, input_tokens, output_tokens, generation_time: elapsed })
        }
        BedrockResult::ServiceQuotaExceeded => {
            decr(&mut redis_opt, &redis_key);
            Ok(GenOutcome::Response(error_json(
                call,
                StatusCode::SERVICE_UNAVAILABLE,
                "Sorry, we are currently experiencing high demand. Please try again later.",
            )))
        }
        BedrockResult::Throttled => {
            decr(&mut redis_opt, &redis_key);
            Ok(GenOutcome::Response(error_json(
                call,
                StatusCode::SERVICE_UNAVAILABLE,
                "Sorry, the service is currently busy. Please try again later.",
            )))
        }
        BedrockResult::ValidationTooLong => {
            decr(&mut redis_opt, &redis_key);
            Ok(GenOutcome::Response(error_json(
                call,
                StatusCode::UNPROCESSABLE_ENTITY,
                "Sorry, we are unable to summarize this discussion as it is too long.",
            )))
        }
        BedrockResult::ValidationError => {
            decr(&mut redis_opt, &redis_key);
            Ok(GenOutcome::Response(error_json(
                call,
                StatusCode::UNPROCESSABLE_ENTITY,
                "Oops! There was an error validating the service request. Please try again later.",
            )))
        }
        BedrockResult::OtherError(msg) => {
            decr(&mut redis_opt, &redis_key);
            capture_summary_error(call, &msg).await?;
            Ok(GenOutcome::Response(error_json(call, StatusCode::UNPROCESSABLE_ENTITY, UNABLE)))
        }
    }
}

async fn raw_dynamic_content(
    pool: &canvas_db::PgPool,
    topic: &TopicForLlm,
    course_id: i64,
    focus: &str,
) -> Result<(String, String), Fallback> {
    let enrollments = ldb::active_course_enrollments(pool, course_id).await?;
    let entries = ldb::active_topic_entries(pool, topic.id).await?;
    let content = content_for_summary(topic, &enrollments, &entries);
    let dynamic = active_support_json_object(&[("CONTENT", &content), ("FOCUS", focus)]);
    Ok((content, sha256_hex(dynamic.as_bytes())))
}

fn rate_key(call: &Call, uuid: &str, config: &LlmConfig) -> String {
    let day = call.ctx.clock.now().format("%Y%m%d");
    format!("inst_llm_helper/rate_limit/{uuid}/{}/{day}", config.name)
}

fn summary_usage(call: &Call, uuid: &str, config: &LlmConfig) -> Result<i64, Fallback> {
    let key = rate_key(call, uuid, config);
    let test_mode = call.ctx.app.test_mode;
    let count = RedisClient::connect_or_raise(test_mode)?
        .get(&key)
        .map_err(|_| crate::routes::auth::redis_client::unreachable(test_mode))?;
    Ok(count.and_then(|v| v.trim().parse().ok()).unwrap_or(0))
}

pub(super) async fn find(call: &Call, topic_id: i64, course_id: i64, me: i64) -> Outcome {
    let (Some(raw), Some(refined)) = (llm_config(RAW_CONFIG)?, llm_config(REFINED_CONFIG)?) else {
        return Ok(error_json(call, StatusCode::UNPROCESSABLE_ENTITY, UNABLE));
    };
    let pool = call.ctx.app.db.default_pool();
    let uuid = canvas_db::users::profile(pool, me).await?.and_then(|u| u.uuid).unwrap_or_default();
    let current_count = summary_usage(call, &uuid, &raw)?;
    let latest = canvas_db::discussions_store::find_latest_discussion_summary(pool, topic_id, me, &refined.name).await?;
    let Some(summary) = latest.filter(|s| s.raw_hash.is_some()) else {
        return Ok(error_json(call, StatusCode::NOT_FOUND, "No summary found."));
    };
    let topic = ldb::topic_for_llm(pool, topic_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let focus = focus_for_summary(summary.user_input.as_deref());
    let (_, hash) = raw_dynamic_content(pool, &topic, course_id, &focus).await?;
    Ok(call.json(json!({
        "id": summary.id,
        "text": summary.summary,
        "userInput": summary.user_input,
        "obsolete": summary.raw_hash.as_ref() != Some(&hash),
        "usage": { "currentCount": current_count, "limit": raw.limit },
    })))
}

/// From the point where `find_or_create_summary` has authorized the viewer.
pub(super) async fn generate(call: &Call, topic_id: i64, course_id: i64, root_account_id: i64, me: i64) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    // `unless !!llm_config_raw && !!llm_config_refined`
    let (Some(raw_cfg), Some(ref_cfg)) = (llm_config(RAW_CONFIG)?, llm_config(REFINED_CONFIG)?) else {
        return Ok(error_json(call, StatusCode::UNPROCESSABLE_ENTITY, UNABLE));
    };
    let Some(topic) = ldb::topic_for_llm(pool, topic_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let use_cedar = crate::routes::groups_collab::feature_enabled(
        call,
        canvas_db::feature_flags::ContextRef::Account(root_account_id),
        "discussion_summary_with_cedar",
    )
    .await?;
    // Pre-check credentials readability before any write (when Cedar is off)
    if !use_cedar {
        let _ = load_bedrock_creds()?;
    }

    let user_input = call.params.get("userInput").map(str::to_string);
    let focus = focus_for_summary(user_input.as_deref());
    let (raw_content, raw_hash) = raw_dynamic_content(pool, &topic, course_id, &focus).await?;
    let user_uuid = canvas_db::users::profile(pool, me).await?.and_then(|u| u.uuid).unwrap_or_default();

    // 1. Fetch or create raw summary
    let raw_summary = if let Some(existing) = ldb::find_matching_summary(pool, topic_id, &raw_cfg.name, &raw_hash, None).await? {
        existing
    } else {
        let subs = [("CONTENT", raw_content.as_str()), ("FOCUS", focus.as_str())];
        match run_llm_step(call, &raw_cfg, &user_uuid, use_cedar, &subs).await? {
            GenOutcome::Response(resp) => return Ok(resp),
            GenOutcome::Generated { text, input_tokens, output_tokens, generation_time } => {
                let now = call.ctx.clock.now_naive();
                let id = ldb::insert_summary(
                    pool,
                    &NewSummary {
                        root_account_id,
                        discussion_topic_id: topic_id,
                        llm_config_version: &raw_cfg.name,
                        dynamic_content_hash: &raw_hash,
                        user_id: me,
                        user_input: user_input.as_deref(),
                        summary: &text,
                        input_tokens,
                        output_tokens,
                        generation_time,
                        parent_id: None,
                        locale: None,
                        now,
                    },
                )
                .await?;
                ldb::ExistingSummary { id, summary: text }
            }
        }
    };

    // 2. Fetch or create refined summary (locale is English here: `check_prereqs` enforces English)
    let locale_str = "en";
    let pretty = pretty_locale(locale_str);
    let refined_content = raw_summary_for_refinement(&raw_summary.summary);
    let refined_hash = sha256_hex(
        active_support_json_object(&[("CONTENT", &refined_content), ("FOCUS", &focus), ("LOCALE", pretty)]).as_bytes(),
    );

    let refined_summary = if let Some(existing) =
        ldb::find_matching_summary(pool, topic_id, &ref_cfg.name, &refined_hash, Some(raw_summary.id)).await?
    {
        existing
    } else {
        let subs = [("CONTENT", refined_content.as_str()), ("FOCUS", focus.as_str()), ("LOCALE", pretty)];
        match run_llm_step(call, &ref_cfg, &user_uuid, use_cedar, &subs)
            .await
            .map_err(crate::api::Fallback::after_write)?
        {
            GenOutcome::Response(resp) => return Ok(resp),
            GenOutcome::Generated { text, input_tokens, output_tokens, generation_time } => {
                let now = call.ctx.clock.now_naive();
                let id = ldb::insert_summary(
                    pool,
                    &NewSummary {
                        root_account_id,
                        discussion_topic_id: topic_id,
                        llm_config_version: &ref_cfg.name,
                        dynamic_content_hash: &refined_hash,
                        user_id: me,
                        user_input: user_input.as_deref(),
                        summary: &text,
                        input_tokens,
                        output_tokens,
                        generation_time,
                        parent_id: Some(raw_summary.id),
                        locale: Some(locale_str),
                        now,
                    },
                )
                .await?;
                ldb::ExistingSummary { id, summary: text }
            }
        }
    };

    // `unless @topic.summary_enabled { @topic.update!(summary_enabled: true) }`
    if !topic.summary_enabled.unwrap_or(false) {
        let now = call.ctx.clock.now_naive();
        ldb::enable_topic_summary(pool, topic_id, now).await?;
    }

    let current_count = summary_usage(call, &user_uuid, &raw_cfg).map_err(Fallback::after_write)?;

    Ok(call.json(json!({
        "id": refined_summary.id,
        "text": refined_summary.summary,
        "usage": {
            "currentCount": current_count,
            "limit": raw_cfg.limit,
        }
    })))
}

/// `DiscussionTopicInsight#needs_processing?` and `#student_ids_needs_processing`.
/// Computes `PromptPresenter#content_for_insight` and `hash_for_dynamic_content`
/// for every candidate student root entry and filters out `(entry_id, hash)` pairs
/// already stored in `discussion_topic_insight_entries`.
pub(super) async fn insight_processing(
    pool: &canvas_db::PgPool,
    topic_id: i64,
    course_id: i64,
    insight_id: i64,
) -> Result<(bool, Vec<String>), Fallback> {
    let Some(topic) = ldb::topic_for_llm(pool, topic_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let entries = ldb::insight_candidate_entries(pool, topic_id, course_id).await?;
    let locale = ldb::course_locale(pool, course_id).await?.unwrap_or_else(|| "en".into());
    let pretty = pretty_locale(&locale);

    let unprocessed: Vec<String> = if entries.is_empty() {
        vec![]
    } else {
        let enrollments = ldb::active_course_enrollments(pool, course_id).await?;
        let anon = anonymized_user_ids(&enrollments, false);
        let hashes: Vec<String> = entries
            .iter()
            .map(|e| {
                let content = content_for_insight_single(&topic, e, &anon);
                let json = active_support_json_object(&[
                    ("CONTENT", &content),
                    ("INFERENCE_CONFIG_VERSION", INSIGHT_INFERENCE_CONFIG_VERSION),
                    ("LOCALE", pretty),
                ]);
                sha256_hex(json.as_bytes())
            })
            .collect();
        let entry_ids: Vec<i64> = entries.iter().map(|e| e.id).collect();
        let existing: HashSet<(i64, String)> = ldb::existing_insight_entry_hashes(pool, topic_id, &entry_ids, &hashes)
            .await?
            .into_iter()
            .collect();
        entries
            .iter()
            .zip(hashes.iter())
            .filter(|(e, h)| !existing.contains(&(e.id, (*h).clone())))
            .map(|(e, _)| e.user_id.to_string())
            .collect()
    };

    let processed = ldb::processed_insight_entries(pool, topic_id, insight_id, &locale).await?;
    let deleted: Vec<String> = processed
        .iter()
        .filter(|(state, _)| state == "deleted")
        .map(|(_, user)| user.map_or(String::new(), |u| u.to_string()))
        .collect();
    let needs = !unprocessed.is_empty() || !deleted.is_empty();
    let mut ids: Vec<String> = Vec::new();
    for id in unprocessed.into_iter().chain(deleted) {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok((needs, ids))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_presenter_insight_matches_ruby() {
        let topic = TopicForLlm {
            id: 1,
            context_id: 10,
            user_id: Some(1),
            title: Some(r#"A & B <c> "d" 'e'"#.into()),
            message: Some(String::new()),
            summary_enabled: Some(false),
        };
        let entry = ldb::InsightCandidateEntry {
            id: 100,
            user_id: 2,
            message: Some("hi <b>there</b>".into()),
            attachment_id: None,
            att_display_name: None,
            att_filename: None,
            att_content_type: None,
            att_word_count: None,
        };
        let mut anon = HashMap::new();
        anon.insert(2, "student".to_string());
        let xml = content_for_insight_single(&topic, &entry, &anon);
        assert_eq!(
            xml,
            "<discussion>\n  <topic>\n    <title>\nA &amp; B &lt;c&gt; \"d\" 'e'    </title>\n    <message>\n    </message>\n  </topic>\n  <chunk>\n    <items>\n<item id=\"0\">\n  <metadata>\n    <user_enrollment_type>student</user_enrollment_type>\n    <word_count>2</word_count>\n  </metadata>\n  <content>\nhi &lt;b&gt;there&lt;/b&gt;  </content>\n</item>\n    </items>\n  </chunk>\n</discussion>\n"
        );
        let j = active_support_json_object(&[
            ("CONTENT", &xml),
            ("INFERENCE_CONFIG_VERSION", INSIGHT_INFERENCE_CONFIG_VERSION),
            ("LOCALE", "English"),
        ]);
        assert!(j.contains("\\u003cdiscussion\\u003e"));
        assert!(j.contains("\\u0026amp;"));
    }

    #[test]
    fn focus_and_raw_summary_match_ruby() {
        assert_eq!(focus_for_summary(None), "<focus>general summary</focus>\n");
        assert_eq!(focus_for_summary(Some("  key & <points> ")), "<focus>key &amp; &lt;points&gt;</focus>\n");
        assert_eq!(raw_summary_for_refinement("raw <summary> & \"x\""), "<raw_summary>raw &lt;summary&gt; &amp; \"x\"</raw_summary>\n");
    }
}
