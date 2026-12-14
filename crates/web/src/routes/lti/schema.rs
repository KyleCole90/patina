//! `Schemas::LtiConfiguration`, `Schemas::InternalLtiConfiguration`,
//! `Schemas::Lti::Overlay`, `Schemas::Lti::PublicJwk`, and the IMS Dynamic
//! Registration schemas (`OidcRegistration`, `LtiToolConfiguration`,
//! `RegistrationOverlay`): json_schemer 2.5.0 (draft 2020-12) classic output
//! and `Schemas::Base.simple_validation_errors`.
//!
//! `schemas.json` is the schemas as json_schemer sees them, dumped by
//! `rust/scripts/lti-reg-writes/dump_schemas.rb`: keys stringified, a
//! Symbol value as `{"$symbol": name}` (`type: :array` matches neither of
//! `Type`'s cases, so json_schemer skips it), and the meta-schema's keyword
//! order, in which each schema's keywords run.

use std::sync::OnceLock;

use serde_json::{Map, Value, json};

struct Schemas {
    order: Vec<String>,
    lti_configuration: Value,
    internal: Value,
    overlay: Value,
    public_jwk: Value,
    oidc_registration: Value,
    lti_tool_configuration: Value,
    registration_overlay: Value,
}

fn schemas() -> &'static Schemas {
    static S: OnceLock<Schemas> = OnceLock::new();
    S.get_or_init(|| {
        let mut v: Map<String, Value> = serde_json::from_str(include_str!("schemas.json")).expect("schemas.json is JSON");
        let order = v["keyword_order"]
            .as_array()
            .expect("keyword_order")
            .iter()
            .map(|k| k.as_str().expect("keyword").to_string())
            .collect();
        Schemas {
            order,
            lti_configuration: v.remove("lti_configuration").expect("lti_configuration"),
            internal: v.remove("internal_lti_configuration").expect("internal_lti_configuration"),
            overlay: v.remove("overlay").expect("overlay"),
            public_jwk: v.remove("public_jwk").expect("public_jwk"),
            oidc_registration: v.remove("oidc_registration").expect("oidc_registration"),
            lti_tool_configuration: v.remove("lti_tool_configuration").expect("lti_tool_configuration"),
            registration_overlay: v.remove("registration_overlay").expect("registration_overlay"),
        }
    })
}

#[derive(Clone, Copy, Debug)]
pub enum Schema {
    LtiConfiguration,
    InternalLtiConfiguration,
    Overlay,
    PublicJwk,
    OidcRegistration,
    LtiToolConfiguration,
    RegistrationOverlay,
}

