//! Resolve all selected stores before issuing the first clear. A missing
//! Rails environment maps to a null store, never to Redis DB zero.
use super::Result;
use canvas_web_core::routes::auth::redis_client::{self, Resp, TIMEOUT};
use canvas_web_core::{canvas_http, dynamic_settings};
use serde_json::Value;
use sqlx::PgPool;
use std::{env, path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::TcpStream,
    time::timeout,
};
use tokio_rustls::{
    TlsConnector,
    client::TlsStream,
    rustls::{
        self, ClientConfig,
        pki_types::{CertificateDer, ServerName, pem::PemObject},
    },
};
use url::Url;

enum RedisStream {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
}

impl AsyncRead for RedisStream {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => std::pin::Pin::new(s).poll_read(cx, buf),
            Self::Tls(s) => std::pin::Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for RedisStream {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        match self.get_mut() {
            Self::Plain(s) => std::pin::Pin::new(s).poll_write(cx, buf),
            Self::Tls(s) => std::pin::Pin::new(s.as_mut()).poll_write(cx, buf),
        }
    }
    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => std::pin::Pin::new(s).poll_flush(cx),
            Self::Tls(s) => std::pin::Pin::new(s.as_mut()).poll_flush(cx),
        }
    }
    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => std::pin::Pin::new(s).poll_shutdown(cx),
            Self::Tls(s) => std::pin::Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}

struct AsyncRedis {
    reader: BufReader<RedisStream>,
}

impl AsyncRedis {
    async fn checked(&mut self, args: &[&str]) -> Result<Resp> {
        let mut buf = format!("*{}\r\n", args.len()).into_bytes();
        for arg in args {
            buf.extend_from_slice(format!("${}\r\n", arg.len()).as_bytes());
            buf.extend_from_slice(arg.as_bytes());
            buf.extend_from_slice(b"\r\n");
        }
        timeout(TIMEOUT, async {
            self.reader.get_mut().write_all(&buf).await?;
            self.reader.get_mut().flush().await?;
            read_resp(&mut self.reader).await
        })
        .await
        .map_err(|_| "Redis command timed out")??
        .check()
    }
}

trait RespExt {
    fn check(self) -> Result<Resp>;
}

impl RespExt for Resp {
    fn check(self) -> Result<Resp> {
        match self {
            Resp::Error(e) => Err(format!("Redis error: {e}").into()),
            other => Ok(other),
        }
    }
}

fn read_resp<'a>(
    reader: &'a mut BufReader<RedisStream>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = std::io::Result<Resp>> + 'a>> {
    Box::pin(async move {
        let mut line = String::new();
        if reader.read_line(&mut line).await? == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "Redis closed connection",
            ));
        }
        let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
        let (prefix, rest) = trimmed.split_at(1);
        match prefix {
            "+" => Ok(Resp::Simple(rest.to_owned())),
            "-" => Ok(Resp::Error(rest.to_owned())),
            ":" => rest
                .parse::<i64>()
                .map(Resp::Int)
                .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid integer")),
            "$" => {
                let len: isize = rest
                    .parse()
                    .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid length"))?;
                if len < 0 {
                    return Ok(Resp::Bulk(None));
                }
                let mut data = vec![0u8; len as usize + 2];
                reader.read_exact(&mut data).await?;
                data.truncate(len as usize);
                Ok(Resp::Bulk(Some(data)))
            }
            "*" => {
                let len: isize = rest
                    .parse()
                    .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid array length"))?;
                if len < 0 {
                    return Ok(Resp::Array(vec![]));
                }
                let mut items = Vec::with_capacity(len as usize);
                for _ in 0..len {
                    items.push(read_resp(reader).await?);
                }
                Ok(Resp::Array(items))
            }
            _ => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid Redis response",
            )),
        }
    })
}

#[derive(Clone)]
struct ConsulEvent {
    base_url: String,
    acl_token: Option<String>,
    event: String,
    datacenters: Vec<Option<String>>,
}

const PATH_SEG: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

