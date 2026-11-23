//! The parsed body as Nokogiri sees it: an arena of element, text and
//! comment nodes, with template contents spliced in as children the way
//! gumbo builds them.

use html5ever::tendril::TendrilSink;
use markup5ever_rcdom::{Handle, NodeData, RcDom};

use crate::Unsupported;

pub(crate) type Id = usize;

/// gumbo's `max_attributes` default; past it Nokogiri raises and Ruby
/// returns no issues.
const MAX_ATTRIBUTES: usize = 400;
/// Keeps Ruby's recursive walks and gumbo's `max_tree_depth` far away.
const MAX_DEPTH: usize = 1000;

pub(crate) enum Kind {
    Element(Element),
    Text(String),
    Comment,
}

pub(crate) struct Element {
    /// Nokogiri `name`: the local name, case as the parser adjusted it.
    pub name: String,
    /// libxml path prefix: `svg` or `math` for foreign elements.
    pub prefix: Option<&'static str>,
    /// Local name and value, in source order.
    pub attrs: Vec<(String, String)>,
}

pub(crate) struct Node {
    pub kind: Kind,
    pub parent: Option<Id>,
    pub children: Vec<Id>,
}

pub(crate) struct Dom {
    pub(crate) nodes: Vec<Node>,
    pub body: Id,
}

/// Foreign elements whose local names a rule matches on. Whether
/// Nokogiri's CSS lookups see them is unported.
const FOREIGN_RULE_NAMES: &[&str] = &[
    "a", "img", "table", "th", "caption", "p", "h1", "h2", "h3", "h4", "h5", "h6",
];

impl Dom {
    pub(crate) fn parse(html: &str) -> Result<Dom, Unsupported> {
        let rc = html5ever::parse_document(RcDom::default(), Default::default()).one(html);
        let html_el = child_element(&rc.document, "html").ok_or(Unsupported("no-html-element"))?;
        let body = child_element(&html_el, "body").ok_or(Unsupported("no-body-element"))?;
        let mut dom = Dom {
            nodes: Vec::new(),
            body: 0,
        };
        dom.body = dom.import(&body)?;
        Ok(dom)
    }

    fn import(&mut self, root: &Handle) -> Result<Id, Unsupported> {
        let root_id = self.push(root, None)?.expect("body is an element");
        let mut stack = vec![(root.clone(), root_id, 0usize)];
        while let Some((handle, id, depth)) = stack.pop() {
            if depth > MAX_DEPTH {
                return Err(Unsupported("tree-too-deep"));
            }
            let kids = match &handle.data {
                NodeData::Element {
                    template_contents, ..
                } => match &*template_contents.borrow() {
                    Some(contents) => contents.children.borrow().clone(),
                    None => handle.children.borrow().clone(),
                },
                _ => continue,
            };
            for kid in &kids {
                if let Some(kid_id) = self.push(kid, Some(id))? {
                    self.nodes[id].children.push(kid_id);
                    stack.push((kid.clone(), kid_id, depth + 1));
                }
            }
        }
        Ok(root_id)
    }

    fn push(&mut self, handle: &Handle, parent: Option<Id>) -> Result<Option<Id>, Unsupported> {
        let kind = match &handle.data {
            NodeData::Element { name, attrs, .. } => {
                let attrs = attrs.borrow();
                if attrs.len() > MAX_ATTRIBUTES {
                    return Err(Unsupported("too-many-attributes"));
                }
                let prefix = match &*name.ns {
                    "http://www.w3.org/1999/xhtml" => None,
                    "http://www.w3.org/2000/svg" => Some("svg"),
                    "http://www.w3.org/1998/Math/MathML" => Some("math"),
                    _ => return Err(Unsupported("unknown-element-namespace")),
                };
                let local = name.local.to_string();
                if prefix.is_some() && FOREIGN_RULE_NAMES.contains(&local.to_lowercase().as_str()) {
                    return Err(Unsupported("foreign-element-with-rule-name"));
                }
                Kind::Element(Element {
                    name: local,
                    prefix,
                    attrs: attrs
                        .iter()
                        .map(|a| (a.name.local.to_string(), a.value.to_string()))
                        .collect(),
                })
            }
            NodeData::Text { contents } => Kind::Text(contents.borrow().to_string()),
            NodeData::Comment { .. } => Kind::Comment,
            _ => return Ok(None),
        };
        self.nodes.push(Node {
            kind,
            parent,
            children: Vec::new(),
        });
        Ok(Some(self.nodes.len() - 1))
    }