impl Schema {
    fn value(self) -> &'static Value {
        let s = schemas();
        match self {
            Schema::LtiConfiguration => &s.lti_configuration,
            Schema::InternalLtiConfiguration => &s.internal,
            Schema::Overlay => &s.overlay,
            Schema::PublicJwk => &s.public_jwk,
            Schema::OidcRegistration => &s.oidc_registration,
            Schema::LtiToolConfiguration => &s.lti_tool_configuration,
            Schema::RegistrationOverlay => &s.registration_overlay,
        }
    }

    /// `schema[:properties].keys`, as `allowed_base_properties` gives them.
    pub fn property_names(self) -> Vec<&'static str> {
        self.value()["properties"]
            .as_object()
            .map(|p| p.keys().map(String::as_str).collect())
            .unwrap_or_default()
    }

    /// `validation_errors(json_hash, allow_nil:)`.
    pub fn validation_errors(self, instance: &Value, allow_nil: bool) -> Vec<String> {
        let compacted;
        let instance = if allow_nil {
            compacted = nested_compact(instance);
            &compacted
        } else {
            instance
        };
        let root = validate(self.value(), instance, &[], Parent::None);
        let mut out = Vec::new();
        classic(&root, &mut out);
        out.into_iter().map(|e| e.error).collect()
    }

    /// `Schemas::Base.simple_validation_errors(json_hash, error_format: :string)`.
    pub fn simple_validation_errors(self, instance: &Value) -> Vec<String> {
        let root = validate(self.value(), instance, &[], Parent::None);
        let mut leaves = Vec::new();
        classic(&root, &mut leaves);
        leaves
            .into_iter()
            .map(|e| {
                if !e.data_pointer.is_empty() {
                    format!("{} {}. Schema: {}", ruby_s(&e.data), e.data_pointer, ruby_inspect(&e.schema))
                } else {
                    format!("The following fields are required: {}", e.error)
                }
            })
            .collect()
    }

    /// `Schemas::Base.simple_validation_errors(json_hash, error_format: :hash)`.
    pub fn simple_validation_errors_hash(self, instance: &Value) -> Vec<Value> {
        let root = validate(self.value(), instance, &[], Parent::None);
        let mut leaves = Vec::new();
        classic(&root, &mut leaves);
        leaves
            .into_iter()
            .map(|e| {
                if !e.data_pointer.is_empty() {
                    json!({
                        "error": e.data,
                        "field": e.data_pointer,
                        "schema": e.schema,
                    })
                } else {
                    json!({
                        "error": e.error,
                        "schema": e.schema,
                        "details": e.details,
                    })
                }
            })
            .collect()
    }
}

/// `Schemas::Lti::IMS::OidcRegistration.to_model_attrs(raw_params)`.
pub fn oidc_to_model_attrs(raw: &Value) -> (Vec<String>, Option<Map<String, Value>>) {
    let errors = Schema::OidcRegistration.simple_validation_errors(raw);
    if !errors.is_empty() {
        return (errors, None);
    }
    let Value::Object(obj) = raw else {
        return (vec!["The following fields are required: value at root is not an object".into()], None);
    };
    let mut filtered = filter_object(obj, Schema::OidcRegistration.value());
    const LTC_KEY: &str = "https://purl.imsglobal.org/spec/lti-tool-configuration";
    if let Some(Value::Object(ltc)) = filtered.get(LTC_KEY) {
        let ltc_schema = Schema::LtiToolConfiguration.value();
        let mut ltc_filtered = filter_object(ltc, ltc_schema);
        if let Some(Value::Array(msgs)) = ltc_filtered.get_mut("messages") {
            let msg_schema = &ltc_schema["properties"]["messages"]["items"];
            for m in msgs.iter_mut() {
                if let Value::Object(mo) = m {
                    *mo = filter_object(mo, msg_schema);
                }
            }
        }
        filtered.insert(LTC_KEY.into(), Value::Object(ltc_filtered));
    }
    for implied in ["grant_types", "response_types", "application_type", "token_endpoint_auth_method"] {
        filtered.shift_remove(implied);
    }
    let scope_val = filtered.shift_remove("scope");
    let mut scopes: Vec<Value> = match scope_val {
        Some(Value::String(s)) => s
            .split_whitespace()
            .filter(|w| *w != "openid")
            .map(|w| Value::String(w.to_string()))
            .collect(),
        _ => Vec::new(),
    };
    scopes.retain(|v| v.as_str() != Some("openid"));
    filtered.insert("scopes".into(), Value::Array(scopes));
    if let Some(ltc) = filtered.shift_remove(LTC_KEY) {
        filtered.insert("lti_tool_configuration".into(), ltc);
    }
    (Vec::new(), Some(filtered))
}

fn filter_object(obj: &Map<String, Value>, schema: &Value) -> Map<String, Value> {
    let Some(props) = schema["properties"].as_object() else {
        return obj.clone();
    };
    let mut out = Map::new();
    for k in props.keys() {
        if let Some(v) = obj.get(k) {
            out.insert(k.clone(), v.clone());
        }
    }
    out
}

