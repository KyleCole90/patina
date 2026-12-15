//! The part of `routes::misc` other areas use; the rest is in
//! rust/crates/web-auth/src/routes/misc.rs.

use axum::http::header;

/// True when the request carried a `_normandy_session` cookie.
pub fn has_session_cookie(headers: &axum::http::HeaderMap) -> bool {
    let prefix = format!("{}=", crate::session::COOKIE);
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .any(|pair| pair.trim().starts_with(prefix.as_str()))
}

pub async fn private_yaml_config(pool: &canvas_db::PgPool, test_mode: bool, key: &str) -> serde_json::Map<String, serde_json::Value> {
    let raw = crate::dynamic_settings::find(None)
        .tree("private")
        .get_failsafe(Some(pool), test_mode, key)
        .await;
    let Some(raw) = raw else {
        return serde_json::Map::new();
    };
    let Ok(docs) = yaml_rust2::YamlLoader::load_from_str(&raw) else {
        return serde_json::Map::new();
    };
    let Some(doc) = docs.into_iter().next() else {
        return serde_json::Map::new();
    };
    match yaml_to_json_simple(&doc) {
        serde_json::Value::Object(map) => map,
        _ => serde_json::Map::new(),
    }
}

pub fn yaml_to_json_simple(y: &yaml_rust2::Yaml) -> serde_json::Value {
    match y {
        yaml_rust2::Yaml::Real(s) => s
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null),
        yaml_rust2::Yaml::Integer(i) => serde_json::json!(i),
        yaml_rust2::Yaml::String(s) => serde_json::Value::String(s.clone()),
        yaml_rust2::Yaml::Boolean(b) => serde_json::Value::Bool(*b),
        yaml_rust2::Yaml::Array(a) => serde_json::Value::Array(a.iter().map(yaml_to_json_simple).collect()),
        yaml_rust2::Yaml::Hash(h) => {
            let mut m = serde_json::Map::new();
            for (k, v) in h {
                let ks = match k {
                    yaml_rust2::Yaml::String(s) => s.clone(),
                    yaml_rust2::Yaml::Integer(i) => i.to_string(),
                    yaml_rust2::Yaml::Boolean(b) => b.to_string(),
                    _ => continue,
                };
                m.insert(ks, yaml_to_json_simple(v));
            }
            serde_json::Value::Object(m)
        }
        _ => serde_json::Value::Null,
    }
}
