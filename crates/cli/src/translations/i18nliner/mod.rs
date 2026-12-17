//! Pure-Rust port of Canvas's I18nliner check/extract pipeline:
//! `i18n:i18n_environment`, `i18n:check_rb`, `i18n:check`, `i18n:extract`, `i18n:generate`.
pub mod erb;
pub mod feature_flags;
pub mod gem_locales;
pub mod globby;
pub mod inflector;
pub mod ruby_parser;

use crate::Result;
use crate::translations::yaml_ops::{OrderedMap, flatten_keys, key_to_string};
use canvas_core::yaml::{self, Value};
use ruby_parser::{ArgVal, ExtractedCall, is_label_call};
use std::{
    collections::{BTreeMap, HashSet},
    env, fs,
    io::{self, Write},
    path::Path,
    time::Instant,
};

const ALLOWED_PLURAL_KEYS: &[&str] = &["zero", "one", "few", "many", "other"];
const REQUIRED_PLURAL_KEYS: &[&str] = &["one", "other"];
const META_KEYS: &[&str] = &[
    "bigeasy_locale",
    "crowdsourced",
    "custom",
    "fullcalendar_locale",
    "locales",
    "moment_locale",
];

// ---------------------------------------------------------------------------
// Scope (mirrors I18nliner::Scope + I18nExtraction::ScopeExtensions)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Scope {
    pub scope: Option<String>, // stored with trailing `.` when Some, e.g. Some("foo.") or Some(".")
    pub remove_whitespace: bool,
}

impl Scope {
    pub fn root() -> Self {
        Self {
            scope: None,
            remove_whitespace: false,
        }
    }

    pub fn new(scope: Option<String>, remove_whitespace: bool) -> Self {
        Self {
            scope: scope.map(|s| format!("{s}.")),
            remove_whitespace,
        }
    }

    pub fn is_root(&self) -> bool {
        match &self.scope {
            None => true,
            Some(s) => s.trim().is_empty(),
        }
    }

    /// Mirrors `I18nliner::Scope#normalize_key` with `I18nExtraction` override.
    pub fn normalize_key(&self, key: &str, inferred: bool, explicit_scope_option: bool) -> String {
        if let Some(abs) = key.strip_prefix('#') {
            return abs.to_string();
        }
        let Some(ref sc) = self.scope else {
            return key.to_string();
        };
        if inferred || explicit_scope_option || sc == "." {
            return key.to_string();
        }
        format!("{sc}{key}")
    }
}

// ---------------------------------------------------------------------------
// TranslationHash (mirrors I18nliner::Extractors::TranslationHash)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub enum TransNode {
    Map(BTreeMap<String, TransNode>),
    Leaf(Value),
}

pub struct TranslationHash {
    root: BTreeMap<String, TransNode>,
    line: String,
}

impl TranslationHash {
    pub fn from_yaml(val: &Value) -> Self {
        let mut h = Self {
            root: BTreeMap::new(),
            line: String::new(),
        };
        if let Some(entries) = val.as_hash() {
            h.root = yaml_entries_to_map(entries);
        }
        h
    }

    pub fn set_line(&mut self, line: String) {
        self.line = line;
    }

    pub fn insert(&mut self, key: &str, value: Value) -> std::result::Result<(), String> {
        let mut parts: Vec<&str> = key.split('.').collect();
        // Ruby `key.split(".")` drops trailing empties
        while parts.last() == Some(&"") {
            parts.pop();
        }
        if parts.is_empty() {
            return Ok(());
        }
        let leaf = parts.pop().unwrap();
        let mut cur = &mut self.root;
        for (idx, &part) in parts.iter().enumerate() {
            let needs_insert = match cur.get(part) {
                Some(TransNode::Map(_)) => false,
                Some(TransNode::Leaf(_)) => {
                    let prefix = parts[..=idx].join(".");
                    return Err(format!("key as scope on line {prefix}."));
                }
                None => true,
            };
            if needs_insert {
                cur.insert(part.to_string(), TransNode::Map(BTreeMap::new()));
            }
            let Some(TransNode::Map(next)) = cur.get_mut(part) else {
                unreachable!()
            };
            cur = next;
        }
        match cur.get(leaf) {
            Some(TransNode::Map(_)) => Err(format!(
                "key as scope on line {} (got {:?})",
                self.line, key
            )),
            Some(TransNode::Leaf(existing)) => {
                if existing != &value {
                    Err(format!("key in use on line {} (got {:?})", self.line, key))
                } else {
                    Ok(())
                }
            }
            None => {
                cur.insert(leaf.to_string(), TransNode::Leaf(value));
                Ok(())
            }
        }
    }

