//! Mailbox transports (`imap`, `directory`, `pop3`, `sqs`) and StatsD reporting
//! matching `gems/incoming_mail_processor`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use canvas_jobs::worker::JobError;
use canvas_web_core::api::outgoing_mail;
use canvas_web_core::routes::auth::otp_mail;
use canvas_web_core::routes::misc::yaml_to_json_simple;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpStream, UdpSocket};
use tokio_rustls::rustls::pki_types::ServerName;

const IO_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Protocol {
    Imap,
    Directory,
    Pop3,
    Sqs,
}

#[derive(Debug, Clone)]
pub(super) struct MailboxAccount {
    pub protocol: Protocol,
    pub address: String,
    pub error_folder: String,
    pub config: Value,
}

impl MailboxAccount {
    pub fn escaped_address(&self) -> String {
        // InstStatsd::Statsd.escape replaces dots. Protect the UDP
        // framing while preserving mailbox punctuation such as @ and +.
        self.address.replace(['.', '|', '\n', '\r'], "_")
    }
}

#[derive(Debug, Clone)]
pub(super) struct MailConfig {
    pub workers: i64,
    pub accounts: Vec<MailboxAccount>,
}

pub(super) fn load_config() -> Option<MailConfig> {
    let raw = otp_mail::config_file("incoming_mail")?;
    let json = yaml_to_json_simple(&raw);
    Some(parse_config(&json))
}

pub(super) fn parse_config(config: &Value) -> MailConfig {
    let workers = config["workers"].as_i64().unwrap_or(1);
    let default_address = otp_mail::from_address(outgoing_mail::config());
    let mut accounts = Vec::new();
    for (key, proto) in [
        ("imap", Protocol::Imap),
        ("directory", Protocol::Directory),
        ("pop3", Protocol::Pop3),
        ("sqs", Protocol::Sqs),
    ] {
        let Some(section) = config.get(key).filter(|v| v.is_object()) else {
            continue;
        };
        let mut defaults = section.as_object().cloned().unwrap_or_default();
        let overrides = defaults
            .remove("accounts")
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_else(|| vec![Value::Object(Default::default())]);
        for ov in overrides {
            let mut merged = defaults.clone();
            if let Some(map) = ov.as_object() {
                for (k, v) in map {
                    merged.insert(k.clone(), v.clone());
                }
            }
            let error_folder = merged
                .remove("error_folder")
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_else(|| "errors".into());
            let address = merged
                .get("address")
                .and_then(Value::as_str)
                .or_else(|| merged.get("username").and_then(Value::as_str))
                .map(str::to_owned)
                .unwrap_or_else(|| default_address.clone());
            accounts.push(MailboxAccount {
                protocol: proto,
                address,
                error_folder,
                config: Value::Object(merged),
            });
        }
    }
    MailConfig { workers, accounts }
}

pub(super) struct RawMessage {
    pub id: String,
    pub receipt_handle: Option<String>,
    pub sqs_body: Option<String>,
    pub raw: Vec<u8>,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Stride {
    pub offset: u64,
    pub stride: u64,
}

pub(super) enum Pending {
    Fetched(std::collections::VecDeque<RawMessage>),
    Ids(std::collections::VecDeque<u64>),
    Poll,
}

pub(super) enum Mailbox {
    Imap(ImapSession),
    Directory(DirectorySession),
    Pop3(Pop3Session),
    Sqs(SqsSession),
}

impl Mailbox {
    pub async fn connect(account: &MailboxAccount) -> Result<Self, JobError> {
        match account.protocol {
            Protocol::Imap => Ok(Self::Imap(ImapSession::connect(&account.config).await?)),
            Protocol::Directory => Ok(Self::Directory(DirectorySession::connect(&account.config)?)),
            Protocol::Pop3 => Ok(Self::Pop3(Pop3Session::connect(&account.config).await?)),
            Protocol::Sqs => Ok(Self::Sqs(SqsSession::connect(&account.config).await?)),
        }
    }

