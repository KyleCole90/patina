//! `DynamicSettings` (`gems/dynamic_settings/lib/dynamic_settings.rb`):
//! reads configuration from Consul KV when `config/consul.yml` configures the
//! current Rails environment, and from `config/dynamic_settings.yml` (plus
//! `settings` rows prefixed `dynamic_settings:store/` for the `store` tree)
//! otherwise.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine;
use canvas_db::PgPool;
use serde::Deserialize;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use tokio_rustls::rustls::{self, ClientConfig, DigitallySignedStruct, SignatureScheme};
use yaml_rust2::{Yaml, YamlLoader};

const CACHE_KEY_PREFIX: &str = "dynamic_settings/";
pub const DEFAULT_TTL: Duration = Duration::from_secs(300);

#[derive(Debug, Clone)]
pub struct ConsulConfig {
    pub host: String,
    pub port: u16,
    pub ssl: bool,
    pub acl_token: Option<String>,
    pub connect_timeout: Duration,
    pub timeout: Duration,
    pub environment: Option<String>,
    pub global_dc: Option<String>,
    pub default_service: String,
    pub retry_limit: u32,
    pub retry_base: f64,
    pub circuit_breaker_interval: Option<Duration>,
}

#[derive(Debug, Clone)]
pub struct ConsulError(pub String);

impl std::fmt::Display for ConsulError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ConsulError {}

impl ConsulError {
    /// What `PrefixProxy#fetch` re-raises once its retries fail and no
    /// stale value or failsafe answers: Diplomat's error for a tripped
    /// breaker or a bad response, Faraday's for a connection.
    pub fn raised(self) -> crate::api::Fallback {
        let class = if self.0.starts_with("consul connect") || self.0.starts_with("consul tls") || self.0.starts_with("consul write")
            || self.0.starts_with("consul read")
        {
            "Faraday::ConnectionFailed"
        } else {
            "Diplomat::UnknownStatus"
        };
        crate::api::Fallback::raised(class, self.0)
    }
}

#[derive(Clone)]
struct CacheEntry {
    value: Option<String>,
    expires_at: Instant,
}

#[derive(Default)]
struct LoadedFiles {
    env: String,
    consul: Option<ConsulConfig>,
    fallback_yaml: Option<Yaml>,
}

#[derive(Default)]
struct StoreState {
    loaded: Option<LoadedFiles>,
    kv_cache: HashMap<String, CacheEntry>,
    tree_cache: HashMap<String, Instant>,
    circuit_tripped_at: Option<Instant>,
}

static STORE: OnceLock<Mutex<StoreState>> = OnceLock::new();

fn store() -> &'static Mutex<StoreState> {
    STORE.get_or_init(|| Mutex::new(StoreState::default()))
}

/// Drops cached Consul values, circuit breaker state, and loaded YAML files
/// (`DynamicSettings.on_reload!` / `ConfigFile.reset_cache`).
pub fn reset_cache() {
    if let Ok(mut g) = store().lock() {
        g.loaded = None;
        g.kv_cache.clear();
        g.tree_cache.clear();
        g.circuit_tripped_at = None;
    }
}

/// `PrefixProxy#check_cache`: rewrite the failsafe file when its value
/// changed. Rails ignores a permission error writing it.
fn check_cache(file: &std::path::Path, value: Option<&str>) {
    use canvas_core::yaml::{self, Value};
    let value = value.map_or(Value::Nil, |v| Value::Str(v.into()));
    let cached = std::fs::read_to_string(file).ok().and_then(|t| yaml::decode(&t).ok());
    if cached.as_ref() != Some(&value) {
        let _ = std::fs::write(file, yaml::encode(&value));
    }
}

fn canvas_root() -> PathBuf {
    PathBuf::from(std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into()))
}

pub fn rails_env(test_mode: bool) -> String {
    if test_mode {
        return "test".into();
    }
    if let Ok(env) = std::env::var("RAILS_ENV")
        && !env.is_empty()
    {
        return env;
    }
    "production".into()
}

fn load_yaml_section(root: &std::path::Path, name: &str, env: &str) -> Option<Yaml> {
    let text = std::fs::read_to_string(root.join(format!("config/{name}.yml"))).ok()?;
    let doc = YamlLoader::load_from_str(&text).ok()?.into_iter().next()?;
    let section = doc[env].clone();
    if section.is_badvalue() || section.is_null() { None } else { Some(section) }
}

