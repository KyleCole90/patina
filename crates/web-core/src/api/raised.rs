//! What a handler does when a query it runs fails.
//!
//! When Postgres raises on a statement, Rails raises on the same statement:
//! `rescue_action_in_api`/`rescue_action_in_public` writes an `ErrorReport`
//! and answers 500. Rust answers that 500 itself ([`Fallback::after_write`]);
//! proxying would only make Rails run the same failing statement again.

use crate::api::Fallback;
use canvas_flags::EvalError;

/// Keep the original SQL error for ErrorReport, including a flag query's
/// underlying error. A decode failure is a server bug, never a retry.
pub fn db_err<E: std::fmt::Debug + 'static>(e: E) -> Fallback {
    let any = &e as &dyn std::any::Any;
    if let Some(EvalError::Db(db)) = any.downcast_ref::<EvalError>() {
        crate::after_write::note_error(db, db);
        return Fallback::AFTER_WRITE;
    }
    Fallback::after_write(e)
}

/// `ActiveModel::Type::Integer#ensure_in_range` on a 4-byte column: the
/// `ActiveModel::RangeError` Rails raises when it builds the INSERT or
/// UPDATE. Map it with [`Fallback::after_write`] after a write, or
/// [`before_write`] before one.
pub fn int4(v: i128) -> Result<i32, crate::after_write::RubyError> {
    i32::try_from(v).map_err(|_| crate::after_write::RubyError {
        class: "ActiveModel::RangeError",
        message: format!("{v} is out of range for ActiveModel::Type::Integer with limit 4 bytes"),
    })
}

/// A Ruby error raised before any write: [`Fallback::raised`].
pub fn before_write(e: crate::after_write::RubyError) -> Fallback {
    Fallback::raised(e.class, e.message)
}

/// `value.to_i` on a param: a string's leading integer, a JSON number's
/// integer part; Ruby's `NoMethodError` for anything else.
pub fn param_to_i(p: &crate::api::Param) -> Result<i128, crate::after_write::RubyError> {
    use crate::api::Param;
    match p {
        Param::Null => Ok(0),
        Param::Str(s) => Ok(crate::api::paginate::ruby_to_i128(s)),
        Param::Num(n) => Ok(n.parse::<i128>().unwrap_or_else(|_| n.parse::<f64>().map_or(0, |f| f.trunc() as i128))),
        other => Err(crate::after_write::RubyError {
            class: "NoMethodError",
            message: format!("undefined method 'to_i' for {}", receiver(other)),
        }),
    }
}

/// `ActiveModel::Type::Integer#cast` of a param: nil for nil, blank or a
/// list/hash `to_i` can't take, 1/0 for true/false, else `to_i`.
pub fn ar_integer(p: &crate::api::Param) -> Option<i128> {
    use crate::api::Param;
    match p {
        Param::Null => None,
        Param::Bool(b) => Some(i128::from(*b)),
        Param::Str(s) if s.trim().is_empty() => None,
        Param::List(_) | Param::Hash(_) => None,
        other => param_to_i(other).ok(),
    }
}

/// How Ruby 3.4's `NoMethodError` names a param's receiver.
pub fn receiver(p: &crate::api::Param) -> &'static str {
    use crate::api::Param;
    match p {
        Param::Null => "nil",
        Param::Bool(true) => "true",
        Param::Bool(false) => "false",
        Param::Str(_) => "an instance of String",
        Param::Num(n) if super::params::is_float(n) => "an instance of Float",
        Param::Num(_) => "an instance of Integer",
        Param::List(_) => "an instance of Array",
        Param::Hash(_) => "an instance of ActionController::Parameters",
    }
}

/// How Ruby's `TypeError` ("no implicit conversion of X into Hash") names a
/// value `JSON.parse` returned.
pub fn implicit_name(v: &serde_json::Value) -> &'static str {
    use serde_json::Value;
    match v {
        Value::Null => "nil",
        Value::Bool(true) => "true",
        Value::Bool(false) => "false",
        Value::Number(n) if n.is_f64() => "Float",
        Value::Number(_) => "Integer",
        Value::String(_) => "String",
        Value::Array(_) => "Array",
        Value::Object(_) => "Hash",
    }
}

/// `YAML.load` of a stored column, as Canvas's `SafeYAML` loads it.
///
/// Psych failures use the controller's own rescue.
pub fn yaml(raw: &str) -> Result<canvas_core::yaml::Value, Fallback> {
    let mut value = canvas_core::yaml::decode(raw).map_err(yaml_err)?;
    if raw.contains("TimeWithZone") {
        complete_times(&mut value)?;
    }
    Ok(value)
}

