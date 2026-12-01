//! The `RequestThrottle` Rack middleware for Rust-served requests: Redis
//! leaky buckets (`request_throttling:<client id>`, written by the same
//! `increment_bucket.lua` Rails runs), the `X-Request-Cost` and
//! `X-Rate-Limit-Remaining` headers, and the 403 (or 429) "Rate Limit
//! Exceeded" answer when a client's bucket is full or blocklisted.
//!
//! A proxied request is left to Rails' own middleware after the up-front
//! check, so its cost is counted once. Rust doesn't reserve the transient
//! `up_front_cost` while a handler runs (it can't know in advance whether the
//! handler falls back); it adds it to the count when judging `full?`, which
//! is what Rails' reservation does for a single request.
//!
//! Not modelled: LTI Advantage JWT clients and `inst-*` service user agents
//! (Rust leaves those requests unthrottled), `up_front_cost_by_path_regex`
//! from Consul, and `extra-request-cost`. The cost is the handler's wall time
//! weighted by `request_throttle.cpu_cost_weight`, where Rails measures user
//! CPU plus DB time.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use crate::AppState;
use crate::proxy::Proxied;

const LUA: &str = include_str!("../../../../app/middleware/request_throttle/increment_bucket.lua");
/// How long a process keeps the `request_throttle.*` settings (Rails keeps
/// `Setting` values for the process's life, until a reload).
const SETTINGS_TTL: Duration = Duration::from_secs(30);

#[derive(Debug, Default)]
struct Settings {
    enabled: bool,
    cpu_cost_weight: f64,
    send_429: bool,
    use_custom_overrides: bool,
    blocklist: Vec<String>,
    approvelist: Vec<String>,
    /// `request_throttle.custom_settings`: client id => {setting => value}.
    custom: serde_json::Map<String, serde_json::Value>,
    maximum: f64,
    hwm: f64,
    outflow: f64,
    up_front_cost: f64,
}

static SETTINGS: Mutex<Option<(Instant, Arc<Settings>)>> = Mutex::new(None);

async fn settings(app: &AppState) -> Arc<Settings> {
    if let Some((at, s)) = SETTINGS.lock().ok().and_then(|g| g.clone())
        && at.elapsed() < SETTINGS_TTL
    {
        return s;
    }
    let rows = canvas_db::request_throttle::settings(app.db.default_pool()).await.unwrap_or_default();
    let get = |name: &str, default: &str| {
        rows.iter()
            .find(|(n, _)| n == name)
            .map_or_else(|| default.to_string(), |(_, v)| v.clone().unwrap_or_default())
    };
    let s = Arc::new(Settings {
        enabled: get("enabled", "true") == "true",
        cpu_cost_weight: ruby_to_f(&get("cpu_cost_weight", "1.0")),
        send_429: get("send_429_response", "false") == "true",
        use_custom_overrides: get("use_custom_overrides", "false") == "true",
        blocklist: list_from_setting(&get("blocklist", "")),
        approvelist: list_from_setting(&get("approvelist", "")),
        custom: match serde_json::from_str(&get("custom_settings", "{}")) {
            Ok(serde_json::Value::Object(m)) => m,
            _ => Default::default(),
        },
        maximum: ruby_to_f(&get("maximum", "800")),
        hwm: ruby_to_f(&get("hwm", "600")),
        outflow: ruby_to_f(&get("outflow", "10")),
        up_front_cost: ruby_to_f(&get("up_front_cost", "50")),
    });
    if let Ok(mut g) = SETTINGS.lock() {
        *g = Some((Instant::now(), s.clone()));
    }
    s
}

/// `RequestThrottle.list_from_setting`: comma separated, each entry with
/// leading space and any trailing `; comment` removed, blanks dropped.
fn list_from_setting(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|i| {
            let i = i.trim_start();
            let i = match i.find(';') {
                Some(at) if at + 1 < i.len() => &i[..at],
                _ => i,
            };
            i.trim_end().to_string()
        })
        .filter(|i| !i.is_empty())
        .collect()
}

