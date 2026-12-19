//! Runs a GraphQL document Rust has no resolver for, when every field it
//! selects is one a known document already resolves.
//!
//! The resolvers answer whole documents, not single fields. So instead of a
//! field-by-field executor, this checks that the incoming document is a
//! *projection* of a known one: the same fields with the same arguments, in
//! any order, under any aliases, through any fragments, with any subset of
//! them selected. Then it runs the known document's resolver and reshapes the
//! answer the way graphql-ruby would have written it for the incoming
//! document: its response keys, its field order, its `__typename`s, and its
//! error paths and locations.
//!
//! Anything else (a field or argument no known document has, a validation
//! error, a directive other than `@include`/`@skip`) gets `None` from
//! [`plan`], before any resolver runs, so it still goes to Rails.

pub(super) mod complexity;
pub(super) mod cursors;
pub(super) mod meta;
pub(super) mod roots;

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use async_graphql_parser::types::{
    DocumentOperations, ExecutableDocument, FragmentDefinition, OperationType, Selection, SelectionSet,
};
use async_graphql_parser::{Pos, Positioned};
use async_graphql_value::{Name, Value as GValue};
use serde_json::{Map, Value};

thread_local! {
    /// Why the last [`plan`] attempt failed, for the fallback log.
    static WHY: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// `None`, noting why.
fn no<T>(why: impl FnOnce() -> String) -> Option<T> {
    WHY.with(|w| *w.borrow_mut() = why());
    None
}

/// Why the last [`plan`] on this thread returned `None`.
pub(super) fn why() -> String {
    WHY.with(|w| w.borrow().clone())
}

// ---------------------------------------------------------------------------
// Schema (from the introspection answer dumped from Rails)
// ---------------------------------------------------------------------------

struct TypeInfo {
    object: bool,
    /// Field name -> its named (unwrapped) type.
    fields: HashMap<String, String>,
    /// From the outer field to the innermost element of a nested list.
    nullable: HashMap<String, Vec<bool>>,
    /// The object types this type covers: itself for an object.
    possible: HashSet<String>,
}

fn schema() -> &'static HashMap<String, TypeInfo> {
    static S: OnceLock<HashMap<String, TypeInfo>> = OnceLock::new();
    S.get_or_init(|| {
        let v: Value =
            serde_json::from_str(include_str!("introspection/response.json")).expect("introspection/response.json");
        let mut out = HashMap::new();
        for t in v["data"]["__schema"]["types"].as_array().into_iter().flatten() {
            let name = t["name"].as_str().unwrap_or_default().to_string();
            let object = t["kind"] == "OBJECT";
            let fields = t["fields"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|f| Some((f["name"].as_str()?.to_string(), named_type(&f["type"])?)))
                .collect();
            let mut possible: HashSet<String> = t["possibleTypes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p["name"].as_str().map(str::to_string))
                .collect();
            if object {
                possible.insert(name.clone());
            }
            let mut nullable = HashMap::new();
            for f in t["fields"].as_array().into_iter().flatten() {
                let mut ty = &f["type"];
                let mut levels = Vec::new();
                loop {
                    let required = ty["kind"] == "NON_NULL";
                    levels.push(!required);
                    if required { ty = &ty["ofType"]; }
                    if ty["kind"] != "LIST" { break }
                    ty = &ty["ofType"];
                }
                if let Some(key) = f["name"].as_str() {
                    nullable.insert(key.to_string(), levels);
                }
            }
            out.insert(name, TypeInfo { object, fields, nullable, possible });
        }
        out
    })
}

fn named_type(t: &Value) -> Option<String> {
    match t["name"].as_str() {
        Some(n) => Some(n.to_string()),
        None => named_type(&t["ofType"]),
    }
}

fn field_type(scope: &str, name: &str) -> Option<String> {
    match (scope, name) {
        (_, "__typename") => return Some("String".into()),
        // the introspection root fields every schema has on its query type
        ("Query", "__type") => return Some("__Type".into()),
        ("Query", "__schema") => return Some("__Schema".into()),
        _ => {}
    }
    schema().get(scope)?.fields.get(name).cloned()
}

// ---------------------------------------------------------------------------
// Flattening a document into fields
// ---------------------------------------------------------------------------

/// One field selection, with the fragments it sits in folded into `conds`.
#[derive(Clone)]
struct Sel {
    key: String,
    name: String,
    /// Sorted by argument name.
    args: Vec<(String, GValue)>,
    /// Type conditions that narrow the parent (sorted, deduplicated). A
    /// fragment on the parent's own type adds nothing.
    conds: Vec<String>,
    /// The type the field is looked up on: the innermost condition, or the parent.
    scope: String,
    pos: Pos,
    sub: bool,
    children: Vec<Sel>,
}

struct Flat<'a> {
    frags: &'a HashMap<Name, Positioned<FragmentDefinition>>,
    vars: &'a Map<String, Value>,
    defaults: HashMap<String, Value>,
    used_frags: HashSet<String>,
    used_vars: HashSet<String>,
    /// What `CanvasAntiabuseAnalyzer` counts: field aliases and field directives.
    aliases: usize,
    directives: usize,
}

impl Flat<'_> {
    fn var(&self, name: &str) -> Option<Value> {
        self.vars.get(name).filter(|v| !v.is_null()).or_else(|| self.defaults.get(name)).cloned()
    }

    /// `@include`/`@skip`; `None` for any other directive or a non-boolean `if`.
    fn included(&mut self, dirs: &[Positioned<async_graphql_parser::types::Directive>]) -> Option<bool> {
        let mut keep = true;
        for d in dirs {
            let want = match d.node.name.node.as_str() {
                "include" => true,
                "skip" => false,
                _ => return None,
            };
            let [(n, v)] = d.node.arguments.as_slice() else { return None };
            if n.node.as_str() != "if" {
                return None;
            }
            let b = match &v.node {
                GValue::Boolean(b) => *b,
                GValue::Variable(x) => {
                    self.used_vars.insert(x.to_string());
                    self.var(x)?.as_bool()?
                }
                _ => return None,
            };
            if b != want {
                keep = false;
            }
        }
        Some(keep)
    }

    fn flatten(&mut self, set: &SelectionSet, scope: &str, conds: &[String], out: &mut Vec<Sel>, depth: usize) -> Option<()> {
        if depth > 64 {
            return None;
        }
        for item in &set.items {
            match &item.node {
                Selection::Field(f) => {
                    let f = &f.node;
                    self.aliases += f.alias.is_some() as usize;
                    self.directives += f.directives.len();
                    let keep = self.included(&f.directives)?;
                    let name = f.name.node.to_string();
                    let Some(ty) = field_type(scope, &name) else { return no(|| format!("no field {scope}.{name}")) };
                    let mut args: Vec<(String, GValue)> =
                        f.arguments.iter().map(|(n, v)| (n.node.to_string(), v.node.clone())).collect();
                    args.sort_by(|a, b| a.0.cmp(&b.0));
                    for (_, v) in &args {
                        collect_vars(v, &mut self.used_vars);
                    }
                    let mut children = Vec::new();
                    let sub = !f.selection_set.node.items.is_empty();
                    if sub {
                        self.flatten(&f.selection_set.node, &ty, &[], &mut children, depth + 1)?;
                    }
                    if keep {
                        merge(out, Sel {
                            key: f.alias.as_ref().unwrap_or(&f.name).node.to_string(),
                            name,
                            args,
                            conds: conds.to_vec(),
                            scope: scope.to_string(),
                            pos: item.pos,
                            sub,
                            children,
                        });
                    }
                }
                Selection::InlineFragment(fr) => {
                    let fr = &fr.node;
                    let keep = self.included(&fr.directives)?;
                    let cond = fr.type_condition.as_ref().map(|c| c.node.on.node.to_string());
                    let mut inner = Vec::new();
                    let Some((scope2, conds2)) = narrow(scope, conds, cond.clone()) else {
                        return no(|| format!("fragment on {cond:?} in {scope}"));
                    };
                    self.flatten(&fr.selection_set.node, &scope2, &conds2, &mut inner, depth + 1)?;
                    if keep {
                        inner.into_iter().for_each(|sel| merge(out, sel));
                    }
                }
                Selection::FragmentSpread(sp) => {
                    let sp = &sp.node;
                    let keep = self.included(&sp.directives)?;
                    let fname = sp.fragment_name.node.to_string();
                    let def = self.frags.get(&sp.fragment_name.node)?;
                    self.used_frags.insert(fname);
                    let cond = Some(def.node.type_condition.node.on.node.to_string());
                    let (scope2, conds2) = narrow(scope, conds, cond)?;
                    let mut inner = Vec::new();
                    self.flatten(&def.node.selection_set.node, &scope2, &conds2, &mut inner, depth + 1)?;
                    if keep {
                        inner.into_iter().for_each(|sel| merge(out, sel));
                    }
                }
            }
        }
        Some(())
    }
}

