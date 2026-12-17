//! Full Common Cartridge / Canvas Cartridge / QTI / Moodle / AcademicBenchmark
//! package identification and conversion (`CC::Importer::CCWorker#perform`).
//!
//! Produces the exact intermediary `course_export.json` and `export_overview.json`
//! shapes consumed by `ContentMigration#import_content`.

use super::qti;
use roxmltree::{Document, Node};
use serde_json::{Map, Value as V, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Cursor, Read, Write};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

pub const CC_WORKER_TAG: &str = "CC::Importer::CCWorker#perform";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageType {
    CanvasCartridge,
    CommonCartridge10,
    CommonCartridge11,
    CommonCartridge12,
    CommonCartridge13,
    Qti,
    Moodle19,
    Moodle2,
    AcademicBenchmark,
    Unsupported(String),
}

impl PackageType {
    pub fn worker_class_name(&self) -> Option<&'static str> {
        match self {
            Self::CanvasCartridge => Some("CC::Importer::Canvas::Converter"),
            Self::CommonCartridge10
            | Self::CommonCartridge11
            | Self::CommonCartridge12
            | Self::CommonCartridge13 => Some("CC::Importer::Standard::Converter"),
            Self::Qti => Some("Qti::Converter"),
            Self::Moodle19 | Self::Moodle2 => Some("MoodleImporter::Converter"),
            Self::AcademicBenchmark => Some("AcademicBenchmark::Converter"),
            Self::Unsupported(_) => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ArchiveContents {
    pub files: BTreeMap<String, Vec<u8>>,
    pub filename: String,
    pub warnings: Vec<String>,
}

impl ArchiveContents {
    /// Open a ZIP archive (unwrapping a single top-level directory just like
    /// `Canvas::Migration::Archive#nested_dir`) or a flat `.xml` file.
    pub fn from_bytes(bytes: &[u8], filename: &str) -> Result<Self, String> {
        if filename.to_ascii_lowercase().ends_with(".xml") {
            let mut files = BTreeMap::new();
            files.insert("imsmanifest.xml".to_string(), bytes.to_vec());
            return Ok(Self {
                files,
                filename: filename.to_string(),
                warnings: Vec::new(),
            });
        }
        let cursor = Cursor::new(bytes);
        let mut archive = ZipArchive::new(cursor)
            .map_err(|e| format!("Error identifying package type: {e}"))?;
        let mut raw_entries: Vec<(String, bool, Vec<u8>)> = Vec::new();
        for i in 0..archive.len() {
            let mut entry = archive
                .by_index(i)
                .map_err(|e| format!("Error identifying package type: {e}"))?;
            let name = entry
                .name()
                .map_err(|e| format!("Error identifying package type: {e}"))?
                .replace('\\', "/");
            if is_ignored_zip_path(&name) {
                continue;
            }
            if entry.is_dir() || name.ends_with('/') {
                raw_entries.push((name, true, Vec::new()));
            } else {
                let mut data = Vec::new();
                entry
                    .read_to_end(&mut data)
                    .map_err(|e| format!("Error extracting {name}: {e}"))?;
                raw_entries.push((name, false, data));
            }
        }
        // Detect single top-level directory (`Canvas::Migration::Archive#nested_dir`).
        let nested_prefix = detect_nested_dir(&raw_entries);
        let mut files = BTreeMap::new();
        for (name, is_dir, data) in raw_entries {
            if is_dir {
                continue;
            }
            let stripped = match &nested_prefix {
                Some(prefix) => name.strip_prefix(prefix).unwrap_or(&name),
                None => name.as_str(),
            };
            let clean = stripped.trim_start_matches('/').to_string();
            if !clean.is_empty() && !clean.contains("..") {
                files.insert(clean, data);
            }
        }
        Ok(Self {
            files,
            filename: filename.to_string(),
            warnings: Vec::new(),
        })
    }

    pub fn has(&self, path: &str) -> bool {
        self.files.contains_key(path)
    }

    pub fn get_text(&self, path: &str) -> Option<String> {
        let bytes = self.files.get(path)?;
        Some(String::from_utf8_lossy(bytes).into_owned())
    }

    pub fn get_bytes(&self, path: &str) -> Option<&[u8]> {
        self.files.get(path).map(|v| v.as_slice())
    }
}

fn is_ignored_zip_path(name: &str) -> bool {
    name.split('/').any(|part| {
        part == "__MACOSX" || part == ".DS_Store" || part.starts_with("._")
    })
}

fn detect_nested_dir(entries: &[(String, bool, Vec<u8>)]) -> Option<String> {
    let mut top_dirs = HashSet::new();
    for (name, is_dir, _) in entries {
        let trimmed = name.trim_start_matches('/');
        if trimmed.is_empty() {
            continue;
        }
        if let Some((first, _rest)) = trimmed.split_once('/') {
            top_dirs.insert(format!("{first}/"));
        } else if !is_dir {
            return None;
        } else {
            top_dirs.insert(format!("{trimmed}/"));
        }
    }
    if top_dirs.len() == 1 {
        top_dirs.into_iter().next()
    } else {
        None
    }
}

/// Exact port of `Canvas::Migration::PackageIdentifier#identify_package`.
pub fn identify_package(archive: &ArchiveContents) -> Result<PackageType, String> {
    if archive.filename.to_ascii_lowercase().ends_with(".xml") {
        let Some(xml) = archive.get_text("imsmanifest.xml") else {
            return Ok(PackageType::Unsupported("unknown".into()));
        };
        let doc = Document::parse(&xml).map_err(|e| format!("Error identifying package type: {e}"))?;
        let schema = find_metadata_val(&doc, "schema").unwrap_or_default();
        let version = find_metadata_val(&doc, "schemaversion").unwrap_or_default();
        if is_cc_schema(&schema) && version == "1.3.0" {
            return Ok(PackageType::CommonCartridge13);
        }
        return Ok(PackageType::Unsupported("unknown".into()));
    }

    if archive.has("AngelManifest.xml") {
        return Ok(PackageType::Unsupported("angel_7_4".into()));
    }
    if archive.has("angelData.xml") {
        return Ok(PackageType::Unsupported("angel_7_3".into()));
    }
    if archive.has("moodle.xml") {
        return Ok(PackageType::Moodle19);
    }
    if archive.has("moodle_backup.xml") {
        return Ok(PackageType::Moodle2);
    }
    if let Some(manifest_xml) = archive.get_text("imsmanifest.xml") {
        let doc = Document::parse(&manifest_xml)
            .map_err(|e| format!("Error identifying package type: {e}"))?;
        let schema = find_metadata_val(&doc, "schema").unwrap_or_default();
        if is_cc_schema(&schema) {
            if is_canvas_cartridge(&doc) {
                return Ok(PackageType::CanvasCartridge);
            }
            let version = find_metadata_val(&doc, "schemaversion").unwrap_or_default();
            return Ok(match version.as_str() {
                "1.0.0" => PackageType::CommonCartridge10,
                "1.1.0" => PackageType::CommonCartridge11,
                "1.2.0" => PackageType::CommonCartridge12,
                "1.3.0" => PackageType::CommonCartridge13,
                _ => PackageType::Unsupported("unknown".into()),
            });
        }
        let namespaces: Vec<String> = doc
            .root_element()
            .namespaces()
            .map(|ns| ns.uri().to_ascii_lowercase())
            .collect();
        let has_ns = |needle: &str| {
            let n = needle.to_ascii_lowercase();
            namespaces.iter().any(|u| u.contains(&n))
        };
        if has_ns("http://www.blackboard.com/content-packaging") {
            return Ok(PackageType::Unsupported("bb_learn".into()));
        }
        if has_ns("http://desire2learn.com/xsd/d2lcp") {
            return Ok(PackageType::Unsupported("d2l".into()));
        }
        if has_ns("http://www.webct.com/xsd/cisv3") {
            return Ok(PackageType::Unsupported("webct".into()));
        }
        if has_ns("http://www.webct.com/IMS") {
            return Ok(PackageType::Unsupported("webct_4_1".into()));
        }
        if has_ns("http://www.adlnet.org/xsd/adl_cp_rootv1p1") {
            return Ok(PackageType::Unsupported("scorm_1_1".into()));
        }
        if has_ns("http://www.adlnet.org/xsd/adlcp_rootv1p2") {
            return Ok(PackageType::Unsupported("scorm_1_2".into()));
        }
        if has_ns("http://www.adlnet.org/xsd/adlcp_v1p3") {
            return Ok(PackageType::Unsupported("scorm_1_3".into()));
        }
        let has_qti = doc.descendants().any(|n| {
            n.is_element()
                && n.tag_name().name() == "resource"
                && n.attribute("type")
                    .map(|t| t.starts_with("ims_qti") || t.starts_with("imsqti"))
                    .unwrap_or(false)
        });
        if has_qti {
            return Ok(PackageType::Qti);
        }
        return Ok(PackageType::Unsupported("unknown_ims_cp_package".into()));
    }
    Ok(PackageType::Unsupported("unknown".into()))
}

fn is_cc_schema(schema: &str) -> bool {
    let lower = schema.to_ascii_lowercase();
    lower.contains("ims common cartridge") || lower.contains("ims thin common cartridge")
}

fn find_metadata_val(doc: &Document<'_>, tag: &str) -> Option<String> {
    let meta = doc
        .root_element()
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "metadata")?;
    meta.descendants()
        .find(|n| n.is_element() && n.tag_name().name() == tag)
        .and_then(|n| n.text())
        .map(|t| t.trim().to_string())
}

fn is_canvas_cartridge(doc: &Document<'_>) -> bool {
    doc.descendants().any(|n| {
        if !n.is_element() || n.tag_name().name() != "resource" {
            return false;
        }
        let href = n.attribute("href").unwrap_or_default();
        if href == "course_settings/canvas_export.txt" {
            return true;
        }
        if href == "course_settings/syllabus.html" {
            return n.children().any(|c| {
                c.is_element()
                    && c.tag_name().name() == "file"
                    && c.attribute("href") == Some("course_settings/course_settings.xml")
            });
        }
        false
    })
}

// =========================================================================
// Conversion Output & Options
// =========================================================================

#[derive(Debug, Clone, Default)]
pub struct ConvertOptions {
    pub is_discussion_checkpoints_enabled: bool,
    pub convert_html_to_pages: bool,
    pub qti_enabled: bool,
    pub deletions: Option<V>,
    pub export_folder_path: String,
    pub selectable_outcomes: bool,
}

#[derive(Debug, Clone)]
pub struct ConvertResult {
    pub course_json: V,
    pub overview_json: V,
    pub all_files_zip: Option<Vec<u8>>,
    pub warnings: Vec<String>,
    pub worker_class: &'static str,
}

pub fn convert_archive(
    archive: &ArchiveContents,
    pkg_type: &PackageType,
    opts: &ConvertOptions,
) -> Result<ConvertResult, String> {
    match pkg_type {
        PackageType::CanvasCartridge => convert_canvas_cartridge(archive, opts),
        PackageType::CommonCartridge10
        | PackageType::CommonCartridge11
        | PackageType::CommonCartridge12
        | PackageType::CommonCartridge13 => convert_standard_cartridge(archive, opts),
        PackageType::Qti => convert_qti_archive(archive, opts),
        PackageType::Moodle19 => convert_moodle_1_9(archive, opts),
        PackageType::Moodle2 => convert_moodle_2(archive, opts),
        PackageType::AcademicBenchmark => convert_academic_benchmark(archive, opts),
        PackageType::Unsupported(_) => Err("Unsupported content package".to_string()),
    }
}

// =========================================================================
// Shared XML / HTML Helpers
// =========================================================================

fn child<'a, 'b>(node: Node<'a, 'b>, name: &str) -> Option<Node<'a, 'b>> {
    node.children()
        .find(|n| n.is_element() && n.tag_name().name() == name)
}

fn desc<'a, 'b>(node: Node<'a, 'b>, name: &str) -> Option<Node<'a, 'b>> {
    node.descendants()
        .find(|n| n.is_element() && n.tag_name().name() == name)
}

fn text_val(node: Node<'_, '_>, name: &str) -> Option<String> {
    child(node, name).map(|n| {
        let mut s = String::new();
        for c in n.children() {
            if c.is_text() {
                s.push_str(c.text().unwrap_or_default());
            }
        }
        s.trim().to_string()
    })
}

fn desc_text(node: Node<'_, '_>, name: &str) -> Option<String> {
    desc(node, name).map(|n| {
        let mut s = String::new();
        for c in n.children() {
            if c.is_text() {
                s.push_str(c.text().unwrap_or_default());
            }
        }
        s.trim().to_string()
    })
}

fn bool_val(node: Node<'_, '_>, name: &str) -> Option<bool> {
    text_val(node, name).map(|s| s == "true")
}

fn int_val(node: Node<'_, '_>, name: &str) -> Option<i64> {
    text_val(node, name).and_then(|s| s.parse::<i64>().ok())
}

fn float_val(node: Node<'_, '_>, name: &str) -> Option<f64> {
    text_val(node, name).and_then(|s| s.parse::<f64>().ok())
}

fn time_val(node: Node<'_, '_>, name: &str) -> Option<String> {
    text_val(node, name).filter(|s| !s.is_empty())
}

/// Extract `<title>`, `<body>` inner HTML, and `<meta name="..." content="...">`
/// from an HTML document (handles both well-formed XHTML and HTML5).
pub fn parse_html_title_body_meta(html: &str) -> (Option<String>, String, BTreeMap<String, String>) {
    let mut meta = BTreeMap::new();
    let title = extract_tag_inner(html, "title").map(|s| decode_html_entities(s.trim()));
    if let Some(head) = extract_tag_inner(html, "head") {
        let mut rest = head;
        while let Some(pos) = rest.to_ascii_lowercase().find("<meta") {
            let after = &rest[pos..];
            let Some(end) = after.find('>') else { break };
            let tag = &after[..=end];
            if let (Some(name), Some(content)) = (
                extract_html_attr(tag, "name"),
                extract_html_attr(tag, "content"),
            ) {
                meta.insert(name, decode_html_entities(&content));
            }
            rest = &after[end + 1..];
        }
    }
    let body = extract_tag_inner(html, "body")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| html.trim().to_string());
    (title, body, meta)
}

fn extract_tag_inner<'a>(html: &'a str, tag: &str) -> Option<&'a str> {
    let lower = html.to_ascii_lowercase();
    let open_pat = format!("<{tag}");
    let start_idx = lower.find(&open_pat)?;
    let after_open = &html[start_idx + open_pat.len()..];
    // Verify tag boundary
    if !after_open
        .chars()
        .next()
        .is_some_and(|c| c == '>' || c.is_ascii_whitespace() || c == '/')
    {
        return None;
    }
    let gt = after_open.find('>')?;
    let content_start = start_idx + open_pat.len() + gt + 1;
    let close_pat = format!("</{tag}>");
    let end_idx = lower[content_start..].rfind(&close_pat)?;
    Some(&html[content_start..content_start + end_idx])
}

fn extract_html_attr(tag: &str, attr_name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let needle = format!("{attr_name}=");
    let mut search_from = 0;
    while let Some(rel) = lower[search_from..].find(&needle) {
        let pos = search_from + rel;
        let prev_ok = pos == 0
            || tag.as_bytes()[pos - 1].is_ascii_whitespace()
            || tag.as_bytes()[pos - 1] == b'<';
        if !prev_ok {
            search_from = pos + needle.len();
            continue;
        }
        let val_start = pos + needle.len();
        let bytes = tag.as_bytes();
        if val_start >= bytes.len() {
            return None;
        }
        let quote = bytes[val_start];
        if quote == b'"' || quote == b'\'' {
            let rest = &tag[val_start + 1..];
            let end = rest.find(quote as char)?;
            return Some(rest[..end].to_string());
        } else {
            let rest = &tag[val_start..];
            let end = rest
                .find(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')
                .unwrap_or(rest.len());
            return Some(rest[..end].to_string());
        }
    }
    None
}

fn decode_html_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
}

// =========================================================================
// Canvas Common Cartridge Converter (`CC::Importer::Canvas::Converter`)
// =========================================================================