/// Ruby `String#to_f` for the plain numbers settings hold.
fn ruby_to_f(s: &str) -> f64 {
    let t = s.trim_start();
    let end = t
        .char_indices()
        .take_while(|(i, c)| c.is_ascii_digit() || *c == '.' || ((*c == '-' || *c == '+') && *i == 0) || *c == 'e' || *c == 'E')
        .map(|(i, c)| i + c.len_utf8())
        .last()
        .unwrap_or(0);
    (0..=end).rev().find_map(|e| t[..e].parse::<f64>().ok()).filter(|v| v.is_finite()).unwrap_or(0.0)
}

/// Ruby `Float#to_s`.
pub(crate) fn ruby_float(x: f64) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    let a = x.abs();
    if a == 0.0 || (1e-4..1e16).contains(&a) {
        let s = format!("{x}");
        return if s.contains('.') { s } else { format!("{s}.0") };
    }
    let s = format!("{x:e}");
    let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
    let m = if m.contains('.') { m.to_string() } else { format!("{m}.0") };
    let (sign, digits) = e.strip_prefix('-').map_or(("+", e), |d| ("-", d));
    format!("{m}e{sign}{digits:0>2}")
}

/// `RequestThrottle#client_identifiers`, the ones a Rust-served request can
/// carry. `None`: a client the port leaves unthrottled.
async fn client_identifiers(
    app: &AppState,
    method: &Method,
    uri: &axum::http::Uri,
    headers: &HeaderMap,
    peer: Option<std::net::IpAddr>,
    now: i64,
) -> Option<Vec<String>> {
    let path = uri.path();
    let token = access_token(headers, uri.query());
    if token.is_some()
        && (path.starts_with("/api/lti/")
            || headers
                .get(header::USER_AGENT)
                .and_then(|v| v.to_str().ok())
                .is_some_and(service_user_agent))
    {
        return None;
    }
    let mut ids = vec![];
    if let (Some(t), Some(key)) = (&token, app.encryption_keys.first()) {
        ids.push(format!("token:{}", canvas_core::token::hashed(t, key)));
    }
    let raw = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|c| c.trim().strip_prefix(crate::session::COOKIE)?.strip_prefix('='));
    if let (Some(key), Some(raw)) = (&app.cookie_key, raw)
        && let Some(s) = crate::session::read(key, raw, now)
    {
        if let Some(u) = s.user_id.filter(|u| !u.is_empty()) {
            ids.push(format!("user:{u}"));
        }
        if let Some(sid) = s.session_id.filter(|s| !s.is_empty()) {
            ids.push(format!("session:{sid}"));
        }
    }
    if method == Method::POST
        && let Some(domain) = grade_passback_tool_domain(app, path).await
    {
        ids.push(format!("tool:{domain}"));
    }
    if let Some(ip) = crate::remote_ip::remote_ip(headers, peer) {
        ids.push(format!("ip:{ip}"));
    }
    Some(ids)
}

/// `AuthenticationMethods.access_token(request, :GET)`.
fn access_token(headers: &HeaderMap, query: Option<&str>) -> Option<String> {
    if let Some(auth) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok())
        && !auth.is_empty()
    {
        if let Some(("Bearer", t)) = auth.split_once(' ') {
            return Some(t.to_string());
        }
    }
    form_urlencoded::parse(query?.as_bytes())
        .filter(|(k, _)| k == "access_token")
        .last()
        .map(|(_, v)| v.into_owned())
        .filter(|v| !v.trim().is_empty())
}

/// `SERVICE_HEADER_EXPRESSION`: `^inst-[a-z0-9_-]+/[a-z0-9]+`, any case.
fn service_user_agent(ua: &str) -> bool {
    let lower = ua.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix("inst-") else { return false };
    let Some((name, version)) = rest.split_once('/') else { return false };
    !name.is_empty()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        && version.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric())
}

/// `RequestThrottle#tool_id`: the domain of the tool an LTI 1.1 grade
/// passback posts to.
async fn grade_passback_tool_domain(app: &AppState, path: &str) -> Option<String> {
    let rest = path.split("/api/lti/v1/tools/").nth(1)?;
    let (id, action) = rest.split_once('/')?;
    if !action.starts_with("grade_passback") && !action.starts_with("ext_grade_passback") {
        return None;
    }
    let id: i64 = id.parse().ok().filter(|_| id.bytes().all(|b| b.is_ascii_digit()))?;
    canvas_db::request_throttle::tool_domain(app.db.default_pool(), id).await.ok().flatten()
}

