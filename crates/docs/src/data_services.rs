use indexmap::IndexMap;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

const CUSTOM_EVENTS_CATEGORIES: &[(&str, &str)] = &[
    ("doc/api/data_services/json/canvas/event-types/course_grade_change.json", "grade"),
    ("doc/api/data_services/json/canvas/event-types/outcome_proficiency_created.json", "learning"),
    ("doc/api/data_services/json/canvas/event-types/outcome_proficiency_updated.json", "learning"),
    ("doc/api/data_services/json/caliper/event-types/quiz_submitted.json", "assessment"),
    ("doc/api/data_services/json/caliper/event-types/assignment_created.json", "basic"),
    ("doc/api/data_services/json/caliper/event-types/assignment_updated.json", "basic"),
    ("doc/api/data_services/json/caliper/event-types/assignment_override_created.json", "basic"),
    ("doc/api/data_services/json/caliper/event-types/assignment_override_updated.json", "basic"),
    ("doc/api/data_services/json/caliper/event-types/attachment_created.json", "basic"),
    ("doc/api/data_services/json/caliper/event-types/attachment_deleted.json", "basic"),
    ("doc/api/data_services/json/caliper/event-types/attachment_updated.json", "basic"),
    ("doc/api/data_services/json/caliper/event-types/course_created.json", "basic"),
    ("doc/api/data_services/json/caliper/event-types/course_updated.json", "basic"),
    ("doc/api/data_services/json/caliper/event-types/enrollment_created.json", "basic"),
    ("doc/api/data_services/json/caliper/event-types/enrollment_updated.json", "basic"),
    ("doc/api/data_services/json/caliper/event-types/enrollment_state_created.json", "basic"),
    ("doc/api/data_services/json/caliper/event-types/enrollment_state_updated.json", "basic"),
    ("doc/api/data_services/json/caliper/event-types/group_category_created.json", "basic"),
    ("doc/api/data_services/json/caliper/event-types/group_created.json", "basic"),
    ("doc/api/data_services/json/caliper/event-types/group_membership_created.json", "basic"),
    ("doc/api/data_services/json/caliper/event-types/submission_created.json", "basic"),
    ("doc/api/data_services/json/caliper/event-types/submission_updated.json", "basic"),
    ("doc/api/data_services/json/caliper/event-types/syllabus_updated.json", "basic"),
    ("doc/api/data_services/json/caliper/event-types/wiki_page_created.json", "basic"),
    ("doc/api/data_services/json/caliper/event-types/wiki_page_deleted.json", "basic"),
    ("doc/api/data_services/json/caliper/event-types/wiki_page_updated.json", "basic"),
    ("doc/api/data_services/json/caliper/event-types/user_account_association_created.json", "basic"),
    ("doc/api/data_services/json/caliper/event-types/discussion_topic_created.json", "forum"),
    ("doc/api/data_services/json/caliper/event-types/discussion_entry_created.json", "forum"),
    ("doc/api/data_services/json/caliper/event-types/grade_change.json", "grading"),
    ("doc/api/data_services/json/caliper/event-types/asset_accessed.json", "navigation_events"),
    ("doc/api/data_services/json/caliper/event-types/logged_in.json", "session"),
    ("doc/api/data_services/json/caliper/event-types/logged_out.json", "session"),
    ("doc/api/data_services/json/canvas/event-types/lti_resource_link_created.json", "external_tool"),
    ("doc/api/data_services/json/canvas/event-types/lti_resource_link_updated.json", "external_tool"),
];

#[derive(Clone, Debug)]
pub struct EventCategory {
    pub event_category: String,
    pub page_title: String,
    pub event_payloads: Vec<Value>,
}

#[derive(Clone, Debug)]
pub struct DataServicesData {
    pub canvas: Vec<EventCategory>,
    pub caliper: Vec<EventCategory>,
    pub canvas_metadata: Value,
    pub caliper_extensions: Value,
    pub caliper_actor_extensions: Value,
    pub canvas_metadata_header: String,
    pub caliper_structure_header: String,
}

