//! The parts of the net-ldap gem (0.20) that `AuthenticationProvider::LDAP`
//! uses: `Net::LDAP#bind`, `#search` and `#bind_as` with simple
//! authentication, over plain TCP, `simple_tls` or `start_tls`, and
//! `Net::LDAP::Filter.construct`. Errors carry the Ruby class family and the
//! message Ruby shows, because callers rescue by class and print messages.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use tokio_rustls::rustls::{self, ClientConfig, DigitallySignedStruct, SignatureScheme};

/// The Ruby exception families the callers tell apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrKind {
    /// `Net::LDAP::Error` and its subclasses.
    NetLdap,
    /// `Errno::ECONNREFUSED`, which `Net::LDAP::ConnectionError.new` re-raises.
    ConnRefused,
    /// Other `SystemCallError`s raised after the connection opened.
    Errno,
    /// `OpenSSL::SSL::SSLError` raised after the handshake.
    Ssl,
    ArgumentError,
    NoMethodError,
    RuntimeError,
}

#[derive(Debug, Clone)]
pub struct RubyErr {
    pub kind: ErrKind,
    pub message: String,
}

impl RubyErr {
    fn new(kind: ErrKind, message: impl Into<String>) -> Self {
        Self { kind, message: message.into() }
    }
    fn ldap(message: impl Into<String>) -> Self {
        Self::new(ErrKind::NetLdap, message)
    }
    pub fn is_net_ldap(&self) -> bool {
        self.kind == ErrKind::NetLdap
    }
    /// The Ruby class name, for the 500 page and error report.
    pub fn class_name(&self) -> &'static str {
        match self.kind {
            ErrKind::NetLdap => "Net::LDAP::Error",
            ErrKind::ConnRefused => "Errno::ECONNREFUSED",
            ErrKind::Errno => "SystemCallError",
            ErrKind::Ssl => "OpenSSL::SSL::SSLError",
            ErrKind::ArgumentError => "ArgumentError",
            ErrKind::NoMethodError => "NoMethodError",
            ErrKind::RuntimeError => "RuntimeError",
        }
    }
}

/// `Net::LDAP.result2string`.
pub fn result2string(code: i64) -> String {
    let s = match code {
        0 => "Success",
        1 => "Operations Error",
        2 => "Protocol Error",
        3 => "Time Limit Exceeded",
        4 => "Size Limit Exceeded",
        5 => "False Comparison",
        6 => "True Comparison",
        7 => "Auth Method Not Supported",
        8 => "Stronger Auth Needed",
        10 => "Referral",
        11 => "Admin Limit Exceeded",
        12 => "Unavailable critical extension",
        13 => "Confidentiality Required",
        14 => "saslBindInProgress",
        16 => "No Such Attribute",
        17 => "Undefined Attribute Type",
        18 => "Inappropriate Matching",
        19 => "Constraint Violation",
        20 => "Attribute or Value Exists",
        21 => "Invalide Attribute Syntax",
        32 => "No Such Object",
        33 => "Alias Problem",
        34 => "Invalid DN Syntax",
        36 => "Alias Dereferencing Problem",
        48 => "Inappropriate Authentication",
        49 => "Invalid Credentials",
        50 => "Insufficient Access Rights",
        51 => "Busy",
        52 => "Unavailable",
        53 => "Unwilling to perform",
        64 => "Naming Violation",
        65 => "Object Class Violation",
        66 => "Not Allowed On Non-Leaf",
        67 => "Not Allowed On RDN",
        68 => "Entry Already Exists",
        69 => "ObjectClass Modifications Prohibited",
        71 => "Affects Multiple DSAs",
        80 => "Other",
        _ => return format!("unknown result ({code})"),
    };
    s.to_string()
}

// ---------------------------------------------------------------- filters

/// `Net::LDAP::Filter`.
#[derive(Debug, Clone, PartialEq)]
pub enum Filter {
    Eq(String, String),
    Ne(String, String),
    Ge(String, String),
    Le(String, String),
    Ex(String, String),
    And(Box<Filter>, Box<Filter>),
    Or(Box<Filter>, Box<Filter>),
    Not(Box<Filter>),
}

/// `Net::LDAP::Filter::FilterParser`, a `StringScanner` over the string:
/// scans that match advance even when the expression later fails.
struct Scanner<'a> {
    s: &'a str,
    pos: usize,
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c' | '\x0b')
}

impl Scanner<'_> {
    fn rest(&self) -> &str {
        &self.s[self.pos..]
    }
    fn spaces(&mut self) {
        let n = self.rest().len() - self.rest().trim_start_matches(is_space).len();
        self.pos += n;
    }
    /// `scan(/\s*X\s*/)` for one punctuation character.
    fn punct(&mut self, ch: char) -> bool {
        let start = self.pos;
        self.spaces();
        if self.rest().starts_with(ch) {
            self.pos += ch.len_utf8();
            self.spaces();
            true
        } else {
            self.pos = start;
            false
        }
    }
    /// `scan(/[-\w:.;]*[\w]/)`
    fn token(&mut self) -> Option<String> {
        let rest = self.rest();
        let run = rest.find(|c: char| !(is_word(c) || matches!(c, '-' | ':' | '.' | ';'))).unwrap_or(rest.len());
        let end = rest[..run].rfind(is_word)? + 1;
        let tok = rest[..end].to_string();
        self.pos += end;
        Some(tok)
    }
    /// `scan(/<=|>=|!=|:=|=/)`
    fn op(&mut self) -> Option<&'static str> {
        for op in ["<=", ">=", "!=", ":=", "="] {
            if self.rest().starts_with(op) {
                self.pos += op.len();
                return Some(op);
            }
        }
        None
    }
    /// The value pattern: allowed punctuation, word and space characters,
    /// any non-ASCII character, or a backslash and two hex digits.
    fn value(&mut self) -> Option<String> {
        let rest = self.rest();
        let bytes = rest.as_bytes();
        let mut i = 0;
        while i < rest.len() {
            let c = rest[i..].chars().next().unwrap_or('\0');
            if is_word(c) || is_space(c) || !c.is_ascii() || "-[]{}*.+/:@=,#$%&!'^~".contains(c) {
                i += c.len_utf8();
            } else if c == '\\'
                && bytes.get(i + 1).is_some_and(u8::is_ascii_hexdigit)
                && bytes.get(i + 2).is_some_and(u8::is_ascii_hexdigit)
            {
                i += 3;
            } else {
                break;
            }
        }
        if i == 0 {
            return None;
        }
        let value = rest[..i].to_string();
        self.pos += i;
        Some(value)
    }
}