fn parse_consul_config(section: &Yaml) -> Option<ConsulConfig> {
    let hash = section.as_hash()?;
    if hash.is_empty() {
        return None;
    }
    let get = |k: &str| hash.get(&Yaml::String(k.to_string()));
    let str_opt = |k: &str| -> Option<String> {
        match get(k)? {
            Yaml::String(s) if !s.is_empty() => Some(s.clone()),
            Yaml::Integer(i) => Some(i.to_string()),
            _ => None,
        }
    };
    let f64_opt = |k: &str| -> Option<f64> {
        match get(k)? {
            Yaml::Integer(i) => Some(*i as f64),
            Yaml::Real(r) => r.parse().ok(),
            Yaml::String(s) => s.parse().ok(),
            _ => None,
        }
    };
    let host = str_opt("host")?;
    let port = match get("port")? {
        Yaml::Integer(i) => u16::try_from(*i).ok()?,
        Yaml::String(s) => s.parse().ok()?,
        _ => return None,
    };
    let ssl = match get("ssl") {
        Some(Yaml::Boolean(b)) => *b,
        Some(Yaml::String(s)) => s != "false",
        None | Some(Yaml::Null) => true,
        _ => true,
    };
    let connect_timeout = Duration::from_secs_f64(f64_opt("connect_timeout").unwrap_or(5.0).max(0.1));
    let timeout = Duration::from_secs_f64(f64_opt("timeout").unwrap_or(10.0).max(0.1));
    let retry_limit = f64_opt("retry_limit").map_or(1, |v| v.max(0.0) as u32);
    let retry_base = f64_opt("retry_base").unwrap_or(1.4);
    let circuit_breaker_interval = f64_opt("circuit_breaker_interval")
        .filter(|v| *v > 0.0)
        .map(Duration::from_secs_f64);
    Some(ConsulConfig {
        host,
        port,
        ssl,
        acl_token: str_opt("acl_token"),
        connect_timeout,
        timeout,
        environment: str_opt("environment"),
        global_dc: str_opt("global_dc"),
        default_service: str_opt("service").unwrap_or_else(|| "canvas".into()),
        retry_limit,
        retry_base,
        circuit_breaker_interval,
    })
}

fn ensure_loaded(test_mode: bool) -> (Option<ConsulConfig>, Option<Yaml>) {
    let env = rails_env(test_mode);
    if let Ok(mut g) = store().lock() {
        if let Some(loaded) = &g.loaded
            && loaded.env == env
        {
            return (loaded.consul.clone(), loaded.fallback_yaml.clone());
        }
        let root = canvas_root();
        let consul = load_yaml_section(&root, "consul", &env).and_then(|s| parse_consul_config(&s));
        let fallback_yaml = load_yaml_section(&root, "dynamic_settings", &env);
        let out = (consul.clone(), fallback_yaml.clone());
        g.loaded = Some(LoadedFiles { env, consul, fallback_yaml });
        return out;
    }
    let root = canvas_root();
    let consul = load_yaml_section(&root, "consul", &env).and_then(|s| parse_consul_config(&s));
    let fallback_yaml = load_yaml_section(&root, "dynamic_settings", &env);
    (consul, fallback_yaml)
}

/// Whether `config/consul.yml` configures Consul for this environment.
pub fn use_consul(test_mode: bool) -> bool {
    ensure_loaded(test_mode).0.is_some()
}

/// Builder matching `DynamicSettings.find(...)`.
#[derive(Clone, Debug)]
pub struct Proxy {
    prefix: Option<String>,
    tree: String,
    service: Option<String>,
    cluster: Option<String>,
    default_ttl: Duration,
    ignore_fallback_overrides: bool,
    failsafe_cache: bool,
}

pub fn find(prefix: Option<&str>) -> Proxy {
    Proxy {
        prefix: prefix.map(str::to_string),
        tree: "config".into(),
        service: None,
        cluster: None,
        default_ttl: DEFAULT_TTL,
        ignore_fallback_overrides: false,
        failsafe_cache: false,
    }
}

impl Proxy {
    pub fn tree(mut self, tree: &str) -> Self {
        self.tree = tree.into();
        self
    }

