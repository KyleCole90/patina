//! The Rails i18n catalogue (`config/locales/<locale>.yml`), for answers in
//! a locale other than English. English keeps its fast path: callers pass
//! the English default and get it back untouched for `en`.
//!
//! Lookup follows `I18n.t(key, default:)` with `config.i18n.fallbacks`:
//! each locale of `CanvasI18nFallbacks.fallbacks(locale)` then `en`, and the
//! default when no file has the key.

use chrono::{Datelike, NaiveDateTime, Timelike};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Default)]
struct CatalogueData {
    scalars: HashMap<String, String>,
    seqs: HashMap<String, Vec<Option<String>>>,
}

type Catalogue = Arc<CatalogueData>;

/// `CanvasI18nFallbacks.fallbacks(locale)` plus the default locale, for the
/// tag shapes `config/locales` has (`ll`, `ll-RR`, `ll-Ssss`, `ll-x-k12`).
pub fn fallbacks(locale: &str) -> Vec<String> {
    let mut parts = locale.split('-');
    let lang = parts.next().unwrap_or_default();
    let (mut script, mut region, mut private) = (None, None, None);
    let rest: Vec<&str> = parts.collect();
    let mut i = 0;
    while i < rest.len() {
        let p = rest[i];
        if p.eq_ignore_ascii_case("x") {
            private = Some(format!("-{}", rest[i..].join("-")));
            break;
        } else if p.len() == 4 && p.chars().all(|c| c.is_ascii_alphabetic()) && script.is_none() {
            script = Some(format!("-{p}"));
        } else if (p.len() == 2 && p.chars().all(|c| c.is_ascii_alphabetic()))
            || (p.len() == 3 && p.chars().all(|c| c.is_ascii_digit()))
        {
            region = Some(format!("-{p}"));
        }
        i += 1;
    }
    let caps = [Some(lang.to_string()), script, region, private];
    // FALLBACK_ORDER without the variant and extension captures
    const ORDER: &[&[usize]] = &[&[0, 1, 2, 3], &[0, 1, 2, 3], &[0, 1, 2, 3], &[0, 1, 3], &[0, 1, 2], &[0, 2, 3], &[0, 2], &[0, 3], &[0, 1], &[0]];
    let mut out: Vec<String> = Vec::new();
    for o in ORDER {
        let tag: String = o.iter().filter_map(|&i| caps[i].as_deref()).collect();
        if !out.contains(&tag) {
            out.push(tag);
        }
    }
    if !out.iter().any(|l| l == "en") {
        out.push("en".into());
    }
    out
}

fn root() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into()))
}

/// The scalars and scalar sequences under `root.<locale>` of a YAML document,
/// by dotted path, read from parser events so a repeated key keeps its last
/// value, as Psych does (`locales.yml` repeats keys, which `YamlLoader` refuses).
fn flatten_locale(text: &str, locale: &str, out: &mut CatalogueData) {
    use yaml_rust2::parser::{Event, EventReceiver, Parser};
    use yaml_rust2::scanner::TScalarStyle;
    enum Frame {
        Map { path: String, key: Option<String>, seen: std::collections::HashSet<String> },
        Seq { path: Option<String>, items: Vec<Option<String>> },
        Skip,
    }
    struct Flat<'a> {
        stack: Vec<Frame>,
        out: &'a mut CatalogueData,
        want: String,
    }
    impl Flat<'_> {
        fn child_path(&self) -> Option<String> {
            match self.stack.last() {
                None => Some(String::new()),
                Some(Frame::Map { path, key: Some(k), .. }) => Some(if path.is_empty() { k.clone() } else { format!("{path}.{k}") }),
                _ => None,
            }
        }
        fn value_done(&mut self) {
            if let Some(Frame::Map { key, .. }) = self.stack.last_mut() {
                *key = None;
            }
        }
    }
    impl EventReceiver for Flat<'_> {
        fn on_event(&mut self, ev: Event) {
            match ev {
                Event::MappingStart(..) => {
                    let frame = match self.child_path() {
                        Some(path) => Frame::Map { path, key: None, seen: Default::default() },
                        None => Frame::Skip,
                    };
                    self.stack.push(frame);
                }
                Event::SequenceStart(..) => {
                    let frame = match self.child_path() {
                        Some(p) => Frame::Seq {
                            path: p.strip_prefix(&self.want).map(str::to_string),
                            items: Vec::new(),
                        },
                        None => Frame::Skip,
                    };
                    self.stack.push(frame);
                }
                Event::MappingEnd => {
                    self.stack.pop();
                    self.value_done();
                }
                Event::SequenceEnd => {
                    if let Some(Frame::Seq { path: Some(rest), items }) = self.stack.pop() {
                        self.out.scalars.remove(&rest);
                        self.out.seqs.insert(rest, items);
                    }
                    self.value_done();
                }
                Event::Scalar(v, style, ..) => match self.stack.last_mut() {
                    Some(Frame::Map { key: k @ None, seen, path }) => {
                        // a repeated key replaces the whole earlier value
                        if !seen.insert(v.clone()) {
                            let full = if path.is_empty() { v.clone() } else { format!("{path}.{v}") };
                            if let Some(rest) = full.strip_prefix(&self.want) {
                                let sub = format!("{rest}.");
                                self.out.scalars.retain(|k, _| k != rest && !k.starts_with(&sub));
                                self.out.seqs.retain(|k, _| k != rest && !k.starts_with(&sub));
                            }
                        }
                        *k = Some(v);
                    }
                    Some(Frame::Map { key: Some(_), .. }) => {
                        let path = self.child_path().unwrap_or_default();
                        let null = style == TScalarStyle::Plain && matches!(v.as_str(), "~" | "null" | "Null" | "NULL" | "");
                        if let Some(rest) = path.strip_prefix(&self.want) {
                            self.out.seqs.remove(rest);
                            if null {
                                self.out.scalars.remove(rest);
                            } else {
                                self.out.scalars.insert(rest.to_string(), v);
                            }
                        }
                        self.value_done();
                    }
                    Some(Frame::Seq { path: Some(_), items }) => {
                        let null = style == TScalarStyle::Plain && matches!(v.as_str(), "~" | "null" | "Null" | "NULL" | "");
                        items.push(if null { None } else { Some(v) });
                    }
                    _ => {}
                },
                Event::Alias(_) => self.value_done(),
                _ => {}
            }
        }
    }
    let mut flat = Flat { stack: Vec::new(), out, want: format!("{locale}.") };
    let mut parser = Parser::new_from_str(text);
    let _ = parser.load(&mut flat, false);
}