    /// Start `each_message`: IMAP selects and searches, directory and POP3
    /// read every message up front, and SQS ignores the stride.
    pub async fn begin(&mut self, stride: Option<Stride>) -> Result<Pending, JobError> {
        Ok(match self {
            Self::Imap(s) => Pending::Ids(s.search_ids(stride).await?.into()),
            Self::Directory(s) => Pending::Fetched(s.fetch_messages(stride)?.into()),
            Self::Pop3(s) => Pending::Fetched(s.fetch_messages(stride).await?.into()),
            Self::Sqs(_) => Pending::Poll,
        })
    }

    /// The next message `each_message` yields: IMAP fetches each one as it
    /// is reached and SQS polls one at a time.
    pub async fn next(&mut self, pending: &mut Pending) -> Result<Option<RawMessage>, JobError> {
        match (self, pending) {
            (_, Pending::Fetched(queue)) => Ok(queue.pop_front()),
            (Self::Imap(s), Pending::Ids(ids)) => match ids.pop_front() {
                Some(id) => s.fetch_one(id).await.map(Some),
                None => Ok(None),
            },
            (Self::Sqs(s), Pending::Poll) => s.next_message().await,
            _ => Ok(None),
        }
    }

    pub async fn delete_message(&mut self, msg: &RawMessage) -> Result<(), JobError> {
        match self {
            Self::Imap(s) => s.delete_message(&msg.id).await,
            Self::Directory(s) => s.delete_message(&msg.id),
            Self::Pop3(s) => s.delete_message(&msg.id).await,
            Self::Sqs(s) => s.delete_message(msg).await,
        }
    }

    pub async fn move_message(&mut self, msg: &RawMessage, target: &str) -> Result<(), JobError> {
        match self {
            Self::Imap(s) => s.move_message(&msg.id, target).await,
            Self::Directory(s) => s.move_message(&msg.id, target),
            Self::Pop3(s) => s.delete_message(&msg.id).await,
            Self::Sqs(s) => s.move_message(msg, target).await,
        }
    }

    pub async fn finish(self) {
        match self {
            Self::Imap(mut s) => {
                let _ = s.expunge().await;
                s.disconnect().await;
            }
            Self::Directory(_) => {}
            Self::Pop3(mut s) => s.disconnect().await,
            Self::Sqs(_) => {}
        }
    }
}

pub(super) async fn unprocessed_message_count(account: &MailboxAccount) -> Result<Option<i64>, JobError> {
    match account.protocol {
        Protocol::Imap => {
            let mut s = ImapSession::connect(&account.config).await?;
            let count = s.unprocessed_count().await;
            s.disconnect().await;
            Ok(Some(count?))
        }
        Protocol::Sqs => {
            let s = SqsSession::connect(&account.config).await?;
            Ok(Some(s.unprocessed_count().await?))
        }
        Protocol::Directory | Protocol::Pop3 => Ok(None),
    }
}

// ============================================================================
// IMAP transport
// ============================================================================

enum Stream {
    Plain(BufReader<TcpStream>),
    Tls(BufReader<tokio_rustls::client::TlsStream<TcpStream>>),
}

impl Stream {
    async fn read_line(&mut self, buf: &mut String) -> std::io::Result<usize> {
        match self {
            Self::Plain(r) => r.read_line(buf).await,
            Self::Tls(r) => r.read_line(buf).await,
        }
    }

    async fn read_exact(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Plain(r) => r.read_exact(buf).await,
            Self::Tls(r) => r.read_exact(buf).await,
        }
    }

    async fn write_all(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        match self {
            Self::Plain(r) => {
                r.get_mut().write_all(bytes).await?;
                r.get_mut().flush().await
            }
            Self::Tls(r) => {
                r.get_mut().write_all(bytes).await?;
                r.get_mut().flush().await
            }
        }
    }
}