/// Ruby's `String#strip`: whitespace and NUL at both ends.
fn ruby_strip(s: &str) -> &str {
    s.trim_matches(|c: char| is_space(c) || c == '\0')
}

impl Filter {
    /// `Net::LDAP::Filter.construct`, raising `FilterSyntaxInvalidError`.
    pub fn construct(s: &str) -> Result<Filter, RubyErr> {
        let mut sc = Scanner { s, pos: 0 };
        let f = Self::parse_filter_branch(&mut sc).or_else(|| Self::parse_paren_expression(&mut sc));
        f.ok_or_else(|| RubyErr::ldap("Invalid filter syntax."))
    }

    fn parse_branches(sc: &mut Scanner) -> Vec<Filter> {
        let mut out = Vec::new();
        while let Some(b) = Self::parse_paren_expression(sc) {
            out.push(b);
        }
        out
    }

    fn merge_branches(sc: &mut Scanner, and: bool) -> Option<Filter> {
        let mut it = Self::parse_branches(sc).into_iter();
        let mut f = it.next()?;
        for b in it {
            f = if and { Filter::And(Box::new(f), Box::new(b)) } else { Filter::Or(Box::new(f), Box::new(b)) };
        }
        Some(f)
    }

    fn parse_paren_expression(sc: &mut Scanner) -> Option<Filter> {
        if !sc.punct('(') {
            return None;
        }
        let expr = if sc.punct('&') {
            Self::merge_branches(sc, true)
        } else if sc.punct('|') {
            Self::merge_branches(sc, false)
        } else if sc.punct('!') {
            Self::parse_paren_expression(sc).map(|b| Filter::Not(Box::new(b)))
        } else {
            Self::parse_filter_branch(sc)
        };
        let expr = expr?;
        sc.punct(')').then_some(expr)
    }

    fn parse_filter_branch(sc: &mut Scanner) -> Option<Filter> {
        sc.spaces();
        let token = sc.token()?;
        sc.spaces();
        let op = sc.op()?;
        sc.spaces();
        let value = sc.value()?;
        let value = ruby_strip(&value).to_string();
        Some(match op {
            "=" => Filter::Eq(token, value),
            "!=" => Filter::Ne(token, value),
            "<=" => Filter::Le(token, value),
            ">=" => Filter::Ge(token, value),
            _ => Filter::Ex(token, value),
        })
    }

    /// `objectClass=*`, `Net::LDAP#search`'s default.
    pub fn present_object_class() -> Filter {
        Filter::Eq("objectClass".into(), "*".into())
    }

    fn coalesce(&self, and: bool) -> Vec<&Filter> {
        match (self, and) {
            (Filter::And(l, r), true) | (Filter::Or(l, r), false) => {
                let mut v = l.coalesce(and);
                v.extend(r.coalesce(and));
                v
            }
            _ => vec![self],
        }
    }

    /// `Filter#to_ber`; `:ex` with a bad attribute raises `BadAttributeError`.
    pub fn to_ber(&self) -> Result<Vec<u8>, RubyErr> {
        Ok(match self {
            Filter::Eq(attr, val) => {
                if val == "*" {
                    tlv(0x87, attr.as_bytes())
                } else if val.contains('*') {
                    let mut ary: Vec<&str> = split_stars(val);
                    let mut seq = Vec::new();
                    let first = if ary.first().is_some_and(|s| s.is_empty()) {
                        ary.remove(0);
                        None
                    } else if ary.is_empty() {
                        None
                    } else {
                        Some(tlv(0x80, unescape(ary.remove(0)).as_bytes()))
                    };
                    let last = if ary.last().is_some_and(|s| s.is_empty()) {
                        ary.pop();
                        None
                    } else {
                        ary.pop().map(|l| tlv(0x82, unescape(l).as_bytes()))
                    };
                    if let Some(f) = first {
                        seq.extend(f);
                    }
                    for m in ary {
                        seq.extend(tlv(0x81, unescape(m).as_bytes()));
                    }
                    if let Some(l) = last {
                        seq.extend(l);
                    }
                    let mut body = octet(attr.as_bytes());
                    body.extend(tlv(0x30, &seq));
                    tlv(0xa4, &body)
                } else {
                    pair(0xa3, attr, &unescape(val))
                }
            }
            Filter::Ge(attr, val) => pair(0xa5, attr, &unescape(val)),
            Filter::Le(attr, val) => pair(0xa6, attr, &unescape(val)),
            Filter::Ne(attr, val) => tlv(0xa2, &Filter::Eq(attr.clone(), val.clone()).to_ber()?),
            Filter::Not(inner) => tlv(0xa2, &inner.to_ber()?),
            Filter::And(..) | Filter::Or(..) => {
                let and = matches!(self, Filter::And(..));
                let mut body = Vec::new();
                for f in self.coalesce(and) {
                    body.extend(f.to_ber()?);
                }
                tlv(if and { 0xa0 } else { 0xa1 }, &body)
            }
            Filter::Ex(attr, val) => {
                let (ty, dn, rule) = ex_attribute(attr).ok_or_else(|| RubyErr::ldap(format!("Bad attribute {attr}")))?;
                let mut body = Vec::new();
                if !rule.is_empty() {
                    body.extend(tlv(0x81, rule.as_bytes()));
                }
                if !ty.is_empty() {
                    body.extend(tlv(0x82, ty.as_bytes()));
                }
                body.extend(tlv(0x83, unescape(val).as_bytes()));
                if dn {
                    body.extend(tlv(0x84, b"1"));
                }
                tlv(0xa9, &body)
            }
        })
    }
}

