//! AttachmentFu's S3 backend and Attachments::S3Storage.
use super::{AttachmentRow, Fallback, disposition_filename, pct_encode};
use chrono::NaiveDateTime;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

#[derive(Clone)]
pub struct Bucket {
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
        self.signed_url("GET", key, Some((display, inline)), now, ttl, None)
    }

    /// A server-side copy signs its source header as well as the destination.
    pub fn maintenance_url(&self, key: &str, now: NaiveDateTime, source: Option<&str>) -> (String, Option<String>) {
        let source = source.map(|k| format!("/{}/{}", self.name, k.split('/').map(encode).collect::<Vec<_>>().join("/")));
        let method = if source.is_some() { "PUT" } else { "DELETE" };
        (self.signed_url(method, key, None, now, 300, source.as_deref()), source)
    }

    fn creds(&self) -> crate::aws_sigv4::Creds {
        crate::aws_sigv4::Creds {
            access_key_id: self.access.clone(),
            secret_access_key: self.secret.clone(),
            session_token: self.token.clone(),
        }
    }

    pub fn object_url(&self, key: &str) -> String {
        let path = key.split('/').map(encode).collect::<Vec<_>>().join("/");
        format!("{}/{path}", self.url)
    }

    pub async fn get_bytes(&self, key: &str, now: NaiveDateTime) -> std::io::Result<Vec<u8>> {
        let url = self.object_url(key);
        let signed = crate::aws_sigv4::sign_request(
            "GET",
            &self.creds(),
            "s3",
            &self.region,
            &url,
            &[],
            b"",
            now.and_utc(),
        );
        let hdrs: Vec<(&str, &str)> = signed.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let res = crate::canvas_http::get_with_headers(&url, &hdrs)
            .await
            .map_err(|e| std::io::Error::other(format!("S3 GET {key}: {e:?}")))?;
        if (200..300).contains(&res.status) {
            Ok(res.body)
        } else if res.status == 404 {
            Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("S3 NoSuchKey: {key}"),
            ))
        } else {
            Err(std::io::Error::other(format!(
                "S3 GET {key} returned HTTP {}",
                res.status
            )))
        }
    }

    pub async fn put_bytes(
        &self,
        key: &str,
        content_type: &str,
        bytes: &[u8],
        now: NaiveDateTime,
    ) -> std::io::Result<()> {
        let url = self.object_url(key);
        let extra = [("content-type", content_type), ("x-amz-acl", "private")];
        let signed = crate::aws_sigv4::sign_request(
            "PUT",
            &self.creds(),
            "s3",
            &self.region,
            &url,
            &extra,
            bytes,
            now.and_utc(),
        );
        let hdrs: Vec<(&str, &str)> = signed.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let res = crate::canvas_http::send_with_headers(
            "PUT",
            &url,
            &hdrs,
            bytes,
            std::time::Duration::from_secs(60),
        )
        .await
        .map_err(|e| std::io::Error::other(format!("S3 PUT {key}: {e:?}")))?;
        if (200..300).contains(&res.status) {
            Ok(())
        } else {
            Err(std::io::Error::other(format!(
                "S3 PUT {key} returned HTTP {}",
                res.status
            )))
        }
    }

    pub async fn copy_object(&self, src_key: &str, dst_key: &str, now: NaiveDateTime) -> std::io::Result<()> {
        let url = self.object_url(dst_key);
        let copy_src = format!(
            "/{}/{}",
            self.name,
            src_key.split('/').map(encode).collect::<Vec<_>>().join("/")
        );
        let extra = [("x-amz-copy-source", copy_src.as_str()), ("x-amz-acl", "private")];
        let signed = crate::aws_sigv4::sign_request(
            "PUT",
            &self.creds(),
            "s3",
            &self.region,
            &url,
            &extra,
            b"",
            now.and_utc(),
        );
        let hdrs: Vec<(&str, &str)> = signed.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let res = crate::canvas_http::send_with_headers(
            "PUT",
            &url,
            &hdrs,
            b"",
            std::time::Duration::from_secs(60),
        )
        .await
        .map_err(|e| std::io::Error::other(format!("S3 COPY {src_key} -> {dst_key}: {e:?}")))?;
        if (200..300).contains(&res.status) {
            Ok(())
        } else {
            Err(std::io::Error::other(format!(
                "S3 COPY {src_key} -> {dst_key} returned HTTP {}",
                res.status
            )))
        }
    }

    pub async fn exists(&self, key: &str, now: NaiveDateTime) -> std::io::Result<bool> {
        let url = self.object_url(key);
        let signed = crate::aws_sigv4::sign_request(
            "HEAD",
            &self.creds(),
            "s3",
            &self.region,
            &url,
            &[],
            b"",
            now.and_utc(),
        );
        let hdrs: Vec<(&str, &str)> = signed.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let res = crate::canvas_http::send_with_headers(
            "HEAD",
            &url,
            &hdrs,
            b"",
            std::time::Duration::from_secs(30),
        )
        .await
        .map_err(|e| std::io::Error::other(format!("S3 HEAD {key}: {e:?}")))?;
        if (200..300).contains(&res.status) {
            Ok(true)
        } else if res.status == 404 {
            Ok(false)
        } else {
            Err(std::io::Error::other(format!(
                "S3 HEAD {key} returned HTTP {}",
                res.status
            )))
        }
    }

    fn signed_url(&self, method: &str, key: &str, download: Option<(&str,bool)>, now: NaiveDateTime, ttl: i64, source: Option<&str>) -> String {
        let path = key.split('/').map(encode).collect::<Vec<_>>().join("/");
        let url = format!("{}/{path}", self.url);
        let (host, path) = url
            .split_once("://")
            .and_then(|(_, s)| s.split_once('/'))
            .unwrap_or_default();
        let timestamp = now.format("%Y%m%dT%H%M%SZ").to_string();
        let scope = format!("{}/{}/s3/aws4_request", &timestamp[..8], self.region);
        let mut query = Vec::new();
        if let Some((display, inline)) = download {
            let disposition = if inline { "inline" } else { "attachment" };
            query.push(format!("response-content-disposition={}", encode(&format!("{disposition}; {}", disposition_filename(display)))));
        }
        query.extend([
            "X-Amz-Algorithm=AWS4-HMAC-SHA256".into(),
            format!(
                "X-Amz-Credential={}",
                encode(&format!("{}/{scope}", self.access))
            ),
            format!("X-Amz-Date={timestamp}"),
            format!("X-Amz-Expires={ttl}"),
        ]);
        if let Some(token) = &self.token {
            query.push(format!("X-Amz-Security-Token={}", encode(token)));
        }
        let (signed, extra) = match source {
            Some(src) => ("host;x-amz-copy-source", format!("x-amz-copy-source:{src}\n")),
            None => ("host", String::new()),
        };
        query.push(format!("X-Amz-SignedHeaders={}", encode(signed)));
        let target = format!("{url}?{}", query.join("&"));
        query.sort();
        let canonical = format!(
            "{method}\n/{path}\n{}\nhost:{host}\n{extra}\n{signed}\nUNSIGNED-PAYLOAD",
            query.join("&")
        );
        let data = format!(
            "AWS4-HMAC-SHA256\n{timestamp}\n{scope}\n{:x}",
            Sha256::digest(canonical.as_bytes())
        );
        format!("{target}&X-Amz-Signature={}", self.sign(&timestamp, &data))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn put_get_head_and_copy_against_local_s3_double() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let store = std::sync::Arc::new(std::sync::Mutex::new(
            std::collections::HashMap::<String, (String, Vec<u8>)>::new(),
        ));
        let srv_store = store.clone();
        let server = tokio::spawn(async move {
            for _ in 0..5 {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let header_end = loop {
                    let n = sock.read(&mut tmp).await.unwrap();
                    if n == 0 {
                        break 0;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos + 4;
                    }
                };
                let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
                let mut lines = head.lines();
                let req_line = lines.next().unwrap();
                let mut parts = req_line.split_whitespace();
                let method = parts.next().unwrap();
                let path = parts.next().unwrap().to_string();
                let mut content_len = 0usize;
                let mut content_type = "application/octet-stream".to_string();
                let mut copy_source = None;
                let mut has_auth = false;
                for line in lines {
                    if let Some((k, v)) = line.split_once(':') {
                        let kl = k.trim().to_ascii_lowercase();
                        let val = v.trim();
                        if kl == "content-length" {
                            content_len = val.parse().unwrap_or(0);
                        } else if kl == "content-type" {
                            content_type = val.to_string();
                        } else if kl == "x-amz-copy-source" {
                            copy_source = Some(val.to_string());
                        } else if kl == "authorization" && val.starts_with("AWS4-HMAC-SHA256 ") {
                            has_auth = true;
                        }
                    }
                }
                assert!(has_auth, "missing SigV4 authorization on {method} {path}");
                while buf.len() - header_end < content_len {
                    let n = sock.read(&mut tmp).await.unwrap();
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }
                let body = buf[header_end..header_end + content_len].to_vec();
                let resp = match method {
                    "PUT" => {
                        let mut guard = srv_store.lock().unwrap();
                        if let Some(src) = copy_source {
                            let val = guard.get(&src).cloned().unwrap();
                            guard.insert(path, val);
                        } else {
                            guard.insert(path, (content_type, body));
                        }
                        b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
                    }
                    "HEAD" => {
                        let guard = srv_store.lock().unwrap();
                        if guard.contains_key(&path) {
                            b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
                        } else {
                            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
                        }
                    }
                    "GET" => {
                        let guard = srv_store.lock().unwrap();
                        if let Some((ct, data)) = guard.get(&path) {
                            let mut r = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                data.len()
                            )
                            .into_bytes();
                            r.extend_from_slice(data);
                            r
                        } else {
                            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
                        }
                    }
                    _ => b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                };
                sock.write_all(&resp).await.unwrap();
            }
        });
        let bucket = Bucket {
            url: format!("http://{addr}/canvas-test"),
            name: "canvas-test".into(),
            region: "us-east-1".into(),
            access: "testkey".into(),
            secret: "testsecret".into(),
            token: None,
        };
        let now: NaiveDateTime = "2026-04-02T00:00:00".parse().unwrap();
        bucket
            .put_bytes("account_1/attachments/42/hello world.txt", "text/plain", b"abc123", now)
            .await
            .unwrap();
        assert!(bucket.exists("account_1/attachments/42/hello world.txt", now).await.unwrap());
        assert_eq!(
            bucket.get_bytes("account_1/attachments/42/hello world.txt", now).await.unwrap(),
            b"abc123"
        );
        bucket
            .copy_object(
                "account_1/attachments/42/hello world.txt",
                "account_2/attachments/42/hello world.txt",
                now,
            )
            .await
            .unwrap();
        assert_eq!(
            bucket.get_bytes("account_2/attachments/42/hello world.txt", now).await.unwrap(),
            b"abc123"
        );
        server.await.unwrap();
    }
}
