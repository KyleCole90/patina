use crate::data_services::ruby_pretty_json;
use crate::routes::{Route, RouteTable};
use crate::util::underscore;
use crate::yard::{YardClass, YardMethod, YardTag};
use chrono::NaiveDate;
use indexmap::{IndexMap, IndexSet};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::env;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

// ============================================================================
// Deprecatable (mirrors doc/api/fulldoc/html/swagger/canvas_api/deprecatable.rb)
// ============================================================================

pub fn parse_deprecation_info(
    line: &str,
    notice_key: &str,
    effective_key: &str,
) -> Result<(String, String), String> {
    let line_count = line.splitn(2, '\n').count();
    if line_count < 2 {
        return Err(format!(
            "Expected two lines: a tag declaration line with deprecation arguments, and a description line, but found {line_count} line(s).\n  {line}"
        ));
    }
    let tokens: Vec<&str> = line.split_whitespace().collect();
    let mut notice = None;
    let mut effective = None;
    for i in 0..tokens.len() {
        if tokens[i] == notice_key && i + 1 < tokens.len() {
            notice = Some(tokens[i + 1].to_string());
        } else if tokens[i] == effective_key && i + 1 < tokens.len() {
            effective = Some(tokens[i + 1].to_string());
        }
    }
    let notice = notice.ok_or_else(|| format!("Expected argument `{notice_key}`"))?;
    let effective = effective.ok_or_else(|| format!("Expected argument `{effective_key}`"))?;
    validate_deprecation_dates(&notice, &effective, notice_key, effective_key)?;
    Ok((notice, effective))
}

pub fn validate_deprecation_dates(
    notice: &str,
    effective: &str,
    notice_key: &str,
    effective_key: &str,
) -> Result<(), String> {
    let nd = NaiveDate::parse_from_str(notice, "%Y-%m-%d").map_err(|_| {
        format!("Expected date `{notice}` for key `{notice_key}` to be in ISO 8601 format (YYYY-MM-DD).")
    })?;
    let ed = NaiveDate::parse_from_str(effective, "%Y-%m-%d").map_err(|_| {
        format!("Expected date `{effective}` for key `{effective_key}` to be in ISO 8601 format (YYYY-MM-DD).")
    })?;
    let diff = (ed - nd).num_days();
    if diff < 90 {
        return Err(format!(
            "Expected >= 90 days between `{notice_key}` ({notice}) and `{effective_key}` ({effective}), got {diff} days."
        ));
    }
    Ok(())
}

pub fn line_without_deprecation_tags(line: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"NOTICE \S+\s?|\s?EFFECTIVE \S+\s?").unwrap());
    re.replace_all(line, "").into_owned()
}

// ============================================================================
// ArgumentView (shared by HTML/Markdown templates AND Swagger 1.2 JSON)
// ============================================================================

#[derive(Clone, Debug)]
pub struct ArgumentView {
    pub raw_name: String,
    pub raw_type: String,
    pub desc: String,
    pub http_verb: String,
    pub path_variables: Vec<String>,
    pub deprecated: bool,
    pub notice_date: Option<String>,
    pub effective_date: Option<String>,
}

