//! The part of `routes::auth::otp_mail` other areas use; the rest is in
//! rust/crates/web-auth/src/routes/auth/otp_mail.rs.

use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

use crate::api::Fallback;

/// A Ruby exception from the SMTP exchange.
pub fn raised(class: &'static str, message: String) -> Fallback {
    Fallback::raised(class, message)
}

/// Also used by LTI platform notices, which authenticate a tool without a user session.
#[allow(clippy::too_many_arguments)]
pub async fn send_notification(
    app: &crate::AppState, now: chrono::DateTime<chrono::Utc>, request_id: &str,
    global_id: &str, body: &str, kind: &str, to: &str, priority: bool,
) -> Result<(), Fallback> {
    send_to_target(app, now, request_id, global_id, body, kind, &serde_json::json!(to), priority).await
}

pub async fn send_to_target(
    app: &crate::AppState, now: chrono::DateTime<chrono::Utc>, request_id: &str,
    global_id: &str, body: &str, kind: &str, to: &serde_json::Value, priority: bool,
) -> Result<(), Fallback> {
    use yaml_rust2::Yaml;
    // `Canvas.load_config_file_or_consul("notification_service", failsafe_cache: true)`
    let conf = match config_file("notification_service") {
        Some(c) => c,
        None => {
            let pool = app.db.default_pool();
            let raw = crate::dynamic_settings::find(None)
                .tree("private")
                .fetch(Some(pool), app.test_mode, "notification_service.yml", Some(None))
                .await
                .ok()
                .flatten()
                .unwrap_or_default();
            yaml_rust2::YamlLoader::load_from_str(&raw).ok().and_then(|d| d.into_iter().next()).unwrap_or(Yaml::Null)
        }
    };
    let blank = match &conf {
        Yaml::Hash(h) => h.is_empty(),
        Yaml::Null | Yaml::BadValue => true,
        Yaml::String(s) => s.trim().is_empty(),
        _ => false,
    };
    if blank {
        return Ok(());
    }
    let s = |k: &str| match &conf[k] {
        Yaml::String(v) => Some(v.clone()).filter(|v| !v.is_empty()),
        Yaml::Integer(i) => Some(i.to_string()),
        _ => None,
    };
    let queue = if priority { s("notification_service_priority_queue_name").or_else(|| s("notification_service_queue_name")) } else { s("notification_service_queue_name") };
    let Some(queue) = queue else { return Ok(()) };
    let region = s("region").unwrap_or_else(|| "us-east-1".into());
    let endpoint = s("endpoint").unwrap_or_else(|| format!("https://sqs.{region}.amazonaws.com"));
    let (key, secret, token) = match (s("access_key_id"), s("secret_access_key")) {
        (Some(k), Some(sec)) => (Some(k), Some(sec), s("session_token")),
        _ => crate::vault::aws_credentials(&s("vault_credential_path").unwrap_or_default(), app.test_mode)?,
    };
    let creds = match (key.filter(|k| !k.is_empty()), secret.filter(|s| !s.is_empty())) {
        (Some(access_key_id), Some(secret_access_key)) => crate::aws_sigv4::Creds { access_key_id, secret_access_key, session_token: token },
        _ => return Err(raised("Aws::Errors::MissingCredentialsError", "unable to sign request without credentials set".into())),
    };
    let url = sqs_call(&creds, &region, &endpoint, "GetQueueUrl", &serde_json::json!({ "QueueName": queue }), now).await?;
    let queue_url = url["QueueUrl"].as_str().unwrap_or_default().to_string();
    let message = serde_json::json!({
        "global_id": global_id,
        "type": kind,
        "message": body,
        "target": to,
        "request_id": request_id,
    });
    sqs_call(&creds, &region, &endpoint, "SendMessage", &serde_json::json!({ "QueueUrl": queue_url, "MessageBody": message.to_string() }), now).await?;
    Ok(())
}

