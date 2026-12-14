//! `DeveloperKey.sns(region:)` and `NotificationEndpoint#create_platform_endpoint`:
//! the AWS SNS Query API call Rails makes through `Aws::SNS::Client`, signed
//! with SigV4 from `Rails.application.credentials.sns_creds`.

use crate::api::Fallback;
use crate::canvas_http;

/// `Aws::SNS::Client.new(Rails.application.credentials.sns_creds.merge(region:))`'s
/// options from the credentials.
pub(crate) struct SnsCreds {
    access_key_id: Option<String>,
    secret_access_key: Option<String>,
    session_token: Option<String>,
    endpoint: Option<String>,
}

/// A Ruby exception with a class named at runtime, raised before a write.
pub(crate) fn raise(class: String, message: String) -> Fallback {
    let e = crate::after_write::DynamicRubyError { class, message };
    crate::after_write::note_error(&e, &e);
    Fallback::RAISED
}

/// `Rails.application.credentials.sns_creds`, or `None` when it's nil (the
/// client is then nil, and `create_platform_endpoint` raises NoMethodError).
pub(crate) fn creds(test_mode: bool) -> Result<Option<SnsCreds>, Fallback> {
    let Some(c) = crate::vault::credential("sns_creds", test_mode)? else {
        return Ok(None);
    };
    if c.as_hash().is_none() {
        // `settings.merge(region:)` on a value that isn't a Hash
        let class = match &c {
            yaml_rust2::Yaml::Boolean(true) => "true".to_string(),
            yaml_rust2::Yaml::Integer(_) => "an instance of Integer".to_string(),
            yaml_rust2::Yaml::Real(_) => "an instance of Float".to_string(),
            yaml_rust2::Yaml::Array(_) => "an instance of Array".to_string(),
            _ => "an instance of String".to_string(),
        };
        return Err(raise("NoMethodError".into(), format!("undefined method 'merge' for {class}")));
    }
    let s = |k: &str| match &c[k] {
        yaml_rust2::Yaml::String(v) => Some(v.clone()),
        yaml_rust2::Yaml::Integer(i) => Some(i.to_string()),
        _ => None,
    };
    Ok(Some(SnsCreds {
        access_key_id: s("access_key_id"),
        secret_access_key: s("secret_access_key"),
        session_token: s("session_token"),
        endpoint: s("endpoint"),
    }))
}

/// A failed SNS call, as the SDK raises it.
pub(crate) enum SnsCallError {
    /// An error response: `Aws::SNS::Errors::<code>` with its message
    /// (the class name when the message is empty).
    Sns { code: String, message: String },
    /// `Seahorse::Client::NetworkingError`.
    Network(String),
    /// A client error raised before the request (credentials, region).
    Client { class: String, message: String },
}

impl SnsCallError {
    pub(crate) fn class(&self) -> String {
        match self {
            SnsCallError::Sns { code, .. } => format!("Aws::SNS::Errors::{code}"),
            SnsCallError::Network(_) => "Seahorse::Client::NetworkingError".into(),
            SnsCallError::Client { class, .. } => class.clone(),
        }
    }
    pub(crate) fn message(&self) -> String {
        match self {
            SnsCallError::Sns { message, .. } if message.is_empty() => self.class(),
            SnsCallError::Sns { message, .. } | SnsCallError::Network(message) | SnsCallError::Client { message, .. } => message.clone(),
        }
    }
    /// The exception, raised before any write.
    pub(crate) fn raise(&self) -> Fallback {
        raise(self.class(), self.message())
    }
}

/// `Aws::ARNParser.parse(arn).region`, or `InvalidARNError`.
pub(crate) fn arn_region(arn: &str) -> Option<&str> {
    let parts: Vec<&str> = arn.splitn(6, ':').collect();
    // `ARN#valid?`: partition, service and resource present
    (parts.len() == 6 && !parts[1].is_empty() && !parts[2].is_empty() && !parts[5].is_empty()).then(|| parts[3])
}

pub(crate) fn invalid_arn() -> Fallback {
    raise("Aws::Errors::InvalidARNError".into(), "Aws::Errors::InvalidARNError".into())
}

/// `Seahorse::Util.host_label?`
fn host_label(s: &str) -> bool {
    !s.is_empty() && s.len() <= 63 && !s.starts_with('-') && !s.ends_with('-') && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// An `Aws::SNS::Client` for one region.
pub(crate) struct Client<'a> {
    creds: &'a SnsCreds,
    region: String,
}