/// `str.split(/[*]+/, -1)`
fn split_stars(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = s;
    loop {
        match rest.find('*') {
            Some(i) => {
                out.push(&rest[..i]);
                rest = rest[i..].trim_start_matches('*');
            }
            None => {
                out.push(rest);
                return out;
            }
        }
    }
}

/// `/^([-;\w]*)(:dn)?(:(\w+|[.\w]+))?$/`: (type, dn, matching rule).
fn ex_attribute(attr: &str) -> Option<(String, bool, String)> {
    let ty_end = attr.find(|c: char| !(is_word(c) || c == '-' || c == ';')).unwrap_or(attr.len());
    let (ty, mut rest) = attr.split_at(ty_end);
    let mut dn = false;
    let mut rule = String::new();
    // the regex backtracks `(:dn)?` when `:dn` is really the rule `dn...`
    let try_rule = |r: &str| -> Option<String> {
        let r = r.strip_prefix(':')?;
        (!r.is_empty() && r.chars().all(|c| is_word(c) || c == '.')).then(|| r.to_string())
    };
    if rest.is_empty() {
        return Some((ty.into(), false, rule));
    }
    if let Some(after) = rest.strip_prefix(":dn") {
        if after.is_empty() {
            return Some((ty.into(), true, rule));
        }
        if let Some(r) = try_rule(after) {
            dn = true;
            rule = r;
            rest = "";
        }
    }
    if !rest.is_empty() {
        rule = try_rule(rest)?;
    }
    Some((ty.into(), dn, rule))
}

/// `Filter#unescape`: `\XX` becomes the character with that code point.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < s.len() {
        if b[i] == b'\\' && b.get(i + 1).is_some_and(u8::is_ascii_hexdigit) && b.get(i + 2).is_some_and(u8::is_ascii_hexdigit) {
            let v = u32::from_str_radix(&s[i + 1..i + 3], 16).unwrap_or(0);
            out.push(char::from_u32(v).unwrap_or('\u{fffd}'));
            i += 3;
        } else {
            let c = s[i..].chars().next().unwrap_or('\0');
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

/// `AuthenticationProvider::LDAP#sanitized_ldap_login`
pub fn sanitized_login(login: &str) -> String {
    let mut out = String::with_capacity(login.len());
    for c in login.chars() {
        match c {
            '\\' => out.push_str("\\5c"),
            '*' => out.push_str("\\2a"),
            '(' => out.push_str("\\28"),
            ')' => out.push_str("\\29"),
            '\0' => out.push_str("\\00"),
            c => out.push(c),
        }
    }
    out
}

// -------------------------------------------------------------------- BER

fn len_bytes(len: usize, out: &mut Vec<u8>) {
    if len < 0x80 {
        out.push(len as u8);
    } else {
        let bytes = len.to_be_bytes();
        let skip = bytes.iter().take_while(|b| **b == 0).count();
        out.push(0x80 | (bytes.len() - skip) as u8);
        out.extend_from_slice(&bytes[skip..]);
    }
}

fn tlv(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 6);
    out.push(tag);
    len_bytes(body.len(), &mut out);
    out.extend_from_slice(body);
    out
}

fn octet(s: &[u8]) -> Vec<u8> {
    tlv(0x04, s)
}

fn pair(tag: u8, attr: &str, val: &str) -> Vec<u8> {
    let mut body = octet(attr.as_bytes());
    body.extend(octet(val.as_bytes()));
    tlv(tag, &body)
}

fn int(v: i64) -> Vec<u8> {
    let bytes = v.to_be_bytes();
    let mut i = 0;
    while i < 7 && ((bytes[i] == 0 && bytes[i + 1] & 0x80 == 0) || (bytes[i] == 0xff && bytes[i + 1] & 0x80 != 0)) {
        i += 1;
    }
    tlv(0x02, &bytes[i..])
}

/// One parsed TLV: (tag, contents, rest).
pub(crate) fn parse_tlv(buf: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let tag = *buf.first()?;
    let first = *buf.get(1)?;
    let (len, off) = if first < 0x80 {
        (first as usize, 2)
    } else {
        let n = (first & 0x7f) as usize;
        if n == 0 || n > 8 || buf.len() < 2 + n {
            return None;
        }
        let mut len = 0usize;
        for b in &buf[2..2 + n] {
            len = len.checked_mul(256)?.checked_add(*b as usize)?;
        }
        (len, 2 + n)
    };
    let end = off.checked_add(len)?;
    (buf.len() >= end).then(|| (tag, &buf[off..end], &buf[end..]))
}

fn parse_int(b: &[u8]) -> i64 {
    let mut v: i64 = if b.first().is_some_and(|x| x & 0x80 != 0) { -1 } else { 0 };
    for x in b {
        v = (v << 8) | i64::from(*x);
    }
    v
}

// ------------------------------------------------------------- connection

trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