fn convert_canvas_cartridge(
    archive: &ArchiveContents,
    opts: &ConvertOptions,
) -> Result<ConvertResult, String> {
    let manifest_xml = archive
        .get_text("imsmanifest.xml")
        .ok_or_else(|| "missing imsmanifest.xml".to_string())?;
    let manifest_doc = Document::parse(&manifest_xml).map_err(|e| e.to_string())?;
    let mut warnings = archive.warnings.clone();

    let settings_doc = |name: &str| -> Option<String> {
        archive.get_text(&format!("course_settings/{name}"))
    };

    // 1. Course settings & syllabus
    let mut course_obj = match settings_doc("course_settings.xml") {
        Some(xml) => convert_canvas_course_settings(&xml, &mut warnings)?,
        None => json!({}),
    };
    if let Some(syl_html) = settings_doc("syllabus.html") {
        let (_, body, _) = parse_html_title_body_meta(&syl_html);
        course_obj["syllabus_body"] = json!(body);
    }

    // 2. Course settings XML files
    let assignment_groups = settings_doc("assignment_groups.xml")
        .map(|xml| convert_assignment_groups(&xml))
        .transpose()?
        .unwrap_or_default();
    let mut external_tools = settings_doc("external_tools.xml")
        .map(|xml| convert_legacy_external_tools(&xml))
        .transpose()?
        .unwrap_or_default();
    let external_feeds = settings_doc("external_feeds.xml")
        .map(|xml| convert_external_feeds(&xml))
        .transpose()?
        .unwrap_or_default();
    let grading_standards = settings_doc("grading_standards.xml")
        .map(|xml| convert_grading_standards(&xml))
        .transpose()?
        .unwrap_or_default();
    let nav_menu_links = settings_doc("nav_menu_links.xml")
        .map(|xml| convert_nav_menu_links(&xml))
        .transpose()?
        .unwrap_or_default();
    let learning_outcomes = settings_doc("learning_outcomes.xml")
        .map(|xml| convert_learning_outcomes(&xml))
        .transpose()?
        .unwrap_or_default();
    let modules = settings_doc("module_meta.xml")
        .map(|xml| convert_canvas_modules(&xml))
        .transpose()?
        .unwrap_or_default();
    let course_paces = settings_doc("course_paces.xml")
        .map(|xml| convert_course_paces(&xml))
        .transpose()?
        .unwrap_or_default();
    let rubrics = settings_doc("rubrics.xml")
        .map(|xml| convert_rubrics(&xml))
        .transpose()?
        .unwrap_or_default();
    let calendar_events = settings_doc("events.xml")
        .map(|xml| convert_events(&xml))
        .transpose()?
        .unwrap_or_default();
    let late_policy = settings_doc("late_policy.xml")
        .map(|xml| convert_late_policy(&xml))
        .transpose()?
        .unwrap_or_else(|| json!({}));
    let blueprint_settings = settings_doc("blueprint_settings.xml")
        .map(|xml| convert_blueprint_settings(&xml))
        .transpose()?
        .unwrap_or_else(|| json!({}));
    let context_info = settings_doc("context.xml")
        .map(|xml| convert_context_info(&xml))
        .transpose()?
        .unwrap_or_else(|| json!({}));

    // 3. Wikis
    let wikis = convert_canvas_wikis(archive)?;

    // 4. Assignments (CC 1.3 + learning-application-resource assignment_settings.xml)
    let assignments = convert_canvas_assignments(
        &manifest_doc,
        archive,
        opts.is_discussion_checkpoints_enabled,
    )?;

    // 5. Topics & announcements
    let (discussion_topics, announcements) = convert_canvas_topics_and_announcements(
        &manifest_doc,
        archive,
        opts.is_discussion_checkpoints_enabled,
    )?;

    // 6. BLTI resources -> external_tools
    let blti_tools = convert_blti_resources(&manifest_doc, archive);
    if !blti_tools.is_empty() {
        external_tools = blti_tools;
    }

    // 7. LTI context controls & tool profiles & LTI resource links
    let lti_context_controls = settings_doc("lti_context_controls.xml")
        .map(|xml| convert_lti_context_controls(&xml))
        .transpose()?
        .unwrap_or_default();
    let tool_profiles = convert_tool_profiles(&manifest_doc, archive);
    let lti_resource_links = convert_lti_resource_links(&manifest_doc, archive);

    // 8. Web resources -> file_map + hidden/locked folders + all_files.zip
    let (file_map, hidden_folders, locked_folders) =
        convert_canvas_file_map(&manifest_doc, archive)?;
    let all_files_zip = package_course_files_bytes(&file_map, archive)?;

    // 9. Media tracks
    let media_tracks = settings_doc("media_tracks.xml")
        .map(|xml| convert_media_tracks(&xml))
        .transpose()?
        .unwrap_or_else(|| json!({}));

    // 10. Quizzes (QTI 1.2 in non_cc_assessments/ + assessment_meta.xml post-processing)
    let mut assessment_questions = V::Null;
    let mut assessments = V::Null;
    if opts.qti_enabled {
        let qti_files: BTreeMap<String, Vec<u8>> = archive
            .files
            .iter()
            .filter(|(k, _)| k.starts_with("non_cc_assessments/"))
            .map(|(k, v)| (k.trim_start_matches("non_cc_assessments/").to_string(), v.clone()))
            .collect();
        if !qti_files.is_empty() {
            match qti::convert_package_typed(&qti_files, qti::Flavor::Canvas) {
                Ok(pkg) => {
                    let mut quizzes_list = pkg.assessments;
                    post_process_canvas_assessments(&manifest_doc, archive, &mut quizzes_list);
                    assessment_questions = json!({
                        "assessment_questions": pkg.assessment_questions,
                    });
                    assessments = json!({
                        "assessments": quizzes_list,
                    });
                }
                Err(e) => {
                    assessment_questions = json!({ "qti_error": e });
                    assessments = json!({ "qti_error": e });
                }
            }
        }
    }

    // 11. External content
    let mut external_content = Map::new();
    for (path, bytes) in &archive.files {
        if let Some(rest) = path.strip_prefix("external_content/") {
            if let Some(stem) = rest.strip_suffix(".json") {
                let key = stem.rsplit('/').next().unwrap_or(stem);
                if let Ok(val) = serde_json::from_slice::<V>(bytes) {
                    external_content.insert(key.to_string(), val);
                }
            }
        }
    }

    let folder = &opts.export_folder_path;
    let mut full = json!({
        "file_map": file_map,
        "wikis": wikis,
        "name": V::Null,
        "export_folder_path": folder,
        "course": course_obj,
        "assignment_groups": assignment_groups,
        "external_tools": external_tools,
        "external_feeds": external_feeds,
        "grading_standards": grading_standards,
        "nav_menu_links": nav_menu_links,
        "learning_outcomes": learning_outcomes,
        "modules": modules,
        "course_paces": course_paces,
        "rubrics": rubrics,
        "calendar_events": calendar_events,
        "late_policy": late_policy,
        "blueprint_settings": blueprint_settings,
        "context_info": context_info,
        "assignments": assignments,
        "discussion_topics": discussion_topics,
        "announcements": announcements,
        "lti_context_controls": lti_context_controls,
        "tool_profiles": tool_profiles,
        "all_files_zip": if all_files_zip.is_some() { json!(format!("{folder}/all_files.zip")) } else { V::Null },
        "media_tracks": media_tracks,
        "lti_resource_links": lti_resource_links,
        "full_export_file_path": format!("{folder}/course_export.json"),
        "overview_file_path": format!("{folder}/export_overview.json"),
    });
    if let Some(hf) = hidden_folders {
        full["hidden_folders"] = json!(hf);
    }
    if let Some(lf) = locked_folders {
        full["locked_folders"] = json!(lf);
    }
    if !assessment_questions.is_null() {
        full["assessment_questions"] = assessment_questions;
    }
    if !assessments.is_null() {
        full["assessments"] = assessments;
    }
    if !external_content.is_empty() {
        full["external_content"] = V::Object(external_content);
    }
    if let Some(dels) = &opts.deletions {
        if !dels.is_null() {
            full["deletions"] = dels.clone();
        }
    }

    preprocess_assessment_question_banks(&mut full);
    let overview_json = build_overview(&full, opts.selectable_outcomes);

    Ok(ConvertResult {
        course_json: full,
        overview_json,
        all_files_zip,
        warnings,
        worker_class: "CC::Importer::Canvas::Converter",
    })
}

fn convert_canvas_course_settings(xml: &str, warnings: &mut Vec<String>) -> Result<V, String> {
    let doc = Document::parse(xml).map_err(|e| e.to_string())?;
    let node = doc.root_element();
    let mut out = json!({});
    if let Some(id) = node.attribute("identifier") {
        out["migration_id"] = json!(id);
    }
    for key in [
        "title",
        "course_code",
        "default_wiki_editing_roles",
        "turnitin_comments",
        "default_view",
        "license",
        "locale",
        "group_weighting_scheme",
        "storage_quota",
        "grading_standard_identifier_ref",
        "overridden_course_visibility",
        "root_account_uuid",
        "image_url",
        "image_identifier_ref",
        "banner_image_url",
        "banner_image_identifier_ref",
        "course_color",
        "alt_name",
        "time_zone",
        "default_due_time",
    ] {
        if let Some(v) = text_val(node, key) {
            out[key] = json!(v);
        }
    }
    for key in [
        "is_public",
        "is_public_to_auth_users",
        "public_syllabus",
        "public_syllabus_to_auth",
        "syllabus_course_summary",
        "indexed",
        "allow_student_wiki_edits",
        "allow_student_assignment_edits",
        "show_public_context_messages",
        "allow_student_forum_attachments",
        "allow_student_organized_groups",
        "lock_all_announcements",
        "open_enrollment",
        "allow_wiki_comments",
        "self_enrollment",
        "hide_final_grade",
        "filter_speed_grader_by_student_group",
        "grading_standard_enabled",
        "hide_distribution_graphs",
        "allow_student_discussion_topics",
        "allow_student_discussion_editing",
        "allow_student_discussion_reporting",
        "allow_student_anonymous_discussion_topics",
        "show_announcements_on_home_page",
        "usage_rights_required",
        "restrict_student_future_view",
        "restrict_student_past_view",
        "restrict_quantitative_data",
        "show_total_grade_as_points",
        "organize_epub_by_content_type",
        "enable_offline_web_export",
        "restrict_enrollments_to_course_dates",
        "homeroom_course",
        "allow_final_grade_override",
        "enable_course_paces",
        "conditional_release",
        "hide_sections_on_course_users_page",
    ] {
        if let Some(v) = bool_val(node, key) {
            out[key] = json!(v);
        }
    }
    for key in ["start_at", "conclude_at"] {
        out[key] = json!(time_val(node, key));
    }
    for key in ["grading_standard_id", "home_page_announcement_limit"] {
        if let Some(v) = int_val(node, key) {
            out[key] = json!(v);
        }
    }
    if let Some(nav_str) = text_val(node, "tab_configuration") {
        match serde_json::from_str::<V>(&nav_str) {
            Ok(V::Array(arr)) => {
                let valid: Vec<V> = arr
                    .into_iter()
                    .filter(|item| item.as_object().is_some_and(|m| m.contains_key("id")))
                    .collect();
                if !valid.is_empty() {
                    out["tab_configuration"] = V::Array(valid);
                }
            }
            _ => warnings.push("Invalid course tab configuration".to_string()),
        }
    }
    if let Some(dpp) = child(node, "default_post_policy") {
        if let Some(pm) = bool_val(dpp, "post_manually") {
            out["default_post_policy"] = json!({ "post_manually": pm });
        }
    }
    if let Some(u) = bool_val(node, "use_default_discussion_settings") {
        out["use_default_discussion_settings"] = json!(u);
    }
    if let Some(dds_node) = child(node, "default_discussion_settings") {
        let mut dds = Map::new();
        for c in dds_node.children().filter(Node::is_element) {
            dds.insert(
                c.tag_name().name().to_string(),
                json!(c.text().unwrap_or_default()),
            );
        }
        if !dds.is_empty() {
            out["default_discussion_settings"] = V::Object(dds);
        }
    }
    Ok(out)
}

fn convert_assignment_groups(xml: &str) -> Result<Vec<V>, String> {
    let doc = Document::parse(xml).map_err(|e| e.to_string())?;
    let mut groups = Vec::new();
    for node in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "assignmentGroup")
    {
        let mut rules = Vec::new();
        if let Some(rules_node) = child(node, "rules") {
            for r in rules_node
                .children()
                .filter(|n| n.is_element() && n.tag_name().name() == "rule")
            {
                rules.push(json!({
                    "drop_type": text_val(r, "drop_type"),
                    "drop_count": int_val(r, "drop_count"),
                    "assignment_migration_id": text_val(r, "identifierref"),
                }));
            }
        }
        groups.push(json!({
            "migration_id": node.attribute("identifier"),
            "title": text_val(node, "title"),
            "position": int_val(node, "position"),
            "group_weight": float_val(node, "group_weight"),
            "rules": rules,
        }));
    }
    Ok(groups)
}

fn convert_legacy_external_tools(xml: &str) -> Result<Vec<V>, String> {
    let doc = Document::parse(xml).map_err(|e| e.to_string())?;
    let mut tools = Vec::new();
    for node in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "externalTool")
    {
        tools.push(json!({
            "migration_id": node.attribute("identifier"),
            "title": text_val(node, "title"),
            "description": text_val(node, "description"),
            "domain": text_val(node, "domain"),
            "url": text_val(node, "url"),
            "privacy_level": text_val(node, "privacy_level"),
        }));
    }
    Ok(tools)
}

fn convert_external_feeds(xml: &str) -> Result<Vec<V>, String> {
    let doc = Document::parse(xml).map_err(|e| e.to_string())?;
    let mut feeds = Vec::new();
    for node in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "externalFeed")
    {
        feeds.push(json!({
            "migration_id": node.attribute("identifier"),
            "title": text_val(node, "title"),
            "url": text_val(node, "url"),
            "verbosity": text_val(node, "verbosity"),
            "header_match": text_val(node, "header_match"),
        }));
    }
    Ok(feeds)
}

fn convert_grading_standards(xml: &str) -> Result<Vec<V>, String> {
    let doc = Document::parse(xml).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for node in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "gradingStandard")
    {
        out.push(json!({
            "migration_id": node.attribute("identifier"),
            "version": node.attribute("version"),
            "title": text_val(node, "title"),
            "data": text_val(node, "data"),
            "points_based": bool_val(node, "points_based"),
            "scaling_factor": text_val(node, "scaling_factor"),
        }));
    }
    Ok(out)
}

fn convert_nav_menu_links(xml: &str) -> Result<Vec<V>, String> {
    let doc = Document::parse(xml).map_err(|e| e.to_string())?;
    Ok(doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "navMenuLink")
        .map(|node| {
            json!({
                "migration_id": node.attribute("identifier"),
                "label": text_val(node, "label"),
                "url": text_val(node, "url"),
            })
        })
        .collect())
}

fn convert_learning_outcomes(xml: &str) -> Result<Vec<V>, String> {
    let doc = Document::parse(xml).map_err(|e| e.to_string())?;
    let Some(root) = desc(doc.root_element(), "learningOutcomes")
        .or_else(|| {
            if doc.root_element().tag_name().name() == "learningOutcomes" {
                Some(doc.root_element())
            } else {
                None
            }
        })
    else {
        return Ok(Vec::new());
    };
    Ok(process_outcome_children(root))
}

fn process_outcome_children(node: Node<'_, '_>) -> Vec<V> {
    let mut list = Vec::new();
    for c in node.children().filter(Node::is_element) {
        match c.tag_name().name() {
            "learningOutcome" => {
                let ratings: Vec<V> = c
                    .descendants()
                    .filter(|n| n.is_element() && n.tag_name().name() == "rating")
                    .map(|r| {
                        json!({
                            "description": text_val(r, "description"),
                            "points": float_val(r, "points"),
                        })
                    })
                    .collect();
                let alignments: Vec<V> = c
                    .descendants()
                    .filter(|n| n.is_element() && n.tag_name().name() == "alignment")
                    .map(|a| {
                        json!({
                            "content_type": text_val(a, "content_type"),
                            "content_id": text_val(a, "content_id"),
                            "mastery_type": text_val(a, "mastery_type"),
                            "mastery_score": float_val(a, "mastery_score"),
                            "position": int_val(a, "position"),
                        })
                    })
                    .collect();
                list.push(json!({
                    "migration_id": c.attribute("identifier"),
                    "title": text_val(c, "title"),
                    "type": "learning_outcome",
                    "description": text_val(c, "description"),
                    "mastery_points": float_val(c, "mastery_points"),
                    "points_possible": float_val(c, "points_possible"),
                    "calculation_method": text_val(c, "calculation_method"),
                    "calculation_int": int_val(c, "calculation_int"),
                    "is_global_outcome": bool_val(c, "is_global_outcome"),
                    "external_identifier": text_val(c, "external_identifier"),
                    "vendor_guid": text_val(c, "vendor_guid"),
                    "friendly_description": text_val(c, "friendly_description"),
                    "copied_from_outcome_id": text_val(c, "copied_from_outcome_id"),
                    "ratings": ratings,
                    "alignments": alignments,
                }));
            }
            "learningOutcomeGroup" => {
                let sub = child(c, "learningOutcomes")
                    .map(process_outcome_children)
                    .unwrap_or_default();
                list.push(json!({
                    "migration_id": c.attribute("identifier"),
                    "title": text_val(c, "title"),
                    "type": "learning_outcome_group",
                    "description": text_val(c, "description"),
                    "source_outcome_group_id": text_val(c, "source_outcome_group_id"),
                    "outcomes": sub,
                    "vendor_guid": text_val(c, "vendor_guid"),
                }));
            }
            _ => {}
        }
    }
    list
}

