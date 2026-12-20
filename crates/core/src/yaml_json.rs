//! `as_json` for decoded YAML: the JSON ActiveSupport writes when Rails
//! renders a value it loaded from a serialized column
//! (`ActiveSupport::JSON.encode`, with Canvas's settings: times to the second,
//! `BigDecimal` as a number). Checked against Rails in
//! `tests/yaml_fixtures.rs` (`fixtures/psych_diff.rb`).

use serde_json::{Map, Value as Json};

use crate::yaml::{self, Date, Error, Time, Value};

fn binary(bytes: &[u8]) -> Result<String, Error> {
    std::str::from_utf8(bytes).map(str::to_owned).map_err(|error| {
        let at = error.valid_up_to();
        let bad = bytes[at..].iter().take(5).map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ");
        Error::Raised("JSON::GeneratorError", format!("Invalid Unicode [{bad}] at {at}"))
    })
}

/// Array#to_s and Hash#to_s inspect their members, including quotes on
/// strings and the leading colon of a symbol.
fn inspect(v: &Value) -> Result<String, Error> {
    Ok(match v {
        Value::Nil => "nil".into(),
        Value::Str(s) => format!("{s:?}"),
        Value::Binary(b) => format!("{:?}", binary(b)?),
        Value::Symbol(s) => format!(":{s}"),
        _ => v.key_to_s()?,
    })
}

impl Value {
    /// `value.as_json` in Rails, a `TimeWithZone` in the zone it was stored with.
    pub fn as_json(&self) -> Result<Json, Error> {
        self.to_json(Zone::Stored)
    }

    /// `value.as_json` with Canvas's `JsonTimeInUTC`: a `TimeWithZone` in UTC.
    pub fn as_json_utc(&self) -> Result<Json, Error> {
        self.to_json(Zone::Utc)
    }

    /// Encode directly for a JSON sink. A serde_json::Value cannot hold a
    /// Ruby Integer wider than u64 without changing Number serialization
    /// across the entire workspace, including page templates.
    pub fn encode_json(&self) -> Result<String, Error> {
        self.to_json(Zone::Stored)
    }

    fn to_json<T: Output>(&self, zone: Zone) -> Result<T, Error> {
        Ok(T::scalar(match self {
            Value::Nil => Json::Null,
            Value::Bool(b) => Json::Bool(*b),
            Value::Int(n) => Json::from(*n),
            Value::BigInt(n) => return Ok(T::integer(n)),
            Value::Float(x) => float(*x),
            Value::BigDecimal(s) => float(yaml::parse_bigdecimal(s)?),
            Value::Str(s) | Value::Symbol(s) => Json::String(s.clone()),
            Value::Binary(b) => Json::String(binary(b)?),
            Value::Date(d) => Json::String(date(d)),
            Value::Time(t) => Json::String(xmlschema(t, "Z")),
            Value::DateTime(t) => Json::String(xmlschema(t, "+00:00")),
            Value::Array(items) => {
                return Ok(T::array(items.iter().map(|v| v.to_json(zone)).collect::<Result<_, _>>()?))
            }
            Value::Hash(entries) | Value::HashWithIndifferentAccess(entries) => {
                return T::hash(entries, zone)
            }
            Value::Object { class, ivars } => return object(class, ivars, zone),
        }))
    }

    /// `key.to_s` for a hash key, as `Hash#as_json` stringifies keys.
    pub fn key_to_s(&self) -> Result<String, Error> {
        Ok(match self {
            Value::Nil => String::new(),
            Value::Bool(b) => b.to_string(),
            Value::Int(n) => n.to_string(),
            Value::BigInt(n) => n.to_string(),
            Value::Float(x) => float_to_s(*x),
            Value::Str(s) | Value::Symbol(s) => s.clone(),
            Value::Date(d) => date(d),
            Value::Binary(b) => binary(b)?,
            Value::BigDecimal(s) => s.split_once(':').map_or(s.as_str(), |(_, v)| v).into(),
            Value::Time(t) => {
                let offset = if t.utc {
                    "UTC".to_owned()
                } else {
                    let sign = if t.utc_offset < 0 { '-' } else { '+' };
                    let off = t.utc_offset.unsigned_abs();
                    format!("{sign}{:02}{:02}", off / 3600, off / 60 % 60)
                };
                format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02} {offset}",
                    t.year, t.month, t.day, t.hour, t.min, t.sec)
            }
            Value::DateTime(t) => xmlschema(t, "+00:00"),
            Value::Array(items) => format!("[{}]", items.iter().map(inspect).collect::<Result<Vec<_>, _>>()?.join(", ")),
            Value::Hash(items) | Value::HashWithIndifferentAccess(items) => {
                let fields = items.iter().map(|(k, v)| {
                    let key = match k {
                        Value::Symbol(s) => format!("{s}:"),
                        _ => format!("{} =>", inspect(k)?),
                    };
                    Ok(format!("{key} {}", inspect(v)?))
                }).collect::<Result<Vec<_>, Error>>()?;
                format!("{{{}}}", fields.join(", "))
            }
            Value::Object { class, ivars } => match object::<Json>(class, ivars, Zone::Stored)? {
                Json::String(s) => s,
                other => other.to_string(),
            },
        })
    }
}

