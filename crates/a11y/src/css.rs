//! `CssAttributesHelper` over css_parser 2.0's `add_block!` of an inline
//! style, plus the `wcag_color_contrast` ratio. Where Ruby raises (an
//! empty `!important` value, an invalid color, an infinite size) the
//! error is [`crate::RAISED`]: the checker skips that element.

use std::sync::LazyLock;

use regex::Regex;

use crate::{Unsupported, ruby_strip};

/// One `placeholder { ... }` rule set: normalized property to value.
struct RuleSet {
    decls: Vec<(String, String, bool)>,
}

/// Ruby's `\s`.
const WS: &str = "\t\n\x0B\x0C\r ";

static WS_RUN: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("[{WS}]+")).unwrap());
static CSS_COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)/\*.*?\*/").unwrap());
static HTML_COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new("<!--|-->").unwrap());
static BLANK_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("(?m)^[{WS}]+$")).unwrap());
static CLOSE_AT_EOL: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("(?m)\\}}[{WS}]*$")).unwrap());
/// css_parser's `Parser::RE_AT_IMPORT_RULE`.
static AT_IMPORT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r#"@import[{WS}]*(?:url[{WS}]*)?(?:\()?(?:[{WS}]*)["']?([^'"{WS})]*)["']?\)?([0-9A-Za-z_{WS},^\]()]*)\)?[;\n]?"#
    ))
    .unwrap()
});

/// `Parser#cleanup_block`: comments out, whitespace-only lines emptied.
fn cleanup_block(block: &str) -> String {
    let b = CSS_COMMENT.replace_all(block, "");
    let b = HTML_COMMENT.replace_all(&b, "");
    BLANK_LINE.replace_all(&b, "").into_owned()
}

/// Ruby `String#split(sep)`: trailing empty fields dropped.
pub(crate) fn ruby_split(s: &str, sep: char) -> Vec<&str> {
    let mut parts: Vec<&str> = s.split(sep).collect();
    while parts.last() == Some(&"") {
        parts.pop();
    }
    parts
}

fn is_ws(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\x0B' | '\x0C' | '\r' | ' ')
}

/// `RULESET_TOKENIZER_RX` (`/\s+|\\{2,}|\\?[{}\s"]|[()]|.[^\s"{}()\\]*/`) tokens.
fn tokens(block: &str) -> Vec<&str> {
    let b: Vec<(usize, char)> = block.char_indices().collect();
    let at = |i: usize| b.get(i).map(|&(_, c)| c);
    let off = |i: usize| b.get(i).map_or(block.len(), |&(o, _)| o);
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i].1;
        let mut j = i + 1;
        if is_ws(c) {
            while at(j).is_some_and(is_ws) {
                j += 1;
            }
        } else if c == '\\' && at(j) == Some('\\') {
            while at(j) == Some('\\') {
                j += 1;
            }
        } else if c == '\\' && at(j).is_some_and(|n| matches!(n, '{' | '}' | '"') || is_ws(n)) {
            j += 1;
        } else if matches!(c, '{' | '}' | '"' | '(' | ')') {
        } else {
            while at(j).is_some_and(|n| !(is_ws(n) || matches!(n, '"' | '{' | '}' | '(' | ')' | '\\'))) {
                j += 1;
            }
        }
        out.push(&block[off(i)..off(j)]);
        i = j;
    }
    out
}