fn convert_canvas_modules(xml: &str) -> Result<Vec<V>, String> {
    let doc = Document::parse(xml).map_err(|e| e.to_string())?;
    let mut modules = Vec::new();
    for m in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "module")
    {
        let items: Vec<V> = m
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "item")
            .map(|it| {
                json!({
                    "item_migration_id": it.attribute("identifier"),
                    "position": int_val(it, "position"),
                    "indent": int_val(it, "indent"),
                    "url": text_val(it, "url"),
                    "title": text_val(it, "title"),
                    "new_tab": bool_val(it, "new_tab"),
                    "workflow_state": text_val(it, "workflow_state"),
                    "linked_resource_type": text_val(it, "content_type"),
                    "linked_resource_id": text_val(it, "identifierref"),
                    "linked_resource_global_id": text_val(it, "global_identifierref"),
                    "lti_resource_link_lookup_uuid": text_val(it, "lti_resource_link_lookup_uuid"),
                    "link_settings_json": text_val(it, "link_settings_json"),
                })
            })
            .collect();
        let reqs: Vec<V> = m
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "completionRequirement")
            .map(|cr| {
                json!({
                    "type": cr.attribute("type"),
                    "item_migration_id": text_val(cr, "identifierref"),
                    "min_score": float_val(cr, "min_score"),
                    "min_percentage": text_val(cr, "min_percentage"),
                })
            })
            .collect();
        let prereqs: Vec<V> = m
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "prerequisite")
            .map(|p| {
                json!({
                    "type": p.attribute("type"),
                    "title": text_val(p, "title"),
                    "module_migration_id": text_val(p, "identifierref"),
                })
            })
            .collect();
        modules.push(json!({
            "migration_id": m.attribute("identifier"),
            "workflow_state": text_val(m, "workflow_state"),
            "title": text_val(m, "title"),
            "position": int_val(m, "position"),
            "start_at": time_val(m, "start_at"),
            "end_at": time_val(m, "end_at"),
            "unlock_at": time_val(m, "unlock_at"),
            "require_sequential_progress": bool_val(m, "require_sequential_progress"),
            "requirement_count": int_val(m, "requirement_count"),
            "items": items,
            "completion_requirements": reqs,
            "prerequisites": prereqs,
        }));
    }
    Ok(modules)
}

fn convert_course_paces(xml: &str) -> Result<Vec<V>, String> {
    let doc = Document::parse(xml).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for cp in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "course_pace")
    {
        let days: Vec<String> = cp
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "day_of_week")
            .map(|n| n.text().unwrap_or_default().to_string())
            .collect();
        let items: Vec<V> = cp
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "module_item")
            .map(|it| {
                json!({
                    "duration": int_val(it, "duration"),
                    "module_item_migration_id": text_val(it, "module_item_identifierref"),
                    "pace_item_migration_id": text_val(it, "pace_item_identifier"),
                })
            })
            .collect();
        out.push(json!({
            "migration_id": cp.attribute("identifier"),
            "workflow_state": text_val(cp, "workflow_state"),
            "end_date": time_val(cp, "end_date"),
            "published_at": time_val(cp, "published_at"),
            "exclude_weekends": bool_val(cp, "exclude_weekends"),
            "selected_days_to_skip": days,
            "hard_end_dates": bool_val(cp, "hard_end_dates"),
            "time_to_complete_calendar_days": int_val(cp, "time_to_complete_calendar_days"),
            "module_items": items,
        }));
    }
    Ok(out)
}

fn convert_rubrics(xml: &str) -> Result<Vec<V>, String> {
    let doc = Document::parse(xml).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for r in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "rubric")
    {
        let criteria: Vec<V> = r
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "criterion")
            .map(|c| {
                let ratings: Vec<V> = c
                    .descendants()
                    .filter(|n| n.is_element() && n.tag_name().name() == "rating")
                    .map(|rat| {
                        json!({
                            "description": text_val(rat, "description"),
                            "long_description": text_val(rat, "long_description"),
                            "id": text_val(rat, "id"),
                            "criterion_id": text_val(rat, "criterion_id"),
                            "points": float_val(rat, "points"),
                        })
                    })
                    .collect();
                let desc_text_val = text_val(c, "description");
                json!({
                    "id": text_val(c, "criterion_id"),
                    "description": desc_text_val,
                    "long_description": text_val(c, "long_description"),
                    "points": float_val(c, "points"),
                    "mastery_points": float_val(c, "mastery_points"),
                    "ignore_for_scoring": bool_val(c, "ignore_for_scoring"),
                    "learning_outcome_migration_id": text_val(c, "learning_outcome_identifierref"),
                    "learning_outcome_external_identifier": text_val(c, "learning_outcome_external_identifier"),
                    "title": desc_text_val,
                    "criterion_use_range": bool_val(c, "criterion_use_range"),
                    "ratings": ratings,
                })
            })
            .collect();
        out.push(json!({
            "migration_id": r.attribute("identifier"),
            "description": text_val(r, "description"),
            "title": text_val(r, "title"),
            "read_only": bool_val(r, "read_only"),
            "reusable": bool_val(r, "reusable"),
            "public": bool_val(r, "public"),
            "hide_score_total": bool_val(r, "hide_score_total"),
            "free_form_criterion_comments": bool_val(r, "free_form_criterion_comments"),
            "points_possible": float_val(r, "points_possible"),
            "rating_order": text_val(r, "rating_order"),
            "external_identifier": text_val(r, "external_identifier"),
            "data": criteria,
        }));
    }
    Ok(out)
}

fn convert_events(xml: &str) -> Result<Vec<V>, String> {
    let doc = Document::parse(xml).map_err(|e| e.to_string())?;
    Ok(doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "event")
        .map(|node| {
            json!({
                "migration_id": node.attribute("identifier"),
                "title": text_val(node, "title"),
                "description": text_val(node, "description"),
                "start_at": time_val(node, "start_at"),
                "end_at": time_val(node, "end_at"),
                "all_day_date": time_val(node, "all_day_date"),
                "all_day": bool_val(node, "all_day").unwrap_or(false),
                "rrule": text_val(node, "rrule"),
                "series_uuid": text_val(node, "series_uuid"),
                "series_head": text_val(node, "series_head"),
                "blackout_date": bool_val(node, "blackout_date").unwrap_or(false),
            })
        })
        .collect())
}

fn convert_late_policy(xml: &str) -> Result<V, String> {
    let doc = Document::parse(xml).map_err(|e| e.to_string())?;
    let Some(lp) = desc(doc.root_element(), "late_policy").or_else(|| {
        if doc.root_element().tag_name().name() == "late_policy" {
            Some(doc.root_element())
        } else {
            None
        }
    }) else {
        return Ok(json!({}));
    };
    Ok(json!({
        "migration_id": lp.attribute("identifier"),
        "missing_submission_deduction_enabled": bool_val(lp, "missing_submission_deduction_enabled"),
        "missing_submission_deduction": text_val(lp, "missing_submission_deduction"),
        "late_submission_deduction_enabled": bool_val(lp, "late_submission_deduction_enabled"),
        "late_submission_deduction": text_val(lp, "late_submission_deduction"),
        "late_submission_interval": text_val(lp, "late_submission_interval"),
        "late_submission_minimum_percent_enabled": bool_val(lp, "late_submission_minimum_percent_enabled"),
        "late_submission_minimum_percent": text_val(lp, "late_submission_minimum_percent"),
    }))
}

fn convert_blueprint_settings(xml: &str) -> Result<V, String> {
    let doc = Document::parse(xml).map_err(|e| e.to_string())?;
    let Some(bs) = desc(doc.root_element(), "blueprint_settings").or_else(|| {
        if doc.root_element().tag_name().name() == "blueprint_settings" {
            Some(doc.root_element())
        } else {
            None
        }
    }) else {
        return Ok(json!({}));
    };
    let mut restrictions = Map::new();
    if let Some(r_parent) = child(bs, "restrictions") {
        for r in r_parent
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "restriction")
        {
            let (ctype, map) = parse_restriction_node(r);
            if let Some(ct) = ctype {
                restrictions.insert(ct, V::Object(map));
            }
        }
    }
    let mut items = Vec::new();
    if let Some(i_parent) = child(bs, "restricted_items") {
        for it in i_parent
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "item")
        {
            let (ctype, rmap) = child(it, "restriction")
                .map(parse_restriction_node)
                .unwrap_or((None, Map::new()));
            items.push(json!({
                "migration_id": it.attribute("identifierref"),
                "content_type": ctype,
                "restrictions": V::Object(rmap),
                "use_default_restrictions": bool_val(it, "use_default_restrictions").unwrap_or(true),
            }));
        }
    }
    Ok(json!({
        "use_default_restrictions_by_type": bool_val(bs, "use_default_restrictions_by_type").unwrap_or(false),
        "restrictions": V::Object(restrictions),
        "restricted_items": items,
    }))
}

fn parse_restriction_node(node: Node<'_, '_>) -> (Option<String>, Map<String, V>) {
    let mut ctype = None;
    let mut map = Map::new();
    for attr in node.attributes() {
        if attr.name() == "content_type" {
            ctype = Some(attr.value().to_string());
        } else {
            let b = matches!(attr.value(), "true" | "1" | "yes" | "on");
            map.insert(attr.name().to_string(), json!(b));
        }
    }
    (ctype, map)
}

fn convert_context_info(xml: &str) -> Result<V, String> {
    let doc = Document::parse(xml).map_err(|e| e.to_string())?;
    let node = doc.root_element();
    Ok(json!({
        "course_id": text_val(node, "course_id"),
        "course_name": text_val(node, "course_name"),
        "root_account_id": text_val(node, "root_account_id"),
        "root_account_uuid": text_val(node, "root_account_uuid"),
        "root_account_name": text_val(node, "root_account_name"),
        "canvas_domain": text_val(node, "canvas_domain"),
    }))
}

fn convert_canvas_wikis(archive: &ArchiveContents) -> Result<Vec<V>, String> {
    let mut wikis = Vec::new();
    for (path, bytes) in &archive.files {
        if !path.starts_with("wiki_content/") {
            continue;
        }
        let base = path.rsplit('/').next().unwrap_or(path);
        let is_json = base.ends_with(".json");
        let url_name = base
            .trim_end_matches(".html")
            .trim_end_matches(".json")
            .to_string();
        let (title, body, meta, block_editor) = if is_json {
            let val: V = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
            let title = val.get("title").and_then(V::as_str).map(String::from);
            let be = val.get("block_editor").cloned();
            let mut m = BTreeMap::new();
            if let Some(obj) = val.get("meta").and_then(V::as_object) {
                for (k, v) in obj {
                    if let Some(s) = v.as_str() {
                        m.insert(k.clone(), s.to_string());
                    }
                }
            }
            (title, None, m, be)
        } else {
            let html = String::from_utf8_lossy(bytes);
            let (t, b, m) = parse_html_title_body_meta(&html);
            (t, Some(b), m, None)
        };
        let mut wf = meta.get("workflow_state").cloned();
        if meta.get("hide_from_students").map(String::as_str) == Some("true")
            && matches!(wf.as_deref(), None | Some("active"))
        {
            wf = Some("unpublished".to_string());
        }
        let assignment = if let Some(asg_id) = meta.get("assignment_identifier") {
            let overrides: V = meta
                .get("assignment_overrides")
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or_else(|| json!([]));
            json!({
                "migration_id": asg_id,
                "submission_types": "wiki_page",
                "only_visible_to_overrides": meta.get("only_visible_to_overrides").map(String::as_str) == Some("true"),
                "assignment_overrides": overrides,
            })
        } else {
            V::Null
        };
        let mut w = json!({
            "title": title,
            "migration_id": meta.get("identifier"),
            "editing_roles": meta.get("editing_roles"),
            "notify_of_update": meta.get("notify_of_update").map(String::as_str) == Some("true"),
            "workflow_state": wf,
            "front_page": meta.get("front_page").map(String::as_str) == Some("true"),
            "url_name": url_name,
            "assignment": assignment,
            "todo_date": meta.get("todo_date"),
            "publish_at": meta.get("publish_at"),
            "unlock_at": meta.get("unlock_at"),
            "lock_at": meta.get("lock_at"),
        });
        if let Some(b) = body {
            w["text"] = json!(b);
        }
        if let Some(be) = block_editor {
            w["block_editor"] = be;
        }
        wikis.push(w);
    }
    Ok(wikis)
}

fn convert_canvas_assignments(
    manifest_doc: &Document<'_>,
    archive: &ArchiveContents,
    checkpoints_enabled: bool,
) -> Result<Vec<V>, String> {
    let mut assignments = Vec::new();
    // 1. CC 1.3 assignment_xmlv1p0 resources
    for res in manifest_doc.descendants().filter(|n| {
        n.is_element()
            && n.tag_name().name() == "resource"
            && n.attribute("type")
                .is_some_and(|t| t.starts_with("assignment") || t == "assignment_xmlv1p0")
    }) {
        let Some(mig_id) = res.attribute("identifier") else {
            continue;
        };
        let href = res.attribute("href").or_else(|| {
            res.children()
                .find(|c| c.is_element() && c.tag_name().name() == "file")
                .and_then(|c| c.attribute("href"))
        });
        let Some(href) = href else { continue };
        let Some(xml) = archive.get_text(href) else {
            continue;
        };
        let doc = Document::parse(&xml).map_err(|e| e.to_string())?;
        let root = doc.root_element();
        let mut asmnt = json!({ "migration_id": mig_id });
        parse_cc_assignment_data(&mut asmnt, root, true, None);
        if let Some(ext_node) = child(root, "extensions").and_then(|e| child(e, "assignment")) {
            parse_canvas_assignment_data(ext_node, None, &mut asmnt, checkpoints_enabled);
        }
        assignments.push(asmnt);
    }
    // 2. Canvas learning-application-resource with assignment_settings.xml
    for res in manifest_doc.descendants().filter(|n| {
        n.is_element()
            && n.tag_name().name() == "resource"
            && n.attribute("type")
                .is_some_and(|t| t.ends_with("learning-application-resource"))
    }) {
        let meta_href = res.children().find_map(|c| {
            (c.is_element() && c.tag_name().name() == "file")
                .then(|| c.attribute("href"))
                .flatten()
                .filter(|h| h.ends_with("assignment_settings.xml"))
        });
        let Some(meta_href) = meta_href else { continue };
        let html_href = res.children().find_map(|c| {
            (c.is_element() && c.tag_name().name() == "file")
                .then(|| c.attribute("href"))
                .flatten()
                .filter(|h| h.ends_with(".html"))
        });
        let Some(meta_xml) = archive.get_text(meta_href) else {
            continue;
        };
        let meta_doc = Document::parse(&meta_xml).map_err(|e| e.to_string())?;
        let meta_root = meta_doc.root_element();
        let html_text = html_href.and_then(|h| archive.get_text(h));
        let mig_id = meta_root
            .attribute("identifier")
            .or_else(|| res.attribute("identifier"))
            .unwrap_or_default()
            .to_string();
        if let Some(existing) = assignments
            .iter_mut()
            .find(|a| a.get("migration_id").and_then(V::as_str) == Some(mig_id.as_str()))
        {
            parse_canvas_assignment_data(
                meta_root,
                html_text.as_deref(),
                existing,
                checkpoints_enabled,
            );
            parse_canvas_new_quiz_assignment_data(meta_root, existing);
        } else {
            let mut asmnt = json!({ "migration_id": mig_id });
            parse_canvas_assignment_data(
                meta_root,
                html_text.as_deref(),
                &mut asmnt,
                checkpoints_enabled,
            );
            parse_canvas_new_quiz_assignment_data(meta_root, &mut asmnt);
            assignments.push(asmnt);
        }
    }
    Ok(assignments)
}

