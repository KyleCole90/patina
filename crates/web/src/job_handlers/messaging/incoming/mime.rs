//! RFC 5322 & MIME email parsing, bounce-header detection, address-tag
//! extraction, and body normalization matching `IncomingMessageProcessor`.

use base64::Engine;
use chrono::{DateTime, Utc};
use encoding_rs::Encoding;

const IMPORTANT_HEADERS: &[&str] = &["To", "From", "Subject", "Content-Type"];
const BULK_PRECEDENCE_VALUES: &[&str] = &["bulk", "list", "junk"];

#[derive(Debug, Clone, Default)]
pub(super) struct ParsedMail {
    pub headers: Vec<(String, String)>,
    pub to: Vec<String>,
    pub from: Vec<String>,
    pub reply_to: Vec<String>,
    pub subject: String,
    pub message_id: Option<String>,
    pub date: Option<DateTime<Utc>>,
    pub text_body: Option<String>,
    pub html_body: Option<String>,
    pub errors: Vec<String>,
}

pub(super) fn utf8ify(bytes: &[u8], charset: Option<&str>) -> String {
    let label = match charset.map(str::trim).filter(|s| !s.is_empty()) {
        Some(c) if c.eq_ignore_ascii_case("utf8") || c.eq_ignore_ascii_case("utf-8") => "utf-8",
        Some(c) => c,
        None => "utf-8",
    };
    if label.eq_ignore_ascii_case("utf-8") || label.eq_ignore_ascii_case("us-ascii") {
        if let Ok(s) = std::str::from_utf8(bytes) {
            return s.to_owned();
        }
        return strip_invalid_utf8(bytes);
    }
    if let Some(enc) = Encoding::for_label(label.as_bytes()) {
        let (cow, _, had_errors) = enc.decode(bytes);
        if !had_errors {
            return cow.into_owned();
        }
    }
    strip_invalid_utf8(bytes)
}

/// Match `Utf8Cleaner.strip_invalid_utf8`: keep valid UTF-8 chunks, drop invalid bytes.
fn strip_invalid_utf8(mut bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    while !bytes.is_empty() {
        match std::str::from_utf8(bytes) {
            Ok(valid) => {
                out.push_str(valid);
                break;
            }
            Err(e) => {
                let (valid, rest) = bytes.split_at(e.valid_up_to());
                out.push_str(std::str::from_utf8(valid).unwrap_or_default());
                let skip = e.error_len().unwrap_or(rest.len()).max(1);
                bytes = &rest[skip..];
            }
        }
    }
    out
}

pub(super) fn parse_mail(raw: &[u8]) -> Result<ParsedMail, String> {
    let (hdr_bytes, body_bytes) = split_header_body(raw);
    let headers = parse_headers(hdr_bytes);
    let mut mail = ParsedMail {
        headers: headers.clone(),
        ..Default::default()
    };

    for (name, value) in &headers {
        if name.eq_ignore_ascii_case("to") {
            match parse_address_list(value) {
                Ok(addrs) => mail.to.extend(addrs),
                Err(e) => mail.errors.push(format!("To: {e}")),
            }
        } else if name.eq_ignore_ascii_case("from") {
            match parse_address_list(value) {
                Ok(addrs) => mail.from.extend(addrs),
                Err(e) => mail.errors.push(format!("From: {e}")),
            }
        } else if name.eq_ignore_ascii_case("reply-to") {
            if let Ok(addrs) = parse_address_list(value) {
                mail.reply_to.extend(addrs);
            }
        } else if name.eq_ignore_ascii_case("subject") {
            mail.subject = decode_header_words(value);
        } else if name.eq_ignore_ascii_case("message-id") {
            let trimmed = value.trim().trim_start_matches('<').trim_end_matches('>').trim();
            if !trimmed.is_empty() {
                mail.message_id = Some(trimmed.to_owned());
            }
        } else if name.eq_ignore_ascii_case("date") {
            if let Ok(dt) = DateTime::parse_from_rfc2822(value.trim()) {
                mail.date = Some(dt.with_timezone(&Utc));
            }
        }
    }

    let ct_raw = header_value(&headers, "Content-Type");
    let cte_raw = header_value(&headers, "Content-Transfer-Encoding");
    let ct = match ct_raw {
        Some(raw) => match parse_content_type(raw) {
            Ok(ct) => ct,
            Err(e) => {
                mail.errors.push(format!("Content-Type: {e}"));
                ContentType::plain()
            }
        },
        None => ContentType::plain(),
    };

    if ct.mime_type.starts_with("multipart/") {
        if let Some(boundary) = ct.boundary.as_deref() {
            extract_multipart(body_bytes, boundary, &mut mail.text_body, &mut mail.html_body);
        }
    } else {
        let decoded = decode_transfer(body_bytes, cte_raw);
        let text = utf8ify(&decoded, ct.charset.as_deref());
        match ct.mime_type.as_str() {
            "text/plain" | "" => mail.text_body = Some(text),
            "text/html" => mail.html_body = Some(text),
            other => {
                return Err(format!("Unrecognized Content-Type: {other:?}"));
            }
        }
    }

    mail.errors.retain(|e| {
        IMPORTANT_HEADERS
            .iter()
            .any(|h| e.starts_with(&format!("{h}:")))
    });

    Ok(mail)
}

