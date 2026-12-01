//! Session cookie read/mutate/seal and CSRF cookie helpers built directly on
//! `canvas_core::cookie`, `canvas_core::marshal`, and `canvas_core::csrf`
//! (never a second session codec), plus open-redirect protection matching
//! `AuthenticationMethods#clean_return_to`.
//!
//! `SessionVal` is a `Send`-safe mirror of `canvas_core::marshal::Value` so
//! axum `Send` futures can hold a `SessionHash` across `.await` points while
//! delegating all Marshal encoding/decoding and AES-CBC+HMAC+zlib cookie crypto
//! strictly to `canvas_core`.

use std::rc::Rc;

use axum::http::{HeaderMap, HeaderValue, header};
use canvas_core::cookie::{CookieKey, rack_escape, rack_unescape};
use canvas_core::csrf;
use canvas_core::marshal::{self, Encoding, RHash, RString, RTime, Value};

use crate::routes::auth::crypto::{random_bytes, random_hex};
use crate::session::{COOKIE, EXPIRE_AFTER_SECS};

/// `Send`-safe representation of a `canvas_core::marshal::Value` entry.
#[derive(Clone, Debug, PartialEq)]
pub enum SessionVal {
    Nil,
    Bool(bool),
    Int(i64),
    Str(Vec<u8>, Encoding),
    Symbol(String),
    Array(Vec<SessionVal>),
    Hash(Vec<(SessionVal, SessionVal)>, Option<Box<SessionVal>>),
    Time([u8; 8], Vec<(String, SessionVal)>),
}

impl SessionVal {
    pub fn from_marshal(v: &Value) -> Self {
        match v {
            Value::Nil => SessionVal::Nil,
            Value::Bool(b) => SessionVal::Bool(*b),
            Value::Int(n) => SessionVal::Int(*n),
            Value::Bignum(n) => SessionVal::Int(**n),
            Value::Str(s) => SessionVal::Str(s.bytes.clone(), s.encoding),
            Value::Symbol(s) => SessionVal::Symbol(s.clone()),
            Value::Array(a) => SessionVal::Array(a.iter().map(Self::from_marshal).collect()),
            Value::Hash(h) => SessionVal::Hash(
                h.entries
                    .iter()
                    .map(|(k, val)| (Self::from_marshal(k), Self::from_marshal(val)))
                    .collect(),
                h.default.as_ref().map(|d| Box::new(Self::from_marshal(d))),
            ),
            Value::Time(t) => SessionVal::Time(
                t.packed,
                t.ivars
                    .iter()
                    .map(|(k, val)| (k.clone(), Self::from_marshal(val)))
                    .collect(),
            ),
        }
    }

    pub fn to_marshal(&self) -> Value {
        match self {
            SessionVal::Nil => Value::Nil,
            SessionVal::Bool(b) => Value::Bool(*b),
            SessionVal::Int(n) => Value::int(*n),
            SessionVal::Str(bytes, encoding) => Value::Str(Rc::new(RString {
                bytes: bytes.clone(),
                encoding: *encoding,
            })),
            SessionVal::Symbol(s) => Value::Symbol(s.clone()),
            SessionVal::Array(items) => {
                Value::Array(Rc::new(items.iter().map(Self::to_marshal).collect()))
            }
            SessionVal::Hash(entries, default) => Value::Hash(Rc::new(RHash {
                entries: entries
                    .iter()
                    .map(|(k, v)| (k.to_marshal(), v.to_marshal()))
                    .collect(),
                default: default.as_ref().map(|d| d.to_marshal()),
            })),
            SessionVal::Time(packed, ivars) => Value::Time(Rc::new(RTime {
                packed: *packed,
                ivars: ivars
                    .iter()
                    .map(|(k, v)| (k.clone(), v.to_marshal()))
                    .collect(),
            })),
        }
    }

