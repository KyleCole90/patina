//! `TokenScopes`, which Rails derives from its route table at boot, read
//! from `scopes.json` (`rust/scripts/dev-keys/gen-scopes.sh` writes it), and
//! the `serialize :scopes` YAML column.

use std::sync::LazyLock;

use serde_json::{Map, Value};
use yaml_rust2::{Yaml, YamlLoader};

use crate::api::Fallback;

struct Data {
    /// `TokenScopes.named_scopes`, in Rails' order.
    named: Vec<Value>,
    /// `TokenScopes.all_scopes`, each with the Psych text of its list item.
    all: Map<String, Value>,
}

static DATA: LazyLock<Data> = LazyLock::new(|| {
    let mut v: Map<String, Value> =
        serde_json::from_str(include_str!("scopes.json")).expect("scopes.json is JSON");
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
pub fn parse(column: Option<&str>) -> Result<Vec<String>, Fallback> {
    let Some(text) = column else {
        return Ok(Vec::new());
    };
    let docs = YamlLoader::load_from_str(text).map_err(|_| Fallback("scopes YAML"))?;
    match docs.as_slice() {
        [Yaml::Array(items)] => items
            .iter()
            .map(|i| i.as_str().map(str::to_string).ok_or(Fallback("non-string scope")))
            .collect(),
        [Yaml::Null] | [] => Ok(Vec::new()),
        _ => Err(Fallback("scopes YAML")),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_the_column() {
        // as Rails stored sa3's scopes
        let text = "---\n- url:GET|/api/v1/accounts/:account_id/scopes\n";
        let scopes = parse(Some(text)).unwrap();
        assert_eq!(scopes, ["url:GET|/api/v1/accounts/:account_id/scopes"]);
        assert_eq!(dump(&scopes), Some(Some(text.to_string())));
        assert_eq!(dump(&[]), Some(None));
        assert_eq!(dump(&["/auth/userinfo".into()]), Some(Some("---\n- \"/auth/userinfo\"\n".into())));
        assert!(parse(None).unwrap().is_empty());
        assert!(known("url:GET|/api/v1/accounts/:account_id/scopes") && !known("nope"));
    }

    #[test]
    fn groups_in_first_seen_order() {
        let Value::Object(g) = named(true) else { panic!() };
        let total: usize = g.values().map(|v| v.as_array().unwrap().len()).sum();
        assert_eq!(total, DATA.named.len());
        assert_eq!(g["OAuth 2"][0]["scope"], "/auth/userinfo");
    }
}
