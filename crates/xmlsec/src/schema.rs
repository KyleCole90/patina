//! XML Schema validation against the saml2 gem's own XSDs (protocol,
//! assertion, xmldsig, xenc), as `Nokogiri::XML::Schema#validate`
//! (libxml2) runs it in `SAML2::Message#validate`. A small interpreter
//! over the schema documents: element and type declarations, sequences,
//! choices, wildcards, extension and restriction, and the built-in simple
//! types these schemas use. Validation also registers the `xs:ID`
//! attributes, which is how `#id` signature references resolve.

use std::collections::HashMap;
use std::sync::OnceLock;

use roxmltree::{Document, Node};

use crate::ns;

const XSD: &str = "http://www.w3.org/2001/XMLSchema";

type X = Node<'static, 'static>;

pub struct Registry {
    elements: HashMap<(String, String), X>,
    types: HashMap<(String, String), X>,
    attr_groups: HashMap<(String, String), X>,
    attributes: HashMap<(String, String), X>,
}

const FILES: &[(&str, &str)] = &[
    ("saml-schema-protocol-2.0.xsd", include_str!("../schemas/saml-schema-protocol-2.0.xsd")),
    ("saml-schema-assertion-2.0.xsd", include_str!("../schemas/saml-schema-assertion-2.0.xsd")),
    ("saml-schema-metadata-2.0.xsd", include_str!("../schemas/saml-schema-metadata-2.0.xsd")),
    ("xmldsig-core-schema.xsd", include_str!("../schemas/xmldsig-core-schema.xsd")),
    ("xenc-schema.xsd", include_str!("../schemas/xenc-schema.xsd")),
    ("xml.xsd", include_str!("../schemas/xml.xsd")),
    ("metadata_combined.xsd", include_str!("../schemas/metadata_combined.xsd")),
    ("ws-federation.xsd", include_str!("../schemas/ws-federation.xsd")),
    ("ws-addr.xsd", include_str!("../schemas/ws-addr.xsd")),
    ("ws-authorization.xsd", include_str!("../schemas/ws-authorization.xsd")),
    ("ws-securitypolicy-1.2.xsd", include_str!("../schemas/ws-securitypolicy-1.2.xsd")),
    ("MetadataExchange.xsd", include_str!("../schemas/MetadataExchange.xsd")),
    ("oasis-200401-wss-wssecurity-secext-1.0.xsd", include_str!("../schemas/oasis-200401-wss-wssecurity-secext-1.0.xsd")),
    ("oasis-200401-wss-wssecurity-utility-1.0.xsd", include_str!("../schemas/oasis-200401-wss-wssecurity-utility-1.0.xsd")),
    ("sstc-saml-metadata-algsupport-v1.0.xsd", include_str!("../schemas/sstc-saml-metadata-algsupport-v1.0.xsd")),
    ("sstc-saml-metadata-ext-query.xsd", include_str!("../schemas/sstc-saml-metadata-ext-query.xsd")),
];

fn doc(file: &str) -> &'static Document<'static> {
    static DOCS: OnceLock<HashMap<&'static str, &'static Document<'static>>> = OnceLock::new();
    let docs = DOCS.get_or_init(|| {
        FILES
            .iter()
            .map(|(name, text)| {
                let opts = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
                let d: &'static Document<'static> = Box::leak(Box::new(Document::parse_with_options(text, opts).expect("bundled schema parses")));
                (*name, d)
            })
            .collect()
    });
    docs[file]
}

/// The schema set rooted at `file` and everything it imports or includes.
fn load(file: &str) -> Registry {
    let mut r = Registry { elements: HashMap::new(), types: HashMap::new(), attr_groups: HashMap::new(), attributes: HashMap::new() };
    let mut todo = vec![file.to_string()];
    let mut seen: Vec<String> = Vec::new();
    while let Some(f) = todo.pop() {
        if seen.contains(&f) {
            continue;
        }
        seen.push(f.clone());
        let root = doc(&f).root_element();
        let tns = root.attribute("targetNamespace").unwrap_or("").to_string();
        for c in root.children().filter(|c| c.is_element()) {
            if matches!(c.tag_name().name(), "import" | "include") {
                if let Some(loc) = c.attribute("schemaLocation") {
                    todo.push(loc.to_string());
                }
                continue;
            }
            let Some(name) = c.attribute("name") else { continue };
            let key = (tns.clone(), name.to_string());
            match c.tag_name().name() {
                "element" => {
                    r.elements.insert(key, c);
                }
                "complexType" | "simpleType" => {
                    r.types.insert(key, c);
                }
                "attributeGroup" => {
                    r.attr_groups.insert(key, c);
                }
                "attribute" => {
                    r.attributes.insert(key, c);
                }
                _ => {}
            }
        }
    }
    r
}

