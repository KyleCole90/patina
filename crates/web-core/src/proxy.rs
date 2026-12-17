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

mod static_files;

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

/// Marks the routing 404 [`unmatched`] renders: `ShowExceptions` sits
/// outside Rails' cookie and session middleware, so no cookie reaches it.
#[derive(Clone, Copy, Debug)]
pub struct RoutingError;

pub async fn forward(State(app): State<AppState>, req: Request) -> Response {
    send(&app.upstream, req).await
}

/// ExceptionsApp handles unknown paths for every verb. Static files and
/// middleware routes are outside the Rails controller route table.
pub async fn unmatched(State(app): State<AppState>, req: Request) -> Response {
    let path = req.uri().path();
    // RespondusSoapEndpoint::Middleware matches a prefix even if the
    // remainder is not a Rails route.
    if path.starts_with("/api/respondus/soap") {
        return crate::routes::respondus::soap_endpoint(State(app), req).await;
    }
    if let Some(res) = static_files::serve(req.method(), path, req.headers()).await {
        return res;
    }
    // Journey squeezes repeated slashes and removes the trailing slash.
    if path.len() > 1 && (path.ends_with('/') || path.contains("//")) {
        let mut normalized = format!("/{}", path.split('/').filter(|s| !s.is_empty()).collect::<Vec<_>>().join("/"));
        if let Some(query) = req.uri().query() {
            normalized.push('?');
            normalized.push_str(query);
        }
        if let Ok(uri) = normalized.parse() {
            let mut req = req;
            *req.uri_mut() = uri;
            return crate::api::dispatch(&app, req).await;
        }
    }
    // The sole redirect in config/routes.rb has no controller action.
    if matches!(*req.method(), axum::http::Method::GET | axum::http::Method::HEAD)
        && let Some(course) = path.strip_prefix("/courses/").and_then(|p| p.strip_suffix("/gradebook2"))
        && !course.is_empty() && !course.contains(['/', '.'])
    {
        let scheme = req.headers().get("x-forwarded-proto").and_then(|h| h.to_str().ok()).unwrap_or("http");
        let host = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("localhost");
        let mut res = crate::redirect::found(&format!("{scheme}://{host}/courses/{course}/gradebook"));
        *res.status_mut() = StatusCode::MOVED_PERMANENTLY;
        return res;
    }
    crate::api::format::no_route(&app, req).await
}

/// Forwards a request a ported handler gave back (`api::Fallback`).
/// Never for [`crate::api::Fallback::AFTER_WRITE`]: that answers 500 here.
// write-safety: its only writes are the error report of the answer it gives itself; it never forwards after one
pub fn forward_parts<'a>(
    app: &'a AppState,
    parts: Parts,
    body: Body,
    why: &'a str,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Response> + Send + 'a>> {
    Box::pin(forward_parts_inner(app, parts, body, why))
}

/// A rescue page may itself encounter an unported context or layout.
#[derive(Clone)]
struct Committed;

/// Rails can fail while building a redirect after saving the record.
/// An error rendering its rescue page must never replay the write.
pub async fn raised_after_write(
    app: &AppState,
    mut parts: Parts,
    body: Body,
    error: crate::after_write::RubyError,
) -> Response {
    crate::after_write::note_error(&error, &error);
    parts.extensions.insert(Committed);
    Box::pin(crate::page::error_pages::raised(app, parts, body, true)).await
}

/// Known exceptions resume in the corresponding controller rescue. An
/// unsupported context returns the untouched request for the legacy caller.
pub(crate) async fn rescue_controller(
    app: &AppState, mut parts: Parts, body: Body, why: &str,
) -> Result<Response, (Parts, Body)> {
    if parts.extensions.get::<Committed>().is_some() {
        tracing::error!(fallback = why, "the rescue page fell back after a write");
        return Ok(crate::after_write::respond(app, &parts, body).await);
    }
    if why == crate::api::Fallback::AFTER_WRITE.0 {
        if let Some(error) = crate::after_write::take_rescue() {
            parts.extensions.insert(Committed);
            if error.0 == crate::api::Fallback::RAISED.0 {
                return Ok(Box::pin(crate::page::error_pages::raised(app, parts, body, true)).await);
            }
            if error.0 == crate::api::Fallback::RECORD_INVALID.0 {
                return Ok(Box::pin(crate::page::error_pages::rescue(app, parts, body, error.0)).await);
            }
        }
        return Ok(crate::after_write::respond(app, &parts, body).await);
    }
    // write-safety: a raise is noted before any write (check.py flags `Fallback::raised` after one)
    if why == crate::api::Fallback::RAISED.0 {
        return Ok(Box::pin(crate::page::error_pages::raised(app, parts, body, true)).await);
    }
    if why == crate::api::Fallback::TEMPLATE_ERROR.0 {
        return Ok(Box::pin(crate::page::error_pages::raised(app, parts, body, false)).await);
    }
    if why == crate::api::Fallback::METHOD_OVERRIDE.0 {
        return Ok(crate::api::method_override(app, parts, body).await);
    }
    if let Some(why) = crate::page::error_pages::rescued(why) {
        return Ok(Box::pin(crate::page::error_pages::rescue(app, parts, body, why)).await);
    }
    Err((parts, body))
}

