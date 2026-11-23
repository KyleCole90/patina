//! `CssAttributesHelper` over css_parser 2.0's `add_block!` of an inline
//! style, plus the `wcag_color_contrast` ratio. Only the syntax the
//! tokenizer passes through untouched is ported; anything else is
//! `Unsupported`.

use std::sync::LazyLock;

use regex::Regex;

use crate::{Unsupported, ruby_strip};

/// One `placeholder { ... }` rule set: normalized property to value.
struct RuleSet {
    decls: Vec<(String, String, bool)>,
}

static IMPORTANT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[\t\n\x0B\x0C\r ]*!important(?-u:\b)[\t\n\x0B\x0C\r ]*").unwrap()
});

impl RuleSet {
    /// `parse_inline_styles`: `None` when css_parser adds no rule set.
    fn parse(style: &str) -> Result<Option<RuleSet>, Unsupported> {
        // Braces, quotes, escapes and comments change css_parser's
        // tokenizer or cleanup; newlines change its anchors.
        if style.contains(['{', '}', '"', '\\', '\n', '\r', '\x0C'])
            || style.contains("/*")
            || style.contains("<!--")
            || style.contains("-->")
        {
            return Err(Unsupported("css-syntax-not-ported"));
        }
        let block = ruby_strip(style);
        if block.is_empty() {
            return Ok(None);
        }
        let mut set = RuleSet { decls: Vec::new() };
        let mut continuation: Option<String> = None;
        for seg in block.split(';') {
            let decs = match continuation.take() {
                Some(c) => format!("{c};{seg}"),
                None => seg.to_string(),
            };
            if let Some(l) = decs.find('(')
                && !decs[l..].contains(')')
            {
                continuation = Some(decs);
                continue;
            }
            let Some(colon) = decs.find(':') else {
                continue;
            };
            let property = ruby_strip(&decs[..colon]);
            let value = ruby_strip(&decs[colon + 1..]);
            if property.is_empty() || value.is_empty() || value.eq_ignore_ascii_case("!important") {
                continue;
            }
            set.add(property, value)?;
        }
        Ok(Some(set))
    }

    fn add(&mut self, property: &str, value: &str) -> Result<(), Unsupported> {
        let property = ruby_strip(&property.to_lowercase()).to_string();
        let important = IMPORTANT.is_match(value);
        let value = ruby_strip(&IMPORTANT.replace(value, "")).to_string();
        if value.is_empty() {
            return Err(Unsupported("css-empty-important-value"));
        }
        match self.decls.iter_mut().find(|(p, _, _)| *p == property) {
            Some(existing) if existing.2 && !important => {}
            Some(existing) => *existing = (property, value, important),
            None => self.decls.push((property, value, important)),
        }
        Ok(())
    }

    /// `rule_set[prop].strip.delete_suffix(";")`, where `[]` writes the
    /// value back with ` !important;`.
    fn get(&self, property: &str) -> Option<String> {
        self.decls
            .iter()
            .find(|(p, _, _)| p == property)
            .map(|(_, v, important)| {
                if *important {
                    format!("{v} !important")
                } else {
                    v.clone()
                }
            })
    }
}

pub(crate) fn font_size(style: &str) -> Result<Option<f64>, Unsupported> {
    let Some(set) = RuleSet::parse(style)? else {
        return Ok(None);
    };
    let size = set.get("font-size").unwrap_or_default();
    Ok(if size.ends_with("px") {
        Some(ruby_to_f(&size)?)
    } else if size.ends_with("pt") {
        Some(ruby_to_f(&size)? * 1.333)
    } else if size.ends_with("em") {
        Some(ruby_to_f(&size)? * 16.0)
    } else {
        None
    })
}

/// `extract_font_weight`: `""` when the property is missing.
pub(crate) fn font_weight(style: &str) -> Result<Option<String>, Unsupported> {
    Ok(RuleSet::parse(style)?.map(|set| set.get("font-weight").unwrap_or_default()))
}

