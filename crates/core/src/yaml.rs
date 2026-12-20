//! Ruby YAML (Psych 5.3 / libyaml 0.2) codec for Canvas LMS serialized columns.
//!
//! Covers the subset of YAML Psych reads and writes for ActiveRecord `serialize`
//! columns (`Account#settings`, `Course#settings`, `GradingStandard#data`,
//! `User#preferences`, etc.): nil, booleans, integers, floats, `BigDecimal`,
//! strings (with Psych's quoting and libyaml's formatting), binary strings,
//! symbols, `Date`, `Time`, `DateTime`, arrays, hashes,
//! `!ruby/hash:ActiveSupport::HashWithIndifferentAccess`, and `!ruby/object:*`
//! ivar mappings. libyaml events preserve explicit tags and scalar styles.

mod job;
pub use job::decode_job;

use base64::Engine as _;
use std::collections::HashMap;
use std::fmt::Write as _;

/// A calendar date (`YYYY-MM-DD`), corresponding to Ruby's `Date`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Date {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

/// A timestamp with nanosecond precision and timezone, corresponding to Ruby's
/// `Time` (or `DateTime` when wrapped in [`Value::DateTime`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Time {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub min: u8,
    pub sec: u8,
    pub nsec: u32,
    /// `true` for UTC (`Z`), `false` for a fixed offset (`+HH:MM` / `-HH:MM`).
    pub utc: bool,
    /// Offset from UTC in seconds (0 when `utc` is `true`).
    pub utc_offset: i32,
}

/// A Ruby Integer outside the `i64` range, kept as its canonical decimal
/// digits so YAML and `Value::encode_json` stay exact. The in-memory
/// serde_json view is exact up to `u64::MAX`, an `f64` beyond. serde_json's
/// `arbitrary_precision` would keep every digit, but the feature unifies
/// across the workspace and makes every `serde_json::Number` serialize as a
/// private map through other serializers (minijinja templates).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BigInt(String);

impl BigInt {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn as_f64(&self) -> Option<f64> {
        self.0.parse::<f64>().ok().filter(|x| x.is_finite())
    }

    pub fn number(&self) -> serde_json::Number {
        match self.0.parse::<u64>() {
            Ok(n) => n.into(),
            Err(_) => {
                let x: f64 = self.0.parse().unwrap_or(0.0);
                serde_json::Number::from_f64(x.clamp(f64::MIN, f64::MAX)).expect("finite")
            }
        }
    }
}

impl std::fmt::Display for BigInt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A typed Ruby value as represented in Psych YAML.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Nil,
    Bool(bool),
    Int(i64),
    /// Ruby Integer outside the signed database bigint range.
    BigInt(BigInt),
    Float(f64),
    /// Ruby `BigDecimal` stored as its Psych `_dump` string (e.g. `"9:0.9e0"`).
    BigDecimal(String),
    Str(String),
    /// Ruby ASCII-8BIT non-ASCII string (`!binary`).
    Binary(Vec<u8>),
    Symbol(String),
    Date(Date),
    Time(Time),
    DateTime(Time),
    Array(Vec<Value>),
    Hash(Vec<(Value, Value)>),
    /// `!ruby/hash:ActiveSupport::HashWithIndifferentAccess`
    HashWithIndifferentAccess(Vec<(Value, Value)>),
    /// `!ruby/object:<Class>` with an instance-variable mapping.
    Object {
        class: String,
        ivars: Vec<(Value, Value)>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Raised(&'static str, String),
    Syntax(String),
    Unsupported(String),
    InvalidScalar(String),
    /// A tag naming a class Canvas's `SafeYAML` doesn't permit:
    /// `Psych::DisallowedClass`, "Tried to load unspecified class: <name>".
    Disallowed(String),
}

impl Error {
    pub fn ruby_class(&self) -> &'static str {
        match self {
            Error::Raised(class, _) => class,
            Error::Disallowed(_) => "Psych::DisallowedClass",
            Error::Syntax(_) => "Psych::SyntaxError",
            Error::InvalidScalar(_) => "TypeError",
            Error::Unsupported(_) => "ArgumentError",
        }
    }

    /// The `ErrorReport` message Rails records.
    pub fn ruby_message(&self) -> String {
        match self {
            Error::Disallowed(class) => format!("Tried to load unspecified class: {class}"),
            Error::Raised(_, message) | Error::Syntax(message) => message.clone(),
            e => e.to_string(),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Raised(class, message) => write!(f, "{class}: {message}"),
            Error::Syntax(s) => write!(f, "YAML syntax error: {s}"),
            Error::Unsupported(s) => write!(f, "unsupported YAML construct: {s}"),
            Error::InvalidScalar(s) => write!(f, "invalid YAML scalar: {s}"),
            Error::Disallowed(c) => write!(f, "Tried to load unspecified class: {c}"),
        }
    }
}

impl std::error::Error for Error {}

impl Value {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(n) => Some(*n),
            _ => None,
        }
    }

    /// Ruby Integer subtraction, including results outside the i64 range.
    pub fn integer_minus(&self, rhs: i64) -> Option<Value> {
        use num_bigint_dig::BigInt as Integer;
        let lhs = match self {
            Value::Int(n) => {
                if let Some(result) = n.checked_sub(rhs) {
                    return Some(Value::Int(result));
                }
                Integer::from(*n)
            }
            Value::BigInt(n) => Integer::parse_bytes(n.as_str().as_bytes(), 10)?,
            _ => return None,
        };
        let digits = (lhs - rhs).to_string();
        Some(match digits.parse() {
            Ok(n) => Value::Int(n),
            Err(_) => Value::BigInt(BigInt(digits)),
        })
    }

    /// Numeric value as `f64`, accepting `Int`, `BigInt`, `Float`, and `BigDecimal`.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Int(n) => Some(*n as f64),
            Value::BigInt(n) => n.as_f64(),
            Value::Float(x) => Some(*x),
            Value::BigDecimal(s) => parse_bigdecimal(s).ok(),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Array(a) => Some(a),
            _ => None,
        }
    }

    pub fn as_hash(&self) -> Option<&[(Value, Value)]> {
        match self {
            Value::Hash(entries) | Value::HashWithIndifferentAccess(entries) => Some(entries),
            _ => None,
        }
    }

    /// Look up a key by string or symbol name in a `Hash` or `HashWithIndifferentAccess`.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.as_hash()?.iter().find_map(|(k, v)| match k {
            Value::Str(s) | Value::Symbol(s) if s == key => Some(v),
            _ => None,
        })
    }
}

/// Parse a Ruby `BigDecimal#_dump` payload (e.g. `"9:0.9e0"`, `"18:-0.12345e2"`, `"9:0.0"`)
/// into an `f64`, validating its format strictly.
pub fn parse_bigdecimal(dump: &str) -> Result<f64, Error> {
    let (prec, body) = dump
        .split_once(':')
        .ok_or_else(|| Error::InvalidScalar(format!("BigDecimal missing ':' in {dump:?}")))?;
    if prec.is_empty() || !prec.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::InvalidScalar(format!(
            "BigDecimal invalid precision in {dump:?}"
        )));
    }
    match body {
        "Infinity" => return Ok(f64::INFINITY),
        "-Infinity" => return Ok(f64::NEG_INFINITY),
        "NaN" => return Ok(f64::NAN),
        _ => {}
    }
    let rest = body.strip_prefix('-').unwrap_or(body);
    let (mantissa, exp_part) = match rest.split_once('e') {
        Some((m, e)) => (m, Some(e)),
        None => (rest, None),
    };
    let (whole, frac) = mantissa
        .split_once('.')
        .ok_or_else(|| Error::InvalidScalar(format!("BigDecimal invalid mantissa in {dump:?}")))?;
    if whole != "0" || frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::InvalidScalar(format!(
            "BigDecimal invalid mantissa in {dump:?}"
        )));
    }
    if let Some(exp) = exp_part {
        let exp_digits = exp
            .strip_prefix('-')
            .or_else(|| exp.strip_prefix('+'))
            .unwrap_or(exp);
        if exp_digits.is_empty() || !exp_digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Error::InvalidScalar(format!(
                "BigDecimal invalid exponent in {dump:?}"
            )));
        }
    }
    body.parse::<f64>()
        .map_err(|_| Error::InvalidScalar(format!("BigDecimal float parse failed for {dump:?}")))
}

/// Decode a Psych YAML document into a [`Value`].
pub fn decode(yaml: &str) -> Result<Value, Error> {
    let input = psych_input(yaml);
    Parser::new(&input).parse_document()
}

fn psych_input(yaml: &str) -> std::borrow::Cow<'_, str> {
    // Psych counts the BOM towards the column of a document marker.
    match yaml.strip_prefix('\u{feff}') {
        Some(rest) => format!(" {rest}").into(),
        None => yaml.into(),
    }
}

/// Encode a [`Value`] to Psych 5.3 / libyaml 0.2 YAML bytes.
pub fn encode(value: &Value) -> String {
    encode_ruby(&value.clone().into())
}

/// Encode a [`Value`] to Psych 5.3 / libyaml 0.2 YAML bytes without line
/// wrapping (`to_yaml(line_width: -1)`).
pub fn encode_unwrapped(value: &Value) -> String {
    encode_ruby_unwrapped(&value.clone().into())
}

/// Encode a [`RubyValue`] without line wrapping (`to_yaml(line_width: -1)`).
pub fn encode_ruby_unwrapped(value: &RubyValue) -> String {
    let mut emitter = Emitter::with_width(usize::MAX);
    emitter.emit_ruby_document(value);
    emitter.out
}

