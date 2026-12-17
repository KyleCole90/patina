//! Pure-Rust ports of `i18n:lock`, `i18n:generate_lolz`, `i18n:import`, and
//! `i18n:autoimport` (previously in `locales.rb`).
use super::yaml_ops::{
    self, OrderedMap, deep_merge, dig, expand_keys, flatten_keys, get_mut, hash_set, is_truthy,
    nest_key, recursively_strip_invalid_utf8, ruby_to_s,
};
use crate::Result;
use canvas_core::yaml::{self, Value};
use serde_json::json;
use std::{
    fs,
    io::{self, Write},
    path::Path,
    time::Instant,
};

const LOCK_USAGE: &str = "\
Usage: rake i18n:lock -- [options] [keys]

Options:
    -l, --locale=CODE                Specific locale only
    -h, --help                       Show this message";

const AUTOIMPORT_HEADER: &str = "\
# This YAML file is auto-generated from a Transifex import.
# Do not edit it by hand, your changes will be overwritten.
";

const BASE_EN_YML: &str = "config/locales/generated/en.yml";

// ---------------------------------------------------------------------------
// i18n:lock
// ---------------------------------------------------------------------------

pub fn lock(args: &[String]) -> Result<()> {
    let mut locales: Vec<String> = Vec::new();
    let mut keys: Vec<String> = Vec::new();
    let mut i = 0;
    let mut end_opts = false;

    while i < args.len() {
        let arg = &args[i];
        if !end_opts && arg == "--" {
            end_opts = true;
            i += 1;
            continue;
        }
        if !end_opts && (arg == "-h" || arg == "--help") {
            println!("{LOCK_USAGE}");
            return Ok(());
        }
        if !end_opts && arg == "-l" {
            i += 1;
            let val = args
                .get(i)
                .ok_or("missing argument: -l")?;
            locales.push(val.clone());
            i += 1;
            continue;
        }
        if !end_opts && let Some(val) = arg.strip_prefix("-l") {
            locales.push(val.to_string());
            i += 1;
            continue;
        }
        if !end_opts && arg == "--locale" {
            i += 1;
            let val = args
                .get(i)
                .ok_or("missing argument: --locale")?;
            locales.push(val.clone());
            i += 1;
            continue;
        }
        if !end_opts && let Some(val) = arg.strip_prefix("--locale=") {
            locales.push(val.to_string());
            i += 1;
            continue;
        }
        if !end_opts && arg.starts_with('-') && arg != "-" {
            return Err(format!("invalid option: {arg}").into());
        }
        keys.push(arg.clone());
        i += 1;
    }

    if keys.is_empty() {
        println!("{LOCK_USAGE}");
        return Ok(());
    }

    let locales_dir = Path::new("config/locales");
    let locales_path = locales_dir.join("locales.yml");
    let mut data = yaml::decode(&fs::read_to_string(&locales_path)?)?;

    let mut children: Vec<String> = fs::read_dir(locales_dir)?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let ft = e.file_type().ok()?;
            if ft.is_dir() {
                return None;
            }
            e.file_name().into_string().ok()
        })
        .collect();
    children.sort();

    for file in children {
        if file == "locales.yml" || file == "en.yml" {
            continue;
        }
        let locale = file.strip_suffix(".yml").unwrap_or(&file);
        if !locales.is_empty() && !locales.iter().any(|l| l == locale) {
            continue;
        }
        let values = yaml::decode(&fs::read_to_string(locales_dir.join(&file))?)?;
        for path in &keys {
            let parts: Vec<&str> = path.split('.').collect();
            let mut full_path = Vec::with_capacity(parts.len() + 1);
            full_path.push(locale);
            full_path.extend_from_slice(&parts);
            let value = dig(&values, &full_path).filter(|v| !matches!(v, Value::Nil));
            let Some(val) = value else {
                println!("Invalid key {path} for {locale}");
                return Err(format!("Invalid key {path} for {locale}").into());
            };
            let target = get_mut(&mut data, locale)
                .ok_or_else(|| format!("key not found: {locale:?}"))?;
            deep_merge(target, nest_key(&parts, val.clone()));
        }
    }

    fs::write(&locales_path, yaml::encode(&data))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// i18n:generate_lolz (I18nTasks::Lolcalize)
// ---------------------------------------------------------------------------

