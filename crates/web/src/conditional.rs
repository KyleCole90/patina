//! What Rails' `Rack::ConditionalGet` and `Rack::ETag` (with `"no-cache"`)
//! do to a response, applied to the responses Rust builds. Proxied responses
//! already went through Rails' own copies, so they pass untouched.

use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;
use chrono::DateTime;
use sha2::{Digest, Sha256};

use crate::AppState;
use crate::proxy::Proxied;

pub async fn layer(State(app): State<AppState>, req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    // the spec example that sent it (test-mode contract), for per-example counts
    let example = app
        .test_mode
        .then(|| header_string(req.headers(), HeaderName::from_static("x-canvas-test-example")))
        .flatten();
    let conditional = matches!(method, Method::GET | Method::HEAD);
    let if_none_match = header_string(req.headers(), header::IF_NONE_MATCH);
    let if_modified_since = header_string(req.headers(), header::IF_MODIFIED_SINCE);
    let res = next.run(req).await;
    if res.extensions().get::<Proxied>().is_some() {
        tracing::info!(served = "proxy", %method, path, status = res.status().as_u16(), example);
        return res;
    }
    let mut res = etag(res).await;
    if conditional
        && res.status() == StatusCode::OK
        && fresh(res.headers(), if_none_match.as_deref(), if_modified_since.as_deref())
    {
        *res.status_mut() = StatusCode::NOT_MODIFIED;
        res.headers_mut().remove(header::CONTENT_TYPE);
        res.headers_mut().remove(header::CONTENT_LENGTH);
        *res.body_mut() = Body::empty();
    }
    tracing::info!(served = "rust", %method, path, status = res.status().as_u16(), example);
    res
}

fn header_string(h: &HeaderMap, name: header::HeaderName) -> Option<String> {
    h.get(name).and_then(|v| v.to_str().ok()).map(str::to_string)
}

/// `Rack::ETag`: a weak ETag from the first 32 hex chars of the body's
/// SHA-256, on a 200 or 201 that has neither ETag nor Last-Modified.
async fn etag(res: Response) -> Response {
    let (mut parts, body) = res.into_parts();
    let skip = parts.headers.contains_key(header::ETAG)
        || parts.headers.contains_key(header::LAST_MODIFIED);
    let mut digested = false;
    let body = if matches!(parts.status, StatusCode::OK | StatusCode::CREATED) && !skip {
        let bytes = to_bytes(body, usize::MAX).await.unwrap_or_default();
        if !bytes.is_empty() {
            let hex = format!("{:x}", Sha256::digest(&bytes));
            let tag = format!("W/\"{}\"", &hex[..32]);
            parts.headers.insert(header::ETAG, HeaderValue::from_str(&tag).expect("hex"));
            digested = true;
        }
        Body::from(bytes)
    } else {
        body
    };
    if !parts.headers.contains_key(header::CACHE_CONTROL) {
        let v = if digested { "max-age=0, private, must-revalidate" } else { "no-cache" };
        parts.headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(v));
    }
    Response::from_parts(parts, body)
}

/// `Rack::ConditionalGet#fresh?`: If-None-Match must equal the ETag exactly;
/// without it, If-Modified-Since must be at or after Last-Modified.
fn fresh(res: &HeaderMap, if_none_match: Option<&str>, if_modified_since: Option<&str>) -> bool {
    if let Some(inm) = if_none_match {
        return res.get(header::ETAG).and_then(|v| v.to_str().ok()) == Some(inm);
    }
    let rfc2822 = |s: &str| (s.len() >= 16).then(|| DateTime::parse_from_rfc2822(s).ok()).flatten();
    match (
        if_modified_since.and_then(rfc2822),
        res.get(header::LAST_MODIFIED).and_then(|v| v.to_str().ok()).and_then(rfc2822),
    ) {
        (Some(since), Some(last)) => since >= last,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn etags_like_rack() {
        // Rack::ETag on the body "[]": SHA-256 prefix, weak
        let res = etag(Response::new(Body::from("[]"))).await;
        let tag = res.headers()[header::ETAG].to_str().unwrap();
        assert_eq!(tag, "W/\"4f53cda18c2baa0c0354bb5f9a3ecbe5\"");
        assert_eq!(res.headers()[header::CACHE_CONTROL], "max-age=0, private, must-revalidate");
        assert!(fresh(res.headers(), Some(tag), None));
        assert!(!fresh(res.headers(), Some("W/\"x\""), None));

        let mut not_found = Response::new(Body::from("{}"));
        *not_found.status_mut() = StatusCode::NOT_FOUND;
        let res = etag(not_found).await;
        assert!(!res.headers().contains_key(header::ETAG));
        assert_eq!(res.headers()[header::CACHE_CONTROL], "no-cache");

        let mut h = HeaderMap::new();
        h.insert(header::LAST_MODIFIED, HeaderValue::from_static("Tue, 01 Apr 2025 10:00:00 GMT"));
        assert!(fresh(&h, None, Some("Tue, 01 Apr 2025 10:00:00 GMT")));
        assert!(!fresh(&h, None, Some("Mon, 31 Mar 2025 10:00:00 GMT")));
    }
}