    pub fn service(mut self, service: &str) -> Self {
        self.service = Some(service.into());
        self
    }

    pub fn cluster(mut self, cluster: &str) -> Self {
        self.cluster = Some(cluster.into());
        self
    }

    pub fn ttl(mut self, ttl: Duration) -> Self {
        self.default_ttl = ttl;
        self
    }

    /// `failsafe_cache: Rails.root.join("config")`: Consul's answer is kept
    /// in `config/<key>.cached` and read back when Consul fails.
    pub fn failsafe_cache(mut self) -> Self {
        self.failsafe_cache = true;
        self
    }

    pub fn ignore_fallback_overrides(mut self, ignore: bool) -> Self {
        self.ignore_fallback_overrides = ignore;
        self
    }

    pub fn for_prefix(&self, ext: &str) -> Self {
        let mut next = self.clone();
        next.prefix = Some(match &self.prefix {
            Some(p) => format!("{p}/{ext}"),
            None => ext.to_string(),
        });
        next
    }

    /// PrefixProxy.set_keys(global: true). Key rotation must publish all
    /// three positions in one Consul transaction or leave them unchanged.
    pub async fn set_global_keys(&self, test_mode: bool, values: &[(&str, String)]) -> Result<(), ConsulError> {
        let cfg = ensure_loaded(test_mode).0.ok_or_else(|| ConsulError("Consul is not configured".into()))?;
        let service = self.service.as_deref().unwrap_or(&cfg.default_service);
        let ops: Vec<_> = values.iter().map(|(name, value)| {
            let key = join_parts(&[Some("global"), Some(&self.tree), Some(service),
                cfg.environment.as_deref(), self.prefix.as_deref(), Some(name)]);
            serde_json::json!({"KV":{"Verb":"set","Key":key,
                "Value":base64::engine::general_purpose::STANDARD.encode(value)}})
        }).collect();
        let scheme = if cfg.ssl { "https" } else { "http" };
        let mut url = format!("{scheme}://{}:{}/v1/txn", cfg.host, cfg.port);
        if let Some(dc) = cfg.global_dc.as_deref().filter(|dc| !dc.is_empty()) {
            url.push_str("?dc=");
            url.push_str(&encode_kv_path(dc));
        }
        let mut headers = vec![("Content-Type", "application/json")];
        if let Some(token) = cfg.acl_token.as_deref() {
            headers.push(("X-Consul-Token", token));
        }
        let body = serde_json::to_vec(&ops).map_err(|_| ConsulError("Invalid Consul transaction".into()))?;
        let result = tokio::time::timeout(cfg.timeout, crate::canvas_http::service_request("PUT", &url, &headers, &body))
            .await.map_err(|_| ConsulError("Consul transaction timed out".into()))?
            .map_err(|_| ConsulError("Consul transaction failed".into()))?;
        if result.status != 200 {
            return Err(ConsulError(format!("Consul transaction HTTP {}", result.status)));
        }
        reset_cache();
        Ok(())
    }

    /// `proxy.fetch(key, failsafe: nil)`: returns `None` on Consul error.
    pub async fn get_failsafe(&self, pool: Option<&PgPool>, test_mode: bool, key: &str) -> Option<String> {
        self.fetch(pool, test_mode, key, Some(None)).await.ok().flatten()
    }

    /// `proxy.fetch(key, **kwargs)`.
    /// `failsafe`: `None` raises on Consul failure; `Some(val)` returns `Ok(val)`.
    pub async fn fetch(
        &self,
        pool: Option<&PgPool>,
        test_mode: bool,
        key: &str,
        failsafe: Option<Option<String>>,
    ) -> Result<Option<String>, ConsulError> {
        let (consul, fallback_yaml) = ensure_loaded(test_mode);
        match consul {
            Some(cfg) => self.fetch_consul(&cfg, key, failsafe).await,
            None => Ok(self.fetch_fallback(fallback_yaml.as_ref(), pool, key).await),
        }
    }

