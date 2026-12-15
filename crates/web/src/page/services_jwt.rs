//! `CanvasSecurity::ServicesJwt` (`gems/canvas_security/lib/canvas_security.rb`
//! and `services_jwt.rb`): HS256 JWS wrapped in a direct AES-256-GCM compact
//! JWE (`alg: "dir"`, `enc: "A256GCM"`), then standard base64 encoded.

use crate::api::Fallback;
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use hmac::{Hmac, Mac};
use serde_json::{Map, Value, json};
use sha2::Sha256;

/// Encodes `payload` as a Canvas symmetric encrypted Services JWT
/// (`CanvasSecurity.base64_encode(CanvasSecurity.create_encrypted_jwt(...))`).
pub fn encode_services_jwt(
    payload: &Value,
    signing_secret: &[u8],
    encryption_secret: &[u8; 32],
    environment: Option<&str>,
) -> String {
    let mut iv = [0u8; 12];
    getrandom::fill(&mut iv).expect("OS randomness");
    encode_services_jwt_with_iv(payload, signing_secret, encryption_secret, environment, &iv)
}

/// HS256 compact JWS (`{"typ":"JWT","alg":"HS256"}`).
pub fn sign_hs256_jws(payload: &Value, signing_secret: &[u8]) -> String {
    let jws_head = URL_SAFE_NO_PAD.encode(br#"{"typ":"JWT","alg":"HS256"}"#);
    let jws_body = URL_SAFE_NO_PAD.encode(payload.to_string().as_bytes());
    let signing_input = format!("{jws_head}.{jws_body}");
    let mut mac = Hmac::<Sha256>::new_from_slice(signing_secret).expect("any key length");
    mac.update(signing_input.as_bytes());
    let sig = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    format!("{signing_input}.{sig}")
}

/// Wraps a signed JWS in Canvas's direct AES-256-GCM compact JWE and
/// standard-base64 encodes it (`CanvasSecurity.base64_encode`).
pub fn encrypt_jws_to_services_jwt(
    jws: &str,
    encryption_secret: &[u8; 32],
    environment: Option<&str>,
) -> String {
    let mut iv = [0u8; 12];
    getrandom::fill(&mut iv).expect("OS randomness");
    encrypt_jws_with_iv(jws, encryption_secret, environment, &iv)
}

/// Standard-base64 encodes an unencrypted JWS (`CanvasSecurity.base64_encode`).
pub fn encode_unencrypted_jws(jws: &str) -> String {
    STANDARD.encode(jws.as_bytes())
}

pub(crate) async fn load_present_jwk(
    pool: &canvas_db::PgPool,
    test_mode: bool,
) -> Result<Option<(rsa::RsaPrivateKey, Option<String>)>, Fallback> {
    load_signing_key(pool, test_mode, "services-jwt").await
}

pub(crate) async fn load_signing_key(
    pool: &canvas_db::PgPool,
    test_mode: bool,
    prefix: &'static str,
) -> Result<Option<(rsa::RsaPrivateKey, Option<String>)>, Fallback> {
    let raw = crate::dynamic_settings::find(Some(prefix))
        .tree("store")
        .fetch(Some(pool), test_mode, "jwk-present.json", None)
        .await
        .map_err(|e| Fallback::raised("StandardError", format!("{e:?}")))?;
    let Some(raw) = raw.filter(|v| !v.trim().is_empty()) else {
        return Ok(None);
    };
    let jwk = serde_json::from_str::<Value>(&raw)
        .map_err(|e| Fallback::raised("JSON::ParserError", e.to_string()))?;
    // A present key must be usable as a private signing key. Only an
    // absent KeyStorage entry permits the CanvasSecurity default key.
    let Some(jwk) = jwk.as_object().filter(|m| m.get("kty").and_then(Value::as_str) == Some("RSA")) else {
        return Err(Fallback::raised("JSON::JWK::UnknownAlgorithm", "Unknown Key Type".into()));
    };
    if ["n", "e"].iter().any(|key| jwk.get(*key).is_none_or(Value::is_null)) {
        return Err(Fallback::raised("TypeError", "Can't convert nil into Integer".into()));
    }
    parse_private_rsa_jwk(jwk).map(Some)
        .ok_or_else(|| Fallback::raised("OpenSSL::PKey::RSAError", "private key needed".into()))
}

/// ServicesJwt.generate(encrypt: false) signs with the current RSA key,
/// or CanvasSecurity.jwt_encryption_key when KeyStorage returns nil.
pub(crate) async fn sign_unencrypted(
    pool: &canvas_db::PgPool,
    test_mode: bool,
    payload: &Value,
) -> Result<String, Fallback> {
    if let Some((priv_key, kid)) = load_present_jwk(pool, test_mode).await? {
        crate::inst_access::sign_rs256_jws(payload, &priv_key, kid.as_deref())
            .map_err(|e| Fallback::raised("OpenSSL::PKey::RSAError", e.to_string()))
    } else {
        let key = crate::security_yml::jwt_encryption_key()?;
        Ok(sign_hs256_jws(payload, key.as_bytes()))
    }
}

/// Parses an RSA private JWK stored in `services-jwt/jwk-present.json`.
pub fn parse_private_rsa_jwk(jwk: &Map<String, Value>) -> Option<(rsa::RsaPrivateKey, Option<String>)> {
    if jwk.get("kty").and_then(Value::as_str) != Some("RSA") {
        return None;
    }
    let dec = |k: &str| {
        let s = jwk.get(k)?.as_str()?;
        let bytes = urlsafe_decode64(s.as_bytes())?;
        Some(rsa::BigUint::from_bytes_be(&bytes))
    };
    let n = dec("n")?;
    let e = dec("e")?;
    let d = dec("d")?;
    let p = dec("p")?;
    let q = dec("q")?;
    let key = rsa::RsaPrivateKey::from_components(n, e, d, vec![p, q]).ok()?;
    let kid = jwk.get("kid").and_then(Value::as_str).map(str::to_string);
    Some((key, kid))
}

fn encode_services_jwt_with_iv(
    payload: &Value,
    signing_secret: &[u8],
    encryption_secret: &[u8; 32],
    environment: Option<&str>,
    iv: &[u8; 12],
) -> String {
    let jws = sign_hs256_jws(payload, signing_secret);
    encrypt_jws_with_iv(&jws, encryption_secret, environment, iv)
}

fn encrypt_jws_with_iv(
    jws: &str,
    encryption_secret: &[u8; 32],
    environment: Option<&str>,
    iv: &[u8; 12],
) -> String {
    // 2. JWE: alg=dir, enc=A256GCM (+ environment when present)
    let jwe_header = match environment {
        Some(env) => json!({ "alg": "dir", "enc": "A256GCM", "environment": env }),
        None => json!({ "alg": "dir", "enc": "A256GCM" }),
    };
    let protected = URL_SAFE_NO_PAD.encode(jwe_header.to_string().as_bytes());
    let (ciphertext, tag) = aes256_gcm_encrypt(
        encryption_secret,
        iv,
        protected.as_bytes(),
        jws.as_bytes(),
    );
    let jwe = format!(
        "{protected}..{}.{}.{}",
        URL_SAFE_NO_PAD.encode(iv),
        URL_SAFE_NO_PAD.encode(&ciphertext),
        URL_SAFE_NO_PAD.encode(tag),
    );

    // 3. Standard Base64 without newlines (`CanvasSecurity.base64_encode`)
    STANDARD.encode(jwe.as_bytes())
}

/// Generates a random RFC 4122 UUID v4 string (`SecureRandom.uuid`).
pub fn random_uuid_v4() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("OS randomness");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15],
    )
}

