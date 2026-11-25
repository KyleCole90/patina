//! `CanvasSecurity::ServicesJwt` (`gems/canvas_security/lib/canvas_security.rb`
//! and `services_jwt.rb`): HS256 JWS wrapped in a direct AES-256-GCM compact
//! JWE (`alg: "dir"`, `enc: "A256GCM"`), then standard base64 encoded.

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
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

fn encode_services_jwt_with_iv(
    payload: &Value,
    signing_secret: &[u8],
    encryption_secret: &[u8; 32],
    environment: Option<&str>,
    iv: &[u8; 12],
) -> String {
    // 1. JWS: HS256 over payload
    let jws_head = URL_SAFE_NO_PAD.encode(br#"{"typ":"JWT","alg":"HS256"}"#);
    let jws_body = URL_SAFE_NO_PAD.encode(payload.to_string().as_bytes());
    let signing_input = format!("{jws_head}.{jws_body}");
    let mut mac = Hmac::<Sha256>::new_from_slice(signing_secret).expect("any key length");
    mac.update(signing_input.as_bytes());
    let sig = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    let jws = format!("{signing_input}.{sig}");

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

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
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