/// Field merging: an identical leaf selected twice is one field, as in
/// graphql-ruby. apollo-client adds `__typename` beside fragment spreads
/// that already select it.
fn merge(out: &mut Vec<Sel>, sel: Sel) {
    let repeat = !sel.sub && out.iter().any(|o| {
        !o.sub && o.key == sel.key && o.name == sel.name && o.args == sel.args && o.conds == sel.conds
    });
    if !repeat {
        out.push(sel);
    }
}

/// The scope and conditions inside a fragment on `cond`. A condition that
/// can't match the parent at all is a validation error: `None`.
fn narrow(scope: &str, conds: &[String], cond: Option<String>) -> Option<(String, Vec<String>)> {
    let Some(c) = cond else { return Some((scope.to_string(), conds.to_vec())) };
    if c == scope {
        return Some((scope.to_string(), conds.to_vec()));
    }
    let (outer, inner) = (&schema().get(scope)?.possible, &schema().get(&c)?.possible);
    if outer.is_disjoint(inner) {
        return None;
    }
    if inner.is_superset(outer) {
        // `... on Node` inside a Course: always true. Fields are looked up on
        // the fragment's type, which may be an interface the scope (a union,
        // say) doesn't list fields for.
        let keep = if schema().get(scope)?.object { scope.to_string() } else { c };
        return Some((keep, conds.to_vec()));
    }
    let mut conds = conds.to_vec();
    if !conds.contains(&c) {
        conds.push(c.clone());
        conds.sort();
    }
    Some((c, conds))
}

fn collect_vars(v: &GValue, out: &mut HashSet<String>) {
    match v {
        GValue::Variable(n) => {
            out.insert(n.to_string());
        }
        GValue::List(l) => l.iter().for_each(|x| collect_vars(x, out)),
        GValue::Object(o) => o.values().for_each(|x| collect_vars(x, out)),
        _ => {}
    }
}

/// A parsed document's single operation, flattened.
#[derive(Clone)]
struct Op {
    mutation: bool,
    name: Option<String>,
    /// Name -> (type, default, position of `$`).
    vars: HashMap<String, (String, Option<Value>, Pos)>,
    root: Vec<Sel>,
    aliases: usize,
    directives: usize,
    tokens: usize,
}

/// Lexical tokens, as graphql-ruby's `max_query_string_tokens` counts them.
fn token_count(doc: &str) -> usize {
    let norm = super::doc::normalize_document(doc);
    let b = norm.as_bytes();
    let (mut n, mut i) = (0, 0);
    while i < b.len() {
        match b[i] {
            b' ' => i += 1,
            b'"' => {
                let block = b[i..].starts_with(b"\"\"\"");
                i += if block { 3 } else { 1 };
                while i < b.len() {
                    if b[i] == b'\\' {
                        i += 2;
                    } else if block && b[i..].starts_with(b"\"\"\"") {
                        i += 3;
                        break;
                    } else if !block && b[i] == b'"' {
                        i += 1;
                        break;
                    } else {
                        i += 1;
                    }
                }
                n += 1;
            }
            b'.' if b[i..].starts_with(b"...") => {
                i += 3;
                n += 1;
            }
            c if c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'+' | b'.') => {
                while i < b.len() && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'_' | b'-' | b'+' | b'.')) {
                    i += 1;
                }
                n += 1;
            }
            _ => {
                i += 1;
                n += 1;
            }
        }
    }
    n
}

fn flatten_op(doc: &ExecutableDocument, op_name: Option<&str>, vars: &Map<String, Value>) -> Option<Op> {
    let (name, op) = match &doc.operations {
        DocumentOperations::Single(op) => (None, op),
        DocumentOperations::Multiple(ops) => {
            let [(n, op)] = ops.iter().collect::<Vec<_>>()[..] else { return None };
            (Some(n.to_string()), op)
        }
    };
    if op_name.is_some_and(|o| name.as_deref() != Some(o)) {
        return None;
    }
    let op = &op.node;
    let root_ty = match op.ty {
        OperationType::Query => "Query",
        OperationType::Mutation => "Mutation",
        OperationType::Subscription => return None,
    };
    if !op.directives.is_empty() {
        return None;
    }
    let mut defs = HashMap::new();
    let mut defaults = HashMap::new();
    for d in &op.variable_definitions {
        let n = d.node.name.node.to_string();
        if !d.node.directives.is_empty() || !super::variables::input_type(&d.node.var_type.node) {
            return None;
        }
        let default = match &d.node.default_value {
            Some(v) => Some(v.node.clone().into_json().ok()?),
            None => None,
        };
        if let Some(v) = &default {
            defaults.insert(n.clone(), v.clone());
        }
        if defs.insert(n, (d.node.var_type.node.to_string(), default, d.pos)).is_some() {
            return None;
        }
    }
    let mut flat = Flat {
        frags: &doc.fragments,
        vars,
        defaults,
        used_frags: HashSet::new(),
        used_vars: HashSet::new(),
        aliases: 0,
        directives: 0,
    };
    let mut root = Vec::new();
    flat.flatten(&op.selection_set.node, root_ty, &[], &mut root, 0)?;
    // graphql-ruby rejects unused fragments and variables, and undeclared ones.
    let declared: HashSet<String> = defs.keys().cloned().collect();
    if flat.used_frags.len() != doc.fragments.len() || flat.used_vars != declared {
        return no(|| "unused or undeclared fragment or variable".into());
    }
    Some(Op {
        mutation: op.ty == OperationType::Mutation,
        name,
        vars: defs,
        root,
        aliases: flat.aliases,
        directives: flat.directives,
        tokens: 0,
    })
}

// ---------------------------------------------------------------------------
// Matching the incoming document against a known one
// ---------------------------------------------------------------------------

enum Src {
    Key(String),
    Const(String),
    /// The object itself: an edge's `node`, read from `nodes`.
    Whole,
}

enum Test {
    /// `obj[key]` is a `__typename` in this set.
    Typename(String, HashSet<String>),
    /// `obj` has `key`, which only a fragment on the condition selects.
    Has(String),
    /// `obj[key]` is this type name: `key` is an aliased `__typename`
    /// that only fragments on object types select (`type: __typename`).
    Is(String, String),
}

impl Test {
    fn copy(&self) -> Test {
        match self {
            Test::Typename(k, set) => Test::Typename(k.clone(), set.clone()),
            Test::Has(k) => Test::Has(k.clone()),
            Test::Is(k, t) => Test::Is(k.clone(), t.clone()),
        }
    }
}

struct Group {
    key: String,
    pos: Pos,
    nullable: Vec<bool>,
    /// One per set of fragments the key sits in: the first whose tests hold
    /// gives the value; none holding leaves the key out. The `usize` is
    /// the first incoming selection of the key in those fragments: an
    /// object's keys follow the fields that apply to it, in document order.
    alts: Vec<(Vec<Test>, Src, usize)>,
    children: Option<Vec<Group>>,
    /// A connection the incoming document pages with its own `first`.
    page: Option<Page>,
}

