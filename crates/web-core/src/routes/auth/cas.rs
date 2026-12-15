//! The part of `routes::auth::cas` other areas use; the rest is in
//! rust/crates/web-auth/src/routes/auth/cas.rs.



/// Whether `URI.parse` (RFC 3986) accepts `url`; it raises
/// `URI::InvalidURIError` otherwise.
pub fn ruby_uri_ok(url: &str) -> bool {
    let b = url.as_bytes();
    url.matches('#').count() <= 1
        && b.iter().enumerate().all(|(i, &c)| match c {
            b'%' => b.get(i + 1).is_some_and(u8::is_ascii_hexdigit) && b.get(i + 2).is_some_and(u8::is_ascii_hexdigit),
            0x21..=0x7e => !b"\"<>\\^`{|}".contains(&c),
            _ => false,
        })
}