/// The flattened `<locale>.yml` (keys without the locale prefix) with the
/// locale's `locales.yml` and `community.csv` entries over it, as `config.i18n.load_path`
/// loads them; empty when the file is missing or isn't a locale file.
fn catalogue(locale: &str) -> Catalogue {
    static CACHE: OnceLock<Mutex<HashMap<String, Catalogue>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(c) = cache.lock().unwrap().get(locale) {
        return c.clone();
    }
    let mut data = CatalogueData::default();
    // only known locale names reach the file system
    if locale.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        for file in [format!("config/locales/{locale}.yml"), "config/locales/locales.yml".to_string()] {
            if let Ok(text) = std::fs::read_to_string(root().join(file)) {
                flatten_locale(&text, locale, &mut data);
            }
        }
        // I18n::Backend::CSV#load_csv. The community file has unquoted
        // URL columns, headed by locale. Empty fields replace YAML with
        // nil, so lookup continues along the locale fallback chain.
        if let Ok(csv) = std::fs::read_to_string(root().join("config/locales/community.csv")) {
            let mut rows = csv.lines();
            if let Some(column) = rows.next().and_then(|h| h.split(',').skip(1).position(|l| l == locale)) {
                for row in rows {
                    let Some((key, urls)) = row.split_once(',') else { continue };
                    let path = format!("community.{key}");
                    if let Some(url) = urls.split(',').nth(column).filter(|url| !url.is_empty()) {
                        data.scalars.insert(path, url.to_owned());
                    } else {
                        data.scalars.remove(&path);
                    }
                }
            }
        }
    }
    let c = Arc::new(data);
    cache.lock().unwrap().insert(locale.to_string(), c.clone());
    c
}

/// `I18n.backend.send(:lookup, locale, key)`: the locale's own value, with
/// no fallbacks (`bigeasy_locale`, `moment_locale`, `rtl`, ...).
pub fn meta(locale: &str, key: &str) -> Option<String> {
    catalogue(locale).scalars.get(key).cloned()
}

/// `I18n.bigeasy_locale`.
pub fn bigeasy_locale(locale: &str) -> String {
    meta(locale, "bigeasy_locale").unwrap_or_else(|| locale.replace('-', "_"))
}

/// `I18n.moment_locale`.
pub fn moment_locale(locale: &str) -> String {
    meta(locale, "moment_locale").unwrap_or_else(|| locale.to_lowercase())
}

/// `I18n.fullcalendar_locale`.
pub fn fullcalendar_locale(locale: &str) -> String {
    meta(locale, "fullcalendar_locale").unwrap_or_else(|| locale.to_lowercase())
}

/// `I18n.rtl?`.
pub fn rtl(locale: &str) -> bool {
    meta(locale, "rtl").as_deref() == Some("true")
}

/// `ApplicationHelper#direction`: flips `"left"` and `"right"` in RTL locales.
pub fn direction(locale: &str, side: &str) -> &'static str {
    match (rtl(locale), side) {
        (true, "left") | (false, "right") => "right",
        _ => "left",
    }
}

/// `ApplicationHelper#join_title`: joins non-blank parts with `t("#title_separator", ": ")`.
pub fn join_title(locale: &str, parts: &[&str]) -> String {
    let sep = t(locale, "title_separator", ": ", &[]);
    let non_blank: Vec<&str> = parts.iter().copied().filter(|s| !s.trim().is_empty()).collect();
    non_blank.join(&sep)
}

/// `I18n.fallbacks[locale]`, as `ENV.LOCALES` lists it.
pub fn js_locales(locale: &str) -> Vec<String> {
    fallbacks(locale)
}

/// `I18n.t(key, default)` in `locale`, uninterpolated. `key` is the absolute
/// key (`#assignment_group.default_name` is `assignment_group.default_name`).
pub fn lookup(locale: &str, key: &str) -> Option<String> {
    if locale == "en" {
        return None;
    }
    fallbacks(locale).iter().take_while(|l| *l != "en").find_map(|l| catalogue(l).scalars.get(key).cloned())
}

/// Scalar lookup along the full fallback chain including `en` (for date/time
/// formats and `time.am`/`time.pm` defined in `en.yml`).
pub fn lookup_with_en(locale: &str, key: &str) -> Option<String> {
    fallbacks(locale).iter().find_map(|l| catalogue(l).scalars.get(key).cloned())
}

