use crate::util::{html_escape, html_unescape, topicize};
use crate::yard::{YardAppendix, YardClass, YardMethod};
use indexmap::IndexMap;
use regex::Regex;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

/// Exact `YARD::Tags::Library.visible_tags` list for `YARD::Docstring#blank?`.
const YARD_VISIBLE_TAGS: &[&str] = &[
    "abstract",
    "deprecated",
    "note",
    "todo",
    "example",
    "overload",
    "param",
    "option",
    "yield",
    "yieldparam",
    "yieldreturn",
    "return",
    "raise",
    "see",
    "author",
    "since",
    "version",
];

pub fn docstring_is_blank(meth: &YardMethod) -> bool {
    meth.docstring.trim().is_empty()
        && !meth.has_implicit_raise
        && !meth
            .tags
            .iter()
            .any(|t| YARD_VISIBLE_TAGS.contains(&t.tag_name.as_str()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LinkMode {
    Html,
    Markdown,
}

pub struct LinkContext<'a> {
    pub repo_root: &'a Path,
    pub resources: &'a [(String, Vec<&'a YardClass>)],
    pub appendix_by_key: &'a IndexMap<String, YardAppendix>,
    pub mode: LinkMode,
    /// Current object path (e.g. `AssignmentsApiController#index` or `AssignmentsApiController`)
    pub object_path: Option<&'a str>,
    /// Current object namespace (e.g. `AssignmentsApiController`)
    pub namespace_path: Option<&'a str>,
    /// Source type for codeblocks: `Some("ruby")` for Ruby objects, `None` for diskfiles/topic_doc.
    pub source_type: Option<&'a str>,
    /// Whether `parse_codeblocks` highlights Ruby (true in HTML, true in Markdown too because YARD HtmlHelper runs).
    pub highlight: bool,
    /// When the current YARD `object` is a `String` (diskfile or topic_doc), YARD's `resolve_links`
    /// replaces every `{...}` with `object` verbatim!
    pub string_object: Option<&'a str>,
}

impl<'a> LinkContext<'a> {
    pub fn ext(&self) -> &'static str {
        match self.mode {
            LinkMode::Html => "html",
            LinkMode::Markdown => "md",
        }
    }

    pub fn lookup_topic(&self, controller_path: &str) -> Option<(&'a str, &'a YardClass)> {
        for (res, ctrls) in self.resources {
            for &c in ctrls {
                if c.path == controller_path {
                    return Some((res.as_str(), c));
                }
            }
        }
        None
    }

    pub fn lookup_appendix(&self, title: &str) -> Option<&'a YardAppendix> {
        if let Some(op) = self.object_path {
            let key = format!(".appendix.{op}.{title}");
            if let Some(a) = self.appendix_by_key.get(&key) {
                return Some(a);
            }
        }
        if let Some(ns) = self.namespace_path {
            let key = format!(".appendix.{ns}.{title}");
            if let Some(a) = self.appendix_by_key.get(&key) {
                return Some(a);
            }
        }
        None
    }
}

pub fn htmlify_markdown(text: &str, ctx: &LinkContext<'_>) -> String {
    let html = redcarpet::render_yard_markdown(text);
    let html = resolve_links(&html, ctx);
    parse_codeblocks(&html, ctx)
}

pub fn htmlify_rdoc(text: &str, ctx: &LinkContext<'_>) -> String {
    if text.is_empty() {
        return String::new();
    }
    let html = rdoc_to_html(text);
    let html = resolve_links(&html, ctx);
    parse_codeblocks(&html, ctx)
}

pub fn htmlify_line(text: Option<&str>, ctx: &LinkContext<'_>) -> String {
    let inner = match text {
        Some(t) if !t.is_empty() => htmlify_rdoc(t, ctx),
        _ => String::new(),
    };
    format!("<div class='inline'>{inner}</div>")
}

pub fn link_url(url: &str, title: Option<&str>, extra_title: Option<&str>) -> String {
    let display = title.unwrap_or(url).replace(['\r', '\n'], " ");
    let title_attr = extra_title
        .map(|t| html_escape(&t.replace(['\r', '\n'], " ")))
        .unwrap_or_else(|| html_escape(&display));
    static SCHEME_RE: OnceLock<Regex> = OnceLock::new();
    let scheme_re = SCHEME_RE.get_or_init(|| Regex::new(r"^\w+://").unwrap());
    let mut attrs = format!("href=\"{url}\"");
    if scheme_re.is_match(url) {
        attrs.push_str(" target=\"_parent\"");
    }
    attrs.push_str(&format!(" title=\"{title_attr}\""));
    format!("<a {attrs}>{display}</a>").replace(['\r', '\n'], " ")
}

pub fn urlencode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for &b in text.as_bytes() {
        if b == b' ' {
            out.push('+');
        } else if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}


pub fn linkify(name: &str, title: Option<&str>, ctx: &LinkContext<'_>) -> String {
    let ext = ctx.ext();

    // 1. api:ControllerName#method_name
    if let Some(rest) = name.strip_prefix("api:") {
        if let Some((ctrl_path, action)) = rest.split_once('#') {
            if let Some((topic, ctrl)) = ctx.lookup_topic(ctrl_path) {
                let file = format!("{}.{ext}", topicize(topic));
                let cname = if !ctrl.namespace.is_empty() {
                    let ns_short = ctrl.namespace.rsplit("::").next().unwrap_or(&ctrl.namespace);
                    format!("{ns_short}/{}", ctrl.name)
                } else {
                    ctrl.name.clone()
                };
                let anchor_ctrl = topicize(&cname).replacen("_controller", "", 1);
                let url = format!("{file}#method.{anchor_ctrl}.{action}");
                return link_url(&url, title, None);
            }
        }
        // 2. api:ControllerName:Object+Name
        if let Some((scope, res)) = rest.split_once(':') {
            let scope_lower = scope.to_lowercase();
            let res_name = res.replace('+', " ");
            let url = format!("{scope_lower}.{ext}#{res_name}");
            let disp = title.unwrap_or(&res_name);
            return link_url(&url, Some(disp), None);
        }
    }

    // 3. Appendix:
    if name == "Appendix:" {
        if let Some(app_name) = title {
            if let Some(app) = ctx.lookup_appendix(app_name) {
                if let Some((topic, _)) = ctx.lookup_topic(&app.namespace) {
                    let file = format!("{}.{ext}", topicize(topic));
                    let bookmark = format!("{}-appendix", app.name.replace(' ', "+"));
                    return link_url(&format!("{file}#{bookmark}"), Some(&app.title), None);
                }
            }
        }
    }

    // 4. include:file:<path>
    if let Some(inc_path) = name.strip_prefix("include:file:") {
        let full = ctx.repo_root.join(inc_path);
        if let Ok(contents) = fs::read_to_string(&full) {
            let sub_ctx = LinkContext {
                source_type: None,
                ..*ctx
            };
            let rendered = if inc_path.ends_with(".md") || inc_path.ends_with(".markdown") {
                htmlify_markdown(&contents, &sub_ctx)
            } else {
                htmlify_rdoc(&contents, &sub_ctx)
            };
            return format!("<div class=\"maruku_wrapper_div\">{rendered}</div>").replace("<div class=\"maruku_wrapper_div\">", "").replace("</div>", "");
        }
    }

    // 5. file:<path>[#anchor]
    if let Some(file_ref) = name.strip_prefix("file:") {
        let (fpath, anchor) = match file_ref.split_once('#') {
            Some((p, a)) => (p, Some(a)),
            None => (file_ref, None),
        };
        let fname = fpath.rsplit('/').next().unwrap_or(fpath);
        let base = fname
            .strip_suffix(".md")
            .or_else(|| fname.strip_suffix(".html"))
            .unwrap_or(fname);
        let mut url = if fname.ends_with(".html") || fname.ends_with(".md") {
            if ctx.mode == LinkMode::Markdown && fname.ends_with(".html") {
                format!("{base}.md")
            } else {
                fname.to_string()
            }
        } else {
            format!("file.{base}.{ext}")
        };
        if let Some(anc) = anchor {
            url.push('#');
            url.push_str(&urlencode(anc));
        }
        let disp = title.unwrap_or(base);
        return link_url(&url, Some(disp), None);
    }

    // 6. External URL (http://, https://, mailto:, etc.)
    static URL_RE: OnceLock<Regex> = OnceLock::new();
    let url_re = URL_RE.get_or_init(|| Regex::new(r"^[a-zA-Z][a-zA-Z0-9+.-]*://|^mailto:").unwrap());
    if url_re.is_match(name) {
        return link_url(name, title, None);
    }

    // 7. Unresolved reference -> return title or name verbatim
    title.unwrap_or(name).to_string()
}