fn float(x: f64) -> Json {
    // Canvas JSON canonicalizes signed zero.
    serde_json::Number::from_f64(if x == 0.0 { 0.0 } else { x }).map_or(Json::Null, Json::Number)
}

/// Ruby's `Float#to_s`, which is what Psych writes for a float.
fn float_to_s(x: f64) -> String {
    let encoded = yaml::encode(&Value::Float(x));
    encoded
        .trim_start_matches("--- ")
        .trim_end_matches('\n')
        .to_string()
}

fn date(d: &Date) -> String {
    format!("{:04}-{:02}-{:02}", d.year, d.month, d.day)
}

/// `xmlschema(0)`; `utc` is what a zero offset prints as.
fn xmlschema(t: &Time, utc: &str) -> String {
    let base = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        t.year, t.month, t.day, t.hour, t.min, t.sec
    );
    if t.utc || (t.utc_offset == 0 && utc == "Z") {
        return format!("{base}{utc}");
    }
    let sign = if t.utc_offset < 0 { '-' } else { '+' };
    let off = t.utc_offset.abs();
    format!("{base}{sign}{:02}:{:02}", off / 3600, off % 3600 / 60)
}

/// Where a `TimeWithZone` prints.
#[derive(Clone, Copy)]
enum Zone {
    Stored,
    Utc,
}

// Share Ruby class handling, time zones and hash key coercion between
// the in-memory representation and the lossless wire representation.
trait Output: Sized {
    fn scalar(value: Json) -> Self;
    fn integer(n: &yaml::BigInt) -> Self;
    fn array(items: Vec<Self>) -> Self;
    fn hash(entries: &[(Value, Value)], zone: Zone) -> Result<Self, Error>;
}

impl Output for Json {
    fn scalar(value: Json) -> Self { value }
    fn integer(n: &yaml::BigInt) -> Self { Json::Number(n.number()) }
    fn array(items: Vec<Self>) -> Self { Json::Array(items) }

    fn hash(entries: &[(Value, Value)], zone: Zone) -> Result<Self, Error> {
        let mut map = Map::new();
        for (k, v) in entries {
            map.insert(k.key_to_s()?, v.to_json(zone)?);
        }
        Ok(Json::Object(map))
    }
}

impl Output for String {
    fn scalar(value: Json) -> Self { value.to_string() }
    fn integer(n: &yaml::BigInt) -> Self { n.to_string() }
    fn array(items: Vec<Self>) -> Self { format!("[{}]", items.join(",")) }

    fn hash(entries: &[(Value, Value)], zone: Zone) -> Result<Self, Error> {
        // Stringification can collapse distinct keys. As in Ruby Hash,
        // retain the first position but replace the value on collision.
        let mut positions = std::collections::HashMap::new();
        let mut fields = Vec::with_capacity(entries.len());
        for (k, v) in entries {
            let key = k.key_to_s()?;
            let value = v.to_json::<String>(zone)?;
            let field = format!("{}:{value}", serde_json::to_string(&key).unwrap());
            let i = *positions.entry(key).or_insert(fields.len());
            if i == fields.len() {
                fields.push(field);
            } else {
                fields[i] = field;
            }
        }
        Ok(format!("{{{}}}", fields.join(",")))
    }
}

fn ivar<'a>(ivars: &'a [(Value, Value)], name: &str) -> Option<&'a Value> {
    ivars.iter().find_map(|(k, v)| (k.as_str() == Some(name)).then_some(v))
}

