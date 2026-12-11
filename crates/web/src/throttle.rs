//! The `RequestThrottle` Rack middleware for Rust-served requests: Redis
//! leaky buckets (`request_throttling:<client id>`, written by the same
//! `increment_bucket.lua` Rails runs), the `X-Request-Cost` and
//! `X-Rate-Limit-Remaining` headers, and the 403 (or 429) "Rate Limit
//! Exceeded" answer when a client's bucket is full or blocklisted.
//!
//! Like `RequestThrottle#call`: the bucket reserves the up-front cost
//! (`up_front_cost_by_path_regex` from the private dynamic settings, else
//! the client's `up_front_cost`) while the request runs, judges `full?`, and
//! then trades the reservation for the request's cost: its user CPU time
//! (the handler task's, polled on whatever thread), its SQL time
//! (`canvas_db::query_time`) and its outbound HTTP time (`CanvasHttp.cost`),
//! each weighted by its `request_throttle.*_cost_weight` setting. A request
//! Rust hands to Rails gives its reservation back first, so Rails' own
//! middleware counts it once.
//!
//! LTI Advantage service routes (controllers with `LtiServices`) all go to
//! Rails, whose middleware buckets them by the token's client id; Rust
//! doesn't reserve or judge them. InstAccess service tokens get their own
//! `service_user_key:<client_id>` bucket and `jti` blocklist check.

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
    db_cost_weight: f64,
    canvas_http_cost_weight: f64,
    /// `LeakyBucket.up_front_cost_by_path_regex`.
    up_front_cost_by_path: Vec<(regex::Regex, f64)>,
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

/// `reset`: the test-mode `X-Canvas-Test-Reset` header, on which Rails drops
/// its settings cache.
async fn settings(app: &AppState, reset: bool) -> Arc<Settings> {
    if let Some((at, s)) = SETTINGS.lock().ok().and_then(|g| g.clone())
        && at.elapsed() < SETTINGS_TTL
        && !reset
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
        db_cost_weight: ruby_to_f(&get("db_cost_weight", "1.0")),
        canvas_http_cost_weight: ruby_to_f(&canvas_db::settings::get(app.db.default_pool(), "canvas_http_cost_weight").await.ok().flatten().unwrap_or_else(|| "1.0".into())),
        up_front_cost_by_path: up_front_cost_by_path(app).await,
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
    token: Option<&str>,
    inst_tok: Option<&crate::inst_access::InstAccessToken>,
) -> Option<Vec<String>> {
    let path = uri.path();
    let mut ids = vec![];
    // `lti_advantage_client_id_and_cluster`: a valid LTI Advantage token's
    // client id and the domain root account's database server (an invalid
    // token adds nothing)
    if let Some(t) = token
        && lti_services_route(method, path)
    {
        let h = |n: &str| headers.get(n).and_then(|v| v.to_str().ok());
        let scheme = h("x-forwarded-proto").unwrap_or("http");
        let host = h("host").unwrap_or("localhost");
        let now_dt = chrono::DateTime::from_timestamp(now, 0)?;
        if let Ok(tok) = crate::routes::lti::advantage::validate(t, scheme, host, now_dt) {
            let client = match tok.client_id {
                serde_json::Value::String(s) => s,
                v => v.to_string(),
            };
            let cluster = canvas_db::lti_ags::default_database_server_id(app.db.default_pool()).await.ok().flatten().unwrap_or_default();
            ids.push(format!("lti_advantage:{client}-{cluster}"));
        }
    }
    // `site_admin_service_user_key`: an `inst-*` service with a site admin
    // developer key's token
    let service = headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).is_some_and(service_user_agent);
    if let (true, Some(t)) = (service, token)
        && let Some(dk) = site_admin_developer_key(app, t, now).await
    {
        ids.push(format!("service_user_key:{dk}"));
    }
    // `inst_access_token_authentication&.tag_identifier`
    if service
        && let Some(t) = inst_tok
        && t.instructure_service
        && let Some(cid) = t.client_id.as_deref().filter(|s| !s.is_empty())
    {
        ids.push(format!("service_user_key:{cid}"));
    }
    if let (Some(t), Some(key)) = (token, app.encryption_keys.first()) {
        ids.push(format!("token:{}", canvas_core::token::hashed(t, key)));
    }
    let raw = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|c| c.trim().strip_prefix(crate::session::COOKIE)?.strip_prefix('='));
    if let Some(raw) = raw
        && let Some(s) = crate::session::read(&app.cookie_key, raw, now)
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