    pub(crate) fn node(&self, id: Id) -> &Node {
        &self.nodes[id]
    }

    pub(crate) fn element(&self, id: Id) -> Option<&Element> {
        match &self.nodes[id].kind {
            Kind::Element(e) => Some(e),
            _ => None,
        }
    }

    fn el(&self, id: Id) -> &Element {
        self.element(id).expect("element id")
    }

    /// Nokogiri `name`.
    pub(crate) fn name(&self, id: Id) -> &str {
        &self.el(id).name
    }

    /// The DOM adapter's `tag_name`: `name.downcase`.
    pub(crate) fn tag_name(&self, id: Id) -> String {
        self.name(id).to_lowercase()
    }

    /// Nokogiri `elem[name]`: first attribute with that local name.
    pub(crate) fn attr(&self, id: Id, name: &str) -> Option<&str> {
        self.el(id)
            .attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    /// Element descendants in document order, self excluded.
    pub(crate) fn descendants(&self, id: Id) -> Vec<Id> {
        let mut out = Vec::new();
        let mut stack: Vec<Id> = self.nodes[id].children.iter().rev().copied().collect();
        while let Some(n) = stack.pop() {
            if self.element(n).is_some() {
                out.push(n);
                stack.extend(self.nodes[n].children.iter().rev());
            }
        }
        out
    }

    /// Nokogiri `text`: every descendant text node, concatenated.
    pub(crate) fn text(&self, id: Id) -> String {
        let mut out = String::new();
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            match &self.nodes[n].kind {
                Kind::Text(t) => out.push_str(t),
                Kind::Element(_) => stack.extend(self.nodes[n].children.iter().rev()),
                Kind::Comment => {}
            }
        }
        out
    }

    fn sibling_index(&self, id: Id) -> Option<usize> {
        let parent = self.nodes[id].parent?;
        self.nodes[parent].children.iter().position(|&c| c == id)
    }

    fn element_sibling(&self, id: Id, forward: bool) -> Option<Id> {
        let parent = self.nodes[id].parent?;
        let sibs = &self.nodes[parent].children;
        let at = self.sibling_index(id)?;
        let mut candidates: Box<dyn Iterator<Item = &Id>> = if forward {
            Box::new(sibs[at + 1..].iter())
        } else {
            Box::new(sibs[..at].iter().rev())
        };
        candidates.find(|&&s| self.element(s).is_some()).copied()
    }

    pub(crate) fn next_element_sibling(&self, id: Id) -> Option<Id> {
        self.element_sibling(id, true)
    }

    pub(crate) fn previous_element_sibling(&self, id: Id) -> Option<Id> {
        self.element_sibling(id, false)
    }

    /// Siblings before `id`, nearest first, any node kind.
    pub(crate) fn previous_siblings(&self, id: Id) -> Vec<Id> {
        let Some(parent) = self.nodes[id].parent else {
            return Vec::new();
        };
        let at = self.sibling_index(id).expect("child of its parent");
        self.nodes[parent].children[..at]
            .iter()
            .rev()
            .copied()
            .collect()
    }

    /// libxml's `element.path` with `/html/body` replaced by `.`.
    pub(crate) fn path(&self, id: Id) -> String {
        let mut steps = Vec::new();
        let mut cur = id;
        while cur != self.body {
            let el = self.el(cur);
            let parent = self.nodes[cur].parent.expect("below body");
            let same: Vec<Id> = self.nodes[parent]
                .children
                .iter()
                .copied()
                .filter(|&s| {
                    self.element(s)
                        .is_some_and(|e| e.name == el.name && e.prefix == el.prefix)
                })
                .collect();
            let name = match el.prefix {
                Some(p) => format!("{p}:{}", el.name),
                None => el.name.clone(),
            };
            steps.push(if same.len() > 1 {
                let n = same
                    .iter()
                    .position(|&s| s == cur)
                    .expect("self is a match")
                    + 1;
                format!("{name}[{n}]")
            } else {
                name
            });
            cur = parent;
        }
        steps.reverse();
        std::iter::once(".".to_string())
            .chain(steps)
            .collect::<Vec<_>>()
            .join("/")
    }
}

fn child_element(handle: &Handle, local: &str) -> Option<Handle> {
    handle
        .children
        .borrow()
        .iter()
        .find(|c| matches!(&c.data, NodeData::Element { name, .. } if &*name.local == local))
        .cloned()
}
