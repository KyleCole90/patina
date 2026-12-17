//! Outbound HTTP the way Rails makes it: `CanvasHttp.get` (gems/canvas_http)
//! inside `Canvas.timeout_protection` (lib/base/canvas.rb), and Faraday's
//! default connection posting a form (Signet's OAuth2 token refresh).
//!
//! `CanvasHttp` checks the host against its blocked IP ranges and its Redis
//! circuit breaker, connects with a 5 s open timeout and a 30 s read
//! timeout, and follows redirects. Its `verify_callback` returns true for
//! every certificate ("never fail"), so this client accepts any certificate
//! too. `timeout_protection` skips the call once a service's Redis timeout
//! count reaches its cutoff, and counts each timeout.

use std::net::IpAddr;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::{self, ClientConfig, DigitallySignedStruct, SignatureScheme};
use tokio_rustls::rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName, UnixTime};

use crate::routes::auth::redis_client::RedisClient;

const OPEN_TIMEOUT: Duration = Duration::from_secs(5);
const READ_TIMEOUT: Duration = Duration::from_secs(30);
/// `CanvasHttp.blocked_ip_ranges`' defaults.
const BLOCKED: &[(&str, u8)] = &[("127.0.0.1", 8), ("10.0.0.0", 8), ("172.16.0.0", 12), ("192.168.0.0", 16), ("fd00::", 8)];
const CB_THRESHOLD: i64 = 10;
const CB_INTERVAL: i64 = 15;
const CB_WINDOW: i64 = 20;

tokio::task_local! {
    static TEST_HTTP_CALLBACK: Option<String>;
}

/// Scope a test-mode `CanvasHttp.get` callback URL for the current task
/// (used only by `POST /rust_test/run_jobs` when `test_mode` is true).
pub async fn with_test_http_callback<F: std::future::Future>(
    url: Option<String>,
    fut: F,
) -> F::Output {
    TEST_HTTP_CALLBACK.scope(url, fut).await
}

async fn try_test_http_callback(cb_url: &str, url: &str) -> Result<Option<HttpFullResponse>, HttpError> {
    use base64::Engine as _;
    let payload = serde_json::json!({ "url": url }).to_string();
    let res = send_with_headers(
        "POST",
        cb_url,
        &[("Content-Type", "application/json")],
        payload.as_bytes(),
        Duration::from_secs(30),
    )
    .await?;
    if res.status != 200 {
        return Err(HttpError::Io(format!("test http callback status {}", res.status)));
    }
    let val: serde_json::Value = serde_json::from_slice(&res.body)
        .map_err(|e| HttpError::Io(format!("test http callback json: {e}")))?;
    if !val.get("handled").and_then(|v| v.as_bool()).unwrap_or(false) {
        return Ok(None);
    }
    if let Some(err) = val.get("error").and_then(|v| v.as_str()) {
        return Err(match err {
            "Timeout::Error" | "Net::ReadTimeout" => HttpError::ReadTimeout,
            "Net::OpenTimeout" => HttpError::OpenTimeout,
            "CanvasHttp::TooManyRedirectsError" => HttpError::TooManyRedirects,
            "CanvasHttp::InsecureUriError" => HttpError::Insecure,
            "CanvasHttp::UnresolvableUriError" => HttpError::Unresolvable,
            "CanvasHttp::CircuitBreakerError" => HttpError::CircuitOpen,
            other => HttpError::Io(other.to_string()),
        });
    }
    let status = val.get("status").and_then(|v| v.as_u64()).unwrap_or(500) as u16;
    let headers = val
        .get("headers")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|pair| {
                    let a = pair.as_array()?;
                    Some((a.first()?.as_str()?.to_ascii_lowercase(), a.get(1)?.as_str()?.to_string()))
                })
                .collect()
        })
        .unwrap_or_default();
    let body = match val.get("body_b64").and_then(|v| v.as_str()) {
        Some(b64) if !b64.is_empty() => base64::engine::general_purpose::STANDARD
            .decode(b64)
            .map_err(|e| HttpError::Io(format!("test http callback b64: {e}")))?,
        _ => Vec::new(),
    };
    Ok(Some(HttpFullResponse { status, headers, body }))
}

/// A response that arrived (any status).
pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

/// A response with its lowercase response headers.
pub struct HttpFullResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpFullResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// Why no response arrived; Rails raises each of these.
#[derive(Debug)]
pub enum HttpError {
    Url,
    Insecure,
    Unresolvable,
    CircuitOpen,
    TooManyRedirects,
    OpenTimeout,
    ReadTimeout,
    Io(String),
}

#[derive(Debug)]
struct AcceptAny(Arc<rustls::crypto::CryptoProvider>);

impl ServerCertVerifier for AcceptAny {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

pub fn tls() -> TlsConnector {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    let config = CONFIG.get_or_init(|| {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .expect("TLS versions")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAny(provider)))
            .with_no_client_auth();
        Arc::new(config)
    });
    TlsConnector::from(config.clone())
}

