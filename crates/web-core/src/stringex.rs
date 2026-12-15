//! `canvas_stringex` (LuckySneaks::StringExtensions): `String#to_url` and
//! the steps it is built from, with the gem's unidecoder tables embedded.
//!
//! Ruby's regexes here are ASCII-only (`\s`, `\w`, `\d`, `\S`) and `^`/`$`
//! are line anchors, so each pattern spells its classes out and runs in
//! multi-line mode.

use std::sync::{LazyLock, Mutex};

use regex::{Captures, Regex};

const S: &str = r"[\t\n\x0B\x0C\r ]";
const NS: &str = r"[^\t\n\x0B\x0C\r ]";
const W: &str = r"[0-9A-Za-z_]";

fn re(pat: &str) -> Regex {
    Regex::new(&format!("(?m){}", pat.replace(r"\s", S).replace(r"\S", NS).replace(r"\w", W).replace(r"\d", "[0-9]")))
        .unwrap()
}

/// `String#strip`: ASCII whitespace and NUL.
fn strip(s: &str) -> &str {
    s.trim_matches(|c: char| matches!(c, '\t' | '\n' | '\x0B' | '\x0C' | '\r' | ' ' | '\0'))
}

/// Ruby `gsub` replacement strings: `\1`-style backreferences.
fn expand(caps: &Captures, rep: &str) -> String {
    let mut out = String::new();
    let mut chars = rep.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(d) = chars.peek().and_then(|d| d.to_digit(10)) {
                chars.next();
                out.push_str(caps.get(d as usize).map_or("", |m| m.as_str()));
                continue;
            }
        }
        out.push(c);
    }
    out
}

fn gsub(s: &str, re: &Regex, rep: &str) -> String {
    re.replace_all(s, |c: &Captures| expand(c, rep)).into_owned()
}

/// `to_url`: `remove_formatting.downcase.replace_whitespace("-").collapse("-")`.
pub fn to_url(s: &str) -> String {
    let s = crate::inflector::ruby_downcase(&remove_formatting(s));
    collapse(&replace_whitespace(&s, "-"), '-')
}

/// `WikiPage.url_for(title)`: blank titles as they are, titles with
/// Katakana keep their Unicode (`convert_misc_characters.collapse`), the
/// rest go through `to_url`.
pub fn url_for(title: &str) -> String {
    static KATAKANA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\p{Katakana}").unwrap());
    if title.chars().all(char::is_whitespace) {
        return title.to_string();
    }
    if !KATAKANA.is_match(title) {
        return to_url(title);
    }
    collapse(&convert_misc_characters(title), ' ')
}

/// `strip_html_tags.convert_accented_entities.convert_misc_entities
/// .convert_misc_characters.to_ascii.convert_misc_characters.collapse`.
pub fn remove_formatting(s: &str) -> String {
    let s = strip_html_tags(s);
    let s = convert_accented_entities(&s);
    let s = convert_misc_entities(&s);
    let s = convert_misc_characters(&s);
    let s = to_ascii(&s);
    let s = convert_misc_characters(&s);
    collapse(&s, ' ')
}

/// `strip_html_tags` (whitespace not kept).
pub fn strip_html_tags(s: &str) -> String {
    static TAG: LazyLock<Regex> = LazyLock::new(|| {
        let name = r"[\w:_-]+";
        let value = r#"([A-Za-z0-9]+|('[^']*?'|"[^"]*?"))"#;
        let attr = format!(r"({name}(\s*=\s*{value})?)");
        re(&format!(r"<[!/?\[]?({name}|--)(\s+({attr}(\s+{attr})*))?\s*([!/?\]]+|--)?>"))
    });
    static WS: LazyLock<Regex> = LazyLock::new(|| re(r"\s+"));
    let s = TAG.replace_all(s, "");
    strip(&WS.replace_all(&s, " ")).to_string()
}

pub fn convert_accented_entities(s: &str) -> String {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| re(r"&([A-Za-z])(grave|acute|circ|tilde|uml|ring|cedil|slash);"));
    gsub(s, &RE, r"\1")
}

