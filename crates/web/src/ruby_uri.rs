//! `CanvasHttp.validate_url` (gems/canvas_http), over Ruby's `URI.parse`
//! (`URI::RFC3986_Parser#split`). `validates_as_url` runs it on save.
//!
//! The parser is the RFC 3986 grammar Ruby matches with `RFC3986_URI` and
//! then `RFC3986_relative_ref`, written out by hand: its possessive runs
//! make each alternative deterministic, so one pass per alternative decides
//! what the regexp decides.

/// What `validate_url` makes of a value.
#[derive(Debug, PartialEq, Eq)]
pub enum Checked {
    /// The value `validates_as_url` writes back (scheme added where missing).
    Valid(String),
    /// `CanvasHttp::Error`, `URI::Error` or `ArgumentError`: "is not a valid URL".
    Invalid,
}

/// `CanvasHttp.validate_url(value, allowed_schemes: %w[http https])`.
pub fn validate_url(raw: &str) -> Checked {
    check(raw, true)
}

/// The second parse in CanvasHttp.validate_url, when URI.parse raises
/// "URI must be ascii only". Addressable normalizes each decoded component
/// independently. In particular the host is never percent-encoded.
pub async fn validate_url_with_encoding(
    pool: &canvas_db::PgPool,
    raw: &str,
) -> Result<Option<String>, canvas_db::Error> {
    let raw = ruby_strip(raw);
    let encoded;
    let value = if raw.is_ascii() {
        raw
    } else {
        let Some(url) = normalized_encode(pool, raw).await? else {
            return Ok(None);
        };
        encoded = url;
        encoded.strip_suffix('/').unwrap_or(&encoded)
    };
    Ok(match validate_url(value) {
        Checked::Valid(v) => Some(v),
        _ => None,
    })
}

fn unescape_component(raw: &str) -> Vec<u8> {
    let mut bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    while let Some((&byte, rest)) = bytes.split_first() {
        if byte == b'%'
            && rest.len() >= 2
            && let (Some(hi), Some(lo)) = ((rest[0] as char).to_digit(16), (rest[1] as char).to_digit(16))
        {
            out.push((hi * 16 + lo) as u8);
            bytes = &rest[2..];
            continue;
        }
        out.push(byte);
        bytes = rest;
    }
    out
}