/// `LeakyBucket` limits for one client: `client_overrides`, then
/// `custom_settings`, then the `request_throttle.*` setting.
struct Limits {
    maximum: f64,
    hwm: f64,
    outflow: f64,
    up_front_cost: f64,
}

async fn limits(app: &AppState, s: &Settings, ids: &[String]) -> Limits {
    let overrides = if s.use_custom_overrides { client_overrides(app, ids).await } else { [None; 4] };
    let custom = s.custom.get(&ids[0]);
    let pick = |i: usize, name: &str, default: f64| {
        overrides[i]
            .or_else(|| {
                custom.and_then(|c| c.get(name)).and_then(|v| match v {
                    serde_json::Value::Number(n) => n.as_f64(),
                    serde_json::Value::String(s) => Some(ruby_to_f(s)),
                    _ => None,
                })
            })
            .unwrap_or(default)
    };
    Limits {
        maximum: pick(0, "maximum", s.maximum),
        hwm: pick(1, "hwm", s.hwm),
        outflow: pick(2, "outflow", s.outflow),
        up_front_cost: pick(3, "up_front_cost", s.up_front_cost),
    }
}

/// `OAuthClientConfig.find_by_cached(...).as_throttle_config` for the
/// `token:` identifier (the product and client_id ones need the developer
/// key, which only the access token row knows).
async fn client_overrides(app: &AppState, ids: &[String]) -> [Option<f64>; 4] {
    let pool = app.db.default_pool();
    let mut pairs: Vec<(String, String)> = vec![];
    if let Some(hashed) = ids[0].strip_prefix("token:") {
        let key = canvas_db::request_throttle::token_developer_key(pool, hashed).await.ok().flatten();
        if let Some((dk, product)) = key {
            if let Some(p) = product {
                pairs.push(("product".into(), p));
            }
            if let Some(dk) = dk {
                let shard = canvas_db::default_shard_id(pool).await.unwrap_or(0);
                pairs.push(("client_id".into(), (shard * canvas_core::id::IDS_PER_SHARD + dk).to_string()));
            }
        }
    }
    for id in ids {
        if let Some((t, i)) = id.split_once(':')
            && ["lti_advantage", "service_user_key", "token"].contains(&t)
        {
            pairs.push((t.into(), i.into()));
        }
    }
    if pairs.is_empty() {
        return [None; 4];
    }
    let (types, idents): (Vec<String>, Vec<String>) = pairs.into_iter().unzip();
    // the domain root account (the default one, as `Ctx` resolves it) and site admin
    let mut roots: Vec<i64> = vec![];
    for kind in ["default", "site_admin"] {
        if let Ok(Some(a)) = canvas_db::accounts::special(pool, kind).await {
            roots.push(a.id);
        }
    }
    let rows = canvas_db::request_throttle::client_configs(pool, &types, &idents, &roots).await.unwrap_or_default();
    const ORDER: [&str; 6] = ["custom", "product", "client_id", "lti_advantage", "service_user_key", "token"];
    let best = rows.into_iter().min_by_key(|r| ORDER.iter().position(|t| *t == r.0).unwrap_or(usize::MAX));
    match best {
        Some((_, m, h, o, u)) => [m, h, o, u].map(|v| v.map(f64::from)),
        None => [None; 4],
    }
}

// --- Redis ---

static CONNS: Mutex<Vec<BufReader<TcpStream>>> = Mutex::new(vec![]);
/// After a failed connect, Redis counts as off (`Canvas.redis_enabled?`
/// false) for a while, so a missing Redis doesn't cost every request a timeout.
static DOWN_UNTIL: Mutex<Option<Instant>> = Mutex::new(None);

