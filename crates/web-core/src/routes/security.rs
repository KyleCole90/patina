//! The part of `routes::security` other areas use; the rest is in
//! rust/crates/web-auth/src/routes/security.rs.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use serde_json::{Map, Value, json};
use crate::api;
use crate::api::Fallback;

pub const KEY_NAMES: [&str; 3] = ["jwk-past.json", "jwk-present.json", "jwk-future.json"];

/// Public components of the rotating service keys, for token verification.
pub async fn public_keyset(
    pool: &canvas_db::PgPool, test_mode: bool, prefix: &str,
) -> Result<Vec<Value>, Fallback> {
    private_keys(pool, test_mode, prefix).await?.iter().map(public_jwk).collect()
}

pub async fn private_keys(pool: &canvas_db::PgPool, test_mode: bool, prefix: &str) -> Result<Vec<Value>, Fallback> {
    let proxy = crate::dynamic_settings::find(Some(prefix)).tree("store");
    let mut keys = Vec::new();
    for name in KEY_NAMES {
        let raw = proxy
            .fetch(Some(pool), test_mode, name, None)
            .await
            .map_err(|e| Fallback::raised("Diplomat::UnknownStatus", e.0))?;
        // `get_key`: `JSON::JWK.new(JSON.parse(value)) if value.present?`
        let Some(raw) = raw.filter(|v| !v.trim().is_empty()) else { continue };
        let jwk = crate::api::oj::parse(raw.as_bytes())
            .map_err(|error| Fallback::raised(error.class, error.message))?;
        keys.push(jwk.value.to_json());
    }
    Ok(keys)
}

/// How Ruby names a value of a `JSON::JWK` (a `HashWithIndifferentAccess`,
/// whose nested hashes convert too) in a `NoMethodError`.
pub fn jwk_receiver(v: &Value) -> &'static str {
    match v {
        Value::Null => "nil",
        Value::Bool(true) => "true",
        Value::Bool(false) => "false",
        Value::Number(n) if n.is_f64() => "an instance of Float",
        Value::Number(_) => "an instance of Integer",
        Value::String(_) => "an instance of String",
        Value::Array(_) => "an instance of Array",
        Value::Object(_) => "an instance of ActiveSupport::HashWithIndifferentAccess",
    }
}

pub fn no_method(method: &str, v: &Value) -> Fallback {
    Fallback::raised("NoMethodError", format!("undefined method '{method}' for {}", jwk_receiver(v)))
}

/// A JWK field. A JSON value that isn't an object becomes the
/// `HashWithIndifferentAccess`'s default (`Hash.new(value)`), so every
/// field reads as that value.
pub fn field<'a>(jwk: &'a Value, key: &str) -> Option<&'a Value> {
    match jwk {
        Value::Object(m) => m.get(key),
        Value::Null => None,
        // `JSON::JWK.new(String)` is `{k: value, kty: :oct}`
        Value::String(_) if key == "k" => Some(jwk),
        Value::String(_) => None,
        other => Some(other),
    }
    .filter(|v| !v.is_null())
}

/// `self[key]&.to_sym`.
pub fn sym<'a>(jwk: &'a Value, key: &str) -> Result<Option<&'a str>, Fallback> {
    if let Value::String(_) = jwk
        && key == "kty"
    {
        return Ok(Some("oct"));
    }
    match field(jwk, key) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(other) => Err(no_method("to_sym", other)),
    }
}

/// `Base64.urlsafe_decode64(self[key]) if self[key]`.
pub fn decoded(jwk: &Value, key: &str) -> Result<Option<Vec<u8>>, Fallback> {
    use base64::engine::general_purpose::STANDARD;
    match field(jwk, key) {
        None | Some(Value::Bool(false)) => Ok(None),
        Some(Value::String(s)) => {
            let std = if !s.ends_with('=') && s.len() % 4 != 0 {
                format!("{s}{}", "=".repeat(4 - s.len() % 4)).replace('-', "+").replace('_', "/")
            } else {
                s.replace('-', "+").replace('_', "/")
            };
            STANDARD.decode(std).map(Some).map_err(|_| Fallback::raised("ArgumentError", "invalid base64".into()))
        }
        Some(other) => Err(no_method("end_with?", other)),
    }
}