    /// Merge flattened JS translations (`I18nTasks::Extract#combined_translations`),
    /// overriding / inserting keys without raising on existing keys?
    /// Note: in Ruby, `rb_translations[key] = value` uses `TranslationHash#[]=`,
    /// which raises if key differs unless identical — wait: in `Extract`, `rb_translations`
    /// is a `TranslationHash`, so `rb_translations[key] = value` goes through `TranslationHash#[]=`!
    /// Let's use `insert` or overwrite? Wait: in Ruby `js_translations.each { |k, v| rb_translations[k] = v }`
    /// DOES call `TranslationHash#[]=` (which sets nested keys)! Wait: if a JS key matches an existing Ruby key
    /// with the exact same value, `TranslationHash#[]=` is a no-op! If we insert via `set_force` vs `insert`,
    /// `insert` checks conflicts just like Ruby! Let's use `insert`!
    pub fn into_extracted_yaml(mut self, js_flat: &OrderedMap<Value>) -> Result<Value> {
        // Merge JS translations
        for (k, v) in js_flat.iter() {
            self.insert(k, v.clone())
                .map_err(|e| format!("JS merge error for {k}: {e}"))?;
        }

        // 1. remove_meta_keys
        for &meta in META_KEYS {
            self.root.remove(meta);
        }

        // 2. remove_dynamic_translations (Procs already absent; number.nth stays {})
        // 3. remove_unwanted_translations: translations.fetch("date", {}).delete("order")
        if let Some(TransNode::Map(date_map)) = self.root.get_mut("date") {
            date_map.remove("order");
        }

        // 4. deep_sort_hash_by_keys (BTreeMap is already sorted alphabetically by byte order!)
        Ok(map_to_yaml(self.root))
    }
}

fn yaml_entries_to_map(entries: &[(Value, Value)]) -> BTreeMap<String, TransNode> {
    let mut map = BTreeMap::new();
    for (k, v) in entries {
        let ks = key_to_string(k);
        let node = match v {
            Value::Hash(sub) | Value::HashWithIndifferentAccess(sub) => {
                TransNode::Map(yaml_entries_to_map(sub))
            }
            other => TransNode::Leaf(other.clone()),
        };
        map.insert(ks, node);
    }
    map
}

fn map_to_yaml(map: BTreeMap<String, TransNode>) -> Value {
    Value::Hash(
        map.into_iter()
            .map(|(k, node)| {
                let v = match node {
                    TransNode::Map(sub) => map_to_yaml(sub),
                    TransNode::Leaf(leaf) => leaf,
                };
                (Value::Str(k), v)
            })
            .collect(),
    )
}

// ---------------------------------------------------------------------------
// TranslateCall validation & normalization (I18nliner + I18nExtraction)
// ---------------------------------------------------------------------------

enum DefaultVal {
    None,
    Str(String),
    Plural(Vec<(String, String)>),
}

fn has_html_tag(s: &str) -> bool {
    // Matches `/<[a-z][a-z0-9]*[> \/]/i`
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    while i + 2 < len {
        if bytes[i] == b'<' && bytes[i + 1].is_ascii_alphabetic() {
            let mut p = i + 2;
            while p < len && bytes[p].is_ascii_alphanumeric() {
                p += 1;
            }
            if p < len && matches!(bytes[p], b'>' | b' ' | b'/') {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn looks_like_dotted_key(s: &str) -> bool {
    // Matches `/\A\.?(\w+\.)+\w+\z/`
    let s = s.strip_prefix('.').unwrap_or(s);
    let mut parts = s.split('.');
    let mut count = 0usize;
    for p in &mut parts {
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return false;
        }
        count += 1;
    }
    count >= 2
}

fn is_pluralization_hash(pairs: &[(ArgVal, ArgVal)]) -> bool {
    if pairs.is_empty() {
        return false;
    }
    pairs.iter().all(|(k, _)| match k {
        ArgVal::Sym(s) => ALLOWED_PLURAL_KEYS.contains(&s.as_str()),
        _ => false,
    })
}

fn arg_hash_get_sym<'a>(pairs: &'a [(ArgVal, ArgVal)], name: &str) -> Option<&'a ArgVal> {
    pairs.iter().find_map(|(k, v)| match k {
        ArgVal::Sym(s) if s == name => Some(v),
        _ => None,
    })
}

fn arg_hash_has_sym(pairs: &[(ArgVal, ArgVal)], name: &str) -> bool {
    arg_hash_get_sym(pairs, name).is_some()
}

fn arg_hash_get_str_or_sym<'a>(pairs: &'a [(ArgVal, ArgVal)], name: &str) -> Option<&'a ArgVal> {
    pairs.iter().find_map(|(k, v)| match k {
        ArgVal::Sym(s) | ArgVal::Str(s) if s == name => Some(v),
        _ => None,
    })
}