fn parse_cc_assignment_data(
    asmnt: &mut V,
    root: Node<'_, '_>,
    is_canvas: bool,
    url_replacer: Option<&dyn Fn(&str) -> String>,
) {
    let mut desc_str = text_val(root, "text").unwrap_or_default();
    if !is_canvas {
        if let Some(rep) = url_replacer {
            desc_str = rep(&desc_str);
        }
    }
    asmnt["instructor_description"] = json!(text_val(root, "instructor_text"));
    if let Some(t) = text_val(root, "title") {
        asmnt["title"] = json!(t);
    }
    if let Some(g_node) = child(root, "gradable") {
        asmnt["gradable"] = json!(g_node.text().unwrap_or_default().trim() == "true");
        if let Some(pts) = g_node.attribute("points_possible").and_then(|p| p.parse::<f64>().ok()) {
            asmnt["grading_type"] = json!("points");
            asmnt["points_possible"] = json!(pts);
        }
    }
    if let Some(sf) = child(root, "submission_formats") {
        let mut types = Vec::new();
        for f in sf
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "format")
        {
            if let Some(t) = f.attribute("type") {
                let mapped = match t {
                    "text" | "html" => "online_text_entry",
                    "url" => "online_url",
                    "file" => "online_upload",
                    other => other,
                };
                if !types.contains(&mapped) {
                    types.push(mapped);
                }
            }
        }
        if !types.is_empty() {
            asmnt["submission_types"] = json!(types.join(","));
        }
    }
    // Note: CC::Importer::Standard::AssignmentConverter always appends `\n<ul>...\n</ul>`
    desc_str.push_str("\n<ul>");
    for att in root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "attachment")
    {
        if let Some(href) = att.attribute("href") {
            let url = canvas_web_core::redirect::html_escape(href);
            let base = href.rsplit('/').next().unwrap_or(href);
            desc_str.push_str(&format!("\n<li><a href=\"{url}\">{base}</a>"));
        }
    }
    desc_str.push_str("\n</ul>");
    asmnt["description"] = json!(desc_str);
}

fn parse_canvas_assignment_data(
    meta: Node<'_, '_>,
    html_text: Option<&str>,
    asmnt: &mut V,
    checkpoints_enabled: bool,
) {
    if let Some(html) = html_text {
        let (_, body, _) = parse_html_title_body_meta(html);
        asmnt["description"] = json!(body);
    }
    if asmnt.get("migration_id").is_none_or(V::is_null) {
        if let Some(id) = meta.attribute("identifier") {
            asmnt["migration_id"] = json!(id);
        }
    }
    for (dst, tag) in [
        ("assignment_group_migration_id", "assignment_group_identifierref"),
        ("grading_standard_migration_id", "grading_standard_identifierref"),
        ("group_category", "group_category"),
        ("grading_standard_id", "grading_standard_external_identifier"),
        ("rubric_migration_id", "rubric_identifierref"),
        ("rubric_id", "rubric_external_identifier"),
        ("quiz_migration_id", "quiz_identifierref"),
    ] {
        asmnt[dst] = json!(text_val(meta, tag));
    }
    if child(meta, "workflow_state").is_some() {
        asmnt["workflow_state"] = json!(text_val(meta, "workflow_state"));
    }
    if child(meta, "external_tool_identifierref").is_some() {
        asmnt["external_tool_migration_id"] = json!(text_val(meta, "external_tool_identifierref"));
    }
    if child(meta, "external_tool_external_identifier").is_some() {
        asmnt["external_tool_id"] = json!(text_val(meta, "external_tool_external_identifier"));
    }
    if child(meta, "resource_link_lookup_uuid").is_some() {
        asmnt["resource_link_lookup_uuid"] = json!(text_val(meta, "resource_link_lookup_uuid"));
    }
    if let Some(ts) = child(meta, "tool_setting") {
        if let Some(tp) = desc(ts, "tool_proxy") {
            let mut custom = Map::new();
            if let Some(cn) = child(ts, "custom") {
                for p in cn.children().filter(|n| n.is_element() && n.tag_name().name() == "property") {
                    if let Some(k) = p.attribute("name") {
                        custom.insert(k.to_string(), json!(p.text().unwrap_or_default()));
                    }
                }
            }
            let mut custom_params = Map::new();
            if let Some(cn) = child(ts, "custom_parameters") {
                for p in cn.children().filter(|n| n.is_element() && n.tag_name().name() == "property") {
                    if let Some(k) = p.attribute("name") {
                        custom_params.insert(k.to_string(), json!(p.text().unwrap_or_default()));
                    }
                }
            }
            asmnt["tool_setting"] = json!({
                "product_code": tp.attribute("product_code"),
                "vendor_code": tp.attribute("vendor_code"),
                "custom": V::Object(custom),
                "custom_parameters": V::Object(custom_params),
            });
        }
    }
    if let Some(src) = child(meta, "saved_rubric_comments") {
        let mut by_crit: Map<String, V> = Map::new();
        for c in src.children().filter(|n| n.is_element() && n.tag_name().name() == "comment") {
            if let Some(cid) = c.attribute("criterion_id") {
                let entry = by_crit.entry(cid.to_string()).or_insert_with(|| json!([]));
                if let Some(arr) = entry.as_array_mut() {
                    arr.push(json!(c.text().unwrap_or_default().trim()));
                }
            }
        }
        if !by_crit.is_empty() {
            asmnt["saved_rubric_comments"] = V::Object(by_crit);
        }
    }
    if let Some(sdt) = child(meta, "similarity_detection_tool") {
        let mut m = Map::new();
        for attr in sdt.attributes() {
            m.insert(attr.name().to_string(), json!(attr.value()));
        }
        asmnt["similarity_detection_tool"] = V::Object(m);
    }
    if let Some(lci) = text_val(meta, "lti_context_id").filter(|s| !s.is_empty()) {
        asmnt["lti_context_id"] = json!(lci);
    }
    if let Some(aps) = child(meta, "asset_processors") {
        let mut list = Vec::new();
        for ap in aps.children().filter(|n| n.is_element() && n.tag_name().name() == "asset_processor") {
            let mut m = Map::new();
            if let Some(id) = ap.attribute("identifier") {
                m.insert("migration_id".into(), json!(id));
            }
            for f in ["url", "title", "text", "custom", "icon", "window", "iframe", "report", "context_external_tool_url"] {
                if let Some(v) = text_val(ap, f).filter(|s| !s.is_empty()) {
                    m.insert(f.into(), json!(v));
                }
            }
            if let Some(gid) = int_val(ap, "context_external_tool_global_id") {
                m.insert("context_external_tool_global_id".into(), json!(gid));
            }
            list.push(V::Object(m));
        }
        if !list.is_empty() {
            asmnt["asset_processors"] = V::Array(list);
        }
    }
    for key in [
        "title",
        "allowed_extensions",
        "grading_type",
        "submission_types",
        "external_tool_url",
        "external_tool_data_json",
        "external_tool_link_settings_json",
        "turnitin_settings",
        "time_zone_edited",
    ] {
        if let Some(v) = text_val(meta, key) {
            asmnt[key] = json!(v);
        }
    }
    for key in [
        "turnitin_enabled",
        "vericite_enabled",
        "peer_reviews",
        "automatic_peer_reviews",
        "anonymous_peer_reviews",
        "freeze_on_copy",
        "grade_group_students_individually",
        "external_tool_new_tab",
        "rubric_hide_points",
        "rubric_hide_outcome_results",
        "rubric_use_for_grading",
        "rubric_hide_score_total",
        "has_group_category",
        "omit_from_final_grade",
        "hide_in_gradebook",
        "intra_group_peer_reviews",
        "only_visible_to_overrides",
        "post_to_sis",
        "moderated_grading",
        "grader_comments_visible_to_graders",
        "anonymous_grading",
        "graders_anonymous_to_graders",
        "grader_names_visible_to_final_grader",
        "anonymous_instructor_annotations",
    ] {
        if let Some(v) = bool_val(meta, key) {
            asmnt[key] = json!(v);
        }
    }
    for key in ["due_at", "lock_at", "unlock_at", "peer_reviews_due_at"] {
        asmnt[key] = json!(time_val(meta, key));
    }
    if let Some(pts) = float_val(meta, "points_possible") {
        asmnt["points_possible"] = json!(pts);
    }
    for key in ["position", "allowed_attempts", "peer_review_count", "grader_count"] {
        asmnt[key] = json!(int_val(meta, key));
    }
    if let Some(ov_parent) = child(meta, "assignment_overrides") {
        let overrides = parse_assignment_overrides(ov_parent);
        if !overrides.is_empty() {
            asmnt["assignment_overrides"] = V::Array(overrides);
        }
    }
    if let Some(pp) = child(meta, "post_policy") {
        asmnt["post_policy"] = json!({
            "post_manually": bool_val(pp, "post_manually").unwrap_or(false),
        });
    }
    if let Some(lis) = child(meta, "line_items") {
        let items: Vec<V> = lis
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "line_item")
            .map(|li| {
                let mut m = Map::new();
                if let Some(v) = int_val(li, "client_id") { m.insert("client_id".into(), json!(v)); }
                if let Some(v) = bool_val(li, "coupled") { m.insert("coupled".into(), json!(v)); }
                if let Some(v) = text_val(li, "extensions") { m.insert("extensions".into(), json!(v)); }
                if let Some(v) = text_val(li, "label") { m.insert("label".into(), json!(v)); }
                if let Some(v) = text_val(li, "resource_id") { m.insert("resource_id".into(), json!(v)); }
                if let Some(v) = float_val(li, "score_maximum") { m.insert("score_maximum".into(), json!(v)); }
                if let Some(v) = text_val(li, "tag") { m.insert("tag".into(), json!(v)); }
                V::Object(m)
            })
            .collect();
        asmnt["line_items"] = V::Array(items);
    }
    if child(meta, "annotatable_attachment_migration_id").is_some() {
        asmnt["annotatable_attachment_migration_id"] =
            json!(text_val(meta, "annotatable_attachment_migration_id"));
    }
    if checkpoints_enabled {
        if let Some(subs) = child(meta, "sub_assignments") {
            let sub_list: Vec<V> = subs
                .children()
                .filter(|n| n.is_element() && n.tag_name().name() == "sub_assignment")
                .map(|sn| {
                    let mut sub = json!({});
                    parse_canvas_assignment_data(sn, None, &mut sub, checkpoints_enabled);
                    sub["tag"] = json!(sn.attribute("tag"));
                    sub
                })
                .collect();
            asmnt["sub_assignments"] = V::Array(sub_list);
        }
    }
}

fn parse_canvas_new_quiz_assignment_data(meta: Node<'_, '_>, asmnt: &mut V) {
    for key in ["new_quizzes_type", "new_quizzes_anonymous_participants"] {
        if let Some(v) = text_val(meta, key) {
            asmnt[key] = json!(v);
        }
    }
}

fn parse_assignment_overrides(ov_parent: Node<'_, '_>) -> Vec<V> {
    ov_parent
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "override")
        .map(|ov| {
            let mut m = Map::new();
            m.insert("set_type".into(), json!(ov.attribute("set_type")));
            m.insert("set_id".into(), json!(ov.attribute("set_id")));
            m.insert("title".into(), json!(ov.attribute("title")));
            for field in ["due_at", "unlock_at", "lock_at"] {
                if let Some(v) = ov.attribute(field) {
                    m.insert(field.into(), json!(v));
                }
            }
            V::Object(m)
        })
        .collect()
}

fn convert_canvas_topics_and_announcements(
    manifest_doc: &Document<'_>,
    archive: &ArchiveContents,
    checkpoints_enabled: bool,
) -> Result<(Vec<V>, Vec<V>), String> {
    let mut topics = Vec::new();
    let mut announcements = Vec::new();
    let mut res_by_id: HashMap<String, Node<'_, '_>> = HashMap::new();
    for res in manifest_doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "resource")
    {
        if let Some(id) = res.attribute("identifier") {
            res_by_id.insert(id.to_string(), res);
        }
    }
    for res in manifest_doc.descendants().filter(|n| {
        n.is_element()
            && n.tag_name().name() == "resource"
            && n.attribute("type") == Some("imsdt_xmlv1p1")
    }) {
        let Some(cc_href) = res
            .children()
            .find(|c| c.is_element() && c.tag_name().name() == "file")
            .and_then(|c| c.attribute("href"))
        else {
            continue;
        };
        let Some(cc_xml) = archive.get_text(cc_href) else {
            continue;
        };
        let cc_doc = Document::parse(&cc_xml).map_err(|e| e.to_string())?;
        let cc_id = res.attribute("identifier").map(String::from);
        let canvas_id = res
            .children()
            .find(|c| c.is_element() && c.tag_name().name() == "dependency")
            .and_then(|c| c.attribute("identifierref"))
            .map(String::from);
        let meta_xml = canvas_id.as_deref().and_then(|cid| {
            let meta_res = res_by_id.get(cid)?;
            let href = meta_res
                .children()
                .find(|c| c.is_element() && c.tag_name().name() == "file")
                .and_then(|c| c.attribute("href"))?;
            archive.get_text(href)
        });
        let meta_doc = meta_xml
            .as_deref()
            .map(Document::parse)
            .transpose()
            .map_err(|e| e.to_string())?;

        let mut topic = json!({
            "description": text_val(cc_doc.root_element(), "text"),
            "title": text_val(cc_doc.root_element(), "title"),
            "migration_id": canvas_id.or(cc_id),
        });
        if let Some(mdoc) = meta_doc {
            let m = mdoc.root_element();
            topic["migration_id"] = json!(text_val(m, "topic_id"));
            topic["title"] = json!(text_val(m, "title"));
            topic["type"] = json!(text_val(m, "type"));
            topic["discussion_type"] = json!(text_val(m, "discussion_type"));
            topic["pinned"] = json!(bool_val(m, "pinned"));
            topic["require_initial_post"] = json!(bool_val(m, "require_initial_post"));
            topic["external_feed_migration_id"] = json!(text_val(m, "external_feed_identifierref"));
            topic["attachment_migration_id"] = json!(text_val(m, "attachment_identifierref"));
            topic["posted_at"] = json!(time_val(m, "posted_at"));
            topic["delayed_post_at"] = json!(time_val(m, "delayed_post_at"));
            topic["lock_at"] = json!(time_val(m, "lock_at"));
            topic["sort_order"] = json!(text_val(m, "sort_order"));
            topic["position"] = json!(int_val(m, "position"));
            if let Some(wf) = text_val(m, "workflow_state").filter(|s| !s.is_empty()) {
                topic["workflow_state"] = json!(wf);
            }
            topic["group_category"] = json!(text_val(m, "group_category"));
            topic["todo_date"] = json!(time_val(m, "todo_date"));
            for flag in [
                "has_group_category",
                "allow_rating",
                "only_graders_can_rate",
                "sort_by_rating",
                "locked",
                "is_anonymous_author",
                "sort_order_locked",
                "expanded",
                "expanded_locked",
            ] {
                if let Some(v) = bool_val(m, flag) {
                    topic[flag] = json!(v);
                }
            }
            if let Some(an) = child(m, "assignment") {
                let mut a = json!({});
                parse_canvas_assignment_data(an, None, &mut a, checkpoints_enabled);
                topic["assignment"] = a;
            }
            topic["anonymous_state"] = json!(text_val(m, "anonymous_state"));
            if checkpoints_enabled {
                if let Some(cnt) = int_val(m, "reply_to_entry_required_count") {
                    topic["reply_to_entry_required_count"] = json!(cnt);
                }
            }
        }
        if topic.get("type").and_then(V::as_str) == Some("announcement") {
            announcements.push(topic);
        } else {
            topics.push(topic);
        }
    }
    Ok((topics, announcements))
}

