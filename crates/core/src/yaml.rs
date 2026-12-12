//! Ruby YAML (Psych 5.3 / libyaml 0.2) codec for Canvas LMS serialized columns.
//!
//! Covers the subset of YAML Psych reads and writes for ActiveRecord `serialize`
//! columns (`Account#settings`, `Course#settings`, `GradingStandard#data`,
//! `User#preferences`, etc.): nil, booleans, integers, floats, `BigDecimal`,
//! strings (with Psych's quoting and libyaml's formatting), binary strings,
//! symbols, `Date`, `Time`, `DateTime`, arrays, hashes,
//! `!ruby/hash:ActiveSupport::HashWithIndifferentAccess`, and `!ruby/object:*`
//! ivar mappings. Anything outside the subset is an error; nothing is guessed.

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

/// A typed Ruby value as represented in Psych YAML.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Nil,
    Bool(bool),
    Int(i64),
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
    Empty,
    Syntax(String),
    Unsupported(String),
    InvalidScalar(String),
    TrailingContent,
    /// A tag naming a class Canvas's `SafeYAML` doesn't permit:
    /// `Psych::DisallowedClass`, "Tried to load unspecified class: <name>".
    Disallowed(String),
}

impl Error {
    /// The exception class Canvas's `YAML.load` raises on the same input, or
    /// `"unmodeled"` where Psych would load it but this codec can't.
    pub fn ruby_class(&self) -> &'static str {
        match self {
            Error::Disallowed(_) => "Psych::DisallowedClass",
            // libyaml accepts some layouts this parser rejects (deeper `- `
            // lines folded into a plain scalar), so a syntax error here
            // doesn't prove Psych raises too.
            Error::Syntax(_)
            | Error::TrailingContent
            | Error::InvalidScalar(_)
            | Error::Empty
            | Error::Unsupported(_) => "unmodeled",
        }
    }

    /// Whether Canvas's Psych raises on this input too, so a request that
    /// loads it answers Rails' 500 rather than going to Rails.
    pub fn raised_in_rails_too(&self) -> bool {
        self.ruby_class() != "unmodeled"
    }

    /// The `ErrorReport` message Rails records.
    pub fn ruby_message(&self) -> String {
        match self {
            Error::Disallowed(class) => format!("Tried to load unspecified class: {class}"),
            e => e.to_string(),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Empty => write!(f, "empty YAML input"),
            Error::Syntax(s) => write!(f, "YAML syntax error: {s}"),
            Error::Unsupported(s) => write!(f, "unsupported YAML construct: {s}"),
            Error::InvalidScalar(s) => write!(f, "invalid YAML scalar: {s}"),
            Error::TrailingContent => write!(f, "trailing content after YAML document"),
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

    /// Numeric value as `f64`, accepting `Int`, `Float`, and `BigDecimal`.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Int(n) => Some(*n as f64),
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
    let mut parser = Parser::new(yaml);
    parser.parse_document()
}

/// Encode a [`Value`] to Psych 5.3 / libyaml 0.2 YAML bytes.
pub fn encode(value: &Value) -> String {
    let mut emitter = Emitter::new();
    emitter.emit_document(value);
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
            Value::Object { class, ivars } => RubyValue::Object {
                class,
                ivars: ivars.into_iter().map(|(k, v)| (k.into(), v.into())).collect(),
            },
        }
    }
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
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    anchors: HashMap<String, Value>,
}