    async fn fetch_fallback(&self, root: Option<&Yaml>, pool: Option<&PgPool>, key: &str) -> Option<String> {
        let service = self.service.as_deref().unwrap_or("canvas");
        if self.tree == "store"
            && !self.ignore_fallback_overrides
            && let Some(pool) = pool
        {
            let mut parts = vec![self.tree.as_str(), service];
            if let Some(p) = self.prefix.as_deref() {
                parts.extend(p.split('/').filter(|s| !s.is_empty()));
            }
            parts.push(key);
            let setting_name = format!("dynamic_settings:{}", parts.join("/"));
            if let Ok(Some(val)) = canvas_db::settings::get_raw(pool, &setting_name).await {
                return val;
            }
        }
        let mut cur = root?;
        cur = yaml_get(cur, &self.tree)?;
        cur = yaml_get(cur, service)?;
        if let Some(prefix) = &self.prefix {
            for seg in prefix.split('/').filter(|s| !s.is_empty()) {
                cur = yaml_get(cur, seg)?;
            }
        }
        yaml_scalar_to_string(yaml_get(cur, key)?)
    }

    async fn fetch_consul(
        &self,
        cfg: &ConsulConfig,
        key: &str,
        failsafe: Option<Option<String>>,
    ) -> Result<Option<String>, ConsulError> {
        let service = self.service.as_deref().unwrap_or(cfg.default_service.as_str());
        let env = cfg.environment.as_deref();
        let (primary_keys, fallback_keys) = resolve_key_order(
            &self.tree,
            service,
            env,
            self.cluster.as_deref(),
            self.prefix.as_deref(),
            key,
        );
        let tree_key = join_parts(&[Some(self.tree.as_str()), Some(service), env]);
        let ttl = self.default_ttl;
        let subtree_ttl = ttl.saturating_mul(2);

        // 1. Check local cache for primary keys first (non-nil hits return immediately).
        if let Ok(g) = store().lock() {
            let now = Instant::now();
            for k in &primary_keys {
                let ck = format!("{CACHE_KEY_PREFIX}{k}");
                if let Some(entry) = g.kv_cache.get(&ck)
                    && entry.expires_at > now
                    && let Some(val) = &entry.value
                {
                    return Ok(Some(val.clone()));
                }
            }
        }

        let cache_file = self.failsafe_cache.then(|| canvas_root().join("config").join(format!("{key}.cached")));
        let mut retry_count: u32 = 1;
        loop {
            let attempt = self
                .fetch_consul_once(cfg, &primary_keys, &fallback_keys, &tree_key, ttl, subtree_ttl)
                .await;
            match attempt {
                Ok(v) => {
                    if let Some(file) = &cache_file {
                        check_cache(file, v.as_deref());
                    }
                    return Ok(v);
                }
                Err(err) => {
                    // Stale cache fallback (`fetch_without_expiration(CACHE_KEY_PREFIX + keys.first)`).
                    if let Some(first) = primary_keys.first()
                        && let Ok(g) = store().lock()
                    {
                        let ck = format!("{CACHE_KEY_PREFIX}{first}");
                        if let Some(val) = g.kv_cache.get(&ck).and_then(|e| e.value.clone()) {
                            return Ok(Some(val));
                        }
                    }

                    let tripped = circuit_tripped(cfg);
                    if cfg.retry_limit > 0 && retry_count < cfg.retry_limit && !tripped {
                        let backoff = cfg.retry_base.powi(retry_count as i32).max(0.0);
                        retry_count += 1;
                        tracing::warn!("[DYNAMIC_SETTINGS] Consul error ({err}); retrying in {backoff:.2}s");
                        tokio::time::sleep(Duration::from_secs_f64(backoff)).await;
                        continue;
                    }

                    if !tripped && let Ok(mut g) = store().lock() {
                        g.circuit_tripped_at = Some(Instant::now());
                    }

                    if let Some(file) = cache_file.as_ref().filter(|f| f.exists()) {
                        return match std::fs::read_to_string(file).map(|t| canvas_core::yaml::decode(&t)) {
                            Ok(Ok(canvas_core::yaml::Value::Str(v))) => Ok(Some(v)),
                            Ok(Ok(canvas_core::yaml::Value::Nil)) => Ok(None),
                            _ => Err(ConsulError(format!("unreadable {}", file.display()))),
                        };
                    }
                    if let Some(fs) = failsafe {
                        return Ok(fs);
                    }
                    return Err(err);
                }
            }
        }
    }

