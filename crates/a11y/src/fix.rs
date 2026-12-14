//! Port of `Accessibility::ContentLoader` preview extraction and
//! `Accessibility::Issue::HtmlFixer` + every rule's `issue_preview`,
//! `issue_metadata`, and `fix!`.

use serde_json::{Map, Value, json};

use crate::dom::{Dom, Element, Id, Kind, Node};
use crate::{Unsupported, css, ruby_blank, ruby_strip, rules};

const VOID_ELEMENTS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// Outcome of `HtmlFixer#fix_content_base`: matches `{ content, path, error, **metadata }`.
#[derive(Debug, Clone, PartialEq)]
pub struct FixOutcome {
    pub content: Option<String>,
    pub path: Option<String>,
    pub error: Option<String>,
    pub metadata: Map<String, Value>,
}

/// What Ruby raises out of a preview or fix action, or input this port
/// doesn't model.
#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    /// Exception class and message.
    Raised(&'static str, String),
    Unsupported(Unsupported),
}

impl From<Unsupported> for Failure {
    fn from(u: Unsupported) -> Self {
        match u.rails_raises() {
            Some((class, message)) => Failure::Raised(class, message.to_string()),
            None => Failure::Unsupported(u),
        }
    }
}

/// `HtmlFixer#find_element_at_path` parses (and recurses through) the
/// content before it reads `path`, so a content too deep for that recursion
/// raises `SystemStackError` before any path or rule error.
pub fn fix_parse_overflows(html: &str) -> bool {
    Dom::parse_for_fix(html).err() == Some(crate::STACK_TOO_DEEP)
}

/// `Accessibility::ContentLoader#extract_element_from_content`.
/// Returns `Ok(None)` when the element at `path` is not found.
pub fn preview_element(
    html: &str,
    rule_id: &str,
    path: &str,
) -> Result<Option<(String, Map<String, Value>)>, Failure> {
    let dom = Dom::parse_for_fix(html)?;
    let Some(elem) = find_at_path(&dom, path) else {
        return Ok(None);
    };
    let preview = issue_preview(&dom, rule_id, elem)?;
    let metadata = issue_metadata(&dom, rule_id, elem)?;
    Ok(Some((preview, metadata)))
}

/// `Accessibility::Issue::HtmlFixer#preview_fix` (`element_only: true` or `false`)
/// and `#apply_fix!` (`element_only: false`). `fix_content_base` rescues
/// every `StandardError` into the outcome's `error`.
pub fn run_fix(
    html: &str,
    rule_id: &str,
    path: &str,
    value: Option<&str>,
    element_only: bool,
) -> Result<FixOutcome, Failure> {
    let known = rules::REGISTRY.iter().any(|r| r.id == rule_id);
    // the rescue logs `rule.class.id`, which raises for a nil rule
    let nil_rule = || Failure::Raised("NoMethodError", "undefined method 'id' for class NilClass".into());
    let mut dom = match Dom::parse_for_fix(html) {
        Ok(d) => d,
        Err(u) if !known && u != crate::STACK_TOO_DEEP => return Err(nil_rule()),
        // gumbo's `ArgumentError`, rescued before `element` is set
        Err(u) if matches!(u.rails_raises(), Some(("ArgumentError", _))) => {
            return Ok(FixOutcome { content: None, path: None, error: Some(u.0.to_string()), metadata: Map::new() });
        }
        Err(u) => return Err(u.into()),
    };
    if !known {
        return Err(nil_rule());
    }
    let Some(elem) = find_at_path(&dom, path) else {
        return Ok(FixOutcome {
            content: None,
            path: None,
            error: Some(format!("Element not found for path: {path}")),
            metadata: Map::new(),
        });
    };
    let rescued = |dom: &Dom, message: String, metadata: Map<String, Value>| FixOutcome {
        content: if element_only {
            // `rule.issue_preview(element) rescue nil`
            issue_preview_opt(dom, rule_id, elem).ok().flatten()
        } else {
            Some(inner_html(dom, dom.body))
        },
        path: None,
        error: Some(message),
        metadata,
    };
    let message = |u: Unsupported| match u.rails_raises() {
        Some((_, m)) => Ok(m.to_string()),
        None => Err(Failure::Unsupported(u)),
    };
    let applied = match apply_rule_fix(&mut dom, rule_id, elem, value) {
        Ok(Ok(applied)) => applied,
        Ok(Err(fe)) => return Ok(rescued(&dom, fe.message, fe.metadata)),
        Err(u) => return Ok(rescued(&dom, message(u)?, Map::new())),
    };
    let error = match applied.changed {
        None => None,
        Some(ch) => match test_message(&dom, rule_id, ch) {
            Ok(m) => m,
            Err(u) => return Ok(rescued(&dom, message(u)?, Map::new())),
        },
    };
    let fixed_path = applied.changed.map(|c| dom.path(c));
    let content = if !element_only {
        Some(inner_html(&dom, dom.body))
    } else if let Some(p) = applied.content_preview {
        Some(p)
    } else {
        applied.changed.map(|c| to_html(&dom, c))
    };
    Ok(FixOutcome { content, path: fixed_path, error, metadata: applied.metadata })
}