/// One LDAP message read off the wire.
struct Pdu {
    id: i64,
    app_tag: u8,
    body: Vec<u8>,
}

impl Pdu {
    /// `[resultCode, matchedDN, errorMessage]`
    fn result_code(&self) -> i64 {
        parse_tlv(&self.body).map_or(0, |(_, c, _)| parse_int(c))
    }
}

struct Connection {
    io: Box<dyn Stream>,
    msgid: i64,
    queue: Vec<Pdu>,
}

/// The TLS settings `ldap_connection` passes as `encryption:`.
#[derive(Clone, Debug)]
pub struct Encryption {
    pub start_tls: bool,
    /// `tls_options` verify (`DEFAULT_PARAMS`) or `VERIFY_NONE`.
    pub verify: bool,
    /// The provider's `internal_ca`, added to the default store.
    pub internal_ca: Option<Vec<u8>>,
    /// `tls_options[:ssl_version]` from `requested_authn_context`.
    pub ssl_version: Option<String>,
}

/// A `Net::LDAP` object as `ldap_connection` configures it.
#[derive(Clone, Debug)]
pub struct Ldap {
    pub host: Option<String>,
    pub port: Option<i32>,
    pub base: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub encryption: Option<Encryption>,
}

/// An entry from a search: `Net::LDAP::Entry`, names downcased.
#[derive(Clone, Debug, Default)]
pub struct Entry {
    pub dn: String,
    pub attrs: Vec<(String, Vec<String>)>,
}

impl Entry {
    /// `entry[name]`: the values, or empty.
    pub fn get(&self, name: &str) -> Vec<String> {
        let mut key = name.to_lowercase();
        if key.ends_with('=') {
            key.pop();
        }
        if key == "dn" {
            return vec![self.dn.clone()];
        }
        self.attrs.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone()).unwrap_or_default()
    }
}

/// `@result` after an operation, read through `get_operation_result`.
#[derive(Debug, Clone, Copy)]
pub struct OpResult {
    pub code: i64,
}

impl OpResult {
    pub fn error_text(&self) -> String {
        format!("Error {}: {}", self.code, result2string(self.code))
    }
}

/// `Errno::ETIMEDOUT`'s message, as `Socket.tcp` and `wrap_with_ssl` raise it.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

fn errno_text(e: &std::io::Error) -> String {
    let text = match e.raw_os_error() {
        Some(libc::ECONNREFUSED) => "Connection refused",
        Some(libc::EHOSTUNREACH) => "No route to host",
        Some(libc::ENETUNREACH) => "Network is unreachable",
        Some(libc::ETIMEDOUT) => "Connection timed out",
        Some(libc::ECONNRESET) => "Connection reset by peer",
        Some(libc::EPIPE) => "Broken pipe",
        Some(libc::EADDRNOTAVAIL) => "Cannot assign requested address",
        Some(libc::ENETDOWN) => "Network is down",
        Some(libc::EHOSTDOWN) => "Host is down",
        Some(libc::EACCES) => "Permission denied",
        Some(libc::EINVAL) => "Invalid argument",
        Some(n) => return format!("Unknown error {n}"),
        None => return e.to_string(),
    };
    text.to_string()
}

fn show_addr(a: &SocketAddr) -> String {
    match a {
        SocketAddr::V4(v) => format!("{}:{}", v.ip(), v.port()),
        SocketAddr::V6(v) => format!("[{}]:{}", v.ip(), v.port()),
    }
}