async fn connect_tcp_or_tls(host: &str, port: u16, ssl: bool, verify: bool) -> Result<Stream, JobError> {
    let tcp = tokio::time::timeout(IO_TIMEOUT, TcpStream::connect((host, port)))
        .await
        .map_err(|_| JobError::new(format!("connect timeout for {host}:{port}")))?
        .map_err(|e| JobError::new(format!("connect {host}:{port}: {e}")))?;
    if !ssl {
        return Ok(Stream::Plain(BufReader::new(tcp)));
    }
    let connector = if verify {
        canvas_web_core::canvas_http::verified_tls()
    } else {
        canvas_web_core::canvas_http::tls()
    };
    let name = ServerName::try_from(host.to_owned())
        .map_err(|e| JobError::new(format!("invalid TLS host {host}: {e}")))?;
    let tls = tokio::time::timeout(IO_TIMEOUT, connector.connect(name, tcp))
        .await
        .map_err(|_| JobError::new(format!("TLS timeout for {host}:{port}")))?
        .map_err(|e| JobError::new(format!("TLS {host}:{port}: {e}")))?;
    Ok(Stream::Tls(BufReader::new(tls)))
}

pub(super) struct ImapSession {
    stream: Stream,
    tag_seq: u64,
    folder: String,
    filter: Vec<String>,
}

impl ImapSession {
    async fn connect(cfg: &Value) -> Result<Self, JobError> {
        let server = cfg["server"].as_str().unwrap_or_default();
        let port = cfg["port"].as_u64().unwrap_or(993) as u16;
        let ssl = cfg["ssl"].as_bool().unwrap_or(true);
        let verify = cfg["ssl_verify"].as_bool().unwrap_or(true);
        let username = cfg["username"].as_str().unwrap_or_default();
        let password = cfg["password"].as_str().unwrap_or_default();
        let folder = cfg["folder"].as_str().unwrap_or("INBOX").to_owned();
        let filter = match &cfg["filter"] {
            Value::Array(arr) => arr
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            Value::String(s) if !s.is_empty() => vec![s.clone()],
            _ => vec!["ALL".into()],
        };
        let mut session = Self {
            stream: connect_tcp_or_tls(server, port, ssl, verify).await?,
            tag_seq: 0,
            folder,
            filter,
        };
        // Read server greeting
        let mut greeting = String::new();
        tokio::time::timeout(IO_TIMEOUT, session.stream.read_line(&mut greeting))
            .await
            .map_err(|_| JobError::new("IMAP greeting timeout"))?
            .map_err(|e| JobError::new(format!("IMAP greeting: {e}")))?;
        if !greeting.starts_with("* OK") && !greeting.starts_with("* PREAUTH") {
            return Err(JobError::new(format!("IMAP bad greeting: {greeting}")));
        }
        session
            .cmd(&format!(
                "LOGIN {} {}",
                imap_quote(username),
                imap_quote(password)
            ))
            .await?;
        Ok(session)
    }

    fn next_tag(&mut self) -> String {
        self.tag_seq += 1;
        format!("A{:04}", self.tag_seq)
    }

    async fn cmd(&mut self, command: &str) -> Result<Vec<String>, JobError> {
        let tag = self.next_tag();
        let wire = format!("{tag} {command}\r\n");
        tokio::time::timeout(IO_TIMEOUT, self.stream.write_all(wire.as_bytes()))
            .await
            .map_err(|_| JobError::new("IMAP write timeout"))?
            .map_err(|e| JobError::new(format!("IMAP write: {e}")))?;
        let mut untagged = Vec::new();
        loop {
            let mut line = String::new();
            let n = tokio::time::timeout(IO_TIMEOUT, self.stream.read_line(&mut line))
                .await
                .map_err(|_| JobError::new("IMAP read timeout"))?
                .map_err(|e| JobError::new(format!("IMAP read: {e}")))?;
            if n == 0 {
                return Err(JobError::new("IMAP unexpected EOF"));
            }
            if let Some(rest) = line.strip_prefix(&tag) {
                let status = rest.trim_start();
                if status.starts_with("OK") {
                    return Ok(untagged);
                }
                return Err(JobError::new(format!("IMAP {command} failed: {status}")));
            }
            untagged.push(line);
        }
    }