// ---------------------------------------------------------------------------
// Minimal FIPS-197 AES-256 + NIST SP 800-38D GCM (avoids adding crate deps)
// ---------------------------------------------------------------------------

const SBOX: [u8; 256] = [
    0x63, 0x7c, 0x77, 0x7b, 0xf2, 0x6b, 0x6f, 0xc5, 0x30, 0x01, 0x67, 0x2b, 0xfe, 0xd7, 0xab, 0x76,
    0xca, 0x82, 0xc9, 0x7d, 0xfa, 0x59, 0x47, 0xf0, 0xad, 0xd4, 0xa2, 0xaf, 0x9c, 0xa4, 0x72, 0xc0,
    0xb7, 0xfd, 0x93, 0x26, 0x36, 0x3f, 0xf7, 0xcc, 0x34, 0xa5, 0xe5, 0xf1, 0x71, 0xd8, 0x31, 0x15,
    0x04, 0xc7, 0x23, 0xc3, 0x18, 0x96, 0x05, 0x9a, 0x07, 0x12, 0x80, 0xe2, 0xeb, 0x27, 0xb2, 0x75,
    0x09, 0x83, 0x2c, 0x1a, 0x1b, 0x6e, 0x5a, 0xa0, 0x52, 0x3b, 0xd6, 0xb3, 0x29, 0xe3, 0x2f, 0x84,
    0x53, 0xd1, 0x00, 0xed, 0x20, 0xfc, 0xb1, 0x5b, 0x6a, 0xcb, 0xbe, 0x39, 0x4a, 0x4c, 0x58, 0xcf,
    0xd0, 0xef, 0xaa, 0xfb, 0x43, 0x4d, 0x33, 0x85, 0x45, 0xf9, 0x02, 0x7f, 0x50, 0x3c, 0x9f, 0xa8,
    0x51, 0xa3, 0x40, 0x8f, 0x92, 0x9d, 0x38, 0xf5, 0xbc, 0xb6, 0xda, 0x21, 0x10, 0xff, 0xf3, 0xd2,
    0xcd, 0x0c, 0x13, 0xec, 0x5f, 0x97, 0x44, 0x17, 0xc4, 0xa7, 0x7e, 0x3d, 0x64, 0x5d, 0x19, 0x73,
    0x60, 0x81, 0x4f, 0xdc, 0x22, 0x2a, 0x90, 0x88, 0x46, 0xee, 0xb8, 0x14, 0xde, 0x5e, 0x0b, 0xdb,
    0xe0, 0x32, 0x3a, 0x0a, 0x49, 0x06, 0x24, 0x5c, 0xc2, 0xd3, 0xac, 0x62, 0x91, 0x95, 0xe4, 0x79,
    0xe7, 0xc8, 0x37, 0x6d, 0x8d, 0xd5, 0x4e, 0xa9, 0x6c, 0x56, 0xf4, 0xea, 0x65, 0x7a, 0xae, 0x08,
    0xba, 0x78, 0x25, 0x2e, 0x1c, 0xa6, 0xb4, 0xc6, 0xe8, 0xdd, 0x74, 0x1f, 0x4b, 0xbd, 0x8b, 0x8a,
    0x70, 0x3e, 0xb5, 0x66, 0x48, 0x03, 0xf6, 0x0e, 0x61, 0x35, 0x57, 0xb9, 0x86, 0xc1, 0x1d, 0x9e,
    0xe1, 0xf8, 0x98, 0x11, 0x69, 0xd9, 0x8e, 0x94, 0x9b, 0x1e, 0x87, 0xe9, 0xce, 0x55, 0x28, 0xdf,
    0x8c, 0xa1, 0x89, 0x0d, 0xbf, 0xe6, 0x42, 0x68, 0x41, 0x99, 0x2d, 0x0f, 0xb0, 0x54, 0xbb, 0x16,
];

const RCON: [u8; 7] = [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40];

fn aes256_expand_key(key: &[u8; 32]) -> [[u8; 16]; 15] {
    let mut w = [[0u8; 4]; 60];
    for i in 0..8 {
        w[i] = [key[4 * i], key[4 * i + 1], key[4 * i + 2], key[4 * i + 3]];
    }
    for i in 8..60 {
        let mut temp = w[i - 1];
        if i % 8 == 0 {
            temp = [
                SBOX[temp[1] as usize] ^ RCON[i / 8 - 1],
                SBOX[temp[2] as usize],
                SBOX[temp[3] as usize],
                SBOX[temp[0] as usize],
            ];
        } else if i % 8 == 4 {
            temp = [
                SBOX[temp[0] as usize],
                SBOX[temp[1] as usize],
                SBOX[temp[2] as usize],
                SBOX[temp[3] as usize],
            ];
        }
        for j in 0..4 {
            w[i][j] = w[i - 8][j] ^ temp[j];
        }
    }
    let mut rk = [[0u8; 16]; 15];
    for r in 0..15 {
        for c in 0..4 {
            rk[r][4 * c..4 * c + 4].copy_from_slice(&w[4 * r + c]);
        }
    }
    rk
}

fn xtime(a: u8) -> u8 {
    (a << 1) ^ (if (a & 0x80) != 0 { 0x1b } else { 0 })
}

fn aes256_encrypt_block(rk: &[[u8; 16]; 15], input: &[u8; 16]) -> [u8; 16] {
    let mut s = *input;
    for i in 0..16 {
        s[i] ^= rk[0][i];
    }
    for r in 1..=14 {
        for b in &mut s {
            *b = SBOX[*b as usize];
        }
        // ShiftRows (column-major state)
        let t = s;
        s[1] = t[5];
        s[5] = t[9];
        s[9] = t[13];
        s[13] = t[1];
        s[2] = t[10];
        s[10] = t[2];
        s[6] = t[14];
        s[14] = t[6];
        s[3] = t[15];
        s[15] = t[11];
        s[11] = t[7];
        s[7] = t[3];
        if r < 14 {
            for c in 0..4 {
                let i = 4 * c;
                let (a0, a1, a2, a3) = (s[i], s[i + 1], s[i + 2], s[i + 3]);
                let u = a0 ^ a1 ^ a2 ^ a3;
                s[i] ^= u ^ xtime(a0 ^ a1);
                s[i + 1] ^= u ^ xtime(a1 ^ a2);
                s[i + 2] ^= u ^ xtime(a2 ^ a3);
                s[i + 3] ^= u ^ xtime(a3 ^ a0);
            }
        }
        for i in 0..16 {
            s[i] ^= rk[r][i];
        }
    }
    s
}