/// `first: limit` on a connection the known document reads with the
/// default page size: its `lists` (`nodes`, `edges` keys) are cut to
/// `limit`.
struct Page {
    limit: usize,
    lists: Vec<String>,
}

/// graphql-tuning's `default_page_size` and `default_max_page_size`.
const DEFAULT_PAGE_SIZE: usize = 20;
const MAX_PAGE_SIZE: i64 = 100;

/// `first` (and the arguments besides it) when `sel` is a connection
/// paged only by a `first` that fits an `Int`. graphql-ruby caps it at the
/// max page size and reads a negative one as 0; a null one is the default.
fn first_only(sel: &Sel, vars: &Map<String, Value>) -> Option<(Vec<(String, GValue)>, Option<usize>)> {
    if !field_type(&sel.scope, &sel.name)?.ends_with("Connection") {
        return None;
    }
    let mut rest = Vec::new();
    let mut first = None;
    for (name, value) in &sel.args {
        match name.as_str() {
            "first" => first = Some(value),
            "last" | "before" => return None,
            _ => rest.push((name.clone(), value.clone())),
        }
    }
    let n = match first? {
        GValue::Number(n) => Some(n.as_i64()?),
        GValue::Null => None,
        GValue::Variable(v) => match vars.get(v.as_str()) {
            None | Some(Value::Null) => None,
            Some(n) => Some(n.as_i64()?),
        },
        _ => return None,
    };
    Some((rest, n.map(|n| n.clamp(0, MAX_PAGE_SIZE) as usize)))
}

/// What [`run`] needs: the known document to resolve and how to reshape its answer.
pub(super) struct Plan {
    pub known_op: String,
    pub known_text: String,
    pub known_hash: String,
    pub bindings: Option<Map<String, Value>>,
    pub mutation: bool,
    /// Field names after flattening fragments and evaluating include/skip.
    pub selected: HashSet<String>,
    root: Vec<Group>,
    /// Position in the known document -> position in the incoming one.
    locs: HashMap<(usize, usize), (usize, usize)>,
}

/// `paging`: the request's variables when Rails' default page sizes apply,
/// so a connection may take its own `first`.
fn compile(
    inc: &[Sel],
    known: &[Sel],
    locs: &mut HashMap<(usize, usize), (usize, usize)>,
    paging: Option<&Map<String, Value>>,
) -> Option<Vec<Group>> {
    // Incoming fields grouped by response key, in first-seen order.
    let mut order: Vec<&str> = Vec::new();
    let mut groups: HashMap<&str, Vec<&Sel>> = HashMap::new();
    for s in inc {
        if !groups.contains_key(s.key.as_str()) {
            order.push(&s.key);
        }
        groups.entry(&s.key).or_default().push(s);
    }
    let typename_key =
        known.iter().find(|k| k.name == "__typename" && k.conds.is_empty()).map(|k| k.key.clone());
    // `type: __typename` in each fragment: the object types it names
    let alias_typename = known
        .iter()
        .find(|k| {
            k.name == "__typename"
                && known.iter().filter(|o| o.key == k.key).all(|o| o.name == "__typename" && o.conds.len() == 1)
        })
        .map(|k| k.key.clone());
    let alias_names = |c: &str| {
        alias_typename.as_ref().filter(|a| {
            schema().get(c).is_some_and(|t| t.object)
                && known.iter().any(|o| &o.key == *a && o.conds.len() == 1 && o.conds[0] == c)
        })
    };
    let mut out = Vec::new();
    for key in order {
        let g = &groups[key];
        let first = g[0];
        // Same key twice must be the same field, unless each sits in a
        // fragment on its own object type (`title` and `title: displayName`),
        // where at most one applies. A field with a selection set must sit
        // in one set of fragments, or select the same fields in each.
        let mut cond_sets: Vec<&Vec<String>> = Vec::new();
        for s in g {
            if !cond_sets.contains(&&s.conds) {
                cond_sets.push(&s.conds);
            }
        }
        let differs = |a: &Sel, b: &Sel| a.name != b.name || a.args != b.args || a.sub != b.sub;
        let exclusive = || {
            let mut objects = Vec::new();
            cond_sets.iter().all(|conds| {
                let mut own = conds.iter().filter(|c| schema().get(*c).is_some_and(|t| t.object));
                match (own.next(), own.next()) {
                    (Some(o), None) if !objects.contains(&o) => {
                        objects.push(o);
                        true
                    }
                    _ => false,
                }
            })
        };
        if g.iter().any(|s| g.iter().any(|t| s.conds == t.conds && differs(s, t)))
            || (g.iter().any(|s| differs(s, first)) && (first.sub || !exclusive()))
            || (first.sub && cond_sets.len() > 1 && !g.iter().all(|s| same_selection(&s.children, &first.children)))
        {
            return no(|| format!("response key {key} selects different fields"));
        }
        let mut alts = Vec::new();
        let mut children = None;
        let mut page = None;
        for conds in cond_sets {
            let first = *g.iter().find(|s| &s.conds == conds)?;
            let ord = inc.iter().position(|s| s.key == key && &s.conds == conds)?;
            let mut tests = Vec::new();
            for c in conds {
                if let Some(tk) = &typename_key {
                    tests.push(Test::Typename(tk.clone(), schema().get(c)?.possible.clone()));
                    continue;
                }
                let w = known.iter().find(|w| {
                    w.conds.len() == 1
                        && &w.conds[0] == c
                        && known.iter().filter(|o| o.key == w.key).all(|o| o.conds == w.conds)
                });
                let Some(w) = w else {
                    if let Some(a) = alias_names(c) {
                        tests.push(Test::Is(a.clone(), c.clone()));
                        continue;
                    }
                    return no(|| format!("can't tell `... on {c}` apart at {key}"));
                };
                tests.push(Test::Has(w.key.clone()));
            }
            let scope = &g.iter().find(|s| &s.conds == conds)?.scope;
            let src = if first.name == "__typename" {
                match &typename_key {
                    Some(k) => Src::Key(k.clone()),
                    None if schema().get(scope)?.object => Src::Const(scope.clone()),
                    None if schema().get(scope)?.possible.len() == 1 => {
                        Src::Const(schema().get(scope)?.possible.iter().next()?.clone())
                    }
                    None => {
                        // An abstract field (`legacyNode`, `node`): the object
                        // type whose fragment's own field is in the answer.
                        let possible = &schema().get(scope)?.possible;
                        let mut seen: Vec<&String> = Vec::new();
                        for w in known.iter().filter(|w| w.conds.len() == 1) {
                            let x = &w.conds[0];
                            if seen.contains(&x)
                                || !possible.contains(x)
                                || !schema().get(x).is_some_and(|t| t.object)
                                || !known.iter().filter(|o| o.key == w.key).all(|o| o.conds == w.conds)
                            {
                                continue;
                            }
                            seen.push(x);
                            let mut t: Vec<Test> = tests.iter().map(Test::copy).collect();
                            t.push(Test::Has(w.key.clone()));
                            alts.push((t, Src::Const(x.clone()), ord));
                        }
                        for x in &possible.iter().collect::<Vec<_>>() {
                            if seen.contains(x) {
                                continue;
                            }
                            if let Some(a) = alias_names(x) {
                                seen.push(*x);
                                let mut t: Vec<Test> = tests.iter().map(Test::copy).collect();
                                t.push(Test::Is(a.clone(), (*x).clone()));
                                alts.push((t, Src::Const((*x).clone()), ord));
                            }
                        }
                        if seen.is_empty() {
                            return no(|| format!("__typename of abstract {scope}"));
                        }
                        // Resolvers also return the concrete type for objects
                        // outside the known document's fragments.
                        Src::Key("__typename".into())
                    }
                }
            } else {
                let same = |k: &&Sel, args: &[(String, GValue)]| {
                    k.name == first.name
                        && k.args == args
                        && k.sub == first.sub
                        && k.conds.iter().all(|c| conds.contains(c))
                };
                let mut k = known.iter().find(|k| same(k, &first.args));
                // A page size the known document leaves to the default: its
                // page is the start of the incoming one's, unless page info
                // (which depends on the cut) is selected.
                if k.is_none()
                    && let Some(vars) = paging
                    && let Some((rest, limit)) = first_only(first, vars)
                    && !g.iter().flat_map(|s| &s.children).any(|c| c.name == "pageInfo")
                    && let Some(found) = known.iter().find(|k| same(k, &rest))
                {
                    k = Some(found);
                    if let Some(limit) = limit {
                        let lists = known
                            .iter()
                            .filter(|o| o.key == found.key)
                            .flat_map(|o| &o.children)
                            .filter(|c| c.name == "nodes" || c.name == "edges")
                            .map(|c| c.key.clone())
                            .collect();
                        page = Some(Page { limit, lists });
                    }
                }
                let Some(k) = k else {
                    if let Some((nodes, wrapped)) = edges_from_nodes(g, known, conds, locs, paging) {
                        children = Some(wrapped);
                        alts.push((tests, Src::Key(nodes), ord));
                        continue;
                    }
                    return no(|| format!("known document has no {}{:?} at {key}", first.name, first.args));
                };
                for s in g.iter().filter(|s| &s.conds == conds) {
                    locs.entry((k.pos.line, k.pos.column)).or_insert((s.pos.line, s.pos.column));
                }
                if first.sub {
                    let inc_children: Vec<Sel> = g.iter().flat_map(|s| s.children.iter().cloned()).collect();
                    let known_children: Vec<Sel> =
                        known.iter().filter(|o| o.key == k.key).flat_map(|o| o.children.iter().cloned()).collect();
                    children = Some(compile(&inc_children, &known_children, locs, paging)?);
                }
                Src::Key(k.key.clone())
            };
            alts.push((tests, src, ord));
        }
        let nullable = schema().get(&first.scope)?.nullable.get(&first.name)
            .cloned().unwrap_or_else(|| vec![first.name == "__type"]);
        out.push(Group { key: key.to_string(), pos:first.pos, nullable, alts, children, page });
    }
    Some(out)
}

