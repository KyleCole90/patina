//! Ordered YAML value manipulation matching Ruby's Psych + I18nTasks::HashExtensions.
use canvas_core::yaml::Value;
use std::collections::HashMap;

/// Insertion-order-preserving map with O(1) lookup, matching Ruby's Hash.
#[derive(Clone, Debug)]
pub struct OrderedMap<V> {
    entries: Vec<(String, V)>,
    index: HashMap<String, usize>,
}

impl<V> Default for OrderedMap<V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<V> OrderedMap<V> {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            index: HashMap::new(),
        }
    }

    pub fn insert(&mut self, key: String, val: V) {
        if let Some(&pos) = self.index.get(&key) {
            self.entries[pos].1 = val;
        } else {
            let pos = self.entries.len();
            self.index.insert(key.clone(), pos);
            self.entries.push((key, val));
        }
    }

    pub fn get(&self, key: &str) -> Option<&V> {
        self.index.get(key).map(|&pos| &self.entries[pos].1)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.index.contains_key(key)
    }

    pub fn retain<F>(&mut self, mut f: F)
    where
        F: FnMut(&str, &V) -> bool,
    {
        self.entries.retain(|(k, v)| f(k, v));
        self.index.clear();
        for (i, (k, _)) in self.entries.iter().enumerate() {
            self.index.insert(k.clone(), i);
        }
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|(k, _)| k.as_str())
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &V)> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v))
    }

    pub fn into_iter(self) -> std::vec::IntoIter<(String, V)> {
        self.entries.into_iter()
    }
}

/// Convert a YAML scalar key to its Ruby `#{k}` string form.
pub fn key_to_string(v: &Value) -> String {
    match v {
        Value::Str(s) | Value::Symbol(s) | Value::BigDecimal(s) => s.clone(),
        Value::Nil => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Int(i) => i.to_string(),
        Value::BigInt(i) => i.to_string(),
        Value::Float(f) => format_ruby_float_to_s(*f),
        Value::Date(d) => format!("{:04}-{:02}-{:02}", d.year, d.month, d.day),
        other => format!("{other:?}"),
    }
}

/// Convert any YAML scalar value to Ruby's `.to_s`.
pub fn ruby_to_s(v: &Value) -> String {
    match v {
        Value::Str(s) | Value::Symbol(s) | Value::BigDecimal(s) => s.clone(),
        Value::Nil => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Int(i) => i.to_string(),
        Value::BigInt(i) => i.to_string(),
        Value::Float(f) => format_ruby_float_to_s(*f),
        Value::Date(d) => format!("{:04}-{:02}-{:02}", d.year, d.month, d.day),
        Value::Binary(b) => String::from_utf8_lossy(b).into_owned(),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(ruby_inspect).collect();
            format!("[{}]", parts.join(", "))
        }
        other => format!("{other:?}"),
    }
}

fn ruby_inspect(v: &Value) -> String {
    match v {
        Value::Str(s) => format!("{s:?}"),
        Value::Nil => "nil".into(),
        Value::Bool(b) => b.to_string(),
        Value::Int(i) => i.to_string(),
        Value::BigInt(i) => i.to_string(),
        Value::Float(f) => format_ruby_float_to_s(*f),
        Value::Symbol(s) => format!(":{s}"),
        other => ruby_to_s(other),
    }
}

fn format_ruby_float_to_s(f: f64) -> String {
    if f.is_nan() {
        return "NaN".into();
    }
    if f.is_infinite() {
        return if f.is_sign_negative() {
            "-Infinity".into()
        } else {
            "Infinity".into()
        };
    }
    let s = format!("{f}");
    if s.contains('.') || s.contains('e') || s.contains('E') {
        s
    } else {
        format!("{s}.0")
    }
}

/// `Hash#flatten_keys` from `I18nTasks::HashExtensions`.
pub fn flatten_keys(value: &Value) -> OrderedMap<Value> {
    let mut out = OrderedMap::new();
    flatten_into(value, "", &mut out);
    out
}

fn flatten_into(value: &Value, prefix: &str, out: &mut OrderedMap<Value>) {
    if let Some(entries) = value.as_hash() {
        for (k, v) in entries {
            let ks = key_to_string(k);
            let full = if prefix.is_empty() {
                ks
            } else {
                format!("{prefix}{ks}")
            };
            if v.as_hash().is_some() {
                flatten_into(v, &format!("{full}."), out);
            } else {
                out.insert(full, v.clone());
            }
        }
    }
}

/// `Hash#expand_keys` from `I18nTasks::HashExtensions`, O(N) via indexed tree.
pub fn expand_keys(flat: &OrderedMap<Value>) -> Value {
    enum Node {
        Map(OrderedMap<Node>),
        Leaf(Value),
    }

    fn insert_path(node: &mut OrderedMap<Node>, parts: &[&str], val: Value) {
        if parts.is_empty() {
            return;
        }
        if parts.len() == 1 {
            node.insert(parts[0].to_string(), Node::Leaf(val));
            return;
        }
        let head = parts[0];
        let needs_map = !matches!(node.get(head), Some(Node::Map(_)));
        if needs_map {
            node.insert(head.to_string(), Node::Map(OrderedMap::new()));
        }
        if let Some(&pos) = node.index.get(head)
            && let Node::Map(child) = &mut node.entries[pos].1
        {
            insert_path(child, &parts[1..], val);
        }
    }

    fn into_value(map: OrderedMap<Node>) -> Value {
        Value::Hash(
            map.into_iter()
                .map(|(k, v)| {
                    let val = match v {
                        Node::Map(m) => into_value(m),
                        Node::Leaf(leaf) => leaf,
                    };
                    (Value::Str(k), val)
                })
                .collect(),
        )
    }

    let mut root = OrderedMap::new();
    for (k, v) in flat.iter() {
        // Ruby's `k.split(".")` drops trailing empty fields.
        let mut parts: Vec<&str> = k.split('.').collect();
        while parts.last() == Some(&"") {
            parts.pop();
        }
        if !parts.is_empty() {
            insert_path(&mut root, &parts, v.clone());
        }
    }
    into_value(root)
}