pub fn generate_lolz_from_en_yml() -> Result<()> {
    let start = Instant::now();
    let en_doc = yaml::decode(&fs::read_to_string(BASE_EN_YML)?)?;
    let en_val = en_doc
        .get("en")
        .ok_or("key not found: \"en\"")?;

    let mut count = 0usize;
    let strings = transform_lolz(en_val, &mut count);
    println!();
    io::stdout().flush()?;

    let out = Value::Hash(vec![(Value::Str("lolz".into()), strings)]);
    fs::write("config/locales/lolz.yml", yaml::encode_unwrapped(&out))?;

    let elapsed = start.elapsed().as_secs_f64();
    println!("\nFinished generating LOLZ from {count} strings in {elapsed} seconds");

    let locales_file = "config/locales/locales.yml";
    let mut locales = yaml::decode(&fs::read_to_string(locales_file)?)?;
    let has_lolz = locales
        .get("lolz")
        .is_some_and(|v| !matches!(v, Value::Nil | Value::Bool(false)));
    if !has_lolz {
        let lolz_meta = Value::Hash(vec![
            (
                Value::Str("locales".into()),
                Value::Hash(vec![(
                    Value::Str("lolz".into()),
                    Value::Str("LOLZ (crowd-sourced)".into()),
                )]),
            ),
            (Value::Str("crowdsourced".into()), Value::Bool(true)),
        ]);
        hash_set(&mut locales, "lolz".into(), lolz_meta);
        fs::write(locales_file, yaml::encode_unwrapped(&locales))?;
        println!("Added LOLZ to locales");
    }
    Ok(())
}

fn transform_lolz(value: &Value, count: &mut usize) -> Value {
    match value {
        Value::Hash(entries) | Value::HashWithIndifferentAccess(entries) => {
            let before = *count;
            let mapped = entries
                .iter()
                .map(|(k, v)| (k.clone(), transform_lolz(v, count)))
                .collect();
            if *count > before {
                print!(".");
            }
            Value::Hash(mapped)
        }
        Value::Array(items) => {
            Value::Array(items.iter().map(|v| transform_lolz(v, count)).collect())
        }
        Value::Str(s) => {
            *count += 1;
            Value::Str(let_there_be_lols(s))
        }
        other => other.clone(),
    }
}

fn is_ruby_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n' | 0x0c | 0x0b)
}

fn is_lolz_punct(b: u8) -> bool {
    matches!(
        b,
        b'\n'
            | b'\\'
            | b'`'
            | b'*'
            | b'_'
            | b'{'
            | b'}'
            | b'['
            | b']'
            | b'('
            | b')'
            | b'#'
            | b'+'
            | b'-'
            | b'!'
    )
}

/// Match Ruby's `/(\s*%h?\{[^}]+\}\s*|\s*[\n\\`*_{}\[\]()\#+\-!]+\s*|^\s+)/`
/// starting at byte offset `pos` in `s`. Returns end byte offset if matched.
fn match_lolz_token_at(s: &str, pos: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let len = bytes.len();

    // Branch 1: \s*%h?\{[^}]+\}\s*
    {
        let mut p = pos;
        while p < len && is_ruby_ws(bytes[p]) {
            p += 1;
        }
        if p < len && bytes[p] == b'%' {
            p += 1;
            if p < len && bytes[p] == b'h' {
                p += 1;
            }
            if p < len && bytes[p] == b'{' {
                p += 1;
                let inner_start = p;
                while p < len && bytes[p] != b'}' {
                    p += 1;
                }
                if p > inner_start && p < len && bytes[p] == b'}' {
                    p += 1;
                    while p < len && is_ruby_ws(bytes[p]) {
                        p += 1;
                    }
                    return Some(p);
                }
            }
        }
    }

    // Branch 2: \s*[\n\\`*_{}\[\]()\#+\-!]+\s*
    {
        let mut p = pos;
        while p < len && is_ruby_ws(bytes[p]) && !is_lolz_punct(bytes[p]) {
            p += 1;
        }
        // Note: `\n` is in BOTH `\s` and the punct class! In Ruby regex,
        // `\s*` is greedy then backtracks to let `[\n...]+` match at least one.
        let mut ws_end = pos;
        while ws_end < len && is_ruby_ws(bytes[ws_end]) {
            ws_end += 1;
        }
        let punct_start = if ws_end < len && is_lolz_punct(bytes[ws_end]) {
            Some(ws_end)
        } else {
            // Check if there was a `\n` inside the leading whitespace
            (pos..ws_end).rev().find(|&k| bytes[k] == b'\n')
        };
        if let Some(mut q) = punct_start {
            while q < len && is_lolz_punct(bytes[q]) {
                q += 1;
            }
            while q < len && is_ruby_ws(bytes[q]) {
                q += 1;
            }
            return Some(q);
        }
    }

    // Branch 3: ^\s+  (start of string or immediately after '\n')
    if pos == 0 || bytes[pos - 1] == b'\n' {
        let mut p = pos;
        while p < len && is_ruby_ws(bytes[p]) {
            p += 1;
        }
        if p > pos {
            return Some(p);
        }
    }

    None
}