async fn connect(test_mode: bool) -> Option<BufReader<TcpStream>> {
    let host = std::env::var("CANVAS_REDIS_HOST").unwrap_or_else(|_| "redis".into());
    let port = std::env::var("CANVAS_REDIS_PORT").ok().and_then(|v| v.parse().ok()).unwrap_or(6379u16);
    let db: u32 = if test_mode {
        std::env::var("PARALLEL_INDEX").ok().and_then(|v| v.parse().ok()).unwrap_or(1)
    } else {
        0
    };
    let stream = tokio::time::timeout(Duration::from_millis(500), TcpStream::connect((host.as_str(), port)))
        .await
        .ok()?
        .ok()?;
    let mut conn = BufReader::new(stream);
    if db != 0 {
        command(&mut conn, &["SELECT", &db.to_string()]).await?;
    }
    Some(conn)
}

async fn command(conn: &mut BufReader<TcpStream>, args: &[&str]) -> Option<Vec<String>> {
    let mut buf = format!("*{}\r\n", args.len()).into_bytes();
    for a in args {
        buf.extend_from_slice(format!("${}\r\n", a.len()).as_bytes());
        buf.extend_from_slice(a.as_bytes());
        buf.extend_from_slice(b"\r\n");
    }
    conn.get_mut().write_all(&buf).await.ok()?;
    read_reply(conn).await
}

/// Reads a reply: a status, a bulk string, or an array of bulk strings.
async fn read_reply(conn: &mut BufReader<TcpStream>) -> Option<Vec<String>> {
    let line = read_line(conn).await?;
    let (kind, rest) = line.split_at_checked(1)?;
    match kind {
        "+" | ":" => Some(vec![rest.to_string()]),
        "$" => Some(vec![read_bulk(conn, rest).await?]),
        "*" => {
            let n: usize = rest.parse().ok()?;
            let mut out = Vec::with_capacity(n);
            for _ in 0..n {
                let l = read_line(conn).await?;
                out.push(read_bulk(conn, l.strip_prefix('$')?).await?);
            }
            Some(out)
        }
        _ => None,
    }
}

async fn read_line(conn: &mut BufReader<TcpStream>) -> Option<String> {
    let mut line = String::new();
    conn.read_line(&mut line).await.ok().filter(|n| *n > 0)?;
    Some(line.trim_end_matches(['\r', '\n']).to_string())
}

async fn read_bulk(conn: &mut BufReader<TcpStream>, len: &str) -> Option<String> {
    let len: usize = len.parse().ok()?;
    let mut data = vec![0u8; len + 2];
    conn.read_exact(&mut data).await.ok()?;
    data.truncate(len);
    String::from_utf8(data).ok()
}

/// Runs one Redis command on a pooled connection. `None` when Redis is
/// unreachable (Rails' failsafe).
pub(crate) async fn redis(app: &AppState, args: &[&str]) -> Option<Vec<String>> {
    let conn = CONNS.lock().ok().and_then(|mut c| c.pop());
    let mut conn = match conn {
        Some(c) => c,
        None => {
            if DOWN_UNTIL.lock().ok().and_then(|d| *d).is_some_and(|t| Instant::now() < t) {
                return None;
            }
            match connect(app.test_mode).await {
                Some(c) => c,
                None => {
                    if let Ok(mut d) = DOWN_UNTIL.lock() {
                        *d = Some(Instant::now() + SETTINGS_TTL);
                    }
                    return None;
                }
            }
        }
    };
    let reply = tokio::time::timeout(Duration::from_millis(500), command(&mut conn, args)).await.ok().flatten()?;
    if let Ok(mut c) = CONNS.lock()
        && c.len() < 16
    {
        c.push(conn);
    }
    Some(reply)
}

/// `PageView#store_page_view_to_user_counts`: the user's global id in the
/// 5-minute `active_users:` set.
pub(crate) async fn redis_user_count(app: &AppState, bucket: &str, global_user_id: i64, exptime: i64) {
    if redis(app, &["SADD", bucket, &global_user_id.to_string()]).await.is_some() {
        redis(app, &["EXPIRE", bucket, &exptime.to_string()]).await;
    }
}

/// `LeakyBucket#increment`: leak, add `amount`, store, and return the new
/// count. `None` when Redis is unreachable (Rails rescues and keeps 0.0).
async fn increment(app: &AppState, key: &str, amount: f64, now: f64, l: &Limits) -> Option<f64> {
    let (a, t, o, m) = (ruby_float(amount), ruby_float(now), ruby_float(l.outflow), ruby_float(l.maximum));
    let reply = redis(app, &["EVAL", LUA, "1", key, &a, &t, &o, &m]).await?;
    reply.first()?.parse().ok()
}