/// `Hash#deep_merge!` matching ActiveSupport semantics (in-place key position preserved).
pub fn deep_merge(dest: &mut Value, src: Value) {
    let src_entries = match src {
        Value::Hash(e) | Value::HashWithIndifferentAccess(e) => e,
        other => {
            *dest = other;
            return;
        }
    };

    let dest_entries = match dest {
        Value::Hash(e) | Value::HashWithIndifferentAccess(e) => e,
        _ => {
            *dest = Value::Hash(src_entries);
            return;
        }
    };

    let mut index: HashMap<String, usize> = HashMap::with_capacity(dest_entries.len());
    for (i, (k, _)) in dest_entries.iter().enumerate() {
        if let Value::Str(s) = k {
            index.insert(s.clone(), i);
        }
    }

    for (k, v) in src_entries {
        let existing_pos = match &k {
            Value::Str(s) => index.get(s).copied(),
            _ => dest_entries.iter().position(|(dk, _)| *dk == k),
        };
        if let Some(pos) = existing_pos {
            if dest_entries[pos].1.as_hash().is_some() && v.as_hash().is_some() {
                deep_merge(&mut dest_entries[pos].1, v);
            } else {
                dest_entries[pos].1 = v;
            }
        } else {
            let pos = dest_entries.len();
            if let Value::Str(s) = &k {
                index.insert(s.clone(), pos);
            }
            dest_entries.push((k, v));
        }
    }
}

/// Look up a nested path of string keys inside a `Value::Hash`.
pub fn dig<'a>(mut value: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    for &key in keys {
        value = value.get(key)?;
    }
    Some(value)
}

/// Mutable lookup of a top-level string key in a `Value::Hash`.
pub fn get_mut<'a>(value: &'a mut Value, key: &str) -> Option<&'a mut Value> {
    match value {
        Value::Hash(entries) | Value::HashWithIndifferentAccess(entries) => {
            entries.iter_mut().find_map(|(k, v)| match k {
                Value::Str(s) | Value::Symbol(s) if s == key => Some(v),
                _ => None,
            })
        }
        _ => None,
    }
}

/// Set or append a string key on a `Value::Hash`.
pub fn hash_set(value: &mut Value, key: String, val: Value) {
    if let Value::Hash(entries) | Value::HashWithIndifferentAccess(entries) = value {
        if let Some(slot) = entries
            .iter_mut()
            .find(|(k, _)| matches!(k, Value::Str(s) if s == &key))
        {
            slot.1 = val;
        } else {
            entries.push((Value::Str(key), val));
        }
    }
}

/// Build a nested single-key hash `keys.reverse.inject(value) { |v, k| { k => v } }`.
pub fn nest_key(keys: &[&str], value: Value) -> Value {
    keys.iter().rev().fold(value, |acc, &k| {
        Value::Hash(vec![(Value::Str(k.to_string()), acc)])
    })
}

/// `Utf8Cleaner.recursively_strip_invalid_utf8!(value, force_utf8: true)`.
///
/// Valid UTF-8 strings (`Value::Str`) are untouched (matching `object.valid_encoding?`).
/// Non-UTF-8 binary blobs (`Value::Binary`) are decoded with invalid sequences dropped
/// and `\b` / `\x7F` stripped, matching `Utf8Cleaner.strip_invalid_utf8`.
pub fn recursively_strip_invalid_utf8(value: &mut Value) {
    match value {
        Value::Hash(entries) | Value::HashWithIndifferentAccess(entries) => {
            for (_, v) in entries {
                recursively_strip_invalid_utf8(v);
            }
        }
        Value::Array(items) => {
            for v in items {
                recursively_strip_invalid_utf8(v);
            }
        }
        Value::Binary(bytes) => {
            let cleaned = strip_invalid_utf8(bytes);
            *value = Value::Str(cleaned);
        }
        _ => {}
    }
}

pub fn strip_invalid_utf8(bytes: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    let mut out = String::with_capacity(bytes.len());
    let mut rest = bytes;
    while !rest.is_empty() {
        match std::str::from_utf8(rest) {
            Ok(valid) => {
                for ch in valid.chars() {
                    if ch != '\x08' && ch != '\x7f' {
                        out.push(ch);
                    }
                }
                break;
            }
            Err(err) => {
                let valid = &rest[..err.valid_up_to()];
                if let Ok(s) = std::str::from_utf8(valid) {
                    for ch in s.chars() {
                        if ch != '\x08' && ch != '\x7f' {
                            out.push(ch);
                        }
                    }
                }
                let skip = err.error_len().unwrap_or(rest.len() - err.valid_up_to());
                rest = &rest[err.valid_up_to() + skip..];
            }
        }
    }
    out
}

/// Ruby `Value` truthiness (`nil` and `false` are falsy, everything else truthy).
pub fn is_truthy(v: &Value) -> bool {
    !matches!(v, Value::Nil | Value::Bool(false))
}

/// Equality check for YAML values matching Ruby `==` (used by `i18n:export` diff).
pub fn yaml_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Int(x), Value::Float(y)) | (Value::Float(y), Value::Int(x)) => (*x as f64) == *y,
        _ => a == b,
    }
}
