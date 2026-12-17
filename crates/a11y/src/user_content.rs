//! Pure HTML5 fragment rewriting matching Canvas's `api_user_content`:
//! `UserContent::HtmlRewriter` (`add_lazy_loading` + `@toplevel_regex` file URLs)
//! and `Api::Html::Content#rewrite_outgoing` (`UrlProxy#rewrite_api_urls` +
//! `API_ROUTE_MAP`).

use std::collections::HashMap;
use std::sync::OnceLock;

use html5ever::tendril::TendrilSink;
use html5ever::{LocalName, Namespace, QualName, parse_fragment};
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use regex::Regex;

use crate::Unsupported;

/// HTML void elements as Nokogiri's HTML5 serializer lists them.
const VOID_ELEMENTS: &[&str] = &[
    "area", "base", "basefont", "bgsound", "br", "col", "embed", "frame", "hr", "img", "input", "keygen",
    "link", "meta", "param", "source", "track", "wbr",
];

/// HTML elements whose text children serialize unescaped. Nokogiri writes
/// `noscript` text raw even though Gumbo parsed its content as markup.
const RAW_TEXT_ELEMENTS: &[&str] = &["style", "script", "xmp", "iframe", "noembed", "noframes", "plaintext", "noscript"];

const HTML_NS: &str = "http://www.w3.org/1999/xhtml";

const IGNORE_CLOSING_TAGS: &[&str] = &[
    "/p", "/div", "/pre", "/span", "/td", "/th", "/tr", "/table", "/thead", "/tfoot", "/caption",
    "/math", "/iframe", "/ul", "/ol", "/li", "/h1", "/h2", "/h3", "/h4", "/h5", "/h6",
    "/blockquote", "/b", "/i", "/em", "/strong", "/super", "/sub", "/strike", "/article",
    "/footer",
];

const FILES_LOCATIONS_PREFIXES: &[&str] = &["users", "assessment_questions", "groups", "folders"];

/// `CanvasSanitize::SANITIZE[:parser_options]`'s `max_tree_depth`.
const MAX_DEPTH: usize = 10_000;

/// A Canvas file/media URL match found by `UserContent::HtmlRewriter`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileUrlMatch {
    /// Exact matched substring in the stage-1 serialized HTML (may contain `&amp;`).
    pub raw_match: String,
    /// Optional `http(s)://host[:port]` prefix.
    pub host: Option<String>,
    /// Context table name (`courses`, `groups`, `users`, `folders`, ...).
    pub context_type: Option<String>,
    /// Context id segment.
    pub context_id: Option<String>,
    /// `"files"` or `"media_attachments_iframe"`.
    pub kind: String,
    /// Original path segment, preserved even when resolving a shard-relative ID.
    pub raw_obj_id: String,
    /// Numeric attachment id.
    pub obj_id: i64,
    /// Trailing path + query (e.g. `"/download?wrap=1"`).
    pub rest: String,
}

enum FKind {
    Element {
        /// The local name: Nokogiri's CSS selectors match it in any namespace.
        name: String,
        /// Qualified attribute names (`xlink:href`), as Nokogiri serializes them.
        attrs: Vec<(String, String)>,
        /// In the HTML namespace (not MathML or SVG): only these are void or raw text.
        html: bool,
    },
    Text(String),
    Comment(String),
}

struct FNode {
    kind: FKind,
    children: Vec<usize>,
}

struct Frag {
    nodes: Vec<FNode>,
    root: usize,
}

impl Frag {
    /// `Nokogiri::HTML5.fragment(html)`: Gumbo parses with scripting off and
    /// keeps a template's contents as its children.
    fn parse(html: &str) -> Result<Frag, Unsupported> {
        Frag::parse_in(html, "body")
    }

    /// [`Frag::parse`] with `context` as the context element, as
    /// `node.inner_html = html` parses for an HTML element `node`.
    fn parse_in(html: &str, context: &str) -> Result<Frag, Unsupported> {
        let context_name = QualName::new(None, Namespace::from(HTML_NS), LocalName::from(context));
        let opts = html5ever::ParseOpts {
            tree_builder: html5ever::tree_builder::TreeBuilderOpts {
                scripting_enabled: false,
                ..Default::default()
            },
            ..Default::default()
        };
        let rc = parse_fragment(RcDom::default(), opts, context_name, vec![], false).one(html);
        // `parse_fragment` wraps fragment nodes inside `document -> html`.
        let html_el = rc
            .document
            .children
            .borrow()
            .iter()
            .find(|c| matches!(&c.data, NodeData::Element { name, .. } if &*name.local == "html"))
            .cloned();
        let mut frag = Frag {
            nodes: vec![FNode {
                kind: FKind::Element {
                    name: "body".into(),
                    attrs: vec![],
                    html: true,
                },
                children: vec![],
            }],
            root: 0,
        };
        // `parse_fragment` always builds the `html` element.
        let Some(html_el) = html_el else {
            return Ok(frag);
        };
        crate::gumbo_limits(&html_el.children.borrow(), MAX_DEPTH)?;
        let mut stack = vec![(html_el, 0usize)];
        while let Some((handle, id)) = stack.pop() {
            let kids = match &handle.data {
                NodeData::Element {
                    template_contents, ..
                } => match &*template_contents.borrow() {
                    Some(contents) => contents.children.borrow().clone(),
                    None => handle.children.borrow().clone(),
                },
                _ => handle.children.borrow().clone(),
            };
            for kid in kids {
                if let Some(kid_id) = frag.push(&kid) {
                    frag.nodes[id].children.push(kid_id);
                    stack.push((kid, kid_id));
                }
            }
        }
        Ok(frag)
    }

    fn push(&mut self, handle: &Handle) -> Option<usize> {
        let kind = match &handle.data {
            NodeData::Element { name, attrs, .. } => {
                let html = match &*name.ns {
                    HTML_NS => true,
                    // html5ever builds only HTML, MathML and SVG elements
                    _ => false,
                };
                let attrs = attrs.borrow();
                let mut pairs = Vec::with_capacity(attrs.len());
                for a in attrs.iter() {
                    let prefix = match &*a.name.ns {
                        "" => "",
                        "http://www.w3.org/1999/xlink" => "xlink:",
                        "http://www.w3.org/XML/1998/namespace" => "xml:",
                        "http://www.w3.org/2000/xmlns/" if &*a.name.local != "xmlns" => "xmlns:",
                        "http://www.w3.org/2000/xmlns/" => "",
                        // html5ever puts attributes in no other namespace
                        _ => continue,
                    };
                    pairs.push((format!("{prefix}{}", a.name.local), a.value.to_string()));
                }
                FKind::Element {
                    name: name.local.to_string(),
                    attrs: pairs,
                    html,
                }
            }
            NodeData::Text { contents } => FKind::Text(contents.borrow().to_string()),
            NodeData::Comment { contents } => FKind::Comment(contents.to_string()),
            // A fragment parse makes none of these.
            NodeData::Document | NodeData::Doctype { .. } | NodeData::ProcessingInstruction { .. } => return None,
        };
        let id = self.nodes.len();
        self.nodes.push(FNode {
            kind,
            children: vec![],
        });
        Some(id)
    }

    /// `node.inner_html = html`: `html` parsed in `node`'s context replaces its children.
    fn set_inner_html(&mut self, node: usize, context: &str, html: &str) -> Result<(), Unsupported> {
        let other = Frag::parse_in(html, context)?;
        let offset = self.nodes.len();
        let kids = other.nodes[other.root].children.iter().map(|k| k + offset).collect();
        self.nodes.extend(other.nodes.into_iter().map(|mut n| {
            for c in &mut n.children {
                *c += offset;
            }
            n
        }));
        self.nodes[node].children = kids;
        Ok(())
    }

    fn inner_html(&self, node: usize) -> String {
        let mut out = String::new();
        for &c in &self.nodes[node].children {
            self.write_node(c, &mut out);
        }
        out
    }

    fn to_html(&self) -> String {
        let mut out = String::new();
        for &child in &self.nodes[self.root].children {
            self.write_node(child, &mut out);
        }
        out
    }

    fn write_node(&self, id: usize, out: &mut String) {
        self.write_node_in(id, false, out);
    }

    /// `raw`: the parent is a raw text element, so text is written as is.
    fn write_node_in(&self, id: usize, raw: bool, out: &mut String) {
        match &self.nodes[id].kind {
            FKind::Comment(c) => {
                out.push_str("<!--");
                out.push_str(c);
                out.push_str("-->");
            }
            FKind::Text(t) if raw => out.push_str(t),
            FKind::Text(t) => {
                for ch in t.chars() {
                    match ch {
                        '&' => out.push_str("&amp;"),
                        '<' => out.push_str("&lt;"),
                        '>' => out.push_str("&gt;"),
                        '\u{00A0}' => out.push_str("&nbsp;"),
                        c => out.push(c),
                    }
                }
            }
            FKind::Element { name, attrs, html } => {
                out.push('<');
                out.push_str(name);
                for (k, v) in attrs {
                    out.push(' ');
                    out.push_str(k);
                    out.push_str("=\"");
                    for ch in v.chars() {
                        match ch {
                            '&' => out.push_str("&amp;"),
                            '"' => out.push_str("&quot;"),
                            '\u{00A0}' => out.push_str("&nbsp;"),
                            c => out.push(c),
                        }
                    }
                    out.push('"');
                }
                out.push('>');
                if *html && VOID_ELEMENTS.contains(&name.as_str()) {
                    return;
                }
                let raw = *html && RAW_TEXT_ELEMENTS.contains(&name.as_str());
                for &child in &self.nodes[id].children {
                    self.write_node_in(child, raw, out);
                }
                out.push_str("</");
                out.push_str(name);
                out.push('>');
            }
        }
    }
}

fn set_attr(attrs: &mut Vec<(String, String)>, name: &str, value: String) {
    if let Some((_, v)) = attrs.iter_mut().find(|(k, _)| k == name) {
        *v = value;
    } else {
        attrs.push((name.to_string(), value));
    }
}

fn get_attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

fn has_class(attrs: &[(String, String)], class: &str) -> bool {
    get_attr(attrs, "class")
        .is_some_and(|c| c.split_whitespace().any(|tok| tok == class))
}

fn toplevel_regex(ctx_table: &str, ctx_id: i64) -> Result<Regex, Unsupported> {
    let ctx_table = regex::escape(ctx_table);
    let pat = format!(
        r#"(https?://[\w-]+(?:\.[\w-]+)*(?::\d{{1,5}})?)?(?:/({ctx_table})/({ctx_id})|/(users|assessment_questions|groups|folders)/([^\s"<'?/]+))?/(\w+)(?:/([^\s"<'?/]*)([^\s"<']*))?"#
    );
    Regex::new(&pat).map_err(|_| Unsupported("toplevel-regex"))
}

/// `Nokogiri::HTML5.fragment(html, nil, max_tree_depth:).to_html`: the parse
/// and serialize every rewrite here goes through.
pub fn fragment_to_html(html: &str) -> Result<String, Unsupported> {
    Ok(Frag::parse(html)?.to_html())
}

/// `replacement(url)`'s `home_link`: a URL holding `/courses/:id` drops its
/// trailing slash before anything else looks at it.
fn strip_home_link_slash(url: &str) -> &str {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"/courses/\d+(?:[^0-9A-Za-z_]|$)").unwrap());
    match url.strip_suffix('/') {
        Some(stripped) if re.is_match(url) => stripped,
        _ => url,
    }
}

/// Nokogiri's `body.css("a[href$=...]").text`, including nested text.
pub fn anchor_text_ending_in(html: &str, path: &str) -> Result<String, Unsupported> {
    let frag = Frag::parse(html)?;
    let mut text = String::new();
    let mut stack = vec![(frag.root, false)];
    while let Some((id, inside)) = stack.pop() {
        let node = &frag.nodes[id];
        let inside = match &node.kind {
            FKind::Element { name, attrs, .. } if name == "a" => get_attr(attrs, "href").is_some_and(|href| href.ends_with(path)),
            FKind::Text(s) if inside => {
                text.push_str(s);
                true
            }
            _ => inside,
        };
        stack.extend(node.children.iter().rev().map(|&child| (child, inside)));
    }
    Ok(text)
}

/// The values of `attr` on every element that has it, in document order
/// (`fragment.search("[attr]").pluck(attr)`).
pub fn attribute_values(html: &str, attr: &str) -> Result<Vec<String>, Unsupported> {
    let frag = Frag::parse(html)?;
    let mut out = Vec::new();
    let mut stack = vec![frag.root];
    while let Some(id) = stack.pop() {
        if let FKind::Element { attrs, .. } = &frag.nodes[id].kind {
            if let Some(v) = get_attr(attrs, attr) {
                out.push(v.to_string());
            }
        }
        stack.extend(frag.nodes[id].children.iter().rev());
    }
    Ok(out)
}

/// `YoutubeEmbedScanner.embeds_from_html` checks only iframe sources.
pub fn has_youtube_embed(html: &str) -> Result<bool, Unsupported> {
    let frag = Frag::parse(html)?;
    Ok(frag.nodes.iter().any(|node| match &node.kind {
        FKind::Element { name, attrs, .. } if name == "iframe" => {
            get_attr(attrs, "src").is_some_and(|src| {
                src.contains("youtube.com/embed/") || src.contains("youtube-nocookie.com/embed/")
            })
        }
        _ => false,
    }))
}

/// A media comment anchor (`a.instructure_inline_media_comment`) found in stage 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaCommentRef {
    pub media_id: String,
    pub media_type: String,
}

/// One `<track>` element to append to a rewritten media comment (`Api::Html::TrackTag`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaTrackTag {
    pub kind: String,
    pub locale: String,
    pub src: String,
    pub label: String,
}

/// Stage 1: parse HTML5 fragment, add `loading="lazy"` to matching `<img>`/`<iframe>`,
/// serialize, and collect all `files`/`media_attachments_iframe` URL matches.
pub fn prepare_api_user_content(
    html: &str,
    ctx_table: &str,
    ctx_id: i64,
) -> Result<(String, Vec<FileUrlMatch>), Unsupported> {
    let (stage1, matches, media) = prepare_api_user_content_inner(html, ctx_table, ctx_id, false, true, |id| id.parse().ok())?;
    debug_assert!(media.is_empty());
    Ok((stage1, matches))
}

/// Like [`prepare_api_user_content`], but also accepts `a.instructure_inline_media_comment`
/// anchors and returns their `media_id`s so callers can check for `media_tracks`.
pub fn prepare_api_user_content_with_media(
    html: &str,
    ctx_table: &str,
    ctx_id: i64,
) -> Result<(String, Vec<FileUrlMatch>, Vec<MediaCommentRef>), Unsupported> {
    prepare_api_user_content_inner(html, ctx_table, ctx_id, true, true, |id| id.parse().ok())
}