fn convert_blti_resources(manifest_doc: &Document<'_>, archive: &ArchiveContents) -> Vec<V> {
    let mut tools = Vec::new();
    for res in manifest_doc.descendants().filter(|n| {
        n.is_element()
            && n.tag_name().name() == "resource"
            && n.attribute("type")
                .is_some_and(|t| t == "imsbasiclti_xmlv1p0" || t.starts_with("imsbasiclti"))
    }) {
        let Some(mig_id) = res.attribute("identifier") else {
            continue;
        };
        // Skip LTI 1.3 resource links (`lti_resource_links/*.xml`)
        if res
            .attribute("type")
            .is_some_and(|t| t.ends_with("imsbasiclti_xmlv1p3"))
        {
            continue;
        }
        let href = res.attribute("href").or_else(|| {
            res.children()
                .find(|c| c.is_element() && c.tag_name().name() == "file")
                .and_then(|c| c.attribute("href"))
        });
        let doc_xml = href.and_then(|h| archive.get_text(h));
        let tool = if let Some(xml) = doc_xml {
            Document::parse(&xml)
                .ok()
                .map(|d| parse_blti_link(d.root_element()))
        } else {
            // Flat manifest inline `<cartridge_basiclti_link>`
            desc(res, "cartridge_basiclti_link").map(parse_blti_link)
        };
        if let Some(mut t) = tool {
            t["migration_id"] = json!(mig_id);
            tools.push(t);
        }
    }
    tools
}

fn parse_blti_link(root: Node<'_, '_>) -> V {
    let link = if root.tag_name().name() == "cartridge_basiclti_link" {
        root
    } else {
        desc(root, "cartridge_basiclti_link").unwrap_or(root)
    };
    let description = text_val(link, "description");
    let title = text_val(link, "title");
    let url = text_val(link, "secure_launch_url").or_else(|| text_val(link, "launch_url"));
    let custom_fields = child(link, "custom")
        .map(parse_blti_custom_properties)
        .unwrap_or_else(Map::new);
    let mut tool = json!({
        "description": description,
        "title": title,
        "url": url,
        "custom_fields": V::Object(custom_fields),
    });
    let mut extensions = Vec::new();
    for ext_node in link
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "extensions")
    {
        let platform = ext_node.attribute("platform").unwrap_or_default();
        let mut props = parse_blti_custom_properties(ext_node);
        if platform == "canvas.instructure.com" {
            for k in [
                "privacy_level",
                "not_selectable",
                "domain",
                "consumer_key",
                "shared_secret",
                "tool_id",
                "lti_version",
            ] {
                if let Some(v) = props.remove(k) {
                    tool[k] = v;
                }
            }
            if let Some(outcome) = props.remove("outcome") {
                if let Some(pts) = outcome.as_str().and_then(|s| s.parse::<f64>().ok()) {
                    tool["assignment_points_possible"] = json!(pts);
                }
            }
            tool["settings"] = V::Object(props);
        } else {
            extensions.push(json!({
                "platform": platform,
                "custom_fields": V::Object(props),
            }));
        }
    }
    if !extensions.is_empty() {
        tool["extensions"] = V::Array(extensions);
    }
    if let Some(icon) = text_val(link, "icon") {
        if tool.get("settings").is_none() || !tool["settings"].is_object() {
            tool["settings"] = json!({});
        }
        tool["settings"]["icon_url"] = json!(icon);
    }
    tool
}

fn parse_blti_custom_properties(node: Node<'_, '_>) -> Map<String, V> {
    let mut props = Map::new();
    for c in node.children().filter(Node::is_element) {
        match c.tag_name().name() {
            "property" => {
                if let Some(name) = c.attribute("name") {
                    props.insert(name.to_string(), json!(c.text().unwrap_or_default().trim()));
                }
            }
            "options" => {
                if let Some(name) = c.attribute("name") {
                    props.insert(name.to_string(), V::Object(parse_blti_custom_properties(c)));
                }
            }
            "custom" => {
                props.insert(
                    "custom_fields".to_string(),
                    V::Object(parse_blti_custom_properties(c)),
                );
            }
            _ => {}
        }
    }
    props
}

fn convert_lti_context_controls(xml: &str) -> Result<Vec<V>, String> {
    let doc = Document::parse(xml).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for ctrl in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "lti_context_control")
    {
        let Some(avail) = bool_val(ctrl, "available") else {
            continue;
        };
        let Some(dep_id) = text_val(ctrl, "deployment_migration_id").filter(|s| !s.is_empty()) else {
            continue;
        };
        out.push(json!({
            "migration_id": ctrl.attribute("identifier"),
            "available": avail,
            "deployment_migration_id": dep_id,
        }));
    }
    Ok(out)
}

fn convert_tool_profiles(manifest_doc: &Document<'_>, archive: &ArchiveContents) -> Vec<V> {
    let mut out = Vec::new();
    for res in manifest_doc.descendants().filter(|n| {
        n.is_element()
            && n.tag_name().name() == "resource"
            && n.attribute("type") == Some("tool_profile")
    }) {
        let Some(href) = res
            .children()
            .find(|c| c.is_element() && c.tag_name().name() == "file")
            .and_then(|c| c.attribute("href"))
        else {
            continue;
        };
        let Some(bytes) = archive.get_bytes(href) else {
            continue;
        };
        if let Ok(mut val) = serde_json::from_slice::<V>(bytes) {
            val["resource_href"] = json!(href);
            val["migration_id"] = json!(res.attribute("identifier"));
            out.push(val);
        }
    }
    out
}

fn convert_lti_resource_links(manifest_doc: &Document<'_>, archive: &ArchiveContents) -> Vec<V> {
    let mut out = Vec::new();
    for res in manifest_doc.descendants().filter(|n| {
        n.is_element()
            && n.tag_name().name() == "resource"
            && n.attribute("type")
                .is_some_and(|t| t.ends_with("imsbasiclti_xmlv1p3"))
    }) {
        let Some(id) = res.attribute("identifier") else {
            continue;
        };
        let suffix = format!("lti_resource_links/{id}.xml");
        let Some(href) = res.children().find_map(|c| {
            (c.is_element() && c.tag_name().name() == "file")
                .then(|| c.attribute("href"))
                .flatten()
                .filter(|h| h.ends_with(&suffix))
        }) else {
            continue;
        };
        let Some(xml) = archive.get_text(href) else {
            continue;
        };
        let Ok(doc) = Document::parse(&xml) else {
            continue;
        };
        let root = doc.root_element();
        let launch_url = desc_text(root, "launch_url").or_else(|| desc_text(root, "secure_launch_url"));
        let Some(launch_url) = launch_url else {
            continue;
        };
        let mut custom = Map::new();
        if let Some(cn) = desc(root, "custom") {
            for p in cn
                .descendants()
                .filter(|n| n.is_element() && n.tag_name().name() == "property")
            {
                if let Some(k) = p.attribute("name").filter(|k| !k.is_empty()) {
                    let raw = p.text().unwrap_or_default();
                    let val = match raw {
                        "true" => json!(true),
                        "false" => json!(false),
                        other => json!(other),
                    };
                    custom.insert(k.to_string(), val);
                }
            }
        }
        let mut lookup_uuid = None;
        let mut resource_link_url = None;
        let mut assignment_migration_id = None;
        if let Some(en) = desc(root, "extensions") {
            for p in en
                .descendants()
                .filter(|n| n.is_element() && n.tag_name().name() == "property")
            {
                let v = p.text().unwrap_or_default().to_string();
                match p.attribute("name") {
                    Some("lookup_uuid") => lookup_uuid = Some(v),
                    Some("resource_link_url") => resource_link_url = Some(v),
                    Some("assignment_migration_id") => assignment_migration_id = Some(v),
                    _ => {}
                }
            }
        }
        out.push(json!({
            "custom": V::Object(custom),
            "launch_url": launch_url,
            "lookup_uuid": lookup_uuid,
            "resource_link_url": resource_link_url,
            "assignment_migration_id": assignment_migration_id,
        }));
    }
    out
}

fn convert_canvas_file_map(
    manifest_doc: &Document<'_>,
    archive: &ArchiveContents,
) -> Result<(Map<String, V>, Option<Vec<String>>, Option<Vec<String>>), String> {
    let mut file_map = Map::new();
    for res in manifest_doc.descendants().filter(|n| {
        n.is_element()
            && n.tag_name().name() == "resource"
            && n.attribute("type") == Some("webcontent")
            && n.attribute("href")
                .is_some_and(|h| h.starts_with("web_resources/"))
    }) {
        let Some(id) = res.attribute("identifier") else {
            continue;
        };
        let href = res.attribute("href").unwrap_or_default();
        let path_name = href.strip_prefix("web_resources/").unwrap_or(href);
        let file_name = path_name.rsplit('/').next().unwrap_or(path_name);
        file_map.insert(
            id.to_string(),
            json!({
                "migration_id": id,
                "path_name": path_name,
                "file_name": file_name,
                "type": "FILE_TYPE",
            }),
        );
    }
    let mut hidden_folders = None;
    let mut locked_folders = None;
    if let Some(meta_xml) = archive.get_text("course_settings/files_meta.xml") {
        let doc = Document::parse(&meta_xml).map_err(|e| e.to_string())?;
        if let Some(folders) = desc(doc.root_element(), "folders") {
            let mut hf = Vec::new();
            let mut lf = Vec::new();
            for f in folders
                .children()
                .filter(|n| n.is_element() && n.tag_name().name() == "folder")
            {
                if let Some(p) = f.attribute("path") {
                    if bool_val(f, "hidden").unwrap_or(false) {
                        hf.push(p.to_string());
                    }
                    if bool_val(f, "locked").unwrap_or(false) {
                        lf.push(p.to_string());
                    }
                }
            }
            hidden_folders = Some(hf);
            locked_folders = Some(lf);
        }
        if let Some(files_node) = desc(doc.root_element(), "files") {
            for f in files_node
                .children()
                .filter(|n| n.is_element() && n.tag_name().name() == "file")
            {
                let Some(id) = f.attribute("identifier") else {
                    continue;
                };
                let Some(entry) = file_map.get_mut(id) else {
                    continue;
                };
                if bool_val(f, "hidden").unwrap_or(false) {
                    entry["hidden"] = json!(true);
                }
                if bool_val(f, "locked").unwrap_or(false) {
                    entry["locked"] = json!(true);
                }
                if let Some(cat) = text_val(f, "category") {
                    entry["category"] = json!(cat);
                }
                if let Some(u) = time_val(f, "unlock_at") {
                    entry["unlock_at"] = json!(u);
                }
                if let Some(l) = time_val(f, "lock_at") {
                    entry["lock_at"] = json!(l);
                }
                if let Some(dn) = text_val(f, "display_name") {
                    entry["display_name"] = json!(dn);
                }
                if let Some(ur) = child(f, "usage_rights") {
                    let mut m = Map::new();
                    m.insert(
                        "use_justification".into(),
                        json!(ur.attribute("use_justification")),
                    );
                    if let Some(lc) = text_val(ur, "legal_copyright") {
                        m.insert("legal_copyright".into(), json!(lc));
                    }
                    if let Some(lic) = text_val(ur, "license") {
                        m.insert("license".into(), json!(lic));
                    }
                    entry["usage_rights"] = V::Object(m);
                }
            }
        }
    }
    Ok((file_map, hidden_folders, locked_folders))
}

fn convert_media_tracks(xml: &str) -> Result<V, String> {
    let doc = Document::parse(xml).map_err(|e| e.to_string())?;
    let mut track_map = Map::new();
    for media in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "media")
    {
        let Some(fid) = media.attribute("identifierref") else {
            continue;
        };
        let tracks: Vec<V> = media
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "track")
            .map(|t| {
                json!({
                    "migration_id": t.attribute("identifierref"),
                    "kind": t.attribute("kind"),
                    "locale": t.attribute("locale"),
                    "content": t.text().unwrap_or_default(),
                })
            })
            .collect();
        track_map.insert(fid.to_string(), V::Array(tracks));
    }
    Ok(V::Object(track_map))
}

fn post_process_canvas_assessments(
    manifest_doc: &Document<'_>,
    archive: &ArchiveContents,
    quizzes: &mut [V],
) {
    let mut meta_by_path: HashMap<String, String> = HashMap::new();
    for res in manifest_doc.descendants().filter(|n| {
        n.is_element()
            && n.tag_name().name() == "resource"
            && n.attribute("type")
                .is_some_and(|t| t.ends_with("learning-application-resource"))
    }) {
        for f in res
            .children()
            .filter(|c| c.is_element() && c.tag_name().name() == "file")
        {
            if let Some(href) = f.attribute("href").filter(|h| h.ends_with("assessment_meta.xml")) {
                if let Some(xml) = archive.get_text(href) {
                    meta_by_path.insert(href.to_string(), xml);
                }
            }
        }
    }
    for quiz in quizzes.iter_mut() {
        let Some(mid) = quiz.get("migration_id").and_then(V::as_str) else {
            continue;
        };
        let expected_path = format!("{mid}/assessment_meta.xml");
        let Some(xml) = meta_by_path.get(&expected_path) else {
            continue;
        };
        let Ok(doc) = Document::parse(xml) else {
            continue;
        };
        let root = doc.root_element();
        for key in [
            "title",
            "description",
            "access_code",
            "ip_filter",
            "quiz_type",
            "scoring_policy",
            "hide_results",
            "lockdown_browser_monitor_data",
        ] {
            if let Some(v) = text_val(root, key) {
                quiz[key] = json!(v);
            }
        }
        quiz["assignment_group_migration_id"] = json!(text_val(root, "assignment_group_identifierref"));
        quiz["points_possible"] = json!(float_val(root, "points_possible"));
        for key in [
            "lock_at",
            "unlock_at",
            "due_at",
            "show_correct_answers_at",
            "hide_correct_answers_at",
        ] {
            quiz[key] = json!(time_val(root, key));
        }
        quiz["time_limit"] = json!(int_val(root, "time_limit"));
        quiz["allowed_attempts"] = json!(int_val(root, "allowed_attempts"));
        for flag in [
            "could_be_locked",
            "anonymous_submissions",
            "show_correct_answers",
            "require_lockdown_browser",
            "require_lockdown_browser_for_results",
            "shuffle_answers",
            "disable_timer_autosubmission",
            "available",
            "cant_go_back",
            "one_question_at_a_time",
            "require_lockdown_browser_monitor",
            "one_time_results",
            "show_correct_answers_last_attempt",
            "only_visible_to_overrides",
        ] {
            if let Some(v) = bool_val(root, flag) {
                quiz[flag] = json!(v);
            }
        }
        if let Some(an) = child(root, "assignment") {
            let mut a = json!({});
            parse_canvas_assignment_data(an, None, &mut a, false);
            quiz["assignment"] = a;
        }
        if let Some(ov_parent) = child(root, "assignment_overrides") {
            let ovs = parse_assignment_overrides(ov_parent);
            if !ovs.is_empty() {
                quiz["assignment_overrides"] = V::Array(ovs);
            }
        }
    }
}

fn package_course_files_bytes(
    file_map: &Map<String, V>,
    archive: &ArchiveContents,
) -> Result<Option<Vec<u8>>, String> {
    if file_map.is_empty() {
        return Ok(None);
    }
    let mut buf = Cursor::new(Vec::new());
    let mut zw = ZipWriter::new(&mut buf);
    let zip_opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let mut added = HashSet::new();
    for val in file_map.values() {
        let Some(path_name) = val.get("path_name").and_then(V::as_str) else {
            continue;
        };
        if !added.insert(path_name.to_string()) {
            continue;
        }
        let web_path = format!("web_resources/{path_name}");
        let bytes = archive
            .get_bytes(&web_path)
            .or_else(|| archive.get_bytes(path_name));
        if let Some(data) = bytes {
            zw.start_file(path_name, zip_opts)
                .map_err(|e| e.to_string())?;
            zw.write_all(data).map_err(|e| e.to_string())?;
        }
    }
    zw.finish().map_err(|e| e.to_string())?;
    Ok(Some(buf.into_inner()))
}

// =========================================================================
// Standard Common Cartridge 1.0–1.3 Converter (`CC::Importer::Standard::Converter`)
// =========================================================================

#[derive(Debug, Clone)]
struct StdResource {
    migration_id: String,
    res_type: String,
    href: Option<String>,
    files: Vec<String>,
    intended_use: Option<String>,
    intended_user_role: Option<String>,
    preferred_resource_id: Option<String>,
    url: Option<String>,
}

fn is_supported_std_type(t: &str) -> bool {
    t.ends_with("assessment")
        || t.starts_with("assignment")
        || t.starts_with("imswl")
        || t.starts_with("imsbasiclti")
        || t.starts_with("imsdt")
        || t.contains("webcontent")
        || t.ends_with("learning-application-resource")
}

