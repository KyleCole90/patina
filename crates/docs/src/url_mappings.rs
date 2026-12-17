use crate::data_services::{ruby_pretty_json, DataServicesData};
use crate::permissions::PermissionsData;
use crate::util::topicize;
use crate::yard::YardClass;
use indexmap::IndexSet;
use regex::Regex;
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

const OLD_BASE_URL: &str = "https://canvas.cd.instructure.com/doc/api";
const NEW_BASE_URL: &str = "https://developerdocs.instructure.com/services/canvas";

/// Renders `doc/api/fulldoc/markdown/sidebar/sidebar.md.erb` identically to ERB.
pub fn render_toc(
    resources: &[(String, Vec<&YardClass>)],
    data_services: &DataServicesData,
    permissions: &PermissionsData,
) -> String {
    let mut out = String::from(concat!(
        "* [Canvas LMS](README.md)\n",
        "  * Basics\n",
        "    * [GraphQL](file.graphql.md)\n",
        "    * [API Change Log](file.changelog.md)\n",
        "    * [SIS IDs](file.object_ids.md)\n",
        "    * [Pagination](file.pagination.md)\n",
        "    * [Throttling](file.throttling.md)\n",
        "    * [Compound Documents](file.compound_documents.md)\n",
        "    * [File Uploads](file.file_uploads.md)\n",
        "    * [API Endpoint Attributes](file.endpoint_attributes.md)\n",
        "    * [Masquerading](file.masquerading.md)\n",
        "  * OAuth2\n",
        "    * [OAuth2 Overview](file.oauth.md)\n",
        "    * [OAuth2 Endpoints](file.oauth_endpoints.md)\n",
        "    * [Developer Keys](file.developer_keys.md)\n",
        "  * Resources\n    ",
    ));

    for (resource, _) in resources {
        if resource.contains("Plagiarism") {
            continue;
        }
        let link = format!("{}.md", topicize(resource));
        out.push_str(&format!("\n    * [{resource}]({link})\n    "));
    }

    out.push_str(concat!(
        "\n",
        "  * Outcomes\n",
        "    * [Outcomes CSV Format](file.outcomes_csv.md)\n",
        "  * Group Categories\n",
        "    * [Group Categories CSV Format](file.group_category_csv.md)\n",
        "    * [Differentiation Tags CSV Format](file.differentiation_tags_csv.md)\n",
        "  * SIS\n",
        "    * [SIS CSV Format](file.sis_csv.md)\n",
        "  * External Tools\n",
        "    * LTI\n",
        "      * [Introduction](file.tools_intro.md)\n",
        "      * [Registration](file.registration.md)\n",
        "      * [Launch Overview](file.lti_launch_overview.md)\n",
        "      * [Configuring](file.lti_dev_key_config.md)\n",
        "      * [Variable Substitutions](file.tools_variable_substitutions.md)\n",
        "      * [Deep Linking](file.content_item.md)\n",
        "      * [Grading](file.assignment_tools.md)\n",
        "      * [Provisioning](file.provisioning.md)\n",
        "      * [PostMessage](file.lti_window_post_message.md)\n",
        "      * [Platform Notification Service](file.pns.md)\n",
        "      * [Document Processor](file.document_processor.md)\n",
        "      * [Legacy 1.1 Configuration](file.tools_xml.md)\n",
        "      * Placements\n",
        "        * [Placements Overview](file.placements_overview.md)\n",
        "        * [Navigation](file.navigation_tools.md)\n",
        "        * [Homework Submission](file.homework_submission_placement.md)\n",
        "        * [Editor Button](file.editor_button_placement.md)\n",
        "        * [Migration Selection](file.migration_selection_placement.md)\n",
        "        * [Link Selection (Modules)](file.link_selection_placement.md)\n",
        "        * [Assignment Selection](file.assignment_selection_placement.md)\n",
        "        * [Collaborations](file.collaborations_placement.md)\n",
        "    * [xAPI](file.xapi.md)\n",
        "    * [Canvas Roles](file.canvas_roles.md)\n",
        "    * Plagiarism Detection Platform\n      \n      ",
    ));

    let mut plagiarism_list = Vec::new();
    for (resource, _) in resources {
        out.push_str("\n        ");
        if !resource.contains("Plagiarism") {
            continue;
        }
        plagiarism_list.push(resource.as_str());
        out.push_str("\n      ");
    }
    out.push_str("\n      * [Overview](file.plagiarism_platform.md)\n      ");
    for resource in &plagiarism_list {
        let link = format!("{}.md", topicize(resource));
        out.push_str(&format!("\n      \n      * [{resource}]({link})\n      "));
    }
    out.push_str(concat!(
        "\n",
        "      * [JWT Access Tokens](file.jwt_access_tokens.md)\n",
        "  * Data Services\n",
        "    * Live Events\n",
        "      * Overview\n",
        "        * [Introduction](file.data_service_introduction.md)\n",
        "        * [Setup](file.data_service_setup.md)\n",
        "        * [Caliper](file.data_service_caliper_structure.md)\n",
        "        * [Metadata](file.data_service_canvas_event_metadata.md)\n",
        "      * Event Format\n",
        "        * Canvas\n          ",
    ));
    for content in &data_services.canvas {
        out.push_str(&format!(
            "\n          * [{}](file.data_service_canvas_{}.md)\n          ",
            content.page_title, content.event_category
        ));
    }
    out.push_str("\n        * Caliper IMS 1.1\n          ");
    for content in &data_services.caliper {
        out.push_str(&format!(
            "\n          * [{}](file.data_service_caliper_{}.md)\n          ",
            content.page_title, content.event_category
        ));
    }
    out.push_str(concat!(
        "\n",
        "  * Permissions\n",
        "    * [List of Permissions](file.permissions.md)\n",
        "    * Details\n      ",
    ));
    for (key, info) in permissions.details() {
        out.push_str(&format!(
            "\n      * [{}](file.permissions_{key}.md)\n      ",
            info.label
        ));
    }
    out.push('\n');
    out
}