pub fn convert_misc_entities(s: &str) -> String {
    static TABLE: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
        [
            ("#822[01]", "\""),
            ("#821[67]", "'"),
            ("#8230", "..."),
            ("#8211", "-"),
            ("#8212", "--"),
            ("#215", "x"),
            ("gt", ">"),
            ("lt", "<"),
            ("(#8482|trade)", "(tm)"),
            ("(#174|reg)", "(r)"),
            ("(#169|copy)", "(c)"),
            ("(#38|amp)", "and"),
            ("nbsp", " "),
            ("(#162|cent)", " cent"),
            ("(#163|pound)", " pound"),
            ("(#188|frac14)", "one fourth"),
            ("(#189|frac12)", "half"),
            ("(#190|frac34)", "three fourths"),
            ("(#176|deg)", " degrees"),
        ]
        .into_iter()
        .map(|(k, v)| (re(&format!("&{k};")), v))
        .collect()
    });
    static REST: LazyLock<Regex> = LazyLock::new(|| re("&[^;]+;"));
    let mut out = s.to_string();
    for (r, v) in TABLE.iter() {
        out = r.replace_all(&out, regex::NoExpand(v)).into_owned();
    }
    REST.replace_all(&out, "").into_owned()
}

pub fn convert_misc_characters(s: &str) -> String {
    static TABLE: LazyLock<Vec<(Regex, String)>> = LazyLock::new(|| {
        let pad = |r: &str| if r.contains(r"\1") { r.to_string() } else { format!(" {r} ") };
        let first = [
            (r"(\s|^)\$(\d+)\.(\d+)(\s|$)", r"\2 dollars \3 cents"),
            (r"(\s|^)£(\d+)\.(\d+)(\s|$)", r"\2 pounds \3 pence"),
        ];
        let second = [
            (r"\s*&\s*", "and"),
            (r"\s*#", "number"),
            (r"\s*@\s*", "at"),
            (r"(\S|^)\.(\S)", r"\1 dot \2"),
            (r"(\s|^)\$(\d*)(\s|$)", r"\2 dollars"),
            (r"(\s|^)£(\d*)(\s|$)", r"\2 pounds"),
            (r"(\s|^)¥(\d*)(\s|$)", r"\2 yen"),
            (r"\s*\*\s*", "star"),
            (r"\s*%\s*", "percent"),
            (r"\s*(\\|/)\s*", "slash"),
        ];
        first.iter().chain(second.iter()).map(|(p, r)| (re(p), pad(r))).collect()
    });
    static ELLIPSIS: LazyLock<Regex> = LazyLock::new(|| re(r"\.{3,}"));
    static APOS: LazyLock<Regex> = LazyLock::new(|| re(r"(^|\w)'(\w|$)"));
    static PUNCT: LazyLock<Regex> = LazyLock::new(|| re(r#"[.,:;()\[\]/?!\^'"_]"#));
    let mut out = ELLIPSIS.replace_all(s, " dot dot dot ").into_owned();
    for (r, rep) in TABLE.iter() {
        out = gsub(&out, r, rep);
    }
    let out = gsub(&out, &APOS, r"\1\2");
    PUNCT.replace_all(&out, " ").into_owned()
}

/// `replace_whitespace(replace)`: `gsub(/\s+/, replace)`.
pub fn replace_whitespace(s: &str, replace: &str) -> String {
    static WS: LazyLock<Regex> = LazyLock::new(|| re(r"\s+"));
    WS.replace_all(s, regex::NoExpand(replace)).into_owned()
}

/// `collapse(character)`: drop the leading run (`sub(/^c*/)`), the first
/// `c*$` run, then `squeeze(c)`.
pub fn collapse(s: &str, c: char) -> String {
    let esc = regex::escape(&c.to_string());
    let lead = Regex::new(&format!("(?m)^{esc}*")).unwrap();
    let trail = Regex::new(&format!("(?m){esc}*$")).unwrap();
    let s = lead.replace(s, "");
    let s = trail.replace(&s, "");
    let mut out = String::with_capacity(s.len());
    let mut prev = None;
    for ch in s.chars() {
        if ch == c && prev == Some(c) {
            continue;
        }
        out.push(ch);
        prev = Some(ch);
    }
    out
}

/// `to_ascii`: `LuckySneaks::Unidecoder.decode`, each non-ASCII character
/// replaced by its table entry (`""` past a short table's end, `"?"` when
/// the table file does not exist).
pub fn to_ascii(s: &str) -> String {
    if s.is_ascii() {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii() {
            out.push(c);
            continue;
        }
        let cp = c as u32;
        match table(cp >> 8) {
            Some(t) => out.push_str(t.get((cp & 0xFF) as usize).map_or("", String::as_str)),
            None => out.push('?'),
        }
    }
    out
}

/// One parsed `unidecoder_data/xNN.json` (values as Ruby's `to_s` prints them).
fn table(group: u32) -> Option<&'static Vec<String>> {
    static CACHE: LazyLock<Mutex<Vec<Option<&'static Vec<String>>>>> = LazyLock::new(|| Mutex::new(vec![None; 256]));
    if group > 0xFF {
        return None;
    }
    let mut cache = CACHE.lock().unwrap();
    if let Some(t) = cache[group as usize] {
        return Some(t);
    }
    let json = group_json(group)?;
    let parsed: Vec<serde_json::Value> = serde_json::from_str(json).ok()?;
    let strings = parsed
        .into_iter()
        .map(|v| match v {
            serde_json::Value::String(s) => s,
            serde_json::Value::Null => String::new(),
            other => other.to_string(),
        })
        .collect();
    let leaked: &'static Vec<String> = Box::leak(Box::new(strings));
    cache[group as usize] = Some(leaked);
    Some(leaked)
}

fn group_json(group: u32) -> Option<&'static str> {
        // generated from the gem's unidecoder_data file list
        let json = match group {
            0x00 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x00.json"),
            0x01 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x01.json"),
            0x02 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x02.json"),
            0x03 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x03.json"),
            0x04 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x04.json"),
            0x05 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x05.json"),
            0x06 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x06.json"),
            0x07 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x07.json"),
            0x09 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x09.json"),
            0x0a => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x0a.json"),
            0x0b => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x0b.json"),
            0x0c => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x0c.json"),
            0x0d => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x0d.json"),
            0x0e => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x0e.json"),
            0x0f => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x0f.json"),
            0x10 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x10.json"),
            0x11 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x11.json"),
            0x12 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x12.json"),
            0x13 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x13.json"),
            0x14 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x14.json"),
            0x15 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x15.json"),
            0x16 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x16.json"),
            0x17 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x17.json"),
            0x18 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x18.json"),
            0x1e => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x1e.json"),
            0x1f => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x1f.json"),
            0x20 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x20.json"),
            0x21 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x21.json"),
            0x22 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x22.json"),
            0x23 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x23.json"),
            0x24 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x24.json"),
            0x25 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x25.json"),
            0x26 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x26.json"),
            0x27 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x27.json"),
            0x28 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x28.json"),
            0x2e => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x2e.json"),
            0x2f => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x2f.json"),
            0x30 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x30.json"),
            0x31 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x31.json"),
            0x32 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x32.json"),
            0x33 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x33.json"),
            0x4d => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x4d.json"),
            0x4e => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x4e.json"),
            0x4f => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x4f.json"),
            0x50 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x50.json"),
            0x51 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x51.json"),
            0x52 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x52.json"),
            0x53 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x53.json"),
            0x54 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x54.json"),
            0x55 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x55.json"),
            0x56 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x56.json"),
            0x57 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x57.json"),
            0x58 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x58.json"),
            0x59 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x59.json"),
            0x5a => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x5a.json"),
            0x5b => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x5b.json"),
            0x5c => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x5c.json"),
            0x5d => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x5d.json"),
            0x5e => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x5e.json"),
            0x5f => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x5f.json"),
            0x60 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x60.json"),
            0x61 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x61.json"),
            0x62 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x62.json"),
            0x63 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x63.json"),
            0x64 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x64.json"),
            0x65 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x65.json"),
            0x66 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x66.json"),
            0x67 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x67.json"),
            0x68 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x68.json"),
            0x69 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x69.json"),
            0x6a => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x6a.json"),
            0x6b => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x6b.json"),
            0x6c => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x6c.json"),
            0x6d => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x6d.json"),
            0x6e => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x6e.json"),
            0x6f => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x6f.json"),
            0x70 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x70.json"),
            0x71 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x71.json"),
            0x72 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x72.json"),
            0x73 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x73.json"),
            0x74 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x74.json"),
            0x75 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x75.json"),
            0x76 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x76.json"),
            0x77 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x77.json"),
            0x78 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x78.json"),
            0x79 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x79.json"),
            0x7a => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x7a.json"),
            0x7b => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x7b.json"),
            0x7c => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x7c.json"),
            0x7d => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x7d.json"),
            0x7e => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x7e.json"),
            0x7f => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x7f.json"),
            0x80 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x80.json"),
            0x81 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x81.json"),
            0x82 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x82.json"),
            0x83 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x83.json"),
            0x84 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x84.json"),
            0x85 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x85.json"),
            0x86 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x86.json"),
            0x87 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x87.json"),
            0x88 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x88.json"),
            0x89 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x89.json"),
            0x8a => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x8a.json"),
            0x8b => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x8b.json"),
            0x8c => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x8c.json"),
            0x8d => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x8d.json"),
            0x8e => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x8e.json"),
            0x8f => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x8f.json"),
            0x90 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x90.json"),
            0x91 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x91.json"),
            0x92 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x92.json"),
            0x93 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x93.json"),
            0x94 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x94.json"),
            0x95 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x95.json"),
            0x96 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x96.json"),
            0x97 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x97.json"),
            0x98 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x98.json"),
            0x99 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x99.json"),
            0x9a => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x9a.json"),
            0x9b => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x9b.json"),
            0x9c => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x9c.json"),
            0x9d => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x9d.json"),
            0x9e => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x9e.json"),
            0x9f => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/x9f.json"),
            0xa0 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xa0.json"),
            0xa1 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xa1.json"),
            0xa2 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xa2.json"),
            0xa3 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xa3.json"),
            0xa4 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xa4.json"),
            0xac => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xac.json"),
            0xad => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xad.json"),
            0xae => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xae.json"),
            0xaf => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xaf.json"),
            0xb0 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xb0.json"),
            0xb1 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xb1.json"),
            0xb2 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xb2.json"),
            0xb3 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xb3.json"),
            0xb4 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xb4.json"),
            0xb5 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xb5.json"),
            0xb6 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xb6.json"),
            0xb7 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xb7.json"),
            0xb8 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xb8.json"),
            0xb9 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xb9.json"),
            0xba => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xba.json"),
            0xbb => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xbb.json"),
            0xbc => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xbc.json"),
            0xbd => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xbd.json"),
            0xbe => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xbe.json"),
            0xbf => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xbf.json"),
            0xc0 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xc0.json"),
            0xc1 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xc1.json"),
            0xc2 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xc2.json"),
            0xc3 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xc3.json"),
            0xc4 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xc4.json"),
            0xc5 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xc5.json"),
            0xc6 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xc6.json"),
            0xc7 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xc7.json"),
            0xc8 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xc8.json"),
            0xc9 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xc9.json"),
            0xca => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xca.json"),
            0xcb => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xcb.json"),
            0xcc => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xcc.json"),
            0xcd => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xcd.json"),
            0xce => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xce.json"),
            0xcf => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xcf.json"),
            0xd0 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xd0.json"),
            0xd1 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xd1.json"),
            0xd2 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xd2.json"),
            0xd3 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xd3.json"),
            0xd4 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xd4.json"),
            0xd5 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xd5.json"),
            0xd6 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xd6.json"),
            0xd7 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xd7.json"),
            0xf9 => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xf9.json"),
            0xfa => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xfa.json"),
            0xfb => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xfb.json"),
            0xfc => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xfc.json"),
            0xfd => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xfd.json"),
            0xfe => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xfe.json"),
            0xff => include_str!("../../../../gems/canvas_stringex/lib/lucky_sneaks/unidecoder_data/xff.json"),
            _ => return None,
        };
    Some(json)
}

#[cfg(test)]
mod tests {
    /// `to_url`, `WikiPage.url_for` and `titleize` over the Rails corpus
    /// (tests/fixtures/slug_corpus.json, from scripts/html-content/slug_corpus.rb).
    #[test]
    fn rails_corpus() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../web/tests/fixtures/slug_corpus.json");
        let cases: Vec<serde_json::Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let mut bad = Vec::new();
        for c in &cases {
            let input = c["in"].as_str().unwrap();
            let got = [
                ("to_url", super::to_url(input)),
                ("url_for", super::url_for(input)),
                ("titleize", crate::inflector::titleize(input)),
            ];
            for (k, g) in got {
                if c[k].as_str() != Some(g.as_str()) {
                    bad.push(format!("[{k}] {input:?}\n  want {:?}\n  got  {g:?}", c[k]));
                }
            }
        }
        for b in &bad {
            eprintln!("{b}");
        }
        assert!(bad.is_empty(), "{} mismatches over {} cases", bad.len(), cases.len());
    }
}
