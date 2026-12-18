//! graphql-ruby's variable coercion (`GraphQL::Query::Variables`).
//!
//! Before anything runs, graphql-ruby validates every declared variable
//! against its type, in declaration order, and answers 200 with one error per
//! invalid variable and no `data`:
//!
//! ```json
//! {"errors":[{"message":"Variable $courseId of type ID! was provided invalid value",
//!   "locations":[{"line":2,"column":23}],
//!   "extensions":{"value":null,"problems":[{"path":[],"explanation":"Expected value to not be null"}]}}]}
//! ```
//!
//! Types come from the stored introspection answer, which is the whole
//! schema (`CanvasSchema` hides nothing). Rails' `params` already dropped
//! the `null`s inside arrays (deep_munge), as `api::params` does.
//! Probed on Rails 12-05 (slot 4): scalar, list, enum and input object
//! problems, nesting paths, string escaping, and Canvas' `DateTime`.

use std::collections::HashMap;
use std::sync::OnceLock;

use async_graphql_parser::types::{BaseType, DocumentOperations, Type};
use serde_json::{Map, Value, json};

use super::{GqlRequest, Outcome};
use crate::api::Fallback;

/// What graphql-ruby makes of a request's variables.
#[derive(Debug, PartialEq)]
pub enum Coerced {
    Valid,
    /// Rails answers `{"errors": [...]}` with these.
    Errors(Vec<Value>),
    DateTypeError(&'static str),
}

/// Rails' variable errors, for a handler that found a variable it can't
/// use. Every resolver runs after coercion.
pub fn required_variable(req: &GqlRequest, _name: &str) -> Outcome {
    invalid(req)
}

/// [`required_variable`] for any variable.
pub fn invalid(req: &GqlRequest) -> Outcome {
    match coerce_with_op(&req.raw_query, Some(req.op_name.as_str()), &req.variables, 100) {
        Coerced::Errors(errors) => Ok(req.call.json(json!({ "errors": errors }))),
        Coerced::Valid => Ok(req.call.json(json!({ "errors": [] }))),
        Coerced::DateTypeError(kind) => Err(date_type_error(kind)),
    }
}

pub(super) fn date_type_error(kind: &str) -> Fallback {
    Fallback::raised("TypeError", format!("no implicit conversion of {kind} into String"))
}

/// graphql-ruby's coercion of `vars` for the single operation of `doc`.
pub fn coerce(doc: &str, vars: &Map<String, Value>) -> Coerced {
    coerce_with_op(doc, None, vars, 100)
}

pub(super) fn coerce_with_op(doc: &str, op_name: Option<&str>, vars: &Map<String, Value>, max_errors: usize) -> Coerced {
    // `validate::errors` answers a document graphql-ruby can't parse first
    let Some(defs) = definitions(doc, op_name) else { return Coerced::Valid };
    let schema = schema();
    let mut errors = Vec::new();
    for d in defs {
        if errors.len() >= max_errors {
            let msg = "Too many errors processing variables, max validation error limit reached. Execution aborted";
            errors.push(json!({"message": msg, "extensions": {"value": null, "problems": [{"path": [], "explanation": msg}]}}));
            break;
        }
        let provided = vars.get(&d.name);
        let problems = match validate(schema, &d.ty, provided, max_errors - errors.len()) {
            Ok(p) => p,
            Err(Invalid::Date(kind)) => return Coerced::DateTypeError(kind),
        };
        if problems.is_empty() {
            continue;
        }
        let fields: Vec<String> = problems
            .iter()
            .filter(|p| !p.path.is_empty())
            .map(|p| format!("{} ({})", p.path.iter().map(Seg::to_string).collect::<Vec<_>>().join("."), p.explanation))
            .collect();
        let mut message = format!("Variable ${} of type {} was provided invalid value", d.name, d.ty);
        if !fields.is_empty() {
            message.push_str(" for ");
            message.push_str(&fields.join(", "));
        }
        let problems: Vec<Value> = problems.into_iter().map(Problem::to_json).collect();
        errors.push(json!({
            "message": message,
            "locations": [{ "line": d.line, "column": d.column }],
            "extensions": { "value": provided.cloned().unwrap_or(Value::Null), "problems": problems },
        }));
    }
    if errors.is_empty() { Coerced::Valid } else { Coerced::Errors(errors) }
}

struct Def {
    name: String,
    ty: Type,
    line: usize,
    column: usize,
}

/// The operation's variable definitions, with the position of each `$`.
fn definitions(doc: &str, op_name: Option<&str>) -> Option<Vec<Def>> {
    let d = async_graphql_parser::parse_query(doc).ok()?;
    let op = match &d.operations {
        DocumentOperations::Single(op) => op,
        DocumentOperations::Multiple(ops) if ops.len() == 1 => ops.values().next()?,
        DocumentOperations::Multiple(ops) => {
            let name = op_name.filter(|s| !s.is_empty())?;
            ops.get(name)?
        }
    };
    Some(
        op.node
            .variable_definitions
            .iter()
            .map(|v| Def {
                name: v.node.name.node.to_string(),
                ty: v.node.var_type.node.clone(),
                line: v.pos.line,
                column: v.pos.column,
            })
            .collect(),
    )
}

enum Kind {
    Scalar,
    Enum(Vec<String>),
    /// Fields in schema order: name, type, has a default.
    Input(Vec<(String, Type, bool)>),
}

fn schema() -> &'static HashMap<String, Kind> {
    static SCHEMA: OnceLock<HashMap<String, Kind>> = OnceLock::new();
    SCHEMA.get_or_init(|| load(super::introspection::schema()).expect("Canvas input types"))
}

