//! `ROTP::TOTP` (rotp 6.3) as `Login::OtpController` uses it: SHA1, 6
//! digits, a 30 second interval, and `ROTP::Base32` secrets.

use hmac::{Hmac, Mac};

const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// `ROTP::Base32.random`: 20 random bytes, encoded.
pub fn random_secret() -> String {
    let mut bytes = [0u8; 20];
    getrandom::fill(&mut bytes).expect("OS randomness");
    encode(&bytes)
}

/// `ROTP::Base32.encode` (no padding for whole 5-byte groups).
pub fn encode(bytes: &[u8]) -> String {
    let mut out = String::new();
    for chunk in bytes.chunks(5) {
        let mut buf = [0u8; 5];
        buf[..chunk.len()].copy_from_slice(chunk);
        let n = buf.iter().fold(0u64, |a, &b| (a << 8) | b as u64);
        let chars = (chunk.len() * 8).div_ceil(5);
        for i in 0..8 {
            if i < chars {
                out.push(ALPHABET[((n >> (35 - 5 * i)) & 31) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// `ROTP::Base32.decode`: drops `=` padding, upcases, and raises
/// `ROTP::Base32::Base32Error` on any other character.
pub fn decode(s: &str) -> Option<Vec<u8>> {
    let s = s.trim_end_matches('=').to_ascii_uppercase();
    let mut out = Vec::new();
    let (mut buf, mut bits) = (0u64, 0u32);
    for c in s.bytes() {
        let v = ALPHABET.iter().position(|&a| a == c)? as u64;
        buf = (buf << 5) | v;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// `ROTP::OTP#generate_otp(timecode)` for a decoded secret.
fn generate(secret: &[u8], counter: i64) -> String {
    let mut mac = Hmac::<sha1::Sha1>::new_from_slice(secret).expect("any key length");
    mac.update(&counter.to_be_bytes());
    let h = mac.finalize().into_bytes();
    let offset = (h[19] & 0xf) as usize;
    let code = ((h[offset] as u32 & 0x7f) << 24)
        | ((h[offset + 1] as u32) << 16)
        | ((h[offset + 2] as u32) << 8)
        | h[offset + 3] as u32;
    format!("{:06}", code % 1_000_000)
}

/// `ROTP::TOTP.new(secret).at(now)`; `None` where `Base32.decode` raises.
pub fn at(secret: &str, now: i64) -> Option<String> {
    Some(generate(&decode(secret)?, now.div_euclid(30)))
}

/// `ROTP::TOTP.new(secret).verify(code, drift_behind:, drift_ahead:)` is
/// truthy: a code from any interval in the drift window.
pub fn verify(secret: &str, code: &str, drift: i64, now: i64) -> Option<bool> {
    let key = decode(secret)?;
    let (start, end) = ((now - drift).div_euclid(30), (now + drift).div_euclid(30));
    // `ROTP::OTP#verify` compares with `secure_compare` (equal lengths)
    Some((start..=end).any(|t| generate(&key, t).as_bytes() == code.as_bytes()))
}

/// `ROTP::TOTP#provisioning_uri(name)`: no issuer, default digits and
/// interval, so only the secret goes in the query.
pub fn provisioning_uri(secret: &str, name: &str) -> String {
    let label = url_encode(&name.trim_end().replace(':', "_"));
    format!("otpauth://totp/{label}?secret={}", url_encode(secret))
}

/// `ERB::Util.url_encode`: everything but `A-Za-z0-9_.~-` escaped.
fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'~' | b'-') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc6238_sha1_vectors() {
        // the RFC's 20-byte ASCII key "12345678901234567890"
        let secret = encode(b"12345678901234567890");
        assert_eq!(secret, "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        assert_eq!(at(&secret, 59).as_deref(), Some("287082"));
        assert_eq!(at(&secret, 1111111109).as_deref(), Some("081804"));
        assert_eq!(at(&secret, 2000000000).as_deref(), Some("279037"));
        assert_eq!(verify(&secret, "287082", 30, 89), Some(true));
        assert_eq!(verify(&secret, "287082", 0, 89), Some(false));
        assert_eq!(random_secret().len(), 32);
    }

    #[test]
    fn provisioning_uri_like_rotp() {
        assert_eq!(
            provisioning_uri("ABC", "Default Account Canvas- a:b@example.com "),
            "otpauth://totp/Default%20Account%20Canvas-%20a_b%40example.com?secret=ABC"
        );
    }
}
