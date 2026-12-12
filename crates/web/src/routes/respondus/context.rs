//! The SOAP `context` parameter: the API's session hash, Marshal-dumped and
//! signed by `ActiveSupport::MessageVerifier.new(Canvas::Security
//! .encryption_key, digest: "SHA1")` (`load_session` / `dump_session`).

use std::rc::Rc;

use base64::Engine;
use canvas_core::marshal::{self, Encoding, RHash, RString, Value};

use super::soap::RStr;
use chrono::{DateTime, NaiveDateTime};

/// A Ruby String in the session, with its encoding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SStr {
    pub bytes: Vec<u8>,
    pub enc: Encoding,
}

impl SStr {
    pub fn utf8(s: &str) -> SStr {
        SStr { bytes: s.as_bytes().to_vec(), enc: Encoding::Utf8 }
    }

    pub fn of(arg: &RStr) -> SStr {
        SStr { bytes: arg.bytes.clone(), enc: if arg.binary { Encoding::Binary } else { Encoding::Utf8 } }
    }

    /// `String#eql?` for hash keys: ASCII-only strings match in any encoding.
    fn same_key(&self, other: &SStr) -> bool {
        self.bytes == other.bytes && (self.bytes.is_ascii() || self.enc == other.enc)
    }
}

/// The session values the API reads and writes.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum SVal {
    Nil,
    Bool(bool),
    Int(i64),
    Str(SStr),
    Array(Vec<SVal>),
}

impl SVal {
    /// Ruby truthiness.
    pub fn truthy(&self) -> bool {
        !matches!(self, SVal::Nil | SVal::Bool(false))
    }
}

/// The session hash, in Ruby's insertion order.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Session {
    entries: Vec<(SStr, SVal)>,
    // Keep the original object graph for opaque fields and Marshal links.
    // Marshal values contain Rc, so carry bytes across await points instead.
    original: Option<Vec<u8>>,
}

impl Session {
    pub fn get(&self, key: &str) -> Option<&SVal> {
        let k = SStr::utf8(key);
        self.entries.iter().find(|(x, _)| x.same_key(&k)).map(|(_, v)| v)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut SVal> {
        let k = SStr::utf8(key);
        self.entries.iter_mut().find(|(x, _)| x.same_key(&k)).map(|(_, v)| v)
    }

    /// `session[key] = value`: an existing key keeps its place.
    pub fn set(&mut self, key: &str, value: SVal) {
        match self.get_mut(key) {
            Some(v) => *v = value,
            None => self.entries.push((SStr::utf8(key), value)),
        }
    }
}

/// What `load_session` finds in a non-blank context.
pub(super) enum Loaded {
    Session(Session),
    /// `ActiveSupport::MessageVerifier::InvalidSignature`.
    Invalid,
    /// A valid signature with data that cannot be deserialized as a session.
    BadData,
}

const SEPARATOR: &str = "--";
const DIGEST_HEX: usize = 40;

/// `@verifier.verify(context)` (Rails 8 `MessageVerifier#verify`).
pub(super) fn verify(context: &RStr, key: &str, now: NaiveDateTime) -> Loaded {
    // only an ASCII message can carry the hex digest Rails compares; a
    // non-ASCII one fails `digest_matches_data?` whatever its bytes
    let Some(signed) = context.text().filter(|s| s.is_ascii()) else { return Loaded::Invalid };
    let Some(idx) = signed.len().checked_sub(DIGEST_HEX + SEPARATOR.len()) else { return Loaded::Invalid };
    if &signed[idx..idx + 2] != SEPARATOR {
        return Loaded::Invalid;
    }
    let (encoded, digest) = (&signed[..idx], &signed[idx + 2..]);
    // `data.present? && digest.present?`
    if encoded.chars().all(|c| c.is_ascii_whitespace()) || digest.chars().all(|c| c.is_ascii_whitespace()) {
        return Loaded::Invalid;
    }
    let expected = canvas_core::token::hashed(encoded, key);
    if !constant_eq(digest.as_bytes(), expected.as_bytes()) {
        return Loaded::Invalid;
    }
    use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
    let Ok(mut raw) = STANDARD.decode(encoded).or_else(|_| URL_SAFE_NO_PAD.decode(encoded)) else {
        return Loaded::Invalid;
    };
    // ActiveSupport::Messages::Metadata supports both the legacy JSON
    // envelope and metadata serialized alongside the data. verify is called
    // without a purpose, so a purpose-bound message must never be accepted.
    if raw.starts_with(br#"{"_rails":{"message":"#) {
        let Ok(json) = serde_json::from_slice::<serde_json::Value>(&raw) else { return Loaded::Invalid };
        let meta = &json["_rails"];
        if !valid_metadata(&meta["pur"], &meta["exp"], now) {
            return Loaded::Invalid;
        }
        let Some(inner) = meta["message"].as_str().and_then(|s| STANDARD.decode(s).ok()) else {
            return Loaded::Invalid;
        };
        raw = inner;
    }
    let Ok(mut value) = marshal::decode(&raw) else { return Loaded::BadData };
    if let Some(meta) = hash_field(&value, "_rails") {
        if !matches!(meta, Value::Hash(_)) { return Loaded::BadData; }
        let field = |name| match hash_field(meta, name) {
            Some(Value::Str(s)) => serde_json::Value::String(String::from_utf8_lossy(&s.bytes).into_owned()),
            None | Some(Value::Nil) => serde_json::Value::Null,
            _ => serde_json::Value::Bool(false),
        };
        if !valid_metadata(&field("pur"), &field("exp"), now) { return Loaded::Invalid; }
        let Some(data) = hash_field(meta, "data") else { return Loaded::BadData };
        value = data.clone();
    }
    match to_session(&value) {
        Some(session) => Loaded::Session(session),
        None => Loaded::BadData,
    }
}

fn hash_field<'a>(data: &'a Value, key: &str) -> Option<&'a Value> {
    let Value::Hash(h) = data else { return None };
    h.entries.iter().find_map(|(k, v)| matches!(k, Value::Str(s) if s.bytes == key.as_bytes()).then_some(v))
}

