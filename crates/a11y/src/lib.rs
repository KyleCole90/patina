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

/// Gumbo's `max_tree_depth` limit: Nokogiri raises this `ArgumentError`.
pub const TREE_TOO_DEEP: Unsupported = Unsupported("Document tree depth limit exceeded");
/// Gumbo's `max_attributes` limit (400): Nokogiri raises this `ArgumentError`.
pub const TOO_MANY_ATTRIBUTES: Unsupported = Unsupported("Attributes per element limit exceeded");

/// Ruby's recursive `walk_dom_tree` overflows a Puma thread's VM stack:
/// `SystemStackError`, which `HtmlChecker` does not rescue.
pub const STACK_TOO_DEEP: Unsupported = Unsupported("stack level too deep");

/// An input on which Ruby raises an error its caller rescues: the checker
/// skips that element (or the whole document, for a parse).
pub const RAISED: Unsupported = Unsupported("raised");

/// `search_prev_siblings` asks a comment, which the DOM adapter never
/// extended, for its headings.
pub const COMMENT_NO_METHOD: Unsupported =
    Unsupported("undefined method 'query_selector_all' for an instance of Nokogiri::XML::Comment");

/// `Float#to_i` on an infinite `String#to_f`: Ruby raises `FloatDomainError`.
pub const FLOAT_INFINITY: Unsupported = Unsupported("Infinity");
pub const FLOAT_NEG_INFINITY: Unsupported = Unsupported("-Infinity");

impl Unsupported {
    /// The exception class and message Rails raises on the same input, if it does.
    pub fn rails_raises(self) -> Option<(&'static str, &'static str)> {
        if self == TREE_TOO_DEEP || self == TOO_MANY_ATTRIBUTES {
            Some(("ArgumentError", self.0))
        } else if self == COMMENT_NO_METHOD {
            Some(("NoMethodError", self.0))
        } else if self == STACK_TOO_DEEP {
            Some(("SystemStackError", self.0))
        } else if self == FLOAT_INFINITY || self == FLOAT_NEG_INFINITY {
            Some(("FloatDomainError", self.0))
        } else {
            None
        }
    }
}

/// `Nokogiri::HTML5.fragment(html, max_tree_depth:)`'s limits over the
/// parsed nodes: more than `max_depth` nested elements, or an element with
/// more than 400 attributes, raise before anything walks the tree.
pub(crate) fn gumbo_limits(roots: &[markup5ever_rcdom::Handle], max_depth: usize) -> Result<(), Unsupported> {
    use markup5ever_rcdom::NodeData;
    let mut stack: Vec<_> = roots.iter().map(|h| (h.clone(), 1usize)).collect();
    while let Some((h, depth)) = stack.pop() {
        if let NodeData::Element { attrs, template_contents, .. } = &h.data {
            if depth > max_depth {
                return Err(TREE_TOO_DEEP);
            }
            if attrs.borrow().len() > 400 {
                return Err(TOO_MANY_ATTRIBUTES);
            }
            let kids = match &*template_contents.borrow() {
                Some(c) => c.children.borrow().clone(),
                None => h.children.borrow().clone(),
            };
            stack.extend(kids.into_iter().map(|k| (k, depth + 1)));
        }
    }
    Ok(())
}

/// Deepest element below `body` (its children are 1) that `walk_dom_tree`
/// reaches in a Puma thread; one level more raises `SystemStackError`.
/// Measured on the pages and assignments scan endpoints (Ruby 3.4).
const RUBY_WALK_DEPTH: usize = 1010;

/// `check_content_accessibility(html)[:issues]`: after `process_issues` dedupe, same order as Ruby.
/// `form` is `rule.form(element).to_h` as Ruby's `to_json` would write it.
/// Ruby rescues every `StandardError`: a failed parse yields no issues and a
/// failed rule skips that element. The only error is [`STACK_TOO_DEEP`].
pub fn check_content(html: &str) -> Result<Vec<Issue>, Unsupported> {
    if ruby_blank(html) || !html.contains('<') {
        return Ok(Vec::new());
    }
    let Ok(dom) = Dom::parse(html) else {
        return Ok(Vec::new());
    };
    if dom.max_depth > RUBY_WALK_DEPTH {
        return Err(STACK_TOO_DEEP);
    }
    let elements = dom.descendants(dom.body);
    let mut seen = HashSet::new();
    let mut issues = Vec::new();
    for rule in rules::REGISTRY {
        for &e in &elements {
            let Ok(Some(issue)) = check_one(&dom, rule, e) else {
                continue;
            };
            if seen.insert(format!("{}-{}-{}", issue.rule_id, issue.element, issue.path)) {
                issues.push(issue);
            }
        }
    }
    Ok(issues)
}

fn check_one(dom: &Dom, rule: &rules::Rule, e: dom::Id) -> Result<Option<Issue>, Unsupported> {
    if !(rule.test)(dom, e)? {
        return Ok(None);
    }
    Ok(Some(Issue {
        rule_id: rule.id,
        element: dom.name(e).to_string(),
        path: dom.path(e),
        form: (rule.form)(dom, e)?,
    }))
}

/// Ruby `String#strip`.
pub(crate) fn ruby_strip(s: &str) -> &str {
    s.trim_matches(['\0', '\t', '\n', '\x0B', '\x0C', '\r', ' '])
}

/// ActiveSupport `String#blank?`.
pub fn ruby_blank(s: &str) -> bool {
    s.chars().all(char::is_whitespace)
}
