use crate::data_services::DataServicesData;
use crate::permissions::PermissionsData;
use crate::rdoc::{htmlify_line, htmlify_markdown, htmlify_rdoc, linkify, urlencode, LinkContext, LinkMode};
use crate::routes::RouteTable;
use crate::swagger::{
    generate_swagger_json, parse_lenient_json, validate_deprecation_dates, ArgumentView,
    DeprecatedMethodView, ResponseFieldView,
};
use crate::url_mappings::{generate_url_mappings, render_toc, UrlMapping};
use crate::util::{camelize, html_escape, topicize, underscore};
use crate::yard::{YardAppendix, YardClass, YardMethod, YardRegistry};
use chrono::Local;
use indexmap::{IndexMap, IndexSet};
use regex::Regex;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const BASE_PAGE_TITLE: &str = "Canvas LMS REST API Documentation";

/// Mirrors `DocumentationHelpers.build_json_objects_map(resources)`.
pub fn build_json_objects_map(
    resources: &[(String, Vec<&YardClass>)],
    lib_schemas: &IndexMap<String, Value>,
) -> (IndexMap<String, String>, IndexMap<String, Vec<(String, String)>>) {
    let mut obj_map: IndexMap<String, String> = IndexMap::new();
    let mut resource_obj_list: IndexMap<String, Vec<(String, String)>> = IndexMap::new();

    for (r, cs) in resources {
        for &controller in cs {
            let mut referenced_schemas: IndexSet<String> = IndexSet::new();
            for method in &controller.methods {
                if let Some(rt) = method.tag("returns") {
                    if rt.text.starts_with("Schemas::Docs::") {
                        referenced_schemas.insert(rt.text.clone());
                    }
                }
            }
            for inc in controller.tags_named("include") {
                referenced_schemas.insert(inc.text.clone());
            }
            for rs in referenced_schemas {
                let name = rs.strip_prefix("Schemas::Docs::").unwrap_or(&rs).to_string();
                if let Some(schema) = lib_schemas.get(&name) {
                    let json = serde_json::to_string(schema).unwrap();
                    obj_map.insert(name.clone(), topicize(r));
                    resource_obj_list
                        .entry(r.clone())
                        .or_default()
                        .push((name, json));
                }
            }
            for obj in controller
                .tags_named("object")
                .into_iter()
                .chain(controller.tags_named("model").into_iter())
            {
                let (name, json) = split_model_name_and_json(&obj.text);
                obj_map.insert(name.clone(), topicize(r));
                resource_obj_list
                    .entry(r.clone())
                    .or_default()
                    .push((name, json));
            }
        }
    }
    (obj_map, resource_obj_list)
}

fn split_model_name_and_json(text: &str) -> (String, String) {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"\n+").unwrap());
    match re.find(text) {
        Some(m) => (
            text[..m.start()].trim().to_string(),
            text[m.end()..].trim().to_string(),
        ),
        None => (text.trim().to_string(), String::new()),
    }
}

pub fn render_properties(json: &Value) -> Result<Option<String>, String> {
    let Some(properties) = json.get("properties").and_then(|v| v.as_object()) else {
        return Ok(None);
    };
    let mut result = String::new();
    if json
        .get("description")
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.trim().is_empty())
    {
        result.push_str(&render_comment(json)?);
    }
    let mut prop_strs = Vec::with_capacity(properties.len());
    for (name, prop) in properties {
        let comment = render_comment(prop)?;
        let val = render_value(prop)?;
        prop_strs.push(format!("{comment}\"{name}\": {val}"));
    }
    let body = indent_lines(&prop_strs.join(",\n"), 2, " ");
    result.push_str(&format!("{{\n{body}\n}}"));
    Ok(Some(result))
}

fn render_comment(property: &Value) -> Result<String, String> {
    let indent_chars = "// ";
    let description = match property.get("description").and_then(|v| v.as_str()) {
        Some(d) => indent_lines(&word_wrap(d, 80 - indent_chars.len()), 1, indent_chars),
        None => String::new(),
    };
    let deprecation = deprecation_message(property)?;
    let separator = if !description.trim().is_empty() && !deprecation.trim().is_empty() {
        "//\n"
    } else {
        ""
    };
    Ok(format!("{description}{separator}{deprecation}"))
}

fn deprecation_message(property: &Value) -> Result<String, String> {
    if property.get("properties").is_some()
        || !property
            .get("deprecated")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    {
        return Ok(String::new());
    }
    validate_swagger_model(property)?;
    let indent_chars = "// ";
    let eff = property["deprecation_effective"].as_str().unwrap_or("");
    let notice = property["deprecation_notice"].as_str().unwrap_or("");
    let desc = property["deprecation_description"].as_str().unwrap_or("");
    let title = format!(
        "{indent_chars}[DEPRECATED] This property is deprecated, effective {eff} (notice given {notice}):\n"
    );
    let wrapped = indent_lines(&word_wrap(desc, 80 - indent_chars.len()), 1, indent_chars);
    Ok(format!("{title}{wrapped}"))
}

pub fn validate_swagger_model(model: &Value) -> Result<(), String> {
    let desc = model
        .get("deprecation_description")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if desc.trim().is_empty() {
        return Err("Expected a description for `deprecation_description`".to_string());
    }
    let notice = model
        .get("deprecation_notice")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let eff = model
        .get("deprecation_effective")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    validate_deprecation_dates(notice, eff, "deprecation_notice", "deprecation_effective")
}

fn word_wrap(text: &str, col_width: usize) -> String {
    let mut s = String::with_capacity(text.len() + 8);
    let mut run = 0usize;
    let chars: Vec<char> = text.chars().collect();
    for (idx, &ch) in chars.iter().enumerate() {
        s.push(ch);
        if !ch.is_whitespace() {
            run += 1;
            if run == col_width && idx + 1 < chars.len() && !chars[idx + 1].is_whitespace() {
                s.push(' ');
                run = 0;
            }
        } else {
            run = 0;
        }
    }
    let re = Regex::new(&format!(r"(?m)(.{{1,{col_width}}})(?:\s+|$)")).unwrap();
    re.replace_all(&s, "$1\n").into_owned()
}

fn indent_lines(s: &str, amount: usize, ch: &str) -> String {
    let prefix = ch.repeat(amount);
    // Ruby `str.gsub(/^/, prefix)` inserts prefix at start of every line (except after trailing \n).
    if s.is_empty() {
        return prefix;
    }
    let mut out = String::with_capacity(s.len() + prefix.len() * 4);
    let bytes = s.as_bytes();
    out.push_str(&prefix);
    for (i, ch_val) in s.char_indices() {
        out.push(ch_val);
        if ch_val == '\n' && i + 1 < bytes.len() {
            out.push_str(&prefix);
        }
    }
    out
}

fn render_value(prop: &Value) -> Result<String, String> {
    let Some(value) = prop.get("example") else {
        return Ok("null".to_string());
    };
    if value.is_null() {
        return Ok("null".to_string());
    }
    if prop.get("$ref").is_some() {
        return Ok(oj_xss_json_generate(value));
    }
    match prop.get("type").and_then(|v| v.as_str()) {
        Some("array") => {
            let items = prop.get("items").cloned().unwrap_or(Value::Object(Default::default()));
            let arr = value.as_array().ok_or("array example is not an array")?;
            let mut parts = Vec::with_capacity(arr.len());
            for v in arr {
                let mut merged = items.clone();
                if let Value::Object(ref mut m) = merged {
                    m.insert("example".into(), v.clone());
                }
                parts.push(render_value(&merged)?);
            }
            Ok(format!("[{}]", parts.join(", ")))
        }
        Some("object") => Ok(oj_xss_json_generate(value)),
        Some("integer" | "number" | "boolean") => match value {
            Value::String(s) => Ok(s.clone()),
            other => Ok(other.to_string()),
        },
        Some("string" | "datetime") => match value {
            Value::String(s) => Ok(format!("\"{s}\"")),
            Value::Array(arr) => {
                let items: Vec<String> = arr
                    .iter()
                    .map(|v| serde_json::to_string(v).unwrap())
                    .collect();
                Ok(format!("\"[{}]\"", items.join(", ")))
            }
            other => Ok(format!("\"{other}\"")),
        },
        _ => Err(format!("invalid or missing \"type\" in API property: {prop}")),
    }
}