/// `Lti::IMS::AdvantageAccessTokenRequestHelper.lti_advantage_route?`: a
/// route whose controller includes `Lti::IMS::Concerns::LtiServices`
/// (every such route in `config/routes.rb`; a `:param` is one segment
/// without a dot, as Rails' default constraint).
fn lti_services_route(method: &Method, path: &str) -> bool {
    const ROUTES: &[(&str, &str)] = &[
        ("DELETE", "/api/lti/accounts/:account_id/data_services/:id"),
        ("DELETE", "/api/lti/accounts/:account_id/external_tools/:external_tool_id"),
        ("DELETE", "/api/lti/asset_processor_eulas/:context_external_tool_id/user"),
        ("DELETE", "/api/lti/courses/:course_id/line_items/:id"),
        ("GET", "/api/lti/accounts/:account_id/data_services/:id"),
        ("GET", "/api/lti/accounts/:account_id/data_services"),
        ("GET", "/api/lti/accounts/:account_id/external_tools/:external_tool_id"),
        ("GET", "/api/lti/accounts/:account_id/external_tools"),
        ("GET", "/api/lti/accounts/:account_id/feature_flags/:feature"),
        ("GET", "/api/lti/accounts/:account_id"),
        ("GET", "/api/lti/asset_processors/:asset_processor_id/assets/:asset_id"),
        ("GET", "/api/lti/courses/:course_id/feature_flags/:feature"),
        ("GET", "/api/lti/courses/:course_id/line_items/:id"),
        ("GET", "/api/lti/courses/:course_id/line_items/:line_item_id/results/:id"),
        ("GET", "/api/lti/courses/:course_id/line_items/:line_item_id/results"),
        ("GET", "/api/lti/courses/:course_id/line_items"),
        ("GET", "/api/lti/courses/:course_id/names_and_roles"),
        ("GET", "/api/lti/courses/:course_id/progress/:id"),
        ("GET", "/api/lti/groups/:group_id/names_and_roles"),
        ("GET", "/api/lti/notice-handlers/:context_external_tool_id"),
        ("POST", "/api/lti/accounts/:account_id/data_services"),
        ("POST", "/api/lti/accounts/:account_id/external_tools"),
        ("POST", "/api/lti/asset_processor_eulas/:context_external_tool_id/user"),
        ("POST", "/api/lti/asset_processors/:asset_processor_id/reports"),
        ("POST", "/api/lti/courses/:course_id/line_items/:line_item_id/scores"),
        ("POST", "/api/lti/courses/:course_id/line_items"),
        ("PUT", "/api/lti/accounts/:account_id/data_services/:id"),
        ("PUT", "/api/lti/asset_processor_eulas/:context_external_tool_id/deployment"),
        ("PUT", "/api/lti/courses/:course_id/line_items/:id"),
        ("PUT", "/api/lti/developer_key/update_public_jwk"),
        ("PUT", "/api/lti/notice-handlers/:context_external_tool_id"),
    ];
    if !path.starts_with("/api/lti/") {
        return false;
    }
    let path = path.strip_suffix(".json").unwrap_or(path);
    let segs: Vec<&str> = path.trim_matches('/').split('/').collect();
    ROUTES.iter().any(|(verb, pattern)| {
        *verb == method.as_str() && {
            let pat: Vec<&str> = pattern.trim_matches('/').split('/').collect();
            pat.len() == segs.len()
                && pat.iter().zip(&segs).all(|(p, s)| if p.starts_with(':') { !s.is_empty() && !s.contains('.') } else { p == s })
        }
    })
}