/// Planning must check declarations even when a directive omits the
/// field that references the variable from the final selection.
pub(super) fn input_type(ty: &Type) -> bool {
    match &ty.base {
        BaseType::List(inner) => input_type(inner),
        BaseType::Named(name) => schema().contains_key(name.as_str()),
    }
}

fn load(intro: &Value) -> Option<HashMap<String, Kind>> {
    fn ty(t: &Value) -> Option<Type> {
        match t["kind"].as_str()? {
            "NON_NULL" => Some(Type { nullable: false, ..ty(&t["ofType"])? }),
            "LIST" => Some(Type { base: BaseType::List(Box::new(ty(&t["ofType"])?)), nullable: true }),
            _ => Some(Type { base: BaseType::Named(async_graphql_value::Name::new(t["name"].as_str()?)), nullable: true }),
        }
    }
    let mut out = HashMap::new();
    for t in intro["data"]["__schema"]["types"].as_array()? {
        let name = t["name"].as_str()?.to_string();
        let kind = match t["kind"].as_str()? {
            "SCALAR" => Kind::Scalar,
            "ENUM" => Kind::Enum(
                t["enumValues"].as_array()?.iter().filter_map(|v| v["name"].as_str().map(String::from)).collect(),
            ),
            "INPUT_OBJECT" => Kind::Input(
                t["inputFields"]
                    .as_array()?
                    .iter()
                    .map(|f| Some((f["name"].as_str()?.to_string(), ty(&f["type"])?, !f["defaultValue"].is_null())))
                    .collect::<Option<_>>()?,
            ),
            _ => continue,
        };
        out.insert(name, kind);
    }
    Some(out)
}

#[derive(Debug)]
enum Invalid {
    Date(&'static str),
}

#[derive(Debug, Clone)]
enum Seg {
    Key(String),
    Index(usize),
    Null,
}

impl std::fmt::Display for Seg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Seg::Key(k) => f.write_str(k),
            Seg::Null => Ok(()),
            Seg::Index(i) => write!(f, "{i}"),
        }
    }
}

/// `InputValidationResult`'s problem: `message` is set for a `CoercionError`.
#[derive(Debug)]
struct Problem {
    path: Vec<Seg>,
    explanation: String,
    message: Option<String>,
}

impl Problem {
    fn new(explanation: String) -> Problem {
        Problem { path: Vec::new(), explanation, message: None }
    }

    fn under(mut self, seg: Seg) -> Problem {
        self.path.insert(0, seg);
        self
    }

    fn to_json(self) -> Value {
        let path: Vec<Value> = self
            .path
            .into_iter()
            .map(|s| match s {
                Seg::Key(k) => Value::String(k),
                Seg::Null => Value::Null,
                Seg::Index(i) => json!(i),
            })
            .collect();
        let mut p = Map::new();
        p.insert("path".into(), Value::Array(path));
        p.insert("explanation".into(), Value::String(self.explanation));
        if let Some(m) = self.message {
            p.insert("message".into(), Value::String(m));
        }
        Value::Object(p)
    }
}