/// The same fields, arguments and fragments, in the same order.
fn same_selection(a: &[Sel], b: &[Sel]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| {
            x.key == y.key
                && x.name == y.name
                && x.args == y.args
                && x.conds == y.conds
                && x.sub == y.sub
                && same_selection(&x.children, &y.children)
        })
}

/// `edges { node { ... } }` on a connection the known document reads only
/// as `nodes { ... }`: each edge is `{node: <element>}`, in `nodes` order.
/// Returns the known `nodes` key and the edge's groups.
fn edges_from_nodes(
    g: &[&Sel],
    known: &[Sel],
    conds: &[String],
    locs: &mut HashMap<(usize, usize), (usize, usize)>,
    paging: Option<&Map<String, Value>>,
) -> Option<(String, Vec<Group>)> {
    let first = g[0];
    if first.name != "edges" || !first.args.is_empty() || !first.sub || !first.scope.ends_with("Connection") {
        return None;
    }
    let inc: Vec<&Sel> = g.iter().flat_map(|s| &s.children).collect();
    if !inc.iter().all(|c| c.name == "node" && c.args.is_empty() && c.conds.is_empty() && c.sub) {
        return None;
    }
    let nodes = known.iter().find(|k| {
        k.name == "nodes" && k.args.is_empty() && k.sub && k.conds.iter().all(|c| conds.contains(c))
    })?;
    let known_children: Vec<Sel> =
        known.iter().filter(|o| o.key == nodes.key).flat_map(|o| o.children.iter().cloned()).collect();
    let edge = field_type(&first.scope, "edges")?;
    let nullable = schema().get(&edge)?.nullable.get("node").cloned()?;
    let mut keys: Vec<&str> = Vec::new();
    for c in &inc {
        if !keys.contains(&c.key.as_str()) {
            keys.push(&c.key);
        }
    }
    let mut out = Vec::new();
    for (ord, key) in keys.into_iter().enumerate() {
        let same: Vec<&&Sel> = inc.iter().filter(|c| c.key == key).collect();
        let children: Vec<Sel> = same.iter().flat_map(|c| c.children.iter().cloned()).collect();
        out.push(Group {
            key: key.to_string(),
            pos: same[0].pos,
            nullable: nullable.clone(),
            alts: vec![(Vec::new(), Src::Whole, ord)],
            children: Some(compile(&children, &known_children, locs, paging)?),
            page: None,
        });
    }
    Some((nodes.key.clone(), out))
}

/// Plans `incoming` against each `(hash, text)` known document; the first
/// one it is a projection of wins. Known documents with the same operation
/// name are tried first.
/// `CanvasAntiabuseAnalyzer`'s and graphql-ruby's limits: aliases, field
/// directives, query tokens.
#[derive(Clone, Copy)]
pub(super) struct Limits {
    pub aliases: usize,
    pub directives: usize,
    pub tokens: usize,
}

impl Limits {
    /// The `graphql_tuning` plugin's default settings.
    pub const DEFAULT: Limits = Limits { aliases: 20, directives: 5, tokens: 5_000 };
}

/// `limits`: Rails' settings, or `None` when they aren't known; then the
/// incoming document may count no more than the known one, which passed them.
pub(super) fn plan(
    incoming: &str,
    op_name: &str,
    vars: &Map<String, Value>,
    known: &[(String, String)],
    limits: Option<Limits>,
) -> Option<Plan> {
    no::<()>(|| "parse".into());
    let doc = async_graphql_parser::parse_query(incoming).ok()?;
    let op_filter = (!op_name.is_empty()).then_some(op_name);
    no::<()>(|| "operation".into());
    let mut inc = flatten_op(&doc, op_filter, vars)?;
    inc.tokens = token_count(incoming);
    plan_fields(&inc, op_name, vars, known, limits)
}

fn plan_fields(
    inc: &Op, op_name: &str, vars: &Map<String, Value>, known: &[(String, String)], limits: Option<Limits>,
) -> Option<Plan> {
    let mut first_why = None;
    let mut cands: Vec<(String, &String, &String)> = known
        .iter()
        .map(|(h, t)| (super::doc::declared_operation_name(t).unwrap_or_default(), h, t))
        .collect();
    cands.sort_by(|a, b| ((a.0 != op_name), &a.0, a.2).cmp(&((b.0 != op_name), &b.0, b.2)));
    fn names(sels: &[Sel], out: &mut HashSet<String>) {
        for s in sels {
            out.insert(s.name.clone());
            names(&s.children, out);
        }
    }
    let mut needed = HashSet::new();
    names(&inc.root, &mut needed);
    needed.remove("__typename");
    let mut selected = needed.clone();
    if selected.contains("edges") {
        selected.insert("nodes".into());
    }
    for (_, hash, text) in cands {
        // A known document must at least spell every field the incoming one selects.
        // (`edges` may be read from `nodes`: [`edges_from_nodes`])
        if !needed.iter().all(|n| text.contains(n.as_str()) || (n == "edges" && text.contains("nodes"))) {
            continue;
        }
        let Some(kdoc) = parsed(text) else { continue };
        let Some(mut kop) = flatten_op(&kdoc, None, vars) else { continue };
        kop.tokens = token_count(text);
        if kop.mutation != inc.mutation {
            continue;
        }
        let l = limits.unwrap_or(Limits { aliases: kop.aliases, directives: kop.directives, tokens: kop.tokens });
        if inc.aliases > l.aliases || inc.directives > l.directives || inc.tokens > l.tokens {
            continue;
        }
        let same_name = kop.name.as_deref() == Some(op_name);
        let paging = limits.is_some().then_some(vars);
        let p = plan_one(inc, &kop, paging);
        if p.is_none() && same_name && first_why.is_none() {
            first_why = Some(why());
        }
        let resolved = p.map(|plan| (plan, None)).or_else(|| {
            bind_root(inc, &kop, vars, paging).map(|(plan, values)| (plan, Some(values)))
        });
        if let Some((p, bindings)) = resolved {
            return Some(Plan {
                bindings,
                known_op: kop.name.unwrap_or_default(),
                known_text: text.clone(),
                known_hash: hash.clone(),
                mutation: inc.mutation,
                selected,
                root: p.0,
                locs: p.1,
            });
        }
    }
    let w = first_why.unwrap_or_else(|| "no known document fits".into());
    no(|| w)
}