impl Ldap {
    /// `Net::LDAP#new_connection`: `Socket.tcp`, then the encryption setup.
    /// Setup failures become `Net::LDAP::Error` with the cause's message,
    /// except `ECONNREFUSED`, which is raised as is.
    async fn connect(&self) -> Result<Connection, RubyErr> {
        let port = self.port.map_or(0, |p| (p as u32 & 0xffff) as u16);
        let addrs: Vec<SocketAddr> = match self.host.as_deref() {
            None => vec![SocketAddr::from(([127, 0, 0, 1], port))],
            Some(h) => match h.parse::<IpAddr>() {
                Ok(ip) => vec![SocketAddr::new(ip, port)],
                Err(_) => match tokio::net::lookup_host((h, port)).await {
                    Ok(a) => a.collect(),
                    Err(_) => vec![],
                },
            },
        };
        if addrs.is_empty() {
            return Err(RubyErr::ldap("getaddrinfo: Name or service not known"));
        }
        let mut last: Option<RubyErr> = None;
        let mut sock = None;
        for addr in &addrs {
            match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(addr)).await {
                Ok(Ok(s)) => {
                    sock = Some((s, *addr));
                    break;
                }
                Ok(Err(e)) => {
                    let msg = format!("{} - connect(2) for {}", errno_text(&e), show_addr(addr));
                    let kind = if e.raw_os_error() == Some(libc::ECONNREFUSED) { ErrKind::ConnRefused } else { ErrKind::NetLdap };
                    last = Some(RubyErr::new(kind, msg));
                }
                Err(_) => last = Some(RubyErr::ldap("Connection timed out - user specified timeout")),
            }
        }
        let Some((sock, peer)) = sock else {
            return Err(last.unwrap_or_else(|| RubyErr::ldap("getaddrinfo: Name or service not known")));
        };
        let mut conn = Connection { io: Box::new(sock), msgid: 0, queue: Vec::new() };
        let Some(enc) = &self.encryption else { return Ok(conn) };
        if enc.start_tls {
            let id = conn.next_msgid();
            // ExtendedRequest [requestName [0] "1.3.6.1.4.1.1466.20037"]
            let req = tlv(0x77, &tlv(0x80, b"1.3.6.1.4.1.1466.20037"));
            conn.write(id, &req).await?;
            let pdu = conn.queued_read(id).await?;
            match pdu {
                Some(p) if p.app_tag == 24 => {
                    let rc = p.result_code();
                    if rc != 0 {
                        return Err(RubyErr::ldap(format!("start_tls failed: {rc}")));
                    }
                }
                _ => return Err(RubyErr::ldap("no start_tls result")),
            }
        }
        let host = self.host.clone().unwrap_or_else(|| "127.0.0.1".into());
        conn.io = wrap_with_ssl(conn.io, enc, &host, peer).await?;
        Ok(conn)
    }

    /// `Net::LDAP#bind`: true when the result code is 0.
    pub async fn bind(&self) -> Result<(bool, OpResult), RubyErr> {
        let mut conn = self.connect().await?;
        let pdu = conn.bind(self.username.as_deref(), self.password.as_deref()).await?;
        let r = OpResult { code: pdu.result_code() };
        Ok((r.code == 0, r))
    }

    /// `ldap.search { |s| break s }` with the default filter: the first
    /// entry, `Ok(None)` for none, or the failed result (`nil`).
    pub async fn search_first(&self) -> Result<Result<Option<Entry>, OpResult>, RubyErr> {
        let mut conn = self.connect().await?;
        let bind = conn.bind(self.username.as_deref(), self.password.as_deref()).await?;
        let code = bind.result_code();
        if code != 0 {
            return Ok(Err(OpResult { code }));
        }
        let base = self.base.as_deref().ok_or_else(|| RubyErr::new(ErrKind::ArgumentError, "search base is required"))?;
        let (first, code) = conn.search(base, &Filter::present_object_class(), true).await?;
        if !first.is_empty() {
            return Ok(Ok(first.into_iter().next()));
        }
        if [0, 3, 4].contains(&code) { Ok(Ok(None)) } else { Ok(Err(OpResult { code })) }
    }

    /// `Net::LDAP#bind_as(base: ldap.base, filter:, password:)`: the first
    /// entry when it rebinds with `password`.
    pub async fn bind_as(&self, filter: &str, password: &str) -> Result<Option<Entry>, RubyErr> {
        let mut conn = self.connect().await?;
        // `open` binds and ignores the result
        conn.bind(self.username.as_deref(), self.password.as_deref()).await?;
        let base = self.base.as_deref().ok_or_else(|| RubyErr::new(ErrKind::ArgumentError, "search base is required"))?;
        let filter = Filter::construct(filter)?;
        let (entries, code) = conn.search(base, &filter, false).await?;
        if ![0, 3, 4].contains(&code) {
            return Ok(None);
        }
        let Some(first) = entries.into_iter().next() else { return Ok(None) };
        let pdu = conn.bind(Some(&first.dn), Some(password)).await?;
        Ok((pdu.result_code() == 0).then_some(first))
    }
}

impl Connection {
    fn next_msgid(&mut self) -> i64 {
        self.msgid += 1;
        self.msgid
    }

    async fn write(&mut self, id: i64, request: &[u8]) -> Result<(), RubyErr> {
        let mut body = int(id);
        body.extend_from_slice(request);
        let packet = tlv(0x30, &body);
        self.io.write_all(&packet).await.map_err(io_err)?;
        self.io.flush().await.map_err(io_err)
    }

    /// `read_ber`: one message, or `None` at end of stream.
    async fn read(&mut self) -> Result<Option<Pdu>, RubyErr> {
        let mut first = [0u8; 2];
        match self.io.read_exact(&mut first).await {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(e) => return Err(io_err(e)),
        }
        let len = if first[1] < 0x80 {
            first[1] as usize
        } else {
            let n = (first[1] & 0x7f) as usize;
            if n == 0 || n > 8 {
                return Err(RubyErr::ldap("BER object length too long"));
            }
            let mut lb = vec![0u8; n];
            self.io.read_exact(&mut lb).await.map_err(io_err)?;
            lb.iter().fold(0usize, |a, b| a.saturating_mul(256).saturating_add(*b as usize))
        };
        if len > 64 * 1024 * 1024 {
            return Err(RubyErr::ldap("BER object length too long"));
        }
        let mut body = vec![0u8; len];
        match self.io.read_exact(&mut body).await {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(e) => return Err(io_err(e)),
        }
        let (_, id, rest) = parse_tlv(&body).ok_or_else(|| RubyErr::ldap("Invalid PDU"))?;
        let id = parse_int(id);
        let (tag, op, _) = parse_tlv(rest).ok_or_else(|| RubyErr::ldap("Invalid PDU"))?;
        Ok(Some(Pdu { id, app_tag: tag & 0x1f, body: op.to_vec() }))
    }

    async fn queued_read(&mut self, id: i64) -> Result<Option<Pdu>, RubyErr> {
        if let Some(i) = self.queue.iter().position(|p| p.id == id) {
            return Ok(Some(self.queue.remove(i)));
        }
        while let Some(p) = self.read().await? {
            if p.id == id {
                return Ok(Some(p));
            }
            self.queue.push(p);
        }
        Ok(None)
    }

    /// `AuthAdapter::Simple#bind`
    async fn bind(&mut self, user: Option<&str>, password: Option<&str>) -> Result<Pdu, RubyErr> {
        let (Some(user), Some(password)) = (user, password) else {
            return Err(RubyErr::ldap("Invalid binding information"));
        };
        let id = self.next_msgid();
        let mut body = int(3);
        body.extend(octet(user.as_bytes()));
        body.extend(tlv(0x80, password.as_bytes()));
        self.write(id, &tlv(0x60, &body)).await?;
        match self.queued_read(id).await? {
            Some(p) if p.app_tag == 1 => Ok(p),
            _ => Err(RubyErr::ldap("no bind result")),
        }
    }

