//! `AuthenticationProvider::OpenIDConnect#validate_signature` for a token
//! signed with a key from the provider's JWKS (`JSON::JWS#verify!` with a
//! `JSON::JWK::Set`): the key whose `kid` the token names, RSA (PKCS#1 v1.5
//! and PSS) or ECDSA P-256/P-384/P-521.

use base64::Engine as _;
use serde_json::{Map, Value};

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// How `verify!(jwks)` ended.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Verified {
    Ok,
    /// `JSON::JWK::Set::KidNotFound`
    KidNotFound,
    UnknownKey(&'static str),
    /// `JSON::JWS::VerificationFailed` (and its `UnexpectedAlgorithm`), with
    /// the exception's message.
    Failed(String),
}

/// `JSON::JWK::Set.new(JSON.parse(jwks))`: a `keys` array, an array of
/// keys, or one key. `None` for text that isn't JSON.
pub(super) fn parse_set(jwks: &str) -> Option<Vec<Map<String, Value>>> {
    let v: Value = serde_json::from_str(jwks).ok()?;
    let keys = match &v {
        Value::Object(o) => match o.get("keys") {
            Some(k) if !k.is_null() && k != &Value::Bool(false) => k.clone(),
            _ => v.clone(),
        },
        _ => v.clone(),
    };
    let list = match keys {
        Value::Array(a) => flatten(a),
        Value::Null => Vec::new(),
        other => vec![other],
    };
    Some(list.into_iter().filter_map(|k| if let Value::Object(o) = k { Some(o) } else { None }).collect())
}

fn flatten(a: Vec<Value>) -> Vec<Value> {
    a.into_iter()
        .flat_map(|v| match v {
            Value::Array(inner) => flatten(inner),
            v => vec![v],
        })
        .collect()
}

/// `token.verify!(jwks)`.
pub(super) fn verify(token: &str, header: &Value, keys: &[Map<String, Value>]) -> Verified {
    let kid = header.get("kid").filter(|k| !k.is_null() && *k != &Value::Bool(false));
    let Some(key) = kid.and_then(|kid| keys.iter().find(|k| k.get("kid").is_some_and(|x| x == kid))) else {
        return Verified::KidNotFound;
    };
    let failed = || Verified::Failed("JSON::JWS::VerificationFailed".into());
    let alg = header.get("alg").and_then(Value::as_str).unwrap_or("");
    let mut parts = token.rsplitn(2, '.');
    let (Some(sig), Some(input)) = (parts.next(), parts.next()) else { return failed() };
    let Ok(sig) = B64.decode(sig.trim_end_matches('=')) else { return failed() };
    let field = |name: &str| key.get(name).and_then(Value::as_str).and_then(|s| B64.decode(s.trim_end_matches('=')).ok());
    // json-jwt 1.17 resolves the selected JWK before dispatching on alg.
    match key.get("kty").and_then(Value::as_str) {
        Some("EC") => match key.get("crv").and_then(Value::as_str) {
            Some("P-256" | "P-384" | "P-521" | "secp256k1") => {}
            _ => return Verified::UnknownKey("Unknown EC Curve"),
        },
        Some("RSA" | "oct") => {}
        _ => return Verified::UnknownKey("Unknown Key Type"),
    }
    match alg {
        "RS256" | "RS384" | "RS512" | "PS256" | "PS384" | "PS512" => {
            let (Some(n), Some(e)) = (field("n"), field("e")) else { return failed() };
            if key.get("kty").and_then(Value::as_str) != Some("RSA") {
                return failed();
            }
            if rsa_verify(alg, &n, &e, input.as_bytes(), &sig) { Verified::Ok } else { failed() }
        }
        "ES512" => {
            use p521::ecdsa::{Signature, VerifyingKey, signature::Verifier};
            if key.get("kty").and_then(Value::as_str) != Some("EC")
                || key.get("crv").and_then(Value::as_str) != Some("P-521")
            {
                return failed();
            }
            let (Some(x), Some(y)) = (field("x"), field("y")) else { return failed() };
            if x.len() != 66 || y.len() != 66 {
                return failed();
            }
            let point = [&[4u8][..], &x, &y].concat();
            let Ok(pk) = VerifyingKey::from_sec1_bytes(&point) else { return failed() };
            let Ok(sig) = Signature::from_slice(&sig) else { return failed() };
            if pk.verify(input.as_bytes(), &sig).is_ok() { Verified::Ok } else { failed() }
        }
        "ES256" | "ES384" => {
            let (Some(x), Some(y)) = (field("x"), field("y")) else { return failed() };
            let (alg_ring, crv): (&ring::signature::EcdsaVerificationAlgorithm, &str) = match alg {
                "ES256" => (&ring::signature::ECDSA_P256_SHA256_FIXED, "P-256"),
                _ => (&ring::signature::ECDSA_P384_SHA384_FIXED, "P-384"),
            };
            if key.get("crv").and_then(Value::as_str) != Some(crv) {
                return failed();
            }
            let mut point = vec![4u8];
            point.extend_from_slice(&x);
            point.extend_from_slice(&y);
            let pk = ring::signature::UnparsedPublicKey::new(alg_ring, point);
            if pk.verify(input.as_bytes(), &sig).is_ok() { Verified::Ok } else { failed() }
        }
        _ => Verified::Failed("Unknown Signature Algorithm".into()),
    }
}

fn rsa_verify(alg: &str, n: &[u8], e: &[u8], msg: &[u8], sig: &[u8]) -> bool {
    use rsa::signature::Verifier;
    use sha2::{Sha256, Sha384, Sha512};
    let Ok(key) = rsa::RsaPublicKey::new(rsa::BigUint::from_bytes_be(n), rsa::BigUint::from_bytes_be(e)) else {
        return false;
    };
    macro_rules! check {
        ($m:ident, $h:ty) => {{
            let vk = rsa::$m::VerifyingKey::<$h>::new(key);
            match rsa::$m::Signature::try_from(sig) {
                Ok(s) => vk.verify(msg, &s).is_ok(),
                Err(_) => false,
            }
        }};
    }
    match alg {
        "RS256" => check!(pkcs1v15, Sha256),
        "RS384" => check!(pkcs1v15, Sha384),
        "RS512" => check!(pkcs1v15, Sha512),
        "PS256" => check!(pss, Sha256),
        "PS384" => check!(pss, Sha384),
        _ => check!(pss, Sha512),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets() {
        assert_eq!(parse_set(r#"{"keys":[{"kid":"a","kty":"RSA"}]}"#).unwrap().len(), 1);
        assert_eq!(parse_set(r#"[{"kid":"a"},{"kid":"b"}]"#).unwrap().len(), 2);
        assert_eq!(parse_set(r#"{"kid":"a","kty":"RSA"}"#).unwrap().len(), 1);
        assert!(parse_set("nope").is_none());
    }

    #[test]
    fn kid_lookup() {
        let keys = parse_set(r#"[{"kid":"a","kty":"RSA","n":"AQAB","e":"AQAB"}]"#).unwrap();
        let h = serde_json::json!({"alg": "RS256", "kid": "b"});
        assert_eq!(verify("x.y.z", &h, &keys), Verified::KidNotFound);
        let h = serde_json::json!({"alg": "RS256"});
        assert_eq!(verify("x.y.z", &h, &keys), Verified::KidNotFound);
        let h = serde_json::json!({"alg": "RS256", "kid": "a"});
        assert_eq!(verify("x.y.z", &h, &keys), Verified::Failed("JSON::JWS::VerificationFailed".into()));
    }
}
