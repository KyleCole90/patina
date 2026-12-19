//! graphql-ruby 2.5's `FieldsWillMerge`: two fields with one response key
//! must be the same field with the same arguments, unless their parent
//! types can never both apply. Each check flattens a selection set's
//! fragments into one map by response key and compares within it, then
//! compares sub-selections pairwise.
//!
//! Canvas leaves `allow_legacy_invalid_return_type_conflicts` unset, so
//! mismatched leaf return types only log a warning in Rails; they are not
//! errors here either.

use super::*;

/// One collected field: graphql-ruby's `FieldsWillMerge::Field`.
struct Fld<'s, 'd> {
    node: &'d Field,
    def: Option<&'s FieldDef>,
    parents: Vec<&'s TypeDef>,
}

#[derive(Clone, Copy, PartialEq)]
enum Conflict {
    Field,
    Argument,
}

/// `@conflicts` for one check: kinds, then response keys, in the order
/// Ruby's default-proc hashes create them; each with its nodes and the
/// conflict strings they add.
#[derive(Default)]
struct Pass {
    kinds: Vec<(Conflict, Vec<(String, Vec<usize>, Vec<String>)>)>,
}

impl Pass {
    fn kind(&mut self, kind: Conflict) -> &mut Vec<(String, Vec<usize>, Vec<String>)> {
        let i = match self.kinds.iter().position(|(k, _)| *k == kind) {
            Some(i) => i,
            None => {
                self.kinds.push((kind, Vec::new()));
                self.kinds.len() - 1
            }
        };
        &mut self.kinds[i].1
    }

    /// `FieldsWillMergeError#add_conflict`: once per node.
    fn add(&mut self, kind: Conflict, key: &str, node: usize, conflict: String) {
        let keys = self.kind(kind);
        let i = match keys.iter().position(|(k, _, _)| k == key) {
            Some(i) => i,
            None => {
                keys.push((key.to_string(), Vec::new(), Vec::new()));
                keys.len() - 1
            }
        };
        let (_, nodes, conflicts) = &mut keys[i];
        if !nodes.contains(&node) {
            nodes.push(node);
            conflicts.push(conflict);
        }
    }
}

type Keyed<'s, 'd> = Vec<(String, Vec<Fld<'s, 'd>>)>;

/// `selections_may_conflict?`: only unaliased, distinctly named fields
/// can be skipped (sets over 8 are always checked).
pub(super) fn may_conflict(sels: &[Selection]) -> bool {
    let mut names = Vec::new();
    for sel in sels {
        let Selection::Field(f) = sel else { return true };
        if f.alias.is_some() {
            return true;
        }
        names.push(f.name.as_str());
    }
    if names.len() > 8 {
        return true;
    }
    names.iter().enumerate().any(|(i, n)| names[i + 1..].contains(n))
}

/// `serialize_arg`: the printer's form of an argument value.
fn serialize_arg(v: &Val) -> String {
    match v {
        Val::Int(s) => s.parse::<i128>().map_or_else(|_| s.clone(), |n| n.to_string()),
        Val::Float(f) => super::super::variables::ruby_float(*f),
        Val::Str(s) => serde_json::to_string(s).unwrap_or_default(),
        Val::Bool(b) => b.to_string(),
        Val::Null => "null".into(),
        Val::Enum(e) => e.clone(),
        Val::Var(_, n) => format!("${n}"),
        Val::List(items) => format!("[{}]", items.iter().map(serialize_arg).collect::<Vec<_>>().join(", ")),
        Val::Object(_, fields) => format!(
            "{{{}}}",
            fields.iter().map(|a| format!("{}: {}", a.name, serialize_arg(&a.value))).collect::<Vec<_>>().join(", ")
        ),
    }
}

/// `GraphQL::Language.serialize(serialize_field_args(node))`
fn serialize_field_args(f: &Field) -> String {
    let parts: Vec<String> = f
        .args
        .iter()
        .map(|a| format!("{}:{}", a.name, serde_json::to_string(&serialize_arg(&a.value)).unwrap_or_default()))
        .collect();
    format!("{{{}}}", parts.join(","))
}

