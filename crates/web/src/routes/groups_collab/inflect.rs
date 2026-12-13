//! `String#singularize` with ActiveSupport's English inflections plus Canvas'
//! `config/initializers/inflections.rb`.

const UNCOUNTABLE: &[&str] = &[
    "equipment", "information", "rice", "money", "species", "series", "fish", "sheep", "jeans", "police",
];

pub fn singularize(word: &str) -> String {
    if word.is_empty() || is_uncountable(word) {
        return word.to_string();
    }
    apply(word)
}

/// `/\b#{word}\Z/i`
fn is_uncountable(s: &str) -> bool {
    let lc = s.to_ascii_lowercase();
    UNCOUNTABLE.iter().any(|w| {
        lc.strip_suffix(w).is_some_and(|pre| {
            pre.chars().last().is_none_or(|c| !(c.is_alphanumeric() || c == '_'))
        })
    })
}

/// Rules in the order Rails tries them (last defined first); the first match wins.
fn apply(s: &str) -> String {
    let lc = s.to_ascii_lowercase();
    let n = s.len();
    let ends = |suf: &str| lc.ends_with(suf);
    let keep = |cut: usize, add: &str| format!("{}{add}", &s[..n - cut]);

    // Canvas: irregular "feedback", "feedback"; singular /(criteri)a$/ -> '\1on'
    if ends("feedback") {
        return s.to_string();
    }
    if ends("criteria") {
        return keep(1, "on");
    }
    // irregulars, last defined first; each tries the plural, then the singular form
    for (sing, plural) in [
        ("zombie", "zombies"),
        ("move", "moves"),
        ("sex", "sexes"),
        ("child", "children"),
        ("man", "men"),
        ("person", "people"),
    ] {
        if ends(plural) {
            // `(p0)prest$` -> `\1srest`
            return keep(plural.len() - 1, &sing[1..]);
        }
        if ends(sing) {
            return s.to_string();
        }
    }
    if ends("databases") {
        return keep(1, "");
    }
    if ends("quizzes") {
        return keep(3, "");
    }
    if ends("matrices") {
        return keep(4, "ix");
    }
    if ends("vertices") || ends("indices") {
        return keep(4, "ex");
    }
    // /^(ox)en/i (not anchored at the end)
    if lc.starts_with("oxen") {
        return format!("{}{}", &s[..2], &s[4..]);
    }
    if ends("aliases") || ends("statuses") {
        return keep(2, "");
    }
    if ends("alias") || ends("status") {
        return s.to_string();
    }
    if ends("octopus") || ends("virus") {
        return s.to_string();
    }
    if ends("octopi") || ends("viri") {
        return keep(1, "us");
    }
    if lc == "axis" || lc == "axes" {
        return format!("{}xis", &s[..1]);
    }
    for stem in ["cris", "test"] {
        if ends(&format!("{stem}is")) || ends(&format!("{stem}es")) {
            return keep(2, "is");
        }
    }
    if ends("shoes") {
        return keep(1, "");
    }
    if ends("oes") {
        return keep(2, "");
    }
    if ends("buses") {
        return keep(2, "");
    }
    if ends("bus") {
        return s.to_string();
    }
    if lc == "mice" || lc == "lice" {
        return format!("{}ouse", &s[..1]);
    }
    if ends("xes") || ends("ches") || ends("sses") || ends("shes") {
        return keep(2, "");
    }
    if ends("movies") {
        return keep(1, "");
    }
    if ends("series") {
        return s.to_string();
    }
    // /([^aeiouy]|qu)ies$/i
    if let Some(pre) = lc.strip_suffix("ies") {
        let last = pre.chars().last();
        if pre.ends_with("qu") || last.is_some_and(|c| !"aeiouy".contains(c)) {
            return keep(3, "y");
        }
    }
    if ends("lves") || ends("rves") {
        return keep(3, "f");
    }
    if ends("tives") || ends("hives") {
        return keep(1, "");
    }
    // /([^f])ves$/i
    if let Some(pre) = lc.strip_suffix("ves") {
        if pre.chars().last().is_some_and(|c| c != 'f') {
            return keep(3, "fe");
        }
    }
    // /(^analy)(sis|ses)$/i and the longer /(...)(sis|ses)$/i rule give the same result
    if ends("sis") || ends("ses") {
        let pre = &lc[..n - 3];
        if ["analy", "ba", "diagno", "parenthe", "progno", "synop", "the"]
            .iter()
            .any(|st| pre.ends_with(st))
        {
            return keep(3, "sis");
        }
    }
    if ends("ta") || ends("ia") {
        return keep(1, "um");
    }
    if ends("news") || ends("ss") {
        return s.to_string();
    }
    if ends("s") {
        return keep(1, "");
    }
    s.to_string()
}

#[cfg(test)]
mod tests {
    use super::singularize;

    #[test]
    fn preserves_unicode_prefixes() {
        assert_eq!(singularize("Équipes"), "Équipe");
        assert_eq!(singularize("東京 Groups"), "東京 Group");
        assert_eq!(singularize("東京"), "東京");
        assert_eq!(singularize("Équipes series"), "Équipes series");
    }

    #[test]
    fn matches_rails() {
        // (input, Rails `singularize`), from `bin/rails runner` on activesupport 8.0.5
        for (a, b) in include!("inflect_vectors.in") {
            assert_eq!(singularize(a), b, "{a}");
        }
    }
}
