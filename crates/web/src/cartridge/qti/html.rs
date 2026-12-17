//! HTML sanitization, text extraction, and attachment link rewriting for QTI items.
use canvas_web_core::user_content::sanitize;
use roxmltree::Node;
use std::collections::BTreeMap;

const WEBCT_REL_PREFIX: &str = "/webct/RelativeResourceManager/Template/";

pub(super) fn inner_xml<'a>(xml: &'a str, node: Node<'_, '_>) -> &'a str {
    let Some(first) = node.first_child() else {
        return "";
    };
    let last = node.last_child().unwrap();
    &xml[first.range().start..last.range().end]
}

pub(super) fn pct_unescape(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub(super) fn unescape_html_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        rest = &rest[pos + 1..];
        if let Some(semi) = rest.find(';') {
            let ent = &rest[..semi];
            let decoded = match ent {
                "amp" => Some("&".to_string()),
                "lt" => Some("<".to_string()),
                "gt" => Some(">".to_string()),
                "quot" => Some("\"".to_string()),
                "apos" | "#39" | "#x27" => Some("'".to_string()),
                "nbsp" => Some("\u{00a0}".to_string()),
                s if s.starts_with("#x") || s.starts_with("#X") => u32::from_str_radix(&s[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
                    .map(|c| c.to_string()),
                s if s.starts_with('#') => s[1..]
                    .parse::<u32>()
                    .ok()
                    .and_then(char::from_u32)
                    .map(|c| c.to_string()),
                _ => None,
            };
            if let Some(d) = decoded {
                out.push_str(&d);
                rest = &rest[semi + 1..];
                continue;
            }
        }
        out.push('&');
    }
    out.push_str(rest);
    out
}

pub(super) fn clear_html(input: &str) -> String {
    let mut no_tags = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '<' {
            let mut buf = String::new();
            let mut closed = false;
            for n in chars.by_ref() {
                if n == '>' {
                    closed = true;
                    break;
                }
                if n == '\n' {
                    buf.push(n);
                    break;
                }
                buf.push(n);
            }
            if !closed {
                no_tags.push('<');
                no_tags.push_str(&buf);
            }
        } else {
            no_tags.push(c);
        }
    }
    let mut out = String::with_capacity(no_tags.len());
    let mut rest = no_tags.as_str();
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        rest = &rest[pos + 1..];
        if let Some(semi) = rest.find(';') {
            let ent = &rest[..semi];
            if let Some(num) = ent.strip_prefix('#') {
                if let Ok(cp) = num.parse::<u32>() {
                    if let Some(ch) = char::from_u32(cp) {
                        out.push(ch);
                    }
                    rest = &rest[semi + 1..];
                    continue;
                }
            } else if !ent.is_empty() && ent.chars().all(|c| c.is_alphanumeric() || c == '_') {
                rest = &rest[semi + 1..];
                continue;
            }
        }
        out.push('&');
    }
    out.push_str(rest);
    let mut normalized = out;
    while normalized.contains("\\r\\n\\r\\n") {
        normalized = normalized.replace("\\r\\n\\r\\n", "\\r\\n");
    }
    normalized.replace("\\r\\n", "\n")
}

pub(super) fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn find_best_path_match<'a>(
    path: &str,
    path_map: &'a BTreeMap<String, String>,
    sorted_paths: &[String],
) -> Option<&'a str> {
    if let Some(id) = path_map.get(path) {
        return Some(id.as_str());
    }
    for k in sorted_paths {
        if k.ends_with(path) {
            return path_map.get(k).map(String::as_str);
        }
    }
    None
}