/// Sequence lookup along the full fallback chain including `en` (for month/day names).
pub fn lookup_seq(locale: &str, key: &str) -> Option<Vec<Option<String>>> {
    fallbacks(locale).iter().find_map(|l| catalogue(l).seqs.get(key).cloned())
}

/// `t(key, default, vars)`: the translation in `locale`, or the English
/// default, with `%{name}` interpolated, and i18nliner's escapes undone
/// (a backslash-star is `*`, two backslashes are one).
pub fn t(locale: &str, key: &str, default: &str, vars: &[(&str, &str)]) -> String {
    unprotect(&t_protected(locale, key, default, vars))
}

/// [`t`] before i18nliner's unescaping: two backslashes and a
/// backslash-star are held as private-use characters, so a wrapper's `*`
/// runs don't see them.
fn t_protected(locale: &str, key: &str, default: &str, vars: &[(&str, &str)]) -> String {
    let mut s = lookup(locale, key).unwrap_or_else(|| default.to_string());
    for (k, v) in vars {
        s = s.replace(&format!("%{{{k}}}"), v);
    }
    s.replace("\\\\", "\u{E124}").replace("\\*", "\u{E123}")
}

fn unprotect(s: &str) -> String {
    s.replace('\u{E123}', "*").replace('\u{E124}', "\\")
}

/// `t(key, default, vars, wrapper:)`, HTML: the translation escaped, then
/// i18nliner's `apply_wrappers` (`*run*` takes `wrappers[0]`, `**run**`
/// `wrappers[1]`, ...; `\\1` in a wrapper is the run). An empty `key` is the
/// key inferred from `default`.
pub fn t_wrapped(locale: &str, key: &str, default: &str, vars: &[(&str, &str)], wrappers: &[&str]) -> String {
    let key = if key.is_empty() { inferred_key(default).unwrap_or_default() } else { key.to_string() };
    let escaped = crate::redirect::html_escape(&t_protected(locale, &key, default, vars));
    unprotect(&wrap(&escaped, wrappers))
}

/// i18nliner's inferred key for `t("English text")`
/// (`inferred_key_format :underscored_crc32`, `underscored_key_length 50`):
/// the text underscored, then the CRC-32 of `"<length>:<text>"`. `None` for
/// non-ASCII text, which `I18n.transliterate` would rewrite first.
pub fn inferred_key(default: &str) -> Option<String> {
    if !default.is_ascii() {
        return None;
    }
    // `normalize_default(remove_whitespace: true)`: runs of whitespace are one space
    let text = default.split_whitespace().collect::<Vec<_>>().join(" ");
    // `keyify_underscored`: downcase, `gsub(/[^a-z0-9_]+/, "_")`,
    // `gsub!(/\A_|_\z/, "")`, then the first 50 characters
    let mut key = String::new();
    let mut gap = false;
    for c in text.to_ascii_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' {
            if gap {
                key.push('_');
            }
            gap = false;
            key.push(c);
        } else {
            gap = true;
        }
    }
    if gap {
        key.push('_');
    }
    let key = key.strip_prefix('_').unwrap_or(&key);
    let key = key.strip_suffix('_').unwrap_or(key);
    let key: String = key.chars().take(50).collect();
    let crc = crc32(format!("{}:{text}", text.len()).as_bytes());
    Some(format!("{key}_{crc:x}"))
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// `t("English text", vars)` with an inferred key.
pub fn t_inferred(locale: &str, default: &str, vars: &[(&str, &str)]) -> String {
    match inferred_key(default) {
        Some(key) => t(locale, &key, default, vars),
        None => t(locale, "", default, vars),
    }
}

/// `I18n.t(key, {one:, other:}, count:)` with `Backend::Base#pluralize`
/// (`zero` only when the entry has one) and `DontTrustPluralizations`: the
/// first locale in the chain with the entry decides, and a missing form is
/// `""`. `%{count}` is the count with the locale's delimiter.
pub fn t_count(locale: &str, key: &str, one: &str, other: &str, count: i64, vars: &[(&str, &str)]) -> String {
    unprotect(&t_count_protected(locale, key, one, other, count, vars))
}

fn t_count_protected(locale: &str, key: &str, one: &str, other: &str, count: i64, vars: &[(&str, &str)]) -> String {
    let form = |c: &Catalogue| -> Option<Option<String>> {
        let get = |f: &str| c.scalars.get(&format!("{key}.{f}")).cloned();
        let (zero, o, ot) = (get("zero"), get("one"), get("other"));
        if zero.is_none() && o.is_none() && ot.is_none() && get("few").is_none() && get("many").is_none() {
            return None;
        }
        Some(match count {
            0 if zero.is_some() => zero,
            1 => o,
            _ => ot,
        })
    };
    let found = if locale == "en" {
        None
    } else {
        fallbacks(locale).iter().take_while(|l| *l != "en").find_map(|l| form(&catalogue(l)))
    };
    let mut s = match found {
        Some(f) => f.unwrap_or_default(),
        None => (if count == 1 { one } else { other }).to_string(),
    };
    s = s.replace("%{count}", &delimited(locale, count));
    for (k, v) in vars {
        s = s.replace(&format!("%{{{k}}}"), v);
    }
    s.replace("\\\\", "\u{E124}").replace("\\*", "\u{E123}")
}

