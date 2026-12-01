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

fn flatten(prefix: &str, y: &yaml_rust2::Yaml, out: &mut HashMap<String, String>) {
    use yaml_rust2::Yaml;
    match y {
        Yaml::Hash(h) => {
            for (k, v) in h {
                let k = match k {
                    Yaml::String(s) => s.clone(),
                    Yaml::Integer(i) => i.to_string(),
                    Yaml::Boolean(b) => b.to_string(),
                    _ => continue,
                };
                let key = if prefix.is_empty() { k } else { format!("{prefix}.{k}") };
                flatten(&key, v, out);
            }
        }
        Yaml::String(s) => {
            out.insert(prefix.to_string(), s.clone());
        }
        Yaml::Integer(i) => {
            out.insert(prefix.to_string(), i.to_string());
        }
        Yaml::Real(r) => {
            out.insert(prefix.to_string(), r.clone());
        }
        _ => {}
    }
}

/// The flattened `<locale>.yml` (keys without the locale prefix); empty when
/// the file is missing or isn't a locale file.
fn catalogue(locale: &str) -> Catalogue {
    static CACHE: OnceLock<Mutex<HashMap<String, Catalogue>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(c) = cache.lock().unwrap().get(locale) {
        return c.clone();
    }
    let mut map = HashMap::new();
    // only known locale names reach the file system
    if locale.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        && let Ok(text) = std::fs::read_to_string(root().join(format!("config/locales/{locale}.yml")))
        && let Ok(docs) = yaml_rust2::YamlLoader::load_from_str(&text)
        && let Some(doc) = docs.first()
    {
        flatten("", &doc[locale], &mut map);
    }
    let c = Arc::new(map);
    cache.lock().unwrap().insert(locale.to_string(), c.clone());
    c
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
/// default, with `%{name}` interpolated.
pub fn t(locale: &str, key: &str, default: &str, vars: &[(&str, &str)]) -> String {
    let mut s = lookup(locale, key).unwrap_or_else(|| default.to_string());
    for (k, v) in vars {
        s = s.replace(&format!("%{{{k}}}"), v);
    }
    s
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
    let mut key = String::new();
    let mut gap = false;
    for c in text.to_ascii_lowercase().chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            if gap && !key.is_empty() {
                key.push('_');
            }
            gap = false;
            key.push(c);
        } else {
            gap = true;
        }
    }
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
    }
}