    async fn fetch_rfc822(&mut self, id: &str) -> Result<Vec<u8>, JobError> {
        let tag = self.next_tag();
        let wire = format!("{tag} FETCH {id} (RFC822)\r\n");
        tokio::time::timeout(IO_TIMEOUT, self.stream.write_all(wire.as_bytes()))
            .await
            .map_err(|_| JobError::new("IMAP fetch write timeout"))?
            .map_err(|e| JobError::new(format!("IMAP fetch write: {e}")))?;
        let mut body = Vec::new();
        loop {
            let mut line = String::new();
            let n = tokio::time::timeout(IO_TIMEOUT, self.stream.read_line(&mut line))
                .await
                .map_err(|_| JobError::new("IMAP fetch read timeout"))?
                .map_err(|e| JobError::new(format!("IMAP fetch read: {e}")))?;
            if n == 0 {
                return Err(JobError::new("IMAP fetch EOF"));
            }
            if let Some(rest) = line.strip_prefix(&tag) {
                if rest.trim_start().starts_with("OK") {
                    return Ok(body);
                }
                return Err(JobError::new(format!("IMAP FETCH {id} failed: {rest}")));
            }
            if let Some(size) = parse_imap_literal_len(&line) {
                let mut literal = vec![0u8; size];
                tokio::time::timeout(IO_TIMEOUT, self.stream.read_exact(&mut literal))
                    .await
                    .map_err(|_| JobError::new("IMAP literal timeout"))?
                    .map_err(|e| JobError::new(format!("IMAP literal: {e}")))?;
                body = literal;
            }
        }
    }

    async fn search(&mut self, terms: &[String]) -> Result<Vec<u64>, JobError> {
        let mut cmd = String::from("SEARCH");
        for term in terms {
            cmd.push(' ');
            if term.contains(':') || term.contains(' ') || term.contains('"') {
                cmd.push_str(&imap_quote(term));
            } else {
                cmd.push_str(term);
            }
        }
        let lines = self.cmd(&cmd).await?;
        let mut ids = Vec::new();
        for line in lines {
            if let Some(rest) = line.trim().strip_prefix("* SEARCH") {
                for tok in rest.split_whitespace() {
                    if let Ok(id) = tok.parse::<u64>() {
                        ids.push(id);
                    }
                }
            }
        }
        Ok(ids)
    }

    async fn search_ids(&mut self, stride: Option<Stride>) -> Result<Vec<u64>, JobError> {
        let folder = self.folder.clone();
        self.cmd(&format!("SELECT {}", imap_quote(&folder))).await?;
        let filter = self.filter.clone();
        let mut ids = self.search(&filter).await?;
        if let Some(st) = stride {
            ids.retain(|id| id % st.stride == st.offset);
        }
        Ok(ids)
    }

    async fn fetch_one(&mut self, id: u64) -> Result<RawMessage, JobError> {
        let id = id.to_string();
        let raw = self.fetch_rfc822(&id).await?;
        Ok(RawMessage {
            id,
            receipt_handle: None,
            sqs_body: None,
            raw,
        })
    }

    async fn delete_message(&mut self, id: &str) -> Result<(), JobError> {
        self.cmd(&format!("STORE {id} +FLAGS (\\Deleted)")).await?;
        Ok(())
    }

    async fn move_message(&mut self, id: &str, target: &str) -> Result<(), JobError> {
        let listed = self
            .cmd(&format!("LIST \"\" {}", imap_quote(target)))
            .await?;
        let exists = listed.iter().any(|l| l.starts_with("* LIST "));
        if !exists {
            self.cmd(&format!("CREATE {}", imap_quote(target))).await?;
        }
        self.cmd(&format!("COPY {id} {}", imap_quote(target))).await?;
        self.delete_message(id).await
    }

    async fn expunge(&mut self) -> Result<(), JobError> {
        self.cmd("EXPUNGE").await?;
        Ok(())
    }

    async fn unprocessed_count(&mut self) -> Result<i64, JobError> {
        self.cmd("SELECT \"INBOX\"").await?;
        let ids = self
            .search(&["X-GM-RAW".into(), "label:unread".into()])
            .await?;
        Ok(ids.len() as i64)
    }