async fn encode_component(
    pool: &canvas_db::PgPool,
    out: &mut String,
    raw: &str,
    allowed: impl Fn(u8) -> bool,
) -> Result<(), canvas_db::Error> {
    use std::fmt::Write;
    let mut bytes = unescape_component(raw);
    // Addressable leaves malformed UTF-8 bytes untouched. NUL can't be
    // passed to a PostgreSQL text parameter and breaks normalization runs.
    if let Ok(text) = std::str::from_utf8(&bytes)
        && !text.is_ascii()
    {
        let mut parts = Vec::new();
        for part in text.split('\0') {
            parts.push(canvas_db::normalize_nfc(pool, part).await?);
        }
        bytes = parts.join("\0").into_bytes();
    }
    for byte in bytes {
        if allowed(byte) {
            out.push(byte as char);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    Ok(())
}

async fn normalized_encode(pool: &canvas_db::PgPool, raw: &str) -> Result<Option<String>, canvas_db::Error> {
    let (raw, fragment) = raw.split_once('#').map_or((raw, None), |(v, f)| (v, Some(f)));
    let (raw, query) = raw.split_once('?').map_or((raw, None), |(v, q)| (v, Some(q)));
    let mut out = String::new();
    let mut scheme = String::new();
    let mut path = raw;
    if let Some((prefix, rest)) = raw.split_once(':')
        && !prefix.contains('/')
    {
        scheme = prefix.to_ascii_lowercase();
        out.push_str(&scheme);
        out.push(':');
        path = rest;
    }
    if let Some(rest) = path.strip_prefix("//") {
        let (mut authority, tail) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        path = tail;
        out.push_str("//");
        if let Some((userinfo, host)) = authority.rsplit_once('@') {
            let unreserved = |b: u8| b.is_ascii_alphanumeric() || b"-._~".contains(&b);
            let (user, password) = userinfo.split_once(':').map_or((userinfo, None), |(u, p)| (u, Some(p)));
            encode_component(pool, &mut out, user, unreserved).await?;
            if let Some(password) = password {
                out.push(':');
                encode_component(pool, &mut out, password, unreserved).await?;
            }
            out.push('@');
            authority = host;
        }
        let (host, port) = authority
            .rsplit_once(':')
            .filter(|(_, p)| !p.contains(']'))
            .map_or((authority, None), |(h, p)| (h, Some(p)));
        let host = unescape_component(host);
        if !host.is_ascii() || host.iter().any(|b| b"/?#@".contains(b)) {
            return Ok(None);
        }
        out.extend(host.into_iter().map(char::from));
        if let Some(port) = port.filter(|p| !p.is_empty()) {
            if !port.bytes().all(|b| b.is_ascii_digit()) {
                return Ok(None);
            }
            let digits = port.trim_start_matches('0');
            if !matches!((scheme.as_str(), digits), ("http", "80") | ("https", "443")) {
                out.push(':');
                out.push_str(if digits.is_empty() { "0" } else { digits });
            }
        }
    }
    encode_component(pool, &mut out, path, is_seg).await?;
    for (delimiter, component) in [('?', query), ('#', fragment)] {
        if let Some(value) = component {
            out.push(delimiter);
            encode_component(pool, &mut out, value, |b| b == b'?' || is_seg(b)).await?;
        }
    }
    Ok(Some(out))
}

/// `CanvasHttp.validate_url(value, allowed_schemes: nil)`: any scheme, but
/// still a host (`validates_as_url ..., allowed_schemes: nil`).
pub fn validate_url_any_scheme(raw: &str) -> Checked {
    check(raw, false)
}

/// `CanvasHttp.validate_url(raw)[1].host`; `None` where it raises or the
/// port doesn't model the value.
pub fn validated_host(raw: &str) -> Option<String> {
    match validate_url(raw) {
        Checked::Valid(v) => split(&v).and_then(|u| u.host).map(str::to_string),
        _ => None,
    }
}

/// CanvasHttp.validate_url with the exception details needed by HTTP callers.
/// Validations which add a model error can use validate_url instead.
pub fn http_url(raw: &str) -> Result<String, (&'static str, String)> {
    normalized_url(raw, true)
}

fn normalized_url(raw: &str, http_only: bool) -> Result<String, (&'static str, String)> {
    let invalid = |s: &str| ("URI::InvalidURIError", format!("bad URI (is not URI?): {s:?}"));
    let value = ruby_strip(raw);
    if value.is_empty() {
        return Err(("ArgumentError", "ArgumentError".into()));
    }
    // Canvas retries ASCII-only URI.parse after Addressable.normalized_encode.
    let encoded;
    let value = if value.is_ascii() {
        value
    } else {
        // Addressable preserves the hostname. A Unicode host therefore
        // still fails Ruby's second URI.parse.
        if let Some((_, rest)) = value.split_once("//")
            && !rest.split(['/', '?', '#']).next().unwrap_or_default().is_ascii()
        {
            let escaped: String = value
                .chars()
                .map(|c| match c {
                    c if c.is_ascii() => c.to_string(),
                    c if (c as u32) <= 65535 => format!("\\u{:04X}", c as u32),
                    c => format!("\\u{{{:X}}}", c as u32),
                })
                .collect();
            let cause = format!("URI must be ascii only \"{escaped}\"");
            return Err(("URI::InvalidURIError", format!("{cause} caused by {cause}")));
        }
        let mut out = String::new();
        for c in value.bytes() {
            if c.is_ascii() && !c.is_ascii_whitespace() && !c.is_ascii_control() {
                out.push(c as char);
            } else {
                out.push_str(&format!("%{c:02X}"));
            }
        }
        encoded = out;
        encoded.strip_suffix('/').unwrap_or(&encoded)
    };
    let uri = split(value).ok_or_else(|| invalid(value))?;
    let value = match (uri.scheme, uri.host) {
        (Some(_), _) => value.to_string(),
        (None, Some(_)) => format!("http:{}", uri.to_s_without_scheme()),
        (None, None) => format!("http://{value}"),
    };
    let uri = split(&value).ok_or_else(|| invalid(&value))?;
    if http_only && !matches!(uri.scheme.unwrap_or("").to_ascii_lowercase().as_str(), "http" | "https") {
        return Err(("ArgumentError", "ArgumentError".into()));
    }
    if uri.host.is_none_or(|h| ruby_strip(h).is_empty()) {
        return Err(("CanvasHttp::RelativeUriError", "CanvasHttp::RelativeUriError".into()));
    }
    Ok(value)
}

/// The exception CanvasHttp.validate_url raises when a host is assigned.
pub(crate) fn invalid_host_error(raw: &str) -> crate::api::Fallback {
    let (class, message) = http_url(raw)
        .err()
        .unwrap_or(("CanvasHttp::RelativeUriError", "CanvasHttp::RelativeUriError".into()));
    crate::api::Fallback::raised(class, message)
}

/// `Addressable::URI.unencode_component`: each `%XX` to its byte.
pub(crate) fn unencode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("00");
            out.push(u8::from_str_radix(hex, 16).unwrap_or(0));
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Addressable::IDNA.to_ascii uses NFKC and Unicode lowercase before
/// applying RFC 3492 to each non-ASCII label.
pub(crate) fn ascii_host(host: &str) -> Option<String> {
    let normalized = canvas_core::unicode::nfkc(host);
    if normalized.is_ascii() {
        return Some(normalized);
    }
    let lower = normalized.to_lowercase();
    let mut labels = Vec::new();
    for label in lower.trim_end_matches('.').split('.') {
        if label.is_ascii() {
            labels.push(label.to_owned());
        } else {
            labels.push(format!("xn--{}", punycode(label)?));
        }
    }
    Some(labels.join("."))
}

fn punycode(label: &str) -> Option<String> {
    fn digit(n: u64) -> char {
        if n < 26 { (b'a' + n as u8) as char } else { (b'0' + (n - 26) as u8) as char }
    }
    fn adapt(delta: u64, points: u64, first: bool) -> u64 {
        let mut d = delta / if first { 700 } else { 2 };
        d += d / points;
        let mut k = 0;
        while d > 455 {
            d /= 35;
            k += 36;
        }
        k + 36 * d / (d + 38)
    }
    let mut out: String = label.chars().filter(char::is_ascii).collect();
    let basic = out.len() as u64;
    let mut handled = basic;
    if basic != 0 {
        out.push('-');
    }
    let points: Vec<u64> = label.chars().map(|c| c as u64).collect();
    let (mut n, mut delta, mut bias) = (128, 0u64, 72u64);
    while handled < points.len() as u64 {
        let m = *points.iter().filter(|&&c| c >= n).min()?;
        delta = delta.checked_add((m - n).checked_mul(handled + 1)?)?;
        n = m;
        for &c in &points {
            if c < n {
                delta = delta.checked_add(1)?;
            } else if c == n {
                let mut q = delta;
                let mut k = 36u64;
                loop {
                    let t = k.saturating_sub(bias).clamp(1, 26);
                    if q < t { break; }
                    out.push(digit(t + (q - t) % (36 - t)));
                    q = (q - t) / (36 - t);
                    k += 36;
                }
                out.push(digit(q));
                bias = adapt(delta, handled + 1, handled == basic);
                delta = 0;
                handled += 1;
            }
        }
        delta = delta.checked_add(1)?;
        n += 1;
    }
    Some(out)
}

fn check(raw: &str, http_only: bool) -> Checked {
    normalized_url(raw, http_only).map_or(Checked::Invalid, Checked::Valid)
}

/// `String#strip`: leading ASCII whitespace, trailing whitespace and NUL.
fn ruby_strip(s: &str) -> &str {
    let ws = |c: char| matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r');
    s.trim_start_matches(ws).trim_end_matches(|c: char| ws(c) || c == '\0')
}

/// The components `URI::RFC3986_Parser#split` gives (opaque URIs keep no host).
#[derive(Debug, Clone, Copy)]
struct Uri<'a> {
    scheme: Option<&'a str>,
    userinfo: Option<&'a str>,
    host: Option<&'a str>,
    port: Option<&'a str>,
    path: &'a str,
    query: Option<&'a str>,
    fragment: Option<&'a str>,
}

impl Uri<'_> {
    /// `URI::Generic#to_s` after `scheme=`, less the scheme: `@port` is
    /// `port.to_i` (none for an empty one) and a generic URI has no default
    /// port to drop.
    fn to_s_without_scheme(&self) -> String {
        let mut s = String::from("//");
        // `set_userinfo("")` splits to no user at all
        if let Some(u) = self.userinfo.filter(|u| !u.is_empty()) {
            s.push_str(u);
            s.push('@');
        }
        s.push_str(self.host.unwrap_or(""));
        if let Some(p) = self.port.filter(|p| !p.is_empty()) {
            let digits = p.trim_start_matches('0');
            s.push(':');
            s.push_str(if digits.is_empty() { "0" } else { digits });
        }
        s.push_str(self.path);
        if let Some(q) = self.query {
            s.push('?');
            // `query=`: tabs and newlines dropped, the rest outside its set escaped
            for c in q.bytes().filter(|c| !matches!(c, b'\t' | b'\r' | b'\n')) {
                if matches!(c, b'!' | b'$'..=b'&' | b'('..=b';' | b'=' | b'?'..=b'_' | b'a'..=b'~') {
                    s.push(c as char);
                } else {
                    s.push_str(&format!("%{c:02X}"));
                }
            }
        }
        if let Some(f) = self.fragment {
            s.push('#');
            s.push_str(f);
        }
        s
    }
}

