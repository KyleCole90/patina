//! Exact port of `I18nliner::PreProcessors::ErbPreProcessor` and Erubi ERB-to-Ruby extraction.
use super::inflector::{infer_key_from_str, normalize_whitespace};
use std::collections::HashMap;

/// Preprocess ERB (`<%= t do %> ... <% end %>`) and extract embedded Ruby code
/// while preserving exact 1-based line numbers.
pub fn erb_to_ruby(source: &str) -> Result<String, String> {
    let preprocessed = preprocess_t_blocks(source)?;
    Ok(extract_erb_ruby(&preprocessed))
}

fn is_erb_t_block_expr(tag: &str) -> bool {
    let Some(inner) = tag.strip_prefix("<%=").and_then(|s| s.strip_suffix("%>")) else {
        return false;
    };
    let s = inner.trim();
    let Some(rest) = s.strip_prefix('t') else {
        return false;
    };
    // Must not be an identifier like `table`
    if rest
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return false;
    }
    let rest = rest.trim_start();
    let rest = if let Some(after_parens) = rest.strip_prefix("()") {
        after_parens.trim_start()
    } else {
        rest
    };
    rest == "do" || rest == "{"
}

fn is_erb_block_expr(tag: &str) -> bool {
    let Some(inner) = tag.strip_prefix("<%=").and_then(|s| s.strip_suffix("%>")) else {
        return false;
    };
    let mut s = inner.trim_end();
    // Optional block params `|...|`
    if let Some(before_bar) = s.strip_suffix('|')
        && let Some(open_bar) = before_bar.rfind('|')
    {
        s = before_bar[..open_bar].trim_end();
    }
    if s.ends_with('{') {
        return true;
    }
    if let Some(before_do) = s.strip_suffix("do")
        && before_do
            .bytes()
            .last()
            .is_some_and(|b| b.is_ascii_whitespace())
    {
        return true;
    }
    false
}

fn is_erb_statement(tag: &str) -> bool {
    tag.starts_with("<%") && !tag.starts_with("<%=")
}

fn is_erb_end_statement(tag: &str) -> bool {
    let Some(inner) = tag.strip_prefix("<%").and_then(|s| s.strip_suffix("%>")) else {
        return false;
    };
    if inner.starts_with('=') {
        return false;
    }
    let s = inner.trim_start();
    if let Some(rest) = s.strip_prefix("end") {
        rest.is_empty()
            || !rest.bytes().next().unwrap().is_ascii_alphanumeric() && rest.as_bytes()[0] != b'_'
    } else if let Some(rest) = s.strip_prefix('}') {
        rest.is_empty()
            || (!rest.bytes().next().unwrap().is_ascii_alphanumeric() && rest.as_bytes()[0] != b'_')
    } else {
        false
    }
}

/// Split ERB source into alternating plain text and `<% ... %>` tokens.
fn tokenize_erb(source: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut pos = 0;
    while pos < source.len() {
        if let Some(rel_start) = source[pos..].find("<%") {
            let start = pos + rel_start;
            if start > pos {
                parts.push(&source[pos..start]);
            }
            if let Some(rel_end) = source[start + 2..].find("%>") {
                let end = start + 2 + rel_end + 2;
                parts.push(&source[start..end]);
                pos = end;
            } else {
                parts.push(&source[start..]);
                break;
            }
        } else {
            parts.push(&source[pos..]);
            break;
        }
    }
    parts
}

struct TBlockFrame {
    buffer: String,
    lines: usize,
}

fn preprocess_t_blocks(source: &str) -> Result<String, String> {
    if !source.contains("<%=") {
        return Ok(source.to_string());
    }
    let tokens = tokenize_erb(source);
    let mut out = String::with_capacity(source.len());
    let mut stack: Vec<TBlockFrame> = Vec::new();

    for tok in tokens {
        if stack.is_empty() {
            if is_erb_t_block_expr(tok) {
                stack.push(TBlockFrame {
                    buffer: String::new(),
                    lines: tok.bytes().filter(|&b| b == b'\n').count(),
                });
            } else {
                out.push_str(tok);
            }
        } else if is_erb_block_expr(tok) {
            if !is_erb_t_block_expr(tok) {
                return Err("can't nest block expressions inside a t block".into());
            }
            stack.push(TBlockFrame {
                buffer: String::new(),
                lines: tok.bytes().filter(|&b| b == b'\n').count(),
            });
        } else if is_erb_statement(tok) {
            if !is_erb_end_statement(tok) {
                return Err("can't nest statements inside a t block".into());
            }
            let frame = stack.pop().unwrap();
            let rendered = render_t_block(frame)?;
            if let Some(parent) = stack.last_mut() {
                parent.buffer.push_str(&rendered);
            } else {
                out.push_str(&rendered);
            }
        } else {
            stack.last_mut().unwrap().buffer.push_str(tok);
        }
    }

    if !stack.is_empty() {
        return Err("possibly unterminated block expression".into());
    }
    Ok(out)
}

