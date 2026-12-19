//! graphql-ruby 2.5's static validation (`GraphQL::StaticValidation::ALL_RULES`
//! as `InterpreterVisitor` chains them) and Canvas' query analyzers, over the
//! AST of [`ruby_parse`]. Runs only on documents no Rust resolver answers, so
//! an invalid document gets Rails' errors instead of a 500.
//!
//! Each `on_*` method runs the rules in ALL_RULES order: a rule's checks
//! before `super` run in that order, a rule that does not call `super` stops
//! the later rules and the children, and checks after `super` run innermost
//! first. `OneOfInputObjectsAreValid` is not ported (Canvas has no OneOf
//! input).

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use serde_json::{Map, Value, json};

mod fields_will_merge;

use super::ruby_parse::{Arg, Definition, Directive, Document, Field, Fragment, Operation, Selection, TypeRef, Val, VarDef};

// ---------------------------------------------------------------- schema

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Scalar,
    Object,
    Interface,
    Union,
    Enum,
    InputObject,
}

impl Kind {
    fn leaf(self) -> bool {
        matches!(self, Kind::Scalar | Kind::Enum)
    }
    fn composite(self) -> bool {
        matches!(self, Kind::Object | Kind::Interface | Kind::Union)
    }
    fn fields(self) -> bool {
        matches!(self, Kind::Object | Kind::Interface)
    }
    fn input(self) -> bool {
        matches!(self, Kind::Scalar | Kind::Enum | Kind::InputObject)
    }
    fn name(self) -> &'static str {
        match self {
            Kind::Scalar => "scalar",
            Kind::Enum => "enum",
            _ => "object",
        }
    }
}

struct ArgDef {
    name: String,
    ty: TypeRef,
    has_default: bool,
}

struct FieldDef {
    name: String,
    args: Vec<ArgDef>,
    ty: TypeRef,
}

struct TypeDef {
    name: String,
    kind: Kind,
    fields: Vec<FieldDef>,
    inputs: Vec<ArgDef>,
    values: Vec<String>,
    possible: Vec<String>,
}

struct DirectiveDef {
    name: String,
    locations: Vec<String>,
    args: Vec<ArgDef>,
}

struct Schema {
    types: HashMap<String, TypeDef>,
    order: Vec<String>,
    directives: Vec<DirectiveDef>,
    query: String,
    mutation: Option<String>,
    subscription: Option<String>,
    typename: FieldDef,
    schema_field: FieldDef,
    type_field: FieldDef,
}

fn type_ref(v: &Value) -> Option<TypeRef> {
    match v["kind"].as_str()? {
        "NON_NULL" => Some(TypeRef::NonNull(Box::new(type_ref(&v["ofType"])?))),
        "LIST" => Some(TypeRef::List(Box::new(type_ref(&v["ofType"])?))),
        _ => Some(TypeRef::Named(v["name"].as_str()?.to_string())),
    }
}

fn args(v: &Value) -> Vec<ArgDef> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| {
            Some(ArgDef {
                name: a["name"].as_str()?.to_string(),
                ty: type_ref(&a["type"])?,
                has_default: !a["defaultValue"].is_null(),
            })
        })
        .collect()
}

fn non_null(name: &str) -> TypeRef {
    TypeRef::NonNull(Box::new(TypeRef::Named(name.into())))
}

fn schema() -> &'static Schema {
    static SCHEMA: OnceLock<Schema> = OnceLock::new();
    SCHEMA.get_or_init(|| {
        let s = &super::introspection::schema()["data"]["__schema"];
        let mut types = HashMap::new();
        let mut order = Vec::new();
        for t in s["types"].as_array().into_iter().flatten() {
            let Some(name) = t["name"].as_str() else { continue };
            let kind = match t["kind"].as_str() {
                Some("OBJECT") => Kind::Object,
                Some("INTERFACE") => Kind::Interface,
                Some("UNION") => Kind::Union,
                Some("ENUM") => Kind::Enum,
                Some("INPUT_OBJECT") => Kind::InputObject,
                _ => Kind::Scalar,
            };
            let fields = t["fields"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|f| {
                    Some(FieldDef { name: f["name"].as_str()?.to_string(), args: args(&f["args"]), ty: type_ref(&f["type"])? })
                })
                .collect();
            let names = |key: &str| -> Vec<String> {
                t[key].as_array().into_iter().flatten().filter_map(|v| v["name"].as_str().map(String::from)).collect()
            };
            let possible = match kind {
                Kind::Object => vec![name.to_string()],
                _ => names("possibleTypes"),
            };
            order.push(name.to_string());
            types.insert(
                name.to_string(),
                TypeDef { name: name.to_string(), kind, fields, inputs: args(&t["inputFields"]), values: names("enumValues"), possible },
            );
        }
        let directives = s["directives"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|d| {
                Some(DirectiveDef {
                    name: d["name"].as_str()?.to_string(),
                    locations: d["locations"].as_array()?.iter().filter_map(|l| l.as_str().map(String::from)).collect(),
                    args: args(&d["args"]),
                })
            })
            .collect();
        let root = |k: &str| s[k]["name"].as_str().map(String::from);
        Schema {
            types,
            order,
            directives,
            query: root("queryType").unwrap_or_else(|| "Query".into()),
            mutation: root("mutationType"),
            subscription: root("subscriptionType"),
            typename: FieldDef { name: "__typename".into(), args: vec![], ty: non_null("String") },
            schema_field: FieldDef { name: "__schema".into(), args: vec![], ty: non_null("__Schema") },
            type_field: FieldDef {
                name: "__type".into(),
                args: vec![ArgDef { name: "name".into(), ty: non_null("String"), has_default: false }],
                ty: TypeRef::Named("__Type".into()),
            },
        }
    })
}

impl Schema {
    fn ty(&self, name: &str) -> Option<&TypeDef> {
        self.types.get(name)
    }

    /// `Warden#get_field`, with the introspection entry points.
    fn field<'a>(&'a self, parent: &'a TypeDef, name: &str) -> Option<&'a FieldDef> {
        if name == "__typename" && parent.kind.composite() {
            return Some(&self.typename);
        }
        if parent.name == self.query {
            match name {
                "__schema" => return Some(&self.schema_field),
                "__type" => return Some(&self.type_field),
                _ => {}
            }
        }
        parent.fields.iter().find(|f| f.name == name)
    }

    fn directive(&self, name: &str) -> Option<&DirectiveDef> {
        self.directives.iter().find(|d| d.name == name)
    }

    fn possible(&self, t: &TypeDef) -> Vec<String> {
        t.possible.clone()
    }
}

// ---------------------------------------------------------- did you mean

/// `DidYouMean::Jaro.distance`
fn jaro(a: &[char], b: &[char]) -> f64 {
    let (s1, s2) = if a.len() > b.len() { (b, a) } else { (a, b) };
    let (l1, l2) = (s1.len(), s2.len());
    let range = if l2 > 3 { l2 / 2 - 1 } else { 0 };
    let (mut f1, mut f2) = (vec![false; l1 + 1], vec![false; l2 + range + 2]);
    let mut m = 0.0;
    for i in 0..l1 {
        let last = i + range;
        let mut j = i.saturating_sub(range);
        while j <= last {
            if !f2[j] && s2.get(j) == Some(&s1[i]) {
                f2[j] = true;
                f1[i] = true;
                m += 1.0;
                break;
            }
            j += 1;
        }
    }
    let (mut t, mut k) = (0.0, 0);
    for i in 0..l1 {
        if f1[i] {
            let mut j = k;
            let mut index = k;
            while j < l2 {
                index = j;
                if f2[j] {
                    k = j + 1;
                    break;
                }
                j += 1;
            }
            if s1[i] != s2.get(index).copied().unwrap_or('\0') {
                t += 1.0;
            }
        }
    }
    let t = (t / 2.0_f64).floor();
    if m == 0.0 { 0.0 } else { (m / l1 as f64 + m / l2 as f64 + (m - t) / m) / 3.0 }
}

/// `DidYouMean::JaroWinkler.distance`
fn jaro_winkler(a: &str, b: &str) -> f64 {
    let (ac, bc): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let d = jaro(&ac, &bc);
    if d <= 0.7 {
        return d;
    }
    let mut prefix = 0;
    for c in &ac {
        if bc.get(prefix) == Some(c) && prefix < 4 {
            prefix += 1;
        } else {
            break;
        }
    }
    d + prefix as f64 * 0.1 * (1.0 - d)
}

/// `DidYouMean::Levenshtein.distance`
fn levenshtein(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }
    let mut d: Vec<usize> = (0..=b.len()).collect();
    let mut x = 0;
    for (i, ca) in a.iter().enumerate() {
        let mut i = i + 1;
        for j in 0..b.len() {
            let cost = usize::from(*ca != b[j]);
            x = (d[j + 1] + 1).min(i + 1).min(d[j] + cost);
            d[j] = i;
            i = x;
        }
        d[b.len()] = x;
    }
    x
}

/// `DidYouMean::SpellChecker#correct`
fn spell(input: &str, dictionary: &[String]) -> Vec<String> {
    let norm = |s: &str| s.to_lowercase().replace('@', "");
    let input_n = norm(input);
    let len = input_n.chars().count();
    let threshold = if len > 3 { 0.834 } else { 0.77 };
    let mut words: Vec<&String> =
        dictionary.iter().filter(|w| jaro_winkler(&norm(w), &input_n) >= threshold && **w != input_n).collect();
    words.sort_by(|a, b| jaro_winkler(a, &input_n).total_cmp(&jaro_winkler(b, &input_n)));
    words.reverse();
    let limit = (len as f64 * 0.25).ceil() as usize;
    let close: Vec<String> = words.iter().filter(|w| levenshtein(&norm(w), &input_n) <= limit).map(|w| w.to_string()).collect();
    if !close.is_empty() {
        return close;
    }
    words
        .iter()
        .filter(|w| {
            let wn = norm(w);
            levenshtein(&wn, &input_n) < len.min(wn.chars().count())
        })
        .take(1)
        .map(|w| w.to_string())
        .collect()
}

