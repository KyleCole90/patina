//! `Api::V1::Avatar` (`lib/api/v1/avatar.rb`) plus small pure-Rust crypto
//! helpers (MD5, HMAC-SHA1, HMAC-SHA256, Base64URL) shared with
//! `assignment.rs` so `canvas-serializers` adds no crate dependencies.

use serde_json::{Map, Value};

use crate::assignment::AssignmentView;
use crate::{Json, Unported};

/// `User.avatar_fallback_url(fallback, request)` for a relative path on `origin`.
pub fn avatar_fallback_url(fallback: Option<&str>, origin: &str) -> String {
    let path = fallback.unwrap_or("/images/messages/avatar-50.png");
    if path.starts_with("http://") || path.starts_with("https://") {
        path.to_string()
    } else {
        format!("{origin}{path}")
    }
}

/// `User#avatar_location(image_url)` for an attachment or external avatar
/// when an associated root account has `file_association_access`: a path
/// ending in `/images/thumbnails/<id>` or `/files/<id>/download` gets
/// `location=avatar_<user_id>` appended to its query (`URI.encode_www_form`
/// of the decoded query); any other URL is unchanged. `None` for a query the
/// decode/encode round trip could rewrite (anything but `k=v` pairs of
/// unreserved characters).
pub fn avatar_location(user_id: i64, image_url: &str) -> Option<String> {
    // `URI.parse` refuses anything outside RFC 3986's characters
    let uri_char = |b: u8| b.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(&b);
    if !image_url.bytes().all(uri_char) {
        return None;
    }
    let (before_frag, frag) = match image_url.split_once('#') {
        Some((a, f)) => (a, Some(f)),
        None => (image_url, None),
    };
    let (head, query) = match before_frag.split_once('?') {
        Some((h, q)) => (h, Some(q)),
        None => (before_frag, None),
    };
    let path = match head.split_once("://") {
        Some((_, rest)) => rest.find('/').map_or("", |i| &rest[i..]),
        None => head,
    };
    // `\d+(?:~\d+)?`
    let is_id = |s: &str| {
        let mut parts = s.splitn(2, '~');
        let digits = |p: Option<&str>| {
            p.is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        };
        let first = parts.next();
        digits(first) && parts.next().is_none_or(|p| digits(Some(p)))
    };
    let known = path
        .rsplit_once("/images/thumbnails/")
        .is_some_and(|(_, id)| is_id(id))
        || path
            .strip_suffix("/download")
            .and_then(|p| p.rsplit_once("/files/"))
            .is_some_and(|(_, id)| is_id(id));
    if !known {
        return Some(image_url.to_string());
    }
    let unreserved = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'*' | b'-' | b'.' | b'_'))
    };
    let mut pairs: Vec<String> = Vec::new();
    if let Some(q) = query.filter(|q| !q.is_empty()) {
        for piece in q.split('&') {
            let (k, v) = piece.split_once('=')?;
            if k.is_empty() || !unreserved(k) || !unreserved(v) {
                return None;
            }
            pairs.push(piece.to_string());
        }
    }
    pairs.push(format!("location=avatar_{user_id}"));
    let mut url = format!("{head}?{}", pairs.join("&"));
    if let Some(f) = frag {
        url.push('#');
        url.push_str(f);
    }
    Some(url)
}

/// `User#gravatar_url(size, fallback, request)`.
pub fn gravatar_url(email: Option<&str>, size: u32, fallback: Option<&str>, origin: &str) -> String {
    let fb = avatar_fallback_url(fallback, origin);
    let Some(email) = email else {
        return fb;
    };
    format!(
        "https://secure.gravatar.com/avatar/{}?s={size}&d={}",
        md5_hex(email.as_bytes()),
        cgi_escape(&fb)
    )
}

/// `Api::V1::Avatar#construct_token(user, type, url)`.
pub fn construct_token(user_id: i64, kind: &str, url: &str, encryption_key: &str) -> String {
    let msg = format!("{user_id}::{kind}::{url}");
    hmac_sha1_hex(encryption_key.as_bytes(), msg.as_bytes())
}

/// `Api::V1::Avatar#avatar_json` for a URL-backed avatar (`gravatar` or `no_pic`).
pub fn avatar_url_json(
    user_id: i64,
    url: String,
    kind: &str,
    alt: &str,
    pending: Option<bool>,
    api_request: bool,
    encryption_key: &str,
) -> Map<String, Value> {
    let token = construct_token(user_id, kind, &url, encryption_key);
    let mut m = Map::new();
    m.insert("url".into(), Value::String(url));
    m.insert("type".into(), Value::String(kind.into()));
    m.insert("display_name".into(), Value::String(alt.into()));
    if !api_request {
        m.insert("pending".into(), pending.map_or(Value::Null, Value::Bool));
    }
    m.insert("token".into(), Value::String(token));
    m
}