fn oj_xss_json_generate(value: &Value) -> String {
    let raw = serde_json::to_string(value).unwrap();
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '/' => out.push_str("\\/"),
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            c if (c as u32) >= 0x80 => {
                let mut buf = [0u16; 2];
                for unit in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{:04x}", unit));
                }
            }
            c => out.push(c),
        }
    }
    out
}

// ============================================================================
// Full HTML Doc Generator (mirrors doc/api/fulldoc/html/setup.rb)
// ============================================================================

pub struct HtmlGenOptions<'a> {
    pub repo_root: &'a Path,
    pub output_dir: &'a Path,
    pub api_md_dir: &'a Path,
    pub scope_mapper_root: &'a Path,
    pub show_internal: bool,
    pub timestamp: Option<String>,
}

pub fn generate_html_docs(
    opts: &HtmlGenOptions<'_>,
    reg: &YardRegistry,
    route_table: &RouteTable,
    ds: &DataServicesData,
    perms: &PermissionsData,
    lib_schemas: &IndexMap<String, Value>,
) -> Result<(), String> {
    let api_classes = reg.api_classes(opts.show_internal);
    let resources = crate::group_resources(&api_classes);

    // 1. Swagger 1.2 JSON
    generate_swagger_json(opts.repo_root, opts.output_dir, &resources, route_table, lib_schemas)?;

    // 2. Data services + permissions dynamic markdown
    ds.write_markdown_pages(opts.scope_mapper_root)?;
    perms.write_markdown_pages(opts.scope_mapper_root, "html")?;

    // 3. lib/api_scope_mapper.rb
    crate::scope_mapper::generate_scope_mapper(opts.scope_mapper_root, &resources)?;

    // 4. JSON objects map
    let (json_objects_map, json_objects) = build_json_objects_map(&resources, lib_schemas);

    // 5. URL mappings (written to api_md_dir/url_mappings.json)
    let toc_content = render_toc(&resources, ds, perms);
    let url_mappings_file = opts.api_md_dir.join("url_mappings.json");
    let url_mappings = generate_url_mappings(&toc_content, &url_mappings_file)?;

    // 6. Static assets (css, js, live.html, doc/images -> images, doc/examples -> examples)
    copy_html_assets(opts.repo_root, opts.output_dir)?;

    let ts = opts
        .timestamp
        .clone()
        .unwrap_or_else(|| Local::now().format("%c").to_string());

    let ctx_env = HtmlRenderEnv {
        repo_root: opts.repo_root,
        dynamic_md_root: opts.scope_mapper_root,
        resources: &resources,
        appendix_by_key: &reg.appendix_by_key,
        route_table,
        ds,
        json_objects_map: &json_objects_map,
        json_objects: &json_objects,
        url_mappings: &url_mappings,
        show_internal: opts.show_internal,
        timestamp: &ts,
    };

    // 7. index.html
    let readme_path = opts.repo_root.join("doc/api/README.md");
    let index_html = ctx_env.render_diskfile_page(&readme_path, "index.html", BASE_PAGE_TITLE)?;
    fs::write(opts.output_dir.join("index.html"), index_html).map_err(|e| e.to_string())?;

    // 8. Markdown pages (file.<name>.html + redirect <name>.html)
    let md_files = collect_doc_markdown_files(opts.repo_root, opts.scope_mapper_root);
    for file in md_files {
        let fname = file.file_name().unwrap().to_string_lossy();
        let html_name = format!("{}.html", fname.trim_end_matches(".md"));
        let file_obj = format!("file.{html_name}");
        let first_line = extract_first_line(&file);
        let page_title = format!("{first_line} - {BASE_PAGE_TITLE}");
        let html = ctx_env.render_diskfile_page(&file, &file_obj, &page_title)?;
        fs::write(opts.output_dir.join(&file_obj), html).map_err(|e| e.to_string())?;
        let redirect = render_redirect_html(&html_name);
        fs::write(opts.output_dir.join(&html_name), redirect).map_err(|e| e.to_string())?;
    }

    // 9. all_resources.html
    let all_html = ctx_env.render_all_resources_page()?;
    fs::write(opts.output_dir.join("all_resources.html"), all_html).map_err(|e| e.to_string())?;

    // 10. Per-resource pages
    for (resource, controllers) in &resources {
        let html = ctx_env.render_resource_page(resource, controllers)?;
        let out_name = format!("{}.html", topicize(resource));
        fs::write(opts.output_dir.join(out_name), html).map_err(|e| e.to_string())?;
    }

    Ok(())
}

pub fn collect_doc_markdown_files(repo_root: &Path, dynamic_root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    // doc/api/*.md
    collect_md_in_dir(&repo_root.join("doc/api"), false, &mut files);
    // doc/api/data_services/md/**/*.md (static from repo_root, dynamic from dynamic_root)
    collect_md_in_dir(&repo_root.join("doc/api/data_services/md/static"), true, &mut files);
    collect_md_in_dir(&dynamic_root.join("doc/api/data_services/md/dynamic"), true, &mut files);
    // doc/api/permissions/md/**/*.md
    collect_md_in_dir(&dynamic_root.join("doc/api/permissions/md/dynamic"), true, &mut files);
    files
}

fn collect_md_in_dir(dir: &Path, recursive: bool, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        if p.is_dir() && recursive {
            collect_md_in_dir(&p, true, out);
        } else if p.is_file() && p.extension().is_some_and(|e| e == "md") {
            out.push(p);
        }
    }
}

pub fn extract_first_line(path: &Path) -> String {
    let content = fs::read_to_string(path).unwrap_or_default();
    match content.find('\n') {
        Some(idx) => content[..=idx].to_string(),
        None => content,
    }
}

fn render_redirect_html(filename: &str) -> String {
    format!(
        concat!(
            "<!DOCTYPE HTML PUBLIC \"-//W3C//DTD HTML 4.0 Transitional//EN\">\n",
            "<html>\n",
            "<head>\n",
            "<title>{title}</title>\n",
            "<meta http-equiv=\"REFRESH\" content=\"0;url=file.{filename}\"></HEAD>\n",
            "<BODY>\n",
            "This page has moved. You will be redirected automatically, or you can <a href=\"file.{filename}\">click here</a> to go to the new page.\n",
            "</BODY>\n",
            "</HTML>\n",
        ),
        title = BASE_PAGE_TITLE,
        filename = filename,
    )
}

fn copy_html_assets(repo_root: &Path, output_dir: &Path) -> Result<(), String> {
    let asset_root = repo_root.join("doc/api/fulldoc/html");
    copy_dir_matching(&asset_root.join("css"), &output_dir.join("css"), Some("css"))?;
    copy_dir_matching(&asset_root.join("js"), &output_dir.join("js"), Some("js"))?;
    let live = asset_root.join("live.html");
    if live.is_file() {
        fs::copy(&live, output_dir.join("live.html")).map_err(|e| e.to_string())?;
    }
    copy_dir_recursive(&repo_root.join("doc/images"), &output_dir.join("images"))?;
    copy_dir_recursive(&repo_root.join("doc/examples"), &output_dir.join("examples"))?;
    Ok(())
}