/// Entries [`parsed`] keeps: every known document plus recent request
/// documents (the cursor and complexity checks parse those too).
const PARSED_CACHE_MAX: usize = 2048;

/// Known documents parse once. Clients can send any number of distinct
/// documents, so a full cache starts over rather than grow.
fn parsed(text: &str) -> Option<std::sync::Arc<ExecutableDocument>> {
    static CACHE: OnceLock<std::sync::Mutex<HashMap<String, Option<std::sync::Arc<ExecutableDocument>>>>> = OnceLock::new();
    let mut c = CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    if c.len() >= PARSED_CACHE_MAX && !c.contains_key(text) {
        c.clear();
    }
    c.entry(text.to_string())
        .or_insert_with(|| async_graphql_parser::parse_query(text).ok().map(std::sync::Arc::new))
        .clone()
}

type Compiled = (Vec<Group>, HashMap<(usize, usize), (usize, usize)>);

/// A client may supply a root argument inline or name its variable
/// differently. Bind by argument name, leaving the document used for
/// variable errors untouched. Nested arguments must still match exactly.
fn bind_root(
    inc: &Op,
    known: &Op,
    vars: &Map<String, Value>,
    paging: Option<&Map<String, Value>>,
) -> Option<(Compiled, Map<String, Value>)> {
    if inc.mutation != known.mutation || inc.directives != 0 || known.directives != 0 {
        return None;
    }
    let [requested] = inc.root.as_slice() else { return None };
    let [target] = known.root.as_slice() else { return None };
    if requested.name != target.name || requested.args.len() != target.args.len() {
        return None;
    }
    let mut adjusted = inc.clone();
    let mut bindings = Map::new();
    let mut declarations = HashMap::new();
    let mut consumed = HashSet::new();
    // Relay clients may pass a single typed input variable to an operation
    // whose UI document spells out input: { field: $variable, ... }.
    if inc.mutation
        && let [(_, GValue::Variable(input))] = requested.args.as_slice()
        && let [(arg, GValue::Object(template))] = target.args.as_slice()
        && arg == "input" && requested.args[0].0 == *arg
    {
        let (declared, default, loc) = inc.vars.get(input.as_str())?;
        let schema = super::introspection::schema();
        let mutation = schema["data"]["__schema"]["types"].as_array()?.iter().find(|t| t["name"] == "Mutation")?;
        let field = mutation["fields"].as_array()?.iter().find(|f| f["name"] == requested.name)?;
        let arg = field["args"].as_array()?.iter().find(|a| a["name"] == "input")?;
        let ty = &arg["type"];
        if ty["kind"] != "NON_NULL" || ty["ofType"]["kind"] != "INPUT_OBJECT"
            || declared != &format!("{}!", ty["ofType"]["name"].as_str()?) || default.is_some()
        {
            return None;
        }
        // The caller validates the original variable, including nested
        // fields and required inputs, before dispatch. Only project keys
        // the target mutation actually passes to its resolver.
        let input = vars.get(input.as_str())?.as_object()?;
        if !input.keys().all(|k| template.contains_key(k.as_str())) {
            return None;
        }
        for (k, target) in template {
            let GValue::Variable(var) = target else { return None };
            let (ty, default, _) = known.vars.get(var.as_str())?;
            if default.is_some() || declarations.insert(var.to_string(), (ty.clone(), None, *loc)).is_some() {
                return None;
            }
            if let Some(value) = input.get(k.as_str()) {
                bindings.insert(var.to_string(), value.clone());
            } else if ty.ends_with('!') {
                return None;
            }
        }
        if inc.vars.len() != 1 || known.vars.len() != declarations.len() {
            return None;
        }
        adjusted.vars = declarations;
        adjusted.root[0].args = target.args.clone();
        return Some((plan_one(&adjusted, known, paging)?, bindings));
    }
    // Match input objects by key. A missing key can only omit an
    // optional variable in the registered document. Never discard an
    // extra client field, in particular one changing a mutation.
    fn pairs<'a>(value: &'a GValue, expected: &'a GValue, out: &mut Vec<(&'a GValue, &'a GValue)>) -> Option<()> {
        match (value, expected) {
            (GValue::Object(given), GValue::Object(template)) => {
                for (k, v) in given {
                    pairs(v, template.get(k)?, out)?;
                }
                for (k, v) in template {
                    if !given.contains_key(k) && !matches!(v, GValue::Variable(_)) {
                        return None;
                    }
                }
            }
            (GValue::List(given), GValue::List(template)) if given.len() == template.len() => {
                for (v, t) in given.iter().zip(template) {
                    pairs(v, t, out)?;
                }
            }
            _ => out.push((value, expected)),
        }
        Some(())
    }
    let mut leaves = Vec::new();
    for ((arg, value), (key, expected)) in requested.args.iter().zip(&target.args) {
        if arg != key {
            return None;
        }
        pairs(value, expected, &mut leaves)?;
    }
    for (value, expected) in leaves {
        let GValue::Variable(to) = expected else {
            if value != expected {
                return None;
            }
            continue;
        };
        let (ty, default, pos) = known.vars.get(to.as_str())?;
        let (value, location) = match value {
            GValue::Variable(from) => {
                let (src_ty, src_default, src_pos) = inc.vars.get(from.as_str())?;
                if src_ty != ty || src_default != default {
                    return None;
                }
                consumed.insert(from.to_string());
                (vars.get(from.as_str()).cloned(), *src_pos)
            }
            literal => (Some(super::variables::literal(ty, literal)?), *pos),
        };
        if declarations.insert(to.to_string(), (ty.clone(), default.clone(), location)).is_some() {
            return None;
        }
        if let Some(value) = value {
            bindings.insert(to.to_string(), value);
        }
    }
    // Root variables used at a second argument site cannot be renamed
    // independently there. Only bind operations whose variables are all
    // at the root.
    fn nested_vars(fields: &[Sel], out: &mut HashSet<String>) {
        for s in fields {
            for (_, v) in &s.args {
                collect_vars(v, out);
            }
            nested_vars(&s.children, out);
        }
    }
    // A page size of the request's own (`first: $n`) stays declared:
    // [`plan_one`] lets it through and `compile` cuts to it.
    let page_vars: Vec<String> = inc
        .vars
        .iter()
        .filter(|(n, (ty, _, _))| {
            paging.is_some()
                && matches!(ty.as_str(), "Int" | "Int!")
                && !consumed.contains(n.as_str())
                && !known.vars.contains_key(n.as_str())
                && only_first(&inc.root, n)
        })
        .map(|(n, _)| n.clone())
        .collect();
    let mut nested = HashSet::new();
    nested_vars(&requested.children, &mut nested);
    nested.retain(|n| !page_vars.contains(n));
    if !nested.is_empty() || consumed.len() + page_vars.len() != inc.vars.len() {
        return None;
    }
    nested_vars(&target.children, &mut nested);
    if nested.iter().any(|name| declarations.contains_key(name)) {
        return None;
    }
    for n in page_vars {
        let decl = inc.vars[&n].clone();
        declarations.insert(n, decl);
    }
    adjusted.vars = declarations;
    adjusted.root[0].args = target.args.clone();
    Some((plan_one(&adjusted, known, paging)?, bindings))
}

/// `$var` appears only as some field's `first` argument.
fn only_first(sels: &[Sel], var: &str) -> bool {
    sels.iter().all(|s| {
        s.args.iter().all(|(name, value)| {
            if name == "first" && matches!(value, GValue::Variable(v) if v.as_str() == var) {
                return true;
            }
            let mut used = HashSet::new();
            collect_vars(value, &mut used);
            !used.contains(var)
        }) && only_first(&s.children, var)
    })
}