/// `Lti::ResourcePlacement::PLACEMENTS` as strings (the overlay's
/// `disabled_placements` enum).
pub fn placements() -> Vec<&'static str> {
    Schema::Overlay.value()["properties"]["disabled_placements"]["items"]["enum"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// `Schemas::InternalLtiConfiguration.from_lti_configuration`. `Err` the
/// `NoMethodError` Ruby raises on `extensions` that isn't a list of hashes,
/// or a canvas extension's `settings` that isn't a hash.
pub fn from_lti_configuration(lti_config: &Map<String, Value>) -> Result<Map<String, Value>, crate::after_write::RubyError> {
    let no_method = |method: &str, v: &Value| crate::after_write::RubyError {
        class: "NoMethodError",
        message: format!("undefined method '{method}' for {}", receiver(v)),
    };
    let mut config = lti_config.clone();
    // `config.delete(:extensions)&.map(&:deep_symbolize_keys) || []`
    let extensions = match config.shift_remove("extensions") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) => a
            .into_iter()
            .map(|e| if let Value::Object(o) = e { Ok(o) } else { Err(no_method("deep_symbolize_keys", &e)) })
            .collect::<Result<Vec<_>, _>>()?,
        // `Hash#map` yields `[key, value]` pairs
        Some(Value::Object(o)) if o.is_empty() => Vec::new(),
        Some(Value::Object(_)) => return Err(no_method("deep_symbolize_keys", &Value::Array(Vec::new()))),
        Some(other) => return Err(no_method("map", &other)),
    };
    let (canvas, vendor): (Vec<_>, Vec<_>) = extensions
        .into_iter()
        .partition(|e| e.get("platform").and_then(Value::as_str) == Some("canvas.instructure.com"));
    let mut canvas_ext = canvas.into_iter().next().unwrap_or_default();
    if !vendor.is_empty() {
        config.insert("vendor_extensions".into(), Value::Array(vendor.into_iter().map(Value::Object).collect()));
    }
    // `config[:scopes] ||= []`
    match config.get_mut("scopes") {
        Some(v @ (Value::Null | Value::Bool(false))) => *v = Value::Array(Vec::new()),
        Some(_) => {}
        None => {
            config.insert("scopes".into(), Value::Array(Vec::new()));
        }
    }
    canvas_ext.shift_remove("platform");
    let mut launch_settings = match canvas_ext.shift_remove("settings") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(o)) => o,
        Some(other) => return Err(no_method("deep_symbolize_keys", &other)),
    };
    // `launch_settings&.delete(:placements) || []`
    let pl = match launch_settings.shift_remove("placements") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => Value::Array(Vec::new()),
        Some(v) => v,
    };
    let names = placements();
    launch_settings.retain(|k, _| !names.contains(&k.as_str()));
    for (k, v) in canvas_ext {
        config.insert(k, v);
    }
    config.insert("launch_settings".into(), Value::Object(launch_settings));
    config.insert("placements".into(), pl);
    Ok(config)
}

/// How Ruby 3.4's `NoMethodError` names a JSON value's receiver.
pub(crate) fn receiver(v: &Value) -> &'static str {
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

/// `Utils::HashUtils.nested_compact`: a hash drops nil values, an array
/// drops nil and false (`filter_map`).
pub fn nested_compact(v: &Value) -> Value {
    match v {
        Value::Array(a) => Value::Array(
            a.iter()
                .map(nested_compact)
                .filter(|x| !matches!(x, Value::Null | Value::Bool(false)))
                .collect(),
        ),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, x)| (k.clone(), nested_compact(x)))
                .filter(|(_, x)| !x.is_null())
                .collect(),
        ),
        _ => v.clone(),
    }
}

struct LeafError {
    error: String,
    data: Value,
    data_pointer: String,
    schema: Value,
    details: Value,
}