/// `Parser#parse_block_into_rule_sets!`: each rule's selectors and
/// declarations, in order. Media queries don't matter here: the lookup
/// searches every media type.
fn rule_blocks(block: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut in_declarations = 0u32;
    let mut in_charset = false;
    let mut in_string = false;
    let mut in_at_media_rule = false;
    let mut selectors = String::new();
    let mut declarations = String::new();
    for token in tokens(block) {
        if token.starts_with('"') {
            in_string = !in_string;
        }
        if in_declarations > 0 {
            if in_declarations > 1 {
                if token.contains('}') {
                    in_declarations -= 1;
                }
                continue;
            }
            if !in_string && token.contains('{') {
                in_declarations += 1;
                continue;
            }
            declarations.push_str(token);
            if !in_string && token.contains('}') {
                let d = CLOSE_AT_EOL.replace_all(&declarations, "");
                in_declarations -= 1;
                let d = ruby_strip(&d).to_string();
                if !d.is_empty() {
                    out.push((selectors.clone(), d));
                }
                selectors.clear();
                declarations.clear();
            }
        } else if token.to_ascii_lowercase().contains("@media") {
            in_at_media_rule = true;
        } else if in_at_media_rule {
            if token.contains('{') {
                in_at_media_rule = false;
            }
        } else if in_charset || token.to_ascii_lowercase().contains("@charset") {
            in_charset = !token.contains(';');
        } else if !in_string && token.contains('}') {
        } else if !in_string && token.contains('{') {
            selectors = ruby_strip(&selectors).to_string();
            in_declarations += 1;
        } else {
            selectors.push_str(token);
        }
    }
    // an unclosed block still adds its rule
    if in_declarations > 0 {
        out.push((selectors, declarations));
    }
    out
}

static IMPORTANT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[\t\n\x0B\x0C\r ]*!important\b[\t\n\x0B\x0C\r ]*").unwrap()
});

impl RuleSet {
    /// `parse_inline_styles`: css_parser's `add_block!("placeholder { #{style} }")`
    /// and the first rule set whose selectors include `placeholder`.
    /// `Err` holds the `ArgumentError` message css_parser raises.
    fn parse(style: &str) -> Result<Option<RuleSet>, String> {
        let block = cleanup_block(&format!("placeholder {{ {style} }}"));
        let block = AT_IMPORT.replace_all(&block, "");
        let mut found: Option<RuleSet> = None;
        for (selectors, declarations) in rule_blocks(&block) {
            // `RuleSet.new` parses (and may raise on) every rule, matched or not
            let set = RuleSet::from_declarations(&declarations)?;
            let hit = ruby_split(&selectors, ',')
                .into_iter()
                .any(|sel| ruby_strip(&WS_RUN.replace_all(sel, " ")) == "placeholder");
            if hit && found.is_none() {
                found = Some(set);
            }
        }
        Ok(found)
    }

    /// `RuleSet#parse_declarations!`.
    fn from_declarations(block: &str) -> Result<RuleSet, String> {
        let mut set = RuleSet { decls: Vec::new() };
        let mut continuation: Option<String> = None;
        for seg in ruby_split(block, ';') {
            let decs = match &continuation {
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
            continuation = None;
        }
        Ok(set)
    }

    fn add(&mut self, property: &str, value: &str) -> Result<(), String> {
        let property = ruby_strip(&property.to_lowercase()).to_string();
        let important = IMPORTANT.is_match(value);
        let value = ruby_strip(&IMPORTANT.replace(value, "")).to_string();
        if value.is_empty() {
            // `rule_set_exceptions` re-raises the `ArgumentError`
            return Err(format!("{property} value is empty"));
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

/// The `ArgumentError` message css_parser raises on `style`, if any.
pub(crate) fn parse_error(style: &str) -> Option<String> {
    RuleSet::parse(style).err()
}

pub(crate) fn font_size(style: &str) -> Result<Option<f64>, Unsupported> {
    let Some(set) = RuleSet::parse(style).map_err(|_| crate::RAISED)? else {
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
    Ok(RuleSet::parse(style).map_err(|_| crate::RAISED)?.map(|set| set.get("font-weight").unwrap_or_default()))
}

static URL_FN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"url\([^)]+\)").unwrap());
static GRADIENT_FN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:linear|radial|conic)-gradient\([^)]+\)").unwrap());
static REPEATING_FN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"repeating-(?:linear|radial)-gradient\([^)]+\)").unwrap());
static HEX_IN_BACKGROUND: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"#([0-9a-fA-F]{3,6})\b").unwrap());

