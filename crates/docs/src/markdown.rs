use crate::data_services::DataServicesData;
use crate::html::{
    build_json_objects_map, collect_doc_markdown_files, copy_dir_recursive, render_properties,
    validate_swagger_model,
};
use crate::permissions::PermissionsData;
use crate::rdoc::{htmlify_rdoc, linkify, urlencode, LinkContext, LinkMode};
use crate::routes::RouteTable;
use crate::swagger::{
    parse_lenient_json, ArgumentView, DeprecatedMethodView, ResponseFieldView,
};
use crate::url_mappings::render_toc;
use crate::util::{camelize, topicize, underscore};
use crate::yard::{YardAppendix, YardClass, YardMethod, YardRegistry};
use indexmap::IndexMap;
use regex::Regex;
use serde_json::Value;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

pub struct MarkdownGenOptions<'a> {
    pub repo_root: &'a Path,
    pub output_dir: &'a Path,
    pub scope_mapper_root: &'a Path,
    pub show_internal: bool,
}

pub fn generate_markdown_docs(
    opts: &MarkdownGenOptions<'_>,
    reg: &YardRegistry,
    route_table: &RouteTable,
    ds: &DataServicesData,
    perms: &PermissionsData,
    lib_schemas: &IndexMap<String, Value>,
) -> Result<(), String> {
    fs::create_dir_all(opts.output_dir).map_err(|e| e.to_string())?;
    let api_classes = reg.api_classes(opts.show_internal);
    let resources = crate::group_resources(&api_classes);

    // 1. Dynamic markdown pages + scope mapper
    ds.write_markdown_pages(opts.scope_mapper_root)?;
    perms.write_markdown_pages(opts.scope_mapper_root, "md")?;
    crate::scope_mapper::generate_scope_mapper(opts.scope_mapper_root, &resources)?;

    // 2. JSON objects map
    let (json_objects_map, json_objects) = build_json_objects_map(&resources, lib_schemas);

    // 3. Assets (doc/images -> images, doc/examples -> examples)
    copy_dir_recursive(&opts.repo_root.join("doc/images"), &opts.output_dir.join("images"))?;
    copy_dir_recursive(
        &opts.repo_root.join("doc/examples"),
        &opts.output_dir.join("examples"),
    )?;

    let env = MdRenderEnv {
        repo_root: opts.repo_root,
        resources: &resources,
        appendix_by_key: &reg.appendix_by_key,
        route_table,
        json_objects_map: &json_objects_map,
        json_objects: &json_objects,
        show_internal: opts.show_internal,
    };

    // 4. README.md
    let readme = env.render_diskfile_page(&opts.repo_root.join("doc/api/README.md"))?;
    fs::write(opts.output_dir.join("README.md"), post_process_md(&readme))
        .map_err(|e| e.to_string())?;

    // 5. Markdown pages (`file.<name>.md`)
    let md_files = collect_doc_markdown_files(opts.repo_root, opts.scope_mapper_root);
    for file in md_files {
        let fname = file.file_name().unwrap().to_string_lossy();
        let out_name = format!("file.{fname}");
        let rendered = env.render_diskfile_page(&file)?;
        fs::write(opts.output_dir.join(out_name), post_process_md(&rendered))
            .map_err(|e| e.to_string())?;
    }

    // 6. all_resources.md
    let all_md = env.render_all_resources_page()?;
    fs::write(
        opts.output_dir.join("all_resources.md"),
        post_process_md(&all_md),
    )
    .map_err(|e| e.to_string())?;

    // 7. Per-resource pages
    for (resource, controllers) in &resources {
        let md = env.render_resource_page(resource, controllers)?;
        let out_name = format!("{}.md", topicize(resource));
        fs::write(opts.output_dir.join(out_name), post_process_md(&md))
            .map_err(|e| e.to_string())?;
    }

    // 8. toc.md
    let toc = render_toc(&resources, ds, perms);
    fs::write(opts.output_dir.join("toc.md"), post_process_md(&toc))
        .map_err(|e| e.to_string())?;

    // Also post-process any `.md` files copied into `examples/` (mirrors `Dir.glob("#{output_path}/**/*.md")`)
    post_process_md_tree(&opts.output_dir.join("examples"))?;

    Ok(())
}

