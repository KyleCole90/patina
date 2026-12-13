//! `ApplicationHelper#active_brand_config` for a brand config the asset
//! pipeline already compiled: the domain root account's own, or a theme
//! editor preview in `session[:brand_config]`. Parent chains, CSS/JS
//! overrides and brand configs on other accounts stay in Rails.

use serde_json::{Map, Value};

use crate::api::Fallback;
use canvas_db::accounts_ext_rows as xdb;

/// The active brand config: its md5, own variables and `as_json`.
#[derive(Clone, Debug)]
pub struct ActiveBrand {
    pub md5: String,
    pub variables: Map<String, Value>,
    pub json: Value,
}

impl ActiveBrand {
    /// `BrandConfig#public_<type>_path`, with the leading slash.
    pub fn url(&self, kind: &str, default_md5: &str) -> String {
        format!("/dist/brandable_css/{}/variables-{default_md5}.{kind}", self.md5)
    }

    /// `get_value(name).presence`.
    pub fn value(&self, name: &str) -> Option<&str> {
        self.variables.get(name).and_then(Value::as_str).filter(|s| !s.is_empty())
    }
}

/// `active_brand_config` with `ignore_branding` for high contrast users.
pub async fn resolve(
    pool: &canvas_db::PgPool,
    root_id: i64,
    session_brand: Option<Option<&str>>,
    high_contrast: bool,
) -> Result<Option<ActiveBrand>, Fallback> {
    let any_other = xdb::brand_configs_besides_root(pool, root_id).await?;
    if any_other {
        return Err(Fallback("brand config below or above the root"));
    }
    if high_contrast {
        return Ok(None);
    }
    let md5 = match session_brand {
        Some(md5) => md5.map(str::to_string),
        None => xdb::account_brand_md5(pool, root_id).await?,
    };
    let Some(md5) = md5 else { return Ok(None) };
    load(pool, &md5).await
}

/// `BrandConfig.k12_config` uses `find`, so a missing built-in theme
/// raises RecordNotFound rather than selecting the standard theme.
pub async fn k12(pool: &canvas_db::PgPool) -> Result<ActiveBrand, Fallback> {
    load(pool, "a1f113321fa024e7a14cb0948597a2a4").await?.ok_or(Fallback::NOT_FOUND)
}

async fn load(pool: &canvas_db::PgPool, md5: &str) -> Result<Option<ActiveBrand>, Fallback> {
    let Some(raw) = xdb::brand_config_json(pool, md5).await? else {
        return Ok(None);
    };
    let Value::Object(mut row) = serde_json::from_str::<Value>(&raw).map_err(|_| Fallback("brand config row"))? else {
        return Err(Fallback("brand config row"));
    };
    if row.get("parent_md5").is_some_and(|v| !v.is_null()) {
        return Err(Fallback("brand config parent chain"));
    }
    for k in ["js_overrides", "css_overrides", "mobile_js_overrides", "mobile_css_overrides"] {
        if row.get(k).and_then(Value::as_str).is_some_and(|s| !s.is_empty()) {
            return Err(Fallback("brand config css/js overrides"));
        }
    }
    let variables = match row.get("variables").and_then(Value::as_str) {
        None => Map::new(),
        Some(y) if y.trim().is_empty() => Map::new(),
        Some(y) => yaml_map(y)?,
    };
    row.insert("variables".into(), Value::Object(variables.clone()));
    for v in row.values_mut() {
        if let Value::String(s) = v {
            // `row_to_json` timestamps `2026-11-29T20:00:00.123456`: `as_json` in UTC
            if s.len() >= 19 && s.as_bytes()[10] == b'T' && s[..4].bytes().all(|b| b.is_ascii_digit()) && !s.ends_with('Z') {
                *s = format!("{}Z", &s[..19]);
            }
        }
    }
    Ok(Some(ActiveBrand { md5: md5.to_owned(), variables, json: Value::Object(row) }))
}

/// The serialized `variables` hash, string values only.
fn yaml_map(raw: &str) -> Result<Map<String, Value>, Fallback> {
    use canvas_core::yaml::Value as Y;
    let (Y::Hash(h) | Y::HashWithIndifferentAccess(h)) = crate::api::raised::yaml(raw)? else {
        return Err(Fallback("brand variables shape"));
    };
    let mut m = Map::new();
    for (k, v) in h {
        let (Y::Str(k) | Y::Symbol(k)) = k else { return Err(Fallback("brand variable key")) };
        let Y::Str(v) = v else { return Err(Fallback("brand variable value")) };
        m.insert(k, Value::String(v));
    }
    Ok(m)
}
