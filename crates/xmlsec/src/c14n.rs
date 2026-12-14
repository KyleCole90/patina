//! Canonical XML 1.0 and Exclusive XML Canonicalization 1.0 over a
//! `roxmltree` document, for the node sets XML-DSig produces: a subtree
//! (or the whole document), minus one excluded subtree (the enveloped
//! signature), with or without comments.

use std::collections::BTreeMap;

use roxmltree::{Node, NodeType};

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Method {
    /// `http://www.w3.org/TR/2001/REC-xml-c14n-20010315`
    Inclusive,
    /// `http://www.w3.org/2001/10/xml-exc-c14n#`, with the
    /// `InclusiveNamespaces PrefixList` (`#default` for the default namespace)
    Exclusive(Vec<String>),
}

/// The node set to canonicalize.
pub struct NodeSet<'a, 'input> {
    /// An element, or the document root for the whole document.
    pub apex: Node<'a, 'input>,
    /// A subtree left out (the enveloped `Signature`).
    pub exclude: Option<Node<'a, 'input>>,
    pub comments: bool,
}

/// The qualified name of an element as written in the source.
pub fn element_qname<'i>(node: Node<'_, 'i>) -> &'i str {
    let text = node.document().input_text();
    let start = node.range().start + 1;
    let rest = &text[start..];
    let end = rest
        .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
        .unwrap_or(rest.len());
    &rest[..end]
}

/// The prefix of an element as written (`None` for an unprefixed name).
pub fn element_prefix<'i>(node: Node<'_, 'i>) -> Option<&'i str> {
    element_qname(node).split_once(':').map(|(p, _)| p)
}

fn attr_qname<'i>(node: Node<'_, 'i>, a: &roxmltree::Attribute<'_, 'i>) -> &'i str {
    &node.document().input_text()[a.range_qname()]
}

/// The in-scope namespaces of an element: prefix (`""` for the default) to URI.
pub fn in_scope(node: Node) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    for ns in node.namespaces() {
        let p = ns.name().unwrap_or("");
        // `xmlns=""` undeclares the default namespace
        if p == "xml" || ns.uri().is_empty() {
            continue;
        }
        m.insert(p.to_string(), ns.uri().to_string());
    }
    m
}

pub fn canonicalize(set: &NodeSet, method: &Method) -> Vec<u8> {
    let mut out = String::new();
    let excluded = |n: Node| set.exclude.is_some_and(|x| n == x || n.ancestors().any(|a| a == x));
    if set.apex.node_type() == NodeType::Root {
        let mut seen_root = false;
        for child in set.apex.children() {
            if excluded(child) {
                continue;
            }
            match child.node_type() {
                NodeType::Element => {
                    seen_root = true;
                    let mut c = Ctx { out: &mut out, set, method, excluded: &excluded };
                    c.element(child, &BTreeMap::new(), true);
                }
                NodeType::PI | NodeType::Comment => {
                    if child.node_type() == NodeType::Comment && !set.comments {
                        continue;
                    }
                    if seen_root {
                        out.push('\n');
                    }
                    let mut c = Ctx { out: &mut out, set, method, excluded: &excluded };
                    c.leaf(child);
                    if !seen_root {
                        out.push('\n');
                    }
                }
                _ => {}
            }
        }
    } else if !excluded(set.apex) {
        let mut c = Ctx { out: &mut out, set, method, excluded: &excluded };
        c.element(set.apex, &BTreeMap::new(), true);
    }
    out.into_bytes()
}

struct Ctx<'o, 's, 'a, 'i, F: Fn(Node) -> bool> {
    out: &'o mut String,
    set: &'s NodeSet<'a, 'i>,
    method: &'s Method,
    excluded: &'s F,
}

impl<F: Fn(Node) -> bool> Ctx<'_, '_, '_, '_, F> {
    fn leaf(&mut self, n: Node) {
        match n.node_type() {
            NodeType::Comment => {
                self.out.push_str("<!--");
                self.out.push_str(n.text().unwrap_or(""));
                self.out.push_str("-->");
            }
            NodeType::PI => {
                let pi = n.pi().expect("pi");
                self.out.push_str("<?");
                self.out.push_str(pi.target);
                if let Some(v) = pi.value.filter(|v| !v.is_empty()) {
                    self.out.push(' ');
                    self.out.push_str(v);
                }
                self.out.push_str("?>");
            }
            NodeType::Text => escape_text(self.out, n.text().unwrap_or("")),
            _ => {}
        }
    }