fn valid_metadata(purpose: &serde_json::Value, expiry: &serde_json::Value, now: NaiveDateTime) -> bool {
    (purpose.is_null() || purpose.as_str() == Some(""))
        && (expiry.is_null() || expiry.as_str().and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .is_some_and(|t| now < t.naive_utc()))
}

/// `@verifier.generate(session)`.
pub(super) fn generate(session: &Session, key: &str) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(marshal::encode(&from_session(session)));
    let digest = canvas_core::token::hashed(&encoded, key);
    format!("{encoded}{SEPARATOR}{digest}")
}

fn constant_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn to_session(v: &Value) -> Option<Session> {
    let Value::Hash(h) = v else { return None };
    let mut session = Session::default();
    for (k, v) in &h.entries {
        let Value::Str(k) = k else { continue };
        if let Some(val) = to_sval(v) {
            session.entries.push((SStr { bytes: k.bytes.clone(), enc: k.encoding }, val));
        } else if matches!(k.bytes.as_slice(), b"user_id" | b"selection_state" | b"pending_migration_id" | b"pending_migration_itemType") {
            return None;
        }
    }
    let original = marshal::encode(v);
    if marshal::encode(&from_session(&session)) != original {
        session.original = Some(original);
    }
    Some(session)
}

fn to_sval(v: &Value) -> Option<SVal> {
    Some(match v {
        Value::Nil => SVal::Nil,
        Value::Bool(b) => SVal::Bool(*b),
        Value::Int(_) | Value::Bignum(_) => SVal::Int(v.as_i64()?),
        Value::Str(s) => SVal::Str(SStr { bytes: s.bytes.clone(), enc: s.encoding }),
        Value::Array(items) => SVal::Array(items.iter().map(to_sval).collect::<Option<_>>()?),
        _ => return None,
    })
}

fn str_value(s: &SStr) -> Value {
    Value::Str(Rc::new(RString { bytes: s.bytes.clone(), encoding: s.enc }))
}

fn from_sval(v: &SVal) -> Value {
    match v {
        SVal::Nil => Value::Nil,
        SVal::Bool(b) => Value::Bool(*b),
        SVal::Int(n) => Value::int(*n),
        SVal::Str(s) => str_value(s),
        SVal::Array(items) => Value::Array(Rc::new(items.iter().map(from_sval).collect())),
    }
}

fn from_session(s: &Session) -> Value {
    let mut hash = match s.original.as_deref().and_then(|bytes| marshal::decode(bytes).ok()) {
        Some(Value::Hash(h)) => (*h).clone(),
        _ => RHash { entries: Vec::new(), default: None },
    };
    for (key, val) in &s.entries {
        let existing = hash.entries.iter_mut().find(|(k, _)| {
            matches!(k, Value::Str(name) if name.bytes == key.bytes && (name.bytes.is_ascii() || name.encoding == key.enc))
        });
        if let Some((_, existing)) = existing {
            if to_sval(existing).as_ref() != Some(val) {
                *existing = from_sval(val);
            }
        } else {
            hash.entries.push((str_value(key), from_sval(val)));
        }
    }
    Value::Hash(Rc::new(hash))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "facdd3a131ddd8988b14f6e4e01039c93cfa0160";

    #[test]
    fn dumps_what_ruby_dumps() {
        // Marshal.dump({"user_id" => 30_000, "selection_state" => ["1"]})
        let mut s = Session::default();
        s.set("user_id", SVal::Int(30_000));
        s.set("selection_state", SVal::Array(vec![SVal::Str(SStr::utf8("1"))]));
        let ctx = generate(&s, KEY);
        assert_eq!(
            ctx,
            "BAh7B0kiDHVzZXJfaWQGOgZFVGkCMHVJIhRzZWxlY3Rpb25fc3RhdGUGOwBUWwZJIgYxBjsAVA==--5d7323774b09968b576beb1b5d6159b95da52afd"
        );
        let rstr = RStr { bytes: ctx.into_bytes(), binary: false };
        let Loaded::Session(back) = verify(&rstr, KEY, NaiveDateTime::default()) else { panic!("invalid") };
        assert_eq!(back, s);
        // {"user_id" => 10000000000001, "x" => [nil, true, false, -5, "a".b]}
        let mut s = Session::default();
        s.set("user_id", SVal::Int(10_000_000_000_001));
        let bin = SStr { bytes: b"a".to_vec(), enc: Encoding::Binary };
        s.set("x", SVal::Array(vec![SVal::Nil, SVal::Bool(true), SVal::Bool(false), SVal::Int(-5), SVal::Str(bin)]));
        let ctx = generate(&s, KEY);
        assert!(ctx.starts_with("BAh7B0kiDHVzZXJfaWQGOgZFVGwrCAGgck4YCUkiBngGOwBUWwowVEZp9iIGYQ==--"));
    }

    #[test]
    fn refuses_tampered_and_short_messages() {
        let ctx = generate(&Session::default(), KEY);
        let mut bad = ctx.clone().into_bytes();
        let last = bad.len() - 1;
        bad[last] = if bad[last] == b'0' { b'1' } else { b'0' };
        for b in [bad, b"abc".to_vec(), b"BAh7AA==".to_vec()] {
            assert!(matches!(verify(&RStr { bytes: b, binary: false }, KEY, NaiveDateTime::default()), Loaded::Invalid));
        }
    }
}