/// GF(2^128) multiplication per NIST SP 800-38D Algorithm 1.
fn ghash_mul(x: u128, y: u128) -> u128 {
    let mut z: u128 = 0;
    let mut v: u128 = y;
    for i in 0..128 {
        if ((x >> (127 - i)) & 1) != 0 {
            z ^= v;
        }
        let lsb = v & 1;
        v >>= 1;
        if lsb != 0 {
            v ^= 0xe100_0000_0000_0000_0000_0000_0000_0000;
        }
    }
    z
}

fn ghash_update(h: u128, state: &mut u128, data: &[u8]) {
    for chunk in data.chunks(16) {
        let mut block = [0u8; 16];
        block[..chunk.len()].copy_from_slice(chunk);
        *state ^= u128::from_be_bytes(block);
        *state = ghash_mul(*state, h);
    }
}

/// AES-256-GCM encryption (96-bit IV, 128-bit authentication tag).
pub fn aes256_gcm_encrypt(
    key: &[u8; 32],
    iv: &[u8; 12],
    aad: &[u8],
    plaintext: &[u8],
) -> (Vec<u8>, [u8; 16]) {
    let rk = aes256_expand_key(key);
    let h = u128::from_be_bytes(aes256_encrypt_block(&rk, &[0u8; 16]));

    let mut j0 = [0u8; 16];
    j0[..12].copy_from_slice(iv);
    j0[15] = 1;

    let mut ctr = j0;
    let mut ciphertext = Vec::with_capacity(plaintext.len());
    for chunk in plaintext.chunks(16) {
        let n = u32::from_be_bytes([ctr[12], ctr[13], ctr[14], ctr[15]]).wrapping_add(1);
        ctr[12..16].copy_from_slice(&n.to_be_bytes());
        let ks = aes256_encrypt_block(&rk, &ctr);
        for (i, &b) in chunk.iter().enumerate() {
            ciphertext.push(b ^ ks[i]);
        }
    }

    let mut ghash = 0u128;
    ghash_update(h, &mut ghash, aad);
    ghash_update(h, &mut ghash, &ciphertext);
    let mut len_block = [0u8; 16];
    len_block[..8].copy_from_slice(&((aad.len() as u64) * 8).to_be_bytes());
    len_block[8..].copy_from_slice(&((ciphertext.len() as u64) * 8).to_be_bytes());
    ghash ^= u128::from_be_bytes(len_block);
    ghash = ghash_mul(ghash, h);

    let s = u128::from_be_bytes(aes256_encrypt_block(&rk, &j0));
    let tag = (ghash ^ s).to_be_bytes();
    (ciphertext, tag)
}

/// `CanvasSecurity.base64_decode`: Ruby's lenient `Base64.decode64`, which
/// skips characters outside the alphabet and stops at `=`.
pub fn ruby_base64_decode(input: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = [0u8; 4];
    let mut n = 0usize;
    for b in input.bytes() {
        if b == b'=' {
            break;
        }
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        buf[n] = val;
        n += 1;
        if n == 4 {
            out.push((buf[0] << 2) | (buf[1] >> 4));
            out.push((buf[1] << 4) | (buf[2] >> 2));
            out.push((buf[2] << 6) | buf[3]);
            n = 0;
        }
    }
    if n >= 2 {
        out.push((buf[0] << 2) | (buf[1] >> 4));
    }
    if n >= 3 {
        out.push((buf[1] << 4) | (buf[2] >> 2));
    }
    out
}

/// AES-256-GCM decryption; `None` when the tag doesn't match
/// (`OpenSSL::Cipher::CipherError` on `final`).
pub fn aes256_gcm_decrypt(key: &[u8; 32], iv: &[u8; 12], aad: &[u8], ciphertext: &[u8], tag: &[u8; 16]) -> Option<Vec<u8>> {
    // CTR mode is its own inverse: encrypting the ciphertext yields the
    // plaintext, and the tag over the ciphertext is the one to check
    let rk = aes256_expand_key(key);
    let h = u128::from_be_bytes(aes256_encrypt_block(&rk, &[0u8; 16]));
    let mut j0 = [0u8; 16];
    j0[..12].copy_from_slice(iv);
    j0[15] = 1;
    let mut ghash = 0u128;
    ghash_update(h, &mut ghash, aad);
    ghash_update(h, &mut ghash, ciphertext);
    let mut len_block = [0u8; 16];
    len_block[..8].copy_from_slice(&((aad.len() as u64) * 8).to_be_bytes());
    len_block[8..].copy_from_slice(&((ciphertext.len() as u64) * 8).to_be_bytes());
    ghash ^= u128::from_be_bytes(len_block);
    ghash = ghash_mul(ghash, h);
    let expected = (ghash ^ u128::from_be_bytes(aes256_encrypt_block(&rk, &j0))).to_be_bytes();
    if expected.iter().zip(tag).fold(0u8, |d, (a, b)| d | (a ^ b)) != 0 {
        return None;
    }
    let (plain, _) = aes256_gcm_encrypt(key, iv, &[], ciphertext);
    Some(plain)
}

// ---------------------------------------------------------------------------
// Decoding: json-jwt 1.17's `JSON::JWT.decode` and `CanvasSecurity`'s
// `decode_jwt` / `decrypt_encrypted_jwt` / `verify_jwt`
// ---------------------------------------------------------------------------

