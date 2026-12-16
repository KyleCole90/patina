//! Resolve all selected stores before issuing the first clear. A missing
//! Rails environment maps to a null store, never to Redis DB zero.
use super::{RedisClient, Result, redis};
use canvas_web_core::routes::auth::redis_client::Resp;
use canvas_web_core::{dynamic_settings, routes::auth::redis_client::TIMEOUT};
use serde_json::Value;
use sqlx::PgPool;
use std::{
    env,
    io::BufReader,
    net::{TcpStream, ToSocketAddrs},
    path::PathBuf,
};
use url::Url;

struct Store {
    client: RedisClient,
    namespace: Option<String>,
}

impl Store {
    fn clear(mut self) -> Result<()> {
        let Some(namespace) = self.namespace else {
            self.client.checked(&["FLUSHDB"]).map_err(|e| format!("flush: {e:?}"))?;
            return Ok(());
        };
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
                .map_err(|e| format!("scan: {e:?}"))?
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
                self.client.del(&key).map_err(|e| format!("delete: {e:?}"))?;
            }
            if cursor == "0" {
                return Ok(());
            }
        }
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

fn open(raw: &str) -> Result<RedisClient> {
    let url = Url::parse(raw)?;
    if url.scheme() != "redis" || url.query().is_some() || url.fragment().is_some() {
        return Err("expected redis://host:port/db".into());
    }
    let db = url.path().trim_start_matches('/');
    let index = if db.is_empty() { 0 } else { db.parse::<u32>()? };
    let host = url.host_str().ok_or("missing Redis hostname")?;
    let addr = (host, url.port().unwrap_or(6379))
        .to_socket_addrs()?
        .next()
        .ok_or("unresolved Redis address")?;
    let stream = TcpStream::connect_timeout(&addr, TIMEOUT)?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    let mut client = RedisClient {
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
        client.checked(&auth).map_err(|_| "cache authentication failed")?;
    }
    client
        .checked(&["SELECT", &index.to_string()])
        .map_err(|e| format!("Redis database: {e:?}"))?;
    Ok(client)
}

fn endpoints(url: &Value, stores: &mut Vec<RedisClient>) -> Result<()> {
    match url {
        Value::String(raw) => stores.push(open(raw)?),
        Value::Array(items) if !items.is_empty() => {
            for item in items {
                endpoints(item, stores)?;
            }
        }
        _ => return Err("invalid Redis cache URL".into()),
    }
    Ok(())
}

fn add_store(config: &Value, selected: &mut Vec<Store>) -> Result<()> {
    let mut clients = Vec::new();
    let stores = &mut clients;
    if config.get("consul_event").is_some() {
        return Err("Consul-event cache clears require the configured provider".into());
    }
    match config["cache_store"].as_str() {
        Some("redis_cache_store" | "ha_store") => match config.get("url") {
            Some(url) => endpoints(url, stores)?,
            None if config
                .as_object()
                .is_some_and(|m| m.keys().all(|k| matches!(k.as_str(), "cache_store" | "expires_in"))) =>
            {
                stores.push(redis()?)
            }
            None => return Err("missing Redis cache endpoint".into()),
        },
        Some("zonal_redis_cache_store") => {
            for urls in config["zones"].as_object().ok_or("missing cache zones")?.values() {
                endpoints(urls, stores)?
            }
        }
        Some("null_store" | "memory_store") | None => {}
        Some(_) => return Err("unsupported cache provider".into()),
    }
    let namespace = config
        .get("namespace")
        .map(|v| v.as_str().filter(|s| !s.is_empty()).ok_or("invalid cache namespace"))
        .transpose()?;
    selected.extend(clients.into_iter().map(|client| Store {
        client,
        namespace: namespace.map(str::to_owned),
    }));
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
            add_store(&rails, &mut stores)?;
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
                add_store(&multi, &mut stores)?;
            } else if store == "multi" {
                add_store(&rails, &mut stores)?;
            }
        }
    }
    if matches!(store, "redis" | "all") {
        stores.push(Store {
            client: redis()?,
            namespace: None,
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
                client: open(&raw)?,
                namespace: None,
            });
        }
    }
    for (i, client) in stores.into_iter().enumerate() {
        client
            .clear()
            .map_err(|e| format!("cleared {i} stores before Redis error: {e:?}"))?;
    }
    Ok(())
}
