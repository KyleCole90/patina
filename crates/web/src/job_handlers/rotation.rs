//! CanvasSecurity::KeyStorage for the database and Consul DynamicSettings stores.
use super::Call;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use canvas_jobs::worker::{Env, JobError};
use canvas_web_core::{dynamic_settings, routes::security::KEY_NAMES};
use chrono::{DateTime, NaiveDateTime, TimeDelta};
use rsa::{
    BigUint, RsaPrivateKey,
    rand_core::OsRng,
    traits::{PrivateKeyParts, PublicKeyParts},
};
use serde_json::{Value, json};

pub(super) const TAGS: &[&str] = &[
    "periodic: Lti::KeyStorage.rotate_keys",
    "periodic: Canvas::OAuth::KeyStorage.rotate_keys",
    "periodic: CanvasSecurity::ServicesJwt::KeyStorage.rotate_keys",
];

fn generate(now: NaiveDateTime) -> Result<Value, JobError> {
    let mut key = RsaPrivateKey::new(&mut OsRng, 2048).map_err(|_| JobError::new("RSA key generation failed"))?;
    key.precompute()
        .map_err(|_| JobError::new("RSA precomputation failed"))?;
    let encode = |number: &BigUint| URL_SAFE_NO_PAD.encode(number.to_bytes_be());
    let kid = format!(
        "{}_{}",
        now.format("%Y-%m-%dT%H:%M:%SZ"),
        canvas_web_core::file_store::generate_uuid_v4_like()
    );
    Ok(json!({
        "kty": "RSA", "use": "sig", "alg": "RS256", "kid": kid,
        "n": encode(key.n()), "e": encode(key.e()), "d": encode(key.d()),
        "p": encode(&key.primes()[0]), "q": encode(&key.primes()[1]),
        "dp": encode(key.dp().unwrap()), "dq": encode(key.dq().unwrap()),
        "qi": encode(&key.crt_coefficient().unwrap()),
    }))
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let prefix = match call.tag.as_str() {
        "periodic: Lti::KeyStorage.rotate_keys" => "lti-keys",
        "periodic: Canvas::OAuth::KeyStorage.rotate_keys" => "oauth2-asymmetric",
        "periodic: CanvasSecurity::ServicesJwt::KeyStorage.rotate_keys" => "services-jwt",
        _ => return Err(JobError::new("Unknown key store")),
    };
    let now = env.now();
    let proxy = dynamic_settings::find(Some(prefix)).tree("store");
    let login = env.login_pool();
    let mut tx = canvas_db::shards::begin_write(&login).await?;
    sqlx::query("SELECT pg_advisory_xact_lock(half_md5_as_bigint($1))")
        .bind(call.tag.as_str())
        .execute(&mut *tx)
        .await?;
    let consul = dynamic_settings::use_consul(env.local);
    let mut keys = Vec::new();
    for name in KEY_NAMES {
        // A failed settings read must never look like an empty key store.
        let persisted: Option<Option<String>> = if consul {
            None
        } else {
            sqlx::query_scalar("SELECT value FROM settings WHERE name=$1 FOR UPDATE")
                .bind(format!("dynamic_settings:store/canvas/{prefix}/{name}"))
                .fetch_optional(&mut *tx)
                .await?
        };
        let raw = match persisted {
            Some(value) => value,
            None => proxy
                .fetch(None, env.local, name, None)
                .await
                .map_err(|e| JobError::new(e.0))?,
        };
        let key = raw
            .filter(|s| !s.trim().is_empty())
            .map(|s| serde_json::from_str::<Value>(&s))
            .transpose()
            .map_err(|_| JobError::new("Invalid stored JWK"))?;
        keys.push(key);
    }
    let mut next = vec![];
    if keys.iter().any(Option::is_some) {
        let created = keys[2]
            .as_ref()
            .and_then(|key| key["kid"].as_str())
            .and_then(|kid| kid.split_once('_'))
            .and_then(|(ts, _)| DateTime::parse_from_rfc3339(ts).ok())
            .ok_or_else(|| JobError::new("Invalid future key identifier"))?;
        if now - created.naive_utc() < TimeDelta::hours(1) {
            return Ok(());
        }
        next.push(keys[1].take().unwrap_or(Value::Null));
        next.push(keys[2].take().unwrap());
    }
    let rotated = tokio::task::spawn_blocking(move || {
        while next.len() < 3 {
            next.push(generate(now)?);
        }
        Ok::<_, JobError>(next)
    })
    .await
    .map_err(|_| JobError::new("Key generation interrupted"))??;
    if consul {
        let entries: Vec<_> = KEY_NAMES
            .into_iter()
            .zip(rotated)
            .map(|(k, v)| (k, v.to_string()))
            .collect();
        proxy
            .set_global_keys(env.local, &entries)
            .await
            .map_err(|e| JobError::new(e.0))?;
        tx.commit().await?;
        return Ok(());
    }
    for (name, value) in KEY_NAMES.into_iter().zip(rotated) {
        sqlx::query(
            "INSERT INTO settings (name, value, created_at, updated_at) VALUES ($1,$2,$3,$3)
            ON CONFLICT(name) DO UPDATE SET value=excluded.value, updated_at=excluded.updated_at",
        )
        .bind(format!("dynamic_settings:store/canvas/{prefix}/{name}"))
        .bind(value.to_string())
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    dynamic_settings::reset_cache();
    Ok(())
}

pub(super) async fn on_permanent_failure(_: &Env<'_>, _: &Call, _: &JobError) -> Result<(), sqlx::Error> {
    Ok(())
}