/// `ValidationContext#did_you_mean_suggestion`
fn suggestion(name: &str, options: &[String]) -> String {
    let mut s = spell(name, options);
    match s.len() {
        0 => String::new(),
        1 => format!(" (Did you mean `{}`?)", s[0]),
        _ => {
            let last = s.pop().unwrap_or_default();
            format!(" (Did you mean {} or `{last}`?)", s.iter().map(|w| format!("`{w}`")).collect::<Vec<_>>().join(", "))
        }
    }
}

// ------------------------------------------------------------- literals

/// `GraphQL::Language::Printer#print` of a value.
fn print(v: &Val) -> String {
    match v {
        Val::Int(s) => s.trim_start_matches('-').parse::<u128>().map_or_else(
            |_| s.clone(),
            |n| if s.starts_with('-') && n != 0 { format!("-{n}") } else { n.to_string() },
        ),
        Val::Float(f) => super::variables::ruby_float(*f),
        Val::Str(s) => super::variables::ruby_json(&Value::String(s.clone())),
        Val::Bool(b) => b.to_string(),
        Val::Null => "null".into(),
        Val::Enum(e) => e.clone(),
        Val::List(items) => format!("[{}]", items.iter().map(print).collect::<Vec<_>>().join(", ")),
        Val::Object(_, args) => {
            format!("{{{}}}", args.iter().map(|a| format!("{}: {}", a.name, print(&a.value))).collect::<Vec<_>>().join(", "))
        }
        Val::Var(_, n) => format!("${n}"),
    }
}

/// The first failure `LiteralValidator#validate` throws: its problem's
/// explanation and coercion message, if it has a problem.
#[derive(Debug)]
struct Invalid {
    problem: Option<(String, Option<String>)>,
}

/// `None`: Rails raises (a 500) on this literal, so no answer is ported.
type Lit = Option<Result<(), Invalid>>;

fn invalid() -> Lit {
    Some(Err(Invalid { problem: None }))
}

fn constant(v: &Val) -> bool {
    match v {
        Val::Var(..) => false,
        Val::List(items) => items.iter().all(constant),
        Val::Object(_, args) => args.iter().all(|a| constant(&a.value)),
        _ => true,
    }
}

/// A constant literal as the Ruby value a scalar's `coerce_input` gets.
fn ruby_value(v: &Val) -> Option<Value> {
    Some(match v {
        Val::Int(s) => json!(s.parse::<i64>().ok()?),
        Val::Float(f) => json!(f),
        Val::Str(s) => json!(s),
        Val::Bool(b) => json!(b),
        Val::Null => Value::Null,
        Val::List(items) => Value::Array(items.iter().map(ruby_value).collect::<Option<_>>()?),
        Val::Object(_, args) => {
            Value::Object(args.iter().map(|a| Some((a.name.clone(), ruby_value(&a.value)?))).collect::<Option<_>>()?)
        }
        Val::Enum(_) | Val::Var(..) => return None,
    })
}

fn validate_literal(s: &Schema, v: &Val, ty: Option<&TypeRef>) -> Lit {
    let Some(ty) = ty else { return invalid() };
    if matches!(v, Val::Null) {
        return if matches!(ty, TypeRef::NonNull(_)) { invalid() } else { Some(Ok(())) };
    }
    match ty {
        TypeRef::NonNull(inner) => validate_literal(s, v, Some(inner)),
        TypeRef::List(item) => {
            let items = match v {
                Val::List(items) => items.as_slice(),
                single => std::slice::from_ref(single),
            };
            for i in items {
                if let Err(e) = validate_literal(s, i, Some(item))? {
                    return Some(Err(e));
                }
            }
            Some(Ok(()))
        }
        TypeRef::Named(name) => {
            if matches!(v, Val::Var(..)) {
                return Some(Ok(()));
            }
            let Some(t) = s.ty(name) else { return invalid() };
            match t.kind {
                Kind::Scalar if constant(v) => {
                    if matches!(v, Val::Enum(_)) {
                        // `coerce_input` gets the Enum node itself
                        return match name.as_str() {
                            "URL" | "JSON" => Some(Ok(())),
                            "DateTime" | "StringMap" => None,
                            _ => Some(Err(Invalid {
                                problem: Some((format!("Could not coerce value {} to {name}", print(v)), None)),
                            })),
                        };
                    }
                    let value = ruby_value(v)?;
                    match super::variables::scalar_literal(name, &value)? {
                        None => Some(Ok(())),
                        Some((explanation, message)) => Some(Err(Invalid { problem: Some((explanation, message)) })),
                    }
                }
                Kind::Enum => match v {
                    Val::Enum(e) if t.values.iter().any(|x| x == e) => Some(Ok(())),
                    Val::Enum(e) => Some(Err(Invalid {
                        problem: Some((format!("Expected {} to be one of: {}", super::variables::ruby_json(&json!(e)), t.values.join(", ")), None)),
                    })),
                    _ => invalid(),
                },
                Kind::InputObject => {
                    let Val::Object(_, given) = v else { return invalid() };
                    for f in &t.inputs {
                        if matches!(f.ty, TypeRef::NonNull(_)) && !f.has_default && !given.iter().any(|a| a.name == f.name) {
                            return invalid();
                        }
                    }
                    for a in given {
                        let fty = t.inputs.iter().find(|f| f.name == a.name).map(|f| &f.ty);
                        if let Err(e) = validate_literal(s, &a.value, fty)? {
                            return Some(Err(e));
                        }
                    }
                    Some(Ok(()))
                }
                _ => invalid(),
            }
        }
    }
}

// ------------------------------------------------------------- visitor

#[derive(Clone, Debug, PartialEq)]
enum Seg {
    Key(String),
    Idx(usize),
}

impl Seg {
    fn json(&self) -> Value {
        match self {
            Seg::Key(k) => json!(k),
            Seg::Idx(i) => json!(i),
        }
    }
}