/// `Schemas.protocol`
pub fn protocol() -> &'static Registry {
    static R: OnceLock<Registry> = OnceLock::new();
    R.get_or_init(|| load("saml-schema-protocol-2.0.xsd"))
}

/// `Schemas.metadata`
pub fn metadata() -> &'static Registry {
    static R: OnceLock<Registry> = OnceLock::new();
    R.get_or_init(|| load("metadata_combined.xsd"))
}

thread_local! {
    static CURRENT: std::cell::Cell<Option<&'static Registry>> = const { std::cell::Cell::new(None) };
}

fn reg() -> &'static Registry {
    CURRENT.with(|c| c.get()).expect("a schema set is active")
}

fn is_xs(n: X, name: &str) -> bool {
    n.is_element() && n.tag_name().namespace() == Some(XSD) && n.tag_name().name() == name
}

fn xs_children(n: X) -> impl Iterator<Item = X> {
    n.children().filter(|c| c.is_element() && c.tag_name().namespace() == Some(XSD) && c.tag_name().name() != "annotation")
}

/// A QName in a schema document, resolved against that document's bindings.
fn qname(n: X, value: &str) -> (String, String) {
    let (p, local) = match value.split_once(':') {
        Some((p, l)) => (Some(p), l),
        None => (None, value),
    };
    let uri = if p == Some("xml") { ns::XML } else { n.lookup_namespace_uri(p).unwrap_or("") };
    (uri.to_string(), local.to_string())
}

fn schema_root(n: X) -> X {
    n.ancestors().filter(|a| a.is_element()).last().expect("schema root")
}

fn tns(n: X) -> String {
    schema_root(n).attribute("targetNamespace").unwrap_or("").to_string()
}

