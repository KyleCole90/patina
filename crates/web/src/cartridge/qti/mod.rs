//! Full QTI 2.x and QTI 1.2 converter (questions, assessments, files, Respondus settings).
pub mod html;
pub mod item;
pub mod test_conv;
pub mod v12;

use roxmltree::{Document, Node};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};

pub use item::convert_item_xml;
pub use test_conv::{
    apply_respondus_settings, build_file_map, convert_assessment_test,
    convert_files_from_manifest, parse_pick_count, parse_time_limit,
};
pub use v12::convert_qti_12_xml;

const QTI_2_NAMESPACES: &[&str] = &[
    "http://www.imsglobal.org/xsd/imsqti_v2p0",
    "http://www.imsglobal.org/xsd/imsqti_v2p1",
    "http://www.imsglobal.org/xsd/qti/qtiv2p0",
    "http://www.imsglobal.org/xsd/qti/qtiv2p1",
];

#[derive(Clone, Debug, Default)]
pub struct QtiOpts {
    pub flavor: Option<String>,
    pub file_path_map: BTreeMap<String, String>,
    pub sorted_paths: Vec<String>,
    pub alt_bank_id_map: HashMap<String, String>,
}

impl QtiOpts {
    pub fn with_path_map(mut self, map: BTreeMap<String, String>) -> Self {
        let mut sorted: Vec<String> = map.keys().cloned().collect();
        sorted.sort_by_key(|k| k.len());
        self.file_path_map = map;
        self.sorted_paths = sorted;
        self
    }
}

#[derive(Clone, Debug, Default)]
pub struct ItemOpts {
    pub flavor: Option<String>,
    pub interaction_type: Option<String>,
    pub custom_type: Option<String>,
    pub title: Option<String>,
    pub file_path_map: BTreeMap<String, String>,
    pub sorted_paths: Vec<String>,
}

pub(super) fn parse_xml(xml: &str) -> Result<Document<'_>, String> {
    // Strip ISO-8859-1 / encoding declarations that roxmltree rejects when already UTF-8 str.
    let cleaned = if let Some(start) = xml.find("<?xml") {
        if let Some(end) = xml[start..].find("?>") {
            let decl = &xml[start..start + end + 2];
            if !decl.to_ascii_lowercase().contains("utf-8") && decl.to_ascii_lowercase().contains("encoding=") {
                &xml[start + end + 2..]
            } else {
                xml
            }
        } else {
            xml
        }
    } else {
        xml
    };
    Document::parse(cleaned).map_err(|e| e.to_string())
}

pub(super) fn answer_id(used: &mut HashSet<u32>) -> Result<u32, String> {
    if used.len() >= 100_000 {
        return Err("too many answers".into());
    }
    loop {
        let id = getrandom::u32().map_err(|e| e.to_string())? % 100_000;
        if used.insert(id) {
            return Ok(id);
        }
    }
}

pub fn is_qti_2(manifest_xml: &str) -> bool {
    let Ok(doc) = parse_xml(manifest_xml) else {
        return false;
    };
    let root = doc.root_element();
    for ns in root.namespaces() {
        let uri = ns.uri();
        if QTI_2_NAMESPACES.iter().any(|p| uri.starts_with(p)) {
            return true;
        }
    }
    if let Some(schema) = root
        .descendants()
        .find(|n| n.tag_name().name() == "schema")
    {
        let txt = html::collect_text(schema);
        if txt.to_ascii_lowercase().contains("qtiv2.") {
            return true;
        }
    }
    false
}