/// `type.validate_input(value, ctx)`. `None` is an absent value (nil).
fn validate(schema: &HashMap<String, Kind>, ty: &Type, value: Option<&Value>, mut remaining: usize) -> Result<Vec<Problem>, Invalid> {
    let value = value.filter(|v| !v.is_null());
    let Some(value) = value else {
        return Ok(if ty.nullable { vec![] } else { vec![Problem::new("Expected value to not be null".into())] });
    };
    match &ty.base {
        BaseType::List(of) => {
            // `ensure_array`: a single value is a list of one
            let items: Vec<&Value> = match value {
                Value::Array(items) => items.iter().collect(),
                v => vec![v],
            };
            let mut out = Vec::new();
            for (i, item) in items.into_iter().enumerate() {
                // GraphQL::Schema::List counts invalid items, not individual problems.
                let item_errors = validate(schema, of, Some(item), usize::MAX)?;
                if item_errors.is_empty() {
                    continue;
                }
                if remaining == 0 {
                    let msg = "Too many errors processing list variable, max validation error limit reached. Execution aborted";
                    out.push(Problem::new(msg.into()).under(Seg::Null));
                    break;
                }
                remaining -= 1;
                out.extend(item_errors.into_iter().map(|p| p.under(Seg::Index(i))));
            }
            Ok(out)
        }
        BaseType::Named(name) => match &schema[name.as_str()] {
            Kind::Scalar => scalar(name, value).map(|p| p.into_iter().collect()),
            Kind::Enum(values) => {
                if value.as_str().is_some_and(|s| values.iter().any(|v| v == s)) {
                    return Ok(vec![]);
                }
                Ok(vec![Problem::new(format!("Expected {} to be one of: {}", ruby_json(value), values.join(", ")))])
            }
            Kind::Input(fields) => {
                let Value::Object(input) = value else {
                    return Ok(vec![Problem::new(format!("Expected {} to be a key-value object.", ruby_json(value)))]);
                };
                let mut out = Vec::new();
                for (k, v) in input {
                    match fields.iter().find(|(n, _, _)| n == k) {
                        None => out.push(Problem::new(format!("Field is not defined on {name}")).under(Seg::Key(k.clone()))),
                        Some((_, fty, _)) => out.extend(
                            validate(schema, fty, Some(v), usize::MAX)?.into_iter().map(|p| p.under(Seg::Key(k.clone()))),
                        ),
                    }
                }
                for (n, fty, has_default) in fields {
                    if !input.contains_key(n) && !fty.nullable && !has_default {
                        out.extend(validate(schema, fty, None, usize::MAX)?.into_iter().map(|p| p.under(Seg::Key(n.clone()))));
                    }
                }
                Ok(out)
            }
        },
    }
}

/// Inline input literals must match the declaration before a projection
/// may substitute them for a variable. Unlike variable JSON, the AST
/// distinguishes an enum from a quoted string.
pub(super) fn literal(ty: &str, value: &async_graphql_value::Value) -> Option<Value> {
    use async_graphql_value::Value as V;
    fn convert(ty: &Type, input: &V) -> Option<Value> {
        if input == &V::Null {
            return ty.nullable.then_some(Value::Null);
        }
        match &ty.base {
            BaseType::List(item) => {
                let items = match input {
                    V::List(values) => values.as_slice(),
                    single => std::slice::from_ref(single),
                };
                items.iter().map(|v| convert(item, v)).collect::<Option<Vec<_>>>().map(Value::Array)
            }
            BaseType::Named(name) => match (schema().get(name.as_str())?, input) {
                (Kind::Enum(values), V::Enum(key)) if values.iter().any(|s| s == key.as_str()) => Some(json!(key.as_str())),
                (Kind::Input(fields), V::Object(map)) => {
                    let mut out = Map::new();
                    for (k, v) in map {
                        let (_, child, _) = fields.iter().find(|(field, _, _)| field == k.as_str())?;
                        out.insert(k.to_string(), convert(child, v)?);
                    }
                    Some(Value::Object(out))
                }
                (Kind::Scalar, V::String(_) | V::Number(_) | V::Boolean(_)) => input.clone().into_json().ok(),
                _ => None,
            },
        }
    }
    let ty = Type::new(ty)?;
    let value = convert(&ty, value)?;
    validate(schema(), &ty, Some(&value), 1).ok()?.is_empty().then_some(value)
}

/// `LiteralValidator` on a constant scalar literal: `Some(None)` valid,
/// `Some(Some((explanation, coercion message)))` invalid, `None` a 500.
pub(super) fn scalar_literal(name: &str, value: &Value) -> Option<Option<(String, Option<String>)>> {
    match scalar(name, value) {
        Ok(p) => Some(p.map(|p| (p.explanation, p.message))),
        Err(Invalid::Date(_)) => None,
    }
}

