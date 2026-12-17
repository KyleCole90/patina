//! Full `MoodleImporter::Converter` (`moodle2cc` gem v0.2.47 parity) for
//! Moodle 1.9 and Moodle 2.x/3.x/4.x backups.
//!
//! Converts Moodle backup archives into exact Canvas Common Cartridge
//! (`ArchiveContents`) packages, delegates to `convert_canvas_cartridge`, and
//! applies `MoodleImporter::Converter#add_question_warnings`.

mod v19;
mod v2;

use super::convert::{ArchiveContents, ConvertOptions, ConvertResult, convert_canvas_cartridge};
use canvas_web_core::file_store::md5_hex;
use chrono::{DateTime, Utc};
use indexmap::IndexMap;
use roxmltree::Node;
use serde_json::{Value as V, json};
use std::collections::HashMap;

pub const LOR: &str = "associatedcontent/imscc_xmlv1p1/learning-application-resource";
pub const WEBCONTENT: &str = "webcontent";
pub const DISCUSSION_TOPIC: &str = "imsdt_xmlv1p1";
pub const WEB_LINK: &str = "imswl_xmlv1p1";
pub const ASSESSMENT_TYPE: &str = "imsqti_xmlv1p2/imscc_xmlv1p1/assessment";

pub const OBJECT_TOKEN: &str = "$CANVAS_OBJECT_REFERENCE$";
pub const WIKI_TOKEN: &str = "$WIKI_REFERENCE$";
pub const WEB_CONTENT_TOKEN: &str = "$IMS_CC_FILEBASE$";
pub const MOODLE_FILEBASE_TOKEN: &str = "$@FILEPHP@$";
pub const MOODLE_SLASH_TOKEN: &str = "$@SLASH@$";
pub const XML_NULL_VALUE: &str = "$@NULL@$";

pub const MAX_TITLE_LENGTH: usize = 250;

pub fn convert_moodle_1_9(
    archive: &ArchiveContents,
    opts: &ConvertOptions,
) -> Result<ConvertResult, String> {
    let cc_archive = v19::build_canvas_cartridge(archive)?;
    let mut res = convert_canvas_cartridge(&cc_archive, opts)?;
    add_question_warnings(&mut res.course_json);
    res.worker_class = "MoodleImporter::Converter";
    Ok(res)
}

pub fn convert_moodle_2(
    archive: &ArchiveContents,
    opts: &ConvertOptions,
) -> Result<ConvertResult, String> {
    let cc_archive = v2::build_canvas_cartridge(archive)?;
    let mut res = convert_canvas_cartridge(&cc_archive, opts)?;
    add_question_warnings(&mut res.course_json);
    res.worker_class = "MoodleImporter::Converter";
    Ok(res)
}

/// Exact port of `MoodleImporter::Converter#add_question_warnings` and `add_warnings_to_map`.
pub fn add_question_warnings(course: &mut V) {
    let Some(aqs) = course
        .get_mut("assessment_questions")
        .and_then(|v| v.get_mut("assessment_questions"))
        .and_then(V::as_array_mut)
    else {
        return;
    };

    // Group indices by (question_bank_id || question_bank_name || default) and question_type
    let mut warning_map: IndexMap<String, HashMap<String, Vec<usize>>> = IndexMap::new();
    for (idx, q) in aqs.iter().enumerate() {
        let Some(qtype) = q.get("question_type").and_then(V::as_str) else {
            continue;
        };
        if qtype != "multiple_dropdowns_question" && qtype != "calculated_question" {
            continue;
        }
        let qb_ident = q
            .get("question_bank_id")
            .and_then(V::as_str)
            .or_else(|| q.get("question_bank_name").and_then(V::as_str))
            .unwrap_or("__default__")
            .to_string();
        warning_map
            .entry(qb_ident)
            .or_default()
            .entry(qtype.to_string())
            .or_default()
            .push(idx);
    }

    for by_type in warning_map.values() {
        if let Some(indices) = by_type.get("multiple_dropdowns_question") {
            if indices.len() > 2 {
                let msg = format!(
                    "There are {} Multiple Dropdowns questions in this bank that may have been imported incorrectly",
                    indices.len()
                );
                push_import_warning(&mut aqs[indices[0]], msg);
            } else {
                for &idx in indices {
                    push_import_warning(
                        &mut aqs[idx],
                        "Multiple Dropdowns question may have been imported incorrectly"
                            .to_string(),
                    );
                }
            }
        }
        if let Some(indices) = by_type.get("calculated_question") {
            if indices.len() > 2 {
                let msg = format!(
                    "There are {} Formula questions in this bank that will need to have their possible answers regenerated",
                    indices.len()
                );
                push_import_warning(&mut aqs[indices[0]], msg);
            } else {
                for &idx in indices {
                    push_import_warning(
                        &mut aqs[idx],
                        "Possible answers will need to be regenerated for Formula question"
                            .to_string(),
                    );
                }
            }
        }
    }
}

fn push_import_warning(q: &mut V, msg: String) {
    if let Some(obj) = q.as_object_mut() {
        let arr = obj
            .entry("import_warnings".to_string())
            .or_insert_with(|| json!([]));
        if let Some(list) = arr.as_array_mut() {
            list.push(V::String(msg));
        }
    }
}

// =========================================================================
// Shared Helpers
// =========================================================================

