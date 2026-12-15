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
use canvas_core::cookie::{CookieKey, rack_unescape};
use canvas_core::csrf;
use canvas_core::marshal::{self, Encoding, RHash, RString, RTime, Value};

use crate::routes::auth::crypto::{random_bytes, random_hex};
use crate::session::{COOKIE, expire_after};

/// `Send`-safe representation of a `canvas_core::marshal::Value` entry.
#[derive(Clone, Debug, PartialEq)]
pub enum SessionVal {
    Nil,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(Vec<u8>, Encoding),
    Symbol(String),
    Array(Vec<SessionVal>),
    Hash(Vec<(SessionVal, SessionVal)>, Option<Box<SessionVal>>),
    Time([u8; 8], Vec<(String, SessionVal)>),
}

pub(crate) fn session_val_to_json(v: &SessionVal) -> Option<serde_json::Value> {
    use serde_json::{Map, Value, json};
    match v {
        SessionVal::Nil => Some(Value::Null),
        SessionVal::Bool(b) => Some(Value::Bool(*b)),
        SessionVal::Int(n) => Some(json!(n)),
        SessionVal::Float(n) => Some(json!(n)),
        SessionVal::Array(items) => items.iter().map(session_val_to_json).collect::<Option<_>>().map(Value::Array),
        SessionVal::Str(b, _) => Some(Value::String(String::from_utf8(b.clone()).ok()?)),
        SessionVal::Symbol(s) => Some(Value::String(s.clone())),
        SessionVal::Hash(entries, _) => {
            let mut m = Map::new();
            for (k, val) in entries {
                let ks = match k {
                    SessionVal::Symbol(s) => s.clone(),
                    SessionVal::Str(b, _) => String::from_utf8(b.clone()).ok()?,
                    _ => return None,
                };
                m.insert(ks, session_val_to_json(val)?);
            }
            Some(Value::Object(m))
        }
        _ => None,
    }
}