/// A scalar's `validate_non_null_input`.
fn scalar(name: &str, value: &Value) -> Result<Option<Problem>, Invalid> {
    let fits = match name {
        "Int" => value.as_i64().is_some_and(|n| i32::try_from(n).is_ok()),
        "Float" => value.is_number(),
        "String" => value.is_string(),
        "Boolean" => value.is_boolean(),
        "ID" => value.is_string() || value.is_i64() || value.is_u64(),
        // `coerce_input` hands these back as given
        "URL" | "JSON" => true,
        // Types::StringMapType converts Parameters to a Hash before
        // validating and inspecting it. JSON keys are always strings.
        "StringMap" => {
            if value.as_object().is_some_and(|m| m.values().all(Value::is_string)) {
                return Ok(None);
            }
            let inspected = crate::routes::lti::schema::ruby_inspect(value);
            let message = format!("{inspected} is not a valid StringMap");
            return Ok(Some(Problem { path: Vec::new(), explanation: message.clone(), message: Some(message) }));
        }
        "ISO8601DateTime" => match value.as_str() {
            Some(s) => iso8601_date_time(s).unwrap_or(false),
            None => false,
        },
        "DateTime" => {
            // a non-string raises TypeError, a Rails 500
            let s = match value {
                Value::String(s) => s.as_str(),
                Value::Number(n) if n.is_f64() => return Err(Invalid::Date("Float")),
                Value::Number(_) => return Err(Invalid::Date("Integer")),
                Value::Bool(true) => return Err(Invalid::Date("true")),
                Value::Bool(false) => return Err(Invalid::Date("false")),
                Value::Array(_) => return Err(Invalid::Date("Array")),
                Value::Object(_) => return Err(Invalid::Date("ActionController::Parameters")),
                Value::Null => return Ok(None),
            };
            if super::helpers::date_time_input(Some(value)).is_some() {
                return Ok(None);
            }
            let m = format!(
                "{} is not an iso8601 formatted date",
                super::helpers::ruby_inspect(s).unwrap_or_else(|| format!("{s:?}"))
            );
            return Ok(Some(Problem { path: Vec::new(), explanation: m.clone(), message: Some(m) }));
        }
        _ => unreachable!("no Canvas argument accepts {name}"),
    };
    if fits {
        return Ok(None);
    }
    Ok(Some(Problem::new(format!("Could not coerce value {} to {name}", ruby_json(value)))))
}

/// A JSON float as Ruby writes it, where Ruby and Rust agree: shortest
/// round-trip digits with a signed exponent outside the decimal range.
pub(super) fn ruby_float(f: f64) -> String {
    if f != 0.0 && !(1e-4..1e15).contains(&f.abs()) {
        let e = format!("{f:e}");
        if let Some((m, exp)) = e.split_once('e') {
            let exp_n: i32 = exp.parse().unwrap_or(0);
            return if exp_n >= 0 {
                format!("{m}e+{exp_n:02}")
            } else {
                format!("{m}e-{:02}", exp_n.abs())
            };
        }
        return e;
    }
    let s = format!("{f}");
    if s.contains('.') { s } else { format!("{s}.0") }
}

/// `GraphQL::Language.serialize(value)` on a params value, as Canvas'
/// generator writes it: `/` and non-ASCII escaped, and `<`, `>`, `&`.
pub(super) fn ruby_json(value: &Value) -> String {
    match value {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) if n.is_f64() => ruby_float(n.as_f64().expect("JSON float")),
        Value::Number(n) => n.to_string(),
        Value::String(s) => {
            let mut out = String::from("\"");
            for c in s.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '/' => out.push_str("\\/"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    '\u{8}' => out.push_str("\\b"),
                    '\u{c}' => out.push_str("\\f"),
                    '<' | '>' | '&' => out.push_str(&format!("\\u{:04x}", c as u32)),
                    c if (c as u32) < 0x20 || (c as u32) > 0x7e => {
                        let mut buf = [0u16; 2];
                        for u in c.encode_utf16(&mut buf) {
                            out.push_str(&format!("\\u{:04x}", u));
                        }
                    }
                    c => out.push(c),
                }
            }
            out.push('"');
            out
        }
        Value::Array(items) => {
            format!(
                "[{}]",
                items
                    .iter()
                    .map(ruby_json)
                    .collect::<Vec<_>>()
                    .join(",")
            )
        }
        Value::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(k, v)| format!("{}:{}", ruby_json(&Value::String(k.clone())), ruby_json(v)))
                .collect();
            format!("{{{}}}", parts.join(","))
        }
    }
}

