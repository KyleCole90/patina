//! graphql-ruby's `max_complexity` check (`Analysis::QueryComplexity`,
//! legacy cost mode, which Canvas runs because it sets no mode).
//!
//! Every field costs 1 plus its children. A connection multiplies the
//! cost of what it selects per item by `first`/`last` as the client sent
//! them, uncapped, or by the default page size. So a registered document
//! can exceed the limit with large page-size variables, and Rails then
//! answers only the error, before any resolver runs.

use super::*;

/// The `graphql_tuning` plugin's `default_page_size`.
const DEFAULT_PAGE_SIZE: i64 = 20;

/// The `graphql_tuning` plugin's `max_complexity`.
pub(in super::super) const MAX_COMPLEXITY: i64 = 375_000;

/// One `ScopedTypeComplexity`: a response key under one parent type.
struct Scope<'a> {
    field_type: String,
    nodes: Vec<&'a async_graphql_parser::types::Field>,
    children: ByType<'a>,
}

/// Parent type -> response key -> scope, in first-seen order.
type ByType<'a> = Vec<(String, Vec<(String, Scope<'a>)>)>;

struct Walk<'a> {
    frags: &'a HashMap<Name, Positioned<FragmentDefinition>>,
    vars: &'a Map<String, Value>,
    defaults: HashMap<String, Value>,
}

impl<'a> Walk<'a> {
    fn var(&self, name: &str) -> Option<Value> {
        self.vars.get(name).filter(|v| !v.is_null()).or_else(|| self.defaults.get(name)).cloned()
    }

    fn arg(&self, v: &GValue) -> Option<Value> {
        match v {
            GValue::Variable(x) => self.var(x),
            other => other.clone().into_json().ok(),
        }
    }

    /// `@skip`/`@include`, as `visitor.skipping?` reads them.
    fn skipped(&self, dirs: &[Positioned<async_graphql_parser::types::Directive>]) -> bool {
        dirs.iter().any(|d| {
            let on = d.node.get_argument("if").and_then(|v| self.arg(&v.node)).and_then(|v| v.as_bool());
            match d.node.name.node.as_str() {
                "skip" => on == Some(true),
                "include" => on == Some(false),
                _ => false,
            }
        })
    }

    fn visit(&self, set: &'a SelectionSet, parent: &str, out: &mut ByType<'a>, depth: usize) {
        if depth > 64 {
            return;
        }
        for item in &set.items {
            match &item.node {
                Selection::Field(f) => {
                    let f = &f.node;
                    if self.skipped(&f.directives) {
                        continue;
                    }
                    let name = f.name.node.as_str();
                    let Some(ty) = field_type(parent, name) else { continue };
                    let key = f.alias.as_ref().unwrap_or(&f.name).node.to_string();
                    let on_type = entry(out, parent.to_string(), Vec::new);
                    let scope = entry(on_type, key, || Scope { field_type: ty.clone(), nodes: Vec::new(), children: Vec::new() });
                    scope.nodes.push(f);
                    let mut children = std::mem::take(&mut scope.children);
                    self.visit(&f.selection_set.node, &ty, &mut children, depth + 1);
                    let on_type = entry(out, parent.to_string(), Vec::new);
                    let scope = entry(on_type, f.alias.as_ref().unwrap_or(&f.name).node.to_string(), || unreachable!());
                    scope.children = children;
                }
                Selection::InlineFragment(fr) => {
                    if self.skipped(&fr.node.directives) {
                        continue;
                    }
                    let on = fr.node.type_condition.as_ref().map(|c| c.node.on.node.to_string());
                    self.visit(&fr.node.selection_set.node, on.as_deref().unwrap_or(parent), out, depth + 1);
                }
                Selection::FragmentSpread(sp) => {
                    if self.skipped(&sp.node.directives) {
                        continue;
                    }
                    if let Some(def) = self.frags.get(&sp.node.fragment_name.node) {
                        let on = def.node.type_condition.node.on.node.to_string();
                        self.visit(&def.node.selection_set.node, &on, out, depth + 1);
                    }
                }
            }
        }
    }

    fn possible(t: &str) -> HashSet<String> {
        schema().get(t).map(|ti| ti.possible.clone()).unwrap_or_default()
    }

