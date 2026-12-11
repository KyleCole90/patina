//! `Canvas::Security.encrypt_password` / `decrypt_password`: AES-256-CBC
//! keyed by the first 32 hex digits of `SHA1(key + "_" + encryption_key)`,
//! with both halves stored as `Base64.encode64` text.

use aes::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
pub use sha1::Sha1;
use sha1::Digest;

fn cipher_key(key: &str, encryption_key: &str) -> [u8; 32] {
    let hex: String = Sha1::digest(format!("{key}_{encryption_key}").as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let mut out = [0u8; 32];
    out.copy_from_slice(&hex.as_bytes()[..32]);
    out
}

/// Ruby's `Base64.encode64`: lines of 60 characters, each ending in "\n".
pub fn encode64(bytes: &[u8]) -> String {
    let flat = STANDARD.encode(bytes);
    let mut out = String::with_capacity(flat.len() + flat.len() / 60 + 1);
    for chunk in flat.as_bytes().chunks(60) {
        out.push_str(std::str::from_utf8(chunk).expect("base64 is ASCII"));
        out.push('\n');
    }
    out
}

/// Ruby's `Base64.decode64` (`unpack1("m")`) exactly: skips characters
/// outside the alphabet, stops at `=`, and drops a trailing partial byte.
pub fn ruby_decode64(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => continue,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

/// Ruby's `Base64.decode64`, which skips anything outside the alphabet.
pub fn decode64(text: &str) -> Option<Vec<u8>> {
    let clean: String = text
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/'))
        .collect();
    let padded = format!("{clean}{}", "=".repeat((4 - clean.len() % 4) % 4));
    STANDARD.decode(padded).ok()
}

/// `encrypt_password(secret, key)` with the given IV: `[secret, salt]`.
pub fn encrypt_password(secret: &str, key: &str, encryption_key: &str, iv: [u8; 16]) -> (String, String) {
    let ct = cbc::Encryptor::<aes::Aes256>::new(&cipher_key(key, encryption_key).into(), &iv.into())
        .encrypt_padded_vec_mut::<Pkcs7>(secret.as_bytes());
    (encode64(&ct), encode64(&iv))
}

/// `decrypt_password(secret, salt, key)`, trying each encryption key in
/// turn; `None` where Rails raises.
pub fn decrypt_password(secret: &str, salt: &str, key: &str, encryption_keys: &[String]) -> Option<String> {
    let iv: [u8; 16] = decode64(salt)?.try_into().ok()?;
    let ct = decode64(secret)?;
    encryption_keys.iter().find_map(|ek| {
        let pt = cbc::Decryptor::<aes::Aes256>::new(&cipher_key(key, ek).into(), &iv.into())
            .decrypt_padded_vec_mut::<Pkcs7>(&ct)
            .ok()?;
        String::from_utf8(pt).ok()
    })
}

/// AES-128-CBC with PKCS#7 padding (used by JWE `A128CBC-HS256`).
pub fn aes128_cbc_pkcs7_encrypt(key: &[u8; 16], iv: &[u8; 16], plaintext: &[u8]) -> Vec<u8> {
    cbc::Encryptor::<aes::Aes128>::new(key.into(), iv.into()).encrypt_padded_vec_mut::<Pkcs7>(plaintext)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_wraps_like_ruby() {
        let keys = vec!["facdd3a131ddd8988b14f6e4e01039c93cfa0160".to_string()];
        let (ct, salt) = encrypt_password("WHATEVER PEOPLE", "instructure_slack_encrypted_key", &keys[0], [7; 16]);
        assert!(ct.ends_with('\n') && salt == "BwcHBwcHBwcHBwcHBwcHBw==\n");
        let back = decrypt_password(&ct, &salt, "instructure_slack_encrypted_key", &keys);
        assert_eq!(back.as_deref(), Some("WHATEVER PEOPLE"));
        assert_eq!(encode64(&[0u8; 50]).lines().next().unwrap().len(), 60);
    }
}