impl ConsulEvent {
    async fn fire(&self) -> Result<()> {
        let mut headers = Vec::new();
        if let Some(tok) = &self.acl_token {
            headers.push(("X-Consul-Token", tok.as_str()));
        }
        let encoded_event: String =
            percent_encoding::utf8_percent_encode(&self.event, PATH_SEG).collect();
        for dc in &self.datacenters {
            let mut url = format!("{}/v1/event/fire/{encoded_event}", self.base_url.trim_end_matches('/'));
            if let Some(dc) = dc {
                let encoded_dc: String =
                    percent_encoding::utf8_percent_encode(dc, PATH_SEG).collect();
                url.push_str(&format!("?dc={encoded_dc}"));
            }
            let resp = canvas_http::send_with_headers("PUT", &url, &headers, b"FLUSHDB", Duration::from_secs(10))
                .await
                .map_err(|e| format!("Consul event {}: {e:?}", self.event))?;
            if !(200..300).contains(&resp.status) {
                return Err(format!("Consul event {} returned HTTP {}", self.event, resp.status).into());
            }
        }
        Ok(())
    }
}

struct Store {
    client: AsyncRedis,
    namespace: Option<String>,
    consul: Option<ConsulEvent>,
}

impl Store {
    async fn clear(mut self) -> Result<()> {
        if let Some(namespace) = self.namespace {
            let prefix = format!("{namespace}:");
            let mut pattern = String::new();
            for c in prefix.chars() {
                if matches!(c, '*' | '?' | '[' | ']' | '\\') {
                    pattern.push('\\');
                }
                pattern.push(c);
            }
            pattern.push('*');
            let mut cursor = "0".to_owned();
            loop {
                let Resp::Array(mut result) = self
                    .client
                    .checked(&["SCAN", &cursor, "MATCH", &pattern, "COUNT", "1000"])
                    .await
                    .map_err(|e| format!("scan: {e}"))?
                else {
                    return Err("invalid cache scan".into());
                };
                let Some(Resp::Array(keys)) = result.pop() else {
                    return Err("missing cache keys".into());
                };
                cursor = result.pop().and_then(Resp::into_string).ok_or("missing cursor")?;
                for key in keys {
                    let key = key
                        .into_string()
                        .filter(|k| k.starts_with(&prefix))
                        .ok_or("invalid namespaced key")?;
                    self.client
                        .checked(&["DEL", &key])
                        .await
                        .map_err(|e| format!("delete: {e}"))?;
                }
                if cursor == "0" {
                    break;
                }
            }
        } else {
            self.client
                .checked(&["FLUSHDB"])
                .await
                .map_err(|e| format!("flush: {e}"))?;
        }
        if let Some(consul) = self.consul {
            consul.fire().await?;
        }
        Ok(())
    }
}

fn decode(raw: &str) -> Result<Value> {
    canvas_core::yaml::decode(raw)
        .and_then(|v| v.as_json())
        .map_err(|e| format!("cache configuration: {e:?}").into())
}

fn config(file: &str, environment: &str) -> Result<Value> {
    let root = PathBuf::from(env::var_os("CANVAS_ROOT").unwrap_or_else(|| ".".into()));
    let path = root.join("config").join(file);
    if !path.try_exists()? {
        return Ok(Value::Null);
    }
    Ok(decode(&std::fs::read_to_string(path)?)?[environment].clone())
}

fn tls_connector(ssl_params: Option<&Value>) -> Result<TlsConnector> {
    let verify_none = ssl_params
        .and_then(|p| p.get("verify_mode"))
        .is_some_and(|v| v.as_i64() == Some(0) || v.as_str().is_some_and(|s| s.eq_ignore_ascii_case("none")));
    if verify_none {
        return Ok(canvas_http::tls());
    }
    let ca_file = ssl_params.and_then(|p| p.get("ca_file")).and_then(Value::as_str);
    if let Some(ca_path) = ca_file {
        let mut roots = rustls::RootCertStore::empty();
        let certs = CertificateDer::pem_file_iter(ca_path).map_err(|e| format!("TLS ca_file {ca_path}: {e}"))?;
        roots.add_parsable_certificates(certs.flatten());
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let cfg = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| format!("TLS versions: {e}"))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        return Ok(TlsConnector::from(Arc::new(cfg)));
    }
    Ok(canvas_http::verified_tls())
}