fn plan_one(inc: &Op, known: &Op, paging: Option<&Map<String, Value>>) -> Option<Compiled> {
    // Depth and complexity can't grow in a projection.
    let mut locs = HashMap::new();
    // Variables: the same declaration for each incoming one, and no
    // required known one the request may lack.
    for (n, (ty, default, pos)) in &inc.vars {
        let Some((kty, kdefault, kpos)) = known.vars.get(n) else {
            // a page size of the request's own, which compile cuts to
            if paging.is_some() && matches!(ty.as_str(), "Int" | "Int!") && only_first(&inc.root, n) {
                continue;
            }
            return no(|| format!("no variable ${n}"));
        };
        if ty != kty || default != kdefault {
            return no(|| format!("variable ${n} declared differently"));
        }
        locs.insert((kpos.line, kpos.column), (pos.line, pos.column));
    }
    for (n, (ty, default, _)) in &known.vars {
        if !inc.vars.contains_key(n) && ty.ends_with('!') && default.is_none() {
            return no(|| format!("required known variable ${n} missing"));
        }
    }
    let root = compile(&inc.root, &known.root, &mut locs, paging)?;
    Some((root, locs))
}

// ---------------------------------------------------------------------------
// Reshaping the known answer
// ---------------------------------------------------------------------------

