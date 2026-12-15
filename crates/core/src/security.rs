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

/// RFC 3394 key unwrapping for JSON::JWE. The key-encrypting key,
/// rather than the alg header, determines the AES key size in AESKeyWrap.
pub fn aes_unwrap(kek: &[u8], ciphertext: &[u8]) -> Option<Vec<u8>> {
    use aes::cipher::KeyInit;
    if ciphertext.len() < 24 || ciphertext.len() % 8 != 0 {
        return None;
    }
    match kek.len() {
        16 => unwrap_with(aes::Aes128::new_from_slice(kek).ok()?, ciphertext),
        24 => unwrap_with(aes::Aes192::new_from_slice(kek).ok()?, ciphertext),
        32 => unwrap_with(aes::Aes256::new_from_slice(kek).ok()?, ciphertext),
        _ => None,
    }
}

fn unwrap_with(
    cipher: impl aes::cipher::BlockDecrypt<BlockSize = aes::cipher::consts::U16>,
    ciphertext: &[u8],
) -> Option<Vec<u8>> {
    let mut a = u64::from_be_bytes(ciphertext[..8].try_into().ok()?);
    let mut out = ciphertext[8..].to_vec();
    let n = out.len() / 8;
    for t in (1..=6 * n).rev() {
        let i = (t - 1) % n * 8;
        let mut block = aes::Block::default();
        block[..8].copy_from_slice(&(a ^ t as u64).to_be_bytes());
        block[8..].copy_from_slice(&out[i..i + 8]);
        cipher.decrypt_block(&mut block);
        a = u64::from_be_bytes(block[..8].try_into().ok()?);
        out[i..i + 8].copy_from_slice(&block[8..]);
    }
    (a == 0xa6a6a6a6a6a6a6a6).then_some(out)
}

/// Decrypt a CBC payload only after authenticating the JWE tag.
pub fn aes_cbc_pkcs7_decrypt(key: &[u8], iv: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    match key.len() {
        16 => cbc::Decryptor::<aes::Aes128>::new_from_slices(key, iv).ok()?.decrypt_padded_vec_mut::<Pkcs7>(data).ok(),
        32 => cbc::Decryptor::<aes::Aes256>::new_from_slices(key, iv).ok()?.decrypt_padded_vec_mut::<Pkcs7>(data).ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3394_section_4_1() {
        let kek: Vec<u8> = (0..16).collect();
        let mut wrapped = [0x1f, 0xa6, 0x8b, 0x0a, 0x81, 0x12, 0xb4, 0x47,
                           0xae, 0xf3, 0x4b, 0xd8, 0xfb, 0x5a, 0x7b, 0x82,
                           0x9d, 0x3e, 0x86, 0x23, 0x71, 0xd2, 0xcf, 0xe5];
        let expected: Vec<u8> = (0..16).map(|i| i * 17).collect();
        assert_eq!(aes_unwrap(&kek, &wrapped), Some(expected));
        wrapped[7] ^= 1;
        assert_eq!(aes_unwrap(&kek, &wrapped), None);
    }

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