#[derive(Clone, Debug)]
pub struct UrlMapping {
    pub old_url: String,
    pub new_url: String,
    pub title: String,
}

/// Mirrors `DocRedirect::UrlMapper.generate(toc_content, output_file)`.
pub fn generate_url_mappings(toc_content: &str, output_file: &Path) -> Result<Vec<UrlMapping>, String> {
    let mut mappings = parse_toc(toc_content);
    mappings.push(UrlMapping {
        old_url: format!("{OLD_BASE_URL}/index.html"),
        new_url: NEW_BASE_URL.to_string(),
        title: "Canvas LMS API Documentation".to_string(),
    });
    mappings.push(UrlMapping {
        old_url: format!("{OLD_BASE_URL}/all_resources.html"),
        new_url: NEW_BASE_URL.to_string(),
        title: "All Resources".to_string(),
    });
    mappings.sort_by(|a, b| a.old_url.cmp(&b.old_url));
    let mut seen = IndexSet::new();
    mappings.retain(|m| seen.insert(m.old_url.clone()));

    let json_val = Value::Array(
        mappings
            .iter()
            .map(|m| {
                json!({
                    "old_url": m.old_url,
                    "new_url": m.new_url,
                    "title": m.title,
                })
            })
            .collect(),
    );
    if let Some(parent) = output_file.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(output_file, ruby_pretty_json(&json_val)).map_err(|e| e.to_string())?;
    println!("\u{2713} Generated {} URL mappings", mappings.len());
    println!("\u{2713} Saved to: {}", output_file.display());
    Ok(mappings)
}

fn parse_toc(content: &str) -> Vec<UrlMapping> {
    static LINK_RE: OnceLock<Regex> = OnceLock::new();
    static SEC_RE: OnceLock<Regex> = OnceLock::new();
    let link_re = LINK_RE.get_or_init(|| Regex::new(r"\*\s+\[([^\]]+)\]\(([^\s]+\.md)\)").unwrap());
    let sec_re = SEC_RE.get_or_init(|| Regex::new(r"\*\s+([^\[]+)$").unwrap());

    let mut mappings = Vec::new();
    let mut section_stack: Vec<String> = Vec::new();

    for line in content.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let leading_ws = line.bytes().take_while(|b| b.is_ascii_whitespace()).count();
        let indent_level = leading_ws / 2;
        if indent_level == 0 {
            continue;
        }
        if let Some(cap) = link_re.captures(line) {
            let title = cap.get(1).unwrap().as_str();
            let filename = cap.get(2).unwrap().as_str();
            let page_section_depth = indent_level - 1;
            let slice = &section_stack[..page_section_depth.min(section_stack.len())];
            let old_url = generate_old_url(filename);
            let new_url = generate_new_url(filename, slice);
            mappings.push(UrlMapping {
                old_url,
                new_url: new_url.clone(),
                title: title.to_string(),
            });
            if let Some(without_prefix) = filename.strip_prefix("file.") {
                mappings.push(UrlMapping {
                    old_url: generate_old_url(without_prefix),
                    new_url,
                    title: title.to_string(),
                });
            }
        } else if line.trim() != "*" {
            if let Some(cap) = sec_re.captures(line) {
                let section_name = cap.get(1).unwrap().as_str().trim().to_string();
                let section_depth = indent_level - 1;
                section_stack.truncate(section_depth);
                section_stack.push(section_name);
            }
        }
    }
    mappings
}

fn generate_old_url(filename: &str) -> String {
    let html_filename = filename
        .strip_suffix(".md")
        .map(|s| format!("{s}.html"))
        .unwrap_or_else(|| filename.to_string());
    format!("{OLD_BASE_URL}/{html_filename}")
}

fn generate_new_url(filename: &str, section_stack: &[String]) -> String {
    if filename == "README.md" {
        return NEW_BASE_URL.to_string();
    }
    let mut segs: Vec<String> = section_stack.iter().map(|s| slugify(s)).collect();
    let base = filename.strip_suffix(".md").unwrap_or(filename);
    segs.push(slugify_filename(base));
    format!("{NEW_BASE_URL}/{}", segs.join("/"))
}

fn slugify(text: &str) -> String {
    static NON_WORD: OnceLock<Regex> = OnceLock::new();
    let re = NON_WORD.get_or_init(|| Regex::new(r"[^A-Za-z0-9_.-]").unwrap());
    let lowered = text.to_lowercase();
    let dashed = re.replace_all(&lowered, "-");
    let mut squeezed = String::with_capacity(dashed.len());
    let mut prev_dash = false;
    for ch in dashed.chars() {
        if ch == '-' {
            if !prev_dash {
                squeezed.push('-');
                prev_dash = true;
            }
        } else {
            squeezed.push(ch);
            prev_dash = false;
        }
    }
    squeezed.trim_matches('-').to_string()
}

fn slugify_filename(filename: &str) -> String {
    if let Some(rest) = filename.strip_prefix("file.") {
        format!("file.{}", slugify(rest))
    } else {
        slugify(filename)
    }
}