/// Extended Ruby value tree for Psych 5.3 YAML serialization of Ruby objects
/// (such as `delayed_jobs.handler` payloads: `!ruby/struct:*`,
/// `!ruby/ActiveRecord:*`, `!ruby/class`, `!ruby/module`, anchors/aliases, and
/// complex mapping keys used by `Set` of hashes in `Delayed::Batch`).
///
/// Separate from [`Value`] so existing exhaustive matches on [`Value`] keep
/// compiling unchanged.
#[derive(Clone, Debug, PartialEq)]
pub enum RubyValue {
    Nil,
    /// Positive Ruby Integer that need not fit a database bigint.
    UInt(u64),
    Bool(bool),
    Int(i64),
    /// Ruby Integer outside the signed database bigint range.
    BigInt(BigInt),
    Float(f64),
    BigDecimal(String),
    Str(String),
    Binary(Vec<u8>),
    Symbol(String),
    Date(Date),
    Time(Time),
    DateTime(Time),
    Array(Vec<RubyValue>),
    Hash(Vec<(RubyValue, RubyValue)>),
    HashWithIndifferentAccess(Vec<(RubyValue, RubyValue)>),
    /// `!ruby/object:<Class>` with an instance-variable mapping.
    Object {
        class: String,
        ivars: Vec<(RubyValue, RubyValue)>,
    },
    /// `!ruby/struct:<Class>` with struct members (and any trailing ivars).
    Struct {
        class: String,
        fields: Vec<(RubyValue, RubyValue)>,
    },
    /// `!ruby/ActiveRecord:<Class> <id>`
    ActiveRecord {
        class: String,
        id: i64,
    },
    /// `!ruby/ActiveRecord:<Class> <key>` for a string primary key (`BrandConfig#md5`)
    ActiveRecordKey {
        class: String,
        key: String,
    },
    /// `!ruby/class '<Name>'`
    Class(String),
    /// `!ruby/module '<Name>'`
    Module(String),
    /// `&<id> <inner>` (Psych object-identity anchor)
    Anchor(u32, Box<RubyValue>),
    /// `*<id>` (Psych alias to an earlier anchor)
    Alias(u32),
}

impl From<Value> for RubyValue {
    fn from(v: Value) -> Self {
        match v {
            Value::Nil => RubyValue::Nil,
            Value::Bool(b) => RubyValue::Bool(b),
            Value::Int(n) => RubyValue::Int(n),
            Value::BigInt(n) => RubyValue::BigInt(n),
            Value::Float(x) => RubyValue::Float(x),
            Value::BigDecimal(s) => RubyValue::BigDecimal(s),
            Value::Str(s) => RubyValue::Str(s),
            Value::Binary(b) => RubyValue::Binary(b),
            Value::Symbol(s) => RubyValue::Symbol(s),
            Value::Date(d) => RubyValue::Date(d),
            Value::Time(t) => RubyValue::Time(t),
            Value::DateTime(t) => RubyValue::DateTime(t),
            Value::Array(items) => RubyValue::Array(items.into_iter().map(Into::into).collect()),
            Value::Hash(entries) => {
                RubyValue::Hash(entries.into_iter().map(|(k, v)| (k.into(), v.into())).collect())
            }
            Value::HashWithIndifferentAccess(entries) => RubyValue::HashWithIndifferentAccess(
                entries.into_iter().map(|(k, v)| (k.into(), v.into())).collect(),
            ),
            Value::Object { class, ivars } if class == "Class" && !ivars.is_empty() => {
                RubyValue::Class(ivars[0].1.as_str().unwrap_or_default().into())
            }
            Value::Object { class, ivars } => RubyValue::Object {
                class,
                ivars: ivars.into_iter().map(|(k, v)| (k.into(), v.into())).collect(),
            },
        }
    }
}

/// Decode for rewriting a serialized column. Unlike the plain value API,
/// preserve shared object identity so that Psych can recover aliases.
pub fn decode_ruby(yaml: &str) -> Result<RubyValue, Error> {
    let input = psych_input(yaml);
    let mut parser = Parser::new(&input);
    parser.rewriting = true;
    let mut root = RubyValue::from(parser.parse_document()?);
    // Psych assigns numeric IDs on first *use*, not in declaration order.
    // Resolve descendants before wrapping a parent in an anchor.
    let mut references = Vec::new();
    let mut ids = HashMap::new();
    for (source, alias) in parser.aliases {
        let next = ids.len() as u32 + 1;
        let id = *ids.entry(source).or_insert(next);
        references.push((alias, id, false));
    }
    references.extend(ids.into_iter().map(|(path, id)| (path, id, true)));
    references.sort_by_key(|(path, _, _)| std::cmp::Reverse(path.len()));
    for (path, id, declaration) in references {
        let mut node = &mut root;
        for index in path {
            node = match node {
                RubyValue::Array(items) => items.get_mut(index),
                RubyValue::Hash(entries) | RubyValue::HashWithIndifferentAccess(entries)
                | RubyValue::Object { ivars: entries, .. } => entries.get_mut(index / 2)
                    .map(|(key, value)| if index % 2 == 0 { key } else { value }),
                _ => None,
            }.ok_or_else(|| Error::Unsupported("alias removed during YAML normalization".into()))?;
        }
        *node = if declaration {
            RubyValue::Anchor(id, Box::new(std::mem::replace(node, RubyValue::Nil)))
        } else {
            RubyValue::Alias(id)
        };
    }
    Ok(root)
}

/// Encode a [`RubyValue`] to Psych 5.3 / libyaml 0.2 YAML bytes.
pub fn encode_ruby(value: &RubyValue) -> String {
    let mut emitter = Emitter::new();
    emitter.emit_ruby_document(value);
    emitter.out
}

// ============================================================================
// Decoder
// ============================================================================

struct Parser<'a> {
    events: libyaml_safer::Parser<&'a [u8]>,
    rewriting: bool,
    anchors: HashMap<String, (Value, Vec<usize>)>,
    path: Vec<usize>,
    aliases: Vec<(Vec<usize>, Vec<usize>)>,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Self {
        let mut events = libyaml_safer::Parser::new();
        events.set_input(src.as_bytes());
        Self { events, rewriting: false, anchors: HashMap::new(), path: Vec::new(), aliases: Vec::new() }
    }

    fn event(&mut self) -> Result<libyaml_safer::EventData, Error> {
        self.events.parse().map(|e| e.data).map_err(|e| {
            let mark = e.problem_mark().unwrap_or_default();
            let context = e.context().map(|c| format!(" {c}")).unwrap_or_default();
            Error::Syntax(format!("(<unknown>): {}{context} at line {} column {}",
                e.problem(), mark.line + 1, mark.column + 1))
        })
    }

    fn parse_document(&mut self) -> Result<Value, Error> {
        use libyaml_safer::EventData::*;
        self.event()?; // StreamStart
        if matches!(self.event()?, StreamEnd) {
            return Ok(Value::Nil);
        }
        let first = self.event()?;
        let value = self.node(first, 0)?;
        self.event()?; // DocumentEnd; Psych.load stops after the first document.
        Ok(value)
    }

    fn node(&mut self, event: libyaml_safer::EventData, depth: usize) -> Result<Value, Error> {
        use libyaml_safer::EventData::*;
        if depth > 256 {
            return Err(Error::Raised("SystemStackError", "stack level too deep".into()));
        }
        let (anchor, value) = match event {
            Alias { anchor } => {
                let (value, source) = self.anchors.get(&anchor).ok_or_else(||
                    Error::Raised("Psych::AnchorNotDefined", format!("An alias referenced an unknown anchor: {anchor}")))?;
                if self.rewriting {
                    self.aliases.push((source.clone(), self.path.clone()));
                }
                return Ok(value.clone());
            }
            Scalar { anchor, tag, value, quoted_implicit, .. } =>
                (anchor, self.apply_tag_scalar(tag.as_deref(), &value, quoted_implicit)?),
            SequenceStart { anchor, tag, .. } => {
                let mut items = Vec::new();
                loop {
                    let item = self.event()?;
                    if matches!(item, SequenceEnd) { break; }
                    self.path.push(items.len());
                    items.push(self.node(item, depth + 1)?);
                    self.path.pop();
                }
                let value = match tag.as_deref() {
                    Some("!omap" | "tag:yaml.org,2002:omap") => {
                        let mut entries = Vec::new();
                        for item in items {
                            if let Value::Hash(pairs) = item {
                                for (k, v) in pairs { insert_entry(&mut entries, k, v); }
                            }
                        }
                        Value::Hash(entries)
                    }
                    Some(t) if t.starts_with("!ruby/array:") || t.starts_with("!seq:") =>
                        return Err(Error::Disallowed(t.split_once(':').unwrap().1.into())),
                    _ => Value::Array(items),
                };
                (anchor, value)
            }
            MappingStart { anchor, tag, .. } => {
                let mut entries = Vec::new();
                let mut str_index: HashMap<String, usize> = HashMap::new();
                loop {
                    let key = self.event()?;
                    if matches!(key, MappingEnd) { break; }
                    let literal = matches!(&key, Scalar { tag: Some(t), .. } if t == libyaml_safer::STR_TAG);
                    self.path.push(2 * entries.len());
                    let key = self.node(key, depth + 1)?;
                    self.path.pop();
                    let before = self.aliases.len();
                    self.path.push(2 * entries.len() + 1);
                    let val = self.event()?;
                    let val = self.node(val, depth + 1)?;
                    self.path.pop();
                    // The merge directive itself disappears from the hash.
                    if !literal && matches!(&key, Value::Str(key) if key == "<<") && val.as_hash().is_some() {
                        self.aliases.truncate(before);
                    }
                    if literal {
                        set_entry_indexed(&mut entries, &mut str_index, key, val);
                    } else {
                        insert_entry_indexed(&mut entries, &mut str_index, key, val);
                    }
                }
                (anchor, self.apply_tag_map(tag.as_deref(), entries)?)
            }
            _ => return Err(Error::Syntax("expected a YAML node".into())),
        };
        if let Some(name) = anchor {
            self.anchors.insert(name, (value.clone(), self.path.clone()));
        }
        Ok(value)
    }

    fn apply_tag_scalar(&self, tag: Option<&str>, raw: &str, quoted: bool) -> Result<Value, Error> {
        match tag {
            None => {
                if quoted {
                    Ok(Value::Str(raw.to_string()))
                } else {
                    tokenize_scalar(raw)
                }
            }
            Some("!") if raw.is_empty() => Ok(Value::Nil),
            Some("!") | Some("!ruby/string") | Some("!str") | Some("!!str") | Some("tag:yaml.org,2002:str") => Ok(Value::Str(raw.to_string())),
            Some("!ruby/string:ActiveSupport::SafeBuffer") => Ok(Value::Str(raw.into())),
            Some("!ruby/class" | "!ruby/module") => {
                if !PERMITTED_OBJECTS.contains(&raw) && !matches!(raw, "String" | "Array" | "Hash" | "Symbol" | "Time" | "Date" | "DateTime" | "BigDecimal") {
                    return Err(Error::Disallowed(raw.into()));
                }
                Ok(Value::Object { class: "Class".into(), ivars: vec![(Value::Str("name".into()), Value::Str(raw.into()))] })
            }
            Some("!ruby/range") => Err(Error::Disallowed("Range".into())),
            Some("!ruby/object:Complex") => Err(Error::Disallowed("Complex".into())),
            Some("!ruby/object:Rational") => Err(Error::Disallowed("Rational".into())),
            Some("!float" | "tag:yaml.org,2002:float") => match tokenize_scalar(raw)? {
                Value::Int(n) => Ok(Value::Float(n as f64)),
                Value::Float(n) => Ok(Value::Float(n)),
                _ => raw.parse().map(Value::Float).map_err(|_| Error::Raised("ArgumentError", format!("invalid value for Float(): {raw:?}"))),
            },
            Some("!ruby/symbol") | Some("!ruby/sym") => Ok(Value::Symbol(raw.to_string())),
            Some("!ruby/object:BigDecimal") => {
                parse_bigdecimal(raw).map_err(|_| Error::Raised("TypeError", "load failed: invalid character in the marshaled string".into()))?;
                Ok(Value::BigDecimal(raw.to_string()))
            }
            Some("!ruby/object:DateTime") => {
                let t = parse_time(raw).ok_or_else(|| {
                    Error::Raised("NoMethodError", "undefined method 'captures' for nil".into())
                })?;
                Ok(Value::DateTime(t))
            }
            Some("!binary") | Some("tag:yaml.org,2002:binary") => {
                // Ruby unpack("m") skips non-alphabet bytes, accepts omitted
                // padding and ignores a dangling group of six bits.
                use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
                let mut cleaned: Vec<_> = raw.bytes().take_while(|&c| c != b'=')
                    .filter(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/')).collect();
                if cleaned.len() % 4 == 1 { cleaned.pop(); }
                let engine = GeneralPurpose::new(&base64::alphabet::STANDARD, GeneralPurposeConfig::new()
                    .with_decode_padding_mode(DecodePaddingMode::Indifferent)
                    .with_decode_allow_trailing_bits(true));
                let decoded = engine.decode(cleaned).map_err(|e| Error::InvalidScalar(e.to_string()))?;
                if decoded.is_ascii() {
                    // Psych only emits !binary for non-ASCII byte strings.
                    Ok(Value::Str(String::from_utf8(decoded).expect("ASCII")))
                } else {
                    Ok(Value::Binary(decoded))
                }
            }
            Some("!ruby/regexp") => Err(Error::Disallowed("Regexp".into())),
            Some(t) if t.starts_with("!ruby/string:") => Err(Error::Disallowed(t[13..].into())),
            Some(_) => tokenize_scalar(raw),
        }
    }

    fn apply_tag_map(
        &self,
        tag: Option<&str>,
        entries: Vec<(Value, Value)>,
    ) -> Result<Value, Error> {
        match tag {
            None | Some("!!map") | Some("!ruby/hash:Hash") => Ok(Value::Hash(entries)),
            // `WeakParametersOverride` in ~safe_yaml.rb
            Some("!ruby/hash:ActiveSupport::HashWithIndifferentAccess")
            | Some("!ruby/hash:WeakParameters") => {
                Ok(Value::HashWithIndifferentAccess(entries))
            }
            Some("!ruby/range") => Err(Error::Disallowed("Range".into())),
            Some(t) if t == "!ruby/struct" || t.starts_with("!ruby/struct:") => {
                Err(Error::Disallowed(
                    t.strip_prefix("!ruby/struct:").unwrap_or("Struct").into(),
                ))
            }
            Some(t) if t.starts_with("!ruby/object:") => {
                let class = t["!ruby/object:".len()..].to_string();
                if class.is_empty() {
                    return Err(Error::Unsupported("empty !ruby/object class".into()));
                }
                if !PERMITTED_OBJECTS.contains(&class.as_str()) {
                    return Err(Error::Disallowed(class));
                }
                let mut ivars = entries;
                if class == "ActiveSupport::TimeWithZone" {
                    complete_zone_time(&mut ivars)?;
                }
                Ok(Value::Object { class, ivars })
            }
            Some("!ruby/exception:StandardError") => {
                let mut ivars = entries;
                if !ivars.iter().any(|(k, _)| k.as_str() == Some("backtrace")) {
                    ivars.push((Value::Str("backtrace".into()), Value::Nil));
                }
                Ok(Value::Object { class: "StandardError".into(), ivars })
            }
            Some(t) if t.starts_with("!ruby/hash:") || t.starts_with("!ruby/exception:") =>
                Err(Error::Disallowed(t.split_once(':').unwrap().1.into())),
            _ => Ok(Value::Hash(entries)),
        }
    }
}