#[derive(Clone, Copy)]
enum Type {
    AnyType,
    /// a built-in simple type by local name
    Builtin(&'static str),
    Complex(X),
    Simple(X),
}

const BUILTINS: &[&str] = &[
    "anySimpleType", "string", "normalizedString", "token", "language", "Name", "NCName", "ID", "IDREF", "NMTOKEN",
    "anyURI", "QName", "boolean", "base64Binary", "hexBinary", "dateTime", "date", "time", "decimal", "integer",
    "nonNegativeInteger", "positiveInteger", "nonPositiveInteger", "negativeInteger", "long", "int", "short", "byte",
    "unsignedLong", "unsignedInt", "unsignedShort", "unsignedByte", "double", "float",
];

fn lookup_type(uri: &str, local: &str) -> Option<Type> {
    if uri == XSD {
        if local == "anyType" {
            return Some(Type::AnyType);
        }
        return BUILTINS.iter().find(|b| **b == local).map(|b| Type::Builtin(*b));
    }
    let t = reg().types.get(&(uri.to_string(), local.to_string()))?;
    Some(if t.tag_name().name() == "complexType" { Type::Complex(*t) } else { Type::Simple(*t) })
}

/// An element declaration's expanded name.
fn decl_name(d: X) -> (String, String) {
    let name = d.attribute("name").unwrap_or("").to_string();
    let global = d.parent().is_some_and(|p| is_xs(p, "schema"));
    let qualified = global
        || d.attribute("form") == Some("qualified")
        || (d.attribute("form").is_none() && schema_root(d).attribute("elementFormDefault") == Some("qualified"));
    (if qualified { tns(d) } else { String::new() }, name)
}

/// `<element ref=...>` resolves to the global declaration.
fn resolve_decl(d: X) -> Option<X> {
    match d.attribute("ref") {
        Some(r) => reg().elements.get(&qname(d, r)).copied(),
        None => Some(d),
    }
}

fn decl_type(d: X) -> Option<Type> {
    if let Some(t) = d.attribute("type") {
        let (u, l) = qname(d, t);
        return lookup_type(&u, &l);
    }
    for c in xs_children(d) {
        if is_xs(c, "complexType") {
            return Some(Type::Complex(c));
        }
        if is_xs(c, "simpleType") {
            return Some(Type::Simple(c));
        }
    }
    Some(Type::AnyType)
}

fn occurs(p: X) -> (usize, usize) {
    let min = p.attribute("minOccurs").and_then(|v| v.parse().ok()).unwrap_or(1);
    let max = match p.attribute("maxOccurs") {
        Some("unbounded") => usize::MAX,
        Some(v) => v.parse().unwrap_or(1),
        None => 1,
    };
    (min, max)
}

enum Content {
    Empty,
    Particles(Vec<X>),
    Simple(Type),
}

struct ComplexInfo {
    mixed: bool,
    content: Content,
    attrs: Vec<X>,
    any_attr: Option<X>,
    is_abstract: bool,
}

fn mixed_of(n: X) -> bool {
    n.attribute("mixed").is_some_and(|v| v == "true" || v == "1")
}

/// `attribute` and `attributeGroup` children, groups expanded.
fn collect_attrs(n: X, attrs: &mut Vec<X>, any_attr: &mut Option<X>) {
    for c in xs_children(n) {
        if is_xs(c, "attribute") {
            attrs.push(c);
        } else if is_xs(c, "attributeGroup") {
            if let Some(g) = c.attribute("ref").and_then(|r| reg().attr_groups.get(&qname(c, r))) {
                collect_attrs(*g, attrs, any_attr);
            }
        } else if is_xs(c, "anyAttribute") {
            *any_attr = Some(c);
        }
    }
}

fn particle_of(n: X) -> Option<X> {
    xs_children(n).find(|c| is_xs(*c, "sequence") || is_xs(*c, "choice") || is_xs(*c, "all") || is_xs(*c, "group"))
}

fn attr_name(a: X) -> String {
    a.attribute("name").or(a.attribute("ref")).unwrap_or("").to_string()
}

fn complex_info(t: X) -> ComplexInfo {
    let mut info = ComplexInfo {
        mixed: mixed_of(t),
        content: Content::Empty,
        attrs: Vec::new(),
        any_attr: None,
        is_abstract: t.attribute("abstract") == Some("true"),
    };
    if let Some(cc) = xs_children(t).find(|c| is_xs(*c, "complexContent")) {
        info.mixed |= mixed_of(cc);
        let Some(der) = xs_children(cc).next() else { return info };
        let base = der.attribute("base").map(|b| qname(der, b));
        let base_t = base.as_ref().and_then(|(u, l)| lookup_type(u, l));
        let base_info = match base_t {
            Some(Type::Complex(b)) => Some(complex_info(b)),
            _ => None,
        };
        let own = particle_of(der);
        if is_xs(der, "extension") {
            let mut parts = match base_info.as_ref().map(|b| &b.content) {
                Some(Content::Particles(p)) => p.clone(),
                _ => Vec::new(),
            };
            parts.extend(own);
            info.content = if parts.is_empty() { Content::Empty } else { Content::Particles(parts) };
            if let Some(b) = &base_info {
                info.attrs.extend(b.attrs.iter().copied());
                info.any_attr = b.any_attr;
                info.mixed |= b.mixed;
            }
            collect_attrs(der, &mut info.attrs, &mut info.any_attr);
        } else {
            info.content = match own {
                Some(p) => Content::Particles(vec![p]),
                None => Content::Empty,
            };
            let mut own_attrs = Vec::new();
            collect_attrs(der, &mut own_attrs, &mut info.any_attr);
            if let Some(b) = &base_info {
                for a in &b.attrs {
                    if !own_attrs.iter().any(|o| attr_name(*o) == attr_name(*a)) {
                        info.attrs.push(*a);
                    }
                }
            }
            info.attrs.extend(own_attrs);
        }
        return info;
    }
    if let Some(sc) = xs_children(t).find(|c| is_xs(*c, "simpleContent")) {
        if let Some(der) = xs_children(sc).next() {
            let base = der.attribute("base").map(|b| qname(der, b));
            let base_t = base.as_ref().and_then(|(u, l)| lookup_type(u, l)).unwrap_or(Type::Builtin("string"));
            info.content = match base_t {
                Type::Complex(b) => {
                    let bi = complex_info(b);
                    info.attrs.extend(bi.attrs);
                    bi.content
                }
                other => Content::Simple(other),
            };
            collect_attrs(der, &mut info.attrs, &mut info.any_attr);
        }
        return info;
    }
    if let Some(p) = particle_of(t) {
        info.content = Content::Particles(vec![p]);
    }
    collect_attrs(t, &mut info.attrs, &mut info.any_attr);
    info
}

/// Whether a wildcard's `namespace` admits a URI (`""` for no namespace).
fn wildcard_admits(w: X, uri: &str) -> bool {
    let spec = w.attribute("namespace").unwrap_or("##any");
    let target = tns(w);
    spec.split_ascii_whitespace().any(|tok| match tok {
        "##any" => true,
        "##other" => !uri.is_empty() && uri != target,
        "##targetNamespace" => uri == target,
        "##local" => uri.is_empty(),
        u => u == uri,
    })
}

#[derive(Clone, Copy)]
enum Assign {
    Decl(X),
    Wild(X),
}

pub struct Validation<'a, 'i> {
    pub errors: Vec<String>,
    /// `xs:ID` attribute values (and `xml:id`) to their elements
    pub ids: HashMap<String, Node<'a, 'i>>,
}

/// `Schemas.protocol.validate(document)` (or `Schemas.metadata`'s)
pub fn validate<'a, 'i>(set: &'static Registry, doc: &'a Document<'i>) -> Validation<'a, 'i> {
    CURRENT.with(|c| c.set(Some(set)));
    let mut v = V { errors: Vec::new(), ids: HashMap::new() };
    for n in doc.descendants().filter(|n| n.is_element()) {
        if let Some(id) = n.attribute((ns::XML, "id")) {
            v.ids.entry(id.to_string()).or_insert(n);
        }
    }
    let root = doc.root_element();
    let key = (root.tag_name().namespace().unwrap_or("").to_string(), root.tag_name().name().to_string());
    match reg().elements.get(&key) {
        Some(d) => v.element(root, *d),
        None => v.err(root, "No matching global declaration available for the validation root."),
    }
    Validation { errors: v.errors, ids: v.ids }
}

struct V<'a, 'i> {
    errors: Vec<String>,
    ids: HashMap<String, Node<'a, 'i>>,
}

fn name_of(n: Node) -> String {
    match n.tag_name().namespace() {
        Some(u) => format!("{{{u}}}{}", n.tag_name().name()),
        None => n.tag_name().name().to_string(),
    }
}

impl<'a, 'i> V<'a, 'i> {
    fn err(&mut self, n: Node, msg: &str) {
        if self.errors.is_empty() {
            let pos = n.document().text_pos_at(n.range().start);
            self.errors.push(format!("{}:0: ERROR: Element '{}': {msg}", pos.row, name_of(n)));
        }
    }