fn same_arguments(a: &Field, b: &Field) -> bool {
    a.args.len() == b.args.len()
        && a.args.iter().all(|x| {
            b.args.iter().find(|y| y.name == x.name).is_some_and(|y| serialize_arg(&x.value) == serialize_arg(&y.value))
        })
}

fn same_signature(a: &Fld, b: &Fld) -> bool {
    same_def(a.def, b.def) && a.node.name == b.node.name && same_arguments(a.node, b.node)
}

fn same_def(a: Option<&FieldDef>, b: Option<&FieldDef>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => std::ptr::eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

impl<'s, 'd> V<'s, 'd> {
    /// `conflicts_within_selection_set` for one `on_operation_definition` or
    /// `on_field`, adding its errors.
    pub(super) fn fields_will_merge(&mut self, sels: &'d [Selection], parent: Option<&'s TypeDef>) {
        let Some(parent) = parent else { return };
        if sels.is_empty() {
            return;
        }
        let keyed = self.collect_fields(sels, parent, Vec::new());
        let mut pass = Pass::default();
        self.conflicts_within(&keyed, &mut pass);
        for (kind, keys) in pass.kinds {
            for (key, nodes, conflicts) in keys {
                let (article, name) = match kind {
                    Conflict::Field => ("a", "field"),
                    Conflict::Argument => ("an", "argument"),
                };
                let conflicts = conflicts.join(" or ");
                self.add(
                    format!("Field '{key}' has {article} {name} conflict: {conflicts}?"),
                    nodes,
                    Some(Vec::new()),
                    vec![("code", json!("fieldConflict")), ("fieldName", json!(key)), ("conflicts", json!(conflicts))],
                );
            }
        }
    }

    fn collect_fields(&self, sels: &'d [Selection], owner: &'s TypeDef, parents: Vec<&'s TypeDef>) -> Keyed<'s, 'd> {
        let mut out = Vec::new();
        self.collect_inner(sels, owner, &parents, &mut out, None);
        out
    }

    /// `collect_fields_inner`: fields and inline fragments in order, then
    /// the spreads. A visited-fragment set made below a level stays there,
    /// as Ruby's `visited_fragments ||= {}` does.
    fn collect_inner(
        &self,
        sels: &'d [Selection],
        owner: &'s TypeDef,
        parents: &[&'s TypeDef],
        out: &mut Keyed<'s, 'd>,
        mut visited: Option<&mut HashSet<String>>,
    ) {
        let mut deferred = Vec::new();
        for sel in sels {
            match sel {
                Selection::Field(f) => {
                    let key = f.alias.clone().unwrap_or_else(|| f.name.clone());
                    let fld = Fld { node: f, def: self.s.field(owner, &f.name), parents: parents.to_vec() };
                    match out.iter_mut().find(|(k, _)| *k == key) {
                        Some((_, list)) => list.push(fld),
                        None => out.push((key, vec![fld])),
                    }
                }
                Selection::Inline { on, selections, .. } => {
                    let ty = match on {
                        Some(n) => self.s.ty(n),
                        None => Some(owner),
                    };
                    if let Some(ty) = ty {
                        let mut p = parents.to_vec();
                        p.push(ty);
                        self.collect_inner(selections, ty, &p, out, visited.as_deref_mut());
                    }
                }
                Selection::Spread { name, .. } => deferred.push(name.as_str()),
            }
        }
        if deferred.is_empty() {
            return;
        }
        let mut local = HashSet::new();
        let visited = visited.unwrap_or(&mut local);
        for name in deferred {
            if !visited.insert(name.to_string()) {
                continue;
            }
            // `context.fragments`: the last definition of a name
            let frag = self.doc.definitions.iter().rev().find_map(|d| match d {
                Definition::Fragment(f) if f.name.as_deref() == Some(name) => Some(f),
                _ => None,
            });
            let Some(frag) = frag else { continue };
            let Some(ty) = self.s.ty(&frag.on) else { continue };
            let mut p = parents.to_vec();
            p.push(ty);
            self.collect_inner(&frag.selections, ty, &p, out, Some(&mut *visited));
        }
    }

    /// `find_conflicts_within`, with Ruby's grouping for more than 4 fields.
    fn conflicts_within(&mut self, keyed: &Keyed<'s, 'd>, pass: &mut Pass) {
        for (key, fields) in keyed {
            if fields.len() < 2 {
                continue;
            }
            let all: Vec<&Fld<'s, 'd>> = fields.iter().collect();
            if fields.len() > 4 {
                let groups: Vec<Vec<&Fld<'s, 'd>>> = if all.iter().all(|f| same_signature(all[0], f)) {
                    vec![all]
                } else {
                    let mut groups: Vec<Vec<&Fld<'s, 'd>>> = Vec::new();
                    for f in all {
                        match groups.iter_mut().find(|g| {
                            g[0].node.name == f.node.name
                                && same_def(g[0].def, f.def)
                                && g[0].node.args.iter().map(|a| (&a.name, serialize_arg(&a.value))).collect::<Vec<_>>()
                                    == f.node.args.iter().map(|a| (&a.name, serialize_arg(&a.value))).collect::<Vec<_>>()
                        }) {
                            Some(g) => g.push(f),
                            None => groups.push(vec![f]),
                        }
                    }
                    groups
                };
                if groups.len() == 1 {
                    let uniq = unique(&groups[0]);
                    self.pairs_with_selections(key, &uniq, pass);
                } else {
                    for gi in 0..groups.len() {
                        for gj in gi + 1..groups.len() {
                            self.find_conflict(key, groups[gi][0], groups[gj][0], false, pass);
                        }
                        if groups[gi].len() >= 2 {
                            let uniq = unique(&groups[gi]);
                            self.pairs_with_selections(key, &uniq, pass);
                        }
                    }
                }
            } else {
                for i in 0..all.len() {
                    for j in i + 1..all.len() {
                        self.find_conflict(key, all[i], all[j], false, pass);
                    }
                }
            }
        }
    }

    fn pairs_with_selections(&mut self, key: &str, uniq: &[&Fld<'s, 'd>], pass: &mut Pass) {
        for i in 0..uniq.len() {
            for j in i + 1..uniq.len() {
                if !uniq[i].node.selections.is_empty() || !uniq[j].node.selections.is_empty() {
                    self.find_conflict(key, uniq[i], uniq[j], false, pass);
                }
            }
        }
    }

    fn find_conflict(&mut self, key: &str, f1: &Fld<'s, 'd>, f2: &Fld<'s, 'd>, exclusive: bool, pass: &mut Pass) {
        if self.merge_conflicts >= self.max_errors {
            return;
        }
        let (Some(d1), Some(d2)) = (f1.def, f2.def) else { return };
        let (n1, n2) = (f1.node, f2.node);
        let exclusive = exclusive || self.mutually_exclusive(&f1.parents, &f2.parents);
        if !exclusive {
            if n1.name != n2.name {
                pass.add(Conflict::Field, key, n1.pos, n1.name.clone());
                pass.add(Conflict::Field, key, n2.pos, n2.name.clone());
                self.merge_conflicts += 1;
            }
            if !same_arguments(n1, n2) {
                pass.add(Conflict::Argument, key, n1.pos, serialize_field_args(n1));
                pass.add(Conflict::Argument, key, n2.pos, serialize_field_args(n2));
                self.merge_conflicts += 1;
            }
        }
        // the return type check reads `conflicts[:field]`, creating it
        pass.kind(Conflict::Field);
        // `find_conflicts_between_sub_selection_sets`
        if (n1.selections.is_empty() && n2.selections.is_empty()) || n1.pos == n2.pos {
            return;
        }
        if !self.merge_compared.insert((n1.pos, n2.pos)) {
            return;
        }
        let (Some(t1), Some(t2)) = (self.s.ty(d1.ty.base()), self.s.ty(d2.ty.base())) else { return };
        let k1 = self.collect_fields(&n1.selections, t1, vec![t1]);
        let k2 = self.collect_fields(&n2.selections, t2, vec![t2]);
        for (key, fields) in &k1 {
            let Some((_, fields2)) = k2.iter().find(|(k, _)| k == key) else { continue };
            for a in fields {
                for b in fields2 {
                    self.find_conflict(key, a, b, exclusive, pass);
                }
            }
        }
    }

    /// `mutually_exclusive?`: parent lists of different lengths always are.
    fn mutually_exclusive(&self, p1: &[&'s TypeDef], p2: &[&'s TypeDef]) -> bool {
        if p1.is_empty() || p2.is_empty() {
            return false;
        }
        if p1.len() != p2.len() {
            return true;
        }
        p1.iter().zip(p2).any(|(a, b)| a.name != b.name && {
            let pa = possible_types(a);
            let pb = possible_types(b);
            !pa.iter().any(|t| pb.contains(t))
        })
    }
}

/// `Warden#possible_types`: an object is its own.
fn possible_types(t: &TypeDef) -> Vec<String> {
    if t.kind == Kind::Object { vec![t.name.clone()] } else { t.possible.clone() }
}

/// Fields from distinct AST nodes (`uniq { |f| f.node.object_id }`).
fn unique<'a, 's, 'd>(group: &[&'a Fld<'s, 'd>]) -> Vec<&'a Fld<'s, 'd>> {
    let mut seen = Vec::new();
    let mut out = Vec::new();
    for f in group {
        if !seen.contains(&f.node.pos) {
            seen.push(f.node.pos);
            out.push(*f);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// graphql-ruby's answers (the slot's Rails server) for each document:
    /// its errors, or null when it ran the document.
    #[test]
    fn matches_rails() {
        let cases: &[(&str, &str, &str)] = &[
            ("alias-names", "{ course(id: \"1\") { x: name x: _id } }", r#"[{"message": "Field 'x' has a field conflict: name or _id?", "locations": [{"line": 1, "column": 21}, {"line": 1, "column": 29}], "path": [], "extensions": {"code": "fieldConflict", "fieldName": "x", "conflicts": "name or _id"}}]"#),
            ("alias-args", "{ a: course(id: \"1\") { _id } a: course(id: \"2\") { _id } }", r#"[{"message": "Field 'a' has an argument conflict: {id:\"\\\"1\\\"\"} or {id:\"\\\"2\\\"\"}?", "locations": [{"line": 1, "column": 3}, {"line": 1, "column": 30}], "path": [], "extensions": {"code": "fieldConflict", "fieldName": "a", "conflicts": "{id:\"\\\"1\\\"\"} or {id:\"\\\"2\\\"\"}"}}]"#),
            ("nested", "{ a: course(id: \"1\") { x: name } a: course(id: \"1\") { x: courseCode } }", r#"[{"message": "Field 'x' has a field conflict: name or courseCode?", "locations": [{"line": 1, "column": 24}, {"line": 1, "column": 55}], "path": [], "extensions": {"code": "fieldConflict", "fieldName": "x", "conflicts": "name or courseCode"}}]"#),
            ("frag", "query Q { course(id: \"1\") { ...F x: name } } fragment F on Course { x: _id }", r#"[{"message": "Field 'x' has a field conflict: name or _id?", "locations": [{"line": 1, "column": 34}, {"line": 1, "column": 69}], "path": [], "extensions": {"code": "fieldConflict", "fieldName": "x", "conflicts": "name or _id"}}]"#),
            ("exclusive", "{ legacyNode(_id: \"1\", type: Course) { ... on Course { x: name } ... on User { x: _id } } }", r#"null"#),
            ("same", "{ course(id: \"1\") { name name } }", r#"null"#),
            ("many", "{ course(id: \"1\") { x: name x: name x: _id x: courseCode x: name x: _id } }", r#"[{"message": "Field 'x' has a field conflict: name or _id or courseCode?", "locations": [{"line": 1, "column": 21}, {"line": 1, "column": 37}, {"line": 1, "column": 44}], "path": [], "extensions": {"code": "fieldConflict", "fieldName": "x", "conflicts": "name or _id or courseCode"}}]"#),
            ("var-args", "query Q($a: ID!, $b: ID!) { c: course(id: $a) { _id } c: course(id: $b) { _id } }", r#"[{"message": "Field 'c' has an argument conflict: {id:\"$a\"} or {id:\"$b\"}?", "locations": [{"line": 1, "column": 29}, {"line": 1, "column": 55}], "path": [], "extensions": {"code": "fieldConflict", "fieldName": "c", "conflicts": "{id:\"$a\"} or {id:\"$b\"}"}}]"#),
            ("obj-args", "{ course(id: \"1\") { a: assignmentsConnection(filter: {gradingPeriodId: \"1\"}) { nodes { _id } } a: assignmentsConnection(filter: {gradingPeriodId: null}) { nodes { _id } } } }", r#"[{"message": "Field 'a' has an argument conflict: {filter:\"{gradingPeriodId: \\\"1\\\"}\"} or {filter:\"{gradingPeriodId: null}\"}?", "locations": [{"line": 1, "column": 21}, {"line": 1, "column": 96}], "path": [], "extensions": {"code": "fieldConflict", "fieldName": "a", "conflicts": "{filter:\"{gradingPeriodId: \\\"1\\\"}\"} or {filter:\"{gradingPeriodId: null}\"}"}}]"#),
            ("typename", "{ course(id: \"1\") { x: __typename x: name } }", r#"[{"message": "Field 'x' has a field conflict: __typename or name?", "locations": [{"line": 1, "column": 21}, {"line": 1, "column": 35}], "path": [], "extensions": {"code": "fieldConflict", "fieldName": "x", "conflicts": "__typename or name"}}]"#),
            ("root-typename", "{ x: __typename x: __typename }", r#"null"#),
            ("list-args", "{ course(id: \"1\") { a: usersConnection(filter: {enrollmentTypes: [StudentEnrollment, TeacherEnrollment]}) { nodes { _id } } a: usersConnection(filter: {enrollmentTypes: [StudentEnrollment]}) { nodes { _id } } } }", r#"[{"message": "Field 'a' has an argument conflict: {filter:\"{enrollmentTypes: [StudentEnrollment, TeacherEnrollment]}\"} or {filter:\"{enrollmentTypes: [StudentEnrollment]}\"}?", "locations": [{"line": 1, "column": 21}, {"line": 1, "column": 125}], "path": [], "extensions": {"code": "fieldConflict", "fieldName": "a", "conflicts": "{filter:\"{enrollmentTypes: [StudentEnrollment, TeacherEnrollment]}\"} or {filter:\"{enrollmentTypes: [StudentEnrollment]}\"}"}}]"#),
            ("plus-other-error", "{ course(id: \"1\") { x: name x: _id nope } }", r#"[{"message": "Field 'x' has a field conflict: name or _id?", "locations": [{"line": 1, "column": 21}, {"line": 1, "column": 29}], "path": [], "extensions": {"code": "fieldConflict", "fieldName": "x", "conflicts": "name or _id"}}, {"message": "Field 'nope' doesn't exist on type 'Course'", "locations": [{"line": 1, "column": 36}], "path": ["query", "course", "nope"], "extensions": {"code": "undefinedField", "typeName": "Course", "fieldName": "nope"}}]"#),
        ];
        let vars: Map<String, Value> = serde_json::from_str(r#"{"a": "1", "b": "2"}"#).unwrap();
        for (label, doc, expected) in cases {
            let expected: Value = serde_json::from_str(expected).unwrap();
            let got = errors(doc, None, Some(&vars), Tuning::DEFAULT).map_or(Value::Null, |v| v["errors"].clone());
            assert_eq!(got, expected, "{label}");
        }
    }
}