/// What `JSON::JWT.decode` raises.
#[derive(Clone, Debug, PartialEq)]
pub enum JoseError {
    /// `JSON::JWT::InvalidFormat`, which the decode also raises for the
    /// `JSON::ParserError` and `ArgumentError` it rescues.
    InvalidFormat,
    /// `JSON::JWE::DecryptionFailed`.
    DecryptionFailed,
    /// Another `JSON::JWT::VerificationFailed`: (class, message).
    VerificationFailed(&'static str, &'static str),
    /// Another `StandardError`: (class, message).
    Raised(&'static str, String),
}

/// A decoded compact token.
#[derive(Debug)]
pub enum Jose {
    /// A verified JWS's claims (`JSON::JWS`).
    Jws(Map<String, Value>),
    /// A decrypted JWE's `plain_text` (`JSON::JWE`).
    Jwe(Vec<u8>),
}

/// `Base64.urlsafe_decode64`: pads a short segment, then decodes strictly.
fn urlsafe_decode64(seg: &[u8]) -> Option<Vec<u8>> {
    let mut s: Vec<u8> = seg.iter().map(|&b| match b {
        b'-' => b'+',
        b'_' => b'/',
        b => b,
    }).collect();
    if !seg.ends_with(b"=") && seg.len() % 4 != 0 {
        s.resize((seg.len() + 3) & !3, b'=');
    }
    STANDARD.decode(&s).ok()
}

/// `JSON.parse(segment).with_indifferent_access`.
fn json_object(raw: &[u8]) -> Result<Map<String, Value>, JoseError> {
    match serde_json::from_slice::<Value>(raw) {
        Ok(Value::Object(m)) => Ok(m),
        // `with_indifferent_access` on an Array or a scalar
        Ok(value) => Err(undefined_method("with_indifferent_access", &value)),
        Err(_) => Err(JoseError::InvalidFormat),
    }
}

fn undefined_method(method: &str, value: &Value) -> JoseError {
    let receiver = crate::api::raised::receiver(&crate::api::Param::from_json(value.clone()));
    JoseError::Raised("NoMethodError", format!("undefined method '{method}' for {receiver}"))
}

/// A header's `alg` or `enc` (`&.to_sym`).
fn header_word<'a>(header: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>, JoseError> {
    match header.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(value) => Err(undefined_method("to_sym", value)),
    }
}

fn hmac_digest(alg: &str, key: &[u8], input: &[u8]) -> Vec<u8> {
    fn run<M: Mac + hmac::digest::KeyInit>(key: &[u8], input: &[u8]) -> Vec<u8> {
        let mut m = <M as hmac::digest::KeyInit>::new_from_slice(key).expect("any key length");
        m.update(input);
        m.finalize().into_bytes().to_vec()
    }
    match alg {
        "HS384" => run::<Hmac<sha2::Sha384>>(key, input),
        "HS512" => run::<Hmac<sha2::Sha512>>(key, input),
        _ => run::<Hmac<Sha256>>(key, input),
    }
}

/// `JSON::JWT.decode(input, key)` for a compact token, with no `algorithms`
/// or `encryption_methods`; `key` `None` is Ruby's `nil`.
pub fn jose_decode(input: &[u8], key: Option<&[u8]>) -> Result<Jose, JoseError> {
    let segs: Vec<&[u8]> = input.split(|&b| b == b'.').collect();
    match segs.len() {
        3 => jws_decode(&segs, key),
        5 => jwe_decode(&segs, key),
        _ => Err(JoseError::InvalidFormat),
    }
}

/// Canvas::Security::JwtValidator, before the nonce check. LTI deep links
/// substitute iss/nonce for the ordinary sub/jti assertions.
pub(crate) fn validate_standard_claims(
    jwt: &Map<String, Value>, expected_aud: &str, now_secs: i64, subject: &str, nonce: &str,
) -> Vec<String> {
    validate_claims(jwt, &[expected_aud], now_secs, subject, nonce, false)
}

pub(crate) fn validate_claims(
    jwt: &Map<String, Value>, audiences: &[&str], now_secs: i64, subject: &str, nonce: &str, full_errors: bool,
) -> Vec<String> {
    let mut errs = Vec::new();
    let mut missing = Vec::new();
    let has = |k: &str| jwt.contains_key(k);
    if !has(subject) {
        missing.push("sub");
    }
    if !has("aud") {
        missing.push("aud");
    }
    if !has("exp") {
        missing.push("exp");
    }
    if !has("iat") {
        missing.push("iat");
    }
    if !has(nonce) {
        missing.push("jti");
    }
    if !has("iss") {
        missing.push("iss");
    }
    if !missing.is_empty() {
        errs.push(format!("the following assertions are missing: {}", missing.join(",")));
        return errs;
    }
    let aud_ok = match jwt.get("aud") {
        Some(Value::String(s)) => audiences.contains(&s.as_str()),
        Some(Value::Array(arr)) => arr.iter().any(|v| v.as_str().is_some_and(|s| audiences.contains(&s))),
        _ => false,
    };
    if !aud_ok {
        errs.push("the 'aud' is invalid".into());
        if !full_errors { return errs; }
    }
    let Some(exp) = jwt.get("exp").and_then(Value::as_f64) else {
        errs.push("the 'exp' must be a number".into());
        return errs;
    };
    if exp < now_secs as f64 {
        errs.push("the JWT has expired".into());
        if !full_errors { return errs; }
    }
    let Some(iat) = jwt.get("iat").and_then(Value::as_f64) else {
        errs.push("the 'iat' must be a number".into());
        return errs;
    };
    if iat < (now_secs - 300) as f64 {
        errs.push("the 'iat' must be less than 300 seconds old".into());
    }
    if iat > (now_secs + 30) as f64 {
        errs.push("the 'iat' must not be in the future".into());
    }
    errs
}

/// `JSON::JWS.decode_compact_serialized` up to `verify!`: header, claims
/// and signature.
pub(crate) fn jws_parts(segs: &[&[u8]]) -> Result<(Map<String, Value>, Map<String, Value>, Vec<u8>), JoseError> {
    let mut decoded: Vec<Vec<u8>> = segs.iter().map(|s| urlsafe_decode64(s)).collect::<Option<_>>().ok_or(JoseError::InvalidFormat)?;
    let header = json_object(&decoded[0])?;
    let claims = json_object(&decoded[1])?;
    Ok((header, claims, decoded.remove(2)))
}

/// `JSON::JWS.decode_compact_serialized` and `verify!`.
fn jws_decode(segs: &[&[u8]], key: Option<&[u8]>) -> Result<Jose, JoseError> {
    let (header, claims, signature) = jws_parts(segs)?;
    let signature = &signature;
    let alg = header_word(&header, "alg")?;
    if alg == Some("none") {
        if key.is_some() {
            return Err(JoseError::VerificationFailed("JSON::JWS::UnexpectedAlgorithm", "JSON::JWS::UnexpectedAlgorithm"));
        }
        return if signature.is_empty() {
            Ok(Jose::Jws(claims))
        } else {
            Err(JoseError::VerificationFailed("JSON::JWS::VerificationFailed", "JSON::JWS::VerificationFailed"))
        };
    }
    let failed = JoseError::VerificationFailed("JSON::JWS::VerificationFailed", "JSON::JWS::VerificationFailed");
    let Some(key) = key else {
        return Err(failed);
    };
    match alg {
        Some(a @ ("HS256" | "HS384" | "HS512")) => {
            // the signing input is the token's own first two segments
            let base_len = segs[0].len() + 1 + segs[1].len();
            let mut base = Vec::with_capacity(base_len);
            base.extend_from_slice(segs[0]);
            base.push(b'.');
            base.extend_from_slice(segs[1]);
            let expected = hmac_digest(a, key, &base);
            // `fixed_length_secure_compare` raises on a length mismatch, which `secure_compare` turns into false
            let same = expected.len() == signature.len()
                && expected.iter().zip(signature).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0;
            if same { Ok(Jose::Jws(claims)) } else { Err(failed) }
        }
        // `String#verify` on a secret
        Some("RS256" | "RS384" | "RS512" | "PS256" | "PS384" | "PS512" | "ES256" | "ES384" | "ES512" | "ES256K") => {
            let method = match alg {
                Some("PS256" | "PS384" | "PS512") => "verify_pss",
                Some("RS256" | "RS384" | "RS512") => "verify",
                _ => "group",
            };
            Err(undefined_method(method, &Value::String(String::new())))
        }
        _ => Err(JoseError::VerificationFailed("JSON::JWS::UnexpectedAlgorithm", "Unknown Signature Algorithm")),
    }
}