    fn element(&mut self, inst: Node<'a, 'i>, decl: X) {
        let Some(mut ty) = decl_type(decl) else {
            return self.err(inst, "The type definition is not resolvable.");
        };
        if let Some(xt) = inst.attribute((ns::XSI, "type")) {
            let (p, l) = match xt.trim().split_once(':') {
                Some((p, l)) => (Some(p), l),
                None => (None, xt.trim()),
            };
            let uri = inst.lookup_namespace_uri(p).unwrap_or("");
            match lookup_type(uri, l) {
                Some(t) => ty = t,
                None => return self.err(inst, "The QName value of the attribute 'xsi:type' does not resolve to a type definition."),
            }
        }
        if let Some(nil) = inst.attribute((ns::XSI, "nil")) {
            if decl.attribute("nillable") == Some("true") && matches!(nil.trim(), "true" | "1") {
                if inst.children().any(|c| c.is_element() || (c.is_text() && !c.text().unwrap_or("").is_empty())) {
                    self.err(inst, "The element is nilled, but has content.");
                }
                return;
            }
        }
        self.typed(inst, ty);
    }

    fn typed(&mut self, inst: Node<'a, 'i>, ty: Type) {
        match ty {
            Type::AnyType => self.any_type(inst),
            Type::Builtin(_) | Type::Simple(_) => {
                self.no_attrs(inst);
                if inst.children().any(|c| c.is_element()) {
                    return self.err(inst, "Element content is not allowed, because the type definition is simple.");
                }
                let text = text_of(inst);
                if let Err(m) = check_simple(ty, &text) {
                    self.err(inst, &m);
                } else if is_id_type(ty) {
                    self.register_id(inst, text.trim());
                }
            }
            Type::Complex(t) => {
                let info = complex_info(t);
                if info.is_abstract {
                    return self.err(inst, "The type definition is abstract.");
                }
                self.attributes(inst, &info);
                match &info.content {
                    Content::Simple(st) => {
                        if inst.children().any(|c| c.is_element()) {
                            return self.err(inst, "Element content is not allowed, because the content type is a simple type definition.");
                        }
                        if let Err(m) = check_simple(*st, &text_of(inst)) {
                            self.err(inst, &m);
                        }
                    }
                    Content::Empty | Content::Particles(_) => {
                        if !info.mixed && inst.children().any(|c| c.is_text() && !c.text().unwrap_or("").trim_matches(is_xml_ws).is_empty()) {
                            return self.err(inst, "Character content other than whitespace is not allowed because the content type is 'element-only'.");
                        }
                        let items: Vec<Node<'a, 'i>> = inst.children().filter(|c| c.is_element()).collect();
                        let parts: Vec<X> = match &info.content {
                            Content::Particles(p) => p.clone(),
                            _ => Vec::new(),
                        };
                        let mut found: Option<Vec<Assign>> = None;
                        let mut asg = Vec::new();
                        self.seq(&parts, &items, 0, &mut asg, &mut |j, a| {
                            if j == items.len() {
                                found = Some(a.clone());
                                true
                            } else {
                                false
                            }
                        });
                        let Some(assigns) = found else {
                            return self.err(inst, "This element is not expected.");
                        };
                        for (child, a) in items.iter().zip(assigns) {
                            match a {
                                Assign::Decl(d) => self.element(*child, d),
                                Assign::Wild(w) => self.wild(*child, w),
                            }
                        }
                    }
                }
            }
        }
    }

