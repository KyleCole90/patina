//! `doc:openapi`: `lib/swagger_yard/open_api_generator.rb` and `canvas_adapter.rb`
//! on top of the parts of swagger_yard 1.1.1 that Canvas reaches. The spec is
//! built as the hash Ruby has after its `JSON.parse(JSON.generate(...))` round
//! trip, then put through the same fix-up passes and dumped with Psych rules.

use crate::routes::RouteTable;
use crate::yard::{YardClass, YardMethod, YardRegistry, YardTag};
use indexmap::{IndexMap, IndexSet};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const MODEL_PATH: &str = "#/components/schemas/";
const HTTP_METHODS: [&str; 5] = ["get", "post", "put", "patch", "delete"];
const PER_PAGE: u32 = 10;
const MAX_PER_PAGE: u32 = 100;

/// `rake doc:openapi[output_path]`: write the spec and print the Ruby summary.
pub fn run(repo_root: &Path, output_path: &Path) -> Result<(), String> {
    let spec = generate(repo_root, &mut |line| println!("{line}"))?;
    println!("💾 Writing OpenAPI spec to: {}", output_path.display());
    if let Some(dir) = output_path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    fs::write(output_path, to_yaml(&spec)).map_err(|e| format!("{}: {e}", output_path.display()))?;
    let count = |v: Option<&Value>| v.and_then(Value::as_object).map_or(0, Map::len);
    let bar = "=".repeat(60);
    println!();
    println!("{bar}");
    println!("✅ Successfully generated OpenAPI spec!");
    println!("{bar}");
    println!("📊 Endpoints: {}", count(spec.get("paths")));
    println!("📦 Schemas: {}", count(spec.pointer("/components/schemas")));
    println!("📁 Output: {}", output_path.display());
    println!("{bar}");
    Ok(())
}

/// `YAML.dump(openapi_spec)`.
pub fn to_yaml(spec: &Value) -> String {
    canvas_core::yaml::encode(&to_ruby(spec))
}

fn to_ruby(v: &Value) -> canvas_core::yaml::Value {
    use canvas_core::yaml::Value as R;
    match v {
        Value::Null => R::Nil,
        Value::Bool(b) => R::Bool(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => R::Int(i),
            None => R::Float(n.as_f64().unwrap_or(0.0)),
        },
        Value::String(s) => R::Str(s.clone()),
        Value::Array(a) => R::Array(a.iter().map(to_ruby).collect()),
        Value::Object(o) => R::Hash(o.iter().map(|(k, v)| (R::Str(k.clone()), to_ruby(v))).collect()),
    }
}

/// Build the spec the way `OpenApiGenerator.generate` does, logging progress.
pub fn generate(repo_root: &Path, log: &mut dyn FnMut(&str)) -> Result<Value, String> {
    log("🔍 Parsing Canvas YARD documentation...");
    log("🔌 Installing Canvas SwaggerYard Adapter...");
    let files = controller_files(repo_root);
    let mut adapter = Adapter::default();
    adapter.load_routes(repo_root, log)?;
    adapter.collect_model_schemas(repo_root, &files, log);
    log("📖 Parsing YARD documentation with Canvas adapter...");
    let groups = adapter.parse_controllers(repo_root, &files);
    let mut spec = adapter.to_h(&groups);

    log("🔧 Making operation IDs unique for multi-context routes...");
    make_operation_ids_unique(&mut spec);
    log("🔧 Resolving duplicate paths...");
    resolve_duplicate_paths(&mut spec);
    log("🔧 Removing paths with unresolved template variables...");
    paths_mut(&mut spec).retain(|path, _| !path.contains("#{"));
    log("🔧 Cleaning up invalid path parameters...");
    cleanup_invalid_path_parameters(&mut spec);
    log("🔧 Ensuring all path parameters are defined...");
    ensure_path_parameters(&mut spec);
    log("🔧 Final verification of path parameters...");
    ensure_path_parameters(&mut spec);
    log("🔧 Applying targeted fixes for specific endpoints...");
    fix_problematic_endpoints(&mut spec);
    log("🔧 Fixing enum type mismatches...");
    for_each_operation_schema(&mut spec, &fix_enum_in_schema);
    log("🔧 Fixing array schemas without items...");
    for_each_operation_schema(&mut spec, &fix_array_schema);

    spec["servers"] = json!([{
        "url": "https://{instance}.instructure.com",
        "description": "Canvas LMS Instance",
        "variables": {"instance": {"default": "canvas", "description": "Your Canvas instance subdomain"}}
    }]);
    spec["components"]["securitySchemes"] = json!({"bearer": {
        "type": "http", "scheme": "bearer", "bearerFormat": "token", "description": "Canvas API access token"
    }});
    spec["security"] = json!([{"bearer": []}]);

    log("🔧 Adding Canvas model schemas to components...");
    let schemas = spec["components"]["schemas"].as_object_mut().expect("schemas");
    for (name, schema) in &adapter.schemas {
        schemas.insert(name.clone(), schema.clone());
    }
    log("🔧 Replacing response objects with schema references...");
    replace_responses_with_schema_refs(&mut spec, &adapter.operation_models);
    log("🔧 Adding Canvas examples to operations...");
    add_canvas_examples(&mut spec, &adapter.examples);
    log("🔧 Deduplicating tags...");
    let mut seen = IndexSet::new();
    if let Some(tags) = spec["tags"].as_array_mut() {
        tags.retain(|t| seen.insert(t["name"].clone().to_string()));
    }
    Ok(spec)
}

// ---------------------------------------------------------------------------
// Ruby helpers
// ---------------------------------------------------------------------------

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).unwrap())
}

fn ruby_strip(s: &str) -> &str {
    s.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r' | '\0'))
}

fn truthy(v: Option<&Value>) -> Option<&Value> {
    v.filter(|v| !matches!(v, Value::Null | Value::Bool(false)))
}

fn ruby_to_s(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Ruby's `Dir.glob` order: entries sorted per directory, depth first.
fn ruby_glob(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            ruby_glob(&p, out);
        } else if p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with("_controller.rb")) {
            out.push(p);
        }
    }
}

/// `CanvasAdapter.controller_patterns`, relative to `repo_root`.
pub fn controller_files(repo_root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    ruby_glob(&repo_root.join("app/controllers"), &mut found);
    if let Ok(rd) = fs::read_dir(repo_root.join("gems/plugins")) {
        let mut plugins: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        plugins.sort();
        for p in plugins {
            ruby_glob(&p.join("app/controllers"), &mut found);
        }
    }
    found
        .into_iter()
        .filter_map(|p| p.strip_prefix(repo_root).ok().map(|r| r.to_string_lossy().into_owned()))
        .collect()
}