impl DataServicesData {
    pub fn load(repo_root: &Path) -> Result<Self, String> {
        let canvas = load_events(repo_root, "doc/api/data_services/json/canvas")?;
        let caliper = load_events(repo_root, "doc/api/data_services/json/caliper")?;
        let canvas_metadata: Value = serde_json::from_str(
            &fs::read_to_string(repo_root.join("doc/api/data_services/json/canvas/metadata.json"))
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        let caliper_extensions: Value = serde_json::from_str(
            &fs::read_to_string(
                repo_root.join("doc/api/data_services/json/caliper/extensions.json"),
            )
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        let caliper_actor_extensions: Value = serde_json::from_str(
            &fs::read_to_string(
                repo_root.join("doc/api/data_services/json/caliper/actor_extensions.json"),
            )
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        let meta_tpl = fs::read_to_string(
            repo_root.join("doc/api/data_services/canvas_metadata_template.md.erb"),
        )
        .map_err(|e| e.to_string())?;
        let canvas_metadata_header = meta_tpl
            .split("<% for @example")
            .next()
            .unwrap_or("")
            .to_string();
        let cal_tpl = fs::read_to_string(
            repo_root.join("doc/api/data_services/caliper_structure_template.md.erb"),
        )
        .map_err(|e| e.to_string())?;
        let caliper_structure_header = cal_tpl
            .split("<% for @field")
            .next()
            .unwrap_or("")
            .to_string();
        Ok(Self {
            canvas,
            caliper,
            canvas_metadata,
            caliper_extensions,
            caliper_actor_extensions,
            canvas_metadata_header,
            caliper_structure_header,
        })
    }

    pub fn write_markdown_pages(&self, out_root: &Path) -> Result<(), String> {
        let out_dir = out_root.join("doc/api/data_services/md/dynamic");
        fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
        if let Ok(entries) = fs::read_dir(&out_dir) {
            for e in entries.flatten() {
                let p = e.path();
                if p.extension().is_some_and(|x| x == "md") {
                    let _ = fs::remove_file(p);
                }
            }
        }
        for content in &self.canvas {
            let rendered = render_canvas_event(content);
            fs::write(
                out_dir.join(format!("data_service_canvas_{}.md", content.event_category)),
                rendered,
            )
            .map_err(|e| e.to_string())?;
        }
        // Ruby's `canvas_metadata_template.md.erb` reads `@payload` left over on
        // `DataServicesMarkdownCreator` from the last iteration of `self.canvas`.
        let last_canvas_payload = self
            .canvas
            .last()
            .and_then(|c| c.event_payloads.last())
            .unwrap_or(&self.canvas_metadata);
        fs::write(
            out_dir.join("data_service_canvas_event_metadata.md"),
            render_canvas_metadata(&self.canvas_metadata_header, last_canvas_payload),
        )
        .map_err(|e| e.to_string())?;
        for content in &self.caliper {
            let rendered = render_caliper_event(content);
            fs::write(
                out_dir.join(format!("data_service_caliper_{}.md", content.event_category)),
                rendered,
            )
            .map_err(|e| e.to_string())?;
        }
        fs::write(
            out_dir.join("data_service_caliper_structure.md"),
            render_caliper_structure(
                &self.caliper_structure_header,
                &self.caliper_extensions,
                &self.caliper_actor_extensions,
            ),
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }
}

fn load_events(repo_root: &Path, json_base_path: &str) -> Result<Vec<EventCategory>, String> {
    let dir = repo_root.join(json_base_path).join("event-types");
    let mut files: Vec<String> = Vec::new();
    if let Ok(entries) = fs::read_dir(&dir) {
        for e in entries.flatten() {
            let p: PathBuf = e.path();
            if p.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|n| n.ends_with("json"))
            {
                let rel = p
                    .strip_prefix(repo_root)
                    .unwrap_or(&p)
                    .to_string_lossy()
                    .into_owned();
                files.push(rel);
            }
        }
    }
    let mut grouped: IndexMap<String, Vec<String>> = IndexMap::new();
    for f in files {
        let cat = extract_category(&f);
        grouped.entry(cat).or_default().push(f);
    }
    let mut pairs: Vec<(String, Vec<String>)> = grouped.into_iter().collect();
    pairs.sort_by(|a, b| a.0.cmp(&b.0));

    let mut out = Vec::new();
    for (cat, mut ev_files) in pairs {
        ev_files.sort();
        let mut payloads = Vec::new();
        for f in ev_files {
            let text = fs::read_to_string(repo_root.join(&f)).map_err(|e| e.to_string())?;
            let val: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
            payloads.push(val);
        }
        out.push(EventCategory {
            page_title: titleize(&cat),
            event_category: cat,
            event_payloads: payloads,
        });
    }
    Ok(out)
}

fn extract_category(file_path: &str) -> String {
    for &(k, v) in CUSTOM_EVENTS_CATEGORIES {
        if k == file_path {
            return v.to_string();
        }
    }
    let fname = file_path.rsplit('/').next().unwrap_or(file_path);
    fname.split('_').next().unwrap_or(fname).to_string()
}

fn titleize(event_category: &str) -> String {
    event_category
        .split('_')
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(c) => format!("{}{}", c.to_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Ruby `JSON.pretty_generate` compatible pretty printer (2-space indent, `": "`,
/// empty object -> `{}`, empty array -> `[]`, matching Ruby 3.4's `json` gem).
pub fn ruby_pretty_json(val: &Value) -> String {
    serde_json::to_string_pretty(val).unwrap()
}

fn ruby_val_to_s(val: &Value) -> String {
    match val {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(arr) => {
            let parts: Vec<String> = arr.iter().map(ruby_val_inspect).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(k, v)| format!("{} => {}", ruby_str_inspect(k), ruby_val_inspect(v)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

fn ruby_val_inspect(val: &Value) -> String {
    match val {
        Value::String(s) => ruby_str_inspect(s),
        Value::Null => "nil".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(_) | Value::Object(_) => ruby_val_to_s(val),
    }
}

fn ruby_str_inspect(s: &str) -> String {
    serde_json::to_string(s).unwrap()
}

fn render_canvas_event(content: &EventCategory) -> String {
    let mut out = String::new();
    out.push_str(&content.page_title);
    out.push_str("\n==============\n");
    for payload in &content.event_payloads {
        let name = payload["name"].as_str().unwrap_or("");
        let definition = payload["definition"].as_str().unwrap_or("");
        let trigger = payload.get("trigger").and_then(|v| v.as_str()).unwrap_or("");
        out.push_str(&format!("\n<h2 id=\"{name}\">{name}</h2>\n\n"));
        out.push_str(&format!("**Definition:** {definition}\n\n"));
        if !trigger.trim().is_empty() {
            out.push_str(&format!("**Trigger:** {trigger}"));
        }
        out.push_str("\n\n");
        if let Some(examples) = payload["examples"].as_array() {
            for ex in examples {
                out.push('\n');
                let desc = ex.get("description").and_then(|v| v.as_str()).unwrap_or("");
                if !desc.trim().is_empty() {
                    out.push_str(&format!("**Description:** {desc}"));
                }
                out.push_str("\n\n### Payload Example:\n\n```json\n");
                out.push_str(&ruby_pretty_json(&ex["payload"]));
                out.push_str("\n```\n\n");
            }
        }
        out.push_str("\n\n");
        if let Some(schema) = payload["schema"].as_object() {
            if !schema.is_empty() {
                out.push_str("\n### Event Body Schema\n\n| Field | Description |\n|-|-|\n");
                for (field, desc) in schema {
                    let d = ruby_val_to_s(desc);
                    out.push_str(&format!("| **{field}** | {d} |\n"));
                }
                out.push('\n');
            }
        }
        out.push('\n');
    }
    out.push_str("\n\nNote: Timestamps will be in ISO8601 format, including an offset. Be sure to take that into account when parsing, since it\u{2019}s unspecified which offset timestamps will use, and the offset may even change between different timestamps within a single event.\n");
    out
}

fn render_caliper_event(content: &EventCategory) -> String {
    let mut out = String::new();
    out.push_str(&content.page_title);
    out.push_str("\n==============\n");
    for payload in &content.event_payloads {
        let name = payload["name"].as_str().unwrap_or("");
        let definition = payload["definition"].as_str().unwrap_or("");
        let trigger = payload.get("trigger").and_then(|v| v.as_str()).unwrap_or("");
        out.push_str(&format!("\n<h2 id=\"{name}\">{name}</h2>\n\n"));
        out.push_str(&format!("**Definition:** {definition}\n\n"));
        if !trigger.trim().is_empty() {
            out.push_str(&format!("**Trigger:** {trigger}"));
        }
        out.push_str("\n\n");
        if let Some(schema) = payload["schema"].as_object() {
            if !schema.is_empty() {
                out.push_str("\n### Event Body Schema\n\n| Field | Description |\n|-|-|\n");
                for (event, descs) in schema {
                    if let Some(dmap) = descs.as_object() {
                        for (field, desc) in dmap {
                            let d = desc.as_str().unwrap_or("").replace('\n', " - ");
                            out.push_str(&format!("| **{event}.{field}** | {d} |\n"));
                        }
                    }
                }
                out.push('\n');
            }
        }
        out.push_str("\n\n");
        if let Some(examples) = payload.get("examples").and_then(|v| v.as_array()) {
            for ex in examples {
                out.push('\n');
                let desc = ex.get("description").and_then(|v| v.as_str()).unwrap_or("");
                if !desc.trim().is_empty() {
                    out.push_str(&format!("**Description:** {desc}"));
                }
                out.push_str("\n### Payload Example:\n\n```json\n");
                out.push_str(&ruby_pretty_json(&ex["payload"]));
                out.push_str("\n```\n\n");
            }
        }
        out.push_str("\n\n");
    }
    out.push('\n');
    out
}

fn render_canvas_metadata(head: &str, payload: &Value) -> String {
    let mut out = String::from(head);
    if let Some(examples) = payload["examples"].as_array() {
        for ex in examples {
            out.push('\n');
            let desc = ex.get("description").and_then(|v| v.as_str()).unwrap_or("");
            if !desc.trim().is_empty() {
                out.push_str(&format!("**Description:** {desc}"));
            }
            out.push_str("\n### Payload Example:\n\n```json\n");
            out.push_str(&ruby_pretty_json(&ex["payload"]));
            out.push_str("\n```\n\n");
        }
    }
    out.push_str("\n\n### Event Body Schema\n\n| Field | Description |\n|-|-|\n");
    if let Some(schema) = payload["schema"].as_object() {
        for (field, desc) in schema {
            let d = ruby_val_to_s(desc);
            out.push_str(&format!("| **{field}** | {d} |\n"));
        }
    }
    out.push('\n');
    out
}

fn render_caliper_structure(
    head: &str,
    extensions: &Value,
    actor_extensions: &Value,
) -> String {
    let mut out = String::from(head);
    if let Some(schema) = extensions
        .get("schema")
        .and_then(|s| s.get("data[0].extensions[\"com.instructure.canvas\"]"))
        .and_then(|s| s.as_object())
    {
        for (field, desc) in schema {
            let d = desc.as_str().unwrap_or("");
            out.push_str(&format!("| **{field}** | {d} |\n"));
        }
    }
    out.push_str(
        "\n\n\
## Caliper Event Actor Extensions\n\
\n\
**Description:** contains user account and profile details for user triggered events, extensions are listed in the in the `data[0].actor.extensions[\"com.instructure.canvas\"]`\n\
\n\
| Field | Description |\n\
|-|-|\n",
    );
    if let Some(schema) = actor_extensions
        .get("schema")
        .and_then(|s| s.get("data[0].actor.extensions[\"com.instructure.canvas\"]"))
        .and_then(|s| s.as_object())
    {
        for (field, desc) in schema {
            let d = desc.as_str().unwrap_or("");
            out.push_str(&format!("| **{field}** | {d} |\n"));
        }
    }
    out.push('\n');
    out
}