/// TimeWithZone#init_with may receive just one of UTC and wall time.
/// Psych writes both clocks as UTC-tagged scalars, even for a local zone.
fn complete_zone_time(fields: &mut Vec<(Value, Value)>) -> Result<(), Error> {
    use chrono::{DateTime, Datelike, NaiveDate, Timelike, Utc};
    let field = |name: &str| fields.iter().find(|(key, _)| key.as_str() == Some(name)).map(|(_, v)| v);
    let time = |name| match field(name) {
        Some(Value::Time(t)) => Some(*t),
        _ => None,
    };
    let (utc, local) = (time("utc"), time("time"));
    if utc.is_some() && local.is_some() {
        return Ok(());
    }
    let missing = |method| Error::Raised("NoMethodError", format!("undefined method '{method}' for nil"));
    let t = utc.or(local).ok_or_else(|| missing("utc?"))?;
    let Some(Value::Object { ivars, .. }) = field("zone") else {
        return Err(missing(if utc.is_some() { "period_for_utc" } else { "utc?" }));
    };
    let name = ivars.iter().find(|(key, _)| key.as_str() == Some("name"))
        .and_then(|(_, v)| v.as_str()).unwrap_or("nil");
    let iana = crate::timezone::tzinfo_name(name);
    let zone = crate::timezone::load_tz_cached(iana).ok_or_else(||
        Error::Raised("TZInfo::InvalidTimezoneIdentifier", format!("Invalid identifier: {name}")))?;
    let invalid = || Error::Raised("ArgumentError", "invalid date".into());
    let stamp = NaiveDate::from_ymd_opt(t.year, t.month.into(), t.day.into())
        .and_then(|day| day.and_hms_nano_opt(t.hour.into(), t.min.into(), t.sec.into(), t.nsec))
        .ok_or_else(invalid)?.and_utc().timestamp() - i64::from(t.utc_offset);
    let instant = if utc.is_some() { stamp } else { zone.local_to_utc_secs(stamp) };
    let wall = instant + i64::from(zone.offset_at_utc(instant));
    let clock = |seconds| {
        let dt = DateTime::<Utc>::from_timestamp(seconds, t.nsec).ok_or_else(invalid)?;
        Ok::<_, Error>(Value::Time(Time {
            year: dt.year(), month: dt.month() as u8, day: dt.day() as u8,
            hour: dt.hour() as u8, min: dt.minute() as u8, sec: dt.second() as u8,
            nsec: t.nsec, utc: true, utc_offset: 0,
        }))
    };
    *fields = vec![
        (Value::Str("utc".into()), clock(instant)?),
        (Value::Str("zone".into()), Value::Object {
            class: "ActiveSupport::TimeZone".into(),
            ivars: vec![(Value::Str("name".into()), Value::Str(iana.into()))],
        }),
        (Value::Str("time".into()), clock(wall)?),
    ];
    Ok(())
}

/// `!ruby/object:` classes in Canvas's `ADDITIONAL_ALLOWED_CLASSES`
/// (`config/initializers/~safe_yaml.rb`), the classes an ActiveRecord YAML
/// column loads. Any other class raises `Psych::DisallowedClass`.
const PERMITTED_OBJECTS: &[&str] = &[
    "Set",
    "ActiveSupport::TimeWithZone",
    "ActiveSupport::TimeZone",
    "Mime::Type",
    "Mime::NullType",
    "OpenObject",
    "OpenStruct",
    "URI::HTTP",
    "URI::HTTPS",
];

/// `hash[key] = val` as Psych's `revive_hash` does it: a repeated key keeps
/// its first position and takes the last value, and a `<<` key whose value is
/// a hash (or a list of hashes) merges them in.
fn insert_entry(entries: &mut Vec<(Value, Value)>, key: Value, val: Value) {
    if key == Value::Str("<<".into()) {
        let merged = match &val {
            Value::Hash(e) | Value::HashWithIndifferentAccess(e) => Some(e.clone()),
            // `val.reverse_each { |v| h.merge!(v) }`: earlier hashes win
            Value::Array(items) if items.iter().all(|i| i.as_hash().is_some()) => {
                let mut h = Vec::new();
                for i in items.iter().rev() {
                    for (k, v) in i.as_hash().unwrap() {
                        insert_entry(&mut h, k.clone(), v.clone());
                    }
                }
                Some(h)
            }
            _ => None,
        };
        if let Some(merged) = merged {
            for (k, v) in merged {
                insert_entry(entries, k, v);
            }
            return;
        }
    }
    set_entry(entries, key, val);
}

fn insert_entry_indexed(
    entries: &mut Vec<(Value, Value)>,
    str_index: &mut HashMap<String, usize>,
    key: Value,
    val: Value,
) {
    if key == Value::Str("<<".into()) {
        let merged = match &val {
            Value::Hash(e) | Value::HashWithIndifferentAccess(e) => Some(e.clone()),
            Value::Array(items) if items.iter().all(|i| i.as_hash().is_some()) => {
                let mut h = Vec::new();
                let mut idx = HashMap::new();
                for i in items.iter().rev() {
                    for (k, v) in i.as_hash().unwrap() {
                        insert_entry_indexed(&mut h, &mut idx, k.clone(), v.clone());
                    }
                }
                Some(h)
            }
            _ => None,
        };
        if let Some(merged) = merged {
            for (k, v) in merged {
                insert_entry_indexed(entries, str_index, k, v);
            }
            return;
        }
    }
    set_entry_indexed(entries, str_index, key, val);
}

fn set_entry_indexed(
    entries: &mut Vec<(Value, Value)>,
    str_index: &mut HashMap<String, usize>,
    key: Value,
    val: Value,
) {
    if let Value::Str(s) = &key {
        if let Some(&pos) = str_index.get(s) {
            entries[pos].1 = val;
        } else {
            let pos = entries.len();
            str_index.insert(s.clone(), pos);
            entries.push((key, val));
        }
    } else {
        set_entry(entries, key, val);
    }
}