/// Net::HTTP uses the system trust store, unlike CanvasHttp's custom
/// certificate callback. Missing trust roots must fail the connection.
fn net_http_tls() -> Result<TlsConnector, HttpError> {
    use rustls::pki_types::pem::PemObject;
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    if let Some(config) = CONFIG.get() {
        return Ok(TlsConnector::from(config.clone()));
    }
    let path = std::env::var("SSL_CERT_FILE").unwrap_or_else(|_| "/etc/ssl/certs/ca-certificates.crt".into());
    let certs = CertificateDer::pem_file_iter(path).map_err(|e| HttpError::Io(e.to_string()))?;
    let mut roots = rustls::RootCertStore::empty();
    roots.add_parsable_certificates(certs.flatten());
    let config = ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions().map_err(|e| HttpError::Io(e.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(TlsConnector::from(CONFIG.get_or_init(|| Arc::new(config)).clone()))
}

/// A verified Net::HTTP GET on port 443. Resolve and check the addresses
/// once before connecting and never forward the query to a redirect.
pub async fn verified_get(host: &str, path: &str) -> Result<Vec<u8>, HttpError> {
    const TIMEOUT: Duration = Duration::from_secs(60);
    if !path.starts_with('/') || !path.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(HttpError::Url);
    }
    let name = ServerName::try_from(host.to_owned()).map_err(|_| HttpError::Url)?;
    let addrs: Vec<_> = tokio::net::lookup_host((host, 443)).await.map_err(|_| HttpError::Unresolvable)?.collect();
    if addrs.is_empty() || addrs.iter().any(|a| BLOCKED.iter().any(|(b, n)| in_range(a.ip(), b, *n))) {
        return Err(HttpError::Insecure);
    }
    let connector = net_http_tls()?;
    let stream = tokio::time::timeout(TIMEOUT, async {
        let tcp = TcpStream::connect(addrs.as_slice()).await?;
        connector.connect(name, tcp).await
    }).await.map_err(|_| HttpError::OpenTimeout)?.map_err(|e| HttpError::Io(e.to_string()))?;
    let request = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n");
    let (_, _, _, body) = exchange(stream, request.as_bytes(), TIMEOUT, false).await?;
    Ok(body)
}

struct Url {
    https: bool,
    host: String,
    port: u16,
    path: String,
}

fn parse(url: &str, last: Option<&Url>) -> Option<Url> {
    if let Some(rest) = url.strip_prefix("https://").map(|r| (true, r)).or(url.strip_prefix("http://").map(|r| (false, r))) {
        let (https, rest) = rest;
        let (authority, path) = match rest.find(['/', '?']) {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let (host, port) = match authority.rsplit_once(':') {
            Some((h, p)) if !h.contains(']') || h.ends_with(']') => (h, p.parse().ok()?),
            _ => (authority, if https { 443 } else { 80 }),
        };
        if host.is_empty() || authority.contains('@') {
            return None;
        }
        let path = if path.starts_with('?') { format!("/{path}") } else { path.to_string() };
        return Some(Url { https, host: host.trim_matches(['[', ']']).to_string(), port, path });
    }
    // a relative redirect keeps the last host and scheme
    let last = last?;
    if !url.starts_with('/') {
        return None;
    }
    Some(Url { https: last.https, host: last.host.clone(), port: last.port, path: url.to_string() })
}

fn in_range(ip: IpAddr, base: &str, bits: u8) -> bool {
    match (ip, base.parse::<IpAddr>()) {
        (IpAddr::V4(a), Ok(IpAddr::V4(b))) => {
            let mask = if bits == 0 { 0 } else { u32::MAX << (32 - bits) };
            u32::from(a) & mask == u32::from(b) & mask
        }
        (IpAddr::V6(a), Ok(IpAddr::V6(b))) => {
            let mask = if bits == 0 { 0 } else { u128::MAX << (128 - bits) };
            u128::from(a) & mask == u128::from(b) & mask
        }
        _ => false,
    }
}

/// Whether `CanvasHttp.validate_url` takes `url` as it is: an absolute
/// http(s) URL with only the characters `URI.parse` accepts.
pub fn plain_absolute_url(url: &str) -> bool {
    url.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(&b)) && parse(url, None).is_some()
}

/// `CanvasHttp::CircuitBreaker.tripped?` for the URL's host.
pub fn circuit_tripped(url: &str, test_mode: bool) -> bool {
    let Some(u) = parse(url, None) else { return false };
    redis(test_mode).is_some_and(|mut r| r.get(&format!("http_cb_tripped_{}", u.host)).ok().flatten().is_some())
}

/// The URL's host, as `URI#host` gives it.
pub fn host(url: &str) -> Option<String> {
    parse(url, None).map(|u| u.host)
}

fn redis(test_mode: bool) -> Option<RedisClient> {
    RedisClient::connect(test_mode).ok()
}

/// `CanvasHttp.get(url, redirect_limit:)`.
pub async fn get(url: &str, redirect_limit: u32, test_mode: bool) -> Result<HttpResponse, HttpError> {
    let r = request_full("GET", url, redirect_limit, test_mode).await?;
    Ok(HttpResponse { status: r.status, body: r.body })
}

/// `CanvasHttp.get(url, redirect_limit:)` returning response headers as well.
pub async fn get_full(url: &str, redirect_limit: u32, test_mode: bool) -> Result<HttpFullResponse, HttpError> {
    request_full("GET", url, redirect_limit, test_mode).await
}

/// `CanvasHttp.request(request_class, url, redirect_limit:)` with no body:
/// `get`, `delete`, `head`. A redirect repeats the same method.
pub async fn request(method: &'static str, url: &str, redirect_limit: u32, test_mode: bool) -> Result<HttpResponse, HttpError> {
    let r = request_full(method, url, redirect_limit, test_mode).await?;
    Ok(HttpResponse { status: r.status, body: r.body })
}

/// Like [`request`], returning lowercase response headers alongside status and body.
pub async fn request_full(method: &'static str, url: &str, redirect_limit: u32, test_mode: bool) -> Result<HttpFullResponse, HttpError> {
    request_body(method, url, redirect_limit, test_mode, None, None).await
}

/// CanvasHttp.put with a JSON body. Use the same DNS, address policy,
/// timeouts and circuit breaker as GET and HEAD.
pub async fn put_json(url: &str, body: &[u8], test_mode: bool) -> Result<HttpFullResponse, HttpError> {
    request_body("PUT", url, 1, test_mode, Some(("application/json", body)), None).await
}

/// CanvasHttp.get with a service bearer token. Do not forward credentials
/// to a redirect target.
pub async fn get_with_bearer(url: &str, token: &str, test_mode: bool) -> Result<HttpFullResponse, HttpError> {
    if token.bytes().any(|b| b.is_ascii_control()) { return Err(HttpError::Url); }
    let auth = format!("Bearer {token}");
    request_body("GET", url, 1, test_mode, None, Some(&auth)).await
}

/// Use the same IP checks, circuit breaker and timeouts for signed form
/// submissions and catalog requests. Only forward credentials on-origin.
pub async fn request_authorized(
    method: &'static str, url: &str, redirect_limit: u32, test_mode: bool, token: Option<&str>, form: Option<&str>,
) -> Result<HttpFullResponse, HttpError> {
    let body = form.map(|v| ("application/x-www-form-urlencoded", v.as_bytes()));
    request_body(method, url, redirect_limit, test_mode, body, token).await
}

async fn request_body(
    method: &'static str, url: &str, redirect_limit: u32, test_mode: bool,
    body: Option<(&'static str, &[u8])>, token: Option<&str>,
) -> Result<HttpFullResponse, HttpError> {
    follow_request(method, url, redirect_limit, test_mode, body, token, false).await.map(|(res, _)| res)
}

/// CanvasHttp.get with a redirect_spy and no read_body. Use the same
/// host checks at every hop and retain the last Location verbatim.
pub async fn media_location(url: &str, test_mode: bool) -> Result<(u16, String), HttpError> {
    let (res, location) = follow_request("GET", url, 3, test_mode, None, None, true).await?;
    Ok((res.status, location))
}

async fn follow_request(
    method: &'static str, url: &str, redirect_limit: u32, test_mode: bool,
    body: Option<(&'static str, &[u8])>, mut token: Option<&str>, headers_only: bool,
) -> Result<(HttpFullResponse, String), HttpError> {
    if test_mode && method == "GET" {
        if let Some(cb) = TEST_HTTP_CALLBACK.try_with(|c| c.clone()).ok().flatten() {
            if let Some(res) = try_test_http_callback(&cb, url).await? {
                return Ok((res, url.to_string()));
            }
        }
    }
    let mut url_str = url.to_string();
    let mut last: Option<Url> = None;
    let mut limit = redirect_limit;
    loop {
        if limit == 0 {
            return Err(HttpError::TooManyRedirects);
        }
        let u = parse(&url_str, last.as_ref()).ok_or(HttpError::Url)?;
        // `validate_url(check_host: true)`: `insecure_host?`
        let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((u.host.as_str(), u.port))
            .await
            .map_err(|_| HttpError::Unresolvable)?
            .collect();
        if addrs.is_empty() {
            return Err(HttpError::Unresolvable);
        }
        if addrs.iter().any(|a| BLOCKED.iter().any(|(b, n)| in_range(a.ip(), b, *n))) {
            return Err(HttpError::Insecure);
        }
        // `CircuitBreaker.tripped?`
        if let Some(mut r) = redis(test_mode) {
            if r.get(&format!("http_cb_tripped_{}", u.host)).ok().flatten().is_some() {
                return Err(HttpError::CircuitOpen);
            }
        }
        // `request_cost += elapsed_time` per request in the chain
        let started = std::time::Instant::now();
        if last.as_ref().is_some_and(|prev| prev.https != u.https || prev.port != u.port || !prev.host.eq_ignore_ascii_case(&u.host)) {
            token = None;
        }
        let fetched = fetch(method, &u, &addrs, token, body, headers_only).await;
        canvas_db::query_time::add_http(started.elapsed().as_secs_f64());
        let res = match fetched {
            Err(e @ (HttpError::OpenTimeout | HttpError::ReadTimeout)) => {
                trip_if_necessary(&u.host, test_mode);
                return Err(e);
            }
            other => other?,
        };
        if (300..400).contains(&res.0) && res.0 != 304 {
            let Some(loc) = res.1 else { return Err(HttpError::Io("redirect without Location".into())) };
            url_str = loc;
            last = Some(u);
            limit -= 1;
            continue;
        }
        return Ok((HttpFullResponse { status: res.0, headers: res.2, body: res.3 }, url_str));
    }
}

fn trip_if_necessary(host: &str, test_mode: bool) {
    let Some(mut r) = redis(test_mode) else { return };
    let key = format!("http_cb_counter_{host}");
    let _ = r.cmd(&["SETNX", &key, "0"]);
    let _ = r.expire(&key, CB_WINDOW);
    let count = r.cmd(&["INCR", &key]).ok().and_then(|v| v.into_i64()).unwrap_or(0);
    if count > CB_THRESHOLD {
        let _ = r.setex(&format!("http_cb_tripped_{host}"), CB_INTERVAL, "1");
    }
}

/// One bodyless request as `CanvasHttp` sends it: (status, Location, headers, body).
async fn fetch(method: &str, u: &Url, addrs: &[std::net::SocketAddr], token: Option<&str>, body: Option<(&str, &[u8])>, headers_only: bool) -> Result<(u16, Option<String>, Vec<(String, String)>, Vec<u8>), HttpError> {
    let mut head = format!("{method} {} HTTP/1.1\r\nAccept-Encoding: identity\r\nAccept: */*\r\nUser-Agent: Ruby\r\n", u.path);
    if let Some(token) = token {
        if !token.bytes().all(|b| b.is_ascii_graphic() || b == b' ') {
            return Err(HttpError::Url);
        }
        head.push_str(&format!("Authorization: {token}\r\n"));
    }
    if let Some((content_type, bytes)) = body {
        head.push_str(&format!("Content-Type: {content_type}\r\nContent-Length: {}\r\n", bytes.len()));
    }
    send_with_tls(u, addrs, head, body.map_or(&[], |(_, bytes)| bytes), OPEN_TIMEOUT, READ_TIMEOUT, tls, headers_only).await
}

/// One request: the request line and headers in `head` (Host and Connection
/// are added), then `body`.
async fn send(
    u: &Url,
    addrs: &[std::net::SocketAddr],
    head: String,
    body: &[u8],
    open_timeout: Duration,
    read_timeout: Duration,
) -> Result<(u16, Option<String>, Vec<(String, String)>, Vec<u8>), HttpError> {
    send_with_tls(u, addrs, head, body, open_timeout, read_timeout, tls, false).await
}

/// Net::HTTP requests to configured service endpoints use VERIFY_PEER.
/// Keep this separate from CanvasHttp's certificate policy.
pub fn verified_tls() -> TlsConnector {
    use rustls::pki_types::{CertificateDer, pem::PemObject};
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    let config = CONFIG.get_or_init(|| {
        let mut roots = rustls::RootCertStore::empty();
        let path = std::env::var("SSL_CERT_FILE").unwrap_or_else(|_| "/etc/ssl/certs/ca-certificates.crt".into());
        if let Ok(certs) = CertificateDer::pem_file_iter(path) {
            roots.add_parsable_certificates(certs.flatten());
        }
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        Arc::new(ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions().expect("TLS versions")
            .with_root_certificates(roots).with_no_client_auth())
    });
    TlsConnector::from(config.clone())
}

/// One Net::HTTP request to an administrator-configured endpoint. Never
/// forward its credentials to a redirect target.
pub async fn service_request(
    method: &'static str, url: &str, headers: &[(&str, &str)], body: &[u8],
) -> Result<HttpFullResponse, HttpError> {
    service_request_inner(method, url, headers, body, None).await
}

/// IdP metadata is account-configurable. Check the actual addresses we connect
/// to and validate the peer certificate before accepting new signing keys.
pub async fn provider_get(url: &str, headers: &[(&str, &str)], test_mode: bool) -> Result<HttpFullResponse, HttpError> {
    service_request_inner("GET", url, headers, &[], Some(test_mode)).await
}

async fn service_request_inner(
    method: &'static str, url: &str, headers: &[(&str, &str)], body: &[u8], provider: Option<bool>,
) -> Result<HttpFullResponse, HttpError> {
    const TIMEOUT: Duration = Duration::from_secs(60);
    if url.bytes().any(|b| b.is_ascii_control() || b == b' ') ||
        !matches!(method, "GET" | "POST" | "PUT" | "PATCH" | "DELETE") {
        return Err(HttpError::Url);
    }
    let u = parse(url, None).ok_or(HttpError::Url)?;
    let mut head = format!("{method} {} HTTP/1.1\r\nAccept-Encoding: identity\r\nAccept: */*\r\nUser-Agent: Ruby\r\n", u.path);
    if matches!(method, "POST" | "PUT" | "PATCH") {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    for (name, value) in headers {
        if !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') ||
            value.bytes().any(|b| b.is_ascii_control()) ||
            matches!(name.to_ascii_lowercase().as_str(), "connection" | "host" | "content-length" | "transfer-encoding") {
            return Err(HttpError::Url);
        }
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    let addrs: Vec<_> = tokio::net::lookup_host((u.host.as_str(), u.port))
        .await.map_err(|_| HttpError::Unresolvable)?.collect();
    if addrs.is_empty() { return Err(HttpError::Unresolvable); }
    if let Some(test_mode) = provider {
        if addrs.iter().any(|a| {
            let ip = a.ip().to_canonical();
            if ip.is_loopback() { return !test_mode; }
            ip.is_unspecified() || ip.is_multicast() || BLOCKED.iter().any(|(base, n)| in_range(ip, base, *n))
                || match ip {
                    IpAddr::V4(v) => v.is_private() || v.is_link_local(),
                    IpAddr::V6(v) => v.is_unique_local() || v.is_unicast_link_local(),
                }
        }) { return Err(HttpError::Insecure); }
        if circuit_tripped(url, test_mode) { return Err(HttpError::CircuitOpen); }
    }
    let (status, _, headers, body) = send_with_tls(&u, &addrs, head, body, TIMEOUT, TIMEOUT, verified_tls, false).await?;
    Ok(HttpFullResponse { status, headers, body })
}

async fn send_with_tls(
    u: &Url, addrs: &[std::net::SocketAddr], head: String, body: &[u8],
    open_timeout: Duration, read_timeout: Duration, connector: fn() -> TlsConnector, headers_only: bool,
) -> Result<(u16, Option<String>, Vec<(String, String)>, Vec<u8>), HttpError> {
    let tcp = tokio::time::timeout(open_timeout, TcpStream::connect(addrs))
        .await
        .map_err(|_| HttpError::OpenTimeout)?
        .map_err(|e| HttpError::Io(e.to_string()))?;
    let host_header = if (u.https && u.port == 443) || (!u.https && u.port == 80) {
        u.host.clone()
    } else {
        format!("{}:{}", u.host, u.port)
    };
    let mut request = format!("{head}Host: {host_header}\r\nConnection: close\r\n\r\n").into_bytes();
    request.extend_from_slice(body);
    if u.https {
        let name = ServerName::try_from(u.host.clone()).map_err(|_| HttpError::Url)?;
        // `ssl_timeout` is the open timeout
        let stream = tokio::time::timeout(open_timeout, connector().connect(name, tcp))
            .await
            .map_err(|_| HttpError::OpenTimeout)?
            .map_err(|e| HttpError::Io(e.to_string()))?;
        exchange(stream, &request, read_timeout, headers_only).await
    } else {
        exchange(tcp, &request, read_timeout, headers_only).await
    }
}

/// Faraday's default connection (`Net::HTTP`, 60 s timeouts, no redirects,
/// no host checks) posting a form, as Signet does for an OAuth2 token.
pub async fn faraday_post_form(url: &str, form: &[(&str, &str)]) -> Result<HttpResponse, HttpError> {
    const NET_HTTP_TIMEOUT: Duration = Duration::from_secs(60);
    let u = parse(url, None).ok_or(HttpError::Url)?;
    let addrs: Vec<std::net::SocketAddr> =
        tokio::net::lookup_host((u.host.as_str(), u.port)).await.map_err(|_| HttpError::Unresolvable)?.collect();
    if addrs.is_empty() {
        return Err(HttpError::Unresolvable);
    }
    // `Addressable::URI.form_encode`
    let body = form
        .iter()
        .map(|(k, v)| format!("{}={}", form_escape(k), form_escape(v)))
        .collect::<Vec<_>>()
        .join("&");
    let head = format!(
        "POST {} HTTP/1.1\r\nUser-Agent: Faraday v2.14.1\r\nContent-Type: application/x-www-form-urlencoded\r\nAccept-Encoding: identity\r\nAccept: */*\r\nContent-Length: {}\r\n",
        u.path,
        body.len()
    );
    let (status, _, _, body) = send(&u, &addrs, head, body.as_bytes(), NET_HTTP_TIMEOUT, NET_HTTP_TIMEOUT).await?;
    Ok(HttpResponse { status, body })
}

/// An HTTP/HTTPS POST with caller-supplied headers (such as AWS SigV4) and raw
/// body, returning status, response headers, and body.
pub async fn post_with_headers(url: &str, headers: &[(&str, &str)], body: &[u8]) -> Result<HttpFullResponse, HttpError> {
    send_with_headers("POST", url, headers, body, Duration::from_secs(60)).await
}

/// `CanvasHttp.request` with caller headers: each hop passes
/// `validate_url(check_host: true)` and the circuit breaker, and a redirect
/// (up to 3) repeats the request at its `Location`.
pub async fn request_checked(
    method: &'static str,
    url: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    test_mode: bool,
) -> Result<HttpFullResponse, HttpError> {
    let mut url_str = url.to_string();
    let mut last: Option<Url> = None;
    for _ in 0..3 {
        let u = parse(&url_str, last.as_ref()).ok_or(HttpError::Url)?;
        let addrs: Vec<std::net::SocketAddr> =
            tokio::net::lookup_host((u.host.as_str(), u.port)).await.map_err(|_| HttpError::Unresolvable)?.collect();
        if addrs.is_empty() {
            return Err(HttpError::Unresolvable);
        }
        if addrs.iter().any(|a| BLOCKED.iter().any(|(b, n)| in_range(a.ip(), b, *n))) {
            return Err(HttpError::Insecure);
        }
        if let Some(mut r) = redis(test_mode) {
            if r.get(&format!("http_cb_tripped_{}", u.host)).ok().flatten().is_some() {
                return Err(HttpError::CircuitOpen);
            }
        }
        let res = send_with_headers(method, &url_str, headers, body, Duration::from_secs(60)).await?;
        if (300..400).contains(&res.status) && res.status != 304 {
            let Some(loc) = res.header("location").map(str::to_string) else { return Ok(res) };
            url_str = loc;
            last = Some(u);
            continue;
        }
        return Ok(res);
    }
    Err(HttpError::TooManyRedirects)
}

/// HTTP request to a configured service with explicit timeouts and headers.
pub async fn send_with_headers(
    method: &'static str,
    url: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    timeout: Duration,
) -> Result<HttpFullResponse, HttpError> {
    let u = parse(url, None).ok_or(HttpError::Url)?;
    let addrs: Vec<std::net::SocketAddr> =
        tokio::net::lookup_host((u.host.as_str(), u.port)).await.map_err(|_| HttpError::Unresolvable)?.collect();
    if addrs.is_empty() {
        return Err(HttpError::Unresolvable);
    }
    let mut head = format!(
        "{method} {} HTTP/1.1\r\nAccept-Encoding: identity\r\nContent-Length: {}\r\n",
        u.path,
        body.len()
    );
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("host") || k.eq_ignore_ascii_case("connection") || k.eq_ignore_ascii_case("content-length") {
            continue;
        }
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    let (status, _, resp_headers, resp_body) = send(&u, &addrs, head, body, timeout, timeout).await?;
    Ok(HttpFullResponse {
        status,
        headers: resp_headers,
        body: resp_body,
    })
}

/// An HTTP/HTTPS GET with caller-supplied headers, returning status, response
/// headers, and body.
pub async fn get_with_headers(
    url: &str,
    headers: &[(&str, &str)],
) -> Result<HttpFullResponse, HttpError> {
    const TIMEOUT: Duration = Duration::from_secs(30);
    let u = parse(url, None).ok_or(HttpError::Url)?;
    let addrs: Vec<std::net::SocketAddr> =
        tokio::net::lookup_host((u.host.as_str(), u.port)).await.map_err(|_| HttpError::Unresolvable)?.collect();
    if addrs.is_empty() {
        return Err(HttpError::Unresolvable);
    }
    let mut head = format!("GET {} HTTP/1.1\r\nAccept-Encoding: identity\r\n", u.path);
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("host") || k.eq_ignore_ascii_case("connection") {
            continue;
        }
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    let (status, _, resp_headers, resp_body) = send(&u, &addrs, head, &[], TIMEOUT, TIMEOUT).await?;
    Ok(HttpFullResponse { status, headers: resp_headers, body: resp_body })
}

/// `Addressable::URI.form_encode`'s escaping: unreserved characters stay,
/// a space is `+`, everything else is `%XX`.
fn form_escape(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

async fn exchange<S: AsyncRead + AsyncWrite + Unpin>(
    mut s: S,
    request: &[u8],
    read_timeout: Duration,
    headers_only: bool,
) -> Result<(u16, Option<String>, Vec<(String, String)>, Vec<u8>), HttpError> {
    s.write_all(request).await.map_err(|e| HttpError::Io(e.to_string()))?;
    let mut raw = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        let n = match tokio::time::timeout(read_timeout, s.read(&mut buf)).await {
            Err(_) => return Err(HttpError::ReadTimeout),
            Ok(Ok(n)) => n,
            // a TLS peer closing without close_notify still ends the body
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => 0,
            Ok(Err(e)) => return Err(HttpError::Io(e.to_string())),
        };
        if n == 0 {
            break;
        }
        let start = raw.len().saturating_sub(3);
        raw.extend_from_slice(&buf[..n]);
        if headers_only && raw[start..].windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or(HttpError::Io("no header end".into()))?;
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let mut body = raw[split + 4..].to_vec();
    let mut lines = head.split("\r\n");
    let status: u16 = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .ok_or(HttpError::Io("bad status line".into()))?;
    let mut location = None;
    let mut chunked = false;
    let mut resp_headers = Vec::new();
    for l in lines {
        let Some((k, v)) = l.split_once(':') else { continue };
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
        if k == "location" {
            location = Some(v.to_string());
        } else if k == "transfer-encoding" && v.eq_ignore_ascii_case("chunked") {
            chunked = true;
        }
        resp_headers.push((k, v.to_string()));
    }
    if headers_only {
        body.clear();
    } else if chunked {
        body = dechunk(&body).ok_or(HttpError::Io("bad chunked body".into()))?;
    }
    Ok((status, location, resp_headers, body))
}

fn dechunk(mut raw: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let eol = raw.windows(2).position(|w| w == b"\r\n")?;
        let size_hex = std::str::from_utf8(&raw[..eol]).ok()?.split(';').next()?.trim();
        let size = usize::from_str_radix(size_hex, 16).ok()?;
        raw = &raw[eol + 2..];
        if size == 0 {
            return Some(out);
        }
        out.extend_from_slice(raw.get(..size)?);
        raw = raw.get(size + 2..)?;
    }
}

/// The Lua scripts are shared with Canvas::FailurePercentCounter. Both
/// sorted sets must use the same Redis hash tag and the request's clock.
struct PercentCounter {
    count: String,
    failures: String,
    window: String,
    clock: crate::ctx::Clock,
}

impl PercentCounter {
    fn rate(&self, redis: &mut RedisClient, min_samples: i64) -> f64 {
        const RATE: &str = include_str!("../../../../lib/canvas/failure_percent_counter/failure_rate.lua");
        let now = self.clock.now().timestamp().to_string();
        redis
            .cmd(&["EVAL", RATE, "1", &self.count, &self.failures, &now, &self.window, &min_samples.to_string()])
            .ok()
            .and_then(|v| v.into_string())
            .and_then(|s| s.parse().ok())
            .unwrap_or(0.0)
    }

    fn increment(&self, redis: &mut RedisClient, key: &str) {
        const INCREMENT: &str = include_str!("../../../../lib/canvas/failure_percent_counter/increment_counter.lua");
        let now = self.clock.now().timestamp().to_string();
        let uuid = crate::api::error_report::request_context_id();
        let _ = redis.cmd(&["EVAL", INCREMENT, "1", &self.count, key, &now, &uuid, &self.window]);
    }
}

async fn service_setting(
    pool: &canvas_db::PgPool,
    service: &str,
    name: &str,
    default: &str,
) -> Result<String, crate::api::Fallback> {
    if let Some(value) = canvas_db::settings::get(pool, &format!("service_{service}_{name}")).await? {
        return Ok(value);
    }
    Ok(canvas_db::settings::get(pool, &format!("service_generic_{name}")).await?.unwrap_or_else(|| default.into()))
}

/// `Canvas.timeout_protection(service)` without `raise_on_timeout`: `None`
/// when the service's timeout count has reached its cutoff (the call is
/// skipped) or the call times out (counted).
pub async fn timeout_protection<T, F>(
    pool: &canvas_db::PgPool,
    service: &str,
    test_mode: bool,
    clock: crate::ctx::Clock,
    call: F,
) -> Result<Option<T>, crate::api::Fallback>
where
    F: std::future::Future<Output = T>,
{
    Ok(match protect(pool, service, test_mode, clock, 15.0, call).await? {
        Protected::Ran(v) => Some(v),
        Protected::Cutoff | Protected::TimedOut => None,
    })
}

/// How a `Canvas.timeout_protection` block ended.
pub enum Protected<T> {
    Ran(T),
    /// `Canvas::TimeoutCutoff`: the error count reached the cutoff, so the
    /// block never ran.
    Cutoff,
    /// `Timeout::Error`: the block ran past the timeout (counted).
    TimedOut,
}

/// `Canvas.timeout_protection(service, fallback_timeout_length:)`, telling
/// a cutoff from a timeout (what `raise_on_timeout` callers rescue).
pub async fn protect<T, F>(
    pool: &canvas_db::PgPool,
    service: &str,
    test_mode: bool,
    clock: crate::ctx::Clock,
    fallback_timeout: f64,
    call: F,
) -> Result<Protected<T>, crate::api::Fallback>
where
    F: std::future::Future<Output = T>,
{
    use crate::api::paginate::ruby_to_i;
    let setting = |name: String| async move { canvas_db::settings::get(pool, &name).await };
    let timeout = setting(format!("service_{service}_timeout")).await?
        .map_or(fallback_timeout, |s| ruby_to_f(&s));
    let mut redis = redis(test_mode);
    let key = format!("service:timeouts:{service}:error_count");
    let mut percent = None;
    let mut ttl = 0;
    if let Some(client) = redis.as_mut() {
        // Finish all settings reads before mutating Redis or issuing the request.
        ttl = ruby_to_i(&service_setting(pool, service, "error_ttl", "60").await?);
        if setting(format!("service_{service}_timeout_protection_method")).await?.as_deref() == Some("percentage") {
            let base = format!("service:timeouts:{service}:percent_counter");
            let active = format!("{base}:protection_activated");
            if client.get(&active).ok().flatten().is_some() {
                return Ok(Protected::Cutoff);
            }
            let threshold = service_setting(pool, service, "failure_rate_cutoff", ".2").await?;
            let min = ruby_to_i(&service_setting(pool, service, "min_samples", "100").await?);
            let period = ruby_to_i(&service_setting(pool, service, "counter_window", "60").await?);
            let counter = PercentCounter {
                count: format!("{{{base}}}:total_count"),
                failures: format!("{{{base}}}:fail"),
                window: period.to_string(),
                clock,
            };
            // Rails tests the rate *before* counting this call. Even a
            // success can take the counter over the minimum sample size.
            if counter.rate(client, min) >= threshold.trim().parse::<f64>().unwrap_or(0.0) {
                let _ = client.cmd(&["SET", &active, "true"]);
                let _ = client.expire(&active, ttl);
                return Ok(Protected::Cutoff);
            }
            counter.increment(client, &counter.count);
            percent = Some(counter);
        } else {
            let cutoff = ruby_to_i(&service_setting(pool, service, "cutoff", "3").await?);
            let count = client.get(&key).ok().flatten().as_deref().map_or(0, ruby_to_i);
            if count >= cutoff {
                return Ok(Protected::Cutoff);
            }
        }
    }
    // Timeout.timeout(nil or 0) runs the block without a deadline.
    if timeout == 0.0 {
        return Ok(Protected::Ran(call.await));
    }
    match tokio::time::timeout(Duration::try_from_secs_f64(timeout).unwrap_or_default(), call).await {
        Ok(v) => Ok(Protected::Ran(v)),
        Err(_) => {
            if let Some(client) = redis.as_mut() {
                if let Some(counter) = percent {
                    counter.increment(client, &counter.failures);
                } else {
                    let _ = client.cmd(&["INCRBY", &key, "1"]);
                    let _ = client.expire(&key, ttl);
                }
            }
            Ok(Protected::TimedOut)
        }
    }
}

/// Ruby's `String#to_f`: the longest leading decimal number, else 0.0.
pub fn ruby_to_f(s: &str) -> f64 {
    let t = s.trim_start();
    let b = t.as_bytes();
    let mut i = 0;
    if i < b.len() && matches!(b[i], b'+' | b'-') {
        i += 1;
    }
    let digits = |i: &mut usize| {
        let start = *i;
        while *i < b.len() && (b[*i].is_ascii_digit() || (b[*i] == b'_' && *i > start && *i + 1 < b.len() && b[*i + 1].is_ascii_digit())) {
            *i += 1;
        }
        *i > start
    };
    let int = digits(&mut i);
    let mut end = i;
    if i < b.len() && b[i] == b'.' {
        let mut j = i + 1;
        if digits(&mut j) {
            end = j;
            i = j;
        }
    }
    if !int && end == 0 {
        return 0.0;
    }
    if i < b.len() && matches!(b[i], b'e' | b'E') {
        let mut j = i + 1;
        if j < b.len() && matches!(b[j], b'+' | b'-') {
            j += 1;
        }
        if digits(&mut j) {
            end = j;
        }
    }
    t[..end].replace('_', "").parse().unwrap_or(0.0)
}

/// The Ruby exception `CanvasHttp.request` (or `Net::HTTP` under it)
/// raises for `err` on `url`: its class and message.
pub fn ruby_error(err: &HttpError, url: &str) -> (&'static str, String) {
    let h = host(url).unwrap_or_default();
    let port = url
        .split_once("://")
        .and_then(|(_, r)| r.split(['/', '?', '#']).next())
        .and_then(|a| a.rsplit_once(':'))
        .and_then(|(_, p)| p.parse::<u16>().ok())
        .unwrap_or(if url.starts_with("https://") { 443 } else { 80 });
    match err {
        HttpError::Url => ("URI::InvalidURIError", format!("bad URI (is not URI?): {url:?}")),
        HttpError::Unresolvable => ("CanvasHttp::UnresolvableUriError", format!("{h} cannot be resolved to any address")),
        HttpError::Insecure => ("CanvasHttp::InsecureUriError", "CanvasHttp::InsecureUriError".into()),
        HttpError::CircuitOpen => ("CanvasHttp::CircuitBreakerError", "CanvasHttp::CircuitBreakerError".into()),
        HttpError::TooManyRedirects => ("CanvasHttp::TooManyRedirectsError", "CanvasHttp::TooManyRedirectsError".into()),
        HttpError::OpenTimeout => ("Net::OpenTimeout", format!("Failed to open TCP connection to {h}:{port} (execution expired)")),
        HttpError::ReadTimeout => ("Net::ReadTimeout", "Net::ReadTimeout with #<TCPSocket:(closed)>".into()),
        HttpError::Io(m) if m.contains("Connection refused") => (
            "Errno::ECONNREFUSED",
            format!("Failed to open TCP connection to {h}:{port} (Connection refused - connect(2) for \"{h}\" port {port})"),
        ),
        HttpError::Io(m) if m.contains("Connection reset") => ("Errno::ECONNRESET", "Connection reset by peer".into()),
        HttpError::Io(m) => ("SystemCallError", m.clone()),
    }
}