    /// `Connection#search` over the whole subtree. With `first_only` it
    /// stops at the first entry, as `break` in the caller's block does.
    async fn search(&mut self, base: &str, filter: &Filter, first_only: bool) -> Result<(Vec<Entry>, i64), RubyErr> {
        let fber = filter.to_ber()?;
        let id = self.next_msgid();
        let mut body = octet(base.as_bytes());
        body.extend(tlv(0x0a, &[2])); // wholeSubtree
        body.extend(tlv(0x0a, &[0])); // neverDerefAliases
        body.extend(int(0));
        body.extend(int(0));
        body.extend(tlv(0x01, &[0]));
        body.extend(fber);
        body.extend(tlv(0x30, &[]));
        self.write(id, &tlv(0x63, &body)).await?;
        let mut entries = Vec::new();
        loop {
            let Some(p) = self.queued_read(id).await? else {
                return Err(RubyErr::ldap("response missing"));
            };
            match p.app_tag {
                4 => {
                    entries.push(parse_entry(&p.body));
                    if first_only {
                        return Ok((entries, 0));
                    }
                }
                19 => {}
                5 => return Ok((entries, p.result_code())),
                t => return Err(RubyErr::ldap(format!("invalid response-type in search: {t}"))),
            }
        }
    }
}

fn parse_entry(body: &[u8]) -> Entry {
    let mut e = Entry::default();
    let Some((_, dn, rest)) = parse_tlv(body) else { return e };
    e.dn = String::from_utf8_lossy(dn).into_owned();
    let Some((_, mut attrs, _)) = parse_tlv(rest) else { return e };
    while let Some((_, attr, next)) = parse_tlv(attrs) {
        attrs = next;
        let Some((_, name, vals)) = parse_tlv(attr) else { continue };
        let mut values = Vec::new();
        if let Some((_, mut set, _)) = parse_tlv(vals) {
            while let Some((_, v, n)) = parse_tlv(set) {
                values.push(String::from_utf8_lossy(v).into_owned());
                set = n;
            }
        }
        let mut key = String::from_utf8_lossy(name).to_lowercase();
        if key.ends_with('=') {
            key.pop();
        }
        // `Entry#[]=` replaces an earlier value under the same name
        if let Some(slot) = e.attrs.iter_mut().find(|(k, _)| *k == key) {
            slot.1 = values;
        } else {
            e.attrs.push((key, values));
        }
    }
    e
}

fn io_err(e: std::io::Error) -> RubyErr {
    if e.kind() == std::io::ErrorKind::InvalidData {
        return RubyErr::new(ErrKind::Ssl, e.to_string());
    }
    RubyErr::new(ErrKind::Errno, errno_text(&e))
}

// -------------------------------------------------------------------- TLS

/// The CA bundle OpenSSL's default paths load in the Rails image.
fn default_roots() -> Vec<Vec<u8>> {
    std::fs::read_to_string("/etc/ssl/certs/ca-certificates.crt").map(|s| pem_certs(&s)).unwrap_or_default()
}

fn pem_certs(s: &str) -> Vec<Vec<u8>> {
    use base64::Engine;
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(i) = rest.find("-----BEGIN CERTIFICATE-----") {
        let after = &rest[i + 27..];
        let Some(j) = after.find("-----END CERTIFICATE-----") else { break };
        let b64: String = after[..j].chars().filter(|c| !c.is_whitespace()).collect();
        if let Ok(der) = base64::engine::general_purpose::STANDARD.decode(b64) {
            out.push(der);
        }
        rest = &after[j..];
    }
    out
}

/// `OpenSSL::X509::Certificate.new(text)`: DER, or the first PEM block.
pub fn parse_certificate(text: &[u8]) -> Result<Vec<u8>, String> {
    if cert_fields(text).is_some() {
        return Ok(text.to_vec());
    }
    let s = String::from_utf8_lossy(text);
    let begin = ["-----BEGIN CERTIFICATE-----", "-----BEGIN X509 CERTIFICATE-----", "-----BEGIN TRUSTED CERTIFICATE-----"]
        .iter()
        .find_map(|m| s.find(m).map(|i| (i, m.len())));
    let Some((i, n)) = begin else {
        return Err("PEM_read_bio_X509: no start line (Expecting: CERTIFICATE)".into());
    };
    let after = &s[i + n..];
    let Some(j) = after.find("-----END") else {
        return Err("PEM_read_bio_X509: bad end line".into());
    };
    use base64::Engine;
    let b64: String = after[..j].chars().filter(|c| !c.is_whitespace()).collect();
    let der = base64::engine::general_purpose::STANDARD.decode(b64).map_err(|_| "PEM_read_bio_X509: bad base64 decode".to_string())?;
    if cert_fields(&der).is_none() {
        return Err("PEM_read_bio_X509: nested asn1 error".into());
    }
    Ok(der)
}

/// The TBSCertificate fields this file reads.
pub struct CertFields<'a> {
    pub issuer: &'a [u8],
    pub subject: &'a [u8],
    pub not_before: Option<chrono::NaiveDateTime>,
    pub not_after: Option<chrono::NaiveDateTime>,
    /// `basicConstraints` marked critical with `cA` true.
    pub critical_ca: bool,
}

fn asn1_time(tag: u8, b: &[u8]) -> Option<chrono::NaiveDateTime> {
    let s = std::str::from_utf8(b).ok()?.trim_end_matches('Z');
    let full = if tag == 0x17 {
        let yy: i32 = s.get(0..2)?.parse().ok()?;
        format!("{}{}", if yy >= 50 { 19 } else { 20 }, s)
    } else {
        s.to_string()
    };
    chrono::NaiveDateTime::parse_from_str(full.get(0..14)?, "%Y%m%d%H%M%S").ok()
}