/// Stage 1 for HTML-page `ApplicationController#user_content` (no outgoing API
/// media rewrite; `img.equation_image` allowed when `allow_equation_image` is true).
pub fn prepare_html_user_content(
    html: &str,
    ctx_table: &str,
    ctx_id: i64,
    allow_equation_image: bool,
) -> Result<(String, Vec<FileUrlMatch>), Unsupported> {
    let (stage1, matches, _) =
        prepare_api_user_content_inner(html, ctx_table, ctx_id, true, allow_equation_image, |id| id.parse().ok())?;
    Ok((stage1, matches))
}

/// Server-side HTML and API rewrites resolve file IDs with Switchman.
pub fn prepare_with_ids(
    html: &str,
    ctx_table: &str,
    ctx_id: i64,
    integral_id: fn(&str) -> Option<i64>,
) -> Result<(String, Vec<FileUrlMatch>, Vec<MediaCommentRef>), Unsupported> {
    prepare_api_user_content_inner(html, ctx_table, ctx_id, true, true, integral_id)
}

fn prepare_api_user_content_inner(
    html: &str,
    ctx_table: &str,
    ctx_id: i64,
    allow_media: bool,
    allow_equation_image: bool,
    integral_id: fn(&str) -> Option<i64>,
) -> Result<(String, Vec<FileUrlMatch>, Vec<MediaCommentRef>), Unsupported> {
    if html.chars().all(char::is_whitespace) {
        return Ok((html.to_string(), Vec::new(), Vec::new()));
    }
    let re = toplevel_regex(ctx_table, ctx_id)?;
    let mut frag = Frag::parse(html)?;
    let mut media_refs = Vec::new();

    // Check for unsupported constructs and add `loading="lazy"` (`add_lazy_loading`).
    for node in &mut frag.nodes {
        if let FKind::Element { name, attrs, .. } = &mut node.kind {
            if name == "a" && has_class(attrs, "instructure_inline_media_comment") {
                if !allow_media {
                    return Err(Unsupported("api_user_content media comment"));
                }
                if let Some(mid) = anchor_media_id(get_attr(attrs, "id")) {
                    let mtype = if has_class(attrs, "audio_comment") {
                        "audio"
                    } else {
                        "video"
                    };
                    media_refs.push(MediaCommentRef {
                        media_id: mid,
                        media_type: mtype.to_string(),
                    });
                }
            }
            if !allow_equation_image && name == "img" && has_class(attrs, "equation_image") {
                return Err(Unsupported("api_user_content equation image"));
            }
            if matches!(name.as_str(), "img" | "iframe") {
                if let Some(src) = get_attr(attrs, "src") {
                    if re.is_match(src) {
                        set_attr(attrs, "loading", "lazy".into());
                    }
                }
            }
        }
    }

    let stage1 = frag.to_html();
    let ctx_prefix = format!("/{ctx_table}/{ctx_id}");
    let mut matches = Vec::new();
    for cap in re.captures_iter(&stage1) {
        let full = cap.get(0).unwrap().as_str();
        if IGNORE_CLOSING_TAGS.contains(&full) {
            continue;
        }
        let host = cap.get(1).map(|m| m.as_str().to_string());
        let ctype = cap
            .get(2)
            .or_else(|| cap.get(4))
            .map(|m| m.as_str().to_string());
        let cid = cap
            .get(3)
            .or_else(|| cap.get(5))
            .map(|m| m.as_str().to_string());
        let kind = cap.get(6).map(|m| m.as_str()).unwrap_or("");
        if kind != "files" && kind != "media_attachments_iframe" {
            continue;
        }
        let prefix = match (&ctype, &cid) {
            (Some(t), Some(i)) => Some(format!("/{t}/{i}")),
            _ => None,
        };
        let is_contextless = kind == "media_attachments_iframe";
        let in_ctx = prefix.as_deref() == Some(ctx_prefix.as_str())
            || full.split('?').next() == Some(ctx_prefix.as_str());
        let in_file_loc = ctype
            .as_deref()
            .is_some_and(|t| FILES_LOCATIONS_PREFIXES.contains(&t));
        if !is_contextless && !in_ctx && !in_file_loc {
            continue;
        }
        let raw_obj_id = cap.get(7).map(|m| m.as_str()).unwrap_or("");
        let Some(obj_id) = integral_id(raw_obj_id).filter(|&id| id > 0) else {
            continue;
        };
        // Match against the original URL, parse the suffix after the course
        // home-link normalization performed by UserContent::HtmlRewriter.
        let rest = cap.get(8).map(|m| m.as_str()).unwrap_or_default();
        let rest = if strip_home_link_slash(full) != full {
            rest.strip_suffix('/').unwrap_or(rest)
        } else {
            rest
        }.to_string();
        matches.push(FileUrlMatch {
            raw_match: full.to_string(),
            host,
            context_type: ctype,
            context_id: cid,
            kind: kind.to_string(),
            raw_obj_id: raw_obj_id.to_owned(),
            obj_id,
            rest,
        });
    }

    Ok((stage1, matches, media_refs))
}

/// Stage 2: substitute resolved file URLs into stage-1 HTML, then run
/// `Api::Html::Content#rewrite_outgoing` (`UrlProxy#rewrite_api_urls` + `API_ROUTE_MAP`).
pub fn finish_api_user_content(
    stage1: &str,
    ctx_table: &str,
    ctx_id: i64,
    origin: &str,
    replacements: &HashMap<String, String>,
) -> Result<String, Unsupported> {
    finish_api_user_content_inner(stage1, ctx_table, ctx_id, None, origin, replacements)
}

/// Like [`finish_api_user_content`], but also rewrites `a.instructure_inline_media_comment`
/// into HTML5 `<video>` / `<audio>` elements (`Api::Html::MediaTag#as_html5_node`) using
/// `(media_ctx_table, media_ctx_id)` for `media_redirect_url`.
pub fn finish_api_user_content_with_media(
    stage1: &str,
    ctx_table: &str,
    ctx_id: i64,
    media_ctx_table: &str,
    media_ctx_id: i64,
    origin: &str,
    replacements: &HashMap<String, String>,
) -> Result<String, Unsupported> {
    finish_api_user_content_inner(
        stage1,
        ctx_table,
        ctx_id,
        Some((media_ctx_table, media_ctx_id)),
        origin,
        replacements,
    )
}

/// Stage 2 with every option: `media_ctx` turns media comment anchors into
/// `<video>`/`<audio>`, `media_tracks` appends `<track>` children per `media_id`,
/// and `precise` follows `precise_link_replacements`
/// (`UserContent::HtmlRewriter#precise_translate_content`), which rewrites URLs
/// only inside the URL attributes of media and link elements.
#[allow(clippy::too_many_arguments)]
pub fn finish_api_user_content_full(
    stage1: &str,
    ctx_table: &str,
    ctx_id: i64,
    media_ctx: Option<(&str, i64)>,
    origin: &str,
    replacements: &HashMap<String, String>,
    precise: bool,
    sign: Option<&dyn Fn(&str) -> String>,
) -> Result<String, Unsupported> {
    let empty = HashMap::new();
    finish_api_user_content_with_tracks(
        stage1,
        ctx_table,
        ctx_id,
        media_ctx,
        &empty,
        origin,
        replacements,
        precise,
        sign,
    )
}