impl ArgumentView {
    pub fn parse(
        line: &str,
        http_verb: &str,
        path_variables: &[String],
        deprecated: bool,
    ) -> Result<Self, String> {
        let (notice_date, effective_date, name_and_remaining) = if deprecated {
            let (n, e) = parse_deprecation_info(line, "NOTICE", "EFFECTIVE")?;
            (Some(n), Some(e), line_without_deprecation_tags(line))
        } else {
            (None, None, line.to_string())
        };

        static WS_SPLIT: OnceLock<Regex> = OnceLock::new();
        let ws_re = WS_SPLIT.get_or_init(|| Regex::new(r"\s").unwrap());
        let (name, remaining) = match ws_re.find(&name_and_remaining) {
            Some(m) => (
                name_and_remaining[..m.start()].trim().to_string(),
                name_and_remaining[m.end()..].to_string(),
            ),
            None => (name_and_remaining.trim().to_string(), String::new()),
        };
        if name.is_empty() {
            return Err(format!("param name missing:\n{line}"));
        }

        static TYPE_DESC: OnceLock<Regex> = OnceLock::new();
        let td_re =
            TYPE_DESC.get_or_init(|| Regex::new(r#"(?s)\A(\[[\w ,\[\]|"]+\])?\s*(.+)?"#).unwrap());
        let trimmed = remaining.trim();
        let (raw_type, desc) = if let Some(cap) = td_re.captures(trimmed) {
            (
                cap.get(1)
                    .map_or("[String]", |m| m.as_str())
                    .trim()
                    .to_string(),
                cap.get(2)
                    .map_or("no description", |m| m.as_str())
                    .trim()
                    .to_string(),
            )
        } else {
            ("[String]".to_string(), "no description".to_string())
        };

        Ok(Self {
            raw_name: name,
            raw_type,
            desc,
            http_verb: http_verb.to_string(),
            path_variables: path_variables.to_vec(),
            deprecated,
            notice_date,
            effective_date,
        })
    }

    pub fn name(&self, json: bool) -> String {
        if json {
            self.raw_name.replace("[]", "")
        } else {
            self.raw_name.clone()
        }
    }

    pub fn metadata_parts(&self) -> Vec<String> {
        let mut s = self.raw_type.as_str();
        if let Some(st) = s.strip_prefix('[') {
            s = st;
        }
        if let Some(st) = s.strip_suffix(']') {
            s = st;
        }
        static SEP: OnceLock<Regex> = OnceLock::new();
        let sep = SEP.get_or_init(|| Regex::new(r"\s*[,|]\s*").unwrap());
        sep.split(s).map(|t| t.to_string()).collect()
    }

    pub fn enums(&self) -> Vec<String> {
        self.metadata_parts()
            .into_iter()
            .filter(|t| t.contains('"'))
            .map(|t| t.replace('"', ""))
            .collect()
    }

    pub fn non_enum_parts(&self) -> Vec<String> {
        self.metadata_parts()
            .into_iter()
            .filter(|t| !t.contains('"'))
            .collect()
    }

    pub fn types(&self) -> Vec<String> {
        self.non_enum_parts()
            .into_iter()
            .filter(|t| !matches!(t.to_lowercase().as_str(), "optional" | "required"))
            .collect()
    }

    pub fn swagger_param_type(&self) -> &'static str {
        let nm = self.name(true);
        if self.path_variables.iter().any(|p| p == &nm) {
            "path"
        } else {
            match self.http_verb.to_lowercase().as_str() {
                "get" | "delete" => "query",
                "put" | "post" | "patch" => "form",
                _ => "query",
            }
        }
    }

    pub fn swagger_type(&self) -> String {
        let t = self
            .types()
            .into_iter()
            .next()
            .unwrap_or_else(|| "string".to_string());
        let t = if t.eq_ignore_ascii_case("float") {
            "number".to_string()
        } else {
            t
        };
        if is_builtin(&t) {
            t.to_lowercase()
        } else {
            t
        }
    }

    pub fn swagger_format(&self) -> Option<&'static str> {
        let t = self
            .types()
            .into_iter()
            .next()
            .unwrap_or_else(|| "string".to_string());
        if self.swagger_type() == "integer" {
            return Some("int64");
        }
        if t.eq_ignore_ascii_case("float") {
            return Some("float");
        }
        None
    }

    pub fn required(&self) -> bool {
        self.swagger_param_type() == "path"
            || self
                .non_enum_parts()
                .iter()
                .any(|t| t.eq_ignore_ascii_case("required"))
    }

    pub fn array(&self) -> bool {
        self.raw_name.contains("[]")
    }

    pub fn to_swagger(&self) -> Value {
        let mut map = Map::new();
        map.insert("paramType".into(), json!(self.swagger_param_type()));
        map.insert("name".into(), json!(self.name(true)));
        map.insert("description".into(), json!(self.desc));
        let st = self.swagger_type();
        map.insert("type".into(), json!(st));
        map.insert("format".into(), json!(self.swagger_format()));
        map.insert("required".into(), json!(self.required()));
        map.insert("deprecated".into(), json!(self.deprecated));
        let enums = self.enums();
        if !enums.is_empty() {
            map.insert("enum".into(), json!(enums));
        }
        if self.array() {
            map.insert("type".into(), json!("array"));
            let mut items = Map::new();
            if is_builtin(&st) {
                items.insert("type".into(), json!(st));
            } else {
                items.insert("$ref".into(), json!(st));
            }
            map.insert("items".into(), Value::Object(items));
        }
        Value::Object(map)
    }
}

