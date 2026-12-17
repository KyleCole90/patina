//! Canonical GraphQL document normalizer and SHA-256 matcher.
//!
//! Porting GraphQL per operation is only safe if Rust executes an operation
//! when BOTH the `operationName` AND the normalized query document match a
//! known, ported document. Any unrecognized query text (extra field, alias,
//! fragment, or altered arguments) falls back to Rails untouched.

use sha2::{Digest, Sha256};

#[derive(Clone, Copy, PartialEq, Eq)]
enum TokKind {
    Word,
    String,
    Punct,
}

/// Normalizes a GraphQL document by stripping comments and collapsing
/// insignificant whitespace/commas around punctuation while preserving string
/// literals, names, numbers, and selection order verbatim.
pub fn normalize_document(doc: &str) -> String {
    let bytes = doc.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut out = String::with_capacity(doc.len());
    let mut prev: Option<TokKind> = None;

    while i < len {
        let b = bytes[i];
        // Whitespace and commas are insignificant in GraphQL syntax.
        if b.is_ascii_whitespace() || b == b',' {
            i += 1;
            continue;
        }
        // Line comment: `#` until newline.
        if b == b'#' {
            while i < len && bytes[i] != b'\n' && bytes[i] != b'\r' {
                i += 1;
            }
            continue;
        }
        // Block string `"""..."""` or regular string `"..."`.
        if b == b'"' {
            if prev == Some(TokKind::Word) {
                out.push(' ');
            }
            if i + 2 < len && bytes[i + 1] == b'"' && bytes[i + 2] == b'"' {
                let start = i;
                i += 3;
                while i + 2 < len {
                    if bytes[i] == b'\\' && i + 3 < len && bytes[i + 1] == b'"' {
                        i += 4;
                        continue;
                    }
                    if bytes[i] == b'"' && bytes[i + 1] == b'"' && bytes[i + 2] == b'"' {
                        i += 3;
                        break;
                    }
                    i += 1;
                }
                out.push_str(&doc[start..i.min(len)]);
            } else {
                let start = i;
                i += 1;
                while i < len {
                    if bytes[i] == b'\\' && i + 1 < len {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == b'"' {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                out.push_str(&doc[start..i.min(len)]);
            }
            prev = Some(TokKind::String);
            continue;
        }
        // Spread `...`
        if b == b'.' && i + 2 < len && bytes[i + 1] == b'.' && bytes[i + 2] == b'.' {
            out.push_str("...");
            i += 3;
            prev = Some(TokKind::Punct);
            continue;
        }
        // Single-char punctuators
        if matches!(
            b,
            b'!' | b'$' | b'&' | b'(' | b')' | b':' | b'=' | b'@' | b'[' | b']' | b'{' | b'|' | b'}'
        ) {
            out.push(b as char);
            i += 1;
            prev = Some(TokKind::Punct);
            continue;
        }
        // Name or number token (ASCII identifier / numeric literal chars)
        let start = i;
        while i < len {
            let c = bytes[i];
            if c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'+' | b'.') {
                i += 1;
            } else {
                break;
            }
        }
        if i == start {
            // Unexpected non-ASCII or symbol byte; include verbatim to avoid infinite loop.
            let ch = doc[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
            prev = Some(TokKind::Punct);
            continue;
        }
        if prev == Some(TokKind::Word) {
            out.push(' ');
        }
        out.push_str(&doc[start..i]);
        prev = Some(TokKind::Word);
    }
    out
}

/// Every document a resolver registered through [`doc_hash`], by hash.
static KNOWN: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());

/// [`request_hash`] of a document a resolver answers. The document is
/// remembered, so `exec` can run other documents through it.
pub fn doc_hash(doc: &str) -> String {
    let h = request_hash(doc);
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if !known.iter().any(|(k, _)| *k == h) {
        known.push((h.clone(), doc.to_string()));
    }
    h
}

/// The documents registered through [`doc_hash`] so far.
pub fn known_docs() -> Vec<(String, String)> {
    KNOWN.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Whether a resolver registered the document with this hash.
pub fn is_known(hash: &str) -> bool {
    KNOWN.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(k, _)| k == hash)
}

/// SHA-256 hex digest of the normalized GraphQL document.
pub fn request_hash(doc: &str) -> String {
    let norm = normalize_document(doc);
    let digest = Sha256::digest(norm.as_bytes());
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

/// Extracts the operation name declared in a GraphQL document (`query Foo`,
/// `mutation Bar`), or `None` for anonymous / shorthand queries.
pub fn declared_operation_name(doc: &str) -> Option<String> {
    let norm = normalize_document(doc);
    for kw in ["query ", "mutation ", "subscription "] {
        if let Some(rest) = norm.strip_prefix(kw) {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_whitespace_comments_and_commas() {
        let a = r#"
          # leading comment
          query GetCourseTeacherQuery($courseId: ID!, $x: Int) {
            legacyNode(_id: $courseId, type: Course) {
              ... on Course {
                name
              }
            }
          }
        "#;
        let b = "query GetCourseTeacherQuery($courseId:ID!$x:Int){legacyNode(_id:$courseId type:Course){...on Course{name}}}";
        assert_eq!(normalize_document(a), normalize_document(b));
        assert_eq!(request_hash(a), request_hash(b));
        assert_eq!(
            declared_operation_name(a).as_deref(),
            Some("GetCourseTeacherQuery")
        );
    }

    #[test]
    fn preserves_field_order_and_strings() {
        let a = r#"query Q { a b }"#;
        let b = r#"query Q { b a }"#;
        assert_ne!(request_hash(a), request_hash(b));

        let s1 = r#"query Q { x(arg: "hello  world") }"#;
        let s2 = r#"query Q { x(arg: "hello world") }"#;
        assert_ne!(request_hash(s1), request_hash(s2));
    }
}