/// `JSON::JWE.decode_compact_serialized` and `decrypt!`.
fn jwe_decode(segs: &[&[u8]], key: Option<&[u8]>) -> Result<Jose, JoseError> {
    let decoded: Vec<Vec<u8>> = segs.iter().map(|s| urlsafe_decode64(s)).collect::<Option<_>>().ok_or(JoseError::DecryptionFailed)?;
    let header = json_object(&decoded[0])?;
    let (iv, cipher_text, tag) = (&decoded[2], &decoded[3], &decoded[4]);
    let alg = header_word(&header, "alg")?;
    let enc = header_word(&header, "enc")?;
    let key = key.ok_or(JoseError::Raised("TypeError", "no implicit conversion of nil into String".into()))?;
    let unwrapped;
    let cek = match alg {
        Some("dir") => key,
        Some("RSA1_5" | "RSA-OAEP") => return Err(JoseError::Raised(
            "NoMethodError", "undefined method 'private_decrypt' for an instance of String".into(),
        )),
        Some("A128KW" | "A256KW") => {
            unwrapped = canvas_core::security::aes_unwrap(key, &decoded[1]);
            match unwrapped.as_deref() {
                Some(cek) => cek,
                None if matches!(enc, Some("A128CBC-HS256" | "A256CBC-HS512")) =>
                    return Err(JoseError::Raised("NoMethodError", "undefined method 'length' for nil".into())),
                None => return Err(JoseError::Raised("TypeError", "no implicit conversion of nil into String".into())),
            }
        }
        Some(a @ ("ECDH-ES" | "ECDH-ES+A128KW" | "ECDH-ES+A256KW")) =>
            return Err(JoseError::Raised("NotImplementedError", format!("{a} not supported yet"))),
        _ => return Err(JoseError::VerificationFailed("JSON::JWE::UnexpectedAlgorithm", "Unknown Encryption Algorithm")),
    };
    match enc {
        Some(enc @ ("A128CBC-HS256" | "A256CBC-HS512")) => {
            // json-jwt verifies the MAC before checking the AES key or IV length.
            let (mac_key, encryption_key) = cek.split_at(cek.len() / 2);
            let (mac, len) = if enc == "A128CBC-HS256" { ("HS256", 16) } else { ("HS512", 32) };
            let bits = (segs[0].len() as u64 * 8).to_be_bytes();
            let input = [segs[0], iv, cipher_text, &bits].concat();
            let expected = hmac_digest(mac, mac_key, &input);
            if tag.len() != len || tag.iter().zip(&expected).fold(0u8, |d, (x, y)| d | (x ^ y)) != 0 {
                return Err(JoseError::DecryptionFailed);
            }
            if encryption_key.len() != len || iv.len() != 16 {
                return Err(JoseError::InvalidFormat);
            }
            canvas_core::security::aes_cbc_pkcs7_decrypt(encryption_key, iv, cipher_text)
                .map(Jose::Jwe).ok_or(JoseError::DecryptionFailed)
        }
        Some(enc @ ("A128GCM" | "A256GCM")) => {
            use ring::aead::{self, Aad, LessSafeKey, Nonce, UnboundKey};
            let alg = if enc == "A128GCM" { &aead::AES_128_GCM } else { &aead::AES_256_GCM };
            let key = UnboundKey::new(alg, cek).map_err(|_| JoseError::InvalidFormat)?;
            let nonce = Nonce::try_assume_unique_for_key(iv).map_err(|_| JoseError::InvalidFormat)?;
            if tag.len() != 16 {
                return Err(JoseError::DecryptionFailed);
            }
            let mut data = [cipher_text.as_slice(), tag].concat();
            let plain = LessSafeKey::new(key).open_in_place(nonce, Aad::from(segs[0]), &mut data)
                .map_err(|_| JoseError::DecryptionFailed)?;
            Ok(Jose::Jwe(plain.to_vec()))
        }
        _ => Err(JoseError::VerificationFailed("JSON::JWE::UnexpectedAlgorithm", "Unknown Encryption Algorithm")),
    }
}