async fn forward_parts_inner(app: &AppState, parts: Parts, body: Body, why: &str) -> Response {
    let (parts, body) = match rescue_controller(app, parts, body, why).await {
        Ok(response) => return response,
        Err(request) => request,
    };
    tracing::info!(fallback = why, method = %parts.method, path = parts.uri.path());
    // If `Ctx::build` already consumed and rotated a remember-me cookie before
    // this fallback, hand Rails the established session cookie (and strip the
    // consumed `pseudonym_credentials` cookie) so `persist_by_session` logs the
    // user in without trying to reuse the deleted token.
    let remember_handover = parts
        .extensions
        .get::<crate::session_sync::UserIdSlot>()
        .and_then(|slot| {
            let rem = slot.remember_snapshot()?;
            let store = slot.store_snapshot();
            Some((rem, store))
        });
    let mut parts = parts;
    let mut handover_session_set_cookie: Option<String> = None;
    let mut handover_remember_set_cookie: Option<String> = None;
    if let Some((rem, store)) = remember_handover {
        let clock = crate::ctx::request_clock(app, &parts.headers);
        let now = clock.now().timestamp();
        let existing_raw = parts
            .headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .find_map(|c| c.trim().strip_prefix(crate::session::COOKIE)?.strip_prefix('=').map(str::to_string));
        let mut entries = existing_raw
            .as_deref()
            .and_then(|r| crate::session::entries(&app.cookie_key, r))
            .unwrap_or_else(|| {
                let sid = parts
                    .extensions
                    .get::<crate::request_context::RequestContext>()
                    .and_then(|rc| rc.session_id())
                    .unwrap_or_else(|| {
                        let mut b = [0u8; 16];
                        let _ = getrandom::fill(&mut b);
                        b.iter().map(|x| format!("{x:02x}")).collect()
                    });
                vec![(
                    canvas_core::marshal::Value::Str(std::rc::Rc::new(canvas_core::marshal::RString {
                        bytes: b"session_id".to_vec(),
                        encoding: canvas_core::marshal::Encoding::Utf8,
                    })),
                    canvas_core::marshal::Value::Str(std::rc::Rc::new(canvas_core::marshal::RString {
                        bytes: sid.into_bytes(),
                        encoding: canvas_core::marshal::Encoding::Utf8,
                    })),
                )]
            });
        let text = |s: &str| {
            canvas_core::marshal::Value::Str(std::rc::Rc::new(canvas_core::marshal::RString {
                bytes: s.as_bytes().to_vec(),
                encoding: canvas_core::marshal::Encoding::Utf8,
            }))
        };
        let mut upsert = |k: &str, v: canvas_core::marshal::Value| {
            let tk = text(k);
            match entries.iter_mut().find(|(ek, _)| *ek == tk) {
                Some((_, old)) => *old = v,
                None => entries.push((tk, v)),
            }
        };
        upsert("pseudonym_credentials", text(&rem.persistence_token));
        upsert("pseudonym_credentials_id", canvas_core::marshal::Value::int(rem.pseudonym_id));
        upsert("used_remember_me_token", canvas_core::marshal::Value::Bool(true));
        if let Some(gid) = store {
            upsert("user_id", canvas_core::marshal::Value::int(gid));
        }
        if let Some(sealed) = crate::session::seal_value(&app.cookie_key, now, entries) {
            let mut pairs: Vec<String> = parts
                .headers
                .get_all(header::COOKIE)
                .iter()
                .filter_map(|v| v.to_str().ok())
                .flat_map(|v| v.split(';'))
                .map(str::trim)
                .filter(|p| {
                    !p.is_empty()
                        && !p.starts_with("pseudonym_credentials=")
                        && !p.starts_with(&format!("{}=", crate::session::COOKIE))
                })
                .map(str::to_string)
                .collect();
            pairs.push(format!("{}={sealed}", crate::session::COOKIE));
            parts.headers.remove(header::COOKIE);
            if let Ok(v) = axum::http::HeaderValue::from_str(&pairs.join("; ")) {
                parts.headers.insert(header::COOKIE, v);
            }
            handover_session_set_cookie = Some(crate::session::set_cookie(&sealed));
        }
        handover_remember_set_cookie = rem.set_cookie;
    }
    let mut res = send(&app.upstream, Request::from_parts(parts, body)).await;
    if let Some(c) = handover_remember_set_cookie
        && !res.headers().get_all(header::SET_COOKIE).iter().any(|v| v.as_bytes().starts_with(b"pseudonym_credentials="))
        && let Ok(v) = axum::http::HeaderValue::from_str(&c)
    {
        res.headers_mut().append(header::SET_COOKIE, v);
    }
    if let Some(c) = handover_session_set_cookie {
        let prefix = format!("{}=", crate::session::COOKIE);
        if !res.headers().get_all(header::SET_COOKIE).iter().any(|v| v.to_str().is_ok_and(|s| s.starts_with(&prefix)))
            && let Ok(v) = axum::http::HeaderValue::from_str(&c)
        {
            res.headers_mut().append(header::SET_COOKIE, v);
        }
    }
    res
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