/// One `Result`: its validity, nested results, and the error it reports.
struct Res {
    valid: bool,
    nested: Vec<Res>,
    ignore_nested: bool,
    error: String,
    data: Value,
    data_pointer: String,
    schema: Value,
    details: Value,
    /// `If`'s annotation, `Properties`' evaluated keys.
    annotation: Annotation,
}

enum Annotation {
    None,
    Bool(bool),
    Keys(Vec<String>),
}

impl Res {
    fn ok() -> Res {
        Res {
            valid: true,
            nested: Vec::new(),
            ignore_nested: false,
            error: String::new(),
            data: Value::Null,
            data_pointer: String::new(),
            schema: Value::Null,
            details: Value::Null,
            annotation: Annotation::None,
        }
    }

    fn new(valid: bool, inst: &Value, loc: &[String], schema: &Value, error: impl FnOnce() -> String) -> Res {
        if valid {
            Res::ok()
        } else {
            Res {
                valid: false,
                nested: Vec::new(),
                ignore_nested: false,
                error: error(),
                data: inst.clone(),
                data_pointer: pointer(loc),
                schema: schema.clone(),
                details: Value::Null,
                annotation: Annotation::None,
            }
        }
    }

    fn with(valid: bool, nested: Vec<Res>, inst: &Value, loc: &[String], schema: &Value, error: impl FnOnce() -> String) -> Res {
        let mut r = Res::new(valid, inst, loc, schema, error);
        r.nested = nested;
        r
    }
}

/// `Result#classic`: depth first, each failing leaf (or a failing result
/// none of whose nested results failed, or one that ignores them).
fn classic(r: &Res, out: &mut Vec<LeafError>) {
    if r.valid {
        return;
    }
    if r.ignore_nested || r.nested.is_empty() {
        out.push(LeafError {
            error: r.error.clone(),
            data: r.data.clone(),
            data_pointer: r.data_pointer.clone(),
            schema: r.schema.clone(),
            details: r.details.clone(),
        });
        return;
    }
    let failing: Vec<&Res> = r.nested.iter().filter(|n| !n.valid).collect();
    if failing.is_empty() {
        out.push(LeafError {
            error: r.error.clone(),
            data: r.data.clone(),
            data_pointer: r.data_pointer.clone(),
            schema: r.schema.clone(),
            details: r.details.clone(),
        });
    }
    for n in failing {
        classic(n, out);
    }
}

fn pointer(loc: &[String]) -> String {
    loc.iter()
        .map(|t| format!("/{}", t.replace('~', "~0").replace('/', "~1")))
        .collect()
}

/// `Location.resolve` formatted: `root` or the JSON pointer in backticks.
fn at(loc: &[String]) -> String {
    if loc.is_empty() {
        return "root".into();
    }
    format!("`{}`", pointer(loc))
}

fn join(loc: &[String], name: &str) -> Vec<String> {
    let mut l = loc.to_vec();
    l.push(name.to_string());
    l
}

/// `#{value}` for a keyword value: Ruby's `to_s` (an Array's `inspect`).
pub(super) fn ruby_s(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        _ => ruby_inspect(v),
    }
}

pub(crate) fn ruby_inspect(v: &Value) -> String {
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

/// Ruby `==` between JSON values (`1 == 1.0`).
fn ruby_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => match (x.as_i64(), y.as_i64()) {
            (Some(i), Some(j)) => i == j,
            _ => x.as_f64() == y.as_f64(),
        },
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(a, b)| ruby_eq(a, b)),
        (Value::Object(x), Value::Object(y)) => x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| ruby_eq(v, w))),
        _ => a == b,
    }
}

/// Which keyword a subschema sits under, for a `false` schema's error.
#[derive(Clone, Copy)]
enum Parent {
    None,
    AdditionalProperties,
}