    async fn disconnect(&mut self) {
        let _ = self.cmd("LOGOUT").await;
    }
}

fn imap_quote(s: &str) -> String {
    let escaped = s.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

fn parse_imap_literal_len(line: &str) -> Option<usize> {
    let trimmed = line.trim_end_matches(['\r', '\n']);
    let rest = trimmed.strip_suffix('}')?;
    let (_, digits) = rest.rsplit_once('{')?;
    digits.parse().ok()
}

// ============================================================================
// Directory transport
// ============================================================================

pub(super) struct DirectorySession {
    folder: PathBuf,
    read_pipes: bool,
}

impl DirectorySession {
    fn connect(cfg: &Value) -> Result<Self, JobError> {
        let raw = cfg["folder"].as_str().unwrap_or_default();
        let path = if Path::new(raw).is_absolute() {
            PathBuf::from(raw)
        } else {
            PathBuf::from(std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into())).join(raw)
        };
        if !path.is_dir() {
            return Err(JobError::new(format!("Folder {raw} does not exist.")));
        }
        Ok(Self {
            folder: path,
            read_pipes: cfg["read_pipes"].as_bool().unwrap_or(false),
        })
    }

    fn fetch_messages(&self, stride: Option<Stride>) -> Result<Vec<RawMessage>, JobError> {
        let mut names = Vec::new();
        for entry in std::fs::read_dir(&self.folder)
            .map_err(|e| JobError::new(format!("read_dir {}: {e}", self.folder.display())))?
        {
            let entry = entry.map_err(|e| JobError::new(format!("dir entry: {e}")))?;
            if let Some(name) = entry.file_name().to_str() {
                names.push(name.to_owned());
            }
        }
        names.sort();
        if let Some(st) = stride {
            names.retain(|name| (crc32fast::hash(name.as_bytes()) as u64) % st.stride == st.offset);
        }
        let mut out = Vec::new();
        for name in names {
            let full = self.folder.join(&name);
            let meta = match std::fs::metadata(&full) {
                Ok(m) => m,
                Err(_) => continue,
            };
            let ok = meta.is_file() || (self.read_pipes && is_fifo(&meta));
            if !ok {
                continue;
            }
            let raw = std::fs::read(&full)
                .map_err(|e| JobError::new(format!("read {}: {e}", full.display())))?;
            out.push(RawMessage {
                id: name,
                receipt_handle: None,
                sqs_body: None,
                raw,
            });
        }
        Ok(out)
    }

    fn delete_message(&self, name: &str) -> Result<(), JobError> {
        std::fs::remove_file(self.folder.join(name))
            .map_err(|e| JobError::new(format!("delete {name}: {e}")))
    }

    fn move_message(&self, name: &str, target: &str) -> Result<(), JobError> {
        let dest_dir = self.folder.join(target);
        if !dest_dir.is_dir() {
            std::fs::create_dir_all(&dest_dir)
                .map_err(|e| JobError::new(format!("mkdir {}: {e}", dest_dir.display())))?;
        }
        std::fs::rename(self.folder.join(name), dest_dir.join(name))
            .map_err(|e| JobError::new(format!("move {name} -> {target}: {e}")))
    }
}

#[cfg(unix)]
fn is_fifo(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::FileTypeExt;
    meta.file_type().is_fifo()
}

#[cfg(not(unix))]
fn is_fifo(_: &std::fs::Metadata) -> bool {
    false
}

// ============================================================================
// POP3 transport
// ============================================================================

pub(super) struct Pop3Session {
    stream: Stream,
}

impl Pop3Session {
    async fn connect(cfg: &Value) -> Result<Self, JobError> {
        let server = cfg["server"].as_str().unwrap_or_default();
        let port = cfg["port"].as_u64().unwrap_or(995) as u16;
        let ssl = cfg["ssl"].as_bool().unwrap_or(true);
        let verify = cfg["ssl_verify"].as_bool().unwrap_or(true);
        let username = cfg["username"].as_str().unwrap_or_default();
        let password = cfg["password"].as_str().unwrap_or_default();
        let mut session = Self {
            stream: connect_tcp_or_tls(server, port, ssl, verify).await?,
        };
        session.read_ok().await?;
        session.cmd(&format!("USER {username}")).await?;
        session.cmd(&format!("PASS {password}")).await?;
        Ok(session)
    }