    async fn fetch_consul_once(
        &self,
        cfg: &ConsulConfig,
        primary_keys: &[String],
        fallback_keys: &[String],
        tree_key: &str,
        ttl: Duration,
        subtree_ttl: Duration,
    ) -> Result<Option<String>, ConsulError> {
        if circuit_tripped(cfg) {
            return Err(ConsulError("Consul is unavailable because the circuit breaker has tripped".into()));
        }

        // 2. Pre-cache the entire tree (`tree/service/environment`).
        let tree_cache_key = format!("{CACHE_KEY_PREFIX}{tree_key}/");
        let tree_fresh = store()
            .lock()
            .ok()
            .and_then(|g| g.tree_cache.get(&tree_cache_key).copied())
            .is_some_and(|exp| exp > Instant::now());
        if !tree_fresh {
            match consul_kv_get_all(cfg, tree_key).await? {
                Some(entries) => {
                    if let Ok(mut g) = store().lock() {
                        let now = Instant::now();
                        for (k, v) in entries {
                            g.kv_cache.insert(
                                format!("{CACHE_KEY_PREFIX}{k}"),
                                CacheEntry { value: v, expires_at: now + subtree_ttl },
                            );
                        }
                        g.tree_cache.insert(tree_cache_key, now + ttl);
                    }
                }
                None => {
                    if let Ok(mut g) = store().lock() {
                        g.tree_cache.insert(tree_cache_key, Instant::now() + ttl);
                    }
                }
            }
        }

        // 3. Check primary keys (populated from tree or fetched individually).
        for k in primary_keys {
            let ck = format!("{CACHE_KEY_PREFIX}{k}");
            let cached = store().lock().ok().and_then(|g| {
                g.kv_cache.get(&ck).filter(|e| e.expires_at > Instant::now()).map(|e| e.value.clone())
            });
            let val = match cached {
                Some(v) => v,
                None => {
                    let fetched = consul_kv_get(cfg, k).await?;
                    if let Ok(mut g) = store().lock() {
                        g.kv_cache.insert(ck, CacheEntry { value: fetched.clone(), expires_at: Instant::now() + subtree_ttl });
                    }
                    fetched
                }
            };
            if let Some(v) = val {
                return Ok(Some(v));
            }
        }

        // 4. Check fallback keys in exact Rails order.
        for k in fallback_keys {
            let ck = format!("{CACHE_KEY_PREFIX}{k}");
            let cached = store().lock().ok().and_then(|g| {
                g.kv_cache.get(&ck).filter(|e| e.expires_at > Instant::now()).map(|e| e.value.clone())
            });
            let val = match cached {
                Some(v) => v,
                None => {
                    let fetched = consul_kv_get(cfg, k).await?;
                    if let Ok(mut g) = store().lock() {
                        g.kv_cache.insert(ck, CacheEntry { value: fetched.clone(), expires_at: Instant::now() + ttl });
                    }
                    fetched
                }
            };
            if let Some(v) = val {
                return Ok(Some(v));
            }
        }

        Ok(None)
    }
}

fn circuit_tripped(cfg: &ConsulConfig) -> bool {
    let Some(interval) = cfg.circuit_breaker_interval else { return false };
    store()
        .lock()
        .ok()
        .and_then(|g| g.circuit_tripped_at)
        .is_some_and(|at| at.elapsed() < interval)
}

fn join_parts(parts: &[Option<&str>]) -> String {
    parts.iter().filter_map(|p| *p).collect::<Vec<_>>().join("/")
}

/// Computes `(primary_keys, fallback_keys)` matching `PrefixProxy#fetch_without_request_cache`.
pub fn resolve_key_order(
    tree: &str,
    service: &str,
    environment: Option<&str>,
    cluster: Option<&str>,
    prefix: Option<&str>,
    key: &str,
) -> (Vec<String>, Vec<String>) {
    let mut primary = Vec::with_capacity(2);
    let k1 = join_parts(&[Some(tree), Some(service), environment, cluster, prefix, Some(key)]);
    primary.push(k1);
    let k2 = join_parts(&[Some(tree), Some(service), environment, prefix, Some(key)]);
    if !primary.contains(&k2) {
        primary.push(k2);
    }

    let mut fallback = Vec::with_capacity(3);
    for cand in [
        join_parts(&[Some(tree), Some(service), prefix, Some(key)]),
        join_parts(&[Some("global"), Some(tree), Some(service), environment, prefix, Some(key)]),
        join_parts(&[Some("global"), Some(tree), Some(service), prefix, Some(key)]),
    ] {
        if !primary.contains(&cand) && !fallback.contains(&cand) {
            fallback.push(cand);
        }
    }
    (primary, fallback)
}