/// Resolve `./div[2]/p/img` or `/html/body/...` to an element `Id`.
fn find_at_path(dom: &Dom, path: &str) -> Option<Id> {
    let trimmed = path.trim();
    let rest = if let Some(r) = trimmed.strip_prefix("/html/body") {
        r
    } else if let Some(r) = trimmed.strip_prefix('.') {
        r
    } else {
        return None;
    };
    let rest = rest.strip_prefix('/').unwrap_or(rest);
    if rest.is_empty() {
        return Some(dom.body);
    }
    let mut cur = dom.body;
    for step in rest.split('/') {
        if step.is_empty() {
            continue;
        }
        let (tag_spec, index) = match step.split_once('[') {
            Some((name, idx_part)) => {
                let n: usize = idx_part.strip_suffix(']')?.parse().ok()?;
                if n == 0 {
                    return None;
                }
                (name, n)
            }
            None => (step, 1),
        };
        let (want_prefix, want_name) = match tag_spec.split_once(':') {
            Some((p, n)) => (Some(p), n),
            None => (None, tag_spec),
        };
        let mut count = 0usize;
        let mut found = None;
        for &child in &dom.nodes[cur].children {
            if let Some(el) = dom.element(child) {
                if el.name == want_name && el.prefix == want_prefix {
                    count += 1;
                    if count == index {
                        found = Some(child);
                        break;
                    }
                }
            }
        }
        cur = found?;
    }
    Some(cur)
}

// --- HTML Serialization matching Nokogiri::HTML5 ---

fn escape_text(s: &str, out: &mut String) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\u{00A0}' => out.push_str("&nbsp;"),
            c => out.push(c),
        }
    }
}

fn escape_attr(s: &str, out: &mut String) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\u{00A0}' => out.push_str("&nbsp;"),
            c => out.push(c),
        }
    }
}

/// Elements whose text Nokogiri's HTML5 serializer writes unescaped.
const RAW_TEXT_PARENTS: &[&str] = &["style", "script", "xmp", "iframe", "noembed", "noframes", "plaintext", "noscript"];

/// The HTML fragment serialization algorithm, as `html_standard_serialize`
/// writes it; `highlight` gets the table-header preview outline.
fn write_node(dom: &Dom, id: Id, highlight: Option<Id>, out: &mut String) {
    match &dom.nodes[id].kind {
        Kind::Comment(c) => {
            out.push_str("<!--");
            out.push_str(c);
            out.push_str("-->");
        }
        Kind::Text(t) => {
            let raw = dom.nodes[id]
                .parent
                .and_then(|p| dom.element(p))
                .is_some_and(|p| p.prefix.is_none() && RAW_TEXT_PARENTS.contains(&p.name.as_str()));
            if raw {
                out.push_str(t);
            } else {
                escape_text(t, out);
            }
        }
        Kind::Element(el) => {
            let mut attrs = el.attrs.clone();
            if highlight == Some(id) {
                let outline = "outline: 3px solid #000000 !important; outline-offset: -3px !important;";
                if let Some((_, v)) = attrs.iter_mut().find(|(k, _)| k == "style") {
                    let existing = v.trim();
                    *v = if existing.is_empty() {
                        outline.to_string()
                    } else if existing.ends_with(';') {
                        format!("{existing} {outline}")
                    } else {
                        format!("{existing}; {outline}")
                    };
                } else {
                    attrs.push(("style".into(), outline.to_string()));
                }
            }
            out.push('<');
            out.push_str(&el.name);
            for (k, v) in &attrs {
                out.push(' ');
                out.push_str(k);
                out.push_str("=\"");
                escape_attr(v, out);
                out.push('"');
            }
            out.push('>');
            if el.prefix.is_none() && VOID_ELEMENTS.contains(&el.name.to_lowercase().as_str()) {
                return;
            }
            for &child in &dom.nodes[id].children {
                write_node(dom, child, highlight, out);
            }
            out.push_str("</");
            out.push_str(&el.name);
            out.push('>');
        }
    }
}

fn to_html(dom: &Dom, id: Id) -> String {
    let mut out = String::new();
    write_node(dom, id, None, &mut out);
    out
}

fn inner_html(dom: &Dom, id: Id) -> String {
    let mut out = String::new();
    for &child in &dom.nodes[id].children {
        write_node(dom, child, None, &mut out);
    }
    out
}

// --- DOM mutators ---

fn set_attr(dom: &mut Dom, id: Id, name: &str, value: String) {
    if let Kind::Element(el) = &mut dom.nodes[id].kind {
        if let Some((_, v)) = el.attrs.iter_mut().find(|(k, _)| k == name) {
            *v = value;
        } else {
            el.attrs.push((name.to_string(), value));
        }
    }
}