struct Stamp {
    year: i32,
    mon: u32,
    day: u32,
    time: Option<(u32, u32, Option<u32>)>,
    /// the fraction of the second, in nanoseconds
    nanos: u32,
    offset: Option<(u32, u32)>,
    /// a `-hh:mm` offset
    west: bool,
}

/// `YYYY-MM-DD` with an optional `Thh:mm[:ss[.f]]` and `Z` or `±hh[:]mm`.
/// `require_seconds` is `Time.xmlschema`'s form.
fn stamp(s: &str, require_seconds: bool) -> Option<Stamp> {
    let num = |t: &str| -> Option<u32> { t.bytes().all(|c| c.is_ascii_digit()).then(|| t.parse().ok())? };
    let (date, rest) = (s.get(..10)?, &s[10..]);
    let d: Vec<&str> = date.split('-').collect();
    if d.len() != 3 || d[0].len() != 4 || d[1].len() != 2 || d[2].len() != 2 {
        return None;
    }
    let (year, mon, day) = (num(d[0])? as i32, num(d[1])?, num(d[2])?);
    if rest.is_empty() {
        return Some(Stamp { year, mon, day, time: None, nanos: 0, offset: None, west: false });
    }
    let rest = rest.strip_prefix('T')?;
    let (clock, zone) = match rest.find(['Z', '+', '-']) {
        Some(i) => rest.split_at(i),
        None => (rest, ""),
    };
    let (clock, frac) = match clock.split_once('.') {
        Some((c, f)) if !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()) => (c, Some(f)),
        Some(_) => return None,
        None => (clock, None),
    };
    let t: Vec<&str> = clock.split(':').collect();
    if t.iter().any(|p| p.len() != 2) || t.len() < 2 || t.len() > 3 || (frac.is_some() && t.len() != 3) {
        return None;
    }
    if require_seconds && t.len() != 3 {
        return None;
    }
    let time = Some((num(t[0])?, num(t[1])?, match t.get(2) { Some(x) => Some(num(x)?), None => None }));
    let nanos = frac.map_or(0, |f| {
        let digits: String = f.chars().chain(std::iter::repeat('0')).take(9).collect();
        digits.parse().unwrap_or(0)
    });
    let west = zone.starts_with('-');
    let offset = match zone {
        "" => None,
        "Z" => Some((0, 0)),
        z => {
            let z = &z[1..];
            let (h, m) = match z.split_once(':') {
                Some((h, m)) => (h, m),
                None if z.len() == 4 => z.split_at(2),
                None => return None,
            };
            if h.len() != 2 || m.len() != 2 {
                return None;
            }
            Some((num(h)?, num(m)?))
        }
    };
    Some(Stamp { year, mon, day, time, nanos, offset, west })
}

fn days_in(year: i32, mon: u32) -> u32 {
    chrono::NaiveDate::from_ymd_opt(year, mon, 1)
        .and_then(|d| d.checked_add_months(chrono::Months::new(1)))
        .and_then(|d| d.pred_opt())
        .map_or(31, |d| chrono::Datelike::day(&d))
}

/// Whether `Time.new` takes these fields without rolling over:
/// `Some(true)` valid, `Some(false)` out of range, `None` a roll-over.
fn in_range(st: &Stamp) -> Option<bool> {
    let (h, mi, sec) = st.time.unwrap_or((0, 0, Some(0)));
    let sec = sec.unwrap_or(0);
    if !(1..=12).contains(&st.mon) || st.day == 0 || st.day > 31 || h > 24 || mi > 59 || sec > 60 {
        return Some(false);
    }
    if let Some((oh, om)) = st.offset
        && (oh > 23 || om > 59)
    {
        return Some(false);
    }
    if st.day > days_in(st.year, st.mon) || h == 24 || sec == 60 {
        return None;
    }
    Some(true)
}

