//! Cryptographic primitives for route group `auth`:
//! - `ScryptProvider("4000$8$1$")` (`lib/scrypt_provider.rb`, `scrypt` gem)
//! - `Authlogic::CryptoProviders::Sha512` (20-round hex SHA-512)
//! - `{SSHA}` (`Pseudonym#valid_ssha?`)
//! - `CanvasSlug.generate` (`gems/canvas_slug/lib/canvas_slug.rb`)
//! - Constant-time comparison (`secure_compare`)
//! - `Pseudonym.normalize` (ASCII fast path + RFC 4518 ignorable/space handling)

pub use canvas_web_core::routes::auth::crypto::*;
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use hmac::Mac;
use sha2::{Digest, Sha256};

/// `SecureRandom.uuid` (UUID v4).
pub fn random_uuid() -> String {
    let mut b = random_bytes::<16>();
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

/// `Canvas::OAuth::PKCE.valid_code_verifier?` (`S256`).
pub fn pkce_s256(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

// ============================================================================
// CanvasSecurity.encrypt_password (AES-256-CBC + PKCS7 + SHA-1 key derivation)
// ============================================================================

/// Matches `CanvasSecurity.encrypt_password(secret, key)` in
/// `gems/canvas_security/lib/canvas_security.rb`:
/// - `aes_key = Digest::SHA1.hexdigest("#{key}_#{encryption_key}")[0...32]` (32 ASCII bytes)
/// - AES-256-CBC with PKCS7 padding and a random 16-byte IV
/// - Returns `(Base64.encode64(ciphertext), Base64.encode64(iv))` (with `\n` every 60 chars + trailing `\n`).
pub fn encrypt_canvas_password(
    secret: &str,
    key_prefix: &str,
    encryption_key: &str,
) -> (String, String) {
    let mut iv = [0u8; 16];
    let _ = getrandom::fill(&mut iv);
    encrypt_canvas_password_with_iv(secret, key_prefix, encryption_key, &iv)
}

pub fn encrypt_canvas_password_with_iv(
    secret: &str,
    key_prefix: &str,
    encryption_key: &str,
    iv: &[u8; 16],
) -> (String, String) {
    let key_input = format!("{key_prefix}_{encryption_key}");
    let sha1_hex = hex_encode(&sha1_digest(key_input.as_bytes()));
    let mut aes_key = [0u8; 32];
    aes_key.copy_from_slice(&sha1_hex.as_bytes()[..32]);

    let ct = aes256_cbc_encrypt_pkcs7(&aes_key, iv, secret.as_bytes());
    (ruby_base64_encode64(&ct), ruby_base64_encode64(iv))
}

fn ruby_base64_encode64(bytes: &[u8]) -> String {
    let raw = STANDARD.encode(bytes);
    let mut out = String::with_capacity(raw.len() + raw.len() / 60 + 2);
    for chunk in raw.as_bytes().chunks(60) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or(""));
        out.push('\n');
    }
    if out.is_empty() {
        out.push('\n');
    }
    out
}

