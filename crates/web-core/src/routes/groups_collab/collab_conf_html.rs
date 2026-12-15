//! The part of `routes::groups_collab::collab_conf_html` other areas use; the rest is in
//! rust/crates/web-groups/src/routes/groups_collab/collab_conf_html.rs.

use canvas_db::feature_flags::ContextRef;
use canvas_flags::{Env as FlagEnv, Target as FlagTarget};
use serde_json::{Map, Value, json};
use yaml_rust2::{Yaml, YamlLoader};
use crate::api::Fallback;
use crate::page::{Req, Shell};

pub async fn account_flag_enabled(
    req: &Req,
    shell: &Shell,
    account_id: i64,
    flag: &str,
) -> Result<bool, Fallback> {
    let fenv = FlagEnv {
        pool: req.ctx.app.db.default_pool(),
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let Some(target) = FlagTarget::load(&fenv, ContextRef::Account(account_id)).await? else {
        return Ok(false);
    };
    Ok(fenv.feature_enabled(&target, flag).await?)
}

pub fn yaml_get_str<'a>(yaml: Option<&'a str>, key: &str) -> Option<String> {
    let raw = yaml?;
    let docs = YamlLoader::load_from_str(raw).ok()?;
    let Yaml::Hash(map) = docs.first()? else {
        return None;
    };
    for (k, v) in map {
        let ks = match k {
            Yaml::String(s) => s.trim_start_matches(':'),
            _ => continue,
        };
        if ks == key {
            return match v {
                Yaml::String(s) => Some(s.clone()),
                Yaml::Boolean(b) => Some(b.to_string()),
                Yaml::Integer(i) => Some(i.to_string()),
                _ => None,
            };
        }
    }
    None
}

pub fn yaml_get_str_pub(yaml: Option<&str>, key: &str) -> Option<String> {
    yaml_get_str(yaml, key)
}

pub fn yaml_get_bool_pub(yaml: Option<&str>, key: &str) -> bool {
    yaml_get_bool(yaml, key)
}

pub fn bbb_user_settings_json_pub(settings_yaml: Option<&str>) -> Value {
    bbb_user_settings_json(settings_yaml)
}

pub fn yaml_get_bool(yaml: Option<&str>, key: &str) -> bool {
    let Some(raw) = yaml else { return false };
    let Ok(docs) = YamlLoader::load_from_str(raw) else {
        return false;
    };
    let Some(Yaml::Hash(map)) = docs.first() else {
        return false;
    };
    for (k, v) in map {
        let ks = match k {
            Yaml::String(s) => s.trim_start_matches(':'),
            _ => continue,
        };
        if ks == key {
            return match v {
                Yaml::Boolean(b) => *b,
                Yaml::String(s) => matches!(s.as_str(), "true" | "1" | "t" | "yes"),
                Yaml::Integer(i) => *i != 0,
                _ => false,
            };
        }
    }
    false
}

pub fn bbb_user_settings_json(settings_yaml: Option<&str>) -> Value {
    let mut m = Map::new();
    let keys = [
        "record",
        "scheduled_date",
        "create_time",
        "share_webcam",
        "share_microphone",
        "send_public_chat",
        "send_private_chat",
        "enable_waiting_room",
        "share_other_webcams",
    ];
    let parsed_map = settings_yaml
        .and_then(|s| YamlLoader::load_from_str(s).ok())
        .and_then(|mut docs| docs.pop());
    for k in keys {
        let mut val = Value::Null;
        if let Some(Yaml::Hash(ref h)) = parsed_map {
            for (yk, yv) in h {
                if let Yaml::String(s) = yk {
                    if s.trim_start_matches(':') == k {
                        val = match yv {
                            Yaml::Boolean(b) => Value::Bool(*b),
                            Yaml::Integer(i) => json!(*i),
                            Yaml::String(st) => Value::String(st.clone()),
                            Yaml::Null => Value::Null,
                            // a TimeWithZone (`scheduled_date` a calendar event set) renders its UTC time
                            Yaml::Hash(t) => t
                                .iter()
                                .find(|(tk, _)| matches!(tk, Yaml::String(n) if n == "utc"))
                                .and_then(|(_, tv)| match tv {
                                    Yaml::String(u) => chrono::NaiveDateTime::parse_from_str(u, "%Y-%m-%d %H:%M:%S%.f Z").ok(),
                                    _ => None,
                                })
                                .map_or(Value::Null, |t| Value::String(t.format("%Y-%m-%dT%H:%M:%SZ").to_string())),
                            _ => Value::Null,
                        };
                    }
                }
            }
        }
        m.insert(k.into(), val);
    }
    Value::Object(m)
}