/// `Schema#validate_instance`.
fn validate(schema: &Value, inst: &Value, loc: &[String], parent: Parent) -> Res {
    let obj = match schema {
        Value::Bool(true) => return Res::ok(),
        Value::Bool(false) => {
            return Res::new(false, inst, loc, schema, || match parent {
                Parent::AdditionalProperties => format!("object property at {} is a disallowed additional property", at(loc)),
                Parent::None => format!("value at {} does not match schema", at(loc)),
            });
        }
        Value::Object(o) if o.is_empty() => return Res::ok(),
        Value::Object(o) => o,
        _ => return Res::ok(),
    };
    let order = &schemas().order;
    let mut keywords: Vec<(&String, &Value)> = obj.iter().collect();
    keywords.sort_by_key(|(k, _)| order.iter().position(|o| o == *k).unwrap_or(order.len()));
    let mut valid = true;
    let mut nested = Vec::new();
    let mut if_result: Option<bool> = None;
    let mut properties_keys: Option<Vec<String>> = None;
    for (k, v) in keywords {
        let Some(r) = keyword(k, v, schema, inst, loc, if_result, properties_keys.as_deref()) else { continue };
        match (&r.annotation, k.as_str()) {
            (Annotation::Bool(b), "if") => if_result = Some(*b),
            (Annotation::Keys(keys), "properties") => properties_keys = Some(keys.clone()),
            _ => {}
        }
        valid &= r.valid;
        nested.push(r);
    }
    Res::with(valid, nested, inst, loc, schema, || format!("value at {} does not match schema", at(loc)))
}

fn subschemas(v: &Value, inst: &Value, loc: &[String]) -> Vec<Res> {
    v.as_array()
        .map(|a| a.iter().map(|s| validate(s, inst, loc, Parent::None)).collect())
        .unwrap_or_default()
}

fn format_ok(fmt: &str, s: &str) -> bool {
    match fmt {
        "uri" => {
            // RFC 3986 URI: scheme ":" hier-part (no whitespace/control chars)
            if s.is_empty() || s.bytes().any(|b| b <= 0x20 || b == 0x7f) {
                return false;
            }
            let Some((scheme, _rest)) = s.split_once(':') else {
                return false;
            };
            let mut bytes = scheme.bytes();
            bytes.next().is_some_and(|b| b.is_ascii_alphabetic())
                && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        }
        "email" => {
            if s.is_empty() || s.bytes().any(|b| b <= 0x20 || b == 0x7f) {
                return false;
            }
            let Some((local, domain)) = s.split_once('@') else {
                return false;
            };
            !local.is_empty() && !domain.is_empty() && !domain.contains('@') && format_ok("hostname", domain)
        }
        "hostname" => {
            if s.is_empty() || s.len() > 253 {
                return false;
            }
            s.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        }
        _ => true,
    }
}

