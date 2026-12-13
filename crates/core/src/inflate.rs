//! `Net::HTTP`'s response inflater (`Net::HTTP::Response::Inflater`).

use std::io::Read;

/// Inflates a `Content-Encoding: gzip`/`x-gzip`/`deflate` body the way
/// `Net::HTTP` does when it sent its own `Accept-Encoding`:
/// `Zlib::Inflate.new(32 + Zlib::MAX_WBITS)` reads a gzip or zlib stream.
pub fn net_http(body: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    if body.starts_with(&[0x1f, 0x8b]) {
        flate2::read::GzDecoder::new(body).read_to_end(&mut out)?;
    } else {
        flate2::read::ZlibDecoder::new(body).read_to_end(&mut out)?;
    }
    Ok(out)
}