    async fn read_ok(&mut self) -> Result<String, JobError> {
        let mut line = String::new();
        tokio::time::timeout(IO_TIMEOUT, self.stream.read_line(&mut line))
            .await
            .map_err(|_| JobError::new("POP3 read timeout"))?
            .map_err(|e| JobError::new(format!("POP3 read: {e}")))?;
        if !line.starts_with("+OK") {
            return Err(JobError::new(format!("POP3 error: {line}")));
        }
        Ok(line)
    }

    async fn cmd(&mut self, command: &str) -> Result<String, JobError> {
        tokio::time::timeout(IO_TIMEOUT, self.stream.write_all(format!("{command}\r\n").as_bytes()))
            .await
            .map_err(|_| JobError::new("POP3 write timeout"))?
            .map_err(|e| JobError::new(format!("POP3 write: {e}")))?;
        self.read_ok().await
    }

    async fn read_multiline(&mut self) -> Result<Vec<u8>, JobError> {
        let mut out = Vec::new();
        loop {
            let mut line = String::new();
            let n = tokio::time::timeout(IO_TIMEOUT, self.stream.read_line(&mut line))
                .await
                .map_err(|_| JobError::new("POP3 body timeout"))?
                .map_err(|e| JobError::new(format!("POP3 body: {e}")))?;
            if n == 0 {
                break;
            }
            if line == ".\r\n" || line == ".\n" {
                break;
            }
            let slice = line.strip_prefix('.').unwrap_or(&line);
            out.extend_from_slice(slice.as_bytes());
        }
        Ok(out)
    }

    async fn fetch_messages(&mut self, stride: Option<Stride>) -> Result<Vec<RawMessage>, JobError> {
        let mut ids: Vec<(String, Option<String>)> = Vec::new();
        if stride.is_some() {
            self.cmd("UIDL").await?;
            let list = String::from_utf8_lossy(&self.read_multiline().await?).into_owned();
            for line in list.lines() {
                let mut parts = line.split_whitespace();
                if let (Some(num), Some(uidl)) = (parts.next(), parts.next()) {
                    ids.push((num.to_owned(), Some(uidl.to_owned())));
                }
            }
        } else {
            self.cmd("LIST").await?;
            let list = String::from_utf8_lossy(&self.read_multiline().await?).into_owned();
            for line in list.lines() {
                if let Some(num) = line.split_whitespace().next() {
                    ids.push((num.to_owned(), None));
                }
            }
        }
        if let Some(st) = stride {
            ids.retain(|(_, uidl)| {
                uidl.as_deref()
                    .is_some_and(|u| (crc32fast::hash(u.as_bytes()) as u64) % st.stride == st.offset)
            });
        }
        let mut out = Vec::with_capacity(ids.len());
        for (num, _) in ids {
            self.cmd(&format!("RETR {num}")).await?;
            let raw = self.read_multiline().await?;
            out.push(RawMessage {
                id: num,
                receipt_handle: None,
                sqs_body: None,
                raw,
            });
        }
        Ok(out)
    }

    async fn delete_message(&mut self, num: &str) -> Result<(), JobError> {
        self.cmd(&format!("DELE {num}")).await?;
        Ok(())
    }

    async fn disconnect(&mut self) {
        let _ = self.cmd("QUIT").await;
    }
}

// ============================================================================
// SQS + S3 transport
// ============================================================================

pub(super) struct SqsSession {
    creds: canvas_web_core::aws_sigv4::Creds,
    region: String,
    endpoint: String,
    queue_url: String,
    bucket: String,
    wait_time_seconds: u64,
    idle_timeout: f64,
    visibility_timeout: Option<u64>,
    iteration_high_water: f64,
    started: std::time::Instant,
    last_received: std::time::Instant,
}