/// Mirrors `YARD::Templates::Helpers::HtmlHelper#resolve_links`.
pub fn resolve_links(text: &str, ctx: &LinkContext<'_>) -> String {
    // Track <pre>/<code>/<tt> nesting so we don't resolve `{...}` inside code tags.
    let bytes = text.as_bytes();
    let n = bytes.len();
    let mut out = String::with_capacity(n);
    let mut i = 0;
    let mut code_tags: i32 = 0;

    while i < n {
        if bytes[i] == b'<' {
            // Check `<(/)?(pre|code|tt)`
            let rest = &text[i..];
            let (is_close, after) = if let Some(r) = rest.strip_prefix("</") {
                (true, r)
            } else {
                (false, &rest[1..])
            };
            let tag_match = if let Some(after_tag) = strip_prefix_ci(after, "pre") {
                if after_tag.is_empty() || !after_tag.as_bytes()[0].is_ascii_alphanumeric() {
                    Some(3)
                } else {
                    None
                }
            } else if let Some(after_tag) = strip_prefix_ci(after, "code") {
                if after_tag.is_empty() || !after_tag.as_bytes()[0].is_ascii_alphanumeric() {
                    Some(4)
                } else {
                    None
                }
            } else if let Some(after_tag) = strip_prefix_ci(after, "tt") {
                if after_tag.is_empty() || !after_tag.as_bytes()[0].is_ascii_alphanumeric() {
                    Some(2)
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(tlen) = tag_match {
                code_tags += if is_close { -1 } else { 1 };
                let advance = (if is_close { 2 } else { 1 }) + tlen;
                out.push_str(&text[i..i + advance]);
                i += advance;
                continue;
            }
            out.push('<');
            i += 1;
            continue;
        }

        if code_tags == 0 {
            // Check escape `\{` or `!{`
            if (bytes[i] == b'\\' || bytes[i] == b'!') && i + 1 < n && bytes[i + 1] == b'{' {
                if let Some((end_brace, _, _)) = match_yard_brace(text, i + 1) {
                    out.push_str(&text[i + 1..=end_brace]);
                    i = end_brace + 1;
                    continue;
                }
            }
            if bytes[i] == b'{' {
                if let Some((end_brace, raw_name, raw_title)) = match_yard_brace(text, i) {
                    if !raw_name.starts_with('|') {
                        // Handle Redcarpet autolink inside `{http://... title}` -> `{<a href="...">...</a> title}`
                        let (mut name, mut title) = (raw_name.to_string(), raw_title.map(str::to_string));
                        if name == "<a" {
                            if let Some(ref t) = title {
                                static A_RE: OnceLock<Regex> = OnceLock::new();
                                let a_re = A_RE.get_or_init(|| {
                                    Regex::new(r#"(?s)href=["'](.+?)["'].*>.*</a>\s*(.*)\z"#).unwrap()
                                });
                                if let Some(cap) = a_re.captures(t) {
                                    name = cap.get(1).unwrap().as_str().to_string();
                                    let t2 = cap.get(2).unwrap().as_str().to_string();
                                    title = if t2.is_empty() { None } else { Some(t2) };
                                }
                            }
                        }
                        let name = html_unescape(&name);
                        if let Some(str_obj) = ctx.string_object {
                            out.push_str(str_obj);
                            i = end_brace + 1;
                            continue;
                        }
                        if name.starts_with("include:file:") {
                            let inc_path = name.strip_prefix("include:file:").unwrap();
                            let full = ctx.repo_root.join(inc_path);
                            if let Ok(contents) = fs::read_to_string(&full) {
                                let sub_ctx = LinkContext {
                                    source_type: None,
                                    string_object: None,
                                    ..*ctx
                                };
                                let rendered = if inc_path.ends_with(".md") || inc_path.ends_with(".markdown") {
                                    htmlify_markdown(&contents, &sub_ctx)
                                } else {
                                    htmlify_rdoc(&contents, &sub_ctx)
                                };
                                // YARD `insert_include`: `.gsub(%r{\A\s*<p>|</p>\s*\Z}, '')`
                                static STRIP_P_START: OnceLock<Regex> = OnceLock::new();
                                static STRIP_P_END: OnceLock<Regex> = OnceLock::new();
                                let s_re = STRIP_P_START.get_or_init(|| Regex::new(r"\A\s*<p>").unwrap());
                                let e_re = STRIP_P_END.get_or_init(|| Regex::new(r"</p>\s*\z").unwrap());
                                let stripped = s_re.replace(&rendered, "");
                                let stripped = e_re.replace(&stripped, "");
                                out.push_str(&stripped);
                                i = end_brace + 1;
                                continue;
                            }
                        }
                        let resolved = linkify(&name, title.as_deref(), ctx);
                        out.push_str(&resolved);
                        i = end_brace + 1;
                        continue;
                    }
                }
            }
        }

        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}


fn strip_prefix_ci<'a>(s: &'a str, pfx: &str) -> Option<&'a str> {
    if s.as_bytes()
        .get(..pfx.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(pfx.as_bytes()))
    {
        Some(&s[pfx.len()..])
    } else {
        None
    }
}

fn match_yard_brace(text: &str, open_idx: usize) -> Option<(usize, &str, Option<&str>)> {
    let rest = &text[open_idx + 1..];
    if rest.starts_with('}') {
        return None;
    }
    let close_rel = rest.find('}')?;
    let inner = &rest[..close_rel];
    let after = &rest[close_rel + 1..];
    // Lookahead `(?=[\W<]|.+</|$)`
    let ok_after = after.is_empty()
        || !after.chars().next().unwrap().is_alphanumeric()
            && after.chars().next().unwrap() != '_'
        || after.contains("</");
    if !ok_after {
        return None;
    }
    // Split inner into `(\S+?)(?:\s([^\}]*?\S))?`
    let first_ws = inner.find(char::is_whitespace);
    let (name, title) = match first_ws {
        Some(ws_idx) => {
            if ws_idx == 0 {
                return None;
            }
            let t = &inner[ws_idx + 1..];
            if t.is_empty() || t.chars().last().unwrap().is_whitespace() {
                return None;
            }
            (&inner[..ws_idx], Some(t))
        }
        None => (inner, None),
    };
    Some((open_idx + 1 + close_rel, name, title))
}

/// Mirrors `YARD::Templates::Helpers::HtmlHelper#parse_codeblocks`.
pub fn parse_codeblocks(html: &str, ctx: &LinkContext<'_>) -> String {
    static PRE_RE: OnceLock<Regex> = OnceLock::new();
    let re = PRE_RE.get_or_init(|| {
        Regex::new(r#"(?s)<pre((?:\s+\w+="(?:.+?)")*)\s*>(?:\s*<code((?:\s+\w+="(?:.+?)")*)\s*>)?(.+?)(?:</code>\s*)?</pre>"#).unwrap()
    });
    re.replace_all(html, |caps: &regex::Captures<'_>| {
        let pre_attrs = caps.get(1).map_or("", |m| m.as_str());
        let code_attrs = caps.get(2).map_or("", |m| m.as_str());
        let raw_body = caps.get(3).map_or("", |m| m.as_str());

        let (bang_lang, stripped_body) = parse_lang_for_codeblock(raw_body);
        let detected = bang_lang
            .or_else(|| detect_lang_in_attrs(pre_attrs, code_attrs))
            .or_else(|| ctx.source_type.map(str::to_string));

        let lang_str = detected.as_deref().unwrap_or("");
        let body = if ctx.highlight {
            let unescaped = html_unescape(stripped_body);
            // YARD `html_syntax_highlight(source, language)`: `type ||= new_type || :ruby`
            if lang_str == "ruby" || lang_str.is_empty() {
                highlight_ruby(&unescaped)
            } else {
                html_escape(&unescaped)
            }
        } else {
            raw_body.to_string()
        };

        let classes = if lang_str.is_empty() {
            "code".to_string()
        } else {
            format!("code {lang_str}")
        };
        format!("<pre class=\"{classes}\"><code class=\"{lang_str}\">{body}</code></pre>")
    })
    .into_owned()
}

fn parse_lang_for_codeblock(s: &str) -> (Option<String>, &str) {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"\A\s*!!!([\w.+-]+)[ \t]*\r?\n").unwrap());
    if let Some(m) = re.captures(s) {
        let lang = m.get(1).unwrap().as_str().to_string();
        let rest = &s[m.get(0).unwrap().end()..];
        (Some(lang), rest)
    } else {
        (None, s)
    }
}