    /// `rendered`: the namespace declarations in effect in the output
    /// (what the nearest output ancestor rendered, or its whole context).
    fn element(&mut self, n: Node, rendered: &BTreeMap<String, String>, apex: bool) {
        let scope = in_scope(n);
        let mut decls: BTreeMap<String, String> = BTreeMap::new();
        match self.method {
            Method::Inclusive => {
                for (p, u) in &scope {
                    if rendered.get(p) != Some(u) {
                        decls.insert(p.clone(), u.clone());
                    }
                }
                // an empty default namespace undeclares a rendered one
                if !scope.contains_key("") && rendered.get("").is_some_and(|u| !u.is_empty()) {
                    decls.insert(String::new(), String::new());
                }
            }
            Method::Exclusive(list) => {
                let mut needed: Vec<String> = Vec::new();
                needed.push(element_prefix(n).unwrap_or("").to_string());
                for a in n.attributes() {
                    let q = attr_qname(n, &a);
                    if let Some((p, _)) = q.split_once(':') {
                        if p != "xml" && p != "xmlns" {
                            needed.push(p.to_string());
                        }
                    }
                }
                for p in list {
                    let p = if p == "#default" { "" } else { p.as_str() };
                    if p.is_empty() || scope.contains_key(p) {
                        needed.push(p.to_string());
                    }
                }
                for p in needed {
                    match scope.get(&p) {
                        Some(u) => {
                            if rendered.get(&p) != Some(u) {
                                decls.insert(p, u.clone());
                            }
                        }
                        None if p.is_empty() => {
                            if rendered.get("").is_some_and(|u| !u.is_empty()) {
                                decls.insert(String::new(), String::new());
                            }
                        }
                        None => {}
                    }
                }
            }
        }

        self.out.push('<');
        let qname = element_qname(n);
        self.out.push_str(qname);
        for (p, u) in &decls {
            if p.is_empty() {
                self.out.push_str(" xmlns=\"");
            } else {
                self.out.push_str(" xmlns:");
                self.out.push_str(p);
                self.out.push_str("=\"");
            }
            escape_attr(self.out, u);
            self.out.push('"');
        }

        // attributes sorted by (namespace URI, local name); unqualified first
        let mut attrs: Vec<(String, String, String, String)> = n
            .attributes()
            .map(|a| {
                (
                    a.namespace().unwrap_or("").to_string(),
                    a.name().to_string(),
                    attr_qname(n, &a).to_string(),
                    a.value().to_string(),
                )
            })
            .collect();
        if apex && *self.method == Method::Inclusive {
            // C14N 1.0: the apex inherits the xml:* attributes of its
            // ancestors that it doesn't set itself
            for anc in n.ancestors().skip(1).filter(|a| a.is_element()) {
                for a in anc.attributes() {
                    if a.namespace() == Some(XML_NS) && !attrs.iter().any(|x| x.0 == XML_NS && x.1 == a.name()) {
                        attrs.push((XML_NS.into(), a.name().into(), format!("xml:{}", a.name()), a.value().into()));
                    }
                }
            }
        }
        attrs.sort_by(|a, b| (a.0.as_str(), a.1.as_str()).cmp(&(b.0.as_str(), b.1.as_str())));
        for (_, _, q, v) in &attrs {
            self.out.push(' ');
            self.out.push_str(q);
            self.out.push_str("=\"");
            escape_attr(self.out, v);
            self.out.push('"');
        }
        self.out.push('>');

        let mut child_ctx = rendered.clone();
        for (p, u) in decls {
            child_ctx.insert(p, u);
        }
        if *self.method == Method::Inclusive {
            // every in-scope namespace node of a rendered element is in the output context
            for (p, u) in &scope {
                child_ctx.insert(p.clone(), u.clone());
            }
        }
        for c in n.children() {
            if (self.excluded)(c) {
                continue;
            }
            match c.node_type() {
                NodeType::Element => self.element(c, &child_ctx, false),
                NodeType::Comment if !self.set.comments => {}
                _ => self.leaf(c),
            }
        }
        self.out.push_str("</");
        self.out.push_str(qname);
        self.out.push('>');
    }
}

fn escape_text(out: &mut String, s: &str) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push_str("&#xD;"),
            _ => out.push(ch),
        }
    }
}

fn escape_attr(out: &mut String, s: &str) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '"' => out.push_str("&quot;"),
            '\t' => out.push_str("&#x9;"),
            '\n' => out.push_str("&#xA;"),
            '\r' => out.push_str("&#xD;"),
            _ => out.push(ch),
        }
    }
}