/// One keyword's `validate`; `None` where json_schemer returns nil.
#[allow(clippy::too_many_arguments)]
fn keyword(
    k: &str,
    v: &Value,
    parent_schema: &Value,
    inst: &Value,
    loc: &[String],
    if_result: Option<bool>,
    properties_keys: Option<&[String]>,
) -> Option<Res> {
    let l = || at(loc);
    Some(match k {
        "allOf" => {
            let n = subschemas(v, inst, loc);
            let ok = n.iter().all(|r| r.valid);
            Res::with(ok, n, inst, loc, parent_schema, || format!("value at {} does not match all `allOf` schemas", l()))
        }
        "anyOf" => {
            let n = subschemas(v, inst, loc);
            let ok = n.iter().any(|r| r.valid);
            Res::with(ok, n, inst, loc, parent_schema, || format!("value at {} does not match any `anyOf` schemas", l()))
        }
        "oneOf" => {
            let n = subschemas(v, inst, loc);
            let count = n.iter().filter(|r| r.valid).count();
            let mut r = Res::with(count == 1, n, inst, loc, parent_schema, || {
                format!("value at {} does not match exactly one `oneOf` schema", l())
            });
            r.ignore_nested = count > 1;
            r
        }
        "not" => {
            let s = validate(v, inst, loc, Parent::None);
            Res::with(!s.valid, s.nested, inst, loc, parent_schema, || format!("value at {} matches `not` schema", l()))
        }
        "if" => {
            let s = validate(v, inst, loc, Parent::None);
            let mut r = Res::with(true, s.nested, inst, loc, parent_schema, String::new);
            r.annotation = Annotation::Bool(s.valid);
            r
        }
        "then" | "else" => {
            let want = k == "then";
            if if_result? != want {
                return None;
            }
            let s = validate(v, inst, loc, Parent::None);
            Res::with(s.valid, s.nested, inst, loc, parent_schema, || {
                format!("value at {} does not match conditional `{k}` schema", l())
            })
        }
        "items" => {
            let Value::Array(a) = inst else { return Some(Res::ok()) };
            let n: Vec<Res> = a
                .iter()
                .enumerate()
                .map(|(i, item)| validate(v, item, &join(loc, &i.to_string()), Parent::None))
                .collect();
            let ok = n.iter().all(|r| r.valid);
            Res::with(ok, n, inst, loc, parent_schema, || format!("array items at {} do not match `items` schema", l()))
        }
        "contains" => {
            let Value::Array(a) = inst else { return Some(Res::ok()) };
            let ok = a
                .iter()
                .enumerate()
                .any(|(i, item)| validate(v, item, &join(loc, &i.to_string()), Parent::None).valid);
            let mut r = Res::new(ok, inst, loc, parent_schema, || {
                format!("array at {} does not contain enough items that match `contains` schema", l())
            });
            r.ignore_nested = true;
            r
        }
        "properties" => {
            let Value::Object(o) = inst else { return Some(Res::ok()) };
            let mut keys = Vec::new();
            let mut n = Vec::new();
            for (p, s) in v.as_object().into_iter().flatten() {
                if let Some(x) = o.get(p) {
                    keys.push(p.clone());
                    n.push(validate(s, x, &join(loc, p), Parent::None));
                }
            }
            let ok = n.iter().all(|r| r.valid);
            let mut r = Res::with(ok, n, inst, loc, parent_schema, || {
                format!("object properties at {} do not match corresponding `properties` schemas", l())
            });
            r.annotation = Annotation::Keys(keys);
            r
        }
        "additionalProperties" => {
            let Value::Object(o) = inst else { return Some(Res::ok()) };
            let seen = properties_keys.unwrap_or(&[]);
            let n: Vec<Res> = o
                .iter()
                .filter(|(key, _)| !seen.contains(key))
                .map(|(key, x)| validate(v, x, &join(loc, key), Parent::AdditionalProperties))
                .collect();
            let ok = n.iter().all(|r| r.valid);
            Res::with(ok, n, inst, loc, parent_schema, || {
                format!("object properties at {} do not match `additionalProperties` schema", l())
            })
        }
        "type" => match v {
            Value::String(t) => Res::new(type_ok(t, inst), inst, loc, parent_schema, || match t.as_str() {
                "null" => format!("value at {} is not null", l()),
                "boolean" => format!("value at {} is not a boolean", l()),
                "number" => format!("value at {} is not a number", l()),
                "integer" => format!("value at {} is not an integer", l()),
                "string" => format!("value at {} is not a string", l()),
                "array" => format!("value at {} is not an array", l()),
                "object" => format!("value at {} is not an object", l()),
                _ => format!("value at {} is not one of the types: {t}", l()),
            }),
            Value::Array(ts) => {
                let ok = ts.iter().any(|t| t.as_str().is_none_or(|t| type_ok(t, inst)));
                Res::new(ok, inst, loc, parent_schema, || format!("value at {} is not one of the types: {}", l(), ruby_s(v)))
            }
            _ => return None,
        },
        "enum" => {
            let ok = match v {
                Value::Array(a) => a.iter().any(|x| ruby_eq(x, inst)),
                Value::Null | Value::Bool(false) => true,
                _ => return None,
            };
            Res::new(ok, inst, loc, parent_schema, || format!("value at {} is not one of: {}", l(), ruby_s(v)))
        }
        "const" => Res::new(ruby_eq(v, inst), inst, loc, parent_schema, || format!("value at {} is not: {}", l(), ruby_s(v))),
        "maxLength" | "minLength" => {
            let max = k == "maxLength";
            let n = v.as_u64()? as usize;
            let ok = inst.as_str().is_none_or(|s| if max { s.chars().count() <= n } else { s.chars().count() >= n });
            Res::new(ok, inst, loc, parent_schema, || {
                format!("string length at {} is {} than: {}", l(), if max { "greater" } else { "less" }, ruby_s(v))
            })
        }
        "maxItems" | "minItems" => {
            let max = k == "maxItems";
            let n = v.as_u64()? as usize;
            let ok = inst.as_array().is_none_or(|a| if max { a.len() <= n } else { a.len() >= n });
            Res::new(ok, inst, loc, parent_schema, || {
                format!("array size at {} is {} than: {}", l(), if max { "greater" } else { "less" }, ruby_s(v))
            })
        }
        "pattern" => {
            let pat = v.as_str()?;
            let ok = inst
                .as_str()
                .is_none_or(|s| regex::Regex::new(pat).map(|re| re.is_match(s)).unwrap_or(false));
            Res::new(ok, inst, loc, parent_schema, || {
                format!("string at {} does not match pattern: {}", l(), ruby_s(v))
            })
        }
        "format" => {
            let fmt = v.as_str()?;
            let ok = inst.as_str().is_none_or(|s| format_ok(fmt, s));
            Res::new(ok, inst, loc, parent_schema, || {
                format!("value at {} does not match format: {}", l(), ruby_s(v))
            })
        }
        "required" => {
            let Value::Object(o) = inst else { return Some(Res::ok()) };
            let missing: Vec<&str> = v
                .as_array()?
                .iter()
                .filter_map(Value::as_str)
                .filter(|k| !o.contains_key(*k))
                .collect();
            let mut r = Res::new(missing.is_empty(), inst, loc, parent_schema, || {
                format!("object at {} is missing required properties: {}", l(), missing.join(", "))
            });
            if !r.valid {
                r.details = json!({ "missing_keys": missing });
            }
            r
        }
        // annotations (`description`, `errorMessage`, ...) never fail
        _ => Res::ok(),
    })
}