fn set_entry(entries: &mut Vec<(Value, Value)>, key: Value, val: Value) {
    match entries.iter_mut().find(|(k, _)| *k == key) {
        Some(slot) => slot.1 = val,
        None => entries.push((key, val)),
    }
}

// ============================================================================
// Psych::ScalarScanner#tokenize
// ============================================================================

fn tokenize_scalar(s: &str) -> Result<Value, Error> {
    if s.is_empty() {
        return Ok(Value::Nil);
    }

    // Matches Psych::ScalarScanner#tokenize fast-path for strings/booleans/nulls
    if matches_scalar_string_prefix(s) || s.contains('\n') {
        if s.len() > 5 {
            return Ok(Value::Str(s.to_string()));
        }
        let first = s.as_bytes()[0].to_ascii_lowercase();
        if !matches!(first, b'y' | b't' | b'o' | b'n' | b'f' | b'~') {
            return Ok(Value::Str(s.to_string()));
        }
        if s == "~" || s.eq_ignore_ascii_case("null") {
            return Ok(Value::Nil);
        }
        if s.eq_ignore_ascii_case("yes")
            || s.eq_ignore_ascii_case("true")
            || s.eq_ignore_ascii_case("on")
        {
            return Ok(Value::Bool(true));
        }
        if s.eq_ignore_ascii_case("no")
            || s.eq_ignore_ascii_case("false")
            || s.eq_ignore_ascii_case("off")
        {
            return Ok(Value::Bool(false));
        }
        return Ok(Value::Str(s.to_string()));
    }

    // Timestamp
    if let Some(t) = parse_time(s) {
        return Ok(Value::Time(t));
    }

    // Date (YYYY-MM-DD)
    if let Some(d) = parse_date(s) {
        return Ok(Value::Date(d));
    }

    // Special floats
    if s.eq_ignore_ascii_case(".inf") || s.eq_ignore_ascii_case("+.inf") {
        return Ok(Value::Float(f64::INFINITY));
    }
    if s.eq_ignore_ascii_case("-.inf") {
        return Ok(Value::Float(f64::NEG_INFINITY));
    }
    if s.eq_ignore_ascii_case(".nan") {
        return Ok(Value::Float(f64::NAN));
    }

    // Ruby Symbol (`:foo`, `:"foo"`, `:'foo'`)
    if let Some(rest) = s.strip_prefix(':')
        && !rest.is_empty()
    {
        if (rest.starts_with('"') && rest.ends_with('"') && rest.len() >= 2)
            || (rest.starts_with('\'') && rest.ends_with('\'') && rest.len() >= 2)
        {
            let inner = &rest[1..rest.len() - 1];
            return Ok(Value::Symbol(
                inner.strip_prefix(':').unwrap_or(inner).to_string(),
            ));
        }
        return Ok(Value::Symbol(rest.to_string()));
    }

    // Sexagesimal int/float
    if let Some(v) = parse_sexagesimal(s) {
        return Ok(v);
    }

    // Float
    if let Some(f) = parse_psych_float(s) {
        return Ok(Value::Float(f));
    }

    // Integer (legacy: allows underscores & commas)
    if let Some(n) = parse_psych_int(s) {
        return Ok(n);
    }

    Ok(Value::Str(s.to_string()))
}

/// Psych's regex: `%r{^[^\d.:-]?[[:alpha:]_\s!@#$%\^&*(){}<>|/\\~;=]+}`
fn matches_scalar_string_prefix(s: &str) -> bool {
    let is_alpha_or_punct = |c: char| -> bool {
        c.is_alphabetic()
            || c.is_whitespace()
            || matches!(
                c,
                '_' | '!'
                    | '@'
                    | '#'
                    | '$'
                    | '%'
                    | '^'
                    | '&'
                    | '*'
                    | '('
                    | ')'
                    | '{'
                    | '}'
                    | '<'
                    | '>'
                    | '|'
                    | '/'
                    | '\\'
                    | '~'
                    | ';'
                    | '='
            )
    };
    let mut chars = s.chars();
    let Some(c0) = chars.next() else {
        return false;
    };
    if is_alpha_or_punct(c0) {
        return true;
    }
    if !c0.is_ascii_digit() && !matches!(c0, '.' | ':' | '-')
        && let Some(c1) = chars.next()
        && is_alpha_or_punct(c1)
    {
        return true;
    }
    false
}

/// Returns true if `Psych::ScalarScanner#tokenize(s)` returns a `String` (as opposed to
/// nil/bool/int/float/symbol/date/time). Used by the encoder to match Psych's quoting.
fn scanner_returns_string(s: &str) -> bool {
    matches!(tokenize_scalar(s), Ok(Value::Str(_)))
}

fn parse_date(s: &str) -> Option<Date> {
    let mut parts = s.split('-');
    let y = parts.next()?;
    let m = parts.next()?;
    let d = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if y.len() != 4 || !y.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if !(1..=2).contains(&m.len()) || !m.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if !(1..=2).contains(&d.len()) || !d.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let year: i32 = y.parse().ok()?;
    let month: u8 = m.parse().ok()?;
    let day: u8 = d.parse().ok()?;
    if !valid_date(year, month, day) {
        return None;
    }
    Some(Date { year, month, day })
}

fn valid_date(year: i32, month: u8, day: u8) -> bool {
    if !(1..=12).contains(&month) || day == 0 {
        return false;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if leap {
                29
            } else {
                28
            }
        }
        _ => return false,
    };
    day <= max_day
}

fn parse_time(s: &str) -> Option<Time> {
    // ^-?\d{4}-\d{1,2}-\d{1,2}(?:[Tt]|\s+)\d{1,2}:\d\d:\d\d(?:\.\d*)?(?:\s*(?:Z|[-+]\d{1,2}:?(?:\d\d)?))?$
    let (neg_year, rest) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s),
    };
    let sep_idx = rest.find([' ', 'T', 't'])?;
    let date_part = &rest[..sep_idx];
    let mut time_part = &rest[sep_idx + 1..];
    while let Some(r) = time_part.strip_prefix(' ') {
        time_part = r;
    }

    let mut dparts = date_part.split('-');
    let ys = dparts.next()?;
    let ms = dparts.next()?;
    let ds = dparts.next()?;
    if dparts.next().is_some()
        || ys.len() != 4
        || !ys.bytes().all(|b| b.is_ascii_digit())
        || !(1..=2).contains(&ms.len())
        || !ms.bytes().all(|b| b.is_ascii_digit())
        || !(1..=2).contains(&ds.len())
        || !ds.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let mut year: i32 = ys.parse().ok()?;
    if neg_year {
        year = -year;
    }
    let month: u8 = ms.parse().ok()?;
    let day: u8 = ds.parse().ok()?;
    // Ruby's `Time.utc` takes any day up to 31 and rolls it into the next month
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }

    // Parse HH:MM:SS
    let c1 = time_part.find(':')?;
    let hs = &time_part[..c1];
    let after_c1 = &time_part[c1 + 1..];
    if !(1..=2).contains(&hs.len()) || !hs.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if after_c1.len() < 5 || after_c1.as_bytes()[2] != b':' {
        return None;
    }
    let mins = &after_c1[..2];
    let secs = &after_c1[3..5];
    if !mins.bytes().all(|b| b.is_ascii_digit()) || !secs.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let hour: u8 = hs.parse().ok()?;
    let min: u8 = mins.parse().ok()?;
    let sec: u8 = secs.parse().ok()?;
    // Ruby allows 24:00:00 and a leap second, and rolls both over
    if hour > 24 || min > 59 || sec > 60 || (hour == 24 && (min, sec) != (0, 0)) {
        return None;
    }

    let mut rem = &after_c1[5..];
    let mut nsec = 0u32;
    if let Some(after_dot) = rem.strip_prefix('.') {
        let end = after_dot
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(after_dot.len());
        let frac = &after_dot[..end];
        if !frac.is_empty() {
            let mut val = 0u32;
            let mut scale = 100_000_000u32;
            for b in frac.bytes().take(9) {
                val += u32::from(b - b'0') * scale;
                scale /= 10;
            }
            nsec = val;
        }
        rem = &after_dot[end..];
    }

    rem = rem.trim_start_matches(' ');
    let (utc, utc_offset) = if rem == "Z" {
        (true, 0)
    } else if rem.is_empty() {
        (false, 0)
    } else {
        let sign = match rem.as_bytes()[0] {
            b'+' => 1i32,
            b'-' => -1i32,
            _ => return None,
        };
        let tz = &rem[1..];
        // `[-+]\d{1,2}:?(?:\d\d)?`: minutes are two digits or absent.
        let (tzh, tzm) = if let Some((h, m)) = tz.split_once(':') {
            match m.len() {
                0 => (h, "0"),
                2 => (h, m),
                _ => return None,
            }
        } else if tz.len() <= 2 {
            (tz, "0")
        } else if tz.len() == 3 {
            (&tz[..1], &tz[1..])
        } else if tz.len() == 4 {
            (&tz[..2], &tz[2..])
        } else {
            return None;
        };
        if !(1..=2).contains(&tzh.len())
            || !tzh.bytes().all(|b| b.is_ascii_digit())
            || !(1..=2).contains(&tzm.len())
            || !tzm.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let h: i32 = tzh.parse().ok()?;
        let m: i32 = tzm.parse().ok()?;
        // `Time.new` rejects an offset of a day or more
        if h * 3600 + m * 60 >= 86_400 {
            return None;
        }
        (false, sign * (h * 3600 + m * 60))
    };
    if hour == 24 && nsec != 0 {
        return None;
    }

    // Normalize the wall clock the way Ruby's `Time` does (Feb 30 -> Mar 2,
    // 24:00:00 -> next day, :60 -> next minute).
    let secs = days_from_civil(year, month, 1) * 86_400
        + (i64::from(day) - 1) * 86_400
        + i64::from(hour) * 3600
        + i64::from(min) * 60
        + i64::from(sec);
    let (year, month, day) = civil_from_days(secs.div_euclid(86_400));
    let rem = secs.rem_euclid(86_400);
    Some(Time {
        year,
        month,
        day,
        hour: (rem / 3600) as u8,
        min: (rem % 3600 / 60) as u8,
        sec: (rem % 60) as u8,
        nsec,
        utc,
        utc_offset,
    })
}