/// TimeWithZone#init_with reconstructs a missing wall time from UTC, or
/// vice versa. Use the calendar's Rails zone mapping and DST transitions.
fn complete_times(value: &mut canvas_core::yaml::Value) -> Result<(), Fallback> {
    use canvas_core::yaml::Value as Y;
    use crate::routes::calendar::tz::CalTz;

    let pairs = match value {
        Y::Array(items) => return items.iter_mut().try_for_each(complete_times),
        Y::Hash(pairs) | Y::HashWithIndifferentAccess(pairs) => pairs,
        Y::Object { class, ivars } => {
            if class == "ActiveSupport::TimeWithZone" {
                let field = |key: &str| ivars.iter().find(|(k, _)| k.as_str() == Some(key)).map(|(_, v)| v);
                let time = |key| match field(key) {
                    Some(Y::Time(t)) => crate::routes::auth::login::yaml_time_to_naive_utc(*t),
                    _ => None,
                };
                let (utc, local) = (time("utc"), time("time"));
                if utc.is_none() || local.is_none() {
                    let name = match field("zone") {
                        Some(Y::Object { ivars, .. }) => ivars.iter().find(|(k, _)| k.as_str() == Some("name"))
                            .and_then(|(_, v)| v.as_str()),
                        _ => None,
                    };
                    let Some(name) = name else {
                        return Err(Fallback::nil_method(if utc.is_some() { "period_for_utc" } else { "utc?" }));
                    };
                    let zone = CalTz::try_resolve(name).ok_or_else(|| {
                        Fallback::raised("TZInfo::InvalidTimezoneIdentifier", format!("Invalid identifier: {name}"))
                    })?;
                    let (utc, local) = match (utc, local) {
                        (Some(utc), None) => (utc, zone.utc_to_local(utc)),
                        (None, Some(local)) => (zone.local_to_utc(local), local),
                        _ => return Err(Fallback::nil_method("utc?")),
                    };
                    // TimeWithZone#encode_with always writes utc, zone, time
                    // in that order and uses the resolved TZInfo identifier.
                    *ivars = vec![
                        (Y::Str("utc".into()), canvas_db::assignment_versions::yaml_time(utc)),
                        (Y::Str("zone".into()), Y::Object {
                            class: "ActiveSupport::TimeZone".into(),
                            ivars: vec![(Y::Str("name".into()), Y::Str(zone.iana))],
                        }),
                        (Y::Str("time".into()), canvas_db::assignment_versions::yaml_time(local)),
                    ];
                }
            }
            ivars
        }
        _ => return Ok(()),
    };
    for (key, val) in pairs {
        complete_times(key)?;
        complete_times(val)?;
    }
    Ok(())
}

/// `.map_err(raised::yaml_err)` on [`canvas_core::yaml::decode`].
pub fn yaml_err(e: canvas_core::yaml::Error) -> Fallback {
    let mut message = e.ruby_message();
    // For an unknown !ruby/object tag Psych preserves the NameError
    // from constant resolution. ErrorReport joins the exception chain.
    if let canvas_core::yaml::Error::Disallowed(class) = &e
        && let Some(root) = class.split("::").next()
        && !matches!(root, "Range" | "Regexp" | "Struct" | "Object" | "Hash" | "Array" | "String")
    {
        message.push_str(&format!(" caused by uninitialized constant {root}"));
    }
    Fallback::raised(e.ruby_class(), message)
}

/// Canvas prepends JsonTimeInUTC to ActiveSupport::TimeWithZone. Explicit
/// `as_json` calls therefore follow the same rule as `render json:`.
pub fn yaml_json(v: &canvas_core::yaml::Value) -> Result<serde_json::Value, Fallback> {
    yaml_json_utc(v)
}

/// `value.as_json` where the action renders the loaded value itself
/// (`to_json` of the column or of the record): a `TimeWithZone` prints in
/// the zone it was stored with, as Psych's `init_with` rebuilds it.
pub fn yaml_as_json(v: &canvas_core::yaml::Value) -> Result<serde_json::Value, Fallback> {
    v.as_json().map_err(yaml_err)
}

/// `value.as_json` where `render json:` encodes the loaded value: Canvas's
/// `JsonTimeInUTC` prints a `TimeWithZone` in UTC.
pub fn yaml_json_utc(v: &canvas_core::yaml::Value) -> Result<serde_json::Value, Fallback> {
    v.as_json_utc().map_err(yaml_err)
}

/// `key.to_s` for a loaded hash key (`stringify_keys`, `Hash#as_json`).
pub fn yaml_key(k: &canvas_core::yaml::Value) -> Result<String, Fallback> {
    k.key_to_s().map_err(yaml_err)
}

impl From<canvas_serializers::context_module::ModuleError> for Fallback {
    fn from(error: canvas_serializers::context_module::ModuleError) -> Self {
        use canvas_serializers::context_module::ModuleError;
        match error {
            ModuleError::Unported(e) => e.into(),
            ModuleError::Stored(e) => stored_yaml(e),
        }
    }
}