fn manifest_item_opts(res: Node<'_, '_>, base: &QtiOpts) -> ItemOpts {
    let mut opts = ItemOpts {
        flavor: base.flavor.clone(),
        interaction_type: None,
        custom_type: None,
        title: None,
        file_path_map: base.file_path_map.clone(),
        sorted_paths: base.sorted_paths.clone(),
    };
    if let Some(title) = res
        .descendants()
        .find(|n| n.tag_name().name() == "title")
        .and_then(|t| t.descendants().find(|c| c.tag_name().name() == "langstring"))
    {
        opts.title = Some(html::collect_text(title));
    }
    if let Some(it) = res
        .descendants()
        .find(|n| n.tag_name().name() == "interactionType")
    {
        opts.interaction_type = Some(html::collect_text(it).to_ascii_lowercase());
    }
    if let Some(bb) = res
        .descendants()
        .find(|n| {
            n.tag_name().name() == "instructureField"
                && n.attribute("name") == Some("bb_question_type")
        })
        .and_then(|n| n.attribute("value"))
    {
        opts.custom_type = Some(bb.to_ascii_lowercase());
    }
    if let Some(qt) = res
        .descendants()
        .find(|n| {
            n.tag_name().name() == "instructureField"
                && n.attribute("name") == Some("question_type")
        })
        .and_then(|n| n.attribute("value"))
    {
        let low = qt.to_ascii_lowercase();
        opts.custom_type = Some(low.clone());
        match low.as_str() {
            "matching_question" => {
                opts.interaction_type = Some("choiceinteraction".into());
                opts.custom_type = Some("canvas_matching".into());
            }
            "matching" => {
                opts.custom_type = Some("respondus_matching".into());
            }
            s if s.contains("fillinmultiple")
                || s.contains("fill_in_multiple_blanks_question")
                || s.contains("fill in the blanks") =>
            {
                opts.interaction_type = Some("fill_in_multiple_blanks_question".into());
            }
            "multiple_dropdowns_question" => {
                opts.interaction_type = Some("multiple_dropdowns_question".into());
            }
            _ => {
                opts.custom_type = Some(low);
            }
        }
    }
    opts
}

pub fn questions(manifest: &str, files: &BTreeMap<String, String>) -> Result<Vec<Value>, String> {
    convert_questions_with_opts(manifest, files, &QtiOpts::default())
}

pub fn convert_questions_with_opts(
    manifest: &str,
    files: &BTreeMap<String, String>,
    opts: &QtiOpts,
) -> Result<Vec<Value>, String> {
    let doc = parse_xml(manifest)?;
    let root = doc.root_element();
    let resources = root
        .children()
        .find(|c| c.tag_name().name() == "resources")
        .ok_or("missing resources")?;
    let mut out = Vec::new();
    for res in resources.children().filter(Node::is_element) {
        let rtype = res.attribute("type").unwrap_or_default();
        if rtype.starts_with("imsqti_item_xmlv2p") {
            let href = res.attribute("href").ok_or("missing href")?;
            let xml = files
                .get(href)
                .ok_or_else(|| format!("missing {href}"))?;
            let iopts = manifest_item_opts(res, opts);
            out.push(convert_item_xml(xml, &iopts));
        }
    }
    Ok(out)
}

pub fn convert_assessments(
    manifest: &str,
    files: &BTreeMap<String, String>,
    opts: &QtiOpts,
    converted_questions: &[Value],
) -> Result<Vec<Value>, String> {
    let doc = parse_xml(manifest)?;
    let root = doc.root_element();
    let resources = root
        .children()
        .find(|c| c.tag_name().name() == "resources")
        .ok_or("missing resources")?;
    let mut out = Vec::new();
    for res in resources.children().filter(Node::is_element) {
        let rtype = res.attribute("type").unwrap_or_default();
        if rtype == "imsqti_assessment_xmlv2p1" || rtype == "imsqti_test_xmlv2p1" {
            let href = res.attribute("href").ok_or("missing href")?;
            let xml = files
                .get(href)
                .ok_or_else(|| format!("missing {href}"))?;
            if let Some(a) = convert_assessment_test(Some(res), xml, opts, converted_questions) {
                out.push(a);
            }
        }
    }
    Ok(out)
}