/// One `AmazonSQS.<op>` call (aws-sdk-sqs' JSON protocol).
pub async fn sqs_call(
    creds: &crate::aws_sigv4::Creds,
    region: &str,
    endpoint: &str,
    op: &str,
    body: &serde_json::Value,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<serde_json::Value, Fallback> {
    let body = body.to_string();
    let target = format!("AmazonSQS.{op}");
    let signed = crate::aws_sigv4::sign_post(
        creds,
        "sqs",
        region,
        endpoint,
        &[("content-type", "application/x-amz-json-1.0"), ("x-amz-target", &target)],
        body.as_bytes(),
        now,
    );
    let headers: Vec<(&str, &str)> = signed.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let res = crate::canvas_http::post_with_headers(endpoint, &headers, body.as_bytes())
        .await
        .map_err(|e| raised("Seahorse::Client::NetworkingError", format!("{e:?}")))?;
    let parsed: serde_json::Value = serde_json::from_slice(&res.body).unwrap_or(serde_json::Value::Null);
    if (200..300).contains(&res.status) {
        return Ok(parsed);
    }
    let message = parsed["message"].as_str().or(parsed["Message"].as_str()).unwrap_or_default().to_string();
    Err(raised("Aws::SQS::Errors::ServiceError", message))
}

/// `ConfigFile.load(name)`: the Rails environment's section of
/// `config/<name>.yml`, if any.
pub fn config_file(name: &str) -> Option<yaml_rust2::Yaml> {
    let root = std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into());
    let text = std::fs::read_to_string(std::path::Path::new(&root).join(format!("config/{name}.yml"))).ok()?;
    let doc = yaml_rust2::YamlLoader::load_from_str(&text).ok()?.into_iter().next()?;
    let section = doc[crate::api::outgoing_mail::rails_env().as_str()].clone();
    (!section.is_badvalue() && !section.is_null()).then_some(section)
}

use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, BufReader};
use tokio::net::TcpStream;
use crate::api::outgoing_mail::Config;
use crate::ctx::Ctx;

/// The message `Mailer.create_message` builds from a `Message` temp record.
pub struct Mail {
    pub to: String,
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
    /// `Auto-Submitted`: a message with a context is "auto-generated".
    pub auto_generated: bool,
}

pub async fn feature_enabled(ctx: &Ctx, account: Option<i64>, flag: &str) -> Result<bool, Fallback> {
    let pool = ctx.app.db.default_pool();
    let site_admin = crate::site_admin::id(ctx).await?;
    let env = canvas_flags::Env {
        pool,
        registry: &ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: ctx.app.test_mode,
    };
    let target = canvas_flags::Target::account(&env, account.unwrap_or(site_admin)).await?;
    Ok(env.feature_enabled(&target, flag).await?)
}

/// `Mailer.deliver(Mailer.create_message(m))`.
pub async fn deliver(ctx: &Ctx, mail: Mail) -> Result<(), Fallback> {
    deliver_from(ctx, mail, None).await
}

/// Mailer's optional from_name changes the display name only. The envelope
/// sender still comes from the outgoing mail configuration.
pub async fn deliver_from(ctx: &Ctx, mail: Mail, from_name: Option<&str>) -> Result<(), Fallback> {
    let cfg = crate::api::outgoing_mail::config();
    let text = render(ctx, cfg, &mail, from_name, None);
    if feature_enabled(ctx, None, "notification_service").await? {
        let mut tag = [0u8; 10];
        getrandom::fill(&mut tag).expect("OS randomness");
        let hex: String = tag.iter().map(|b| format!("{b:02x}")).collect();
        return notification_service(ctx, &format!("direct:{hex}"), &text, "email", &mail.to, false).await;
    }
    deliver_rendered(&mail.to, &text).await
}

pub async fn deliver_rendered(to: &str, text: &str) -> Result<(), Fallback> {
    let cfg = crate::api::outgoing_mail::config();
    // `perform_deliveries` is off for the `test` method; `letter_opener` and
    // `sendmail` don't apply to a server
    match cfg.delivery_method.trim_start_matches(':') {
        "smtp" => smtp_send(cfg, &from_address(cfg), to, text).await,
        "test" => check_envelope_to(to),
        other => Err(Fallback::raised("ArgumentError", format!("Invalid delivery method :{other}"))),
    }
}