    pub fn str_utf8(s: &str) -> Self {
        SessionVal::Str(s.as_bytes().to_vec(), Encoding::Utf8)
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            SessionVal::Int(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<String> {
        match self {
            SessionVal::Str(b, _) => String::from_utf8(b.clone()).ok(),
            _ => None,
        }
    }
}

/// Mutable, `Send`-safe representation of a Ruby Marshal session hash (`_normandy_session`).
#[derive(Clone, Debug, Default)]
pub struct SessionHash {
    pub entries: Vec<(SessionVal, SessionVal)>,
}

impl SessionHash {
    /// Decode an incoming `_normandy_session` cookie through `canvas_core::cookie`
    /// and `canvas_core::marshal`. Returns an empty hash if missing/expired/invalid.
    pub fn from_headers(key: &CookieKey, headers: &HeaderMap, now: i64) -> Self {
        Self::from_headers_with_expiry(key, headers, now, EXPIRE_AFTER_SECS)
    }

    /// Like [`Self::from_headers`], with an explicit `expire_after` window in seconds.
    pub fn from_headers_with_expiry(
        key: &CookieKey,
        headers: &HeaderMap,
        now: i64,
        expire_after: i64,
    ) -> Self {
        let Some(raw) = cookie_raw(headers, COOKIE) else {
            return Self::default();
        };
        let Some(unescaped) = rack_unescape(raw) else {
            return Self::default();
        };
        let Ok(opened) = key.open(&unescaped) else {
            return Self::default();
        };
        if opened
            .timestamp
            .is_none_or(|ts| now > i64::from(ts).saturating_add(expire_after))
        {
            return Self::default();
        }
        let Ok(Value::Hash(hash)) = marshal::decode(&opened.plain) else {
            return Self::default();
        };
        SessionHash {
            entries: hash
                .entries
                .iter()
                .map(|(k, v)| (SessionVal::from_marshal(k), SessionVal::from_marshal(v)))
                .collect(),
        }
    }

    pub fn ensure_session_id(&mut self) -> String {
        if let Some(id) = self.get_str("session_id") {
            return id;
        }
        let id = random_hex(16);
        self.set_str("session_id", &id);
        id
    }

    pub fn get(&self, key: &str) -> Option<&SessionVal> {
        self.entries.iter().find_map(|(k, v)| match k {
            SessionVal::Str(s, _) if s == key.as_bytes() => Some(v),
            SessionVal::Symbol(s) if s == key => Some(v),
            _ => None,
        })
    }

    pub fn get_str(&self, key: &str) -> Option<String> {
        self.get(key)?.as_str()
    }

    pub fn get_i64(&self, key: &str) -> Option<i64> {
        self.get(key)?.as_i64()
    }

    pub fn set(&mut self, key: &str, val: SessionVal) {
        for (k, v) in &mut self.entries {
            let matched = match k {
                SessionVal::Str(s, _) => s == key.as_bytes(),
                SessionVal::Symbol(s) => s == key,
                _ => false,
            };
            if matched {
                *v = val;
                return;
            }
        }
        self.entries.push((SessionVal::str_utf8(key), val));
    }

    pub fn set_str(&mut self, key: &str, val: &str) {
        self.set(key, SessionVal::str_utf8(val));
    }

    pub fn set_i64(&mut self, key: &str, val: i64) {
        self.set(key, SessionVal::Int(val));
    }

    pub fn delete(&mut self, key: &str) -> Option<SessionVal> {
        if let Some(pos) = self.entries.iter().position(|(k, _)| match k {
            SessionVal::Str(s, _) => s == key.as_bytes(),
            SessionVal::Symbol(s) => s == key,
            _ => false,
        }) {
            Some(self.entries.remove(pos).1)
        } else {
            None
        }
    }

    /// `flash[key] = msg` in an action that then redirects. Canvas's
    /// `redirect_to` runs `flash.keep`, so the flash this request loaded
    /// (`flashes` minus the stored `discard`) survives, with `key` set.
    /// `false` when the stored flash isn't the `FlashHash#to_session_value`
    /// shape.
    pub fn flash_keep_set(&mut self, key: &str, msg: &str) -> bool {
        let mut flashes: Vec<(SessionVal, SessionVal)> = match self.get("flash") {
            None | Some(SessionVal::Nil) => vec![],
            Some(f @ SessionVal::Hash(..)) => {
                let discard = match hash_get(f, "discard") {
                    None | Some(SessionVal::Nil) => vec![],
                    Some(SessionVal::Array(a)) => a.clone(),
                    Some(_) => return false,
                };
                match hash_get(f, "flashes") {
                    Some(SessionVal::Hash(entries, None)) => {
                        entries.iter().filter(|(k, _)| !discard.contains(k)).cloned().collect()
                    }
                    _ => return false,
                }
            }
            Some(_) => return false,
        };
        let val = SessionVal::str_utf8(msg);
        match flashes.iter_mut().find(|(k, _)| matches!(k, SessionVal::Str(b, _) if b == key.as_bytes())) {
            Some((_, v)) => *v = val,
            None => flashes.push((SessionVal::str_utf8(key), val)),
        }
        self.set(
            "flash",
            marshal_hash(vec![
                ("discard", SessionVal::Array(Vec::new())),
                ("flashes", SessionVal::Hash(flashes, None)),
            ]),
        );
        true
    }

    /// `reset_session_saving_keys(*keys)`: fresh `session_id`, keeping only `keys`.
    pub fn reset_saving_keys(&mut self, keep: &[&str]) {
        let mut kept = Vec::new();
        for &k in keep {
            if let Some(v) = self.get(k)
                && *v != SessionVal::Nil
            {
                kept.push((SessionVal::str_utf8(k), v.clone()));
            }
        }
        self.entries = kept;
        let id = random_hex(16);
        self.set_str("session_id", &id);
    }

    /// Marshal and encrypt into a `Set-Cookie` header value via `canvas_core::cookie::CookieKey::seal`.
    pub fn to_set_cookie(&mut self, key: &CookieKey, now: i64) -> HeaderValue {
        self.ensure_session_id();
        let root = SessionVal::Hash(self.entries.clone(), None).to_marshal();
        let plain = marshal::encode(&root);
        let iv = random_bytes::<16>();
        let sealed = key.seal(&plain, iv, now.max(0) as u32);
        let escaped = rack_escape(&sealed);
        HeaderValue::from_str(&format!(
            "{COOKIE}={escaped}; path=/; HttpOnly; SameSite=Lax"
        ))
        .expect("valid set-cookie header")
    }
}

pub fn marshal_hash(entries: Vec<(&str, SessionVal)>) -> SessionVal {
    SessionVal::Hash(
        entries
            .into_iter()
            .map(|(k, v)| (SessionVal::str_utf8(k), v))
            .collect(),
        None,
    )
}

/// Ruby Hash with Symbol keys (used for `session[:oauth2]`, which Rails reads via symbol keys).
pub fn marshal_sym_hash(entries: Vec<(&str, SessionVal)>) -> SessionVal {
    SessionVal::Hash(
        entries
            .into_iter()
            .map(|(k, v)| (SessionVal::Symbol(k.to_string()), v))
            .collect(),
        None,
    )
}

pub fn hash_get<'a>(hash: &'a SessionVal, key: &str) -> Option<&'a SessionVal> {
    let SessionVal::Hash(entries, _) = hash else {
        return None;
    };
    entries.iter().find_map(|(k, v)| match k {
        SessionVal::Str(s, _) if s == key.as_bytes() => Some(v),
        SessionVal::Symbol(s) if s == key => Some(v),
        _ => None,
    })
}