fn process_extracted_call(
    call: &ExtractedCall,
    file_scope: &Scope,
) -> std::result::Result<Vec<(String, String)>, String> {
    let base_scope = if let Some(ref ps) = call.plugin_scope {
        Scope::new(Some(ps.clone()), file_scope.remove_whitespace)
    } else {
        file_scope.clone()
    };

    if is_label_call(&call.method) {
        return process_label_call(call, &base_scope);
    }

    let mut scope = if call.receiver.is_some() {
        Scope::root()
    } else {
        base_scope
    };
    if call.method == "mt" {
        scope.remove_whitespace = false;
    }
    process_translate_call(&call.args, &scope, call.line, call.receiver.is_some())
}

fn process_label_call(
    call: &ExtractedCall,
    scope: &Scope,
) -> std::result::Result<Vec<(String, String)>, String> {
    let mut args = call.args.as_slice();
    if call.receiver.is_none() && matches!(call.method.as_str(), "label" | "blabel") {
        if !args.is_empty() {
            args = &args[1..];
        }
    }
    if args.len() == 1 && call.method == "before_label" {
        return Ok(Vec::new());
    }
    if args.is_empty() {
        return Ok(Vec::new());
    }

    let mut key_arg = &args[0];
    let mut rest = &args[1..];

    if matches!(call.method.as_str(), "label" | "blabel" | "label_tag")
        && let Some(first_rest) = rest.first()
        && matches!(first_rest, ArgVal::Sym(_) | ArgVal::Str(_))
    {
        key_arg = first_rest;
        rest = &rest[1..];
    }

    let default_arg: Option<&ArgVal> = if call.method == "before_label" {
        rest.first()
    } else if let Some(ArgVal::Hash(pairs)) = rest.first() {
        arg_hash_get_str_or_sym(pairs, "en")
    } else {
        None
    };

    let key_str = match key_arg {
        ArgVal::Sym(s) | ArgVal::Str(s) => Some(s.as_str()),
        _ => None,
    };

    if let (Some(k), Some(def)) = (key_str, default_arg) {
        if matches!(def, ArgVal::Nil | ArgVal::Bool(false)) {
            return Ok(Vec::new());
        }
        let full_key = if k.starts_with('#') {
            k.to_string()
        } else {
            format!("labels.{k}")
        };
        let t_args = vec![ArgVal::Str(full_key), def.clone()];
        return process_translate_call(&t_args, scope, call.line, false);
    }
    Ok(Vec::new())
}