/// [`t_count`] with HTML escaping and i18nliner wrappers applied.
pub fn t_count_wrapped(
    locale: &str,
    key: &str,
    one: &str,
    other: &str,
    count: i64,
    vars: &[(&str, &str)],
    wrappers: &[&str],
) -> String {
    let key = if key.is_empty() { inferred_key(other).unwrap_or_default() } else { key.to_string() };
    let escaped = crate::redirect::html_escape(&t_count_protected(locale, &key, one, other, count, vars));
    unprotect(&wrap(&escaped, wrappers))
}

/// [`t_count`] with the key inferred from `other`.
pub fn t_count_inferred(locale: &str, one: &str, other: &str, count: i64, vars: &[(&str, &str)]) -> String {
    let key = inferred_key(other).unwrap_or_default();
    t_count(locale, &key, one, other, count, vars)
}

/// `Pronouns.translate_pronouns`: the three built-in pronouns translated,
/// anything else as stored.
pub fn pronouns(locale: &str, stored: &str) -> String {
    match stored {
        "she_her" => t_inferred(locale, "She/Her", &[]),
        "he_him" => t_inferred(locale, "He/Him", &[]),
        "they_them" => t_inferred(locale, "They/Them", &[]),
        other => other.to_string(),
    }
}

/// `I18n.form_proper_noun_singular_genitive(noun)`.
pub fn proper_noun_genitive(locale: &str, noun: &str) -> String {
    if locale.starts_with("de") && noun.ends_with(['s', 'ß', 'x', 'z']) {
        return format!("{noun}'");
    }
    t(locale, "proper_noun_singular_genitive", "%{noun}'s", &[("noun", noun)])
}

/// `before_label(text)`: `t("#before_label_wrapper", "%{text}:")`.
pub fn before_label(locale: &str, text: &str) -> String {
    t(locale, "before_label_wrapper", "%{text}:", &[("text", text)])
}

/// `datepicker_screenreader_prompt` (the `datetime` format).
pub fn datepicker_screenreader_prompt(locale: &str) -> String {
    format!(
        "{} {}",
        t(locale, "helpers.accessible_date_prompt", "Format Like", &[]),
        t(locale, "helpers.accessible_date_format", "YYYY-MM-DD hh:mm", &[])
    )
}