fn yaml_get<'a>(doc: &'a Yaml, key: &str) -> Option<&'a Yaml> {
    let v = &doc[key];
    if v.is_badvalue() || v.is_null() { None } else { Some(v) }
}

fn yaml_scalar_to_string(v: &Yaml) -> Option<String> {
    match v {
        Yaml::String(s) => Some(s.clone()),
        Yaml::Integer(i) => Some(i.to_string()),
        Yaml::Real(r) => Some(r.clone()),
        Yaml::Boolean(b) => Some(if *b { "true".into() } else { "false".into() }),
        _ => None,
    }
}

// --- Consul HTTP/HTTPS KV client ---

#[derive(Deserialize)]
struct ConsulKvEntry {
    #[serde(rename = "Key")]
    key: String,
    #[serde(rename = "Value")]
    value: Option<String>,
}

/// Diplomat::Event.fire with the configured Consul ACL token.
pub async fn fire_event(test_mode:bool,name:&str,dc:Option<&str>,body:&str)->Result<(),ConsulError>{
    let cfg = ensure_loaded(test_mode).0.ok_or_else(|| ConsulError("Consul is not configured".into()))?;
    let scheme = if cfg.ssl { "https" } else { "http" };
    let mut url = format!("{scheme}://{}:{}/v1/event/fire/{}", cfg.host, cfg.port,encode_kv_path(name));
    if let Some(dc)=dc{
        url.push_str("?dc=");
        url.push_str(&encode_kv_path(dc));
    }
    let headers: Vec<_>=cfg.acl_token.as_deref().map(|v|("X-Consul-Token",v)).into_iter().collect();
    let result=tokio::time::timeout(cfg.timeout,crate::canvas_http::service_request("PUT",&url,&headers,body.as_bytes()))
        .await.map_err(|_|ConsulError("Consul event timed out".into()))?
        .map_err(|_|ConsulError("Consul event failed".into()))?;
    if result.status != 200 { return Err(ConsulError(format!("Consul event HTTP {}",result.status))); }
    Ok(())
}

fn encode_kv_path(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    for b in key.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn decode_consul_value(raw: Option<String>) -> Option<String> {
    let b64 = raw?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64.trim()).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

async fn consul_kv_get(cfg: &ConsulConfig, key: &str) -> Result<Option<String>, ConsulError> {
    let path = format!("/v1/kv/{}?stale=true", encode_kv_path(key));
    let Some(body) = consul_http_get(cfg, &path).await? else {
        return Ok(None);
    };
    let entries: Vec<ConsulKvEntry> = serde_json::from_slice(&body)
        .map_err(|e| ConsulError(format!("consul json decode: {e}")))?;
    Ok(entries.into_iter().next().and_then(|e| decode_consul_value(e.value)))
}

async fn consul_kv_get_all(
    cfg: &ConsulConfig,
    prefix: &str,
) -> Result<Option<Vec<(String, Option<String>)>>, ConsulError> {
    let path = format!("/v1/kv/{}?recurse=true&stale=true", encode_kv_path(prefix));
    let Some(body) = consul_http_get(cfg, &path).await? else {
        return Ok(None);
    };
    let entries: Vec<ConsulKvEntry> = serde_json::from_slice(&body)
        .map_err(|e| ConsulError(format!("consul json decode: {e}")))?;
    let pairs = entries
        .into_iter()
        .filter_map(|e| {
            let val = decode_consul_value(e.value)?;
            Some((e.key, Some(val)))
        })
        .collect();
    Ok(Some(pairs))
}

#[derive(Debug)]
struct AcceptAnyCert(Arc<rustls::crypto::CryptoProvider>);

impl ServerCertVerifier for AcceptAnyCert {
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

fn tls_connector() -> TlsConnector {
    static TLS: OnceLock<TlsConnector> = OnceLock::new();
    TLS.get_or_init(|| {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let cfg = ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .expect("tls versions")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAnyCert(provider)))
            .with_no_client_auth();
        TlsConnector::from(Arc::new(cfg))
    })
    .clone()
}