impl SqsSession {
    async fn connect(cfg: &Value) -> Result<Self, JobError> {
        let region = cfg["region"].as_str().unwrap_or("us-east-1").to_owned();
        let endpoint = cfg["endpoint"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("https://sqs.{region}.amazonaws.com"));
        let queue_name = cfg["incoming_mail_queue_name"]
            .as_str()
            .ok_or_else(|| JobError::new("missing incoming_mail_queue_name"))?;
        let bucket = cfg["incoming_mail_bucket"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        // config/initializers/incoming_mail.rb: the SQS mailbox signs with
        // Canvas::AwsCredentialProvider("incoming_mail_creds", vault path).
        let creds = canvas_web_core::vault::aws_provider_credentials(
            "incoming_mail_creds",
            cfg["vault_credential_path"].as_str(),
            super::super::super::app().test_mode,
        )
        .map_err(|(_, message)| JobError::new(message))?;
        let now = chrono::Utc::now();
        let res = otp_mail::sqs_call(
            &creds,
            &region,
            &endpoint,
            "GetQueueUrl",
            &serde_json::json!({ "QueueName": queue_name }),
            now,
        )
        .await
        .map_err(super::super::job_error)?;
        let queue_url = res["QueueUrl"]
            .as_str()
            .ok_or_else(|| JobError::new("missing SQS QueueUrl"))?
            .to_owned();
        let secs = |k: &str, default: f64| cfg[k].as_f64().unwrap_or(default);
        let started = std::time::Instant::now();
        Ok(Self {
            creds,
            region,
            endpoint,
            queue_url,
            bucket,
            // Aws::SQS::QueuePoller's defaults; SqsMailbox defaults idle_timeout to 10.
            wait_time_seconds: cfg["wait_time_seconds"].as_u64().unwrap_or(20),
            idle_timeout: secs("idle_timeout", 10.0),
            visibility_timeout: cfg["visibility_timeout"].as_u64(),
            iteration_high_water: secs("iteration_high_water", 300.0),
            started,
            last_received: started,
        })
    }

    /// `QueuePoller#poll` one message at a time: stop past
    /// `iteration_high_water`, or after `idle_timeout` with no message.
    async fn next_message(&mut self) -> Result<Option<RawMessage>, JobError> {
        loop {
            if self.started.elapsed().as_secs_f64() > self.iteration_high_water {
                return Ok(None);
            }
            let mut request = serde_json::json!({
                "QueueUrl": self.queue_url,
                "WaitTimeSeconds": self.wait_time_seconds,
                "MaxNumberOfMessages": 1,
                "AttributeNames": ["All"],
                "MessageAttributeNames": ["All"],
            });
            if let Some(v) = self.visibility_timeout {
                request["VisibilityTimeout"] = serde_json::json!(v);
            }
            let res = otp_mail::sqs_call(
                &self.creds,
                &self.region,
                &self.endpoint,
                "ReceiveMessage",
                &request,
                chrono::Utc::now(),
            )
            .await
            .map_err(super::super::job_error)?;
            let Some(msg) = res["Messages"].as_array().and_then(|a| a.first()) else {
                if self.last_received.elapsed().as_secs_f64() > self.idle_timeout {
                    return Ok(None);
                }
                continue;
            };
            self.last_received = std::time::Instant::now();
            let body = msg["Body"].as_str().unwrap_or_default().to_owned();
            let raw = self.fetch_s3_raw(&body).await?;
            return Ok(Some(RawMessage {
                id: msg["MessageId"].as_str().unwrap_or_default().to_owned(),
                receipt_handle: msg["ReceiptHandle"].as_str().map(str::to_owned),
                sqs_body: Some(body),
                raw,
            }));
        }
    }

    async fn fetch_s3_raw(&self, sqs_body: &str) -> Result<Vec<u8>, JobError> {
        let outer: Value = serde_json::from_str(sqs_body)
            .map_err(|e| JobError::new(format!("SQS body JSON: {e}")))?;
        let inner_str = outer["Message"].as_str().unwrap_or_default();
        let inner: Value = serde_json::from_str(inner_str)
            .map_err(|e| JobError::new(format!("SNS Message JSON: {e}")))?;
        let key = inner["mail"]["messageId"]
            .as_str()
            .ok_or_else(|| JobError::new("missing SNS mail.messageId"))?;
        let url = canvas_web_core::aws_sigv4::s3_object_url(&self.bucket, &self.region, key);
        let signed = canvas_web_core::aws_sigv4::sign_get(
            &self.creds,
            "s3",
            &self.region,
            &url,
            &[],
            chrono::Utc::now(),
        );
        let headers: Vec<(&str, &str)> = signed
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let res = canvas_web_core::canvas_http::get_with_headers(&url, &headers)
            .await
            .map_err(|e| JobError::new(format!("S3 fetch {key}: {e:?}")))?;
        if !(200..300).contains(&res.status) {
            return Err(JobError::new(format!("S3 fetch {key}: HTTP {}", res.status)));
        }
        Ok(res.body)
    }

    async fn delete_message(&self, msg: &RawMessage) -> Result<(), JobError> {
        let Some(handle) = msg.receipt_handle.as_deref() else {
            return Ok(());
        };
        otp_mail::sqs_call(
            &self.creds,
            &self.region,
            &self.endpoint,
            // Aws::SQS::QueuePoller deletes through the batch API even for one message.
            "DeleteMessageBatch",
            &serde_json::json!({
                "QueueUrl": self.queue_url,
                "Entries": [{"Id": msg.id, "ReceiptHandle": handle}],
            }),
            chrono::Utc::now(),
        )
        .await
        .map_err(super::super::job_error)?;
        Ok(())
    }

    async fn move_message(&self, msg: &RawMessage, target_queue: &str) -> Result<(), JobError> {
        let res = otp_mail::sqs_call(
            &self.creds,
            &self.region,
            &self.endpoint,
            "GetQueueUrl",
            &serde_json::json!({ "QueueName": target_queue }),
            chrono::Utc::now(),
        )
        .await
        .map_err(super::super::job_error)?;
        if let Some(url) = res["QueueUrl"].as_str() {
            otp_mail::sqs_call(
                &self.creds,
                &self.region,
                &self.endpoint,
                "SendMessage",
                &serde_json::json!({
                    "QueueUrl": url,
                    "MessageBody": msg.sqs_body.as_deref().unwrap_or_default(),
                }),
                chrono::Utc::now(),
            )
            .await
            .map_err(super::super::job_error)?;
        }
        self.delete_message(msg).await
    }

    async fn unprocessed_count(&self) -> Result<i64, JobError> {
        let res = otp_mail::sqs_call(
            &self.creds,
            &self.region,
            &self.endpoint,
            "GetQueueAttributes",
            &serde_json::json!({
                "QueueUrl": self.queue_url,
                "AttributeNames": ["ApproximateNumberOfMessages"],
            }),
            chrono::Utc::now(),
        )
        .await
        .map_err(super::super::job_error)?;
        let count = res["Attributes"]["ApproximateNumberOfMessages"]
            .as_str()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        Ok(count)
    }
}

// ============================================================================
// StatsD UDP reporting (`InstStatsd.settings`)
// ============================================================================

pub(super) async fn emit_statsd(metric: &str, value: i64, kind: &str) {
    let Some(raw) = crate::job_handlers::statsd::settings().await else {
        return;
    };
    let cfg = yaml_to_json_simple(&raw);
    let Some(host) = cfg["host"].as_str().filter(|s| !s.is_empty()) else {
        return;
    };
    let port = cfg["port"].as_u64().unwrap_or(8125) as u16;
    let ns = cfg["namespace"].as_str().filter(|s| !s.is_empty());
    let full = match ns {
        Some(prefix) => format!("{prefix}.{metric}"),
        None => metric.to_owned(),
    };
    let payload = format!("{full}:{value}|{kind}");
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0").await {
        let _ = sock.send_to(payload.as_bytes(), (host, port)).await;
    }
}