/// `ActiveSupport::NumberHelper.number_to_delimited` in `locale`.
pub fn delimited(locale: &str, n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    if digits.len() <= 3 {
        return n.to_string();
    }
    let sep = lookup(locale, "number.format.delimiter").unwrap_or_else(|| ",".into());
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push_str(&sep);
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

/// i18nliner's `apply_wrappers` on an already HTML-escaped translation:
/// the wrapper for `*` repeated `i + 1` times is `wrappers[i]`, longest
/// first, each `K(.*?)K` replaced with the wrapper (`\\1` the run).
pub fn wrap(escaped: &str, wrappers: &[&str]) -> String {
    let mut out = escaped.to_string();
    for (i, w) in wrappers.iter().enumerate().rev() {
        let delim = "*".repeat(i + 1);
        let mut done = String::new();
        let mut rest = out.as_str();
        while let Some(start) = rest.find(&delim) {
            let after = &rest[start + delim.len()..];
            let Some(len) = after.find(&delim) else { break };
            // Ruby's `.` stops at a newline: the match starts one later
            if after[..len].contains('\n') {
                done.push_str(&rest[..start + 1]);
                rest = &rest[start + 1..];
                continue;
            }
            done.push_str(&rest[..start]);
            done.push_str(&w.replace("\\1", &after[..len]));
            rest = &after[len + delim.len()..];
        }
        done.push_str(rest);
        out = done;
    }
    out
}

/// HTML-escapes `raw` and wraps `*...*` runs with `open`..`close`.
pub fn wrap_html_first(raw: &str, open: &str, close: &str) -> String {
    let escaped = crate::redirect::html_escape(raw);
    let wrapper = format!("{open}\\1{close}");
    wrap(&escaped, &[&wrapper])
}

/// TextHelper#mt for single-line translations with untrusted string values.
/// Escape before interpolation, then let Redcarpet parse the entire sentence
/// (an empty value inside **...** changes the surrounding Markdown).
pub fn mt_title(locale: &str, key: &str, default: &str, vars: &[(&str, &str)]) -> String {
    let values: Vec<_> = vars.iter().map(|(key, value)| {
        let mut escaped = String::new();
        for ch in value.split_ascii_whitespace().collect::<Vec<_>>().join(" ").trim_matches('\0').chars() {
            if r"\`*_{}[]()#+-.!".contains(ch) {
                escaped.push('\\');
            }
            // i18nliner's wrapper processing consumes one level of escaping.
            if ch == '*' {
                escaped.push('\\');
            }
            escaped.push(ch);
        }
        (*key, escaped)
    }).collect();
    let args: Vec<_> = values.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let text = t(locale, key, default, &args);
    let html = redcarpet::render_html(&crate::redirect::html_escape(&text), "");
    let html = html.trim();
    html.strip_prefix("<p>").and_then(|s| s.strip_suffix("</p>"))
        .filter(|s| !s.contains("<p>")).unwrap_or(html).trim().to_owned()
}

/// Renders a subset of Canvas's `mt` (Markdown-translated string):
/// `**bold**`, `[text](url)`, `  \n` -> `<br />\n`, and multi-paragraph `<p>` blocks.
/// An `mt` value as Rails renders it: i18nliner's `markdown_escape` makes it
/// literal, so it is `h` of the value with ASCII whitespace runs squished and
/// the ends stripped. `None` where Redcarpet still reads it (a backslash) or
/// for a blank value (an empty `**%{x}**` stays as asterisks).
pub fn mt_value(v: &str) -> Option<String> {
    let squished = v.split(|c: char| c.is_ascii_whitespace()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    let squished = squished.trim_matches('\0');
    (!squished.is_empty() && !squished.contains('\\')).then(|| crate::redirect::html_escape(squished))
}

/// [`mt`] with user-supplied values, each rendered by [`mt_value`]; `None`
/// when one of them can't be.
pub fn mt_literal(locale: &str, key: &str, default: &str, vars: &[(&str, &str)]) -> Option<String> {
    let values = vars.iter().map(|(_, v)| mt_value(v)).collect::<Option<Vec<_>>>()?;
    let marks: Vec<String> = (0..vars.len()).map(|i| char::from_u32(0xE200 + i as u32).unwrap().to_string()).collect();
    let placeholders: Vec<(&str, &str)> = vars.iter().zip(&marks).map(|((k, _), m)| (*k, m.as_str())).collect();
    let mut out = mt(locale, key, default, &placeholders);
    for (m, v) in marks.iter().zip(&values) {
        out = out.replace(m.as_str(), v);
    }
    Some(out)
}

pub fn mt(locale: &str, key: &str, default: &str, vars: &[(&str, &str)]) -> String {
    let raw = t(locale, key, default, vars).replace("\\*", "*");
    let render_inline = |s: &str| -> String {
        let mut out = String::with_capacity(s.len());
        let bytes = s.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            // Backslash-quote (`\"`): ERB::Util.h escapes `"` to `&quot;`, then Redcarpet turns `\&` into `&amp;`.
            if bytes[i..].starts_with(b"\\\"") {
                out.push_str("&amp;quot;");
                i += 2;
                continue;
            }
            // Hard break: 2+ spaces followed by `\n`
            if bytes[i] == b' ' {
                let mut j = i;
                while j < bytes.len() && bytes[j] == b' ' {
                    j += 1;
                }
                if j - i >= 2 && j < bytes.len() && bytes[j] == b'\n' {
                    out.push_str("<br />");
                    i = j + 1;
                    continue;
                }
            }
            // `**bold**` (non-empty)
            if bytes[i..].starts_with(b"**") {
                if let Some(end) = s[i + 2..].find("**") {
                    if end > 0 && !s[i + 2..i + 2 + end].contains('\n') {
                        out.push_str("<strong>");
                        out.push_str(&crate::redirect::html_escape(&s[i + 2..i + 2 + end]));
                        out.push_str("</strong>");
                        i += 4 + end;
                        continue;
                    }
                }
            }
            // `*em*` (single asterisk, non-empty, not `**`)
            if bytes[i] == b'*' && !bytes[i..].starts_with(b"**") {
                if let Some(end) = s[i + 1..].find('*') {
                    if end > 0 && !s[i + 1..i + 1 + end].contains('\n') {
                        out.push_str("<em>");
                        let inner = &s[i + 1..i + 1 + end];
                        out.push_str(&crate::redirect::html_escape(&inner.replace("\\\"", "\x01")).replace('\x01', "&amp;quot;"));
                        out.push_str("</em>");
                        i += 2 + end;
                        continue;
                    }
                }
            }
            // `[label](url)`
            if bytes[i] == b'[' {
                if let Some(close_br) = s[i + 1..].find("](") {
                    let url_start = i + 1 + close_br + 2;
                    if let Some(close_p) = s[url_start..].find(')') {
                        let label = &s[i + 1..i + 1 + close_br];
                        let url = &s[url_start..url_start + close_p];
                        if !label.contains('\n') && !url.contains('\n') {
                            out.push_str("<a href=\"");
                            out.push_str(&crate::redirect::html_escape(url));
                            out.push_str("\">");
                            out.push_str(&crate::redirect::html_escape(label));
                            out.push_str("</a>");
                            i = url_start + close_p + 1;
                            continue;
                        }
                    }
                }
            }
            let ch = s[i..].chars().next().unwrap();
            match ch {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                '\'' => out.push_str("&#39;"),
                _ => out.push(ch),
            }
            i += ch.len_utf8();
        }
        out
    };
    // Split on blank lines (`\n\s*\n`)
    let mut paras: Vec<String> = Vec::new();
    let mut cur = String::new();
    for line in raw.lines() {
        if line.trim().is_empty() {
            if !cur.trim().is_empty() {
                paras.push(std::mem::take(&mut cur));
            }
        } else {
            if !cur.is_empty() {
                cur.push('\n');
            }
            cur.push_str(line);
        }
    }
    if !cur.trim().is_empty() {
        paras.push(cur);
    }
    if paras.len() <= 1 {
        paras.into_iter().next().map(|p| render_inline(p.trim())).unwrap_or_default()
    } else {
        paras
            .into_iter()
            .map(|p| format!("<p>{}</p>", render_inline(p.trim())))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// A translatable run in rendered HTML is `⟦key⟧text⟦/⟧` ([`resolve`]):
/// `key` is absolute, or empty for the key i18nliner infers from the text,
/// and the text is the English default, already HTML-escaped. A key
/// starting with `:` is a `before_label` (`Text:` in English). A handler
/// marks runs inside its raw string literals; [`resolve`] replaces them.
pub const MARK: char = '⟦';
const MARK_KEY_END: char = '⟧';
const MARK_END: &str = "⟦/⟧";

/// Replaces each marked run ([`MARK`]) in `html` with its translation in
/// `locale`, HTML-escaped (the English text as is for `en`). `None` for a
/// malformed run, or a stray mark (user text holding one).
pub fn resolve(html: &str, locale: &str) -> Option<String> {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find(MARK) {
        out.push_str(&rest[..start]);
        let after = &rest[start + MARK.len_utf8()..];
        let (key, after) = after.split_once(MARK_KEY_END)?;
        let (text, after) = after.split_once(MARK_END)?;
        if key.starts_with('/') || key.contains(MARK) || text.contains(MARK) || text.contains(MARK_KEY_END) {
            return None;
        }
        // `⟦:key⟧Text⟦/⟧` is `before_label(t(key, "Text"))`
        let (label, key) = match key.strip_prefix(':') {
            Some(k) => (true, k),
            None => (false, key),
        };
        if locale == "en" {
            out.push_str(text);
            if label {
                out.push(':');
            }
        } else {
            let english = html_unescape(text);
            let mut translated = if key.is_empty() { t_inferred(locale, &english, &[]) } else { t(locale, key, &english, &[]) };
            if label {
                translated = before_label(locale, &translated);
            }
            out.push_str(&crate::redirect::html_escape(&translated));
        }
        rest = after;
    }
    if rest.contains(MARK_KEY_END) {
        return None;
    }
    out.push_str(rest);
    Some(out)
}

/// Inverts [`crate::redirect::html_escape`] for a marked run's English text.
fn html_unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&")
}

const EN_ABBR_MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const EN_MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December",
];
const EN_ABBR_DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const EN_DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

fn seq_item(locale: &str, key: &str, idx: usize) -> Option<String> {
    lookup_seq(locale, key).and_then(|v| v.into_iter().nth(idx).flatten())
}

/// Formats `dt` with a Ruby/I18n `strftime` format string in `locale`,
/// matching `I18n::Backend::Base#localize` (localized `%a`/`%A`/`%b`/`%B`/`%p`/`%P`).
pub fn strftime(locale: &str, fmt: &str, dt: NaiveDateTime) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(fmt.len() + 16);
    let mut chars = fmt.chars().peekable();
    let h24 = dt.hour();
    let h12 = match h24 % 12 {
        0 => 12,
        n => n,
    };
    let am = h24 < 12;
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let mut flag = None;
        if let Some(&f @ ('-' | '_' | '0')) = chars.peek() {
            flag = Some(f);
            chars.next();
        }
        let Some(spec) = chars.next() else {
            out.push('%');
            if let Some(f) = flag {
                out.push(f);
            }
            break;
        };
        let push_num = |out: &mut String, val: u32, default_pad: char| {
            let pad = flag.unwrap_or(default_pad);
            match pad {
                '-' => { let _ = write!(out, "{val}"); }
                '_' => { let _ = write!(out, "{val:2}"); }
                _ => { let _ = write!(out, "{val:02}"); }
            }
        };
        match spec {
            '%' => out.push('%'),
            'Y' => { let _ = write!(out, "{:04}", dt.year()); }
            'y' => { let _ = write!(out, "{:02}", dt.year().rem_euclid(100)); }
            'm' => push_num(&mut out, dt.month(), '0'),
            'd' => push_num(&mut out, dt.day(), '0'),
            'e' => push_num(&mut out, dt.day(), '_'),
            'H' => push_num(&mut out, h24, '0'),
            'k' => push_num(&mut out, h24, '_'),
            'I' => push_num(&mut out, h12, '0'),
            'l' => push_num(&mut out, h12, '_'),
            'M' => push_num(&mut out, dt.minute(), '0'),
            'S' => push_num(&mut out, dt.second(), '0'),
            'T' => { let _ = write!(out, "{:02}:{:02}:{:02}", h24, dt.minute(), dt.second()); }
            'b' => {
                let m = dt.month() as usize;
                let name = seq_item(locale, "date.abbr_month_names", m)
                    .unwrap_or_else(|| EN_ABBR_MONTHS[m.saturating_sub(1)].into());
                out.push_str(&name);
            }
            'B' => {
                let m = dt.month() as usize;
                let name = seq_item(locale, "date.month_names", m)
                    .unwrap_or_else(|| EN_MONTHS[m.saturating_sub(1)].into());
                out.push_str(&name);
            }
            'a' => {
                let w = dt.weekday().num_days_from_sunday() as usize;
                let name = seq_item(locale, "date.abbr_day_names", w)
                    .unwrap_or_else(|| EN_ABBR_DAYS[w].into());
                out.push_str(&name);
            }
            'A' => {
                let w = dt.weekday().num_days_from_sunday() as usize;
                let name = seq_item(locale, "date.day_names", w)
                    .unwrap_or_else(|| EN_DAYS[w].into());
                out.push_str(&name);
            }
            'p' => {
                let key = if am { "time.am" } else { "time.pm" };
                let s = lookup_with_en(locale, key).unwrap_or_else(|| if am { "AM" } else { "PM" }.into());
                out.push_str(&s);
            }
            'P' => {
                let key = if am { "time.am" } else { "time.pm" };
                let s = lookup_with_en(locale, key)
                    .map(|v| v.to_lowercase())
                    .unwrap_or_else(|| if am { "am" } else { "pm" }.into());
                out.push_str(&s);
            }
            'Z' => out.push_str("UTC"),
            'z' => out.push_str("+0000"),
            other => {
                out.push('%');
                if let Some(f) = flag {
                    out.push(f);
                }
                out.push(other);
            }
        }
    }
    out
}