/// `URI.parse`, followed by appending a pair to `URI.decode_www_form`
/// and assigning the re-encoded query. Keep repeated keys and the fragment.
pub(crate) fn append_query_pair(raw: &str, name: &str, value: &str) -> Option<String> {
    let uri = split(raw)?;
    let mut query = form_urlencoded::Serializer::new(String::new());
    query.extend_pairs(form_urlencoded::parse(uri.query.unwrap_or_default().as_bytes()));
    query.append_pair(name, value);
    let mut out = raw.split(['?', '#']).next()?.to_owned();
    out.push('?');
    out.push_str(&query.finish());
    if let Some(fragment) = uri.fragment {
        out.push('#');
        out.push_str(fragment);
    }
    Some(out)
}

/// `Api::Html::Link.strip_host`: a link `URI.parse` reads as this host and
/// port becomes its `request_uri` (plus fragment); anything else, or one
/// that doesn't parse, stays as given.
pub(crate) fn strip_host(link: &str, host: &str, port: u16) -> String {
    let Some(uri) = link.is_ascii().then(|| split(link)).flatten() else {
        return link.to_string();
    };
    let scheme = uri.scheme.unwrap_or("").to_ascii_lowercase();
    let default_port = match scheme.as_str() {
        "http" | "ws" => 80,
        "https" | "wss" => 443,
        // other schemes have another default (or none) and no `request_uri`
        _ => return link.to_string(),
    };
    if uri.host != Some(host) {
        return link.to_string();
    }
    let given = match uri.port.filter(|p| !p.is_empty()) {
        None => default_port,
        Some(p) => match p.parse::<u32>() {
            Ok(n) => n,
            Err(_) => return link.to_string(),
        },
    };
    if given != u32::from(port) {
        return link.to_string();
    }
    let mut out = if uri.path.is_empty() { "/".to_string() } else { uri.path.to_string() };
    if let Some(q) = uri.query {
        out.push('?');
        out.push_str(q);
    }
    if let Some(f) = uri.fragment {
        out.push('#');
        out.push_str(f);
    }
    out
}