impl<'a> Client<'a> {
    /// `Aws::SNS::Client.new(settings.merge(region:))`: the region checks.
    pub(crate) fn new(creds: &'a SnsCreds, region: &str) -> Result<Client<'a>, SnsCallError> {
        if region.is_empty() {
            return Err(SnsCallError::Client {
                class: "Aws::Errors::MissingRegionError".into(),
                message: "No region was provided. Configure the `:region` option or export the region name to ENV['AWS_REGION']".into(),
            });
        }
        let custom = creds.endpoint.is_some() || std::env::var_os("AWS_ENDPOINT_URL_SNS").is_some() || std::env::var_os("AWS_ENDPOINT_URL").is_some();
        if !custom && !host_label(region) {
            return Err(SnsCallError::Client {
                class: "Aws::Errors::InvalidRegionError".into(),
                message: include_str!("aws_invalid_region.txt").into(),
            });
        }
        Ok(Client { creds, region: region.into() })
    }

    /// The static keys, else the default chain's environment keys.
    fn keys(&self) -> Option<crate::aws_sigv4::Creds> {
        match (&self.creds.access_key_id, &self.creds.secret_access_key) {
            (Some(a), Some(s)) if !a.is_empty() && !s.is_empty() => Some(crate::aws_sigv4::Creds {
                access_key_id: a.clone(),
                secret_access_key: s.clone(),
                session_token: self.creds.session_token.clone(),
            }),
            _ => {
                let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
                let a = env("AWS_ACCESS_KEY_ID").or_else(|| env("AMAZON_ACCESS_KEY_ID"))?;
                let s = env("AWS_SECRET_ACCESS_KEY").or_else(|| env("AMAZON_SECRET_ACCESS_KEY"))?;
                Some(crate::aws_sigv4::Creds { access_key_id: a, secret_access_key: s, session_token: env("AWS_SESSION_TOKEN") })
            }
        }
    }

    fn endpoint(&self) -> String {
        self.creds
            .endpoint
            .clone()
            .or_else(|| std::env::var("AWS_ENDPOINT_URL_SNS").ok())
            .or_else(|| std::env::var("AWS_ENDPOINT_URL").ok())
            .unwrap_or_else(|| format!("https://sns.{}.amazonaws.com", self.region))
    }

    /// One signed Query API request (`Aws::Query::Handler`, params sorted
    /// by name, `Seahorse::Util.uri_escape`d): the body of a 2xx.
    async fn call(&self, params: &[(&str, &str)]) -> Result<String, SnsCallError> {
        let Some(keys) = self.keys() else {
            return Err(SnsCallError::Client {
                class: "Aws::Errors::MissingCredentialsError".into(),
                message: "unable to sign request without credentials set".into(),
            });
        };
        let mut sorted: Vec<&(&str, &str)> = params.iter().collect();
        sorted.sort_by_key(|(k, _)| *k);
        let body = sorted.iter().map(|(k, v)| format!("{}={}", uri_escape(k), uri_escape(v))).collect::<Vec<_>>().join("&");
        let endpoint = self.endpoint();
        let url = format!("{}/", endpoint.trim_end_matches('/'));
        let content_type = "application/x-www-form-urlencoded; charset=utf-8";
        let signed = crate::aws_sigv4::sign_post(&keys, "sns", &self.region, &url, &[("content-type", content_type)], body.as_bytes(), chrono::Utc::now());
        let headers: Vec<(&str, &str)> = signed.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        tracing::info!(url = %url, action = params[0].1, "sns call");
        let res = canvas_http::post_with_headers(&url, &headers, body.as_bytes())
            .await
            .map_err(|e| SnsCallError::Network(crate::dynamodb::networking_message(&url, &e)))?;
        let text = String::from_utf8_lossy(&res.body).into_owned();
        if (200..300).contains(&res.status) {
            return Ok(text);
        }
        // `Aws::Xml::ErrorHandler`: the body's `<Code>`, else the status
        let code = if text.is_empty() { None } else { first_match(&text, "Code").map(|c| xml_unescape(&c)) };
        let code = code.unwrap_or_else(|| http_status_error_code(res.status));
        let message = if text.is_empty() { String::new() } else { first_match(&text, "Message").map(|m| xml_unescape(&m)).unwrap_or_default() };
        Err(SnsCallError::Sns { code, message })
    }

    /// `create_platform_endpoint(...)[:endpoint_arn]`
    pub(crate) async fn create_platform_endpoint(&self, application_arn: &str, token: &str, custom_user_data: &str) -> Result<Option<String>, SnsCallError> {
        let body = self
            .call(&[
                ("Action", "CreatePlatformEndpoint"),
                ("CustomUserData", custom_user_data),
                ("PlatformApplicationArn", application_arn),
                ("Token", token),
                ("Version", "2010-03-31"),
            ])
            .await?;
        Ok(tag(&body, "EndpointArn").map(|a| xml_unescape(&a)))
    }

    /// `set_endpoint_attributes(endpoint_arn:, attributes: { "CustomUserData" => ... })`
    pub(crate) async fn set_custom_user_data(&self, endpoint_arn: &str, custom_user_data: &str) -> Result<(), SnsCallError> {
        self.call(&[
            ("Action", "SetEndpointAttributes"),
            ("Attributes.entry.1.key", "CustomUserData"),
            ("Attributes.entry.1.value", custom_user_data),
            ("EndpointArn", endpoint_arn),
            ("Version", "2010-03-31"),
        ])
        .await?;
        Ok(())
    }

    /// `get_endpoint_attributes(endpoint_arn:).attributes`
    pub(crate) async fn get_endpoint_attributes(&self, endpoint_arn: &str) -> Result<std::collections::HashMap<String, String>, SnsCallError> {
        let body = self.call(&[("Action", "GetEndpointAttributes"), ("EndpointArn", endpoint_arn), ("Version", "2010-03-31")]).await?;
        Ok(parse_attributes_xml(&body))
    }

    /// `delete_endpoint(endpoint_arn:)`
    pub(crate) async fn delete_endpoint(&self, endpoint_arn: &str) -> Result<(), SnsCallError> {
        self.call(&[("Action", "DeleteEndpoint"), ("EndpointArn", endpoint_arn), ("Version", "2010-03-31")]).await?;
        Ok(())
    }
}

/// `NotificationEndpoint#create_platform_endpoint` (`before_create`): the
/// new endpoint's ARN. An endpoint that exists for the same token with
/// other attributes is taken over (`set_endpoint_attributes`), retrying
/// the create once if it disappears meanwhile. Every failure raises.
pub(crate) async fn register_endpoint(
    ctx: &crate::ctx::Ctx,
    access_token_id: i64,
    sns_arn: &str,
    token: &str,
) -> Result<Option<String>, Fallback> {
    let Some(region) = arn_region(sns_arn) else { return Err(invalid_arn()) };
    let Some(creds) = creds(ctx.app.test_mode)? else {
        return Err(raise("NoMethodError".into(), "undefined method 'create_platform_endpoint' for nil".into()));
    };
    let client = Client::new(&creds, region).map_err(|e| e.raise())?;
    let global = crate::routes::speedgrader::common::global_id(ctx.app.db.default_pool(), access_token_id).await?.to_string();
    let mut retried = false;
    loop {
        // write-safety: SNS CreatePlatformEndpoint is idempotent for one token
        let invalid = match client.create_platform_endpoint(sns_arn, token, &global).await {
            Ok(arn) => return Ok(arn),
            Err(e @ SnsCallError::Sns { .. }) if e.class() == "Aws::SNS::Errors::InvalidParameter" => e,
            Err(e) => return Err(e.raise()),
        };
        let Some(arn) = different_attributes_arn(&invalid.message()) else {
            return Err(invalid.raise());
        };
        match client.set_custom_user_data(&arn, &global).await {
            Ok(()) => return Ok(Some(arn)),
            Err(e @ SnsCallError::Sns { .. }) if e.class() == "Aws::SNS::Errors::NotFound" => {
                if retried {
                    // raised in both `rescue`s: the NotFound, then the
                    // InvalidParameter, are its causes
                    let m = format!("Unable to create or reassign SNS endpoint for access_token {global}");
                    return Err(raise(
                        "NotificationEndpoint::FailedSnsInteraction".into(),
                        format!("{m} caused by {} caused by {}", e.message(), invalid.message()),
                    ));
                }
                retried = true;
            }
            Err(e) => return Err(e.raise()),
        }
    }
}

/// `DIFFERENT_ATTRIBUTES_ERROR_REGEX`'s endpoint ARN.
fn different_attributes_arn(message: &str) -> Option<String> {
    use std::sync::LazyLock;
    static RE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?m)^Invalid parameter: Token Reason: Endpoint (.*) already exists with the same Token, but different attributes.$").expect("regex")
    });
    RE.captures(message).map(|c| c[1].to_string())
}

/// `Aws::ErrorHandler#http_status_error_code`
fn http_status_error_code(status: u16) -> String {
    match status {
        302 => "MovedTemporarily".into(),
        304 => "NotModified".into(),
        400 => "BadRequest".into(),
        403 => "Forbidden".into(),
        404 => "NotFound".into(),
        412 => "PreconditionFailed".into(),
        413 => "RequestEntityTooLarge".into(),
        s => format!("Http{s}Error"),
    }
}

/// `body.match(/<Name>(.+?)<\/Name>/m)`
fn first_match(xml: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let mut from = 0;
    while let Some(i) = xml[from..].find(&open) {
        let start = from + i + open.len();
        let end = xml[start..].find(&close)? + start;
        if end > start {
            return Some(xml[start..end].to_string());
        }
        from = start;
    }
    None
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