struct Error {
    message: String,
    nodes: Vec<usize>,
    path: Vec<Seg>,
    ext: Vec<(&'static str, Value)>,
}

/// Which AST node a directive or argument hangs on.
#[derive(Clone, Copy)]
enum Parent<'d> {
    Operation(&'d Operation),
    Field(&'d Field),
    Fragment(&'d Fragment),
    Inline(usize),
    Spread(usize),
    VarDef(&'d VarDef),
    Directive(&'d Directive),
    Object(usize),
}

#[derive(Default)]
struct Usage {
    used_by: Option<Ctx>,
    declared_by: Option<Ctx>,
    pos: usize,
    path: Vec<Seg>,
}

/// A variable context: an operation or fragment definition (by index).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Ctx {
    Op(usize),
    Frag(usize),
}

struct V<'s, 'd> {
    s: &'s Schema,
    doc: &'d Document<'d>,
    errors: Vec<Error>,
    path: Vec<Seg>,
    cur: Option<&'s TypeDef>,
    parent: Option<&'s TypeDef>,
    field_def: Option<&'s FieldDef>,
    arg_def: Option<&'s ArgDef>,
    parent_arg_def: Option<&'s ArgDef>,
    dir_def: Option<&'s DirectiveDef>,
    // OperationNamesAreValid, FragmentNamesAreUnique
    op_names: Vec<(Option<String>, Vec<usize>)>,
    frag_names: Vec<(String, Vec<usize>)>,
    schema_defs: Vec<usize>,
    // DirectivesAreDefined, UniqueDirectivesPerLocation
    undefined_dirs: HashMap<String, usize>,
    dup_dirs: HashMap<usize, usize>,
    // FragmentSpreadsArePossible
    spreads: Vec<(usize, &'d str, Option<&'s TypeDef>, Vec<Seg>)>,
    // VariablesAreUsedAndDefined
    usages: Vec<(Ctx, Vec<(String, Usage)>)>,
    ctx_stack: Vec<Ctx>,
    ctx_spreads: HashMap<Ctx, Vec<String>>,
    // VariableUsagesAreAllowed
    declared: HashMap<&'d str, &'d VarDef>,
    // DefinitionDependencies
    dd_paths: HashMap<Ctx, Vec<Seg>>,
    dd_spread_paths: HashMap<usize, Vec<Seg>>,
    dd_parent: Option<Ctx>,
    dd_dependents: HashMap<String, Vec<Option<Ctx>>>,
    dd_immediate: Vec<(Option<Ctx>, Vec<(usize, String)>)>,
    /// A literal Rails raises on (a 500): no answer is ported.
    unported: bool,
    // FieldsWillMerge: conflicts so far (capped at `max_errors`) and the
    // sub-selection pairs already compared, both for the whole document
    merge_conflicts: usize,
    max_errors: usize,
    merge_compared: HashSet<(usize, usize)>,
}

impl<'s, 'd> V<'s, 'd> {
    fn add(&mut self, message: String, nodes: Vec<usize>, path: Option<Vec<Seg>>, ext: Vec<(&'static str, Value)>) -> usize {
        self.errors.push(Error { message, nodes, path: path.unwrap_or_else(|| self.path.clone()), ext });
        self.errors.len() - 1
    }

    fn usage(&mut self, ctx: Ctx, name: &str) -> &mut Usage {
        let i = match self.usages.iter().position(|(c, _)| *c == ctx) {
            Some(i) => i,
            None => {
                self.usages.push((ctx, Vec::new()));
                self.usages.len() - 1
            }
        };
        let vars = &mut self.usages[i].1;
        let j = match vars.iter().position(|(n, _)| n == name) {
            Some(j) => j,
            None => {
                vars.push((name.to_string(), Usage::default()));
                vars.len() - 1
            }
        };
        &mut vars[j].1
    }

    fn touch_ctx(&mut self, ctx: Ctx) {
        if !self.usages.iter().any(|(c, _)| *c == ctx) {
            self.usages.push((ctx, Vec::new()));
        }
    }

    fn dd_immediate_push(&mut self, parent: Option<Ctx>, spread: (usize, String)) {
        match self.dd_immediate.iter_mut().find(|(p, _)| *p == parent) {
            Some((_, deps)) => {
                if !deps.iter().any(|d| d.0 == spread.0) {
                    deps.push(spread);
                }
            }
            None => self.dd_immediate.push((parent, vec![spread])),
        }
    }

    fn document(&mut self) {
        for (i, d) in self.doc.definitions.iter().enumerate() {
            match d {
                Definition::Operation(op) => self.operation(i, op),
                Definition::Fragment(f) => self.fragment(i, f),
                Definition::TypeSystem(pos) => self.schema_defs.push(*pos),
            }
        }
        let deps = self.resolve_dependencies();
        // after `super`, innermost rule first
        self.vars_used_and_defined();
        for (pos, name, parent, path) in std::mem::take(&mut self.spreads) {
            let frag = self.doc.definitions.iter().find_map(|d| match d {
                Definition::Fragment(f) if f.name.as_deref() == Some(name) => Some(f),
                _ => None,
            });
            if let Some(f) = frag
                && let Some(child) = self.s.ty(&f.on)
            {
                self.fragment_in_scope(parent, child, pos, Some(name), path);
            }
        }
        for (pos, name, path) in deps.unmet {
            self.add(
                format!("Fragment {name} was used, but not defined"),
                vec![pos],
                Some(path),
                vec![("code", json!("useAndDefineFragment")), ("fragmentName", json!(name))],
            );
        }
        for (pos, name, path) in deps.unused {
            if let Some(name) = name {
                self.add(
                    format!("Fragment {name} was defined, but not used"),
                    vec![pos],
                    Some(path),
                    vec![("code", json!("useAndDefineFragment")), ("fragmentName", json!(name))],
                );
            }
        }
        for (pos, name, path) in deps.cyclical {
            self.add(
                format!("Fragment {} contains an infinite loop", name.clone().unwrap_or_default()),
                vec![pos],
                Some(path),
                vec![("code", json!("infiniteLoop")), ("fragmentName", json!(name))],
            );
        }
        for (name, nodes) in std::mem::take(&mut self.frag_names) {
            if nodes.len() > 1 {
                self.add(
                    format!("Fragment name \"{name}\" must be unique"),
                    nodes,
                    None,
                    vec![("code", json!("fragmentNotUnique")), ("fragmentName", json!(name))],
                );
            }
        }
        let op_count: usize = self.op_names.iter().map(|(_, n)| n.len()).sum();
        for (name, nodes) in std::mem::take(&mut self.op_names) {
            match name {
                None if op_count > 1 => {
                    self.add(
                        "Operation name is required when multiple operations are present".into(),
                        nodes,
                        None,
                        vec![("code", json!("uniquelyNamedOperations"))],
                    );
                }
                Some(name) if nodes.len() > 1 => {
                    self.add(
                        format!("Operation name \"{name}\" must be unique"),
                        nodes,
                        None,
                        vec![("code", json!("uniquelyNamedOperations")), ("operationName", json!(name))],
                    );
                }
                _ => {}
            }
        }
        if !self.schema_defs.is_empty() {
            let nodes = self.schema_defs.clone();
            self.add(
                "Query cannot contain schema definitions".into(),
                nodes,
                None,
                vec![("code", json!("queryContainsSchemaDefinitions"))],
            );
        }
    }

    fn unique_directives(&mut self, dirs: &'d [Directive]) {
        let mut used: Vec<(&str, usize)> = Vec::new();
        for d in dirs {
            if let Some((_, first)) = used.iter().find(|(n, _)| *n == d.name).copied() {
                match self.dup_dirs.get(&first) {
                    Some(&e) => self.errors[e].nodes.push(d.pos),
                    None => {
                        let e = self.add(
                            format!("The directive \"{}\" can only be used once at this location.", d.name),
                            vec![first, d.pos],
                            None,
                            vec![("code", json!("directiveNotUniqueForLocation")), ("directiveName", json!(d.name))],
                        );
                        self.dup_dirs.insert(first, e);
                    }
                }
            } else {
                used.push((&d.name, d.pos));
            }
        }
    }

    fn operation(&mut self, idx: usize, op: &'d Operation) {
        let (prev_cur, prev_parent) = (self.cur, self.parent);
        let root = match op.kind {
            "mutation" => self.s.mutation.as_deref(),
            "subscription" => self.s.subscription.as_deref(),
            _ => Some(self.s.query.as_str()),
        };
        self.parent = self.cur;
        self.cur = root.and_then(|r| self.s.ty(r));
        self.path.push(Seg::Key(match &op.name {
            Some(n) => format!("{} {n}", op.kind),
            None => op.kind.to_string(),
        }));
        self.op_body(idx, op);
        self.cur = prev_cur;
        self.parent = prev_parent;
        self.path.pop();
    }

    fn op_body(&mut self, idx: usize, op: &'d Operation) {
        if !op.directives.is_empty() {
            self.unique_directives(&op.directives);
        }
        match self.op_names.iter_mut().find(|(n, _)| *n == op.name) {
            Some((_, nodes)) => nodes.push(op.pos),
            None => self.op_names.push((op.name.clone(), vec![op.pos])),
        }
        self.fields_will_merge(&op.selections, self.cur);
        // VariableNamesAreUnique
        let mut by_name: Vec<(&str, Vec<usize>)> = Vec::new();
        for v in &op.vars {
            match by_name.iter_mut().find(|(n, _)| *n == v.name) {
                Some((_, p)) => p.push(v.pos),
                None => by_name.push((&v.name, vec![v.pos])),
            }
        }
        for (name, nodes) in by_name {
            if nodes.len() > 1 {
                self.add(
                    format!("There can only be one variable named \"{name}\""),
                    nodes,
                    None,
                    vec![("code", json!("variableNotUnique")), ("variableName", json!(name))],
                );
            }
        }
        // VariablesAreUsedAndDefined
        let ctx = Ctx::Op(idx);
        self.touch_ctx(ctx);
        self.ctx_stack.push(ctx);
        let path = self.path.clone();
        for v in &op.vars {
            let u = self.usage(ctx, &v.name);
            u.declared_by = Some(ctx);
            u.path = path.clone();
        }
        // VariableUsagesAreAllowed
        self.declared = op.vars.iter().map(|v| (v.name.as_str(), v)).collect();
        if op.kind == "subscription" && self.s.subscription.is_none() {
            self.add(
                "Schema is not configured for subscriptions".into(),
                vec![op.pos],
                None,
                vec![("code", json!("missingSubscriptionConfiguration"))],
            );
        } else if op.kind == "mutation" && self.s.mutation.is_none() {
            self.add(
                "Schema is not configured for mutations".into(),
                vec![op.pos],
                None,
                vec![("code", json!("missingMutationConfiguration"))],
            );
        } else {
            // DefinitionDependencies keys an operation's path by its name
            self.dd_paths.insert(ctx, path);
            self.dd_parent = Some(ctx);
            for v in &op.vars {
                self.var_def(v);
            }
            for d in &op.directives {
                self.directive(d, Parent::Operation(op));
            }
            self.selections(&op.selections, Parent::Operation(op));
            self.dd_parent = None;
        }
        self.ctx_stack.pop();
    }

    fn var_def(&mut self, v: &'d VarDef) {
        let base = v.ty.base();
        match self.s.ty(base) {
            None => {
                let names: Vec<String> =
                    self.s.order.iter().filter(|n| self.s.ty(n).is_some_and(|t| t.kind.input())).cloned().collect();
                self.add(
                    format!("{base} isn't a defined input type (on ${}){}", v.name, suggestion(base, &names)),
                    vec![v.pos],
                    None,
                    vec![("code", json!("variableRequiresValidType")), ("typeName", json!(base)), ("variableName", json!(v.name))],
                );
            }
            Some(t) if !t.kind.input() => {
                self.add(
                    format!("{} isn't a valid input type (on ${})", t.name, v.name),
                    vec![v.pos],
                    None,
                    vec![("code", json!("variableRequiresValidType")), ("typeName", json!(base)), ("variableName", json!(v.name))],
                );
            }
            Some(_) => {}
        }
        if let Some(default) = &v.default
            && self.s.ty(base).is_some()
        {
            match validate_literal(self.s, default, Some(&v.ty)) {
                Some(Ok(())) => {}
                Some(Err(e)) => {
                    let message =
                        e.problem.map(|p| p.0).unwrap_or_else(|| format!("Default value for ${} doesn't match type {}", v.name, v.ty));
                    self.add(
                        message,
                        vec![v.pos],
                        None,
                        vec![("code", json!("defaultValueInvalidType")), ("variableName", json!(v.name)), ("typeName", json!(v.ty.to_string()))],
                    );
                }
                None => self.unported = true,
            }
        }
        for d in &v.directives {
            self.directive(d, Parent::VarDef(v));
        }
    }

    fn fragment(&mut self, idx: usize, f: &'d Fragment) {
        let (prev_cur, prev_parent) = (self.cur, self.parent);
        self.parent = self.cur;
        self.cur = self.s.ty(&f.on);
        self.path.push(Seg::Key(format!("fragment {}", f.name.clone().unwrap_or_default())));
        if !f.directives.is_empty() {
            self.unique_directives(&f.directives);
        }
        if let Some(name) = &f.name {
            match self.frag_names.iter_mut().find(|(n, _)| n == name) {
                Some((_, nodes)) => nodes.push(f.pos),
                None => self.frag_names.push((name.clone(), vec![f.pos])),
            }
        } else {
            self.add("Fragment definition has no name".into(), vec![f.pos], None, vec![("code", json!("anonymousFragment"))]);
        }
        if self.type_exists(f.pos, Some(f.on.as_str())) && self.composite(f.pos, Some(f.on.as_str())) {
            let ctx = Ctx::Frag(idx);
            self.touch_ctx(ctx);
            self.ctx_stack.push(ctx);
            self.dd_paths.insert(ctx, self.path.clone());
            self.dd_parent = Some(ctx);
            for d in &f.directives {
                self.directive(d, Parent::Fragment(f));
            }
            self.selections(&f.selections, Parent::Fragment(f));
            self.dd_parent = None;
            self.ctx_stack.pop();
        }
        self.cur = prev_cur;
        self.parent = prev_parent;
        self.path.pop();
    }

    /// FragmentTypesExist
    fn type_exists(&mut self, pos: usize, on: Option<&str>) -> bool {
        let Some(name) = on else { return true };
        if self.s.ty(name).is_some() {
            return true;
        }
        let names: Vec<String> = self.s.order.iter().filter(|n| self.s.ty(n).is_some_and(|t| t.kind.fields())).cloned().collect();
        self.add(
            format!("No such type {name}, so it can't be a fragment condition{}", suggestion(name, &names)),
            vec![pos],
            None,
            vec![("code", json!("undefinedType")), ("typeName", json!(name))],
        );
        false
    }

    /// FragmentsAreOnCompositeTypes
    fn composite(&mut self, pos: usize, on: Option<&str>) -> bool {
        let Some(name) = on else { return true };
        if self.s.ty(name).is_some_and(|t| t.kind.composite()) {
            return true;
        }
        self.add(
            format!("Invalid fragment on type {name} (must be Union, Interface or Object)"),
            vec![pos],
            None,
            vec![("code", json!("fragmentOnNonCompositeType")), ("typeName", json!(name))],
        );
        false
    }

    /// FragmentSpreadsArePossible#validate_fragment_in_scope
    fn fragment_in_scope(&mut self, parent: Option<&'s TypeDef>, child: &'s TypeDef, pos: usize, name: Option<&str>, path: Vec<Seg>) {
        if !child.kind.fields() {
            return;
        }
        let Some(parent) = parent else { return };
        let parents = self.s.possible(parent);
        if self.s.possible(child).iter().any(|c| parents.contains(c)) {
            return;
        }
        let name = name.map(|n| format!(" {n}")).unwrap_or_default();
        self.add(
            format!("Fragment{name} on {} can't be spread inside {}", child.name, parent.name),
            vec![pos],
            Some(path),
            vec![
                ("code", json!("cannotSpreadFragment")),
                ("typeName", json!(child.name)),
                ("fragmentName", json!(if name.is_empty() { "unknown".to_string() } else { name })),
                ("parentName", json!(parent.name)),
            ],
        );
    }

    fn selections(&mut self, sels: &'d [Selection], parent: Parent<'d>) {
        for sel in sels {
            match sel {
                Selection::Field(f) => self.field(f, parent),
                Selection::Inline { pos, on, directives, selections } => {
                    let (prev_cur, prev_parent) = (self.cur, self.parent);
                    let child = match on {
                        Some(n) => self.s.ty(n),
                        None => self.cur,
                    };
                    self.path.push(Seg::Key(match on {
                        Some(n) => format!("... on {n}"),
                        None => "...".into(),
                    }));
                    self.parent = self.cur;
                    self.cur = child;
                    if !directives.is_empty() {
                        self.unique_directives(directives);
                    }
                    if self.type_exists(*pos, on.as_deref()) && self.composite(*pos, on.as_deref()) {
                        if let Some(c) = self.cur {
                            let path = self.path.clone();
                            self.fragment_in_scope(self.parent, c, *pos, None, path);
                        }
                        for d in directives {
                            self.directive(d, Parent::Inline(*pos));
                        }
                        self.selections(selections, Parent::Inline(*pos));
                    }
                    self.cur = prev_cur;
                    self.parent = prev_parent;
                    self.path.pop();
                }
                Selection::Spread { pos, name, directives } => {
                    self.path.push(Seg::Key(format!("... {name}")));
                    if !directives.is_empty() {
                        self.unique_directives(directives);
                    }
                    self.spreads.push((*pos, name, self.cur, self.path.clone()));
                    if let Some(ctx) = self.ctx_stack.last().copied() {
                        self.ctx_spreads.entry(ctx).or_default().push(name.clone());
                    }
                    self.dd_spread_paths.insert(*pos, self.path.clone());
                    self.dd_dependents.entry(name.clone()).or_default().push(self.dd_parent);
                    self.dd_immediate_push(self.dd_parent, (*pos, name.clone()));
                    for d in directives {
                        self.directive(d, Parent::Spread(*pos));
                    }
                    self.path.pop();
                }
            }
        }
    }

    fn field(&mut self, f: &'d Field, ast_parent: Parent<'d>) {
        let parent_type = self.cur;
        let def = parent_type.and_then(|p| self.s.field(p, &f.name));
        let (prev_cur, prev_parent, prev_def) = (self.cur, self.parent, self.field_def);
        self.field_def = def;
        self.parent = self.cur;
        self.cur = def.and_then(|d| self.s.ty(d.ty.base()));
        self.path.push(Seg::Key(f.alias.clone().unwrap_or_else(|| f.name.clone())));
        self.field_body(f, ast_parent, parent_type, def);
        self.field_def = prev_def;
        self.cur = prev_cur;
        self.parent = prev_parent;
        self.path.pop();
    }

    fn field_body(&mut self, f: &'d Field, ast_parent: Parent<'d>, parent_type: Option<&'s TypeDef>, def: Option<&'s FieldDef>) {
        if !f.directives.is_empty() {
            self.unique_directives(&f.directives);
        }
        let Some(pt) = parent_type else { return };
        let Some(def) = def else {
            if pt.kind == Kind::Union {
                self.add(
                    format!("Selections can't be made directly on unions (see selections on {})", pt.name),
                    vec![parent_pos(ast_parent)],
                    None,
                    vec![("code", json!("selectionMismatch")), ("nodeName", json!(pt.name))],
                );
            } else {
                let names: Vec<String> = if pt.kind.leaf() { vec![] } else { pt.fields.iter().map(|f| f.name.clone()).collect() };
                self.add(
                    format!("Field '{}' doesn't exist on type '{}'{}", f.name, pt.name, suggestion(&f.name, &names)),
                    vec![f.pos],
                    None,
                    vec![("code", json!("undefinedField")), ("typeName", json!(pt.name)), ("fieldName", json!(f.name))],
                );
            }
            return;
        };
        if !f.selections.is_empty() && fields_will_merge::may_conflict(&f.selections) {
            self.fields_will_merge(&f.selections, self.cur);
        }
        // FieldsHaveAppropriateSelections
        if let Some(t) = self.cur {
            let node_name = format!("field '{}'", f.name);
            let msg = if t.kind.leaf() && !f.selections.is_empty() {
                let strs: Vec<String> = f
                    .selections
                    .iter()
                    .map(|s| match s {
                        Selection::Field(x) => format!("\"{}\"", x.name),
                        Selection::Spread { name, .. } => format!("\"{name}\""),
                        Selection::Inline { on, .. } => format!("\"... on {} {{ ... }}\"", on.clone().unwrap_or_default()),
                    })
                    .collect();
                Some(format!(
                    "Selections can't be made on {}s ({node_name} returns {} but has selections [{}])",
                    t.kind.name(),
                    t.name,
                    strs.join(", ")
                ))
            } else if !t.kind.leaf() && f.selections.is_empty() {
                Some(format!(
                    "Field must have selections ({node_name} returns {} but has no selections. Did you mean '{} {{ ... }}'?)",
                    t.name, f.name
                ))
            } else {
                None
            };
            if let Some(msg) = msg {
                self.add(
                    msg,
                    vec![f.pos],
                    None,
                    vec![("code", json!("selectionMismatch")), ("nodeName", json!(node_name)), ("typeName", json!(t.name))],
                );
                return;
            }
        }
        self.required_args(f.pos, "Field", &f.name, &def.args, &f.args);
        self.unique_args(&f.args);
        for a in &f.args {
            self.argument(a, Parent::Field(f));
        }
        for d in &f.directives {
            self.directive(d, Parent::Field(f));
        }
        self.selections(&f.selections, Parent::Field(f));
    }

    /// RequiredArgumentsArePresent
    fn required_args(&mut self, pos: usize, class: &str, name: &str, defs: &[ArgDef], given: &[Arg]) {
        let missing: Vec<&str> = defs
            .iter()
            .filter(|a| matches!(a.ty, TypeRef::NonNull(_)) && !a.has_default && !given.iter().any(|g| g.name == a.name))
            .map(|a| a.name.as_str())
            .collect();
        if !missing.is_empty() {
            let list = missing.join(", ");
            self.add(
                format!("{class} '{name}' is missing required arguments: {list}"),
                vec![pos],
                None,
                vec![
                    ("code", json!("missingRequiredArguments")),
                    ("className", json!(class)),
                    ("name", json!(name)),
                    ("arguments", json!(list)),
                ],
            );
        }
    }

    /// ArgumentNamesAreUnique
    fn unique_args(&mut self, args: &'d [Arg]) {
        if args.len() < 2 {
            return;
        }
        let mut seen: Vec<(&str, Vec<usize>)> = Vec::new();
        for a in args {
            match seen.iter_mut().find(|(n, _)| *n == a.name) {
                Some((_, p)) => p.push(a.pos),
                None => seen.push((&a.name, vec![a.pos])),
            }
        }
        for (name, nodes) in seen {
            if nodes.len() > 1 {
                self.add(
                    format!("There can be only one argument named \"{name}\""),
                    nodes,
                    None,
                    vec![("code", json!("argumentNotUnique")), ("name", json!(name))],
                );
            }
        }
    }

    fn directive(&mut self, d: &'d Directive, parent: Parent<'d>) {
        let prev = self.dir_def;
        self.dir_def = self.s.directive(&d.name);
        match self.dir_def {
            None => match self.undefined_dirs.get(&d.name) {
                Some(&e) => self.errors[e].nodes.push(d.pos),
                None => {
                    let names: Vec<String> = self.s.directives.iter().map(|x| x.name.clone()).collect();
                    let e = self.add(
                        format!("Directive @{} is not defined{}", d.name, suggestion(&d.name, &names)),
                        vec![d.pos],
                        None,
                        vec![("code", json!("undefinedDirective")), ("directiveName", json!(d.name))],
                    );
                    self.undefined_dirs.insert(d.name.clone(), e);
                }
            },
            Some(def) => {
                let required = match parent {
                    Parent::Operation(op) => op.kind.to_uppercase(),
                    Parent::Field(_) => "FIELD".into(),
                    Parent::Inline(_) => "INLINE_FRAGMENT".into(),
                    Parent::Spread(_) => "FRAGMENT_SPREAD".into(),
                    Parent::Fragment(_) => "FRAGMENT_DEFINITION".into(),
                    Parent::VarDef(_) => "VARIABLE_DEFINITION".into(),
                    Parent::Directive(_) | Parent::Object(_) => String::new(),
                };
                if !def.locations.contains(&required) {
                    let label = |l: &str| match l {
                        "QUERY" => "queries",
                        "MUTATION" => "mutations",
                        "SUBSCRIPTION" => "subscriptions",
                        "FIELD" => "fields",
                        "FRAGMENT_DEFINITION" => "fragment definitions",
                        "FRAGMENT_SPREAD" => "fragment spreads",
                        "INLINE_FRAGMENT" => "inline fragments",
                        "VARIABLE_DEFINITION" => "variable definitions",
                        _ => "",
                    };
                    let allowed: Vec<&str> = def.locations.iter().map(|l| label(l)).collect();
                    self.add(
                        format!("'@{}' can't be applied to {} (allowed: {})", def.name, label(&required), allowed.join(", ")),
                        vec![d.pos],
                        None,
                        vec![("code", json!("directiveCannotBeApplied")), ("targetName", json!(label(&required))), ("name", json!(def.name))],
                    );
                }
                self.required_args(d.pos, "Directive", &d.name, &def.args, &d.args);
                self.unique_args(&d.args);
                for a in &d.args {
                    self.argument(a, Parent::Directive(d));
                }
            }
        }
        self.dir_def = prev;
    }

    /// The argument definitions an argument's parent node takes, and the
    /// parent's name and class for messages (`parent_definition`,
    /// `parent_name`, `node_type`).
    fn arg_owner(&self, parent: Parent<'d>) -> Option<(&'s [ArgDef], String, &'static str)> {
        match parent {
            Parent::Field(f) => self.field_def.map(|d| (d.args.as_slice(), f.alias.clone().unwrap_or_else(|| f.name.clone()), "Field")),
            Parent::Directive(d) => self.s.directive(&d.name).map(|x| (x.args.as_slice(), d.name.clone(), "Directive")),
            Parent::Object(_) => {
                let t = self.parent_arg_def.and_then(|a| self.s.ty(a.ty.base())).filter(|t| t.kind == Kind::InputObject)?;
                Some((t.inputs.as_slice(), t.name.clone(), "InputObject"))
            }
            _ => None,
        }
    }

    fn argument(&mut self, a: &'d Arg, parent: Parent<'d>) {
        // ContextMethods#on_argument
        let def = if let Some(cur) = self.arg_def {
            self.s.ty(cur.ty.base()).filter(|t| t.kind == Kind::InputObject).and_then(|t| t.inputs.iter().find(|i| i.name == a.name))
        } else if let Some(d) = self.dir_def {
            d.args.iter().find(|x| x.name == a.name)
        } else {
            self.field_def.and_then(|f| f.args.iter().find(|x| x.name == a.name))
        };
        let (prev_parent, prev_cur) = (self.parent_arg_def, self.arg_def);
        self.parent_arg_def = self.arg_def;
        self.arg_def = def;
        self.path.push(Seg::Key(a.name.clone()));
        self.argument_body(a, parent);
        self.arg_def = prev_cur;
        self.parent_arg_def = prev_parent;
        self.path.pop();
    }

    fn argument_body(&mut self, a: &'d Arg, parent: Parent<'d>) {
        let owner = self.arg_owner(parent);
        // ArgumentsAreDefined
        if let Some((defs, owner_name, kind)) = &owner
            && !defs.iter().any(|d| d.name == a.name)
        {
            let names: Vec<String> = defs.iter().map(|d| d.name.clone()).collect();
            self.add(
                format!("{kind} '{owner_name}' doesn't accept argument '{}'{}", a.name, suggestion(&a.name, &names)),
                vec![a.pos],
                None,
                vec![("code", json!("argumentNotAccepted")), ("name", json!(owner_name)), ("typeName", json!(kind)), ("argumentName", json!(a.name))],
            );
            return;
        }
        // VariableUsagesAreAllowed
        let vars: Vec<&str> = match &a.value {
            Val::List(items) => items.iter().filter_map(|v| if let Val::Var(_, n) = v { Some(n.as_str()) } else { None }).collect(),
            Val::Var(_, n) => vec![n.as_str()],
            _ => vec![],
        };
        if let Some((defs, _, _)) = &owner {
            for name in vars {
                if let Some(var) = self.declared.get(name).copied()
                    && let Some(arg_def) = defs.iter().find(|d| d.name == a.name)
                {
                    self.usage_allowed(var, arg_def, a);
                }
            }
        }
        // children: `Array(value).flatten`, nodes only
        let mut flat = Vec::new();
        flatten(&a.value, &mut flat);
        for (i, v) in flat.iter().enumerate() {
            match v {
                Val::Var(pos, name) => {
                    if let Some(ctx) = self.ctx_stack.last().copied() {
                        let path = self.path.clone();
                        let u = self.usage(ctx, name);
                        u.used_by = Some(ctx);
                        u.pos = *pos;
                        u.path = path;
                    }
                }
                Val::Object(pos, fields) => {
                    let index = flat.iter().position(|x| x == v).unwrap_or(i);
                    self.input_object(*pos, fields, index, a);
                }
                _ => {}
            }
        }
        // ArgumentLiteralsAreCompatible, after `super`
        if matches!(a.value, Val::Var(..)) {
            return;
        }
        let depth = self.path.len();
        if self.errors.iter().any(|e| e.path.len() >= depth && e.path[..depth] == self.path[..]) {
            return;
        }
        let Some((defs, owner_name, kind)) = owner else { return };
        let Some(def) = defs.iter().find(|d| d.name == a.name) else { return };
        match validate_literal(self.s, &a.value, Some(&def.ty)) {
            Some(Ok(())) => {}
            None => self.unported = true,
            Some(Err(e)) => {
                let coerce = e.problem.as_ref().and_then(|p| p.1.clone());
                let message = coerce.clone().unwrap_or_else(|| {
                    format!(
                        "Argument '{}' on {kind} '{owner_name}' has an invalid value ({}). Expected type '{}'.",
                        a.name,
                        print(&a.value),
                        def.ty
                    )
                });
                let ext = if coerce.is_some() {
                    vec![("code", json!("argumentLiteralsIncompatible")), ("typeName", json!("CoercionError"))]
                } else {
                    vec![("code", json!("argumentLiteralsIncompatible")), ("typeName", json!(kind)), ("argumentName", json!(a.name))]
                };
                self.add(message, vec![parent_pos(parent)], None, ext);
            }
        }
    }

    fn input_object(&mut self, pos: usize, fields: &'d [Arg], index: usize, holder: &'d Arg) {
        let listed = self.arg_def.is_some_and(|d| is_list(&d.ty));
        if listed {
            self.path.push(Seg::Idx(index));
        }
        // RequiredInputObjectAttributesArePresent
        let defn_args: Option<&'s [ArgDef]> = match self.parent_arg_def.and_then(|a| self.s.ty(a.ty.base())) {
            Some(t) if t.kind == Kind::InputObject => Some(&t.inputs),
            _ => self.dir_def.map(|d| d.args.as_slice()).or(self.field_def.map(|f| f.args.as_slice())),
        };
        let parent_type =
            defn_args.and_then(|args| args.iter().find(|x| x.name == holder.name)).and_then(|x| self.s.ty(x.ty.base()));
        if let Some(t) = parent_type.filter(|t| t.kind == Kind::InputObject) {
            for req in t.inputs.iter().filter(|i| matches!(i.ty, TypeRef::NonNull(_)) && !i.has_default) {
                if !fields.iter().any(|f| f.name == req.name) {
                    let mut path = self.path.clone();
                    path.push(Seg::Key(req.name.clone()));
                    self.add(
                        format!("Argument '{}' on InputObject '{}' is required. Expected type {}", req.name, t.name, req.ty),
                        vec![pos],
                        Some(path),
                        vec![
                            ("code", json!("missingRequiredInputObjectAttribute")),
                            ("argumentName", json!(req.name)),
                            ("argumentType", json!(req.ty.to_string())),
                            ("inputObjectType", json!(t.name)),
                        ],
                    );
                }
            }
        }
        // InputObjectNamesAreUnique
        let mut seen: Vec<(&str, Vec<usize>)> = Vec::new();
        for f in fields {
            match seen.iter_mut().find(|(n, _)| *n == f.name) {
                Some((_, p)) => p.push(f.pos),
                None => seen.push((&f.name, vec![f.pos])),
            }
        }
        for (name, nodes) in seen {
            if nodes.len() > 1 {
                self.add(
                    format!("There can be only one input field named \"{name}\""),
                    nodes,
                    None,
                    vec![("code", json!("inputFieldNotUnique")), ("name", json!(name))],
                );
            }
        }
        for f in fields {
            self.argument(f, Parent::Object(pos));
        }
        if listed {
            self.path.pop();
        }
    }

    /// VariableUsagesAreAllowed#validate_usage
    fn usage_allowed(&mut self, var: &'d VarDef, arg: &'s ArgDef, node: &'d Arg) {
        if self.s.ty(var.ty.base()).is_none() {
            return;
        }
        let mut var_ty = var.ty.clone();
        if var.default.is_some() && !matches!(var_ty, TypeRef::NonNull(_)) {
            var_ty = TypeRef::NonNull(Box::new(var_ty));
        }
        let mut arg_ty = &arg.ty;
        if let TypeRef::NonNull(inner) = arg_ty
            && arg.has_default
        {
            arg_ty = inner;
        }
        if let Val::List(_) = node.value {
            for _ in 0..depth_of(&node.value) {
                var_ty = TypeRef::NonNull(Box::new(TypeRef::List(Box::new(var_ty))));
            }
        }
        let error = if var_ty.base() != arg_ty.base() {
            Some("Type mismatch")
        } else if dims(&var_ty) != dims(arg_ty) {
            Some("List dimension mismatch")
        } else if !null_levels_match(arg_ty, &var_ty) {
            Some("Nullability mismatch")
        } else {
            None
        };
        if let Some(error) = error {
            self.add(
                format!("{error} on variable ${} and argument {} ({var_ty} / {})", var.name, node.name, arg.ty),
                vec![node.pos],
                None,
                vec![
                    ("code", json!("variableMismatch")),
                    ("variableName", json!(var.name)),
                    ("typeName", json!(var_ty.to_string())),
                    ("argumentName", json!(node.name)),
                    ("errorMessage", json!(error)),
                ],
            );
        }
    }

    fn vars_used_and_defined(&mut self) {
        let ops: Vec<Ctx> = self.usages.iter().map(|(c, _)| *c).filter(|c| matches!(c, Ctx::Op(_))).collect();
        for op in ops {
            let mut visited: Vec<String> = Vec::new();
            self.follow_spreads(op, op, &mut visited);
            let vars: Vec<(String, Option<Ctx>, Option<Ctx>, usize, Vec<Seg>)> = self
                .usages
                .iter()
                .find(|(c, _)| *c == op)
                .map(|(_, v)| v.iter().map(|(n, u)| (n.clone(), u.used_by, u.declared_by, u.pos, u.path.clone())).collect())
                .unwrap_or_default();
            for (name, used, declared, _, path) in &vars {
                if let (Some(d), None) = (declared, used) {
                    let by = self.ctx_name(*d);
                    let pos = self.ctx_pos(*d);
                    self.add(
                        format!("Variable ${name} is declared by {by} but not used"),
                        vec![pos],
                        Some(path.clone()),
                        vec![("code", json!("variableNotUsed")), ("variableName", json!(name))],
                    );
                }
            }
            for (name, used, declared, pos, path) in vars {
                if let (Some(u), None) = (used, declared) {
                    let by = self.ctx_name(u);
                    self.add(
                        format!("Variable ${name} is used by {by} but not declared"),
                        vec![pos],
                        Some(path),
                        vec![("code", json!("variableNotDefined")), ("variableName", json!(name))],
                    );
                }
            }
        }
    }

    fn follow_spreads(&mut self, node: Ctx, op: Ctx, visited: &mut Vec<String>) {
        let spreads: Vec<String> =
            self.ctx_spreads.get(&node).cloned().unwrap_or_default().into_iter().filter(|s| !visited.contains(s)).collect();
        for name in spreads {
            let def = self.usages.iter().map(|(c, _)| *c).find(|c| match c {
                Ctx::Frag(i) => matches!(&self.doc.definitions[*i], Definition::Fragment(f) if f.name.as_deref() == Some(name.as_str())),
                Ctx::Op(_) => false,
            });
            let Some(def) = def else { continue };
            visited.push(name.clone());
            let child: Vec<(String, Option<Ctx>, usize, Vec<Seg>)> = self
                .usages
                .iter()
                .find(|(c, _)| *c == def)
                .map(|(_, v)| v.iter().map(|(n, u)| (n.clone(), u.used_by, u.pos, u.path.clone())).collect())
                .unwrap_or_default();
            for (n, used_by, pos, path) in child {
                let parent = self.usage(op, &n);
                if used_by.is_some() {
                    parent.used_by = used_by;
                    parent.pos = pos;
                    parent.path = path;
                }
            }
            self.follow_spreads(def, op, visited);
        }
    }

    fn ctx_name(&self, c: Ctx) -> String {
        match c {
            Ctx::Op(i) | Ctx::Frag(i) => match &self.doc.definitions[i] {
                Definition::Operation(op) => op.name.clone().unwrap_or_else(|| format!("anonymous {}", op.kind)),
                Definition::Fragment(f) => f.name.clone().unwrap_or_default(),
                Definition::TypeSystem(_) => String::new(),
            },
        }
    }

    fn ctx_pos(&self, c: Ctx) -> usize {
        match c {
            Ctx::Op(i) | Ctx::Frag(i) => match &self.doc.definitions[i] {
                Definition::Operation(op) => op.pos,
                Definition::Fragment(f) => f.pos,
                Definition::TypeSystem(p) => *p,
            },
        }
    }

    /// DefinitionDependencies#resolve_dependencies
    fn resolve_dependencies(&mut self) -> Deps {
        type Item = (usize, Option<String>, Vec<Seg>);
        let mut deps = Deps { unmet: vec![], unused: vec![], cyclical: vec![] };
        let frags: Vec<(usize, &'d Fragment)> = self
            .doc
            .definitions
            .iter()
            .enumerate()
            .filter_map(|(i, d)| if let Definition::Fragment(f) = d { Some((i, f)) } else { None })
            .collect();
        let has_deps = |imm: &Vec<(Option<Ctx>, Vec<(usize, String)>)>, c: Ctx| imm.iter().any(|(p, _)| *p == Some(c));
        let mut independent: Vec<(usize, &'d Fragment)> =
            frags.iter().copied().filter(|(i, _)| !has_deps(&self.dd_immediate, Ctx::Frag(*i))).collect();
        let mut seen: HashSet<String> = HashSet::new();
        while let Some((i, f)) = independent.pop() {
            let name = f.name.clone().unwrap_or_default();
            if !seen.insert(name.clone()) {
                continue;
            }
            self.dd_immediate.retain(|(p, _)| *p != Some(Ctx::Frag(i)));
            let usages = self.dd_dependents.get(&name).cloned().unwrap_or_default();
            if usages.is_empty() {
                let path = self.dd_paths.get(&Ctx::Frag(i)).cloned();
                if let Some(path) = path {
                    deps.unused.push((f.pos, f.name.clone(), path));
                }
                continue;
            }
            let mut unique: Vec<Option<Ctx>> = Vec::new();
            for u in usages {
                if !unique.contains(&u) {
                    unique.push(u);
                }
            }
            for user in unique {
                let remaining_empty = match self.dd_immediate.iter_mut().find(|(p, _)| *p == user) {
                    Some((_, d)) => {
                        d.retain(|(_, n)| *n != name);
                        d.is_empty()
                    }
                    None => true,
                };
                if remaining_empty
                    && let Some(Ctx::Frag(j)) = user
                    && let Definition::Fragment(uf) = &self.doc.definitions[j]
                    && uf.name != f.name
                {
                    independent.push((j, uf));
                }
            }
        }
        let mut cyclical: Vec<Item> = Vec::new();
        let frag_names: HashSet<String> = frags.iter().filter_map(|(_, f)| f.name.clone()).collect();
        let mut keep = Vec::new();
        for (parent, spreads) in std::mem::take(&mut self.dd_immediate) {
            let mut left = Vec::new();
            for (pos, name) in spreads {
                if frag_names.contains(&name) {
                    left.push((pos, name));
                } else {
                    let path = self.dd_spread_paths.get(&pos).cloned().unwrap_or_default();
                    deps.unmet.push((pos, name, path));
                }
            }
            if !left.is_empty() {
                keep.push((parent, left));
            }
        }
        for (parent, _) in &keep {
            if let Some(Ctx::Frag(i)) = parent
                && let Definition::Fragment(f) = &self.doc.definitions[*i]
                && let Some(path) = self.dd_paths.get(&Ctx::Frag(*i))
            {
                cyclical.push((f.pos, f.name.clone(), path.clone()));
            }
        }
        self.dd_immediate = keep;
        deps.cyclical = cyclical;
        deps
    }
}

struct Deps {
    unmet: Vec<(usize, String, Vec<Seg>)>,
    unused: Vec<(usize, Option<String>, Vec<Seg>)>,
    cyclical: Vec<(usize, Option<String>, Vec<Seg>)>,
}

fn parent_pos(p: Parent<'_>) -> usize {
    match p {
        Parent::Operation(o) => o.pos,
        Parent::Field(f) => f.pos,
        Parent::Fragment(f) => f.pos,
        Parent::Inline(p) | Parent::Spread(p) | Parent::Object(p) => p,
        Parent::VarDef(v) => v.pos,
        Parent::Directive(d) => d.pos,
    }
}

fn flatten<'a>(v: &'a Val, out: &mut Vec<&'a Val>) {
    match v {
        Val::List(items) => items.iter().for_each(|i| flatten(i, out)),
        other => out.push(other),
    }
}

fn is_list(t: &TypeRef) -> bool {
    match t {
        TypeRef::List(_) => true,
        TypeRef::NonNull(inner) => is_list(inner),
        TypeRef::Named(_) => false,
    }
}

fn depth_of(v: &Val) -> usize {
    match v {
        Val::List(items) => 1 + items.iter().map(depth_of).max().unwrap_or(0),
        _ => 0,
    }
}

fn dims(t: &TypeRef) -> usize {
    match t {
        TypeRef::List(inner) => 1 + dims(inner),
        TypeRef::NonNull(inner) => dims(inner),
        TypeRef::Named(_) => 0,
    }
}

fn null_levels_match(arg: &TypeRef, var: &TypeRef) -> bool {
    match (arg, var) {
        (TypeRef::NonNull(_), v) if !matches!(v, TypeRef::NonNull(_)) => false,
        (TypeRef::Named(_), _) => true,
        (_, TypeRef::Named(_)) => true,
        (a, v) => {
            let v = match v {
                TypeRef::NonNull(inner) if !matches!(a, TypeRef::NonNull(_)) => inner.as_ref(),
                v => v,
            };
            let (TypeRef::List(ai) | TypeRef::NonNull(ai)) = a else { return true };
            match v {
                TypeRef::List(vi) | TypeRef::NonNull(vi) => null_levels_match(ai, vi),
                TypeRef::Named(_) => true,
            }
        }
    }
}

// ------------------------------------------------------------ analysis

/// Canvas' `graphql_tuning` plugin settings, as `GraphQLTuning` reads them.
#[derive(Clone, Copy, Debug)]
pub(super) struct Tuning {
    pub max_depth: i64,
    pub max_complexity: i64,
    pub default_page_size: i64,
    pub validate_max_errors: i64,
    pub max_tokens: i64,
    pub max_aliases: i64,
    pub max_directives: i64,
}

impl Tuning {
    pub const DEFAULT: Tuning = Tuning {
        max_depth: 15,
        max_complexity: 375_000,
        default_page_size: 20,
        validate_max_errors: 100,
        max_tokens: 5_000,
        max_aliases: 20,
        max_directives: 5,
    };

    /// `config[key].to_i` over a saved setting's hash.
    pub fn from_settings(get: impl Fn(&str) -> i64) -> Tuning {
        Tuning {
            max_depth: get("max_depth"),
            max_complexity: get("max_complexity"),
            default_page_size: get("default_page_size"),
            validate_max_errors: get("validate_max_errors"),
            max_tokens: get("max_query_string_tokens"),
            max_aliases: get("max_query_aliases"),
            max_directives: get("max_query_directives"),
        }
    }
}

struct Analysis<'s, 'd> {
    s: &'s Schema,
    frags: HashMap<&'d str, &'d Fragment>,
    vars: &'d Map<String, Value>,
    defaults: HashMap<&'d str, &'d Val>,
    tuning: Tuning,
    aliases: i64,
    directives: i64,
    max_depth: i64,
}

impl<'s, 'd> Analysis<'s, 'd> {
    fn bool_arg(&self, d: &Directive) -> Option<bool> {
        let a = d.args.iter().find(|a| a.name == "if")?;
        match &a.value {
            Val::Bool(b) => Some(*b),
            Val::Var(_, n) => match self.vars.get(n) {
                Some(Value::Bool(b)) => Some(*b),
                _ => match self.defaults.get(n.as_str()) {
                    Some(Val::Bool(b)) => Some(*b),
                    _ => None,
                },
            },
            _ => None,
        }
    }

    /// `Query#skip?`-style: `@skip(if: true)` or `@include(if: false)`.
    fn skipped(&self, dirs: &[Directive]) -> bool {
        dirs.iter().any(|d| match d.name.as_str() {
            "skip" => self.bool_arg(d) == Some(true),
            "include" => self.bool_arg(d) == Some(false),
            _ => false,
        })
    }

    fn int_arg(&self, f: &Field, name: &str) -> Option<i64> {
        let a = f.args.iter().find(|a| a.name == name)?;
        match &a.value {
            Val::Int(s) => s.parse().ok(),
            Val::Var(_, n) => match self.vars.get(n) {
                Some(v) => v.as_i64(),
                None => match self.defaults.get(n.as_str()) {
                    Some(Val::Int(s)) => s.parse().ok(),
                    _ => None,
                },
            },
            _ => None,
        }
    }

    /// Fields of selection sets grouped by response key, with fragments
    /// applied to `concrete` (every field when `None`).
    fn collect(&self, sets: &[&'d [Selection]], concrete: Option<&str>) -> Vec<(String, Vec<&'d Field>)> {
        let mut out = Vec::new();
        for sels in sets {
            self.collect_into(sels, concrete, &mut out, &mut Vec::new());
        }
        out
    }

    fn collect_into(&self, sels: &'d [Selection], concrete: Option<&str>, out: &mut Vec<(String, Vec<&'d Field>)>, seen: &mut Vec<&'d str>) {
        for sel in sels {
            match sel {
                Selection::Field(f) => {
                    let key = f.alias.clone().unwrap_or_else(|| f.name.clone());
                    match out.iter_mut().find(|(k, _)| *k == key) {
                        Some((_, v)) => v.push(f),
                        None => out.push((key, vec![f])),
                    }
                }
                Selection::Inline { on, selections, directives, .. } => {
                    if self.skipped(directives) || !self.applies(on.as_deref(), concrete) {
                        continue;
                    }
                    self.collect_into(selections, concrete, out, seen);
                }
                Selection::Spread { name, directives, .. } => {
                    if self.skipped(directives) || seen.contains(&name.as_str()) {
                        continue;
                    }
                    let Some(f) = self.frags.get(name.as_str()).copied() else { continue };
                    if !self.applies(Some(f.on.as_str()), concrete) {
                        continue;
                    }
                    seen.push(name);
                    self.collect_into(&f.selections, concrete, out, seen);
                    seen.pop();
                }
            }
        }
    }

    fn applies(&self, on: Option<&str>, concrete: Option<&str>) -> bool {
        match (on, concrete) {
            (Some(on), Some(c)) => self.s.ty(on).is_some_and(|t| t.possible.iter().any(|p| p == c)),
            _ => true,
        }
    }

    /// `QueryComplexity`: the max over the scope's possible types.
    fn complexity(&self, sets: &[&'d [Selection]], owner: &'s TypeDef) -> i64 {
        let concrete: Vec<&str> =
            if owner.kind == Kind::Object { vec![owner.name.as_str()] } else { owner.possible.iter().map(String::as_str).collect() };
        concrete
            .into_iter()
            .map(|c| {
                let scope = self.s.ty(c).unwrap_or(owner);
                self.collect(sets, Some(c)).iter().map(|(_, nodes)| self.field_complexity(scope, nodes)).sum()
            })
            .max()
            .unwrap_or(0)
    }

    fn field_complexity(&self, scope: &'s TypeDef, nodes: &[&'d Field]) -> i64 {
        let f = nodes[0];
        if nodes.iter().all(|n| self.skipped(&n.directives)) {
            return 0;
        }
        let Some(def) = self.s.field(scope, &f.name) else { return 0 };
        let children: Vec<&'d [Selection]> = nodes.iter().map(|n| n.selections.as_slice()).collect();
        let ret = self.s.ty(def.ty.base());
        let child = match ret {
            Some(t) if !t.kind.leaf() => self.complexity(&children, t),
            _ => 0,
        };
        let Some(conn) = ret.filter(|t| t.name.ends_with("Connection") && t.fields.iter().any(|x| x.name == "pageInfo")) else {
            return 1 + child;
        };
        let size = match (self.int_arg(f, "first"), self.int_arg(f, "last")) {
            (Some(a), Some(b)) => a.max(b),
            (Some(a), None) | (None, Some(a)) => a,
            (None, None) => self.tuning.default_page_size,
        };
        let mut meta = 0;
        for (_, sub) in self.collect(&children, Some(conn.name.as_str())) {
            meta += 1;
            if sub[0].name != "nodes" && sub[0].name != "edges" {
                let sets: Vec<&'d [Selection]> = sub.iter().map(|n| n.selections.as_slice()).collect();
                meta += self.collect(&sets, None).len() as i64;
            }
        }
        size * (child - meta) + meta + 1
    }

    /// `QueryDepth` and `CanvasAntiabuseAnalyzer` over the operation.
    fn walk(&mut self, sels: &'d [Selection], depth: i64, seen: &mut Vec<&'d str>) {
        for sel in sels {
            match sel {
                Selection::Field(f) => {
                    if f.alias.is_some() {
                        self.aliases += 1;
                    }
                    self.directives += f.directives.len() as i64;
                    let skipped = self.skipped(&f.directives);
                    let d = if skipped { depth } else { depth + 1 };
                    self.max_depth = self.max_depth.max(d);
                    self.walk(&f.selections, d, seen);
                }
                Selection::Inline { selections, directives, .. } => {
                    let d = if self.skipped(directives) { -1_000 } else { depth };
                    self.walk(selections, d, seen);
                }
                Selection::Spread { name, directives, .. } => {
                    let Some(f) = self.frags.get(name.as_str()).copied() else { continue };
                    if seen.contains(&name.as_str()) {
                        continue;
                    }
                    seen.push(name);
                    let d = if self.skipped(directives) { -1_000 } else { depth };
                    self.walk(&f.selections, d, seen);
                    seen.pop();
                }
            }
        }
    }
}

// ----------------------------------------------------------------- entry

/// Rails' answer to a document no Rust resolver takes, when it is an error
/// graphql-ruby raises before any resolver runs: parse errors, the missing
/// operation, static validation, variable coercion and the query analyzers.
/// `None` when the document passes them all (or uses a rule not ported).
/// Without `vars` only parsing and static validation run.
pub(super) fn errors(text: &str, op_name: Option<&str>, vars: Option<&Map<String, Value>>, tuning: Tuning) -> Option<Value> {
    let doc = match super::ruby_parse::parse(text, usize::try_from(tuning.max_tokens).unwrap_or(0)) {
        Ok(doc) => doc,
        Err(e) => return Some(json!({ "errors": [e.to_json()] })),
    };
    // `Query#find_operation`
    let ops: Vec<&Operation> =
        doc.definitions.iter().filter_map(|d| if let Definition::Operation(o) = d { Some(o) } else { None }).collect();
    let mut by_name: Vec<(Option<&str>, &Operation)> = Vec::new();
    for o in &ops {
        match by_name.iter_mut().find(|(n, _)| *n == o.name.as_deref()) {
            Some(slot) => slot.1 = o,
            None => by_name.push((o.name.as_deref(), o)),
        }
    }
    let selected = if by_name.is_empty() {
        None
    } else if op_name.is_none() && by_name.len() == 1 {
        Some(by_name[0].1)
    } else {
        match by_name.iter().find(|(n, _)| *n == op_name) {
            Some((_, o)) => Some(*o),
            None => {
                let message = match op_name {
                    None => "An operation name is required".to_string(),
                    Some(n) => format!("No operation named \"{n}\""),
                };
                return Some(json!({ "errors": [{ "message": message }] }));
            }
        }
    };
    let s = schema();
    let mut v = V {
        s,
        doc: &doc,
        errors: Vec::new(),
        path: Vec::new(),
        cur: None,
        parent: None,
        field_def: None,
        arg_def: None,
        parent_arg_def: None,
        dir_def: None,
        op_names: Vec::new(),
        frag_names: Vec::new(),
        schema_defs: Vec::new(),
        undefined_dirs: HashMap::new(),
        dup_dirs: HashMap::new(),
        spreads: Vec::new(),
        usages: Vec::new(),
        ctx_stack: Vec::new(),
        ctx_spreads: HashMap::new(),
        declared: HashMap::new(),
        dd_paths: HashMap::new(),
        dd_spread_paths: HashMap::new(),
        dd_parent: None,
        dd_dependents: HashMap::new(),
        dd_immediate: Vec::new(),
        unported: false,
        merge_conflicts: 0,
        max_errors: usize::try_from(tuning.validate_max_errors).unwrap_or(0),
        merge_compared: HashSet::new(),
    };
    v.document();
    if v.unported {
        return None;
    }
    if !v.errors.is_empty() {
        let max = usize::try_from(tuning.validate_max_errors).unwrap_or(0);
        let out: Vec<Value> = v
            .errors
            .iter()
            .take(if max == 0 { usize::MAX } else { max })
            .map(|e| {
                let mut m = Map::new();
                m.insert("message".into(), json!(e.message));
                let locs: Vec<Value> = e
                    .nodes
                    .iter()
                    .map(|p| {
                        let (line, column) = doc.line_col(*p);
                        json!({ "line": line, "column": column })
                    })
                    .collect();
                m.insert("locations".into(), Value::Array(locs));
                m.insert("path".into(), Value::Array(e.path.iter().map(Seg::json).collect()));
                m.insert("extensions".into(), Value::Object(e.ext.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()));
                Value::Object(m)
            })
            .collect();
        return Some(json!({ "errors": out }));
    }
    let op = selected?;
    let vars = vars?;
    // variable coercion, on a document async-graphql reads the same way
    if async_graphql_parser::parse_query(text).is_ok() {
        let op_filter = op.name.as_deref().or(op_name);
        if let super::variables::Coerced::Errors(errs) = super::variables::coerce_with_op(
            text,
            op_filter,
            vars,
            usize::try_from(tuning.validate_max_errors).unwrap_or(0),
        ) {
            return Some(json!({ "errors": errs }));
        }
    }
    // analyzers: CanvasAntiabuseAnalyzer, then MaxQueryDepth, MaxQueryComplexity
    let frags: HashMap<&str, &Fragment> = doc
        .definitions
        .iter()
        .filter_map(|d| if let Definition::Fragment(f) = d { f.name.as_deref().map(|n| (n, f)) } else { None })
        .collect();
    let defaults = op.vars.iter().filter_map(|vd| vd.default.as_ref().map(|d| (vd.name.as_str(), d))).collect();
    let mut a = Analysis { s, frags, vars, defaults, tuning, aliases: 0, directives: 0, max_depth: 0 };
    a.walk(&op.selections, 0, &mut Vec::new());
    let mut errs = Vec::new();
    if a.aliases > tuning.max_aliases {
        errs.push(json!({ "message": "max query aliases exceeded" }));
    }
    if a.directives > tuning.max_directives {
        errs.push(json!({ "message": "max query directives exceeded" }));
    }
    if a.max_depth > tuning.max_depth {
        errs.push(json!({ "message": format!("Query has depth of {}, which exceeds max depth of {}", a.max_depth, tuning.max_depth) }));
    }
    let root = match op.kind {
        "mutation" => s.mutation.as_deref(),
        "subscription" => s.subscription.as_deref(),
        _ => Some(s.query.as_str()),
    };
    if let Some(root) = root.and_then(|r| s.ty(r)) {
        let c = a.complexity(&[op.selections.as_slice()], root);
        if c > tuning.max_complexity {
            errs.push(json!({ "message": format!("Query has complexity of {c}, which exceeds max complexity of {}", tuning.max_complexity) }));
        }
    }
    (!errs.is_empty()).then(|| json!({ "errors": errs }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str) -> Value {
        errors(text, None, Some(&Map::new()), Tuning::DEFAULT).unwrap_or(Value::Null)
    }

    /// Answers recorded from Rails (graphql-ruby 2.5.23) on the same documents.
    #[test]
    fn matches_rails_errors() {
        let cases: &[(&str, &str)] = &[
            (r#"{ course(id: "1") { nope } }"#, r#"{"errors":[{"message":"Field 'nope' doesn't exist on type 'Course'","locations":[{"line":1,"column":21}],"path":["query","course","nope"],"extensions":{"code":"undefinedField","typeName":"Course","fieldName":"nope"}}]}"#),
            ("{ nope }", r#"{"errors":[{"message":"Field 'nope' doesn't exist on type 'Query' (Did you mean `node`?)","locations":[{"line":1,"column":3}],"path":["query","nope"],"extensions":{"code":"undefinedField","typeName":"Query","fieldName":"nope"}}]}"#),
            (r#"{ course(id: "1", nope: 1) { _id } }"#, r#"{"errors":[{"message":"Field 'course' doesn't accept argument 'nope'","locations":[{"line":1,"column":19}],"path":["query","course","nope"],"extensions":{"code":"argumentNotAccepted","name":"course","typeName":"Field","argumentName":"nope"}}]}"#),
            ("{ course(id: true) { _id } }", r#"{"errors":[{"message":"Argument 'id' on Field 'course' has an invalid value (true). Expected type 'ID'.","locations":[{"line":1,"column":3}],"path":["query","course","id"],"extensions":{"code":"argumentLiteralsIncompatible","typeName":"Field","argumentName":"id"}}]}"#),
            (r#"{ course(id: "1") { _id { x } } }"#, r#"{"errors":[{"message":"Selections can't be made on scalars (field '_id' returns ID but has selections [\"x\"])","locations":[{"line":1,"column":21}],"path":["query","course","_id"],"extensions":{"code":"selectionMismatch","nodeName":"field '_id'","typeName":"ID"}}]}"#),
            ("query X { course(id: $id) { _id } }", r#"{"errors":[{"message":"Variable $id is used by X but not declared","locations":[{"line":1,"column":22}],"path":["query X","course","id"],"extensions":{"code":"variableNotDefined","variableName":"id"}}]}"#),
            (r#"query X($id: ID) { course(id: "1") { _id } }"#, r#"{"errors":[{"message":"Variable $id is declared by X but not used","locations":[{"line":1,"column":1}],"path":["query X"],"extensions":{"code":"variableNotUsed","variableName":"id"}}]}"#),
            ("query X { __typename } query X { __typename }", r#"{"errors":[{"message":"Operation name \"X\" must be unique","locations":[{"line":1,"column":1},{"line":1,"column":24}],"path":[],"extensions":{"code":"uniquelyNamedOperations","operationName":"X"}}]}"#),
            ("{ __typename } query Y { __typename }", r#"{"errors":[{"message":"Operation name is required when multiple operations are present","locations":[{"line":1,"column":1}],"path":[],"extensions":{"code":"uniquelyNamedOperations"}}]}"#),
            (r#"{ course(id: "1") { ...F } }"#, r#"{"errors":[{"message":"Fragment F was used, but not defined","locations":[{"line":1,"column":21}],"path":["query","course","... F"],"extensions":{"code":"useAndDefineFragment","fragmentName":"F"}}]}"#),
            ("query X { __typename } fragment A on Course { _id }", r#"{"errors":[{"message":"Fragment A was defined, but not used","locations":[{"line":1,"column":24}],"path":["fragment A"],"extensions":{"code":"useAndDefineFragment","fragmentName":"A"}}]}"#),
            (r#"query X { course(id: "1") { ...A } } fragment A on User { _id }"#, r#"{"errors":[{"message":"Fragment A on User can't be spread inside Course","locations":[{"line":1,"column":29}],"path":["query X","course","... A"],"extensions":{"code":"cannotSpreadFragment","typeName":"User","fragmentName":" A","parentName":"Course"}}]}"#),
            ("subscription S { __typename }", r#"{"errors":[{"message":"Schema is not configured for subscriptions","locations":[{"line":1,"column":1}],"path":["subscription S"],"extensions":{"code":"missingSubscriptionConfiguration"}}]}"#),
            ("mutation M { nope { x } }", r#"{"errors":[{"message":"Field 'nope' doesn't exist on type 'Mutation'","locations":[{"line":1,"column":14}],"path":["mutation M","nope"],"extensions":{"code":"undefinedField","typeName":"Mutation","fieldName":"nope"}}]}"#),
            ("query X { __typename } query Y { __typename }", r#"{"errors":[{"message":"An operation name is required"}]}"#),
        ];
        for (doc, want) in cases {
            let want: Value = serde_json::from_str(want).unwrap();
            assert_eq!(run(doc), want, "{doc}");
        }
        let got = run(r#"query X { course(id: "1") { ...A } } fragment A on Course { ...B } fragment B on Course { ...A }"#);
        assert_eq!(got["errors"][0]["message"], "Fragment A contains an infinite loop");
        assert_eq!(got["errors"][0]["locations"], json!([{"line": 1, "column": 38}]));
        assert_eq!(got["errors"][1]["message"], "Fragment B contains an infinite loop");
    }

    #[test]
    fn analyzers_match_rails() {
        let deep = "query D($id: ID!) { course(id: $id) { assignmentsConnection { nodes { course { assignmentsConnection { nodes { course { assignmentsConnection { nodes { course { assignmentsConnection { nodes { course { assignmentsConnection { nodes { _id } } } } } } } } } } } } } } } }";
        let vars: Map<String, Value> = serde_json::from_str(r#"{"id":"1"}"#).unwrap();
        let got = errors(deep, None, Some(&vars), Tuning::DEFAULT).unwrap();
        assert_eq!(
            got,
            json!({"errors": [
                {"message": "Query has depth of 16, which exceeds max depth of 15"},
                {"message": "Query has complexity of 3705263, which exceeds max complexity of 375000"}
            ]})
        );
        let aliases = format!("query X($id: ID!) {{ {} }}", (0..21).map(|i| format!("a{i}: course(id: $id) {{ _id }}")).collect::<Vec<_>>().join(" "));
        assert_eq!(errors(&aliases, None, Some(&vars), Tuning::DEFAULT).unwrap(), json!({"errors": [{"message": "max query aliases exceeded"}]}));
    }

    /// The registered UI documents (and, with `GQL_DOCS`, the whole w29
    /// inventory) pass static validation.
    #[test]
    fn every_ui_document_is_valid() {
        let registered: Map<String, Value> = serde_json::from_str(include_str!("docs/w30.json")).unwrap();
        assert!(registered.len() > 40);
        for (key, doc) in &registered {
            assert_eq!(errors(doc.as_str().unwrap(), None, None, Tuning::DEFAULT), None, "{key}");
        }
        let Ok(path) = std::env::var("GQL_DOCS") else { return };
        let docs: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let mut failed = Vec::new();
        for d in docs {
            for key in ["doc", "apollo_doc"] {
                // Apollo answers `@client` and cache-only documents itself;
                // `CreateGroupCategory` is unused and not in the schema
                let name = d["name"].as_str().unwrap_or_default();
                if ["GroupsQuery", "LoadedGroupsQuery", "ContextGroupsLoadedQuery", "CreateGroupCategory"].contains(&name) {
                    continue;
                }
                let Some(t) = d[key].as_str().filter(|t| !t.contains("@client")) else { continue };
                if let Some(e) = errors(t, Some(name), None, Tuning::DEFAULT) {
                    failed.push(format!("{name} {key}: {e}"));
                }
            }
        }
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    }
}
