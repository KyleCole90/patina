//! IncomingMailProcessor::Instrumentation. Count unread messages without
//! fetching bodies or acknowledging messages in either transport.
use super::super::messaging::failures::Queue;
use super::{Env, JobError};
use canvas_web_core::{
    canvas_http,
    routes::{auth::otp_mail::config_file, misc::yaml_to_json_simple},
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    net::{TcpStream, UdpSocket},
};
use tokio_rustls::rustls::pki_types::ServerName;

pub(super) async fn process(env: &Env<'_>) -> Result<(), JobError> {
    let Some(raw) = config_file("incoming_mail") else {
        return Ok(());
    };
    let settings = yaml_to_json_simple(&raw);
    let mut gauges = BTreeMap::new();
    for (protocol, defaults) in settings.as_object().into_iter().flatten() {
        if !matches!(protocol.as_str(), "imap" | "sqs" | "directory" | "pop3") {
            continue;
        }
        let mut template = defaults.clone();
        let Some(map) = template.as_object_mut() else { continue };
        let accounts = map.remove("accounts").unwrap_or_else(|| json!([{}]));
        for overrides in accounts.as_array().into_iter().flatten() {
            let mut fields = map.clone();
            if let Some(obj) = overrides.as_object() {
                fields.extend(obj.clone())
            }
            let config = Value::Object(fields);
            let id = config["address"]
                .as_str()
                .or_else(|| config["username"].as_str())
                .or_else(|| {
                    canvas_web_core::api::outgoing_mail::config()
                        .outgoing_address
                        .as_deref()
                })
                .unwrap_or_default();
            let id = id.replace(['.', ':', '|', ' ', '\r', '\n'], "_");
            let n = match protocol.as_str() {
                "imap" => Some(
                    tokio::time::timeout(Duration::from_secs(30), imap(&config))
                        .await
                        .map_err(|_| JobError::new("IMAP timeout"))??,
                ),
                "sqs" => Some(sqs(env, &config).await?),
                _ => None,
            };
            gauges.insert(id, n);
        }
    }
    for (key, n) in gauges {
        if let Some(count) = n {
            gauge(&format!("incoming_mail_processor.mailbox_queue_size.{key}"), count).await;
        }
    }
    Ok(())
}

pub(super) async fn gauge(name: &str, count: u64) {
    let Some(stats) = config_file("statsd") else { return };
    let Some(host) = stats["host"].as_str() else { return };
    let port = stats["port"]
        .as_i64()
        .and_then(|p| u16::try_from(p).ok())
        .unwrap_or(8125);
    let namespace = stats["namespace"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(|s| format!("{s}."))
        .unwrap_or_default();
    if let Ok(socket) = UdpSocket::bind("0.0.0.0:0").await {
        let _ = socket
            .send_to(format!("{namespace}{name}:{count}|g").as_bytes(), (host, port))
            .await;
    }
}

async fn sqs(env: &Env<'_>, config: &Value) -> Result<u64, JobError> {
    let queue = Queue::new(config, env.local)?;
    let reply = queue
        .request(
            env,
            "GetQueueUrl",
            json!({"QueueName":config["incoming_mail_queue_name"]}),
        )
        .await?;
    let url = reply["QueueUrl"]
        .as_str()
        .ok_or_else(|| JobError::new("missing incoming queue URL"))?;
    let result = queue
        .request(
            env,
            "GetQueueAttributes",
            json!({"QueueUrl":url,"AttributeNames":["ApproximateNumberOfMessages"]}),
        )
        .await?;
    Ok(result["Attributes"]["ApproximateNumberOfMessages"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0))
}

async fn imap(c: &Value) -> Result<u64, JobError> {
    let host = c["server"]
        .as_str()
        .ok_or_else(|| JobError::new("IMAP server missing"))?;
    let port = u16::try_from(c["port"].as_u64().unwrap_or(993)).map_err(|_| JobError::new("invalid IMAP port"))?;
    let stream = TcpStream::connect((host, port)).await.map_err(io_error)?;
    if c["ssl"] == false {
        return search(stream, c).await;
    }
    let server = ServerName::try_from(host.to_owned()).map_err(|_| JobError::new("invalid IMAP server"))?;
    let stream = canvas_http::verified_tls()
        .connect(server, stream)
        .await
        .map_err(io_error)?;
    search(stream, c).await
}
fn io_error(e: std::io::Error) -> JobError {
    JobError::new(format!("IMAP: {e}"))
}

async fn search<S: AsyncRead + AsyncWrite + Unpin>(stream: S, c: &Value) -> Result<u64, JobError> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).await.map_err(io_error)?;
    if !line.to_ascii_uppercase().starts_with("* OK") {
        return Err(JobError::new("IMAP greeting failed"));
    }
    let quote = |v: &Value| -> Result<String, JobError> {
        let s = v.as_str().unwrap_or_default();
        if s.contains(['\r', '\n', '\0']) {
            return Err(JobError::new("invalid IMAP credential"));
        }
        Ok(format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")))
    };
    let login = format!("LOGIN {} {}", quote(&c["username"])?, quote(&c["password"])?);
    let mut count = 0;
    for (index, cmd) in [login.as_str(), "SELECT INBOX", "SEARCH X-GM-RAW \"label:unread\""]
        .iter()
        .enumerate()
    {
        let tag = format!("C{index} ");
        reader
            .get_mut()
            .write_all(format!("{tag}{cmd}\r\n").as_bytes())
            .await
            .map_err(io_error)?;
        loop {
            line.clear();
            if reader.read_line(&mut line).await.map_err(io_error)? == 0 {
                return Err(JobError::new("IMAP connection closed"));
            }
            if let Some(status) = line.strip_prefix(&tag) {
                if !status
                    .split_whitespace()
                    .next()
                    .is_some_and(|s| s.eq_ignore_ascii_case("OK"))
                {
                    return Err(JobError::new("IMAP command failed"));
                }
                break;
            }
            if let Some(ids) = line.strip_prefix("* SEARCH") {
                count = ids.split_whitespace().count() as u64
            }
        }
    }
    let _ = reader.get_mut().write_all(b"C3 LOGOUT\r\n").await;
    Ok(count)
}