fn set_name(dom: &mut Dom, id: Id, name: &str) {
    if let Kind::Element(el) = &mut dom.nodes[id].kind {
        el.name = name.to_string();
    }
}

fn new_element(dom: &mut Dom, name: &str, attrs: Vec<(String, String)>) -> Id {
    let id = dom.nodes.len();
    dom.nodes.push(Node {
        kind: Kind::Element(Element {
            name: name.to_string(),
            prefix: None,
            attrs,
        }),
        parent: None,
        children: Vec::new(),
    });
    id
}

fn new_text(dom: &mut Dom, text: String) -> Id {
    let id = dom.nodes.len();
    dom.nodes.push(Node {
        kind: Kind::Text(text),
        parent: None,
        children: Vec::new(),
    });
    id
}

fn unlink(dom: &mut Dom, id: Id) {
    if let Some(parent) = dom.nodes[id].parent.take() {
        dom.nodes[parent].children.retain(|&c| c != id);
    }
}

fn append_child(dom: &mut Dom, parent: Id, child: Id) {
    unlink(dom, child);
    dom.nodes[child].parent = Some(parent);
    dom.nodes[parent].children.push(child);
}

fn insert_before(dom: &mut Dom, target: Id, new_node: Id) {
    unlink(dom, new_node);
    if let Some(parent) = dom.nodes[target].parent {
        if let Some(pos) = dom.nodes[parent].children.iter().position(|&c| c == target) {
            dom.nodes[new_node].parent = Some(parent);
            dom.nodes[parent].children.insert(pos, new_node);
        }
    }
}

fn first_element_child(dom: &Dom, id: Id) -> Option<Id> {
    dom.nodes[id]
        .children
        .iter()
        .copied()
        .find(|&c| dom.element(c).is_some())
}

fn ancestor_by_tag(dom: &Dom, id: Id, tag: &str) -> Option<Id> {
    let mut cur = dom.nodes[id].parent;
    while let Some(p) = cur {
        if dom.element(p).is_some_and(|e| e.name.eq_ignore_ascii_case(tag)) {
            return Some(p);
        }
        cur = dom.nodes[p].parent;
    }
    None
}

// --- Rule issue_preview & issue_metadata ---

fn adjust_img_style(dom: &Dom, elem: Id) -> Result<String, Unsupported> {
    let Kind::Element(el) = &dom.nodes[elem].kind else {
        return Ok(to_html(dom, elem));
    };
    let mut attrs = el.attrs.clone();
    let style_val = "max-width: 100%; max-height: 100%; object-fit: contain;".to_string();
    if let Some((_, v)) = attrs.iter_mut().find(|(k, _)| k == "style") {
        *v = style_val;
    } else {
        attrs.push(("style".into(), style_val));
    }
    let mut img_html = String::from("<img");
    for (k, v) in &attrs {
        img_html.push(' ');
        img_html.push_str(k);
        img_html.push_str("=\"");
        escape_attr(v, &mut img_html);
        img_html.push('"');
    }
    img_html.push('>');
    Ok(format!(
        "<div style=\"display: flex; justify-content: center; align-items: center; width: 100%; height: 100%;\">{img_html}</div>"
    ))
}

fn issue_preview_opt(dom: &Dom, rule_id: &str, elem: Id) -> Result<Option<String>, Unsupported> {
    Ok(match rule_id {
        "img-alt" | "img-alt-filename" | "img-alt-length" => {
            if dom.tag_name(elem) != "img" {
                None
            } else {
                Some(adjust_img_style(dom, elem)?)
            }
        }
        "adjacent-links" => {
            let Some(next_elem) = adjacent_link(dom, elem) else {
                return Ok(None);
            };
            let mut html = to_html(dom, elem);
            for node in collect_intermediate_nodes(dom, elem, next_elem) {
                html.push_str(&to_html(dom, node));
            }
            html.push_str(&to_html(dom, next_elem));
            Some(html)
        }
        "list-structure" => {
            let mut html = String::new();
            for item in collect_list_sequence(dom, elem) {
                html.push_str(&to_html(dom, item));
            }
            Some(html)
        }
        "table-header-scope" => {
            let Some(table) = ancestor_by_tag(dom, elem, "table") else {
                return Ok(Some(to_html(dom, elem)));
            };
            Some(table_html_with_th_highlight(dom, table, elem))
        }
        _ => Some(to_html(dom, elem)),
    })
}

fn issue_preview(dom: &Dom, rule_id: &str, elem: Id) -> Result<String, Unsupported> {
    match issue_preview_opt(dom, rule_id, elem)? {
        Some(html) => Ok(html),
        None => Ok(to_html(dom, elem)),
    }
}

