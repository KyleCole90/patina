//! The SOAP `context` parameter: the API's session hash, Marshal-dumped and
//! signed by `ActiveSupport::MessageVerifier.new(Canvas::Security
//! .encryption_key, digest: "SHA1")` (`load_session` / `dump_session`).

use std::rc::Rc;

use base64::Engine;
use canvas_core::marshal::{self, Encoding, RHash, RString, Value};

use super::soap::RStr;
use crate::api::Fallback;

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
pub(super) struct Session(Vec<(SStr, SVal)>);

impl Session {
    pub fn get(&self, key: &str) -> Option<&SVal> {
        let k = SStr::utf8(key);
        self.0.iter().find(|(x, _)| x.same_key(&k)).map(|(_, v)| v)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut SVal> {
        let k = SStr::utf8(key);
        self.0.iter_mut().find(|(x, _)| x.same_key(&k)).map(|(_, v)| v)
    }

    /// `session[key] = value`: an existing key keeps its place.
    pub fn set(&mut self, key: &str, value: SVal) {
        match self.get_mut(key) {
            Some(v) => *v = value,
            None => self.0.push((SStr::utf8(key), value)),
        }
    }
}

/// What `load_session` finds in a non-blank context.
pub(super) enum Loaded {
    Session(Session),
    /// `ActiveSupport::MessageVerifier::InvalidSignature`.
    Invalid,
}

const SEPARATOR: &str = "--";
const DIGEST_HEX: usize = 40;

/// `@verifier.verify(context)` (Rails 8 `MessageVerifier#verify`).
pub(super) fn verify(context: &RStr, key: &str) -> Result<Loaded, Fallback> {
    // only an ASCII message can carry the hex digest Rails compares; a
    // non-ASCII one fails `digest_matches_data?` whatever its bytes
    let Some(signed) = context.text().filter(|s| s.is_ascii()) else { return Ok(Loaded::Invalid) };
    let Some(idx) = signed.len().checked_sub(DIGEST_HEX + SEPARATOR.len()) else { return Ok(Loaded::Invalid) };
    if &signed[idx..idx + 2] != SEPARATOR {
        return Ok(Loaded::Invalid);
    }
    let (encoded, digest) = (&signed[..idx], &signed[idx + 2..]);
    // `data.present? && digest.present?`
    if encoded.chars().all(|c| c.is_ascii_whitespace()) || digest.chars().all(|c| c.is_ascii_whitespace()) {
        return Ok(Loaded::Invalid);
    }
    let expected = canvas_core::token::hashed(encoded, key);
    if !constant_eq(digest.as_bytes(), expected.as_bytes()) {
        return Ok(Loaded::Invalid);
    }
    // a signed message is one this API generated: strict Base64 of a Marshal hash
    let raw = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| Fallback("respondus context not strict base64"))?;
    let value = marshal::decode(&raw).map_err(|_| Fallback("respondus context Marshal shape"))?;
    let session = to_session(&value).ok_or(Fallback("respondus context Marshal shape"))?;
    // object links (`@`) would re-dump as links; a rebuilt tree has none
    if marshal::encode(&from_session(&session)) != raw {
        return Err(Fallback("respondus context Marshal links"));
    }
    if session.get("_rails").is_some() {
        return Err(Fallback("respondus context metadata envelope"));
    }
    Ok(Loaded::Session(session))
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
    if h.default.is_some() {
        return None;
    }
    let mut out = Vec::new();
    for (k, v) in &h.entries {
        let Value::Str(k) = k else { return None };
        out.push((SStr { bytes: k.bytes.clone(), enc: k.encoding }, to_sval(v)?));
    }
    Some(Session(out))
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
    Value::Hash(Rc::new(RHash {
        entries: s.0.iter().map(|(k, v)| (str_value(k), from_sval(v))).collect(),
        default: None,
    }))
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
        let Loaded::Session(back) = verify(&rstr, KEY).unwrap() else { panic!("invalid") };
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
            assert!(matches!(verify(&RStr { bytes: b, binary: false }, KEY), Ok(Loaded::Invalid)));
        }
    }
}