/// `.map_err(raised::stored_yaml)` on the module YAML column parsers.
pub fn stored_yaml(e: canvas_db::modules_rows::StoredYamlError) -> Fallback {
    use canvas_core::yaml::Value as Y;
    use canvas_db::modules_rows::StoredYamlError::*;
    let receiver = |v: &Y| match v {
        Y::Nil => "nil".into(),
        Y::Bool(b) => b.to_string(),
        _ => format!("an instance of {}", yaml_class(v)),
    };
    match e {
        Yaml(e) => yaml_err(e),
        // ContextModuleProgression declares both serialized columns as Array.
        NotArray(column @ ("requirements_met" | "incomplete_requirements"), value) => {
            array_mismatch(column, &value)
        }
        // A nonempty Hash yields [key, value] to the one-argument block.
        // Indexing that pair or another positional value with :id raises.
        NotArray(_, Y::Hash(_) | Y::HashWithIndifferentAccess(_))
        | NotEntry(Y::Int(_) | Y::Str(_) | Y::Symbol(_) | Y::Binary(_) | Y::Array(_)) => {
            Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into())
        }
        NotEntry(value) => Fallback::raised("NoMethodError", format!("undefined method '[]' for {}", receiver(&value))),
        // ContextModule#gather_prerequisites starts with any?, whereas
        // the module item serializer looks for a requirement with detect.
        NotArray("prerequisites", value) => {
            Fallback::raised("NoMethodError", format!("undefined method 'any?' for {}", receiver(&value)))
        }
        NotArray(_, value) => {
            Fallback::raised("NoMethodError", format!("undefined method 'detect' for {}", receiver(&value)))
        }
    }
}

/// Ruby 3.4 `String#inspect` for UTF-8 strings.
pub fn ruby_inspect_str(s: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\x0b' => out.push_str("\\v"),
            '\x0c' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            '\x1b' => out.push_str("\\e"),
            '#' if matches!(chars.peek(), Some('{' | '$' | '@')) => out.push_str("\\#"),
            c if c.is_control() => {
                let code = c as u32;
                if code <= 0xFFFF {
                    let _ = write!(out, "\\u{code:04X}");
                } else {
                    let _ = write!(out, "\\u{{{code:X}}}");
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn ruby_inspect_yaml(val: &canvas_core::yaml::Value) -> String {
    use canvas_core::yaml::Value as Yaml;
    match val {
        Yaml::Nil => "nil".into(),
        Yaml::Bool(b) => b.to_string(),
        Yaml::Int(i) => i.to_string(),
        Yaml::Float(f) => f.to_string(),
        Yaml::BigDecimal(s) => s.clone(),
        Yaml::Str(s) => ruby_inspect_str(s),
        Yaml::Symbol(s) => {
            if !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                format!(":{s}")
            } else {
                format!(":{}", ruby_inspect_str(s))
            }
        }
        Yaml::Array(arr) => {
            let parts: Vec<String> = arr.iter().map(ruby_inspect_yaml).collect();
            format!("[{}]", parts.join(", "))
        }
        Yaml::Hash(map) | Yaml::HashWithIndifferentAccess(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(k, v)| match k {
                    Yaml::Symbol(n) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') => {
                        format!("{n}: {}", ruby_inspect_yaml(v))
                    }
                    other => format!("{} => {}", ruby_inspect_yaml(other), ruby_inspect_yaml(v)),
                })
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
        _ => "nil".into(),
    }
}

pub fn yaml_class(value: &canvas_core::yaml::Value) -> &str {
    use canvas_core::yaml::Value as Y;
    match value {
        Y::Array(_) => "Array",
        Y::Nil => "NilClass",
        Y::Bool(true) => "TrueClass",
        Y::Bool(false) => "FalseClass",
        Y::Int(_) => "Integer",
        Y::Float(_) => "Float",
        Y::BigDecimal(_) => "BigDecimal",
        Y::Str(_) | Y::Binary(_) => "String",
        Y::Symbol(_) => "Symbol",
        Y::Date(_) => "Date",
        Y::Time(_) => "Time",
        Y::DateTime(_) => "DateTime",
        Y::Hash(_) => "Hash",
        Y::HashWithIndifferentAccess(_) => "ActiveSupport::HashWithIndifferentAccess",
        Y::Object { class, .. } => class.as_str(),
    }
}

/// ActiveRecord's typed array serializer rejects a non-array value
/// before the model can iterate over it.
pub fn yaml_array(column: &str, raw: Option<&str>) -> Result<Vec<canvas_core::yaml::Value>, Fallback> {
    use canvas_core::yaml::Value as Y;
    let Some(raw) = raw.filter(|s| !s.trim().is_empty()) else { return Ok(Vec::new()) };
    let value = yaml(raw)?;
    match value {
        Y::Array(items) => Ok(items),
        Y::Nil => Ok(Vec::new()),
        other => Err(array_mismatch(column, &other)),
    }
}

fn array_mismatch(column: &str, value: &canvas_core::yaml::Value) -> Fallback {
    Fallback::raised(
        "ActiveRecord::SerializationTypeMismatch",
        format!(
            "can't load `{column}`: was supposed to be a Array, but was a {}. -- {}",
            yaml_class(value), ruby_inspect_yaml(value),
        ),
    )
}

/// ActiveRecord::Coders::ColumnSerializer#assert_valid_value on load.
pub fn serialization_type_mismatch(column: &str, expected: &str, value: serde_json::Value) -> Fallback {
    let param = crate::api::Param::from_json(value);
    Fallback::raised("ActiveRecord::SerializationTypeMismatch", format!(
        "can't load `{column}`: was supposed to be a {expected}, but was a {}. -- {}",
        param.ruby_class(), param.ruby_inspect(),
    ))
}