/// Days since 1970-01-01 in the proleptic Gregorian calendar (Hinnant).
fn days_from_civil(year: i32, month: u8, day: u8) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i32, u8, u8) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
    ((yoe + era * 400 + i64::from(month <= 2)) as i32, month, day)
}

fn parse_sexagesimal(s: &str) -> Option<Value> {
    let (neg, body) = match s.as_bytes().first()? {
        b'-' => (true, &s[1..]),
        b'+' => (false, &s[1..]),
        _ => (false, s),
    };
    if !body.contains(':') {
        return None;
    }
    let (int_part, frac_part) = match body.split_once('.') {
        Some((a, b)) => (a, Some(b)),
        None => (body, None),
    };
    let segs: Vec<&str> = int_part.split(':').collect();
    if !(2..=3).contains(&segs.len()) {
        return None;
    }
    // First segment: [0-9][0-9_]*
    let first = segs[0];
    if first.is_empty()
        || !first.as_bytes()[0].is_ascii_digit()
        || !first.bytes().all(|b| b.is_ascii_digit() || b == b'_')
    {
        return None;
    }
    for seg in &segs[1..] {
        if !(1..=2).contains(&seg.len()) || !seg.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let v: i64 = seg.parse().ok()?;
        if v >= 60 {
            return None;
        }
    }
    // Psych sums `n.to_i * 60 ** (e - 2).abs` over the `:` parts (sign on
    // the first part only), so "1:30" is 5400, not 90.
    let _ = neg;
    let parts: Vec<&str> = s.split(':').collect();
    let weight = |e: usize| 60i64.pow((e as i64 - 2).unsigned_abs() as u32);
    let clean = |p: &str| p.chars().filter(|&c| c != '_').collect::<String>();
    if let Some(frac) = frac_part {
        if !frac.bytes().all(|b| b.is_ascii_digit() || b == b'_') {
            return None;
        }
        let mut total = 0.0f64;
        for (e, p) in parts.iter().enumerate() {
            let p = clean(p);
            let p = if p.ends_with('.') { format!("{p}0") } else { p };
            total += p.parse::<f64>().ok()? * weight(e) as f64;
        }
        return Some(Value::Float(total));
    }
    let mut total = 0i64;
    for (e, p) in parts.iter().enumerate() {
        total = total.checked_add(clean(p).parse::<i64>().ok()?.checked_mul(weight(e))?)?;
    }
    Some(Value::Int(total))
}

fn parse_psych_float(s: &str) -> Option<f64> {
    // FLOAT = /^(?:[-+]?([0-9][0-9_,]*)?\.[0-9]*([eE][-+][0-9]+)?)$/
    let body = s
        .strip_prefix('+')
        .or_else(|| s.strip_prefix('-'))
        .unwrap_or(s);
    if body == "." {
        return None;
    }
    let (before_dot, after_dot) = body.split_once('.')?;
    if !before_dot.is_empty()
        && (!before_dot.as_bytes()[0].is_ascii_digit()
            || !before_dot
                .bytes()
                .all(|b| b.is_ascii_digit() || b == b'_' || b == b','))
    {
        return None;
    }
    let (frac, exp) = match after_dot.find(['e', 'E']) {
        Some(i) => (&after_dot[..i], Some(&after_dot[i + 1..])),
        None => (after_dot, None),
    };
    if !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if let Some(e) = exp {
        let ed = e.strip_prefix('+').or_else(|| e.strip_prefix('-'))?;
        if ed.is_empty() || !ed.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
    }
    let mut clean: String = s.chars().filter(|&c| c != ',' && c != '_').collect();
    // Ruby does `.gsub(/\.([Ee]|$)/, '\1')`
    if clean.ends_with('.') {
        clean.pop();
    } else if let Some(idx) = clean.find(".e").or_else(|| clean.find(".E")) {
        clean.remove(idx);
    }
    clean.parse::<f64>().ok()
}

fn parse_psych_int(s: &str) -> Option<Value> {
    let (neg, radix, clean) = psych_int_digits(s)?;
    let digits = if neg { format!("-{clean}") } else { clean };
    if let Ok(n) = i64::from_str_radix(&digits, radix) {
        return Some(Value::Int(n));
    }
    let decimal = num_bigint_dig::BigInt::parse_bytes(digits.as_bytes(), radix)?.to_string();
    Some(Value::BigInt(BigInt(decimal)))
}

/// The sign, radix and digits of a string Psych's `INTEGER` regex accepts,
/// whether or not the value fits an `i64` (Ruby loads a bignum).
fn psych_int_digits(s: &str) -> Option<(bool, u32, String)> {
    let (neg, body) = match s.as_bytes().first()? {
        b'-' => (true, &s[1..]),
        b'+' => (false, &s[1..]),
        _ => (false, s),
    };
    if body.is_empty() {
        return None;
    }
    let (radix, digits) = if let Some(r) = body.strip_prefix("0x") {
        if !r.bytes().any(|b| b.is_ascii_hexdigit())
            || !r
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b'_' || b == b',')
        {
            return None;
        }
        (16, r)
    } else if let Some(r) = body.strip_prefix("0b") {
        if !r.bytes().any(|b| b == b'0' || b == b'1')
            || !r.bytes().all(|b| matches!(b, b'0' | b'1' | b'_' | b','))
        {
            return None;
        }
        (2, r)
    } else if body.starts_with('0') && body.len() > 1 {
        let r = &body[1..];
        if !r.bytes().any(|b| (b'0'..=b'7').contains(&b))
            || !r
                .bytes()
                .all(|b| (b'0'..=b'7').contains(&b) || b == b'_' || b == b',')
        {
            return None;
        }
        (8, r)
    } else if body == "0" {
        return Some((neg, 10, "0".into()));
    } else {
        // [1-9](?:[0-9]|,[0-9]|_[0-9])*
        let bytes = body.as_bytes();
        if !(b'1'..=b'9').contains(&bytes[0]) {
            return None;
        }
        let mut i = 1;
        while i < bytes.len() {
            if bytes[i].is_ascii_digit() {
                i += 1;
            } else if matches!(bytes[i], b',' | b'_')
                && i + 1 < bytes.len()
                && bytes[i + 1].is_ascii_digit()
            {
                i += 2;
            } else {
                return None;
            }
        }
        (10, body)
    };

    let clean: String = digits.chars().filter(|&c| c != ',' && c != '_').collect();
    Some((neg, radix, clean))
}

// ============================================================================
// Encoder (Psych 5.3 YAMLTree + libyaml 0.2 emitter)
// ============================================================================

const BEST_INDENT: usize = 2;
const BEST_WIDTH: usize = 80;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScalarStyle {
    Any,
    Plain,
    SingleQuoted,
    DoubleQuoted,
    Literal,
}

struct Emitter {
    out: String,
    col: usize,
    best_width: usize,
    /// The last scalar was a block literal that ended on a line break.
    ended_on_break: bool,
}

impl Emitter {
    fn new() -> Self {
        Self::with_width(BEST_WIDTH)
    }

    fn with_width(best_width: usize) -> Self {
        Self {
            out: String::new(),
            col: 0,
            best_width,
            ended_on_break: false,
        }
    }

    fn push_str(&mut self, s: &str) {
        self.out.push_str(s);
        if let Some(nl) = s.rfind('\n') {
            self.col = s[nl + 1..].chars().count();
        } else {
            self.col += s.chars().count();
        }
    }

    fn push_char(&mut self, c: char) {
        self.out.push(c);
        if c == '\n' {
            self.col = 0;
        } else {
            self.col += 1;
        }
    }

    fn push_indent(&mut self, indent: usize) {
        for _ in 0..indent {
            self.out.push(' ');
        }
        self.col = indent;
    }

    /// libyaml `yaml_emitter_emit_scalar`: `tag` is the explicit tag Psych
    /// passes; `quoted_implicit` is false where Psych calls `scalar(..., plain,
    /// false, ...)` (symbols), so a quoted style gets libyaml's `!` tag.
    fn emit_scalar(
        &mut self,
        s: &str,
        tag: Option<&str>,
        requested: ScalarStyle,
        indent: usize,
        is_key: bool,
    ) {
        self.emit_scalar_implicit(s, tag, requested, indent, is_key, true);
    }

    fn emit_scalar_implicit(
        &mut self,
        s: &str,
        tag: Option<&str>,
        requested: ScalarStyle,
        indent: usize,
        is_key: bool,
        quoted_implicit: bool,
    ) {
        let info = analyze_scalar(s);
        let style = select_scalar_style(requested, &info, is_key);
        let tag = tag.or((!quoted_implicit && style != ScalarStyle::Plain).then_some("!"));
        if let Some(t) = tag {
            self.push_str(t);
            self.push_char(' ');
        }
        // libyaml writes a scalar at one indent level past its node
        let mut w = ScalarWriter { e: self, indent: indent + BEST_INDENT, allow_breaks: !is_key, whitespace: false, indention: false };
        match style {
            ScalarStyle::Plain => w.plain(s),
            ScalarStyle::SingleQuoted => w.single_quoted(s),
            ScalarStyle::DoubleQuoted => w.double_quoted(s),
            ScalarStyle::Literal => w.literal(s),
            ScalarStyle::Any => unreachable!(),
        }
        self.ended_on_break = style == ScalarStyle::Literal && self.col == 0;
    }

    /// End the line after an inline node. libyaml's next `write_indent` only
    /// breaks when the last scalar didn't already end on a line break.
    fn end_line(&mut self) {
        if !std::mem::take(&mut self.ended_on_break) {
            self.push_char('\n');
        }
    }

    fn emit_ruby_document(&mut self, value: &RubyValue) {
        self.push_str("---");
        match value {
            RubyValue::Anchor(id, inner) if is_ruby_block_value(inner) => {
                let _ = write!(self.out, " &{id}");
                self.col += 2 + id.to_string().len();
                self.emit_ruby_block_after_prefix(inner, 0, true);
            }
            v if is_ruby_block_value(v) => {
                self.emit_ruby_block_after_prefix(v, 0, true);
            }
            _ => {
                self.push_char(' ');
                self.emit_ruby_inline_value(value, 0, false);
                self.end_line();
            }
        }
    }