fn render_t_block(frame: TBlockFrame) -> Result<String, String> {
    let lines = frame.lines + frame.buffer.bytes().filter(|&b| b == b'\n').count();

    // 1. Replace `<%= expr %>` with `__I18NLINER_N__`
    let mut temp_map: HashMap<String, String> = HashMap::new();
    let mut temp_counter = 0usize;
    let mut buf = String::with_capacity(frame.buffer.len());
    let mut pos = 0;
    let src = &frame.buffer;
    while pos < src.len() {
        if let Some(rel_s) = src[pos..].find("<%=") {
            let s = pos + rel_s;
            buf.push_str(&src[pos..s]);
            if let Some(rel_e) = src[s + 3..].find("%>") {
                let e = s + 3 + rel_e;
                let expr = src[s + 3..e].trim().to_string();
                let placeholder = format!("__I18NLINER_{temp_counter}__");
                temp_counter += 1;
                temp_map.insert(placeholder.clone(), expr);
                buf.push_str(&placeholder);
                pos = e + 2;
                continue;
            }
        }
        buf.push_str(&src[pos..]);
        break;
    }

    // 2. Extract HTML wrappers, then helper (`link_to`) wrappers
    let mut wrappers: Vec<String> = Vec::new();
    let after_html = extract_html_wrappers(&buf, &mut wrappers, &mut temp_map, &mut temp_counter)?;
    let after_helpers =
        extract_helper_wrappers(&after_html, &mut wrappers, &mut temp_map, &mut temp_counter);

    // 3. Replace remaining `__I18NLINER_N__` with `%{inferred_key}`
    let mut options: Vec<(String, String)> = Vec::new();
    let mut option_map: HashMap<String, String> = HashMap::new();
    let mut default = String::with_capacity(after_helpers.len());
    let mut i = 0;
    while i < after_helpers.len() {
        if let Some((ph, end)) = match_temp_placeholder(&after_helpers, i) {
            let expr = temp_map.get(ph).cloned().unwrap_or_default();
            let key = infer_interpolation_key(&expr, &option_map);
            if !option_map.contains_key(&key) {
                option_map.insert(key.clone(), expr.clone());
                options.push((key.clone(), expr));
            }
            default.push_str("%{");
            default.push_str(&key);
            default.push('}');
            i = end;
        } else {
            let ch = after_helpers[i..].chars().next().unwrap();
            default.push(ch);
            i += ch.len_utf8();
        }
    }

    let default = normalize_whitespace(&default, true);
    let key = infer_key_from_str(&default, false);

    let mut out = format!("<%= t :{key}, {}", ruby_double_quote(&default));
    out.push_str(", :i18nliner_inferred_key => (true)");
    for (k, v) in &options {
        out.push_str(&format!(", :{k} => ({v})"));
    }
    if !wrappers.is_empty() {
        out.push_str(&format!(", :wrappers => [{}]", wrappers.join(", ")));
    }
    if lines > 0 {
        for _ in 0..lines {
            out.push('\n');
        }
    } else {
        out.push(' ');
    }
    out.push_str("%>");
    Ok(out)
}

fn match_temp_placeholder(s: &str, pos: usize) -> Option<(&str, usize)> {
    let rest = s.get(pos..)?.strip_prefix("__I18NLINER_")?;
    let digits_end = rest
        .bytes()
        .position(|b| !b.is_ascii_digit())
        .unwrap_or(rest.len());
    if digits_end == 0 {
        return None;
    }
    if rest[digits_end..].starts_with("__") {
        let end = pos + "__I18NLINER_".len() + digits_end + 2;
        Some((&s[pos..end], end))
    } else {
        None
    }
}

fn infer_interpolation_key(expr: &str, others: &HashMap<String, String>) -> String {
    let mut key = expr.to_ascii_lowercase();
    if let Some(stripped) = key.strip_suffix(".html_safe") {
        key = stripped.to_string();
    }
    let mut cleaned = String::with_capacity(key.len());
    for ch in key.chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            cleaned.push(ch);
        } else {
            cleaned.push(' ');
        }
    }
    let mut norm = String::new();
    for word in cleaned.split_whitespace() {
        if !norm.is_empty() {
            norm.push('_');
        }
        norm.push_str(word);
    }
    // Ruby `key.slice!(20)` removes char at index 20 (yes, single-char slice in i18nliner!)
    if norm.len() > 20 {
        norm.remove(20);
    }
    let base = norm.clone();
    let mut candidate = norm;
    let mut idx = 0usize;
    while let Some(existing) = others.get(&candidate) {
        if existing == expr {
            break;
        }
        candidate = format!("{base}_{idx}");
        idx += 1;
    }
    candidate
}