fn process_translate_call(
    raw_args: &[ArgVal],
    scope: &Scope,
    line: usize,
    explicit_receiver: bool,
) -> std::result::Result<Vec<(String, String)>, String> {
    if raw_args.is_empty() || raw_args.len() > 3 {
        return Err(format!("invalid signature on line {line}"));
    }

    // Special case: `args.size == 2 && args[1].is_a?(Hash) && args[1][:default]`
    let (key_opt, default_arg, options_pairs, inferred_key) = if raw_args.len() == 2
        && let ArgVal::Hash(pairs) = &raw_args[1]
        && let Some(def_v) = arg_hash_get_sym(pairs, "default")
        && !matches!(def_v, ArgVal::Nil | ArgVal::Bool(false))
    {
        let k = match &raw_args[0] {
            ArgVal::Sym(s) | ArgVal::Str(s) => Some(s.clone()),
            ArgVal::Nil => None,
            _ => return Err(format!("invalid signature on line {line}")),
        };
        let inferred = matches!(
            arg_hash_get_sym(pairs, "i18nliner_inferred_key"),
            Some(ArgVal::Bool(true))
        );
        (k, Some(def_v.clone()), pairs.clone(), inferred)
    } else {
        // key_provided?
        let has_key = match &raw_args[0] {
            ArgVal::Hash(_) => false,
            ArgVal::Sym(_) | ArgVal::Nil => true,
            ArgVal::Str(s) => {
                matches!(raw_args.get(1), Some(ArgVal::Str(_)))
                    || raw_args.get(2).is_some()
                    || looks_like_dotted_key(s)
            }
            _ => return Err(format!("invalid signature on line {line}")),
        };

        let mut args: Vec<ArgVal> = raw_args.to_vec();
        if !has_key {
            args.insert(0, ArgVal::Nil);
        }

        let mut default_val: Option<ArgVal> = None;
        let take_default = args.len() >= 3
            || matches!(args.get(1), Some(ArgVal::Str(_)))
            || matches!(args.get(1), Some(ArgVal::Hash(p)) if is_pluralization_hash(p));
        if take_default {
            default_val = Some(args.remove(1));
        }
        if args.len() == 1 {
            args.push(ArgVal::Hash(Vec::new()));
        }
        let opts = match &args[1] {
            ArgVal::Hash(p) => p.clone(),
            _ => return Err(format!("invalid signature on line {line}")),
        };
        if let Some(ref d) = default_val
            && !matches!(d, ArgVal::Nil | ArgVal::Str(_) | ArgVal::Hash(_))
        {
            return Err(format!("invalid signature on line {line}"));
        }

        let inferred_flag = !has_key
            || matches!(
                arg_hash_get_sym(&opts, "i18nliner_inferred_key"),
                Some(ArgVal::Bool(true))
            );

        let key = if has_key {
            match &args[0] {
                ArgVal::Sym(s) | ArgVal::Str(s) => Some(s.clone()),
                ArgVal::Nil => None,
                _ => return Err(format!("invalid signature on line {line}")),
            }
        } else {
            // Infer key from default
            let has_count = arg_hash_has_sym(&opts, "count");
            match &default_val {
                Some(ArgVal::Str(s)) => Some(inflector::infer_key_from_str(s, has_count)),
                Some(ArgVal::Hash(pairs)) => {
                    let other = arg_hash_get_sym(pairs, "other")
                        .and_then(|v| match v {
                            ArgVal::Str(s) => Some(s.as_str()),
                            _ => None,
                        })
                        .unwrap_or("");
                    let norm = inflector::normalize_whitespace(other, true);
                    Some(inflector::keyify_underscored_crc32(&norm))
                }
                _ => None,
            }
        };

        (key, default_val, opts, inferred_flag)
    };

    // Convert default_arg -> DefaultVal (mirroring TranslateCall#normalize_arguments)
    let default = match default_arg {
        None | Some(ArgVal::Nil) | Some(ArgVal::Sym(_)) => DefaultVal::None,
        Some(ArgVal::Str(s)) => DefaultVal::Str(s),
        Some(ArgVal::Hash(pairs)) => {
            // Validate pluralization hash keys & values
            let mut invalid_keys = Vec::new();
            let mut present_keys = HashSet::new();
            let mut entries = Vec::new();
            for (k, v) in &pairs {
                let ks = match k {
                    ArgVal::Sym(s) | ArgVal::Str(s) => s.clone(),
                    _ => {
                        invalid_keys.push("?".to_string());
                        continue;
                    }
                };
                if !ALLOWED_PLURAL_KEYS.contains(&ks.as_str()) {
                    invalid_keys.push(ks);
                    continue;
                }
                present_keys.insert(ks.clone());
                match v {
                    ArgVal::Str(vs) => entries.push((ks, vs.clone())),
                    _ => {
                        return Err(format!("invalid pluralization default on line {line}"));
                    }
                }
            }
            if !invalid_keys.is_empty() {
                return Err(format!("invalid pluralization key on line {line}"));
            }
            if !REQUIRED_PLURAL_KEYS
                .iter()
                .all(|rk| present_keys.contains(*rk))
            {
                return Err(format!("missing pluralization key on line {line}"));
            }
            DefaultVal::Plural(entries)
        }
        Some(_) => return Err(format!("invalid signature on line {line}")),
    };

    // Validate key (I18nExtraction::Extensions::TranslateCall#validate_key)
    if scope.is_root()
        && !explicit_receiver
        && !inferred_key
        && key_opt.as_deref().is_none_or(|k| !k.starts_with('#'))
    {
        return Err(format!(
            "ambiguous translation key on line {line} (got {:?})",
            key_opt
        ));
    }

    // Validate default HTML tags (I18nExtraction::Extensions::TranslateCall#validate_default)
    if let DefaultVal::Str(ref s) = default
        && has_html_tag(s)
    {
        return Err(format!(
            "html tags in default translation on line {line} (got {s:?})"
        ));
    }

    // Validate options
    let has_count = arg_hash_has_sym(&options_pairs, "count");
    if matches!(default, DefaultVal::Plural(_)) && !has_count {
        return Err(format!("missing count value on line {line}"));
    }
    for (k, _) in &options_pairs {
        if !matches!(k, ArgVal::Sym(_) | ArgVal::Str(_)) {
            return Err(format!("invalid option key on line {line}"));
        }
    }

    // Normalize key & default
    let explicit_scope_opt = arg_hash_has_sym(&options_pairs, "scope");
    let Some(raw_key) = key_opt else {
        return Ok(Vec::new());
    };
    let final_key = scope.normalize_key(&raw_key, inferred_key, explicit_scope_opt);

    match default {
        DefaultVal::None => Ok(Vec::new()),
        DefaultVal::Str(s) => {
            if has_count && inflector::is_single_word(&s) {
                let one =
                    inflector::normalize_whitespace(&format!("1 {s}"), scope.remove_whitespace);
                let other = inflector::normalize_whitespace(
                    &format!("%{{count}} {}", inflector::pluralize(&s)),
                    scope.remove_whitespace,
                );
                Ok(vec![
                    (format!("{final_key}.one"), one),
                    (format!("{final_key}.other"), other),
                ])
            } else {
                let norm = inflector::normalize_whitespace(&s, scope.remove_whitespace);
                Ok(vec![(final_key, norm)])
            }
        }
        DefaultVal::Plural(entries) => Ok(entries
            .into_iter()
            .map(|(pk, pv)| {
                let norm = inflector::normalize_whitespace(&pv, scope.remove_whitespace);
                (format!("{final_key}.{pk}"), norm)
            })
            .collect()),
    }
}