/// `I18n.l(date, format: key)` for a named `date.formats.<name>` entry.
pub fn date_format(locale: &str, dt: NaiveDateTime, format_name: &str, default_fmt: &str) -> String {
    let key = format!("date.formats.{format_name}");
    let fmt = lookup_with_en(locale, &key).unwrap_or_else(|| default_fmt.into());
    strftime(locale, &fmt, dt)
}

/// `Utils::DatePresenter.new(dt.to_date, zone).as_string(:no_words)`:
/// `date.formats.short` in `now`'s year, `date.formats.medium` otherwise.
pub fn date_string(locale: &str, date: impl Into<crate::time_parse::WideTime>, now: NaiveDateTime) -> String {
    let date = date.into();
    if date.year == i64::from(now.year()) {
        date_format(locale, date.representative, "short", "%b %-d")
    } else {
        medium_date(locale, date)
    }
}

/// `Utils::TimePresenter#as_string`: `time.formats.tiny_on_the_hour` when
/// `min == 0`, `time.formats.tiny` otherwise, stripped of outer whitespace.
pub fn time_string(locale: &str, dt: NaiveDateTime) -> String {
    let (key, default) = if dt.minute() == 0 {
        ("time.formats.tiny_on_the_hour", "%l%P")
    } else {
        ("time.formats.tiny", "%l:%M%P")
    };
    let fmt = lookup_with_en(locale, key).unwrap_or_else(|| default.into());
    strftime(locale, &fmt, dt).trim().to_string()
}

