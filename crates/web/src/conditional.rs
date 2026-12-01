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

/// Response extension for a file Rails serves from `public/` (no ETag or
/// Cache-Control is added).
#[derive(Clone, Copy)]
pub struct StaticFile;

pub async fn layer(State(app): State<AppState>, mut req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    // the spec example that sent it (test-mode contract), for per-example counts
    let example = app
        .test_mode
        .then(|| header_string(req.headers(), HeaderName::from_static("x-canvas-test-example")))
        .flatten();
    let mut operation_name: Option<String> = None;
    if method == Method::POST && (path == "/api/graphql" || path == "/api/graphql.json") {
        let (op, rebuilt) = peek_graphql_operation_name(req).await;
        operation_name = op;
        req = rebuilt;
    }
    // the response's `X-Request-Context-Id`: parity scripts look it up here
    // to tell who served a response (`rust/scripts/served.py`)
    let rust_request_id = req.extensions().get::<crate::request_context::RequestContext>().map(|rc| rc.id());
    let conditional = matches!(method, Method::GET | Method::HEAD);
    let if_none_match = header_string(req.headers(), header::IF_NONE_MATCH);
    let if_modified_since = header_string(req.headers(), header::IF_MODIFIED_SINCE);
    let res = next.run(req).await;
    if res.extensions().get::<Proxied>().is_some() {
        tracing::info!(
            served = "proxy",
            %method,
            path,
            status = res.status().as_u16(),
            example,
            operationName = operation_name,
            request_id = header_string(res.headers(), HeaderName::from_static("x-request-context-id")),
        );
        return res;
    }
    // `ActionDispatch::Static` answers before `Rack::ETag` sees the response
    let mut res = if res.extensions().get::<StaticFile>().is_some() { res } else { etag(res).await };
    if conditional
        && res.status() == StatusCode::OK
        && fresh(res.headers(), if_none_match.as_deref(), if_modified_since.as_deref())
    {
        *res.status_mut() = StatusCode::NOT_MODIFIED;
        res.headers_mut().remove(header::CONTENT_TYPE);
        res.headers_mut().remove(header::CONTENT_LENGTH);
        *res.body_mut() = Body::empty();
    }
    tracing::info!(
        served = "rust",
        %method,
        path,
        status = res.status().as_u16(),
        example,
        operationName = operation_name,
        request_id = rust_request_id,
    );
    res
}

/// Peeks the request body of a `POST /api/graphql` request to extract its
/// GraphQL `operationName` (for proxy/server logging), returning the request
/// intact so downstream handlers and Rails see the original bytes.
async fn peek_graphql_operation_name(req: Request) -> (Option<String>, Request) {
    const MAX_PEEK: usize = 4 << 20;
    let content_len = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<usize>().ok());
    if content_len.is_some_and(|n| n > MAX_PEEK) {
        return (None, req);
    }
    let content_type = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let can_peek = content_type.is_empty()
        || content_type.starts_with("application/json")
        || content_type.starts_with("application/x-www-form-urlencoded");
    if !can_peek {
        let op = extract_op_from_urlencoded(req.uri().query().unwrap_or(""));
        return (op, req);
    }
    let (parts, body) = req.into_parts();
    match to_bytes(body, MAX_PEEK).await {
        Ok(bytes) => {
            let op = extract_graphql_op(&content_type, parts.uri.query().unwrap_or(""), &bytes);
            (op, Request::from_parts(parts, Body::from(bytes)))
        }
        Err(_) => (None, Request::from_parts(parts, Body::empty())),
    }
}

fn extract_graphql_op(content_type: &str, uri_query: &str, body: &[u8]) -> Option<String> {
    if content_type.starts_with("application/x-www-form-urlencoded") {
        if let Some(op) = std::str::from_utf8(body).ok().and_then(extract_op_from_urlencoded) {
            return Some(op);
        }
    } else if !body.is_empty() {
        if let Ok(val) = serde_json::from_slice::<serde_json::Value>(body) {
            if let Some(op) = extract_op_from_json(&val) {
                return Some(op);
            }
        }
    }
    extract_op_from_urlencoded(uri_query)
}

fn extract_op_from_json(val: &serde_json::Value) -> Option<String> {
    match val {
        serde_json::Value::Object(map) => {
            if let Some(name) = map
                .get("operationName")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Some(name.to_string());
            }
            map.get("query")
                .and_then(|v| v.as_str())
                .map(extract_op_from_query_doc)
        }
        serde_json::Value::Array(items) if !items.is_empty() => {
            let names: Vec<String> = items.iter().filter_map(extract_op_from_json).collect();
            (!names.is_empty()).then(|| names.join(","))
        }
        _ => None,
    }
}

fn extract_op_from_urlencoded(qs: &str) -> Option<String> {
    let mut query_doc: Option<String> = None;
    for (k, v) in form_urlencoded::parse(qs.as_bytes()) {
        if k == "operationName" {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        } else if k == "query" && query_doc.is_none() {
            query_doc = Some(v.into_owned());
        }
    }
    query_doc.as_deref().map(extract_op_from_query_doc)
}

/// Extracts the operation name from a GraphQL document when `operationName`
/// was not explicitly supplied. Returns `"<anonymous>"` for shorthand/unnamed ops.
fn extract_op_from_query_doc(doc: &str) -> String {
    let mut rest = doc;
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix('#') {
            rest = after.split_once('\n').map_or("", |(_, tail)| tail);
            continue;
        }
        break;
    }
    for kw in ["query", "mutation", "subscription"] {
        if let Some(after) = rest.strip_prefix(kw) {
            if after.chars().next().is_some_and(|c| c.is_ascii_whitespace()) {
                let after = after.trim_start();
                let name: String = after
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                if !name.is_empty() {
                    return name;
                }
            }
            return "<anonymous>".to_string();
        }
    }
    "<anonymous>".to_string()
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

    #[test]
    fn extracts_graphql_operation_name() {
        assert_eq!(
            extract_graphql_op(
                "application/json",
                "",
                br#"{"operationName":"GetModulesQuery","query":"query GetModulesQuery { course(id: \"1\") { id } }"}"#,
            ),
            Some("GetModulesQuery".into())
        );
        assert_eq!(
            extract_graphql_op(
                "application/json; charset=utf-8",
                "",
                br##"{"operationName":null,"query":"# comment\nmutation UpdateModule { updateModule { errors { message } } }"}"##,
            ),
            Some("UpdateModule".into())
        );
        assert_eq!(
            extract_graphql_op(
                "application/json",
                "",
                br#"{"query":"{ course(id: \"1\") { id } }"}"#,
            ),
            Some("<anonymous>".into())
        );
        assert_eq!(
            extract_graphql_op(
                "application/x-www-form-urlencoded",
                "",
                b"operationName=MyFormOp&query=query+MyFormOp+%7B+id+%7D",
            ),
            Some("MyFormOp".into())
        );
    }
}