/// Like [`finish_api_user_content_full`], also appending `<track>` elements
/// (`Api::Html::TrackTag#to_node`) to rewritten media comments.
#[allow(clippy::too_many_arguments)]
pub fn finish_api_user_content_with_tracks(
    stage1: &str,
    ctx_table: &str,
    ctx_id: i64,
    media_ctx: Option<(&str, i64)>,
    media_tracks: &HashMap<String, Vec<MediaTrackTag>>,
    origin: &str,
    replacements: &HashMap<String, String>,
    precise: bool,
    sign: Option<&dyn Fn(&str) -> String>,
) -> Result<String, Unsupported> {
    let re = toplevel_regex(ctx_table, ctx_id)?;
    // `replacement(url)` ends with `converted.gsub("&amp;", "&")` for every match.
    let replace = |full: &str| -> String {
        if IGNORE_CLOSING_TAGS.contains(&full) {
            return full.to_string();
        }
        replacements
            .get(full)
            .cloned()
            .unwrap_or_else(|| strip_home_link_slash(full).replace("&amp;", "&"))
    };
    let substituted = if precise {
        precise_translate(stage1, &re, &replace)?
    } else {
        re.replace_all(stage1, |caps: &regex::Captures<'_>| replace(caps.get(0).unwrap().as_str()))
            .into_owned()
    };
    finish_rewritten(&substituted, media_ctx, media_tracks, origin, sign)
}

/// `HtmlRewriter#translate_content` + `UserContent.escape` for `ApplicationController#user_content`.
pub fn finish_html_user_content(
    stage1: &str,
    ctx_table: &str,
    ctx_id: i64,
    replacements: &HashMap<String, String>,
    precise: bool,
    file_host: &str,
    sign: Option<&dyn Fn(&str) -> String>,
    next_uuid: Option<&dyn Fn() -> String>,
) -> Result<String, Unsupported> {
    let re = toplevel_regex(ctx_table, ctx_id)?;
    let replace = |full: &str| -> String {
        if IGNORE_CLOSING_TAGS.contains(&full) {
            return full.to_string();
        }
        replacements
            .get(full)
            .cloned()
            .unwrap_or_else(|| strip_home_link_slash(full).replace("&amp;", "&"))
    };
    let translated = if precise {
        precise_translate(stage1, &re, &replace)?
    } else {
        re.replace_all(stage1, |caps: &regex::Captures<'_>| replace(caps.get(0).unwrap().as_str()))
            .into_owned()
    };
    escape_user_content(&translated, file_host, sign, next_uuid)
}

/// `UserContent.escape(str, current_host, use_updated_math_rendering: true)`.
pub fn escape_user_content(
    html: &str,
    file_host: &str,
    sign: Option<&dyn Fn(&str) -> String>,
    next_uuid: Option<&dyn Fn() -> String>,
) -> Result<String, Unsupported> {
    let mut frag = Frag::parse(html)?;
    // 1. `find_user_content`: replace `<object>`/`<embed>` with `<iframe class="user_content_iframe">` + `<form>`.
    let obj_targets: Vec<usize> = (0..frag.nodes.len())
        .filter(|&i| matches!(&frag.nodes[i].kind, FKind::Element { name, .. } if name == "object" || name == "embed"))
        .collect();
    if !obj_targets.is_empty() {
        let sign = sign.ok_or(Unsupported("user_content escape without signer"))?;
        let next_uuid = next_uuid.ok_or(Unsupported("user_content escape without uuid"))?;
        // Collect parent index for each node so we can replace in parent's children list.
        let mut parent_of = vec![None; frag.nodes.len()];
        for (p, n) in frag.nodes.iter().enumerate() {
            for &c in &n.children {
                parent_of[c] = Some(p);
            }
        }
        let mut detached = vec![false; frag.nodes.len()];
        for idx in obj_targets {
            // Check if any ancestor was already replaced/detached.
            let mut anc = parent_of[idx];
            let mut is_detached = false;
            while let Some(p) = anc {
                if detached[p] {
                    is_detached = true;
                    break;
                }
                anc = parent_of[p];
            }
            if is_detached {
                continue;
            }
            let Some(parent_idx) = parent_of[idx] else {
                continue;
            };
            let (width, height, snippet, hmac) = compute_user_content_node(&frag, idx, sign)?;
            let uuid = next_uuid();
            let iframe_id = frag.nodes.len();
            frag.nodes.push(FNode {
                kind: FKind::Element {
                    name: "iframe".into(),
                    attrs: vec![
                        ("class".into(), "user_content_iframe".into()),
                        ("name".into(), uuid.clone()),
                        ("style".into(), format!("width: {width}; height: {height}")),
                        ("frameborder".into(), "0".into()),
                    ],
                    html: true,
                },
                children: vec![],
            });
            let in1_id = frag.nodes.len();
            frag.nodes.push(FNode {
                kind: FKind::Element {
                    name: "input".into(),
                    attrs: vec![
                        ("type".into(), "hidden".into()),
                        ("name".into(), "object_data".into()),
                        ("value".into(), snippet),
                    ],
                    html: true,
                },
                children: vec![],
            });
            let in2_id = frag.nodes.len();
            frag.nodes.push(FNode {
                kind: FKind::Element {
                    name: "input".into(),
                    attrs: vec![
                        ("type".into(), "hidden".into()),
                        ("name".into(), "s".into()),
                        ("value".into(), hmac),
                    ],
                    html: true,
                },
                children: vec![],
            });
            let form_id = frag.nodes.len();
            frag.nodes.push(FNode {
                kind: FKind::Element {
                    name: "form".into(),
                    attrs: vec![
                        ("action".into(), format!("//{file_host}/object_snippet")),
                        ("method".into(), "post".into()),
                        ("class".into(), "user_content_post_form".into()),
                        ("target".into(), uuid.clone()),
                        ("id".into(), format!("form-{uuid}")),
                    ],
                    html: true,
                },
                children: vec![in1_id, in2_id],
            });
            if let Some(pos) = frag.nodes[parent_idx].children.iter().position(|&c| c == idx) {
                frag.nodes[parent_idx].children[pos] = iframe_id;
                frag.nodes[parent_idx].children.insert(pos + 1, form_id);
                detached[idx] = true;
            }
        }
    }
    // 2. `find_equation_images` (with `use_updated_math_rendering: true`):
    //    remove consecutive next Element siblings whose `class` is exactly `"hidden-readable"`.
    for p in 0..frag.nodes.len() {
        let mut i = 0;
        while i < frag.nodes[p].children.len() {
            let cid = frag.nodes[p].children[i];
            let is_eq = match &frag.nodes[cid].kind {
                FKind::Element { name, attrs, .. }
                    if name == "img" && has_class(attrs, "equation_image") =>
                {
                    let eq = get_attr(attrs, "data-equation-content")
                        .or_else(|| get_attr(attrs, "alt"))
                        .unwrap_or("");
                    !eq.trim().is_empty()
                }
                _ => false,
            };
            if is_eq {
                loop {
                    let next_el = ((i + 1)..frag.nodes[p].children.len()).find(|&k| {
                        matches!(frag.nodes[frag.nodes[p].children[k]].kind, FKind::Element { .. })
                    });
                    let Some(k) = next_el else { break };
                    let is_hidden = matches!(
                        &frag.nodes[frag.nodes[p].children[k]].kind,
                        FKind::Element { attrs, .. } if get_attr(attrs, "class") == Some("hidden-readable")
                    );
                    if is_hidden {
                        frag.nodes[p].children.remove(k);
                    } else {
                        break;
                    }
                }
            }
            i += 1;
        }
    }
    Ok(frag.to_html())
}

/// `HtmlRewriter#translate_content` (non-precise) for `ApplicationController#user_content`:
/// substitutes file URLs in stage 1 and leaves the result serialized, so a raw `&` in a
/// replacement reads `&amp;` as Nokogiri's re-serialization in `UserContent.escape` writes it.
pub fn substitute_file_urls_html(
    stage1: &str,
    ctx_table: &str,
    ctx_id: i64,
    replacements: &HashMap<String, String>,
) -> Result<String, Unsupported> {
    let re = toplevel_regex(ctx_table, ctx_id)?;
    Ok(re
        .replace_all(stage1, |caps: &regex::Captures<'_>| {
            let full = caps.get(0).unwrap().as_str();
            match replacements.get(full) {
                _ if IGNORE_CLOSING_TAGS.contains(&full) => full.to_string(),
                Some(url) => url.replace('&', "&amp;"),
                None => strip_home_link_slash(full).to_string(),
            }
        })
        .into_owned())
}

/// `precise_translate_content`: replacement keys are matches in the serialized
/// stage-1 HTML, where an attribute's `&` reads `&amp;`.
fn precise_translate(
    stage1: &str,
    re: &Regex,
    replace: &dyn Fn(&str) -> String,
) -> Result<String, Unsupported> {
    let mut frag = Frag::parse(stage1)?;
    // `css(...)` lists the elements in document order before any rewrite.
    for idx in descendants(&frag, frag.root) {
        let FKind::Element { name, .. } = &frag.nodes[idx].kind else {
            continue;
        };
        if !matches!(
            name.as_str(),
            "img" | "iframe" | "video" | "audio" | "source" | "param" | "a"
        ) {
            continue;
        }
        let is_a = name == "a";
        for attr in ["value", "href", "longdesc", "src", "srcset", "title"] {
            let FKind::Element { attrs, .. } = &frag.nodes[idx].kind else {
                continue;
            };
            let Some(val) = get_attr(attrs, attr).map(str::to_string) else {
                continue;
            };
            if !re.is_match(&val) {
                continue;
            }
            // `e.inner_html = e.inner_html.gsub(...)` when the link text holds
            // the current href.
            if let Some(href) = get_attr(attrs, "href").filter(|_| is_a) {
                let inner = frag.inner_html(idx);
                if crate::ruby_strip(&inner.replace('\n', "")).contains(crate::ruby_strip(href)) {
                    let out = re
                        .replace_all(&inner, |caps: &regex::Captures<'_>| replace(caps.get(0).unwrap().as_str()))
                        .into_owned();
                    frag.set_inner_html(idx, "a", &out)?;
                }
            }
            let out = re
                .replace_all(&val, |caps: &regex::Captures<'_>| {
                    let full = caps.get(0).unwrap().as_str();
                    replace(&full.replace('&', "&amp;"))
                })
                .into_owned();
            if let FKind::Element { attrs, .. } = &mut frag.nodes[idx].kind {
                set_attr(attrs, attr, out);
            }
        }
    }
    Ok(frag.to_html())
}

fn finish_api_user_content_inner(
    stage1: &str,
    ctx_table: &str,
    ctx_id: i64,
    media_ctx: Option<(&str, i64)>,
    origin: &str,
    replacements: &HashMap<String, String>,
) -> Result<String, Unsupported> {
    finish_api_user_content_full(stage1, ctx_table, ctx_id, media_ctx, origin, replacements, false, None)
}

fn finish_rewritten(
    substituted: &str,
    media_ctx: Option<(&str, i64)>,
    media_tracks: &HashMap<String, Vec<MediaTrackTag>>,
    origin: &str,
    sign: Option<&dyn Fn(&str) -> String>,
) -> Result<String, Unsupported> {
    let mut frag = Frag::parse(substituted)?;
    if let Some((m_table, m_id)) = media_ctx {
        // `MediaTag#as_html5_node` replaces each anchor, in document order.
        for idx in descendants(&frag, frag.root) {
            let FKind::Element { name, attrs, html } = &mut frag.nodes[idx].kind else {
                continue;
            };
            if name != "a" || !has_class(attrs, "instructure_inline_media_comment") {
                continue;
            }
            let Some(media_id) = anchor_media_id(get_attr(attrs, "id")) else {
                continue;
            };
            let media_type = if has_class(attrs, "audio_comment") { "audio" } else { "video" };
            let data_alt = get_attr(attrs, "data-alt").map(str::to_string);
            // `Nokogiri::XML::Node.new` makes an HTML element, even inside MathML or SVG.
            *name = media_type.to_string();
            *html = true;
            let mut new_attrs = Vec::with_capacity(8);
            new_attrs.push(("preload".into(), "none".into()));
            new_attrs.push(("class".into(), "instructure_inline_media_comment".into()));
            new_attrs.push(("data-media_comment_id".into(), media_id.clone()));
            new_attrs.push(("data-media_comment_type".into(), media_type.into()));
            new_attrs.push(("controls".into(), "controls".into()));
            if media_type == "video" {
                new_attrs.push((
                    "poster".into(),
                    format!(
                        "{origin}/media_objects/{}/thumbnail?height=448&type=3&width=550",
                        escape_segment(&media_id)
                    ),
                ));
            }
            new_attrs.push((
                "src".into(),
                format!(
                    "{origin}/{m_table}/{m_id}/media_download?entryId={}&media_type={media_type}&redirect=1",
                    cgi_escape(&media_id)
                ),
            ));
            new_attrs.push(("data-alt".into(), data_alt.unwrap_or_default()));
            *attrs = new_attrs;
            // `n.inner_html = tag.inner_html`
            let inner = frag.inner_html(idx);
            frag.set_inner_html(idx, media_type, &inner)?;
            if let Some(tracks) = media_tracks.get(&media_id) {
                for t in tracks {
                    let tid = frag.nodes.len();
                    frag.nodes.push(FNode {
                        kind: FKind::Element {
                            name: "track".into(),
                            attrs: vec![
                                ("kind".into(), t.kind.clone()),
                                ("srclang".into(), t.locale.clone()),
                                ("src".into(), t.src.clone()),
                                ("label".into(), t.label.clone()),
                            ],
                            html: true,
                        },
                        children: vec![],
                    });
                    frag.nodes[idx].children.push(tid);
                }
            }
        }
    }
    apply_user_content_attributes(&mut frag, sign)?;
    for node in &mut frag.nodes {
        if let FKind::Element { name, attrs, .. } = &mut node.kind {
            // Api::Html::Content.apply_mathml only trusts markup generated
            // from the equation, never a client-supplied safe attribute.
            if name == "img" && has_class(attrs, "equation_image") {
                attrs.retain(|(key, _)| key != "x-canvaslms-safe-mathml");
                if let Some(math) = get_attr(attrs, "data-equation-content")
                    .or_else(|| get_attr(attrs, "alt")).and_then(Equation::mathml)
                {
                    set_attr(attrs, "x-canvaslms-safe-mathml", format!(
                        r#"<math xmlns="http://www.w3.org/1998/Math/MathML" display="inline">{math}</math>"#
                    ));
                }
            }
            let url_attr = match name.as_str() {
                "a" => Some("href"),
                "img" | "iframe" | "embed" => Some("src"),
                "object" => Some("data"),
                "source" => Some("srcset"),
                _ => None,
            };
            let Some(attr_name) = url_attr else {
                continue;
            };
            let Some(val) = get_attr(attrs, attr_name).map(str::to_string) else {
                continue;
            };
            // Only absolute-path Canvas URLs: starts with `/` and not `//`, and valid URI
            if !val.starts_with('/') || val.starts_with("//") {
                continue;
            }
            if val.chars().any(|c| c.is_whitespace() || c.is_control()) {
                continue;
            }
            let abs = format!("{origin}{val}");
            set_attr(attrs, attr_name, abs);
            if let Some((endpoint, ret_type)) = api_endpoint_info(&val, origin)? {
                set_attr(attrs, "data-api-endpoint", endpoint);
                set_attr(attrs, "data-api-returntype", ret_type.to_string());
            }
        }
    }
    Ok(frag.to_html())
}

fn compute_user_content_node(
    frag: &Frag,
    idx: usize,
    sign: &dyn Fn(&str) -> String,
) -> Result<(String, String, String, String), Unsupported> {
    let mut html = String::new();
    frag.write_node(idx, &mut html);
    let snippet = base64_encode(html.as_bytes());
    let hmac = sign(&snippet);
    let params: Vec<(Option<String>, Option<String>)> = descendants(frag, idx)
        .into_iter()
        .filter_map(|d| match &frag.nodes[d].kind {
            FKind::Element { name, attrs, .. } if name == "param" => Some((
                get_attr(attrs, "key").map(str::to_string),
                get_attr(attrs, "value").map(str::to_string),
            )),
            _ => None,
        })
        .collect();
    let FKind::Element { attrs, .. } = &frag.nodes[idx].kind else {
        return Err(Unsupported("user_content non-element"));
    };
    let param = |k: &str| {
        params
            .iter()
            .rev()
            .find(|(key, _)| key.as_deref() == Some(k))
            .and_then(|(_, v)| v.clone())
    };
    let mut styles: Vec<(String, Option<String>)> = Vec::new();
    let style = get_attr(attrs, "style").unwrap_or("");
    for part in ruby_split(style, ';') {
        let mut kv = ruby_split(part, ':').into_iter().map(str::trim);
        let key = kv.next().unwrap_or("").to_string();
        let val = kv.next().map(str::to_string);
        styles.retain(|(k, _)| *k != key);
        styles.push((key, val));
    }
    let style_of = |k: &str| styles.iter().find(|(key, _)| key == k).and_then(|(_, v)| v.clone());
    let size = |attr: &str, default: &str| -> Result<String, Unsupported> {
        for v in [get_attr(attrs, attr).map(str::to_string), param(attr), style_of(attr)] {
            if let Some(s) = css_size(v.as_deref())? {
                return Ok(s);
            }
        }
        Ok(default.to_string())
    };
    let width = size("width", "400px")?;
    let height = size("height", "300px")?;
    Ok((width, height, snippet, hmac))
}

/// `UserContent.find_user_content` + `apply_user_content_attributes`: each
/// `object`/`embed` (document order) gets its size and a signed snapshot of
/// its own HTML, taken before later elements change.
fn apply_user_content_attributes(frag: &mut Frag, sign: Option<&dyn Fn(&str) -> String>) -> Result<(), Unsupported> {
    let targets: Vec<usize> = (0..frag.nodes.len())
        .filter(|&i| matches!(&frag.nodes[i].kind, FKind::Element { name, .. } if name == "object" || name == "embed"))
        .collect();
    if targets.is_empty() {
        return Ok(());
    }
    let sign = sign.ok_or(Unsupported("api_user_content object without signer"))?;
    // Document order: the arena is filled depth-first, parents first.
    for idx in targets {
        let (width, height, snippet, hmac) = compute_user_content_node(frag, idx, sign)?;
        let FKind::Element { attrs, .. } = &mut frag.nodes[idx].kind else {
            continue;
        };
        let class = format!("instructure_user_content {}", get_attr(attrs, "class").unwrap_or(""));
        set_attr(attrs, "class", class);
        set_attr(attrs, "data-uc_width", width);
        set_attr(attrs, "data-uc_height", height);
        set_attr(attrs, "data-uc_snippet", snippet);
        set_attr(attrs, "data-uc_sig", hmac);
    }
    Ok(())
}

/// Legacy quiz images use Ritex when MathMan is off. Parse arithmetic and
/// common TeX commands into the same MathML elements. For an unknown
/// command, preserve the original accessible image instead of emitting a
/// partial expression. Only numbers, letters and known symbols reach HTML.
struct Equation {
    stack: Vec<(String, usize)>,
    macros: HashMap<String, (usize, String)>,
    expansions: usize,
    saw_define: bool,
}

impl Equation {
    fn mathml(input: &str) -> Option<String> {
        let mut parser = Self {
            stack: vec![(input.to_owned(), 0)],
            macros: HashMap::new(),
            expansions: 0,
            saw_define: false,
        };
        let math = parser.sequence(0)?;
        parser.skip_ws();
        (parser.is_eof() && (!math.is_empty() || parser.saw_define)).then_some(math)
    }

    fn current(&self) -> &str {
        for (s, pos) in self.stack.iter().rev() {
            if *pos < s.len() {
                return &s[*pos..];
            }
        }
        ""
    }

    fn pop_empty(&mut self) {
        while let Some((s, pos)) = self.stack.last() {
            if *pos >= s.len() {
                self.stack.pop();
            } else {
                break;
            }
        }
    }

    fn is_eof(&mut self) -> bool {
        self.pop_empty();
        self.stack.is_empty()
    }

    fn advance(&mut self, n: usize) {
        self.pop_empty();
        if let Some((_, pos)) = self.stack.last_mut() {
            *pos += n;
        }
        self.pop_empty();
    }

    fn skip_ws(&mut self) {
        loop {
            self.pop_empty();
            let Some((s, pos)) = self.stack.last_mut() else { return };
            let rest = &s[*pos..];
            let trimmed = rest.trim_start();
            let skipped = rest.len() - trimmed.len();
            *pos += skipped;
            if *pos < s.len() {
                return;
            }
        }
    }

    fn peek(&mut self) -> Option<char> {
        self.skip_ws();
        self.current().chars().next()
    }

    fn peek_raw(&mut self) -> Option<char> {
        self.pop_empty();
        self.current().chars().next()
    }

    fn strip_prefix(&mut self, pat: &str) -> bool {
        self.pop_empty();
        if self.current().starts_with(pat) {
            self.advance(pat.len());
            true
        } else {
            false
        }
    }

    fn strip_ws_prefix(&mut self, pat: &str) -> bool {
        self.skip_ws();
        self.strip_prefix(pat)
    }

    fn starts_with_word(&mut self, word: &str) -> bool {
        self.skip_ws();
        let cur = self.current();
        cur.starts_with(word)
            && !cur[word.len()..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
    }

    /// Read raw text inside `{...}` preserving spaces (used by `\text`, `\href`,
    /// array/cell options, and other Ritex `ENVS`).
    fn read_env_arg(&mut self) -> Option<String> {
        if !self.strip_ws_prefix("{") {
            return None;
        }
        let mut out = String::new();
        while let Some(c) = self.peek_raw() {
            self.advance(c.len_utf8());
            if c == '}' {
                return Some(out);
            }
            if c == '{' {
                return None;
            }
            out.push(c);
        }
        None
    }

    /// Read a balanced `{...}` raw string for `\define` body or macro arguments.
    fn read_balanced_braces(&mut self) -> Option<String> {
        if !self.strip_ws_prefix("{") {
            return None;
        }
        let mut out = String::new();
        let mut depth = 1usize;
        while let Some(c) = self.peek_raw() {
            self.advance(c.len_utf8());
            match c {
                '{' => {
                    depth += 1;
                    out.push(c);
                }
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(out);
                    }
                    out.push(c);
                }
                _ => out.push(c),
            }
        }
        None
    }

    /// Read one raw macro argument: either `{...}` (braces stripped) or a single token.
    fn read_macro_arg(&mut self) -> Option<String> {
        let c = self.peek()?;
        if c == '{' {
            return self.read_balanced_braces();
        }
        if c == '\\' {
            self.advance(1);
            let cur = self.current();
            let n = cur.bytes().take_while(|b| b.is_ascii_alphanumeric() || *b == b'*').count();
            let n = if n == 0 { cur.chars().next()?.len_utf8() } else { n };
            let name = cur[..n].to_owned();
            self.advance(n);
            return Some(format!("\\{name}"));
        }
        self.advance(c.len_utf8());
        Some(c.to_string())
    }

    fn read_command_name(&mut self) -> Option<String> {
        self.pop_empty();
        let cur = self.current();
        let n = cur.bytes().take_while(|b| b.is_ascii_alphanumeric() || *b == b'*').count();
        let n = if n == 0 { cur.chars().next()?.len_utf8() } else { n };
        let name = cur[..n].to_owned();
        self.advance(n);
        Some(name)
    }

    fn parse_define(&mut self) -> Option<()> {
        if !self.strip_ws_prefix("{") {
            return None;
        }
        if !self.strip_ws_prefix("\\") {
            return None;
        }
        let name = self.read_command_name()?;
        if name.is_empty() || !name.bytes().next().is_some_and(|b| b.is_ascii_alphabetic()) {
            return None;
        }
        if !self.strip_ws_prefix("}") {
            return None;
        }
        let arity = if self.strip_ws_prefix("[") {
            self.skip_ws();
            let cur = self.current();
            let digits = cur.bytes().take_while(u8::is_ascii_digit).count();
            if digits == 0 {
                return None;
            }
            let n: usize = cur[..digits].parse().ok()?;
            self.advance(digits);
            if !self.strip_ws_prefix("]") || n > 3 {
                return None;
            }
            n
        } else {
            0
        };
        let body = self.read_balanced_braces()?;
        self.macros.insert(name, (arity, format!("{{{body}}}")));
        self.saw_define = true;
        Some(())
    }

    fn sequence(&mut self, depth: usize) -> Option<String> {
        let mut result = String::new();
        let mut unary = true;
        while let Some(c) = self.peek() {
            if matches!(c, '}' | '&')
                || self.current().starts_with(r"\\")
                || self.starts_with_word("\\right")
            {
                break;
            }
            if self.starts_with_word("\\define") {
                self.advance(7);
                self.parse_define()?;
                continue;
            }
            let base = self.atom(depth, unary)?;
            unary = "+-*/=<>".contains(c) || base == r#"<mspace width="mediummathspace"/>"#;
            let mut sub = None;
            let mut sup = None;
            while let Some(op @ ('^' | '_')) = self.peek() {
                self.advance(1);
                let slot = if op == '_' { &mut sub } else { &mut sup };
                if slot.replace(self.atom(depth, false)?).is_some() {
                    return None;
                }
            }
            match (sub, sup) {
                (Some(s), Some(t)) => result.push_str(&format!("<msubsup>{base}{s}{t}</msubsup>")),
                (Some(s), _) => result.push_str(&format!("<msub>{base}{s}</msub>")),
                (_, Some(t)) => result.push_str(&format!("<msup>{base}{t}</msup>")),
                _ => result.push_str(&base),
            }
        }
        Some(result)
    }

    fn optional_delimiter(&mut self) -> String {
        let Some(c) = self.peek() else { return String::new() };
        if self.strip_prefix(r"\{") {
            return "<mo>{</mo>".into();
        }
        if self.strip_prefix(r"\}") {
            return "<mo>}</mo>".into();
        }
        if !"()[]|.".contains(c) {
            return String::new();
        }
        self.advance(1);
        if c == '.' { String::new() } else { format!("<mo>{c}</mo>") }
    }

    fn array_opt(&mut self, cell_only: bool) -> Option<String> {
        let _ = self.peek()?;
        if !self.strip_prefix("\\") {
            return None;
        }
        let name = self.read_command_name()?;
        let val = self.read_env_arg()?;
        let val = val.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        match (cell_only, name.as_str()) {
            (_, "colalign") => Some(format!("columnalign='{val}'")),
            (_, "rowalign") => Some(format!("rowalign='{val}'")),
            (_, "rowspan") => Some(format!("rowspan='{val}'")),
            (_, "colspan") => Some(format!("columnspan='{val}'")),
            (false, "align") => Some(format!("align='{val}'")),
            (false, "padding") => Some(format!("rowspacing='{val}' columnspacing='{val}'")),
            (false, "equalrows") => Some(format!("equalrows='{val}'")),
            (false, "equalcols") => Some(format!("equalcolumns='{val}'")),
            (false, "collines") => Some(format!("columnlines='{val}'")),
            (false, "rowlines") => Some(format!("rowlines='{val}'")),
            (false, "frame") => Some(format!("frame='{val}'")),
            _ => None,
        }
    }

    fn parse_opts_block(&mut self, cell_only: bool) -> Option<String> {
        if !self.strip_ws_prefix("{") {
            return None;
        }
        let mut opts = String::new();
        while let Some(c) = self.peek() {
            if c == '}' {
                self.advance(1);
                return Some(opts);
            }
            opts.push_str(&self.array_opt(cell_only)?);
        }
        None
    }

    fn array(&mut self, depth: usize) -> Option<String> {
        if !self.strip_ws_prefix("{") {
            return None;
        }
        let table_opts = if self.starts_with_word("\\arrayopts") {
            self.advance(10);
            self.parse_opts_block(false)?
        } else {
            String::new()
        };
        let mut table = if table_opts.is_empty() {
            String::from("<mrow><mtable><mtr>")
        } else {
            format!("<mrow><mtable {table_opts}><mtr>")
        };
        loop {
            let mut cell_opts = String::new();
            if self.starts_with_word("\\cellopts") {
                self.advance(9);
                cell_opts.push_str(&self.parse_opts_block(true)?);
            } else if self.starts_with_word("\\rowspan") || self.starts_with_word("\\colspan") {
                cell_opts.push_str(&self.array_opt(true)?);
            }
            let cell = self.sequence(depth + 1)?;
            if cell_opts.is_empty() {
                table.push_str(&format!("<mtd>{cell}</mtd>"));
            } else {
                table.push_str(&format!("<mtd {cell_opts}>{cell}</mtd>"));
            }
            if self.strip_ws_prefix("&") {
                continue;
            } else if self.strip_ws_prefix(r"\\") {
                table.push_str("</mtr><mtr>");
            } else if self.strip_ws_prefix("}") {
                table.push_str("</mtr></mtable></mrow>");
                return Some(table);
            } else {
                return None;
            }
        }
    }

    fn atom(&mut self, depth: usize, first: bool) -> Option<String> {
        if depth > 64 {
            return None;
        }
        let c = self.peek()?;
        Some(match c {
            '{' => {
                self.advance(1);
                let row = self.sequence(depth + 1)?;
                if !self.strip_ws_prefix("}") {
                    return None;
                }
                format!("<mrow>{row}</mrow>")
            }
            '0'..='9' => {
                let cur = self.current();
                let digits = cur.bytes().take_while(u8::is_ascii_digit).count();
                let n = cur[..digits].to_owned();
                self.advance(digits);
                format!("<mn>{n}</mn>")
            }
            'a'..='z' | 'A'..='Z' => {
                let cur = self.current();
                let n = cur.bytes().take_while(u8::is_ascii_alphabetic).count();
                let word = cur[..n].to_owned();
                self.advance(n);
                word.chars().map(|ch| format!("<mi>{ch}</mi>")).collect()
            }
            '(' | ')' | '[' | ']' | '|' => {
                self.advance(1);
                format!("<mo stretchy='false'>{c}</mo>")
            }
            '+' | '=' | '/' | '*' | '.' | ',' | '!' | ':' | ';' | '?' | '%' | '\'' => {
                self.advance(1);
                format!("<mo>{c}</mo>")
            }
            '<' => {
                self.advance(1);
                "<mo>&lt;</mo>".into()
            }
            '>' => {
                self.advance(1);
                "<mo>&gt;</mo>".into()
            }
            '-' => {
                self.advance(1);
                if first {
                    r#"<mo lspace="verythinmathspace" rspace="0em">&minus;</mo>"#.into()
                } else {
                    "<mo>&minus;</mo>".into()
                }
            }
            '\\' => {
                self.advance(1);
                let name = self.read_command_name()?;
                match name.as_str() {
                    "frac" | "binom" | "overset" | "underset" | "root" => {
                        let a = self.atom(depth + 1, true)?;
                        let b = self.atom(depth + 1, true)?;
                        match name.as_str() {
                            "frac" => format!("<mfrac>{a}{b}</mfrac>"),
                            "binom" => format!(r#"<mfrac linethickness="0">{a}{b}</mfrac>"#),
                            "overset" => format!("<mover>{b}{a}</mover>"),
                            "underset" => format!("<munder>{b}{a}</munder>"),
                            _ => format!("<mroot>{b}{a}</mroot>"),
                        }
                    }
                    "array" => self.array(depth)?,
                    "{" | "}" => format!("<mo>{name}</mo>"),
                    "," => r#"<mspace width="thinmathspace"/>"#.into(),
                    " " => r#"<mspace width="mediummathspace"/>"#.into(),
                    "phantom" => format!("<mphantom>{}</mphantom>", self.atom(depth + 1, true)?),
                    "toggle" | "fghighlight" | "bghighlight" | "tensor" | "multiscripts"
                    | "statusline" | "ulap" | "llap" | "rlap" | "dlap" => self.atom(depth + 1, true)?,
                    "underoverset" => {
                        let under = self.atom(depth + 1, true)?;
                        let over = self.atom(depth + 1, true)?;
                        let base = self.atom(depth + 1, true)?;
                        format!("<munderover>{base}{under}{over}</munderover>")
                    }
                    "textstyle" | "displaystyle" => {
                        let display = name == "displaystyle";
                        let term = self.atom(depth + 1, true)?;
                        format!(r#"<mstyle displaystyle="{display}">{term}</mstyle>"#)
                    }
                    "vec" | "widevec" | "dot" | "ddot" | "tilde" | "widetilde" | "check"
                    | "widecheck" | "hat" | "widehat" | "bar" | "closure" | "overline"
                    | "widebar" | "overbrace" | "underbrace" => {
                        let accent = match name.as_str() {
                            "vec" | "widevec" => "RightVector",
                            "dot" => "dot",
                            "ddot" => "Dot",
                            "tilde" | "widetilde" => "tilde",
                            "check" | "widecheck" => "macr",
                            "hat" | "widehat" => "Hat",
                            "overbrace" => "OverBrace",
                            "underbrace" => "UnderBrace",
                            _ => "OverBar",
                        };
                        let tag = if name == "underbrace" { "munder" } else { "mover" };
                        let base = self.atom(depth + 1, true)?;
                        format!("<{tag}>{base}<mo>&{accent};</mo></{tag}>")
                    }
                    "sqrt" => format!("<msqrt>{}</msqrt>", self.atom(depth + 1, true)?),
                    "left" => {
                        let left = self.optional_delimiter();
                        let row = self.sequence(depth + 1)?;
                        if !self.starts_with_word("\\right") {
                            return None;
                        }
                        self.advance(6);
                        let right = self.optional_delimiter();
                        format!("<mrow>{left}{row}{right}</mrow>")
                    }
                    "mathbb" | "mathfr" | "mathcal" | "text" | "mathrm" | "mathbf" | "mathit"
                    | "mathop" | "href" => {
                        let raw = self.read_env_arg()?;
                        if !raw.is_ascii() {
                            return None;
                        }
                        let text = raw.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
                        match name.as_str() {
                            "mathbb" | "mathfr" | "mathcal" => {
                                if !text.bytes().all(|b| b.is_ascii_alphabetic()) {
                                    return None;
                                }
                                let suffix = match name.as_str() {
                                    "mathbb" => "opf",
                                    "mathfr" => "fr",
                                    _ => "scr",
                                };
                                let letters: String = text.chars().map(|c| format!("&{c}{suffix};")).collect();
                                format!("<mi>{letters}</mi>")
                            }
                            "text" => format!("<mtext>{text}</mtext>"),
                            "href" => format!(
                                r#"<mrow xlink:type="simple" xlink:show="replace" xlink:href="{text}">{text}</mrow>"#
                            ),
                            "mathbf" => format!(r#"<mstyle fontweight="bold">{text}</mstyle>"#),
                            "mathit" => format!(r#"<mstyle fontstyle="italic">{text}</mstyle>"#),
                            "mathop" => format!(r#"<mo lspace="0em" rspace="thinmathspace">{text}</mo>"#),
                            _ => format!(r#"<mstyle fontstyle="normal" fontweight="normal">{text}</mstyle>"#),
                        }
                    }
                    _ => {
                        if let Some((arity, template)) = self.macros.get(&name).cloned() {
                            if self.expansions >= 256 {
                                return None;
                            }
                            self.expansions += 1;
                            let mut expanded = template;
                            for idx in 1..=arity {
                                let arg = self.read_macro_arg()?;
                                expanded = expanded.replace(&format!("#{idx}"), &arg);
                            }
                            self.stack.push((expanded, 0));
                            return self.atom(depth + 1, first);
                        }
                        static SYMBOLS: OnceLock<HashMap<String, String>> = OnceLock::new();
                        let symbols = SYMBOLS.get_or_init(|| {
                            serde_json::from_str(include_str!("ritex_symbols.json")).expect("Ritex symbol table")
                        });
                        symbols.get(&name)?.clone()
                    }
                }
            }
            _ => return None,
        })
    }
}

pub fn quiz_equation_accessibility(html: &str) -> Result<String, Unsupported> {
    if !html.contains("equation_image") {
        return Ok(html.to_owned());
    }
    let mut frag = Frag::parse(html)?;
    for p in 0..frag.nodes.len() {
        for i in (0..frag.nodes[p].children.len()).rev() {
            let id = frag.nodes[p].children[i];
            let FKind::Element { name, attrs, .. } = &frag.nodes[id].kind else { continue };
            if name != "img" || !has_class(attrs, "equation_image") {
                continue;
            }
            let Some(eq) = get_attr(attrs, "data-equation-content")
                .or_else(|| get_attr(attrs, "alt"))
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
            else {
                continue;
            };
            // `lib/user_content.rb:69`: strip prior adjacent `hidden-readable` spans.
            while let Some(next_idx) = (i + 1..frag.nodes[p].children.len()).find(|&k| {
                matches!(frag.nodes[frag.nodes[p].children[k]].kind, FKind::Element { .. })
            }) {
                let next_id = frag.nodes[p].children[next_idx];
                let is_hidden = matches!(
                    &frag.nodes[next_id].kind,
                    FKind::Element { attrs, .. } if get_attr(attrs, "class") == Some("hidden-readable")
                );
                if is_hidden {
                    frag.nodes[p].children.remove(next_idx);
                } else {
                    break;
                }
            }
            let Some(math) = Equation::mathml(&eq) else { continue };
            let mut spoken = Frag::parse(&format!(
                r#"<span class="hidden-readable"><math xmlns="http://www.w3.org/1998/Math/MathML" display="inline">{math}</math></span>"#
            ))?;
            let offset = frag.nodes.len();
            let root = spoken.nodes[spoken.root].children[0];
            for node in &mut spoken.nodes {
                for child in &mut node.children { *child += offset; }
            }
            frag.nodes.append(&mut spoken.nodes);
            frag.nodes[p].children.insert(i + 1, root + offset);
        }
    }
    Ok(frag.to_html())
}

/// QuizMathDataFixup#fixup_html. Canvas removes MathJax's generated spans
/// and rebuilds the equation image from the original, readable TeX.
pub fn quiz_math(html: &str) -> Result<String, Unsupported> {
    let mut frag = Frag::parse(html)?;
    let nodes = descendants(&frag, frag.root);
    if let [id] = nodes.as_slice()
        && let FKind::Text(text) = &frag.nodes[*id].kind
    {
        // The plain-text branch rescues the question if the conversion
        // returned a String (which has no Nokogiri #search method).
        if text.contains("equation_images/") || (text.contains("\\(") && text.contains("\\)")) {
            return Err(Unsupported("plain-text equation"));
        }
        return Ok(frag.to_html());
    }
    let mut latex = Vec::new();
    let mut generated = Vec::new();
    let mut readable = Vec::new();
    let mut mathml = None;
    for id in nodes {
        if let FKind::Element { name, attrs, .. } = &frag.nodes[id].kind {
            if has_class(attrs, "math_equation_latex") { latex.push(id); }
            if get_attr(attrs, "class").is_some_and(|c| c.starts_with("MathJax")) {
                generated.push(id);
                if mathml.is_none() { mathml = get_attr(attrs, "data-mathml").map(str::to_owned); }
            }
            if get_attr(attrs, "id").is_some_and(|s| s.starts_with("MathJax"))
                || (name == "span" && has_class(attrs, "hidden-readable"))
            {
                readable.push(id);
            }
        }
    }
    if !latex.is_empty() {
        for node in &mut frag.nodes {
            node.children.retain(|child| !generated.contains(child));
        }
    }
    for id in latex {
        let code: String = descendants(&frag, id).into_iter().filter_map(|i| match &frag.nodes[i].kind {
            FKind::Text(text) => Some(text.as_str()),
            _ => None,
        }).collect();
        if code.is_empty() {
            if let Some(mml) = mathml.take() {
                // Parse MathML as a fragment before serializing it.
                let mut replacement = Frag::parse(&format!(
                    "<span class='math_equation_mml'><math xmlns='http://www.w3.org/1998/Math/MathML'>{mml}</math></span>"
                ))?;
                let offset = frag.nodes.len();
                let root = replacement.nodes[replacement.root].children[0];
                for node in &mut replacement.nodes {
                    for child in &mut node.children { *child += offset; }
                }
                frag.nodes.append(&mut replacement.nodes);
                frag.nodes.swap(id, root + offset);
            }
            continue;
        }
        if !code.starts_with("$$") && !code.contains(['\\', '+', '-', '^', '=', '<', '>'])
            && !(code.contains('{') && code.contains('}'))
        {
            if let FKind::Element { attrs, .. } = &mut frag.nodes[id].kind {
                let class = get_attr(attrs, "class").unwrap_or("").replacen("math_equation_latex", "", 1);
                set_attr(attrs, "class", class.trim().to_owned());
            }
            continue;
        }
        let code = code.strip_prefix("\\(").unwrap_or(&code);
        let code = code.strip_suffix("\\)").unwrap_or(code);
        let mut escaped = String::new();
        for b in code.bytes() {
            if b.is_ascii_alphanumeric() || b"-_.!~*'();/?:@&=+$,[]".contains(&b) {
                escaped.push(b as char);
            } else {
                escaped.push_str(&format!("%25{b:02X}"));
            }
        }
        frag.nodes[id] = FNode {
            kind: FKind::Element {
                name: "img".into(), html: true,
                attrs: vec![
                    ("class".into(), "equation_image".into()),
                    ("src".into(), format!("/equation_images/{escaped}")),
                    ("alt".into(), format!("LaTeX: {code}")),
                    ("title".into(), code.to_owned()),
                    ("data-equation-content".into(), code.to_owned()),
                ],
            },
            children: vec![],
        };
    }
    for node in &mut frag.nodes {
        node.children.retain(|child| !readable.contains(child));
    }
    let keep = descendants(&frag, frag.root).into_iter().any(|i| match &frag.nodes[i].kind {
        FKind::Text(text) => !text.is_empty(),
        FKind::Element { name, attrs, .. } => name == "img" && has_class(attrs, "equation_image"),
        _ => false,
    });
    Ok(if keep { frag.to_html() } else { html.to_owned() })
}

#[test]
fn restores_quiz_equation() {
    let input = r#"<p><span class="MathJax">junk</span><span class="math_equation_latex">\(x + y\)</span><span class="hidden-readable">spoken</span></p>"#;
    assert_eq!(quiz_math(input).unwrap(), r#"<p><img class="equation_image" src="/equation_images/x%2520+%2520y" alt="LaTeX: x + y" title="x + y" data-equation-content="x + y"></p>"#);
}

fn descendants(frag: &Frag, idx: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let mut stack: Vec<usize> = frag.nodes[idx].children.iter().rev().copied().collect();
    while let Some(n) = stack.pop() {
        out.push(n);
        stack.extend(frag.nodes[n].children.iter().rev().copied());
    }
    out
}

/// Ruby `String#split(sep)`: trailing empty fields dropped.
fn ruby_split(s: &str, sep: char) -> Vec<&str> {
    let mut parts: Vec<&str> = s.split(sep).collect();
    while parts.last() == Some(&"") {
        parts.pop();
    }
    parts
}

/// `UserContent.css_size(val)`: `TextHelper.round_if_whole(val.to_f)`, then
/// the `"#{to_f}"` comparisons. An infinite `to_f` raises in `Float#to_i`.
fn css_size(val: Option<&str>) -> Result<Option<String>, Unsupported> {
    let Some(val) = val else {
        return Ok(None);
    };
    let f = ruby_to_f(val);
    if f.is_infinite() {
        return Err(if f > 0.0 { crate::FLOAT_INFINITY } else { crate::FLOAT_NEG_INFINITY });
    }
    if f == 0.0 {
        return Ok(None);
    }
    let whole = f.fract() == 0.0;
    // `round_if_whole` makes a whole float an Integer, which prints exactly.
    let to_s = |x: f64, whole: bool| if whole { format!("{x:.0}") } else { ruby_float_to_s(x) };
    let to_f = to_s(f, whole);
    if val == format!("{to_f}%") || val == format!("{to_f}px") {
        return Ok(Some(val.to_string()));
    }
    if to_f == val {
        // Integer + 10 stays an Integer; Float + 10 prints as a Float.
        let sum = f + 10.0;
        let sum = if whole { format!("{sum:.0}") } else { ruby_float_to_s(sum) };
        return Ok(Some(format!("{sum}px")));
    }
    Ok(Some(to_f))
}

/// Ruby `String#to_f`: leading whitespace, a sign, digits with single `_`
/// between them, an optional fraction and exponent; anything else ends it.
fn ruby_to_f(s: &str) -> f64 {
    let b = s.trim_start_matches([' ', '\t', '\n', '\x0B', '\x0C', '\r']).as_bytes();
    let mut out = String::new();
    let mut i = 0;
    if let Some(&c @ (b'+' | b'-')) = b.first() {
        out.push(c as char);
        i = 1;
    }
    // Digits with an `_` allowed only between two digits.
    let digits = |i: &mut usize, out: &mut String| -> usize {
        let start = out.len();
        while *i < b.len() {
            match b[*i] {
                c @ b'0'..=b'9' => {
                    out.push(c as char);
                    *i += 1;
                }
                b'_' if out.len() > start && b.get(*i + 1).is_some_and(u8::is_ascii_digit) => *i += 1,
                _ => break,
            }
        }
        out.len() - start
    };
    let int = digits(&mut i, &mut out);
    let mut frac = 0;
    if b.get(i) == Some(&b'.') {
        let mut j = i + 1;
        let mut tail = String::from(".");
        frac = digits(&mut j, &mut tail);
        if frac > 0 {
            out.push_str(&tail);
        }
        if frac > 0 || int > 0 {
            i = j;
        }
    }
    if int == 0 && frac == 0 {
        return 0.0;
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        let mut j = i + 1;
        let mut exp = String::from("e");
        if let Some(&c @ (b'+' | b'-')) = b.get(j) {
            exp.push(c as char);
            j += 1;
        }
        if digits(&mut j, &mut exp) > 0 {
            out.push_str(&exp);
        }
    }
    out.parse().unwrap_or(0.0)
}

/// Ruby `Float#to_s` for a finite float: the shortest round-trip digits, in
/// fixed notation when the decimal point falls within -4..=16, else
/// `d.ddde+XX`.
fn ruby_float_to_s(x: f64) -> String {
    let sci = format!("{:e}", x.abs());
    let (mant, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let digits: String = mant.chars().filter(char::is_ascii_digit).collect();
    let decpt = exp.parse::<i32>().unwrap_or(0) + 1;
    let sign = if x.is_sign_negative() { "-" } else { "" };
    if (-3..=16).contains(&decpt) {
        let body = if decpt <= 0 {
            format!("0.{}{digits}", "0".repeat((-decpt) as usize))
        } else if digits.len() as i32 <= decpt {
            format!("{digits}{}.0", "0".repeat((decpt - digits.len() as i32) as usize))
        } else {
            let (a, b) = digits.split_at(decpt as usize);
            format!("{a}.{b}")
        };
        return format!("{sign}{body}");
    }
    let (first, rest) = digits.split_at(1);
    let rest = if rest.is_empty() { "0" } else { rest };
    let e = decpt - 1;
    format!("{sign}{first}.{rest}e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs())
}

/// `Base64.encode64(s).delete("\n")`.
fn base64_encode(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(b.len().div_ceil(3) * 4);
    for chunk in b.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

struct ApiRouteRule {
    re: Regex,
    ret_type: &'static str,
    template: fn(&regex::Captures<'_>, &str) -> Result<String, Unsupported>,
}

fn api_route_rules() -> &'static [ApiRouteRule] {
    static RULES: OnceLock<Vec<ApiRouteRule>> = OnceLock::new();
    RULES.get_or_init(|| {
        let id = r"(?:\d+~)?\d+";
        vec![
            ApiRouteRule {
                re: Regex::new(&format!(r"^/courses/({id})/discussion_topics$")).unwrap(),
                ret_type: "[Discussion]",
                template: |c, o| Ok(format!("{o}/api/v1/courses/{}/discussion_topics", &c[1])),
            },
            ApiRouteRule {
                re: Regex::new(&format!(r"^/groups/({id})/discussion_topics$")).unwrap(),
                ret_type: "[Discussion]",
                template: |c, o| Ok(format!("{o}/api/v1/groups/{}/discussion_topics", &c[1])),
            },
            ApiRouteRule {
                re: Regex::new(&format!(r"^/courses/({id})/discussion_topics/({id})$")).unwrap(),
                ret_type: "Discussion",
                template: |c, o| Ok(format!("{o}/api/v1/courses/{}/discussion_topics/{}", &c[1], &c[2])),
            },
            ApiRouteRule {
                re: Regex::new(&format!(r"^/groups/({id})/discussion_topics/({id})$")).unwrap(),
                ret_type: "Discussion",
                template: |c, o| Ok(format!("{o}/api/v1/groups/{}/discussion_topics/{}", &c[1], &c[2])),
            },
            ApiRouteRule {
                re: Regex::new(&format!(r"^/courses/({id})/(?:wiki|pages)$")).unwrap(),
                ret_type: "[Page]",
                template: |c, o| Ok(format!("{o}/api/v1/courses/{}/pages", &c[1])),
            },
            ApiRouteRule {
                re: Regex::new(&format!(r"^/groups/({id})/(?:wiki|pages)$")).unwrap(),
                ret_type: "[Page]",
                template: |c, o| Ok(format!("{o}/api/v1/groups/{}/pages", &c[1])),
            },
            ApiRouteRule {
                re: Regex::new(&format!(r"^/courses/({id})/(?:wiki|pages)/([^/?]+)(?:\?[^/]+)?")).unwrap(),
                ret_type: "Page",
                template: |c, o| Ok(format!("{o}/api/v1/courses/{}/pages/{}", &c[1], page_slug(c)?)),
            },
            ApiRouteRule {
                re: Regex::new(&format!(r"^/groups/({id})/(?:wiki|pages)/([^/?]+)(?:\?[^/]+)?")).unwrap(),
                ret_type: "Page",
                template: |c, o| Ok(format!("{o}/api/v1/groups/{}/pages/{}", &c[1], page_slug(c)?)),
            },
            ApiRouteRule {
                re: Regex::new(&format!(r"^/courses/({id})/assignments$")).unwrap(),
                ret_type: "[Assignment]",
                template: |c, o| Ok(format!("{o}/api/v1/courses/{}/assignments", &c[1])),
            },
            ApiRouteRule {
                re: Regex::new(&format!(r"^/courses/({id})/assignments/({id})$")).unwrap(),
                ret_type: "Assignment",
                template: |c, o| Ok(format!("{o}/api/v1/courses/{}/assignments/{}", &c[1], &c[2])),
            },
            ApiRouteRule {
                re: Regex::new(&format!(r"^/courses/({id})/files$")).unwrap(),
                ret_type: "Folder",
                template: |c, o| Ok(format!("{o}/api/v1/courses/{}/folders/root", &c[1])),
            },
            ApiRouteRule {
                re: Regex::new(&format!(r"^/groups/({id})/files$")).unwrap(),
                ret_type: "Folder",
                template: |c, o| Ok(format!("{o}/api/v1/groups/{}/folders/root", &c[1])),
            },
            ApiRouteRule {
                re: Regex::new(&format!(r"^/users/({id})/files$")).unwrap(),
                ret_type: "Folder",
                template: |c, o| Ok(format!("{o}/api/v1/users/{}/folders/root", &c[1])),
            },
            ApiRouteRule {
                re: Regex::new(&format!(r"^/courses/({id})/files/({id})")).unwrap(),
                ret_type: "File",
                template: |c, o| Ok(format!("{o}/api/v1/courses/{}/files/{}", &c[1], &c[2])),
            },
            ApiRouteRule {
                re: Regex::new(&format!(r"^/groups/({id})/files/({id})")).unwrap(),
                ret_type: "File",
                template: |c, o| Ok(format!("{o}/api/v1/groups/{}/files/{}", &c[1], &c[2])),
            },
            ApiRouteRule {
                re: Regex::new(&format!(r"^/users/({id})/files/({id})")).unwrap(),
                ret_type: "File",
                template: |c, o| Ok(format!("{o}/api/v1/users/{}/files/{}", &c[1], &c[2])),
            },
            ApiRouteRule {
                re: Regex::new(&format!(r"^/files/({id})")).unwrap(),
                ret_type: "File",
                template: |c, o| Ok(format!("{o}/api/v1/files/{}", &c[1])),
            },
            ApiRouteRule {
                re: Regex::new(&format!(r"^/courses/({id})/quizzes$")).unwrap(),
                ret_type: "[Quiz]",
                template: |c, o| Ok(format!("{o}/api/v1/courses/{}/quizzes", &c[1])),
            },
            ApiRouteRule {
                re: Regex::new(&format!(r"^/courses/({id})/quizzes/({id})$")).unwrap(),
                ret_type: "Quiz",
                template: |c, o| Ok(format!("{o}/api/v1/courses/{}/quizzes/{}", &c[1], &c[2])),
            },
            ApiRouteRule {
                re: Regex::new(&format!(r"^/courses/({id})/modules$")).unwrap(),
                ret_type: "[Module]",
                template: |c, o| Ok(format!("{o}/api/v1/courses/{}/modules", &c[1])),
            },
            ApiRouteRule {
                re: Regex::new(&format!(r"^/courses/({id})/modules/({id})$")).unwrap(),
                ret_type: "Module",
                template: |c, o| Ok(format!("{o}/api/v1/courses/{}/modules/{}", &c[1], &c[2])),
            },
            ApiRouteRule {
                re: Regex::new(&format!(r"^/courses/({id})/external_tools/retrieve\?url=(.*)$")).unwrap(),
                ret_type: "SessionlessLaunchUrl",
                template: |c, o| {
                    let url = percent_decode(&c[2]);
                    Ok(format!(
                        "{o}/api/v1/courses/{}/external_tools/sessionless_launch?url={}",
                        &c[1],
                        cgi_escape_bytes(&url)
                    ))
                },
            },
        ]
    })
}

/// The `url_or_id` a page route helper gets, escaped as a path segment.
/// (`api_endpoint_info` only unescapes `args[:url]`, which pages don't have.)
fn page_slug(c: &regex::Captures<'_>) -> Result<String, Unsupported> {
    Ok(escape_segment(&c[2]))
}

/// `URI::DEFAULT_PARSER.unescape`: `%XX` to bytes, which must be UTF-8 here.
fn percent_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() && s.is_char_boundary(i + 3) {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// `ActionDispatch::Journey::Router::Utils.escape_segment`.
fn escape_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `CGI.escape`, as `Hash#to_query` writes a query value.
fn cgi_escape(s: &str) -> String {
    cgi_escape_bytes(s.as_bytes())
}

// CGI.unescape may return arbitrary bytes. CGI.escape re-encodes each byte.
fn cgi_escape_bytes(s: &[u8]) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s {
        if b.is_ascii_alphanumeric() || b"_.-~".contains(&b) {
            out.push(b as char);
        } else if b == b' ' {
            out.push('+');
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn api_endpoint_info(url: &str, origin: &str) -> Result<Option<(String, &'static str)>, Unsupported> {
    for rule in api_route_rules() {
        if let Some(caps) = rule.re.captures(url) {
            let ep = (rule.template)(&caps, origin)?;
            return Ok(Some((ep, rule.ret_type)));
        }
    }
    Ok(None)
}


/// `Api::Html::Link::FILE_LINK_REGEX`.
fn file_link_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"/files/(\d+)/?(?:download|preview|\?wrap=1)").unwrap())
}

/// `Api::Html::Content#might_need_modification?`.
pub fn incoming_needs_modification(html: &str, host: Option<&str>) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r#"verifier=|['"]/files|instructure_inline_media_comment"#).unwrap());
    re.is_match(html) || host.is_some_and(|h| html.contains(h))
}

/// `Api::Html::Content#validate_is_parsable!`: the fragment parse alone.
pub fn validate_parsable(html: &str) -> Result<(), Unsupported> {
    Frag::parse(html).map(drop)
}

/// Attachment ids `Api::Html::Link` looks up for the `href`/`src` links in `html`.
pub fn incoming_attachment_ids(html: &str) -> Result<Vec<i64>, Unsupported> {
    let frag = Frag::parse(html)?;
    let mut ids = Vec::new();
    for node in &frag.nodes {
        if let FKind::Element { attrs, .. } = &node.kind {
            for attr in ["href", "src"] {
                if let Some(link) = get_attr(attrs, attr) {
                    if let Some(c) = file_link_regex().captures(link) {
                        let Ok(id) = c[1].parse::<i64>() else { continue };
                        if !ids.contains(&id) {
                            ids.push(id);
                        }
                    }
                }
            }
        }
    }
    Ok(ids)
}

/// Media comment ids on `a.instructure_inline_media_comment` nodes that lack
/// an `audio_comment`/`video_comment` class (so `MediaTag#as_anchor_node` looks up
/// `MediaObject.active.by_media_id(media_id)` for its `media_type`).
pub fn incoming_media_comment_ids(html: &str) -> Result<Vec<String>, Unsupported> {
    if !html.contains("instructure_inline_media_comment") {
        return Ok(Vec::new());
    }
    let frag = Frag::parse(html)?;
    let mut ids = Vec::new();
    for node in &frag.nodes {
        let FKind::Element { name, attrs, .. } = &node.kind else {
            continue;
        };
        if name == "a" && has_class(attrs, "instructure_inline_media_comment") {
            let class = get_attr(attrs, "class").unwrap_or("");
            if has_av_comment_class(class) {
                continue;
            }
            if let Some(mid) = anchor_media_id(get_attr(attrs, "id")) {
                if !ids.contains(&mid) {
                    ids.push(mid);
                }
            }
        }
    }
    Ok(ids)
}

/// `MediaTag#media_id` for an anchor: its `id` with the first
/// `/^media_comment_/` match (at a line start) removed, if that leaves
/// something present.
fn anchor_media_id(id: Option<&str>) -> Option<String> {
    const PREFIX: &str = "media_comment_";
    let id = id?;
    let at = std::iter::once(0)
        .chain(id.match_indices('\n').map(|(i, _)| i + 1))
        .find(|&i| id[i..].starts_with(PREFIX))?;
    let out = format!("{}{}", &id[..at], &id[at + PREFIX.len()..]);
    (!crate::ruby_blank(&out)).then_some(out)
}

fn has_av_comment_class(class: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\b(?:audio|video)_comment\b").unwrap())
        .is_match(class)
}

/// `Api::Html::Content.process_incoming(html, host:, port:)`.
/// `attachments` maps the ids from [`incoming_attachment_ids`] that exist to
/// their `(context_type, context_id)`.
pub fn process_incoming(
    html: &str,
    host: Option<&str>,
    port: u16,
    attachments: &HashMap<i64, (String, i64)>,
) -> Result<String, Unsupported> {
    process_incoming_with_media(html, host, port, attachments, &HashMap::new())
}

/// Like [`process_incoming`], with `media_types` mapping `media_id` -> `media_type`
/// from `MediaObject.active.by_media_id` for `Api::Html::MediaTag#as_anchor_node`.
pub fn process_incoming_with_media(
    html: &str,
    host: Option<&str>,
    port: u16,
    attachments: &HashMap<i64, (String, i64)>,
    media_types: &HashMap<String, String>,
) -> Result<String, Unsupported> {
    if html.is_empty() || !incoming_needs_modification(html, host) {
        return Ok(html.to_string());
    }
    let mut frag = Frag::parse(html)?;
    // 1. `scrub_links!` on every element.
    for node in &mut frag.nodes {
        let FKind::Element { attrs, .. } = &mut node.kind else {
            continue;
        };
        for attr in ["href", "src"] {
            let Some(link) = get_attr(attrs, attr).map(str::to_string) else {
                continue;
            };
            let fixed = corrected_link(&link, host, port, attachments)?;
            set_attr(attrs, attr, fixed);
        }
    }
    // 2. `MediaTag#as_anchor_node` on `audio|video|a.instructure_inline_media_comment`.
    for node in &mut frag.nodes {
        let is_media = match &node.kind {
            FKind::Element { name, attrs, .. } => {
                matches!(name.as_str(), "a" | "audio" | "video")
                    && has_class(attrs, "instructure_inline_media_comment")
            }
            _ => false,
        };
        if !is_media {
            continue;
        }
        let FKind::Element { name, attrs, .. } = &mut node.kind else {
            continue;
        };
        if name == "a" {
            let Some(mid) = anchor_media_id(get_attr(attrs, "id")) else {
                continue;
            };
            let class = get_attr(attrs, "class").unwrap_or("").to_string();
            if !has_av_comment_class(&class) {
                if let Some(mt) = media_types.get(&mid) {
                    set_attr(attrs, "class", format!("{class} {mt}_comment"));
                }
            }
            set_attr(attrs, "href", format!("/media_objects/{mid}"));
            node.children.clear();
        } else {
            let Some(mid) = get_attr(attrs, "data-media_comment_id")
                .filter(|s| !crate::ruby_blank(s))
                .map(str::to_string)
            else {
                continue;
            };
            let orig_tag = name.clone();
            *name = "a".to_string();
            *attrs = vec![
                ("class".into(), format!("instructure_inline_media_comment {orig_tag}_comment")),
                ("id".into(), format!("media_comment_{mid}")),
                ("href".into(), format!("/media_objects/{mid}")),
            ];
            node.children.clear();
        }
    }
    Ok(frag.to_html())
}

/// `Api::Html::Link#to_corrected_s`.
fn corrected_link(
    link: &str,
    host: Option<&str>,
    port: u16,
    attachments: &HashMap<i64, (String, i64)>,
) -> Result<String, Unsupported> {
    let local = strip_host(link, host, port)?;
    let Some(caps) = file_link_regex().captures(link) else {
        return Ok(local);
    };
    let att = caps[1].parse::<i64>().ok().and_then(|id| attachments.get(&id));
    if att.is_some_and(|(t, _)| t == "User") {
        return Ok(local);
    }
    let scoped = match att {
        Some((t, id)) if local.starts_with("/files") && matches!(t.as_str(), "Course" | "Group" | "Account") => {
            format!("/{}s/{id}{local}", t.to_ascii_lowercase())
        }
        _ => local,
    };
    static ASSESSMENT: OnceLock<Regex> = OnceLock::new();
    let aq = ASSESSMENT.get_or_init(|| Regex::new(r"/assessment_questions/\d+/files/\d+").unwrap());
    if scoped.contains("verifier=") && !aq.is_match(&scoped) {
        static VERIFIER: OnceLock<Regex> = OnceLock::new();
        let v = VERIFIER.get_or_init(|| Regex::new(r"(\?)verifier=[^&]*&?|&verifier=[^&]*").unwrap());
        return Ok(v.replace_all(&scoped, "$1").into_owned());
    }
    Ok(scoped)
}

/// `Api::Html::Link.strip_host`: a link to this host becomes its request URI.
fn strip_host(link: &str, host: Option<&str>, port: u16) -> Result<String, Unsupported> {
    let Some(host) = host else {
        return Ok(link.to_string());
    };
    let lower = link.to_ascii_lowercase();
    let (scheme_port, rest, generic) = if lower.starts_with("http://") {
        (80, &link[7..], false)
    } else if lower.starts_with("https://") {
        (443, &link[8..], false)
    } else if let Some(rest) = link.strip_prefix("//") {
        (port, rest, true)
    } else if let Some((scheme, rest)) = link.split_once("://") {
        let default = match scheme.to_ascii_lowercase().as_str() {
            "ftp" => 21,
            "ldap" => 389,
            "ldaps" => 636,
            "ws" => 80,
            "wss" => 443,
            _ => port,
        };
        (default, rest, true)
    } else {
        return Ok(link.to_string());
    };
    let (authority, path_etc) = match rest.find(['/', '?', '#']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    // Plain characters only: Ruby's `URI.parse` raises `URI::InvalidURIError` on
    // whitespace/non-ASCII/control chars and `strip_host` rescues and returns `link`.
    if link.bytes().any(|b| b <= 0x20 || b >= 0x7f || matches!(b, b'<' | b'>' | b'"' | b'{' | b'}' | b'|' | b'\\' | b'^' | b'`')) {
        return Ok(link.to_string());
    }
    let plain = |s: &str| {
        s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~/?#=&%:;,+!*()@$'[]".contains(&b))
    };
    if !plain(path_etc) || !plain(authority) {
        return Ok(link.to_string());
    }
    let authority = authority.rsplit('@').next().unwrap_or_default();
    let (h, p) = match authority.rsplit_once(':') {
        Some((h, p)) if !p.is_empty() => match p.parse::<u16>() {
            Ok(p) => (h, p),
            Err(_) => return Ok(link.to_string()),
        },
        Some((h, _)) => (h, scheme_port),
        None => (authority, scheme_port),
    };
    // `URI#host` keeps the link's case, so only an exact match strips.
    if h != host || p != port {
        return Ok(link.to_string());
    }
    if generic {
        // A matching URI::Generic has no request_uri. Link.strip_host
        // rescues URI::Error only, so this NoMethodError escapes.
        return Err(Unsupported("undefined method 'request_uri' for an instance of URI::Generic"));
    }
    // `"#{uri.request_uri}#{fragment}"`: request_uri is path (or "/") plus "?query".
    let (before_frag, frag) = match path_etc.split_once('#') {
        Some((a, f)) => (a, Some(f)),
        None => (path_etc, None),
    };
    let (path, query) = match before_frag.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (before_frag, None),
    };
    let mut out = if path.is_empty() { "/".to_string() } else { path.to_string() };
    if let Some(q) = query {
        out.push('?');
        out.push_str(q);
    }
    if let Some(f) = frag {
        out.push('#');
        out.push_str(f);
    }
    Ok(out)
}


/// `Api::Html::Content.collect_attachment_ids` up to `canvas_url?`: each
/// `href`/`src` with a `/files/:id` or `/media_attachments_iframe/:id` link,
/// with the link's host (`None` for a relative link).
pub fn associable_links(html: &str) -> Result<Vec<(Option<String>, i64)>, Unsupported> {
    associable_links_with_ids(html, |id| id.parse().ok())
}

pub fn associable_links_with_ids(
    html: &str,
    integral_id: fn(&str) -> Option<i64>,
) -> Result<Vec<(Option<String>, i64)>, Unsupported> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"/(?:files|media_attachments_iframe)/([0-9~]+)").unwrap());
    if !re.is_match(html) {
        return Ok(Vec::new());
    }
    let frag = Frag::parse(html)?;
    let mut out: Vec<(Option<String>, i64)> = Vec::new();
    for node in &frag.nodes {
        let FKind::Element { attrs, .. } = &node.kind else {
            continue;
        };
        for attr in ["href", "src"] {
            let Some(link) = get_attr(attrs, attr) else {
                continue;
            };
            let Some(c) = re.captures(link) else {
                continue;
            };
            let Some(id) = integral_id(&c[1]) else { continue };
            let host = if let Some(rest) = link.split_once("://").map(|(_, r)| r).or_else(|| link.strip_prefix("//")) {
                Some(rest.split(['/', '?', '#']).next().unwrap_or("").to_string())
            } else {
                None
            };
            if !out.iter().any(|(_, i)| *i == id) {
                out.push((host, id));
            }
        }
    }
    Ok(out)
}

fn ruby_to_i(s: &str) -> i64 {
    let trimmed = s.trim_start();
    let mut chars = trimmed.chars().peekable();
    let mut num = String::new();
    if let Some(&sign) = chars.peek()
        && (sign == '+' || sign == '-')
    {
        num.push(sign);
        chars.next();
    }
    for ch in chars {
        if ch.is_ascii_digit() {
            num.push(ch);
        } else {
            break;
        }
    }
    num.parse::<i64>().unwrap_or(0)
}

/// Infallible HTML fragment parse for `DiscussionEntryType#message` mention
/// rewriting (`Nokogiri::HTML::DocumentFragment.parse`).
fn parse_fragment_lenient(html: &str) -> Frag {
    let context_name = QualName::new(None, Namespace::from(HTML_NS), LocalName::from("body"));
    let opts = html5ever::ParseOpts {
        tree_builder: html5ever::tree_builder::TreeBuilderOpts {
            scripting_enabled: false,
            ..Default::default()
        },
        ..Default::default()
    };
    let rc = parse_fragment(RcDom::default(), opts, context_name, vec![], false).one(html);
    let mut frag = Frag {
        nodes: vec![FNode {
            kind: FKind::Element {
                name: "body".into(),
                attrs: vec![],
                html: true,
            },
            children: vec![],
        }],
        root: 0,
    };
    let Some(html_el) = rc
        .document
        .children
        .borrow()
        .iter()
        .find(|c| matches!(&c.data, NodeData::Element { name, .. } if &*name.local == "html"))
        .cloned()
    else {
        return frag;
    };
    let mut stack = vec![(html_el, 0usize, 0usize)];
    while let Some((handle, id, depth)) = stack.pop() {
        if depth > MAX_DEPTH {
            continue;
        }
        let kids = match &handle.data {
            NodeData::Element { template_contents, .. } => match &*template_contents.borrow() {
                Some(contents) => contents.children.borrow().clone(),
                None => handle.children.borrow().clone(),
            },
            _ => handle.children.borrow().clone(),
        };
        for kid in kids {
            let kind = match &kid.data {
                NodeData::Element { name, attrs, .. } => {
                    let is_html = matches!(&*name.ns, "" | HTML_NS);
                    let pairs = attrs
                        .borrow()
                        .iter()
                        .map(|a| {
                            let prefix = match &*a.name.ns {
                                "" => "",
                                "http://www.w3.org/1999/xlink" => "xlink:",
                                "http://www.w3.org/XML/1998/namespace" => "xml:",
                                "http://www.w3.org/2000/xmlns/" if &*a.name.local != "xmlns" => "xmlns:",
                                _ => "",
                            };
                            (format!("{prefix}{}", a.name.local), a.value.to_string())
                        })
                        .collect();
                    FKind::Element {
                        name: name.local.to_string(),
                        attrs: pairs,
                        html: is_html,
                    }
                }
                NodeData::Text { contents } => FKind::Text(contents.borrow().to_string()),
                NodeData::Comment { contents } => FKind::Comment(contents.to_string()),
                _ => continue,
            };
            let kid_id = frag.nodes.len();
            frag.nodes.push(FNode { kind, children: vec![] });
            frag.nodes[id].children.push(kid_id);
            stack.push((kid, kid_id, depth + 1));
        }
    }
    frag
}

/// `doc.css("span[data-mention]").pluck("data-mention").map(&:to_i)`.
pub fn extract_discussion_mention_ids(html: &str) -> Vec<i64> {
    let frag = parse_fragment_lenient(html);
    let mut ids = Vec::new();
    for node in &frag.nodes {
        if let FKind::Element { name, attrs, .. } = &node.kind
            && name == "span"
            && let Some((_, val)) = attrs.iter().find(|(k, _)| k == "data-mention")
        {
            ids.push(ruby_to_i(val));
        }
    }
    ids
}

/// `DiscussionEntryType#message`: for each `span[data-mention]`, find the
/// user by `span["data-mention"].to_i`, and if present replace the first
/// direct text child starting with `@` with `@<user.name>`, then serialize
/// with `doc.to_html`.
pub fn rewrite_discussion_mentions<'a, F>(html: &str, mut lookup: F) -> String
where
    F: FnMut(i64) -> Option<&'a str>,
{
    let mut frag = parse_fragment_lenient(html);
    let mut updates: Vec<(usize, String)> = Vec::new();
    for node in &frag.nodes {
        if let FKind::Element { name, attrs, .. } = &node.kind
            && name == "span"
            && let Some((_, val)) = attrs.iter().find(|(k, _)| k == "data-mention")
        {
            let uid = ruby_to_i(val);
            if let Some(user_name) = lookup(uid) {
                for &child_id in &node.children {
                    if let FKind::Text(ref t) = frag.nodes[child_id].kind
                        && t.starts_with('@')
                    {
                        updates.push((child_id, format!("@{user_name}")));
                        break;
                    }
                }
            }
        }
    }
    for (child_id, new_text) in updates {
        frag.nodes[child_id].kind = FKind::Text(new_text);
    }
    frag.to_html()
}

/// QuizzesHelper#multiple_dropdowns_question. Read select names in document
/// order. Taking a quiz uses the name, while graded answers use the index.
pub fn quiz_dropdowns(
    html: &str,
    editable: bool,
    mut answer: impl FnMut(&str) -> String,
) -> String {
    let mut frag = parse_fragment_lenient(html);
    let mut stack = vec![frag.root];
    while let Some(id) = stack.pop() {
        stack.extend(frag.nodes[id].children.iter().rev().copied());
        let FKind::Element { attrs, .. } = &mut frag.nodes[id].kind else { continue };
        if !has_class(attrs, "question_input") {
            continue;
        }
        let value = answer(get_attr(attrs, "name").unwrap_or_default());
        set_attr(attrs, "aria-label", "Multiple dropdowns, read surrounding text".into());
        let mut options = frag.nodes[id].children.clone();
        options.reverse();
        while let Some(opt) = options.pop() {
            options.extend(frag.nodes[opt].children.iter().rev().copied());
            let FKind::Element { name, attrs, .. } = &mut frag.nodes[opt].kind else { continue };
            if name != "option" || get_attr(attrs, "value") != Some(value.as_str()) {
                continue;
            }
            if editable {
                set_attr(attrs, "selected", "selected".into());
            } else {
                frag.nodes[id].kind = FKind::Element { name: "span".into(), attrs: vec![], html: true };
                frag.nodes[id].children = frag.nodes[opt].children.clone();
            }
            break;
        }
    }
    frag.to_html()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropdown_values_are_data_and_results_keep_option_entities() {
        let html = r#"<select class="question_input" name="first"><option value=""></option><option value="a'b">A &amp; B</option></select>"#;
        let taken = quiz_dropdowns(html, true, |name| {
            assert_eq!(name, "first");
            "a'b".into()
        });
        assert!(taken.contains(r#"value="a'b" selected="selected""#));
        assert!(taken.contains(r#"aria-label="Multiple dropdowns, read surrounding text""#));
        assert_eq!(quiz_dropdowns(html, false, |_| "a'b".into()), "<span>A &amp; B</span>");
        assert_eq!(quiz_dropdowns(html, false, |_| String::new()), "<span></span>");
    }

    #[test]
    fn attribute_values_match_nokogiri_search() {
        // `Nokogiri::HTML.fragment(clean).search("[data-mention]").pluck("data-mention")` in Rails
        let cases: &[(&str, &[&str])] = &[
            ("<p>data-mention=\"7\" text <span data-mention=\"8\">@x</span><span data-mention=\" 9x\">@y</span></p>", &["8", " 9x"]),
            ("<p title=\"data-mention=&quot;4&quot;\">t</p><div data-mention=\"6\"><span data-mention=\"6\">x</span></div>", &["6", "6"]),
            ("<math><mi data-mention=\"11\">x</mi></math><table><tbody><tr><td data-mention=\"12\">c</td></tr></tbody></table>", &["11", "12"]),
            ("<span data-mention=\"13\">dup</span><b>&lt;span data-mention=\"15\"&gt;</b>", &["13"]),
        ];
        for (html, want) in cases {
            assert_eq!(attribute_values(html, "data-mention").unwrap(), *want, "{html}");
        }
    }

    #[test]
    fn course_links_drop_their_trailing_slash() {
        // `UserContent::HtmlRewriter#translate_content` in Rails, course 16278
        let inp = "<a href=\"/courses/16278/\">x</a> /courses/7/ /courses/7/pages/ /courses/16278/assignments/ http://h/courses/9/?a=1 /courses/12/files/ a > b";
        let (s1, m) = prepare_api_user_content(inp, "courses", 16278).unwrap();
        assert!(m.is_empty());
        assert_eq!(
            substitute_file_urls_html(&s1, "courses", 16278, &HashMap::new()).unwrap(),
            "<a href=\"/courses/16278\">x</a> /courses/7 /courses/7/pages /courses/16278/assignments http://h/courses/9/?a=1 /courses/12/files a &gt; b"
        );
    }

    #[test]
    fn matches_rails_probes() {
        let origin = "http://www.example.com";

        // 1. youtube iframe with boolean attr
        let inp = "<iframe\n width=\"560\"\n height=\"315\"\n src=\"https://www.youtube.com/embed/dQw4w9WgXcQ\"\n frameborder=\"0\"\n allowfullscreen></iframe>";
        let (s1, m) = prepare_api_user_content(inp, "courses", 42).unwrap();
        assert!(m.is_empty());
        let out = finish_api_user_content(&s1, "courses", 42, origin, &HashMap::new()).unwrap();
        assert_eq!(
            out,
            "<iframe width=\"560\" height=\"315\" src=\"https://www.youtube.com/embed/dQw4w9WgXcQ\" frameborder=\"0\" allowfullscreen=\"\" loading=\"lazy\"></iframe>"
        );

        // 2. malformed youtube iframe (matches Nokogiri::HTML5.fragment)
        let inp2 = "<iframe src=\"https://www.youtube.com/embed/example_video_id\"</iframe>";
        let (s1, m) = prepare_api_user_content(inp2, "courses", 42).unwrap();
        assert!(m.is_empty());
        let out2 = finish_api_user_content(&s1, "courses", 42, origin, &HashMap::new()).unwrap();
        assert_eq!(
            out2,
            "<iframe src=\"https://www.youtube.com/embed/example_video_id\" <=\"\" iframe=\"\" loading=\"lazy\"></iframe>"
        );

        // 3. p > table auto-close + /files link
        let inp3 = "<p><table style=\"width: 100%;\" border=\"1\"><tbody><tr><td>cell 1</td></tr></tbody></table></p><p><a class=\"instructure_file_link\" href=\"/files/10/download\" target=\"_blank\">a.html</a></p>";
        let (s1, m) = prepare_api_user_content(inp3, "courses", 42).unwrap();
        assert!(m.is_empty());
        let out3 = finish_api_user_content(&s1, "courses", 42, origin, &HashMap::new()).unwrap();
        assert_eq!(
            out3,
            "<p></p><table style=\"width: 100%;\" border=\"1\"><tbody><tr><td>cell 1</td></tr></tbody></table><p></p><p><a class=\"instructure_file_link\" href=\"http://www.example.com/files/10/download\" target=\"_blank\" data-api-endpoint=\"http://www.example.com/api/v1/files/10\" data-api-returntype=\"File\">a.html</a></p>"
        );

        // 4. img file gets loading="lazy" before data-api-*
        let inp4 = "<p><img src=\"/courses/42/files/12\"></p>";
        let (s1, m) = prepare_api_user_content(inp4, "courses", 42).unwrap();
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].obj_id, 12);
        let out4 = finish_api_user_content(&s1, "courses", 42, origin, &HashMap::new()).unwrap();
        assert_eq!(
            out4,
            "<p><img src=\"http://www.example.com/courses/42/files/12\" loading=\"lazy\" data-api-endpoint=\"http://www.example.com/api/v1/courses/42/files/12\" data-api-returntype=\"File\"></p>"
        );
    }

    #[test]
    fn media_comment_rewrite_matches_rails() {
        let origin = "http://www.example.com";
        let inp = r#"<p><a href="/media_objects/qwerty" class="instructure_inline_media_comment video_comment" id="media_comment_qwerty"><img></a></p>"#;
        let (s1, fm, mr) = prepare_api_user_content_with_media(inp, "courses", 7).unwrap();
        assert!(fm.is_empty());
        assert_eq!(mr.len(), 1);
        assert_eq!(mr[0].media_id, "qwerty");
        assert_eq!(mr[0].media_type, "video");
        let out = finish_api_user_content_with_media(&s1, "courses", 7, "courses", 7, origin, &HashMap::new()).unwrap();
        assert_eq!(
            out,
            r#"<p><video preload="none" class="instructure_inline_media_comment" data-media_comment_id="qwerty" data-media_comment_type="video" controls="controls" poster="http://www.example.com/media_objects/qwerty/thumbnail?height=448&amp;type=3&amp;width=550" src="http://www.example.com/courses/7/media_download?entryId=qwerty&amp;media_type=video&amp;redirect=1" data-alt=""><img></video></p>"#
        );

        let inp_audio = r#"<a href="/media_objects/abcde" class="instructure_inline_media_comment audio_comment" id="media_comment_abcde" data-alt="clip"><img></a>"#;
        let (s1, _, mr) = prepare_api_user_content_with_media(inp_audio, "courses", 7).unwrap();
        assert_eq!(mr[0].media_type, "audio");
        let out_a = finish_api_user_content_with_media(&s1, "courses", 7, "courses", 7, origin, &HashMap::new()).unwrap();
        assert_eq!(
            out_a,
            r#"<audio preload="none" class="instructure_inline_media_comment" data-media_comment_id="abcde" data-media_comment_type="audio" controls="controls" src="http://www.example.com/courses/7/media_download?entryId=abcde&amp;media_type=audio&amp;redirect=1" data-alt="clip"><img></audio>"#
        );
    }
}

#[cfg(test)]
mod endpoint_tests {
    use super::*;

    #[test]
    fn object_and_page_slugs_match_rails() {
        let origin = "http://www.example.com";
        // `data-uc_snippet` Rails wrote for this object (gate 1 fixture).
        let html = r#"<object width="100%"><embed src="/courses/1/files/2/download"><object data="/files/3">x</object></object>"#;
        assert_eq!(
            base64_encode(html.as_bytes()),
            "PG9iamVjdCB3aWR0aD0iMTAwJSI+PGVtYmVkIHNyYz0iL2NvdXJzZXMvMS9maWxlcy8yL2Rvd25sb2FkIj48b2JqZWN0IGRhdGE9Ii9maWxlcy8zIj54PC9vYmplY3Q+PC9vYmplY3Q+"
        );
        assert_eq!(css_size(Some("100%")).unwrap().as_deref(), Some("100%"));
        assert_eq!(css_size(Some("100")).unwrap().as_deref(), Some("110px"));
        assert_eq!(css_size(Some("0px")).unwrap(), None);
        assert_eq!(css_size(Some("12em")).unwrap().as_deref(), Some("12"));
        let (s1, _) = prepare_api_user_content("<a href='/courses/1/pages/a%20b?titleize=0'>x</a>", "courses", 1).unwrap();
        let out = finish_api_user_content(&s1, "courses", 1, origin, &HashMap::new()).unwrap();
        assert!(out.contains(r#"data-api-endpoint="http://www.example.com/api/v1/courses/1/pages/a%2520b""#), "{out}");
    }

    #[test]
    fn select_media_tracks_and_incoming_media_match_rails() {
        let origin = "http://www.example.com";
        // MultipleDropdowns <select> passes through api_user_content.
        let sel = r#"<p><select name="question_1"><option value="">[ Select ]</option><option value="4390">y</option></select></p>"#;
        let (s1, m) = prepare_api_user_content(sel, "courses", 5).unwrap();
        assert!(m.is_empty());
        assert_eq!(finish_api_user_content(&s1, "courses", 5, origin, &HashMap::new()).unwrap(), sel);

        // Media tracks render as <track> children inside <video>.
        let mc = r#"<p><a href="/media_objects/qwerty" class="instructure_inline_media_comment video_comment" id="media_comment_qwerty"><img></a></p>"#;
        let (s1, _, _) = prepare_api_user_content_with_media(mc, "courses", 7).unwrap();
        let mut tracks = HashMap::new();
        tracks.insert(
            "qwerty".to_string(),
            vec![MediaTrackTag {
                kind: "subtitles".into(),
                locale: "en".into(),
                src: format!("{origin}/media_objects/99/media_tracks/12.json"),
                label: "English (United States)".into(),
            }],
        );
        let out = finish_api_user_content_with_tracks(
            &s1,
            "courses",
            7,
            Some(("courses", 7)),
            &tracks,
            origin,
            &HashMap::new(),
            false,
            None,
        )
        .unwrap();
        assert!(
            out.contains(r#"<track kind="subtitles" srclang="en" src="http://www.example.com/media_objects/99/media_tracks/12.json" label="English (United States)"></video>"#),
            "{out}"
        );

        // process_incoming rewrites media comments back to empty anchors and preserves invalid space URLs.
        let vid = r#"<p><video class="instructure_inline_media_comment" data-media_comment_id="abc" controls="controls"><track kind="subtitles"></video></p>"#;
        assert_eq!(
            process_incoming_with_media(vid, Some("localhost"), 3000, &HashMap::new(), &HashMap::new()).unwrap(),
            r#"<p><a class="instructure_inline_media_comment video_comment" id="media_comment_abc" href="/media_objects/abc"></a></p>"#
        );
        let anch = r#"<p><a href="/media_objects/abc" class="instructure_inline_media_comment video_comment" id="media_comment_abc"><span>watch</span></a></p>"#;
        assert_eq!(
            process_incoming_with_media(anch, Some("localhost"), 3000, &HashMap::new(), &HashMap::new()).unwrap(),
            r#"<p><a href="/media_objects/abc" class="instructure_inline_media_comment video_comment" id="media_comment_abc"></a></p>"#
        );
        let space = r#"<p><a href="http://localhost:3000/foo bar">space</a></p>"#;
        assert_eq!(
            process_incoming_with_media(space, Some("localhost"), 3000, &HashMap::new(), &HashMap::new()).unwrap(),
            space
        );
        let iframe = r#"<p><iframe src="http://localhost:3000/media_attachments_iframe/2428?type=video&amp;embedded=true" allowfullscreen="allowfullscreen"></iframe></p>"#;
        assert_eq!(
            process_incoming_with_media(iframe, Some("localhost"), 3000, &HashMap::new(), &HashMap::new()).unwrap(),
            r#"<p><iframe src="/media_attachments_iframe/2428?type=video&amp;embedded=true" allowfullscreen="allowfullscreen"></iframe></p>"#
        );

        // UserContent.escape removes hidden-readable spans after img.equation_image.
        let eq = r#"<p><img class="equation_image" alt="x+1" src="/equation_images/x"><span class="hidden-readable">old</span><span>keep</span></p>"#;
        assert_eq!(
            escape_user_content(eq, "localhost:3000", None, None).unwrap(),
            r#"<p><img class="equation_image" alt="x+1" src="/equation_images/x"><span>keep</span></p>"#
        );
    }

    #[test]
    fn discussion_mentions_extract_and_rewrite() {
        let html = r#"<p>Hi <span data-mention="42">@Old Name</span> and <span data-mention="99px">@Ghost</span> and <span data-mention="bad">@Zero</span></p>"#;
        assert_eq!(extract_discussion_mention_ids(html), vec![42, 99, 0]);
        let out = rewrite_discussion_mentions(html, |id| match id {
            42 => Some("Alice <Prof> & Co"),
            _ => None,
        });
        assert_eq!(
            out,
            r#"<p>Hi <span data-mention="42">@Alice &lt;Prof&gt; &amp; Co</span> and <span data-mention="99px">@Ghost</span> and <span data-mention="bad">@Zero</span></p>"#
        );
        // Non-at text child left intact; only first direct @-text child updated.
        let nested = r#"<span data-mention="7"><b>@Inner</b>@First</span>"#;
        let out2 = rewrite_discussion_mentions(nested, |id| (id == 7).then_some("Bob"));
        assert_eq!(out2, r#"<span data-mention="7"><b>@Inner</b>@Bob</span>"#);
    }
}

#[cfg(test)]
mod css_size_tests {
    use super::*;

    /// `UserContent.css_size` outputs from Rails (wave 24).
    #[test]
    fn css_size_matches_rails() {
        let cases: Vec<(&str, Result<Option<String>, Unsupported>)> = vec![
            ("1e3", Ok(Some("1000".to_string()))),
            ("1E3px", Ok(Some("1000".to_string()))),
            ("1e3%", Ok(Some("1000".to_string()))),
            ("1_000", Ok(Some("1000".to_string()))),
            ("1_000px", Ok(Some("1000".to_string()))),
            ("1__0", Ok(Some("1".to_string()))),
            ("2.5e-5", Ok(Some("2.5e-05".to_string()))),
            ("1e-7", Ok(Some("1.0e-07".to_string()))),
            ("1e20", Ok(Some("100000000000000000000".to_string()))),
            ("1e400", Err(crate::FLOAT_INFINITY)),
            ("1e400px", Err(crate::FLOAT_INFINITY)),
            ("-1e3", Ok(Some("-1000".to_string()))),
            ("0.00001", Ok(Some("1.0e-05".to_string()))),
            ("0.0001", Ok(Some("10.0001px".to_string()))),
            ("0.0001px", Ok(Some("0.0001px".to_string()))),
            ("12345678901234567", Ok(Some("12345678901234568".to_string()))),
            ("1.5e16", Ok(Some("15000000000000000".to_string()))),
            ("1.0e+16", Ok(Some("10000000000000000".to_string()))),
            ("1e", Ok(Some("1".to_string()))),
            ("1e+", Ok(Some("1".to_string()))),
            ("5e2px", Ok(Some("500".to_string()))),
            (" 10", Ok(Some("10".to_string()))),
            ("10 ", Ok(Some("10".to_string()))),
            ("1.e3", Ok(Some("1000".to_string()))),
            (".5", Ok(Some("0.5".to_string()))),
            ("+5", Ok(Some("5".to_string()))),
            ("1_0.5_5", Ok(Some("10.55".to_string()))),
            ("3e1_0", Ok(Some("30000000000".to_string()))),
            ("0x10", Ok(None)),
            ("1e-400", Ok(None)),
            ("100.0", Ok(Some("100".to_string()))),
            ("100.50px", Ok(Some("100.5".to_string()))),
            ("1.23456789012345678", Ok(Some("1.2345678901234567".to_string()))),
            ("-5px", Ok(Some("-5px".to_string()))),
            ("NaN", Ok(None)),
            ("Infinity", Ok(None)),
            ("1e15", Ok(Some("1000000000000000".to_string()))),
            ("1e16", Ok(Some("10000000000000000".to_string()))),
            ("9999999999999999", Ok(Some("10000000000000000".to_string()))),
        ];
        for (input, want) in cases {
            assert_eq!(css_size(Some(input)), want, "{input:?}");
        }
    }

    #[test]
    fn ritex_macros_arrays_and_delimiters_match_gem() {
        let cases: &[(&str, Option<&str>)] = &[
            (r"\text{if \alpha}", Some(r"<mtext>if \alpha</mtext>")),
            (r"\href{http://example.com}", Some(r#"<mrow xlink:type="simple" xlink:show="replace" xlink:href="http://example.com">http://example.com</mrow>"#)),
            (r"\toggle{x}", Some("<mrow><mi>x</mi></mrow>")),
            (r"\fghighlight{x}", Some("<mrow><mi>x</mi></mrow>")),
            (r"\tensor{x}", Some("<mrow><mi>x</mi></mrow>")),
            (r"\rlap{x}", Some("<mrow><mi>x</mi></mrow>")),
            (r"\text{for}\ -\infty", Some(r#"<mtext>for</mtext><mspace width="mediummathspace"/><mo lspace="verythinmathspace" rspace="0em">&minus;</mo><mn>&infin;</mn>"#)),
            (r"\left \frac{x}{y} \right|_{x=0}", Some("<msub><mrow><mfrac><mrow><mi>x</mi></mrow><mrow><mi>y</mi></mrow></mfrac><mo>|</mo></mrow><mrow><mi>x</mi><mo>=</mo><mn>0</mn></mrow></msub>")),
            (r"\left ( x \right + 3", Some("<mrow><mo>(</mo><mi>x</mi></mrow><mo>+</mo><mn>3</mn>")),
            (r"\left ( x \right", Some("<mrow><mo>(</mo><mi>x</mi></mrow>")),
            (r"\define{\goat}{\mathbb{GOAT}} \goat_3", Some("<msub><mrow><mi>&Gopf;&Oopf;&Aopf;&Topf;</mi></mrow><mn>3</mn></msub>")),
            (r"\define{\boat}[1]{#1-x} \boat{\boat{N}}", Some("<mrow><mrow><mi>N</mi><mo>&minus;</mo><mi>x</mi></mrow><mo>&minus;</mo><mi>x</mi></mrow>")),
            (r"\define{\float}[2]{\frac{\alpha-#1}{\beta-#2}} \float{\delta}{\gamma}", Some("<mrow><mfrac><mrow><mi>&alpha;</mi><mo>&minus;</mo><mi>&delta;</mi></mrow><mrow><mi>&beta;</mi><mo>&minus;</mo><mi>&gamma;</mi></mrow></mfrac></mrow>")),
            (r"\define{\exp}[1]{E_\theta\left[#1\right]} \exp{\hat{\theta}}", Some("<mrow><msub><mi>E</mi><mi>&theta;</mi></msub><mrow><mo>[</mo><mover><mrow><mi>&theta;</mi></mrow><mo>&Hat;</mo></mover><mo>]</mo></mrow></mrow>")),
            (r"\define{\tri}[3]{#1+#2+#3} \tri{a}{b}{c}", Some("<mrow><mi>a</mi><mo>+</mo><mi>b</mi><mo>+</mo><mi>c</mi></mrow>")),
            (r"\define   { \goat  }{3+4}", Some("")),
            (r"\array{ \arrayopts{\colalign{left center right}} a & b & c \\ 100000 & 100000 & 10000}", Some("<mrow><mtable columnalign='left center right'><mtr><mtd><mi>a</mi></mtd><mtd><mi>b</mi></mtd><mtd><mi>c</mi></mtd></mtr><mtr><mtd><mn>100000</mn></mtd><mtd><mn>100000</mn></mtd><mtd><mn>10000</mn></mtd></mtr></mtable></mrow>")),
            (r"\array{\arrayopts{\frame{solid}\padding{20}\equalrows{true}\equalcols{true}\rowlines{solid}\collines{solid}\align{top}} a}", Some("<mrow><mtable frame='solid'rowspacing='20' columnspacing='20'equalrows='true'equalcolumns='true'rowlines='solid'columnlines='solid'align='top'><mtr><mtd><mi>a</mi></mtd></mtr></mtable></mrow>")),
            (r"\array{\cellopts{\rowspan{2}} a & b \\ c}", Some("<mrow><mtable><mtr><mtd rowspan='2'><mi>a</mi></mtd><mtd><mi>b</mi></mtd></mtr><mtr><mtd><mi>c</mi></mtd></mtr></mtable></mrow>")),
            (r"\array{\rowspan{2} a & b \\ c}", Some("<mrow><mtable><mtr><mtd rowspan='2'><mi>a</mi></mtd><mtd><mi>b</mi></mtd></mtr><mtr><mtd><mi>c</mi></mtd></mtr></mtable></mrow>")),
            (r"\array{\cellopts{\colspan{2}} a \\ b & c}", Some("<mrow><mtable><mtr><mtd columnspan='2'><mi>a</mi></mtd></mtr><mtr><mtd><mi>b</mi></mtd><mtd><mi>c</mi></mtd></mtr></mtable></mrow>")),
            (r"\array{\colspan{2} a \\ b & c}", Some("<mrow><mtable><mtr><mtd columnspan='2'><mi>a</mi></mtd></mtr><mtr><mtd><mi>b</mi></mtd><mtd><mi>c</mi></mtd></mtr></mtable></mrow>")),
            (r"\array{\rowopts{\rowalign{top}} a & b \\ c & d}", None),
            (r"\scriptsize{x}", None),
            (r"\space{1}{2}{3}", None),
        ];
        for (input, want) in cases {
            assert_eq!(Equation::mathml(input).as_deref(), *want, "{input}");
        }
        // Verify Frag::parse handles multiple arrayopts without spaces and strips stale hidden-readable spans.
        let html = r#"<img class="equation_image" data-equation-content="\array{\arrayopts{\colalign{left center right}\frame{solid}\padding{20}} a &amp; b &amp; c \\ 100 &amp; 200 &amp; 300}"><span class="hidden-readable">old</span>"#;
        let out = quiz_equation_accessibility(html).unwrap();
        assert!(!out.contains(">old<"), "should strip prior hidden-readable: {out}");
        assert!(out.contains(r#"columnalign="left center right""#), "{out}");
        assert!(out.contains(r#"frame="solid""#), "{out}");
        assert!(out.contains(r#"rowspacing="20""#), "{out}");
        assert!(out.contains(r#"columnspacing="20""#), "{out}");
    }
}