fn issue_metadata(dom: &Dom, rule_id: &str, elem: Id) -> Result<Map<String, Value>, Failure> {
    let mut m = Map::new();
    if matches!(rule_id, "small-text-contrast" | "large-text-contrast") {
        let style = dom.attr(elem, "style").unwrap_or("");
        if let Some(message) = css::parse_error(style) {
            return Err(Failure::Raised("ArgumentError", message));
        }
        let fg = css::color(style, "color")?.unwrap_or_else(|| "#000000".into());
        let bg = css::background_color(style)?;
        m.insert("foreground".into(), json!(fg));
        m.insert("background".into(), json!(bg));
    }
    Ok(m)
}

fn table_html_with_th_highlight(dom: &Dom, table: Id, target_th: Id) -> String {
    let mut out = String::new();
    write_node(dom, table, Some(target_th), &mut out);
    out
}

// --- Rule fix! implementations ---

struct FixApplied {
    changed: Option<Id>,
    content_preview: Option<String>,
    metadata: Map<String, Value>,
}

struct FixError {
    message: String,
    metadata: Map<String, Value>,
}

impl FixError {
    fn msg(s: impl Into<String>) -> Self {
        FixError { message: s.into(), metadata: Map::new() }
    }
}

fn apply_rule_fix(
    dom: &mut Dom,
    rule_id: &str,
    elem: Id,
    value: Option<&str>,
) -> Result<Result<FixApplied, FixError>, Unsupported> {
    Ok(match rule_id {
        "img-alt" | "img-alt-filename" | "img-alt-length" => fix_img_alt(dom, elem, value)?,
        "headings-start-at-h2" => fix_headings_start_at_h2(dom, elem, value),
        "headings-sequence" => fix_headings_sequence(dom, elem, value)?,
        "paragraphs-for-headings" => fix_paragraphs_for_headings(dom, elem, value),
        "table-caption" => fix_table_caption(dom, elem, value),
        "table-header" => fix_table_header(dom, elem, value),
        "table-header-scope" => fix_table_header_scope(dom, elem, value)?,
        "adjacent-links" => fix_adjacent_links(dom, elem, value)?,
        "list-structure" => fix_list_structure(dom, elem, value)?,
        "small-text-contrast" => fix_contrast(dom, elem, value, 4.5)?,
        "large-text-contrast" => fix_contrast(dom, elem, value, 3.0)?,
        _ => return Err(Unsupported("unknown-rule")),
    })
}

fn fix_img_alt(dom: &mut Dom, elem: Id, value: Option<&str>) -> Result<Result<FixApplied, FixError>, Unsupported> {
    let Some(val) = value else {
        set_attr(dom, elem, "role", "presentation".into());
        set_attr(dom, elem, "alt", String::new());
        return Ok(Ok(FixApplied {
            changed: Some(elem),
            content_preview: Some(adjust_img_style(dom, elem)?),
            metadata: Map::new(),
        }));
    };
    if ruby_strip(val).is_empty() {
        return Ok(Err(FixError::msg("Alt text is required.")));
    }
    if rules::IMAGE_FILENAME.is_match(val) {
        return Ok(Err(FixError::msg("Alt text can not be a filename.")));
    }
    if val.chars().count() > rules::IMG_ALT_MAX_LENGTH {
        return Ok(Err(FixError::msg(format!(
            "Keep alt text under {} characters.",
            rules::IMG_ALT_MAX_LENGTH
        ))));
    }
    set_attr(dom, elem, "alt", val.to_string());
    Ok(Ok(FixApplied {
        changed: Some(elem),
        content_preview: Some(adjust_img_style(dom, elem)?),
        metadata: Map::new(),
    }))
}

fn fix_headings_start_at_h2(dom: &mut Dom, elem: Id, value: Option<&str>) -> Result<FixApplied, FixError> {
    match value {
        Some("Change heading level to Heading 2") => set_name(dom, elem, "h2"),
        Some("Turn into a paragraph") => set_name(dom, elem, "p"),
        _ => return Err(FixError::msg(format!("Invalid value for form: {}", value.unwrap_or("")))),
    }
    Ok(FixApplied { changed: Some(elem), content_preview: None, metadata: Map::new() })
}

fn fix_headings_sequence(dom: &mut Dom, elem: Id, value: Option<&str>) -> Result<Result<FixApplied, FixError>, Unsupported> {
    match value {
        Some("Fix heading level") => {
            let prior = rules::prior_heading(dom, elem)?;
            let h_idx: u8 = prior
                .and_then(|p| dom.tag_name(p).get(1..)?.parse().ok())
                .unwrap_or(0);
            set_name(dom, elem, &format!("h{}", h_idx + 1));
        }
        Some("Turn into a paragraph") => set_name(dom, elem, "p"),
        _ => {}
    }
    Ok(Ok(FixApplied { changed: Some(elem), content_preview: None, metadata: Map::new() }))
}