/// `HostUrl.outgoing_email_address`.
pub fn from_address(cfg: &Config) -> String {
    cfg.outgoing_address
        .clone()
        .filter(|a| !a.is_empty())
        .unwrap_or_else(|| format!("notifications@{}", cfg.domain))
}

/// IncomingMail::ReplyToAddress uses the stored message's identity for
/// routing replies. Unsaved direct mail has no id and a creation epoch of 0.
pub struct StoredReply<'a> {
    pub id: i64,
    pub short_id: &'a str,
    pub epoch: i64,
    pub name: Option<&'a str>,
    pub error_report_from: Option<&'a str>,
}

/// `Mail::Message#to_s` for what `Mailer#create_message` builds.
pub fn render(ctx: &Ctx, cfg: &Config, mail: &Mail, from_name: Option<&str>, reply: Option<StoredReply<'_>>) -> String {
    let now = ctx.clock.now();
    let from = from_address(cfg);
    let name = from_name.or_else(|| cfg.default_name.as_deref().filter(|n| !n.is_empty())).unwrap_or("Instructure Canvas");
    let pool = if cfg.reply_to_addresses.is_empty() { std::slice::from_ref(&from) } else { &cfg.reply_to_addresses };
    let (index, short, epoch) = match &reply {
        Some(r) => (r.id as usize, r.short_id, r.epoch),
        None => {
            let mut random = [0u8; 4];
            getrandom::fill(&mut random).expect("OS randomness");
            (u32::from_le_bytes(random) as usize, "", 0)
        }
    };
    let pick = &pool[index % pool.len()];
    let (local, domain) = pick.split_once('@').unwrap_or((pick, ""));
    let secure_id = &canvas_core::token::hashed(short, ctx.app.encryption_keys.current())[..16];
    let address = reply.as_ref().and_then(|r| r.error_report_from).map(str::to_owned)
        .unwrap_or_else(|| format!("{local}+{secure_id}-{short}-{epoch}@{domain}"));
    let reply_to = match reply.and_then(|r| r.name).filter(|s| !s.trim().is_empty()) {
        Some(display) => quoted_address(display, &address),
        None => address,
    };
    let host = std::env::var("HOSTNAME").ok().filter(|h| !h.is_empty()).unwrap_or_else(|| "localhost".into());
    let mut headers = vec![
        format!("Date: {}", now.format("%a, %d %b %Y %H:%M:%S +0000")),
        format!("From: {}", quoted_address(name, &from)),
        format!("Reply-To: {reply_to}"),
        format!("To: {}", mail.to),
        format!("Message-ID: <{}@{host}.mail>", random_tag(now)),
        format!("Subject: {}", mail.subject),
        "MIME-Version: 1.0".into(),
    ];
    let auto = format!("Auto-Submitted: {}", if mail.auto_generated { "auto-generated" } else { "auto-replied" });
    let body = match &mail.html {
        None => {
            let (cte, enc) = encode_body(&mail.text);
            headers.push("Content-Type: text/plain;\r\n charset=UTF-8".into());
            headers.push(format!("Content-Transfer-Encoding: {cte}"));
            enc
        }
        Some(html) => {
            let boundary = format!("--==_mimepart_{}", random_tag(now));
            headers.push(format!("Content-Type: multipart/alternative;\r\n boundary=\"{boundary}\";\r\n charset=UTF-8"));
            headers.push("Content-Transfer-Encoding: 7bit".into());
            let mut b = String::from("\r\n");
            for (kind, part) in [("plain", &mail.text), ("html", html)] {
                let (cte, enc) = encode_body(part);
                b.push_str(&format!(
                    "--{boundary}\r\nContent-Type: text/{kind};\r\n charset=UTF-8\r\nContent-Transfer-Encoding: {cte}\r\n\r\n{enc}\r\n"
                ));
            }
            b.push_str(&format!("--{boundary}--\r\n"));
            b
        }
    };
    headers.push(auto);
    format!("{}\r\n\r\n{body}", headers.join("\r\n"))
}