/// `JSON.parse` with the json gem's default leniency for `/* */` and `//` comments.
fn ruby_json_parse(text: &str) -> Option<Value> {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_str = false;
    while let Some(c) = chars.next() {
        if in_str {
            // The json gem takes raw control characters inside strings.
            if (c as u32) < 0x20 {
                out.push_str(&format!("\\u{:04x}", c as u32));
                continue;
            }
            out.push(c);
            if c == '\\' {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match (c, chars.peek()) {
            ('"', _) => {
                in_str = true;
                out.push(c);
            }
            ('/', Some('/')) => {
                for n in chars.by_ref() {
                    if n == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            ('/', Some('*')) => {
                chars.next();
                let mut prev = ' ';
                for n in chars.by_ref() {
                    if prev == '*' && n == '/' {
                        break;
                    }
                    prev = n;
                }
                out.push(' ');
            }
            _ => out.push(c),
        }
    }
    serde_json::from_str(&out).ok()
}

// ---------------------------------------------------------------------------
// YARD tag factory (`YARD::Tags::DefaultFactory`)
// ---------------------------------------------------------------------------

/// `extract_types_and_name_from_text_unstripped`: (before, list, rest).
fn yard_types_unstripped(text: &str) -> (Option<String>, Option<Vec<String>>, String) {
    static QUOTE_D: OnceLock<Regex> = OnceLock::new();
    static QUOTE_S: OnceLock<Regex> = OnceLock::new();
    static METH: OnceLock<Regex> = OnceLock::new();
    let chars: Vec<char> = text.chars().collect();
    let mut e = 0usize;
    let mut before = String::new();
    let mut list = vec![String::new()];
    let mut level: i32 = 0;
    let mut seen_space = false;
    let mut last_seen = '\0';
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' || c == '\'' {
            let rx = if c == '"' { re(&QUOTE_D, r#""[^\n]+?""#) } else { re(&QUOTE_S, r"'[^\n]+?'") };
            let rest: String = chars[i..].iter().collect();
            if let Some(m) = rx.find(&rest) {
                list.last_mut().unwrap().push_str(m.as_str());
                i += m.as_str().chars().count();
                continue;
            }
        }
        if level > 0 && c == '#' {
            let rx = re(
                &METH,
                r"[a-zA-Z_]\w*[!?=]?|[-+~]@|<<|>>|=~|===?|![=~]?|<=>|[<>]=?|\*\*|[-/+%^&*~`|]|\[\]=?",
            );
            let rest: String = chars[i + 1..].iter().collect();
            if let Some(m) = rx.find(&rest) {
                let last = list.last_mut().unwrap();
                last.push(c);
                last.push_str(m.as_str());
                i += m.as_str().chars().count() + 1;
                continue;
            }
        }
        if "[({<".contains(c) {
            if level > 0 {
                list.last_mut().unwrap().push(c);
            }
            level += 1;
        } else if ">})]".contains(c) {
            if !(last_seen == '=' && c == '>') {
                level -= 1;
            }
            if level == 0 {
                e = i;
                break;
            }
            list.last_mut().unwrap().push(c);
        } else if c == ',' && level == 1 {
            list.push(String::new());
        } else if !c.is_whitespace() && level == 0 {
            if seen_space && list.len() == 1 && list[0].is_empty() {
                e = i;
                break;
            }
            before.push(c);
        } else if (c == ' ' || c == '\t') && level == 0 && !before.is_empty() {
            seen_space = true;
        } else if level >= 1 {
            list.last_mut().unwrap().push(c);
        } else if level == 0 && c == '\n' {
            e = i;
            break;
        }
        last_seen = c;
        i += 1;
    }
    let before = (!before.is_empty()).then_some(before);
    if list.len() == 1 && list[0].is_empty() {
        (None, None, text.to_string())
    } else {
        let rest: String = chars.get(e + 1..).map(|r| r.iter().collect()).unwrap_or_default();
        (before, Some(list), rest)
    }
}

/// `extract_types_and_name_from_text`: (name, types, text).
fn yard_types(text: &str) -> (Option<String>, Option<Vec<String>>, String) {
    let (before, list, rest) = yard_types_unstripped(text);
    match list {
        None => (None, None, ruby_strip(&rest).to_string()),
        Some(list) => (
            before.map(|b| ruby_strip(&b).to_string()),
            Some(list.iter().map(|t| ruby_strip(t).to_string()).collect()),
            ruby_strip(&rest).to_string(),
        ),
    }
}

/// `parse_tag_with_types_and_name`: (types, name, text).
fn tag_with_types_and_name(raw: &str) -> (Option<Vec<String>>, Option<String>, String) {
    let (name, types, text) = yard_types(raw);
    if name.is_some() {
        return (types, name, text);
    }
    let stripped = ruby_strip(&text);
    if stripped.is_empty() {
        return (types, None, String::new());
    }
    match stripped.find(|c: char| c.is_ascii_whitespace()) {
        Some(at) => (types, Some(stripped[..at].to_string()), ruby_strip(&stripped[at..]).to_string()),
        None => (types, Some(stripped.to_string()), String::new()),
    }
}

/// `parse_tag_with_types`; `None` when YARD rejects the tag (a name before the types).
fn tag_with_types(raw: &str) -> Option<(Option<Vec<String>>, String)> {
    let (name, types, text) = yard_types(raw);
    name.is_none().then_some((types, text))
}

fn tags<'a>(tags: &'a [YardTag], name: &str) -> impl Iterator<Item = &'a YardTag> {
    let name = name.to_string();
    tags.iter().filter(move |t| t.tag_name == name)
}

// ---------------------------------------------------------------------------
// Canvas model schemas (`@model` and lib/schemas/docs)
// ---------------------------------------------------------------------------

fn sanitize_schema_name(name: &str) -> String {
    name.replace("::", "_")
}

fn convert_canvas_schema(cs: &Value) -> Option<Value> {
    let mut out = Map::new();
    out.insert("type".into(), json!("object"));
    if let Some(props) = truthy(cs.get("properties")) {
        let props = props.as_object()?;
        let mut converted = Map::new();
        for (k, v) in props {
            converted.insert(k.clone(), convert_property(v)?);
        }
        out.insert("properties".into(), Value::Object(converted));
    }
    if let Some(req) = truthy(cs.get("required")) {
        let req = if req.is_string() { json!([req]) } else { req.clone() };
        out.insert("required".into(), req);
    }
    if let Some(desc) = truthy(cs.get("description")) {
        out.insert("description".into(), desc.clone());
    }
    let mut out = Value::Object(out);
    clean_schema_type_conflicts(&mut out);
    Some(fix_refs(&out))
}

fn schema_ref(name: &Value) -> Value {
    json!({"$ref": format!("{MODEL_PATH}{}", sanitize_schema_name(&ruby_to_s(name)))})
}

fn convert_property(prop: &Value) -> Option<Value> {
    let prop = prop.as_object()?;
    if let Some(r) = truthy(prop.get("$ref")) {
        return Some(schema_ref(r));
    }
    let mut c = Map::new();
    if let Some(t) = truthy(prop.get("type")) {
        if let Some(types) = t.as_array() {
            let types: Vec<String> = types.iter().map(|t| ruby_to_s(t).to_lowercase()).collect();
            if types.iter().any(|t| t == "null") {
                if let Some(first) = types.iter().find(|t| *t != "null") {
                    c.insert("type".into(), json!(convert_single_type(first)));
                    c.insert("nullable".into(), json!(true));
                    if let Some(f) = special_format(first) {
                        c.insert("format".into(), json!(f));
                    }
                }
            } else if let Some(first) = types.first() {
                c.insert("type".into(), json!(convert_single_type(first)));
            } else {
                c.insert("type".into(), Value::Null);
            }
        } else {
            let t = ruby_to_s(t).to_lowercase();
            match special_format(&t) {
                Some(f) => {
                    c.insert("type".into(), json!("string"));
                    c.insert("format".into(), json!(f));
                }
                None => {
                    c.insert("type".into(), json!(t));
                }
            }
        }
    }
    if let Some(d) = truthy(prop.get("description")) {
        c.insert("description".into(), d.clone());
    }
    if let Some(ex) = truthy(prop.get("example")) {
        c.insert("example".into(), ex.clone());
    }
    if let Some(f) = truthy(prop.get("format")) {
        if truthy(c.get("format")).is_none() {
            c.insert("format".into(), f.clone());
        }
    }
    let enum_values = truthy(prop.get("allowableValues")).and_then(|a| truthy(a.get("values"))).cloned();
    let is_array = c.get("type") == Some(&json!("array"));
    if is_array {
        property_items(&mut c, prop)?;
        if let Some(values) = enum_values {
            match c.get_mut("items") {
                Some(Value::Object(items)) => {
                    items.insert("enum".into(), values);
                }
                Some(_) => {}
                None => {
                    c.insert("items".into(), json!({"type": "string", "enum": values}));
                }
            }
        }
    } else {
        if let Some(values) = enum_values {
            c.insert("enum".into(), values);
        }
        property_items(&mut c, prop)?;
    }
    Some(Value::Object(c))
}

fn special_format(t: &str) -> Option<&'static str> {
    match t {
        "datetime" | "date-time" => Some("date-time"),
        "date" => Some("date"),
        "uuid" => Some("uuid"),
        _ => None,
    }
}

fn convert_single_type(t: &str) -> String {
    if special_format(t).is_some() { "string".into() } else { t.into() }
}

fn property_items(c: &mut Map<String, Value>, prop: &Map<String, Value>) -> Option<()> {
    if let Some(items) = truthy(prop.get("items")) {
        let obj = items.as_object()?;
        let converted = if let Some(r) = truthy(obj.get("$ref")) {
            schema_ref(r)
        } else if let Some(t) = truthy(obj.get("type")) {
            match ruby_to_s(t).to_lowercase().as_str() {
                "datetime" | "date-time" => json!({"type": "string", "format": "date-time"}),
                "date" => json!({"type": "string", "format": "date"}),
                _ => items.clone(),
            }
        } else {
            items.clone()
        };
        c.insert("items".into(), converted);
    } else if c.get("type") == Some(&json!("array")) {
        c.insert("items".into(), json!({"type": "object"}));
    }
    Some(())
}

fn clean_schema_type_conflicts(schema: &mut Value) {
    let Some(obj) = schema.as_object_mut() else { return };
    if truthy(obj.get("type")).is_some()
        && truthy(obj.get("items")).is_some()
        && obj.get("type") != Some(&json!("array"))
    {
        obj.shift_remove("items");
    }
    if let Some(Value::Object(props)) = obj.get_mut("properties") {
        for p in props.values_mut() {
            clean_schema_type_conflicts(p);
        }
    }
    if let Some(items) = obj.get_mut("items") {
        clean_schema_type_conflicts(items);
    }
    for key in ["allOf", "anyOf", "oneOf"] {
        if let Some(Value::Array(subs)) = obj.get_mut(key) {
            for s in subs {
                clean_schema_type_conflicts(s);
            }
        }
    }
}

fn fix_refs(v: &Value) -> Value {
    match v {
        Value::Object(o) => {
            if let Some(Value::String(r)) = o.get("$ref") {
                if !r.starts_with(MODEL_PATH) {
                    return schema_ref(&json!(r));
                }
            }
            Value::Object(o.iter().map(|(k, v)| (k.clone(), fix_refs(v))).collect())
        }
        Value::Array(a) => Value::Array(a.iter().map(fix_refs).collect()),
        other => other.clone(),
    }
}

// ---------------------------------------------------------------------------
// SwaggerYard object model
// ---------------------------------------------------------------------------

struct Param {
    name: String,
    schema: Value,
    description: String,
    location: String,
    required: bool,
}

struct Operation {
    group: usize,
    ruby_method: String,
    description: String,
    summary: Option<String>,
    path: String,
    http_method: String,
    params: Vec<Param>,
    body: Option<Value>,
    /// `default_response`: (description, schema).
    response: Option<(Option<String>, Option<Value>)>,
}

impl Operation {
    fn summary(&self) -> String {
        if let Some(s) = &self.summary {
            return s.clone();
        }
        let mut parts: Vec<&str> = self.description.split("\n\n").collect();
        while parts.last() == Some(&"") {
            parts.pop();
        }
        parts.first().map(|s| s.to_string()).unwrap_or_default()
    }

    /// `add_or_update_parameter` for parameters that are not from the path template.
    fn add_or_update(&mut self, p: Param) {
        if let Some(existing) = self.params.iter_mut().find(|e| e.name == p.name) {
            existing.description = p.description;
            existing.required |= p.required;
        } else {
            self.params.push(p);
        }
    }
}

struct Group {
    class_name: String,
    resource: String,
    description: String,
    path_items: IndexMap<String, IndexMap<String, usize>>,
}

struct RouteInfo {
    method: String,
    path: String,
}

struct ModelInfo {
    model: String,
    is_array: bool,
}

#[derive(Default)]
struct Examples {
    request: Option<String>,
    response: Option<Value>,
}

#[derive(Default)]
struct Adapter {
    routes: IndexMap<String, Vec<RouteInfo>>,
    schemas: IndexMap<String, Value>,
    operation_models: HashMap<String, ModelInfo>,
    examples: HashMap<String, Examples>,
    operations: Vec<Operation>,
}

/// `CanvasAdapter`'s own `underscore`, without ActiveSupport's digit rule.
fn adapter_underscore(s: &str) -> String {
    static A: OnceLock<Regex> = OnceLock::new();
    static B: OnceLock<Regex> = OnceLock::new();
    let s = s.replace("::", "/");
    let s = re(&A, r"([A-Z]+)([A-Z][a-z])").replace_all(&s, "${1}_${2}");
    let s = re(&B, r"([a-z\d])([A-Z])").replace_all(&s, "${1}_${2}");
    s.replace('-', "_").to_lowercase()
}

impl Adapter {
    fn load_routes(&mut self, repo_root: &Path, log: &mut dyn FnMut(&str)) -> Result<(), String> {
        static PARAM: OnceLock<Regex> = OnceLock::new();
        log("📍 Loading routes from TokenScopes API...");
        let rails_env = std::env::var("RAILS_ENV").unwrap_or_else(|_| "development".into());
        let table = RouteTable::load_from_repo(repo_root, &rails_env)?;
        let mut by_action: IndexMap<String, Vec<(String, String)>> = IndexMap::new();
        for r in table.token_scopes_api_routes() {
            by_action.entry(format!("{}#{}", r.controller, r.action)).or_default().push((r.verb, r.path));
        }
        for (action, routes) in by_action {
            for (verb, path) in routes {
                let path = re(&PARAM, r":(\w+)").replace_all(&path, "{$1}").into_owned();
                let mut methods: Vec<&str> = verb.split('|').map(str::trim).filter(|m| !m.is_empty()).collect();
                if methods.is_empty() {
                    methods.push("GET");
                }
                let entries = self.routes.entry(action.clone()).or_default();
                for m in methods {
                    let method = m.to_uppercase();
                    if !entries.iter().any(|r| r.path == path && r.method == method) {
                        entries.push(RouteInfo { method, path: path.clone() });
                    }
                }
            }
        }
        let total: usize = self.routes.values().map(Vec::len).sum();
        log(&format!(
            "   Loaded {total} API routes from TokenScopes ({} controller#action pairs)",
            self.routes.len()
        ));
        Ok(())
    }

    fn collect_model_schemas(&mut self, repo_root: &Path, files: &[String], log: &mut dyn FnMut(&str)) {
        log("📦 Collecting @model schemas from controllers...");
        for file in files {
            let Ok(reg) = YardRegistry::parse_files(repo_root, std::slice::from_ref(file)) else { continue };
            'file: for cls in &reg.classes {
                let object_tags = std::iter::once(&cls.tags).chain(cls.methods.iter().map(|m| &m.tags));
                for object in object_tags {
                    for tag in tags(object, "model") {
                        let (_, name, text) = tag_with_types_and_name(&tag.raw_text);
                        let text = ruby_strip(&text);
                        let Some(name) = name.filter(|n| !ruby_strip(n).is_empty()) else { continue };
                        if text.is_empty() {
                            continue;
                        }
                        static HASH: OnceLock<Regex> = OnceLock::new();
                        let cleaned = re(&HASH, r"(?m)^#\s*").replace_all(text, "").replace("::", "_");
                        let Some(parsed) = ruby_json_parse(&cleaned) else { continue };
                        let Some(schema) = convert_canvas_schema(&parsed) else { break 'file };
                        self.schemas.insert(sanitize_schema_name(&name), schema);
                    }
                }
            }
        }
        log(&format!("   Collected {} model schemas from controllers", self.schemas.len()));
        log("📦 Loading schemas from lib/schemas/docs/...");
        let mut loaded = 0;
        for (name, schema) in crate::yard::load_lib_doc_schemas(repo_root) {
            if let Some(s) = convert_canvas_schema(&schema) {
                self.schemas.insert(sanitize_schema_name(&name), s);
                loaded += 1;
            }
        }
        log(&format!("   Loaded {loaded} schemas from lib/schemas/docs/"));
        log(&format!("   Total schemas: {}", self.schemas.len()));
    }

    /// `Specification#parse_controllers`: one API group per class, in file order.
    fn parse_controllers(&mut self, repo_root: &Path, files: &[String]) -> Vec<Group> {
        let mut seen: IndexSet<String> = IndexSet::new();
        let mut groups = Vec::new();
        for file in files {
            let Ok(src) = fs::read_to_string(repo_root.join(file)) else { continue };
            let Ok(reg) = YardRegistry::parse_files(repo_root, std::slice::from_ref(file)) else { continue };
            let lines: Vec<&str> = src.split('\n').collect();
            for cls in &reg.classes {
                if !seen.insert(cls.path.clone()) {
                    continue;
                }
                let idx = groups.len();
                groups.push(Group {
                    class_name: String::new(),
                    resource: String::new(),
                    description: String::new(),
                    path_items: IndexMap::new(),
                });
                self.add_class(&mut groups, idx, &reg, cls, &lines);
            }
        }
        groups
    }

    /// `ApiGroup#add_yard_object` for a class: `add_info`, then its children in
    /// source order. A nested class takes over the group's name and resource.
    fn add_class(&mut self, groups: &mut [Group], gi: usize, reg: &YardRegistry, cls: &YardClass, lines: &[&str]) {
        let g = &mut groups[gi];
        g.class_name = cls.path.clone();
        g.resource = cls.name.strip_suffix("Controller").unwrap_or(&cls.name).to_string();
        g.description = cls.docstring.clone();
        enum Child<'a> {
            Method(&'a YardMethod),
            Class(&'a YardClass),
        }
        let mut children: Vec<(usize, Child)> = cls.methods.iter().map(|m| (m.line, Child::Method(m))).collect();
        children.extend(reg.classes.iter().filter(|c| c.namespace == cls.path).map(|c| (c.line, Child::Class(c))));
        children.sort_by_key(|(line, _)| *line);
        for (_, child) in children {
            match child {
                Child::Method(m) => self.add_path_item(groups, gi, cls, m, lines),
                Child::Class(c) => self.add_class(groups, gi, reg, c, lines),
            }
        }
    }

    fn add_path_item(&mut self, groups: &mut [Group], gi: usize, cls: &YardClass, m: &YardMethod, lines: &[&str]) {
        let Some(api) = m.tags.iter().find(|t| t.tag_name == "API") else { return };
        let controller = adapter_underscore(&groups[gi].class_name);
        let controller = controller.strip_suffix("_controller").unwrap_or(&controller);
        let key = format!("{controller}#{}", m.name);
        let Some(routes) = self.routes.get(&key).filter(|r| !r.is_empty()) else { return };
        let (first_path, first_method) = (routes[0].path.clone(), routes[0].method.clone());
        let paths: Vec<String> = routes.iter().map(|r| r.path.clone()).collect();
        for path in paths {
            let op = self.build_operation(gi, groups, cls, m, api, &first_path, &first_method, lines);
            let oi = self.operations.len();
            self.operations.push(op);
            groups[gi].path_items.entry(path).or_default().insert(first_method.to_lowercase(), oi);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn build_operation(
        &mut self,
        gi: usize,
        groups: &[Group],
        cls: &YardClass,
        m: &YardMethod,
        api: &YardTag,
        path: &str,
        http_method: &str,
        lines: &[&str],
    ) -> Operation {
        static PATH_PARAM: OnceLock<Regex> = OnceLock::new();
        let mut op = Operation {
            group: gi,
            ruby_method: m.name.clone(),
            description: m.docstring.clone(),
            summary: None,
            path: path.to_string(),
            http_method: http_method.to_string(),
            params: Vec::new(),
            body: None,
            response: None,
        };
        for cap in re(&PATH_PARAM, r"\{([^}]+)\}").captures_iter(path) {
            let name = cap[1].to_string();
            if !op.params.iter().any(|p| p.name == name) {
                op.params.push(Param {
                    description: format!("Scope response to {name}"),
                    name,
                    schema: json!({"type": "string"}),
                    location: "path".into(),
                    required: true,
                });
            }
        }
        op.params.sort_by(|a, b| a.name.cmp(&b.name));
        let op_id = format!("{}-{}", groups[gi].resource, m.name);

        // @API: summary line, then extra description.
        let api_text = ruby_strip(&api.text).to_string();
        let mut api_lines = api_text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l));
        let summary = api_lines.next().map(|s| ruby_strip(s).to_string());
        let desc = ruby_strip(&api_lines.collect::<Vec<_>>().join("\n")).to_string();
        if let Some(s) = summary.filter(|s| !s.trim().is_empty()) {
            op.summary = Some(s);
        }
        if !desc.is_empty() {
            op.description =
                [op.description.as_str(), desc.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join("\n\n");
        }

        let mut body_params = Vec::new();
        for tag in tags(&m.tags, "argument") {
            self.add_argument(&mut op, tag, &mut body_params);
        }
        if !body_params.is_empty() {
            if op.params.iter().any(|p| p.name == "body") {
                // `add_or_update_parameter` keeps the existing entry's type.
                op.add_or_update(Param {
                    name: "body".into(),
                    schema: Value::Null,
                    description: "Request body parameters".into(),
                    location: "body".into(),
                    required: true,
                });
            } else {
                op.body = Some(request_body_schema(&body_params));
            }
        }

        for tag in tags(&m.tags, "returns") {
            let Some((types, desc)) = tag_with_types(&tag.raw_text) else { continue };
            let types = types.unwrap_or_else(|| vec!["String".into()]);
            let model_name = model_name_from_types(&types);
            let response_type = response_type(&types);
            op.response = Some((Some(desc), Some(type_schema(&response_type))));
            if let Some(model) = model_name.filter(|n| self.schemas.contains_key(n)) {
                self.operation_models
                    .insert(op_id.clone(), ModelInfo { model, is_array: response_type.contains("array") });
            }
        }

        if op.http_method.eq_ignore_ascii_case("GET") {
            let has = |n: &str| op.params.iter().any(|p| p.name == n) || (n == "body" && op.body.is_some());
            let (has_page, has_per_page) = (has("page"), has("per_page"));
            if !(has_page && has_per_page) && method_uses_pagination(cls, m, lines) {
                if !has_page {
                    op.add_or_update(query_param("page", "The page number to return. Defaults to 1.".into()));
                }
                if !has_per_page {
                    op.add_or_update(query_param(
                        "per_page",
                        format!(
                            "The number of items to return per page. Defaults to {PER_PAGE}. Maximum is {MAX_PER_PAGE}."
                        ),
                    ));
                }
            }
        }

        if let Some(tag) = tags(&m.tags, "example_request").next() {
            let text = ruby_strip(&tag.text);
            if !text.is_empty() {
                self.examples.entry(op_id.clone()).or_default().request = Some(text.to_string());
            }
        }
        if let Some(tag) = tags(&m.tags, "example_response").next() {
            let text = ruby_strip(&tag.text);
            if !text.is_empty() {
                let parsed = ruby_json_parse(text).unwrap_or_else(|| json!(text));
                self.examples.entry(op_id).or_default().response = Some(parsed);
            }
        }
        op
    }

    fn add_argument(&self, op: &mut Operation, tag: &YardTag, body: &mut Vec<BodyParam>) {
        static DESC_TYPES: OnceLock<Regex> = OnceLock::new();
        static DESC_PREFIX: OnceLock<Regex> = OnceLock::new();
        static PRIMITIVE: OnceLock<Regex> = OnceLock::new();
        let (types, name, text) = tag_with_types_and_name(&tag.raw_text);
        let Some(mut name) = name else { return };
        let mut desc = ruby_strip(&text).to_string();
        let mut types = types;
        if types.is_none() {
            if let Some(cap) = re(&DESC_TYPES, r"(?s)\A\[([^\]]+)\](.*)").captures(&desc) {
                types = Some(split_types(&cap[1]));
                desc = ruby_strip(&cap[2]).to_string();
            }
        }
        let mut types = types.filter(|t| !t.is_empty()).unwrap_or_else(|| vec!["String".into()]);
        if let Some(first) = types.first().cloned() {
            let primitive = re(
                &PRIMITIVE,
                r"(?i)\A(String|Integer|Float|Number|Boolean|Array|Hash|Object|DateTime|Date|Time|Numeric|nil|optional|required)\z",
            );
            if !primitive.is_match(&first) {
                name = format!("{name}[{first}]");
                types = types[1..].to_vec();
                if let Some(cap) = re(&DESC_PREFIX, r"\A\[([^\]]+)\]").captures(&desc) {
                    types = split_types(&cap[1]);
                }
            }
        }
        let is_array = name.ends_with("[]");
        let clean = if is_array { name[..name.len() - 2].to_string() } else { name.clone() };
        let required = {
            let joined = types.join(" ").to_lowercase();
            !joined.contains("optional") && joined.contains("required")
        };
        let schema = param_schema(&types, is_array);
        let location = if op.path.contains(&format!("{{{clean}}}")) {
            "path"
        } else if ["get", "delete", "head"].contains(&op.http_method.to_lowercase().as_str()) {
            "query"
        } else {
            "body"
        };
        match location {
            "body" => body.push(BodyParam { name: clean, schema, description: desc, required }),
            loc => op.add_or_update(Param {
                name: clean,
                schema: schema.to_type_schema(),
                description: desc,
                location: loc.into(),
                required: loc == "path" || required,
            }),
        }
    }
}

fn split_types(s: &str) -> Vec<String> {
    s.split(',').map(|t| ruby_strip(t).to_string()).filter(|t| !t.is_empty()).collect()
}

fn query_param(name: &str, description: String) -> Param {
    Param { name: name.into(), schema: json!({"type": "integer"}), description, location: "query".into(), required: false }
}

/// `build_param_schema`: either a type string for `Type.new` or an explicit hash.
enum ParamSchema {
    Source(String),
    Hash(Map<String, Value>),
}

impl ParamSchema {
    /// The schema `Type#schema_with` yields (hash schemas use the adapter's override).
    fn to_type_schema(&self) -> Value {
        match self {
            ParamSchema::Source(s) => type_schema(s),
            ParamSchema::Hash(h) => {
                let mut out = Map::new();
                out.insert("type".into(), h.get("type").cloned().unwrap_or(Value::Null));
                if let Some(e) = h.get("enum") {
                    out.insert("enum".into(), e.clone());
                }
                if let Some(i) = h.get("items") {
                    out.insert("items".into(), i.clone());
                }
                Value::Object(out)
            }
        }
    }

    /// `build_property_schema`.
    fn property(&self, description: &str) -> Value {
        match self {
            ParamSchema::Hash(h) => {
                let mut out = h.clone();
                out.insert("description".into(), json!(description));
                Value::Object(out)
            }
            ParamSchema::Source(s) if s.starts_with("array<") => {
                static ITEM: OnceLock<Regex> = OnceLock::new();
                let item = re(&ITEM, r"array<(.+)>").captures(s).map(|c| c[1].to_string()).unwrap_or_default();
                let items = match item.to_lowercase().as_str() {
                    "datetime" | "date-time" => json!({"type": "string", "format": "date-time"}),
                    "date" => json!({"type": "string", "format": "date"}),
                    _ => json!({"type": item}),
                };
                json!({"type": "array", "items": items, "description": description})
            }
            ParamSchema::Source(s) => json!({"type": s, "description": description}),
        }
    }
}

fn param_schema(types: &[String], is_array: bool) -> ParamSchema {
    static QUOTED: OnceLock<Regex> = OnceLock::new();
    let tlist: Vec<&str> = types
        .iter()
        .map(|t| ruby_strip(t))
        .filter(|t| !t.is_empty())
        .filter(|t| !["optional", "required"].contains(&t.to_lowercase().as_str()))
        .collect();
    let non_nil: Vec<&str> = tlist.into_iter().filter(|t| !t.eq_ignore_ascii_case("nil")).collect();
    let cleaned = if non_nil.is_empty() { vec!["String"] } else { non_nil };
    let enum_values: Vec<Value> = cleaned[1..]
        .iter()
        .flat_map(|t| re(&QUOTED, r#""([^"]+)""#).captures_iter(t).map(|c| json!(c[1].to_string())).collect::<Vec<_>>())
        .collect();
    let base = openapi_type(cleaned[0]);
    let base = if enum_values.is_empty() {
        ParamSchema::Source(base.into())
    } else {
        let mut h = Map::new();
        h.insert("type".into(), json!(base));
        h.insert("enum".into(), Value::Array(enum_values));
        ParamSchema::Hash(h)
    };
    if !is_array {
        return base;
    }
    match base {
        ParamSchema::Hash(h) => {
            let mut out = Map::new();
            out.insert("type".into(), json!("array"));
            out.insert("items".into(), Value::Object(h));
            ParamSchema::Hash(out)
        }
        ParamSchema::Source(s) => ParamSchema::Source(format!("array<{s}>")),
    }
}

fn openapi_type(t: &str) -> &'static str {
    let lower = t.to_lowercase();
    match lower.as_str() {
        "string" => "string",
        "integer" | "int" => "integer",
        "float" | "number" | "numeric" => "number",
        "boolean" | "bool" => "boolean",
        l if l.starts_with("array") => "array",
        _ => "string",
    }
}

struct BodyParam {
    name: String,
    schema: ParamSchema,
    description: String,
    required: bool,
}

fn request_body_schema(params: &[BodyParam]) -> Value {
    static NESTED: OnceLock<Regex> = OnceLock::new();
    let nested_re = re(&NESTED, r"^([^\[]+)\[([^\]]+)\]$");
    let mut properties = Map::new();
    let mut required: Vec<String> = Vec::new();
    let mut nested: IndexMap<String, (IndexMap<String, &BodyParam>, Vec<String>)> = IndexMap::new();
    for p in params {
        if let Some(cap) = nested_re.captures(&p.name) {
            let entry = nested.entry(cap[1].to_string()).or_default();
            entry.0.insert(cap[2].to_string(), p);
            if p.required {
                entry.1.push(cap[2].to_string());
            }
        } else {
            properties.insert(p.name.clone(), p.schema.property(&p.description));
            if p.required {
                required.push(p.name.clone());
            }
        }
    }
    for (parent, (children, child_required)) in nested {
        let mut schema = Map::new();
        schema.insert("type".into(), json!("object"));
        let props: Map<String, Value> =
            children.iter().map(|(k, p)| (k.clone(), p.schema.property(&p.description))).collect();
        schema.insert("properties".into(), Value::Object(props));
        let uniq: IndexSet<String> = child_required.into_iter().collect();
        if !uniq.is_empty() {
            schema.insert("required".into(), json!(uniq.into_iter().collect::<Vec<_>>()));
            required.push(parent.clone());
        }
        properties.insert(parent, Value::Object(schema));
    }
    let mut out = Map::new();
    out.insert("type".into(), json!("object"));
    if !properties.is_empty() {
        out.insert("properties".into(), Value::Object(properties));
    }
    let uniq: IndexSet<String> = required.into_iter().collect();
    if !uniq.is_empty() {
        out.insert("required".into(), json!(uniq.into_iter().collect::<Vec<_>>()));
    }
    Value::Object(out)
}

fn model_name_from_types(types: &[String]) -> Option<String> {
    static ARR: OnceLock<Regex> = OnceLock::new();
    static HASH: OnceLock<Regex> = OnceLock::new();
    static ARRAY_OF: OnceLock<Regex> = OnceLock::new();
    static HASH_OF: OnceLock<Regex> = OnceLock::new();
    let t = ruby_strip(types.first()?);
    for rx in [
        re(&ARR, r"(?m)^\[(.+)\]$"),
        re(&HASH, r"(?m)^\{(.+)\}$"),
        re(&ARRAY_OF, r"(?im)^Array<(.+)>$"),
        re(&HASH_OF, r"(?im)^Hash<(.+)>$"),
    ] {
        if let Some(c) = rx.captures(t) {
            return Some(c[1].to_string());
        }
    }
    let primitives = ["string", "integer", "int", "float", "number", "numeric", "boolean", "bool", "array", "object", "hash"];
    (!primitives.contains(&t.to_lowercase().as_str())).then(|| t.to_string())
}

/// `build_response_schema`: the `Type` source string for an `@returns` tag.
fn response_type(types: &[String]) -> String {
    static ARR: OnceLock<Regex> = OnceLock::new();
    static HASH: OnceLock<Regex> = OnceLock::new();
    let tlist: Vec<&str> = types.iter().map(|t| ruby_strip(t)).filter(|t| !t.is_empty()).collect();
    let Some(t) = tlist.first() else { return "object".into() };
    if re(&ARR, r"(?im)^\[(.+)\]$|^Array<(.+)>$").is_match(t) {
        return "array<object>".into();
    }
    if re(&HASH, r"(?im)^\{(.+)\}$|^Hash<(.+)>$").is_match(t) {
        return "object".into();
    }
    match t.to_lowercase().as_str() {
        "string" => "string",
        "integer" | "int" => "integer",
        "float" | "number" | "numeric" => "number",
        "boolean" | "bool" => "boolean",
        "array" => "array<object>",
        _ => "object",
    }
    .into()
}

/// `TypeParser#json_schema` for the type strings Canvas produces.
fn type_schema(source: &str) -> Value {
    let s = source.trim_matches([' ', '\n']);
    if s.len() > 6 && s[..5].eq_ignore_ascii_case("array") && s.ends_with('>') {
        let inner = s[5..s.len() - 1].trim_start_matches([' ', '\n']);
        if let Some(inner) = inner.strip_prefix('<') {
            return json!({"type": "array", "items": type_schema(inner)});
        }
    }
    match s {
        _ if s.eq_ignore_ascii_case("array") => json!({"type": "array", "items": {"type": "string"}}),
        _ if s.eq_ignore_ascii_case("object") => json!({"type": "object"}),
        "float" | "double" => json!({"type": "number", "format": s}),
        "date-time" | "date" | "time" | "uuid" => json!({"type": "string", "format": s}),
        _ => {
            static MANGLE: OnceLock<Regex> = OnceLock::new();
            let name = re(&MANGLE, r"[^\p{Alphabetic}\p{Nd}_]+").replace_all(s, "_").into_owned();
            if name.chars().any(char::is_uppercase) {
                json!({"$ref": format!("{MODEL_PATH}{name}")})
            } else {
                json!({"type": name})
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Pagination detection (method source scan)
// ---------------------------------------------------------------------------

fn method_source(lines: &[&str], def_line: usize) -> String {
    let start = def_line.saturating_sub(1);
    let Some(first) = lines.get(start) else { return String::new() };
    let trimmed = first.trim_start();
    let col = first.len() - trimmed.len();
    let one_liner = trimmed.contains("; end") || trimmed.ends_with(" end") || {
        static ENDLESS: OnceLock<Regex> = OnceLock::new();
        re(&ENDLESS, r"^def\s+[\w.?!]+(\([^)]*\))?\s*=[^=~>]").is_match(trimmed)
    };
    if one_liner {
        return first.to_string();
    }
    let mut end = start;
    for (i, line) in lines.iter().enumerate().skip(start + 1) {
        let t = line.trim_start();
        let c = line.len() - t.len();
        if c == col && (t == "end" || t.starts_with("end ") || t.starts_with("end#") || t.starts_with("end;")) {
            end = i;
            break;
        }
        end = i;
    }
    lines[start..=end].join("\n")
}

fn method_uses_pagination(cls: &YardClass, m: &YardMethod, lines: &[&str]) -> bool {
    fn walk(cls: &YardClass, m: &YardMethod, lines: &[&str], visited: &mut IndexSet<String>) -> bool {
        static PAGINATE: OnceLock<Regex> = OnceLock::new();
        static CALLS: OnceLock<Regex> = OnceLock::new();
        if !visited.insert(m.name.clone()) {
            return false;
        }
        let source = method_source(lines, m.line);
        if re(&PAGINATE, r"Api\.paginate|Api::paginate|\.paginate\(").is_match(&source) {
            return true;
        }
        let calls: IndexSet<String> =
            re(&CALLS, r"\b([a-z_][a-z0-9_]*)\s*[({]").captures_iter(&source).map(|c| c[1].to_string()).collect();
        for call in calls {
            if call == m.name {
                continue;
            }
            if let Some(helper) = cls.methods.iter().find(|h| h.name == call) {
                if walk(cls, helper, lines, visited) {
                    return true;
                }
            }
        }
        false
    }
    walk(cls, m, lines, &mut IndexSet::new())
}

// ---------------------------------------------------------------------------
// `SwaggerYard::OpenAPI#to_h`
// ---------------------------------------------------------------------------

impl Adapter {
    fn to_h(&self, groups: &[Group]) -> Value {
        let mut paths: IndexMap<&str, IndexMap<&str, usize>> = IndexMap::new();
        for g in groups {
            for (path, ops) in &g.path_items {
                let entry = paths.entry(path.as_str()).or_default();
                for (method, &oi) in ops {
                    entry.insert(method.as_str(), oi);
                }
            }
        }
        let paths: Map<String, Value> = paths
            .into_iter()
            .map(|(path, ops)| {
                let ops: Map<String, Value> =
                    ops.into_iter().map(|(m, oi)| (m.to_string(), self.operation_hash(groups, oi))).collect();
                (path.to_string(), Value::Object(ops))
            })
            .collect();
        let mut tag_groups: Vec<&Group> = groups.iter().collect();
        tag_groups.sort_by_key(|g| g.resource.to_uppercase());
        let tags: Vec<Value> =
            tag_groups.iter().map(|g| json!({"name": g.resource, "description": g.description})).collect();
        json!({
            "openapi": "3.0.0",
            "info": {
                "title": "Canvas LMS API",
                "description": "Canvas LMS REST API - Generated from YARD documentation",
                "version": "1.0.0"
            },
            "servers": [{"url": null}],
            "paths": paths,
            "tags": tags,
            "components": {"schemas": {}, "securitySchemes": {}}
        })
    }

    fn operation_hash(&self, groups: &[Group], oi: usize) -> Value {
        let op = &self.operations[oi];
        let group = &groups[op.group];
        let params: Vec<Value> = op
            .params
            .iter()
            .filter(|p| p.location != "body")
            .map(|p| {
                let mut h = json!({
                    "name": p.name, "description": p.description, "required": p.required,
                    "in": p.location, "schema": p.schema
                });
                if truthy(p.schema.get("items")).is_some() {
                    h["explode"] = json!(true);
                }
                h
            })
            .collect();
        let summary = op.summary();
        let mut response = Map::new();
        let (desc, schema) = op.response.clone().unwrap_or((None, None));
        response.insert("description".into(), json!(desc.unwrap_or_else(|| summary.clone())));
        if let Some(schema) = schema {
            response.insert("content".into(), json!({"application/json": {"schema": schema}}));
        }
        let mut h = Map::new();
        h.insert("tags".into(), json!([group.resource]));
        h.insert("operationId".into(), json!(format!("{}-{}", group.resource, op.ruby_method)));
        h.insert("parameters".into(), Value::Array(params));
        h.insert("responses".into(), json!({"default": response}));
        if !op.description.is_empty() {
            h.insert("description".into(), json!(op.description));
        }
        if !summary.is_empty() {
            h.insert("summary".into(), json!(summary));
        }
        if let Some(base) = group.class_name.strip_suffix("Controller") {
            h.insert("x-controller".into(), json!(crate::util::underscore(base)));
            h.insert("x-action".into(), json!(op.ruby_method));
        }
        if let Some(body) = &op.body {
            h.insert(
                "requestBody".into(),
                json!({"description": "Request body parameters", "content": {"application/json": {"schema": body}}}),
            );
        }
        Value::Object(h)
    }
}

// ---------------------------------------------------------------------------
// OpenApiGenerator passes over the JSON hash
// ---------------------------------------------------------------------------

fn paths_mut(spec: &mut Value) -> &mut Map<String, Value> {
    spec["paths"].as_object_mut().expect("paths")
}

fn path_params(path: &str) -> Vec<String> {
    static P: OnceLock<Regex> = OnceLock::new();
    re(&P, r"\{([^}]+)\}").captures_iter(path).map(|c| c[1].to_string()).collect()
}

fn make_operation_ids_unique(spec: &mut Value) {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for methods in paths_mut(spec).values() {
        for op in methods.as_object().into_iter().flat_map(Map::values) {
            if let Some(id) = truthy(op.get("operationId")) {
                *counts.entry(ruby_to_s(id)).or_default() += 1;
            }
        }
    }
    let mut seen: IndexSet<String> = IndexSet::new();
    for (path, methods) in paths_mut(spec).iter_mut() {
        let context = detect_path_context(path);
        for op in methods.as_object_mut().into_iter().flat_map(|m| m.values_mut()) {
            let Some(id) = truthy(op.get("operationId")).map(ruby_to_s) else { continue };
            if counts[&id] > 1 {
                let base = format!("{id}{context}");
                let mut new_id = base.clone();
                let mut counter = 1;
                while seen.contains(&new_id) {
                    counter += 1;
                    new_id = format!("{base}_{counter}");
                }
                op["operationId"] = json!(new_id);
                seen.insert(new_id);
            } else {
                seen.insert(id);
            }
        }
    }
}

fn detect_path_context(path: &str) -> &'static str {
    let starts = |prefix: &str| {
        path.strip_prefix(prefix)
            .and_then(|rest| rest.split_once('/'))
            .is_some_and(|(seg, _)| !seg.is_empty())
    };
    if starts("/courses/") && {
        let rest = &path["/courses/".len()..];
        rest.split_once('/').is_some_and(|(seg, tail)| !seg.is_empty() && tail.starts_with("assignment_groups/"))
    } {
        "_for_assignment_groups"
    } else if starts("/courses/") {
        "_for_courses"
    } else if starts("/groups/") {
        "_for_groups"
    } else if starts("/accounts/") {
        "_for_accounts"
    } else if starts("/users/") {
        "_for_users"
    } else {
        "_other"
    }
}

fn resolve_duplicate_paths(spec: &mut Value) {
    static P: OnceLock<Regex> = OnceLock::new();
    let mut groups: IndexMap<String, Vec<String>> = IndexMap::new();
    for path in paths_mut(spec).keys() {
        let normalized = re(&P, r"\{[^}]+\}").replace_all(path, "{param}").into_owned();
        groups.entry(normalized).or_default().push(path.clone());
    }
    for (_, list) in groups {
        if list.len() <= 1 {
            continue;
        }
        let primary = list[0].clone();
        let paths = paths_mut(spec);
        for dup in &list[1..] {
            if let Some(Value::Object(dup_methods)) = paths.shift_remove(dup) {
                let target = paths[&primary].as_object_mut().expect("path item");
                for (m, op) in dup_methods {
                    target.entry(m).or_insert(op);
                }
            }
        }
        standardize_path_parameter_names(paths, &primary);
    }
}

fn standardize_path_parameter_names(paths: &mut Map<String, Value>, path: &str) {
    if !paths.contains_key(path) {
        return;
    }
    if !path_params(path).iter().any(|p| p == "id") {
        return;
    }
    let segments: Vec<&str> = path.split('/').collect();
    let Some(idx) = segments.iter().position(|s| *s == "{id}").filter(|&i| i > 0) else { return };
    let resource = segments[idx - 1];
    let better = format!("{}_id", resource.strip_suffix('s').unwrap_or(resource));
    let new_path = path.replace("{id}", &format!("{{{better}}}"));
    if new_path == path {
        return;
    }
    let methods = paths.shift_remove(path).expect("path item");
    paths.insert(new_path.clone(), methods);
    for op in paths[&new_path].as_object_mut().into_iter().flat_map(|m| m.values_mut()) {
        if let Some(Value::Array(params)) = op.get_mut("parameters") {
            for p in params {
                if p.get("name") == Some(&json!("id")) {
                    p["name"] = json!(better);
                }
            }
        }
    }
}

fn http_operations(methods: &mut Value) -> impl Iterator<Item = (&String, &mut Value)> {
    methods
        .as_object_mut()
        .into_iter()
        .flat_map(|m| m.iter_mut())
        .filter(|(m, op)| HTTP_METHODS.contains(&m.as_str()) && op.is_object())
}

fn cleanup_invalid_path_parameters(spec: &mut Value) {
    for (path, methods) in paths_mut(spec).iter_mut() {
        let valid = path_params(path);
        for (_, op) in http_operations(methods) {
            if let Some(Value::Array(params)) = op.get_mut("parameters") {
                params.retain(|p| {
                    !(p.get("in") == Some(&json!("path"))
                        && !valid.iter().any(|v| Some(&json!(v)) == p.get("name")))
                });
            }
        }
    }
}

fn ensure_path_parameters(spec: &mut Value) {
    for (path, methods) in paths_mut(spec).iter_mut() {
        let params = path_params(path);
        if params.is_empty() {
            continue;
        }
        for (_, op) in http_operations(methods) {
            if truthy(op.get("parameters")).is_none() {
                op["parameters"] = json!([]);
            }
            let existing: Vec<String> = op["parameters"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|p| p.get("in") == Some(&json!("path")))
                .filter_map(|p| truthy(p.get("name")).map(ruby_to_s))
                .collect();
            for name in &params {
                if existing.contains(name) {
                    continue;
                }
                let desc = format!("ID of the {}", name.replace("_id", "").replace('_', " "));
                if let Some(list) = op["parameters"].as_array_mut() {
                    list.insert(
                        0,
                        json!({"name": name, "in": "path", "required": true, "schema": {"type": "string"}, "description": desc}),
                    );
                }
            }
        }
    }
}

fn fix_problematic_endpoints(spec: &mut Value) {
    let Some(Value::Object(op)) = spec["paths"].get_mut("/users/{user_id}/enrollments").and_then(|m| m.get_mut("get"))
    else {
        return;
    };
    let params = op.entry("parameters").or_insert_with(|| json!([]));
    if let Value::Array(list) = params {
        if !list.iter().any(|p| p.get("name") == Some(&json!("user_id"))) {
            list.insert(
                0,
                json!({"name": "user_id", "in": "path", "required": true, "schema": {"type": "string"}, "description": "ID of the user"}),
            );
        }
    }
}

fn for_each_operation_schema(spec: &mut Value, f: &dyn Fn(&mut Value)) {
    for methods in paths_mut(spec).values_mut() {
        for op in methods.as_object_mut().into_iter().flat_map(|m| m.values_mut()) {
            if !op.is_object() {
                continue;
            }
            if let Some(Value::Array(params)) = op.get_mut("parameters") {
                for p in params {
                    if let Some(s) = p.get_mut("schema").filter(|s| truthy(Some(s)).is_some()) {
                        f(s);
                    }
                }
            }
            if let Some(Value::Object(content)) = op.get_mut("requestBody").and_then(|b| b.get_mut("content")) {
                for c in content.values_mut() {
                    if let Some(s) = c.get_mut("schema").filter(|s| truthy(Some(s)).is_some()) {
                        f(s);
                    }
                }
            }
            if let Some(Value::Object(responses)) = op.get_mut("responses") {
                for r in responses.values_mut() {
                    if let Some(Value::Object(content)) = r.get_mut("content") {
                        for c in content.values_mut() {
                            if let Some(s) = c.get_mut("schema").filter(|s| truthy(Some(s)).is_some()) {
                                f(s);
                            }
                        }
                    }
                }
            }
        }
    }
}

fn recurse_schema(schema: &mut Map<String, Value>, f: fn(&mut Value)) {
    if let Some(Value::Object(props)) = schema.get_mut("properties") {
        props.values_mut().for_each(f);
    }
    if let Some(items) = schema.get_mut("items") {
        f(items);
    }
    for key in ["allOf", "anyOf", "oneOf"] {
        if let Some(Value::Array(subs)) = schema.get_mut(key) {
            subs.iter_mut().for_each(f);
        }
    }
}

fn fix_enum_in_schema(schema: &mut Value) {
    let Some(obj) = schema.as_object_mut() else { return };
    if truthy(obj.get("enum")).is_some() && obj.get("type") == Some(&json!("array")) {
        if let Some(Value::Array(values)) = obj.get("enum") {
            if values.iter().all(Value::is_string) {
                obj.insert("type".into(), json!("string"));
            }
        }
    }
    recurse_schema(obj, fix_enum_in_schema);
}

fn fix_array_schema(schema: &mut Value) {
    let Some(obj) = schema.as_object_mut() else { return };
    if obj.get("type") == Some(&json!("array")) && truthy(obj.get("items")).is_none() {
        obj.insert("items".into(), json!({"type": "string"}));
    }
    recurse_schema(obj, fix_array_schema);
}

fn replace_responses_with_schema_refs(spec: &mut Value, models: &HashMap<String, ModelInfo>) {
    for methods in paths_mut(spec).values_mut() {
        for (_, op) in http_operations(methods) {
            let Some(id) = truthy(op.get("operationId")).map(ruby_to_s) else { continue };
            let Some(info) = models.get(&id) else { continue };
            let Some(Value::Object(responses)) = op.get_mut("responses") else { continue };
            for (status, resp) in responses.iter_mut() {
                // Only "200" is ever tracked, which also serves "default".
                if status != "200" && status != "default" {
                    continue;
                }
                let has_schema = truthy(resp.pointer("/content/application~1json/schema")).is_some();
                if !resp.is_object() || !has_schema {
                    continue;
                }
                let r = json!({"$ref": format!("{MODEL_PATH}{}", info.model)});
                resp["content"]["application/json"]["schema"] =
                    if info.is_array { json!({"type": "array", "items": r}) } else { r };
            }
        }
    }
}

fn add_canvas_examples(spec: &mut Value, examples: &HashMap<String, Examples>) {
    for methods in paths_mut(spec).values_mut() {
        for (_, op) in http_operations(methods) {
            let Some(id) = truthy(op.get("operationId")).map(ruby_to_s) else { continue };
            let Some(ex) = examples.get(&id) else { continue };
            if let (Some(req), Some(Value::Object(body))) = (&ex.request, op.get_mut("requestBody")) {
                body.entry("content").or_insert_with(|| json!({}));
                if let Some(Value::Object(c)) = body.get_mut("content") {
                    c.entry("application/json").or_insert_with(|| json!({}));
                }
                let desc = body.entry("description").or_insert_with(|| json!(""));
                *desc = json!(format!("{}\n\n**Example Request:**\n```\n{req}\n```", ruby_to_s(desc)));
            }
            if let (Some(resp_ex), Some(Value::Object(responses))) = (&ex.response, op.get_mut("responses")) {
                let key = responses
                    .keys()
                    .find(|k| k.starts_with('2'))
                    .cloned()
                    .or_else(|| responses.contains_key("default").then(|| "default".to_string()));
                let Some(key) = key else { continue };
                let Some(Value::Object(resp)) = responses.get_mut(&key) else { continue };
                let content = resp.entry("content").or_insert_with(|| json!({}));
                if let Value::Object(c) = content {
                    let aj = c.entry("application/json").or_insert_with(|| json!({}));
                    aj["example"] = resp_ex.clone();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().unwrap()
    }

    #[test]
    fn yard_type_lists() {
        assert_eq!(
            tag_with_types_and_name("include[] [String, \"a\"|\"b\"] desc"),
            (None, Some("include[]".into()), "[String, \"a\"|\"b\"] desc".into())
        );
        assert_eq!(
            tag_with_types_and_name("name [Integer, optional] The thing"),
            (Some(vec!["Integer".into(), "optional".into()]), Some("name".into()), "The thing".into())
        );
        assert_eq!(tag_with_types_and_name("Course\n{\n\"id\": 1}"), (None, Some("Course".into()), "{\n\"id\": 1}".into()));
        assert_eq!(tag_with_types("[Course]"), Some((Some(vec!["Course".into()]), String::new())));
        assert_eq!(tag_with_types("Progress"), Some((None, "Progress".into())));
    }

    #[test]
    fn full_openapi_diff() {
        let ref_file = Path::new("/scratch/wave29/tool-docs/ref/canvas.openapi.yaml");
        if !ref_file.exists() {
            return;
        }
        let spec = generate(&repo_root(), &mut |_| {}).unwrap();
        let got = to_yaml(&spec);
        let want = fs::read_to_string(ref_file).unwrap();
        if got != want {
            let out = std::env::temp_dir().join("canvas.openapi.got.yaml");
            fs::write(&out, &got).unwrap();
            let line = got.lines().zip(want.lines()).position(|(a, b)| a != b);
            panic!("openapi differs (got {} lines, want {}); first diff at line {:?}; wrote {}",
                got.lines().count(), want.lines().count(), line.map(|l| l + 1), out.display());
        }
    }
}