pub(super) fn is_bounce(mail: &ParsedMail) -> bool {
    for (name, value) in &mail.headers {
        if name.eq_ignore_ascii_case("Auto-Submitted") {
            if value.trim() != "no" {
                return true;
            }
        } else if name.eq_ignore_ascii_case("Precedence") {
            if BULK_PRECEDENCE_VALUES.contains(&value.trim()) {
                return true;
            }
        } else if name.eq_ignore_ascii_case("X-Auto-Response-Suppress")
            || name.eq_ignore_ascii_case("X-Autoreply")
            || name.eq_ignore_ascii_case("X-Autorespond")
            || name.eq_ignore_ascii_case("X-Autoresponder")
        {
            return true;
        }
    }
    false
}

pub(super) fn extract_address_tag(mail: &ParsedMail, account_address: &str) -> Option<String> {
    let (local, domain) = account_address.split_once('@')?;
    let prefix = format!("{local}+");
    let suffix = format!("@{domain}");
    for addr in &mail.to {
        if let Some(rest) = addr.strip_prefix(&prefix) {
            if let Some(tag) = rest.strip_suffix(&suffix) {
                if !tag.is_empty() && !tag.contains('@') {
                    return Some(tag.to_owned());
                }
            }
        }
    }
    None
}

pub(super) fn extract_body(mail: &ParsedMail) -> (String, Option<String>) {
    let mut text = mail.text_body.clone();
    let mut html = mail.html_body.clone();
    if let (Some(h), None) = (&html, &text) {
        let converted = canvas_a11y::html_text::html_to_text(h)
            .unwrap_or_else(|_| canvas_serializers::submissions_ext::html_to_text(h));
        text = Some(converted);
    }
    if let (Some(t), None) = (&text, &html) {
        html = Some(canvas_web_core::html_text::format_message(t));
    }
    (text.unwrap_or_default(), html)
}

fn split_header_body(raw: &[u8]) -> (&[u8], &[u8]) {
    let mut i = 0;
    while i < raw.len() {
        if i + 3 < raw.len() && &raw[i..i + 4] == b"\r\n\r\n" {
            return (&raw[..i], &raw[i + 4..]);
        }
        if i + 1 < raw.len() && &raw[i..i + 2] == b"\n\n" {
            return (&raw[..i], &raw[i + 2..]);
        }
        i += 1;
    }
    (raw, b"")
}

fn parse_headers(hdr_bytes: &[u8]) -> Vec<(String, String)> {
    let text = String::from_utf8_lossy(hdr_bytes);
    let mut headers: Vec<(String, String)> = Vec::new();
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.starts_with(' ') || line.starts_with('\t') {
            if let Some(last) = headers.last_mut() {
                last.1.push(' ');
                last.1.push_str(line.trim());
            }
        } else if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_owned(), value.trim().to_owned()));
        }
    }
    headers
}

fn header_value<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

#[derive(Debug, Clone)]
struct ContentType {
    mime_type: String,
    charset: Option<String>,
    boundary: Option<String>,
}

impl ContentType {
    fn plain() -> Self {
        Self {
            mime_type: "text/plain".into(),
            charset: None,
            boundary: None,
        }
    }
}

fn parse_content_type(raw: &str) -> Result<ContentType, String> {
    let mut parts = raw.split(';');
    let mime = parts.next().unwrap_or_default().trim().to_ascii_lowercase();
    if !mime.is_empty() && !mime.contains('/') {
        return Err(format!("invalid Content-Type {raw:?}"));
    }
    let mut ct = ContentType {
        mime_type: if mime.is_empty() {
            "text/plain".into()
        } else {
            mime
        },
        charset: None,
        boundary: None,
    };
    for param in parts {
        if let Some((k, v)) = param.split_once('=') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().trim_matches('"').trim_matches('\'').to_owned();
            if key == "charset" && !val.is_empty() {
                ct.charset = Some(val);
            } else if key == "boundary" && !val.is_empty() {
                ct.boundary = Some(val);
            }
        }
    }
    Ok(ct)
}