fn find_or_add_wrapper(wrapper: String, wrappers: &mut Vec<String>) -> usize {
    if let Some(pos) = wrappers.iter().position(|w| w == &wrapper) {
        pos
    } else {
        let pos = wrappers.len();
        wrappers.push(wrapper);
        pos
    }
}

fn wrap_stars(text: &str, count: usize) -> String {
    let stars = "*".repeat(count);
    format!("{stars}{text}{stars}")
}

fn ruby_double_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '#' => out.push_str("\\#"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn prepare_wrapper(content: &str, placeholder_map: &HashMap<String, String>) -> String {
    let quoted = ruby_double_quote(content);
    let mut out = String::with_capacity(quoted.len());
    let mut i = 0;
    while i < quoted.len() {
        if let Some((ph, end)) = match_temp_placeholder(&quoted, i)
            && let Some(expr) = placeholder_map.get(ph)
        {
            out.push_str("#{");
            out.push_str(expr);
            out.push('}');
            i = end;
            continue;
        }
        let ch = quoted[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

#[derive(Debug)]
enum HtmlNode {
    Text(String),
    Element {
        raw: String,
        children: Vec<HtmlNode>,
    },
}

fn decode_html_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&'
            && let Some(rel_semi) = s[i + 1..].find(';')
            && rel_semi <= 10
        {
            let entity = &s[i + 1..i + 1 + rel_semi];
            let decoded = match entity {
                "amp" => Some("&".to_string()),
                "lt" => Some("<".to_string()),
                "gt" => Some(">".to_string()),
                "quot" => Some("\"".to_string()),
                "apos" => Some("'".to_string()),
                "nbsp" => Some("\u{00A0}".to_string()),
                e if e.starts_with("#x") || e.starts_with("#X") => u32::from_str_radix(&e[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
                    .map(|c| c.to_string()),
                e if e.starts_with('#') => e[1..]
                    .parse::<u32>()
                    .ok()
                    .and_then(char::from_u32)
                    .map(|c| c.to_string()),
                _ => None,
            };
            if let Some(rep) = decoded {
                out.push_str(&rep);
                i += 1 + rel_semi + 1;
                continue;
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn is_void_tag(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn parse_html_fragment(s: &str) -> Vec<HtmlNode> {
    fn parse_nodes(s: &str, mut i: usize, stop_tag: Option<&str>) -> (Vec<HtmlNode>, usize) {
        let mut nodes = Vec::new();
        let bytes = s.as_bytes();
        let mut text_start = i;

        while i < bytes.len() {
            if bytes[i] == b'<' {
                // Closing tag?
                if i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                    if let Some(rel_gt) = s[i + 2..].find('>') {
                        let tag_name = s[i + 2..i + 2 + rel_gt].trim().to_ascii_lowercase();
                        if stop_tag == Some(tag_name.as_str()) {
                            if i > text_start {
                                nodes.push(HtmlNode::Text(decode_html_entities(&s[text_start..i])));
                            }
                            return (nodes, i + 2 + rel_gt + 1);
                        }
                    }
                }
                // Opening tag?
                if i + 1 < bytes.len() && bytes[i + 1].is_ascii_alphabetic() {
                    let name_start = i + 1;
                    let mut name_end = name_start;
                    while name_end < bytes.len()
                        && (bytes[name_end].is_ascii_alphanumeric() || bytes[name_end] == b'-')
                    {
                        name_end += 1;
                    }
                    // Scan to matching '>' respecting quotes
                    let mut q = name_end;
                    let mut quote: Option<u8> = None;
                    while q < bytes.len() {
                        match quote {
                            Some(qc) if bytes[q] == qc => quote = None,
                            Some(_) => {}
                            None if bytes[q] == b'"' || bytes[q] == b'\'' => quote = Some(bytes[q]),
                            None if bytes[q] == b'>' => break,
                            None => {}
                        }
                        q += 1;
                    }
                    if q < bytes.len() && bytes[q] == b'>' {
                        if i > text_start {
                            nodes.push(HtmlNode::Text(decode_html_entities(&s[text_start..i])));
                        }
                        let tag_name = s[name_start..name_end].to_ascii_lowercase();
                        let self_closing = q > i && bytes[q - 1] == b'/';
                        let open_end = q + 1;
                        if self_closing || is_void_tag(&tag_name) {
                            nodes.push(HtmlNode::Element {
                                raw: s[i..open_end].to_string(),
                                children: Vec::new(),
                            });
                            i = open_end;
                            text_start = i;
                            continue;
                        }
                        let (children, close_end) = parse_nodes(s, open_end, Some(&tag_name));
                        nodes.push(HtmlNode::Element {
                            raw: s[i..close_end].to_string(),
                            children,
                        });
                        i = close_end;
                        text_start = i;
                        continue;
                    }
                }
            }
            let ch = s[i..].chars().next().unwrap();
            i += ch.len_utf8();
        }
        if i > text_start {
            nodes.push(HtmlNode::Text(decode_html_entities(&s[text_start..i])));
        }
        (nodes, i)
    }

    parse_nodes(s, 0, None).0
}

fn extract_single_text(children: &[HtmlNode]) -> Result<Option<String>, String> {
    let mut text: Option<String> = None;
    let mut queue: Vec<&HtmlNode> = children.iter().collect();
    let mut idx = 0;
    while idx < queue.len() {
        let node = queue[idx];
        idx += 1;
        match node {
            HtmlNode::Text(t) => {
                if !t.trim().is_empty() {
                    if text.is_some() {
                        return Err("multiple text nodes in html markup".into());
                    }
                    text = Some(t.clone());
                }
            }
            HtmlNode::Element { children, .. } => {
                queue.extend(children.iter());
            }
        }
    }
    Ok(text)
}

fn extract_html_wrappers(
    source: &str,
    wrappers: &mut Vec<String>,
    placeholder_map: &mut HashMap<String, String>,
    temp_counter: &mut usize,
) -> Result<String, String> {
    let nodes = parse_html_fragment(source);
    let mut default = String::with_capacity(source.len());
    for node in nodes {
        match node {
            HtmlNode::Text(t) => default.push_str(&t),
            HtmlNode::Element { raw, children } => {
                if let Some(text) = extract_single_text(&children)? {
                    let wrapper_raw = raw.replacen(&text, "\\1", 1);
                    let wrapper = prepare_wrapper(&wrapper_raw, placeholder_map);
                    let pos = find_or_add_wrapper(wrapper, wrappers);
                    default.push_str(&wrap_stars(&text, pos + 1));
                } else {
                    let key = format!("__I18NLINER_{}__", *temp_counter);
                    *temp_counter += 1;
                    placeholder_map.insert(
                        key.clone(),
                        format!("{}.html_safe", ruby_double_quote(&raw)),
                    );
                    default.push_str(&key);
                }
            }
        }
    }
    Ok(default)
}

/// Extract `link_to(arg0, ...)` helper wrappers (mirrors `ErbPreProcessor::Helper`).
fn extract_helper_wrappers(
    source: &str,
    wrappers: &mut Vec<String>,
    placeholder_map: &mut HashMap<String, String>,
    temp_counter: &mut usize,
) -> String {
    let mut out = String::with_capacity(source.len());
    let mut i = 0;
    while i < source.len() {
        if let Some((ph, end)) = match_temp_placeholder(source, i) {
            if let Some(expr) = placeholder_map.get(ph).cloned()
                && let Some((content, placeholder_expr, wrapper)) = parse_link_to_helper(&expr)
            {
                placeholder_map.remove(ph);
                let inner = if let Some(p_expr) = placeholder_expr {
                    let new_ph = format!("__I18NLINER_{}__", *temp_counter);
                    *temp_counter += 1;
                    placeholder_map.insert(new_ph.clone(), p_expr);
                    new_ph
                } else {
                    content
                };
                let pos = find_or_add_wrapper(wrapper, wrappers);
                out.push_str(&wrap_stars(&inner, pos + 1));
                i = end;
                continue;
            }
            out.push_str(ph);
            i = end;
        } else {
            let ch = source[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// Parse a bare `link_to(arg0, ...)` or `link_to arg0, ...` call.
/// Returns `(content, optional_placeholder_expr, wrapper_ruby_expr)`.
fn parse_link_to_helper(expr: &str) -> Option<(String, Option<String>, String)> {
    let s = expr.trim();
    let rest = s.strip_prefix("link_to")?;
    let next = rest.bytes().next()?;
    let (has_parens, args_str) = if next == b'(' {
        (true, rest.strip_prefix('(')?.strip_suffix(')')?)
    } else if next.is_ascii_whitespace() {
        (false, rest.trim_start())
    } else {
        return None;
    };
    // Find end of first argument (comma at depth 0, respecting quotes)
    let first_end = find_top_level_comma(args_str).unwrap_or(args_str.len());
    let arg0 = args_str[..first_end].trim();
    if arg0.is_empty() {
        return None;
    }
    let tail = &args_str[first_end..];
    let wrapper = if has_parens {
        format!("link_to(\"\\\\1\"{tail})")
    } else {
        format!("link_to(\"\\\\1\"{tail})")
    };
    if let Some(lit) = parse_simple_ruby_string(arg0) {
        Some((lit, None, wrapper))
    } else {
        Some((String::new(), Some(arg0.to_string()), wrapper))
    }
}

fn find_top_level_comma(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        if let Some(q) = quote {
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if bytes[i] == q {
                quote = None;
            }
        } else {
            match bytes[i] {
                b'"' | b'\'' => quote = Some(bytes[i]),
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => depth -= 1,
                b',' if depth == 0 => return Some(i),
                _ => {}
            }
        }
        i += 1;
    }
    None
}

fn parse_simple_ruby_string(s: &str) -> Option<String> {
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        let inner = &s[1..s.len() - 1];
        if inner.contains("#{") {
            return None;
        }
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some('r') => out.push('\r'),
                    Some(other) => out.push(other),
                    None => break,
                }
            } else {
                out.push(c);
            }
        }
        return Some(out);
    }
    if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        let inner = &s[1..s.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('\'') => out.push('\''),
                    Some('\\') => out.push('\\'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(c);
            }
        }
        return Some(out);
    }
    None
}

/// Extract Ruby code from ERB templates, preserving exact line numbers.
fn extract_erb_ruby(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut pos = 0;
    while pos < source.len() {
        let Some(rel_start) = source[pos..].find("<%") else {
            // Preserve newlines in trailing HTML
            for b in source[pos..].bytes() {
                if b == b'\n' {
                    out.push('\n');
                }
            }
            break;
        };
        let start = pos + rel_start;
        // Preserve newlines in HTML before `<%`
        for b in source[pos..start].bytes() {
            if b == b'\n' {
                out.push('\n');
            }
        }
        // Literal `<%%` in ERB
        if source[start..].starts_with("<%%") {
            pos = start + 3;
            continue;
        }
        let Some(rel_end) = source[start + 2..].find("%>") else {
            break;
        };
        let tag_body_start = start + 2;
        let tag_body_end = tag_body_start + rel_end;
        let raw_body = &source[tag_body_start..tag_body_end];
        pos = tag_body_end + 2;

        if raw_body.starts_with('#') {
            // ERB comment: emit only newlines to preserve line count
            for b in raw_body.bytes() {
                if b == b'\n' {
                    out.push('\n');
                }
            }
            continue;
        }

        let code = if let Some(rest) = raw_body.strip_prefix("==") {
            rest
        } else if let Some(rest) = raw_body.strip_prefix('=') {
            rest
        } else if let Some(rest) = raw_body.strip_prefix('-') {
            rest
        } else {
            raw_body
        };
        // Erubi always treats trailing `-` before `%>` as a trim marker.
        let code = code.strip_suffix('-').unwrap_or(code);

        // Preserve any leading/trailing spaces & newlines inside `code`; terminate with `;`
        // (unless the code ends with a comment `# ...` without newline, in which case we
        // must NOT append `;` on the same line—Wait: if the next HTML starts with `\n`, it's fine,
        // otherwise a trailing comment in `<% foo # bar %>` is rare; handle safely by only
        // appending `;` if the last line doesn't contain `#` outside strings, or better:
        // check `code.trim()`).
        out.push_str(code);
        let last_line = code.rsplit('\n').next().unwrap_or("");
        if !last_line.trim().is_empty() {
            // If the tag is `<% ... # comment %>` on a single line, don't put `;` inside the comment.
            // Wait: if we don't emit `\n`, the next tag on the same line could be commented out!
            // In Erubi, `<% ... %>` ALWAYS wraps/terminates statements with `;` (or `\n` for comments).
            // Only emit `;` when not ending in a `#` comment.
            if !ends_with_ruby_comment(last_line) {
                out.push(';');
            }
        }
    }
    out
}

fn ends_with_ruby_comment(line: &str) -> bool {
    let bytes = line.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        if let Some(q) = quote {
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if bytes[i] == q {
                quote = None;
            }
        } else {
            match bytes[i] {
                b'"' | b'\'' => quote = Some(bytes[i]),
                b'#' => {
                    // Not `#{` or `:'#`
                    if i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                        i += 1;
                    } else {
                        return true;
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    false
}
