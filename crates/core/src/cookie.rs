//! The encrypted_cookie_store-instructure 1.2.15 cookie format
//! (`lib/encrypted_cookie_store.rb` in the gem), as Canvas configures it:
//! AES-128-CBC, zlib level 5 when it shrinks the payload, HMAC-SHA1 over the
//! uncompressed plaintext, and a big-endian u32 timestamp.

use std::io::{Read, Write};

use aes::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
use base64::Engine;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use hmac::{Hmac, Mac};
use sha1::Sha1;

/// `tr('+/', '-_')` with `=` stripped. Decoding takes either padding, as Ruby's does.
const B64: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::URL_SAFE,
    GeneralPurposeConfig::new()
        .with_encode_padding(false)
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

#[derive(Clone)]
pub struct CookieKey {
    /// The HMAC key: the whole secret string, not hex-decoded.
    secret: Vec<u8>,
    aes: [u8; 16],
}

#[derive(Debug, PartialEq, Eq)]
pub enum KeyError {
    /// The gem refuses secrets under 32 characters.
    TooShort,
    NotAscii,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CookieError {
    Malformed,
    Cipher,
    Inflate,
    Mac,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Opened {
    /// The Marshal bytes of the session hash.
    pub plain: Vec<u8>,
    pub timestamp: Option<u32>,
}

impl CookieKey {
    /// `secret` is the `settings.session_secret_key` value.
    pub fn new(secret: &str) -> Result<CookieKey, KeyError> {
        if !secret.is_ascii() {
            return Err(KeyError::NotAscii);
        }
        if secret.len() < 32 {
            return Err(KeyError::TooShort);
        }
        Ok(CookieKey {
            secret: secret.as_bytes().to_vec(),
            aes: pack_hex(&secret.as_bytes()[..32]),
        })
    }

    pub fn open(&self, value: &str) -> Result<Opened, CookieError> {
        let compressed = value.contains(' ');
        let mut parts = value.splitn(4, ['.', ' ']);
        let mut next = || {
            parts
                .next()
                .map(|p| B64.decode(p).map_err(|_| CookieError::Malformed))
        };
        let (Some(iv), Some(ct), Some(mac)) = (next(), next(), next()) else {
            return Err(CookieError::Malformed);
        };
        let (iv, ct, mac) = (iv?, ct?, mac?);
        // Ruby's unpack('N') yields nil when fewer than 4 bytes remain.
        let timestamp = next()
            .transpose()?
            .and_then(|b| Some(u32::from_be_bytes(b.get(..4)?.try_into().ok()?)));

        let iv: [u8; 16] = iv.try_into().map_err(|_| CookieError::Malformed)?;
        let body = cbc::Decryptor::<aes::Aes128>::new(&self.aes.into(), &iv.into())
            .decrypt_padded_vec_mut::<Pkcs7>(&ct)
            .map_err(|_| CookieError::Cipher)?;
        let plain = if compressed {
            let mut out = Vec::new();
            flate2::read::ZlibDecoder::new(&body[..])
                .read_to_end(&mut out)
                .map_err(|_| CookieError::Inflate)?;
            out
        } else {
            body
        };
        self.mac(&iv, &plain, timestamp)
            .verify_slice(&mac)
            .map_err(|_| CookieError::Mac)?;
        Ok(Opened { plain, timestamp })
    }

    /// `iv` must be fresh random bytes; `timestamp` is the current Unix time.
    pub fn seal(&self, plain: &[u8], iv: [u8; 16], timestamp: u32) -> String {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(5));
        z.write_all(plain).expect("writing to a Vec");
        let deflated = z.finish().expect("writing to a Vec");
        let compressed = deflated.len() < plain.len();
        let body = if compressed { &deflated[..] } else { plain };
        let ct = cbc::Encryptor::<aes::Aes128>::new(&self.aes.into(), &iv.into())
            .encrypt_padded_vec_mut::<Pkcs7>(body);
        let mac = self
            .mac(&iv, plain, Some(timestamp))
            .finalize()
            .into_bytes();
        format!(
            "{}{}{}.{}.{}",
            B64.encode(iv),
            if compressed { ' ' } else { '.' },
            B64.encode(ct),
            B64.encode(mac),
            B64.encode(timestamp.to_be_bytes())
        )
    }

    fn mac(&self, iv: &[u8], plain: &[u8], timestamp: Option<u32>) -> Hmac<Sha1> {
        let mut m = Hmac::<Sha1>::new_from_slice(&self.secret).expect("HMAC takes any key length");
        m.update(iv);
        m.update(plain);
        if let Some(ts) = timestamp {
            m.update(ts.to_string().as_bytes());
        }
        m
    }
}

/// Ruby's `[hex].pack("H*")`, which also accepts non-hex characters.
fn pack_hex(hex: &[u8]) -> [u8; 16] {
    let nibble = |c: u8| {
        if c.is_ascii_alphabetic() {
            ((c & 15) + 9) & 15
        } else {
            c & 15
        }
    };
    std::array::from_fn(|i| nibble(hex[2 * i]) << 4 | nibble(hex[2 * i + 1]))
}

/// Rack's cookie escaping, `URI.encode_www_form_component`.
pub fn rack_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Rack's cookie unescaping, `URI.decode_www_form_component`. `None` on a bad
/// `%` escape or non-UTF-8 result, where Ruby raises.
pub fn rack_unescape(value: &str) -> Option<String> {
    let mut out = Vec::with_capacity(value.len());
    let mut bytes = value.bytes();
    while let Some(b) = bytes.next() {
        match b {
            b'+' => out.push(b' '),
            b'%' => {
                let hex = [bytes.next()?, bytes.next()?];
                out.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
            }
            _ => out.push(b),
        }
    }
    String::from_utf8(out).ok()
}

/// Raw RFC 1951 deflate (no zlib header/checksum), for SAML HTTP-Redirect binding.
pub fn raw_deflate(input: &[u8]) -> Vec<u8> {
    let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    let _ = enc.write_all(input);
    enc.finish().unwrap_or_default()
}

/// Raw RFC 1951 inflate (no zlib header/checksum), for SAML HTTP-Redirect binding.
pub fn raw_inflate(input: &[u8]) -> Result<Vec<u8>, std::io::Error> {
    let mut dec = flate2::read::DeflateDecoder::new(input);
    let mut out = Vec::new();
    dec.read_to_end(&mut out)?;
    Ok(out)
}
