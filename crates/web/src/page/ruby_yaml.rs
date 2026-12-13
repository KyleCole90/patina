//! Ruby's view of a value `Settings` decoded from a serialized column: what
//! `to_s`, `inspect` and a `NoMethodError` print for it.

use yaml_rust2::Yaml;

use crate::api::params::{ruby_num_to_s, ruby_str_inspect};

fn float_to_s(r: &str) -> String {
    match r.trim_start_matches('+') {
        ".inf" | ".Inf" | ".INF" => "Infinity".into(),
        "-.inf" | "-.Inf" | "-.INF" => "-Infinity".into(),
        ".nan" | ".NaN" | ".NAN" => "NaN".into(),
        r => ruby_num_to_s(r),
    }
}

/// The value's class name.
pub fn class_name(v: &Yaml) -> &'static str {
    match v {
        Yaml::String(_) => "String",
        Yaml::Integer(_) => "Integer",
        Yaml::Real(_) => "Float",
        Yaml::Array(_) => "Array",
        Yaml::Hash(_) => "Hash",
        Yaml::Boolean(true) => "TrueClass",
        Yaml::Boolean(false) => "FalseClass",
        _ => "NilClass",
    }
}

/// The `NoMethodError` message for calling `method` on the value.
pub fn no_method(method: &str, v: &Yaml) -> String {
    let receiver = match v {
        Yaml::Boolean(true) => "true".to_string(),
        Yaml::Boolean(false) => "false".to_string(),
        Yaml::Null | Yaml::BadValue => "nil".to_string(),
        other => format!("an instance of {}", class_name(other)),
    };
    format!("undefined method '{method}' for {receiver}")
}

/// `value.to_s` (what `<%= value %>` prints).
pub fn to_s(v: &Yaml) -> String {
    match v {
        Yaml::String(s) => s.clone(),
        Yaml::Integer(i) => i.to_string(),
        Yaml::Real(r) => float_to_s(r),
        Yaml::Boolean(b) => b.to_string(),
        Yaml::Null | Yaml::BadValue => String::new(),
        other => inspect(other),
    }
}

/// `value.inspect` (Ruby 3.4 hash syntax).
pub fn inspect(v: &Yaml) -> String {
    match v {
        Yaml::String(s) => ruby_str_inspect(s),
        Yaml::Array(a) => format!("[{}]", a.iter().map(inspect).collect::<Vec<_>>().join(", ")),
        Yaml::Hash(h) => {
            if h.is_empty() {
                return "{}".into();
            }
            let pairs: Vec<String> = h.iter().map(|(k, v)| format!("{} => {}", inspect(k), inspect(v))).collect();
            format!("{{{}}}", pairs.join(", "))
        }
        Yaml::Null | Yaml::BadValue => "nil".into(),
        other => to_s(other),
    }
}

/// `value.as_json`: what `to_json` writes for it.
pub fn as_json(v: &Yaml) -> serde_json::Value {
    use serde_json::Value;
    match v {
        Yaml::String(s) => s.clone().into(),
        Yaml::Integer(i) => (*i).into(),
        Yaml::Real(r) => r.parse::<f64>().ok().and_then(serde_json::Number::from_f64).map_or(Value::Null, Value::Number),
        Yaml::Boolean(b) => (*b).into(),
        Yaml::Array(a) => a.iter().map(as_json).collect(),
        Yaml::Hash(h) => Value::Object(h.iter().map(|(k, v)| (to_s(k), as_json(v))).collect()),
        _ => Value::Null,
    }
}

/// `value.presence`: `None` for `nil`, `false` and a blank string or
/// collection.
pub fn presence(v: &Yaml) -> Option<&Yaml> {
    match v {
        Yaml::Null | Yaml::BadValue | Yaml::Boolean(false) => None,
        Yaml::String(s) if s.trim().is_empty() => None,
        Yaml::Array(a) if a.is_empty() => None,
        Yaml::Hash(h) if h.is_empty() => None,
        other => Some(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prints_like_ruby() {
        let doc = &yaml_rust2::YamlLoader::load_from_str("a: [1, 2.5, x, ~, true]\nb: {k: 1}\nc: 1.0e+20").unwrap()[0];
        assert_eq!(to_s(&doc["a"]), r#"[1, 2.5, "x", nil, true]"#);
        assert_eq!(to_s(&doc["b"]), r#"{"k" => 1}"#);
        assert_eq!(to_s(&doc["c"]), "1.0e+20");
        assert_eq!(no_method("each", &doc["c"]), "undefined method 'each' for an instance of Float");
        assert_eq!(no_method("split", &Yaml::Boolean(true)), "undefined method 'split' for true");
        assert_eq!(as_json(&doc["a"]), serde_json::json!([1, 2.5, "x", null, true]));
        assert_eq!(as_json(&doc["b"]), serde_json::json!({"k": 1}));
    }
}
