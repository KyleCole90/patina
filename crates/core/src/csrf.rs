//! Canvas's BREACH-masked CSRF tokens
//! (`gems/canvas_breach_mitigation/lib/canvas_breach_mitigation/masking_secrets.rb`).
//! The `_csrf_token` cookie and the submitted token are both
//! `strict_base64(pad || pad ^ raw)`; they match when they unmask to the same raw.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

pub const TOKEN_LEN: usize = 32;
pub type Raw = [u8; TOKEN_LEN];

/// `None` where Ruby falls back to a fresh random token: blank, bad base64,
/// or under 64 bytes. Bytes past 64 are ignored, as in Ruby.
pub fn unmask(masked: &str) -> Option<Raw> {
    let bytes = STANDARD.decode(masked).ok()?;
    let (pad, enc) = (
        bytes.get(..TOKEN_LEN)?,
        bytes.get(TOKEN_LEN..2 * TOKEN_LEN)?,
    );
    Some(std::array::from_fn(|i| pad[i] ^ enc[i]))
}

/// `pad` must be fresh random bytes.
pub fn mask(raw: &Raw, pad: [u8; TOKEN_LEN]) -> String {
    let mut out = pad.to_vec();
    out.extend(pad.iter().zip(raw).map(|(p, r)| p ^ r));
    STANDARD.encode(out)
}

/// A raw token for a request without a valid cookie. Ruby's is the first 32
/// characters of `SecureRandom.base64(32)`; `random` must be fresh random bytes.
pub fn fresh(random: [u8; TOKEN_LEN]) -> Raw {
    STANDARD.encode(random).as_bytes()[..TOKEN_LEN]
        .try_into()
        .unwrap()
}

/// Whether a submitted token matches the cookie. Two invalid tokens never
/// match, since Ruby replaces each with its own random token.
pub fn verify(cookie: &str, submitted: &str) -> bool {
    matches!((unmask(cookie), unmask(submitted)), (Some(a), Some(b)) if a == b)
}
