//! Access token hashing (`AccessToken.hashed_token`, `Canvas::Security.hmac_sha1`).

use hmac::{Hmac, Mac};
use sha1::Sha1;

/// `OpenSSL::HMAC.hexdigest("sha1", key, token)`: what `crypted_token` stores.
pub fn hashed(token: &str, key: &str) -> String {
    let mut m = Hmac::<Sha1>::new_from_slice(key.as_bytes()).expect("HMAC takes any key length");
    m.update(token.as_bytes());
    m.finalize()
        .into_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
