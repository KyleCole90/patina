//! AttachmentFu's S3 backend and Attachments::S3Storage.
use super::{AttachmentRow, Fallback, disposition_filename, pct_encode};
use chrono::NaiveDateTime;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

#[derive(Clone)]
pub(super) struct Bucket {
    pub url: String,
    pub name: String,
    region: String,
    access: String,
    secret: String,
    token: Option<String>,
}

fn encode(s: &str) -> String {
    pct_encode(s).replace('+', "%20")
}

impl Bucket {
    pub fn load(root: &std::path::Path, env: &str, test: bool) -> Result<Self, Fallback> {
        let raw = std::fs::read_to_string(root.join("config/amazon_s3.yml")).unwrap_or_default();
        let config = crate::api::raised::yaml(&raw)?;
        let section = config.get(env);
        let get = |key| section?.get(key)?.as_str();
        let name = get("bucket_name").unwrap_or_default().to_owned();
        let region = get("region").unwrap_or("us-east-1").to_owned();
        let (access, secret, token) = if let Some(path) = get("vault_credential_path") {
            crate::vault::aws_credentials(path, test)?
        } else {
            let setting = |k, var| {
                get(k)
                    .map(str::to_string)
                    .or_else(|| std::env::var(var).ok())
            };
            (
                setting("access_key_id", "AWS_ACCESS_KEY_ID"),
                setting("secret_access_key", "AWS_SECRET_ACCESS_KEY"),
                setting("session_token", "AWS_SESSION_TOKEN"),
            )
        };
        let (Some(access), Some(secret)) = (access, secret) else {
            return Err(Fallback::raised(
                "Aws::Errors::MissingCredentialsError",
                "unable to sign request without credentials set".into(),
            ));
        };
        let endpoint = get("endpoint").map(str::to_owned).unwrap_or_else(|| {
            if region == "us-east-1" {
                "https://s3.amazonaws.com".into()
            } else {
                format!("https://s3.{region}.amazonaws.com")
            }
        });
        let endpoint = endpoint.trim_end_matches('/');
        let path_style = section
            .and_then(|s| s.get("force_path_style"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let url = if path_style || name.contains('.') {
            format!("{endpoint}/{name}")
        } else {
            endpoint.replacen("://", &format!("://{name}."), 1)
        };
        Ok(Self {
            url,
            name,
            region,
            access,
            secret,
            token,
        })
    }

    pub fn key(att: &AttachmentRow, prefix: &str) -> String {
        let namespace = att
            .namespace
            .as_ref()
            .map(|n| format!("{n}/"))
            .unwrap_or_default();
        let filename = att
            .filename
            .as_deref()
            .unwrap_or_default()
            .replace('+', " ");
        format!(
            "{namespace}{}/{}/{filename}",
            prefix.trim_matches('/'),
            att.id
        )
    }

    pub fn fields(&self, timestamp: &str) -> Map<String, Value> {
        let mut fields = Map::new();
        fields.insert(
            "x-amz-credential".into(),
            format!(
                "{}/{}/{}/s3/aws4_request",
                self.access,
                &timestamp[..8],
                self.region
            )
            .into(),
        );
        fields.insert("x-amz-algorithm".into(), "AWS4-HMAC-SHA256".into());
        fields.insert("x-amz-date".into(), timestamp.into());
        if let Some(token) = &self.token {
            fields.insert("x-amz-security-token".into(), token.clone().into());
        }
        fields
    }

    pub fn sign(&self, timestamp: &str, data: &str) -> String {
        crate::aws_sigv4::signature(&self.secret, &timestamp[..8], &self.region, "s3", data)
    }

    pub fn get_url(
        &self,
        key: &str,
        display: &str,
        inline: bool,
        now: NaiveDateTime,
        ttl: i64,
    ) -> String {
        let path = key.split('/').map(encode).collect::<Vec<_>>().join("/");
        let url = format!("{}/{path}", self.url);
        let (host, path) = url
            .split_once("://")
            .and_then(|(_, s)| s.split_once('/'))
            .unwrap_or_default();
        let timestamp = now.format("%Y%m%dT%H%M%SZ").to_string();
        let scope = format!("{}/{}/s3/aws4_request", &timestamp[..8], self.region);
        let disposition = if inline { "inline" } else { "attachment" };
        let mut query = vec![
            format!(
                "response-content-disposition={}",
                encode(&format!("{disposition}; {}", disposition_filename(display)))
            ),
            "X-Amz-Algorithm=AWS4-HMAC-SHA256".into(),
            format!(
                "X-Amz-Credential={}",
                encode(&format!("{}/{scope}", self.access))
            ),
            format!("X-Amz-Date={timestamp}"),
            format!("X-Amz-Expires={ttl}"),
        ];
        if let Some(token) = &self.token {
            query.push(format!("X-Amz-Security-Token={}", encode(token)));
        }
        query.push("X-Amz-SignedHeaders=host".into());
        let target = format!("{url}?{}", query.join("&"));
        query.sort();
        let canonical = format!(
            "GET\n/{path}\n{}\nhost:{host}\n\nhost\nUNSIGNED-PAYLOAD",
            query.join("&")
        );
        let data = format!(
            "AWS4-HMAC-SHA256\n{timestamp}\n{scope}\n{:x}",
            Sha256::digest(canonical.as_bytes())
        );
        format!("{target}&X-Amz-Signature={}", self.sign(&timestamp, &data))
    }
}