pub fn hash_get_str(hash: &SessionVal, key: &str) -> Option<String> {
    hash_get(hash, key)?.as_str()
}

pub fn hash_get_vec_str(hash: &SessionVal, key: &str) -> Vec<String> {
    let Some(SessionVal::Array(arr)) = hash_get(hash, key) else {
        return Vec::new();
    };
    arr.iter().filter_map(SessionVal::as_str).collect()
}

pub fn marshal_str_array(items: &[String]) -> SessionVal {
    SessionVal::Array(items.iter().map(|s| SessionVal::str_utf8(s)).collect())
}

/// Rotate the `_csrf_token` cookie (`reset_authenticity_token!`).
pub fn fresh_csrf_cookie() -> (csrf::Raw, HeaderValue) {
    let raw = csrf::fresh(random_bytes::<32>());
    let masked = csrf::mask(&raw, random_bytes::<32>());
    let escaped = rack_escape(&masked);
    let hdr = HeaderValue::from_str(&format!("_csrf_token={escaped}; path=/; SameSite=Lax"))
        .expect("valid csrf cookie");
    (raw, hdr)
}

/// Raw (still Rack-escaped) value of the first cookie named `name`.
pub fn cookie_raw<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|pair| {
            let (k, v) = pair.trim().split_once('=')?;
            (k == name).then_some(v)
        })
}