/// `Mail.random_tag`.
fn random_tag(now: chrono::DateTime<chrono::Utc>) -> String {
    let mut r = [0u8; 4];
    getrandom::fill(&mut r).expect("OS randomness");
    format!("{:x}{:x}_{:x}{:x}", now.timestamp(), now.timestamp_subsec_micros(), std::process::id(), u32::from_le_bytes(r))
}

/// `Mailer#quoted_address`: `Mail::Address#format` with the display name.
fn quoted_address(name: &str, address: &str) -> String {
    let unsafe_phrase = name.bytes().any(|b| b"()<>[]:;@\\,.\"".contains(&b) || b < 0x20 || b >= 0x7f);
    if !unsafe_phrase {
        return format!("{name} <{address}>");
    }
    let quoted = format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""));
    if name.is_ascii() {
        return format!("{quoted} <{address}>");
    }
    use base64::Engine;
    format!("=?UTF-8?B?{}?= <{address}>", base64::engine::general_purpose::STANDARD.encode(quoted))
}

/// The body's `Content-Transfer-Encoding` and encoded text, CRLF lines: 7bit
/// for ASCII without long lines, else the cheaper of quoted-printable and
/// base64 (`Mail::Encodings::TransferEncoding.negotiate`).
fn encode_body(text: &str) -> (&'static str, String) {
    let crlf = |s: &str| s.replace("\r\n", "\n").replace('\n', "\r\n");
    if text.is_ascii() && text.lines().all(|l| l.len() <= 998) {
        return ("7bit", crlf(text));
    }
    let b = text.as_bytes();
    let plain = b.iter().filter(|&&c| matches!(c, 0x09 | 0x0a | 0x0d | 0x20..=0x3c | 0x3e..=0x7e)).count();
    let qp_cost = ((b.len() - plain) * 3 + plain) as f64 / b.len() as f64;
    if qp_cost <= 4.0 / 3.0 {
        ("quoted-printable", crlf(&pack_m(b)))
    } else {
        use base64::Engine;
        let s = base64::engine::general_purpose::STANDARD.encode(b);
        let lines: Vec<&str> = s.as_bytes().chunks(60).map(|c| std::str::from_utf8(c).expect("ASCII")).collect();
        ("base64", format!("{}\r\n", lines.join("\r\n")))
    }
}

/// Ruby's `[str].pack("M")`: 72-character lines with soft breaks.
pub fn pack_m(s: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::new();
    let (mut n, mut prev) = (0usize, None::<u8>);
    for &c in s {
        if c > 126 || (c < 32 && c != b'\n' && c != b'\t') || c == b'=' {
            out.push('=');
            out.push(HEX[(c >> 4) as usize] as char);
            out.push(HEX[(c & 15) as usize] as char);
            n += 3;
            prev = None;
        } else if c == b'\n' {
            if matches!(prev, Some(b' ' | b'\t')) {
                out.push('=');
                out.push('\n');
            }
            out.push('\n');
            n = 0;
            prev = Some(c);
        } else {
            out.push(c as char);
            n += 1;
            prev = Some(c);
        }
        if n > 72 {
            out.push_str("=\n");
            n = 0;
        }
    }
    if n > 0 {
        out.push_str("=\n");
    }
    out
}