pub(crate) fn create_key(object: &str, prepend: &str) -> String {
    let mut s = String::with_capacity(prepend.len() + object.len());
    s.push_str(prepend);
    s.push_str(object);
    format!("i{}", md5_hex(s.as_bytes()))
}

pub(crate) fn file_slug(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.to_lowercase().chars() {
        if ch.is_whitespace() {
            out.push('-');
        } else if ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '.' || ch == '-' {
            out.push(ch);
        }
    }
    while out.ends_with('.') {
        out.pop();
    }
    out
}

pub(crate) fn convert_file_path_tokens(content: &str) -> String {
    content
        .replace(MOODLE_FILEBASE_TOKEN, WEB_CONTENT_TOKEN)
        .replace(MOODLE_SLASH_TOKEN, "/")
}

pub(crate) fn ims_datetime(ts: i64) -> String {
    DateTime::<Utc>::from_timestamp(ts, 0)
        .map(|dt| dt.format("%Y-%m-%dT%H:%M:%S").to_string())
        .unwrap_or_else(|| "1970-01-01T00:00:00".to_string())
}

pub(crate) fn ims_date(ts: i64) -> String {
    DateTime::<Utc>::from_timestamp(ts, 0)
        .map(|dt| dt.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "1970-01-01".to_string())
}

pub(crate) fn is_all_day_utc(ts: i64) -> bool {
    DateTime::<Utc>::from_timestamp(ts, 0)
        .map(|dt| dt.format("%H:%M").to_string() == "23:59")
        .unwrap_or(false)
}

pub(crate) fn truncate_text(text: &str, max_length: usize) -> String {
    if text.chars().count() <= max_length {
        return text.to_string();
    }
    let keep = max_length.saturating_sub(3);
    let mut s: String = text.chars().take(keep).collect();
    s.push_str("...");
    s
}

pub(crate) fn cgi_escape(s: &str) -> String {
    // Matches Ruby CGI.escape (form_urlencoded encodes space as '+', leaves - . _ unencoded)
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub(crate) fn cgi_unescape(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
            out.push(b'%');
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(crate) fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

pub(crate) fn html_unescape(s: &str) -> String {
    let mut out = s
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&nbsp;", "\u{00a0}");
    // Numeric entities &#123; or &#x1F;
    if out.contains("&#") {
        let re = regex::Regex::new(r"&#(x[0-9a-fA-F]+|\d+);").unwrap();
        out = re
            .replace_all(&out, |caps: &regex::Captures<'_>| {
                let raw = &caps[1];
                let code = if let Some(hex) = raw.strip_prefix('x') {
                    u32::from_str_radix(hex, 16).ok()
                } else {
                    raw.parse::<u32>().ok()
                };
                code.and_then(char::from_u32)
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| caps[0].to_string())
            })
            .into_owned();
    }
    out
}

/// Strip `<style>...</style>` and HTML tags, unescaping basic entities (matches Nokogiri::HTML(s).text).
pub(crate) fn strip_html_text(html: &str) -> String {
    let style_re = regex::Regex::new(r"(?is)<style[^>]*>.*?</style>").unwrap();
    let without_style = style_re.replace_all(html, "");
    let tag_re = regex::Regex::new(r"(?s)<[^>]*>").unwrap();
    let stripped = tag_re.replace_all(&without_style, "");
    html_unescape(&stripped)
}

pub(crate) fn html_has_rich_tags(html: &str) -> bool {
    let re = regex::Regex::new(r#"(?i)<(?:img\b[^>]*\bsrc\s*=|a\b[^>]*\bhref\s*=|iframe\b[^>]*\bsrc\s*=)"#).unwrap();
    re.is_match(html)
}

pub(crate) fn markdown_to_html(md: &str) -> String {
    redcarpet::render_html(md, "")
}

pub(crate) fn child_el<'a, 'b>(node: Node<'a, 'b>, name: &str) -> Option<Node<'a, 'b>> {
    node.children()
        .find(|n| n.is_element() && n.tag_name().name() == name)
}

pub(crate) fn raw_text(node: Node<'_, '_>) -> String {
    let mut s = String::new();
    for c in node.children() {
        if c.is_text() {
            s.push_str(c.text().unwrap_or_default());
        }
    }
    s
}

pub(crate) fn child_text(node: Node<'_, '_>, name: &str) -> Option<String> {
    child_el(node, name).map(raw_text)
}

pub(crate) fn child_text_non_null(node: Node<'_, '_>, name: &str) -> Option<String> {
    let s = child_text(node, name)?;
    if s == XML_NULL_VALUE {
        return None;
    }
    Some(convert_file_path_tokens(&s))
}

pub(crate) fn child_bool(node: Node<'_, '_>, name: &str) -> bool {
    child_text_non_null(node, name)
        .map(|v| {
            let l = v.trim().to_ascii_lowercase();
            l == "1" || l == "true" || l == "y"
        })
        .unwrap_or(false)
}

pub(crate) fn child_i64(node: Node<'_, '_>, name: &str) -> Option<i64> {
    child_text(node, name)?.trim().parse::<i64>().ok()
}

pub(crate) fn child_f64(node: Node<'_, '_>, name: &str) -> Option<f64> {
    child_text(node, name)?.trim().parse::<f64>().ok()
}

pub(crate) fn score_from_fraction(fraction: Option<f64>) -> i64 {
    match fraction {
        None => 100,
        Some(f) => (100.0 * f) as i64,
    }
}
