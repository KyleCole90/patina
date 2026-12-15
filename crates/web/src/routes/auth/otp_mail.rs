//! `CommunicationChannel#send_otp!` and what it delivers through:
//! `Mailer.create_message` (the Mail gem's message), `Mailer.deliver`
//! (`Net::SMTP` with ActionMailer's settings from `outgoing_mail.yml`), and
//! `Services::NotificationService.process` (an SQS message, or nothing
//! without a configured queue). Outside production every send is inline.

use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use crate::api::Fallback;
use crate::api::outgoing_mail::Config;
use crate::ctx::Ctx;

/// `CommunicationChannel::TYPE_*` and `path` of the channel the code goes to.
pub(crate) struct Channel {
    pub id: i64,
    pub path: String,
    pub path_type: String,
}

/// The message `Mailer.create_message` builds from a `Message` temp record.
struct Mail {
    to: String,
    subject: String,
    text: String,
    html: Option<String>,
    /// `Auto-Submitted`: a message with a context is "auto-generated".
    auto_generated: bool,
}

/// `CommunicationChannel#e164_path`.
pub(crate) fn e164_path(path: &str) -> Option<String> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if path.strip_prefix('+').is_some_and(digits) {
        return Some(path.to_string());
    }
    let number = if digits(path) {
        Some(path)
    } else {
        path.split_once('@').filter(|(n, d)| digits(n) && !d.is_empty()).map(|(n, _)| n)
    };
    number.map(|n| format!("+1{n}"))
}

/// `CommunicationChannel#otp_impaired?`: an SMS number outside the US.
pub(crate) fn otp_impaired(cc: &Channel) -> bool {
    cc.path_type == "sms" && e164_path(&cc.path).is_some_and(|p| !p.trim_start_matches('+').starts_with('1'))
}

/// `cc.send_otp!(code, @domain_root_account)`.
pub(crate) async fn send_otp(ctx: &Ctx, cc: &Channel, code: &str, user_id: i64) -> Result<(), Fallback> {
    let pool = ctx.app.db.default_pool();
    let locale = crate::api::locale::infer(ctx, crate::api::locale::Context::None).await?;
    let message = crate::i18n::t(
        &locale,
        "communication_channel.body",
        "Your Canvas verification code is %{verification_code}",
        &[("verification_code", code)],
    );
    match cc.path_type.as_str() {
        "sms" => {
            let via_service = canvas_db::settings::get(pool, "mfa_via_sms").await.map_err(crate::api::raised::db_err)?.is_none_or(|v| v == "true");
            if via_service
                && let Some(e164) = e164_path(&cc.path)
                && feature_enabled(ctx, Some(ctx.domain_root_account.id), "notification_service").await?
            {
                let gid = crate::session_sync::global_base(pool).await.map_err(crate::api::raised::db_err)? + cc.id;
                return notification_service(ctx, &format!("otp:{gid}"), &message, "sms", &e164, true).await;
            }
            // `send_otp_via_sms_gateway!`: a temp message without a context
            let mail = Mail { to: cc.path.clone(), subject: "Create message".into(), text: message, html: None, auto_generated: false };
            deliver(ctx, mail).await
        }
        "email" => {
            let base = crate::notifications::base_url(ctx);
            let text = format!(
                "Your Canvas verification code is {code}\n\n\nFor improved login experience and security, you can reconfigure Multi-Factor\nAuthentication (MFA) to use an OTP authentication app by following this guide\nunder the \"Verify via Authenticator App\" section:\nhttps://community.canvaslms.com/t5/Student-Guide/How-do-I-set-up-multi-factor-authentication-for-my-user-account/ta-p/524#verify-via-authenticator-app"
            );
            let inner = format!(
                "<p>\nYour Canvas verification code is <b>{code}</b>\n</p>\n\n<p>\nFor improved login experience and security, you can reconfigure Multi-Factor\nAuthentication (MFA) to use an OTP authentication app by following <a href=\"https://community.canvaslms.com/t5/Student-Guide/How-do-I-set-up-multi-factor-authentication-for-my-user-account/ta-p/524#verify-via-authenticator-app\">\nthis guide</a> under the \"Verify via Authenticator App\" section.\n</p>\n",
                code = crate::redirect::html_escape(code)
            );
            // `parse!` renders in the user's locale
            let user_locale = canvas_db::auth_rows::find_user(pool, user_id)
                .await
                .map_err(crate::api::raised::db_err)?
                .and_then(|u| u.locale)
                .filter(|l| !l.is_empty())
                .unwrap_or(locale);
            let html = crate::notifications::layout_loc(&base, &user_locale, &inner, None);
            let mail = Mail { to: cc.path.clone(), subject: "Canvas Verification Code".into(), text, html: Some(html), auto_generated: true };
            deliver(ctx, mail).await
        }
        other => Err(Fallback::raised("RuntimeError", format!("OTP not supported for {other}"))),
    }
}