fn fix_paragraphs_for_headings(dom: &mut Dom, elem: Id, value: Option<&str>) -> Result<FixApplied, FixError> {
    if value != Some("true") {
        return Ok(FixApplied { changed: None, content_preview: None, metadata: Map::new() });
    }
    set_name(dom, elem, "p");
    Ok(FixApplied { changed: Some(elem), content_preview: None, metadata: Map::new() })
}

fn fix_table_caption(dom: &mut Dom, elem: Id, value: Option<&str>) -> Result<FixApplied, FixError> {
    let Some(val) = value.filter(|v| !ruby_blank(v)) else {
        return Err(FixError::msg("Caption cannot be empty."));
    };
    let caption = dom
        .descendants(elem)
        .into_iter()
        .find(|&d| dom.element(d).is_some_and(|e| e.name == "caption"));
    let cap_id = match caption {
        Some(c) => {
            let old_children = std::mem::take(&mut dom.nodes[c].children);
            for ch in old_children {
                dom.nodes[ch].parent = None;
            }
            c
        }
        None => {
            let c = new_element(dom, "caption", Vec::new());
            if let Some(first) = first_element_child(dom, elem) {
                insert_before(dom, first, c);
            } else {
                append_child(dom, elem, c);
            }
            c
        }
    };
    let txt = new_text(dom, val.to_string());
    append_child(dom, cap_id, txt);
    Ok(FixApplied { changed: Some(elem), content_preview: None, metadata: Map::new() })
}

fn fix_table_header(dom: &mut Dom, elem: Id, value: Option<&str>) -> Result<FixApplied, FixError> {
    let all_th: Vec<Id> = dom
        .descendants(elem)
        .into_iter()
        .filter(|&d| dom.element(d).is_some_and(|e| e.name == "th"))
        .collect();
    for th in all_th {
        set_name(dom, th, "td");
    }
    if matches!(value, Some("The top row") | Some("Both")) {
        if let Some(first_row) = dom
            .descendants(elem)
            .into_iter()
            .find(|&d| dom.element(d).is_some_and(|e| e.name == "tr"))
        {
            let tds: Vec<Id> = dom
                .descendants(first_row)
                .into_iter()
                .filter(|&d| dom.element(d).is_some_and(|e| e.name == "td"))
                .collect();
            for td in tds {
                set_name(dom, td, "th");
                set_attr(dom, td, "scope", "col".into());
            }
        }
    }
    if matches!(value, Some("The first column") | Some("Both")) {
        let rows: Vec<Id> = dom
            .descendants(elem)
            .into_iter()
            .filter(|&d| dom.element(d).is_some_and(|e| e.name == "tr"))
            .collect();
        for row in rows {
            if let Some(first_td) = dom
                .descendants(row)
                .into_iter()
                .find(|&d| dom.element(d).is_some_and(|e| e.name == "td"))
            {
                set_name(dom, first_td, "th");
                set_attr(dom, first_td, "scope", "row".into());
            }
        }
    }
    Ok(FixApplied { changed: Some(elem), content_preview: None, metadata: Map::new() })
}

fn fix_table_header_scope(
    dom: &mut Dom,
    elem: Id,
    value: Option<&str>,
) -> Result<Result<FixApplied, FixError>, Unsupported> {
    const VALID: &[&str] = &["row", "col", "rowgroup", "colgroup"];
    let mapped = match value {
        Some("The column it's in") => Some("col"),
        Some("The row it's in") => Some("row"),
        Some("The column group") => Some("colgroup"),
        Some("The row group") => Some("rowgroup"),
        _ => None,
    };
    if let Some(scope) = mapped {
        if dom.attr(elem, "scope") == Some(scope) {
            return Ok(Ok(FixApplied { changed: None, content_preview: None, metadata: Map::new() }));
        }
        set_attr(dom, elem, "scope", scope.to_string());
    } else if !value.is_some_and(|v| VALID.contains(&v)) {
        return Ok(Err(FixError::msg(
            "Invalid scope value. Valid options are: row, col, rowgroup, colgroup.",
        )));
    }
    let preview = match ancestor_by_tag(dom, elem, "table") {
        Some(table) => to_html(dom, table),
        None => to_html(dom, elem),
    };
    Ok(Ok(FixApplied {
        changed: Some(elem),
        content_preview: Some(preview),
        metadata: Map::new(),
    }))
}

fn adjacent_link(dom: &Dom, elem: Id) -> Option<Id> {
    if dom.tag_name(elem) != "a" {
        return None;
    }
    let next = dom.next_element_sibling(elem)?;
    if dom.tag_name(next) == "a" && dom.attr(elem, "href") == dom.attr(next, "href") {
        Some(next)
    } else {
        None
    }
}

fn collect_intermediate_nodes(dom: &Dom, elem: Id, next_elem: Id) -> Vec<Id> {
    let Some(parent) = dom.nodes[elem].parent else { return Vec::new() };
    let sibs = &dom.nodes[parent].children;
    let Some(start) = sibs.iter().position(|&c| c == elem) else { return Vec::new() };
    let mut out = Vec::new();
    for &c in &sibs[start + 1..] {
        if c == next_elem {
            break;
        }
        out.push(c);
    }
    out
}

