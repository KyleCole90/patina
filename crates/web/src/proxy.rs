//! Forwards a request to Rails as the client sent it: method, path and query,
//! headers (`Host` included), cookies, and a streamed body. The response comes
//! back the same way, redirects included, since the client follows its own.
//! Only hop-by-hop headers are dropped, as any HTTP/1.1 proxy must.

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::request::Parts;
use axum::http::uri::{Authority, Scheme};
use axum::http::{HeaderMap, HeaderName, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;

use crate::AppState;

#[derive(Clone)]
pub struct Upstream {
    authority: Authority,
    client: Client<HttpConnector, Body>,
}

impl Upstream {
    /// `url` is `http://host:port` with no path.
    pub fn new(url: &str) -> Result<Upstream, String> {
        let uri: Uri = url.parse().map_err(|e| format!("upstream {url}: {e}"))?;
        let authority = match (uri.scheme(), uri.authority(), uri.path()) {
            (Some(s), Some(a), "" | "/") if *s == Scheme::HTTP => a.clone(),
            _ => return Err(format!("upstream {url}: want http://host:port")),
        };
        Ok(Upstream {
            authority,
            client: Client::builder(TokioExecutor::new()).build_http(),
        })
    }
}

/// Marks a response Rails produced, so Rust-side layers leave it alone.
#[derive(Clone, Copy, Debug)]
pub struct Proxied;

pub async fn forward(State(app): State<AppState>, req: Request) -> Response {
    send(&app.upstream, req).await
}

/// Forwards a request a ported handler gave back (`api::Fallback`).
/// Never for [`crate::api::Fallback::AFTER_WRITE`]: that answers 500 here.
pub async fn forward_parts(app: &AppState, parts: Parts, body: Body, why: &str) -> Response {
    if why == crate::api::Fallback::AFTER_WRITE.0 {
        return after_write_error(&parts);
    }
    tracing::info!(fallback = why, method = %parts.method, path = parts.uri.path());
    send(&app.upstream, Request::from_parts(parts, body)).await
}

/// `rescue_action_in_api` / `rescue_action_in_public` for an error the
/// database raised: Rails' 500, without the ErrorReport (the database that
/// failed is the one it would go to).
fn after_write_error(parts: &Parts) -> Response {
    tracing::error!(method = %parts.method, path = parts.uri.path(), "500 after a write");
    if parts.uri.path().starts_with("/api/") {
        let body = r#"{"errors":[{"message":"An error occurred.","error_code":"internal_server_error"}]}"#;
        (StatusCode::INTERNAL_SERVER_ERROR, [(header::CONTENT_TYPE, "application/json; charset=utf-8")], body).into_response()
    } else {
        (StatusCode::INTERNAL_SERVER_ERROR, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], "Internal Server Error").into_response()
    }
}

async fn send(upstream: &Upstream, mut req: Request) -> Response {
    // Rails' own throttle counts the request: give back Rust's reservation
    if let Some(r) = req.extensions().get::<crate::throttle::Reservation>().cloned() {
        r.release().await;
    }
    let mut parts = req.uri().clone().into_parts();
    parts.scheme = Some(Scheme::HTTP);
    parts.authority = Some(upstream.authority.clone());
    *req.uri_mut() = Uri::from_parts(parts).expect("an origin-form URI plus scheme and authority");
    strip_hop_by_hop(req.headers_mut());
    // as a reverse proxy does, so Rails' remote_ip and the request
    // throttle's ip bucket see the client rather than this server
    if let Some(peer) = crate::remote_ip::peer(&req) {
        let forwarded = match req.headers().get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
            Some(prev) if !prev.trim().is_empty() => format!("{prev}, {peer}"),
            _ => peer.to_string(),
        };
        if let Ok(v) = axum::http::HeaderValue::from_str(&forwarded) {
            req.headers_mut().insert("x-forwarded-for", v);
        }
    }

    let mut res = match upstream.client.request(req).await {
        Ok(res) => {
            let (mut parts, body) = res.into_parts();
            strip_hop_by_hop(&mut parts.headers);
            Response::from_parts(parts, Body::new(body))
        }
        Err(e) => {
            tracing::error!("proxy to {}: {e}", upstream.authority);
            (StatusCode::BAD_GATEWAY, format!("upstream error: {e}\n")).into_response()
        }
    };
    res.extensions_mut().insert(Proxied);
    res
}

/// RFC 9110 7.6.1: `Connection` and the headers it names, plus the fixed set.
fn strip_hop_by_hop(headers: &mut HeaderMap) {
    let named: Vec<HeaderName> = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .filter_map(|name| name.trim().parse().ok())
        .collect();
    for name in named {
        headers.remove(name);
    }
    for name in [
        header::CONNECTION,
        header::TE,
        header::TRAILER,
        header::TRANSFER_ENCODING,
        header::UPGRADE,
        HeaderName::from_static("keep-alive"),
        HeaderName::from_static("proxy-connection"),
    ] {
        headers.remove(name);
    }
}
