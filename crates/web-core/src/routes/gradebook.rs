//! The part of `routes::gradebook` other areas use; the rest is in
//! rust/crates/web-grading/src/routes/gradebook.rs.

pub mod pages;
pub use pages::build_grading_periods_json;
pub use pages::restrict_quantitative_data;
use canvas_core::yaml::Value as Yaml;
use canvas_db::gradebook_rows as db;
use canvas_db::gradebook_rows::ProgressRow;
use serde_json::{Map, Value, json};
use crate::api::Fallback;

// ---------------------------------------------------------------------------
// Shared context & authorization helpers
// ---------------------------------------------------------------------------

pub fn header_method_override(req: &axum::extract::Request) -> Option<String> {
    req.headers()
        .get("x-http-method-override")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_ascii_lowercase())
}

pub fn global_id(shard_id: i64, local_id: i64) -> i64 {
    canvas_db::shards::global_id(shard_id, local_id)
}

// ---------------------------------------------------------------------------
// YAML <-> JSON & UserPreferenceValue helpers
// ---------------------------------------------------------------------------

pub fn yaml_to_json(v: &Yaml) -> Option<Value> {
    match v {
        Yaml::Nil => Some(Value::Null),
        Yaml::Bool(b) => Some(json!(b)),
        Yaml::Int(n) => Some(json!(n)),
        Yaml::BigInt(n) => Some(json!(n.number())),
        Yaml::Float(f) => serde_json::Number::from_f64(*f).map(Value::Number),
        Yaml::Str(s) | Yaml::Symbol(s) => Some(Value::String(s.clone())),
        Yaml::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                out.push(yaml_to_json(item)?);
            }
            Some(Value::Array(out))
        }
        Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) => {
            let mut m = Map::new();
            for (k, val) in entries {
                let key = match k {
                    Yaml::Str(s) | Yaml::Symbol(s) => s.clone(),
                    Yaml::Int(n) => n.to_string(),
                    Yaml::BigInt(n) => n.to_string(),
                    _ => return None,
                };
                m.insert(key, yaml_to_json(val)?);
            }
            Some(Value::Object(m))
        }
        Yaml::BigDecimal(s) => Some(Value::String(s.clone())),
        Yaml::Date(d) => Some(Value::String(format!("{:04}-{:02}-{:02}", d.year, d.month, d.day))),
        Yaml::Time(t) | Yaml::DateTime(t) => Some(Value::String(format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            t.year, t.month, t.day, t.hour, t.min, t.sec
        ))),
        _ => None,
    }
}

pub fn yaml_to_json_lossy(v: &Yaml) -> Value {
    if let Some(j) = yaml_to_json(v) {
        return j;
    }
    match v {
        Yaml::Array(arr) => Value::Array(arr.iter().map(yaml_to_json_lossy).collect()),
        Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) => {
            let mut m = Map::new();
            for (k, val) in entries {
                let key = match k {
                    Yaml::Str(s) | Yaml::Symbol(s) => s.clone(),
                    Yaml::Int(n) => n.to_string(),
                    Yaml::BigInt(n) => n.to_string(),
                    _ => continue,
                };
                m.insert(key, yaml_to_json_lossy(val));
            }
            Value::Object(m)
        }
        _ => Value::Null,
    }
}