/// `private_jwk.to_key.public_key.to_jwk.merge(private_jwk.slice("alg", "use", "kid"))`.
/// Only an RSA key has a public JWK: json-jwt answers an EC key's
/// `public_key` (an `EC::Point`) with no `to_jwk`, and an `oct` key is a
/// string. RSA's `e` and `n` come back through `OpenSSL::BN`, so without
/// leading zero bytes; the stored `kid` replaces the thumbprint in place.
pub fn public_jwk(private: &Value) -> Result<Value, Fallback> {
    let kty = sym(private, "kty")?;
    if kty == Some("RSA") {
        let mut ints = Vec::new();
        for key in ["e", "n", "d", "p", "q", "dp", "dq", "qi"] {
            ints.push(decoded(private, key)?);
        }
        let (Some(e), Some(n)) = (ints[0].take(), ints[1].take()) else {
            return Err(Fallback::raised("TypeError", "Can't convert nil into Integer".into()));
        };
        let unsigned = |b: &[u8]| URL_SAFE_NO_PAD.encode(&b[b.iter().take_while(|x| **x == 0).count()..]);
        let (e, n) = (unsigned(&e), unsigned(&n));
        let Value::Object(fields) = private else { unreachable!("a non-hash JWK has no RSA kty") };
        // `JSON::JWK#calculate_default_kid` hashes the stored public fields
        // in RFC 7638 order when the stored `kid` is blank.
        let kid = fields.get("kid").filter(|v| **v != false && !api::Param::from_json((*v).clone()).blank()).cloned().unwrap_or_else(|| {
            let canonical = json!({"e": fields["e"], "kty": fields["kty"], "n": fields["n"]}).to_string();
            json!(URL_SAFE_NO_PAD.encode(Sha256::digest(canonical.as_bytes())))
        });
        let mut out = Map::new();
        out.insert("kty".into(), json!("RSA"));
        out.insert("e".into(), json!(e));
        out.insert("n".into(), json!(n));
        out.insert("kid".into(), kid);
        for k in ["alg", "use"] {
            if let Some(v) = fields.get(k) {
                out.insert(k.into(), v.clone());
            }
        }
        return Ok(Value::Object(out));
    }
    if sym(private, "kty")? == Some("EC") {
        let curve = ec_curve(sym(private, "crv")?)
            .ok_or_else(|| Fallback::raised("JSON::JWK::UnknownAlgorithm", "Unknown EC Curve".into()))?;
        let x = decoded(private, "x")?;
        let y = decoded(private, "y")?;
        decoded(private, "d")?;
        let x = x.ok_or_else(|| Fallback::nil_method("unpack"))?;
        let y = y.ok_or_else(|| Fallback::nil_method("unpack"))?;
        let point_error = |m: &str| Fallback::raised("OpenSSL::PKey::EC::Point::Error", format!("EC_POINT_bn2point: {m}"));
        match curve.on_curve(&[x, y].concat()) {
            None => return Err(point_error("invalid encoding")),
            Some(false) => return Err(point_error("point is not on curve")),
            Some(true) => {}
        }
        return Err(Fallback::raised(
            "NoMethodError",
            "undefined method 'to_jwk' for an instance of OpenSSL::PKey::EC::Point".into(),
        ));
    }
    if kty == Some("oct") {
        return Err(match field(private, "k") {
            Some(k) => no_method("public_key", k),
            None => Fallback::nil_method("public_key"),
        });
    }
    Err(Fallback::raised("JSON::JWK::UnknownAlgorithm", "Unknown Key Type".into()))
}

/// The curves `JSON::JWK#to_ec_key` names: `y^2 = x^3 + ax + b (mod p)`.
pub struct Curve {
    pub p: &'static str,
    pub a: &'static str,
    pub b: &'static str,
}

pub fn ec_curve(crv: Option<&str>) -> Option<Curve> {
    Some(match crv? {
        "P-256" => Curve {
            p: "ffffffff00000001000000000000000000000000ffffffffffffffffffffffff",
            a: "ffffffff00000001000000000000000000000000fffffffffffffffffffffffc",
            b: "5ac635d8aa3a93e7b3ebbd55769886bc651d06b0cc53b0f63bce3c3e27d2604b",
        },
        "P-384" => Curve {
            p: "fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffeffffffff0000000000000000ffffffff",
            a: "fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffeffffffff0000000000000000fffffffc",
            b: "b3312fa7e23ee7e4988e056be3f82d19181d9c6efe8141120314088f5013875ac656398d8a2ed19d2a85c8edd3ec2aef",
        },
        "P-521" => Curve {
            p: "01ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
            a: "01fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffc",
            b: "0051953eb9618e1c9a1f929a21a0b68540eea2da725b99b315f3b8b489918ef109e156193951ec7e937b1652c0bd3bb1bf073573df883d2c34f1ef451fd46b503f00",
        },
        "secp256k1" => Curve {
            p: "fffffffffffffffffffffffffffffffffffffffffffffffffffffffefffffc2f",
            a: "00",
            b: "07",
        },
        _ => return None,
    })
}

impl Curve {
    /// `EC_POINT_bn2point` on `04 || xy`: `None` for an encoding OpenSSL
    /// refuses (the wrong length, or a coordinate not below `p`).
    pub fn on_curve(&self, xy: &[u8]) -> Option<bool> {
        use rsa::BigUint;
        let int = |h: &str| BigUint::parse_bytes(h.as_bytes(), 16).expect("curve constants are hex");
        let (p, a, b) = (int(self.p), int(self.a), int(self.b));
        let len = p.to_bytes_be().len();
        if xy.len() != 2 * len {
            return None;
        }
        let x = BigUint::from_bytes_be(&xy[..len]);
        let y = BigUint::from_bytes_be(&xy[len..]);
        if x >= p || y >= p {
            return None;
        }
        Some((&y * &y) % &p == (&x * &x * &x + &a * &x + &b) % &p)
    }
}