async fn feature_enabled(ctx: &Ctx, account: Option<i64>, flag: &str) -> Result<bool, Fallback> {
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
async fn deliver(ctx: &Ctx, mail: Mail) -> Result<(), Fallback> {
    let cfg = crate::api::outgoing_mail::config();
    let text = render(ctx, cfg, &mail);
    if feature_enabled(ctx, None, "notification_service").await? {
        let mut tag = [0u8; 10];
        getrandom::fill(&mut tag).expect("OS randomness");
        let hex: String = tag.iter().map(|b| format!("{b:02x}")).collect();
        return notification_service(ctx, &format!("direct:{hex}"), &text, "email", &mail.to, false).await;
    }
    // `perform_deliveries` is off for the `test` method; `letter_opener` and
    // `sendmail` don't apply to a server
    match cfg.delivery_method.trim_start_matches(':') {
        "smtp" => smtp_send(cfg, &from_address(cfg), &mail.to, &text).await,
        "test" => Ok(()),
        other => Err(Fallback::raised("ArgumentError", format!("Invalid delivery method :{other}"))),
    }
}

/// `HostUrl.outgoing_email_address`.
fn from_address(cfg: &Config) -> String {
    cfg.outgoing_address
        .clone()
        .filter(|a| !a.is_empty())
        .unwrap_or_else(|| format!("notifications@{}", cfg.domain))
}

/// `Mail::Message#to_s` for what `Mailer#create_message` builds.
fn render(ctx: &Ctx, cfg: &Config, mail: &Mail) -> String {
    let now = ctx.clock.now();
    let from = from_address(cfg);
    let name = cfg.default_name.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| "Instructure Canvas".into());
    // `IncomingMail::ReplyToAddress#address` for an unsaved message: a random
    // pool address, `secure_id` of an empty short id, and created_at 0
    let pool = if cfg.reply_to_addresses.is_empty() { vec![from.clone()] } else { cfg.reply_to_addresses.clone() };
    let mut r = [0u8; 4];
    getrandom::fill(&mut r).expect("OS randomness");
    let pick = &pool[u32::from_le_bytes(r) as usize % pool.len()];
    let (local, domain) = pick.split_once('@').unwrap_or((pick, ""));
    let key = ctx.app.encryption_keys.first().map(String::as_str).unwrap_or_default();
    let secure_id = &canvas_core::token::hashed("", key)[..16];
    let reply_to = format!("{local}+{secure_id}--0@{domain}");
    let host = std::env::var("HOSTNAME").ok().filter(|h| !h.is_empty()).unwrap_or_else(|| "localhost".into());
    let mut headers = vec![
        format!("Date: {}", now.format("%a, %d %b %Y %H:%M:%S +0000")),
        format!("From: {}", quoted_address(&name, &from)),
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
fn pack_m(s: &[u8]) -> String {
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

/// A Ruby exception from the SMTP exchange.
fn raised(class: &'static str, message: String) -> Fallback {
    Fallback::raised(class, message)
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
    command(io, &format!("MAIL FROM:<{from}>"), b"2").await?;
    command(io, &format!("RCPT TO:<{to}>"), b"2").await?;
    command(io, "DATA", b"3").await?;
    // `Net::SMTP#data`'s dot-stuffing, then the terminating line
    let mut data = String::new();
    for line in message.split("\r\n") {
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
async fn notification_service(ctx: &Ctx, global_id: &str, body: &str, kind: &str, to: &str, priority: bool) -> Result<(), Fallback> {
    send_notification(&ctx.app, ctx.clock.now(), &ctx.request_id(), global_id, body, kind, to, priority).await
}

/// Also used by LTI platform notices, which authenticate a tool without a user session.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn send_notification(
    app: &crate::AppState, now: chrono::DateTime<chrono::Utc>, request_id: &str,
    global_id: &str, body: &str, kind: &str, to: &str, priority: bool,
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
async fn sqs_call(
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
pub(super) fn config_file(name: &str) -> Option<yaml_rust2::Yaml> {
    let root = std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into());
    let text = std::fs::read_to_string(std::path::Path::new(&root).join(format!("config/{name}.yml"))).ok()?;
    let doc = yaml_rust2::YamlLoader::load_from_str(&text).ok()?.into_iter().next()?;
    let section = doc[crate::api::outgoing_mail::rails_env().as_str()].clone();
    (!section.is_badvalue() && !section.is_null()).then_some(section)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_m_like_ruby() {
        assert_eq!(pack_m("Votre code de vérification Canvas est 123456".as_bytes()), "Votre code de v=C3=A9rification Canvas est 123456=\n");
        let long = "x".repeat(80);
        assert_eq!(pack_m(long.as_bytes()), format!("{}=\n{}=\n", "x".repeat(73), "x".repeat(7)));
    }

    #[test]
    fn e164() {
        assert_eq!(e164_path("5551234567@txt.example.com").as_deref(), Some("+15551234567"));
        assert_eq!(e164_path("+445551234").as_deref(), Some("+445551234"));
        assert_eq!(e164_path("abc@x").as_deref(), None);
    }
}