fn post_process_md_tree(dir: &Path) -> Result<(), String> {
    if !dir.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())?.flatten() {
        let p = entry.path();
        if p.is_dir() {
            post_process_md_tree(&p)?;
        } else if p.is_file() && p.extension().is_some_and(|e| e == "md") {
            let content = fs::read_to_string(&p).map_err(|e| e.to_string())?;
            fs::write(&p, post_process_md(&content)).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn hint(style: &str, text: &str) -> String {
    format!("{{% hint style=\"{style}\" %}}\n{text}\n{{% endhint %}}")
}

fn trim_and_br(s: &str) -> String {
    static NL: OnceLock<Regex> = OnceLock::new();
    let re = NL.get_or_init(|| Regex::new(r"\n+").unwrap());
    re.replace_all(s.trim(), "<br>").into_owned()
}

/// Mirrors `transform_html_links`, `transform_warning_divs`, `transform_dls` in
/// `doc/api/fulldoc/markdown/setup.rb`.
pub fn post_process_md(content: &str) -> String {
    let s = transform_html_links(content);
    let s = transform_warning_divs(&s);
    transform_dls(&s)
}

fn transform_html_links(content: &str) -> String {
    static HTML_A: OnceLock<Regex> = OnceLock::new();
    static MD_LINK: OnceLock<Regex> = OnceLock::new();
    let html_re =
        HTML_A.get_or_init(|| Regex::new(r#"<a\s*href="([^"]+\.html(?:#[^"]*)?)"[^>]*>"#).unwrap());
    let md_re =
        MD_LINK.get_or_init(|| Regex::new(r"\[([^\]]+)\]\(([^)]+\.html(?:#[^)]+)?)\)").unwrap());

    let step1 = html_re
        .replace_all(content, |caps: &regex::Captures<'_>| {
            let full = caps.get(0).unwrap().as_str();
            let url = caps.get(1).unwrap().as_str();
            if url.starts_with("http") || url.starts_with("https") {
                full.to_string()
            } else {
                full.replace(".html", ".md")
            }
        })
        .into_owned();

    md_re
        .replace_all(&step1, |caps: &regex::Captures<'_>| {
            let text = caps.get(1).unwrap().as_str();
            let url = caps.get(2).unwrap().as_str();
            let new_url = if url.starts_with("http") || url.starts_with("https") {
                url.to_string()
            } else {
                url.replace(".html", ".md")
            };
            format!("[{text}]({new_url})")
        })
        .into_owned()
}

fn transform_warning_divs(content: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r#"(?s)<div class="warning-message">(.*?)</div>"#).unwrap());
    re.replace_all(content, |caps: &regex::Captures<'_>| {
        let inner = caps.get(1).unwrap().as_str().trim();
        hint("warning", inner)
    })
    .into_owned()
}

fn transform_dls(content: &str) -> String {
    static DL_RE: OnceLock<Regex> = OnceLock::new();
    static TAG_RE: OnceLock<Regex> = OnceLock::new();
    let dl_re = DL_RE.get_or_init(|| Regex::new(r"(?s)<dl\b[^>]*>(.*?)</dl>").unwrap());
    let tag_re = TAG_RE.get_or_init(|| Regex::new(r"(?s)<[^>]+>").unwrap());

    dl_re
        .replace_all(content, |caps: &regex::Captures<'_>| {
            let full = caps.get(0).unwrap().as_str();
            // Mirror Nokogiri: `doc.css("dl").each { |dl| dl.css("dt").each { |dt| dd = dt.at_xpath("following-sibling::dd") ... } }`
            let mut out = String::from("<ul>");
            emit_dl_dts(full, &tag_re, &mut out);
            out.push_str("</ul>");
            out
        })
        .into_owned()
}

