//! The part of `routes::lti::deep_linking_response::resources` other areas use; the rest is in
//! rust/crates/web-lti/src/routes/lti/deep_linking_response/resources.rs.

use super::*;

pub fn custom(item: &Value) -> Option<String> {
    let mut fields = match item.get("custom")? {
        Value::String(s) => serde_json::from_str::<Map<String, Value>>(s).ok()?,
        Value::Object(map) => map.clone(),
        _ => return None,
    };
    fields.retain(|_, v| !matches!(v, Value::Array(_) | Value::Object(_)));
    Some(Value::Object(fields).to_string())
}