    /// Emit a non-empty block collection after `---` (when `is_doc_root`) or
    /// after `key:` (when `!is_doc_root`). Handles optional leading tag and
    /// newline before emitting the indented body.
    fn emit_ruby_block_after_prefix(&mut self, value: &RubyValue, indent: usize, is_doc_root: bool) {
        let map_indent = if is_doc_root { 0 } else { indent + BEST_INDENT };
        match value {
            RubyValue::Array(items) if !items.is_empty() => {
                self.push_char('\n');
                self.emit_ruby_block_seq(items, indent, false);
            }
            RubyValue::Hash(entries) if !entries.is_empty() => {
                self.push_char('\n');
                self.emit_ruby_block_map(entries, map_indent, false);
            }
            RubyValue::HashWithIndifferentAccess(entries) if !entries.is_empty() => {
                self.push_str(" !ruby/hash:ActiveSupport::HashWithIndifferentAccess\n");
                self.emit_ruby_block_map(entries, map_indent, false);
            }
            RubyValue::Object { class, ivars } if !ivars.is_empty() => {
                self.push_str(if class == "StandardError" { " !ruby/exception:" } else { " !ruby/object:" });
                self.push_str(class);
                self.push_char('\n');
                self.emit_ruby_block_map(ivars, map_indent, false);
            }
            RubyValue::Struct { class, fields } if !fields.is_empty() => {
                self.push_str(" !ruby/struct:");
                self.push_str(class);
                self.push_char('\n');
                self.emit_ruby_block_map(fields, map_indent, false);
            }
            _ => unreachable!("called only for non-empty block values"),
        }
    }

    fn emit_ruby_inline_value(&mut self, value: &RubyValue, indent: usize, is_key: bool) {
        match value {
            RubyValue::Nil if is_key => self.push_str("! ''"),
            RubyValue::Nil => {}
            RubyValue::Bool(b) => self.push_str(if *b { "true" } else { "false" }),
            RubyValue::UInt(n) => self.push_str(&n.to_string()),
            RubyValue::BigInt(n) => self.push_str(n.as_str()),
            RubyValue::Int(n) => {
                let s = n.to_string();
                self.push_str(&s);
            }
            RubyValue::Float(x) => {
                let s = format_ruby_float(*x);
                self.push_str(&s);
            }
            RubyValue::BigDecimal(dump) => {
                self.push_str("!ruby/object:BigDecimal ");
                self.push_str(dump);
            }
            RubyValue::Date(d) => {
                let mut s = String::new();
                let _ = write!(s, "{}-{:02}-{:02}", format_year(d.year), d.month, d.day);
                self.push_str(&s);
            }
            // Psych passes times to libyaml as plain scalars, which fold at
            // a space past the line width like any other
            RubyValue::Time(t) => {
                self.emit_scalar_implicit(&format_ruby_time(t), None, ScalarStyle::Any, indent, is_key, false);
            }
            RubyValue::DateTime(t) => {
                let s = format_ruby_time(t);
                self.emit_scalar_implicit(&s, Some("!ruby/object:DateTime"), ScalarStyle::Any, indent, is_key, false);
            }
            RubyValue::Symbol(sym) => {
                if sym.is_empty() {
                    if is_key {
                        self.push_str("!ruby/symbol ''");
                    } else {
                        self.push_str("!ruby/symbol ");
                    }
                } else {
                    let s = format!(":{sym}");
                    self.emit_scalar_implicit(&s, None, ScalarStyle::Any, indent, is_key, false);
                }
            }
            RubyValue::Binary(bytes) => {
                let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
                self.emit_scalar(&b64, Some("!binary"), ScalarStyle::Literal, indent, is_key);
            }
            RubyValue::Str(s) => {
                let (tag, style) = psych_string_style(s);
                self.emit_scalar(s, tag, style, indent, is_key);
            }
            RubyValue::ActiveRecord { class, id } => {
                self.push_str("!ruby/ActiveRecord:");
                self.push_str(class);
                self.push_char(' ');
                let s = id.to_string();
                self.push_str(&s);
            }
            RubyValue::ActiveRecordKey { class, key } => {
                self.push_str("!ruby/ActiveRecord:");
                self.push_str(class);
                self.push_char(' ');
                self.push_str(key);
            }
            RubyValue::Class(name) => {
                self.emit_scalar(name, Some("!ruby/class"), ScalarStyle::SingleQuoted, indent, is_key);
            }
            RubyValue::Module(name) => {
                self.emit_scalar(name, Some("!ruby/module"), ScalarStyle::SingleQuoted, indent, is_key);
            }
            RubyValue::Array(items) if items.is_empty() => self.push_str("[]"),
            RubyValue::Hash(entries) if entries.is_empty() => self.push_str("{}"),
            RubyValue::HashWithIndifferentAccess(entries) if entries.is_empty() => {
                self.push_str("!ruby/hash:ActiveSupport::HashWithIndifferentAccess {}");
            }
            RubyValue::Object { class, ivars } if ivars.is_empty() => {
                self.push_str(if class == "StandardError" { "!ruby/exception:" } else { "!ruby/object:" });
                self.push_str(class);
                self.push_str(" {}");
            }
            RubyValue::Struct { class, fields } if fields.is_empty() => {
                self.push_str("!ruby/struct:");
                self.push_str(class);
                self.push_str(" {}");
            }
            RubyValue::Anchor(id, inner) => {
                let s = format!("&{id} ");
                self.push_str(&s);
                self.emit_ruby_inline_value(inner, indent, is_key);
            }
            RubyValue::Alias(id) => {
                let s = format!("*{id}");
                self.push_str(&s);
            }
            _ => unreachable!("non-empty collections handled by block emitters"),
        }
    }

    fn emit_ruby_block_seq(&mut self, items: &[RubyValue], indent: usize, first_inline: bool) {
        for (i, item) in items.iter().enumerate() {
            if i > 0 || !first_inline {
                self.push_indent(indent);
            }
            self.push_str("- ");
            self.emit_ruby_seq_or_key_item(item, indent);
        }
    }

    /// Emit an item immediately after `"- "` or `"? "` at `indent`.
    fn emit_ruby_seq_or_key_item(&mut self, item: &RubyValue, indent: usize) {
        let sub_indent = indent + BEST_INDENT;
        match item {
            RubyValue::Anchor(id, inner) if is_ruby_block_value(inner) => {
                let s = format!("&{id}");
                self.push_str(&s);
                match inner.as_ref() {
                    RubyValue::Array(sub) => {
                        self.push_char('\n');
                        self.emit_ruby_block_seq(sub, sub_indent, false);
                    }
                    RubyValue::Hash(sub) => {
                        self.push_char('\n');
                        self.emit_ruby_block_map(sub, sub_indent, false);
                    }
                    RubyValue::HashWithIndifferentAccess(sub) => {
                        self.push_str(" !ruby/hash:ActiveSupport::HashWithIndifferentAccess\n");
                        self.emit_ruby_block_map(sub, sub_indent, false);
                    }
                    RubyValue::Object { class, ivars } => {
                        self.push_str(if class == "StandardError" { " !ruby/exception:" } else { " !ruby/object:" });
                        self.push_str(class);
                        self.push_char('\n');
                        self.emit_ruby_block_map(ivars, sub_indent, false);
                    }
                    RubyValue::Struct { class, fields } => {
                        self.push_str(" !ruby/struct:");
                        self.push_str(class);
                        self.push_char('\n');
                        self.emit_ruby_block_map(fields, sub_indent, false);
                    }
                    _ => unreachable!(),
                }
            }
            RubyValue::Array(sub) if !sub.is_empty() => {
                self.emit_ruby_block_seq(sub, sub_indent, true);
            }
            RubyValue::Hash(sub) if !sub.is_empty() => {
                self.emit_ruby_block_map(sub, sub_indent, true);
            }
            RubyValue::HashWithIndifferentAccess(sub) if !sub.is_empty() => {
                self.push_str("!ruby/hash:ActiveSupport::HashWithIndifferentAccess\n");
                self.emit_ruby_block_map(sub, sub_indent, false);
            }
            RubyValue::Object { class, ivars } if !ivars.is_empty() => {
                self.push_str(if class == "StandardError" { "!ruby/exception:" } else { "!ruby/object:" });
                self.push_str(class);
                self.push_char('\n');
                self.emit_ruby_block_map(ivars, sub_indent, false);
            }
            RubyValue::Struct { class, fields } if !fields.is_empty() => {
                self.push_str("!ruby/struct:");
                self.push_str(class);
                self.push_char('\n');
                self.emit_ruby_block_map(fields, sub_indent, false);
            }
            _ => {
                self.emit_ruby_inline_value(item, indent, false);
                self.end_line();
            }
        }
    }

    fn emit_ruby_block_map(&mut self, entries: &[(RubyValue, RubyValue)], indent: usize, first_inline: bool) {
        for (i, (k, v)) in entries.iter().enumerate() {
            if i > 0 || !first_inline {
                self.push_indent(indent);
            }
            // libyaml requires an explicit key for collections, multiline
            // scalars and keys exceeding the 128-byte simple-key limit.
            let explicit = is_ruby_block_value(k) || match k {
                RubyValue::Str(s) => s.len() > 128 || s.contains(is_break),
                RubyValue::Symbol(s) => s.len() >= 128 || s.contains(is_break),
                RubyValue::Binary(b) => b.len().div_ceil(3) * 4 + "!binary".len() > 128,
                _ => false,
            };
            if explicit {
                self.push_str("? ");
                self.emit_ruby_seq_or_key_item(k, indent);
                self.push_indent(indent);
                // An explicit value starts a fresh node, just like a
                // sequence item. Its first mapping or list entry is inline.
                self.push_str(": ");
                self.emit_ruby_seq_or_key_item(v, indent);
                continue;
            }
            self.emit_ruby_inline_value(k, indent, true);
            self.push_char(':');
            match v {
                RubyValue::Anchor(id, inner) if is_ruby_block_value(inner) => {
                    let s = format!(" &{id}");
                    self.push_str(&s);
                    self.emit_ruby_block_after_prefix(inner, indent, false);
                }
                v if is_ruby_block_value(v) => {
                    self.emit_ruby_block_after_prefix(v, indent, false);
                }
                _ => {
                    self.push_char(' ');
                    self.emit_ruby_inline_value(v, indent, false);
                    self.end_line();
                }
            }
        }
    }
}

