//! The part of `routes::lti::schema` other areas use; the rest is in
//! rust/crates/web-lti/src/routes/lti/schema.rs.

use serde_json::Value;

/// How Ruby 3.4's `NoMethodError` names a JSON value's receiver.
pub fn receiver(v: &Value) -> &'static str {
    match v {
        Value::Null => "nil",
        Value::Bool(true) => "true",
        Value::Bool(false) => "false",
        Value::Number(n) if n.is_f64() => "an instance of Float",
        Value::Number(_) => "an instance of Integer",
        Value::String(_) => "an instance of String",
        Value::Array(_) => "an instance of Array",
        Value::Object(_) => "an instance of Hash",
    }
}

/// `#{value}` for a keyword value: Ruby's `to_s` (an Array's `inspect`).
pub fn ruby_s(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        _ => ruby_inspect(v),
    }
}

pub fn ruby_inspect(v: &Value) -> String {
    match v {
        Value::Null => "nil".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) if n.is_f64() => crate::throttle::ruby_float(n.as_f64().expect("float")),
        Value::Number(n) => n.to_string(),
        Value::String(s) => {
            let mut o = String::from("\"");
            for c in s.chars() {
                match c {
                    '"' => o.push_str("\\\""),
                    '\\' => o.push_str("\\\\"),
                    '\n' => o.push_str("\\n"),
                    '\t' => o.push_str("\\t"),
                    '\r' => o.push_str("\\r"),
                    '#' => o.push('#'),
                    c if (c as u32) < 0x20 => o.push_str(&format!("\\x{:02X}", c as u32)),
                    c => o.push(c),
                }
            }
            o.push('"');
            o
        }
        Value::Array(a) => format!("[{}]", a.iter().map(ruby_inspect).collect::<Vec<_>>().join(", ")),
        Value::Object(o) => format!(
            "{{{}}}",
            o.iter()
                .map(|(k, v)| format!("{} => {}", ruby_inspect(&Value::String(k.clone())), ruby_inspect(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}