/// `AccessToken.site_admin?(token)`: a usable token's global developer key
/// id, when the key lives on the default shard (every key, on one shard).
async fn site_admin_developer_key(app: &AppState, token: &str, now: i64) -> Option<i64> {
    let pool = app.db.default_pool();
    let hashes: Vec<String> = app.encryption_keys.iter().map(|k| canvas_core::token::hashed(token, k)).collect();
    let t = canvas_db::access_tokens::find_by_crypted(pool, &hashes).await.ok()??;
    let now = chrono::DateTime::from_timestamp(now, 0)?.naive_utc();
    let key = canvas_db::developer_keys::find(pool, t.developer_key_id).await.ok()??;
    // `usable?`
    let usable = t.workflow_state != "deleted"
        && t.workflow_state != "pending"
        && !t.permanent_expires_at.is_some_and(|e| e < now)
        && key.workflow_state == "active"
        && !(key.auto_expire_tokens && t.expires_at.is_some_and(|e| e < now))
        && t.user_id.is_some();
    if !usable {
        return None;
    }
    let base = canvas_db::default_shard_id(pool).await.ok()? * canvas_core::id::IDS_PER_SHARD;
    Some(base + t.developer_key_id)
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
#[derive(Clone)]
struct Limits {
    maximum: f64,
    hwm: f64,
    outflow: f64,
    up_front_cost: f64,
}

async fn limits(app: &AppState, s: &Settings, ids: &[String]) -> Limits {
    let overrides = if s.use_custom_overrides { client_overrides(app, ids).await } else { [None; 4] };
    let custom = ids.first().and_then(|id| s.custom.get(id));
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
    if let Some(hashed) = ids.first().and_then(|id| id.strip_prefix("token:")) {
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

pub async fn layer(State(app): State<AppState>, mut req: Request, next: Next) -> Response {
    let rc = req.extensions().get::<crate::request_context::RequestContext>().cloned();
    let mem_before = Usage::sample().mem_kb;
    let clock = crate::ctx::request_clock(&app, req.headers());
    let now = clock.now();
    let reset = app.test_mode && req.headers().contains_key("x-canvas-test-reset");
    if reset {
        crate::dynamic_settings::reset_cache();
        crate::inst_access::reset_cache();
    }
    let s = settings(&app, reset).await;
    let peer = crate::remote_ip::peer(&req);
    let (method, uri, headers) = (req.method().clone(), req.uri().clone(), req.headers().clone());
    let token = access_token(&headers, uri.query());
    let inst_tok = match token.as_deref() {
        Some(t) => crate::inst_access::verify_for_throttle(&app, t, now.timestamp()).await,
        None => None,
    };
    let Some(ids) = client_identifiers(
        &app,
        &method,
        &uri,
        &headers,
        peer,
        now.timestamp(),
        token.as_deref(),
        inst_tok.as_ref(),
    )
    .await
    else {
        // an LTI Advantage service route: Rails' middleware buckets it
        return next.run(req).await;
    };
    let approved = ids.iter().any(|i| s.approvelist.contains(i));
    let inst_blocked = inst_tok
        .as_ref()
        .and_then(|t| t.jti.as_deref())
        .is_some_and(|j| !j.is_empty() && s.blocklist.iter().any(|b| b == j));
    let blocked = inst_blocked || ids.iter().any(|i| s.blocklist.contains(i));
    let id = ids.first().cloned();
    let l = limits(&app, &s, &ids).await;
    let up_front = s
        .up_front_cost_by_path
        .iter()
        .find(|(re, _)| re.is_match(uri.path_and_query().map_or(uri.path(), |p| p.as_str())))
        .map_or(l.up_front_cost, |(_, c)| *c);
    let key = id.as_ref().map(|id| format!("request_throttling:{id}"));
    let prejudged = approved || blocked;
    let mut count = 0.0;
    // `reserve_capacity`: the up-front cost holds a place while the request runs
    let reservation = match (&key, prejudged) {
        (Some(k), false) => {
            if let Some(c) = increment(&app, k, up_front, now_f(&clock), &l).await {
                count = c;
            }
            let r = Reservation(Arc::new(ReservationInner {
                app: app.clone(),
                key: k.clone(),
                amount: up_front,
                limits: l.clone(),
                clock,
                released: std::sync::atomic::AtomicBool::new(false),
            }));
            req.extensions_mut().insert(r.clone());
            Some(r)
        }
        _ => None,
    };
    // `allowed?`
    let throttled = !approved && (blocked || (s.enabled && count >= l.hwm));
    let (res, used) = if throttled {
        let res = rate_limit_exceeded(s.send_429);
        let req_id = rc.as_ref().map(|r| r.id()).unwrap_or_default();
        tracing::info!(
            served = "rust",
            method = %method,
            path = %uri.path(),
            status = res.status().as_u16(),
            request_id = %req_id,
        );
        (res, Used::default())
    } else {
        Used::measure(next.run(req)).await
    };
    if res.extensions().get::<Proxied>().is_some() {
        // the proxy gave the reservation back before Rails counted it
        if let Some(r) = reservation {
            r.release().await;
        }
        return res;
    }
    let cost = used.user * s.cpu_cost_weight
        + used.db * s.db_cost_weight
        + if used.http > 0.0 { used.http * s.canvas_http_cost_weight } else { 0.0 }
        + used.extra;
    if let Some(r) = reservation
        && r.take()
        && let Some(c) = increment(&app, &r.0.key, cost - up_front, now_f(&clock), &l).await
    {
        count = c;
    }
    let remaining = if blocked { "0.0".to_string() } else { ruby_float(l.hwm - count) };
    let mut res = res;
    if id.as_ref().is_some_and(|id| !id.starts_with("session")) {
        let h = res.headers_mut();
        if !throttled && let Ok(v) = HeaderValue::from_str(&ruby_float(cost)) {
            h.insert("x-request-cost", v);
        }
        if let Ok(v) = HeaderValue::from_str(&remaining) {
            h.insert("x-rate-limit-remaining", v);
        }
    }
    if let Some(rc) = &rc {
        // `report_on_stats`, then the remaining limit
        rc.add_meta("b", mem_before);
        rc.add_meta("m", Usage::sample().mem_kb);
        rc.add_meta("u", format!("{:.2}", used.user));
        rc.add_meta("y", format!("{:.2}", used.system));
        rc.add_meta("d", format!("{:.2}", used.db));
        rc.add_meta("rlr", remaining);
    }
    res
}

/// The up-front cost a running request holds in its bucket.
#[derive(Clone)]
pub(crate) struct Reservation(Arc<ReservationInner>);

struct ReservationInner {
    app: AppState,
    key: String,
    amount: f64,
    limits: Limits,
    clock: crate::ctx::Clock,
    released: std::sync::atomic::AtomicBool,
}

impl Reservation {
    /// Claims the reservation; false when it was already given back.
    fn take(&self) -> bool {
        !self.0.released.swap(true, std::sync::atomic::Ordering::SeqCst)
    }

    /// Gives the up-front cost back without counting the request: Rails
    /// counts a request Rust hands it.
    pub(crate) async fn release(&self) {
        if self.take() {
            let r = &self.0;
            increment(&r.app, &r.key, -r.amount, now_f(&r.clock), &r.limits).await;
        }
    }
}

tokio::task_local! {
    static EXTRA_COST: std::cell::Cell<f64>;
}

/// `ApplicationController#increment_request_cost(amount)`.
pub(crate) fn increment_request_cost(amount: f64) {
    let _ = EXTRA_COST.try_with(|c| c.set(c.get() + amount));
}

/// What a request used: its task's user and system CPU seconds, and the
/// seconds its SQL and outbound HTTP calls took.
#[derive(Default, Clone, Copy)]
struct Used {
    user: f64,
    system: f64,
    db: f64,
    http: f64,
    extra: f64,
}

impl Used {
    async fn measure(f: impl std::future::Future<Output = Response> + Send + 'static) -> (Response, Used) {
        let mut timed = CpuTimed { inner: Box::pin(f), user: 0.0, system: 0.0 };
        let (((res, (user, system)), extra), t) = canvas_db::query_time::scope(async move {
            EXTRA_COST
                .scope(std::cell::Cell::new(0.0), async move {
                    let res = (&mut timed).await;
                    let extra = EXTRA_COST.with(|c| c.get());
                    ((res, (timed.user, timed.system)), extra)
                })
                .await
        })
        .await;
        (res, Used { user, system, db: t.db, http: t.http, extra })
    }
}

/// Adds the thread CPU time each poll of `inner` takes: the request's own
/// CPU time, whichever worker thread polls it (`Process.times` in Rails'
/// one-request-per-process model).
struct CpuTimed {
    inner: std::pin::Pin<Box<dyn std::future::Future<Output = Response> + Send>>,
    user: f64,
    system: f64,
}

impl std::future::Future for CpuTimed {
    type Output = Response;
    fn poll(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<Response> {
        let before = thread_times();
        let out = self.inner.as_mut().poll(cx);
        let after = thread_times();
        self.user += after.0 - before.0;
        self.system += after.1 - before.1;
        out
    }
}

/// This thread's (user, system) CPU seconds.
fn thread_times() -> (f64, f64) {
    // SAFETY: getrusage only writes the struct it is given
    let ru = unsafe {
        let mut ru: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_THREAD, &mut ru);
        ru
    };
    let secs = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
    (secs(ru.ru_utime), secs(ru.ru_stime))
}

/// `LeakyBucket.up_front_cost_by_path_regex`: `request_throttle.yml` in the
/// private dynamic settings (Consul when configured, else `config/dynamic_settings.yml`).
/// A bad entry empties the map, as Rails logs and clears it.
async fn up_front_cost_by_path(app: &AppState) -> Vec<(regex::Regex, f64)> {
    let Some(inner) = crate::dynamic_settings::find(None)
        .tree("private")
        .get_failsafe(Some(app.db.default_pool()), app.test_mode, "request_throttle.yml")
        .await
    else {
        return vec![];
    };
    let Some(conf) = yaml_rust2::YamlLoader::load_from_str(&inner).ok().and_then(|d| d.into_iter().next()) else {
        return vec![];
    };
    let Some(map) = conf["up_front_cost_by_path_regex"].as_hash() else { return vec![] };
    let mut out = vec![];
    for (k, v) in map {
        let cost = match v {
            yaml_rust2::Yaml::Integer(i) => *i as f64,
            yaml_rust2::Yaml::Real(r) => r.parse().unwrap_or(f64::NAN),
            _ => f64::NAN,
        };
        match (k.as_str().and_then(|p| regex::Regex::new(p).ok()), cost.is_finite()) {
            (Some(re), true) => out.push((re, cost)),
            _ => {
                tracing::error!("ERROR in request_throttle.yml: up_front_cost_by_path_regex must use Regex => Numeric key-value pairs");
                return vec![];
            }
        }
    }
    out
}

/// The process's memory, as `Canvas.sample_memory` reads it.
struct Usage {
    /// `/proc/self/statm`'s size, in KB.
    mem_kb: i64,
}

impl Usage {
    fn sample() -> Usage {
        let mem_kb = std::fs::read_to_string("/proc/self/statm")
            .ok()
            .and_then(|s| s.split_whitespace().next()?.parse::<i64>().ok())
            .map_or(0, |pages| pages * 4096 / 1024);
        Usage { mem_kb }
    }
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
