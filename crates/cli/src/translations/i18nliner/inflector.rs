//! Exact ports of `I18n.transliterate`, `ActiveSupport::Inflector#pluralize`,
//! `ActiveSupport::Inflector#underscore`, and `I18nliner::CallHelpers`.

/// Exact `I18n::Backend::Transliterator::HashTransliterator::DEFAULT_APPROXIMATIONS`.
pub fn transliterate(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch.is_ascii() {
            out.push(ch);
        } else {
            out.push_str(match ch {
                'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' | 'Ā' | 'Ă' | 'Ą' => "A",
                'Æ' => "AE",
                'Ç' | 'Ć' | 'Ĉ' | 'Ċ' | 'Č' => "C",
                'È' | 'É' | 'Ê' | 'Ë' | 'Ē' | 'Ĕ' | 'Ė' | 'Ę' | 'Ě' => "E",
                'Ì' | 'Í' | 'Î' | 'Ï' | 'Ĩ' | 'Ī' | 'Ĭ' | 'Į' | 'İ' => "I",
                'Ð' | 'Ď' | 'Đ' => "D",
                'Ñ' | 'Ń' | 'Ņ' | 'Ň' => "N",
                'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' | 'Ō' | 'Ŏ' | 'Ő' => "O",
                '×' => "x",
                'Ù' | 'Ú' | 'Û' | 'Ü' | 'Ũ' | 'Ū' | 'Ŭ' | 'Ů' | 'Ű' | 'Ų' => "U",
                'Ý' | 'Ŷ' | 'Ÿ' => "Y",
                'Þ' => "Th",
                'ß' => "ss",
                'ẞ' => "SS",
                'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => "a",
                'æ' => "ae",
                'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => "c",
                'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => "e",
                'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => "i",
                'ð' | 'ď' | 'đ' => "d",
                'ñ' | 'ń' | 'ņ' | 'ň' => "n",
                'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => "o",
                'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => "u",
                'ý' | 'ÿ' | 'ŷ' => "y",
                'þ' => "th",
                'Ĝ' | 'Ğ' | 'Ġ' | 'Ģ' => "G",
                'ĝ' | 'ğ' | 'ġ' | 'ģ' => "g",
                'Ĥ' | 'Ħ' => "H",
                'ĥ' | 'ħ' => "h",
                'Ĳ' => "IJ",
                'ĳ' => "ij",
                'Ĵ' => "J",
                'ĵ' => "j",
                'Ķ' => "K",
                'ķ' | 'ĸ' => "k",
                'Ĺ' | 'Ļ' | 'Ľ' | 'Ŀ' | 'Ł' => "L",
                'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => "l",
                'ŉ' => "'n",
                'Ŋ' => "NG",
                'ŋ' => "ng",
                'Œ' => "OE",
                'œ' => "oe",
                'Ŕ' | 'Ŗ' | 'Ř' => "R",
                'ŕ' | 'ŗ' | 'ř' => "r",
                'Ś' | 'Ŝ' | 'Ş' | 'Š' => "S",
                'ś' | 'ŝ' | 'ş' | 'š' => "s",
                'Ţ' | 'Ť' | 'Ŧ' => "T",
                'ţ' | 'ť' | 'ŧ' => "t",
                'Ŵ' => "W",
                'ŵ' => "w",
                'Ź' | 'Ż' | 'Ž' => "Z",
                'ź' | 'ż' | 'ž' => "z",
                _ => "?",
            });
        }
    }
    out
}

pub fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// `I18nliner::CallHelpers.normalize_whitespace(str, remove_whitespace:)`.
pub fn normalize_whitespace(s: &str, remove_whitespace: bool) -> String {
    if remove_whitespace {
        // default.gsub!(/\s+/, " "); default.strip!
        let mut out = String::with_capacity(s.len());
        let mut in_ws = false;
        for ch in s.chars() {
            if matches!(ch, ' ' | '\t' | '\r' | '\n' | '\x0c' | '\x0b') {
                if !out.is_empty() {
                    in_ws = true;
                }
            } else {
                if in_ws {
                    out.push(' ');
                    in_ws = false;
                }
                out.push(ch);
            }
        }
        out
    } else {
        // default.sub!(/\s*\n\z/, ""); default.lstrip!
        let mut t = s;
        if let Some(before_nl) = t.strip_suffix('\n') {
            t = before_nl.trim_end_matches(|c: char| {
                matches!(c, ' ' | '\t' | '\r' | '\n' | '\x0c' | '\x0b')
            });
        }
        t.trim_start_matches(|c: char| {
            matches!(c, ' ' | '\t' | '\r' | '\n' | '\x0c' | '\x0b' | '\0')
        })
        .to_string()
    }
}

/// `I18nliner::CallHelpers.keyify_underscored_crc32` (default length 50).
pub fn keyify_underscored_crc32(s: &str) -> String {
    let trans = transliterate(s).to_ascii_lowercase();
    let mut key = String::with_capacity(trans.len());
    let mut in_sep = false;
    for b in trans.bytes() {
        if b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' {
            if in_sep && !key.is_empty() {
                key.push('_');
            }
            in_sep = false;
            key.push(b as char);
        } else {
            in_sep = true;
        }
    }
    let trimmed = key.trim_matches('_');
    let truncated: String = trimmed.chars().take(50).collect();
    // Ruby `string.size` is char count, hashed over UTF-8 bytes!
    let payload = format!("{}:{s}", s.chars().count());
    let crc = crc32_ieee(payload.as_bytes());
    format!("{truncated}_{crc:x}")
}