/// Sends HTTP/1.1 GET to Consul. Returns `Ok(None)` on 404, `Ok(Some(body))` on 200,
/// and `Err` on any other status or transport error.
async fn consul_http_get(cfg: &ConsulConfig, path_and_query: &str) -> Result<Option<Vec<u8>>, ConsulError> {
    let tcp = tokio::time::timeout(
        cfg.connect_timeout,
        TcpStream::connect((cfg.host.as_str(), cfg.port)),
    )
    .await
    .map_err(|_| ConsulError("consul connect timeout".into()))?
    .map_err(|e| ConsulError(format!("consul connect: {e}")))?;

    let mut req = format!(
        "GET {path_and_query} HTTP/1.1\r\nHost: {}:{}\r\nConnection: close\r\n",
        cfg.host, cfg.port
    );
    if let Some(tok) = &cfg.acl_token {
        req.push_str(&format!("X-Consul-Token: {tok}\r\n"));
    }
    req.push_str("\r\n");

    let raw = if cfg.ssl {
        let name = ServerName::try_from(cfg.host.clone())
            .map_err(|_| ConsulError(format!("invalid tls server name: {}", cfg.host)))?;
        let mut tls = tokio::time::timeout(cfg.connect_timeout, tls_connector().connect(name, tcp))
            .await
            .map_err(|_| ConsulError("consul tls handshake timeout".into()))?
            .map_err(|e| ConsulError(format!("consul tls: {e}")))?;
        exchange(&mut tls, req.as_bytes(), cfg.timeout).await?
    } else {
        let mut tcp = tcp;
        exchange(&mut tcp, req.as_bytes(), cfg.timeout).await?
    };

    parse_http_response(&raw)
}

async fn exchange<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    req: &[u8],
    timeout: Duration,
) -> Result<Vec<u8>, ConsulError> {
    tokio::time::timeout(timeout, async {
        stream.write_all(req).await.map_err(|e| ConsulError(format!("consul write: {e}")))?;
        let mut buf = Vec::with_capacity(4096);
        stream.read_to_end(&mut buf).await.map_err(|e| ConsulError(format!("consul read: {e}")))?;
        Ok(buf)
    })
    .await
    .map_err(|_| ConsulError("consul read timeout".into()))?
}

fn parse_http_response(raw: &[u8]) -> Result<Option<Vec<u8>>, ConsulError> {
    let sep = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| ConsulError("consul malformed HTTP response".into()))?;
    let head = std::str::from_utf8(&raw[..sep])
        .map_err(|_| ConsulError("consul non-utf8 headers".into()))?;
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| ConsulError(format!("consul bad status line: {status_line}")))?;
    let chunked = lines.any(|l| {
        l.split_once(':').is_some_and(|(k, v)| {
            k.eq_ignore_ascii_case("transfer-encoding") && v.to_ascii_lowercase().contains("chunked")
        })
    });
    let body_raw = &raw[sep + 4..];
    let body = if chunked { decode_chunked(body_raw)? } else { body_raw.to_vec() };
    match status {
        200 => Ok(Some(body)),
        404 => Ok(None),
        _ => Err(ConsulError(format!(
            "consul HTTP {status}: {}",
            String::from_utf8_lossy(&body)
        ))),
    }
}