fn detect_lang_in_attrs(pre_attrs: &str, code_attrs: &str) -> Option<String> {
    static DATA_LANG: OnceLock<Regex> = OnceLock::new();
    static LANG: OnceLock<Regex> = OnceLock::new();
    static CLASS: OnceLock<Regex> = OnceLock::new();
    let dl = DATA_LANG.get_or_init(|| Regex::new(r#"\bdata-lang="(.+?)""#).unwrap());
    let lg = LANG.get_or_init(|| Regex::new(r#"\blang="(.+?)""#).unwrap());
    let cl = CLASS.get_or_init(|| Regex::new(r#"\bclass="(.+?)""#).unwrap());
    if let Some(c) = dl.captures(code_attrs) {
        return Some(c[1].to_string());
    }
    if let Some(c) = lg.captures(pre_attrs) {
        return Some(c[1].to_string());
    }
    if let Some(c) = cl.captures(code_attrs) {
        return Some(c[1].to_string());
    }
    None
}

// ============================================================================
// YARD Ruby Syntax Highlighter (for `<pre class="code ruby">`)
// ============================================================================

const RUBY_KEYWORDS: &[&str] = &[
    "alias", "and", "begin", "break", "case", "class", "def", "defined?", "do", "else", "elsif",
    "end", "ensure", "false", "for", "if", "in", "module", "next", "nil", "not", "or", "redo",
    "rescue", "retry", "return", "self", "super", "then", "true", "undef", "unless", "until",
    "when", "while", "yield",
];

fn highlight_ruby(src: &str) -> String {
    // YARD's `html_syntax_highlight_ruby` uses Ripper; on a Ruby syntax error
    // (such as English prose with an unclosed apostrophe like `topic's`, or
    // malformed tokens) it falls back to `h(source)`.
    if !looks_like_valid_ruby(src) {
        return html_escape(src);
    }
    let bytes = src.as_bytes();
    let n = bytes.len();
    let mut i = 0;
    let mut out = String::with_capacity(n * 2);

    while i < n {
        let b = bytes[i];
        match b {
            b'#' => {
                let start = i;
                while i < n && bytes[i] != b'\n' {
                    i += 1;
                }
                out.push_str("<span class='comment'>");
                out.push_str(&html_escape(&src[start..i]));
                out.push_str("</span>");
            }
            b'"' | b'\'' => {
                let q = b;
                let start = i;
                i += 1;
                let content_start = i;
                while i < n && bytes[i] != q {
                    if bytes[i] == b'\\' && i + 1 < n {
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                let content_end = i;
                let has_end = i < n && bytes[i] == q;
                if has_end {
                    i += 1;
                }
                let qstr = html_escape(&src[start..start + 1]);
                out.push_str("<span class='tstring'><span class='tstring_beg'>");
                out.push_str(&qstr);
                out.push_str("</span>");
                if content_end > content_start {
                    out.push_str("<span class='tstring_content'>");
                    out.push_str(&html_escape(&src[content_start..content_end]));
                    out.push_str("</span>");
                }
                if has_end {
                    if i < n && bytes[i] == b':' && (i + 1 >= n || bytes[i + 1] != b':') {
                        i += 1;
                        // YARD 0.9.38 Ripper quirk: `on_label_end` emits `<span class='label_end'>":</span>`
                        // without closing the outer `<span class='tstring'>`.
                        out.push_str("<span class='label_end'>");
                        out.push_str(&qstr);
                        out.push_str(":</span>");
                    } else {
                        out.push_str("<span class='tstring_end'>");
                        out.push_str(&qstr);
                        out.push_str("</span></span>");
                    }
                } else {
                    out.push_str("</span>");
                }
            }
            b'$' if i + 1 < n && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_') => {
                let start = i;
                i += 1;
                while i < n && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                out.push_str("<span class='gvar'>");
                out.push_str(&html_escape(&src[start..i]));
                out.push_str("</span>");
            }
            b':' if i + 1 < n && bytes[i + 1] == b':' => {
                out.push_str("<span class='op'>::</span>");
                i += 2;
            }
            b':' if i + 1 < n && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_') => {
                let start = i;
                i += 1;
                while i < n && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                out.push_str("<span class='symbol'>");
                out.push_str(&html_escape(&src[start..i]));
                out.push_str("</span>");
            }
            b'0'..=b'9' => {
                let start = i;
                let mut is_float = false;
                while i < n && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                    i += 1;
                }
                if i + 1 < n && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                    is_float = true;
                    i += 1;
                    while i < n && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                        i += 1;
                    }
                }
                let cls = if is_float { "float" } else { "int" };
                out.push_str(&format!("<span class='{cls}'>{}</span>", &src[start..i]));
            }
            b'A'..=b'Z' | b'a'..=b'z' | b'_' => {
                let start = i;
                let is_const = b.is_ascii_uppercase();
                while i < n && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                if i < n && (bytes[i] == b'?' || bytes[i] == b'!') {
                    i += 1;
                }
                let word = &src[start..i];
                // Check keyword hash label `key:`
                if i < n && bytes[i] == b':' && (i + 1 >= n || bytes[i + 1] != b':') {
                    i += 1;
                    out.push_str(&format!(
                        "<span class='label'>{}:</span>",
                        html_escape(word)
                    ));
                } else if RUBY_KEYWORDS.contains(&word) {
                    out.push_str(&format!("<span class='kw'>{word}</span>"));
                } else if is_const {
                    out.push_str(&format!("<span class='const'>{word}</span>"));
                } else {
                    out.push_str(&format!(
                        "<span class='id identifier rubyid_{word}'>{word}</span>"
                    ));
                }
            }
            b'{' => {
                out.push_str("<span class='lbrace'>{</span>");
                i += 1;
            }
            b'}' => {
                out.push_str("<span class='rbrace'>}</span>");
                i += 1;
            }
            b'[' => {
                out.push_str("<span class='lbracket'>[</span>");
                i += 1;
            }
            b']' => {
                out.push_str("<span class='rbracket'>]</span>");
                i += 1;
            }
            b'(' => {
                out.push_str("<span class='lparen'>(</span>");
                i += 1;
            }
            b')' => {
                out.push_str("<span class='rparen'>)</span>");
                i += 1;
            }
            b',' => {
                out.push_str("<span class='comma'>,</span>");
                i += 1;
            }
            b'.' => {
                out.push_str("<span class='period'>.</span>");
                i += 1;
            }
            b'=' if i + 1 < n && bytes[i + 1] == b'>' => {
                out.push_str("<span class='op'>=&gt;</span>");
                i += 2;
            }
            b'=' | b'+' | b'-' | b'*' | b'/' | b'<' | b'>' | b'!' | b'&' | b'|' => {
                let start = i;
                i += 1;
                while i < n && matches!(bytes[i], b'=' | b'<' | b'>' | b'&' | b'|') {
                    i += 1;
                }
                out.push_str(&format!(
                    "<span class='op'>{}</span>",
                    html_escape(&src[start..i])
                ));
            }
            _ => {
                let ch = src[i..].chars().next().unwrap();
                out.push_str(&html_escape(&ch.to_string()));
                i += ch.len_utf8();
            }
        }
    }
    out
}

fn looks_like_valid_ruby(src: &str) -> bool {
    let bytes = src.as_bytes();
    let n = bytes.len();
    let mut i = 0;
    let mut parens = 0i32;
    let mut brackets = 0i32;
    let mut braces = 0i32;
    while i < n {
        let b = bytes[i];
        match b {
            b'#' => {
                while i < n && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'"' | b'\'' => {
                let q = b;
                i += 1;
                let mut closed = false;
                while i < n {
                    if bytes[i] == b'\\' && i + 1 < n {
                        i += 2;
                    } else if bytes[i] == q {
                        i += 1;
                        closed = true;
                        break;
                    } else {
                        i += 1;
                    }
                }
                if !closed {
                    return false;
                }
                // Bare `"key": val` outside `{...}` and `(...)` is invalid Ruby syntax.
                if braces == 0 && parens == 0 && i < n && bytes[i] == b':' && (i + 1 >= n || bytes[i + 1] != b':') {
                    return false;
                }
                // String literal followed by space + `(` (e.g. `"media_recording" (Only valid...)`) is invalid Ruby.
                let mut k = i;
                while k < n && matches!(bytes[k], b' ' | b'\t') {
                    k += 1;
                }
                if k < n && bytes[k] == b'(' {
                    return false;
                }
            }
            b'(' => {
                parens += 1;
                i += 1;
            }
            b')' => {
                parens -= 1;
                if parens < 0 {
                    return false;
                }
                i += 1;
            }
            b'[' => {
                brackets += 1;
                i += 1;
            }
            b']' => {
                brackets -= 1;
                if brackets < 0 {
                    return false;
                }
                i += 1;
            }
            b'{' => {
                braces += 1;
                i += 1;
            }
            b'}' => {
                braces -= 1;
                if braces < 0 {
                    return false;
                }
                i += 1;
            }
            b':' if braces == 0 && parens == 0 && brackets == 0 => {
                // `ident:` at top level (not `::` and not symbol `:ident` after space/op) is invalid Ruby.
                if i > 0
                    && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_')
                    && (i + 1 >= n || bytes[i + 1] != b':')
                {
                    return false;
                }
                i += 1;
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                while i < n && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
            }
            b'0'..=b'9' => {
                // Check for invalid Ruby token like `4TVeERS...` (digit followed by non-hex/exp letter)
                let start = i;
                while i < n && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                    i += 1;
                }
                if i < n && bytes[i].is_ascii_alphabetic() {
                    let is_radix = i == start + 1
                        && bytes[start] == b'0'
                        && matches!(bytes[i], b'x' | b'X' | b'b' | b'B' | b'o' | b'O' | b'd' | b'D');
                    let is_exp = matches!(bytes[i], b'e' | b'E')
                        && i + 1 < n
                        && (bytes[i + 1].is_ascii_digit() || matches!(bytes[i + 1], b'+' | b'-'));
                    if !is_radix && !is_exp {
                        return false;
                    }
                }
            }
            _ => i += 1,
        }
    }
    if parens != 0 || brackets != 0 || braces != 0 {
        return false;
    }
    for line in src.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if t.starts_with("http://")
            || t.starts_with("https://")
            || t.starts_with("GET ")
            || t.starts_with("POST ")
            || t.starts_with("PUT ")
            || t.starts_with("DELETE ")
            || t == "GET"
            || t == "POST"
            || t == "PUT"
            || t == "DELETE"
            || t.starts_with("HTTP/")
            || t.starts_with("curl ")
            || t.starts_with("* ")
            || t.starts_with("//")
            || t.starts_with("@example")
            || t.contains(" : ")
            || t.contains(", and ")
            || t.contains("<JWT ")
            || (t.starts_with('/') && (t.contains('?') || t.contains('<')))
        {
            return false;
        }
        // Top-level comma-terminated line outside any brackets/braces/parens (e.g. JSON fragment line)
        if t.ends_with(',') && !src.contains('[') && !src.contains('{') && !src.contains('(') {
            return false;
        }
        // CSV line like `a,b,c` at top level (multiple commas, no `=`, no `[]`/`()`/`{}`)
        if t.matches(',').count() >= 2
            && !t.contains('=')
            && !t.contains('[')
            && !t.contains('(')
            && !t.contains('{')
            && !t.contains('"')
            && !t.contains('\'')
        {
            return false;
        }
        // Prose sentences ending in `.` after a quoted string or word (e.g. `or "course_456".`)
        if t.ends_with('.') && !t.ends_with("..") {
            return false;
        }
    }
    true
}

// ============================================================================
// RDoc::Markup::ToHtml Subset (matching RDoc 6.x used by Ruby 3.4 + YARD 0.9.38)
// ============================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
enum ListKind {
    Bullet,
    Number,
    Note,
    Label,
}

pub fn rdoc_to_html(input: &str) -> String {
    let lines: Vec<&str> = input
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let mut out = String::new();
    render_rdoc_blocks(&lines, 0, &mut out);
    out
}


fn line_indent(s: &str) -> usize {
    let mut col = 0;
    for b in s.bytes() {
        match b {
            b' ' => col += 1,
            b'\t' => col = (col / 8 + 1) * 8,
            _ => break,
        }
    }
    col
}

fn strip_indent(s: &str, amount: usize) -> &str {
    let mut col = 0;
    for (i, b) in s.bytes().enumerate() {
        if col >= amount {
            return &s[i..];
        }
        match b {
            b' ' => col += 1,
            b'\t' => col = (col / 8 + 1) * 8,
            _ => return &s[i..],
        }
    }
    ""
}

fn detect_list_marker(s: &str) -> Option<(ListKind, usize, String, String)> {
    // Returns (kind, body_indent_delta, label, rest_of_first_line)
    static BULLET_RE: OnceLock<Regex> = OnceLock::new();
    static NUM_RE: OnceLock<Regex> = OnceLock::new();
    static LABEL_RE: OnceLock<Regex> = OnceLock::new();
    static NOTE_RE: OnceLock<Regex> = OnceLock::new();
    let bullet_re = BULLET_RE.get_or_init(|| Regex::new(r"^([*-])\s+(.*)$").unwrap());
    let num_re = NUM_RE.get_or_init(|| Regex::new(r"^(\d+\.)\s+(.*)$").unwrap());
    let label_re = LABEL_RE.get_or_init(|| Regex::new(r"^\[([^\]]+)\]\s*(.*)$").unwrap());
    let note_re = NOTE_RE.get_or_init(|| Regex::new(r"^(.+?)::(?:\s+(.*)|$)").unwrap());

    if let Some(cap) = bullet_re.captures(s) {
        let rest = cap.get(2).unwrap();
        return Some((ListKind::Bullet, rest.start(), String::new(), rest.as_str().to_string()));
    }
    if let Some(cap) = num_re.captures(s) {
        let rest = cap.get(2).unwrap();
        return Some((ListKind::Number, rest.start(), String::new(), rest.as_str().to_string()));
    }
    if let Some(cap) = label_re.captures(s) {
        let label = cap.get(1).unwrap().as_str().to_string();
        let rest = cap.get(2).unwrap();
        let delta = if rest.as_str().is_empty() { 2 } else { rest.start() };
        return Some((ListKind::Label, delta, label, rest.as_str().to_string()));
    }
    if let Some(cap) = note_re.captures(s) {
        let label = cap.get(1).unwrap().as_str().to_string();
        // Avoid matching `Foo::Bar` class paths inside prose
        if !label.contains("http") && (cap.get(2).is_some() || s.ends_with("::")) {
            let rest_str = cap.get(2).map_or("", |m| m.as_str());
            let delta = cap.get(2).map_or(2, |m| m.start());
            return Some((ListKind::Note, delta, label, rest_str.to_string()));
        }
    }
    None
}

fn render_rdoc_blocks(lines: &[&str], base_indent: usize, out: &mut String) {
    let n = lines.len();
    let mut i = 0;

    while i < n {
        if lines[i].trim().is_empty() {
            i += 1;
            continue;
        }

        let ind = line_indent(lines[i]);
        let trimmed = strip_indent(lines[i], ind);

        // 1. Verbatim block (indented deeper than base_indent)
        if ind > base_indent {
            let v_indent = ind;
            let mut vlines: Vec<String> = Vec::new();
            while i < n {
                if lines[i].trim().is_empty() {
                    // Look ahead to see if another indented line continues the verbatim block
                    let mut j = i + 1;
                    while j < n && lines[j].trim().is_empty() {
                        j += 1;
                    }
                    if j < n && line_indent(lines[j]) >= v_indent {
                        vlines.push(String::new());
                        i += 1;
                        continue;
                    } else {
                        break;
                    }
                }
                if line_indent(lines[i]) < v_indent {
                    break;
                }
                vlines.push(strip_indent(lines[i], v_indent).to_string());
                i += 1;
            }
            while vlines.last().is_some_and(|l| l.is_empty()) {
                vlines.pop();
            }
            let code = vlines.join("\n");
            out.push_str("\n<pre class=\"ruby\">");
            out.push_str(&html_escape(&code));
            out.push_str("\n</pre>\n");
            continue;
        }

        // 2. Horizontal rule `---`
        if trimmed.len() >= 3 && trimmed.bytes().all(|b| b == b'-') {
            out.push_str("<hr>\n");
            i += 1;
            continue;
        }

        // 3. Heading `= Title`, `== Subtitle`, etc.
        if trimmed.starts_with('=') {
            let eqs = trimmed.bytes().take_while(|&b| b == b'=').count();
            if eqs <= 6 && trimmed.as_bytes().get(eqs) == Some(&b' ') {
                let text = trimmed[eqs + 1..].trim();
                let rendered = rdoc_inline(text);
                out.push_str(&format!("\n<h{eqs}>{rendered}</h{eqs}>\n"));
                i += 1;
                continue;
            }
        }

        // 4. List (Bullet / Number / Note / Label)
        if let Some((kind, _, _, _)) = detect_list_marker(trimmed) {
            let list_indent = ind;
            match kind {
                ListKind::Bullet => out.push_str("<ul>"),
                ListKind::Number => out.push_str("<ol>"),
                ListKind::Note => out.push_str("<dl class=\"rdoc-list note-list\">"),
                ListKind::Label => out.push_str("<dl class=\"rdoc-list label-list\">"),
            }
            while i < n {
                if lines[i].trim().is_empty() {
                    let mut j = i + 1;
                    while j < n && lines[j].trim().is_empty() {
                        j += 1;
                    }
                    if j < n && line_indent(lines[j]) == list_indent {
                        let next_trim = strip_indent(lines[j], list_indent);
                        if detect_list_marker(next_trim).is_some_and(|(k, _, _, _)| k == kind) {
                            i = j;
                            continue;
                        }
                    }
                    break;
                }
                if line_indent(lines[i]) != list_indent {
                    break;
                }
                let cur_trim = strip_indent(lines[i], list_indent);
                let Some((mk, delta, label, first_rest)) = detect_list_marker(cur_trim) else {
                    break;
                };
                if mk != kind {
                    break;
                }

                // Collect consecutive labels with empty bodies for Note/Label lists
                let mut labels = vec![label];
                let mut item_lines: Vec<String> = Vec::new();
                let mut item_body_indent = list_indent + delta;

                if !first_rest.is_empty() {
                    item_lines.push(first_rest);
                }
                i += 1;

                // If Note/Label had empty body, check if next line is indented body or another label
                if item_lines.is_empty() && matches!(kind, ListKind::Note | ListKind::Label) {
                    while i < n && line_indent(lines[i]) == list_indent {
                        let nt = strip_indent(lines[i], list_indent);
                        if let Some((mk2, d2, l2, r2)) = detect_list_marker(nt) {
                            if mk2 == kind {
                                labels.push(l2);
                                if !r2.is_empty() {
                                    item_lines.push(r2);
                                    item_body_indent = list_indent + d2;
                                    i += 1;
                                    break;
                                }
                                i += 1;
                                continue;
                            }
                        }
                        break;
                    }
                    if item_lines.is_empty() && i < n && !lines[i].trim().is_empty() {
                        let next_ind = line_indent(lines[i]);
                        if next_ind > list_indent {
                            item_body_indent = next_ind;
                        }
                    }
                }

                // Gather continuation lines belonging to this list item
                let mut min_cont_indent: Option<usize> = None;
                let mut raw_cont: Vec<(bool, usize, &str)> = Vec::new();
                let same_indent_body =
                    item_lines.is_empty() && matches!(kind, ListKind::Note | ListKind::Label);
                while i < n {
                    if lines[i].trim().is_empty() {
                        let mut j = i + 1;
                        while j < n && lines[j].trim().is_empty() {
                            j += 1;
                        }
                        let req_ind = if matches!(kind, ListKind::Bullet | ListKind::Number) {
                            item_body_indent
                        } else {
                            list_indent + 1
                        };
                        if j < n && line_indent(lines[j]) >= req_ind {
                            raw_cont.push((true, 0, ""));
                            i += 1;
                            continue;
                        } else {
                            break;
                        }
                    }
                    let ci = line_indent(lines[i]);
                    if same_indent_body && ci == list_indent {
                        let nt = strip_indent(lines[i], list_indent);
                        if detect_list_marker(nt).is_some() {
                            break;
                        }
                        if min_cont_indent.is_none() {
                            min_cont_indent = Some(ci);
                        }
                        raw_cont.push((false, ci, lines[i]));
                        i += 1;
                        continue;
                    }
                    if ci <= list_indent {
                        break;
                    }
                    if !same_indent_body
                        && matches!(kind, ListKind::Note | ListKind::Label)
                        && ci < item_body_indent
                    {
                        break;
                    }
                    if min_cont_indent.is_none() {
                        min_cont_indent = Some(ci);
                    }
                    raw_cont.push((false, ci, lines[i]));
                    i += 1;
                }

                let strip_col = if matches!(kind, ListKind::Note | ListKind::Label) && item_lines.is_empty() {
                    min_cont_indent.unwrap_or(item_body_indent)
                } else if matches!(kind, ListKind::Bullet | ListKind::Number) {
                    item_body_indent.min(min_cont_indent.unwrap_or(item_body_indent))
                } else {
                    min_cont_indent.map_or(item_body_indent, |mc| mc.min(item_body_indent))
                };
                for (is_blank, _, l) in raw_cont {
                    if is_blank {
                        item_lines.push(String::new());
                    } else {
                        item_lines.push(strip_indent(l, strip_col).to_string());
                    }
                }

                let item_refs: Vec<&str> = item_lines.iter().map(String::as_str).collect();
                let mut body_html = String::new();
                render_rdoc_blocks(&item_refs, 0, &mut body_html);

                match kind {
                    ListKind::Bullet | ListKind::Number => {
                        out.push_str("<li>");
                        out.push_str(&body_html);
                        out.push_str("</li>");
                    }
                    ListKind::Note | ListKind::Label => {
                        for l in &labels {
                            out.push_str("<dt>");
                            out.push_str(&rdoc_inline(l));
                            out.push_str("</dt>\n");
                        }
                        out.push_str("<dd>");
                        out.push_str(&body_html);
                        out.push_str("</dd>");
                    }
                }
            }
            match kind {
                ListKind::Bullet => out.push_str("</ul>\n"),
                ListKind::Number => out.push_str("</ol>\n"),
                ListKind::Note | ListKind::Label => out.push_str("</dl>\n"),
            }
            continue;
        }

        // 5. Regular paragraph
        let mut para_lines: Vec<&str> = Vec::new();
        while i < n {
            if lines[i].trim().is_empty() {
                break;
            }
            let ci = line_indent(lines[i]);
            if ci > base_indent {
                break;
            }
            let ct = strip_indent(lines[i], ci);
            if !para_lines.is_empty()
                && (detect_list_marker(ct).is_some()
                    || (ct.starts_with('=') && ct.trim_start_matches('=').starts_with(' '))
                    || (ct.len() >= 3 && ct.bytes().all(|b| b == b'-')))
            {
                break;
            }
            para_lines.push(ct);
            i += 1;
        }
        let joined = para_lines.join(" ");
        let rendered = rdoc_inline(&joined);
        out.push_str("\n<p>");
        out.push_str(&rendered);
        out.push_str("</p>\n");
    }
}

/// RDoc inline markup (`*bold*`, `_em_`, `+tt+`, `` `word` ``, `{label}[url]`, `word[url]`, autolinks, smart quotes).
fn rdoc_inline(text: &str) -> String {
    let pass1 = rdoc_inline_markup(text);
    let pass2 = rdoc_smart_quotes(&pass1);
    yard_fix_typewriter(&pass2)
}

fn rdoc_inline_markup(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let n = bytes.len();
    let mut i = 0;

    while i < n {
        let b = bytes[i];

        // Preserve known/valid HTML tags; escape unknown `<X>` or unmatched `<b>...<b>`
        if b == b'<' {
            // `<tt>...</tt>` -> `<code>...</code>` with inner HTML-escaped (`"` -> `&quot;`)
            if text[i..].starts_with("<tt>") {
                if let Some(rel) = text[i + 4..].find("</tt>") {
                    out.push_str("<code>");
                    out.push_str(&html_escape(&text[i + 4..i + 4 + rel]));
                    out.push_str("</code>");
                    i += 4 + rel + 5;
                    continue;
                }
            }
            if let Some((tag_end, replacement)) = match_known_html_tag(text, i) {
                out.push_str(&replacement);
                i = tag_end + 1;
                continue;
            }
            out.push_str("&lt;");
            i += 1;
            continue;
        }

        let prev_is_word = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');

        // Backslash escape before URL scheme (`https\://...` or `http\://...`)
        if !prev_is_word && (text[i..].starts_with("https\\://") || text[i..].starts_with("http\\://")) {
            let pfx_len = if text[i..].starts_with("https\\://") { 5 } else { 4 };
            out.push_str(&text[i..i + pfx_len]);
            out.push_str("://");
            i += pfx_len + 4;
            continue;
        }

        // Backtick inline code `` `word` ``: RDoc 6 only converts single-word backticks `[\w]+` to <code>
        if !prev_is_word && b == b'`' {
            if let Some((end_idx, inner)) = match_rdoc_word_span(text, i, b'`') {
                out.push_str("<code>");
                out.push_str(&html_escape(inner));
                out.push_str("</code>");
                i = end_idx + 1;
                continue;
            }
        }

        // Preserve YARD `{...}` links intact so `resolve_links` handles them, EXCEPT RDoc `{label}[url]`!
        if b == b'{' {
            if let Some((link_end, html)) = match_rdoc_brace_link(text, i) {
                out.push_str(&html);
                i = link_end;
                continue;
            }
            if let Some((end_brace, _, _)) = match_yard_brace(text, i) {
                // Keep `{name title}` intact so `rdoc_smart_quotes` can still run smart quotes on title!
                out.push_str(&text[i..=end_brace]);
                i = end_brace + 1;
                continue;
            }
            out.push('{');
            i += 1;
            continue;
        }

        // Inline formatting at word boundaries: `+tt+`, `**bold**`, `*bold*`, `_em_`
        if !prev_is_word && b == b'*' && text[i..].starts_with("**") {
            if let Some((end_idx, inner)) = match_rdoc_double_star(text, i) {
                out.push_str("<strong>");
                out.push_str(&rdoc_inline_markup(inner));
                out.push_str("</strong>");
                i = end_idx + 2;
                continue;
            }
        }
        if !prev_is_word && matches!(b, b'+' | b'*' | b'_') {
            if let Some((end_idx, inner)) = match_rdoc_span(text, i, b) {
                match b {
                    b'+' => {
                        out.push_str("<code>");
                        out.push_str(&html_escape(inner));
                        out.push_str("</code>");
                    }
                    b'*' => {
                        out.push_str("<strong>");
                        out.push_str(&rdoc_inline_markup(inner));
                        out.push_str("</strong>");
                    }
                    b'_' => {
                        out.push_str("<em>");
                        out.push_str(&rdoc_inline_markup(inner));
                        out.push_str("</em>");
                    }
                    _ => unreachable!(),
                }
                i = end_idx + 1;
                continue;
            }
        }

        // Auto-link `https://...`, `http://...`, or `www....`
        if !prev_is_word
            && (text[i..].starts_with("https://")
                || text[i..].starts_with("http://")
                || text[i..].starts_with("www."))
        {
            let start = i;
            while i < n
                && !bytes[i].is_ascii_whitespace()
                && !matches!(bytes[i], b'<' | b'>' | b'"' | b'\'')
            {
                i += 1;
            }
            let mut end = i;
            while end > start
                && matches!(
                    bytes[end - 1],
                    b'.' | b',' | b')' | b';' | b':' | b'!' | b'?' | b'/'
                )
            {
                if bytes[end - 1] == b')'
                    && text[start..end].matches('(').count()
                        == text[start..end].matches(')').count()
                {
                    break;
                }
                end -= 1;
            }
            let url = &text[start..end];
            // RDoc `gen_url`: strips `http://` / `https://` from display text; leaves `www.` as-is
            let display = url
                .strip_prefix("https://")
                .or_else(|| url.strip_prefix("http://"))
                .unwrap_or(url);
            out.push_str(&format!("<a href=\"{url}\">{display}</a>"));
            i = end;
            continue;
        }

        // `word[url]` RDoc tidy link
        if !prev_is_word && b.is_ascii_alphabetic() {
            if let Some((end_idx, html)) = match_rdoc_word_link(text, i) {
                out.push_str(&html);
                i = end_idx;
                continue;
            }
        }

        if b == b'&' {
            if has_html_entity(&text[i..]) {
                out.push('&');
            } else {
                out.push_str("&amp;");
            }
            i += 1;
            continue;
        }
        if b == b'>' {
            out.push_str("&gt;");
            i += 1;
            continue;
        }

        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Exact port of Ruby `RDoc::Text#to_html` smart-punctuation state machine.
fn rdoc_smart_quotes(text: &str) -> String {
    let mut html = String::with_capacity(text.len() + 16);
    let bytes = text.as_bytes();
    let n = bytes.len();
    let mut i = 0;
    let mut insquotes = false;
    let mut indquotes = false;
    let mut after_word = false;

    while i < n {
        // Skip `<(tt|code)>...</\1>` verbatim (unescaping `\\` -> `\`)
        if bytes[i] == b'<' {
            if text[i..].starts_with("<code>") {
                if let Some(rel) = text[i + 6..].find("</code>") {
                    let seg = &text[i..i + 6 + rel + 7];
                    html.push_str(&seg.replace("\\\\", "\\"));
                    i += seg.len();
                    continue;
                }
            }
            if text[i..].starts_with("<tt>") {
                if let Some(rel) = text[i + 4..].find("</tt>") {
                    let seg = &text[i..i + 4 + rel + 5];
                    html.push_str(&seg.replace("\\\\", "\\"));
                    i += seg.len();
                    continue;
                }
            }
            if let Some(rel) = text[i + 1..].find('>') {
                html.push_str(&text[i..=i + 1 + rel]);
                i += rel + 2;
                continue;
            }
        }

        // `\\(\S)` -> `$1` only when not preceded by a word char (so `foo=bar\ncourse` keeps `\n`)
        if !after_word && bytes[i] == b'\\' && i + 1 < n && !bytes[i + 1].is_ascii_whitespace() {
            let ch = text[i + 1..].chars().next().unwrap();
            html.push(ch);
            i += 1 + ch.len_utf8();
            after_word = false;
            continue;
        }

        // `...` or `....`
        if text[i..].starts_with("...") {
            if text[i..].starts_with("....") {
                html.push('.');
                html.push('\u{2026}');
                i += 4;
            } else {
                html.push('\u{2026}');
                i += 3;
            }
            after_word = false;
            continue;
        }

        // `(c)` / `(r)`
        if bytes.get(i..i + 3).is_some_and(|s| s.eq_ignore_ascii_case(b"(c)")) {
            html.push('\u{00A9}');
            i += 3;
            after_word = false;
            continue;
        }
        if bytes.get(i..i + 3).is_some_and(|s| s.eq_ignore_ascii_case(b"(r)")) {
            html.push('\u{00AE}');
            i += 3;
            after_word = false;
            continue;
        }

        // `---` / `--`
        if text[i..].starts_with("---") {
            html.push('\u{2014}');
            i += 3;
            after_word = false;
            continue;
        }
        if text[i..].starts_with("--") {
            html.push('\u{2013}');
            i += 2;
            after_word = false;
            continue;
        }

        // `"` or `&quot;`
        if bytes[i] == b'"' {
            html.push(if indquotes { '\u{201D}' } else { '\u{201C}' });
            indquotes = !indquotes;
            i += 1;
            after_word = false;
            continue;
        }
        if text[i..].starts_with("&quot;") {
            html.push(if indquotes { '\u{201D}' } else { '\u{201C}' });
            indquotes = !indquotes;
            i += 6;
            after_word = false;
            continue;
        }

        // `` `` ``
        if text[i..].starts_with("``") {
            html.push('\u{201C}');
            i += 2;
            after_word = false;
            continue;
        }

        // `''`
        if text[i..].starts_with("''") {
            html.push('\u{201D}');
            i += 2;
            after_word = false;
            continue;
        }

        // Single backtick `` ` ``
        if bytes[i] == b'`' {
            if insquotes || after_word {
                html.push('`');
                after_word = false;
            } else {
                html.push('\u{2018}');
                insquotes = true;
            }
            i += 1;
            continue;
        }

        // Single quote `'`
        if bytes[i] == b'\'' {
            if insquotes {
                html.push('\u{2019}');
                insquotes = false;
            } else if after_word {
                html.push('\u{2019}');
                after_word = false;
            } else {
                html.push('\u{2018}');
                insquotes = true;
            }
            i += 1;
            continue;
        }

        let ch = text[i..].chars().next().unwrap();
        html.push(ch);
        after_word = ch.is_alphanumeric() || ch == '_';
        i += ch.len_utf8();
    }
    html
}

/// Mirrors `YARD::Templates::Helpers::Markup::RDocMarkup#fix_typewriter` (`+...+` -> `<tt>...</tt>`).
fn yard_fix_typewriter(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let bytes = text.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'<' {
            if let Some(rel) = text[i..].find('>') {
                out.push_str(&text[i..=i + rel]);
                i += rel + 1;
                continue;
            }
        }
        let next_lt = text[i..].find('<').map_or(bytes.len(), |r| i + r);
        let chunk = &text[i..next_lt];
        let cbytes = chunk.as_bytes();
        let mut j = 0;
        while j < cbytes.len() {
            if cbytes[j] == b'+'
                && (j == 0 || matches!(cbytes[j - 1], b' ' | b'\t' | b'\n' | b'('))
                && j + 1 < cbytes.len()
                && !cbytes[j + 1].is_ascii_whitespace()
                && cbytes[j + 1] != b'+'
            {
                if let Some(rel_end) = chunk[j + 1..].find('+') {
                    let end = j + 1 + rel_end;
                    let after_ok = end + 1 == cbytes.len()
                        || matches!(
                            cbytes[end + 1],
                            b' ' | b'\t' | b'\n' | b')' | b'.' | b',' | b';' | b':' | b'?' | b'!'
                        );
                    if after_ok && end > j + 1 && !cbytes[end - 1].is_ascii_whitespace() {
                        out.push_str("<tt>");
                        out.push_str(&chunk[j + 1..end]);
                        out.push_str("</tt>");
                        j = end + 1;
                        continue;
                    }
                }
            }
            let ch = chunk[j..].chars().next().unwrap();
            out.push(ch);
            j += ch.len_utf8();
        }
        i = next_lt;
    }
    out
}

fn has_html_entity(s: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^&(?:#\d+|#x[0-9a-fA-F]+|[a-zA-Z]+);").unwrap());
    re.is_match(s)
}

fn match_known_html_tag(text: &str, start: usize) -> Option<(usize, String)> {
    let rest = &text[start..];
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"^<(/?)(b|i|tt|em|code|strong)>").unwrap()
    });
    let cap = re.captures(rest)?;
    let full = cap.get(0)?.as_str();
    let end = start + full.len() - 1;
    let is_close = !cap.get(1).map_or("", |m| m.as_str()).is_empty();
    let tag_name = cap.get(2)?.as_str();
    // Require a matching closing tag later in `text` for opening formatting tags
    if !is_close {
        let close_needle = format!("</{tag_name}>");
        if !text[end + 1..].contains(&close_needle) {
            return None;
        }
    }
    let mapped = match full {
        "<b>" => "<strong>",
        "</b>" => "</strong>",
        "<i>" => "<em>",
        "</i>" => "</em>",
        "<tt>" => "<code>",
        "</tt>" => "</code>",
        _ => full,
    };
    Some((end, mapped.to_string()))
}

fn match_rdoc_double_star(text: &str, start: usize) -> Option<(usize, &str)> {
    let bytes = text.as_bytes();
    let n = bytes.len();
    if start + 4 >= n || bytes[start + 2].is_ascii_whitespace() || bytes[start + 2] == b'*' {
        return None;
    }
    let mut tok_end = start + 2;
    while tok_end < n && !bytes[tok_end].is_ascii_whitespace() {
        tok_end += 1;
    }
    for j in (start + 3)..tok_end.saturating_sub(1) {
        if bytes[j] == b'*' && bytes[j + 1] == b'*' {
            let next_is_word =
                j + 2 < n && (bytes[j + 2].is_ascii_alphanumeric() || bytes[j + 2] == b'_');
            if !next_is_word {
                return Some((j, &text[start + 2..j]));
            }
        }
    }
    None
}

fn match_rdoc_word_span(text: &str, start: usize, delim: u8) -> Option<(usize, &str)> {
    let bytes = text.as_bytes();
    let n = bytes.len();
    if start + 2 >= n {
        return None;
    }
    let mut j = start + 1;
    while j < n
        && (bytes[j].is_ascii_alphanumeric()
            || matches!(bytes[j], b'_' | b'[' | b']' | b'/' | b'-' | b'.'))
    {
        j += 1;
    }
    if j > start + 1 && j < n && bytes[j] == delim {
        let next_is_word =
            j + 1 < n && (bytes[j + 1].is_ascii_alphanumeric() || bytes[j + 1] == b'_');
        if !next_is_word {
            return Some((j, &text[start + 1..j]));
        }
    }
    None
}

fn match_rdoc_span(text: &str, start: usize, delim: u8) -> Option<(usize, &str)> {
    let bytes = text.as_bytes();
    let n = bytes.len();
    if start + 2 >= n {
        return None;
    }
    if bytes[start + 1].is_ascii_whitespace() || bytes[start + 1] == delim {
        return None;
    }
    // Scan the current non-whitespace token and find the LAST matching delimiter at a word boundary
    // so `_progress_url_` matches `progress_url` instead of stopping at the inner `_`!
    let mut tok_end = start + 1;
    while tok_end < n && !bytes[tok_end].is_ascii_whitespace() {
        tok_end += 1;
    }
    let mut best: Option<usize> = None;
    for j in (start + 2)..tok_end {
        if bytes[j] == delim && !bytes[j - 1].is_ascii_whitespace() {
            let next_is_word =
                j + 1 < n && (bytes[j + 1].is_ascii_alphanumeric() || bytes[j + 1] == b'_');
            if !next_is_word {
                best = Some(j);
                if delim != b'_' {
                    break;
                }
            }
        }
    }
    if let Some(end_idx) = best {
        let inner = &text[start + 1..end_idx];
        // For `+...+`, RDoc's `<code>` allows identifiers and brackets (`course[start_at]`),
        // rejecting quotes and `=` so `+["grading", "announcement"]+` and `+type=assignments+`
        // fall through to YARD `<tt>`.
        if delim == b'+' && inner.bytes().any(|c| matches!(c, b'"' | b'\'' | b'=')) {
            return None;
        }
        return Some((end_idx, inner));
    }
    None
}

fn match_rdoc_brace_link(text: &str, start: usize) -> Option<(usize, String)> {
    let rest = &text[start..];
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^\{([^}]+)\}\[((?:https?|mailto|rdoc-ref|link):[^\]]+)\]").unwrap());
    let cap = re.captures(rest)?;
    let label = cap.get(1)?.as_str();
    let url = cap.get(2)?.as_str();
    let clean_url = url.strip_prefix("link:").unwrap_or(url);
    let end = start + cap.get(0)?.end();
    Some((end, format!("<a href=\"{clean_url}\">{}</a>", rdoc_inline(label))))
}

fn match_rdoc_word_link(text: &str, start: usize) -> Option<(usize, String)> {
    let rest = &text[start..];
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^([A-Za-z0-9_]+)\[((?:https?|mailto|link):[^\]]+)\]").unwrap());
    let cap = re.captures(rest)?;
    let label = cap.get(1)?.as_str();
    let url = cap.get(2)?.as_str();
    let clean_url = url.strip_prefix("link:").unwrap_or(url);
    let end = start + cap.get(0)?.end();
    Some((end, format!("<a href=\"{clean_url}\">{label}</a>")))
}