impl AssignmentView<'_> {
    /// `Api::V1::Avatar#avatars_json_for_user(user)`.
    pub fn avatars_json_for_user(&self, user_id: i64, api_request: bool) -> Result<Vec<Value>, Unported> {
        let email = self.view.rows.emails.get(&user_id).map(String::as_str);
        let origin = self.view.origin;
        let key = self.encryption_key;

        let mut avatars = Vec::new();
        let grav = gravatar_url(email, 50, Some("/images/dotted_pic.png"), origin);
        avatars.push(Value::Object(avatar_url_json(
            user_id,
            grav,
            "gravatar",
            "gravatar pic",
            None,
            api_request,
            key,
        )));

        if self
            .rows
            .profile_pics
            .get(&user_id)
            .is_some_and(|pics| pics.iter().any(|p| p.has_thumbnail))
        {
            return Err(Unported("avatar attachment_json"));
        }

        let no_pic = avatar_fallback_url(Some("/images/dotted_pic.png"), origin);
        avatars.push(Value::Object(avatar_url_json(
            user_id,
            no_pic,
            "no_pic",
            "no pic",
            None,
            api_request,
            key,
        )));
        Ok(avatars)
    }

    /// `Api::V1::Avatar#avatar_json` for a single avatar entry.
    pub fn avatar_json(
        &self,
        user_id: i64,
        url: &str,
        kind: &str,
        alt: &str,
        pending: Option<bool>,
        api_request: bool,
    ) -> Json {
        if kind == "attachment" {
            return Err(Unported("avatar attachment_json"));
        }
        Ok(avatar_url_json(
            user_id,
            url.to_string(),
            kind,
            alt,
            pending,
            api_request,
            self.encryption_key,
        ))
    }
}

/// Ruby `CGI.escape`: leaves `[A-Za-z0-9\-._]`, encodes space as `+`, others `%XX`.
pub(crate) fn cgi_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' => out.push(b as char),
            b' ' => out.push('+'),
            _ => {
                use std::fmt::Write as _;
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    out
}

pub(crate) fn b64url_nopad(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((data.len() * 4).div_ceil(3));
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        }
    }
    out
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0xf) as usize] as char);
    }
    out
}

/// RFC 1321 MD5, lowercase hex.
pub(crate) fn md5_hex(data: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9,
        14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15,
        21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501, 0x698098d8,
        0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340,
        0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87,
        0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c,
        0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039,
        0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92,
        0xffeff47d, 0x85845dd1, 0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64) * 8;
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let (mut a0, mut b0, mut c0, mut d0): (u32, u32, u32, u32) = (0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476);
    for chunk in msg.chunks_exact(64) {
        let mut m = [0u32; 16];
        for i in 0..16 {
            m[i] = u32::from_le_bytes(chunk[4 * i..4 * i + 4].try_into().unwrap());
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(K[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut digest = [0u8; 16];
    digest[0..4].copy_from_slice(&a0.to_le_bytes());
    digest[4..8].copy_from_slice(&b0.to_le_bytes());
    digest[8..12].copy_from_slice(&c0.to_le_bytes());
    digest[12..16].copy_from_slice(&d0.to_le_bytes());
    hex_lower(&digest)
}

/// FIPS 180-4 SHA-1.
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64) * 8;
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    let mut h: [u32; 5] = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0];
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(chunk[4 * i..4 * i + 4].try_into().unwrap());
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for i in 0..80 {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5a827999u32),
                20..=39 => (b ^ c ^ d, 0x6ed9eba1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdc),
                _ => (b ^ c ^ d, 0xca62c1d6),
            };
            let temp = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(w[i]);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for i in 0..5 {
        out[4 * i..4 * i + 4].copy_from_slice(&h[i].to_be_bytes());
    }
    out
}

pub(crate) fn hmac_sha1_hex(key: &[u8], data: &[u8]) -> String {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..20].copy_from_slice(&sha1(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner = Vec::with_capacity(64 + data.len());
    for b in k {
        inner.push(b ^ 0x36);
    }
    inner.extend_from_slice(data);
    let inner_hash = sha1(&inner);
    let mut outer = Vec::with_capacity(84);
    for b in k {
        outer.push(b ^ 0x5c);
    }
    outer.extend_from_slice(&inner_hash);
    hex_lower(&sha1(&outer))
}

/// FIPS 180-4 SHA-256.
fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98,
        0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
        0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8,
        0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
        0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819,
        0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
        0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64) * 8;
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(chunk[4 * i..4 * i + 4].try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }
    let mut out = [0u8; 32];
    for i in 0..8 {
        out[4 * i..4 * i + 4].copy_from_slice(&h[i].to_be_bytes());
    }
    out
}

pub(crate) fn hmac_sha256_bytes(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&sha256(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner = Vec::with_capacity(64 + data.len());
    for b in k {
        inner.push(b ^ 0x36);
    }
    inner.extend_from_slice(data);
    let inner_hash = sha256(&inner);
    let mut outer = Vec::with_capacity(96);
    for b in k {
        outer.push(b ^ 0x5c);
    }
    outer.extend_from_slice(&inner_hash);
    sha256(&outer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crypto_matches_ruby() {
        assert_eq!(md5_hex(b"hello@example.com"), "cb8419c1d471d55fbca0d63d1fb2b6ac");
        // Verified against `Canvas::Security.create_jwt({lti_assignment_id: "abc"})` in Rails:
        let header = b64url_nopad(br#"{"typ":"JWT","alg":"HS256"}"#);
        let payload = b64url_nopad(br#"{"lti_assignment_id":"abc"}"#);
        let input = format!("{header}.{payload}");
        let sig = b64url_nopad(&hmac_sha256_bytes(
            b"68ddd5576efad4bc90eed3ab0543a1112b0f51ec9425573a80a96cbc4a9e12b6",
            input.as_bytes(),
        ));
        assert_eq!(
            format!("{input}.{sig}"),
            "eyJ0eXAiOiJKV1QiLCJhbGciOiJIUzI1NiJ9.eyJsdGlfYXNzaWdubWVudF9pZCI6ImFiYyJ9.D4kxTeSumOxazeUkZolv4ugMoST2F8PBDmDMt-F6xks"
        );
    }
}