/// `Mail::SMTP#deliver!`: `Net::SMTP` with a 5 second open and read timeout.
async fn smtp_send(cfg: &Config, from: &str, to: &str, message: &str) -> Result<(), Fallback> {
    let tcp = match tokio::time::timeout(TIMEOUT, TcpStream::connect((cfg.address.as_str(), cfg.port))).await {
        Err(_) => return Err(raised("Net::OpenTimeout", "execution expired".into())),
        Ok(Err(e)) => return Err(connect_error(&e, &cfg.address, cfg.port)),
        Ok(Ok(s)) => s,
    };
    if cfg.tls {
        let mut io = BufReader::new(tls_wrap(cfg, tcp).await?);
        check(&reply(&mut io).await?, b"2")?;
        command(&mut io, &format!("EHLO {}", cfg.domain), b"2").await?;
        return transaction(&mut io, cfg, from, to, message).await;
    }
    let mut io = BufReader::new(tcp);
    check(&reply(&mut io).await?, b"2")?;
    let caps = command(&mut io, &format!("EHLO {}", cfg.domain), b"2").await?;
    let starttls = caps.lines().any(|l| l.get(4..).is_some_and(|c| c.trim().eq_ignore_ascii_case("STARTTLS")));
    if !(cfg.enable_starttls_auto && starttls) {
        return transaction(&mut io, cfg, from, to, message).await;
    }
    command(&mut io, "STARTTLS", b"2").await?;
    let mut io = BufReader::new(tls_wrap(cfg, io.into_inner()).await?);
    command(&mut io, &format!("EHLO {}", cfg.domain), b"2").await?;
    transaction(&mut io, cfg, from, to, message).await
}

const TIMEOUT: Duration = Duration::from_secs(5);

/// `Mail::SmtpEnvelope`: every delivery method builds it, so a blank
/// recipient raises for `:test` too, and for `:smtp` after connecting.
fn check_envelope_to(to: &str) -> Result<(), Fallback> {
    if to.trim().is_empty() {
        return Err(Fallback::raised("ArgumentError", "SMTP To address may not be blank: []".into()));
    }
    Ok(())
}

/// AUTH, then `Net::SMTP#sendmail` and `QUIT`.
async fn transaction<S: AsyncRead + AsyncWrite + Unpin>(
    io: &mut BufReader<S>,
    cfg: &Config,
    from: &str,
    to: &str,
    message: &str,
) -> Result<(), Fallback> {
    if let (Some(user), Some(pass)) = (&cfg.user_name, &cfg.password) {
        use base64::Engine;
        let b64 = |s: &str| base64::engine::general_purpose::STANDARD.encode(s);
        match cfg.authentication.as_deref().unwrap_or("plain").trim_start_matches(':') {
            "login" => {
                command(io, "AUTH LOGIN", b"3").await?;
                command(io, &b64(user), b"3").await?;
                command(io, &b64(pass), b"2").await?;
            }
            _ => {
                command(io, &format!("AUTH PLAIN {}", b64(&format!("\0{user}\0{pass}"))), b"2").await?;
            }
        }
    }
    check_envelope_to(to)?;
    command(io, &format!("MAIL FROM:<{from}>"), b"2").await?;
    command(io, &format!("RCPT TO:<{to}>"), b"2").await?;
    command(io, "DATA", b"3").await?;
    // `Net::SMTP#data`'s dot-stuffing, a CRLF only if the message lacks
    // one, then the terminating line
    let mut data = String::new();
    for line in message.strip_suffix("\r\n").unwrap_or(message).split("\r\n") {
        if line.starts_with('.') {
            data.push('.');
        }
        data.push_str(line);
        data.push_str("\r\n");
    }
    data.push('.');
    command(io, &data, b"2").await?;
    let _ = io.get_mut().write_all(b"QUIT\r\n").await;
    Ok(())
}

/// Sends one line and reads its reply, raising unless it starts with `ok`.
async fn command<S: AsyncRead + AsyncWrite + Unpin>(io: &mut BufReader<S>, line: &str, ok: &[u8]) -> Result<String, Fallback> {
    io.get_mut().write_all(format!("{line}\r\n").as_bytes()).await.map_err(io_err)?;
    io.get_mut().flush().await.map_err(io_err)?;
    let r = reply(io).await?;
    check(&r, ok)?;
    Ok(r)
}