fn transform_lolz_word_chunk(token: &str) -> String {
    let mut s = String::with_capacity(token.len() + 8);
    for (i, c) in token.chars().enumerate() {
        if i % 2 == 1 {
            for uc in c.to_uppercase() {
                s.push(uc);
            }
        } else {
            for lc in c.to_lowercase() {
                s.push(lc);
            }
        }
    }

    // s.gsub!(/\.( |\z)/, "!!?! ")
    let mut replaced = String::with_capacity(s.len() + 8);
    let bytes = s.as_bytes();
    let mut idx = 0;
    while idx < bytes.len() {
        if bytes[idx] == b'.' {
            if idx + 1 == bytes.len() {
                replaced.push_str("!!?! ");
                idx += 1;
                continue;
            } else if bytes[idx + 1] == b' ' {
                replaced.push_str("!!?! ");
                idx += 2;
                continue;
            }
        }
        let ch = s[idx..].chars().next().unwrap();
        replaced.push(ch);
        idx += ch.len_utf8();
    }
    s = replaced;

    // s.sub!(/\A(\w+)\z/, '\1!')  (Ruby ASCII \w = [A-Za-z0-9_])
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        s.push('!');
    }

    // s << " LOL!" if s.length > 2  (char count in Ruby)
    if s.chars().count() > 2 {
        s.push_str(" LOL!");
    }
    s
}

/// Exact port of `I18nTasks::Lolcalize#let_there_be_lols`.
pub fn let_there_be_lols(str: &str) -> String {
    let mut out = String::with_capacity(str.len() * 2);
    let mut pos = 0;
    let mut plain_start = 0;

    while pos < str.len() {
        if let Some(end) = match_lolz_token_at(str, pos)
            && end > pos
        {
            if pos > plain_start {
                out.push_str(&transform_lolz_word_chunk(&str[plain_start..pos]));
            }
            out.push_str(&str[pos..end]);
            pos = end;
            plain_start = end;
        } else {
            let ch = str[pos..].chars().next().unwrap();
            pos += ch.len_utf8();
        }
    }
    if plain_start < str.len() {
        out.push_str(&transform_lolz_word_chunk(&str[plain_start..]));
    }
    out
}

// ---------------------------------------------------------------------------
// i18n:import and i18n:autoimport (I18nTasks::I18nImport)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MisMatch {
    pub key: String,
    pub expected: Vec<String>,
    pub actual: Vec<String>,
}

impl std::fmt::Display for MisMatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: expected {}, got {}",
            self.key,
            ruby_inspect_str_vec(&self.expected),
            ruby_inspect_str_vec(&self.actual)
        )
    }
}

fn ruby_inspect_str_vec(items: &[String]) -> String {
    let inner: Vec<String> = items.iter().map(|s| ruby_inspect_str(s)).collect();
    format!("[{}]", inner.join(", "))
}

fn ruby_inspect_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\x07' => out.push_str("\\a"),
            '\x0b' => out.push_str("\\v"),
            '\x1b' => out.push_str("\\e"),
            '#' => out.push('#'),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ImportAction {
    Accept,
    Discard,
    Abort,
}

pub struct I18nImport {
    pub source_translations: OrderedMap<Value>,
    pub new_translations: OrderedMap<Value>,
    pub language: String,
    placeholder_mismatches: Vec<MisMatch>,
    markdown_mismatches: Vec<MisMatch>,
}