    /// `merged_max_complexity_for_scopes`: the costliest concrete type.
    fn merged_for_scopes(&self, scopes: &[&ByType<'a>]) -> i64 {
        let mut types: Vec<String> = Vec::new();
        for (t, _) in scopes.iter().flat_map(|s| s.iter()) {
            let abstract_type = schema().get(t).is_some_and(|ti| !ti.object);
            let concrete = if abstract_type { Self::possible(t).into_iter().collect() } else { vec![t.clone()] };
            for c in concrete {
                if !types.contains(&c) {
                    types.push(c);
                }
            }
        }
        types
            .iter()
            .map(|t| {
                let inner: Vec<&Vec<(String, Scope<'a>)>> = scopes
                    .iter()
                    .flat_map(|s| s.iter())
                    .filter(|(st, _)| st == t || !Self::possible(st).is_disjoint(&Self::possible(t)))
                    .map(|(_, sels)| sels)
                    .collect();
                self.legacy_merged(&inner)
            })
            .max()
            .unwrap_or(0)
    }

    /// `legacy_merged_max_complexity`.
    fn legacy_merged(&self, inner: &[&Vec<(String, Scope<'a>)>]) -> i64 {
        let mut keys: Vec<&str> = Vec::new();
        for sels in inner {
            for (k, _) in sels.iter() {
                if !keys.contains(&k.as_str()) {
                    keys.push(k);
                }
            }
        }
        keys.iter()
            .map(|key| {
                let mut cost = 0;
                let mut composite: Vec<&Scope<'a>> = Vec::new();
                for sels in inner {
                    let Some((_, child)) = sels.iter().find(|(k, _)| k == key) else { continue };
                    if child.children.is_empty() {
                        cost = self.own(child, 0);
                    } else {
                        composite.push(child);
                    }
                }
                if let Some(last) = composite.last() {
                    let maps: Vec<&ByType<'a>> = composite.iter().map(|s| &s.children).collect();
                    cost = self.own(last, self.merged_for_scopes(&maps));
                }
                cost
            })
            .sum()
    }

    /// `Field#calculate_complexity` with the default field complexity of 1.
    fn own(&self, scope: &Scope<'a>, child: i64) -> i64 {
        let connection = scope.field_type.ends_with("Connection")
            && schema().get(&scope.field_type).is_some_and(|ti| ti.fields.contains_key("pageInfo"));
        if !connection {
            return 1 + child;
        }
        let int_arg = |name: &str| {
            scope.nodes.first()?.get_argument(name).and_then(|v| self.arg(&v.node)).and_then(|v| v.as_i64())
        };
        let mut page = int_arg("first");
        if let Some(last) = int_arg("last")
            && page.is_none_or(|p| last > p)
        {
            page = Some(last);
        }
        let page = page.unwrap_or(DEFAULT_PAGE_SIZE);
        // `lookahead.selections`: each response key the connection selects,
        // and below anything but nodes and edges, how many keys it selects
        let mut metadata = 0;
        for f in self.lookahead(scope.nodes.iter().map(|f| &f.selection_set.node), &scope.field_type) {
            metadata += 1;
            if f.name.node != "nodes" && f.name.node != "edges" {
                // keyed by the field's own type, so a fragment on that type
                // (`...PageInfo`) merges with its direct selections
                let ty = super::field_type(&scope.field_type, &f.name.node).unwrap_or_default();
                metadata += self.lookahead(std::iter::once(&f.selection_set.node), &ty).len() as i64;
            }
        }
        1 + page * (child - metadata) + metadata
    }

    /// The fields of `Lookahead#selections`: one per type and response key.
    fn lookahead(
        &self,
        sets: impl Iterator<Item = &'a SelectionSet>,
        selected: &str,
    ) -> Vec<&'a async_graphql_parser::types::Field> {
        let mut seen: Vec<(String, String)> = Vec::new();
        let mut out = Vec::new();
        for set in sets {
            self.lookahead_into(set, selected, &mut seen, &mut out, 0);
        }
        out
    }

    fn lookahead_into(
        &self,
        set: &'a SelectionSet,
        on: &str,
        seen: &mut Vec<(String, String)>,
        out: &mut Vec<&'a async_graphql_parser::types::Field>,
        depth: usize,
    ) {
        if depth > 64 {
            return;
        }
        for item in &set.items {
            match &item.node {
                Selection::Field(f) => {
                    if self.skipped(&f.node.directives) {
                        continue;
                    }
                    let id = (on.to_string(), f.node.alias.as_ref().unwrap_or(&f.node.name).node.to_string());
                    if !seen.contains(&id) {
                        seen.push(id);
                        out.push(&f.node);
                    }
                }
                Selection::InlineFragment(fr) => {
                    if self.skipped(&fr.node.directives) {
                        continue;
                    }
                    let t = fr.node.type_condition.as_ref().map(|c| c.node.on.node.to_string());
                    self.lookahead_into(&fr.node.selection_set.node, t.as_deref().unwrap_or(on), seen, out, depth + 1);
                }
                Selection::FragmentSpread(sp) => {
                    if self.skipped(&sp.node.directives) {
                        continue;
                    }
                    if let Some(def) = self.frags.get(&sp.node.fragment_name.node) {
                        let t = def.node.type_condition.node.on.node.to_string();
                        self.lookahead_into(&def.node.selection_set.node, &t, seen, out, depth + 1);
                    }
                }
            }
        }
    }
}

fn entry<'v, T>(v: &'v mut Vec<(String, T)>, key: String, new: impl FnOnce() -> T) -> &'v mut T {
    let i = match v.iter().position(|(k, _)| *k == key) {
        Some(i) => i,
        None => {
            v.push((key, new()));
            v.len() - 1
        }
    };
    &mut v[i].1
}

/// The operation's complexity, as `QueryComplexity#result` counts it.
pub(in super::super) fn complexity(doc: &str, vars: &Map<String, Value>) -> Option<i64> {
    let parsed = parsed(doc)?;
    let op = match &parsed.operations {
        DocumentOperations::Single(op) => op,
        DocumentOperations::Multiple(ops) if ops.len() == 1 => ops.values().next()?,
        DocumentOperations::Multiple(_) => return None,
    };
    let root = match op.node.ty {
        OperationType::Query => "Query",
        OperationType::Mutation => "Mutation",
        OperationType::Subscription => return None,
    };
    let defaults = op
        .node
        .variable_definitions
        .iter()
        .filter_map(|d| Some((d.node.name.node.to_string(), d.node.default_value.as_ref()?.node.clone().into_json().ok()?)))
        .collect();
    let walk = Walk { frags: &parsed.fragments, vars, defaults };
    let mut top: ByType = Vec::new();
    walk.visit(&op.node.selection_set.node, root, &mut top, 0);
    Some(walk.merged_for_scopes(&[&top]))
}

/// graphql-ruby's error for a document over `max`, if this one is.
pub(in super::super) fn too_complex(doc: &str, vars: &Map<String, Value>, max: i64) -> Option<Value> {
    let c = complexity(doc, vars)?;
    (c > max).then(|| {
        serde_json::json!({"errors": [{"message": format!("Query has complexity of {c}, which exceeds max complexity of {max}")}]})
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(name: &str) -> String {
        let p = concat!(env!("CARGO_MANIFEST_DIR"), "/src/routes/graphql/exec/complexity_docs.json");
        let v: Value = serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
        v[name].as_str().unwrap().to_string()
    }

    fn vars(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    /// The costs Rails reported for these UI documents (w31 replay gate).
    #[test]
    fn matches_rails_costs() {
        let c = complexity(&doc("GetDiscussionSubentriesQuery"), &vars(serde_json::json!({"discussionEntryID": "1", "first": 5000, "sort": "asc", "courseID": "1"})));
        assert_eq!(c, Some(510_112));
        let c = complexity(&doc("GetModuleItemsQuery"), &vars(serde_json::json!({"moduleId": "2", "first": 1000})));
        assert_eq!(c, Some(1_023_006));
        let c = complexity(&doc("ReplyConversationQuery"), &vars(serde_json::json!({"conversationID": "1", "participants": ["2", "1"], "first": 9999})));
        assert_eq!(c, Some(479_963));
    }
}