fn extract_multipart(
    body: &[u8],
    boundary: &str,
    text_out: &mut Option<String>,
    html_out: &mut Option<String>,
) {
    let marker = format!("--{boundary}").into_bytes();
    let mut positions = Vec::new();
    let mut pos = 0;
    while pos + marker.len() <= body.len() {
        if let Some(found) = find_subslice(&body[pos..], &marker) {
            let abs = pos + found;
            // Boundary must be at start of body or immediately after a newline.
            if abs == 0 || body[abs - 1] == b'\n' {
                positions.push(abs);
            }
            pos = abs + marker.len();
        } else {
            break;
        }
    }
    for win in positions.windows(2) {
        let mut start = win[0] + marker.len();
        if body.get(start..start + 2) == Some(b"--") {
            break;
        }
        if body.get(start..start + 2) == Some(b"\r\n") {
            start += 2;
        } else if body.get(start) == Some(&b'\n') {
            start += 1;
        }
        let mut end = win[1];
        if end >= 2 && &body[end - 2..end] == b"\r\n" {
            end -= 2;
        } else if end >= 1 && body[end - 1] == b'\n' {
            end -= 1;
        }
        if start > end {
            continue;
        }
        let part = &body[start..end];
        let (phdr, pbody) = split_header_body(part);
        let headers = parse_headers(phdr);
        let disp = header_value(&headers, "Content-Disposition")
            .unwrap_or_default()
            .to_ascii_lowercase();
        if disp.trim_start().starts_with("attachment") {
            continue;
        }
        let ct = header_value(&headers, "Content-Type")
            .and_then(|raw| parse_content_type(raw).ok())
            .unwrap_or_else(ContentType::plain);
        if ct.mime_type.starts_with("multipart/") {
            if let Some(sub) = ct.boundary.as_deref() {
                extract_multipart(pbody, sub, text_out, html_out);
            }
        } else if ct.mime_type == "text/plain" && text_out.is_none() {
            let decoded = decode_transfer(pbody, header_value(&headers, "Content-Transfer-Encoding"));
            *text_out = Some(utf8ify(&decoded, ct.charset.as_deref()));
        } else if ct.mime_type == "text/html" && html_out.is_none() {
            let decoded = decode_transfer(pbody, header_value(&headers, "Content-Transfer-Encoding"));
            *html_out = Some(utf8ify(&decoded, ct.charset.as_deref()));
        }
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn decode_transfer(body: &[u8], cte: Option<&str>) -> Vec<u8> {
    let enc = cte.unwrap_or_default().trim().to_ascii_lowercase();
    match enc.as_str() {
        "base64" => {
            let cleaned: Vec<u8> = body
                .iter()
                .copied()
                .filter(|b| !b.is_ascii_whitespace())
                .collect();
            base64::engine::general_purpose::STANDARD
                .decode(&cleaned)
                .unwrap_or_else(|_| body.to_vec())
        }
        "quoted-printable" => decode_quoted_printable(body),
        _ => body.to_vec(),
    }
}

fn decode_quoted_printable(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'=' {
            if i + 2 < input.len() && input[i + 1] == b'\r' && input[i + 2] == b'\n' {
                i += 3;
                continue;
            }
            if i + 1 < input.len() && input[i + 1] == b'\n' {
                i += 2;
                continue;
            }
            if i + 2 < input.len() {
                if let (Some(hi), Some(lo)) = (hex_val(input[i + 1]), hex_val(input[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(input[i]);
        i += 1;
    }
    out
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn parse_address_list(raw: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut escaped = false;
    let mut angle = 0usize;
    let mut parts = Vec::new();
    for ch in raw.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && in_quotes {
            current.push(ch);
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
            current.push(ch);
            continue;
        }
        if !in_quotes {
            if ch == '<' {
                angle += 1;
            } else if ch == '>' && angle > 0 {
                angle -= 1;
            } else if ch == ',' && angle == 0 {
                parts.push(std::mem::take(&mut current));
                continue;
            }
        }
        current.push(ch);
    }
    if in_quotes {
        return Err(format!("unclosed quote in {raw:?}"));
    }
    if !current.trim().is_empty() {
        parts.push(current);
    }
    for part in parts {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        let addr = if let Some((_, rest)) = p.split_once('<') {
            let Some((inside, _)) = rest.split_once('>') else {
                return Err(format!("unclosed angle bracket in {p:?}"));
            };
            inside.trim()
        } else {
            p
        };
        if addr.is_empty() || !addr.contains('@') || addr.chars().any(char::is_whitespace) {
            return Err(format!("invalid address {p:?}"));
        }
        out.push(addr.to_owned());
    }
    Ok(out)
}

fn decode_header_words(raw: &str) -> String {
    let mut out = String::new();
    let mut rest = raw;
    let mut prev_encoded = false;
    while let Some(start) = rest.find("=?") {
        let before = &rest[..start];
        if !(prev_encoded && before.chars().all(char::is_whitespace)) {
            out.push_str(before);
        }
        let after = &rest[start + 2..];
        let Some(q1) = after.find('?') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let charset = &after[..q1];
        let after_cs = &after[q1 + 1..];
        let Some(q2) = after_cs.find('?') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let enc = &after_cs[..q2];
        let after_enc = &after_cs[q2 + 1..];
        let Some(end) = after_enc.find("?=") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let payload = &after_enc[..end];
        let bytes = if enc.eq_ignore_ascii_case("B") {
            base64::engine::general_purpose::STANDARD
                .decode(payload.as_bytes())
                .unwrap_or_else(|_| payload.as_bytes().to_vec())
        } else if enc.eq_ignore_ascii_case("Q") {
            let replaced: Vec<u8> = payload
                .bytes()
                .map(|b| if b == b'_' { b' ' } else { b })
                .collect();
            decode_quoted_printable(&replaced)
        } else {
            payload.as_bytes().to_vec()
        };
        out.push_str(&utf8ify(&bytes, Some(charset)));
        rest = &after_enc[end + 2..];
        prev_encoded = true;
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bounce_headers_and_address_tags() {
        let raw = b"From: Alice <alice@example.com>\r\n\
To: reply+abcdef1234567890-42-1700000000@canvas.example.com\r\n\
Subject: =?UTF-8?B?SGVsbG8gd29ybGQ=?=\r\n\
Message-ID: <msg-1@example.com>\r\n\
Content-Type: text/plain; charset=UTF-8\r\n\r\n\
Hi there!\r\n";
        let mail = parse_mail(raw).unwrap();
        assert!(mail.errors.is_empty());
        assert_eq!(mail.from, ["alice@example.com"]);
        assert_eq!(mail.subject, "Hello world");
        assert_eq!(mail.message_id.as_deref(), Some("msg-1@example.com"));
        assert!(!is_bounce(&mail));
        assert_eq!(
            extract_address_tag(&mail, "reply@canvas.example.com").as_deref(),
            Some("abcdef1234567890-42-1700000000")
        );

        let bounce = parse_mail(
            b"From: daemon@example.com\r\nTo: reply+x@canvas.example.com\r\nAuto-Submitted: auto-replied\r\n\r\nOOO",
        )
        .unwrap();
        assert!(is_bounce(&bounce));
        let not_bounce = parse_mail(
            b"From: u@example.com\r\nTo: reply+x@canvas.example.com\r\nAuto-Submitted: no\r\n\r\nHi",
        )
        .unwrap();
        assert!(!is_bounce(&not_bounce));
    }

    #[test]
    fn parses_multipart_and_qp_fixtures() {
        let raw = b"From: bob@example.com\r\n\
To: reply+tag1@example.com\r\n\
Subject: Nested\r\n\
Content-Type: multipart/mixed; boundary=\"outer\"\r\n\r\n\
--outer\r\n\
Content-Type: multipart/alternative; boundary=\"inner\"\r\n\r\n\
--inner\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
Content-Transfer-Encoding: quoted-printable\r\n\r\n\
Caf=C3=A9 reply\r\n\
--inner\r\n\
Content-Type: text/html; charset=utf-8\r\n\r\n\
<p>Caf\xc3\xa9 reply</p>\r\n\
--inner--\r\n\
--outer\r\n\
Content-Type: text/plain; name=\"note.txt\"\r\n\
Content-Disposition: attachment; filename=\"note.txt\"\r\n\r\n\
Attachment body\r\n\
--outer--\r\n";
        let mail = parse_mail(raw).unwrap();
        let (text, html) = extract_body(&mail);
        assert_eq!(text, "Café reply");
        assert_eq!(html.as_deref(), Some("<p>Café reply</p>"));
    }
}