fn is_builtin(t: &str) -> bool {
    matches!(
        t.to_lowercase().as_str(),
        "string" | "integer" | "boolean" | "number"
    )
}

// ============================================================================
// ResponseFieldView & DeprecatedMethodView
// ============================================================================

#[derive(Clone, Debug)]
pub struct ResponseFieldView {
    pub name: String,
    pub description: String,
    pub types: Option<Vec<String>>,
    pub deprecated: bool,
    pub notice_date: Option<String>,
    pub effective_date: Option<String>,
}

impl ResponseFieldView {
    pub fn parse(tag: &YardTag) -> Result<Self, String> {
        let deprecated = tag.tag_name == "deprecated_response_field";
        let (notice_date, effective_date, name_and_remaining) = if deprecated {
            let (n, e) = parse_deprecation_info(&tag.text, "NOTICE", "EFFECTIVE")?;
            (Some(n), Some(e), line_without_deprecation_tags(&tag.text))
        } else {
            (None, None, tag.text.clone())
        };
        static WS: OnceLock<Regex> = OnceLock::new();
        let ws = WS.get_or_init(|| Regex::new(r"\s+").unwrap());
        let (name, desc) = match ws.find(&name_and_remaining) {
            Some(m) => (
                name_and_remaining[..m.start()].to_string(),
                name_and_remaining[m.end()..].trim().to_string(),
            ),
            None => return Err(format!("Expected a description for response_field:\n{}", tag.text)),
        };
        Ok(Self {
            name,
            description: desc,
            types: tag.types.clone(),
            deprecated,
            notice_date,
            effective_date,
        })
    }

    pub fn to_swagger(&self) -> Value {
        json!({
            "name": self.name,
            "description": self.description,
            "deprecated": self.deprecated,
        })
    }
}

#[derive(Clone, Debug)]
pub struct DeprecatedMethodView {
    pub description: String,
    pub notice_date: String,
    pub effective_date: String,
}

impl DeprecatedMethodView {
    pub fn parse(tag: &YardTag) -> Result<Self, String> {
        let (notice_date, effective_date) = parse_deprecation_info(&tag.text, "NOTICE", "EFFECTIVE")?;
        let desc = tag
            .text
            .splitn(2, '\n')
            .nth(1)
            .unwrap_or("")
            .trim()
            .to_string();
        Ok(Self {
            description: desc,
            notice_date,
            effective_date,
        })
    }
}

// ============================================================================
// Swagger 1.2 JSON Generation
// ============================================================================