/// `datetime_string(dt)` (`Utils::DatetimeRangePresenter` with `:event`):
/// `I18n.t("time.event", "%{date} at %{time}", date:, time:)`.
pub fn datetime_string_event(locale: &str, time: impl Into<crate::time_parse::WideTime>, now: NaiveDateTime) -> String {
    let time = time.into();
    let dt = time.representative;
    let d = date_string(locale, time, now);
    let tm = time_string(locale, dt);
    t(locale, "time.event", "%{date} at %{time}", &[("date", &d), ("time", &tm)])
}

fn medium_date(locale: &str, time: crate::time_parse::WideTime) -> String {
    let dt = time.representative;
    let date = date_format(locale, dt, "medium", "%b %-d, %Y");
    if time.year == i64::from(dt.year()) && (0..=9999).contains(&time.year) {
        date
    } else {
        date.replace(&dt.format("%Y").to_string(), &time.iso_year())
    }
}

/// `datetime_string(dt, :verbose)`: always `date.formats.medium` + `time_string`.
pub fn datetime_string_verbose(locale: &str, time: impl Into<crate::time_parse::WideTime>) -> String {
    let time = time.into();
    let dt = time.representative;
    let d = medium_date(locale, time);
    let tm = time_string(locale, dt);
    t(locale, "time.event", "%{date} at %{time}", &[("date", &d), ("time", &tm)])
}