fn only_child(dom: &Dom, parent: Id) -> Option<Id> {
    let child = first_element_child(dom, parent)?;
    let non_ws = dom.nodes[parent]
        .children
        .iter()
        .filter(|&&n| match &dom.nodes[n].kind {
            Kind::Text(t) => t.chars().any(|c| !c.is_whitespace()),
            _ => true,
        })
        .count();
    if non_ws > 1 { None } else { Some(child) }
}

fn single_child_image(dom: &Dom, link: Id) -> Option<Id> {
    let mut cur = link;
    while let Some(child) = only_child(dom, cur) {
        if dom.tag_name(child) == "img" {
            return Some(child);
        }
        cur = child;
    }
    None
}

fn normalize_text(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn fix_adjacent_links(
    dom: &mut Dom,
    elem: Id,
    value: Option<&str>,
) -> Result<Result<FixApplied, FixError>, Unsupported> {
    let Some(next_elem) = adjacent_link(dom, elem) else {
        return Ok(Ok(FixApplied { changed: None, content_preview: None, metadata: Map::new() }));
    };
    if value != Some("true") && dom.tag_name(elem) != "a" {
        return Ok(Ok(FixApplied { changed: None, content_preview: None, metadata: Map::new() }));
    }
    let left_img = single_child_image(dom, elem);
    let right_img = single_child_image(dom, next_elem);
    if let (Some(li), None) = (left_img, right_img) {
        if let Some(alt) = dom.attr(li, "alt") {
            if normalize_text(alt) == normalize_text(&dom.text(next_elem)) {
                set_attr(dom, li, "alt", String::new());
            }
        }
    } else if let (None, Some(ri)) = (left_img, right_img) {
        if let Some(alt) = dom.attr(ri, "alt") {
            if normalize_text(alt) == normalize_text(&dom.text(elem)) {
                set_attr(dom, ri, "alt", String::new());
            }
        }
    }
    // Append " " + next_elem's children into elem, remove next_elem
    let space = new_text(dom, " ".into());
    append_child(dom, elem, space);
    let moved_children = dom.nodes[next_elem].children.clone();
    for ch in moved_children {
        append_child(dom, elem, ch);
    }
    unlink(dom, next_elem);
    let mut html = to_html(dom, elem);
    if let Some(parent) = dom.nodes[elem].parent {
        if let Some(pos) = dom.nodes[parent].children.iter().position(|&c| c == elem) {
            if let Some(&next_sib) = dom.nodes[parent].children.get(pos + 1) {
                html.push_str(&to_html(dom, next_sib));
            }
        }
    }
    Ok(Ok(FixApplied {
        changed: Some(elem),
        content_preview: Some(html),
        metadata: Map::new(),
    }))
}

fn collect_list_sequence(dom: &Dom, elem: Id) -> Vec<Id> {
    let target_type = rules::list_type(dom, elem);
    let mut first = elem;
    while let Some(prev) = dom.previous_element_sibling(first) {
        if !rules::is_list(dom, prev) || rules::list_type(dom, prev) != target_type {
            break;
        }
        first = prev;
    }
    let mut seq = Vec::new();
    let mut cur = Some(first);
    while let Some(c) = cur {
        if !rules::is_list(dom, c) || rules::list_type(dom, c) != target_type {
            break;
        }
        seq.push(c);
        cur = dom.next_element_sibling(c);
    }
    seq
}

fn strip_list_marker_from_node(dom: &mut Dom, id: Id) {
    match &mut dom.nodes[id].kind {
        Kind::Text(t) => {
            *t = rules::LIST_LIKE.replace(t, "").into_owned();
        }
        Kind::Element(_) => {
            let kids = dom.nodes[id].children.clone();
            for k in kids {
                strip_list_marker_from_node(dom, k);
            }
        }
        Kind::Comment(_) => {}
    }
}

fn fix_list_structure(
    dom: &mut Dom,
    elem: Id,
    value: Option<&str>,
) -> Result<Result<FixApplied, FixError>, Unsupported> {
    if !rules::is_list(dom, elem) || value != Some("true") {
        return Ok(Ok(FixApplied { changed: None, content_preview: None, metadata: Map::new() }));
    }
    let (is_ordered, marker_type) = rules::list_type(dom, elem);
    let start_value = {
        let text = dom.text(elem);
        rules::LIST_LIKE
            .captures(&text)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string())
    };
    let list_elems = collect_list_sequence(dom, elem);
    if list_elems.is_empty() {
        return Ok(Ok(FixApplied { changed: None, content_preview: None, metadata: Map::new() }));
    }
    let mut attrs = Vec::new();
    if is_ordered {
        if let Some(mt) = marker_type {
            attrs.push(("type".into(), mt.to_string()));
            if mt == "1" {
                if let Some(sv) = &start_value {
                    if sv.parse::<i64>().unwrap_or(0) > 1 {
                        attrs.push(("start".into(), sv.clone()));
                    }
                }
            }
        }
    }
    let container = new_element(dom, if is_ordered { "ol" } else { "ul" }, attrs);
    for &le in &list_elems {
        let has_br = dom.nodes[le]
            .children
            .iter()
            .any(|&c| dom.element(c).is_some_and(|e| e.name.eq_ignore_ascii_case("br")));
        if has_br {
            // Split children on <br> into separate <li> items
            let kids = dom.nodes[le].children.clone();
            let mut groups: Vec<Vec<Id>> = vec![vec![]];
            for k in kids {
                if dom.element(k).is_some_and(|e| e.name.eq_ignore_ascii_case("br")) {
                    groups.push(vec![]);
                } else {
                    groups.last_mut().unwrap().push(k);
                }
            }
            for grp in groups {
                let non_empty = grp.iter().any(|&n| match &dom.nodes[n].kind {
                    Kind::Text(t) => !t.trim().is_empty(),
                    Kind::Element(_) => true,
                    Kind::Comment(_) => false,
                });
                if !non_empty {
                    continue;
                }
                let li = new_element(dom, "li", Vec::new());
                for (idx, n) in grp.into_iter().enumerate() {
                    if idx == 0 {
                        if let Kind::Text(t) = &mut dom.nodes[n].kind {
                            *t = t.trim_start().to_string();
                        }
                    }
                    append_child(dom, li, n);
                }
                if let Some(&last_child) = dom.nodes[li].children.last() {
                    if let Kind::Text(t) = &mut dom.nodes[last_child].kind {
                        *t = t.trim_end().to_string();
                    }
                }
                append_child(dom, container, li);
                strip_list_marker_from_node(dom, li);
            }
        } else {
            let li = new_element(dom, "li", Vec::new());
            let kids = dom.nodes[le].children.clone();
            for k in kids {
                append_child(dom, li, k);
            }
            append_child(dom, container, li);
            strip_list_marker_from_node(dom, li);
        }
    }
    insert_before(dom, list_elems[0], container);
    for le in list_elems {
        unlink(dom, le);
    }
    Ok(Ok(FixApplied {
        changed: Some(container),
        content_preview: None,
        metadata: Map::new(),
    }))
}