fn is_ruby_block_value(v: &RubyValue) -> bool {
    match v {
        RubyValue::Array(items) => !items.is_empty(),
        RubyValue::Hash(entries) | RubyValue::HashWithIndifferentAccess(entries) => !entries.is_empty(),
        RubyValue::Object { ivars, .. } => !ivars.is_empty(),
        RubyValue::Struct { fields, .. } => !fields.is_empty(),
        RubyValue::Anchor(_, inner) => is_ruby_block_value(inner),
        _ => false,
    }
}

/// `s.match?(/^[^[:word:]][^"]*$/)` with Ruby's multiline `^` and `$`.
fn matches_nonword_line(s: &str) -> bool {
    let starts = std::iter::once(0).chain(s.match_indices('\n').map(|(i, _)| i + 1));
    starts.into_iter().any(|p| {
        let Some(c) = s[p..].chars().next() else {
            return false;
        };
        if is_ruby_word(c) {
            return false;
        }
        let rest = &s[p + c.len_utf8()..];
        let upto = rest.find('"').unwrap_or(rest.len());
        upto == rest.len() || rest[..upto].contains('\n')
    })
}

/// Psych's `YAMLTree#visit_String` tag + style selection.
fn psych_string_style(s: &str) -> (Option<&'static str>, ScalarStyle) {
    // 1. Contains '\n' before the last character (`/\n(?!\Z)/`)
    // (`\Z` also matches before a final newline, so "a\n\n" doesn't match)
    if s
        .match_indices('\n')
        .any(|(i, _)| !matches!(&s[i + 1..], "" | "\n"))
    {
        return (None, ScalarStyle::Literal);
    }
    // 2. "<<"
    if s == "<<" {
        return (Some("!!str"), ScalarStyle::SingleQuoted);
    }
    // 3. One-letter YAML booleans
    if matches!(s, "y" | "Y" | "n" | "N") {
        return (None, ScalarStyle::DoubleQuoted);
    }
    // 4. `/^[^[:word:]][^"]*$/`
    //    (`^` and `$` are line anchors, and `[^[:word:]]` matches `\n` too)
    if matches_nonword_line(s) {
        return (None, ScalarStyle::DoubleQuoted);
    }
    // 5. `!(String === @ss.tokenize(o)) || /\A0[0-7]*[89]/.match?(o)`
    if !scanner_returns_string(s) || is_invalid_octal(s) {
        return (None, ScalarStyle::SingleQuoted);
    }
    (None, ScalarStyle::Plain)
}

/// Ruby `[:word:]`: Unicode Letter, Mark, Number, or `_` (Connector_Punctuation).
fn is_ruby_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `/\A0[0-7]*[89]/`
fn is_invalid_octal(s: &str) -> bool {
    let Some(rest) = s.strip_prefix('0') else {
        return false;
    };
    for b in rest.bytes() {
        match b {
            b'0'..=b'7' => continue,
            b'8' | b'9' => return true,
            _ => return false,
        }
    }
    false
}

fn is_break(c: char) -> bool {
    matches!(c, '\r' | '\n' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

fn is_blankz(c: Option<char>) -> bool {
    c.is_none_or(|c| c == ' ' || c == '\t' || is_break(c))
}

/// libyaml 0.2.2's scalar writers (`yaml_emitter_write_*_scalar`) with the
/// emitter state they read: `indent`, `whitespace`, `indention`, `column`.
struct ScalarWriter<'a> {
    e: &'a mut Emitter,
    indent: usize,
    allow_breaks: bool,
    whitespace: bool,
    indention: bool,
}

impl ScalarWriter<'_> {
    fn write_indent(&mut self) {
        if !self.indention || self.e.col > self.indent || (self.e.col == self.indent && !self.whitespace) {
            self.e.push_char('\n');
        }
        while self.e.col < self.indent {
            self.e.push_char(' ');
        }
        self.whitespace = true;
        self.indention = true;
    }

    /// `WRITE_BREAK`: `\n` is a newline; other breaks are copied as is.
    fn write_break(&mut self, c: char) {
        self.e.out.push(c);
        self.e.col = 0;
    }

    fn plain(&mut self, s: &str) {
        let (mut spaces, mut breaks) = (false, false);
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            let next = chars.peek().copied();
            if c == ' ' {
                if self.allow_breaks && !spaces && self.e.col > self.e.best_width && next != Some(' ') {
                    self.write_indent();
                } else {
                    self.e.push_char(c);
                }
                spaces = true;
            } else if is_break(c) {
                if !breaks && c == '\n' {
                    self.e.push_char('\n');
                }
                self.write_break(c);
                self.indention = true;
                breaks = true;
            } else {
                if breaks {
                    self.write_indent();
                }
                self.e.push_char(c);
                self.indention = false;
                spaces = false;
                breaks = false;
            }
        }
    }

    fn single_quoted(&mut self, s: &str) {
        let (mut spaces, mut breaks) = (false, false);
        self.e.push_char('\'');
        let mut chars = s.chars().peekable();
        let mut first = true;
        while let Some(c) = chars.next() {
            let next = chars.peek().copied();
            if c == ' ' {
                if self.allow_breaks
                    && !spaces
                    && self.e.col > self.e.best_width
                    && !first
                    && next.is_some()
                    && next != Some(' ')
                {
                    self.write_indent();
                } else {
                    self.e.push_char(c);
                }
                spaces = true;
            } else if is_break(c) {
                if !breaks && c == '\n' {
                    self.e.push_char('\n');
                }
                self.write_break(c);
                self.indention = true;
                breaks = true;
            } else {
                if breaks {
                    self.write_indent();
                }
                if c == '\'' {
                    self.e.push_char('\'');
                }
                self.e.push_char(c);
                self.indention = false;
                spaces = false;
                breaks = false;
            }
            first = false;
        }
        if breaks {
            self.write_indent();
        }
        self.e.push_char('\'');
    }

    fn double_quoted(&mut self, s: &str) {
        let mut spaces = false;
        self.e.push_char('"');
        let mut chars = s.chars().peekable();
        let mut first = true;
        while let Some(c) = chars.next() {
            let next = chars.peek().copied();
            if !is_libyaml_printable(c) || c == '\u{feff}' || is_break(c) || c == '"' || c == '\\' {
                let esc = match c {
                    '\0' => "0",
                    '\x07' => "a",
                    '\x08' => "b",
                    '\t' => "t",
                    '\n' => "n",
                    '\x0b' => "v",
                    '\x0c' => "f",
                    '\r' => "r",
                    '\x1b' => "e",
                    '"' => "\"",
                    '\\' => "\\",
                    '\u{85}' => "N",
                    '\u{a0}' => "_",
                    '\u{2028}' => "L",
                    '\u{2029}' => "P",
                    _ => "",
                };
                self.e.push_char('\\');
                if esc.is_empty() {
                    let cp = c as u32;
                    let hex = if cp <= 0xFF {
                        format!("x{cp:02X}")
                    } else if cp <= 0xFFFF {
                        format!("u{cp:04X}")
                    } else {
                        format!("U{cp:08X}")
                    };
                    self.e.push_str(&hex);
                } else {
                    self.e.push_str(esc);
                }
                spaces = false;
            } else if c == ' ' {
                if self.allow_breaks && !spaces && self.e.col > self.e.best_width && !first && next.is_some() {
                    self.write_indent();
                    if next == Some(' ') {
                        self.e.push_char('\\');
                    }
                } else {
                    self.e.push_char(c);
                }
                spaces = true;
            } else {
                self.e.push_char(c);
                spaces = false;
            }
            first = false;
        }
        self.e.push_char('"');
    }

    fn literal(&mut self, s: &str) {
        self.e.push_char('|');
        // `yaml_emitter_write_block_scalar_hints`
        if s.chars().next().is_some_and(|c| c == ' ' || is_break(c)) {
            self.e.push_char('2');
        }
        let mut rev = s.chars().rev();
        match (rev.next(), rev.next()) {
            (None, _) => self.e.push_char('-'),
            (Some(last), _) if !is_break(last) => self.e.push_char('-'),
            (Some(_), prev) if prev.is_none_or(is_break) => self.e.push_char('+'),
            _ => {}
        }
        self.e.push_char('\n');
        self.indention = true;
        self.whitespace = true;
        let mut breaks = true;
        for c in s.chars() {
            if is_break(c) {
                self.write_break(c);
                self.indention = true;
                breaks = true;
            } else {
                if breaks {
                    self.write_indent();
                }
                self.e.push_char(c);
                self.indention = false;
                breaks = false;
            }
        }
    }
}

/// libyaml 0.2.2 `IS_PRINTABLE`: `\n`, `#x20-#x7E`, `#xA0-#xD7FF` and
/// `#xE000-#xFFFD` except the BOM; never a character outside the BMP.
fn is_libyaml_printable(c: char) -> bool {
    let cp = c as u32;
    cp == 0x0A || matches!(cp, 0x20..=0x7E | 0xA0..=0xD7FF | 0xE000..=0xFFFD) && cp != 0xFEFF
}

struct ScalarInfo {
    block_plain_allowed: bool,
    single_quoted_allowed: bool,
    block_allowed: bool,
    len_bytes: usize,
    multiline: bool,
}