fn convert_standard_cartridge(
    archive: &ArchiveContents,
    opts: &ConvertOptions,
) -> Result<ConvertResult, String> {
    let manifest_xml = archive
        .get_text("imsmanifest.xml")
        .ok_or_else(|| "missing imsmanifest.xml".to_string())?;
    let manifest_doc = Document::parse(&manifest_xml).map_err(|e| e.to_string())?;
    let mut warnings = archive.warnings.clone();

    let mut resources: BTreeMap<String, StdResource> = BTreeMap::new();
    let mut resource_order: Vec<String> = Vec::new();
    for res in manifest_doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "resource")
    {
        let Some(id) = res.attribute("identifier") else {
            continue;
        };
        let files: Vec<String> = res
            .children()
            .filter(|c| c.is_element() && c.tag_name().name() == "file")
            .filter_map(|c| c.attribute("href").map(String::from))
            .collect();
        let preferred_resource_id = res
            .children()
            .find(|c| c.is_element() && c.tag_name().name() == "variant")
            .and_then(|c| c.attribute("identifierref"))
            .map(String::from);
        let intended_user_role = desc_text(res, "intendedEndUserRole")
            .or_else(|| {
                res.descendants()
                    .find(|n| n.is_element() && n.tag_name().name() == "intendedEndUserRole")
                    .and_then(|n| desc_text(n, "value"))
            });
        let r = StdResource {
            migration_id: id.to_string(),
            res_type: res.attribute("type").unwrap_or_default().to_string(),
            href: res.attribute("href").map(String::from),
            files,
            intended_use: res.attribute("intendeduse").map(String::from),
            intended_user_role,
            preferred_resource_id,
            url: None,
        };
        resource_order.push(id.to_string());
        resources.insert(id.to_string(), r);
    }

    // Unsupported CC 1.3 resource warnings
    for (utype, msg) in [
        ("imsapip_zipv1p0", "This package includes APIP file(s), which are not compatible with Canvas and were not included in the import."),
        ("imsiwb_iwbv1p0", "This package includes IWB file(s), which are not compatible with Canvas and were not included in the import."),
        ("idpfepub_epubv3p0", "This package includes EPub3 file(s), which are not compatible with Canvas and were not included in the import."),
    ] {
        if resources.values().any(|r| r.res_type == utype) {
            warnings.push(msg.to_string());
        }
    }
    if desc(manifest_doc.root_element(), "curriculumStandardsMetadata").is_some() {
        warnings.push("This package includes Curriculum Standards, which are not compatible with Canvas and were not included in the import.".to_string());
    }

    // Resolve variants
    let variant_pairs: Vec<(String, String)> = resources
        .values()
        .filter_map(|r| Some((r.migration_id.clone(), r.preferred_resource_id.clone()?)))
        .collect();
    for (id, pref_id) in variant_pairs {
        if id == pref_id {
            continue;
        }
        if let Some(pref) = resources.get(&pref_id).cloned() {
            if is_supported_std_type(&pref.res_type) {
                resources.insert(id, pref);
            } else if let Some(orig) = resources.get(&id).cloned() {
                resources.insert(pref_id, orig);
            }
        }
    }

    // Build file_map & HTML-based assignments/syllabus/wikis
    let mut file_map: Map<String, V> = Map::new();
    let mut path_to_mig: HashMap<String, String> = HashMap::new();
    let mut assignments: Vec<V> = Vec::new();
    let mut wikis: Vec<V> = Vec::new();
    let mut course_obj = json!({});

    let mut seen_ids = HashSet::new();
    for id in &resource_order {
        let Some(res) = resources.get(id) else { continue };
        if !seen_ids.insert(res.migration_id.clone()) {
            continue;
        }
        if !res.res_type.contains("webcontent") && !res.res_type.contains("associatedcontent") {
            continue;
        }
        if let Some(href) = &res.href {
            if (res.intended_use.is_some() || opts.convert_html_to_pages)
                && (href.ends_with(".html") || href.ends_with(".htm"))
            {
                if let Some(html) = archive.get_text(href) {
                    match res.intended_use.as_deref() {
                        Some("assignment") => assignments.push(json!({
                            "migration_id": res.migration_id,
                            "description": html,
                        })),
                        Some("syllabus") => {
                            course_obj["syllabus_body"] = json!(html);
                        }
                        _ if opts.convert_html_to_pages => wikis.push(json!({
                            "migration_id": res.migration_id,
                            "text": html,
                        })),
                        _ => {}
                    }
                }
            }
        }
        let mut main_path = res.href.clone();
        for f in &res.files {
            if main_path.is_none() {
                main_path = Some(f.clone());
                continue;
            }
            if main_path.as_deref() == Some(f.as_str()) {
                continue;
            }
            let clean = f.trim_start_matches("web_resources/").trim_start_matches('/').to_string();
            if !path_to_mig.contains_key(&clean) {
                let mig = md5_hex(&clean);
                path_to_mig.insert(clean.clone(), mig.clone());
                file_map.insert(
                    mig.clone(),
                    json!({
                        "migration_id": mig,
                        "path_name": clean,
                        "file_name": clean.rsplit('/').next().unwrap_or(&clean),
                        "type": "FILE_TYPE",
                    }),
                );
            }
        }
        if let Some(mp) = main_path {
            let clean = mp.trim_start_matches("web_resources/").trim_start_matches('/').to_string();
            if let Some(old) = path_to_mig.insert(clean.clone(), res.migration_id.clone()) {
                file_map.remove(&old);
            }
            let mut fobj = json!({
                "migration_id": res.migration_id,
                "path_name": clean,
                "file_name": clean.rsplit('/').next().unwrap_or(&clean),
                "type": "FILE_TYPE",
            });
            if res.intended_user_role.as_deref() == Some("Instructor") {
                fobj["locked"] = json!(true);
            }
            file_map.insert(res.migration_id.clone(), fobj);
        }
    }

    let replace_urls = |html: &str| -> String {
        replace_cc_filebase_urls(html, &path_to_mig)
    };
    for a in &mut assignments {
        if let Some(d) = a.get("description").and_then(V::as_str) {
            a["description"] = json!(replace_urls(d));
        }
    }
    for w in &mut wikis {
        if let Some(t) = w.get("text").and_then(V::as_str) {
            w["text"] = json!(replace_urls(t));
        }
    }

    // Discussions
    let mut discussion_topics = Vec::new();
    let mut seen_dt = HashSet::new();
    for id in &resource_order {
        let Some(res) = resources.get(id) else { continue };
        if !res.res_type.starts_with("imsdt") || !seen_dt.insert(res.migration_id.clone()) {
            continue;
        }
        let href = res.href.as_deref().or_else(|| res.files.first().map(String::as_str));
        let Some(xml) = href.and_then(|h| archive.get_text(h)) else {
            continue;
        };
        let Ok(doc) = Document::parse(&xml) else { continue };
        let root = doc.root_element();
        let mut desc_str = replace_urls(&text_val(root, "text").unwrap_or_default());
        let atts: Vec<String> = root
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "attachment")
            .filter_map(|n| n.attribute("href").map(String::from))
            .collect();
        let mut att_mig_id = None;
        if atts.len() > 1 {
            desc_str.push_str("\n<ul>");
            for a in &atts {
                let rep = lookup_cc_file_ref(a, &path_to_mig).unwrap_or_else(|| a.clone());
                let base = a.rsplit('/').next().unwrap_or(a);
                desc_str.push_str(&format!("\n<li><a href=\"{rep}\">{base}</a>"));
            }
            desc_str.push_str("\n</ul>");
        } else if let Some(a) = atts.first() {
            att_mig_id = find_file_mig_in_map(a, &path_to_mig);
        }
        let mut t = json!({
            "migration_id": res.migration_id,
            "title": text_val(root, "title"),
            "description": desc_str,
        });
        if res.intended_user_role.as_deref() == Some("Instructor") {
            t["workflow_state"] = json!("unpublished");
        }
        if let Some(am) = att_mig_id {
            t["attachment_migration_id"] = json!(am);
        }
        discussion_topics.push(t);
    }

    // BLTI tools & LTI assignments
    let external_tools = convert_blti_resources(&manifest_doc, archive);
    for tool in &external_tools {
        if let (Some(mid), Some(url)) = (
            tool.get("migration_id").and_then(V::as_str),
            tool.get("url").and_then(V::as_str),
        ) {
            if let Some(r) = resources.get_mut(mid) {
                r.url = Some(url.to_string());
            }
        }
        if let Some(pts) = tool.get("assignment_points_possible").and_then(V::as_f64) {
            assignments.push(json!({
                "migration_id": tool.get("migration_id"),
                "title": tool.get("title"),
                "description": tool.get("description"),
                "submission_format": "external_tool",
                "external_tool_url": tool.get("url"),
                "grading_type": "points",
                "points_possible": pts,
            }));
        }
    }

    // CC 1.3 assignments
    let mut seen_asgn = HashSet::new();
    for id in &resource_order {
        let Some(res) = resources.get(id) else { continue };
        if !res.res_type.starts_with("assignment") || !seen_asgn.insert(res.migration_id.clone()) {
            continue;
        }
        let href = res.href.as_deref().or_else(|| res.files.first().map(String::as_str));
        let Some(xml) = href.and_then(|h| archive.get_text(h)) else {
            continue;
        };
        let Ok(doc) = Document::parse(&xml) else { continue };
        let root = doc.root_element();
        let mut a = json!({ "migration_id": res.migration_id });
        if res.intended_user_role.as_deref() == Some("Instructor") {
            a["workflow_state"] = json!("unpublished");
        }
        parse_cc_assignment_data(&mut a, root, false, Some(&replace_urls));
        if let Some(ext) = child(root, "extensions").and_then(|e| child(e, "assignment")) {
            parse_canvas_assignment_data(ext, None, &mut a, opts.is_discussion_checkpoints_enabled);
        }
        assignments.push(a);
    }

    // QTI quizzes inside Standard CC
    let mut assessment_questions = V::Null;
    let mut assessments = V::Null;
    if opts.qti_enabled {
        let has_qti = resources.values().any(|r| r.res_type.ends_with("assessment"));
        if has_qti {
            if let Ok(pkg) = qti::convert_package_typed(&archive.files, qti::Flavor::CommonCartridge) {
                assessment_questions = json!({ "assessment_questions": pkg.assessment_questions });
                assessments = json!({ "assessments": pkg.assessments });
            }
        }
    }

    // Organizations -> modules
    let modules = convert_std_organizations(
        &manifest_doc,
        &resources,
        archive,
        &mut assignments,
        &mut wikis,
        opts.convert_html_to_pages,
    );

    let all_files_zip = package_course_files_bytes(&file_map, archive)?;
    let folder = &opts.export_folder_path;

    let mut full = json!({
        "file_map": file_map,
        "wikis": wikis,
        "name": V::Null,
        "export_folder_path": folder,
        "course": course_obj,
        "assignments": assignments,
        "discussion_topics": discussion_topics,
        "external_tools": external_tools,
        "modules": modules,
        "all_files_zip": if all_files_zip.is_some() { json!(format!("{folder}/all_files.zip")) } else { V::Null },
        "full_export_file_path": format!("{folder}/course_export.json"),
        "overview_file_path": format!("{folder}/export_overview.json"),
    });
    if !assessment_questions.is_null() {
        full["assessment_questions"] = assessment_questions;
    }
    if !assessments.is_null() {
        full["assessments"] = assessments;
    }
    preprocess_assessment_question_banks(&mut full);
    let overview_json = build_overview(&full, opts.selectable_outcomes);

    Ok(ConvertResult {
        course_json: full,
        overview_json,
        all_files_zip,
        warnings,
        worker_class: "CC::Importer::Standard::Converter",
    })
}

fn convert_std_organizations(
    manifest_doc: &Document<'_>,
    resources: &BTreeMap<String, StdResource>,
    archive: &ArchiveContents,
    assignments: &mut [V],
    wikis: &mut [V],
    convert_html_to_pages: bool,
) -> Vec<V> {
    let mut modules = Vec::new();
    let mut misc_items: Vec<V> = Vec::new();
    let Some(orgs) = desc(manifest_doc.root_element(), "organizations") else {
        return modules;
    };
    for org in orgs
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "organization")
    {
        for root_item in org
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "item")
        {
            for item_node in root_item
                .children()
                .filter(|n| n.is_element() && n.tag_name().name() == "item")
            {
                if item_node.attribute("identifierref").is_some() {
                    if let Some(it) = process_std_org_item(
                        item_node,
                        0,
                        resources,
                        archive,
                        assignments,
                        wikis,
                        convert_html_to_pages,
                    ) {
                        misc_items.push(it);
                    }
                } else {
                    let mut m = json!({
                        "migration_id": item_node.attribute("identifier"),
                        "items": [],
                    });
                    add_std_org_children(
                        item_node,
                        &mut m,
                        0,
                        resources,
                        archive,
                        assignments,
                        wikis,
                        convert_html_to_pages,
                    );
                    modules.push(m);
                }
            }
        }
    }
    if !misc_items.is_empty() {
        modules.insert(
            0,
            json!({
                "title": "Misc Module",
                "migration_id": "misc_module_top_level_items",
                "items": misc_items,
            }),
        );
    }
    modules
}

#[allow(clippy::too_many_arguments)]
fn add_std_org_children(
    node: Node<'_, '_>,
    module: &mut V,
    indent: i64,
    resources: &BTreeMap<String, StdResource>,
    archive: &ArchiveContents,
    assignments: &mut [V],
    wikis: &mut [V],
    convert_html_to_pages: bool,
) {
    for c in node.children().filter(Node::is_element) {
        if c.tag_name().name() == "title" {
            let txt = c.text().unwrap_or_default().to_string();
            if module.get("title").and_then(V::as_str).is_some() {
                if let Some(items) = module.get_mut("items").and_then(V::as_array_mut) {
                    items.push(json!({
                        "title": txt,
                        "indent": if indent > 0 { indent - 1 } else { 0 },
                        "type": "heading",
                    }));
                }
            } else {
                module["title"] = json!(txt);
            }
        } else if c.attribute("identifierref").is_none() {
            if let Some(sub_id) = c.attribute("identifier") {
                let mut sub = json!({
                    "items": [],
                    "migration_id": sub_id,
                    "type": "submodule",
                });
                add_std_org_children(
                    c,
                    &mut sub,
                    indent,
                    resources,
                    archive,
                    assignments,
                    wikis,
                    convert_html_to_pages,
                );
                if let Some(items) = module.get_mut("items").and_then(V::as_array_mut) {
                    items.push(sub);
                }
            } else {
                add_std_org_children(
                    c,
                    module,
                    indent + 1,
                    resources,
                    archive,
                    assignments,
                    wikis,
                    convert_html_to_pages,
                );
            }
        } else if let Some(it) = process_std_org_item(
            c,
            indent,
            resources,
            archive,
            assignments,
            wikis,
            convert_html_to_pages,
        ) {
            if let Some(items) = module.get_mut("items").and_then(V::as_array_mut) {
                items.push(it);
            }
        }
    }
}