fn type_ok(t: &str, inst: &Value) -> bool {
    match t {
        "null" => inst.is_null(),
        "boolean" => inst.is_boolean(),
        "number" => inst.is_number(),
        "integer" => inst.as_f64().is_some_and(|f| f.fract() == 0.0),
        "string" => inst.is_string(),
        "array" => inst.is_array(),
        "object" => inst.is_object(),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `corpus.json`: instances and the errors json_schemer gave them,
    /// from `rust/scripts/lti-reg-writes/schema_corpus.rb`.
    #[test]
    fn matches_json_schemer() {
        let corpus: Vec<Value> = serde_json::from_str(include_str!("schema_corpus.json")).expect("corpus");
        let mut bad = 0;
        for case in &corpus {
            let which = match case["schema"].as_str().unwrap() {
                "lti_configuration" => Schema::LtiConfiguration,
                "internal" => Schema::InternalLtiConfiguration,
                _ => Schema::Overlay,
            };
            let got = which.validation_errors(&case["instance"], case["allow_nil"].as_bool().unwrap());
            let want: Vec<String> = serde_json::from_value(case["errors"].clone()).unwrap();
            if got != want {
                bad += 1;
                eprintln!("{}: got {got:?}\nwant {want:?}", case["name"]);
            }
        }
        assert_eq!(bad, 0);
    }
}
