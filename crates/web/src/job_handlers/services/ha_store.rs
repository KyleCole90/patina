//! A HaStore probe writes locally and invalidates only through Consul.
//! Reading the same Redis node after the grace period tests the listener.
use super::{Call, Env, JobError, instrumentation};
use canvas_core::yaml::{self, Value};
use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions};
use canvas_web_core::{
    dynamic_settings as settings,
    routes::auth::{
        otp_mail::config_file,
        redis_client::{RedisClient, Resp},
    },
};
use std::time::Duration;

pub(super) const TAGS: &[&str] = &[
    "periodic: HaStore.validate_consul_event",
    "MultiCache.validate_consul_event",
];

async fn config(env: &Env<'_>) -> Option<Value> {
    config_file("statsd")?;
    let raw = settings::find(None)
        .tree("private")
        .get_failsafe(Some(env.pool), env.local, "ha_cache.yml")
        .await
        .or_else(|| {
            let root = std::env::var_os("CANVAS_ROOT").unwrap_or_else(|| ".".into());
            std::fs::read_to_string(std::path::Path::new(&root).join("config/ha_cache.yml")).ok()
        })?;
    let config = yaml::decode(&raw).ok()?;
    if config.get("cache_store")?.as_str()? != "ha_store" || config.get("consul_event")?.as_str()?.is_empty() {
        return None;
    }
    Some(config)
}

pub(super) async fn enabled(env: &Env<'_>) -> bool {
    config(env).await.is_some()
}

pub(super) async fn run(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let Some(conf) = config(env).await else { return Ok(()) };
    if call.tag == TAGS[0] && !env.local {
        let job = RubyJob::PerformableMethod(PerformableMethod::on_class("MultiCache", "validate_consul_event"));
        let opts = RubyOptions {
            singleton: Some("HaStore.validate_consul_event".into()),
            shard_id: call.shard_id,
            ..Default::default()
        };
        ruby::enqueue(&mut *env.pool.acquire().await?, &job, &opts, env.now())
            .await
            .map_err(|e| JobError::new(format!("{e:?}")))?;
        return Ok(());
    }
    let url = conf
        .get("url")
        .and_then(|v| v.as_array().and_then(|a| a.first()).unwrap_or(v).as_str())
        .ok_or_else(|| JobError::new("HaStore Redis URL missing"))?;
    let mut redis = connect(url).await?;
    let key = canvas_web_core::file_store::generate_uuid_v4_like();
    redis
        .checked(&["SET", &key, "1", "EX", "30"])
        .map_err(|_| JobError::new("HaStore write failed"))?;
    let name = conf.get("consul_event").and_then(Value::as_str).unwrap();
    let dcs: Vec<_> = conf
        .get("consul_datacenters")
        .into_iter()
        .flat_map(|v| v.as_array().unwrap_or(std::slice::from_ref(v)))
        .filter_map(Value::as_str)
        .map(Some)
        .collect();
    for dc in if dcs.is_empty() { vec![None] } else { dcs } {
        settings::fire_event(env.local, name, dc, &key)
            .await
            .map_err(|_| JobError::new("HaStore event failed"))?;
    }
    tokio::time::sleep(Duration::from_secs(15)).await;
    let read = redis
        .checked(&["GET", &key])
        .map_err(|_| JobError::new("HaStore read failed"))?;
    instrumentation::gauge(
        "ha_store_event_validate_consul_event",
        u64::from(matches!(read, Resp::Bulk(None))),
    )
    .await;
    Ok(())
}

async fn connect(url: &str) -> Result<RedisClient, JobError> {
    let invalid = || JobError::new("Invalid HaStore Redis URL");
    let url = url.strip_prefix("redis://").ok_or_else(invalid)?;
    let (server, db) = url.split_once('/').unwrap_or((url, "0"));
    let db = if db.is_empty() {
        0
    } else {
        db.parse::<u32>().map_err(|_| invalid())?
    };
    let (auth, host) = server.rsplit_once('@').map_or((None, server), |(a, h)| (Some(a), h));
    let (host, port) = host.split_once(':').unwrap_or((host, "6379"));
    let connection = tokio::net::TcpStream::connect((host, port.parse::<u16>().map_err(|_| invalid())?));
    let failed = |_| JobError::new("HaStore connection failed");
    let stream = tokio::time::timeout(Duration::from_secs(3), connection)
        .await
        .map_err(|_| JobError::new("HaStore timeout"))?
        .map_err(failed)?
        .into_std()
        .map_err(failed)?;
    stream.set_nonblocking(false).map_err(failed)?;
    stream.set_read_timeout(Some(Duration::from_secs(3))).map_err(failed)?;
    stream.set_write_timeout(Some(Duration::from_secs(3))).map_err(failed)?;
    let mut redis = RedisClient {
        reader: std::io::BufReader::new(stream),
    };
    if let Some(auth) = auth {
        let (user, pass) = auth.split_once(':').unwrap_or(("", auth));
        let auth = if user.is_empty() {
            vec!["AUTH", pass]
        } else {
            vec!["AUTH", user, pass]
        };
        redis
            .checked(&auth)
            .map_err(|_| JobError::new("HaStore authentication failed"))?;
    }
    redis
        .checked(&["SELECT", &db.to_string()])
        .map_err(|_| JobError::new("HaStore select failed"))?;
    Ok(redis)
}