fn strip_dollar_tokens(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' {
            let mut j = i + 1;
            while j < bytes.len() && (bytes[j].is_ascii_uppercase() || bytes[j] == b'_') {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'$' {
                i = j + 1;
                continue;
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn rewrite_attr_value(
    raw: &str,
    path_map: &BTreeMap<String, String>,
    sorted_paths: &[String],
) -> Option<String> {
    let val = pct_unescape(&unescape_html_entities(raw));
    if val.starts_with(WEBCT_REL_PREFIX) {
        let stripped = val
            .replace(WEBCT_REL_PREFIX, "")
            .replace("RelativeResourceManager/Template/", "");
        let parts: Vec<&str> = stripped.split('/').collect();
        for i in 0..parts.len() {
            let cand = parts[i..].join("/");
            if let Some(mig_id) = find_best_path_match(&cand, path_map, sorted_paths) {
                return Some(format!("$CANVAS_OBJECT_REFERENCE$/attachments/{mig_id}"));
            }
        }
        return None;
    }
    let cleaned = strip_dollar_tokens(&val);
    find_best_path_match(&cleaned, path_map, sorted_paths)
        .map(|mig_id| format!("$CANVAS_OBJECT_REFERENCE$/attachments/{mig_id}"))
}

fn rewrite_html_file_links(
    html: &str,
    path_map: &BTreeMap<String, String>,
    sorted_paths: &[String],
) -> String {
    if path_map.is_empty() {
        return html.to_string();
    }
    let mut out = String::with_capacity(html.len());
    let bytes = html.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let start = i;
            if let Some(rel_end) = html[i..].find('>') {
                let tag = &html[start..=start + rel_end];
                out.push_str(&rewrite_tag_attrs(tag, path_map, sorted_paths));
                i = start + rel_end + 1;
                continue;
            }
        }
        let ch = html[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn rewrite_tag_attrs(
    tag: &str,
    path_map: &BTreeMap<String, String>,
    sorted_paths: &[String],
) -> String {
    let mut result = tag.to_string();
    for attr in ["rel", "href", "src", "data", "value"] {
        let needle_dq = format!(" {attr}=\"");
        let mut search_from = 0;
        while let Some(pos) = result[search_from..].find(&needle_dq) {
            let val_start = search_from + pos + needle_dq.len();
            if let Some(val_end_rel) = result[val_start..].find('"') {
                let val_end = val_start + val_end_rel;
                let raw_val = &result[val_start..val_end];
                if let Some(replaced) = rewrite_attr_value(raw_val, path_map, sorted_paths) {
                    result.replace_range(val_start..val_end, &replaced);
                    search_from = val_start + replaced.len() + 1;
                    continue;
                }
                search_from = val_end + 1;
            } else {
                break;
            }
        }
    }
    result
}

fn rewrite_webct_links(html: &str) -> String {
    let mut text = html.replace(WEBCT_REL_PREFIX, "");
    let marker = "webct/urw/";
    while let Some(pos) = text.find(marker) {
        let start = if pos > 0 && text.as_bytes()[pos - 1] == b'/' {
            pos - 1
        } else {
            pos
        };
        let after = &text[pos + marker.len()..];
        let Some(slash) = after.find('/') else {
            break;
        };
        let rest = &after[slash + 1..];
        let Some(id_rest) = rest.strip_prefix("RelativeResourceManager?contentID=") else {
            break;
        };
        let digits_len = id_rest
            .bytes()
            .take_while(|b| b.is_ascii_digit())
            .count();
        let id = &id_rest[..digits_len];
        let end = pos + marker.len() + slash + 1 + "RelativeResourceManager?contentID=".len() + digits_len;
        let replacement = format!("$CANVAS_OBJECT_REFERENCE$/attachments/{id}");
        text.replace_range(start..end, &replacement);
    }
    text
}

pub(super) fn sanitize_html_str(
    html: &str,
    path_map: &BTreeMap<String, String>,
    sorted_paths: &[String],
    remove_extraneous: bool,
) -> String {
    let mut cleaned = sanitize(html).unwrap_or_else(|_| html.to_string());
    cleaned = rewrite_html_file_links(&cleaned, path_map, sorted_paths);
    if remove_extraneous {
        cleaned = strip_extraneous_wrappers(&cleaned);
    }
    rewrite_webct_links(cleaned.trim()).replace("&nbsp;", "\u{00a0}")
}

fn strip_extraneous_wrappers(html: &str) -> String {
    let mut s = html.trim().to_string();
    loop {
        let trimmed = strip_leading_trailing_br(&s);
        s = trimmed.to_string();
        if let Some(inner) = unwrap_single_wrapper(&s) {
            s = inner.trim().to_string();
        } else {
            break;
        }
    }
    s
}

fn strip_leading_trailing_br(mut s: &str) -> &str {
    loop {
        s = s.trim();
        let lower = s.to_ascii_lowercase();
        if lower.starts_with("<br>") {
            s = &s[4..];
        } else if lower.starts_with("<br/>") {
            s = &s[5..];
        } else if lower.starts_with("<br />") {
            s = &s[6..];
        } else if lower.ends_with("<br>") {
            s = &s[..s.len() - 4];
        } else if lower.ends_with("<br/>") {
            s = &s[..s.len() - 5];
        } else if lower.ends_with("<br />") {
            s = &s[..s.len() - 6];
        } else {
            return s;
        }
    }
}

fn unwrap_single_wrapper(s: &str) -> Option<&str> {
    if !s.starts_with('<') || !s.ends_with('>') {
        return None;
    }
    let gt = s.find('>')?;
    let open = &s[1..gt];
    let (tag, attrs) = match open.find(char::is_whitespace) {
        Some(idx) => (&open[..idx], open[idx..].trim()),
        None => (open, ""),
    };
    if !matches!(tag, "p" | "div" | "span") {
        return None;
    }
    if !attrs.is_empty()
        && attrs != r#"class="FORMATTED_TEXT_BLOCK""#
        && attrs != r#"class="flow_1""#
    {
        return None;
    }
    let close_tag = format!("</{tag}>");
    if !s.ends_with(&close_tag) {
        return None;
    }
    let inner = &s[gt + 1..s.len() - close_tag.len()];
    // Make sure this closing tag actually matches the opening tag (not `<p>a</p><p>b</p>`).
    let mut depth = 1i32;
    let mut idx = 0;
    let open_prefix = format!("<{tag}");
    while idx < inner.len() {
        if inner[idx..].starts_with(&open_prefix) {
            let next_ch = inner[idx + open_prefix.len()..].chars().next();
            if matches!(next_ch, Some('>' | ' ' | '\t' | '\n' | '\r')) {
                depth += 1;
            }
        } else if inner[idx..].starts_with(&close_tag) {
            depth -= 1;
            if depth == 0 {
                return None;
            }
        }
        idx += inner[idx..].chars().next().unwrap().len_utf8();
    }
    Some(inner)
}

pub(super) fn detect_html(
    xml: &str,
    node: Node<'_, '_>,
    flavor: Option<&str>,
    path_map: &BTreeMap<String, String>,
    sorted_paths: &[String],
) -> (String, Option<String>) {
    if let Some(text_node) = node
        .descendants()
        .find(|n| n.tag_name().name() == "div" && n.attribute("class") == Some("text"))
    {
        return (collect_text(text_node).trim().to_string(), None);
    }
    let full_text = collect_text(node);
    let mut text = clear_html(&collapse_ws(&full_text)).trim().to_string();
    let html_div = node
        .descendants()
        .find(|n| n.tag_name().name() == "div" && n.attribute("class") == Some("html"));
    let self_html_div = node.tag_name().name().eq_ignore_ascii_case("div")
        && node
            .attribute("class")
            .is_some_and(|c| c.split_whitespace().any(|w| w == "html"));
    let html_node = html_div.is_some() || self_html_div || flavor == Some("angel");
    let mut is_html = html_node && flavor == Some("canvas");
    let raw_for_sanitize = if html_node {
        full_text.clone()
    } else {
        inner_xml(xml, node).to_string()
    };
    let sanitized = sanitize_html_str(&raw_for_sanitize, path_map, sorted_paths, true);
    if !sanitized.is_empty() {
        // Heuristic: sanitized has markup if it contains `<` (HTML elements).
        if sanitized.contains('<') {
            is_html = true;
        }
        if is_html {
            return (text, Some(sanitized));
        } else {
            text = collapse_ws(&unescape_html_entities(&sanitized));
        }
    }
    (text, None)
}

pub(super) fn collect_text(node: Node<'_, '_>) -> String {
    let mut out = String::new();
    for d in node.descendants() {
        if d.is_text() {
            if let Some(t) = d.text() {
                out.push_str(t);
            }
        }
    }
    out
}