fn rate_limit_exceeded(send_429: bool) -> Response {
    let status = if send_429 { StatusCode::TOO_MANY_REQUESTS } else { StatusCode::FORBIDDEN };
    let reason = status.canonical_reason().unwrap_or("");
    let mut res = (status, format!("{} {reason} (Rate Limit Exceeded)\n", status.as_u16())).into_response();
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
    res.headers_mut().insert("x-rate-limit-remaining", HeaderValue::from_static("0.0"));
    res
}

pub async fn layer(State(app): State<AppState>, req: Request, next: Next) -> Response {
    let clock = crate::ctx::request_clock(&app, req.headers());
    let now = clock.now();
    let s = settings(&app).await;
    let peer = crate::remote_ip::peer(&req);
    let (method, uri, headers) = (req.method().clone(), req.uri().clone(), req.headers().clone());
    let Some(ids) = client_identifiers(&app, &method, &uri, &headers, peer, now.timestamp()).await else {
        return next.run(req).await;
    };
    let approved = ids.iter().any(|i| s.approvelist.contains(i));
    let blocked = ids.iter().any(|i| s.blocklist.contains(i));
    let Some(id) = ids.first().cloned() else {
        return next.run(req).await;
    };
    if approved {
        return next.run(req).await;
    }
    let l = limits(&app, &s, &ids).await;
    let key = format!("request_throttling:{id}");
    let start = Instant::now();
    let mut count = 0.0;
    let throttled = if blocked {
        true
    } else {
        if let Some(c) = increment(&app, &key, 0.0, now_f(&clock), &l).await {
            count = c;
        }
        s.enabled && (count + l.up_front_cost).min(l.maximum) >= l.hwm
    };
    let mut res = if throttled { rate_limit_exceeded(s.send_429) } else { next.run(req).await };
    if res.extensions().get::<Proxied>().is_some() {
        return res;
    }
    let cost = start.elapsed().as_secs_f64() * s.cpu_cost_weight;
    if !blocked && let Some(c) = increment(&app, &key, cost, now_f(&clock), &l).await {
        count = c;
    }
    if !id.starts_with("session") {
        let remaining = if blocked { "0.0".to_string() } else { ruby_float(l.hwm - count) };
        let h = res.headers_mut();
        if !throttled && let Ok(v) = HeaderValue::from_str(&ruby_float(cost)) {
            h.insert("x-request-cost", v);
        }
        if let Ok(v) = HeaderValue::from_str(&remaining) {
            h.insert("x-rate-limit-remaining", v);
        }
    }
    res
}

/// `Time.zone.now.to_f`.
fn now_f(clock: &crate::ctx::Clock) -> f64 {
    let now = clock.now();
    now.timestamp() as f64 + f64::from(now.timestamp_subsec_nanos()) / 1e9
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_floats_like_ruby() {
        assert_eq!(ruby_float(600.0), "600.0");
        assert_eq!(ruby_float(0.0), "0.0");
        assert_eq!(ruby_float(0.11766988485930874), "0.11766988485930874");
        assert_eq!(ruby_float(0.00001), "1.0e-05");
        assert_eq!(ruby_float(1.5e-7), "1.5e-07");
        assert_eq!(ruby_float(-2.5), "-2.5");
        assert_eq!(ruby_float(1e16), "1.0e+16");
    }

    #[test]
    fn parses_setting_lists() {
        assert_eq!(list_from_setting(" ip:1.2.3.4; office, token:abc ,,"), vec!["ip:1.2.3.4", "token:abc"]);
        assert_eq!(ruby_to_f("12.5abc"), 12.5);
        assert_eq!(ruby_to_f("x"), 0.0);
    }

    #[test]
    fn matches_service_user_agents() {
        assert!(service_user_agent("inst-service-name/2d0c1jk2 (region: x)"));
        assert!(!service_user_agent("Mozilla/5.0"));
        assert!(!service_user_agent("inst-/abc"));
    }
}
