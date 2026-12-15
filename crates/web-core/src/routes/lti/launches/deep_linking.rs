//! The part of `routes::lti::launches::deep_linking` other areas use; the rest is in
//! rust/crates/web-lti/src/routes/lti/launches/deep_linking.rs.

use serde_json::{Map, Value};
use super::eula::{CLAIM, ID_TOKEN_PREFIX, tool_custom_fields};
use super::*;
use super::variables::Vars13;

/// `launch_presentation`'s height or width: the placement's setting, else
/// the tool's, `to_i` when present.
pub fn launch_size(tool: &ExternalToolRow, settings: &Map<String, Value>, placement: &str, key: &str) -> Result<Option<i64>, Fallback> {
    let mut v = extension_setting_prop(tool, settings, placement, key);
    if v.is_null() {
        v = settings.get(key).cloned().unwrap_or(Value::Null);
    }
    Ok(match v {
        Value::Null | Value::Bool(false) => None,
        Value::Number(n) => Some(n.as_i64().or_else(|| n.as_f64().map(|f| f.trunc() as i64)).unwrap_or(0)),
        Value::String(s) if s.trim().is_empty() => None,
        Value::String(s) => Some(crate::api::paginate::ruby_to_i(&s)),
        Value::Array(ref a) if a.is_empty() => None,
        Value::Object(ref m) if m.is_empty() => None,
        other => return Err(Fallback::raised("NoMethodError", format!("undefined method 'to_i' for {}", super::super::schema::receiver(&other)))),
    })
}

/// `set_custom_fields(placement)` with `custom_` sliced off each key, expanded.
pub fn custom_claim(settings: &Map<String, Value>, placement: Option<&str>, vars: &Vars13) -> Result<Map<String, Value>, Fallback> {
    let mut custom = Map::new();
    tool_custom_fields(settings, &mut custom, vars)?;
    let fields = placement.and_then(|pl| settings.get(pl)).and_then(|p| p.get("custom_fields"));
    super::eula::add_custom_fields(fields, &mut custom, vars)?;
    Ok(custom)
}