/// libyaml 0.2.2 `yaml_emitter_analyze_scalar` (block context only: Psych
/// never emits flow collections other than the empty `[]` and `{}`).
fn analyze_scalar(s: &str) -> ScalarInfo {
    if s.is_empty() {
        return ScalarInfo {
            block_plain_allowed: true,
            single_quoted_allowed: true,
            block_allowed: false,
            len_bytes: 0,
            multiline: false,
        };
    }
    let mut block_indicators = s.starts_with("---") || s.starts_with("...");
    let (mut line_breaks, mut special_characters) = (false, false);
    let (mut leading_space, mut leading_break, mut trailing_space, mut trailing_break) = (false, false, false, false);
    let (mut break_space, mut space_break, mut previous_space, mut previous_break) = (false, false, false, false);
    let mut preceded_by_whitespace = true;
    let mut chars = s.chars().peekable();
    let mut first = true;
    while let Some(c) = chars.next() {
        let next = chars.peek().copied();
        let followed_by_whitespace = is_blankz(next);
        if first {
            match c {
                '#' | ',' | '[' | ']' | '{' | '}' | '&' | '*' | '!' | '|' | '>' | '\'' | '"' | '%' | '@' | '`' => {
                    block_indicators = true;
                }
                '?' | ':' | '-' if followed_by_whitespace => block_indicators = true,
                _ => {}
            }
        } else if (c == ':' && followed_by_whitespace) || (c == '#' && preceded_by_whitespace) {
            block_indicators = true;
        }
        if !is_libyaml_printable(c) {
            special_characters = true;
        }
        if is_break(c) {
            line_breaks = true;
        }
        if c == ' ' {
            leading_space |= first;
            trailing_space |= next.is_none();
            break_space |= previous_break;
            (previous_space, previous_break) = (true, false);
        } else if is_break(c) {
            leading_break |= first;
            trailing_break |= next.is_none();
            space_break |= previous_space;
            (previous_space, previous_break) = (false, true);
        } else {
            (previous_space, previous_break) = (false, false);
        }
        preceded_by_whitespace = is_blankz(Some(c));
        first = false;
    }
    let mut info = ScalarInfo {
        block_plain_allowed: true,
        single_quoted_allowed: true,
        block_allowed: true,
        len_bytes: s.len(),
        multiline: line_breaks,
    };
    if leading_space || leading_break || trailing_space || trailing_break {
        info.block_plain_allowed = false;
    }
    if trailing_space {
        info.block_allowed = false;
    }
    if break_space {
        info.block_plain_allowed = false;
        info.single_quoted_allowed = false;
    }
    if space_break || special_characters {
        info.block_plain_allowed = false;
        info.single_quoted_allowed = false;
        info.block_allowed = false;
    }
    if line_breaks || block_indicators {
        info.block_plain_allowed = false;
    }
    info
}

/// libyaml 0.2.2 `yaml_emitter_select_scalar_style` in block context;
/// `is_key` is libyaml's `simple_key_context`.
fn select_scalar_style(requested: ScalarStyle, info: &ScalarInfo, is_key: bool) -> ScalarStyle {
    let mut style = match requested {
        ScalarStyle::Any => ScalarStyle::Plain,
        s => s,
    };
    if is_key && info.multiline {
        style = ScalarStyle::DoubleQuoted;
    }
    if style == ScalarStyle::Plain && (!info.block_plain_allowed || (info.len_bytes == 0 && is_key)) {
        style = ScalarStyle::SingleQuoted;
    }
    if style == ScalarStyle::SingleQuoted && !info.single_quoted_allowed {
        style = ScalarStyle::DoubleQuoted;
    }
    if style == ScalarStyle::Literal && (!info.block_allowed || is_key) {
        style = ScalarStyle::DoubleQuoted;
    }
    style
}

/// Format a Ruby `Float` the way `Float#to_s` / `Psych::Visitors::YAMLTree#visit_Float` does.
fn format_ruby_float(x: f64) -> String {
    if x.is_nan() {
        return ".nan".to_string();
    }
    if x.is_infinite() {
        return if x.is_sign_positive() {
            ".inf".to_string()
        } else {
            "-.inf".to_string()
        };
    }
    if x == 0.0 {
        return if x.is_sign_negative() {
            "-0.0".to_string()
        } else {
            "0.0".to_string()
        };
    }
    // Ruby prints the shortest round-trip digits, breaking a tie between two
    // shortest candidates to even (Rust's shortest form rounds it up; its
    // fixed-precision form rounds to even)
    let shortest = format!("{:e}", x.abs());
    let n = shortest.split('e').next().unwrap_or("").replace('.', "").len();
    let exact = format!("{:.*e}", n.saturating_sub(1), x.abs());
    let (mant, exp) = exact.split_once('e').unwrap_or((&exact, "0"));
    let digits = mant.replace('.', "");
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let decpt = exp.parse::<i32>().unwrap_or(0) + 1;
    let digs = digits.len() as i32;
    let sign = if x < 0.0 { "-" } else { "" };
    // `flo_to_s`: fixed notation while the integer part fits DBL_DIG + 1
    // digits (DBL_DIG when there is no fraction) and above 1e-4
    let fixed = if decpt > 0 { decpt <= if decpt < digs { 16 } else { 15 } } else { decpt > -4 };
    if !fixed {
        let (first, rest) = digits.split_at(1);
        let rest = if rest.is_empty() { "0" } else { rest };
        let e = decpt - 1;
        return format!("{sign}{first}.{rest}e{}{:02}", if e < 0 { '-' } else { '+' }, e.unsigned_abs());
    }
    if decpt <= 0 {
        format!("{sign}0.{}{digits}", "0".repeat(decpt.unsigned_abs() as usize))
    } else if decpt < digs {
        let (int, frac) = digits.split_at(decpt as usize);
        format!("{sign}{int}.{frac}")
    } else {
        format!("{sign}{digits}{}.0", "0".repeat((decpt - digs) as usize))
    }
}

// Psych pads the magnitude to four digits before adding the sign.
fn format_year(year: i32) -> String {
    format!("{}{:04}", if year < 0 { "-" } else { "" }, year.unsigned_abs())
}

fn format_ruby_time(t: &Time) -> String {
    if t.utc {
        format!(
            "{}-{:02}-{:02} {:02}:{:02}:{:02}.{:09} Z",
            format_year(t.year), t.month, t.day, t.hour, t.min, t.sec, t.nsec
        )
    } else {
        let sign = if t.utc_offset < 0 { '-' } else { '+' };
        let abs = t.utc_offset.unsigned_abs();
        let hh = abs / 3600;
        let mm = (abs % 3600) / 60;
        format!(
            "{}-{:02}-{:02} {:02}:{:02}:{:02}.{:09} {}{:02}:{:02}",
            format_year(t.year), t.month, t.day, t.hour, t.min, t.sec, t.nsec, sign, hh, mm
        )
    }
}

#[cfg(test)]
mod flow_tests {
    use super::*;

    #[test]
    fn psych_keeps_the_sign_outside_the_year_padding() {
        assert_eq!(format_year(-1), "-0001");
        assert_eq!(format_year(0), "0000");
        assert_eq!(format_year(294276), "294276");
    }

    #[test]
    fn nested_flow_collections_are_block_values() {
        let input = "---\n:widget_dashboard_config: {filters: true}\nlist: [{name: hello}]\n";
        let value = decode(input).unwrap();
        assert_eq!(value.get("widget_dashboard_config").unwrap().get("filters"), Some(&Value::Bool(true)));
        assert_eq!(value.get("list"), Some(&Value::Array(vec![Value::Hash(vec![
            (Value::Str("name".into()), Value::Str("hello".into())),
        ])])));
        assert!(decode("a: b: c\n").is_err());
    }
}

#[cfg(test)]
mod ruby_encode_tests {
    use super::*;

    #[test]
    fn leaves_near_timestamps_plain() {
        // Psych only quotes strings its time regex accepts.
        let v = Value::Str("2014-05-14T05:00:00-04:0".into());
        assert_eq!(encode(&v), "--- 2014-05-14T05:00:00-04:0\n");
        let v = Value::Str("2014-05-14T05:00:00-04:00".into());
        assert_eq!(encode(&v), "--- '2014-05-14T05:00:00-04:00'\n");
    }

    #[test]
    fn encodes_performable_method_byte_for_byte() {
        let pm = RubyValue::Struct {
            class: "Delayed::PerformableMethod".into(),
            fields: vec![
                (RubyValue::Str("object".into()), RubyValue::ActiveRecord { class: "User".into(), id: 38105 }),
                (RubyValue::Str("method".into()), RubyValue::Symbol("update_root_account_ids".into())),
                (RubyValue::Str("args".into()), RubyValue::Array(vec![])),
                (RubyValue::Str("kwargs".into()), RubyValue::Hash(vec![])),
                (RubyValue::Str("fail_cb".into()), RubyValue::Nil),
                (RubyValue::Str("permanent_fail_cb".into()), RubyValue::Nil),
                (RubyValue::Str("sender".into()), RubyValue::Nil),
                (RubyValue::Str("sender_is_object".into()), RubyValue::Bool(true)),
                (RubyValue::Str("sender_is_class".into()), RubyValue::Bool(false)),
            ],
        };
        let expected = concat!(
            "--- !ruby/struct:Delayed::PerformableMethod\n",
            "object: !ruby/ActiveRecord:User 38105\n",
            "method: :update_root_account_ids\n",
            "args: []\n",
            "kwargs: {}\n",
            "fail_cb: \n",
            "permanent_fail_cb: \n",
            "sender: \n",
            "sender_is_object: true\n",
            "sender_is_class: false\n",
        );
        assert_eq!(encode_ruby(&pm), expected);
    }

    #[test]
    fn encodes_class_module_and_batch_complex_keys() {
        let shard = RubyValue::Object {
            class: "Switchman::DefaultShard".into(),
            ivars: vec![(RubyValue::Str("name".into()), RubyValue::Str("public".into()))],
        };
        let item1 = RubyValue::Hash(vec![
            (RubyValue::Symbol("current_shard".into()), RubyValue::Anchor(1, Box::new(shard))),
            (RubyValue::Symbol("object".into()), RubyValue::Class("ContentZipper".into())),
        ]);
        let item2 = RubyValue::Hash(vec![
            (RubyValue::Symbol("current_shard".into()), RubyValue::Alias(1)),
            (RubyValue::Symbol("object".into()), RubyValue::Module("Api".into())),
        ]);
        let batch = RubyValue::Struct {
            class: "Delayed::Batch::PerformableBatch".into(),
            fields: vec![
                (RubyValue::Str("mode".into()), RubyValue::Symbol("serial".into())),
                (
                    RubyValue::Str("items".into()),
                    RubyValue::Object {
                        class: "Set".into(),
                        ivars: vec![(
                            RubyValue::Str("hash".into()),
                            RubyValue::Hash(vec![
                                (item1, RubyValue::Bool(true)),
                                (item2, RubyValue::Bool(true)),
                            ]),
                        )],
                    },
                ),
            ],
        };
        let expected = concat!(
            "--- !ruby/struct:Delayed::Batch::PerformableBatch\n",
            "mode: :serial\n",
            "items: !ruby/object:Set\n",
            "  hash:\n",
            "    ? :current_shard: &1 !ruby/object:Switchman::DefaultShard\n",
            "        name: public\n",
            "      :object: !ruby/class 'ContentZipper'\n",
            "    : true\n",
            "    ? :current_shard: *1\n",
            "      :object: !ruby/module 'Api'\n",
            "    : true\n",
        );
        assert_eq!(encode_ruby(&batch), expected);
    }
}
