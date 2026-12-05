//! Port of `Accessibility::Issue::ContentChecker::HtmlChecker`: the
//! accessibility rule engine over one HTML document, with no DB or I/O.

mod css;
mod dom;
mod rules;
pub mod fix;
pub mod html_text;
pub mod user_content;
pub mod sanitize;
mod crass;

use std::collections::HashSet;

use dom::Dom;

#[derive(Debug, Clone, PartialEq)]
pub struct Issue {
    pub rule_id: &'static str,
    pub element: String,
    pub path: String,
    pub form: serde_json::Value,
}

/// Input Ruby handles in a way this port does not reproduce, named so the
/// caller can report or fall back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unsupported(pub &'static str);

/// `check_content_accessibility(html)[:issues]`: after `process_issues` dedupe, same order as Ruby.
/// `form` is `rule.form(element).to_h` as Ruby's `to_json` would write it.
pub fn check_content(html: &str) -> Result<Vec<Issue>, Unsupported> {
    if ruby_blank(html) || !html.contains('<') {
        return Ok(Vec::new());
    }
    let dom = Dom::parse(html)?;
    let elements = dom.descendants(dom.body);
    let mut seen = HashSet::new();
    let mut issues = Vec::new();
    for rule in rules::REGISTRY {
        for &e in &elements {
            if !(rule.test)(&dom, e)? {
                continue;
            }
            let issue = Issue {
                rule_id: rule.id,
                element: dom.name(e).to_string(),
                path: dom.path(e),
                form: (rule.form)(&dom, e)?,
            };
            if seen.insert(format!(
                "{}-{}-{}",
                issue.rule_id, issue.element, issue.path
            )) {
                issues.push(issue);
            }
        }
    }
    Ok(issues)
}

/// Ruby `String#strip`.
pub(crate) fn ruby_strip(s: &str) -> &str {
    s.trim_matches(['\0', '\t', '\n', '\x0B', '\x0C', '\r', ' '])
}

/// ActiveSupport `String#blank?`.
pub(crate) fn ruby_blank(s: &str) -> bool {
    s.chars().all(char::is_whitespace)
}
