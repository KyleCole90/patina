//! Compile the web registry and validators unchanged. They are private to
//! web-auth's registration module and the console has no HTTP request.
#[path = "../../web-auth/src/routes/registration/plugin_validators.rs"]
mod plugin_validators;
#[allow(dead_code)]
#[path = "../../web-auth/src/routes/registration/plugins_registry.rs"]
mod plugins_registry;

use super::{Result, redis, service_context};
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::public_feeds_rows as db;
use canvas_web_core::{
    api::{Call, Param},
    routes::{assignments::api_crud::json_to_yaml, auth::crypto::random_bytes},
};
use serde_json::Value;
use sqlx::PgPool;

pub async fn set(pool: &PgPool, name: &str, posted: Value, flags: canvas_flags::Registry) -> Result<()> {
    let plugin = plugins_registry::find_plugin(name).ok_or("unknown plugin")?;
    let Param::Hash(mut fields) = Param::from_json(posted) else {
        return Err("expected a settings object".into());
    };
    for (key, value) in &mut fields {
        if plugin.encrypted.iter().any(|secret| {
            ["enc", "salt", "dec"]
                .iter()
                .any(|suffix| key == &format!("{secret}_{suffix}"))
        }) {
            return Err("reserved encrypted field".into());
        }
        if let Param::Str(text) = value {
            *text = text.trim().to_owned();
        }
    }
    let row = db::plugin_setting_full(pool, name).await?;
    let raw = row.as_ref().and_then(|r| r.settings.as_deref());
    let mut base = match raw {
        Some(s) => yaml::decode(s)
            .and_then(|v| v.as_json())
            .map_err(|e| format!("stored settings: {e:?}"))?,
        None => serde_json::from_str(plugin.default_settings_json.unwrap_or("{}"))?,
    };
    if base.is_null() {
        base = serde_json::json!({});
    }
    let settings = base.as_object_mut().ok_or("stored settings are not a mapping")?;
    if plugin.has_validator {
        let root = canvas_db::accounts::special(pool, "default")
            .await?
            .ok_or("missing default account")?;
        let call = Call {
            ctx: service_context(pool, root, flags)?,
            params: Default::default(),
            enc: Default::default(),
            origin: String::new(),
        };
        let secret_present = ["secret", "secret_enc"]
            .iter()
            .any(|k| settings.get(*k).and_then(Value::as_str).is_some_and(|s| !s.is_empty()));
        fields = plugin_validators::validate(&call, plugin, fields, secret_present)
            .await
            .map_err(|e| format!("plugin validation: {e:?}"))?
            .map_err(|errors| errors.join(", "))?;
    }
    for (name, value) in fields {
        settings.insert(name, value.to_json());
    }
    for &key in plugin.encrypted {
        let Some(value) = settings.get(key) else {
            continue;
        };
        if value.is_null() {
            continue;
        }
        let value = value.as_str().ok_or("encrypted setting must be a string")?;
        if value.is_empty() {
            continue;
        }
        if value != "~!?3NCRYPT3D?!~" {
            let secret = std::env::var("ENCRYPTION_KEY")
                .ok()
                .filter(|s| s.len() >= 20)
                .ok_or("ENCRYPTION_KEY required")?;
            let (cipher, salt) =
                canvas_core::security::encrypt_password(value, "instructure_plugin_setting", &secret, random_bytes());
            settings.insert(format!("{key}_enc"), cipher.into());
            settings.insert(format!("{key}_salt"), salt.into());
        }
        settings.shift_remove(key);
        settings.shift_remove(&format!("{key}_dec"));
    }
    let Yaml::Hash(entries) = json_to_yaml(&base) else {
        unreachable!()
    };
    let encoded = yaml::encode(&Yaml::HashWithIndifferentAccess(entries));
    let mut cache = redis()?;
    if raw != Some(&encoded) {
        db::upsert_plugin_setting(
            pool,
            row.as_ref().map(|r| r.id),
            name,
            Some(&encoded),
            row.as_ref().and_then(|r| r.disabled).unwrap_or(false),
            canvas_jobs::chrono::Utc::now().naive_utc(),
        )
        .await?;
    }
    cache
        .del(&format!("settings_for_plugin4/{name}"))
        .map_err(|e| format!("plugin saved, cache invalidation failed: {e:?}"))?;
    Ok(())
}