static URL_FN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"url\([^)]+\)").unwrap());
static GRADIENT_FN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:linear|radial|conic)-gradient\([^)]+\)").unwrap());
static REPEATING_FN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"repeating-(?:linear|radial)-gradient\([^)]+\)").unwrap());
static HEX_IN_BACKGROUND: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"#([0-9a-fA-F]{3,6})(?-u:\b)").unwrap());

pub(crate) fn color(style: &str, property: &str) -> Result<Option<String>, Unsupported> {
    let Some(set) = RuleSet::parse(style)? else {
        return Ok(None);
    };
    let value = set.get(property).unwrap_or_default();
    if !value.is_ascii() {
        return Err(Unsupported("css-non-ascii-color"));
    }
    if property == "background" {
        let v = URL_FN.replace_all(&value, "");
        let v = GRADIENT_FN.replace_all(&v, "");
        let v = REPEATING_FN.replace_all(&v, "");
        return Ok(HEX_IN_BACKGROUND
            .captures(&v)
            .map(|c| c[1].to_ascii_uppercase()));
    }
    Ok(value.starts_with('#').then(|| value.to_ascii_uppercase()))
}

pub(crate) fn background_color(style: &str) -> Result<Option<String>, Unsupported> {
    let default = Some("#FFFFFF".to_string());
    let Some(set) = RuleSet::parse(style)? else {
        return Ok(default);
    };
    if set.get("background-image").is_some() {
        return Ok(None);
    }
    for property in ["background", "background-color"] {
        if set.get(property).is_some() {
            return Ok(color(style, property)?.filter(|c| !c.is_empty()));
        }
    }
    Ok(default)
}

/// `WCAGColorContrast.ratio` after `delete_prefix("#")`. Ruby raises on
/// an invalid color and the checker swallows it.
pub(crate) fn contrast_ratio(foreground: &str, background: &str) -> Result<f64, Unsupported> {
    let l1 = lightness(foreground)?;
    let l2 = lightness(background)?;
    Ok(if l1 > l2 {
        (l1 + 0.05) / (l2 + 0.05)
    } else {
        (l2 + 0.05) / (l1 + 0.05)
    })
}

fn lightness(color: &str) -> Result<f64, Unsupported> {
    let rgb = color.strip_prefix('#').unwrap_or(color);
    if !matches!(rgb.len(), 3 | 6) || !rgb.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Unsupported("invalid-color"));
    }
    // The gem doubles a 3-digit color as a string: "abc" reads as "abcabc".
    let rgb = if rgb.len() == 3 {
        rgb.repeat(2)
    } else {
        rgb.to_string()
    };
    let channel = |i: usize| {
        let c = u8::from_str_radix(&rgb[i..i + 2], 16).expect("validated hex") as f64 / 255.0;
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    Ok(0.2126 * channel(0) + 0.7152 * channel(2) + 0.0722 * channel(4))
}

/// Ruby `String#to_f` for what follows a stripped CSS value.
fn ruby_to_f(s: &str) -> Result<f64, Unsupported> {
    if s.contains('_') {
        return Err(Unsupported("css-underscore-number"));
    }
    let b = s.as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    let int_start = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let mut digits = i > int_start;
    if i + 1 < b.len() && b[i] == b'.' && b[i + 1].is_ascii_digit() {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        digits = true;
    }
    if !digits {
        return Ok(0.0);
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut j = i + 1;
        if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
            j += 1;
        }
        let exp_start = j;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if j > exp_start {
            i = j;
        }
    }
    Ok(s[..i].parse().expect("scanned float"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_f_matches_ruby() {
        for (s, want) in [
            ("12px", 12.0),
            (".5em", 0.5),
            ("5.px", 5.0),
            ("-1.5e1px", -15.0),
            ("1epx", 1.0),
            ("px", 0.0),
        ] {
            assert_eq!(ruby_to_f(s).unwrap(), want, "{s}");
        }
    }

    #[test]
    fn three_digit_colors_double_as_strings() {
        // "abc" reads as ab ca bc, not aa bb cc.
        assert_eq!(lightness("abc").unwrap(), lightness("abcabc").unwrap());
    }
}