pub(crate) fn color(style: &str, property: &str) -> Result<Option<String>, Unsupported> {
    let Some(set) = RuleSet::parse(style).map_err(|_| crate::RAISED)? else {
        return Ok(None);
    };
    let value = set.get(property).unwrap_or_default();
    if property == "background" {
        let v = URL_FN.replace_all(&value, "");
        let v = GRADIENT_FN.replace_all(&v, "");
        let v = REPEATING_FN.replace_all(&v, "");
        return Ok(HEX_IN_BACKGROUND
            .captures(&v)
            .map(|c| c[1].to_ascii_uppercase()));
    }
    // `String#upcase` is Unicode-aware, as is `to_uppercase`
    Ok(value.starts_with('#').then(|| value.to_uppercase()))
}

pub(crate) fn background_color(style: &str) -> Result<Option<String>, Unsupported> {
    let default = Some("#FFFFFF".to_string());
    let Some(set) = RuleSet::parse(style).map_err(|_| crate::RAISED)? else {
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
        // `WCAGColorContrast::InvalidColorError`
        return Err(crate::RAISED);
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
    let b = s.as_bytes();
    // a digit run where a single `_` may sit between two digits
    let digits = |mut i: usize, out: &mut String| -> usize {
        while i < b.len() {
            if b[i].is_ascii_digit() {
                out.push(b[i] as char);
                i += 1;
            } else if b[i] == b'_' && !out.is_empty() && out.as_bytes()[out.len() - 1].is_ascii_digit()
                && b.get(i + 1).is_some_and(u8::is_ascii_digit)
            {
                i += 1;
            } else {
                break;
            }
        }
        i
    };
    let mut num = String::new();
    let mut i = 0;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        num.push(b[i] as char);
        i += 1;
    }
    let mut int = String::new();
    i = digits(i, &mut int);
    num.push_str(&int);
    let mut any = !int.is_empty();
    if i + 1 < b.len() && b[i] == b'.' && b[i + 1].is_ascii_digit() {
        let mut frac = String::new();
        i = digits(i + 1, &mut frac);
        num.push('.');
        num.push_str(&frac);
        any = true;
    }
    if !any {
        return Ok(0.0);
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut j = i + 1;
        let mut exp = String::new();
        if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
            exp.push(b[j] as char);
            j += 1;
        }
        let mut ed = String::new();
        digits(j, &mut ed);
        if !ed.is_empty() {
            num.push('e');
            num.push_str(&exp);
            num.push_str(&ed);
        }
    }
    Ok(num.parse().expect("scanned float"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn css_corpus_matches_ruby() {
        // recorded from Ruby by rust/scripts/w25-discussions/css_corpus.rb
        let corpus = include_str!("../tests/fixtures/css_corpus.jsonl");
        let mut bad = Vec::new();
        for line in corpus.lines() {
            let d: serde_json::Value = serde_json::from_str(line).unwrap();
            let style = d["style"].as_str().unwrap();
            let checks = [
                ("font_size", font_size(style).map(|v| serde_json::json!(v))),
                ("font_weight", font_weight(style).map(|v| serde_json::json!(v))),
                ("color", color(style, "color").map(|v| serde_json::json!(v))),
                ("background", color(style, "background").map(|v| serde_json::json!(v))),
                ("bg_color", background_color(style).map(|v| serde_json::json!(v))),
            ];
            for (k, got) in checks {
                let want = &d[k];
                let same = match &got {
                    Ok(v) => v == want,
                    Err(_) => want.get("raise").is_some(),
                };
                if !same {
                    bad.push(format!("{style:?} {k}: ruby {want} rust {:?}", got.map_err(|u| u.0)));
                }
            }
        }
        assert!(bad.is_empty(), "{} mismatches:\n{}", bad.len(), bad[..bad.len().min(30)].join("\n"));
    }

    #[test]
    fn to_f_matches_ruby() {
        for (s, want) in [
            ("12px", 12.0),
            (".5em", 0.5),
            ("5.px", 5.0),
            ("-1.5e1px", -15.0),
            ("1epx", 1.0),
            ("1_000px", 1000.0),
            ("1__0px", 1.0),
            ("_1px", 0.0),
            ("1.5_5px", 1.55),
            ("1_.5px", 1.0),
            ("1e1_0px", 1e10),
            ("1e_1px", 1.0),
            ("-1_0px", -10.0),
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