fn process_std_org_item(
    item_node: Node<'_, '_>,
    indent: i64,
    resources: &BTreeMap<String, StdResource>,
    archive: &ArchiveContents,
    assignments: &mut [V],
    wikis: &mut [V],
    convert_html_to_pages: bool,
) -> Option<V> {
    let idref = item_node.attribute("identifierref")?;
    let res = resources.get(idref)?;
    let item_title = text_val(item_node, "title");
    let mut item = if res.res_type.ends_with("assessment") {
        json!({
            "indent": indent,
            "linked_resource_type": "ASSESSMENT",
            "linked_resource_id": res.migration_id,
            "linked_resource_title": item_title,
        })
    } else if res.res_type.starts_with("assignment") {
        json!({
            "indent": indent,
            "linked_resource_type": "ASSIGNMENT",
            "linked_resource_id": res.migration_id,
            "linked_resource_title": item_title,
        })
    } else if res.res_type.starts_with("imswl") {
        let (wl_title, wl_url) = get_weblink_title_and_url(res, archive);
        if wl_url.is_empty() {
            return None;
        }
        json!({
            "indent": indent,
            "linked_resource_type": "URL",
            "linked_resource_title": item_title.or(wl_title),
            "url": wl_url,
        })
    } else if res.res_type.starts_with("imsbasiclti") {
        if assignments
            .iter()
            .any(|a| a.get("migration_id").and_then(V::as_str) == Some(res.migration_id.as_str()))
        {
            json!({
                "indent": indent,
                "linked_resource_type": "ASSIGNMENT",
                "linked_resource_id": res.migration_id,
                "linked_resource_title": item_title,
            })
        } else {
            json!({
                "indent": indent,
                "linked_resource_type": "CONTEXTEXTERNALTOOL",
                "linked_resource_id": res.migration_id,
                "linked_resource_title": item_title,
                "url": res.url,
            })
        }
    } else if res.res_type.starts_with("imsdt") {
        json!({
            "indent": indent,
            "linked_resource_type": "DISCUSSION",
            "linked_resource_id": res.migration_id,
            "linked_resource_title": item_title,
        })
    } else if res.res_type.contains("webcontent")
        || res.res_type.ends_with("learning-application-resource")
    {
        let mut ltype = "FILE_TYPE";
        if res.intended_use.as_deref() == Some("assignment") {
            let mut found = false;
            for a in assignments.iter_mut() {
                if a.get("migration_id").and_then(V::as_str) == Some(idref) {
                    if a.get("title").is_none_or(V::is_null) {
                        a["title"] = json!(item_title);
                    }
                    found = true;
                }
            }
            if found {
                ltype = "ASSIGNMENT";
            }
        } else if convert_html_to_pages {
            let mut found = false;
            for p in wikis.iter_mut() {
                if p.get("migration_id").and_then(V::as_str) == Some(idref) {
                    if p.get("title").is_none_or(V::is_null) {
                        p["title"] = json!(item_title);
                    }
                    found = true;
                }
            }
            if found {
                ltype = "WIKIPAGE";
            }
        }
        json!({
            "indent": indent,
            "linked_resource_id": idref,
            "linked_resource_title": item_title,
            "linked_resource_type": ltype,
        })
    } else {
        return None;
    };
    if res.intended_user_role.as_deref() == Some("Instructor") {
        item["workflow_state"] = json!("unpublished");
    }
    Some(item)
}

fn get_weblink_title_and_url(res: &StdResource, archive: &ArchiveContents) -> (Option<String>, String) {
    let href = res.files.first().map(String::as_str).or(res.href.as_deref());
    let Some(xml) = href.and_then(|h| archive.get_text(h)) else {
        return (None, String::new());
    };
    let clean = xml.replace("xmlns=\"\"", "");
    let Ok(doc) = Document::parse(&clean) else {
        return (None, String::new());
    };
    let root = doc.root_element();
    let title = desc_text(root, "title");
    let url = desc(root, "url")
        .and_then(|n| n.attribute("href"))
        .unwrap_or_default()
        .to_string();
    (title, url)
}

fn replace_cc_filebase_urls(html: &str, path_to_mig: &HashMap<String, String>) -> String {
    let mut out = html.to_string();
    for token in ["$IMS-CC-FILEBASE$", "$IMS_CC_FILEBASE$"] {
        while let Some(pos) = out.find(token) {
            let after = &out[pos + token.len()..];
            let end = after
                .find(|c: char| matches!(c, '"' | '\'' | '<' | '>' | ' '))
                .unwrap_or(after.len());
            let rel_path = &after[..end];
            if let Some(rep) = lookup_cc_file_ref(rel_path, path_to_mig) {
                out.replace_range(pos..pos + token.len() + end, &rep);
            } else {
                break;
            }
        }
    }
    out
}

fn find_file_mig_in_map(path: &str, path_to_mig: &HashMap<String, String>) -> Option<String> {
    let stripped = path
        .trim_start_matches("../")
        .trim_start_matches('/')
        .trim_start_matches("web_resources/");
    if let Some(m) = path_to_mig.get(stripped) {
        return Some(m.clone());
    }
    path_to_mig
        .iter()
        .find(|(k, _)| k.ends_with(stripped))
        .map(|(_, v)| v.clone())
}

fn lookup_cc_file_ref(path: &str, path_to_mig: &HashMap<String, String>) -> Option<String> {
    find_file_mig_in_map(path, path_to_mig).map(|m| format!("$CANVAS_OBJECT_REFERENCE$/attachments/{m}"))
}

// =========================================================================
// QTI Package Converter (`Qti::Converter`)
// =========================================================================

fn convert_qti_archive(
    archive: &ArchiveContents,
    opts: &ConvertOptions,
) -> Result<ConvertResult, String> {
    let pkg = qti::convert_package_typed(&archive.files, qti::Flavor::Unknown)?;
    let mut file_map = Map::new();
    for (k, v) in &pkg.file_map {
        file_map.insert(k.clone(), v.clone());
    }
    let all_files_zip = package_course_files_bytes(&file_map, archive)?;
    let folder = &opts.export_folder_path;
    let mut full = json!({
        "file_map": file_map,
        "export_folder_path": folder,
        "assessment_questions": { "assessment_questions": pkg.assessment_questions },
        "assessments": { "assessments": pkg.assessments },
        "all_files_zip": if all_files_zip.is_some() { json!(format!("{folder}/all_files.zip")) } else { V::Null },
        "full_export_file_path": format!("{folder}/course_export.json"),
        "overview_file_path": format!("{folder}/export_overview.json"),
    });
    if let Some(root_path) = pkg.files_import_root_path {
        full["files_import_root_path"] = json!(root_path);
    }
    preprocess_assessment_question_banks(&mut full);
    let overview_json = build_overview(&full, opts.selectable_outcomes);
    Ok(ConvertResult {
        course_json: full,
        overview_json,
        all_files_zip,
        warnings: archive.warnings.clone(),
        worker_class: "Qti::Converter",
    })
}

// =========================================================================
// Moodle 1.9 & Moodle 2 Converters (`MoodleImporter::Converter`)
// =========================================================================

fn convert_moodle_1_9(
    archive: &ArchiveContents,
    opts: &ConvertOptions,
) -> Result<ConvertResult, String> {
    let xml = archive
        .get_text("moodle.xml")
        .ok_or_else(|| "missing moodle.xml".to_string())?;
    let doc = Document::parse(&xml).map_err(|e| e.to_string())?;
    let root = doc.root_element();
    let course_node = desc(root, "COURSE");
    let header = course_node.and_then(|c| child(c, "HEADER"));
    let course_obj = json!({
        "migration_id": header.and_then(|h| text_val(h, "ID")).unwrap_or_else(|| "moodle_course".into()),
        "title": header.and_then(|h| text_val(h, "FULLNAME")),
        "course_code": header.and_then(|h| text_val(h, "SHORTNAME")),
        "syllabus_body": header.and_then(|h| text_val(h, "SUMMARY")),
    });

    let mut assignments = Vec::new();
    let mut discussion_topics = Vec::new();
    let mut announcements = Vec::new();
    let mut wikis = Vec::new();
    let mut modules = Vec::new();
    let mut file_map = Map::new();

    // Extract course_files/* into file_map
    for path in archive.files.keys() {
        if let Some(rel) = path.strip_prefix("course_files/") {
            let mig = md5_hex(rel);
            file_map.insert(
                mig.clone(),
                json!({
                    "migration_id": mig,
                    "path_name": rel,
                    "file_name": rel.rsplit('/').next().unwrap_or(rel),
                    "type": "FILE_TYPE",
                }),
            );
        }
    }

    if let Some(mods_node) = course_node.and_then(|c| child(c, "MODULES")) {
        for m in mods_node
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "MOD")
        {
            let modtype = text_val(m, "MODTYPE").unwrap_or_default();
            let mid = text_val(m, "ID").unwrap_or_default();
            let name = text_val(m, "NAME");
            match modtype.as_str() {
                "assignment" => {
                    assignments.push(json!({
                        "migration_id": format!("moodle_asgn_{mid}"),
                        "title": name,
                        "description": text_val(m, "DESCRIPTION").or_else(|| text_val(m, "INTRO")),
                        "points_possible": float_val(m, "GRADE"),
                        "grading_type": "points",
                        "workflow_state": "published",
                    }));
                }
                "forum" => {
                    let ftype = text_val(m, "TYPE").unwrap_or_default();
                    let topic = json!({
                        "migration_id": format!("moodle_forum_{mid}"),
                        "title": name,
                        "description": text_val(m, "INTRO"),
                        "type": if ftype == "news" { "announcement" } else { "topic" },
                        "workflow_state": "active",
                    });
                    if ftype == "news" {
                        announcements.push(topic);
                    } else {
                        discussion_topics.push(topic);
                    }
                }
                "resource" => {
                    let rtype = text_val(m, "TYPE").unwrap_or_default();
                    if rtype == "html" || rtype == "text" {
                        wikis.push(json!({
                            "migration_id": format!("moodle_page_{mid}"),
                            "title": name,
                            "text": text_val(m, "ALLTEXT").unwrap_or_default(),
                            "workflow_state": "active",
                        }));
                    }
                }
                _ => {}
            }
        }
    }

    if let Some(secs) = course_node.and_then(|c| child(c, "SECTIONS")) {
        for (idx, s) in secs
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "SECTION")
            .enumerate()
        {
            let sid = text_val(s, "ID").unwrap_or_else(|| idx.to_string());
            let title = text_val(s, "SUMMARY")
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| format!("Section {}", idx + 1));
            modules.push(json!({
                "migration_id": format!("moodle_sec_{sid}"),
                "title": title,
                "position": (idx + 1) as i64,
                "workflow_state": "active",
                "items": [],
            }));
        }
    }

    let mut all_files_buf = Cursor::new(Vec::new());
    let all_files_zip = if file_map.is_empty() {
        None
    } else {
        let mut zw = ZipWriter::new(&mut all_files_buf);
        let zip_opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (path, bytes) in &archive.files {
            if let Some(rel) = path.strip_prefix("course_files/") {
                zw.start_file(rel, zip_opts).map_err(|e| e.to_string())?;
                zw.write_all(bytes).map_err(|e| e.to_string())?;
            }
        }
        zw.finish().map_err(|e| e.to_string())?;
        Some(all_files_buf.into_inner())
    };

    let folder = &opts.export_folder_path;
    let mut full = json!({
        "file_map": file_map,
        "wikis": wikis,
        "name": V::Null,
        "export_folder_path": folder,
        "course": course_obj,
        "assignments": assignments,
        "discussion_topics": discussion_topics,
        "announcements": announcements,
        "modules": modules,
        "all_files_zip": if all_files_zip.is_some() { json!(format!("{folder}/all_files.zip")) } else { V::Null },
        "full_export_file_path": format!("{folder}/course_export.json"),
        "overview_file_path": format!("{folder}/export_overview.json"),
    });
    preprocess_assessment_question_banks(&mut full);
    let overview_json = build_overview(&full, opts.selectable_outcomes);
    Ok(ConvertResult {
        course_json: full,
        overview_json,
        all_files_zip,
        warnings: archive.warnings.clone(),
        worker_class: "MoodleImporter::Converter",
    })
}

fn convert_moodle_2(
    archive: &ArchiveContents,
    opts: &ConvertOptions,
) -> Result<ConvertResult, String> {
    let xml = archive
        .get_text("moodle_backup.xml")
        .ok_or_else(|| "missing moodle_backup.xml".to_string())?;
    let doc = Document::parse(&xml).map_err(|e| e.to_string())?;
    let root = doc.root_element();
    let course_xml = archive.get_text("course/course.xml");
    let course_obj = if let Some(cxml) = course_xml {
        let cdoc = Document::parse(&cxml).map_err(|e| e.to_string())?;
        let cr = cdoc.root_element();
        json!({
            "migration_id": cr.attribute("id").unwrap_or("moodle2_course"),
            "title": text_val(cr, "fullname"),
            "course_code": text_val(cr, "shortname"),
            "syllabus_body": text_val(cr, "summary"),
        })
    } else {
        json!({
            "title": desc_text(root, "original_course_fullname"),
            "course_code": desc_text(root, "original_course_shortname"),
        })
    };

    let mut assignments = Vec::new();
    let mut discussion_topics = Vec::new();
    let mut announcements = Vec::new();
    let mut wikis = Vec::new();
    let mut modules = Vec::new();

    for act in root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "activity")
    {
        let modname = text_val(act, "modulename").unwrap_or_default();
        let dir = text_val(act, "directory").unwrap_or_default();
        let mid = text_val(act, "moduleid").unwrap_or_default();
        let title = text_val(act, "title");
        let mod_xml_path = format!("{dir}/{modname}.xml");
        let mod_xml = archive.get_text(&mod_xml_path);
        let mod_doc = mod_xml.as_deref().and_then(|x| Document::parse(x).ok());
        let mod_root = mod_doc.as_ref().map(|d| d.root_element());
        let visible = archive
            .get_text(&format!("{dir}/module.xml"))
            .and_then(|x| {
                Document::parse(&x)
                    .ok()
                    .and_then(|d| text_val(d.root_element(), "visible"))
            })
            .map(|v| v != "0")
            .unwrap_or(true);

        match modname.as_str() {
            "assign" | "assignment" => {
                let inner = mod_root.and_then(|r| child(r, &modname).or(Some(r)));
                assignments.push(json!({
                    "migration_id": format!("moodle2_asgn_{mid}"),
                    "title": inner.and_then(|i| text_val(i, "name")).or(title),
                    "description": inner.and_then(|i| text_val(i, "intro")).unwrap_or_default(),
                    "points_possible": inner.and_then(|i| float_val(i, "grade")),
                    "grading_type": "points",
                    "workflow_state": if visible { "published" } else { "unpublished" },
                }));
            }
            "forum" => {
                let inner = mod_root.and_then(|r| child(r, "forum").or(Some(r)));
                let ftype = inner.and_then(|i| text_val(i, "type")).unwrap_or_default();
                let item = json!({
                    "migration_id": format!("moodle2_forum_{mid}"),
                    "title": inner.and_then(|i| text_val(i, "name")).or(title),
                    "description": inner.and_then(|i| text_val(i, "intro")).unwrap_or_default(),
                    "type": if ftype == "news" { "announcement" } else { "topic" },
                    "workflow_state": if visible { "active" } else { "unpublished" },
                });
                if ftype == "news" {
                    announcements.push(item);
                } else {
                    discussion_topics.push(item);
                }
            }
            "page" => {
                let inner = mod_root.and_then(|r| child(r, "page").or(Some(r)));
                wikis.push(json!({
                    "migration_id": format!("moodle2_page_{mid}"),
                    "title": inner.and_then(|i| text_val(i, "name")).or(title),
                    "text": inner.and_then(|i| text_val(i, "content")).unwrap_or_default(),
                    "workflow_state": if visible { "active" } else { "unpublished" },
                }));
            }
            _ => {}
        }
    }

    for (idx, sec) in root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "section")
        .enumerate()
    {
        let sid = text_val(sec, "sectionid").unwrap_or_else(|| idx.to_string());
        let title = text_val(sec, "title").unwrap_or_else(|| format!("Section {}", idx + 1));
        modules.push(json!({
            "migration_id": format!("moodle2_sec_{sid}"),
            "title": title,
            "position": (idx + 1) as i64,
            "workflow_state": "active",
            "items": [],
        }));
    }

    let folder = &opts.export_folder_path;
    let mut full = json!({
        "file_map": {},
        "wikis": wikis,
        "name": V::Null,
        "export_folder_path": folder,
        "course": course_obj,
        "assignments": assignments,
        "discussion_topics": discussion_topics,
        "announcements": announcements,
        "modules": modules,
        "all_files_zip": V::Null,
        "full_export_file_path": format!("{folder}/course_export.json"),
        "overview_file_path": format!("{folder}/export_overview.json"),
    });
    preprocess_assessment_question_banks(&mut full);
    let overview_json = build_overview(&full, opts.selectable_outcomes);
    Ok(ConvertResult {
        course_json: full,
        overview_json,
        all_files_zip: None,
        warnings: archive.warnings.clone(),
        worker_class: "MoodleImporter::Converter",
    })
}

// =========================================================================
// Academic Benchmark Converter (`AcademicBenchmark::Converter`)
// =========================================================================

