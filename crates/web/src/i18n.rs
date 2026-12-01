//! The Rails i18n catalogue (`config/locales/<locale>.yml`), for answers in
//! a locale other than English. English keeps its fast path: callers pass
//! the English default and get it back untouched for `en`.
//!
//! Lookup follows `I18n.t(key, default:)` with `config.i18n.fallbacks`:
//! each locale of `CanvasI18nFallbacks.fallbacks(locale)` then `en`, and the
//! default when no file has the key.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

type Catalogue = Arc<HashMap<String, String>>;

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

/// The scalars under `root.<locale>` of a YAML document, by dotted path,
/// read from parser events so a repeated key keeps its last value, as Psych
/// does (`locales.yml` repeats keys, which `YamlLoader` refuses).
/// Sequences are skipped.
fn flatten_locale(text: &str, locale: &str, out: &mut HashMap<String, String>) {
    use yaml_rust2::parser::{Event, EventReceiver, Parser};
    use yaml_rust2::scanner::TScalarStyle;
    enum Frame {
        Map { path: String, key: Option<String>, seen: std::collections::HashSet<String> },
        Seq,
    }
    struct Flat<'a> {
        stack: Vec<Frame>,
        out: &'a mut HashMap<String, String>,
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
                        None => Frame::Seq,
                    };
                    self.stack.push(frame);
                }
                Event::SequenceStart(..) => self.stack.push(Frame::Seq),
                Event::MappingEnd | Event::SequenceEnd => {
                    self.stack.pop();
                    self.value_done();
                }
                Event::Scalar(v, style, ..) => match self.stack.last_mut() {
                    Some(Frame::Map { key: k @ None, seen, path }) => {
                        // a repeated key replaces the whole earlier value
                        if !seen.insert(v.clone()) {
                            let full = if path.is_empty() { v.clone() } else { format!("{path}.{v}") };
                            if let Some(rest) = full.strip_prefix(&self.want) {
                                let sub = format!("{rest}.");
                                self.out.retain(|k, _| k != rest && !k.starts_with(&sub));
                            }
                        }
                        *k = Some(v);
                    }
                    Some(Frame::Map { key: Some(_), .. }) => {
                        let path = self.child_path().unwrap_or_default();
                        let null = style == TScalarStyle::Plain && matches!(v.as_str(), "~" | "null" | "Null" | "NULL" | "");
                        if let Some(rest) = path.strip_prefix(&self.want) {
                            if null {
                                self.out.remove(rest);
                            } else {
                                self.out.insert(rest.to_string(), v);
                            }
                        }
                        self.value_done();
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
/// locale's section of `locales.yml` over it, as `config.i18n.load_path`
/// loads them; empty when the file is missing or isn't a locale file.
fn catalogue(locale: &str) -> Catalogue {
    static CACHE: OnceLock<Mutex<HashMap<String, Catalogue>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(c) = cache.lock().unwrap().get(locale) {
        return c.clone();
    }
    let mut map = HashMap::new();
    // only known locale names reach the file system
    if locale.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        for file in [format!("config/locales/{locale}.yml"), "config/locales/locales.yml".to_string()] {
            if let Ok(text) = std::fs::read_to_string(root().join(file)) {
                flatten_locale(&text, locale, &mut map);
            }
        }
    }
    let c = Arc::new(map);
    cache.lock().unwrap().insert(locale.to_string(), c.clone());
    c
}

/// `I18n.backend.send(:lookup, locale, key)`: the locale's own value, with
/// no fallbacks (`bigeasy_locale`, `moment_locale`, `rtl`, ...).
pub fn meta(locale: &str, key: &str) -> Option<String> {
    catalogue(locale).get(key).cloned()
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
    fallbacks(locale).iter().take_while(|l| *l != "en").find_map(|l| catalogue(l).get(key).cloned())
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
    let form = |c: &Catalogue| -> Option<Option<String>> {
        let get = |f: &str| c.get(&format!("{key}.{f}")).cloned();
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
    unprotect(&s.replace("\\\\", "\u{E124}").replace("\\*", "\u{E123}"))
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
    }
}