fn fix_contrast(
    dom: &mut Dom,
    elem: Id,
    value: Option<&str>,
    threshold: f64,
) -> Result<Result<FixApplied, FixError>, Unsupported> {
    let old_style = dom.attr(elem, "style").unwrap_or("").to_string();
    // `style_str.split(";").to_h { |s| s.strip.split(":") }`
    let mut pairs: Vec<(String, String)> = Vec::new();
    for (i, seg) in css::ruby_split(&old_style, ';').into_iter().enumerate() {
        let parts = css::ruby_split(crate::ruby_strip(seg), ':');
        let [k, v] = parts[..] else {
            let msg = format!("wrong array length at {i} (expected 2, was {})", parts.len());
            return Ok(Err(FixError::msg(msg)));
        };
        match pairs.iter_mut().find(|(ek, _)| ek == k) {
            Some(slot) => slot.1 = v.to_string(),
            None => pairs.push((k.to_string(), v.to_string())),
        }
    }
    // `styles["color"] = nil`, then `v.strip`
    let Some(val) = value else {
        return Ok(Err(FixError::msg("undefined method 'strip' for nil")));
    };
    if let Some(slot) = pairs.iter_mut().find(|(k, _)| k == "color") {
        slot.1 = val.to_string();
    } else {
        pairs.push(("color".into(), val.to_string()));
    }
    let new_style = pairs
        .iter()
        .map(|(k, v)| format!("{}: {}", crate::ruby_strip(k), crate::ruby_strip(v)))
        .collect::<Vec<_>>()
        .join("; ")
        + ";";
    set_attr(dom, elem, "style", new_style.clone());
    if let Some(m) = css::parse_error(&new_style).or_else(|| css::parse_error(&old_style)) {
        return Ok(Err(FixError::msg(m)));
    }
    let fg = css::color(&new_style, "color")?.unwrap_or_else(|| "#000000".into());
    let bg = css::background_color(&old_style)?.unwrap_or_default();
    let mut meta = Map::new();
    meta.insert("foreground".into(), json!(fg));
    meta.insert("background".into(), json!(bg));
    let ratio = match css::contrast_ratio(&fg, &bg) {
        Ok(r) => r,
        Err(_) => {
            let msg = if fg.is_empty() || bg.is_empty() {
                "color_missing"
            } else {
                "invalid_color_format"
            };
            return Ok(Err(FixError { message: msg.into(), metadata: meta }));
        }
    };
    if ratio < threshold {
        let rounded = (ratio * 100.0).round() / 100.0;
        let msg = if rounded.fract() == 0.0 {
            format!("Insufficient contrast ratio ({rounded:.1})")
        } else {
            format!("Insufficient contrast ratio ({rounded})")
        };
        return Ok(Err(FixError { message: msg, metadata: meta }));
    }
    Ok(Ok(FixApplied {
        changed: Some(elem),
        content_preview: None,
        metadata: meta,
    }))
}