/// The known answer has a shape the plan didn't expect.
#[derive(Debug)]
pub(super) struct Miss(pub &'static str);

fn holds(t: &Test, obj: &Map<String, Value>) -> Result<bool, Miss> {
    match t {
        Test::Typename(k, set) => {
            let tn = obj.get(k).and_then(Value::as_str).ok_or(Miss("typename"))?;
            Ok(set.contains(tn))
        }
        Test::Has(k) => Ok(obj.contains_key(k)),
        Test::Is(k, t) => Ok(obj.get(k).and_then(Value::as_str) == Some(t.as_str())),
    }
}

fn project_obj(groups: &[Group], obj: &Map<String, Value>) -> Result<Map<String, Value>, Miss> {
    let mut out = Vec::new();
    for g in groups {
        let mut src = None;
        for (tests, s, ord) in &g.alts {
            let mut ok = true;
            for t in tests {
                ok &= holds(t, obj)?;
            }
            if ok {
                src = Some((s, *ord));
                break;
            }
        }
        let Some((src, ord)) = src else { continue };
        let v = match src {
            Src::Const(s) => Value::String(s.clone()),
            Src::Whole => match &g.children {
                Some(ch) => Value::Object(project_obj(ch, obj)?),
                None => return Err(Miss("whole object without a selection")),
            },
            Src::Key(k) => {
                let v = obj.get(k).ok_or(Miss("missing key"))?;
                let cut;
                let v = match &g.page {
                    Some(page) => {
                        cut = page.cut(v)?;
                        &cut
                    }
                    None => v,
                };
                match &g.children {
                    Some(ch) => project_value(ch, v)?,
                    None => v.clone(),
                }
            }
        };
        out.push((ord, g.key.clone(), v));
    }
    out.sort_by_key(|(ord, _, _)| *ord);
    Ok(out.into_iter().map(|(_, k, v)| (k, v)).collect())
}

impl Page {
    /// The connection with each list cut to `limit`. A full default page
    /// may stop short of what `limit` asks for.
    fn cut(&self, conn: &Value) -> Result<Value, Miss> {
        let mut conn = conn.clone();
        for key in &self.lists {
            let Some(list) = conn.get_mut(key).and_then(Value::as_array_mut) else { continue };
            if self.limit > list.len() && list.len() >= DEFAULT_PAGE_SIZE {
                return Err(Miss("page larger than the known document's"));
            }
            list.truncate(self.limit);
        }
        Ok(conn)
    }
}

fn project_value(groups: &[Group], v: &Value) -> Result<Value, Miss> {
    match v {
        Value::Null => Ok(Value::Null),
        Value::Array(a) => a.iter().map(|x| project_value(groups, x)).collect::<Result<_, _>>().map(Value::Array),
        Value::Object(o) => project_obj(groups, o).map(Value::Object),
        _ => Err(Miss("leaf where an object was selected")),
    }
}

/// A resolver may serve several aliases at any level of the document.
/// Every selected occurrence owns its error location and null boundary.
#[derive(Clone, Default)]
struct ErrorTarget {
    path: Vec<Value>,
    nullable: usize,
    pos: Option<Pos>,
}

fn error_targets(
    groups: &[Group],
    path: &[Value],
    current: ErrorTarget,
    out: &mut Vec<ErrorTarget>,
) -> Result<(), Miss> {
    let Some((key, rest)) = path.split_first() else {
        out.push(current);
        return Ok(());
    };
    let key = key.as_str().ok_or(Miss("error path"))?;
    for group in groups {
        // an edge's `node` is the element itself: no key in the known path
        let whole = group.alts.iter().any(|(_, src, _)| matches!(src, Src::Whole));
        if !whole && !group.alts.iter().any(|(_, src, _)| matches!(src, Src::Key(k) if k == key)) {
            continue;
        }
        let mut target = current.clone();
        target.pos = Some(group.pos);
        target.path.push(Value::String(group.key.clone()));
        let mut tail = if whole { path } else { rest };
        // Each list index has its own nullability inside the field.
        for (depth, nullable) in group.nullable.iter().enumerate() {
            if depth > 0 {
                let Some((index, more)) = tail.split_first().filter(|(v, _)| v.is_u64()) else { break };
                target.path.push(index.clone());
                tail = more;
            }
            if *nullable {
                target.nullable = target.path.len();
            }
        }
        error_targets(group.children.as_deref().unwrap_or_default(), tail, target, out)?;
    }
    Ok(())
}

/// What `doc` selects below the fields at `path` (response keys from the
/// root), cut from `value`: an answer keyed by response key or field name
/// that holds every selected field and every `__typename`. Keys, order and fragments follow
/// `doc`. For a resolver that answers a superset of a registered document.
pub(super) fn select(doc: &str, vars: &Map<String, Value>, path: &[&str], value: &Value) -> Result<Value, String> {
    let parsed = parsed(doc).ok_or("select: parse")?;
    let op = flatten_op(&parsed, None, vars).ok_or("select: flatten")?;
    let mut sels = &op.root;
    for key in path {
        sels = &sels.iter().find(|s| s.key == *key).ok_or("select: path")?.children;
    }
    select_value(sels, value)
}

fn select_value(sels: &[Sel], v: &Value) -> Result<Value, String> {
    match v {
        Value::Null => Ok(Value::Null),
        Value::Array(a) => a.iter().map(|x| select_value(sels, x)).collect::<Result<_, _>>().map(Value::Array),
        Value::Object(o) => {
            let typename = o.get("__typename").and_then(Value::as_str);
            let mut out = Map::new();
            for s in sels {
                let applies = s.conds.iter().all(|c| {
                    typename.is_none_or(|t| schema().get(c).is_some_and(|ti| ti.possible.contains(t)))
                });
                if !applies {
                    continue;
                }
                // builders key their answers like the document they were written for,
                // which uses the same aliases as the UI fragments
                let field = o.get(&s.key).or_else(|| o.get(&s.name))
                    .ok_or_else(|| format!("select: no {}.{}", s.scope, s.name))?;
                let field = if s.sub { select_value(&s.children, field)? } else { field.clone() };
                out.insert(s.key.clone(), field);
            }
            Ok(Value::Object(out))
        }
        _ => Err("select: leaf where an object was selected".into()),
    }
}

fn null_at(mut value: &mut Value, path: &[Value]) {
    for segment in path {
        let next = if let Some(index) = segment.as_u64() {
            value.get_mut(index as usize)
        } else if let Some(name) = segment.as_str() {
            value.get_mut(name)
        } else {
            None
        };
        // A previous error may already have nulled an ancestor.
        let Some(next) = next else { return };
        value = next;
    }
    *value = Value::Null;
}

impl Plan {
    pub(super) fn reshape(&self, body: &Value) -> Result<Value, Miss> {
        let mut out = body.as_object().ok_or(Miss("body"))?.clone();
        if let Some(data) = out.get_mut("data") {
            *data = match data {
                Value::Null => Value::Null,
                Value::Object(obj) => Value::Object(project_obj(&self.root, obj)?),
                _ => return Err(Miss("data")),
            };
        }
        if let Some(errors) = body.get("errors") {
            let mut mapped = Vec::new();
            let mut cancelled = Vec::<Vec<Value>>::new();
            for error in errors.as_array().ok_or(Miss("errors"))? {
                let obj = error.as_object().ok_or(Miss("error"))?;
                let mut targets = Vec::new();
                if let Some(path) = obj.get("path") {
                    error_targets(&self.root, path.as_array().ok_or(Miss("error path"))?,
                                  ErrorTarget::default(), &mut targets)?;
                } else {
                    // Variable validation errors have a location but no response path.
                    targets.push(ErrorTarget::default());
                }
                for target in targets {
                    let mut item = obj.clone();
                    if target.pos.is_some() {
                        // A non-null failure cancels the unresolved siblings
                        // below the nullable ancestor, including aliases.
                        if cancelled.iter().any(|path| target.path.starts_with(path)) {
                            continue;
                        }
                        if target.nullable < target.path.len() {
                            cancelled.push(target.path[..target.nullable].to_vec());
                        }
                        if let Some(data) = out.get_mut("data") {
                            null_at(data, &target.path[..target.nullable]);
                        }
                        item.insert("path".into(), Value::Array(target.path));
                    }
                    if let Some(locs) = obj.get("locations") {
                        let list = locs.as_array().ok_or(Miss("locations"))?;
                        let mut translated = Vec::new();
                        for loc in list {
                            let (line, column) = if let Some(pos) = target.pos.filter(|_| list.len() == 1) {
                                (pos.line, pos.column)
                            } else {
                                let line = loc["line"].as_u64().ok_or(Miss("location"))? as usize;
                                let column = loc["column"].as_u64().ok_or(Miss("location"))? as usize;
                                *self.locs.get(&(line, column)).ok_or(Miss("unmapped location"))?
                            };
                            translated.push(serde_json::json!({"line":line,"column":column}));
                        }
                        item.insert("locations".into(), Value::Array(translated));
                    }
                    mapped.push(Value::Object(item));
                }
            }
            // No selection in this document requested a failing field.
            if mapped.is_empty() {
                out.remove("errors");
            } else {
                out.insert("errors".into(), Value::Array(mapped));
            }
        }
        Ok(Value::Object(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const KNOWN: &str = "\n  query GetCourseName($courseId: ID!) {\n    legacyNode(_id: $courseId, type: Course) {\n      ... on Course {\n        _id\n        name\n      }\n    }\n  }\n";

    fn known() -> Vec<(String, String)> {
        vec![("h".into(), KNOWN.into())]
    }

    fn vars() -> Map<String, Value> {
        json!({"courseId": "1"}).as_object().unwrap().clone()
    }

    fn answer() -> Value {
        json!({"data": {"legacyNode": {"_id": "1", "name": "Bio"}}})
    }

    #[test]
    fn reshapes_aliases_order_and_typename() {
        let known = "query GetCourseNameA($courseId: ID!) { c: legacyNode(_id: $courseId, type: Course) { ... on Course { id: _id name } } }";
        let q = "query GetCourseNameA($courseId: ID!) { x: legacyNode(type: Course, _id: $courseId) { ...F } }\nfragment F on Course { name __typename y: _id }";
        let p = plan(q, "GetCourseNameA", &vars(), &[("h".into(), known.into())], Some(Limits::DEFAULT)).expect("plan");
        let ans = json!({"data": {"c": {"id": "1", "name": "Bio"}}});
        assert_eq!(p.reshape(&ans).unwrap().to_string(), json!({"data": {"x": {"name": "Bio", "__typename": "Course", "y": "1"}}}).to_string());
    }

    #[test]
    fn no_more_aliases_than_the_known_document() {
        // Rails' CanvasAntiabuseAnalyzer limit is a setting; the known document passes it.
        let q = "query GetCourseName($courseId: ID!) { c: legacyNode(_id: $courseId, type: Course) { ... on Course { name } } }";
        assert!(plan(q, "GetCourseName", &vars(), &known(), None).is_none());
        assert!(plan(q, "GetCourseName", &vars(), &known(), Some(Limits::DEFAULT)).is_some());
        let many = Limits { aliases: 0, ..Limits::DEFAULT };
        assert!(plan(q, "GetCourseName", &vars(), &known(), Some(many)).is_none());
    }

    #[test]
    fn typename_of_an_abstract_field_from_a_witness() {
        let q = "query GetCourseName($courseId: ID!) { legacyNode(_id: $courseId, type: Course) { __typename ... on Course { name } } }";
        let p = plan(q, "GetCourseName", &vars(), &known(), None).expect("plan");
        let want = json!({"data": {"legacyNode": {"__typename": "Course", "name": "Bio"}}});
        assert_eq!(p.reshape(&answer()).unwrap().to_string(), want.to_string());
        assert_eq!(p.reshape(&json!({"data": {"legacyNode": null}})).unwrap(), json!({"data": {"legacyNode": null}}));
        // A different type carries its name outside the Course fragment.
        let other = json!({"data": {"legacyNode": {"__typename":"User"}}});
        assert_eq!(p.reshape(&other).unwrap(), other);
    }

    #[test]
    fn introspection_root_fields() {
        let k = "query P { __type(name: \"PreferredLanguageType\") { name enumValues { name description } } }";
        let q = "query P { __type(name: \"PreferredLanguageType\") { enumValues { name } } }";
        let p = plan(q, "P", &Map::new(), &[("h".into(), k.into())], None).expect("plan");
        let ans = json!({"data": {"__type": {"name": "X", "enumValues": [{"name": "en", "description": "d"}]}}});
        assert_eq!(p.reshape(&ans).unwrap(), json!({"data": {"__type": {"enumValues": [{"name": "en"}]}}}));
    }

    #[test]
    fn same_document_reshapes_to_itself() {
        let p = plan(KNOWN, "GetCourseName", &vars(), &known(), None).expect("plan");
        assert_eq!(p.reshape(&answer()).unwrap(), answer());
    }

    #[test]
    fn unknown_field_or_argument_is_not_planned() {
        let extra = "query GetCourseName($courseId: ID!) { legacyNode(_id: $courseId, type: Course) { ... on Course { name courseCode } } }";
        assert!(plan(extra, "GetCourseName", &vars(), &known(), None).is_none());
        let arg = "query GetCourseName { legacyNode(_id: \"1\", type: Course) { ... on Course { name } } }";
        let p = plan(arg, "GetCourseName", &vars(), &known(), None).unwrap();
        assert_eq!(p.bindings.unwrap()["courseId"], "1");
        let renamed = KNOWN.replace("courseId", "input");
        let values = json!({"input": "20", "courseId": "99"});
        let p = plan(&renamed, "GetCourseName", values.as_object().unwrap(), &known(), None).unwrap();
        assert_eq!(p.bindings.unwrap()["courseId"], "20");
        let invalid = arg.replace("\"1\"", "true");
        assert!(plan(&invalid, "GetCourseName", &vars(), &known(), None).is_none());
    }

    #[test]
    fn validation_errors_are_not_planned() {
        let unused = "query GetCourseName($courseId: ID!, $x: Int) { legacyNode(_id: $courseId, type: Course) { ... on Course { name } } }";
        assert!(plan(unused, "GetCourseName", &vars(), &known(), None).is_none());
        let frag = "query GetCourseName($courseId: ID!) { legacyNode(_id: $courseId, type: Course) { ... on Course { name } } } fragment X on Course { name }";
        assert!(plan(frag, "GetCourseName", &vars(), &known(), None).is_none());
        let wrong_ty = "query GetCourseName($courseId: ID) { legacyNode(_id: $courseId, type: Course) { ... on Course { name } } }";
        assert!(plan(wrong_ty, "GetCourseName", &vars(), &known(), None).is_none());
    }

    #[test]
    fn fragment_on_another_type_uses_a_witness() {
        // `legacyNode` is a Node: `... on Assignment` can't be told apart
        // from `... on Course` without a `__typename` or a witness field.
        let q = "query GetCourseName($courseId: ID!) { legacyNode(_id: $courseId, type: Course) { ... on Course { name } } }";
        let p = plan(q, "GetCourseName", &vars(), &known(), None).expect("plan");
        assert_eq!(p.reshape(&answer()).unwrap(), json!({"data": {"legacyNode": {"name": "Bio"}}}));
        assert_eq!(p.reshape(&json!({"data": {"legacyNode": {}}})).unwrap(), json!({"data": {"legacyNode": {}}}));
    }

    #[test]
    fn selected_errors_bubble_for_each_alias_of_their_own_field() {
        let text = "query Q($courseId:ID!) { legacyNode(type:User,_id:$courseId) { ... on User { _id enrollments(courseId:$courseId){ state } } } }";
        let docs = [("h".into(),text.into())];
        let query = "query Q($courseId:ID!) {
          a:legacyNode(type:User,_id:$courseId) { ... on User { _id } }
          b:legacyNode(type:User,_id:$courseId) { ... on User { e:enrollments(courseId:$courseId){state} x:enrollments(courseId:$courseId){state} } }
          c:legacyNode(type:User,_id:$courseId) { ... on User { x:enrollments(courseId:$courseId){state} } }
        }";
        let p = plan(query,"Q",&vars(),&docs,Some(Limits::DEFAULT)).unwrap();
        let response = json!({"data":{"legacyNode":{"_id":"5","enrollments":null}},
            "errors":[{"path":["legacyNode","enrollments"],"locations":[{"line":1,"column":1}],"message":"invalid"}]});
        let out = p.reshape(&response).unwrap();
        assert_eq!(out["data"], json!({"a":{"_id":"5"},"b":null,"c":null}));
        assert_eq!(out["errors"][0]["path"],json!(["b","e"]));
        assert_eq!(out["errors"][0]["locations"][0]["line"],3);
        assert_eq!(out["errors"][1]["path"],json!(["c","x"]));
        assert_eq!(out["errors"][1]["locations"][0]["line"],4);
        let one = "query Q($courseId:ID!) { legacyNode(type:User,_id:$courseId) { ... on User { _id } } }";
        let p = plan(one,"Q",&vars(),&docs,Some(Limits::DEFAULT)).unwrap();
        assert_eq!(p.reshape(&response).unwrap(),json!({"data":{"legacyNode":{"_id":"5"}}}));
    }

    #[test]
    fn error_locations_and_paths_follow_the_incoming_document() {
        let q = "query GetCourseName(\n  $courseId: ID!) { legacyNode(_id: $courseId, type: Course) { ... on Course { name } } }";
        let p = plan(q, "GetCourseName", &vars(), &known(), None).expect("plan");
        let err = json!({"errors": [{"message": "Variable $courseId of type ID! was provided invalid value",
            "locations": [{"line": 2, "column": 23}]}]});
        let out = p.reshape(&err).unwrap();
        assert_eq!(out["errors"][0]["locations"], json!([{"line": 2, "column": 3}]));
        let err = json!({"errors": [{"message": "x", "locations": [{"line": 3, "column": 5}], "path": ["legacyNode"]}],
            "data": {"legacyNode": null}});
        let out = p.reshape(&err).unwrap();
        assert_eq!(out["errors"][0]["path"], json!(["legacyNode"]));
        assert_eq!(out["errors"][0]["locations"], json!([{"line": 2, "column": 21}]));
        assert_eq!(out["data"], json!({"legacyNode": null}));
    }

    #[test]
    fn include_and_skip() {
        let known = "query Q($courseId: ID!, $b: Boolean!) { legacyNode(_id: $courseId, type: Course) { ... on Course { name @include(if: $b) _id } } }";
        let k = [("h".into(), known.into())];
        let mut v = vars();
        v.insert("b".into(), json!(false));
        let ans = json!({"data": {"legacyNode": {"_id": "1"}}});
        let q = "query Q($courseId: ID!, $b: Boolean!) { legacyNode(_id: $courseId, type: Course) { ... on Course { _id name @include(if: $b) } } }";
        let p = plan(q, "Q", &v, &k, None).expect("plan");
        assert_eq!(p.reshape(&ans).unwrap(), json!({"data": {"legacyNode": {"_id": "1"}}}));
        assert!(!p.selected.contains("name"));
        assert!(p.selected.contains("_id"));
        // Selecting `name` where the known document skips it isn't a projection.
        let q = "query Q($courseId: ID!, $b: Boolean!) { legacyNode(_id: $courseId, type: Course) { ... on Course { _id name @skip(if: $b) } } }";
        assert!(plan(q, "Q", &v, &k, None).is_none());
    }

    /// `GX_VARIANTS=<variants.py output> cargo test ... variants -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn variants() {
        let Ok(path) = std::env::var("GX_VARIANTS") else { return };
        super::super::warm();
        let known = super::super::doc::known_docs();
        let (mut ok, mut bad) = (0, 0);
        for line in std::fs::read_to_string(path).unwrap().lines() {
            let v: Value = serde_json::from_str(line).unwrap();
            let mut vars = Map::new();
            for p in v["vars"].as_array().unwrap() {
                vars.insert(p[0].as_str().unwrap().into(), json!("1"));
            }
            let op = v["op"].as_str().unwrap();
            match plan(v["doc"].as_str().unwrap(), op, &vars, &known, Some(Limits::DEFAULT)) {
                Some(_) => ok += 1,
                None => {
                    bad += 1;
                    println!("NO {op} {} {}", v["kind"], why());
                }
            }
        }
        println!("planned {ok}, not {bad}");
    }
}
#[cfg(test)]
mod binding_tests {
    use super::*;
    use serde_json::json;

    fn labels(doc: &str, vars: Value) -> Option<Value> {
        let target = "mutation CreateUserInboxLabel($names:[String!]!) { createUserInboxLabel(input:{names:$names}) { inboxLabels } }";
        let candidates = [("labels".to_owned(), target.to_owned())];
        let p = plan(doc, "", vars.as_object()?, &candidates, Some(Limits::DEFAULT))?;
        Some(Value::Object(p.bindings?))
    }

    #[test]
    fn binds_nested_literals_and_typed_inputs() {
        let doc = r#"mutation { createUserInboxLabel(input:{names:["Lab"]}) { inboxLabels } }"#;
        assert_eq!(labels(doc, json!({})), Some(json!({"names":["Lab"]})));
        let typed = "mutation Change($arg: CreateUserInboxLabelInput!) { createUserInboxLabel(input:$arg) { inboxLabels } }";
        assert_eq!(labels(typed, json!({"arg":{"names":["Lab"]}})), Some(json!({"names":["Lab"]})));
        assert_eq!(labels(typed, json!({"arg":{"names":["Lab"],"extra":true}})), None);
        assert_eq!(labels(&typed.replace("CreateUserInboxLabelInput", "DeleteUserInboxLabelInput"), json!({"arg":{"names":["Lab"]}})), None);
    }

    #[test]
    fn rejects_bad_literals_before_dispatch() {
        for input in ["{}", "{names:[false]}", "{names:[null]}", "{names:[Blue]}", r#"{names:["Lab"], extra:true}"#] {
            let doc = format!("mutation {{ createUserInboxLabel(input:{input}) {{ inboxLabels }} }}");
            assert_eq!(labels(&doc, json!({})), None, "{doc}");
        }
    }
}