/// Why `CanvasSecurity` refused a token, or what it let propagate.
#[derive(Clone, Debug, PartialEq)]
pub enum TokenError {
    /// `CanvasSecurity::TokenExpired`.
    Expired,
    /// `CanvasSecurity::InvalidToken`.
    Invalid,
    /// `JSON::JWT::InvalidFormat`, which `decrypt_encrypted_jwt` lets through.
    InvalidFormat,
    /// Any other exception that propagates: (class, message).
    Raised(&'static str, String),
}

/// A numeric claim as `timestamp_as_integer` compares it; `Ok(None)` when
/// it isn't `present?`.
fn timestamp(claims: &Map<String, Value>, key: &str, comparison: i64) -> Result<Option<f64>, TokenError> {
    match claims.get(key) {
        None | Some(Value::Null | Value::Bool(false)) => Ok(None),
        Some(Value::String(s)) if s.trim().is_empty() => Ok(None),
        Some(Value::Array(a)) if a.is_empty() => Ok(None),
        Some(Value::Object(o)) if o.is_empty() => Ok(None),
        Some(Value::Number(n)) => Ok(n.as_f64()),
        // comparing a String, true, an Array or a Hash with an Integer raises
        Some(Value::String(_)) => Err(TokenError::Raised("ArgumentError", format!("comparison of String with {comparison} failed"))),
        Some(Value::Object(_)) => Err(TokenError::Raised("TypeError", "no implicit conversion of Integer into Hash".into())),
        Some(v) => {
            let op = if key == "exp" { "<" } else { ">" };
            let receiver = crate::api::raised::receiver(&crate::api::Param::from_json(v.clone()));
            Err(TokenError::Raised("NoMethodError", format!("undefined method '{op}' for {receiver}")))
        }
    }
}

/// `CanvasSecurity.verify_jwt`.
pub fn verify_jwt(claims: &Map<String, Value>, now: i64, ignore_expiration: bool) -> Result<(), TokenError> {
    let mut verification_time = now as f64;
    if let Some(iat) = timestamp(claims, "iat", now)?
        && iat > now as f64
        && iat < (now + 300) as f64
    {
        verification_time = iat;
    }
    // `verification_time.to_i`
    let vt = verification_time.trunc();
    if !ignore_expiration && timestamp(claims, "exp", vt as i64)?.is_some_and(|exp| exp < vt) {
        return Err(TokenError::Expired);
    }
    if timestamp(claims, "nbf", vt as i64)?.is_some_and(|nbf| nbf > vt) {
        return Err(TokenError::Invalid);
    }
    Ok(())
}

/// `CanvasSecurity.decode_jwt(token, keys)`: `keys` already has
/// `jwt_encryption_keys` appended.
pub fn decode_jwt(token: &[u8], keys: &[Option<&[u8]>], now: i64) -> Result<Map<String, Value>, TokenError> {
    for key in keys {
        match jose_decode(token, *key) {
            Ok(Jose::Jws(claims)) => {
                return match verify_jwt(&claims, now, false) {
                    Ok(()) => Ok(claims),
                    Err(TokenError::Expired) => Err(TokenError::Expired),
                    // `rescue => e` turns any other error into InvalidToken
                    Err(_) => Err(TokenError::Invalid),
                };
            }
            // `verify_jwt` reads `body[:iat]`, which a JWE doesn't answer
            Ok(Jose::Jwe(_)) => return Err(TokenError::Invalid),
            Err(JoseError::VerificationFailed(..) | JoseError::DecryptionFailed) => continue,
            // every other StandardError becomes InvalidToken
            Err(_) => return Err(TokenError::Invalid),
        }
    }
    Err(TokenError::Invalid)
}

/// The services JWT secrets: `Rails.application.credentials.canvas_security`.
#[derive(Clone, Debug, Default)]
pub struct Secrets {
    pub signing: Option<Vec<u8>>,
    pub previous_signing: Option<Vec<u8>>,
    pub encryption: Option<Vec<u8>>,
}

impl Secrets {
    /// The credentials, with the test harness's `RcsCredentials` override
    /// (`X-Canvas-Test-Rcs-Host`, `stub_rcs_config`) of the signing and
    /// encryption secrets.
    pub fn load(test_mode: bool, rcs_host: bool) -> Secrets {
        let creds = crate::inst_access::credentials_section("canvas_security", test_mode);
        let get = |k: &str| creds.as_ref().and_then(|c| c[k].as_str()).map(|s| s.as_bytes().to_vec());
        if test_mode && rcs_host {
            let test = Some(super::rce::TEST_RCS_SECRET.to_vec());
            return Secrets { signing: test.clone(), previous_signing: get("signing_secret_deprecated"), encryption: test };
        }
        Secrets {
            signing: get("signing_secret"),
            previous_signing: get("signing_secret_deprecated"),
            encryption: get("encryption_secret"),
        }
    }
}

/// The outer encrypted envelope is shared by LTI sourcedids and services
/// tokens. Only ServicesJwt accepts a rotated RSA signing key.
fn envelope(token: &[u8], secrets: &Secrets) -> Result<Vec<u8>, TokenError> {
    match jose_decode(token, secrets.encryption.as_deref()) {
        Ok(Jose::Jwe(plain)) => Ok(plain),
        Ok(Jose::Jws(_)) => Err(TokenError::Raised("NoMethodError", "undefined method 'plain_text' for an instance of JSON::JWS".into())),
        Err(JoseError::DecryptionFailed) => Err(TokenError::Invalid),
        Err(JoseError::InvalidFormat) => Err(TokenError::InvalidFormat),
        Err(JoseError::VerificationFailed(c, m)) => Err(TokenError::Raised(c, m.into())),
        Err(JoseError::Raised(c, m)) => Err(TokenError::Raised(c, m)),
    }
}

pub fn decrypt(
    token: &[u8], secrets: &Secrets, now: i64, ignore_expiration: bool,
) -> Result<Map<String, Value>, TokenError> {
    verify_inner(&envelope(token, secrets)?, secrets, now, ignore_expiration, &[])
}

pub(crate) async fn decrypt_service(
    pool: &canvas_db::PgPool, test_mode: bool, token: &[u8], secrets: &Secrets, now: i64, ignore_expiration: bool,
) -> Result<Result<Map<String, Value>, TokenError>, Fallback> {
    let plain = match envelope(token, secrets) {
        Ok(p) => p,
        Err(e) => return Ok(Err(e)),
    };
    // Most tokens use the symmetric pair. Read the public set only for RSA.
    let header = plain.split(|&b| b == b'.').next().and_then(urlsafe_decode64)
        .and_then(|h| serde_json::from_slice::<Value>(&h).ok());
    let keys = if header.as_ref().is_some_and(|h| h["alg"] == "RS256") {
        crate::routes::security::public_keyset(pool, test_mode, "services-jwt").await?
    } else {
        Vec::new()
    };
    Ok(verify_inner(&plain, secrets, now, ignore_expiration, &keys))
}

fn verify_inner(
    plain: &[u8], secrets: &Secrets, now: i64, ignore_expiration: bool, keys: &[Value],
) -> Result<Map<String, Value>, TokenError> {
    let segs: Vec<&[u8]> = plain.split(|&b| b == b'.').collect();
    if segs.len() == 5 {
        // JSON::JWT.decode with :skip_verification still decrypts a nested JWE.
        return Err(TokenError::Raised("TypeError", "no implicit conversion of Symbol into String".into()));
    }
    if segs.len() != 3 {
        return Err(TokenError::InvalidFormat);
    }
    let (header, claims, signature) = match jws_parts(&segs) {
        Ok(parts) => parts,
        Err(JoseError::Raised(c, m)) => return Err(TokenError::Raised(c, m)),
        Err(_) => return Err(TokenError::InvalidFormat),
    };
    let input = &plain[..segs[0].len() + 1 + segs[1].len()];
    let valid = match header.get("alg").and_then(Value::as_str) {
        Some("HS256") => [secrets.signing.as_deref(), secrets.previous_signing.as_deref()]
            .into_iter().flatten().any(|key| {
                let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("any key length");
                mac.update(input);
                mac.verify_slice(&signature).is_ok()
            }),
        Some("RS256") => keys.iter().filter(|k| k["kty"] == "RSA").any(|k| {
            let component = |name: &str| {
                let bytes = urlsafe_decode64(k[name].as_str()?.as_bytes())?;
                Some(rsa::BigUint::from_bytes_be(&bytes))
            };
            let (Some(n), Some(e)) = (component("n"), component("e")) else { return false };
            rsa::RsaPublicKey::new(n, e).is_ok_and(|key| crate::inst_access::verify_rsa("RS256", &key, input, &signature))
        }),
        _ => false,
    };
    if !valid {
        return Err(TokenError::Invalid);
    }
    verify_jwt(&claims, now, ignore_expiration)?;
    Ok(claims)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assertions_differ_for_signed_oembed_and_deep_linking() {
        let jwt = json!({"iss":"tool","aud":["canvas","other"],"iat":100,"exp":200,"nonce":"abc"});
        let claims = jwt.as_object().unwrap();
        assert!(validate_standard_claims(claims, "canvas", 110, "iss", "nonce").is_empty());
        assert_eq!(validate_standard_claims(claims, "canvas", 110, "sub", "jti"),
            ["the following assertions are missing: sub,jti"]);
        assert_eq!(validate_standard_claims(claims, "canvas", 201, "iss", "nonce"), ["the JWT has expired"]);
    }

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    /// `CanvasSecurity.base64_encode(create_jwt({user_token: ServicesJwt.generate({sub:}, base64: false, symmetric: true)}))`
    /// from Rails with the test RCS secret for both keys.
    const RAILS_WRAPPED: &str = "ZXlKMGVYQWlPaUpLVjFRaUxDSmhiR2NpT2lKSVV6STFOaUo5LmV5SjFjMlZ5WDNSdmEyVnVJam9pWlhsS2FHSkhZMmxQYVVwcllWaEphVXhEU214aWJVMXBUMmxLUWsxcVZUSlNNRTVPU1dsM2FWcFhOVEpoV0VwMlltMHhiR0p1VVdsUGFVb3dXbGhPTUVsdU1DNHVabk0wT0ZObE16UnJWRk5MT1ZCTE55NXBiMnA2U0RoUWIwaFlVWHBWU2tOTlJHdHNaRFpVU25OVVNFMHRhMVpTU0dOUlRWbDBTbFZzTmpkVk1WVjJkekJEVWxBNE1tZGZkRzF3T0VnemJUUm5XRlZFV1RaM1p5MHhaVXRQTTJaT1dVdG9hakpOV1hvNFVGQnRValJEUlRsRGJHTnpRMjQyUnpoR2VIZG5ibkJ5Um5Od2JrVXlkR0pwT0ZCTWRqWjVVbGhHYXpNM01qaFZVa2xaUjJsU1YzQnJZVEZZT1RsaFpuVklNMWRNWVZKc2NuRkZVVzVYUmswM1JHVnFTRnB1V0VSRGRqRkRSV3RLU0doYWFHUkpjams1ZUhBeWNHNVFUVFZWTURSS1MzbE1YMDlVUzJ3Mk9GaDRNemhGYlVzelFuRjNNakJNWWt0MFVVSjZVWEJrZEVJM2RrMDFXRTAwWVRKMWRHaE5PWGR0V2toQk9EZHBkV2x0UTFod05XWTJlblZ6ZUdoa1RXMXpURnAyUVZaT1ZEWnViVUl4WkhkbVJXWnFabFUwVUZnemNGbG9iVmxRV0RkU1JWTkhaVVkxVDFOYWRsSnNSRnBtWjFkZmVTMVlialZoY3pOSU9VeFpUVVZTVW1vMWJXbHdlR1paUTJReWJVUkdWamR6UVhOM1VFSnllbEJCWnpGaU5rUmplV2xWUTJ0aGVsQlllRTVTWlhJeE9FdHhXR3BQUWtWamNrMW9SREExZGxsaU5WWTNPVWx0VmpKYVpraEllbXRTV1RoS1dsUkJjVXhDWVd0MGVVZGxibXhCTjBWdmFVOUlNMWxTVVUxRU5XSTFXbkpVY1ZCTVlYazFUMHRNZVZoMFVGTlNNWEpYTkd4cmQweHRibGRMYVVobGRYSkJhblZZTTJGQlZtdHZaekp4VjNWS2JtWXdORFZYY0dSaFUwSjJVWFpRUTB0NGExVlhaak4wUkhsRmEweFhiVkZqWDNob2RHaFJUVnBIVFY5WmVqUk1aSFJVVG5kaFZFRktaMVkxVmtweE1XdzVVREZHUWxKWVVFRmpiWGxDYlV4MmExOXRlRk5DUTNwbWFsRkdXRTlNUWpCVlpXUXRTamxXVkdaMk4xcE1hRzlyV1VsUVJYb3ROM3BIT0ZnME5UaHJNMFZ3UzNBeFZUUnpaVXR0Y1dkTE9EUkphWHB6TkRsdU5qZGFUek5hVlV3NE1VbHlWMEpwYmpGdFRucEZOUzB5VDJSblpEZEtYMUZHVWpGUmVqUm9NbTlKYUVjNGNXZEpjMmxMTVZSTVh6VnZUbVphVW5CUmFtNXdZMHhSWnkxcE9ITlhlbU53YkZsbWJXOVVTWFU0TWtsT1REZHJaRkJSVlZFeU9URnhNMkp4WWkxU1lpMUpjV05SYmpkZmVqWTJTbU52U1V0dE4xSlpTRUZCYldKUFFscGhRVXBLUjNCWU1FRk1hamRmUVM1cVFqWjRVR2Q2UzBOdGRXbzRlRlZOYUhOWE5ITkJJbjAuandETnJaWjhRMmVKei1jbWFPVlFLNElOV3JoeXlHa0FMM0VXRGMwQmpPOA==";
    /// `CanvasSecurity.base64_encode(CanvasSecurity.create_jwt(payload, nil, secret))`: a JWS, no JWE.
    const RAILS_JWS: &str = "ZXlKMGVYQWlPaUpLVjFRaUxDSmhiR2NpT2lKSVV6STFOaUo5LmV5SnBjM01pT2lKRFlXNTJZWE1pTENKaGRXUWlPbHNpU1c1emRISjFZM1IxY21VaVhTd2laWGh3SWpveE56azJOelF6TWpFMExDSnVZbVlpT2pFM09UWTNNemsxT0RRc0ltbGhkQ0k2TVRjNU5qY3pPVFl4TkN3aWFuUnBJam9pWWpOa01UWTNZMkV0T0RBMk1DMDBNMkkyTFdFME9HSXROV1EwT1dWaVlXRTFaRE5rSWl3aWMzVmlJam95TmpRd09Td2laRzl0WVdsdUlqb2lZMkZ1ZG1GekxYUmxjM1F0YzJWeWRtVnlMVEU2TXpBd01DSXNJbmR2Y210bWJHOTNjeUk2V3lKeWFXTm9YMk52Ym5SbGJuUWlMQ0oxYVNKZGZRLkliRmpMZU5vTno4VnpGZFVXaHRyRnJKWWZKWDZnY3hCcUlKMm02ZlpzbU0=";
    const SECRET: &[u8; 32] = b"astringthatisactually32byteslong";

    fn test_secrets() -> Secrets {
        Secrets { signing: Some(SECRET.to_vec()), previous_signing: None, encryption: Some(SECRET.to_vec()) }
    }

    #[test]
    fn decodes_a_rails_wrapped_token() {
        let raw = ruby_base64_decode(RAILS_WRAPPED);
        let wrapper = decode_jwt(&raw, &[Some(SECRET)], 0).unwrap();
        let user_token = wrapper["user_token"].as_str().unwrap();
        // far past `exp`, which only `ignore_expiration` allows
        let claims = decrypt(user_token.as_bytes(), &test_secrets(), 4_000_000_000, true).unwrap();
        assert!(claims["sub"].as_i64().is_some());
        assert_eq!(decrypt(user_token.as_bytes(), &test_secrets(), 4_000_000_000, false), Err(TokenError::Expired));
        // another signing secret: the wrapper doesn't verify, nor the inner JWS
        assert_eq!(decode_jwt(&raw, &[Some(b"b".repeat(32).as_slice()), None], 0), Err(TokenError::Invalid));
        let other = Secrets { signing: Some(b"b".repeat(32)), ..test_secrets() };
        assert_eq!(decrypt(user_token.as_bytes(), &other, 4_000_000_000, true), Err(TokenError::Invalid));
        // no encryption secret: `cipher.key = nil`
        let none = Secrets { encryption: None, ..test_secrets() };
        assert!(matches!(decrypt(user_token.as_bytes(), &none, 0, true), Err(TokenError::Raised("TypeError", _))));
    }

    #[test]
    fn round_trips_its_own_tokens() {
        // at 60 the iat (within 300 seconds) is the verification time
        let payload = json!({ "sub": 1, "exp": 200, "nbf": 120, "iat": 100 });
        let b64 = encode_services_jwt_with_iv(&payload, SECRET, SECRET, Some("test"), &[3u8; 12]);
        let raw = ruby_base64_decode(&b64);
        assert_eq!(decrypt(&raw, &test_secrets(), 150, false).unwrap()["sub"], 1);
        assert_eq!(decrypt(&raw, &test_secrets(), 201, false), Err(TokenError::Expired));
        assert_eq!(decrypt(&raw, &test_secrets(), 60, false), Err(TokenError::Invalid));
        // a flipped tag byte
        let mut bad = raw.clone();
        let n = bad.len() - 2;
        bad[n] = if bad[n] == b'A' { b'B' } else { b'A' };
        assert_eq!(decrypt(&bad, &test_secrets(), 150, false), Err(TokenError::Invalid));
    }

    #[test]
    fn raises_what_json_jwt_raises() {
        assert_eq!(decrypt(b"a.b.c.d.e", &test_secrets(), 0, true), Err(TokenError::Invalid));
        assert_eq!(decrypt(b"a.b.c", &test_secrets(), 0, true), Err(TokenError::InvalidFormat));
        assert_eq!(decrypt(b"1~abc", &test_secrets(), 0, true), Err(TokenError::InvalidFormat));
        assert!(matches!(
            decrypt(&ruby_base64_decode(RAILS_JWS), &test_secrets(), 0, true),
            Err(TokenError::Raised("NoMethodError", _))
        ));
        let nil_key = Secrets { encryption: None, ..test_secrets() };
        assert!(matches!(
            decrypt(&ruby_base64_decode(RAILS_JWS), &nil_key, 0, true),
            Err(TokenError::Raised("JSON::JWS::VerificationFailed", _))
        ));
        // an access token is no JWT
        assert_eq!(decode_jwt(&ruby_base64_decode("1~headertok"), &[None, Some(SECRET)], 0), Err(TokenError::Invalid));
    }

    #[test]
    fn verify_jwt_reads_iat_exp_and_nbf() {
        let c = |v: Value| v.as_object().unwrap().clone();
        assert_eq!(verify_jwt(&c(json!({ "exp": 99 })), 100, false), Err(TokenError::Expired));
        assert_eq!(verify_jwt(&c(json!({ "exp": 99 })), 100, true), Ok(()));
        // an `iat` up to 5 minutes ahead moves the clock forward
        assert_eq!(verify_jwt(&c(json!({ "iat": 250, "nbf": 200 })), 100, false), Ok(()));
        assert_eq!(verify_jwt(&c(json!({ "iat": 400, "nbf": 200 })), 100, false), Err(TokenError::Invalid));
        assert_eq!(verify_jwt(&c(json!({ "exp": "", "nbf": null })), 100, false), Ok(()));
    }

    #[test]
    fn nist_sp800_38d_aes256_gcm_test_cases() {
        // Test Case 14: all-zero key/iv/pt(16), empty aad
        let (ct, tag) = aes256_gcm_encrypt(&[0u8; 32], &[0u8; 12], &[], &[0u8; 16]);
        assert_eq!(ct, unhex("cea7403d4d606b6e074ec5d3baf39d18"));
        assert_eq!(tag.as_slice(), unhex("d0d1c8a799996bf0265b98b5d48ab919").as_slice());

        // Test Case 16: non-empty AAD + 60-byte plaintext
        let key: [u8; 32] = unhex("feffe9928665731c6d6a8f9467308308feffe9928665731c6d6a8f9467308308")
            .try_into()
            .unwrap();
        let iv: [u8; 12] = unhex("cafebabefacedbaddecaf888").try_into().unwrap();
        let aad = unhex("feedfacedeadbeeffeedfacedeadbeefabaddad2");
        let pt = unhex(
            "d9313225f88406e5a55909c5aff5269a\
             86a7a9531534f7da2e4c303d8a318a72\
             1c3c0c95956809532fcf0e2449a6b525\
             b16aedf5aa0de657ba637b39",
        );
        let expected_ct = unhex(
            "522dc1f099567d07f47f37a32a84427d\
             643a8cdcbfe5c0c97598a2bd2555d1aa\
             8cb08e48590dbb3da7b08b1056828838\
             c5f61e6393ba7a0abcc9f662",
        );
        let expected_tag = unhex("76fc6ece0f4e1768cddf8853bb2d551b");
        let (ct, tag) = aes256_gcm_encrypt(&key, &iv, &aad, &pt);
        assert_eq!(ct, expected_ct);
        assert_eq!(tag.as_slice(), expected_tag.as_slice());
    }

    #[test]
    fn services_jwt_envelope_matches_ruby_shape() {
        let secret = b"astringthatisactually32byteslong";
        let payload = json!({
            "sub": 10_000_000_000_001i64,
            "user_uuid": "u-1",
            "domain": "127.0.0.1:3000",
        });
        let b64 = encode_services_jwt_with_iv(&payload, secret, secret, Some("test"), &[7u8; 12]);
        let jwe = String::from_utf8(STANDARD.decode(&b64).unwrap()).unwrap();
        let parts: Vec<&str> = jwe.split('.').collect();
        assert_eq!(parts.len(), 5);
        assert_eq!(parts[1], "");
        let hdr = String::from_utf8(URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
        assert_eq!(hdr, r#"{"alg":"dir","enc":"A256GCM","environment":"test"}"#);
        assert_eq!(URL_SAFE_NO_PAD.decode(parts[2]).unwrap().len(), 12);
        assert_eq!(URL_SAFE_NO_PAD.decode(parts[4]).unwrap().len(), 16);
    }
}