/// The components `URI.parse` gives a string, as `URI::Generic` keeps
/// them (`None` where it raises `URI::InvalidURIError`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Parsed {
    /// Downcased, as `URI::Generic#set_scheme` stores it.
    pub scheme: Option<String>,
    pub userinfo: Option<String>,
    pub host: Option<String>,
    pub port: Option<String>,
    /// `nil` for an opaque URI (`mailto:x`), and for `scheme:` alone.
    pub path: Option<String>,
    pub query: Option<String>,
    pub fragment: Option<String>,
}

pub(crate) fn parse(raw: &str) -> Option<Parsed> {
    let u = raw.is_ascii().then(|| split(raw)).flatten()?;
    // `split` keeps no path for an opaque URI; a `scheme:` alone reads the same
    let opaque = u.scheme.is_some() && u.host.is_none() && u.path.is_empty();
    Some(Parsed {
        scheme: u.scheme.map(str::to_ascii_lowercase),
        userinfo: u.userinfo.map(str::to_string),
        host: u.host.map(str::to_string),
        port: u.port.map(str::to_string),
        path: (!opaque).then(|| u.path.to_string()),
        query: u.query.map(str::to_string),
        fragment: u.fragment.map(str::to_string),
    })
}

/// `URI.parse` accepts relative references as well as absolute URLs.
pub(crate) fn valid_reference(raw: &str) -> bool {
    raw.is_ascii() && split(raw).is_some()
}

