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
    /// A shape this port doesn't model (non-ASCII, `Addressable` encoding).
    Unported(&'static str),
}

/// `CanvasHttp.validate_url(value, allowed_schemes: %w[http https])`.
pub fn validate_url(raw: &str) -> Checked {
    check(raw, true)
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

fn check(raw: &str, http_only: bool) -> Checked {
    let allowed = |scheme: &str, host: Option<&str>| {
        (!http_only || matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https"))
            && host.is_some_and(|h| !ruby_strip(h).is_empty())
    };
    let value = ruby_strip(raw);
    if value.is_empty() {
        return Checked::Invalid;
    }
    if !value.is_ascii() {
        // `URI.parse` raises "URI must be ascii only"; Canvas re-encodes
        return Checked::Unported("validate_url non-ascii url");
    }
    let Some(uri) = split(value) else {
        return Checked::Invalid;
    };
    let value = match (uri.scheme, uri.host) {
        (Some(_), _) => value.to_string(),
        // `uri.scheme = "http"; value = uri.to_s`
        (None, Some(_)) => format!("http:{}", uri.to_s_without_scheme()),
        // `value = "http://#{value}"`, parsed again
        (None, None) => format!("http://{value}"),
    };
    let ok = match (uri.scheme, uri.host) {
        (None, None) => split(&value).is_some_and(|u| allowed(u.scheme.unwrap_or(""), u.host)),
        (scheme, host) => allowed(scheme.unwrap_or("http"), host),
    };
    if ok { Checked::Valid(value) } else { Checked::Invalid }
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
                "ok" if !raw.is_ascii() => assert!(matches!(got, Checked::Unported(_)), "{raw:?}"),
                "ok" => assert_eq!(got, Checked::Valid(value), "{raw:?}"),
                _ => assert_eq!(got, Checked::Invalid, "{raw:?}"),
            }
        }
    }
}