/// `AuthenticationMethods#clean_return_to` (`lib/authentication_methods.rb:367`)
/// hardened against open redirects:
/// - rejects empty strings, control chars / CRLF, protocol-relative (`//evil.com`),
///   non-http(s) schemes (`javascript:`, `data:`), external hosts, and relative paths
///   that don't start with `/`.
/// - rewrites `/files/(<shard>~)<id>/download` to strip `/download`.
/// - returns an absolute URL anchored to `origin` (`scheme://host_with_port`).
pub fn clean_return_to(url: &str, origin: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    let rest = if let Some(after_scheme) = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
    {
        let origin_host = origin
            .strip_prefix("http://")
            .or_else(|| origin.strip_prefix("https://"))?;
        let (host_part, path_part) = match after_scheme.find(['/', '?', '#']) {
            Some(idx) => (&after_scheme[..idx], &after_scheme[idx..]),
            None => (after_scheme, "/"),
        };
        if !host_part.eq_ignore_ascii_case(origin_host) {
            return None;
        }
        path_part
    } else if trimmed.starts_with('/') {
        if trimmed.starts_with("//") || trimmed.starts_with("/\\") {
            return None;
        }
        trimmed
    } else {
        return None;
    };

    if !rest.starts_with('/') || rest.starts_with("//") || rest.starts_with("/\\") {
        return None;
    }

    let (path, suffix) = match rest.find(['?', '#']) {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };

    if let Some(prefix) = path.strip_suffix("/download")
        && is_file_download_prefix(prefix)
    {
        return Some(format!("{origin}{prefix}"));
    }

    Some(format!("{origin}{path}{suffix}"))
}

fn is_file_download_prefix(prefix: &str) -> bool {
    let Some(idx) = prefix.rfind("/files/") else {
        return false;
    };
    let id_part = &prefix[idx + "/files/".len()..];
    if id_part.is_empty() {
        return false;
    }
    match id_part.split_once('~') {
        Some((s, l)) => {
            !s.is_empty()
                && s.bytes().all(|b| b.is_ascii_digit())
                && !l.is_empty()
                && l.bytes().all(|b| b.is_ascii_digit())
        }
        None => id_part.bytes().all(|b| b.is_ascii_digit()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session;

    #[test]
    fn session_hash_round_trips_through_core_cookie() {
        let key = CookieKey::new("0123456789abcdef0123456789abcdef0123456789abcdef").unwrap();
        let now = 1_700_000_000i64;
        let mut sh = SessionHash::default();
        sh.set_str("pseudonym_credentials", "tok_abc");
        sh.set_i64("pseudonym_credentials_id", 42);
        sh.set_i64("login_aac", 7);
        let hdr = sh.to_set_cookie(&key, now);
        let s = hdr.to_str().unwrap();
        let raw_val = s
            .strip_prefix("_normandy_session=")
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        let parsed = session::read(&key, raw_val, now + 5)
            .expect("session::read must accept our cookie");
        assert_eq!(
            parsed.credentials,
            Some((canvas_core::id::GlobalId(42), "tok_abc".into()))
        );
        assert!(parsed.session_id.is_some());
    }

    #[test]
    fn clean_return_to_blocks_open_redirects() {
        let origin = "http://www.example.com";
        assert_eq!(
            clean_return_to("/courses/1?x=2#top", origin),
            Some("http://www.example.com/courses/1?x=2#top".into())
        );
        assert_eq!(
            clean_return_to("http://www.example.com/courses/1", origin),
            Some("http://www.example.com/courses/1".into())
        );
        assert_eq!(
            clean_return_to("/courses/1/files/42/download", origin),
            Some("http://www.example.com/courses/1/files/42".into())
        );
        assert_eq!(clean_return_to("https://evil.com/phish", origin), None);
        assert_eq!(clean_return_to("//evil.com/phish", origin), None);
        assert_eq!(clean_return_to("/\\evil.com", origin), None);
        assert_eq!(clean_return_to("javascript:alert(1)", origin), None);
        assert_eq!(clean_return_to("/ok\r\nSet-Cookie: bad=1", origin), None);
        assert_eq!(
            clean_return_to("http://www.example.com.evil.com/", origin),
            None
        );
    }
}

/// The request carries a remember-me cookie, which `destroy_session`'s
/// `PseudonymSession#destroy` would also clear.
pub(crate) fn has_remember_me_cookie(headers: &axum::http::HeaderMap) -> bool {
    headers
        .get_all(axum::http::header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|c| c.split(';'))
        .any(|c| c.trim_start().starts_with("pseudonym_credentials="))
}