fn emit_dl_dts(dl_fragment: &str, tag_re: &Regex, out: &mut String) {
    // Parse flat list of <dl>, </dl>, <dt>, </dt>, <dd>, </dd> inside `dl_fragment`
    // and replicate Nokogiri's `doc.css("dl").each { |dl| dl.css("dt").each { ... } }`.
    // Note: in `content.gsub(/<dl...>(.*?)<\/dl>/m)` with a nested `<dl>`, the non-greedy regex
    // captures the outer `<dl>...` up to the INNER `</dl>`, so Nokogiri auto-closes the outer `<dl>`
    // and sees TWO `<dl>` nodes (outer containing inner), so `dl.css("dt")` on outer visits both outer
    // AND inner `<dt>`s, and then `dl.css("dt")` on inner visits the inner `<dt>`s a second time!
    #[derive(Clone)]
    enum Ev<'a> {
        DlOpen,
        DlClose,
        Dt(&'a str, usize),
        Dd(&'a str, usize),
    }
    let mut events: Vec<Ev<'_>> = Vec::new();
    let bytes = dl_fragment.as_bytes();
    let n = bytes.len();
    let mut i = 0;
    let mut depth = 0usize;
    let mut dt_start: Option<(usize, usize)> = None;
    let mut dd_start: Option<(usize, usize)> = None;

    while i < n {
        if bytes[i] == b'<' {
            let rest = &dl_fragment[i..];
            if let Some(gt) = rest.find('>') {
                let tag_str = &rest[..=gt];
                let lower = tag_str.to_ascii_lowercase();
                if lower.starts_with("<dl") && (lower.len() == 4 || lower.as_bytes()[3].is_ascii_whitespace()) {
                    depth += 1;
                    events.push(Ev::DlOpen);
                    i += gt + 1;
                    continue;
                } else if lower == "</dl>" {
                    events.push(Ev::DlClose);
                    depth = depth.saturating_sub(1);
                    i += gt + 1;
                    continue;
                } else if (lower == "<dt>" || lower.starts_with("<dt ")) && dt_start.is_none() {
                    dt_start = Some((i + gt + 1, depth));
                    i += gt + 1;
                    continue;
                } else if lower == "</dt>" {
                    if let Some((s, d)) = dt_start.take() {
                        events.push(Ev::Dt(&dl_fragment[s..i], d));
                    }
                    i += gt + 1;
                    continue;
                } else if (lower == "<dd>" || lower.starts_with("<dd ")) && dd_start.is_none() {
                    dd_start = Some((i + gt + 1, depth));
                    i += gt + 1;
                    continue;
                } else if lower == "</dd>" {
                    if let Some((s, d)) = dd_start.take() {
                        events.push(Ev::Dd(&dl_fragment[s..i], d));
                    }
                    i += gt + 1;
                    continue;
                }
            }
        }
        i += 1;
    }
    // Auto-close unclosed <dd> (when non-greedy regex stopped at inner </dl> before outer </dd>)
    if let Some((s, d)) = dd_start.take() {
        events.push(Ev::Dd(&dl_fragment[s..], d));
    }

    // Now for each <dl> open event, visit all <dt> inside it (including nested) and find its following-sibling <dd> at the same depth.
    // Wait: inside an auto-closed outer <dd>, inner <dt>/<dd> were not recorded during dd_start!
    // Re-scan if there are nested <dl>s inside `dl_fragment`:
    let dl_opens: Vec<usize> = dl_fragment
        .match_indices("<dl")
        .map(|(idx, _)| idx)
        .collect();
    if dl_opens.len() <= 1 {
        for (idx, ev) in events.iter().enumerate() {
            if let Ev::Dt(dt_html, d) = ev {
                if let Some(Ev::Dd(dd_html, _)) = events[idx + 1..]
                    .iter()
                    .find(|e| matches!(e, Ev::Dd(_, ed) if ed == d))
                {
                    let dt_text = strip_html_text(tag_re, dt_html);
                    let dd_text = strip_html_text(tag_re, dd_html);
                    out.push_str(&format!("<li>{dt_text}<p>{dd_text}</p></li>"));
                }
            }
        }
    } else {
        // Nested `<dl>` inside `<dd>`: replicate Nokogiri's `doc.css("dl").each { |dl| dl.css("dt").each ... }`
        for &open_pos in &dl_opens {
            let sub = &dl_fragment[open_pos..];
            // Find every `<dt>...</dt>` inside `sub` and pair with its following-sibling `<dd>...</dd>` (or unclosed `<dd>...` to end)
            let mut pos = 0;
            while let Some(dt_rel) = sub[pos..].find("<dt") {
                let dt_open = pos + dt_rel;
                let Some(gt) = sub[dt_open..].find('>') else { break };
                let dt_content_start = dt_open + gt + 1;
                let Some(dt_close_rel) = sub[dt_content_start..].find("</dt>") else { break };
                let dt_html = &sub[dt_content_start..dt_content_start + dt_close_rel];
                let after_dt = dt_content_start + dt_close_rel + 5;
                if let Some(dd_rel) = sub[after_dt..].find("<dd") {
                    let dd_open = after_dt + dd_rel;
                    if let Some(dgt) = sub[dd_open..].find('>') {
                        let dd_start_pos = dd_open + dgt + 1;
                        // Find matching </dd> respecting nested <dd> depth, or end of `sub` if auto-closed
                        let dd_end = find_matching_close(&sub[dd_start_pos..], "<dd", "</dd>")
                            .map_or(sub.len(), |r| dd_start_pos + r);
                        let dt_text = strip_html_text(tag_re, dt_html);
                        let dd_text = strip_html_text(tag_re, &sub[dd_start_pos..dd_end]);
                        out.push_str(&format!("<li>{dt_text}<p>{dd_text}</p></li>"));
                    }
                }
                pos = after_dt;
            }
        }
    }
}

fn find_matching_close(s: &str, open_tag: &str, close_tag: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let ob = open_tag.as_bytes();
    let cb = close_tag.as_bytes();
    let mut depth = 1usize;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].starts_with(ob) {
            let next = bytes.get(i + ob.len()).copied();
            if matches!(next, Some(b'>' | b' ')) {
                depth += 1;
                i += ob.len();
                continue;
            }
        } else if bytes[i..].starts_with(cb) {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
            i += cb.len();
            continue;
        }
        i += 1;
    }
    None
}