fn decode_chunked(mut data: &[u8]) -> Result<Vec<u8>, ConsulError> {
    let mut out = Vec::new();
    loop {
        let nl = data
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or_else(|| ConsulError("consul malformed chunked body".into()))?;
        let size_hex = std::str::from_utf8(&data[..nl])
            .map_err(|_| ConsulError("consul bad chunk size".into()))?
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let size = usize::from_str_radix(size_hex, 16)
            .map_err(|_| ConsulError(format!("consul bad chunk size: {size_hex}")))?;
        data = &data[nl + 2..];
        if size == 0 {
            break;
        }
        if data.len() < size + 2 {
            return Err(ConsulError("consul truncated chunk".into()));
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size + 2..];
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn key_order_matches_rails_prefix_proxy() {
        let (p, f) = resolve_key_order("config", "canvas", Some("prod"), Some("c1"), Some("math-man"), "base_url");
        assert_eq!(
            p,
            vec![
                "config/canvas/prod/c1/math-man/base_url",
                "config/canvas/prod/math-man/base_url",
            ]
        );
        assert_eq!(
            f,
            vec![
                "config/canvas/math-man/base_url",
                "global/config/canvas/prod/math-man/base_url",
                "global/config/canvas/math-man/base_url",
            ]
        );

        let (p2, f2) = resolve_key_order("private", "canvas", Some("test"), None, None, "request_throttle.yml");
        assert_eq!(p2, vec!["private/canvas/test/request_throttle.yml"]);
        assert_eq!(
            f2,
            vec![
                "private/canvas/request_throttle.yml",
                "global/private/canvas/test/request_throttle.yml",
                "global/private/canvas/request_throttle.yml",
            ]
        );
    }

    #[tokio::test]
    async fn consul_tree_precache_fallback_and_stale_recovery() {
        reset_cache();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(Mutex::new(Vec::<String>::new()));
        let hits_srv = hits.clone();
        let fail_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let fail_srv = fail_flag.clone();

        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { break };
                let hits = hits_srv.clone();
                let fail = fail_srv.load(std::sync::atomic::Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("");
                    hits.lock().unwrap().push(path.to_string());
                    if fail {
                        let _ = sock.write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 4\r\n\r\ndown").await;
                        return;
                    }
                    let b64 = |s: &str| base64::engine::general_purpose::STANDARD.encode(s);
                    let resp = if path.starts_with("/v1/kv/private/canvas/test?recurse=true") {
                        let body = serde_json::json!([
                            {"Key": "private/canvas/test/k1", "Value": b64("env-val")},
                        ])
                        .to_string();
                        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len())
                    } else if path.starts_with("/v1/kv/global/private/canvas/k2") {
                        let body = serde_json::json!([
                            {"Key": "global/private/canvas/k2", "Value": b64("global-val")},
                        ])
                        .to_string();
                        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len())
                    } else {
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_string()
                    };
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let cfg = ConsulConfig {
            host: "127.0.0.1".into(),
            port,
            ssl: false,
            acl_token: Some("tok123".into()),
            connect_timeout: Duration::from_secs(2),
            timeout: Duration::from_secs(2),
            environment: Some("test".into()),
            global_dc: None,
            default_service: "canvas".into(),
            retry_limit: 1,
            retry_base: 1.4,
            circuit_breaker_interval: Some(Duration::from_secs(60)),
        };

        // k1 comes from tree precache
        let v1 = find(None).tree("private").fetch_consul(&cfg, "k1", Some(None)).await.unwrap();
        assert_eq!(v1.as_deref(), Some("env-val"));
        // Second call hits cache without another Consul request
        let count_after_k1 = hits.lock().unwrap().len();
        let v1_again = find(None).tree("private").fetch_consul(&cfg, "k1", Some(None)).await.unwrap();
        assert_eq!(v1_again.as_deref(), Some("env-val"));
        assert_eq!(hits.lock().unwrap().len(), count_after_k1);

        // k2 falls back to global/private/canvas/k2
        let v2 = find(None).tree("private").fetch_consul(&cfg, "k2", Some(None)).await.unwrap();
        assert_eq!(v2.as_deref(), Some("global-val"));

        // Expire k1 + tree, break Consul -> stale cache recovery returns "env-val"
        fail_flag.store(true, std::sync::atomic::Ordering::SeqCst);
        {
            let mut g = store().lock().unwrap();
            let past = Instant::now() - Duration::from_secs(10);
            for e in g.kv_cache.values_mut() {
                e.expires_at = past;
            }
            for e in g.tree_cache.values_mut() {
                *e = past;
            }
        }
        let v1_stale = find(None).tree("private").fetch_consul(&cfg, "k1", None).await.unwrap();
        assert_eq!(v1_stale.as_deref(), Some("env-val"));

        // Uncached key when Consul is down returns failsafe
        let v3 = find(None).tree("private").fetch_consul(&cfg, "k3", Some(Some("fs".into()))).await.unwrap();
        assert_eq!(v3.as_deref(), Some("fs"));

        srv.abort();
        reset_cache();
    }
}