/// `RFC3986_URI.match(uri) || RFC3986_relative_ref.match(uri)`.
fn split(s: &str) -> Option<Uri<'_>> {
    absolute(s).or_else(|| relative(s))
}

fn absolute(s: &str) -> Option<Uri<'_>> {
    let b = s.as_bytes();
    if !b.first()?.is_ascii_alphabetic() {
        return None;
    }
    let end = 1 + run(&b[1..], |c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.'));
    if b.get(end) != Some(&b':') {
        return None;
    }
    let scheme = &s[..end];
    let rest = end + 1;
    // hier-part: "//" authority path-abempty | path-absolute | path-rootless | path-empty
    if s[rest..].starts_with("//") {
        let mut u = authority(s, rest + 2)?;
        u.scheme = Some(scheme);
        return Some(u);
    }
    let (path_end, opaque) = if b.get(rest) == Some(&b'/') {
        // path-absolute: "/" ((?!/) seg++)?
        (rest + 1 + segs(&b[rest + 1..]), false)
    } else {
        let n = segs(&b[rest..]);
        (rest + n, n > 0)
    };
    let (query, fragment) = tail(s, path_end)?;
    if opaque {
        return Some(Uri { scheme: Some(scheme), userinfo: None, host: None, port: None, path: "", query: None, fragment });
    }
    Some(Uri { scheme: Some(scheme), userinfo: None, host: None, port: None, path: &s[rest..path_end], query, fragment })
}

fn relative(s: &str) -> Option<Uri<'_>> {
    let b = s.as_bytes();
    if s.starts_with("//") {
        if let Some(u) = authority(s, 2) {
            return Some(u);
        }
    }
    let path_end = if b.first() == Some(&b'/') {
        // path-absolute: "/" seg*
        1 + segs(&b[1..])
    } else {
        // path-noscheme: seg-nc++ ("/" seg*)?, or path-empty
        let n = run_pct(b, |c| is_seg(c) && c != b':' && c != b'/');
        if n > 0 && b.get(n) == Some(&b'/') { n + segs(&b[n..]) } else { n }
    };
    let (query, fragment) = tail(s, path_end)?;
    Some(Uri { scheme: None, userinfo: None, host: None, port: None, path: &s[..path_end], query, fragment })
}

/// authority path-abempty and the tail, from `start` (just past "//").
fn authority(s: &str, start: usize) -> Option<Uri<'_>> {
    let b = s.as_bytes();
    let mut i = start;
    let ui = run_pct(&b[i..], is_userinfo);
    let userinfo = if b.get(i + ui) == Some(&b'@') {
        let u = &s[i..i + ui];
        i += ui + 1;
        Some(u)
    } else {
        None
    };
    let host_start = i;
    if b.get(i) == Some(&b'[') {
        let close = s[i..].find(']')? + i;
        let lit = &s[i + 1..close];
        if lit.starts_with(['v', 'V']) {
            return None; // IPvFuture: not modeled, and never a valid http host here
        }
        lit.parse::<std::net::Ipv6Addr>().ok()?;
        i = close + 1;
    } else {
        i += run_pct(&b[i..], is_reg_name);
    }
    let host = &s[host_start..i];
    let port = if b.get(i) == Some(&b':') {
        let n = run(&b[i + 1..], |c| c.is_ascii_digit());
        let p = &s[i + 1..i + 1 + n];
        i += 1 + n;
        Some(p)
    } else {
        None
    };
    let path_start = i;
    if b.get(i) == Some(&b'/') {
        i += 1 + segs(&b[i + 1..]);
    }
    let (query, fragment) = tail(s, i)?;
    Some(Uri { scheme: None, userinfo, host: Some(host), port, path: &s[path_start..i], query, fragment })
}