/// `I18nliner::CallHelpers.infer_key(default_str)` (after `normalize_default(..., remove_whitespace: true)`).
pub fn infer_key_from_str(default: &str, has_count: bool) -> String {
    if has_count && is_single_word(default) {
        let other = format!("%{{count}} {}", pluralize(default));
        let norm = normalize_whitespace(&other, true);
        keyify_underscored_crc32(&norm)
    } else {
        let norm = normalize_whitespace(default, true);
        keyify_underscored_crc32(&norm)
    }
}

pub fn is_single_word(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// ActiveSupport `Inflector#pluralize` (default `:en` rules from `active_support/inflections.rb`).
pub fn pluralize(word: &str) -> String {
    if word.is_empty() {
        return String::new();
    }
    let lower = word.to_ascii_lowercase();

    // Uncountables (checked as whole word or suffix after word boundary)
    const UNCOUNTABLES: &[&str] = &[
        "equipment",
        "information",
        "rice",
        "money",
        "species",
        "series",
        "fish",
        "sheep",
        "jeans",
        "police",
    ];
    for u in UNCOUNTABLES {
        if lower == *u
            || (lower.ends_with(u) && is_word_boundary_before(&lower, lower.len() - u.len()))
        {
            return word.to_string();
        }
    }

    // Irregulars (ActiveSupport checks in reverse order of definition; none overlap)
    const IRREGULARS: &[(&str, &str)] = &[
        ("zombie", "zombies"),
        ("move", "moves"),
        ("sex", "sexes"),
        ("child", "children"),
        ("man", "men"),
        ("person", "people"),
    ];
    for &(sing, plur) in IRREGULARS {
        if lower == sing {
            return match_first_case(word, plur);
        }
        if lower == plur {
            return word.to_string();
        }
        if lower.ends_with(sing) && is_word_boundary_before(&lower, lower.len() - sing.len()) {
            let prefix = &word[..word.len() - sing.len()];
            let suffix_orig = &word[word.len() - sing.len()..];
            return format!("{prefix}{}", match_first_case(suffix_orig, plur));
        }
    }

    // Plural rules (evaluated in REVERSE order of registration in ActiveSupport!)
    if lower.ends_with("quiz") {
        return format!("{word}zes");
    }
    if lower == "oxen" {
        return word.to_string();
    }
    if lower == "ox" {
        return format!("{word}en");
    }
    if lower == "mice" || lower == "lice" {
        return word.to_string();
    }
    if lower == "mouse" || lower == "louse" {
        return format!("{}ice", &word[..1]);
    }
    for base in ["matr", "vert", "ind"] {
        if lower.ends_with(&format!("{base}ix")) || lower.ends_with(&format!("{base}ex")) {
            return format!("{}ices", &word[..word.len() - 2]);
        }
    }
    if lower.ends_with('x')
        || lower.ends_with("ch")
        || lower.ends_with("ss")
        || lower.ends_with("sh")
    {
        return format!("{word}es");
    }
    if lower.ends_with('y') && word.len() >= 2 {
        let prev = lower.as_bytes()[lower.len() - 2];
        let is_qu = lower.ends_with("quy");
        if is_qu || !matches!(prev, b'a' | b'e' | b'i' | b'o' | b'u' | b'y') {
            return format!("{}ies", &word[..word.len() - 1]);
        }
    }
    if lower.ends_with("hive") {
        return format!("{word}s");
    }
    if lower.ends_with("fe") && word.len() >= 3 && lower.as_bytes()[lower.len() - 3] != b'f' {
        return format!("{}ves", &word[..word.len() - 2]);
    }
    if lower.ends_with("lf") || lower.ends_with("rf") {
        return format!("{}ves", &word[..word.len() - 1]);
    }
    if lower.ends_with("sis") {
        return format!("{}ses", &word[..word.len() - 3]);
    }
    if lower.ends_with("ta") || lower.ends_with("ia") {
        return word.to_string();
    }
    if lower.ends_with("tum") || lower.ends_with("ium") {
        return format!("{}a", &word[..word.len() - 2]);
    }
    if lower.ends_with("buffalo") || lower.ends_with("tomato") {
        return format!("{word}es");
    }
    if lower.ends_with("bus") {
        return format!("{word}es");
    }
    if lower.ends_with("alias") || lower.ends_with("status") {
        return format!("{word}es");
    }
    if lower.ends_with("octopi") || lower.ends_with("viri") {
        return word.to_string();
    }
    if lower.ends_with("octopus") || lower.ends_with("virus") {
        return format!("{}i", &word[..word.len() - 2]);
    }
    if lower == "axis" || lower == "testis" {
        return format!("{}es", &word[..word.len() - 2]);
    }
    if lower.ends_with('s') {
        return word.to_string();
    }
    format!("{word}s")
}

fn is_word_boundary_before(s: &str, idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    let b = s.as_bytes()[idx - 1];
    !(b.is_ascii_alphanumeric() || b == b'_')
}

fn match_first_case(orig: &str, target: &str) -> String {
    let mut chars = target.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    if orig.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
        format!("{}{}", first.to_ascii_uppercase(), chars.as_str())
    } else {
        target.to_string()
    }
}

/// ActiveSupport `String#underscore` (used for `STI_SUPERCLASSES` in `RubyProcessor`).
pub fn underscore(s: &str) -> String {
    let step1 = s.replace("::", "/");
    let chars: Vec<char> = step1.chars().collect();
    let mut out = String::with_capacity(step1.len() + 4);
    for i in 0..chars.len() {
        let c = chars[i];
        if c == '-' {
            out.push('_');
            continue;
        }
        if c.is_ascii_uppercase() && i > 0 {
            let prev = chars[i - 1];
            let next_lower = chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase());
            if prev.is_ascii_lowercase()
                || prev.is_ascii_digit()
                || (prev.is_ascii_uppercase() && next_lower)
            {
                out.push('_');
            }
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}
