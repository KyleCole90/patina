//! The part of `routes::files::w16_b2` other areas use; the rest is in
//! rust/crates/web-files/src/routes/files/w16_b2.rs.

use axum::http::{HeaderValue, header};
use axum::response::Response;

pub fn apply_cache_buster(res: &mut Response, xhr: bool) {
    if !xhr {
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res.headers_mut()
            .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    }
}
