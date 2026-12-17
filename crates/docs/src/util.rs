use regex::Regex;
use std::sync::OnceLock;

/// ActiveSupport `String#underscore` (default inflections).
pub fn underscore(s: &str) -> String {
    let mut word = s.replace("::", "/");
    static RE1: OnceLock<Regex> = OnceLock::new();
    static RE2: OnceLock<Regex> = OnceLock::new();
    let re1 = RE1.get_or_init(|| Regex::new(r"([A-Z\d]+)([A-Z][a-z])").unwrap());
    let re2 = RE2.get_or_init(|| Regex::new(r"([a-z\d])([A-Z])").unwrap());
    word = re1.replace_all(&word, "${1}_${2}").into_owned();
    word = re2.replace_all(&word, "${1}_${2}").into_owned();
    word.replace('-', "_").to_lowercase()
}

/// ActiveSupport `String#camelize` (upper camel case, default inflections).
pub fn camelize(s: &str) -> String {
    s.split('/')
        .map(|part| {
            part.split('_')
                .map(|seg| {
                    let mut chars = seg.chars();
                    match chars.next() {
                        Some(first) => {
                            let mut out = first.to_uppercase().to_string();
                            out.push_str(chars.as_str());
                            out
                        }
                        None => String::new(),
                    }
                })
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("::")
}

/// `DocumentationHelpers.topicize(str)` = `str.tr(" ", "_").underscore`
pub fn topicize(s: &str) -> String {
    underscore(&s.replace(' ', "_"))
}

/// ActiveSupport `String#parameterize(separator: "-")` then `.underscore`.
pub fn parameterize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_sep = true;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            if ch == '-' {
                if !prev_sep {
                    out.push('-');
                    prev_sep = true;
                }
            } else {
                out.push(ch.to_ascii_lowercase());
                prev_sep = false;
            }
        } else if !prev_sep {
            out.push('-');
            prev_sep = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// ActiveSupport default `pluralize` for English route/resource names.
pub fn pluralize(word: &str) -> String {
    if word.is_empty() {
        return String::new();
    }
    let lower = word.to_lowercase();
    if matches!(
        lower.as_str(),
        "equipment" | "information" | "rice" | "money" | "species" | "series" | "fish" | "sheep" | "jeans" | "police" | "data" | "metadata"
    ) {
        return word.to_string();
    }
    if lower.ends_with("quiz") {
        return format!("{word}zes");
    }
    if lower.ends_with("status") {
        return format!("{word}es");
    }
    if lower.ends_with("alias") {
        return format!("{word}es");
    }
    if lower.ends_with("s") || lower.ends_with("x") || lower.ends_with("ch") || lower.ends_with("sh") {
        return format!("{word}es");
    }
    if lower.len() >= 2 && lower.ends_with('y') {
        let prev = lower.as_bytes()[lower.len() - 2];
        if !matches!(prev, b'a' | b'e' | b'i' | b'o' | b'u') {
            return format!("{}ies", &word[..word.len() - 1]);
        }
    }
    format!("{word}s")
}

/// ActiveSupport default `singularize` for English route/resource names.
pub fn singularize(word: &str) -> String {
    if word.is_empty() {
        return String::new();
    }
    let lower = word.to_lowercase();
    if matches!(
        lower.as_str(),
        "equipment"
            | "information"
            | "rice"
            | "money"
            | "species"
            | "series"
            | "fish"
            | "sheep"
            | "jeans"
            | "police"
            | "data"
            | "metadata"
            | "news"
            | "canvas"
            | "sis"
            | "lti"
            | "status"
            | "progress"
            | "access"
            | "address"
            | "success"
    ) {
        return word.to_string();
    }
    if lower.ends_with("quizzes") {
        return word[..word.len() - 3].to_string();
    }
    if lower.ends_with("statuses") {
        return word[..word.len() - 2].to_string();
    }
    if lower.ends_with("aliases") {
        return word[..word.len() - 2].to_string();
    }
    if lower.ends_with("indices") || lower.ends_with("matrices") {
        return format!("{}ex", &word[..word.len() - 4]);
    }
    if lower.ends_with("ies") && lower.len() > 3 {
        let base = &lower[..lower.len() - 3];
        if !matches!(base, "mov" | "ser" | "cook") {
            return format!("{}y", &word[..word.len() - 3]);
        }
    }
    if lower.ends_with("ches")
        || lower.ends_with("shes")
        || lower.ends_with("xes")
        || lower.ends_with("sses")
        || lower.ends_with("zes")
    {
        return word[..word.len() - 2].to_string();
    }
    if lower.ends_with("ses") && !lower.ends_with("courses") && !lower.ends_with("uses") && !lower.ends_with("responses") && !lower.ends_with("cases") && !lower.ends_with("phrases") && !lower.ends_with("licenses") && !lower.ends_with("databases") && !lower.ends_with("leases") && !lower.ends_with("releases") && !lower.ends_with("exercises") {
        if lower.ends_with("analyses") || lower.ends_with("bases") || lower.ends_with("diagnoses") || lower.ends_with("parentheses") || lower.ends_with("prognoses") || lower.ends_with("synopses") || lower.ends_with("theses") {
            return format!("{}is", &word[..word.len() - 2]);
        }
    }
    if lower.ends_with('s') && !lower.ends_with("ss") && !lower.ends_with("us") && !lower.ends_with("is") {
        return word[..word.len() - 1].to_string();
    }
    word.to_string()
}

/// CGI.escapeHTML / ERB::Util.h compatible escaping.
pub fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Ruby `CGI.unescapeHTML` subset for YARD link resolution.
pub fn html_unescape(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
}