impl I18nImport {
    pub fn new(source: &Value, mut incoming: Value) -> Result<Self> {
        let Some(en_val) = source.get("en") else {
            return Err("Source does not have any English strings".into());
        };
        let source_translations = flatten_keys(en_val);

        let Some(entries) = incoming.as_hash() else {
            return Err("Translation file is not a YAML mapping".into());
        };
        if entries.len() > 1 {
            return Err("Translation file contains multiple languages".into());
        }
        let Some((lang_key, _)) = entries.first() else {
            return Err("Translation file has no language".into());
        };
        let language = yaml_ops::key_to_string(lang_key);
        if language == "en" {
            return Err("Translation file appears to have only English strings".into());
        }

        recursively_strip_invalid_utf8(&mut incoming);
        let new_translations = incoming
            .get(&language)
            .map(flatten_keys)
            .unwrap_or_default();

        Ok(Self {
            source_translations,
            new_translations,
            language,
            placeholder_mismatches: Vec::new(),
            markdown_mismatches: Vec::new(),
        })
    }

    pub fn missing_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self
            .source_translations
            .keys()
            .filter(|k| !self.new_translations.contains_key(k))
            .map(str::to_owned)
            .collect();
        keys.sort();
        keys
    }

    pub fn unexpected_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self
            .new_translations
            .keys()
            .filter(|k| !self.source_translations.contains_key(k))
            .map(str::to_owned)
            .collect();
        keys.sort();
        keys
    }

    pub fn find_mismatches(&mut self) {
        self.placeholder_mismatches.clear();
        self.markdown_mismatches.clear();
        for (key, new_val) in self.new_translations.iter() {
            let Some(src_val) = self.source_translations.get(key) else {
                continue;
            };
            if !is_truthy(src_val) {
                continue;
            }
            let s1 = ruby_to_s(src_val);
            let s2 = ruby_to_s(new_val);

            let p1 = placeholders(&s1);
            let p2 = placeholders(&s2);
            if p1 != p2 {
                self.placeholder_mismatches.push(MisMatch {
                    key: key.to_string(),
                    expected: p1,
                    actual: p2,
                });
            }

            let m1 = markdown_and_wrappers(&s1);
            let m2 = markdown_and_wrappers(&s2);
            if m1 != m2 {
                self.markdown_mismatches.push(MisMatch {
                    key: key.to_string(),
                    expected: m1,
                    actual: m2,
                });
            }
        }
    }

    fn complete_translations(&self) -> Result<Value> {
        // I18n.load_path += Dir[file, "config/locales/locales.yml"]
        let mut loaded = Value::Hash(Vec::new());
        let locale_file = format!("config/locales/{}.yml", self.language);
        if Path::new(&locale_file).is_file() {
            let doc = yaml::decode(&fs::read_to_string(&locale_file)?)?;
            deep_merge(&mut loaded, doc);
        }
        let meta_file = "config/locales/locales.yml";
        if Path::new(meta_file).is_file() {
            let doc = yaml::decode(&fs::read_to_string(meta_file)?)?;
            deep_merge(&mut loaded, doc);
        }

        let mut translations = loaded
            .get(&self.language)
            .map(flatten_keys)
            .unwrap_or_default();
        for (k, v) in self.new_translations.iter() {
            translations.insert(k.to_string(), v.clone());
        }
        fix_plural_keys(&mut translations);
        Ok(expand_keys(&translations))
    }
}

pub fn fix_plural_keys(flat: &mut OrderedMap<Value>) {
    let other_keys: Vec<(String, Value)> = flat
        .iter()
        .filter(|(k, _)| k.ends_with(".other"))
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect();
    for (other_key, val) in other_keys {
        let one_key = format!("{}one", &other_key[..other_key.len() - "other".len()]);
        let missing_or_nil = match flat.get(&one_key) {
            None | Some(Value::Nil) => true,
            Some(_) => false,
        };
        if missing_or_nil {
            flat.insert(one_key, val);
        }
    }
}

/// `/%h?\{[^}]+\}/` sorted.
pub fn placeholders(s: &str) -> Vec<String> {
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut out = Vec::new();
    let mut i = 0;
    while i < len {
        if bytes[i] == b'%' {
            let start = i;
            let mut p = i + 1;
            if p < len && bytes[p] == b'h' {
                p += 1;
            }
            if p < len && bytes[p] == b'{' {
                p += 1;
                let inner_start = p;
                while p < len && bytes[p] != b'}' {
                    p += 1;
                }
                if p > inner_start && p < len && bytes[p] == b'}' {
                    out.push(s[start..=p].to_string());
                    i = p + 1;
                    continue;
                }
            }
        }
        i += 1;
    }
    out.sort();
    out
}