/// Full `Qti::Converter#export` for both QTI 2.x and QTI 1.2 archives.
pub fn convert_package(
    raw_files: &BTreeMap<String, Vec<u8>>,
    id_prepender: Option<&str>,
    flavor: Option<&str>,
    apply_respondus: bool,
) -> Result<Value, String> {
    let text_files: BTreeMap<String, String> = raw_files
        .iter()
        .filter_map(|(k, v)| {
            if k.ends_with(".xml") || k.ends_with(".qti") || k.ends_with(".html") {
                Some((k.clone(), decode_xml_bytes(v)))
            } else {
                None
            }
        })
        .collect();

    let manifest = text_files
        .get("imsmanifest.xml")
        .ok_or("missing imsmanifest.xml")?;
    let attached_files = convert_files_from_manifest(manifest)?;
    let file_map_val = build_file_map(&attached_files, id_prepender);
    let path_map: BTreeMap<String, String> = file_map_val
        .values()
        .filter_map(|v| {
            Some((
                v["path_name"].as_str()?.to_string(),
                v["migration_id"].as_str()?.to_string(),
            ))
        })
        .collect();
    let opts = QtiOpts {
        flavor: flavor.map(str::to_string),
        ..Default::default()
    }
    .with_path_map(path_map);

    let (questions, mut assessments) = if is_qti_2(manifest) {
        let mut qs = convert_questions_with_opts(manifest, &text_files, &opts)?;
        let asms = convert_assessments(manifest, &text_files, &opts, &qs)?;
        let default_bank_id = format!("i{}", canvas_web_core::file_store::md5_hex(manifest.as_bytes()));
        for q in &mut qs {
            if let Some(obj) = q.as_object_mut() {
                if !obj.contains_key("question_bank_migration_id") {
                    obj.insert("question_bank_migration_id".into(), json!(default_bank_id));
                    obj.insert("is_quiz_question_bank".into(), json!(true));
                }
            }
        }
        (qs, asms)
    } else {
        // QTI 1.2 package: parse every QTI 1.2 XML resource referenced in manifest
        let doc = parse_xml(manifest)?;
        let mut all_qs = Vec::new();
        let mut all_asms = Vec::new();
        for res in doc
            .root_element()
            .descendants()
            .filter(|n| n.tag_name().name() == "resource")
        {
            let rtype = res.attribute("type").unwrap_or_default();
            if rtype.starts_with("imsqti") || rtype.starts_with("ims_qti") {
                let href = res
                    .attribute("href")
                    .or_else(|| {
                        res.children()
                            .find(|c| c.tag_name().name() == "file")
                            .and_then(|f| f.attribute("href"))
                    })
                    .unwrap_or_default();
                if let Some(xml) = text_files.get(href) {
                    let (qs, asms) = convert_qti_12_xml(xml, href, &opts)?;
                    all_qs.extend(qs);
                    all_asms.extend(asms);
                }
            }
        }
        (all_qs, all_asms)
    };

    if apply_respondus {
        if let Some(settings_xml) = text_files.get("settings.xml") {
            for a in assessments.iter_mut() {
                apply_respondus_settings(settings_xml, a);
            }
        }
    }

    Ok(json!({
        "assessment_questions": { "assessment_questions": questions },
        "assessments": { "assessments": assessments },
        "file_map": file_map_val,
    }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flavor {
    Canvas,
    CommonCartridge,
    Unknown,
}

impl Flavor {
    pub fn as_str(self) -> Option<&'static str> {
        match self {
            Self::Canvas => Some("canvas"),
            Self::CommonCartridge => Some("common_cartridge"),
            Self::Unknown => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct QtiPackage {
    pub assessment_questions: Vec<Value>,
    pub assessments: Vec<Value>,
    pub file_map: BTreeMap<String, Value>,
    pub files_import_root_path: Option<String>,
}

/// Convenience wrapper for `convert.rs` that handles both manifest-driven QTI packages
/// and flat `non_cc_assessments/*.xml.qti` folders from Canvas exports.
pub fn convert_package_typed(
    raw_files: &BTreeMap<String, Vec<u8>>,
    flavor: Flavor,
) -> Result<QtiPackage, String> {
    if raw_files.contains_key("imsmanifest.xml") {
        let v = convert_package(raw_files, None, flavor.as_str(), true)?;
        let assessment_questions = v
            .pointer("/assessment_questions/assessment_questions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let assessments = v
            .pointer("/assessments/assessments")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let file_map = v
            .get("file_map")
            .and_then(Value::as_object)
            .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            .unwrap_or_default();
        return Ok(QtiPackage {
            assessment_questions,
            assessments,
            file_map,
            files_import_root_path: None,
        });
    }
    let opts = QtiOpts {
        flavor: flavor.as_str().map(str::to_string),
        ..Default::default()
    };
    let mut assessment_questions = Vec::new();
    let mut assessments = Vec::new();
    for (name, bytes) in raw_files {
        if name.ends_with(".xml.qti") || name.ends_with(".xml") || name.ends_with(".qti") {
            let xml = decode_xml_bytes(bytes);
            if let Ok((qs, asms)) = convert_qti_12_xml(&xml, name, &opts) {
                assessment_questions.extend(qs);
                assessments.extend(asms);
            }
        }
    }
    Ok(QtiPackage {
        assessment_questions,
        assessments,
        file_map: BTreeMap::new(),
        files_import_root_path: None,
    })
}

fn decode_xml_bytes(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    }
}