fn object<T: Output>(class: &str, ivars: &[(Value, Value)], zone: Zone) -> Result<T, Error> {
    match class {
        "ActiveSupport::TimeWithZone" => {
            let (utc, local) = match (ivar(ivars, "utc"), ivar(ivars, "time")) {
                (Some(Value::Time(utc)), Some(Value::Time(local))) => (utc, local),
                (Some(Value::Time(t)), _) | (_, Some(Value::Time(t))) => {
                    if ivar(ivars, "zone").is_none() {
                        return Err(Error::Raised("NoMethodError", "undefined method 'period_for_utc' for nil".into()));
                    }
                    (t, t)
                }
                _ => return Err(Error::Raised("NoMethodError", "undefined method 'utc?' for nil".into())),
            };
            if let Zone::Utc = zone {
                return Ok(T::scalar(Json::String(xmlschema(utc, "Z"))));
            }
            let offset = seconds(local) - seconds(utc);
            let t = Time {
                utc: false,
                utc_offset: offset as i32,
                ..*local
            };
            Ok(Json::String(xmlschema(&t, "Z")))
        }
        "ActiveSupport::TimeZone" => match ivar(ivars, "name") {
            Some(Value::Str(name)) => Ok(Json::String(name.clone())),
            _ => Err(Error::Raised("TZInfo::InvalidTimezoneIdentifier", "Invalid identifier: nil".into())),
        },
        "URI::HTTP" | "URI::HTTPS" => uri(class, ivars).map(Json::String),
        "Class" => Ok(Json::String(ivar(ivars, "name").and_then(Value::as_str).unwrap_or_default().into())),
        "StandardError" => Ok(Json::String(ivar(ivars, "message").and_then(Value::as_str).unwrap_or(class).into())),
        "Set" => match ivar(ivars, "hash") {
            Some(Value::Hash(members)) => return Ok(T::array(
                members.iter().map(|(k, _)| k.to_json(zone)).collect::<Result<_, _>>()?,
            )),
            _ => Err(Error::Raised("NoMethodError", "undefined method 'default=' for nil".into())),
        },
        _ => {
            // Object#as_json: instance_values
            return T::hash(ivars, zone)
        }
    }.map(T::scalar)
}

/// Seconds since the epoch of the wall-clock fields, ignoring the offset.
fn seconds(t: &Time) -> i64 {
    let (y, m, d) = (t.year as i64, t.month as i64, t.day as i64);
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    days * 86_400 + t.hour as i64 * 3600 + t.min as i64 * 60 + t.sec as i64
}

/// `URI::Generic#to_s`.
fn uri(class: &str, ivars: &[(Value, Value)]) -> Result<String, Error> {
    let get = |name| match ivar(ivars, name) {
        None | Some(Value::Nil) => Ok(None),
        Some(Value::Str(s)) => Ok(Some(s.clone())),
        Some(Value::Int(n)) => Ok(Some(n.to_string())),
        _ => Err(Error::Raised("TypeError", "no implicit conversion into String".into())),
    };
    let default_port = if class == "URI::HTTPS" { "443" } else { "80" };
    let mut s = String::new();
    if let Some(scheme) = get("scheme")? {
        s.push_str(&scheme);
        s.push(':');
    }
    if let Some(opaque) = get("opaque")? {
        s.push_str(&opaque);
    } else if let Some(host) = get("host")? {
        s.push_str("//");
        if let Some(user) = get("user")? {
            s.push_str(&user);
            if let Some(pw) = get("password")? {
                s.push(':');
                s.push_str(&pw);
            }
            s.push('@');
        }
        s.push_str(&host);
        if let Some(port) = get("port")?.filter(|p| p != default_port) {
            s.push(':');
            s.push_str(&port);
        }
    }
    if let Some(path) = get("path")? {
        s.push_str(&path);
    } else if get("opaque")?.is_none() {
        if get("host")?.is_some() {
            return Err(Error::Raised("NoMethodError", "undefined method 'empty?' for nil".into()));
        }
        return Err(Error::Raised("TypeError", "no implicit conversion of nil into String".into()));
    }
    if let Some(q) = get("query")? {
        s.push('?');
        s.push_str(&q);
    }
    if let Some(f) = get("fragment")? {
        s.push('#');
        s.push_str(&f);
    }
    Ok(s)
}