#[derive(Clone, Debug)]
struct Props {
    tag: Option<String>,
    anchor: Option<String>,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
            anchors: HashMap::new(),
        }
    }

    fn eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.pos + offset).copied()
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn skip_spaces(&mut self) {
        while self.peek() == Some(b' ') {
            self.pos += 1;
        }
    }

    fn skip_blank_and_comments(&mut self) {
        loop {
            let start = self.pos;
            while matches!(self.peek(), Some(b' ' | b'\t')) {
                self.pos += 1;
            }
            if self.peek() == Some(b'#') {
                while let Some(b) = self.peek() {
                    self.pos += 1;
                    if b == b'\n' {
                        break;
                    }
                }
                continue;
            }
            if self.peek() == Some(b'\r') && self.peek_at(1) == Some(b'\n') {
                self.pos += 2;
                continue;
            }
            if self.peek() == Some(b'\n') {
                self.pos += 1;
                continue;
            }
            self.pos = start;
            break;
        }
    }

    fn consume_line_end(&mut self) -> Result<(), Error> {
        self.skip_spaces();
        if self.peek() == Some(b'#') {
            while let Some(b) = self.peek() {
                if b == b'\n' || b == b'\r' {
                    break;
                }
                self.pos += 1;
            }
        }
        match self.peek() {
            None => Ok(()),
            Some(b'\n') => {
                self.pos += 1;
                Ok(())
            }
            Some(b'\r') if self.peek_at(1) == Some(b'\n') => {
                self.pos += 2;
                Ok(())
            }
            Some(b) => Err(Error::Syntax(format!(
                "unexpected byte {:?} at offset {}",
                b as char, self.pos
            ))),
        }
    }

    /// Column (0-based) of current position on its line.
    fn current_col(&self) -> usize {
        let mut i = self.pos;
        while i > 0 && self.bytes[i - 1] != b'\n' {
            i -= 1;
        }
        self.pos - i
    }

    /// Count leading spaces at start of current line (caller must be at col 0).
    fn line_indent(&self) -> usize {
        let mut n = 0;
        while self.peek_at(n) == Some(b' ') {
            n += 1;
        }
        n
    }

    fn is_doc_end(&self) -> bool {
        self.rest().starts_with("...")
            && matches!(self.peek_at(3), None | Some(b'\n' | b'\r' | b' ' | b'\t'))
    }

    fn is_doc_start(&self) -> bool {
        self.rest().starts_with("---")
            && matches!(self.peek_at(3), None | Some(b'\n' | b'\r' | b' ' | b'\t'))
    }

    fn parse_document(&mut self) -> Result<Value, Error> {
        if self.src.is_empty() {
            return Err(Error::Empty);
        }
        if self.src.trim().is_empty() {
            return Ok(Value::Nil);
        }
        self.skip_blank_and_comments();
        // Optional %YAML directive
        while self.rest().starts_with('%') {
            while let Some(b) = self.peek() {
                self.pos += 1;
                if b == b'\n' {
                    break;
                }
            }
            self.skip_blank_and_comments();
        }
        if self.rest().starts_with('\u{feff}') {
            return Err(Error::Unsupported("byte order mark".into()));
        }
        if self.is_doc_start() {
            self.pos += 3;
            self.skip_spaces();
            if self.peek() == Some(b'#') {
                while !matches!(self.peek(), None | Some(b'\n')) {
                    self.pos += 1;
                }
            }
        }

        // Check for empty/nil root right after `---`
        let val = if self.eof() {
            Value::Nil
        } else if self.peek() == Some(b'\n') || (self.peek() == Some(b'\r') && self.peek_at(1) == Some(b'\n')) {
            self.consume_line_end()?;
            self.skip_blank_and_comments();
            if self.eof() || self.is_doc_end() {
                Value::Nil
            } else {
                let indent = self.line_indent();
                self.pos += indent;
                self.parse_node(indent as isize, false)?
            }
        } else {
            self.parse_node(-1, true)?
        };

        self.skip_blank_and_comments();
        // Psych.load returns the first document; what follows its end marker
        // or the next `---` is never revived.
        if self.is_doc_end() || self.is_doc_start() {
            return Ok(val);
        }
        if !self.eof() {
            return Err(Error::TrailingContent);
        }
        Ok(val)
    }

    fn parse_props(&mut self) -> Result<Props, Error> {
        let mut props = Props {
            tag: None,
            anchor: None,
        };
        loop {
            self.skip_spaces();
            match self.peek() {
                Some(b'!') => {
                    if props.tag.is_some() {
                        return Err(Error::Syntax("duplicate tag".into()));
                    }
                    let start = self.pos;
                    while let Some(b) = self.peek() {
                        if matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b',' | b']' | b'}') {
                            break;
                        }
                        self.pos += 1;
                    }
                    props.tag = Some(self.src[start..self.pos].to_string());
                }
                Some(b'&') => {
                    if props.anchor.is_some() {
                        return Err(Error::Syntax("duplicate anchor".into()));
                    }
                    self.pos += 1;
                    let start = self.pos;
                    while let Some(b) = self.peek() {
                        if matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b',' | b'[' | b']' | b'{' | b'}') {
                            break;
                        }
                        self.pos += 1;
                    }
                    if self.pos == start {
                        return Err(Error::Syntax("empty anchor".into()));
                    }
                    props.anchor = Some(self.src[start..self.pos].to_string());
                }
                _ => break,
            }
        }
        Ok(props)
    }

    /// Parse a YAML node. `parent_indent` is the indent of the enclosing container
    /// (-1 at document root). `inline` is true when positioned on the same line as
    /// `--- `, `- `, or `key: `.
    fn parse_node(&mut self, parent_indent: isize, inline: bool) -> Result<Value, Error> {
        self.skip_spaces();
        if self.peek() == Some(b'*') {
            self.pos += 1;
            let start = self.pos;
            while let Some(b) = self.peek() {
                if matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b',' | b']' | b'}') {
                    break;
                }
                self.pos += 1;
            }
            let name = &self.src[start..self.pos];
            let val = self
                .anchors
                .get(name)
                .cloned()
                .ok_or_else(|| Error::Syntax(format!("unknown alias *{name}")))?;
            if inline {
                self.consume_line_end()?;
            }
            return Ok(val);
        }

        let start_pos = self.pos;
        let props = self.parse_props()?;
        self.skip_spaces();

        // If properties were followed by newline, the node content begins on the next line.
        if (props.tag.is_some() || props.anchor.is_some())
            && matches!(self.peek(), None | Some(b'\n' | b'\r' | b'#'))
        {
            if props.tag.as_deref() == Some("!ruby/symbol") {
                self.consume_line_end()?;
                let v = Value::Symbol(String::new());
                self.register_anchor(&props.anchor, &v);
                return Ok(v);
            }
            self.consume_line_end()?;
            self.skip_blank_and_comments();
            if self.eof() || self.is_doc_end() {
                let v = self.apply_tag_scalar(props.tag.as_deref(), "", false)?;
                self.register_anchor(&props.anchor, &v);
                return Ok(v);
            }
            let next_indent = self.line_indent();
            // `key: &1` with its block sequence at the key's own indent
            let seq_at_parent = next_indent as isize == parent_indent
                && self.peek_at(next_indent) == Some(b'-')
                && matches!(self.peek_at(next_indent + 1), None | Some(b' ' | b'\n' | b'\r'));
            if (next_indent as isize) <= parent_indent && !seq_at_parent {
                let v = self.apply_tag_scalar(props.tag.as_deref(), "", false)?;
                self.register_anchor(&props.anchor, &v);
                return Ok(v);
            }
            self.pos += next_indent;
            return self.parse_node_body(next_indent, props, false);
        }

        // If properties sit inline on the first key of a block mapping (e.g. `!ruby/symbol '': 1`),
        // rewind so `parse_block_map` attaches them to the key, not the mapping.
        if (props.tag.is_some() || props.anchor.is_some()) && self.looks_like_mapping_key() {
            self.pos = start_pos;
            let col = self.current_col();
            return self.parse_node_body(
                col,
                Props {
                    tag: None,
                    anchor: None,
                },
                inline,
            );
        }

        let col = self.current_col();
        self.parse_node_body(col, props, inline)
    }

    fn register_anchor(&mut self, anchor: &Option<String>, val: &Value) {
        if let Some(a) = anchor {
            self.anchors.insert(a.clone(), val.clone());
        }
    }

    fn parse_node_body(&mut self, col: usize, props: Props, inline: bool) -> Result<Value, Error> {
        let val = match self.peek() {
            None | Some(b'\n' | b'\r' | b'#') => {
                self.consume_line_end()?;
                self.apply_tag_scalar(props.tag.as_deref(), "", false)?
            }
            Some(b'[') => {
                let items = self.parse_flow_seq()?;
                self.consume_line_end()?;
                self.apply_tag_seq(props.tag.as_deref(), items)?
            }
            Some(b'{') => {
                let entries = self.parse_flow_map()?;
                self.consume_line_end()?;
                self.apply_tag_map(props.tag.as_deref(), entries)?
            }
            Some(b'|' | b'>') => {
                let s = self.parse_block_scalar(if inline {
                    // For inline `key: |` or `- |`, the parent indent is the line's indent
                    self.line_start_indent()
                } else {
                    col
                })?;
                self.apply_tag_scalar(props.tag.as_deref(), &s, true)?
            }
            Some(b'-') if matches!(self.peek_at(1), None | Some(b' ' | b'\n' | b'\r')) => {
                let items = self.parse_block_seq(col)?;
                self.apply_tag_seq(props.tag.as_deref(), items)?
            }
            _ => {
                // Could be a block mapping or a scalar!
                // Check if this starts a block mapping entry on the current line.
                if self.looks_like_mapping_key() {
                    let entries = self.parse_block_map(col)?;
                    self.apply_tag_map(props.tag.as_deref(), entries)?
                } else {
                    let (raw, quoted) = self.parse_inline_scalar(col)?;
                    self.apply_tag_scalar(props.tag.as_deref(), &raw, quoted)?
                }
            }
        };
        self.register_anchor(&props.anchor, &val);
        Ok(val)
    }

    fn line_start_indent(&self) -> usize {
        let mut start = self.pos;
        while start > 0 && self.bytes[start - 1] != b'\n' {
            start -= 1;
        }
        let mut n = 0;
        while start + n < self.bytes.len() && self.bytes[start + n] == b' ' {
            n += 1;
        }
        n
    }

    /// Returns true if the current position starts a block mapping key (`key: ...`).
    fn looks_like_mapping_key(&self) -> bool {
        let b = self.bytes;
        let mut i = self.pos;
        if i >= b.len() {
            return false;
        }
        // Skip optional !tag / &anchor properties on the key
        loop {
            while i < b.len() && b[i] == b' ' {
                i += 1;
            }
            if i < b.len() && (b[i] == b'!' || b[i] == b'&') {
                while i < b.len() && !matches!(b[i], b' ' | b'\t' | b'\n' | b'\r') {
                    i += 1;
                }
                continue;
            }
            break;
        }
        if i >= b.len() {
            return false;
        }
        // A colon inside a flow collection belongs to that collection, not
        // to a second block mapping entry on the same line.
        if matches!(b[i], b'{' | b'[') {
            return false;
        }
        let key_start = i;
        if b[i] == b'?' && matches!(b.get(i + 1), None | Some(b' ' | b'\n' | b'\r')) {
            return true;
        }
        if b[i] == b'\'' {
            i += 1;
            while i < b.len() {
                if b[i] == b'\'' {
                    if b.get(i + 1) == Some(&b'\'') {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                if b[i] == b'\n' {
                    return false;
                }
                i += 1;
            }
            while i < b.len() && b[i] == b' ' {
                i += 1;
            }
            return b.get(i) == Some(&b':')
                && matches!(b.get(i + 1), None | Some(b' ' | b'\n' | b'\r'));
        }
        if b[i] == b'"' {
            i += 1;
            while i < b.len() {
                if b[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if b[i] == b'"' {
                    i += 1;
                    break;
                }
                if b[i] == b'\n' {
                    return false;
                }
                i += 1;
            }
            while i < b.len() && b[i] == b' ' {
                i += 1;
            }
            return b.get(i) == Some(&b':')
                && matches!(b.get(i + 1), None | Some(b' ' | b'\n' | b'\r'));
        }
        // Plain key: scan to end of line for `:` followed by space/newline/EOF
        while i < b.len() && b[i] != b'\n' && b[i] != b'\r' {
            if b[i] == b':' && matches!(b.get(i + 1), None | Some(b' ' | b'\n' | b'\r')) {
                // Make sure key isn't empty (`:` alone)
                return i > key_start;
            }
            if b[i] == b'#' && i > key_start && b[i - 1] == b' ' {
                return false;
            }
            i += 1;
        }
        false
    }

    fn parse_block_seq(&mut self, indent: usize) -> Result<Vec<Value>, Error> {
        let mut items = Vec::new();
        loop {
            // Expect `-` at `indent`
            if self.peek() != Some(b'-')
                || !matches!(self.peek_at(1), None | Some(b' ' | b'\n' | b'\r'))
            {
                return Err(Error::Syntax(format!(
                    "expected '-' in sequence at offset {}",
                    self.pos
                )));
            }
            self.pos += 1;
            if self.peek() == Some(b' ') {
                self.pos += 1;
                // Parse inline item (its parent indent is `indent`)
                let item = self.parse_node(indent as isize, true)?;
                items.push(item);
            } else {
                // `-` followed by newline or EOF
                self.consume_line_end()?;
                self.skip_blank_and_comments();
                if self.eof() || self.is_doc_end() {
                    items.push(Value::Nil);
                } else {
                    let next_ind = self.line_indent();
                    if next_ind > indent {
                        self.pos += next_ind;
                        items.push(self.parse_node(indent as isize, false)?);
                    } else {
                        items.push(Value::Nil);
                    }
                }
            }

            self.skip_blank_and_comments();
            if self.eof() || self.is_doc_end() {
                break;
            }
            let next_ind = self.line_indent();
            if next_ind < indent {
                break;
            }
            if next_ind > indent {
                return Err(Error::Syntax(format!(
                    "unexpected indentation {} (expected {}) at offset {}",
                    next_ind, indent, self.pos
                )));
            }
            if self.peek_at(next_ind) == Some(b'-')
                && matches!(self.peek_at(next_ind + 1), None | Some(b' ' | b'\n' | b'\r'))
            {
                self.pos += next_ind;
            } else {
                break;
            }
        }
        Ok(items)
    }

    fn parse_block_map(&mut self, indent: usize) -> Result<Vec<(Value, Value)>, Error> {
        let mut entries = Vec::new();
        loop {
            let key = if self.peek() == Some(b'?')
                && matches!(self.peek_at(1), None | Some(b' ' | b'\n' | b'\r'))
            {
                self.pos += 1;
                if self.peek() == Some(b' ') {
                    self.pos += 1;
                }
                let k = self.parse_node(indent as isize, true)?;
                self.skip_blank_and_comments();
                let next_ind = self.line_indent();
                if next_ind != indent || self.peek_at(next_ind) != Some(b':') {
                    return Err(Error::Syntax("expected ':' for complex mapping key".into()));
                }
                self.pos += next_ind + 1;
                k
            } else {
                self.parse_mapping_key()?
            };

            // Now positioned right after `:`
            if self.peek() == Some(b' ') {
                self.pos += 1;
                // Check if rest of line is empty/comment -> value is Nil or nested block
                let save = self.pos;
                self.skip_spaces();
                if matches!(self.peek(), None | Some(b'\n' | b'\r' | b'#')) {
                    self.consume_line_end()?;
                    let val = self.parse_mapping_value_next_line(indent)?;
                    insert_entry(&mut entries, key, val);
                } else {
                    self.pos = save;
                    // libyaml: "mapping values are not allowed in this context"
                    if self.peek() != Some(b'*') && self.looks_like_mapping_key() {
                        return Err(Error::Syntax(
                            "mapping values are not allowed in this context".into(),
                        ));
                    }
                    let val = self.parse_node(indent as isize, true)?;
                    insert_entry(&mut entries, key, val);
                }
            } else if matches!(self.peek(), None | Some(b'\n' | b'\r')) {
                self.consume_line_end()?;
                let val = self.parse_mapping_value_next_line(indent)?;
                insert_entry(&mut entries, key, val);
            } else {
                return Err(Error::Syntax(format!(
                    "expected space or newline after ':' at offset {}",
                    self.pos
                )));
            }

            self.skip_blank_and_comments();
            if self.eof() || self.is_doc_end() {
                break;
            }
            let next_ind = self.line_indent();
            if next_ind < indent {
                break;
            }
            if next_ind > indent {
                return Err(Error::Syntax(format!(
                    "unexpected indentation {} in mapping (expected {}) at offset {}",
                    next_ind, indent, self.pos
                )));
            }
            // Check if next line is actually another mapping entry (not a sequence `- `)
            let save = self.pos;
            self.pos += next_ind;
            if !self.looks_like_mapping_key() {
                self.pos = save;
                break;
            }
        }
        Ok(entries)
    }

    fn parse_mapping_value_next_line(&mut self, key_indent: usize) -> Result<Value, Error> {
        self.skip_blank_and_comments();
        if self.eof() || self.is_doc_end() {
            return Ok(Value::Nil);
        }
        let next_ind = self.line_indent();
        // A block sequence can sit at the SAME indent as the mapping key!
        if next_ind == key_indent
            && self.peek_at(next_ind) == Some(b'-')
            && matches!(self.peek_at(next_ind + 1), None | Some(b' ' | b'\n' | b'\r'))
        {
            self.pos += next_ind;
            return self.parse_node(key_indent as isize, false);
        }
        if next_ind > key_indent {
            self.pos += next_ind;
            return self.parse_node(key_indent as isize, false);
        }
        Ok(Value::Nil)
    }

    fn parse_mapping_key(&mut self) -> Result<Value, Error> {
        let props = self.parse_props()?;
        self.skip_spaces();
        let (raw, quoted) = match self.peek() {
            Some(b'\'') => (self.parse_single_quoted()?, true),
            Some(b'"') => (self.parse_double_quoted()?, true),
            _ => {
                let start = self.pos;
                while let Some(b) = self.peek() {
                    if b == b':' && matches!(self.peek_at(1), None | Some(b' ' | b'\n' | b'\r')) {
                        break;
                    }
                    if b == b'\n' || b == b'\r' {
                        return Err(Error::Syntax("unterminated mapping key".into()));
                    }
                    self.pos += 1;
                }
                let s = self.src[start..self.pos].trim_end_matches(' ').to_string();
                (s, false)
            }
        };
        self.skip_spaces();
        if self.peek() != Some(b':') {
            return Err(Error::Syntax(format!(
                "expected ':' after mapping key at offset {}",
                self.pos
            )));
        }
        self.pos += 1;
        let v = self.apply_tag_scalar(props.tag.as_deref(), &raw, quoted)?;
        self.register_anchor(&props.anchor, &v);
        Ok(v)
    }

    fn parse_flow_seq(&mut self) -> Result<Vec<Value>, Error> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        loop {
            self.skip_flow_ws();
            if self.peek() == Some(b']') {
                self.pos += 1;
                return Ok(items);
            }
            if self.eof() {
                return Err(Error::Syntax("unclosed flow sequence '['".into()));
            }
            items.push(self.parse_flow_node()?);
            self.skip_flow_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(items);
                }
                _ => return Err(Error::Syntax("expected ',' or ']' in flow sequence".into())),
            }
        }
    }

    fn parse_flow_map(&mut self) -> Result<Vec<(Value, Value)>, Error> {
        self.pos += 1; // '{'
        let mut entries = Vec::new();
        loop {
            self.skip_flow_ws();
            if self.peek() == Some(b'}') {
                self.pos += 1;
                return Ok(entries);
            }
            if self.eof() {
                return Err(Error::Syntax("unclosed flow mapping '{'".into()));
            }
            let key = self.parse_flow_node()?;
            self.skip_flow_ws();
            if self.peek() != Some(b':') {
                return Err(Error::Syntax("expected ':' in flow mapping".into()));
            }
            self.pos += 1;
            self.skip_flow_ws();
            let val = if matches!(self.peek(), Some(b',' | b'}')) {
                Value::Nil
            } else {
                self.parse_flow_node()?
            };
            insert_entry(&mut entries, key, val);
            self.skip_flow_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(entries);
                }
                _ => return Err(Error::Syntax("expected ',' or '}' in flow mapping".into())),
            }
        }
    }

    fn skip_flow_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    fn parse_flow_node(&mut self) -> Result<Value, Error> {
        self.skip_flow_ws();
        let props = self.parse_props()?;
        self.skip_flow_ws();
        let val = match self.peek() {
            Some(b'[') => {
                let items = self.parse_flow_seq()?;
                self.apply_tag_seq(props.tag.as_deref(), items)?
            }
            Some(b'{') => {
                let entries = self.parse_flow_map()?;
                self.apply_tag_map(props.tag.as_deref(), entries)?
            }
            Some(b'\'') => {
                let s = self.parse_single_quoted()?;
                self.apply_tag_scalar(props.tag.as_deref(), &s, true)?
            }
            Some(b'"') => {
                let s = self.parse_double_quoted()?;
                self.apply_tag_scalar(props.tag.as_deref(), &s, true)?
            }
            _ => {
                let start = self.pos;
                while let Some(b) = self.peek() {
                    if matches!(b, b',' | b'[' | b']' | b'{' | b'}' | b'\n' | b'\r') {
                        break;
                    }
                    if b == b':' && matches!(self.peek_at(1), None | Some(b' ' | b',' | b']' | b'}' | b'\n' | b'\r')) {
                        break;
                    }
                    self.pos += 1;
                }
                let raw = self.src[start..self.pos].trim_end_matches([' ', '\t']);
                self.apply_tag_scalar(props.tag.as_deref(), raw, false)?
            }
        };
        self.register_anchor(&props.anchor, &val);
        Ok(val)
    }

    fn parse_inline_scalar(&mut self, min_indent: usize) -> Result<(String, bool), Error> {
        match self.peek() {
            Some(b'\'') => {
                let s = self.parse_single_quoted()?;
                self.consume_line_end()?;
                Ok((s, true))
            }
            Some(b'"') => {
                let s = self.parse_double_quoted()?;
                self.consume_line_end()?;
                Ok((s, true))
            }
            _ => {
                let s = self.parse_plain_scalar(min_indent)?;
                Ok((s, false))
            }
        }
    }

    fn parse_plain_scalar(&mut self, _col: usize) -> Result<String, Error> {
        let base_indent = self.line_start_indent();
        let mut out = String::new();
        let first_line = self.take_plain_line();
        out.push_str(first_line);

        // Multi-line plain scalar continuation (libyaml wraps long plain scalars at 80 cols)
        loop {
            if self.eof() {
                break;
            }
            let save = self.pos;
            let mut empty_lines = 0usize;
            while !self.eof() {
                let line_start = self.pos;
                let ind = self.line_indent();
                if matches!(self.peek_at(ind), Some(b'\n')) {
                    self.pos = line_start + ind + 1;
                    empty_lines += 1;
                    continue;
                }
                if matches!(self.peek_at(ind), Some(b'\r')) && self.peek_at(ind + 1) == Some(b'\n') {
                    self.pos = line_start + ind + 2;
                    empty_lines += 1;
                    continue;
                }
                break;
            }
            if self.eof() || self.is_doc_start() || self.is_doc_end() {
                self.pos = save;
                break;
            }
            let next_ind = self.line_indent();
            if next_ind <= base_indent {
                self.pos = save;
                break;
            }
            // Check it's not a comment or a mapping key or sequence item
            if matches!(self.peek_at(next_ind), Some(b'#')) {
                self.pos = save;
                break;
            }
            self.pos += next_ind;
            if self.looks_like_mapping_key()
                || (self.peek() == Some(b'-')
                    && matches!(self.peek_at(1), None | Some(b' ' | b'\n' | b'\r')))
            {
                self.pos = save;
                break;
            }
            if empty_lines == 0 {
                out.push(' ');
            } else {
                for _ in 0..empty_lines {
                    out.push('\n');
                }
            }
            let cont = self.take_plain_line();
            out.push_str(cont);
        }
        Ok(out)
    }

    fn take_plain_line(&mut self) -> &'a str {
        let start = self.pos;
        let mut end = start;
        while let Some(b) = self.peek() {
            if b == b'\n' {
                self.pos += 1;
                break;
            }
            if b == b'\r' && self.peek_at(1) == Some(b'\n') {
                self.pos += 2;
                break;
            }
            if b == b'#' && self.pos > start && self.bytes[self.pos - 1] == b' ' {
                while let Some(c) = self.peek() {
                    self.pos += 1;
                    if c == b'\n' {
                        break;
                    }
                }
                break;
            }
            self.pos += 1;
            end = self.pos;
        }
        self.src[start..end].trim_end_matches([' ', '\t'])
    }

    fn parse_single_quoted(&mut self) -> Result<String, Error> {
        self.pos += 1; // opening '\''
        let mut out = String::new();
        while !self.eof() {
            match self.peek().unwrap() {
                b'\'' => {
                    self.pos += 1;
                    if self.peek() == Some(b'\'') {
                        self.pos += 1;
                        out.push('\'');
                    } else {
                        return Ok(out);
                    }
                }
                b'\n' | b'\r' => {
                    // YAML single-quoted line folding: trim trailing spaces on previous line,
                    // count newlines: 1 newline -> single space, N>=2 newlines -> N-1 newlines.
                    while out.ends_with([' ', '\t']) {
                        out.pop();
                    }
                    let mut breaks = 0usize;
                    loop {
                        while matches!(self.peek(), Some(b' ' | b'\t')) {
                            self.pos += 1;
                        }
                        if self.peek() == Some(b'\r') && self.peek_at(1) == Some(b'\n') {
                            self.pos += 2;
                            breaks += 1;
                        } else if self.peek() == Some(b'\n') {
                            self.pos += 1;
                            breaks += 1;
                        } else {
                            break;
                        }
                    }
                    if breaks == 1 {
                        out.push(' ');
                    } else {
                        for _ in 0..(breaks - 1) {
                            out.push('\n');
                        }
                    }
                }
                _ => {
                    let ch = self.next_char()?;
                    out.push(ch);
                }
            }
        }
        Err(Error::Syntax("unterminated single-quoted string".into()))
    }

    fn parse_double_quoted(&mut self) -> Result<String, Error> {
        self.pos += 1; // opening '"'
        let mut out = String::new();
        while !self.eof() {
            match self.peek().unwrap() {
                b'"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                b'\\' => {
                    self.pos += 1;
                    let esc = self
                        .peek()
                        .ok_or_else(|| Error::Syntax("unterminated escape in double-quoted string".into()))?;
                    self.pos += 1;
                    match esc {
                        b'0' => out.push('\0'),
                        b'a' => out.push('\x07'),
                        b'b' => out.push('\x08'),
                        b't' | b'\t' => out.push('\t'),
                        b'n' => out.push('\n'),
                        b'v' => out.push('\x0b'),
                        b'f' => out.push('\x0c'),
                        b'r' => out.push('\r'),
                        b'e' => out.push('\x1b'),
                        b' ' => out.push(' '),
                        b'"' => out.push('"'),
                        b'/' => out.push('/'),
                        b'\\' => out.push('\\'),
                        b'N' => out.push('\u{0085}'),
                        b'_' => out.push('\u{00A0}'),
                        b'L' => out.push('\u{2028}'),
                        b'P' => out.push('\u{2029}'),
                        b'x' => out.push(self.parse_hex_char(2)?),
                        b'u' => out.push(self.parse_hex_char(4)?),
                        b'U' => out.push(self.parse_hex_char(8)?),
                        b'\n' => {
                            while matches!(self.peek(), Some(b' ' | b'\t')) {
                                self.pos += 1;
                            }
                        }
                        b'\r' if self.peek() == Some(b'\n') => {
                            self.pos += 1;
                            while matches!(self.peek(), Some(b' ' | b'\t')) {
                                self.pos += 1;
                            }
                        }
                        other => {
                            return Err(Error::Syntax(format!(
                                "invalid escape \\{}",
                                other as char
                            )));
                        }
                    }
                }
                b'\n' | b'\r' => {
                    while out.ends_with([' ', '\t']) {
                        out.pop();
                    }
                    let mut breaks = 0usize;
                    loop {
                        while matches!(self.peek(), Some(b' ' | b'\t')) {
                            self.pos += 1;
                        }
                        if self.peek() == Some(b'\r') && self.peek_at(1) == Some(b'\n') {
                            self.pos += 2;
                            breaks += 1;
                        } else if self.peek() == Some(b'\n') {
                            self.pos += 1;
                            breaks += 1;
                        } else {
                            break;
                        }
                    }
                    if breaks == 1 {
                        out.push(' ');
                    } else {
                        for _ in 0..(breaks - 1) {
                            out.push('\n');
                        }
                    }
                }
                _ => {
                    let ch = self.next_char()?;
                    out.push(ch);
                }
            }
        }
        Err(Error::Syntax("unterminated double-quoted string".into()))
    }

    fn parse_hex_char(&mut self, len: usize) -> Result<char, Error> {
        if self.pos + len > self.bytes.len() {
            return Err(Error::Syntax("truncated hex escape".into()));
        }
        let hex = &self.src[self.pos..self.pos + len];
        self.pos += len;
        let code = u32::from_str_radix(hex, 16)
            .map_err(|_| Error::Syntax(format!("invalid hex escape {hex:?}")))?;
        char::from_u32(code)
            .ok_or_else(|| Error::Syntax(format!("invalid unicode scalar U+{code:X}")))
    }

    fn next_char(&mut self) -> Result<char, Error> {
        let ch = self.rest().chars().next().ok_or(Error::Empty)?;
        self.pos += ch.len_utf8();
        Ok(ch)
    }

    fn parse_block_scalar(&mut self, parent_indent: usize) -> Result<String, Error> {
        let folded = self.peek() == Some(b'>');
        self.pos += 1; // '|' or '>'
        let mut chomp = 0i8; // -1 = strip, 0 = clip, 1 = keep
        let mut explicit_indent: Option<usize> = None;
        loop {
            match self.peek() {
                Some(b'-') if chomp == 0 => {
                    chomp = -1;
                    self.pos += 1;
                }
                Some(b'+') if chomp == 0 => {
                    chomp = 1;
                    self.pos += 1;
                }
                Some(b @ b'1'..=b'9') if explicit_indent.is_none() => {
                    explicit_indent = Some((b - b'0') as usize);
                    self.pos += 1;
                }
                _ => break,
            }
        }
        self.consume_line_end()?;

        let mut content_indent: Option<usize> = explicit_indent.map(|n| parent_indent + n);
        let mut lines: Vec<Option<String>> = Vec::new(); // None = empty line

        while !self.eof() {
            let line_start = self.pos;
            let mut spaces = 0;
            while self.peek_at(spaces) == Some(b' ') {
                spaces += 1;
            }
            let at_eol = matches!(self.peek_at(spaces), None | Some(b'\n' | b'\r'));
            if at_eol {
                self.pos = line_start + spaces;
                if self.peek() == Some(b'\r') && self.peek_at(1) == Some(b'\n') {
                    self.pos += 2;
                } else if self.peek() == Some(b'\n') {
                    self.pos += 1;
                }
                lines.push(None);
                continue;
            }

            let ind = match content_indent {
                Some(i) => i,
                None => {
                    if spaces <= parent_indent && parent_indent > 0 {
                        self.pos = line_start;
                        break;
                    }
                    if spaces == 0 && (self.is_doc_start() || self.is_doc_end()) {
                        self.pos = line_start;
                        break;
                    }
                    content_indent = Some(spaces);
                    spaces
                }
            };

            if spaces < ind {
                self.pos = line_start;
                break;
            }

            self.pos = line_start + ind;
            let content_start = self.pos;
            while let Some(b) = self.peek() {
                if b == b'\n' || b == b'\r' {
                    break;
                }
                self.pos += 1;
            }
            let line_str = self.src[content_start..self.pos].to_string();
            if self.peek() == Some(b'\r') && self.peek_at(1) == Some(b'\n') {
                self.pos += 2;
            } else if self.peek() == Some(b'\n') {
                self.pos += 1;
            }
            lines.push(Some(line_str));
        }

        // Count trailing empty lines
        let mut trailing_empty = 0usize;
        while lines.last() == Some(&None) {
            lines.pop();
            trailing_empty += 1;
        }

        let mut out = String::new();
        if !folded {
            for (i, line) in lines.iter().enumerate() {
                if i > 0 {
                    out.push('\n');
                }
                if let Some(s) = line {
                    out.push_str(s);
                }
            }
        } else {
            let mut prev_more_indented = false;
            let mut pending_empty = 0usize;
            for (i, line) in lines.iter().enumerate() {
                match line {
                    None => pending_empty += 1,
                    Some(s) => {
                        let more_indented = s.starts_with([' ', '\t']);
                        if i > 0 {
                            if pending_empty > 0 {
                                for _ in 0..pending_empty {
                                    out.push('\n');
                                }
                                if more_indented || prev_more_indented {
                                    out.push('\n');
                                }
                            } else if more_indented || prev_more_indented {
                                out.push('\n');
                            } else {
                                out.push(' ');
                            }
                        }
                        pending_empty = 0;
                        out.push_str(s);
                        prev_more_indented = more_indented;
                    }
                }
            }
        }

        if !lines.is_empty() || chomp == 1 {
            match chomp {
                -1 => {}
                0 => {
                    if !lines.is_empty() {
                        out.push('\n');
                    }
                }
                1 => {
                    if !lines.is_empty() {
                        out.push('\n');
                    }
                    for _ in 0..trailing_empty {
                        out.push('\n');
                    }
                }
                _ => unreachable!(),
            }
        }

        Ok(out)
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
            Some("!!null") | Some("tag:yaml.org,2002:null") => Ok(Value::Nil),
            Some("!ruby/symbol") | Some("!ruby/sym") => Ok(Value::Symbol(raw.to_string())),
            Some("!ruby/object:BigDecimal") => {
                parse_bigdecimal(raw)?;
                Ok(Value::BigDecimal(raw.to_string()))
            }
            Some("!ruby/object:DateTime") => {
                let t = parse_time(raw).ok_or_else(|| {
                    Error::InvalidScalar(format!("invalid DateTime scalar {raw:?}"))
                })?;
                Ok(Value::DateTime(t))
            }
            Some("!binary") | Some("tag:yaml.org,2002:binary") => {
                let cleaned: String = raw.chars().filter(|c| !c.is_ascii_whitespace()).collect();
                let decoded = base64::engine::general_purpose::STANDARD
                    .decode(&cleaned)
                    .map_err(|_| Error::InvalidScalar(format!("invalid base64 in !binary")))?;
                Ok(Value::Binary(decoded))
            }
            Some("!ruby/regexp") => Err(Error::Disallowed("Regexp".into())),
            Some(t) => Err(Error::Unsupported(format!("scalar tag {t}"))),
        }
    }

    fn apply_tag_seq(&self, tag: Option<&str>, items: Vec<Value>) -> Result<Value, Error> {
        match tag {
            None | Some("!!seq") | Some("!ruby/array") => Ok(Value::Array(items)),
            Some(t) => Err(Error::Unsupported(format!("sequence tag {t}"))),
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
                Ok(Value::Object {
                    class,
                    ivars: entries,
                })
            }
            Some(t) => Err(Error::Unsupported(format!("mapping tag {t}"))),
        }
    }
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
        return Ok(Value::Int(n));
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
    if !valid_date(year, month, day) {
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
    if hour > 23 || min > 59 || sec > 60 {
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
        let (tzh, tzm) = if let Some((h, m)) = tz.split_once(':') {
            (h, m)
        } else if tz.len() <= 2 {
            (tz, "0")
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
        if h > 23 || m > 59 {
            return None;
        }
        (false, sign * (h * 3600 + m * 60))
    };

    Some(Time {
        year,
        month,
        day,
        hour,
        min,
        sec,
        nsec,
        utc,
        utc_offset,
    })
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

fn parse_psych_int(s: &str) -> Option<i64> {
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
        return Some(0);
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
    if neg {
        if radix == 10 {
            format!("-{clean}").parse::<i64>().ok()
        } else {
            let v = u64::from_str_radix(&clean, radix).ok()?;
            i64::try_from(-(v as i128)).ok()
        }
    } else {
        i64::from_str_radix(&clean, radix).ok()
    }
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
}

impl Emitter {
    fn new() -> Self {
        Self {
            out: String::new(),
            col: 0,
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

    fn emit_document(&mut self, value: &Value) {
        self.push_str("---");
        match value {
            Value::Array(items) if !items.is_empty() => {
                self.push_char('\n');
                self.emit_block_seq(items, 0, false);
            }
            Value::Hash(entries) if !entries.is_empty() => {
                self.push_char('\n');
                self.emit_block_map(entries, 0, false);
            }
            Value::HashWithIndifferentAccess(entries) if !entries.is_empty() => {
                self.push_str(" !ruby/hash:ActiveSupport::HashWithIndifferentAccess\n");
                self.emit_block_map(entries, 0, false);
            }
            Value::Object { class, ivars } if !ivars.is_empty() => {
                self.push_str(" !ruby/object:");
                self.push_str(class);
                self.push_char('\n');
                self.emit_block_map(ivars, 0, false);
            }
            _ => {
                self.push_char(' ');
                self.emit_inline_value(value, 0, false);
                self.push_char('\n');
            }
        }
    }

    fn emit_inline_value(&mut self, value: &Value, indent: usize, is_key: bool) {
        match value {
            Value::Nil if is_key => self.push_str("! ''"),
            Value::Nil => {}
            Value::Bool(b) => self.push_str(if *b { "true" } else { "false" }),
            Value::Int(n) => {
                let s = n.to_string();
                self.push_str(&s);
            }
            Value::Float(x) => {
                let s = format_ruby_float(*x);
                self.push_str(&s);
            }
            Value::BigDecimal(dump) => {
                self.push_str("!ruby/object:BigDecimal ");
                self.push_str(dump);
            }
            Value::Date(d) => {
                let mut s = String::new();
                let _ = write!(s, "{:04}-{:02}-{:02}", d.year, d.month, d.day);
                self.push_str(&s);
            }
            Value::Time(t) => {
                let s = format_ruby_time(t);
                self.push_str(&s);
            }
            Value::DateTime(t) => {
                self.push_str("!ruby/object:DateTime ");
                let s = format_ruby_time(t);
                self.push_str(&s);
            }
            Value::Symbol(sym) => {
                if sym.is_empty() {
                    if is_key {
                        self.push_str("!ruby/symbol ''");
                    } else {
                        self.push_str("!ruby/symbol ");
                    }
                } else {
                    let s = format!(":{sym}");
                    self.emit_scalar(&s, None, ScalarStyle::Any, indent, is_key);
                }
            }
            Value::Binary(bytes) => {
                let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
                self.emit_scalar(&b64, Some("!binary"), ScalarStyle::Literal, indent, is_key);
            }
            Value::Str(s) => {
                let (tag, style) = psych_string_style(s);
                self.emit_scalar(s, tag, style, indent, is_key);
            }
            Value::Array(items) if items.is_empty() => self.push_str("[]"),
            Value::Hash(entries) if entries.is_empty() => self.push_str("{}"),
            Value::HashWithIndifferentAccess(entries) if entries.is_empty() => {
                self.push_str("!ruby/hash:ActiveSupport::HashWithIndifferentAccess {}");
            }
            Value::Object { class, ivars } if ivars.is_empty() => {
                self.push_str("!ruby/object:");
                self.push_str(class);
                self.push_str(" {}");
            }
            _ => unreachable!("non-empty collections handled by block emitters"),
        }
    }

    fn emit_block_seq(&mut self, items: &[Value], indent: usize, first_inline: bool) {
        for (i, item) in items.iter().enumerate() {
            if i > 0 || !first_inline {
                self.push_indent(indent);
            }
            self.push_str("- ");
            match item {
                Value::Array(sub) if !sub.is_empty() => {
                    self.emit_block_seq(sub, indent + BEST_INDENT, true);
                }
                Value::Hash(sub) if !sub.is_empty() => {
                    self.emit_block_map(sub, indent + BEST_INDENT, true);
                }
                Value::HashWithIndifferentAccess(sub) if !sub.is_empty() => {
                    self.push_str("!ruby/hash:ActiveSupport::HashWithIndifferentAccess\n");
                    self.emit_block_map(sub, indent + BEST_INDENT, false);
                }
                Value::Object { class, ivars } if !ivars.is_empty() => {
                    self.push_str("!ruby/object:");
                    self.push_str(class);
                    self.push_char('\n');
                    self.emit_block_map(ivars, indent + BEST_INDENT, false);
                }
                _ => {
                    self.emit_inline_value(item, indent, false);
                    self.push_char('\n');
                }
            }
        }
    }

    fn emit_block_map(&mut self, entries: &[(Value, Value)], indent: usize, first_inline: bool) {
        for (i, (k, v)) in entries.iter().enumerate() {
            if i > 0 || !first_inline {
                self.push_indent(indent);
            }
            self.emit_inline_value(k, indent, true);
            self.push_char(':');
            match v {
                Value::Array(sub) if !sub.is_empty() => {
                    self.push_char('\n');
                    // libyaml: sequence under mapping key stays at the same indent!
                    self.emit_block_seq(sub, indent, false);
                }
                Value::Hash(sub) if !sub.is_empty() => {
                    self.push_char('\n');
                    self.emit_block_map(sub, indent + BEST_INDENT, false);
                }
                Value::HashWithIndifferentAccess(sub) if !sub.is_empty() => {
                    self.push_str(" !ruby/hash:ActiveSupport::HashWithIndifferentAccess\n");
                    self.emit_block_map(sub, indent + BEST_INDENT, false);
                }
                Value::Object { class, ivars } if !ivars.is_empty() => {
                    self.push_str(" !ruby/object:");
                    self.push_str(class);
                    self.push_char('\n');
                    self.emit_block_map(ivars, indent + BEST_INDENT, false);
                }
                _ => {
                    self.push_char(' ');
                    self.emit_inline_value(v, indent, false);
                    self.push_char('\n');
                }
            }
        }
    }

    fn emit_scalar(
        &mut self,
        s: &str,
        tag: Option<&str>,
        requested: ScalarStyle,
        indent: usize,
        is_key: bool,
    ) {
        if let Some(t) = tag {
            self.push_str(t);
            self.push_char(' ');
        }

        let info = analyze_scalar(s);
        let style = select_scalar_style(requested, &info, is_key);

        match style {
            ScalarStyle::Plain => self.write_plain(s, indent),
            ScalarStyle::SingleQuoted => self.write_single_quoted(s, indent),
            ScalarStyle::DoubleQuoted => self.write_double_quoted(s, indent),
            ScalarStyle::Literal => self.write_literal(s, indent),
            ScalarStyle::Any => unreachable!(),
        }
    }

    fn write_plain(&mut self, s: &str, indent: usize) {
        let mut spaces = false;
        let wrap_indent = indent + BEST_INDENT;
        let bytes = s.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let ch = s[i..].chars().next().unwrap();
            let clen = ch.len_utf8();
            if ch == ' ' {
                if !spaces && self.col > BEST_WIDTH && i + clen < bytes.len() && bytes[i + clen] != b' ' {
                    self.push_char('\n');
                    self.push_indent(wrap_indent);
                } else {
                    self.push_char(' ');
                }
                spaces = true;
            } else {
                self.push_char(ch);
                spaces = false;
            }
            i += clen;
        }
    }

    fn write_single_quoted(&mut self, s: &str, indent: usize) {
        let wrap_indent = indent + BEST_INDENT;
        self.push_char('\'');
        let mut spaces = false;
        let mut breaks = false;
        let bytes = s.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let ch = s[i..].chars().next().unwrap();
            let clen = ch.len_utf8();
            if ch == ' ' {
                if !spaces
                    && self.col > BEST_WIDTH
                    && i > 0
                    && i + clen < bytes.len()
                    && bytes[i + clen] != b' '
                {
                    self.push_char('\n');
                    self.push_indent(wrap_indent);
                } else {
                    self.push_char(' ');
                }
                spaces = true;
            } else if ch == '\n' {
                if !breaks {
                    self.push_char('\n');
                }
                self.push_char('\n');
                self.push_indent(wrap_indent);
                breaks = true;
            } else {
                if ch == '\'' {
                    self.push_str("''");
                } else {
                    self.push_char(ch);
                }
                spaces = false;
                breaks = false;
            }
            i += clen;
        }
        self.push_char('\'');
    }

    fn write_double_quoted(&mut self, s: &str, indent: usize) {
        let wrap_indent = indent + BEST_INDENT;
        self.push_char('"');
        let bytes = s.as_bytes();
        let mut i = 0;
        let mut spaces = false;
        while i < bytes.len() {
            let ch = s[i..].chars().next().unwrap();
            let clen = ch.len_utf8();
            let escaped = match ch {
                '\0' => Some("\\0".to_string()),
                '\x07' => Some("\\a".to_string()),
                '\x08' => Some("\\b".to_string()),
                '\t' => Some("\\t".to_string()),
                '\n' => Some("\\n".to_string()),
                '\x0b' => Some("\\v".to_string()),
                '\x0c' => Some("\\f".to_string()),
                '\r' => Some("\\r".to_string()),
                '\x1b' => Some("\\e".to_string()),
                '"' => Some("\\\"".to_string()),
                '\\' => Some("\\\\".to_string()),
                '\u{0085}' => Some("\\N".to_string()),
                '\u{00A0}' => Some("\\_".to_string()),
                '\u{2028}' => Some("\\L".to_string()),
                '\u{2029}' => Some("\\P".to_string()),
                c if !is_libyaml_printable(c) => {
                    let cp = c as u32;
                    if cp <= 0xFF {
                        Some(format!("\\x{cp:02X}"))
                    } else if cp <= 0xFFFF {
                        Some(format!("\\u{cp:04X}"))
                    } else {
                        Some(format!("\\U{cp:08X}"))
                    }
                }
                _ => None,
            };
            // libyaml `yaml_emitter_write_double_quoted_scalar`: fold at the first
            // space of a run once past the width (never the first or last
            // character); a `\` keeps a following space from being folded away
            if let Some(esc) = escaped {
                self.push_str(&esc);
                spaces = false;
            } else if ch == ' ' {
                if !spaces && self.col > BEST_WIDTH && i != 0 && i + clen != bytes.len() {
                    self.push_char('\n');
                    self.push_indent(wrap_indent);
                    if bytes[i + clen] == b' ' {
                        self.push_char('\\');
                    }
                } else {
                    self.push_char(ch);
                }
                spaces = true;
            } else {
                self.push_char(ch);
                spaces = false;
            }
            i += clen;
        }
        self.push_char('"');
    }

    fn write_literal(&mut self, s: &str, indent: usize) {
        let block_indent = indent + BEST_INDENT;
        self.push_char('|');
        // Explicit indentation indicator if the first character is a space or newline
        if s.starts_with([' ', '\n']) {
            self.push_char('2');
        }
        // Chomping indicator
        if !s.ends_with('\n') {
            self.push_char('-');
        } else if s.ends_with("\n\n") || s == "\n" {
            self.push_char('+');
        }

        // Split lines preserving trailing empty lines
        let content = s.strip_suffix('\n').unwrap_or(s);
        for line in content.split('\n') {
            self.push_char('\n');
            if !line.is_empty() {
                self.push_indent(block_indent);
                self.push_str(line);
            }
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
                self.push_char('\n');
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
                self.push_str(" !ruby/object:");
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
            RubyValue::Nil => {}
            RubyValue::Bool(b) => self.push_str(if *b { "true" } else { "false" }),
            RubyValue::UInt(n) => self.push_str(&n.to_string()),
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
                let _ = write!(s, "{:04}-{:02}-{:02}", d.year, d.month, d.day);
                self.push_str(&s);
            }
            RubyValue::Time(t) => {
                let s = format_ruby_time(t);
                self.push_str(&s);
            }
            RubyValue::DateTime(t) => {
                self.push_str("!ruby/object:DateTime ");
                let s = format_ruby_time(t);
                self.push_str(&s);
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
                    self.emit_scalar(&s, None, ScalarStyle::Any, indent, is_key);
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
                self.push_str("!ruby/object:");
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
                        self.push_str(" !ruby/object:");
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
                self.push_str("!ruby/object:");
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
                self.push_char('\n');
            }
        }
    }

    fn emit_ruby_block_map(&mut self, entries: &[(RubyValue, RubyValue)], indent: usize, first_inline: bool) {
        for (i, (k, v)) in entries.iter().enumerate() {
            if i > 0 || !first_inline {
                self.push_indent(indent);
            }
            if is_ruby_block_value(k) {
                self.push_str("? ");
                self.emit_ruby_seq_or_key_item(k, indent);
                self.push_indent(indent);
                self.push_char(':');
            } else {
                self.emit_ruby_inline_value(k, indent, true);
                self.push_char(':');
            }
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
                    self.push_char('\n');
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

/// libyaml 0.2.2 `IS_PRINTABLE` (for Unicode BMP printable characters).
fn is_libyaml_printable(c: char) -> bool {
    let cp = c as u32;
    matches!(cp, 0x20..=0x7E | 0xA0..=0xD7FF | 0xE000..=0xFFFD)
}

struct ScalarInfo {
    block_plain_allowed: bool,
    single_quoted_allowed: bool,
    block_allowed: bool,
    len_bytes: usize,
    multiline: bool,
}

/// Mirrors libyaml 0.2.2 `yaml_emitter_analyze_scalar`.
fn analyze_scalar(s: &str) -> ScalarInfo {
    if s.is_empty() {
        return ScalarInfo {
            block_plain_allowed: false,
            single_quoted_allowed: true,
            block_allowed: false,
            len_bytes: 0,
            multiline: false,
        };
    }

    let mut block_indicators = false;
    let mut line_breaks = false;
    let mut special_characters = false;
    let mut leading_space = false;
    let mut leading_break = false;
    let mut trailing_space = false;
    let mut trailing_break = false;
    let mut break_space = false;
    let mut space_break = false;

    let bytes = s.as_bytes();
    if bytes.starts_with(b"---") || bytes.starts_with(b"...") {
        block_indicators = true;
    }

    let mut preceeded_by_whitespace = true;
    let mut i = 0;
    while i < bytes.len() {
        let ch = s[i..].chars().next().unwrap();
        let clen = ch.len_utf8();
        let next = if i + clen < bytes.len() {
            s[i + clen..].chars().next()
        } else {
            None
        };
        let followed_by_whitespace = next.is_none() || matches!(next, Some(' ' | '\t' | '\n' | '\r'));

        if i == 0 {
            if matches!(
                ch,
                '#' | ',' | '[' | ']' | '{' | '}' | '&' | '*' | '!' | '|' | '>' | '\'' | '"' | '%' | '@' | '`'
            ) {
                block_indicators = true;
            }
            if matches!(ch, '?' | ':') && followed_by_whitespace {
                block_indicators = true;
            }
            if ch == '-' && followed_by_whitespace {
                block_indicators = true;
            }
        } else {
            if ch == ':' && followed_by_whitespace {
                block_indicators = true;
            }
            if ch == '#' && preceeded_by_whitespace {
                block_indicators = true;
            }
        }

        if ch == '\n' {
            line_breaks = true;
        } else if !is_libyaml_printable(ch) {
            special_characters = true;
        }

        if ch == ' ' {
            if i == 0 {
                leading_space = true;
            }
            if i + clen == bytes.len() {
                trailing_space = true;
            }
            if next == Some('\n') {
                space_break = true;
            }
        } else if ch == '\n' {
            if i == 0 {
                leading_break = true;
            }
            if i + clen == bytes.len() {
                trailing_break = true;
            }
            if next == Some(' ') {
                break_space = true;
            }
        }

        preceeded_by_whitespace = matches!(ch, ' ' | '\t' | '\n' | '\r');
        i += clen;
    }

    let mut block_plain_allowed = true;
    let mut single_quoted_allowed = true;
    let mut block_allowed = true;

    if leading_space || leading_break || trailing_space || trailing_break {
        block_plain_allowed = false;
    }
    if trailing_space || s.bytes().all(|b| b == b'\n') {
        block_allowed = false;
    }
    if break_space {
        block_plain_allowed = false;
        single_quoted_allowed = false;
    }
    if space_break || special_characters {
        block_plain_allowed = false;
        single_quoted_allowed = false;
        block_allowed = false;
    }
    if line_breaks {
        block_plain_allowed = false;
    }
    if block_indicators {
        block_plain_allowed = false;
    }

    ScalarInfo {
        block_plain_allowed,
        single_quoted_allowed,
        block_allowed,
        len_bytes: bytes.len(),
        multiline: line_breaks,
    }
}

fn select_scalar_style(requested: ScalarStyle, info: &ScalarInfo, is_key: bool) -> ScalarStyle {
    let style = match requested {
        ScalarStyle::Any => ScalarStyle::Plain,
        s => s,
    };
    let allow_plain = info.block_plain_allowed && (!is_key || (info.len_bytes <= 128 && !info.multiline));
    let allow_single = info.single_quoted_allowed && (!is_key || (info.len_bytes <= 128 && !info.multiline));
    let allow_block = info.block_allowed && !is_key;

    match style {
        ScalarStyle::Plain => {
            if allow_plain {
                ScalarStyle::Plain
            } else if allow_single {
                ScalarStyle::SingleQuoted
            } else {
                ScalarStyle::DoubleQuoted
            }
        }
        ScalarStyle::SingleQuoted => {
            if allow_single {
                ScalarStyle::SingleQuoted
            } else {
                ScalarStyle::DoubleQuoted
            }
        }
        ScalarStyle::Literal => {
            if allow_block {
                ScalarStyle::Literal
            } else {
                ScalarStyle::DoubleQuoted
            }
        }
        ScalarStyle::DoubleQuoted => ScalarStyle::DoubleQuoted,
        ScalarStyle::Any => unreachable!(),
    }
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
    let abs = x.abs();
    // Ruby switches to scientific notation for abs < 1e-4 or abs >= 1e15
    if !(1e-4..1e15).contains(&abs) {
        let s = format!("{x:e}");
        // Rust formats `1.5e-10` or `1e-10`; Ruby always includes `.0` if mantissa has no dot
        if let Some((mant, exp)) = s.split_once('e') {
            let mant = if mant.contains('.') {
                mant.to_string()
            } else {
                format!("{mant}.0")
            };
            let exp_str = if let Some(neg) = exp.strip_prefix('-') {
                format!("-{:02}", neg.parse::<u32>().unwrap_or(0))
            } else {
                format!("+{:02}", exp.parse::<u32>().unwrap_or(0))
            };
            return format!("{mant}e{exp_str}");
        }
        return s;
    }
    format!("{x:?}")
}

fn format_ruby_time(t: &Time) -> String {
    if t.utc {
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:09} Z",
            t.year, t.month, t.day, t.hour, t.min, t.sec, t.nsec
        )
    } else {
        let sign = if t.utc_offset < 0 { '-' } else { '+' };
        let abs = t.utc_offset.unsigned_abs();
        let hh = abs / 3600;
        let mm = (abs % 3600) / 60;
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:09} {}{:02}:{:02}",
            t.year, t.month, t.day, t.hour, t.min, t.sec, t.nsec, sign, hh, mm
        )
    }
}

#[cfg(test)]
mod flow_tests {
    use super::*;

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