fn strip_html_text(tag_re: &Regex, html: &str) -> String {
    let stripped = tag_re.replace_all(html, "");
    crate::util::html_unescape(&stripped).trim().to_string()
}

struct MdRenderEnv<'a> {
    repo_root: &'a Path,
    resources: &'a [(String, Vec<&'a YardClass>)],
    appendix_by_key: &'a IndexMap<String, YardAppendix>,
    route_table: &'a RouteTable,
    json_objects_map: &'a IndexMap<String, String>,
    json_objects: &'a IndexMap<String, Vec<(String, String)>>,
    show_internal: bool,
}

impl<'a> MdRenderEnv<'a> {
    fn link_ctx(&self, obj_path: Option<&'a str>, ns_path: Option<&'a str>, source_type: Option<&'a str>) -> LinkContext<'a> {
        LinkContext {
            repo_root: self.repo_root,
            resources: self.resources,
            appendix_by_key: self.appendix_by_key,
            mode: LinkMode::Markdown,
            object_path: obj_path,
            namespace_path: ns_path,
            source_type,
            highlight: true,
            string_object: None,
        }
    }

    fn wrap_layout(&self, body: &str) -> String {
        format!(
            concat!(
                "{{% hint style=\"warning\" %}}\n",
                "**Welcome to Our New API Docs!**\n",
                "This is the new home for all things API (previously at [Canvas LMS REST API Documentation](https://api.instructure.com)).\n",
                "{{% endhint %}}\n",
                "\n",
                "{body}\n",
                "\n",
                "\n",
                "---\n",
                "\n",
                "This documentation is generated directly from the Canvas LMS source code, available <a href=\"https://github.com/instructure/canvas-lms\">on Github</a>.\n",
            ),
            body = body
        )
    }

    fn render_diskfile_page(&self, file_path: &Path) -> Result<String, String> {
        let contents = fs::read_to_string(file_path).map_err(|e| e.to_string())?;
        Ok(self.wrap_layout(&contents))
    }

    fn render_all_resources_page(&self) -> Result<String, String> {
        let all_ctrls: Vec<&YardClass> = self
            .resources
            .iter()
            .flat_map(|(_, cs)| cs.iter().copied())
            .collect();
        let meths = self.render_method_details_list(&all_ctrls)?;
        let body = format!("\n# All API Resources\n\n\n\n\n\n{meths}");
        Ok(self.wrap_layout(&body))
    }

    fn render_resource_page(&self, resource: &str, controllers: &[&YardClass]) -> Result<String, String> {
        let beta = controllers.iter().any(|c| c.has_tag("beta"));
        let internal = controllers.iter().any(|c| c.has_tag("internal"));
        let topic_doc = self.render_topic_doc(resource, controllers)?;
        let meths = self.render_method_details_list(controllers)?;
        let appendix = self.render_appendixes(controllers);

        let mut body = format!("\n# {resource} API\n\n\n");
        if beta {
            body.push_str(&format!(
                "\n{}\n",
                hint("warning", "BETA: This API resource is not finalized, and there could be breaking changes before its final release.")
            ));
        }
        body.push('\n');
        if internal && self.show_internal {
            body.push_str(&format!(
                "\n{}\n",
                hint("warning", "INTERNAL: This API resource is marked as 'internal use only' and is not included in the production version of these docs.")
            ));
        }
        body.push_str(&format!("\n{topic_doc}{meths}\n{appendix}"));
        Ok(self.wrap_layout(&body))
    }

    fn render_topic_doc(&self, resource: &str, controllers: &[&YardClass]) -> Result<String, String> {
        let docstring = controllers
            .iter()
            .map(|c| c.docstring.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        let mut out = format!("{}\n\n", docstring.trim());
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
                let code_body = props.as_deref().unwrap_or(unparsed_json);
                let lower_name = name.to_lowercase();
                out.push_str(&format!(
                    "\n\n\n\n#### {article} {name} object looks like:<a name=\"{lower_name}\"></a>\n\n```js\n{code_body}\n```\n\n  "
                ));
                if json.get("deprecated").and_then(|v| v.as_bool()).unwrap_or(false) {
                    validate_swagger_model(&json)?;
                    let eff = json["deprecation_effective"].as_str().unwrap_or("");
                    let notice = json["deprecation_notice"].as_str().unwrap_or("");
                    let desc = json["deprecation_description"].as_str().unwrap_or("");
                    out.push_str(&format!(
                        "\n    \n{}\n    {desc}\n  ",
                        hint(
                            "danger",
                            &format!("[DEPRECATED] The {name} model is deprecated, effective {eff} (notice given {notice}):")
                        )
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
        let mut out = String::new();
        for (ctrl, meth) in meths {
            out.push_str("\n  ");
            out.push_str(&self.render_method_detail(ctrl, meth)?);
            out.push('\n');
        }
        out.push('\n');
        Ok(out)
    }

    fn render_method_detail(&self, ctrl: &'a YardClass, meth: &'a YardMethod) -> Result<String, String> {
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
        let ctx = self.link_ctx(Some(&meth.path), Some(&ctrl.path), Some("ruby"));
        let api_title = meth.tag("API").map(|t| t.text.as_str()).unwrap_or("");

        let mut out = format!("## [{api_title}](#{method_link})<a name='{method_link}'></a>\n\n");
        if let Some(cp) = ctrl_path {
            let cam = camelize(&first_route.controller);
            out.push_str(&format!(
                "\n[{cam}Controller#{}](https://github.com/instructure/canvas-lms/blob/master/{cp})\n",
                first_route.action
            ));
        }
        out.push_str("\n\n");
        if let Some(dm) = dep_method {
            out.push_str(&format!(
                "\n{}\n{}\n",
                hint(
                    "danger",
                    &format!("[DEPRECATED] This method is deprecated, effective {} (notice given {}):", dm.effective_date, dm.notice_date)
                ),
                htmlify_rdoc(&dm.description, &ctx)
            ));
        }
        out.push_str("\n\n");
        if beta {
            out.push_str(&format!(
                "\n{}\n",
                hint("warning", "BETA: This API endpoint is not finalized, and there could be breaking changes before its final release.")
            ));
        }
        out.push_str("\n\n");
        if internal && self.show_internal {
            out.push_str(&format!(
                "\n{}\n",
                hint("warning", "INTERNAL: This API endpoint is marked as 'internal use only' and is not included in the production version of these docs.")
            ));
        }
        out.push_str("\n\n");

        for route in &routes {
            let rp = route.path_spec.replacen("(.:format)", "", 1);
            if rp.ends_with(".json") {
                continue;
            }
            let scope = route.scope_from_route();
            out.push_str(&format!(
                "\n  \n#### `{} {rp}`\n**Scope:** `{scope}`\n",
                route.verb
            ));
        }

        out.push('\n');

        if !crate::rdoc::docstring_is_blank(meth) {
            out.push_str(&htmlify_rdoc(meth.docstring.trim(), &ctx));
            out.push('\n');
            out.push_str(&self.render_method_tags(meth, &ctx)?);
        }
        out.push('\n');
        Ok(out)
    }

    fn render_method_tags(&self, meth: &YardMethod, ctx: &LinkContext<'_>) -> Result<String, String> {
        let mut out = String::new();

        // 1. hint
        if meth.has_tag("hint") {
            for tag in meth.tags_named("hint") {
                let (style, text) = match tag.text.split_once('\n') {
                    Some((s, t)) => (s.trim(), t.trim()),
                    None => (tag.text.trim(), ""),
                };
                out.push_str(&format!("\n\n\n\n{}\n\n", hint(style, text)));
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
            out.push_str("#### Request Parameters:\n\n| Parameter | Type | Description |\n|-----------|------|-------------|\n");
            for t in arg_tags {
                let param = ArgumentView::parse(
                    &t.text,
                    "get",
                    &[],
                    t.tag_name == "deprecated_argument",
                )?;
                let req = if param.required() { "Required" } else { "" };
                let dep = if param.deprecated {
                    format!(
                        " **[DEPRECATED]** Effective {} (notice given {}) ",
                        param.effective_date.as_deref().unwrap_or(""),
                        param.notice_date.as_deref().unwrap_or(""),
                    )
                } else {
                    String::new()
                };
                let desc = trim_and_br(&htmlify_rdoc(&param.desc, ctx));
                let enums = param.enums();
                let enum_str = if enums.is_empty() {
                    String::new()
                } else {
                    format!(
                        " Allowed values: {} ",
                        enums
                            .iter()
                            .map(|v| format!("`{v}`"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                };
                out.push_str(&format!(
                    "| ```{}``` | {req} ```{}``` | {dep} {desc} {enum_str} |\n",
                    param.name(false),
                    param.swagger_type(),
                ));
            }
            out.push('\n');
        }

        // 3. response_field
        let rf_tags: Vec<_> = meth
            .tags
            .iter()
            .filter(|t| t.tag_name == "response_field" || t.tag_name == "deprecated_response_field")
            .collect();
        if !rf_tags.is_empty() {
            out.push_str("#### API response field:\n\n");
            for t in rf_tags {
                let field = ResponseFieldView::parse(t)?;
                out.push_str(&format!("\n-  {}\n", field.name));
                if field.deprecated {
                    out.push_str(&format!(
                        "\n{}\n",
                        hint(
                            "danger",
                            &format!(
                                "[DEPRECATED] This field is deprecated, effective {} (notice given {}):",
                                field.effective_date.as_deref().unwrap_or(""),
                                field.notice_date.as_deref().unwrap_or("")
                            )
                        )
                    ));
                }
                out.push('\n');
                if !field.description.trim().is_empty() {
                    out.push_str(&format!("\n  {}\n", htmlify_rdoc(&field.description, ctx)));
                }
                out.push('\n');
            }
            out.push('\n');
        }

        // 4. example_request
        if meth.has_tag("example_request") {
            out.push_str("\n#### Example Request:\n    ");
            for tag in meth.tags_named("example_request") {
                out.push('\n');
                if let Some(ref nm) = tag.name {
                    if !nm.trim().is_empty() {
                        out.push_str(&format!("#### {} ", htmlify_rdoc(nm, ctx)));
                    }
                }
                out.push_str(&format!("\n```bash\n{}\n```\n    ", tag.text.trim_start()));
            }
            out.push_str("\n\n");
        } else {
            out.push('\n');
        }

        // 5. example_response
        if meth.has_tag("example_response") {
            out.push_str("\n#### Example Response:\n    ");
            for tag in meth.tags_named("example_response") {
                out.push('\n');
                if let Some(ref nm) = tag.name {
                    if !nm.trim().is_empty() {
                        out.push_str(&format!("#### {} ", htmlify_rdoc(nm, ctx)));
                    }
                }
                out.push_str(&format!("\n```js\n{}\n```\n    ", tag.text.trim_start()));
            }
            out.push('\n');
        }

        // 6. returns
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
                    out.push_str("\nReturns a list of\n");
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
                    out.push_str(&format!("\nReturns {art}\n"));
                }
                let plural = if is_list { "objects" } else { "object" };
                let lower = obj_name.to_lowercase();
                out.push_str(&format!(" [{obj_name}]({res_name}.md#{lower}) {plural}.\n"));
            }
        }

        // 7. see
        if meth.has_tag("see") {
            out.push_str("\n\n**See Also:**\n\n");
            for tag in meth.tags_named("see") {
                let target = tag.name.as_deref().unwrap_or("");
                let title = if tag.text.is_empty() { None } else { Some(tag.text.as_str()) };
                out.push_str(&format!("\n- {}\n", linkify(target, title, ctx)));
            }
            out.push_str("\n\n");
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
        let mut out = String::from("## Appendixes\n\n");
        for a in apps {
            let ctx = self.link_ctx(Some(&a.path), Some(&a.namespace), Some("ruby"));
            let body = if a.docstring.is_empty() && a.tags.is_empty() {
                String::new()
            } else {
                let mut b = format!("{}\n\n", htmlify_rdoc(a.docstring.trim(), &ctx));
                let see_tags: Vec<_> = a.tags.iter().filter(|t| t.tag_name == "see").collect();
                if !see_tags.is_empty() {
                    b.push_str("\n\n**See Also:**\n\n");
                    for tag in see_tags {
                        let target = tag.name.as_deref().unwrap_or("");
                        let title = if tag.text.is_empty() {
                            None
                        } else {
                            Some(tag.text.as_str())
                        };
                        b.push_str(&format!("\n- {}\n", linkify(target, title, &ctx)));
                    }
                    b.push_str("\n\n");
                }
                b
            };
            out.push_str(&format!(
                "\n<h3 id=\"{}-appendix\">{}</h3>\n{body}\n",
                urlencode(&a.name),
                a.title
            ));
        }
        out.push('\n');
        out
    }
}