/// `(?:\?(?<query>[^#]*+))?(?:\#(?<fragment>...))?\z` from `i`.
fn tail(s: &str, mut i: usize) -> Option<(Option<&str>, Option<&str>)> {
    let b = s.as_bytes();
    let query = if b.get(i) == Some(&b'?') {
        let n = b[i + 1..].iter().take_while(|&&c| c != b'#').count();
        let q = &s[i + 1..i + 1 + n];
        // `query=` drops tabs and newlines, then raises "invalid percent
        // escape" on `%\H\H`
        let kept: Vec<u8> = q.bytes().filter(|c| !matches!(c, b'\t' | b'\r' | b'\n')).collect();
        if kept.windows(3).any(|w| w[0] == b'%' && !w[1].is_ascii_hexdigit() && !w[2].is_ascii_hexdigit()) {
            return None;
        }
        i += 1 + n;
        Some(q)
    } else {
        None
    };
    let fragment = if b.get(i) == Some(&b'#') {
        let n = run_pct(&b[i + 1..], |c| is_seg(c) || c == b'?');
        let f = &s[i + 1..i + 1 + n];
        i += 1 + n;
        Some(f)
    } else {
        None
    };
    (i == s.len()).then_some((query, fragment))
}

/// `[!$&-.0-9:;=@A-Z_a-z~/]`, `SEG`'s characters besides `%hh`.
fn is_seg(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b"!$&'()*+,-.:;=@_~/".contains(&c)
}

/// `[!$&-.0-9:;=A-Z_a-z~]`.
fn is_userinfo(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b"!$&'()*+,-.:;=_~".contains(&c)
}

/// `[!$&-.0-9;=A-Z_a-z~]`.
fn is_reg_name(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b"!$&'()*+,-.;=_~".contains(&c)
}

/// `seg*+`.
fn segs(b: &[u8]) -> usize {
    run_pct(b, is_seg)
}

fn run(b: &[u8], ok: impl Fn(u8) -> bool) -> usize {
    b.iter().take_while(|&&c| ok(c)).count()
}

/// `(?:%\h\h|[class])*+`.
fn run_pct(b: &[u8], ok: impl Fn(u8) -> bool) -> usize {
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            if b.len() > i + 2 && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit() {
                i += 3;
                continue;
            }
            break;
        }
        if !ok(b[i]) {
            break;
        }
        i += 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idna_hosts() {
        assert_eq!(ascii_host("bücher.例え.テスト").unwrap(), "xn--bcher-kva.xn--r8jz45g.xn--zckzah");
    }

    #[test]
    fn http_errors_and_unicode_paths() {
        assert_eq!(http_url("/relative").unwrap_err().0, "CanvasHttp::RelativeUriError");
        assert_eq!(http_url("ftp://example.org").unwrap_err().0, "ArgumentError");
        assert_eq!(http_url("not a url").unwrap_err().0, "URI::InvalidURIError");
        assert_eq!(http_url("http://example.org/é/").unwrap(), "http://example.org/%C3%A9");
        assert_eq!(http_url("https://münich.invalid").unwrap_err().0, "URI::InvalidURIError");
    }

    /// Captured from `CanvasHttp.validate_url` on the Rails test server
    /// (rust/scripts/helpers-misc/url_corpus.rb).
    const RUBY: &str = include_str!("../../../scripts/helpers-misc/url_expected.json");

    #[test]
    fn matches_ruby() {
        let cases: Vec<(String, String, String)> = serde_json::from_str(RUBY).unwrap();
        assert!(cases.len() > 60);
        for (raw, status, value) in cases {
            let got = validate_url(&raw);
            match status.as_str() {
                "ok" => assert_eq!(got, Checked::Valid(value), "{raw:?}"),
                _ => assert_eq!(got, Checked::Invalid, "{raw:?}"),
            }
        }
    }
}