// ---------------------------------------------------------------------------
// File scoping (mirrors I18nExtraction::Extensions::{RubyProcessor,ErbProcessor})
// ---------------------------------------------------------------------------

fn discover_sti_superclasses(base: &Path) -> HashSet<String> {
    // Mirrors: `grep '^class.*<' ./app/models/*rb|grep -v '::'|sed 's~.*< ~~'|sort|uniq`
    // minus `OpenStruct`, mapped with `ActiveSupport#underscore`
    let mut set = HashSet::new();
    let models_dir = base.join("app/models");
    let Ok(entries) = fs::read_dir(&models_dir) else {
        return set;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.ends_with("rb") {
            continue;
        }
        let Ok(text) = fs::read_to_string(entry.path()) else {
            continue;
        };
        for line in text.lines() {
            if !line.starts_with("class") || line.contains("::") {
                continue;
            }
            if let Some((_, rhs)) = line.split_once("< ") {
                let super_name = rhs.trim_end_matches('\r');
                if super_name != "OpenStruct" {
                    set.insert(inflector::underscore(super_name));
                }
            }
        }
    }
    set
}

fn replace_slash_underscore_with_dot(s: &str) -> String {
    // Mirrors `.gsub(%r{/_?}, ".")`
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'/' {
            out.push('.');
            i += 1;
            if i < bytes.len() && bytes[i] == b'_' {
                i += 1;
            }
        } else {
            let ch = s[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn ruby_scope_for(filename: &str, sti_superclasses: &HashSet<String>) -> Scope {
    if let Some(pos) = filename.find("app/controllers/") {
        let rest = &filename[pos + "app/controllers/".len()..];
        let trimmed = rest.replace("_controller.rb", "");
        let scope = replace_slash_underscore_with_dot(&trimmed);
        let final_scope = if scope == "application." {
            String::new()
        } else {
            scope
        };
        return Scope::new(Some(final_scope), false);
    }
    if let Some(pos) = filename.find("app/models/") {
        let rest = &filename[pos + "app/models/".len()..];
        let trimmed = rest.replace(".rb", "");
        let final_scope = if sti_superclasses.contains(&trimmed) {
            String::new()
        } else {
            trimmed
        };
        return Scope::new(Some(final_scope), false);
    }
    Scope::root()
}

fn erb_scope_for(filename: &str) -> Scope {
    if let Some(pos) = filename.find("app/messages/") {
        let remove_whitespace = filename.contains("html");
        let rest = &filename[pos + "app/".len()..];
        let trimmed = rest.replace(".erb", "");
        let scope = replace_slash_underscore_with_dot(&trimmed);
        return Scope::new(Some(scope), remove_whitespace);
    }
    if let Some(pos) = filename.find("app/views/") {
        let rest = &filename[pos + "app/views/".len()..];
        let trimmed = rest
            .strip_suffix(".html.erb")
            .or_else(|| rest.strip_suffix(".fbml.erb"))
            .or_else(|| rest.strip_suffix(".erb"))
            .unwrap_or(rest);
        let scope = replace_slash_underscore_with_dot(trimmed);
        return Scope::new(Some(scope), true);
    }
    Scope::new(None, true)
}

// ---------------------------------------------------------------------------
// Check & Extract entrypoints
// ---------------------------------------------------------------------------

pub struct CheckResult {
    pub translations: TranslationHash,
    pub errors: Vec<String>,
}

impl CheckResult {
    pub fn success(&self) -> bool {
        self.errors.is_empty()
    }
}

pub fn run_check(
    base: &Path,
    include_manual: bool,
    only: Option<&str>,
    silent: bool,
) -> Result<CheckResult> {
    let start = Instant::now();
    let manual = if include_manual {
        gem_locales::load_manual_en(base)?
    } else {
        Value::Hash(Vec::new())
    };
    let mut translations = TranslationHash::from_yaml(&manual);
    let mut errors: Vec<String> = Vec::new();
    let mut file_count = 0usize;
    let mut translation_count = 0usize;

    let gl_all = globby::GlObject::scan(base)?;
    let ignore = globby::load_i18nignore(base);
    let sti = discover_sti_superclasses(base);

    // 1. RubyProcessor (*.rb)
    let rb_files = globby::select_files(&gl_all, "*.rb", only, &ignore);
    for rel in rb_files {
        file_count += 1;
        let path = base.join(&rel);
        let res = (|| -> std::result::Result<bool, String> {
            let source = fs::read_to_string(&path).map_err(|e| e.to_string())?;
            if !ruby_parser::quick_pattern_match(&source) {
                return Ok(false);
            }
            if !ruby_parser::has_code(&source) {
                return Ok(false);
            }
            let scope = ruby_scope_for(&rel, &sti);
            let calls = ruby_parser::extract_calls(&source, 1);
            for call in &calls {
                let pairs = process_extracted_call(call, &scope)?;
                for (k, v) in pairs {
                    translation_count += 1;
                    translations.set_line(call.line.to_string());
                    translations.insert(&k, Value::Str(v))?;
                }
            }
            Ok(true)
        })();
        match res {
            Ok(printed) => {
                if printed && !silent {
                    print!(".");
                }
            }
            Err(err) => {
                errors.push(format!("{err}\n{rel}"));
                if !silent {
                    print!("F");
                }
            }
        }
    }

    // 2. ErbProcessor (*.erb)
    let erb_files = globby::select_files(&gl_all, "*.erb", only, &ignore);
    for rel in erb_files {
        file_count += 1;
        let path = base.join(&rel);
        let res = (|| -> std::result::Result<bool, String> {
            let source = fs::read_to_string(&path).map_err(|e| e.to_string())?;
            if !ruby_parser::quick_pattern_match(&source) {
                return Ok(false);
            }
            let scope = erb_scope_for(&rel);
            let ruby_src = erb::erb_to_ruby(&source)?;
            let calls = ruby_parser::extract_calls(&ruby_src, 1);
            for call in &calls {
                let pairs = process_extracted_call(call, &scope)?;
                for (k, v) in pairs {
                    translation_count += 1;
                    translations.set_line(call.line.to_string());
                    translations.insert(&k, Value::Str(v))?;
                }
            }
            Ok(true)
        })();
        match res {
            Ok(printed) => {
                if printed && !silent {
                    print!(".");
                }
            }
            Err(err) => {
                errors.push(format!("{err}\n{rel}"));
                if !silent {
                    print!("F");
                }
            }
        }
    }

    // 3. FeatureFlagYamlProcessor (config/feature_flags/*.yml)
    // Preserve Rake's 3x registration count (inherited + rake register + cli register).
    let ff_files = globby::select_files(&gl_all, "config/feature_flags/*.yml", only, &ignore);
    for _ in 0..3 {
        for rel in &ff_files {
            file_count += 1;
            let path = base.join(rel);
            match feature_flags::check_file(&path, &mut translations, &mut translation_count) {
                Ok(()) => {
                    if !silent {
                        print!(".");
                    }
                }
                Err(err) => {
                    errors.push(format!("{err}\n{rel}"));
                    if !silent {
                        print!("F");
                    }
                }
            }
        }
    }

    if !silent {
        print!("\n\n");
        for (i, err) in errors.iter().enumerate() {
            println!("{})", i + 1);
            println!("{err}");
            println!();
        }
        let elapsed = start.elapsed().as_secs_f64();
        println!("Finished in {elapsed} seconds\n");
        println!(
            "{file_count} files, {translation_count} strings, {} failures",
            errors.len()
        );
        io::stdout().flush()?;
    }

    Ok(CheckResult {
        translations,
        errors,
    })
}

pub fn run_environment() -> Result<()> {
    let cwd = env::current_dir()?;
    let _ = gem_locales::load_manual_en(&cwd)?;
    Ok(())
}

pub fn run_mode(mode: &str) -> Result<()> {
    if mode == "environment" {
        return run_environment();
    }
    let cwd = env::current_dir()?;
    let output = cwd.join("config/locales/generated/en.yml");
    if matches!(mode, "extract" | "export") {
        fs::create_dir_all(output.parent().unwrap())?;
    }

    println!("Ruby...");
    io::stdout().flush()?;
    let only = env::var("ONLY").ok().filter(|s| !s.is_empty());
    let include_manual = mode != "export";
    let check = run_check(&cwd, include_manual, only.as_deref(), false)?;
    if !check.success() {
        return Err("Ruby translation check failed".into());
    }
    if mode == "check" {
        return Ok(());
    }

    if env::var("I18N_JS_PRECOMPILED").as_deref() != Ok("1") {
        let status = std::process::Command::new(env::current_exe()?)
            .arg("i18n:extract_js")
            .status()?;
        if !status.success() {
            return Err("JS translation extraction failed".into());
        }
    }

    let js_path = cwd.join("config/locales/generated/en-js.json");
    let js_json: serde_json::Value = serde_json::from_str(&fs::read_to_string(&js_path)?)?;
    let js_yaml = json_to_yaml(js_json.get("en").unwrap_or(&serde_json::Value::Null));
    let js_flat = flatten_keys(&js_yaml);

    let data = check.translations.into_extracted_yaml(&js_flat)?;
    let doc = Value::Hash(vec![(Value::Str("en".into()), data)]);
    fs::write(&output, yaml::encode_unwrapped(&doc))?;
    println!("Wrote new {}\n", output.display());
    Ok(())
}

fn json_to_yaml(v: &serde_json::Value) -> Value {
    match v {
        serde_json::Value::Null => Value::Nil,
        serde_json::Value::Bool(b) => Value::Bool(*b),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::Int(i)
            } else {
                Value::Float(n.as_f64().unwrap_or(0.0))
            }
        }
        serde_json::Value::String(s) => Value::Str(s.clone()),
        serde_json::Value::Array(arr) => Value::Array(arr.iter().map(json_to_yaml).collect()),
        serde_json::Value::Object(map) => Value::Hash(
            map.iter()
                .map(|(k, val)| (Value::Str(k.clone()), json_to_yaml(val)))
                .collect(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extract_map(
        source: &str,
        scope: Scope,
    ) -> std::result::Result<BTreeMap<String, String>, String> {
        let calls = ruby_parser::extract_calls(source, 1);
        let mut out = BTreeMap::new();
        for call in &calls {
            for (k, v) in process_extracted_call(call, &scope)? {
                out.insert(k, v);
            }
        }
        Ok(out)
    }

    #[test]
    fn ruby_extractor_matches_i18n_extraction_specs() {
        let sc = || Scope::new(Some("asdf".into()), false);

        // Labels
        assert_eq!(
            extract_map("label :thing, :the_foo, :foo, :en => 'Foo'", sc()).unwrap(),
            BTreeMap::from([("asdf.labels.foo".into(), "Foo".into())])
        );
        assert_eq!(
            extract_map("f.label :the_foo, :foo, :en => 'Foo'", sc()).unwrap(),
            BTreeMap::from([("asdf.labels.foo".into(), "Foo".into())])
        );
        assert_eq!(
            extract_map("label_tag :the_foo, :foo, :en => 'Foo'", sc()).unwrap(),
            BTreeMap::from([("asdf.labels.foo".into(), "Foo".into())])
        );
        assert_eq!(
            extract_map("label :thing, :the_foo, :en => 'Foo'", sc()).unwrap(),
            BTreeMap::from([("asdf.labels.the_foo".into(), "Foo".into())])
        );
        assert_eq!(
            extract_map("f.label :the_foo, 'foo'", sc()).unwrap(),
            BTreeMap::new()
        );
        assert_eq!(
            extract_map("label :thing, :the_foo, :'#foo', :en => 'Foo'", sc()).unwrap(),
            BTreeMap::from([("foo".into(), "Foo".into())])
        );

        // Nesting inside def t
        assert_eq!(
            extract_map("def t(*args); other.t *args; end", sc()).unwrap(),
            BTreeMap::new()
        );

        // Scoping
        assert_eq!(
            extract_map("t 'foo', 'Foo'", sc()).unwrap(),
            BTreeMap::from([("asdf.foo".into(), "Foo".into())])
        );
        assert_eq!(
            extract_map("t '#foo', 'Foo'", sc()).unwrap(),
            BTreeMap::from([("foo".into(), "Foo".into())])
        );
        assert_eq!(
            extract_map("I18n.t 'foo', 'Foo'", sc()).unwrap(),
            BTreeMap::from([("foo".into(), "Foo".into())])
        );
        assert_eq!(
            extract_map("t 'foo', 'Foo'", Scope::new(Some(String::new()), false)).unwrap(),
            BTreeMap::from([("foo".into(), "Foo".into())])
        );
        assert_eq!(
            extract_map(
                "Canvas::Plugin.register('dim_dim', :web_conferencing, {:name => lambda{ t :name, \"DimDim\" }})",
                sc()
            )
            .unwrap(),
            BTreeMap::from([("plugins.dim_dim.name".into(), "DimDim".into())])
        );
        assert!(
            extract_map("t 'foo', 'Foo'", Scope::root())
                .unwrap_err()
                .contains("ambiguous translation key")
        );
        assert_eq!(
            extract_map("t 'Foo'", Scope::root()).unwrap(),
            BTreeMap::from([("foo_f44ad75d".into(), "Foo".into())])
        );
        assert_eq!(
            extract_map("t 'Hello World'", sc()).unwrap(),
            BTreeMap::from([("hello_world_e2033670".into(), "Hello World".into())])
        );

        // Sanitization
        assert!(
            extract_map("t 'dude', 'this is <em>important</em>'", sc())
                .unwrap_err()
                .contains("html tags in default translation")
        );
        assert_eq!(
            extract_map("t 'obvious', 'TIL 1 < 2'", sc()).unwrap(),
            BTreeMap::from([("asdf.obvious".into(), "TIL 1 < 2".into())])
        );
        assert_eq!(
            extract_map(
                "t 'email', 'please enter an email, e.g. Joe User <joe@example.com>'",
                sc()
            )
            .unwrap(),
            BTreeMap::from([(
                "asdf.email".into(),
                "please enter an email, e.g. Joe User <joe@example.com>".into()
            )])
        );
    }

    #[test]
    fn erb_t_block_and_link_to_wrapper() {
        let src = r#"<p><%= t do %>
  <em>Important note: <%= link_to "WebAIM Color Contrast Checker", "http://webaim.org/" %></em>.
<% end %></p>"#;
        let ruby = erb::erb_to_ruby(src).unwrap();
        let calls = ruby_parser::extract_calls(&ruby, 1);
        assert_eq!(calls.len(), 1);
        let pairs = process_extracted_call(
            &calls[0],
            &Scope::new(Some("brand_configs.show".into()), true),
        )
        .unwrap();
        assert_eq!(pairs.len(), 1);
        assert_eq!(
            pairs[0].1,
            "*Important note: **WebAIM Color Contrast Checker***."
        );
    }

    #[test]
    fn pluralization_and_transliteration() {
        assert_eq!(inflector::pluralize("student"), "students");
        assert_eq!(inflector::pluralize("quiz"), "quizzes");
        assert_eq!(inflector::pluralize("person"), "people");
        assert_eq!(inflector::pluralize("category"), "categories");
        assert_eq!(inflector::pluralize("status"), "statuses");
        assert_eq!(
            inflector::infer_key_from_str("Adds analytics to a student’s context card.", false),
            "adds_analytics_to_a_student_s_context_card_43560ed9"
        );
    }

    // Each source shape once dropped calls that Ruby's I18nliner finds.
    #[test]
    fn ruby_shapes_found_in_canvas_tree() {
        let keys = |src: &str| -> Vec<String> {
            extract_map(src, Scope::root()).unwrap().into_keys().collect()
        };
        let key = "x_a19f71c2".to_string();
        assert_eq!(keys(r#"t("%{a} x", :a=> b)"#), vec!["a_x_e7198c1d".to_string()]);
        assert_eq!(keys(r#"def f(m: I18n.t("x")); end"#), vec![key.clone()]);
        assert_eq!(keys("a.each { |t, s| s }\nt 'x'"), vec![key.clone()]);
        assert_eq!(keys("a.each do |t| end\nt 'x'"), vec![key.clone()]);
        assert_eq!(keys(r##"y = "#{a.gsub(%r{["`]}, "_")}"; I18n.t("x")"##), vec![key]);
        assert!(!ruby_parser::has_code("# t('x')\n"));
    }
}