pub fn json_to_yaml(v: &Value) -> Yaml {
    match v {
        Value::Null => Yaml::Nil,
        Value::Bool(b) => Yaml::Bool(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Yaml::Int(i)
            } else {
                Yaml::Float(n.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(s) => Yaml::Str(s.clone()),
        Value::Array(a) => Yaml::Array(a.iter().map(json_to_yaml).collect()),
        Value::Object(m) => Yaml::Hash(
            m.iter()
                .map(|(k, v)| (Yaml::Str(k.clone()), json_to_yaml(v)))
                .collect(),
        ),
    }
}

/// Encodes a `sub_key` as `UserPreferenceValue` does (`serialize :sub_key, coder: JSON`):
/// - Integer `i64` -> `"123"`
/// - String/Symbol -> `"\"colors\""`
pub enum PrefSubKey {
    None,
    Int(i64),
    Str(String),
}

impl PrefSubKey {
    pub fn db_str(&self) -> Option<String> {
        match self {
            PrefSubKey::None => None,
            PrefSubKey::Int(n) => Some(n.to_string()),
            PrefSubKey::Str(s) => Some(serde_json::to_string(s).unwrap_or_else(|_| format!("\"{s}\""))),
        }
    }

    pub fn matches_yaml_key(&self, k: &Yaml) -> bool {
        match self {
            PrefSubKey::None => false,
            PrefSubKey::Int(n) => match k {
                Yaml::Int(v) => v == n,
                Yaml::Str(s) => s == &n.to_string(),
                _ => false,
            },
            PrefSubKey::Str(s) => match k {
                Yaml::Str(v) | Yaml::Symbol(v) => v == s,
                _ => false,
            },
        }
    }
}

/// `User#get_preference(key, sub_key)` returning decoded `Yaml` value (or `None`).
pub async fn get_user_preference(
    pool: &canvas_db::PgPool,
    user_id: i64,
    key: &str,
    sub_key: &PrefSubKey,
) -> Result<Option<Yaml>, Fallback> {
    let prefs = db::user_preferences(pool, user_id).await?;
    let Some(raw) = prefs.as_deref().filter(|s| !s.trim().is_empty()) else {
        return Ok(None);
    };
    let doc = crate::api::raised::yaml(raw)?;
    let Some(outer) = doc.get(key) else {
        return Ok(None);
    };
    if matches!(outer, Yaml::Symbol(s) if s == "external") {
        let sk_db = sub_key.db_str();
        let val_raw = db::get_user_pref_value(pool, user_id, key, sk_db.as_deref()).await?;
        let Some(val_str) = val_raw.as_deref().filter(|s| !s.trim().is_empty()) else {
            return Ok(None);
        };
        let vdoc = crate::api::raised::yaml(val_str)?;
        return Ok(if matches!(vdoc, Yaml::Nil) { None } else { Some(vdoc) });
    }
    match sub_key {
        PrefSubKey::None => Ok(if matches!(outer, Yaml::Nil) { None } else { Some(outer.clone()) }),
        _ => {
            let Some(entries) = outer.as_hash() else {
                return Ok(None);
            };
            let found = entries.iter().find_map(|(k, v)| {
                if sub_key.matches_yaml_key(k) { Some(v.clone()) } else { None }
            });
            Ok(found.filter(|v| !matches!(v, Yaml::Nil)))
        }
    }
}

pub async fn get_gradebook_settings_map(
    pool: &canvas_db::PgPool,
    user_id: i64,
    sub_key: &PrefSubKey,
) -> Result<Map<String, Value>, Fallback> {
    match get_user_preference(pool, user_id, "gradebook_settings", sub_key).await? {
        None => Ok(Map::new()),
        Some(v) => match yaml_to_json(&v) {
            Some(Value::Object(m)) => Ok(m),
            Some(Value::Null) | Some(Value::Bool(false)) => Ok(Map::new()),
            _ => Err(Fallback::raised(
                "NoMethodError",
                "undefined method 'dig' for gradebook_settings".into(),
            )),
        },
    }
}

pub fn progress_json(p: &ProgressRow, origin: &str) -> Result<Value, Fallback> {
    let t = |dt: chrono::NaiveDateTime| crate::api::json::time(dt.and_utc());
    let results = match p.results.as_deref().filter(|s| !s.trim().is_empty()) {
        None => Value::Null,
        Some(raw) => {
            let y = crate::api::raised::yaml(raw)?;
            yaml_to_json_lossy(&y)
        }
    };
    let mut m = Map::new();
    m.insert("id".into(), json!(p.id));
    m.insert("context_id".into(), json!(p.context_id));
    m.insert("context_type".into(), json!(p.context_type));
    m.insert("user_id".into(), json!(p.user_id));
    m.insert("tag".into(), json!(p.tag));
    m.insert("completion".into(), json!(p.completion));
    m.insert("workflow_state".into(), json!(p.workflow_state));
    m.insert("created_at".into(), json!(t(p.created_at)));
    m.insert("updated_at".into(), json!(t(p.updated_at)));
    m.insert("message".into(), json!(p.message));
    if !results.is_null() {
        m.insert("results".into(), results);
    }
    m.insert("url".into(), json!(format!("{origin}/api/v1/progress/{}", p.id)));
    Ok(Value::Object(m))
}