const AES_SBOX: [u8; 256] = [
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

fn xtime(x: u8) -> u8 {
    (x << 1) ^ if (x & 0x80) != 0 { 0x1b } else { 0 }
}

fn aes256_expand_key(key: &[u8; 32]) -> [[u8; 16]; 15] {
    let mut w = [0u32; 60];
    for i in 0..8 {
        w[i] = u32::from_be_bytes([key[4 * i], key[4 * i + 1], key[4 * i + 2], key[4 * i + 3]]);
    }
    let rcon: [u8; 10] = [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x1b, 0x36];
    for i in 8..60 {
        let mut temp = w[i - 1];
        if i % 8 == 0 {
            temp = temp.rotate_left(8);
            let b = temp.to_be_bytes();
            temp = u32::from_be_bytes([
                AES_SBOX[b[0] as usize] ^ rcon[(i / 8) - 1],
                AES_SBOX[b[1] as usize],
                AES_SBOX[b[2] as usize],
                AES_SBOX[b[3] as usize],
            ]);
        } else if i % 8 == 4 {
            let b = temp.to_be_bytes();
            temp = u32::from_be_bytes([
                AES_SBOX[b[0] as usize],
                AES_SBOX[b[1] as usize],
                AES_SBOX[b[2] as usize],
                AES_SBOX[b[3] as usize],
            ]);
        }
        w[i] = w[i - 8] ^ temp;
    }
    let mut rk = [[0u8; 16]; 15];
    for r in 0..15 {
        for c in 0..4 {
            rk[r][4 * c..4 * c + 4].copy_from_slice(&w[4 * r + c].to_be_bytes());
        }
    }
    rk
}

fn aes256_encrypt_block(rk: &[[u8; 16]; 15], block: &[u8; 16]) -> [u8; 16] {
    let mut s = *block;
    for i in 0..16 {
        s[i] ^= rk[0][i];
    }
    for round in 1..=14 {
        // SubBytes
        for b in &mut s {
            *b = AES_SBOX[*b as usize];
        }
        // ShiftRows (column-major: index = 4*col + row)
        let t = s;
        s[1] = t[5];
        s[5] = t[9];
        s[9] = t[13];
        s[13] = t[1];
        s[2] = t[10];
        s[6] = t[14];
        s[10] = t[2];
        s[14] = t[6];
        s[3] = t[15];
        s[7] = t[3];
        s[11] = t[7];
        s[15] = t[11];
        // MixColumns (except final round)
        if round < 14 {
            for col in 0..4 {
                let i = col * 4;
                let (a0, a1, a2, a3) = (s[i], s[i + 1], s[i + 2], s[i + 3]);
                let tmp = a0 ^ a1 ^ a2 ^ a3;
                s[i] ^= tmp ^ xtime(a0 ^ a1);
                s[i + 1] ^= tmp ^ xtime(a1 ^ a2);
                s[i + 2] ^= tmp ^ xtime(a2 ^ a3);
                s[i + 3] ^= tmp ^ xtime(a3 ^ a0);
            }
        }
        // AddRoundKey
        for i in 0..16 {
            s[i] ^= rk[round][i];
        }
    }
    s
}

fn aes256_cbc_encrypt_pkcs7(key: &[u8; 32], iv: &[u8; 16], data: &[u8]) -> Vec<u8> {
    let rk = aes256_expand_key(key);
    let pad_len = 16 - (data.len() % 16);
    let mut padded = Vec::with_capacity(data.len() + pad_len);
    padded.extend_from_slice(data);
    padded.resize(data.len() + pad_len, pad_len as u8);

    let mut out = Vec::with_capacity(padded.len());
    let mut prev = *iv;
    for chunk in padded.chunks_exact(16) {
        let mut blk = [0u8; 16];
        for i in 0..16 {
            blk[i] = chunk[i] ^ prev[i];
        }
        let enc = aes256_encrypt_block(&rk, &blk);
        out.extend_from_slice(&enc);
        prev = enc;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canvas_encrypt_password_matches_ruby_vector() {
        let (ct, iv) = encrypt_canvas_password_with_iv(
            "password1",
            "instructure_auth",
            "test_encryption_key_1234567890",
            b"0123456789abcdef",
        );
        assert_eq!(ct, "MlKBDx43SbYjk5H1pFdVLg==\n");
        assert_eq!(iv, "MDEyMzQ1Njc4OWFiY2RlZg==\n");
    }

    #[test]
    fn scrypt_matches_ruby_vector() {
        // Generated directly by Ruby:
        // SCrypt::Password.create("testpass123" + "mysalt", cost: "4000$8$1$")
        let ruby_hash = "4000$8$1$768dc444895024b81540393408bd6b09ca0485da8066aa84e0b3b65faea7a007$640260a6a4f9c70768077953010ff202b7bd6eb1661ad9b6dcfadfda62c2d90a";
        assert!(scrypt_matches(ruby_hash, "testpass123", "mysalt"));
        assert!(!scrypt_matches(ruby_hash, "wrongpass", "mysalt"));
        assert!(!scrypt_matches(ruby_hash, "testpass123", "wrongsalt"));
    }

    #[test]
    fn scrypt_round_trip() {
        let h = scrypt_encrypt("SuperSecret!42", "salt123456");
        assert!(h.starts_with(SCRYPT_DEFAULT_COST));
        assert!(scrypt_matches(&h, "SuperSecret!42", "salt123456"));
        assert!(!scrypt_matches(&h, "SuperSecret!43", "salt123456"));
    }

    #[test]
    fn sha512_matches_ruby_vector() {
        // Generated directly by Ruby:
        // Authlogic::CryptoProviders::Sha512.encrypt("testpass123", "mysalt")
        let ruby_hash = "c2037434d43242bc769fca3aa3bed52286f9d784ba985cae52260a49358e75d8b6a2c0dfe93e0682390320da01d92ba6fb479354c437eb01ae8420238a9caaad";
        assert_eq!(sha512_encrypt("testpass123", "mysalt"), ruby_hash);
        assert!(sha512_matches(ruby_hash, "testpass123", "mysalt"));
        assert!(!sha512_matches(ruby_hash, "wrong", "mysalt"));
    }

    #[test]
    fn ssha_matches() {
        let salt = b"saltsalt";
        let pw = "mysecret";
        let mut combined = pw.as_bytes().to_vec();
        combined.extend_from_slice(salt);
        let hex_digest = hex_encode(&sha1_digest(&combined));
        let mut payload = hex_digest.into_bytes();
        payload.extend_from_slice(salt);
        let ssha = format!("{{SSHA}}{}", STANDARD.encode(payload));
        assert!(valid_ssha(&ssha, pw));
        assert!(!valid_ssha(&ssha, "other"));
    }

    #[test]
    fn slug_and_normalize() {
        let tok = canvas_slug(None, 64);
        assert_eq!(tok.len(), 64);
        assert!(tok.bytes().all(|b| SLUG_CHARS_EXACT.contains(&b)));
        assert_eq!(
            normalize_unique_id_ascii("  User@Example.COM \t "),
            Some("user@example.com".to_string())
        );
        assert_eq!(
            normalize_unique_id_ascii("a   b"),
            Some("a b".to_string())
        );
    }
}