pub fn cert_fields(der: &[u8]) -> Option<CertFields<'_>> {
    let (t, cert, rest) = parse_tlv(der)?;
    if t != 0x30 || !rest.is_empty() {
        return None;
    }
    let (t, tbs, _) = parse_tlv(cert)?;
    if t != 0x30 {
        return None;
    }
    let mut f = tbs;
    let (t, _, r) = parse_tlv(f)?;
    if t == 0xa0 {
        f = r;
        let (_, _, r) = parse_tlv(f)?; // serial
        f = r;
    } else {
        f = r; // that was the serial
    }
    let (_, _, r) = parse_tlv(f)?; // signature algorithm
    let (_, issuer_c, r2) = parse_tlv(r)?;
    let issuer = &r[..r.len() - r2.len()];
    let _ = issuer_c;
    let (_, validity, r3) = parse_tlv(r2)?;
    let (_, subj_c, r4) = parse_tlv(r3)?;
    let subject = &r3[..r3.len() - r4.len()];
    let _ = subj_c;
    let (t1, nb, vrest) = parse_tlv(validity)?;
    let (t2, na, _) = parse_tlv(vrest)?;
    let mut critical_ca = false;
    let mut rest = r4;
    while let Some((t, body, next)) = parse_tlv(rest) {
        rest = next;
        if t != 0xa3 {
            continue;
        }
        let (_, mut exts, _) = parse_tlv(body)?;
        while let Some((_, ext, n)) = parse_tlv(exts) {
            exts = n;
            let (_, oid, er) = parse_tlv(ext)?;
            // 2.5.29.19 basicConstraints
            if oid != [0x55, 0x1d, 0x13] {
                continue;
            }
            let (t, v, er2) = parse_tlv(er)?;
            let (critical, value) = if t == 0x01 { (v.first().is_some_and(|b| *b != 0), parse_tlv(er2)?.1) } else { (false, v) };
            let (_, seq, _) = parse_tlv(value)?;
            let ca = parse_tlv(seq).is_some_and(|(t, v, _)| t == 0x01 && v.first().is_some_and(|b| *b != 0));
            critical_ca = critical && ca;
        }
    }
    Some(CertFields {
        issuer,
        subject,
        not_before: asn1_time(t1, nb),
        not_after: asn1_time(t2, na),
        critical_ca,
    })
}

/// OpenSSL's verify error text for an untrusted chain.
fn untrusted_reason(end_entity: &CertificateDer<'_>, intermediates: &[CertificateDer<'_>]) -> &'static str {
    let Some(leaf) = cert_fields(end_entity.as_ref()) else { return "unable to get local issuer certificate" };
    if leaf.issuer == leaf.subject {
        return "self-signed certificate";
    }
    let mut cur_issuer = leaf.issuer.to_vec();
    for _ in 0..intermediates.len() {
        let Some(next) = intermediates.iter().filter_map(|c| cert_fields(c.as_ref())).find(|c| c.subject == cur_issuer.as_slice()) else {
            break;
        };
        if next.issuer == next.subject {
            return "self-signed certificate in certificate chain";
        }
        cur_issuer = next.issuer.to_vec();
    }
    "unable to get local issuer certificate"
}

#[derive(Debug)]
struct Verifier {
    provider: Arc<rustls::crypto::CryptoProvider>,
    inner: Option<Arc<dyn ServerCertVerifier>>,
    verify: bool,
}

const VERIFY_FAILED: &str = "certificate verify failed";

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if !self.verify {
            return Ok(ServerCertVerified::assertion());
        }
        let fail = |why: &str| Err(rustls::Error::General(format!("{VERIFY_FAILED} ({why})")));
        let Some(inner) = &self.inner else { return fail(untrusted_reason(end_entity, intermediates)) };
        match inner.verify_server_cert(end_entity, intermediates, server_name, ocsp, now) {
            Ok(v) => Ok(v),
            Err(rustls::Error::InvalidCertificate(e)) => {
                use rustls::CertificateError as C;
                match e {
                    C::UnknownIssuer | C::BadSignature | C::Other(_) => fail(untrusted_reason(end_entity, intermediates)),
                    C::Expired | C::ExpiredContext { .. } => fail("certificate has expired"),
                    C::NotValidYet | C::NotValidYetContext { .. } => fail("certificate is not yet valid"),
                    C::NotValidForName | C::NotValidForNameContext { .. } => fail("hostname mismatch"),
                    C::Revoked => fail("certificate revoked"),
                    C::InvalidPurpose | C::InvalidPurposeContext { .. } => fail("unsupported certificate purpose"),
                    _ => fail(untrusted_reason(end_entity, intermediates)),
                }
            }
            Err(e) => Err(e),
        }
    }
    fn verify_tls12_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(m, c, d, &self.provider.signature_verification_algorithms)
    }
    fn verify_tls13_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(m, c, d, &self.provider.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

/// `OpenSSL::SSL::SSLContext#ssl_version=`: the protocol versions, or
/// `None` for one rustls can't speak.
fn ssl_versions(v: Option<&str>) -> Result<Option<Vec<&'static rustls::SupportedProtocolVersion>>, RubyErr> {
    let Some(v) = v else { return Ok(Some(rustls::DEFAULT_VERSIONS.to_vec())) };
    let meth = v.strip_suffix("_client").or_else(|| v.strip_suffix("_server")).unwrap_or(v);
    match meth {
        "SSLv23" => Ok(Some(rustls::DEFAULT_VERSIONS.to_vec())),
        "TLSv1_2" => Ok(Some(vec![&rustls::version::TLS12])),
        "TLSv1_3" => Ok(Some(vec![&rustls::version::TLS13])),
        "SSLv2" | "SSLv3" | "TLSv1" | "TLSv1_1" => Ok(None),
        _ => Err(RubyErr::new(ErrKind::ArgumentError, format!("unknown SSL method `{meth}'"))),
    }
}