impl SessionVal {
    pub fn from_marshal(v: &Value) -> Self {
        match v {
            Value::Nil => SessionVal::Nil,
            Value::Bool(b) => SessionVal::Bool(*b),
            Value::Int(n) => SessionVal::Int(*n),
            Value::Float(n) => SessionVal::Float(**n),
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
            SessionVal::Float(n) => Value::Float(Rc::new(*n)),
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

    /// `Time.now.utc` as `Time#_dump` packs it (to the microsecond), with
    /// the `zone` ivar a UTC Time carries.
    pub fn time_utc(t: chrono::DateTime<chrono::Utc>) -> Self {
        use chrono::{Datelike, Timelike};
        let p: u32 = 1 << 31
            | 1 << 30
            | ((t.year() - 1900) as u32 & 0xffff) << 14
            | t.month0() << 10
            | t.day() << 5
            | t.hour();
        let s: u32 = t.minute() << 26 | t.second().min(59) << 20 | (t.nanosecond() % 1_000_000_000) / 1000;
        let mut packed = [0u8; 8];
        packed[..4].copy_from_slice(&p.to_le_bytes());
        packed[4..].copy_from_slice(&s.to_le_bytes());
        SessionVal::Time(packed, vec![("zone".into(), SessionVal::Str(b"UTC".to_vec(), Encoding::UsAscii))])
    }

    /// A Time's seconds since the epoch and nanoseconds.
    pub fn as_time(&self) -> Option<(i64, u32)> {
        match self {
            SessionVal::Time(..) => match self.to_marshal() {
                Value::Time(t) => t.unix().ok(),
                _ => None,
            },
            _ => None,
        }
    }
}

/// `Login::Shared#force_login_after_logout?`: `session.delete(:just_logged_out)`,
/// then whether that Time is under a minute old. Only logout writes the key,
/// always a Time.
pub fn force_login_after_logout(sess: &mut SessionHash, now: chrono::DateTime<chrono::Utc>) -> bool {
    let Some((secs, nsec)) = sess.delete("just_logged_out").and_then(|t| t.as_time()) else {
        return false;
    };
    let cutoff = now - chrono::Duration::minutes(1);
    (secs, nsec) > (cutoff.timestamp(), cutoff.timestamp_subsec_nanos())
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
        Self::from_headers_with_expiry(key, headers, now, expire_after())
    }

    /// Like [`Self::from_headers`], with an explicit `expire_after` window in seconds.
    pub fn from_headers_with_expiry(
        key: &CookieKey,
        headers: &HeaderMap,
        now: i64,
        expire_after: i64,
    ) -> Self {
        Self::from_raw(key, cookie_raw(headers, COOKIE), now, expire_after)
    }

    /// The request's session as [`crate::ctx::Ctx`] read it, for handlers
    /// without the request headers.
    /// The request's session, about to be written: a session without an
    /// id takes the one this request already logged (or a fresh one), so
    /// `log_session_id` names the id the cookie stores, as in Rails.
    pub fn from_ctx(ctx: &crate::ctx::Ctx) -> Self {
        let mut s = Self::from_raw(&ctx.app.cookie_key, ctx.session_cookie.as_deref(), ctx.clock.now().timestamp(), ctx.session_expire_after);
        if s.get_str("session_id").is_none()
            && let Some(id) = ctx.request_context.as_ref().and_then(|rc| rc.session_id())
        {
            s.set_str("session_id", &id);
        }
        let id = s.ensure_session_id();
        if let Some(rc) = &ctx.request_context {
            rc.load_session_id(&id);
        }
        s
    }

    fn from_raw(key: &CookieKey, raw: Option<&str>, now: i64, expire_after: i64) -> Self {
        let Some(raw) = raw else {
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
    /// (`FlashHash.from_session_value`: `flashes` minus the stored
    /// `discard`) survives, with `key` set, and is stored as
    /// `to_session_value` stores it. A stored `flash` that isn't a Hash
    /// loads as an empty flash, as in Rails. A Hash whose `flashes` isn't
    /// one makes Rails raise; only Rails and this port write the cookie
    /// (it is sealed with the shared secret) and both store a Hash there,
    /// so that case loads as empty too.
    pub fn flash_keep_set(&mut self, key: &str, msg: &str) {
        let is = |v: &SessionVal, name: &str| matches!(v, SessionVal::Str(b, _) if b == name.as_bytes());
        let (mut flashes, default) = self.kept_flashes();
        let val = SessionVal::str_utf8(msg);
        match flashes.iter_mut().find(|(k, _)| is(k, key)) {
            Some((_, v)) => *v = val,
            None => flashes.push((SessionVal::str_utf8(key), val)),
        }
        self.store_flashes(flashes, default);
    }

    /// `redirect_to`'s `flash.keep` in an action that sets no flash: the
    /// loaded flash (as [`Self::flash_keep_set`] reads it) is stored again,
    /// and `commit_flash` deletes a `flash` key that keeps nothing.
    pub fn flash_keep(&mut self) {
        if self.get("flash").is_none() {
            return;
        }
        let (flashes, default) = self.kept_flashes();
        if flashes.is_empty() {
            self.delete("flash");
        } else {
            self.store_flashes(flashes, default);
        }
    }

    fn store_flashes(&mut self, flashes: Vec<(SessionVal, SessionVal)>, default: Option<Box<SessionVal>>) {
        self.set(
            "flash",
            marshal_hash(vec![
                ("discard", SessionVal::Array(Vec::new())),
                ("flashes", SessionVal::Hash(flashes, default)),
            ]),
        );
    }

    /// `FlashHash.from_session_value`: the stored `flashes` minus `discard`.
    #[allow(clippy::type_complexity)]
    fn kept_flashes(&self) -> (Vec<(SessionVal, SessionVal)>, Option<Box<SessionVal>>) {
        match self.get("flash") {
            Some(f @ SessionVal::Hash(..)) => match hash_get(f, "flashes") {
                Some(SessionVal::Hash(entries, default)) => {
                    let discard = match hash_get(f, "discard") {
                        None | Some(SessionVal::Nil | SessionVal::Bool(false)) => vec![],
                        Some(SessionVal::Array(a)) => a.clone(),
                        Some(other) => vec![other.clone()],
                    };
                    let dropped = |k: &SessionVal| {
                        discard.iter().any(|d| match (d, k) {
                            (SessionVal::Str(a, _), SessionVal::Str(b, _)) => a == b,
                            _ => d == k,
                        })
                    };
                    (entries.iter().filter(|(k, _)| !dropped(k)).cloned().collect(), default.clone())
                }
                _ => (vec![], None),
            },
            _ => (vec![], None),
        }
    }

    /// `flash[key] = msg` in an action that renders: the flash this
    /// request loaded is discarded, so only `key` is stored.
    pub fn flash_set(&mut self, key: &str, msg: &str) {
        self.set(
            "flash",
            marshal_hash(vec![
                ("discard", SessionVal::Array(Vec::new())),
                ("flashes", marshal_hash(vec![(key, SessionVal::str_utf8(msg))])),
            ]),
        );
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
        HeaderValue::from_str(&crate::session::set_cookie(&sealed)).expect("valid set-cookie header")
    }
}

/// `flash[kind] = msg; redirect_to location` in a handler that has only
/// the [`crate::ctx::Ctx`]: `redirect_to` keeps the loaded flash.
/// `no_store`: the after_actions (`cache_buster`) run; a `before_action`
/// that redirects halts the chain, leaving Rails' `no-cache`
/// ([`crate::session_sync::Filters::Halted`]).
pub(crate) fn flash_redirect(
    ctx: &crate::ctx::Ctx,
    location: &str,
    kind: &str,
    msg: &str,
    no_store: bool,
) -> Result<axum::response::Response, crate::api::Fallback> {
    let mut res = with_flash(ctx, crate::routes::modules::redirect_302(location, no_store)?, kind, msg);
    if !no_store {
        res.extensions_mut().insert(crate::session_sync::Filters::Halted);
    }
    Ok(res)
}

/// `flash[kind] = msg` in a handler that answers `res`: a redirect keeps
/// the flash this request loaded (`redirect_to` runs `flash.keep`), and
/// anything else discards it, storing only `kind`. The cookie store writes
/// only a changed session, so the same flash again writes no cookie.
pub(crate) fn with_flash(ctx: &crate::ctx::Ctx, mut res: axum::response::Response, kind: &str, msg: &str) -> axum::response::Response {
    let mut sess = SessionHash::from_ctx(ctx);
    let before = sess.entries.clone();
    if res.status().is_redirection() {
        sess.flash_keep_set(kind, msg);
    } else {
        sess.flash_set(kind, msg);
    }
    if sess.entries != before {
        res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(&ctx.app.cookie_key, ctx.clock.now().timestamp()));
    }
    res.extensions_mut().insert(crate::page::FlashSwept);
    res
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
    let hdr = HeaderValue::from_str(&crate::session::csrf_set_cookie(&masked))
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

/// `AuthenticationMethods#clean_return_to(url)`:
/// `URI.parse` (nil when it raises), nil unless the path starts with `/`,
/// then the path, query and fragment on this request's origin (the parsed
/// host is dropped), `/files/:id/download` cut to `/files/:id`.
pub fn clean_return_to(url: &str, origin: &str) -> Option<String> {
    // `blank?`
    if url.chars().all(char::is_whitespace) {
        return None;
    }
    // `URI::RFC3986_Parser` raises on anything outside its character set
    // and on a `%` not followed by two hex digits
    let b = url.as_bytes();
    // URI.parse accepts Rails' bracketed parameter names in the query.
    let end = url.find('#').unwrap_or(url.len());
    let query = url[..end].find('?').unwrap_or(end)..end;
    for (i, &c) in b.iter().enumerate() {
        if matches!(c, b'[' | b']') && query.contains(&i) {
            continue;
        }
        let ok = c.is_ascii_alphanumeric() || b"-._~:/?#@!$&'()*+,;=".contains(&c);
        let pct = c == b'%' && b.get(i + 1).is_some_and(u8::is_ascii_hexdigit) && b.get(i + 2).is_some_and(u8::is_ascii_hexdigit);
        if !ok && !pct {
            return None;
        }
    }
    let (before_frag, fragment) = match url.split_once('#') {
        Some((a, f)) => (a, Some(f)),
        None => (url, None),
    };
    if fragment.is_some_and(|f| f.contains('#')) {
        return None;
    }
    let (before_query, query) = match before_frag.split_once('?') {
        Some((a, q)) => (a, Some(q)),
        None => (before_frag, None),
    };
    // a scheme: `ALPHA *( ALPHA / DIGIT / "+" / "-" / "." ) ":"`
    let rest = match before_query.find(':') {
        Some(i)
            if before_query[..i].bytes().next().is_some_and(|c| c.is_ascii_alphabetic())
                && before_query[..i].bytes().all(|c| c.is_ascii_alphanumeric() || b"+-.".contains(&c)) =>
        {
            &before_query[i + 1..]
        }
        _ => before_query,
    };
    let path = match rest.strip_prefix("//") {
        Some(auth_path) => match auth_path.find('/') {
            Some(i) => &auth_path[i..],
            None => "",
        },
        None => rest,
    };
    if !path.starts_with('/') {
        return None;
    }
    // `%r{/files/(\d+~)?\d+/download$}`
    if let Some(prefix) = path.strip_suffix("/download")
        && is_file_download_prefix(prefix)
    {
        return Some(format!("{origin}{prefix}"));
    }
    let mut out = format!("{origin}{path}");
    if let Some(q) = query {
        out.push('?');
        out.push_str(q);
    }
    if let Some(f) = fragment {
        out.push('#');
        out.push_str(f);
    }
    Some(out)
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
    fn clean_return_to_stays_on_this_origin() {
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
        // other hosts keep only their path, on this origin
        assert_eq!(
            clean_return_to("/accounts/1?term[]=one&term[key]=two", origin),
            Some("http://www.example.com/accounts/1?term[]=one&term[key]=two".into())
        );
        assert_eq!(clean_return_to("/accounts[1]?x=one", origin), None);
        let phish = Some("http://www.example.com/phish".to_string());
        assert_eq!(clean_return_to("https://evil.com/phish", origin), phish);
        assert_eq!(clean_return_to("//evil.com/phish", origin), phish);
        assert_eq!(clean_return_to("/\\evil.com", origin), None);
        assert_eq!(clean_return_to("javascript:alert(1)", origin), None);
        assert_eq!(clean_return_to("/ok\r\nSet-Cookie: bad=1", origin), None);
        assert_eq!(clean_return_to("/a%zz", origin), None);
        assert_eq!(clean_return_to("http://www.example.com.evil.com", origin), None);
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
