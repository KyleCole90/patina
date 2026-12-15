//! `ActiveSupport::Inflector#titleize` (`underscore`, then `humanize`, then
//! capitalizing word starts) with Canvas's inflections
//! (config/initializers/inflections.rb: acronyms, no `human` rules).
//!
//! Ruby's `\w` and `\d` are ASCII here, while `\b` and `[[:alpha:]]` are
//! Unicode; the lookbehinds are done by hand because `regex` has none.

/// `inflect.acronym` in insertion order (`acronym_regex` alternation order).
const ACRONYMS: &[&str] = &["GraphQL", "IMS", "BLTI", "CSV", "OAuth", "OAuth2", "LLM", "PKCE"];

/// Ruby's `String#downcase`: full case mapping without context rules
/// (no Greek final sigma).
pub fn ruby_downcase(s: &str) -> String {
    s.chars().flat_map(char::to_lowercase).collect()
}

fn ascii_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Onigmo's Unicode word character, as `\b` sees it.
fn unicode_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || unicode_general_mark(c)
}

fn unicode_general_mark(c: char) -> bool {
    // Combining marks count as word characters for `\b`.
    matches!(c as u32, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}

/// `\b` before `chars[i]` (`i` may be `chars.len()`).
fn boundary(chars: &[char], i: usize) -> bool {
    let before = i > 0 && unicode_word(chars[i - 1]);
    let after = i < chars.len() && unicode_word(chars[i]);
    before != after
}

/// `ActiveSupport::Inflector#underscore`.
pub fn underscore(word: &str) -> String {
    if !word.contains(|c: char| c.is_ascii_uppercase() || c == '-') && !word.contains("::") {
        return word.to_string();
    }
    let chars: Vec<char> = word.replace("::", "/").chars().collect();
    // `gsub!(acronyms_underscore_regex) { "#{$1 && '_'}#{$2.downcase}" }`:
    // `(?:(?<=([A-Za-z\d]))|\b)(ACRONYM)(?=\b|[^a-z])`
    let mut out: Vec<char> = Vec::with_capacity(chars.len() + 4);
    let mut i = 0;
    while i < chars.len() {
        let after_alnum = i > 0 && chars[i - 1].is_ascii_alphanumeric();
        let found = if after_alnum || boundary(&chars, i) {
            ACRONYMS.iter().find(|a| {
                let a: Vec<char> = a.chars().collect();
                let end = i + a.len();
                end <= chars.len()
                    && chars[i..end] == a[..]
                    && (boundary(&chars, end) || chars.get(end).is_some_and(|c| !c.is_ascii_lowercase()))
            })
        } else {
            None
        };
        match found {
            Some(a) => {
                if after_alnum {
                    out.push('_');
                }
                out.extend(ruby_downcase(a).chars());
                i += a.chars().count();
            }
            None => {
                out.push(chars[i]);
                i += 1;
            }
        }
    }
    // `gsub!(/(?<=[A-Z])(?=[A-Z][a-z])|(?<=[a-z\d])(?=[A-Z])/, "_")`
    let chars = out;
    let mut out = String::with_capacity(chars.len() + 4);
    for (i, &c) in chars.iter().enumerate() {
        if i > 0 {
            let prev = chars[i - 1];
            let next_lower = chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase());
            if (prev.is_ascii_uppercase() && c.is_ascii_uppercase() && next_lower)
                || ((prev.is_ascii_lowercase() || prev.is_ascii_digit()) && c.is_ascii_uppercase())
            {
                out.push('_');
            }
        }
        out.push(if c == '-' { '_' } else { c });
    }
    ruby_downcase(&out)
}

/// `ActiveSupport::Inflector#humanize` (capitalize: true, keep_id_suffix: false).
pub fn humanize(word: &str) -> String {
    let mut result: String = word.replace('_', " ");
    result = result
        .trim_start_matches(|c: char| matches!(c, '\t' | '\n' | '\x0B' | '\x0C' | '\r' | ' ' | '\0'))
        .to_string();
    if word.ends_with("_id") {
        if let Some(r) = result.strip_suffix(" id") {
            result = r.to_string();
        }
    }
    // `gsub!(/([[[:alpha:]]\d]+)/i) { downcase, then acronyms[match] || match }`
    let mut out = String::with_capacity(result.len());
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        if !run.is_empty() {
            let lower = ruby_downcase(&run);
            match ACRONYMS.iter().find(|a| ruby_downcase(a) == lower) {
                Some(a) => out.push_str(a),
                None => out.push_str(&lower),
            }
            run.clear();
        }
    };
    for c in result.chars() {
        if c.is_alphabetic() || c.is_ascii_digit() {
            run.push(c);
        } else {
            flush(&mut run, &mut out);
            out.push(c);
        }
    }
    flush(&mut run, &mut out);
    // `sub!(/\A[[:alpha:]]/) { upcase }`
    let mut cs = out.chars();
    match cs.next() {
        Some(f) if f.is_alphabetic() => f.to_uppercase().chain(cs).collect(),
        _ => out,
    }
}

/// `ActiveSupport::Inflector#titleize`.
pub fn titleize(word: &str) -> String {
    let chars: Vec<char> = humanize(&underscore(word)).chars().collect();
    // `gsub(/\b(?<!\w['’`()])[a-z]/) { capitalize }`
    let mut out = String::with_capacity(chars.len());
    for (i, &c) in chars.iter().enumerate() {
        let quoted = i >= 2 && matches!(chars[i - 1], '\'' | '’' | '`' | '(' | ')') && ascii_word(chars[i - 2]);
        if c.is_ascii_lowercase() && boundary(&chars, i) && !quoted {
            out.push(c.to_ascii_uppercase());
        } else {
            out.push(c);
        }
    }
    out
}
