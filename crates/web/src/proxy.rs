//! Forwards a request to Rails as the client sent it: method, path and query,
//! headers (`Host` included), cookies, and a streamed body. The response comes
//! back the same way, redirects included, since the client follows its own.
//! Only hop-by-hop headers are dropped, as any HTTP/1.1 proxy must.

use axum::body::Body;
use axum::extract::{Request, State};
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

pub async fn forward(State(app): State<AppState>, mut req: Request) -> Response {
    let upstream = &app.upstream;
    let mut parts = req.uri().clone().into_parts();
    parts.scheme = Some(Scheme::HTTP);
    parts.authority = Some(upstream.authority.clone());
    *req.uri_mut() = Uri::from_parts(parts).expect("an origin-form URI plus scheme and authority");
    strip_hop_by_hop(req.headers_mut());

    match upstream.client.request(req).await {
        Ok(res) => {
            let (mut parts, body) = res.into_parts();
            strip_hop_by_hop(&mut parts.headers);
            Response::from_parts(parts, Body::new(body))
        }
        Err(e) => {
            tracing::error!("proxy to {}: {e}", upstream.authority);
            (StatusCode::BAD_GATEWAY, format!("upstream error: {e}\n")).into_response()
        }
    }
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