    /// `anyType`: any attributes, mixed content, children checked laxly.
    fn any_type(&mut self, inst: Node<'a, 'i>) {
        for c in inst.children().filter(|c| c.is_element()) {
            self.lax(c);
        }
    }

    fn lax(&mut self, inst: Node<'a, 'i>) {
        let key = (inst.tag_name().namespace().unwrap_or("").to_string(), inst.tag_name().name().to_string());
        if let Some(d) = reg().elements.get(&key) {
            self.element(inst, *d);
        } else if inst.attribute((ns::XSI, "type")).is_some() {
            let xt = inst.attribute((ns::XSI, "type")).unwrap_or("").trim();
            let (p, l) = match xt.split_once(':') {
                Some((p, l)) => (Some(p), l),
                None => (None, xt),
            };
            match lookup_type(inst.lookup_namespace_uri(p).unwrap_or(""), l) {
                Some(t) => self.typed(inst, t),
                None => self.err(inst, "The QName value of the attribute 'xsi:type' does not resolve to a type definition."),
            }
        } else {
            for c in inst.children().filter(|c| c.is_element()) {
                self.lax(c);
            }
        }
    }

    fn wild(&mut self, inst: Node<'a, 'i>, w: X) {
        match w.attribute("processContents").unwrap_or("strict") {
            "skip" => {}
            "lax" => self.lax(inst),
            _ => {
                let key = (inst.tag_name().namespace().unwrap_or("").to_string(), inst.tag_name().name().to_string());
                match reg().elements.get(&key) {
                    Some(d) => self.element(inst, *d),
                    None => self.err(inst, "No matching global element declaration available, but demanded by the strict wildcard."),
                }
            }
        }
    }

    fn no_attrs(&mut self, inst: Node<'a, 'i>) {
        if inst.attributes().any(|a| a.namespace() != Some(ns::XSI)) {
            self.err(inst, "The attribute is not allowed.");
        }
    }

    fn attributes(&mut self, inst: Node<'a, 'i>, info: &ComplexInfo) {
        for a in inst.attributes() {
            if a.namespace() == Some(ns::XSI) {
                continue;
            }
            let uri = a.namespace().unwrap_or("");
            let decl = info.attrs.iter().find(|d| {
                if let Some(r) = d.attribute("ref") {
                    qname(**d, r) == (uri.to_string(), a.name().to_string())
                } else {
                    let qualified = d.attribute("form") == Some("qualified");
                    let du = if qualified { tns(**d) } else { String::new() };
                    du == uri && d.attribute("name") == Some(a.name())
                }
            });
            match decl {
                Some(d) => {
                    if d.attribute("use") == Some("prohibited") {
                        self.err(inst, &format!("The attribute '{}' is not allowed.", a.name()));
                        continue;
                    }
                    let ty = match d.attribute("type") {
                        Some(t) => {
                            let (u, l) = qname(*d, t);
                            lookup_type(&u, &l).unwrap_or(Type::Builtin("string"))
                        }
                        None => xs_children(*d).find(|c| is_xs(*c, "simpleType")).map(Type::Simple).unwrap_or(Type::Builtin("anySimpleType")),
                    };
                    if let Err(m) = check_simple(ty, a.value()) {
                        self.err(inst, &format!("attribute '{}': {m}", a.name()));
                    } else if is_id_type(ty) {
                        self.register_id(inst, a.value().trim_matches(is_xml_ws));
                    }
                }
                None => {
                    let ok = info.any_attr.is_some_and(|w| wildcard_admits(w, uri));
                    if !ok {
                        self.err(inst, &format!("The attribute '{}' is not allowed.", a.name()));
                    }
                }
            }
        }
        for d in &info.attrs {
            if d.attribute("use") == Some("required") {
                let (uri, name) = match d.attribute("ref") {
                    Some(r) => qname(*d, r),
                    None => (String::new(), d.attribute("name").unwrap_or("").to_string()),
                };
                if !inst.attributes().any(|a| a.namespace().unwrap_or("") == uri && a.name() == name) {
                    self.err(inst, &format!("The attribute '{name}' is required but missing."));
                }
            }
        }
    }