async fn open(raw: &str, ssl_params: Option<&Value>) -> Result<AsyncRedis> {
    let url = Url::parse(raw)?;
    let use_tls = match url.scheme() {
        "redis" => false,
        "rediss" => true,
        _ => return Err("expected redis:// or rediss:// URL".into()),
    };
    if url.query().is_some() || url.fragment().is_some() {
        return Err("expected redis:// or rediss:// host:port/db".into());
    }
    let db = url.path().trim_start_matches('/');
    let index = if db.is_empty() { 0 } else { db.parse::<u32>()? };
    let host = url.host_str().ok_or("missing Redis hostname")?;
    let port = url.port().unwrap_or(6379);
    let tcp = timeout(TIMEOUT, TcpStream::connect((host, port)))
        .await
        .map_err(|_| "Redis connection timed out")??;
    let stream = if use_tls {
        let connector = tls_connector(ssl_params)?;
        let server_name = ServerName::try_from(host.to_owned()).map_err(|_| "invalid TLS server name")?;
        let tls = timeout(TIMEOUT, connector.connect(server_name, tcp))
            .await
            .map_err(|_| "Redis TLS handshake timed out")??;
        RedisStream::Tls(Box::new(tls))
    } else {
        RedisStream::Plain(tcp)
    };
    let mut client = AsyncRedis {
        reader: BufReader::new(stream),
    };
    if let Some(password) = url.password() {
        let user = percent_encoding::percent_decode_str(url.username()).decode_utf8()?;
        let password = percent_encoding::percent_decode_str(password).decode_utf8()?;
        let mut auth = vec!["AUTH"];
        if !user.is_empty() {
            auth.push(&user)
        }
        auth.push(&password);
        client
            .checked(&auth)
            .await
            .map_err(|_| "cache authentication failed")?;
    }
    client
        .checked(&["SELECT", &index.to_string()])
        .await
        .map_err(|e| format!("Redis database: {e}"))?;
    Ok(client)
}

async fn open_default_redis() -> Result<AsyncRedis> {
    let test = env::var("RAILS_ENV").as_deref() == Ok("test");
    let (host, port, db) = redis_client::target(test);
    open(&format!("redis://{host}:{port}/{db}"), None).await
}

async fn endpoints(url: &Value, ssl_params: Option<&Value>, stores: &mut Vec<AsyncRedis>) -> Result<()> {
    match url {
        Value::String(raw) => stores.push(open(raw, ssl_params).await?),
        Value::Array(items) if !items.is_empty() => {
            for item in items {
                Box::pin(endpoints(item, ssl_params, stores)).await?;
            }
        }
        _ => return Err("invalid Redis cache URL".into()),
    }
    Ok(())
}

fn resolve_consul(config_val: &Value, environment: &str) -> Result<Option<ConsulEvent>> {
    let Some(event) = config_val.get("consul_event") else {
        return Ok(None);
    };
    if event.is_null() {
        return Ok(None);
    }
    let event = event
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("invalid consul_event")?
        .to_owned();
    let datacenters = match config_val.get("consul_datacenters") {
        None | Some(Value::Null) => vec![None],
        Some(Value::String(dc)) if !dc.is_empty() => vec![Some(dc.clone())],
        Some(Value::Array(items)) => {
            let dcs: Vec<Option<String>> = items
                .iter()
                .filter_map(|v| v.as_str().filter(|s| !s.is_empty()).map(|s| Some(s.to_owned())))
                .collect();
            if dcs.is_empty() { vec![None] } else { dcs }
        }
        _ => vec![None],
    };
    let consul_cfg = config("consul.yml", environment)?;
    let (base_url, acl_token) = if let Some(obj) = consul_cfg.as_object() {
        let ssl = obj.get("ssl").and_then(Value::as_bool).unwrap_or(true);
        let host = obj.get("host").and_then(Value::as_str).ok_or("missing consul host")?;
        let port = obj.get("port").and_then(Value::as_u64).unwrap_or(8500);
        let scheme = if ssl { "https" } else { "http" };
        let token = obj
            .get("acl_token")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        (format!("{scheme}://{host}:{port}"), token)
    } else {
        ("http://localhost:8500".to_owned(), None)
    };
    Ok(Some(ConsulEvent {
        base_url,
        acl_token,
        event,
        datacenters,
    }))
}