pub fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    if !src.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(dst).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(src).map_err(|e| e.to_string())?.flatten() {
        let sp = entry.path();
        let dp = dst.join(entry.file_name());
        if sp.is_dir() {
            copy_dir_recursive(&sp, &dp)?;
        } else if sp.is_file() {
            fs::copy(&sp, &dp).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn copy_dir_matching(src: &Path, dst: &Path, ext: Option<&str>) -> Result<(), String> {
    if !src.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(dst).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(src).map_err(|e| e.to_string())?.flatten() {
        let sp = entry.path();
        let dp = dst.join(entry.file_name());
        if sp.is_dir() {
            copy_dir_matching(&sp, &dp, ext)?;
        } else if sp.is_file() {
            if let Some(wanted) = ext {
                if !sp.extension().is_some_and(|e| e == wanted) {
                    continue;
                }
            }
            fs::copy(&sp, &dp).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

struct HtmlRenderEnv<'a> {
    repo_root: &'a Path,
    #[allow(dead_code)]
    dynamic_md_root: &'a Path,
    resources: &'a [(String, Vec<&'a YardClass>)],
    appendix_by_key: &'a IndexMap<String, YardAppendix>,
    route_table: &'a RouteTable,
    ds: &'a DataServicesData,
    json_objects_map: &'a IndexMap<String, String>,
    json_objects: &'a IndexMap<String, Vec<(String, String)>>,
    url_mappings: &'a [UrlMapping],
    show_internal: bool,
    timestamp: &'a str,
}

impl<'a> HtmlRenderEnv<'a> {
    fn link_ctx(
        &self,
        obj_path: Option<&'a str>,
        ns_path: Option<&'a str>,
        source_type: Option<&'a str>,
        string_object: Option<&'a str>,
    ) -> LinkContext<'a> {
        LinkContext {
            repo_root: self.repo_root,
            resources: self.resources,
            appendix_by_key: self.appendix_by_key,
            mode: LinkMode::Html,
            object_path: obj_path,
            namespace_path: ns_path,
            source_type,
            highlight: true,
            string_object,
        }
    }

    fn render_diskfile_page(&self, file_path: &Path, object_name: &str, page_title: &str) -> Result<String, String> {
        let contents = fs::read_to_string(file_path).map_err(|e| e.to_string())?;
        let ext = file_path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_lowercase();
        let ctx = self.link_ctx(None, None, None, Some(object_name));
        let body_inner = match ext.as_str() {
            "htm" | "html" => contents,
            "txt" => format!("<pre>{contents}</pre>"),
            "markdown" | "md" | "mdown" | "mkd" => htmlify_markdown(&contents, &ctx),
            _ => htmlify_rdoc(&contents, &ctx),
        };
        let body = format!("<div id='filecontents'>{body_inner}</div>");
        Ok(self.render_layout(object_name, page_title, false, &body))
    }

    fn render_all_resources_page(&self) -> Result<String, String> {
        let all_ctrls: Vec<&YardClass> = self
            .resources
            .iter()
            .flat_map(|(_, cs)| cs.iter().copied())
            .collect();
        let meths_html = self.render_method_details_list(&all_ctrls)?;
        let body = format!(
            concat!(
                "<div class=\"service\">\n",
                "  \n",
                "    <h1>All API Resources</h1>\n",
                "  \n",
                "  \n",
                "  \n",
                "  <table id='quicklinks'>\n",
                "  </table>\n",
                "  \n",
                "</div>\n",
                "{meths}",
            ),
            meths = meths_html
        );
        Ok(self.render_layout("all_resources.html", BASE_PAGE_TITLE, true, &body))
    }

    fn render_resource_page(&self, resource: &str, controllers: &[&YardClass]) -> Result<String, String> {
        let page_title = format!("{resource} - {BASE_PAGE_TITLE}");
        let beta = controllers.iter().any(|c| c.has_tag("beta"));
        let internal = controllers.iter().any(|c| c.has_tag("internal"));

        let topic_doc = self.render_topic_doc(resource, controllers)?;
        let meths_html = self.render_method_details_list(controllers)?;
        let appendix_html = self.render_appendixes(controllers);

        let beta_html = if beta {
            "\n    <h3 class='beta'>BETA: This API resource is not finalized, and there could be breaking changes before its final release.</h3>\n  "
        } else {
            ""
        };
        let internal_html = if internal && self.show_internal {
            "\n    <h3 class='beta'>INTERNAL: This API resource is marked as \"internal use only\" and is not included in the production version of these docs.</h3>\n  "
        } else {
            ""
        };

        let body = format!(
            concat!(
                "<div class=\"service\">\n",
                "  \n",
                "    <h1>{resource} API</h1>\n",
                "  \n",
                "  {beta}\n",
                "  {internal}\n",
                "  <table id='quicklinks'>\n",
                "  </table>\n",
                "  {topic_doc}{meths}\n",
                "</div>\n",
                "{appendix}"
            ),
            resource = resource,
            beta = beta_html,
            internal = internal_html,
            topic_doc = topic_doc,
            meths = meths_html,
            appendix = appendix_html,
        );
        Ok(self.render_layout(resource, &page_title, false, &body))
    }

    fn render_topic_doc(&self, resource: &str, controllers: &[&YardClass]) -> Result<String, String> {
        let docstring = controllers
            .iter()
            .map(|c| c.docstring.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        let ctx = self.link_ctx(None, None, None, Some(resource));
        let mut out = htmlify_markdown(docstring.trim(), &ctx);
        out.push_str("\n\n");
        if let Some(objs) = self.json_objects.get(resource) {
            for (name, unparsed_json) in objs {
                let json = parse_lenient_json(unparsed_json)?;
                let props = render_properties(&json)?;
                let article = if name
                    .chars()
                    .next()
                    .is_some_and(|c| matches!(c.to_ascii_lowercase(), 'a' | 'e' | 'i' | 'o' | 'u'))
                {
                    "An"
                } else {
                    "A"
                };
                let code_body = html_escape(props.as_deref().unwrap_or(unparsed_json));
                out.push_str(&format!(
                    concat!(
                        "\n\n\n",
                        "  <div class='object_definition'>\n",
                        "  <h3><a name=\"{name}\">{article} {name} object looks like:</a></h3>\n",
                        "  <pre class=\"example code prettyprint\"><code class=\"language-js\">{code_body}</code></pre>\n",
                        "  </div>\n",
                        "  "
                    ),
                    name = name,
                    article = article,
                    code_body = code_body,
                ));
                if json.get("deprecated").and_then(|v| v.as_bool()).unwrap_or(false) {
                    validate_swagger_model(&json)?;
                    let eff = html_escape(json["deprecation_effective"].as_str().unwrap_or(""));
                    let notice = html_escape(json["deprecation_notice"].as_str().unwrap_or(""));
                    let desc = html_escape(json["deprecation_description"].as_str().unwrap_or(""));
                    let hname = html_escape(name);
                    out.push_str(&format!(
                        concat!(
                            "\n    \n    <p class=\"note deprecated\">\n",
                            "      <strong>[DEPRECATED] The {hname} model is deprecated, effective {eff} (notice given {notice}):</strong><br/>\n",
                            "      {desc}\n",
                            "    </p>\n  "
                        ),
                        hname = hname,
                        eff = eff,
                        notice = notice,
                        desc = desc,
                    ));
                }
                out.push('\n');
            }
        }
        out.push('\n');
        Ok(out)
    }

    fn render_method_details_list(&self, controllers: &[&YardClass]) -> Result<String, String> {
        let mut meths: Vec<(&YardClass, &YardMethod)> = Vec::new();
        for &c in controllers {
            for m in &c.methods {
                if m.has_tag("API") && (self.show_internal || !m.has_tag("internal")) {
                    meths.push((c, m));
                }
            }
        }
        let mut out = String::from("<div id=\"Services\" class=\"method_details_list\">\n");
        for (i, (ctrl, meth)) in meths.iter().enumerate() {
            out.push_str("\n  ");
            out.push_str(&self.render_method_detail(ctrl, meth, i)?);
            out.push('\n');
        }
        out.push_str("\n</div>\n");
        Ok(out)
    }

    fn render_method_detail(
        &self,
        ctrl: &'a YardClass,
        meth: &'a YardMethod,
        index: usize,
    ) -> Result<String, String> {
        let controller = underscore(&ctrl.path).replacen("_controller", "", 1);
        let action = meth
            .name
            .split_once("_with_")
            .map_or(meth.name.as_str(), |(a, _)| a);
        let routes = self
            .route_table
            .doc_routes_for_controller_and_action(&controller, action);
        let first_route = routes
            .first()
            .ok_or_else(|| format!("Could not find route for {}", meth.path))?;
        let method_link = format!("method.{}.{}", first_route.controller, first_route.action);
        let subtopic = meth
            .tag("subtopic")
            .or_else(|| ctrl.tag("subtopic"))
            .or_else(|| ctrl.tag("API"))
            .map(|t| t.text.as_str())
            .unwrap_or("");
        let beta = meth.has_tag("beta") || ctrl.has_tag("beta");
        let internal = meth.has_tag("internal") || ctrl.has_tag("internal");
        let dep_method = meth
            .tag("deprecated_method")
            .map(DeprecatedMethodView::parse)
            .transpose()?;

        let ctrl_file_rel = format!("app/controllers/{}_controller.rb", first_route.controller);
        let ctrl_path = if self.repo_root.join(&ctrl_file_rel).is_file() {
            Some(ctrl_file_rel)
        } else {
            None
        };

        let ctx = self.link_ctx(Some(&meth.path), Some(&ctrl.path), Some("ruby"), None);
        let first_cls = if index == 0 { "first" } else { "" };
        let api_title = meth.tag("API").map(|t| t.text.as_str()).unwrap_or("");

        let mut out = format!(
            concat!(
                "<div class=\"method_details {first_cls}\">\n",
                "  <h2 class='api_method_name' name='{method_link}' data-subtopic='{subtopic}'>\n",
                "    <a name='{method_link}' href='#{method_link}'>\n",
                "      {api_title}\n",
                "    </a>\n    "
            ),
            first_cls = first_cls,
            method_link = method_link,
            subtopic = subtopic,
            api_title = api_title,
        );
        if let Some(cp) = ctrl_path {
            let cam = camelize(&first_route.controller);
            out.push_str(&format!(
                "\n      <span class='defined-in'><a href=\"https://github.com/instructure/canvas-lms/blob/master/{cp}\">{cam}Controller#{}</a></span>\n    ",
                first_route.action
            ));
        }
        out.push_str("\n  </h2>\n\n  ");
        if let Some(dm) = dep_method {
            out.push_str(&format!(
                concat!(
                    "\n    <div class=\"deprecated deprecated_method\">\n",
                    "      <div class=\"note deprecated\">\n",
                    "        <strong>[DEPRECATED] This method is deprecated, effective {} (notice given {}):</strong>\n",
                    "        {}\n",
                    "      </div>\n",
                    "    </div>\n  "
                ),
                html_escape(&dm.effective_date),
                html_escape(&dm.notice_date),
                htmlify_line(Some(&dm.description), &ctx),
            ));
        }
        out.push_str("\n\n  ");
        if beta {
            out.push_str("\n    <h3 class='beta'>BETA: This API endpoint is not finalized, and there could be breaking changes before its final release.</h3>\n  ");
        }
        out.push_str("\n\n  ");
        if internal && self.show_internal {
            out.push_str("\n    <h3 class='beta'>INTERNAL: This API endpoint is marked as \"internal use only\" and is not included in the production version of these docs.</h3>\n  ");
        }
        out.push_str("\n\n  ");

        // Method signature (endpoints + scopes)
        for route in &routes {
            let rp = route.path_spec.replacen("(.:format)", "", 1);
            if rp.ends_with(".json") {
                continue;
            }
            let scope = route.scope_from_route();
            out.push_str(&format!(
                concat!(
                    "\n  \n  <h3 class='endpoint'>\n",
                    "    {verb} {rp}\n",
                    "  </h3>\n",
                    "  <div>\n",
                    "    <strong>Scope: </strong>\n",
                    "    <code class=\"scope\">{scope}</code>\n",
                    "  </div>\n"
                ),
                verb = route.verb,
                rp = rp,
                scope = scope,
            ));
        }

        out.push('\n');

        // Docstring + tags (doc/api/docstring/setup.rb: `return if object.docstring.blank?`)
        if !crate::rdoc::docstring_is_blank(meth) {
            out.push_str(&htmlify_rdoc(meth.docstring.trim(), &ctx));
            out.push('\n');
            out.push_str(&self.render_method_tags(meth, &ctx)?);
        }

        out.push_str("\n</div>\n");
        Ok(out)
    }

    fn render_method_tags(&self, meth: &YardMethod, ctx: &LinkContext<'_>) -> Result<String, String> {
        let mut out = String::new();

        // 1. hint_section
        if meth.has_tag("hint") {
            for tag in meth.tags_named("hint") {
                let (style, text) = match tag.text.split_once('\n') {
                    Some((s, t)) => (s.trim(), t.trim()),
                    None => (tag.text.trim(), ""),
                };
                out.push_str(&format!(
                    "\n\n\n\n<div class=\"{style}-message\">\n  {}\n</div>\n",
                    htmlify_rdoc(text, ctx)
                ));
            }
            out.push('\n');
        }

        // 2. argument / deprecated_argument
        let arg_tags: Vec<_> = meth
            .tags
            .iter()
            .filter(|t| t.tag_name == "argument" || t.tag_name == "deprecated_argument")
            .collect();
        if !arg_tags.is_empty() {
            let mut params = Vec::with_capacity(arg_tags.len());
            for t in arg_tags {
                params.push(ArgumentView::parse(
                    &t.text,
                    "get",
                    &[],
                    t.tag_name == "deprecated_argument",
                )?);
            }
            let any_dep = params.iter().any(|p| p.deprecated);
            out.push_str(concat!(
                "<h4>Request Parameters:</h4>\n",
                "<table class=\"request-params\">\n",
                "  <thead>\n",
                "    <tr>\n",
                "      <th class=\"param-name\">Parameter</th>\n",
                "      <th class=\"param-req\"></th>\n",
                "      <th class=\"param-type\">Type</th>\n      "
            ));
            if any_dep {
                out.push_str("\n        <th class=\"param-deprecated\"></th>\n      ");
            }
            out.push_str("\n      <th class=\"param-desc\">Description</th>\n    </tr>\n  </thead>\n  <tbody>\n    ");
            for param in &params {
                let dep_cls = if param.deprecated { "deprecated" } else { "" };
                out.push_str(&format!(
                    "\n    <tr class=\"request-param {dep_cls}\">\n      <td>{}</td>\n      <td>\n        ",
                    html_escape(&param.name(false))
                ));
                if param.required() {
                    out.push_str("\n        Required\n        ");
                }
                out.push_str(&format!(
                    "\n      </td>\n      <td>{}</td>\n\n      ",
                    html_escape(&param.swagger_type())
                ));
                if any_dep {
                    out.push_str("\n        <td>\n          ");
                    if param.deprecated {
                        out.push_str(&format!(
                            "\n            <div><strong>[DEPRECATED]</strong></div>\n            <div>Effective {} (notice given {})</div>\n          ",
                            html_escape(param.effective_date.as_deref().unwrap_or("")),
                            html_escape(param.notice_date.as_deref().unwrap_or("")),
                        ));
                    }
                    out.push_str("\n        </td>\n      ");
                }
                out.push_str(&format!(
                    "\n\n      <td class=\"param-desc\">\n        {}\n        ",
                    htmlify_rdoc(&param.desc, ctx)
                ));
                let enums = param.enums();
                if !enums.is_empty() {
                    let vals = enums
                        .iter()
                        .map(|v| format!("<code class=enum>{v}</code>"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    out.push_str(&format!(
                        "\n        <p class=\"param-values\">\n          <span class=\"allowed\">Allowed values:</span> {vals}\n        </p>\n        "
                    ));
                }
                out.push_str("\n      </td>\n    </tr>\n    ");
            }
            out.push_str("\n  </tbody>\n</table>\n");
        }

        // 3. request_field (generic_tag)
        if meth.has_tag("request_field") {
            out.push_str("<h4>API response field:</h4>\n<ul class=\"request_field\">\n");
            for tag in meth.tags_named("request_field") {
                let (name, text) = match tag.text.split_once(char::is_whitespace) {
                    Some((n, t)) => (n, t),
                    None => (tag.text.as_str(), ""),
                };
                out.push_str(&format!(
                    "    <li>\n      <span class='type'></span>\n      <span class='name'>{}</span>\n",
                    html_escape(name)
                ));
                if !text.is_empty() {
                    out.push_str(&format!("        {}\n", htmlify_line(Some(text), ctx)));
                }
                out.push_str("    </li>\n");
            }
            out.push_str("</ul>\n");
        }

        // 4. response_field / deprecated_response_field
        let rf_tags: Vec<_> = meth
            .tags
            .iter()
            .filter(|t| t.tag_name == "response_field" || t.tag_name == "deprecated_response_field")
            .collect();
        if !rf_tags.is_empty() {
            out.push_str("<h4>API response field:</h4>\n<ul class=\"response_field\">\n  ");
            for t in rf_tags {
                let field = ResponseFieldView::parse(t)?;
                out.push_str(&format!(
                    "\n    <li>\n      <span class='type'></span>\n      <span class='name'>{}</span>\n\n      ",
                    html_escape(&field.name)
                ));
                if field.deprecated {
                    out.push_str(&format!(
                        "\n        <div class='response-field deprecated'>\n          <strong>[DEPRECATED] This field is deprecated, effective {} (notice given {}):</strong>\n        <div>\n      ",
                        html_escape(field.effective_date.as_deref().unwrap_or("")),
                        html_escape(field.notice_date.as_deref().unwrap_or("")),
                    ));
                }
                out.push_str("\n\n      ");
                if !field.description.trim().is_empty() {
                    out.push_str(&format!("\n        {}\n      ", htmlify_line(Some(&field.description), ctx)));
                }
                out.push_str("\n    </li>\n  ");
            }
            out.push_str("\n</ul>\n");
        }

        // 5. example_request
        if meth.has_tag("example_request") {
            out.push_str("\n  <div class=\"examples\">\n    <h4>Example Request:</h4>\n    ");
            for tag in meth.tags_named("example_request") {
                out.push_str(&format!(
                    "\n      <h4>{}</h4>\n      <pre class=\"example code prettyprint\"><code class=\"language-bash\">{}</code></pre>\n    ",
                    htmlify_line(tag.name.as_deref(), ctx),
                    html_escape(tag.text.trim_start()),
                ));
            }
            out.push_str("\n  </div>\n\n");
        } else {
            out.push('\n');
        }

        // 6. example_response
        if meth.has_tag("example_response") {
            out.push_str("\n  <div class=\"examples example_response\">\n    <h4>Example Response:</h4>\n    ");
            for tag in meth.tags_named("example_response") {
                out.push_str(&format!(
                    "\n      <h4>{}</h4>\n      <pre class=\"example code prettyprint\"><code class=\"language-js\">{}</code></pre>\n    ",
                    htmlify_line(tag.name.as_deref(), ctx),
                    html_escape(tag.text.trim_start()),
                ));
            }
            out.push_str("\n  </div>\n\n");
        } else {
            out.push('\n');
        }

        // 7. returns
        if let Some(rt) = meth.tag("returns") {
            let cleaned = rt.text.replacen("Schemas::Docs::", "", 1);
            let (obj_name, is_list) = if let Some(s) = cleaned.find('[') {
                if let Some(e) = cleaned[s + 1..].find(']') {
                    (cleaned[s + 1..s + 1 + e].trim().to_string(), true)
                } else {
                    (cleaned.trim().to_string(), false)
                }
            } else {
                (cleaned.trim().to_string(), false)
            };
            if let Some(res_name) = self.json_objects_map.get(&obj_name) {
                if is_list {
                    out.push_str("\n  Returns a list of \n\n");
                } else {
                    let art = if obj_name
                        .chars()
                        .next()
                        .is_some_and(|c| matches!(c.to_ascii_lowercase(), 'a' | 'e' | 'i' | 'o' | 'u'))
                    {
                        "an"
                    } else {
                        "a"
                    };
                    out.push_str(&format!("\n  Returns {art}\n\n"));
                }
                let plural = if is_list { "objects" } else { "object" };
                out.push_str(&format!(
                    "<a href='{res_name}.html#{obj_name}'>{obj_name}</a>\n{plural}\n"
                ));
            }
        }

        // 8. see
        if meth.has_tag("see") {
            out.push_str("\n  <p class=\"see_tag_title\"><strong>See Also:</strong></p>\n  <ul class=\"see\">\n    ");
            for tag in meth.tags_named("see") {
                let target = tag.name.as_deref().unwrap_or("");
                let title = if tag.text.is_empty() { None } else { Some(tag.text.as_str()) };
                out.push_str(&format!("\n      <li>{}</li>\n    ", linkify(target, title, ctx)));
            }
            out.push_str("\n  </ul>\n");
        }

        Ok(out)
    }

    fn render_appendixes(&self, controllers: &[&'a YardClass]) -> String {
        let mut apps: Vec<&YardAppendix> = Vec::new();
        for &c in controllers {
            for a in &c.appendixes {
                apps.push(a);
            }
        }
        if apps.is_empty() {
            return String::new();
        }
        let mut out = String::from("<div class=\"appendix\">\n  <h2>Appendixes</h2>\n\n  ");
        for a in apps {
            let ctx = self.link_ctx(Some(&a.path), Some(&a.namespace), Some("ruby"), None);
            let body = if a.docstring.is_empty() && a.tags.is_empty() {
                String::new()
            } else {
                // Appendix renders `T('docstring')` -> `text.erb` (`\n`) + `T('tags')` (`example_request` `\n` + `example_response` `\n` + `see`)
                let mut b = format!("{}\n\n\n", htmlify_rdoc(a.docstring.trim(), &ctx));
                let see_tags: Vec<_> = a.tags.iter().filter(|t| t.tag_name == "see").collect();
                if !see_tags.is_empty() {
                    b.push_str("\n  <p class=\"see_tag_title\"><strong>See Also:</strong></p>\n  <ul class=\"see\">\n    ");
                    for tag in see_tags {
                        let target = tag.name.as_deref().unwrap_or("");
                        let title = if tag.text.is_empty() {
                            None
                        } else {
                            Some(tag.text.as_str())
                        };
                        b.push_str(&format!("\n      <li>{}</li>\n    ", linkify(target, title, &ctx)));
                    }
                    b.push_str("\n  </ul>\n");
                }
                b
            };
            out.push_str(&format!(
                concat!(
                    "\n    <div class=\"appendix_entry\">\n",
                    "      <h3 id=\"{id}-appendix\">{title}</h3>\n",
                    "{body}\n",
                    "    </div>\n  "
                ),
                id = urlencode(&a.name),
                title = a.title,
                body = body,
            ));
        }
        out.push_str("\n  \n</div>");
        out
    }

    fn render_layout(
        &self,
        object_name: &str,
        page_title: &str,
        all_resources: bool,
        content: &str,
    ) -> String {
        let headers = self.render_headers(object_name, page_title);
        let sidebar = self.render_sidebar(object_name, all_resources);
        let footer = self.render_footer();
        format!(
            concat!(
                "<!DOCTYPE html>\n",
                "<html>\n",
                "  <head>\n",
                "    {headers}\n",
                "  </head>\n",
                "  <body>\n",
                "\n",
                "    <div id=\"header\">\n",
                "      <h1>\n",
                "  <a href=\"index.html\">Canvas LMS - REST API and Extensions Documentation</a>\n",
                "</h1>\n",
                "    </div>\n",
                "\n",
                "    <div id=\"sidebar\">\n",
                "      {sidebar}\n",
                "    </div>\n",
                "\n",
                "    <div id=\"content\">\n",
                "      <div class=\"alert\">\n",
                "        \u{1f680} <strong>Heads up: Our API Docs Have Moved!</strong><br>\n",
                "        We have relocated to <a href=\"https://developerdocs.instructure.com/services/canvas\" class=\"ic-link\">Instructure Developer Documentation Portal</a>. \u{1f389} Please update your bookmarks. This page will automatically redirect after <strong>July 1, 2026</strong>.\n",
                "      </div>\n",
                "      {content}\n",
                "    </div>\n",
                "\n",
                "    {footer}\n",
                "  </body>\n",
                "</html>\n",
            ),
            headers = headers,
            sidebar = sidebar,
            content = content,
            footer = footer,
        )
    }

    fn render_headers(&self, object_name: &str, page_title: &str) -> String {
        let current_filename = if object_name.ends_with(".html") {
            object_name.to_string()
        } else {
            format!("{}.html", topicize(object_name))
        };
        let redirect_url = self
            .url_mappings
            .iter()
            .find(|m| m.old_url.rsplit('/').next() == Some(current_filename.as_str()))
            .map(|m| serde_json::to_string(&m.new_url).unwrap())
            .unwrap_or_else(|| "null".to_string());

        format!(
            concat!(
                "<meta name=\"Content-Type\" content=\"text/html;charset=UTF-8\">\n",
                "<meta charset=\"UTF-8\">\n",
                "<title>{page_title}</title>\n",
                "<link rel=\"stylesheet\" href=\"css/common.css\" type=\"text/css\" media=\"screen\" charset=\"utf-8\" />\n",
                "<link rel=\"stylesheet\" href=\"css/cookie-consent.css\" type=\"text/css\" media=\"screen\" />\n",
                "<link href=\"css/prettify.css\" rel=\"stylesheet\" type=\"text/css\" media=\"screen\" />\n",
                "\n",
                "<script>\n",
                "  (function() {{\n",
                "    var redirectUrl = {redirect_url};\n",
                "\n",
                "    function isTest() {{\n",
                "      var testHosts = [\n",
                "        'canvas.cd.instructure.com',\n",
                "        'canvas.test.instructure.com'\n",
                "      ];\n",
                "      var currentHost = window.location.hostname;\n",
                "      return testHosts.indexOf(currentHost) !== -1;\n",
                "    }}\n",
                "\n",
                "    if (redirectUrl && isTest()) {{\n",
                "      // Add canonical link for SEO\n",
                "      var canonical = document.createElement('link');\n",
                "      canonical.rel = 'canonical';\n",
                "      canonical.href = redirectUrl;\n",
                "      document.head.appendChild(canonical);\n",
                "\n",
                "      // Add meta refresh as non-JavaScript fallback\n",
                "      var metaRefresh = document.createElement('meta');\n",
                "      metaRefresh.httpEquiv = 'refresh';\n",
                "      metaRefresh.content = '0; url=' + redirectUrl;\n",
                "      document.head.appendChild(metaRefresh);\n",
                "\n",
                "      // Perform redirect\n",
                "      window.location.href = redirectUrl;\n",
                "    }}\n",
                "  }})();\n",
                "</script>\n",
                "<script src=\"js/jquery.min.js\" type=\"text/javascript\"></script>\n",
                "<script src=\"js/prettify.js\" type=\"text/javascript\"></script>\n",
                "<script src=\"js/pendo.min.js\" type=\"text/javascript\"></script>\n",
                "<script src=\"js/cookie-consent.min.js\" type=\"text/javascript\"></script>\n",
                "<script type=\"text/javascript\">\n",
                "$(function() {{\n",
                "  // set up pretty-printing in static docs generated from .md files\n",
                "  $('pre.code.bash').addClass('prettyprint language-bash');\n",
                "  $('pre.code.html').addClass('prettyprint language-html');\n",
                "  $('pre.code.xml').addClass('prettyprint language-xml');\n",
                "  $('pre.code.json').addClass('prettyprint language-js');\n",
                "  $('pre.code.javascript').addClass('prettyprint language-js');\n",
                "  prettyPrint();\n",
                "}});\n",
                "</script>\n",
            ),
            page_title = page_title,
            redirect_url = redirect_url,
        )
    }

    fn render_footer(&self) -> String {
        format!(
            concat!(
                "<script type=\"text/javascript\">\n",
                "  $('h2.api_method_name').each(function(i, el) {{\n",
                "    var subtopic = $(el).data('subtopic');\n",
                "    var $a = $(el).find('a');\n",
                "    if ($.trim($a[0].innerHTML) == '')\n",
                "      return;\n",
                "    var $row = $('table#quicklinks tr').filter(function() {{ return $(this).data('subtopic') == subtopic; }});\n",
                "    if ($row.length == 0) {{\n",
                "      $row = $('<tr/>').appendTo($('table#quicklinks'));\n",
                "      $row.data('subtopic', subtopic);\n",
                "      $('<th/>').append(subtopic).appendTo($row);\n",
                "      $('<td/>').appendTo($row);\n",
                "    }}\n",
                "    var link = $('<a/>').attr('href', '#'+$(el).attr('name')).append($.trim($a[0].innerHTML));\n",
                "    $row.find('td').append(link);\n",
                "  }});\n",
                "</script>\n",
                "<div id=\"footer\">\n",
                "  &copy; Instructure, Inc. Generated on {ts}<br>\n",
                "  This documentation is generated directly from the Canvas LMS source code, available <a href=\"https://github.com/instructure/canvas-lms\">on Github</a>.\n",
                "</div>\n",
            ),
            ts = self.timestamp
        )
    }

    fn render_sidebar(&self, current_obj: &str, all_resources: bool) -> String {
        let basics: &[(&str, &str)] = &[
            ("file.graphql.html", "GraphQL"),
            ("file.changelog.html", "API Change Log"),
            ("file.object_ids.html", "SIS IDs"),
            ("file.pagination.html", "Pagination"),
            ("file.throttling.html", "Throttling"),
            ("file.compound_documents.html", "Compound Documents"),
            ("file.file_uploads.html", "File Uploads"),
            ("file.endpoint_attributes.html", "API Endpoint Attributes"),
            ("file.masquerading.html", "Masquerading"),
            ("file.permissions.html", "Permissions"),
        ];
        let oauth2: &[(&str, &str)] = &[
            ("file.oauth.html", "OAuth2 Overview"),
            ("file.oauth_endpoints.html", "OAuth2 Endpoints"),
            ("file.developer_keys.html", "Developer Keys"),
        ];
        let lti: &[(&str, &str)] = &[
            ("file.tools_intro.html", "Introduction"),
            ("file.registration.html", "Registration"),
            ("file.lti_launch_overview.html", "Launch Overview"),
            ("file.lti_dev_key_config.html", "Configuring"),
            ("file.tools_variable_substitutions.html", "Variable Substitutions"),
            ("file.content_item.html", "Deep Linking"),
            ("file.assignment_tools.html", "Grading"),
            ("file.provisioning.html", "Provisioning"),
            ("file.lti_window_post_message.html", "PostMessage"),
            ("file.pns.html", "Platform Notification Service"),
            ("file.document_processor.html", "Document Processor"),
        ];
        let placements: &[(&str, &str)] = &[
            ("file.placements_overview.html", "Placements Overview"),
            ("file.navigation_tools.html", "Navigation"),
            ("file.homework_submission_placement.html", "Homework Submission"),
            ("file.editor_button_placement.html", "Editor Button"),
            ("file.migration_selection_placement.html", "Migration Selection"),
            ("file.link_selection_placement.html", "Link Selection (Modules)"),
            ("file.assignment_selection_placement.html", "Assignment Selection"),
            ("file.collaborations_placement.html", "Collaborations"),
        ];
        let overview: &[(&str, &str)] = &[
            ("file.data_service_introduction.html", "Introduction"),
            ("file.data_service_setup.html", "Setup"),
            ("file.data_service_caliper_structure.html", "Caliper"),
            ("file.data_service_canvas_event_metadata.html", "Metadata"),
        ];

        let canvas_list: Vec<(String, String)> = self
            .ds
            .canvas
            .iter()
            .map(|c| (format!("file.data_service_canvas_{}.html", c.event_category), c.page_title.clone()))
            .collect();
        let caliper_list: Vec<(String, String)> = self
            .ds
            .caliper
            .iter()
            .map(|c| (format!("file.data_service_caliper_{}.html", c.event_category), c.page_title.clone()))
            .collect();

        let make_anchors = |items: &[(&str, &str)]| -> String {
            let mut s = String::new();
            for &(k, v) in items {
                let (cls, href) = if k == current_obj { ("current", "") } else { ("", k) };
                s.push_str(&format!("<a class=\"{cls}\" href=\"{href}\">{v}</a>"));
            }
            s
        };
        let make_anchors_owned = |items: &[(String, String)]| -> String {
            let mut s = String::new();
            for (k, v) in items {
                let (cls, href) = if k == current_obj { ("current", "") } else { ("", k.as_str()) };
                s.push_str(&format!("<a class=\"{cls}\" href=\"{href}\">{v}</a>"));
            }
            s
        };

        let basics_checked = if basics.iter().any(|(k, _)| *k == current_obj) { "checked" } else { "" };
        let oauth2_checked = if oauth2.iter().any(|(k, _)| *k == current_obj) { "checked" } else { "" };

        let mut resources_list = Vec::new();
        let mut res_loop_blanks = String::new();
        for (res, _) in self.resources {
            res_loop_blanks.push_str("\n      ");
            if res.contains("Plagiarism") {
                continue;
            }
            resources_list.push(res.as_str());
            res_loop_blanks.push_str("\n    ");
        }
        let res_checked = if current_obj == "all_resources.html" || resources_list.contains(&current_obj) {
            "checked"
        } else {
            ""
        };
        let all_res_cls = if all_resources { "current" } else { "" };
        let mut res_links = String::new();
        for (res, _) in self.resources {
            res_links.push_str("\n          ");
            if res.contains("Plagiarism") {
                continue;
            }
            let link = format!("{}.html", topicize(res));
            let cls = if res == current_obj { "current" } else { "" };
            res_links.push_str(&format!("\n          <a class=\"{cls}\" href=\"{link}\">{res}</a>\n        "));
        }

        let outcomes_checked = if current_obj == "file.outcomes_csv.html" { "checked" } else { "" };
        let outcomes_cls = if current_obj == "file.outcomes_csv.html" { "current" } else { "" };
        let outcomes_href = if current_obj == "file.outcomes_csv.html" { "" } else { "file.outcomes_csv.html" };
        let gc_checked = if current_obj == "file.group_category_csv.html" { "checked" } else { "" };
        let gc_cls = if current_obj == "file.group_category_csv.html" { "current" } else { "" };
        let gc_href = if current_obj == "file.group_category_csv.html" { "" } else { "file.group_category_csv.html" };
        let dt_cls = if current_obj == "file.differentiation_tags_csv.html" { "current" } else { "" };
        let dt_href = if current_obj == "file.differentiation_tags_csv.html" { "" } else { "file.differentiation_tags_csv.html" };
        let sis_checked = if current_obj == "file.sis_csv.html" { "checked" } else { "" };
        let sis_cls = if current_obj == "file.sis_csv.html" { "current" } else { "" };
        let sis_href = if current_obj == "file.sis_csv.html" { "" } else { "file.sis_csv.html" };

        let mut plag_list = Vec::new();
        let mut plag_loop_blanks = String::new();
        for (res, _) in self.resources {
            plag_loop_blanks.push_str("\n      ");
            if !res.contains("Plagiarism") {
                continue;
            }
            plag_list.push(res.as_str());
            plag_loop_blanks.push_str("\n    ");
        }
        let in_lti = lti.iter().any(|(k, _)| *k == current_obj);
        let in_placements = placements.iter().any(|(k, _)| *k == current_obj);
        let in_plag = current_obj == "file.plagiarism_platform.html"
            || plag_list.contains(&current_obj)
            || current_obj == "file.jwt_access_tokens.html";
        let ext_checked = if in_lti || in_placements || in_plag || current_obj == "file.xapi.html" || current_obj == "file.canvas_roles.html" {
            "checked"
        } else {
            ""
        };
        let lti_checked = if in_lti || in_placements { "checked" } else { "" };
        let placements_checked = if in_placements { "checked" } else { "" };
        let plag_checked = if in_plag { "checked" } else { "" };
        let xapi_cls = if current_obj == "file.xapi.html" { "current" } else { "" };
        let xapi_href = if current_obj == "file.xapi.html" { "" } else { "file.xapi.html" };
        let roles_cls = if current_obj == "file.canvas_roles.html" { "current" } else { "" };
        let roles_href = if current_obj == "file.canvas_roles.html" { "" } else { "file.canvas_roles.html" };
        let plag_ov_cls = if current_obj == "file.plagiarism_platform.html" { "current" } else { "" };
        let plag_ov_href = if current_obj == "file.plagiarism_platform.html" { "" } else { "file.plagiarism_platform.html" };
        let jwt_cls = if current_obj == "file.jwt_access_tokens.html" { "current" } else { "" };
        let jwt_href = if current_obj == "file.jwt_access_tokens.html" { "" } else { "file.jwt_access_tokens.html" };

        let mut plag_links = String::new();
        for (res, _) in self.resources {
            plag_links.push_str("\n            ");
            if !res.contains("Plagiarism") {
                continue;
            }
            let link = format!("{}.html", topicize(res));
            let cls = if res == current_obj { "current" } else { "" };
            plag_links.push_str(&format!("\n            <a class=\"{cls}\" href=\"{link}\">{res}</a>\n          "));
        }

        let in_overview = overview.iter().any(|(k, _)| *k == current_obj);
        let in_canvas_ev = canvas_list.iter().any(|(k, _)| k == current_obj);
        let in_caliper_ev = caliper_list.iter().any(|(k, _)| k == current_obj);
        let ds_checked = if in_overview || in_canvas_ev || in_caliper_ev { "checked" } else { "" };
        let ov_checked = if in_overview { "checked" } else { "" };
        let canvas_ev_checked = if in_canvas_ev { "checked" } else { "" };
        let caliper_ev_checked = if in_caliper_ev { "checked" } else { "" };

        let mut canvas_init_blanks = String::new();
        for _ in &canvas_list {
            canvas_init_blanks.push_str("\n      \n    ");
        }
        let mut caliper_init_blanks = String::new();
        for _ in &caliper_list {
            caliper_init_blanks.push_str("\n      \n    ");
        }

        format!(
            concat!(
                "<nav>\n",
                "\n",
                "  <div class=\"expand-all-toggle\">\n",
                "    <input id=\"toggle-input\" type=\"checkbox\" onClick=\"toggle(this)\">\n",
                "    <label for=\"toggle-input\" class=\"toggle-label\">Expand all</label>\n",
                "  </div>\n",
                "\n",
                "  <div class=\"ac-container\">\n",
                "    \n",
                "    <input name=\"header\" class=\"ac-input\" id=\"sidebar-basics\" type=\"checkbox\"\n",
                "      {basics_checked}\n",
                "    >\n",
                "    <label class=\"ac-label\" for=\"sidebar-basics\">Basics</label>\n",
                "    <div class=\"ac-text\">\n",
                "      <div class=\"ac-sub\">\n",
                "        {basics_anchors}\n",
                "      </div>\n",
                "    </div>\n",
                "  </div>\n",
                "\n",
                "  <div class=\"ac-container\">\n",
                "    \n",
                "    <input name=\"header\" class=\"ac-input\" id=\"sidebar-oauth2\" type=\"checkbox\"\n",
                "      {oauth2_checked}\n",
                "    >\n",
                "    <label class=\"ac-label\" for=\"sidebar-oauth2\">OAuth2</label>\n",
                "    <div class=\"ac-text\">\n",
                "      <div class=\"ac-sub\">\n",
                "        {oauth2_anchors}\n",
                "      </div>\n",
                "    </div>\n",
                "  </div>\n",
                "\n",
                "  <div class=\"ac-container\">\n",
                "\n",
                "    \n",
                "    {res_loop_blanks}\n",
                "\n",
                "    <input name=\"header\" class=\"ac-input\" id=\"sidebar-resources\" type=\"checkbox\"\n",
                "      {res_checked}\n",
                "    >\n",
                "    <label class=\"ac-label\" for=\"sidebar-resources\">Resources</label>\n",
                "    <div class=\"ac-text\">\n",
                "      <div class=\"ac-sub\">\n",
                "        <a href=\"all_resources.html\" class=\"{all_res_cls}\">All Resources Reference</a>\n",
                "        {res_links}\n",
                "      </div>\n",
                "    </div>\n",
                "  </div>\n",
                "\n",
                "  <div class=\"ac-container\">\n",
                "    <input name=\"header\" class=\"ac-input\" id=\"sidebar-outcomes\" type=\"checkbox\"\n",
                "      {outcomes_checked}\n",
                "    >\n",
                "    <label class=\"ac-label\" for=\"sidebar-outcomes\">Outcomes</label>\n",
                "    <div class=\"ac-text\">\n",
                "      <div class=\"ac-sub\">\n",
                "        <a href=\"{outcomes_href}\" class=\"{outcomes_cls}\">Outcomes CSV Format</a>\n",
                "      </div>\n",
                "    </div>\n",
                "  </div>\n",
                "\n",
                "  <div class=\"ac-container\">\n",
                "    <input name=\"header\" class=\"ac-input\" id=\"sidebar-groupCategories\" type=\"checkbox\"\n",
                "      {gc_checked}\n",
                "    >\n",
                "    <label class=\"ac-label\" for=\"sidebar-groupCategories\">Group Categories</label>\n",
                "    <div class=\"ac-text\">\n",
                "      <div class=\"ac-sub\">\n",
                "        <a href=\"{gc_href}\" class=\"{gc_cls}\">Group Categories CSV Format</a>\n",
                "        <a href=\"{dt_href}\" class=\"{dt_cls}\">Differentiation Tags CSV Format</a>\n",
                "      </div>\n",
                "    </div>\n",
                "  </div>\n",
                "\n",
                "  <div class=\"ac-container\">\n",
                "    <input name=\"header\" class=\"ac-input\" id=\"sidebar-sis\" type=\"checkbox\"\n",
                "      {sis_checked}\n",
                "    >\n",
                "    <label class=\"ac-label\" for=\"sidebar-sis\">SIS</label>\n",
                "    <div class=\"ac-text\">\n",
                "      <div class=\"ac-sub\">\n",
                "        <a href=\"{sis_href}\" class=\"{sis_cls}\">SIS CSV Format</a>\n",
                "      </div>\n",
                "    </div>\n",
                "  </div>\n",
                "\n",
                "  <div class=\"ac-container\">\n",
                "\n",
                "    \n",
                "\n",
                "    \n",
                "\n",
                "    \n",
                "    {plag_loop_blanks}\n",
                "\n",
                "    <input name=\"header\" class=\"ac-input\" id=\"sidebar-externalTools\" type=\"checkbox\"\n",
                "      {ext_checked}\n",
                "    >\n",
                "    <label class=\"ac-label\" for=\"sidebar-externalTools\">External Tools</label>\n",
                "\n",
                "    <div class=\"ac-text\">\n",
                "      <div class=\"ac-sub\">\n",
                "        <input name=\"header\" class=\"ac-input\" id=\"sidebar-externalTools-lti\" type=\"checkbox\"\n",
                "          {lti_checked}\n",
                "        >\n",
                "        <label class=\"ac-label level1-label\" for=\"sidebar-externalTools-lti\">LTI</label>\n",
                "        <div class=\"ac-sub-text\">\n",
                "          {lti_anchors}\n",
                "\n",
                "          <div class=\"ac-sub\">\n",
                "            <input name=\"header\" class=\"ac-input\" id=\"sidebar-externalTools-lti-placements\" type=\"checkbox\"\n",
                "              {placements_checked}\n",
                "            >\n",
                "            <label class=\"ac-label level2-label\" for=\"sidebar-externalTools-lti-placements\">Placements</label>\n",
                "            <div class=\"ac-sub-text-nested\">\n",
                "              {placements_anchors}\n",
                "            </div>\n",
                "          </div>\n",
                "\n",
                "        </div>\n",
                "      </div>\n",
                "\n",
                "      <a href=\"{xapi_href}\" class=\"{xapi_cls}\">xAPI</a>\n",
                "      <a href=\"{roles_href}\" class=\"{roles_cls}\">Canvas Roles</a>\n",
                "\n",
                "    </div>\n",
                "\n",
                "    <div class=\"ac-text\">\n",
                "      <div class=\"ac-sub\">\n",
                "        <input name=\"header\" class=\"ac-input\" id=\"sidebar-externalTools-plagiarism\" type=\"checkbox\"\n",
                "          {plag_checked}\n",
                "        >\n",
                "        <label class=\"ac-label level1-label\" for=\"sidebar-externalTools-plagiarism\">Plagiarism Detection Platform</label>\n",
                "        <div class=\"ac-sub-text\">\n",
                "          <a href=\"{plag_ov_href}\" class=\"{plag_ov_cls}\">Overview</a>\n",
                "          {plag_links}\n",
                "          <a href=\"{jwt_href}\" class=\"{jwt_cls}\">JWT Access Tokens</a>\n",
                "        </div>\n",
                "      </div>\n",
                "    </div>\n",
                "\n",
                "  </div>\n",
                "\n",
                "  <div class=\"ac-container\">\n",
                "\n",
                "    \n",
                "\n",
                "    \n",
                "    {canvas_init_blanks}\n",
                "\n",
                "    \n",
                "    {caliper_init_blanks}\n",
                "\n",
                "    <input name=\"header\" class=\"ac-input\" id=\"sidebar-dataServices\" type=\"checkbox\"\n",
                "      {ds_checked}\n",
                "    >\n",
                "    <label class=\"ac-label\" for=\"sidebar-dataServices\">Data Services</label>\n",
                "\n",
                "    <div class=\"ac-text\">\n",
                "      <div class=\"ac-sub\">\n",
                "        <input name=\"header\" class=\"ac-input\" id=\"sidebar-dataServices-liveEvents\" type=\"checkbox\"\n",
                "          {ds_checked}\n",
                "        >\n",
                "        <label class=\"ac-label level1-label\" for=\"sidebar-dataServices-liveEvents\">Live Events</label>\n",
                "\n",
                "        <div class=\"ac-sub-text\">\n",
                "          <div class=\"ac-sub\">\n",
                "            <input name=\"header\" class=\"ac-input\" id=\"sidebar-dataServices-liveEvents-overview\" type=\"checkbox\"\n",
                "              {ov_checked}\n",
                "            >\n",
                "            <label class=\"ac-label level2-label\" for=\"sidebar-dataServices-liveEvents-overview\">Overview</label>\n",
                "            <div class=\"ac-sub-text-nested\">\n",
                "              {overview_anchors}\n",
                "            </div>\n",
                "          </div>\n",
                "          <span class=\"sub-label\">Event Format</span>\n",
                "        </div>\n",
                "\n",
                "        <div class=\"ac-sub-text\">\n",
                "          <div class=\"ac-sub\">\n",
                "            <input name=\"header\" class=\"ac-input\" id=\"sidebar-dataServices-liveEvents-eventFormat-canvas\" type=\"checkbox\"\n",
                "              {canvas_ev_checked}\n",
                "            >\n",
                "            <label class=\"ac-label level2-label\" for=\"sidebar-dataServices-liveEvents-eventFormat-canvas\">Canvas</label>\n",
                "            <div class=\"ac-sub-text-nested\">\n",
                "              {canvas_anchors}\n",
                "            </div>\n",
                "          </div>\n",
                "        </div>\n",
                "\n",
                "        <div class=\"ac-sub-text\">\n",
                "          <div class=\"ac-sub\">\n",
                "            <input name=\"header\" class=\"ac-input\" id=\"sidebar-dataServices-liveEvents-eventFormat-caliper\" type=\"checkbox\"\n",
                "              {caliper_ev_checked}\n",
                "            >\n",
                "            <label class=\"ac-label level2-label\" for=\"sidebar-dataServices-liveEvents-eventFormat-caliper\">Caliper IMS 1.1</label>\n",
                "            <div class=\"ac-sub-text-nested\">\n",
                "              {caliper_anchors}\n",
                "            </div>\n",
                "          </div>\n",
                "        </div>\n",
                "      </div>\n",
                "\n",
                "    </div>\n",
                "\n",
                "  </div>\n",
                "\n",
                "  <div class=\"sidebar-trailing-background\"></div>\n",
                "\n",
                "  <script>\n",
                "    function toggle(source) {{\n",
                "      let expandText = document.querySelector('label[for=\"toggle-input\"]')\n",
                "      let isChecked = document.querySelector('input[id=\"toggle-input\"]').checked\n",
                "      let checkboxes = document.querySelectorAll('input[name=\"header\"]');\n",
                "      checkboxes.forEach(checkbox => {{\n",
                "        if (checkbox !== source) {{\n",
                "          checkbox.checked = source.checked\n",
                "        }}\n",
                "      }});\n",
                "      expandText.innerHTML = isChecked ? 'Collapse all' : 'Expand all'\n",
                "    }}\n",
                "  </script>\n",
                "\n",
                "</nav>\n",
            ),
            basics_checked = basics_checked,
            basics_anchors = make_anchors(basics),
            oauth2_checked = oauth2_checked,
            oauth2_anchors = make_anchors(oauth2),
            res_loop_blanks = res_loop_blanks,
            res_checked = res_checked,
            all_res_cls = all_res_cls,
            res_links = res_links,
            outcomes_checked = outcomes_checked,
            outcomes_cls = outcomes_cls,
            outcomes_href = outcomes_href,
            gc_checked = gc_checked,
            gc_cls = gc_cls,
            gc_href = gc_href,
            dt_cls = dt_cls,
            dt_href = dt_href,
            sis_checked = sis_checked,
            sis_cls = sis_cls,
            sis_href = sis_href,
            plag_loop_blanks = plag_loop_blanks,
            ext_checked = ext_checked,
            lti_checked = lti_checked,
            lti_anchors = make_anchors(lti),
            placements_checked = placements_checked,
            placements_anchors = make_anchors(placements),
            xapi_cls = xapi_cls,
            xapi_href = xapi_href,
            roles_cls = roles_cls,
            roles_href = roles_href,
            plag_checked = plag_checked,
            plag_ov_cls = plag_ov_cls,
            plag_ov_href = plag_ov_href,
            plag_links = plag_links,
            jwt_cls = jwt_cls,
            jwt_href = jwt_href,
            canvas_init_blanks = canvas_init_blanks,
            caliper_init_blanks = caliper_init_blanks,
            ds_checked = ds_checked,
            ov_checked = ov_checked,
            overview_anchors = make_anchors(overview),
            canvas_ev_checked = canvas_ev_checked,
            canvas_anchors = make_anchors_owned(&canvas_list),
            caliper_ev_checked = caliper_ev_checked,
            caliper_anchors = make_anchors_owned(&caliper_list),
        )
    }
}