    fn register_id(&mut self, inst: Node<'a, 'i>, id: &str) {
        if self.ids.get(id).is_some_and(|n| *n != inst) {
            self.err(inst, &format!("'{id}' is not a valid value of the atomic type 'xs:ID'."));
            return;
        }
        self.ids.insert(id.to_string(), inst);
    }

    fn seq(&self, parts: &[X], items: &[Node<'a, 'i>], i: usize, asg: &mut Vec<Assign>, k: &mut dyn FnMut(usize, &mut Vec<Assign>) -> bool) -> bool {
        match parts.split_first() {
            None => k(i, asg),
            Some((p, rest)) => self.particle(*p, items, i, asg, &mut |j, a| self.seq(rest, items, j, a, k)),
        }
    }

    fn particle(&self, p: X, items: &[Node<'a, 'i>], i: usize, asg: &mut Vec<Assign>, k: &mut dyn FnMut(usize, &mut Vec<Assign>) -> bool) -> bool {
        let (min, max) = occurs(p);
        self.repeat(p, min, max, 0, items, i, asg, k)
    }

    #[allow(clippy::too_many_arguments)]
    fn repeat(&self, p: X, min: usize, max: usize, count: usize, items: &[Node<'a, 'i>], i: usize, asg: &mut Vec<Assign>, k: &mut dyn FnMut(usize, &mut Vec<Assign>) -> bool) -> bool {
        if count < max {
            let before = asg.len();
            let more = self.once(p, items, i, asg, &mut |j, a| (j > i || count < min) && self.repeat(p, min, max, count + 1, items, j, a, k));
            if more {
                return true;
            }
            asg.truncate(before);
        }
        count >= min && k(i, asg)
    }

    fn once(&self, p: X, items: &[Node<'a, 'i>], i: usize, asg: &mut Vec<Assign>, k: &mut dyn FnMut(usize, &mut Vec<Assign>) -> bool) -> bool {
        match p.tag_name().name() {
            "element" => {
                let Some(item) = items.get(i) else { return false };
                let Some(d) = resolve_decl(p) else { return false };
                let (u, n) = decl_name(d);
                if item.tag_name().namespace().unwrap_or("") != u || item.tag_name().name() != n {
                    return false;
                }
                asg.push(Assign::Decl(d));
                if k(i + 1, asg) {
                    return true;
                }
                asg.pop();
                false
            }
            "any" => {
                let Some(item) = items.get(i) else { return false };
                if !wildcard_admits(p, item.tag_name().namespace().unwrap_or("")) {
                    return false;
                }
                asg.push(Assign::Wild(p));
                if k(i + 1, asg) {
                    return true;
                }
                asg.pop();
                false
            }
            "sequence" => {
                let parts: Vec<X> = xs_children(p).collect();
                self.seq(&parts, items, i, asg, k)
            }
            "choice" => {
                for alt in xs_children(p) {
                    let before = asg.len();
                    if self.particle(alt, items, i, asg, k) {
                        return true;
                    }
                    asg.truncate(before);
                }
                false
            }
            _ => false,
        }
    }
}

fn is_xml_ws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

/// The element's text, as Nokogiri's `content` (descendant text joined).
pub fn text_of(n: Node) -> String {
    n.descendants().filter(|d| d.is_text()).filter_map(|d| d.text()).collect()
}

fn is_id_type(t: Type) -> bool {
    matches!(t, Type::Builtin("ID"))
}

fn collapse(s: &str) -> String {
    s.split(is_xml_ws).filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ")
}

fn check_simple(t: Type, value: &str) -> Result<(), String> {
    match t {
        Type::AnyType => Ok(()),
        Type::Complex(_) => Err("not a simple type".into()),
        Type::Builtin(b) => check_builtin(b, value),
        Type::Simple(st) => {
            let Some(r) = xs_children(st).find(|c| is_xs(*c, "restriction")) else { return Ok(()) };
            let base = r.attribute("base").map(|b| qname(r, b)).and_then(|(u, l)| lookup_type(&u, &l)).unwrap_or(Type::Builtin("string"));
            check_simple(base, value)?;
            let enums: Vec<&str> = xs_children(r).filter(|c| is_xs(*c, "enumeration")).filter_map(|c| c.attribute("value")).collect();
            if !enums.is_empty() && !enums.contains(&value) {
                return Err(format!("[facet 'enumeration'] The value '{value}' is not an element of the set."));
            }
            Ok(())
        }
    }
}

fn is_name_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | '\u{B7}') || unicode_combining(c)
}