/// The instant graphql-ruby's `ISO8601DateTime` coerces `s` to:
/// `Time.iso8601` (without an offset, the server's zone: UTC), else
/// `Date.iso8601(s).in_time_zone` (midnight in `Time.zone`). `None` for a
/// value variable coercion already refused or handed to Rails.
pub(super) fn iso8601_date_time_at(s: &str, zone: &crate::routes::calendar::tz::CalTz) -> Option<chrono::NaiveDateTime> {
    if iso8601_date_time(s) != Some(true) {
        return None;
    }
    let st = stamp(s, true).or_else(|| stamp(s, false).filter(|st| st.time.is_none()))?;
    let date = chrono::NaiveDate::from_ymd_opt(st.year, st.mon, st.day)?;
    let Some((h, m, sec)) = st.time else {
        return Some(zone.local_to_utc(date.and_hms_opt(0, 0, 0)?));
    };
    let local = date.and_hms_nano_opt(h, m, sec.unwrap_or(0), st.nanos)?;
    let (oh, om) = st.offset.unwrap_or((0, 0));
    let off = chrono::Duration::minutes(i64::from(oh * 60 + om));
    Some(if st.west { local + off } else { local - off })
}

/// graphql-ruby `ISO8601DateTime`: `Time.iso8601`, then a bare date.
fn iso8601_date_time(s: &str) -> Option<bool> {
    if !s.bytes().any(|b| b.is_ascii_digit()) {
        return Some(false);
    }
    let st = stamp(s, true).or_else(|| stamp(s, false).filter(|st| st.time.is_none()))?;
    in_range(&st)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "\n  query GetCourseName($courseId: ID!) {\n    legacyNode(_id: $courseId, type: Course) {\n      ... on Course {\n        _id\n        name\n      }\n    }\n  }\n";

    fn errs(doc: &str, vars: &str) -> Value {
        let v: Map<String, Value> = serde_json::from_str(vars).unwrap();
        match coerce(doc, &v) {
            Coerced::Errors(e) => Value::Array(e),
            other => panic!("{other:?}"),
        }
    }

    /// Captured from `CanvasSchema.execute(DOC, variables: {})` (graphql-ruby 2.5).
    #[test]
    fn absent_and_null_match_rails() {
        let rails = r#"[{"message":"Variable $courseId of type ID! was provided invalid value","locations":[{"line":2,"column":23}],"extensions":{"value":null,"problems":[{"path":[],"explanation":"Expected value to not be null"}]}}]"#;
        let want: Value = serde_json::from_str(rails).unwrap();
        assert_eq!(errs(DOC, "{}"), want);
        assert_eq!(errs(DOC, r#"{"courseId":null}"#), want);
    }

    #[test]
    fn valid_and_unknown() {
        assert_eq!(coerce(DOC, &serde_json::from_str(r#"{"courseId":"1"}"#).unwrap()), Coerced::Valid);
        assert_eq!(coerce(DOC, &serde_json::from_str(r#"{"courseId":12}"#).unwrap()), Coerced::Valid);
        // Ruby prints this float in exponent form
        assert_eq!(errs(DOC, r#"{"courseId":1e20}"#)[0]["extensions"]["problems"][0]["explanation"],
                   "Could not coerce value 1e+20 to ID");
    }

    /// Rails' answers on slot 4, 12-05 (`rust/scripts/graphql/w18-args`).
    #[test]
    fn scalars_lists_enums_match_rails() {
        let doc = "query X($a: Int, $b: ID!, $c: [ID!], $d: Boolean!, $t: NodeType!) { legacyNode(_id: $b, type: $t) @include(if: $d) { id } courses(ids: $c) { id } courseInstructorsConnection(courseIds: [\"1\"], first: $a) { nodes { __typename } } }";
        let got = errs(doc, r#"{"b":"1","a":"5","c":[1,{"x":1}],"d":"true","t":"Coursex"}"#);
        let want = r#"[{"message":"Variable $a of type Int was provided invalid value","locations":[{"line":1,"column":9}],"extensions":{"value":"5","problems":[{"path":[],"explanation":"Could not coerce value \"5\" to Int"}]}},{"message":"Variable $c of type [ID!] was provided invalid value for 1 (Could not coerce value {\"x\":1} to ID)","locations":[{"line":1,"column":27}],"extensions":{"value":[1,{"x":1}],"problems":[{"path":[1],"explanation":"Could not coerce value {\"x\":1} to ID"}]}},{"message":"Variable $d of type Boolean! was provided invalid value","locations":[{"line":1,"column":38}],"extensions":{"value":"true","problems":[{"path":[],"explanation":"Could not coerce value \"true\" to Boolean"}]}},{"message":"Variable $t of type NodeType! was provided invalid value","locations":[{"line":1,"column":52}],"extensions":{"value":"Coursex","problems":[{"path":[],"explanation":"Expected \"Coursex\" to be one of: Account, AllocationRule, Assignment, AssignmentGroup, Conversation, Course, Discussion, DiscussionEntry, Enrollment, File, Folder, GradingPeriod, GradingPeriodGroup, Group, GroupSet, InstitutionalTag, InstitutionalTagAssociation, InstitutionalTagCategory, InternalSetting, LearningOutcomeGroup, MediaObject, Module, ModuleItem, ModuleProgression, OutcomeCalculationMethod, OutcomeProficiency, Page, PeerReviewSubAssignment, PostPolicy, Progress, Rubric, Section, SubAssignment, Submission, Term, UsageRights, User"}]}}]"#;
        assert_eq!(got, serde_json::from_str::<Value>(want).unwrap());
        let got = errs(doc, r#"{"b":1.5,"a":5.0,"c":[true],"t":["Course"]}"#);
        assert_eq!(got[0]["extensions"]["problems"][0]["explanation"], "Could not coerce value 5.0 to Int");
        assert_eq!(got[1]["extensions"]["problems"][0]["explanation"], "Could not coerce value 1.5 to ID");
        assert_eq!(got[2]["message"], "Variable $c of type [ID!] was provided invalid value for 0 (Could not coerce value true to ID)");
        assert_eq!(got[3]["extensions"]["problems"][0]["explanation"], "Expected value to not be null");
        assert!(got[4]["extensions"]["problems"][0]["explanation"].as_str().unwrap().starts_with("Expected [\"Course\"] to be one of"));
    }

    #[test]
    // captured from Rails on slot 4
    fn escaping_matches_rails() {
        let v = Value::Array(vec![Value::String("<a&b>\u{1f}\u{1}\t/\u{2028}é😀\"\\".into())]);
        assert_eq!(
            ruby_json(&v),
            r#"["\u003ca\u0026b\u003e\u001f\u0001\t\/\u2028\u00e9\ud83d\ude00\"\\"]"#
        );
    }

    #[test]
    fn input_objects_match_rails() {
        let doc = "mutation M($i: CreateLearningOutcomeInput!) { createLearningOutcome(input: $i) { errors { message } } }";
        let got = errs(doc, r#"{"i":{"title":5,"zz":1,"masteryPoints":"x","ratings":[{"points":"a"},5],"calculationInt":1.5}}"#);
        let want = r#"[{"message":"Variable $i of type CreateLearningOutcomeInput! was provided invalid value for title (Could not coerce value 5 to String), zz (Field is not defined on CreateLearningOutcomeInput), masteryPoints (Could not coerce value \"x\" to Float), ratings.0.points (Could not coerce value \"a\" to Float), ratings.0.description (Expected value to not be null), ratings.1 (Expected 5 to be a key-value object.), calculationInt (Could not coerce value 1.5 to Int), groupId (Expected value to not be null)","locations":[{"line":1,"column":12}],"extensions":{"value":{"title":5,"zz":1,"masteryPoints":"x","ratings":[{"points":"a"},5],"calculationInt":1.5},"problems":[{"path":["title"],"explanation":"Could not coerce value 5 to String"},{"path":["zz"],"explanation":"Field is not defined on CreateLearningOutcomeInput"},{"path":["masteryPoints"],"explanation":"Could not coerce value \"x\" to Float"},{"path":["ratings",0,"points"],"explanation":"Could not coerce value \"a\" to Float"},{"path":["ratings",0,"description"],"explanation":"Expected value to not be null"},{"path":["ratings",1],"explanation":"Expected 5 to be a key-value object."},{"path":["calculationInt"],"explanation":"Could not coerce value 1.5 to Int"},{"path":["groupId"],"explanation":"Expected value to not be null"}]}}]"#;
        assert_eq!(got, serde_json::from_str::<Value>(want).unwrap());
        let got = errs(doc, r#"{"i":"str"}"#);
        assert_eq!(got[0]["extensions"]["problems"][0]["explanation"], "Expected \"str\" to be a key-value object.");
        // a single value is a list of one
        let ok = r#"{"i":{"groupId":"1","title":"t","ratings":{"description":"d","points":1}}}"#;
        assert_eq!(coerce(doc, &serde_json::from_str(ok).unwrap()), Coerced::Valid);
    }

    #[test]
    fn canvas_date_time_matches_rails() {
        let doc = "mutation M($i: CreateDiscussionTopicInput!) { createDiscussionTopic(input: $i) { errors { message } } }";
        let got = errs(doc, r#"{"i":{"contextId":"1","contextType":"Course","delayedPostAt":"","lockAt":"2020-13-01T00:00:00Z","todoDate":"20200101"}}"#);
        let want = r#"[{"message":"Variable $i of type CreateDiscussionTopicInput! was provided invalid value for delayedPostAt (\"\" is not an iso8601 formatted date), lockAt (\"2020-13-01T00:00:00Z\" is not an iso8601 formatted date)","locations":[{"line":1,"column":12}],"extensions":{"value":{"contextId":"1","contextType":"Course","delayedPostAt":"","lockAt":"2020-13-01T00:00:00Z","todoDate":"20200101"},"problems":[{"path":["delayedPostAt"],"explanation":"\"\" is not an iso8601 formatted date","message":"\"\" is not an iso8601 formatted date"},{"path":["lockAt"],"explanation":"\"2020-13-01T00:00:00Z\" is not an iso8601 formatted date","message":"\"2020-13-01T00:00:00Z\" is not an iso8601 formatted date"}]}}]"#;
        assert_eq!(got, serde_json::from_str::<Value>(want).unwrap());
        // a non-string date is a TypeError in Rails (500)
        let v = r#"{"i":{"contextId":"1","contextType":"Course","lockAt":5}}"#;
        assert_eq!(coerce(doc, &serde_json::from_str(v).unwrap()), Coerced::DateTypeError("Integer"));
    }

    #[test]
    fn string_map_rejects_non_string_values_in_asset_reports() {
        let doc = "mutation M($input: CreateDiscussionTopicInput!) { createDiscussionTopic(input: $input) { __typename } }";
        let mut vars = json!({"input": {"contextId": "1", "contextType": "Course", "assignment": {
            "courseId": "1", "name": "Assignment",
            "assetProcessors": [{"newContentItem": {"contextExternalToolId": "1",
                "custom": {}, "report": {"custom": {"course": "math"}}}}]
        }}});
        assert_eq!(coerce(doc, vars.as_object().unwrap()), Coerced::Valid);
        vars["input"]["assignment"]["assetProcessors"][0]["newContentItem"]["report"]["custom"]["course"] = json!(1);
        let message = r#"{"course" => 1} is not a valid StringMap"#;
        assert_eq!(errs(doc, &vars.to_string())[0]["extensions"]["problems"], json!([{
            "path": ["assignment", "assetProcessors", 0, "newContentItem", "report", "custom"],
            "message": message, "explanation": message
        }]));
    }

    #[test]
    fn every_registered_variable_and_nested_input_has_a_coercer() {
        use super::super::{doc, warm};
        warm();
        let types = schema();
        let check = |mut ty: &Type| {
            while let BaseType::List(inner) = &ty.base {
                ty = inner;
            }
            let BaseType::Named(name) = &ty.base else { unreachable!() };
            if matches!(types[name.as_str()], Kind::Scalar) {
                scalar(name, &json!("x")).unwrap();
            }
        };
        for (_, text) in doc::known_docs() {
            for def in definitions(&text, None).expect("registered operation") {
                check(&def.ty);
            }
        }
        for kind in types.values() {
            if let Kind::Input(fields) = kind {
                for (_, ty, _) in fields {
                    check(ty);
                }
            }
        }
    }

    #[test]
    fn date_forms() {
        let input = |s: &str| super::super::helpers::date_time_input(Some(&Value::String(s.to_string())));
        assert_eq!(input("2020-02-30"), input("2020-03-01T00:00:00Z"));
        assert_eq!(input("20200101T100000").unwrap().to_string(), "2020-01-01 10:00:00");
        assert_eq!(input("garbage"), None);
        assert_eq!(iso8601_date_time("2020-01-01T10:00:00+05:30"), Some(true));
        assert_eq!(iso8601_date_time("2020-01-01"), Some(true));
        assert_eq!(iso8601_date_time("2020-01-01T10:00Z"), None);
        assert_eq!(iso8601_date_time("x"), Some(false));
        let utc = crate::routes::calendar::tz::CalTz::utc();
        let at = |s| iso8601_date_time_at(s, &utc).map(|t| t.to_string());
        assert_eq!(at("2020-01-01T10:00:00.25-05:30").as_deref(), Some("2020-01-01 15:30:00.250"));
        assert_eq!(at("2020-01-01T10:00:00+0100").as_deref(), Some("2020-01-01 09:00:00"));
        assert_eq!(at("2020-01-01T10:00:00").as_deref(), Some("2020-01-01 10:00:00"));
        assert_eq!(at("2020-01-01").as_deref(), Some("2020-01-01 00:00:00"));
        assert_eq!(at("2020-01-01T10:00Z"), None);
    }
}