/// `ActionView::Helpers::NumberHelper#number_to_human_size` in `locale`.
pub fn number_to_human_size(locale: &str, size: i64) -> String {
    let fmt = t(locale, "number.human.storage_units.format", "%n %u", &[]);
    if size < 1024 {
        let count = size.max(0);
        let unit = t_count(locale, "number.human.storage_units.units.byte", "Byte", "Bytes", count, &[]);
        return fmt.replace("%n", &count.to_string()).replace("%u", &unit);
    }
    const KEYS: [&str; 7] = ["byte", "kb", "mb", "gb", "tb", "pb", "eb"];
    const DEFAULTS: [&str; 7] = ["Bytes", "KB", "MB", "GB", "TB", "PB", "EB"];
    let (mut val, mut unit) = (size as f64, 0);
    while val >= 1024.0 && unit + 1 < KEYS.len() {
        val /= 1024.0;
        unit += 1;
    }
    let before = (val.log10().floor() as usize) + 1;
    let decimals = 3usize.saturating_sub(before);
    let mut s = format!("{val:.decimals$}");
    if s.contains('.') {
        s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    if s.contains('.') {
        let sep = t(locale, "number.format.separator", ".", &[]);
        if sep != "." {
            s = s.replace('.', &sep);
        }
    }
    let unit_str = t(
        locale,
        &format!("number.human.storage_units.units.{}", KEYS[unit]),
        DEFAULTS[unit],
        &[],
    );
    fmt.replace("%n", &s).replace("%u", &unit_str)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_chains() {
        assert_eq!(fallbacks("es"), ["es", "en"]);
        assert_eq!(fallbacks("es-ES"), ["es-ES", "es", "en"]);
        assert_eq!(fallbacks("da-x-k12"), ["da-x-k12", "da", "en"]);
        assert_eq!(fallbacks("zh-Hant"), ["zh-Hant", "zh", "en"]);
        assert_eq!(fallbacks("en-GB"), ["en-GB", "en"]);
    }

    #[test]
    fn catalogue_lookup() {
        // SAFETY: tests in this module set the same value
        unsafe { std::env::set_var("CANVAS_ROOT", concat!(env!("CARGO_MANIFEST_DIR"), "/../../..")) };
        assert_eq!(t("is", "assignment_group.default_name", "Assignments", &[]), "Verkefni");
        assert_eq!(t("en", "assignment_group.default_name", "Assignments", &[]), "Assignments");
        assert_eq!(t("is", "no.such.key", "Fallback %{x}", &[("x", "1")]), "Fallback 1");
        assert_eq!(t_inferred("is", "Assignments", &[]), "Verkefni");
    }

    #[test]
    fn inferred_keys() {
        assert_eq!(inferred_key("Assignments").as_deref(), Some("assignments_1e02582c"));
        assert_eq!(inferred_key("Assignments 2").as_deref(), Some("assignments_2_e88d7a26"));
        assert_eq!(inferred_key("Skip To Content").as_deref(), Some("skip_to_content_22ad1d00"));
    }

    #[test]
    fn meta_plurals_and_wrappers() {
        // SAFETY: tests in this module set the same value
        unsafe { std::env::set_var("CANVAS_ROOT", concat!(env!("CARGO_MANIFEST_DIR"), "/../../..")) };
        assert_eq!(bigeasy_locale("ca"), "ca_ES");
        assert_eq!(bigeasy_locale("en-GB"), "en_GB");
        assert_eq!(moment_locale("en-GB"), "en-gb");
        assert!(rtl("ar") && !rtl("es"));
        assert_eq!(meta("es", "locales.es").as_deref(), Some("Español (Latinoamérica)"));
        let n = |c| t_count("en-GB", "sections.show.active_enrollment", "1 Active Enrollment", "%{count} Active Enrollments", c, &[]);
        assert_eq!(n(2), "2 active enrolments");
        assert_eq!(t_count("en", "x", "1 A", "%{count} As", 1234, &[]), "1,234 As");
        assert_eq!(wrap("a *b* c *d*", &["<i>\\1</i>"]), "a <i>b</i> c <i>d</i>");
        assert_eq!(wrap("**a** *b*", &["<i>\\1</i>", "<b>\\1</b>"]), "<b>a</b> <i>b</i>");
        assert_eq!(t("de", "profile.profile.hints.short_name", "x", &[]).contains("Benutzer*innen"), true);
        assert_eq!(t_wrapped("en", "", "a \\* *b*", &[], &["<i>\\1</i>"]), "a * <i>b</i>");
        let m = "<b>⟦⟧Skip To Content⟦/⟧</b> ⟦links.dashboard⟧My Dashboard⟦/⟧";
        assert_eq!(resolve(m, "en").as_deref(), Some("<b>Skip To Content</b> My Dashboard"));
        assert_eq!(resolve(m, "es").as_deref(), Some("<b>Saltar al contenido</b> Mi tablero"));
        assert!(resolve("⟦x", "es").is_none());
        assert!(resolve("a⟧", "es").is_none());
        assert_eq!(direction("ar", "left"), "right");
        assert_eq!(direction("ar", "right"), "left");
        assert_eq!(direction("es", "left"), "left");
        assert_eq!(direction("es", "right"), "right");
    }

    #[test]
    fn datetime_string_matches_rails_locales() {
        // SAFETY: tests in this module set the same value
        unsafe { std::env::set_var("CANVAS_ROOT", concat!(env!("CARGO_MANIFEST_DIR"), "/../../..")) };
        let dt = |y, m, d, h, min| {
            chrono::NaiveDate::from_ymd_opt(y, m, d).unwrap().and_hms_opt(h, min, 0).unwrap()
        };
        let now = dt(2026, 6, 1, 12, 0);
        let t1 = dt(2026, 5, 3, 9, 5);
        let t2 = dt(2025, 11, 20, 15, 0);
        let t3 = dt(2026, 1, 15, 0, 0);
        let cases: &[(&str, &str, &str, &str)] = &[
            ("en", "May 3 at 9:05am", "Nov 20, 2025 at 3pm", "Jan 15 at 12am"),
            ("es", "3 de mayo en 9:05", "20 de nov de 2025 en 15:00", "15 de ene en 0:00"),
            ("en-GB", "3 May at 9:05", "20 Nov 2025 at 15:00", "15 Jan at 0:00"),
            ("ca", "Maig 3 a les 9:05", "Nov 20, 2025 a les 15:00", "Gen 15 a les 0:00"),
            ("de", "am 3. Mai um 9:05", "am 20. Nov 2025 um 15:00", "am 15. Jan um 0:00"),
            ("ar", "3 مايو في 9:05", "20 نوفمبر 2025 في 15:00", "15 يناير في 0:00"),
            ("he", "מאי 3 בשעה 9:05", "נוב׳ 20, 2025 בשעה 15:00", "ינו׳ 15 בשעה 0:00"),
            ("ja", "5月 3日 9:05", "2025年11月20日 15:00", "1月 15日 0:00"),
            ("ko", "5월3일 오전  9:05", "2025 11월20일 3오후", "1월15일 12오전"),
            ("zh-Hans", "5月3日 9:05", "2025年11月20日 15:00", "1月15日 0:00"),
            ("fr", "3 mai à 9:05", "20 nov. 2025 à 15:00", "15 janv. à 0:00"),
            ("pt-BR", "3 mai em 9:05", "20 de nov de 2025 em 15:00", "15 jan em 0:00"),
            ("sv", "3 maj kl 9.05", "20 nov 2025 kl 15:00", "15 jan kl 0:00"),
            ("ru", "3 Май в 9:05", "20 Ноя 2025 r. в 15:00", "15 Янв в 0:00"),
            ("nl", "3 mei op 9:05", "20 nov 2025 op 15:00", "15 jan op 0:00"),
        ];
        for &(loc, e1, e2, e3) in cases {
            assert_eq!(datetime_string_event(loc, t1, now), e1, "t1 in {loc}");
            assert_eq!(datetime_string_event(loc, t2, now), e2, "t2 in {loc}");
            assert_eq!(datetime_string_event(loc, t3, now), e3, "t3 in {loc}");
        }
    }
}