fn unicode_combining(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x203F..=0x2040)
}

fn is_ncname(s: &str) -> bool {
    let mut cs = s.chars();
    cs.next().is_some_and(is_name_start) && cs.all(is_name_char)
}

fn check_builtin(b: &str, raw: &str) -> Result<(), String> {
    let bad = || Err(format!("'{raw}' is not a valid value of the atomic type 'xs:{b}'."));
    let v = if matches!(b, "string") { raw.to_string() } else { collapse(raw) };
    let ok = match b {
        "anySimpleType" | "string" | "normalizedString" | "token" | "anyURI" => true,
        "NCName" | "ID" | "IDREF" => is_ncname(&v),
        "Name" => {
            let mut cs = v.chars();
            cs.next().is_some_and(|c| is_name_start(c) || c == ':') && cs.all(|c| is_name_char(c) || c == ':')
        }
        "NMTOKEN" => !v.is_empty() && v.chars().all(|c| is_name_char(c) || c == ':'),
        "QName" => match v.split_once(':') {
            Some((p, l)) => is_ncname(p) && is_ncname(l),
            None => is_ncname(&v),
        },
        "language" => !v.is_empty() && v.split('-').enumerate().all(|(i, p)| (1..=8).contains(&p.len()) && p.chars().all(|c| if i == 0 { c.is_ascii_alphabetic() } else { c.is_ascii_alphanumeric() })),
        "boolean" => matches!(v.as_str(), "true" | "false" | "1" | "0"),
        "base64Binary" => is_base64(&v),
        "hexBinary" => v.len() % 2 == 0 && v.chars().all(|c| c.is_ascii_hexdigit()),
        "dateTime" => parse_xs_datetime(&v).is_some(),
        "date" => is_xs_date(&v),
        "time" => parse_xs_datetime(&format!("2000-01-01T{v}")).is_some(),
        "decimal" => is_decimal(&v),
        "double" | "float" => matches!(v.as_str(), "INF" | "-INF" | "NaN") || (!v.is_empty() && v.parse::<f64>().is_ok() && !v.contains(['i', 'n', 'I', 'N'])),
        "integer" | "long" | "int" | "short" | "byte" | "nonNegativeInteger" | "positiveInteger" | "nonPositiveInteger" | "negativeInteger" | "unsignedLong"
        | "unsignedInt" | "unsignedShort" | "unsignedByte" => int_in_range(b, &v),
        _ => true,
    };
    if ok { Ok(()) } else { bad() }
}

fn is_decimal(v: &str) -> bool {
    let s = v.strip_prefix(['+', '-']).unwrap_or(v);
    let (a, b) = s.split_once('.').unwrap_or((s, ""));
    (!a.is_empty() || !b.is_empty()) && a.chars().all(|c| c.is_ascii_digit()) && b.chars().all(|c| c.is_ascii_digit())
}

fn int_in_range(b: &str, v: &str) -> bool {
    let digits = v.strip_prefix(['+', '-']).unwrap_or(v);
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let neg = v.starts_with('-') && digits.chars().any(|c| c != '0');
    let n: Option<i128> = v.parse().ok();
    match b {
        "integer" => true,
        "nonNegativeInteger" => !neg,
        "positiveInteger" => !neg && digits.chars().any(|c| c != '0'),
        "nonPositiveInteger" => neg || digits.chars().all(|c| c == '0'),
        "negativeInteger" => neg,
        "long" => n.is_some_and(|n| i64::try_from(n).is_ok()),
        "int" => n.is_some_and(|n| i32::try_from(n).is_ok()),
        "short" => n.is_some_and(|n| i16::try_from(n).is_ok()),
        "byte" => n.is_some_and(|n| i8::try_from(n).is_ok()),
        "unsignedLong" => n.is_some_and(|n| u64::try_from(n).is_ok()) || (!neg && digits.trim_start_matches('0').is_empty()),
        "unsignedInt" => n.is_some_and(|n| u32::try_from(n).is_ok()) || (!neg && digits.trim_start_matches('0').is_empty()),
        "unsignedShort" => n.is_some_and(|n| u16::try_from(n).is_ok()) || (!neg && digits.trim_start_matches('0').is_empty()),
        "unsignedByte" => n.is_some_and(|n| u8::try_from(n).is_ok()) || (!neg && digits.trim_start_matches('0').is_empty()),
        _ => true,
    }
}