/// `Connection.wrap_with_ssl`, with a 5 second handshake timeout.
async fn wrap_with_ssl(io: Box<dyn Stream>, enc: &Encryption, host: &str, peer: SocketAddr) -> Result<Box<dyn Stream>, RubyErr> {
    let ssl_err = |why: &str| RubyErr::ldap(format!("SSL_connect returned=1 errno=0 peeraddr={} state=error: {why}", show_addr(&peer)));
    let Some(versions) = ssl_versions(enc.ssl_version.as_deref())? else {
        return Err(ssl_err("no protocols available"));
    };
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let inner: Option<Arc<dyn ServerCertVerifier>> = if enc.verify {
        let mut roots = rustls::RootCertStore::empty();
        for der in default_roots().into_iter().chain(enc.internal_ca.clone()) {
            let _ = roots.add(CertificateDer::from(der));
        }
        if roots.is_empty() {
            None
        } else {
            rustls::client::WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
                .build()
                .ok()
                .map(|v| v as Arc<dyn ServerCertVerifier>)
        }
    } else {
        None
    };
    let cfg = ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&versions)
        .map_err(|_| ssl_err("no protocols available"))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Verifier { provider, inner, verify: enc.verify }))
        .with_no_client_auth();
    let name = ServerName::try_from(host.to_string()).unwrap_or_else(|_| ServerName::try_from("invalid.invalid".to_string()).expect("name"));
    let connector = TlsConnector::from(Arc::new(cfg));
    match tokio::time::timeout(CONNECT_TIMEOUT, connector.connect(name, io)).await {
        Err(_) => Err(RubyErr::ldap("Connection timed out - OpenSSL connection read timeout")),
        Ok(Ok(s)) => Ok(Box::new(s)),
        Ok(Err(e)) => {
            if e.kind() == std::io::ErrorKind::UnexpectedEof {
                return Err(RubyErr::ldap("SSL_connect returned=1 errno=107 peeraddr=(null) state=error: unexpected eof while reading"));
            }
            let text = e.to_string();
            if let Some(inner) = e.get_ref().and_then(|r| r.downcast_ref::<rustls::Error>()) {
                return Err(ssl_err(&rustls_reason(inner)));
            }
            if text.contains(VERIFY_FAILED) {
                let start = text.find(VERIFY_FAILED).unwrap_or(0);
                return Err(ssl_err(&text[start..]));
            }
            Err(ssl_err(&errno_text(&e)))
        }
    }
}

fn rustls_reason(e: &rustls::Error) -> String {
    match e {
        rustls::Error::General(s) => s.clone(),
        rustls::Error::InvalidMessage(_) | rustls::Error::InappropriateMessage { .. } | rustls::Error::InappropriateHandshakeMessage { .. } => {
            "wrong version number".into()
        }
        rustls::Error::AlertReceived(a) => {
            let name = format!("{a:?}");
            let mut words = String::new();
            for (i, ch) in name.chars().enumerate() {
                if ch.is_uppercase() && i > 0 {
                    words.push(' ');
                }
                words.push(ch.to_ascii_lowercase());
            }
            if matches!(a, rustls::AlertDescription::HandshakeFailure) {
                format!("sslv3 alert {words}")
            } else {
                format!("tlsv1 alert {words}")
            }
        }
        rustls::Error::PeerIncompatible(_) => "no protocols available".into(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ber(s: &str) -> Vec<u8> {
        Filter::construct(s).unwrap().to_ber().unwrap()
    }

    #[test]
    fn parses_like_net_ldap() {
        assert_eq!(Filter::construct("(uid=bob)").unwrap(), Filter::Eq("uid".into(), "bob".into()));
        assert_eq!(Filter::construct("uid=bob").unwrap(), Filter::Eq("uid".into(), "bob".into()));
        assert!(Filter::construct("(uid=bob").is_err());
        assert!(Filter::construct("(&)").is_err());
        // a single branch is not wrapped
        assert_eq!(Filter::construct("(&(a=1))").unwrap(), Filter::Eq("a".into(), "1".into()));
        // trailing text is ignored
        assert_eq!(Filter::construct("(a=1)junk").unwrap(), Filter::Eq("a".into(), "1".into()));
        assert_eq!(Filter::construct("( a = b c )").unwrap(), Filter::Eq("a".into(), "b c".into()));
        assert!(Filter::construct("(a=\\zz)").is_err());
    }

    #[test]
    fn encodes_like_net_ldap() {
        assert_eq!(ber("(objectClass=*)"), [&[0x87, 11][..], b"objectClass"].concat());
        assert_eq!(ber("(a=b)"), vec![0xa3, 6, 4, 1, b'a', 4, 1, b'b']);
        assert_eq!(ber("(a=\\2a)"), vec![0xa3, 6, 4, 1, b'a', 4, 1, b'*']);
        assert_eq!(ber("(a=x*y)"), vec![0xa4, 11, 4, 1, b'a', 0x30, 6, 0x80, 1, b'x', 0x82, 1, b'y']);
        assert_eq!(ber("(&(a=1)(b=2)(c=3))")[0], 0xa0);
        assert_eq!(ber("(!(a=1))")[0..2], [0xa2, 8]);
        assert_eq!(ber("(a!=1)")[0..2], [0xa2, 8]);
    }

    #[test]
    fn sanitizes_logins() {
        assert_eq!(sanitized_login("a*b(c)\\"), "a\\2ab\\28c\\29\\5c");
    }
}
