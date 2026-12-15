//! The part of `routes::dev_keys::scopes` other areas use; the rest is in
//! rust/crates/web-accounts/src/routes/dev_keys/scopes.rs.

use std::sync::LazyLock;

use serde_json::{Map, Value};
use canvas_core::yaml::Value as Yaml;

use crate::api::Fallback;

pub struct Data {
    /// `TokenScopes.named_scopes`, in Rails' order.
    pub named: Vec<Value>,
    /// `TokenScopes.all_scopes`, each with the Psych text of its list item.
    pub all: Map<String, Value>,
}

pub static DATA: LazyLock<Data> = LazyLock::new(|| {
    let mut v: Map<String, Value> =
        serde_json::from_str(include_str!("../../../../web-accounts/src/routes/dev_keys/scopes.json")).expect("scopes.json is JSON");
    let named = match v.remove("named_scopes") {
        Some(Value::Array(a)) => a,
        _ => panic!("scopes.json has no named_scopes"),
    };
    let all = match v.remove("all_scopes") {
        Some(Value::Object(m)) => m,
        _ => panic!("scopes.json has no all_scopes"),
    };
    Data { named, all }
});

/// `TokenScopes.named_scopes`, or `.group_by { |s| s[:resource_name] }`.
pub fn named(group_by_resource_name: bool) -> Value {
    if !group_by_resource_name {
        return Value::Array(DATA.named.clone());
    }
    let mut groups = Map::new();
    for s in &DATA.named {
        let name = s["resource_name"].as_str().unwrap_or_default().to_string();
        match groups.entry(name).or_insert_with(|| Value::Array(Vec::new())) {
            Value::Array(list) => list.push(s.clone()),
            _ => unreachable!("groups hold arrays"),
        }
    }
    Value::Object(groups)
}

/// `TokenScopes.all_scopes.include?(scope)`.
pub fn known(scope: &str) -> bool {
    DATA.all.contains_key(scope)
}

/// The column as `serialize :scopes, type: Array` loads it: NULL is `[]`.
pub fn stored(column: Option<&str>) -> Result<Vec<Value>, Fallback> {
    let Some(text) = column else {
        return Ok(Vec::new());
    };
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    match crate::api::raised::yaml(text)? {
        Yaml::Array(items) => items.iter().map(crate::api::raised::yaml_json_utc).collect(),
        Yaml::Nil => Ok(Vec::new()),
        other => Err(crate::api::raised::serialization_type_mismatch(
            "scopes", "Array", crate::api::raised::yaml_json_utc(&other)?,
        )),
    }
}

pub fn parse(column: Option<&str>) -> Result<Vec<String>, Fallback> {
    Ok(stored(column)?.into_iter().map(|v| crate::api::Param::from_json(v).ruby_to_s()).collect())
}

/// What the column stores for `scopes`: NULL for `[]` (the default), else
/// Psych's dump. `None` for a scope `all_scopes` lacks, whose text the port
/// doesn't know.
pub fn dump(scopes: &[String]) -> Option<Option<String>> {
    if scopes.is_empty() {
        return Some(None);
    }
    let mut out = String::from("---\n");
    for s in scopes {
        out.push_str("- ");
        out.push_str(DATA.all.get(s)?.as_str()?);
        out.push('\n');
    }
    Some(Some(out))
}