fn test_message(dom: &Dom, rule_id: &str, elem: Id) -> Result<Option<String>, Unsupported> {
    let Some(rule) = rules::REGISTRY.iter().find(|r| r.id == rule_id) else {
        return Err(Unsupported("unknown-rule"));
    };
    if !(rule.test)(dom, elem)? {
        return Ok(None);
    }
    Ok(Some(match rule_id {
        "adjacent-links" => "Adjacent links contain the same URL.".into(),
        "headings-sequence" => "Headings are not in sequence.".into(),
        "headings-start-at-h2" => "Document shall not contain a H1 element.".into(),
        "img-alt-filename" => "Alt text can not be a filename.".into(),
        "img-alt-length" => format!("Keep alt text under {} characters.", rules::IMG_ALT_MAX_LENGTH),
        "img-alt" => "Alt text should be present for the image.".into(),
        "large-text-contrast" => "Contrast ratio for large text is smaller than threshold 3.0.".into(),
        "list-structure" => "Lists shall be formatted as lists.".into(),
        "paragraphs-for-headings" => "Heading shall be shorter than 120.".into(),
        "small-text-contrast" => "Contrast ratio for small text is smaller than threshold 4.5.".into(),
        "table-caption" => "Table caption should be present.".into(),
        "table-header" => "Table shall have a header.".into(),
        "table-header-scope" => "Table header shall have a valid scope associated with it.".into(),
        _ => return Err(Unsupported("unknown-rule")),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixes_h1_to_h2_and_p() {
        let out = run_fix("<h1>Hello</h1>", "headings-start-at-h2", "./h1", Some("Change heading level to Heading 2"), false).unwrap();
        assert_eq!(out.error, None);
        assert_eq!(out.content.as_deref(), Some("<h2>Hello</h2>"));
        assert_eq!(out.path.as_deref(), Some("./h2"));
    }

    #[test]
    fn fixes_img_alt_and_decorative() {
        let out = run_fix("<img src=\"/x.png\">", "img-alt", "./img", Some("A cat"), true).unwrap();
        assert_eq!(out.error, None);
        assert!(out.content.as_deref().unwrap().contains("alt=\"A cat\""));
        let deco = run_fix("<img src=\"/x.png\">", "img-alt", "./img", None, false).unwrap();
        assert_eq!(deco.error, None);
        assert_eq!(deco.content.as_deref(), Some("<img src=\"/x.png\" role=\"presentation\" alt=\"\">"));
    }

    #[test]
    fn fixes_contrast_and_rejects_low() {
        let html = "<p style=\"color: #aaaaaa; background-color: #ffffff;\">Hello world</p>";
        let bad = run_fix(html, "small-text-contrast", "./p", Some("#bbbbbb"), true).unwrap();
        assert!(bad.error.as_deref().unwrap().starts_with("Insufficient contrast ratio"));
        assert_eq!(bad.metadata.get("foreground"), Some(&json!("#BBBBBB")));
        let ok = run_fix(html, "small-text-contrast", "./p", Some("#000000"), false).unwrap();
        assert_eq!(ok.error, None);
        assert_eq!(ok.metadata.get("foreground"), Some(&json!("#000000")));
    }

    #[test]
    fn fixes_table_caption_and_headers() {
        let html = "<table><tr><td>A</td><td>B</td></tr><tr><td>1</td><td>2</td></tr></table>";
        let cap = run_fix(html, "table-caption", "./table", Some("Scores"), false).unwrap();
        assert_eq!(cap.error, None);
        assert!(cap.content.as_deref().unwrap().starts_with("<table><caption>Scores</caption>"));
        let hdr = run_fix(html, "table-header", "./table", Some("The top row"), false).unwrap();
        assert_eq!(hdr.error, None);
        assert!(hdr.content.as_deref().unwrap().contains("<th scope=\"col\">A</th>"));
    }

    #[test]
    fn fixes_adjacent_links_and_lists() {
        let links = "<a href=\"/x\">One</a><a href=\"/x\">Two</a>";
        let merged = run_fix(links, "adjacent-links", "./a[1]", Some("true"), false).unwrap();
        assert_eq!(merged.error, None);
        assert_eq!(merged.content.as_deref(), Some("<a href=\"/x\">One Two</a>"));

        let list = "<p>- First</p><p>- Second</p>";
        let fixed = run_fix(list, "list-structure", "./p[1]", Some("true"), false).unwrap();
        assert_eq!(fixed.error, None);
        assert_eq!(fixed.content.as_deref(), Some("<ul><li>First</li><li>Second</li></ul>"));
    }
}