/// One (possibly multi-line) SMTP reply.
async fn reply<S: AsyncRead + Unpin>(io: &mut BufReader<S>) -> Result<String, Fallback> {
    let mut lines = String::new();
    loop {
        let mut line = String::new();
        match tokio::time::timeout(TIMEOUT, io.read_line(&mut line)).await {
            Err(_) => return Err(raised("Net::ReadTimeout", "Net::ReadTimeout".into())),
            Ok(Err(e)) => return Err(io_err(e)),
            Ok(Ok(0)) => return Err(raised("EOFError", "end of file reached".into())),
            Ok(Ok(_)) => {}
        }
        let last = line.as_bytes().get(3) != Some(&b'-');
        lines.push_str(&line);
        if last {
            return Ok(lines);
        }
    }
}

/// `Net::SMTP::Response#exception_class` for a reply outside `ok`.
fn check(reply: &str, ok: &[u8]) -> Result<(), Fallback> {
    let code = reply.as_bytes().first().copied().unwrap_or(b'0');
    if ok.contains(&code) {
        return Ok(());
    }
    let class = match (code, reply.get(..3)) {
        (b'4', _) => "Net::SMTPServerBusy",
        (b'5', Some("500" | "501" | "502" | "503" | "504")) => "Net::SMTPSyntaxError",
        (b'5', Some("530" | "535")) => "Net::SMTPAuthenticationError",
        (b'5', _) => "Net::SMTPFatalError",
        _ => "Net::SMTPUnknownError",
    };
    Err(raised(class, reply.replace("\r\n", "\n")))
}

fn io_err(e: std::io::Error) -> Fallback {
    raised("IOError", e.to_string())
}

/// The `SystemCallError` Ruby raises for a failed `connect(2)`.
fn connect_error(e: &std::io::Error, host: &str, port: u16) -> Fallback {
    use std::io::ErrorKind::*;
    let (class, text) = match e.kind() {
        ConnectionRefused => ("Errno::ECONNREFUSED", "Connection refused"),
        HostUnreachable => ("Errno::EHOSTUNREACH", "No route to host"),
        NetworkUnreachable => ("Errno::ENETUNREACH", "Network is unreachable"),
        TimedOut => ("Errno::ETIMEDOUT", "Connection timed out"),
        _ if e.to_string().contains("failed to lookup address") => {
            return raised("Socket::ResolutionError", "getaddrinfo(3): Name or service not known".into());
        }
        _ => return raised("SystemCallError", e.to_string()),
    };
    raised(class, format!("{text} - connect(2) for \"{host}\" port {port}"))
}

/// `Net::SMTP.default_ssl_context` (`VERIFY_PEER` against the system roots
/// and the host name) unless `openssl_verify_mode` is `none`.
async fn tls_wrap(cfg: &Config, tcp: TcpStream) -> Result<tokio_rustls::client::TlsStream<TcpStream>, Fallback> {
    use tokio_rustls::rustls::pki_types::ServerName;
    let verify = !cfg.openssl_verify_mode.as_deref().is_some_and(|m| m.eq_ignore_ascii_case("none"));
    let connector = if verify { crate::canvas_http::verified_tls() } else { crate::canvas_http::tls() };
    let name = ServerName::try_from(cfg.address.clone()).map_err(|e| raised("OpenSSL::SSL::SSLError", e.to_string()))?;
    match tokio::time::timeout(TIMEOUT, connector.connect(name, tcp)).await {
        Err(_) => Err(raised("Net::OpenTimeout", "execution expired".into())),
        Ok(Err(e)) => Err(raised("OpenSSL::SSL::SSLError", e.to_string())),
        Ok(Ok(s)) => Ok(s),
    }
}

/// `Services::NotificationService.process(global_id, body, type, to, priority:)`:
/// nothing without a configured queue, else one SQS `SendMessage`.
pub async fn notification_service(ctx: &Ctx, global_id: &str, body: &str, kind: &str, to: &str, priority: bool) -> Result<(), Fallback> {
    send_notification(&ctx.app, ctx.clock.now(), &ctx.request_id(), global_id, body, kind, to, priority).await
}