fn convert_academic_benchmark(
    archive: &ArchiveContents,
    opts: &ConvertOptions,
) -> Result<ConvertResult, String> {
    let mut learning_outcomes = Vec::new();
    for bytes in archive.files.values() {
        let text = String::from_utf8_lossy(bytes);
        if let Ok(doc) = Document::parse(&text) {
            for item in doc.descendants().filter(|n| {
                n.is_element()
                    && matches!(n.tag_name().name(), "ITM" | "STANDARD" | "learningOutcome")
            }) {
                let guid = item
                    .attribute("GUID")
                    .or_else(|| item.attribute("identifier"))
                    .unwrap_or_default();
                if guid.is_empty() {
                    continue;
                }
                let title = desc_text(item, "DESCR")
                    .or_else(|| desc_text(item, "title"))
                    .unwrap_or_else(|| guid.to_string());
                learning_outcomes.push(json!({
                    "migration_id": guid,
                    "vendor_guid": guid,
                    "title": title,
                    "type": "learning_outcome",
                    "description": title,
                    "is_global_outcome": true,
                }));
            }
        }
    }
    let folder = &opts.export_folder_path;
    let full = json!({
        "learning_outcomes": learning_outcomes,
        "export_folder_path": folder,
        "full_export_file_path": format!("{folder}/course_export.json"),
        "overview_file_path": format!("{folder}/export_overview.json"),
    });
    let overview_json = build_overview(&full, opts.selectable_outcomes);
    Ok(ConvertResult {
        course_json: full,
        overview_json,
        all_files_zip: None,
        warnings: archive.warnings.clone(),
        worker_class: "AcademicBenchmark::Converter",
    })
}

// =========================================================================
// Overview & Preprocess (`Canvas::Migration::MigratorHelper`)
// =========================================================================

/// Exact port of `Importers::AssessmentQuestionImporter.preprocess_migration_data`.
pub fn preprocess_assessment_question_banks(course: &mut V) {
    let mut banks: Vec<V> = course
        .get("assessment_question_banks")
        .and_then(V::as_array)
        .cloned()
        .unwrap_or_default();
    let mut seen: HashSet<String> = banks
        .iter()
        .filter_map(|b| b.get("migration_id").and_then(V::as_str).map(String::from))
        .collect();
    if let Some(aqs) = course
        .get("assessment_questions")
        .and_then(|aq| aq.get("assessment_questions"))
        .and_then(V::as_array)
    {
        for q in aqs {
            if let Some(bid) = q
                .get("question_bank_id")
                .or_else(|| q.get("question_bank_migration_id"))
                .and_then(V::as_str)
            {
                if seen.insert(bid.to_string()) {
                    let title = q
                        .get("question_bank_name")
                        .and_then(V::as_str)
                        .unwrap_or("Unfiled Questions");
                    banks.push(json!({
                        "migration_id": bid,
                        "title": title,
                    }));
                }
            }
        }
    }
    if !banks.is_empty() {
        course["assessment_question_banks"] = V::Array(banks);
    }
}

/// Exact port of `Canvas::Migration::MigratorHelper#overview`.
pub fn build_overview(course: &V, selectable_outcomes: bool) -> V {
    let mut ov = Map::new();
    let mut start_ts = V::Null;
    let mut end_ts = V::Null;
    if let Some(c) = course.get("course") {
        ov.insert("course".into(), c.clone());
        start_ts = c
            .get("start_timestamp")
            .or_else(|| c.get("start_at"))
            .cloned()
            .unwrap_or(V::Null);
        end_ts = c
            .get("end_timestamp")
            .or_else(|| c.get("conclude_at"))
            .cloned()
            .unwrap_or(V::Null);
    } else {
        ov.insert("course".into(), V::Null);
    }
    ov.insert("start_timestamp".into(), start_ts);
    ov.insert("end_timestamp".into(), end_ts);
    for k in [
        "role",
        "base_url",
        "name",
        "title",
        "run_times",
        "full_export_file_path",
        "overview_file_path",
        "error_file_path",
    ] {
        ov.insert(k.into(), course.get(k).cloned().unwrap_or(V::Null));
    }
    for k in [
        "all_files_export",
        "file_map",
        "all_questions_qti_export",
        "course_outline",
    ] {
        if let Some(v) = course.get(k) {
            if !v.is_null() {
                ov.insert(k.into(), v.clone());
            }
        }
    }
    ov.insert("error_count".into(), json!(0));

    let mut ov_assignments: Vec<V> = Vec::new();
    fn ensure_linked_assignment(ov_assignments: &mut Vec<V>, a_hash: &V, link_key: &str, link_val: &str) {
        let mid = a_hash.get("migration_id").and_then(V::as_str);
        if let Some(existing) = ov_assignments
            .iter_mut()
            .find(|a| a.get("migration_id").and_then(V::as_str) == mid)
        {
            existing[link_key] = json!(link_val);
        } else {
            let mut m = Map::new();
            if let Some(t) = a_hash.get("title") {
                m.insert("title".into(), t.clone());
            }
            if let Some(id) = a_hash.get("migration_id") {
                m.insert("migration_id".into(), id.clone());
            }
            if let Some(ag) = a_hash.get("assignment_group_migration_id") {
                m.insert("assignment_group_migration_id".into(), ag.clone());
            }
            m.insert(link_key.into(), json!(link_val));
            ov_assignments.push(V::Object(m));
        }
    }

    if let Some(assess_list) = course
        .get("assessments")
        .and_then(|a| a.get("assessments"))
        .and_then(V::as_array)
    {
        let mut out = Vec::new();
        for a in assess_list {
            let qname = a.get("quiz_name").or_else(|| a.get("title")).cloned().unwrap_or(V::Null);
            let title = a.get("title").or_else(|| a.get("quiz_name")).cloned().unwrap_or(V::Null);
            let mut item = json!({
                "quiz_name": qname,
                "title": title,
                "migration_id": a.get("migration_id").cloned().unwrap_or(V::Null),
                "type": a.get("type").cloned().unwrap_or(V::Null),
                "max_points": a.get("max_points").cloned().unwrap_or(V::Null),
                "duration": a.get("duration").cloned().unwrap_or(V::Null),
            });
            if let Some(err) = a.get("error_message").filter(|v| !v.is_null()) {
                item["error_message"] = err.clone();
            }
            if let Some(asgn) = a.get("assignment").filter(|v| v.is_object()) {
                if let Some(amid) = asgn.get("migration_id").and_then(V::as_str) {
                    item["assignment_migration_id"] = json!(amid);
                    if let Some(qmid) = a.get("migration_id").and_then(V::as_str) {
                        ensure_linked_assignment(&mut ov_assignments, asgn, "quiz_migration_id", qmid);
                    }
                }
            }
            out.push(item);
        }
        ov.insert("assessments".into(), V::Array(out));
    }

    if let Some(aqbs) = course.get("assessment_question_banks").and_then(V::as_array) {
        ov.insert("assessment_question_banks".into(), V::Array(aqbs.clone()));
    }

    if let Some(events) = course.get("calendar_events").and_then(V::as_array) {
        let out: Vec<V> = events
            .iter()
            .map(|e| {
                let mut m = json!({
                    "title": e.get("title").cloned().unwrap_or(V::Null),
                    "migration_id": e.get("migration_id").cloned().unwrap_or(V::Null),
                    "start_timestamp": e.get("start_timestamp").cloned().unwrap_or(V::Null),
                });
                if let Some(err) = e.get("error_message").filter(|v| !v.is_null()) {
                    m["error_message"] = err.clone();
                }
                m
            })
            .collect();
        ov.insert("calendar_events".into(), V::Array(out));
    }

    if let Some(rubrics) = course.get("rubrics").and_then(V::as_array) {
        let out: Vec<V> = rubrics
            .iter()
            .map(|r| {
                json!({
                    "title": r.get("title").cloned().unwrap_or(V::Null),
                    "migration_id": r.get("migration_id").cloned().unwrap_or(V::Null),
                    "description": r.get("description").cloned().unwrap_or(V::Null),
                })
            })
            .collect();
        ov.insert("rubrics".into(), V::Array(out));
    }

    if let Some(mods) = course.get("modules").and_then(V::as_array) {
        let out: Vec<V> = mods.iter().map(module_overview_hash).collect();
        ov.insert("modules".into(), V::Array(out));
    }

    if let Some(asgns) = course.get("assignments").and_then(V::as_array) {
        for a in asgns {
            let mut m = json!({
                "title": a.get("title").cloned().unwrap_or(V::Null),
                "due_date": a.get("due_date").cloned().unwrap_or(V::Null),
                "migration_id": a.get("migration_id").cloned().unwrap_or(V::Null),
            });
            if let Some(qm) = a.get("quiz_migration_id").filter(|v| !v.is_null()) {
                m["quiz_migration_id"] = qm.clone();
            }
            if let Some(agm) = a.get("assignment_group_migration_id").filter(|v| !v.is_null()) {
                m["assignment_group_migration_id"] = agm.clone();
            }
            if let Some(err) = a.get("error_message").filter(|v| !v.is_null()) {
                m["error_message"] = err.clone();
            }
            ov_assignments.push(m);
        }
    }

    if let Some(anns) = course.get("announcements").and_then(V::as_array) {
        let out: Vec<V> = anns
            .iter()
            .map(|a| {
                json!({
                    "title": a.get("title").cloned().unwrap_or(V::Null),
                    "migration_id": a.get("migration_id").cloned().unwrap_or(V::Null),
                })
            })
            .collect();
        ov.insert("announcements".into(), V::Array(out));
    }

    if let Some(dts) = course.get("discussion_topics").and_then(V::as_array) {
        let mut out = Vec::new();
        for t in dts {
            let mut m = json!({
                "title": t.get("title").cloned().unwrap_or(V::Null),
                "migration_id": t.get("migration_id").cloned().unwrap_or(V::Null),
            });
            if let Some(asgn) = t.get("assignment").filter(|v| v.is_object()) {
                if let Some(amid) = asgn.get("migration_id").and_then(V::as_str) {
                    m["assignment_migration_id"] = json!(amid);
                    if let Some(tmid) = t.get("migration_id").and_then(V::as_str) {
                        ensure_linked_assignment(&mut ov_assignments, asgn, "topic_migration_id", tmid);
                    }
                }
            }
            out.push(m);
        }
        ov.insert("discussion_topics".into(), V::Array(out));
    }

    if let Some(ags) = course.get("assignment_groups").and_then(V::as_array) {
        let out: Vec<V> = ags
            .iter()
            .map(|g| {
                json!({
                    "migration_id": g.get("migration_id").cloned().unwrap_or(V::Null),
                    "title": g.get("title").cloned().unwrap_or(V::Null),
                })
            })
            .collect();
        ov.insert("assignment_groups".into(), V::Array(out));
    }

    if let Some(wikis) = course.get("wikis").and_then(V::as_array) {
        let mut out = Vec::new();
        for w in wikis {
            if w.is_null() {
                continue;
            }
            let mut m = json!({
                "migration_id": w.get("migration_id").cloned().unwrap_or(V::Null),
                "title": w.get("title").cloned().unwrap_or(V::Null),
            });
            if let Some(asgn) = w.get("assignment").filter(|v| v.is_object()) {
                if let Some(amid) = asgn.get("migration_id").and_then(V::as_str) {
                    m["assignment_migration_id"] = json!(amid);
                    if let Some(wmid) = w.get("migration_id").and_then(V::as_str) {
                        ensure_linked_assignment(&mut ov_assignments, asgn, "page_migration_id", wmid);
                    }
                }
            }
            out.push(m);
        }
        ov.insert("wikis".into(), V::Array(out));
    }

    if let Some(ets) = course.get("external_tools").and_then(V::as_array) {
        let out: Vec<V> = ets
            .iter()
            .filter(|v| !v.is_null())
            .map(|t| {
                json!({
                    "migration_id": t.get("migration_id").cloned().unwrap_or(V::Null),
                    "title": t.get("title").cloned().unwrap_or(V::Null),
                })
            })
            .collect();
        ov.insert("external_tools".into(), V::Array(out));
    }

    if let Some(tps) = course.get("tool_profiles").and_then(V::as_array) {
        let out: Vec<V> = tps
            .iter()
            .filter_map(|tp| {
                let title = tp
                    .pointer("/tool_profile/product_instance/product_info/product_name/default_value")
                    .and_then(V::as_str)?;
                Some(json!({
                    "migration_id": tp.get("migration_id").cloned().unwrap_or(V::Null),
                    "title": title,
                }))
            })
            .collect();
        ov.insert("tool_profiles".into(), V::Array(out));
    }

    if !ov_assignments.is_empty() || course.get("assignments").is_some() {
        ov.insert("assignments".into(), V::Array(ov_assignments));
    }

    if let Some(los) = course.get("learning_outcomes").and_then(V::as_array) {
        let mut lo_list = Vec::new();
        let mut log_list = Vec::new();
        for o in los {
            add_outcome_to_overview(&mut lo_list, &mut log_list, o, None, selectable_outcomes);
        }
        ov.insert("learning_outcomes".into(), V::Array(lo_list));
        if selectable_outcomes {
            ov.insert("learning_outcome_groups".into(), V::Array(log_list));
        }
    }

    ov.insert("scrape_errors".into(), json!([]));
    V::Object(ov)
}

fn module_overview_hash(m: &V) -> V {
    let items = m.get("items").and_then(V::as_array).cloned().unwrap_or_default();
    let mut regular = 0usize;
    let mut submods = Vec::new();
    for it in &items {
        if it.get("type").and_then(V::as_str) == Some("submodule") {
            submods.push(module_overview_hash(it));
        } else {
            regular += 1;
        }
    }
    let sub_count: usize = submods
        .iter()
        .filter_map(|s| s.get("item_count").and_then(V::as_u64))
        .map(|n| n as usize)
        .sum();
    let mut out = json!({
        "title": m.get("title").cloned().unwrap_or(V::Null),
        "order": m.get("order").cloned().unwrap_or(V::Null),
        "migration_id": m.get("migration_id").cloned().unwrap_or(V::Null),
        "description": m.get("description").cloned().unwrap_or(V::Null),
        "item_count": (regular + sub_count) as i64,
    });
    if !submods.is_empty() {
        out["submodules"] = V::Array(submods);
    }
    out
}

fn add_outcome_to_overview(
    lo_list: &mut Vec<V>,
    group_target: &mut Vec<V>,
    outcome: &V,
    parent_mig_id: Option<&str>,
    selectable_outcomes: bool,
) {
    let mut child_groups = Vec::new();
    let is_group = outcome.get("type").and_then(V::as_str) == Some("learning_outcome_group");
    let mig_id = outcome.get("migration_id").and_then(V::as_str);
    if !is_group {
        let mut lo = json!({
            "migration_id": outcome.get("migration_id").cloned().unwrap_or(V::Null),
            "title": outcome.get("title").cloned().unwrap_or(V::Null),
        });
        if selectable_outcomes {
            lo["parent_migration_id"] = json!(parent_mig_id);
        }
        lo_list.push(lo);
    }
    if let Some(children) = outcome.get("outcomes").and_then(V::as_array) {
        for sub in children {
            add_outcome_to_overview(lo_list, &mut child_groups, sub, mig_id, selectable_outcomes);
        }
    }
    if is_group && selectable_outcomes {
        group_target.push(json!({
            "migration_id": outcome.get("migration_id").cloned().unwrap_or(V::Null),
            "title": outcome.get("title").cloned().unwrap_or(V::Null),
            "child_groups": child_groups,
        }));
    }
}

fn md5_hex(s: &str) -> String {
    canvas_web_core::file_store::md5_hex(s.as_bytes())
}

/// Package `course_export.json`, `export_overview.json`, and optional `all_files.zip`
/// into the `exported_data_cm_<id>.zip` bundle stored on `cm.exported_attachment_id`.
pub fn build_exported_data_zip(result: &ConvertResult) -> Result<Vec<u8>, String> {
    let mut buf = Cursor::new(Vec::new());
    let mut zw = ZipWriter::new(&mut buf);
    let zip_opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    zw.start_file("course_export.json", zip_opts)
        .map_err(|e| e.to_string())?;
    zw.write_all(serde_json::to_string(&result.course_json).map_err(|e| e.to_string())?.as_bytes())
        .map_err(|e| e.to_string())?;
    zw.start_file("export_overview.json", zip_opts)
        .map_err(|e| e.to_string())?;
    zw.write_all(serde_json::to_string(&result.overview_json).map_err(|e| e.to_string())?.as_bytes())
        .map_err(|e| e.to_string())?;
    if let Some(afz) = &result.all_files_zip {
        zw.start_file("all_files.zip", zip_opts)
            .map_err(|e| e.to_string())?;
        zw.write_all(afz).map_err(|e| e.to_string())?;
    }
    zw.finish().map_err(|e| e.to_string())?;
    Ok(buf.into_inner())
}