pub fn generate_swagger_json(
    repo_root: &Path,
    output_dir: &Path,
    resources: &[(String, Vec<&YardClass>)],
    route_table: &RouteTable,
    lib_schemas: &IndexMap<String, Value>,
) -> Result<(), String> {
    fs::create_dir_all(output_dir).map_err(|e| e.to_string())?;
    let domain = resolve_domain(repo_root);
    let mut api_resources = Vec::new();

    for (name, controllers) in resources {
        let symbolic = symbolic_name(name);
        let swagger_file = format!("{symbolic}.json");
        api_resources.push(json!({
            "path": format!("/{swagger_file}"),
            "description": name,
        }));

        let listing = build_swagger_api_listing(
            &domain,
            &symbolic,
            controllers,
            route_table,
            lib_schemas,
        )?;
        let out_path = output_dir.join(&swagger_file);
        fs::write(out_path, format!("{}\n", ruby_pretty_json(&listing)))
            .map_err(|e| e.to_string())?;
    }

    let resource_listing = json!({
        "apiVersion": "1.0",
        "swaggerVersion": "1.2",
        "apis": api_resources,
    });
    fs::write(
        output_dir.join("api-docs.json"),
        format!("{}\n", ruby_pretty_json(&resource_listing)),
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn symbolic_name(name: &str) -> String {
    static WS: OnceLock<Regex> = OnceLock::new();
    let ws = WS.get_or_init(|| Regex::new(r"\s+").unwrap());
    ws.replace_all(&underscore(name), "_").into_owned()
}

fn resolve_domain(repo_root: &Path) -> String {
    if let Ok(d) = env::var("CANVAS_DOMAIN") {
        if !d.is_empty() {
            return d;
        }
    }
    let domain_yml = repo_root.join("config/domain.yml");
    if domain_yml.is_file() {
        if let Ok(txt) = fs::read_to_string(&domain_yml) {
            if let Ok(val) = canvas_core::yaml::decode(&txt) {
                let rails_env = env::var("RAILS_ENV").unwrap_or_else(|_| "development".to_string());
                if let Some(cfg) = val.get(&rails_env) {
                    if let Some(dom) = cfg.get("domain").and_then(|v| v.as_str()) {
                        let ssl = cfg.get("ssl").and_then(|v| v.as_bool()).unwrap_or(false);
                        let scheme = if ssl { "https://" } else { "http://" };
                        return format!("{scheme}{dom}");
                    }
                }
            }
        }
    }
    "https://canvas.instructure.com".to_string()
}

fn build_swagger_api_listing(
    domain: &str,
    symbolic: &str,
    controllers: &[&YardClass],
    route_table: &RouteTable,
    lib_schemas: &IndexMap<String, Value>,
) -> Result<Value, String> {
    let mut apis = Vec::new();
    for &ctrl in controllers {
        for meth in &ctrl.methods {
            let is_api = meth.tags.iter().any(|t| t.tag_name.eq_ignore_ascii_case("api"))
                && !meth
                    .tags
                    .iter()
                    .any(|t| t.tag_name.eq_ignore_ascii_case("internal"));
            if !is_api {
                continue;
            }
            let routes = swagger_routes_for_method(ctrl, meth, route_table);
            let suffixes = if routes.len() <= 1 {
                IndexMap::new()
            } else {
                create_nickname_suffix(&routes)
            };
            let base_nick = method_nickname(meth);
            let summary = meth
                .tags
                .iter()
                .find(|t| t.tag_name.eq_ignore_ascii_case("api"))
                .map(|t| t.text.clone())
                .unwrap_or_default();
            let deprecated = meth
                .tags
                .iter()
                .any(|t| t.tag_name.eq_ignore_ascii_case("deprecated_method"));
            let deprecation_description = meth
                .tags
                .iter()
                .find(|t| t.tag_name.eq_ignore_ascii_case("deprecated_method"))
                .and_then(|t| DeprecatedMethodView::parse(t).ok())
                .map(|d| d.description)
                .unwrap_or_default();
            let return_map = method_swagger_return(meth);

            for r in &routes {
                let sp = swagger_path(r);
                let suf = suffixes
                    .get(&sp)
                    .filter(|s| !s.is_empty())
                    .map(|s| format!("_{s}"))
                    .unwrap_or_default();
                let nickname = format!("{base_nick}{suf}");
                let verb = r.verb.to_uppercase();
                let path_vars = extract_path_vars(&api_path(r));

                let mut query_args = Vec::new();
                for t in &meth.tags {
                    if t.tag_name.eq_ignore_ascii_case("argument")
                        || t.tag_name.eq_ignore_ascii_case("deprecated_argument")
                    {
                        query_args.push(ArgumentView::parse(
                            &t.text,
                            &verb,
                            &path_vars,
                            t.tag_name.eq_ignore_ascii_case("deprecated_argument"),
                        )?);
                    }
                }
                let qnames: Vec<String> = query_args.iter().map(|a| a.name(true)).collect();
                let mut all_args = Vec::new();
                for pv in &path_vars {
                    if !qnames.iter().any(|q| q == pv) {
                        all_args.push(ArgumentView::parse(
                            &format!("{pv} [String] ID"),
                            &verb,
                            &path_vars,
                            false,
                        )?);
                    }
                }
                all_args.extend(query_args);
                let params: Vec<Value> = all_args.iter().map(|a| a.to_swagger()).collect();

                let mut resp_fields = Vec::new();
                for t in &meth.tags {
                    if t.tag_name.eq_ignore_ascii_case("response_field")
                        || t.tag_name.eq_ignore_ascii_case("deprecated_response_field")
                    {
                        resp_fields.push(ResponseFieldView::parse(t)?.to_swagger());
                    }
                }

                let mut op = Map::new();
                op.insert("method".into(), json!(verb));
                op.insert("summary".into(), json!(summary));
                op.insert("notes".into(), json!(meth.docstring));
                op.insert("nickname".into(), json!(nickname));
                op.insert("parameters".into(), Value::Array(params));
                op.insert("response_fields".into(), Value::Array(resp_fields));
                op.insert("deprecated".into(), json!(deprecated));
                op.insert(
                    "deprecation_description".into(),
                    json!(deprecation_description),
                );
                for (k, v) in &return_map {
                    op.insert(k.clone(), v.clone());
                }

                apis.push(json!({
                    "path": sp,
                    "description": meth.docstring,
                    "operations": [Value::Object(op)],
                }));
            }
        }
    }

    let mut models = Map::new();
    for &ctrl in controllers {
        for obj_tag in ctrl.tags_named("object") {
            if let Ok((mname, mval)) = object_tag_to_model(obj_tag) {
                models.insert(mname, mval);
            }
        }
        for model_tag in ctrl.tags_named("model") {
            if let Ok((mname, mval)) = model_tag_to_model(model_tag) {
                models.insert(mname, mval);
            }
        }
        // Referenced `Schemas::Docs::*` from methods' `@returns`
        let mut ref_schemas = IndexSet::new();
        for meth in &ctrl.methods {
            if let Some(rt) = meth.tag("returns") {
                if rt.text.starts_with("Schemas::Docs::") {
                    ref_schemas.insert(rt.text.clone());
                }
            }
        }
        for rs in ref_schemas {
            let short = rs.strip_prefix("Schemas::Docs::").unwrap_or(&rs);
            if let Some(schema) = lib_schemas.get(short) {
                let mut m = Map::new();
                m.insert("id".into(), json!(short));
                m.insert(
                    "description".into(),
                    json!(schema.get("description").and_then(|v| v.as_str()).unwrap_or("")),
                );
                m.insert(
                    "required".into(),
                    schema
                        .get("required")
                        .cloned()
                        .unwrap_or_else(|| Value::Array(vec![])),
                );
                m.insert(
                    "deprecated".into(),
                    json!(schema.get("deprecated").and_then(|v| v.as_bool()).unwrap_or(false)),
                );
                m.insert("deprecation_description".into(), json!(""));
                m.insert(
                    "properties".into(),
                    schema
                        .get("properties")
                        .cloned()
                        .unwrap_or_else(|| Value::Object(Map::new())),
                );
                models.insert(short.to_string(), Value::Object(m));
            }
        }
    }

    Ok(json!({
        "apiVersion": "1.0",
        "swaggerVersion": "1.2",
        "basePath": format!("{domain}/api"),
        "resourcePath": format!("/{symbolic}"),
        "produces": ["application/json"],
        "apis": apis,
        "models": Value::Object(models),
    }))
}

fn swagger_routes_for_method(
    ctrl: &YardClass,
    meth: &YardMethod,
    route_table: &RouteTable,
) -> Vec<Route> {
    let ctrl_name = underscore(&ctrl.path).replacen("_controller", "", 1);
    let act_name = meth
        .name
        .split_once("_with_")
        .map_or(meth.name.as_str(), |(a, _)| a);
    let raw = route_table.api_methods_for_controller_and_action(&ctrl_name, act_name);
    let mut seen = IndexSet::new();
    let mut out = Vec::new();
    for r in raw {
        let ap = api_path(&r);
        if ap.ends_with("json") {
            continue;
        }
        let sp = swagger_path(&r);
        if seen.insert(sp) {
            out.push(r);
        }
    }
    out
}

fn api_path(r: &Route) -> String {
    static PARENS: OnceLock<Regex> = OnceLock::new();
    let re = PARENS.get_or_init(|| Regex::new(r"\([^)]+\)").unwrap());
    let mut p = re.replace_all(&r.path_spec, "").into_owned();
    if p.len() > 1 && p.ends_with('/') {
        p.pop();
    }
    p
}

fn swagger_path(r: &Route) -> String {
    static PARAM: OnceLock<Regex> = OnceLock::new();
    let re = PARAM.get_or_init(|| Regex::new(r":(\w+)").unwrap());
    let ap = api_path(r);
    let stripped = ap.strip_prefix("/api").unwrap_or(&ap);
    re.replace_all(stripped, "{$1}").into_owned()
}

fn extract_path_vars(ap: &str) -> Vec<String> {
    static PARAM: OnceLock<Regex> = OnceLock::new();
    let re = PARAM.get_or_init(|| Regex::new(r":(\w+)").unwrap());
    re.captures_iter(ap)
        .map(|c| c.get(1).unwrap().as_str().to_string())
        .collect()
}

fn method_nickname(meth: &YardMethod) -> String {
    static AN: OnceLock<Regex> = OnceLock::new();
    static NON_ALPHA: OnceLock<Regex> = OnceLock::new();
    let an_re = AN.get_or_init(|| Regex::new(r" an? ").unwrap());
    let na_re = NON_ALPHA.get_or_init(|| Regex::new(r"[^a-z]+").unwrap());
    let summary = meth
        .tags
        .iter()
        .find(|t| t.tag_name.eq_ignore_ascii_case("api"))
        .map(|t| t.text.as_str())
        .unwrap_or("");
    let s = summary.to_lowercase().replace(" the ", " ");
    let s = an_re.replace_all(&s, " ");
    let s = na_re.replace_all(&s, "_");
    s.trim_matches('_').to_string()
}

fn method_swagger_return(meth: &YardMethod) -> Map<String, Value> {
    let mut map = Map::new();
    let Some(tag) = meth
        .tags
        .iter()
        .find(|t| t.tag_name.eq_ignore_ascii_case("returns"))
    else {
        map.insert("type".into(), json!("void"));
        return map;
    };
    static WS: OnceLock<Regex> = OnceLock::new();
    let ws = WS.get_or_init(|| Regex::new(r"\s+").unwrap());
    let line = ws.replace_all(&tag.text, " ").trim().to_string();
    let is_array = line.contains('[') && line.contains(']');
    let ty = line
        .replace(['[', ']'], "")
        .replacen("Schemas::Docs::", "", 1);
    if is_array && !ty.is_empty() {
        map.insert("type".into(), json!("array"));
        map.insert("items".into(), json!({ "$ref": ty }));
    } else {
        map.insert("type".into(), json!(ty));
    }
    map
}

fn create_nickname_suffix(routes: &[Route]) -> IndexMap<String, String> {
    let mut suffix_map = IndexMap::new();
    let url_list: Vec<Vec<String>> = routes
        .iter()
        .map(|r| swagger_path(r).split('/').map(str::to_string).collect())
        .collect();
    calculate_unique_nicknames(&url_list, 0, &[], &mut suffix_map);
    suffix_map
}

fn calculate_unique_nicknames(
    url_list: &[Vec<String>],
    idx: usize,
    prefix: &[String],
    out: &mut IndexMap<String, String>,
) {
    let mut segments: IndexMap<Option<String>, Vec<Vec<String>>> = IndexMap::new();
    for url in url_list {
        if url.len() == idx {
            segments.insert(None, vec![url.clone()]);
            continue;
        }
        if url.len() < idx {
            continue;
        }
        segments
            .entry(Some(url[idx].clone()))
            .or_default()
            .push(url.clone());
    }
    if segments.len() == 1 {
        // Avoid infinite recursion if identical URLs slipped through
        if url_list.iter().all(|u| u.len() <= idx) {
            return;
        }
        calculate_unique_nicknames(url_list, idx + 1, prefix, out);
    } else if segments.len() > 1 {
        for (option, urls) in segments {
            let mut p = prefix.to_vec();
            if let Some(opt) = option {
                let cleaned = opt.replace(['{', '}', '*'], "");
                p.push(cleaned);
            }
            if urls.len() == 1 {
                out.insert(urls[0].join("/"), p.join("_"));
            } else {
                calculate_unique_nicknames(&urls, idx + 1, &p, out);
            }
        }
    }
}

pub fn parse_lenient_json(s: &str) -> Result<Value, String> {
    if let Ok(v) = serde_json::from_str::<Value>(s) {
        return Ok(v);
    }
    let mut fixed = String::with_capacity(s.len());
    let mut in_str = false;
    let mut escaped = false;
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if in_str {
            if escaped {
                fixed.push(ch);
                escaped = false;
            } else if ch == '\\' {
                fixed.push(ch);
                escaped = true;
            } else if ch == '"' {
                fixed.push(ch);
                in_str = false;
            } else if ch == '\n' {
                fixed.push_str("\\n");
            } else if ch == '\r' {
                fixed.push_str("\\r");
            } else if ch == '\t' {
                fixed.push_str("\\t");
            } else {
                fixed.push(ch);
            }
            i += 1;
        } else {
            if ch == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            if ch == '"' {
                in_str = true;
            }
            fixed.push(ch);
            i += 1;
        }
    }
    serde_json::from_str(&fixed).map_err(|e| e.to_string())
}

fn model_tag_to_model(tag: &YardTag) -> Result<(String, Value), String> {
    let mut lines = tag.text.lines();
    let name = lines.next().unwrap_or("").trim().to_string();
    let json_body: String = lines.collect::<Vec<_>>().join("\n");
    let parsed: Value = parse_lenient_json(&json_body)?;
    let mut m = Map::new();
    m.insert("id".into(), json!(name));
    m.insert(
        "description".into(),
        json!(parsed.get("description").and_then(|v| v.as_str()).unwrap_or("")),
    );
    m.insert(
        "required".into(),
        parsed
            .get("required")
            .cloned()
            .unwrap_or_else(|| Value::Array(vec![])),
    );
    m.insert(
        "deprecated".into(),
        json!(parsed.get("deprecated").and_then(|v| v.as_bool()).unwrap_or(false)),
    );
    m.insert(
        "deprecation_description".into(),
        parsed
            .get("deprecation_description")
            .and_then(|v| v.as_str())
            .map(|s| json!(s))
            .unwrap_or(Value::Null),
    );
    m.insert(
        "properties".into(),
        parsed.get("properties").cloned().unwrap_or(Value::Null),
    );
    Ok((name, Value::Object(m)))
}

fn object_tag_to_model(tag: &YardTag) -> Result<(String, Value), String> {
    let name = tag.text.lines().next().unwrap_or("").trim_end_matches('\r').to_string();
    let rest = match tag.text.find('\n') {
        Some(idx) => &tag.text[idx..],
        None => "",
    };
    static STRIP_COMMENT: OnceLock<Regex> = OnceLock::new();
    static SPLIT_PARTS: OnceLock<Regex> = OnceLock::new();
    let comment_re = STRIP_COMMENT.get_or_init(|| Regex::new(r#"(?m)//[^\n"]+$"#).unwrap());
    let split_re = SPLIT_PARTS.get_or_init(|| Regex::new(r"(\})\s+(\{)").unwrap());
    let clean = comment_re.replace_all(rest, "");
    let sep = "=|=";
    let joined = split_re.replace_all(&clean, format!("$1{sep}$2"));

    let mut props = Map::new();
    for part_str in joined.split(sep) {
        let part: Value = serde_json::from_str(part_str).map_err(|e| e.to_string())?;
        if let Some(obj) = part.as_object() {
            for (k, ex) in obj {
                props.insert(k.clone(), guess_formatted_type(ex));
            }
        }
    }

    let mut m = Map::new();
    m.insert("id".into(), json!(name));
    m.insert("description".into(), json!(""));
    m.insert("required".into(), Value::Array(vec![]));
    m.insert("deprecated".into(), json!(false));
    m.insert("deprecation_description".into(), json!(""));
    m.insert("properties".into(), Value::Object(props));
    Ok((name, Value::Object(m)))
}

fn guess_formatted_type(example: &Value) -> Value {
    static DATE_RE: OnceLock<Regex> = OnceLock::new();
    static DT_RE: OnceLock<Regex> = OnceLock::new();
    let date_re = DATE_RE.get_or_init(|| Regex::new(r"^\d\d\d\d-\d\d-\d\d$").unwrap());
    let dt_re =
        DT_RE.get_or_init(|| Regex::new(r"^\d\d\d\d-\d\d-\d\d[T ]\d\d:\d\d:\d\dZ?$").unwrap());

    match example {
        Value::Number(n) => {
            if n.is_i64() || n.is_u64() {
                json!({ "type": "integer", "format": "int64" })
            } else {
                json!({ "type": "number", "format": "double" })
            }
        }
        Value::Bool(_) => json!({ "type": "boolean" }),
        Value::String(s) => {
            if s.trim().parse::<i64>().is_ok() {
                json!({ "type": "integer", "format": "int64" })
            } else if s.trim().parse::<f64>().is_ok() {
                json!({ "type": "number", "format": "double" })
            } else if dt_re.is_match(s) {
                json!({ "type": "string", "format": "date-time" })
            } else if date_re.is_match(s) {
                json!({ "type": "string", "format": "date" })
            } else {
                json!({ "type": "string" })
            }
        }
        _ => json!({ "type": "string" }),
    }
}