async fn add_store(
    config: &Value,
    environment: &str,
    strip_namespace: bool,
    selected: &mut Vec<Store>,
) -> Result<()> {
    let mut clients = Vec::new();
    let ssl_params = config.get("ssl_params");
    let consul = resolve_consul(config, environment)?;
    let is_ha = config["cache_store"].as_str() == Some("ha_store");
    match config["cache_store"].as_str() {
        Some("redis_cache_store" | "ha_store") => match config.get("url") {
            Some(url) => endpoints(url, ssl_params, &mut clients).await?,
            None if config.as_object().is_some_and(|m| {
                m.keys()
                    .all(|k| matches!(k.as_str(), "cache_store" | "expires_in" | "consul_event" | "consul_datacenters" | "lock_timeout"))
            }) =>
            {
                clients.push(open_default_redis().await?)
            }
            None => return Err("missing Redis cache endpoint".into()),
        },
        Some("zonal_redis_cache_store") => {
            for urls in config["zones"].as_object().ok_or("missing cache zones")?.values() {
                endpoints(urls, ssl_params, &mut clients).await?
            }
        }
        Some("null_store" | "memory_store") | None => {}
        Some(_) => return Err("unsupported cache provider".into()),
    }
    let namespace = if strip_namespace || is_ha {
        None
    } else {
        config
            .get("namespace")
            .map(|v| v.as_str().filter(|s| !s.is_empty()).ok_or("invalid cache namespace"))
            .transpose()?
            .map(str::to_owned)
    };
    let count = clients.len();
    for (idx, client) in clients.into_iter().enumerate() {
        // Fire Consul event once per store (after the last endpoint in the store is cleared)
        let ev = if idx + 1 == count { consul.clone() } else { None };
        selected.push(Store {
            client,
            namespace: namespace.clone(),
            consul: ev,
        });
    }
    Ok(())
}

pub async fn clear(pool: &PgPool, store: &str) -> Result<()> {
    let environment = env::var("RAILS_ENV").unwrap_or_else(|_| "development".into());
    let test = environment == "test";
    let mut stores = vec![];
    let dynamic = dynamic_settings::find(None).tree("private");
    if matches!(store, "rails" | "multi" | "all") {
        let rails = match dynamic
            .fetch(Some(pool), test, "cache_store.yml", None)
            .await
            .map_err(|e| format!("cache configuration: {e:?}"))?
        {
            Some(raw) => decode(&raw)?,
            None => config("cache_store.yml", &environment)?,
        };
        if store != "multi" {
            add_store(&rails, &environment, false, &mut stores).await?;
        }
        if store != "rails" {
            let multi = match dynamic
                .fetch(Some(pool), test, "ha_cache.yml", None)
                .await
                .map_err(|e| format!("multi-cache configuration: {e:?}"))?
            {
                Some(raw) => decode(&raw)?,
                None => config("ha_cache.yml", &environment)?,
            };
            if multi.get("cache_store").is_some() {
                add_store(&multi, &environment, true, &mut stores).await?;
            } else if store == "multi" {
                add_store(&rails, &environment, true, &mut stores).await?;
            }
        }
    }
    if matches!(store, "redis" | "all") {
        stores.push(Store {
            client: open_default_redis().await?,
            namespace: None,
            consul: None,
        })
    }
    if matches!(store, "local" | "all") {
        let local = config("local_cache.yml", &environment)?;
        if local["store"] == "redis" {
            let raw = local["redis_url"].as_str().map(str::to_owned).unwrap_or_else(|| {
                format!(
                    "redis://{}:{}/{}",
                    local["redis_host"].as_str().unwrap_or("127.0.0.1"),
                    local["redis_port"].as_u64().unwrap_or(6379),
                    local["redis_db"].as_u64().unwrap_or(0)
                )
            });
            stores.push(Store {
                client: open(&raw, local.get("ssl_params")).await?,
                namespace: None,
                consul: None,
            });
        }
    }
    for (i, client) in stores.into_iter().enumerate() {
        client
            .clear()
            .await
            .map_err(|e| format!("cleared {i} stores before Redis error: {e}"))?;
    }
    Ok(())
}