/// Replace `_` with `-` inside `%{...}` (NOT `%h{...}`).
fn dash_placeholders(s: &str) -> String {
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;
    while i < len {
        if bytes[i] == b'%' && i + 1 < len && bytes[i + 1] == b'{' {
            let mut p = i + 2;
            while p < len && bytes[p] != b'}' {
                p += 1;
            }
            if p > i + 2 && p < len && bytes[p] == b'}' {
                out.push_str(&s[i..=p].replace('_', "-"));
                i = p + 1;
                continue;
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Match `^ {0,3}(\d+\.|\*|\+|-)\s` at byte index `pos` (where `pos == 0 || bytes[pos-1] == b'\n'`).
/// Returns `(end_byte, is_ordered)` if matched.
fn match_list_item_at(s: &str, pos: usize) -> Option<(usize, bool)> {
    let bytes = s.as_bytes();
    let len = bytes.len();
    if pos != 0 && bytes[pos - 1] != b'\n' {
        return None;
    }
    let mut p = pos;
    let mut spaces = 0;
    while p < len && bytes[p] == b' ' && spaces < 3 {
        p += 1;
        spaces += 1;
    }
    if p >= len {
        return None;
    }
    let is_ordered;
    if bytes[p].is_ascii_digit() {
        while p < len && bytes[p].is_ascii_digit() {
            p += 1;
        }
        if p >= len || bytes[p] != b'.' {
            return None;
        }
        p += 1;
        is_ordered = true;
    } else if matches!(bytes[p], b'*' | b'+' | b'-') {
        p += 1;
        is_ordered = false;
    } else {
        return None;
    }
    if p < len && is_ruby_ws(bytes[p]) {
        Some((p + 1, is_ordered))
    } else {
        None
    }
}

fn strip_list_items(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if let Some((end, _)) = match_list_item_at(s, i) {
            i = end;
            continue;
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub fn wrappers(s: &str) -> Vec<String> {
    let cleaned = strip_list_items(s);
    let bytes = cleaned.as_bytes();
    let mut parts: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if matches!(bytes[i], b'*' | b'+' | b'`') {
            let b = bytes[i];
            let start = i;
            while i < bytes.len() && bytes[i] == b {
                i += 1;
            }
            parts.push(&cleaned[start..i]);
        } else {
            i += 1;
        }
    }
    let mut stack: Vec<&str> = Vec::new();
    let mut result: Vec<String> = Vec::new();
    for part in parts {
        if stack.last().copied() == Some(part) {
            let wrapped = format!("{part}-wrap");
            if !result.contains(&wrapped) {
                result.push(wrapped);
            }
            stack.pop();
        } else {
            stack.push(part);
        }
    }
    result
}

pub fn markdown_and_wrappers(s: &str) -> Vec<String> {
    let dashed = dash_placeholders(s);
    let bytes = dashed.as_bytes();
    let mut matches: Vec<String> = Vec::new();

    // 1. Escaped special char: /\\[\\`*_{}\[\]()#+\-.!]/
    {
        let mut i = 0;
        while i + 1 < bytes.len() {
            if bytes[i] == b'\\'
                && matches!(
                    bytes[i + 1],
                    b'\\'
                        | b'`'
                        | b'*'
                        | b'_'
                        | b'{'
                        | b'}'
                        | b'['
                        | b']'
                        | b'('
                        | b')'
                        | b'#'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'!'
                )
            {
                matches.push(dashed[i..i + 2].to_string());
                i += 2;
            } else {
                i += 1;
            }
        }
    }

    // 2. Wrappers
    matches.extend(wrappers(&dashed));

    // 3. Links: /(!?\[)[^\]]+\]\(([^)"']+).*?\)/
    {
        let mut i = 0;
        while i < bytes.len() {
            let start_bracket = if bytes[i] == b'!' && i + 1 < bytes.len() && bytes[i + 1] == b'['
            {
                i + 1
            } else if bytes[i] == b'[' {
                i
            } else {
                i += 1;
                continue;
            };
            // Match [^\]]+
            let mut p = start_bracket + 1;
            while p < bytes.len() && bytes[p] != b']' {
                p += 1;
            }
            if p > start_bracket + 1
                && p + 1 < bytes.len()
                && bytes[p] == b']'
                && bytes[p + 1] == b'('
            {
                let url_start = p + 2;
                let mut q = url_start;
                while q < bytes.len() && !matches!(bytes[q], b')' | b'"' | b'\'') {
                    q += 1;
                }
                if q > url_start {
                    // Find closing ')' without crossing '\n' (since `.*?` doesn't match '\n')
                    let mut r = q;
                    while r < bytes.len() && bytes[r] != b')' && bytes[r] != b'\n' {
                        r += 1;
                    }
                    if r < bytes.len() && bytes[r] == b')' {
                        matches.push(format!("link:{}", &dashed[url_start..q]));
                        i = r + 1;
                        continue;
                    }
                }
            }
            i += 1;
        }
    }

    // 4. Multiline checks (only if dashed contains '\n')
    if dashed.contains('\n') {
        // 4a. ATX headings: /^(\#{1,6})\s+[^#]*#*$/
        // Scan at each line start; in Ruby [^#]* can cross newlines until a line end.
        {
            let mut pos = 0;
            while pos < bytes.len() {
                let at_bol = pos == 0 || bytes[pos - 1] == b'\n';
                if at_bol && bytes[pos] == b'#' {
                    let mut h = 0;
                    while pos + h < bytes.len() && bytes[pos + h] == b'#' && h < 6 {
                        h += 1;
                    }
                    let mut p = pos + h;
                    let ws_start = p;
                    while p < bytes.len() && is_ruby_ws(bytes[p]) {
                        p += 1;
                    }
                    if p > ws_start {
                        // Greedy [^#]* then #* up to end-of-line ($)
                        let mut q = p;
                        while q < bytes.len() && bytes[q] != b'#' {
                            q += 1;
                        }
                        let mut r = q;
                        while r < bytes.len() && bytes[r] == b'#' {
                            r += 1;
                        }
                        // Backtrack to find the furthest EOL (end of string or before '\n')
                        let mut end = None;
                        if r == bytes.len() || bytes[r] == b'\n' {
                            end = Some(r);
                        } else {
                            // Backtrack into [^#]* to find a '\n'
                            for k in (p..=q).rev() {
                                if k < bytes.len() && bytes[k] == b'\n' {
                                    end = Some(k);
                                    break;
                                }
                            }
                        }
                        if let Some(match_end) = end {
                            matches.push(format!("h{h}"));
                            pos = if match_end < bytes.len() {
                                match_end + 1
                            } else {
                                bytes.len()
                            };
                            continue;
                        }
                    }
                }
                // Advance to next line
                match dashed[pos..].find('\n') {
                    Some(nl) => pos += nl + 1,
                    None => break,
                }
            }
        }

        // 4b. Setext headings: /^[^=\-\n]+\n^(=+|-+)$/
        {
            let lines: Vec<&str> = dashed.split('\n').collect();
            let mut idx = 0;
            while idx + 1 < lines.len() {
                let l1 = lines[idx];
                let l2 = lines[idx + 1];
                let l1_ok = !l1.is_empty() && !l1.bytes().any(|b| b == b'=' || b == b'-');
                let l2_eq = !l2.is_empty() && l2.bytes().all(|b| b == b'=');
                let l2_dash = !l2.is_empty() && l2.bytes().all(|b| b == b'-');
                if l1_ok && (l2_eq || l2_dash) {
                    matches.push(if l2_eq { "h1" } else { "h2" }.to_string());
                    idx += 2;
                } else {
                    idx += 1;
                }
            }
        }

        // 4c. Horizontal rules: /^((\s*\*\s*){3,}|(\s*-\s*){3,}|(\s*_\s*){3,})$/
        for line in dashed.split('\n') {
            for marker in [b'*', b'-', b'_'] {
                let mut count = 0usize;
                let mut ok = true;
                for b in line.bytes() {
                    if b == marker {
                        count += 1;
                    } else if !is_ruby_ws(b) {
                        ok = false;
                        break;
                    }
                }
                if ok && count >= 3 {
                    matches.push("hr".to_string());
                    break;
                }
            }
        }

        // 4d. List items: LIST_ITEM_PATTERN
        let mut i = 0;
        while i < dashed.len() {
            if let Some((end, is_ordered)) = match_list_item_at(&dashed, i) {
                matches.push(if is_ordered { "1." } else { "*" }.to_string());
                i = end;
            } else {
                match dashed[i..].find('\n') {
                    Some(nl) => i += nl + 1,
                    None => break,
                }
            }
        }
    }

    matches.sort();
    matches.dedup();
    matches
}

fn load_yaml_or_prompt(path: Option<&str>, prompt_msg: &str) -> Result<Value> {
    if let Some(p) = path {
        return Ok(yaml::decode(&fs::read_to_string(p)?)?);
    }
    let stdin = io::stdin();
    loop {
        println!("{prompt_msg}");
        io::stdout().flush()?;
        let mut line = String::new();
        if stdin.read_line(&mut line)? == 0 {
            return Err("EOFError".into());
        }
        let file = line.trim();
        if Path::new(file).is_file()
            && let Ok(text) = fs::read_to_string(file)
            && let Ok(doc) = yaml::decode(&text)
        {
            return Ok(doc);
        }
    }
}

fn interactive_confirm(items: &[String], description: &str) -> Result<ImportAction> {
    let stdin = io::stdin();
    loop {
        println!(
            "Warning: {} {description}. What would you like to do?",
            items.len()
        );
        println!(" [C] continue anyway");
        println!(" [V] view {description}");
        println!(" [D] debug");
        println!(" [Q] quit");
        io::stdout().flush()?;
        let mut line = String::new();
        if stdin.read_line(&mut line)? == 0 {
            return Err("EOFError".into());
        }
        match line.trim().to_ascii_uppercase().as_str() {
            "C" => return Ok(ImportAction::Accept),
            "Q" => return Ok(ImportAction::Abort),
            "V" => println!("{}", items.join("\n")),
            "D" => eprintln!("Debug mode is not available in the Rust CLI"),
            _ => {}
        }
    }
}

pub fn import(params: &[String], auto: bool) -> Result<()> {
    let (source_arg, translated_arg) = if auto {
        let translated = params
            .first()
            .filter(|s| !s.is_empty())
            .ok_or("Need translated_file")?;
        let source = params
            .get(1)
            .filter(|s| !s.is_empty())
            .map(String::as_str)
            .unwrap_or(BASE_EN_YML);
        (Some(source), Some(translated.as_str()))
    } else {
        (
            params.first().filter(|s| !s.is_empty()).map(String::as_str),
            params.get(1).filter(|s| !s.is_empty()).map(String::as_str),
        )
    };

    let original = load_yaml_or_prompt(source_arg, "Enter path to original en.yml file:")?;
    let incoming = load_yaml_or_prompt(translated_arg, "Enter path to translated file:")?;

    let mut importer = I18nImport::new(&original, incoming)?;
    let locale = importer.language.clone();
    if locale.is_empty()
        || !locale
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err("Invalid locale".into());
    }

    let mut auto_errors: Vec<serde_json::Value> = Vec::new();

    // 1. compare_translations (missing, unexpected)
    for (items, description) in [
        (importer.missing_keys(), "missing translations"),
        (importer.unexpected_keys(), "unexpected translations"),
    ] {
        if items.is_empty() {
            continue;
        }
        let action = if !auto {
            interactive_confirm(&items, description)?
        } else {
            ImportAction::Accept
        };
        if action == ImportAction::Abort {
            return Ok(());
        }
    }

    // 2. compare_mismatches (placeholders, markdown/wrappers)
    importer.find_mismatches();
    let mismatch_groups = [
        (
            importer.placeholder_mismatches.clone(),
            "placeholder mismatches",
        ),
        (
            importer.markdown_mismatches.clone(),
            "markdown/wrapper mismatches",
        ),
    ];
    for (mismatches, description) in mismatch_groups {
        if mismatches.is_empty() {
            continue;
        }
        let action = if !auto {
            let formatted: Vec<String> = mismatches.iter().map(ToString::to_string).collect();
            interactive_confirm(&formatted, description)?
        } else {
            for m in &mismatches {
                auto_errors.push(json!({
                    "key": m.key,
                    "expected": m.expected,
                    "actual": m.actual,
                }));
            }
            ImportAction::Discard
        };
        match action {
            ImportAction::Abort => return Ok(()),
            ImportAction::Discard => {
                importer
                    .new_translations
                    .retain(|k, _| !mismatches.iter().any(|m| m.key == k));
            }
            ImportAction::Accept => {}
        }
    }

    let result = importer.complete_translations()?;
    let doc = Value::Hash(vec![(Value::Str(locale.clone()), result)]);
    let mut content = yaml::encode_unwrapped(&doc);
    if auto {
        content.insert_str(0, AUTOIMPORT_HEADER);
    }
    let out_path = format!("config/locales/{locale}.yml");
    fs::write(&out_path, content)?;

    if auto {
        println!(
            "{}",
            serde_json::to_string(&json!({
                "language": locale,
                "errors": auto_errors,
            }))?
        );
    }
    Ok(())
}

/// Pure-Rust implementation of the `i18n:export` YAML diff (writes `en.yml`).
pub fn write_export_diff(previous: &[u8]) -> Result<()> {
    let old = if previous.is_empty() {
        OrderedMap::new()
    } else {
        let text = std::str::from_utf8(previous)?;
        flatten_keys(&yaml::decode(text)?)
    };
    let mut current = flatten_keys(&yaml::decode(&fs::read_to_string(BASE_EN_YML)?)?);
    if !previous.is_empty() {
        current.retain(|k, v| !old.get(k).is_some_and(|ov| yaml_ops::yaml_eq(ov, v)));
    }
    let expanded = expand_keys(&current);
    fs::write("en.yml", yaml::encode_unwrapped(&expanded))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lolcalize_matches_canvas_specs() {
        assert_eq!(let_there_be_lols("hello"), "hElLo! LOL!");
        assert_eq!(let_there_be_lols("hello world"), "hElLo wOrLd LOL!");
        assert_eq!(let_there_be_lols("hello."), "hElLo!!?!  LOL!");
        assert_eq!(let_there_be_lols("hello. world"), "hElLo!!?! WoRlD LOL!");
        assert_eq!(let_there_be_lols("hello %{count}"), "hElLo! LOL! %{count}");
        assert_eq!(let_there_be_lols("hello *world*"), "hElLo! LOL! *wOrLd! LOL!*");
        assert_eq!(let_there_be_lols("  leading"), "  lEaDiNg! LOL!");
        assert_eq!(let_there_be_lols("a"), "a!");
        assert_eq!(let_there_be_lols("ab"), "aB! LOL!");
    }

    #[test]
    fn markdown_and_wrappers_matches_canvas_specs() {
        assert_eq!(
            markdown_and_wrappers("[hello](http://foo.bar)"),
            vec!["link:http://foo.bar"]
        );
        assert_eq!(markdown_and_wrappers("3 \\* 3"), vec!["\\*"]);
        assert_eq!(markdown_and_wrappers("hello *world*"), vec!["*-wrap"]);
        assert_eq!(markdown_and_wrappers("hello * world *"), vec!["*-wrap"]);
        assert_eq!(
            markdown_and_wrappers("hello * **world** *"),
            vec!["**-wrap", "*-wrap"]
        );
        assert!(markdown_and_wrappers("# users").is_empty());
        assert!(markdown_and_wrappers("---").is_empty());
        assert!(markdown_and_wrappers("* item").is_empty());
        assert_eq!(markdown_and_wrappers("# heading\nbody"), vec!["h1"]);
        assert_eq!(markdown_and_wrappers("title\n==="), vec!["h1"]);
        assert_eq!(markdown_and_wrappers("title\n---"), vec!["h2", "hr"]);
        assert_eq!(markdown_and_wrappers("top\n---\n"), vec!["h2", "hr"]);
        assert_eq!(markdown_and_wrappers("a\n* item\n1. num"), vec!["*", "1."]);
    }

    #[test]
    fn fix_plural_keys_copies_other_to_missing_one() {
        let mut flat = OrderedMap::new();
        flat.insert("some.key.other".into(), Value::Str("value".into()));
        fix_plural_keys(&mut flat);
        assert_eq!(flat.get("some.key.one"), Some(&Value::Str("value".into())));

        let mut flat2 = OrderedMap::new();
        flat2.insert("some.key.other".into(), Value::Str("value".into()));
        flat2.insert("some.key.one".into(), Value::Str("other value".into()));
        fix_plural_keys(&mut flat2);
        assert_eq!(
            flat2.get("some.key.one"),
            Some(&Value::Str("other value".into()))
        );
    }
}