fn is_base64(v: &str) -> bool {
    let s: Vec<u8> = v.bytes().filter(|b| *b != b' ').collect();
    if s.len() % 4 != 0 {
        return false;
    }
    let pad = s.iter().rev().take_while(|b| **b == b'=').count();
    if pad > 2 {
        return false;
    }
    s[..s.len() - pad].iter().all(|b| b.is_ascii_alphanumeric() || *b == b'+' || *b == b'/')
}

fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 { 29 } else { 28 }
        }
    }
}

fn is_xs_date(v: &str) -> bool {
    let (date, _tz) = split_tz(v);
    parse_date(date).is_some()
}

fn split_tz(v: &str) -> (&str, &str) {
    if let Some(s) = v.strip_suffix('Z') {
        return (s, "Z");
    }
    if v.len() > 6 {
        let (a, b) = v.split_at(v.len() - 6);
        if (b.starts_with('+') || b.starts_with('-')) && b.as_bytes()[3] == b':' {
            return (a, b);
        }
    }
    (v, "")
}

fn parse_date(d: &str) -> Option<(i64, u32, u32)> {
    let (neg, d) = match d.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, d),
    };
    let mut it = d.splitn(3, '-');
    let y = it.next()?;
    let m = it.next()?;
    let day = it.next()?;
    if y.len() < 4 || (y.len() > 4 && y.starts_with('0')) || !y.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if m.len() != 2 || day.len() != 2 || !m.chars().chain(day.chars()).all(|c| c.is_ascii_digit()) {
        return None;
    }
    let y: i64 = y.parse().ok()?;
    let y = if neg { -y } else { y };
    let m: u32 = m.parse().ok()?;
    let day: u32 = day.parse().ok()?;
    if !(1..=12).contains(&m) || day == 0 || day > days_in_month(y, m) {
        return None;
    }
    Some((y, m, day))
}

/// An `xs:dateTime` as seconds since the epoch (UTC; no zone means UTC,
/// as `Time.parse` reads it in a UTC process) plus nanoseconds.
pub fn parse_xs_datetime(v: &str) -> Option<(i64, u32)> {
    let (body, tz) = split_tz(v);
    let (date, time) = body.split_once('T')?;
    let (y, mo, d) = parse_date(date)?;
    let (hms, frac) = match time.split_once('.') {
        Some((a, f)) => {
            if f.is_empty() || !f.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            (a, f)
        }
        None => (time, ""),
    };
    let parts: Vec<&str> = hms.split(':').collect();
    if parts.len() != 3 || parts.iter().any(|p| p.len() != 2 || !p.chars().all(|c| c.is_ascii_digit())) {
        return None;
    }
    let (h, mi, s): (u32, u32, u32) = (parts[0].parse().ok()?, parts[1].parse().ok()?, parts[2].parse().ok()?);
    let midnight24 = h == 24 && mi == 0 && s == 0 && frac.chars().all(|c| c == '0');
    if !(h < 24 || midnight24) || mi > 59 || s > 59 {
        return None;
    }
    let offset = match tz {
        "" | "Z" => 0,
        t => {
            let sign = if t.starts_with('-') { -1 } else { 1 };
            let th: i64 = t[1..3].parse().ok()?;
            let tm: i64 = t[4..6].parse().ok()?;
            if th > 14 || tm > 59 || (th == 14 && tm != 0) {
                return None;
            }
            sign * (th * 3600 + tm * 60)
        }
    };
    let days = days_from_civil(y, mo, d);
    let secs = days * 86400 + i64::from(h) * 3600 + i64::from(mi) * 60 + i64::from(s) - offset;
    let mut ns = 0u32;
    for (i, c) in frac.chars().take(9).enumerate() {
        ns += c.to_digit(10)? * 10u32.pow(8 - i as u32);
    }
    Some((secs, ns))
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}
