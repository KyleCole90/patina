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

const VOID_ELEMENTS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

const IGNORE_CLOSING_TAGS: &[&str] = &[
    "/p", "/div", "/pre", "/span", "/td", "/th", "/tr", "/table", "/thead", "/tfoot", "/caption",
    "/math", "/iframe", "/ul", "/ol", "/li", "/h1", "/h2", "/h3", "/h4", "/h5", "/h6",
    "/blockquote", "/b", "/i", "/em", "/strong", "/super", "/sub", "/strike", "/article",
    "/footer",
];

const FILES_LOCATIONS_PREFIXES: &[&str] = &["users", "assessment_questions", "groups", "folders"];

const MAX_ATTRIBUTES: usize = 400;
const MAX_DEPTH: usize = 1000;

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
    /// Numeric local attachment id.
    pub obj_id: i64,
    /// Trailing path + query (e.g. `"/download?wrap=1"`).
    pub rest: String,
}

enum FKind {
    Element {
        name: String,
        attrs: Vec<(String, String)>,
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
    fn parse(html: &str) -> Result<Frag, Unsupported> {
        let context_name = QualName::new(
            None,
            Namespace::from("http://www.w3.org/1999/xhtml"),
            LocalName::from("body"),
        );
        let rc = parse_fragment(RcDom::default(), Default::default(), context_name, vec![], false)
            .one(html);
        // `parse_fragment` wraps fragment nodes inside `document -> html`.
        let html_el = rc
            .document
            .children
            .borrow()
            .iter()
            .find(|c| matches!(&c.data, NodeData::Element { name, .. } if &*name.local == "html"))
            .cloned()
            .ok_or(Unsupported("fragment-no-html"))?;
        let mut frag = Frag {
            nodes: vec![FNode {
                kind: FKind::Element {
                    name: "body".into(),
                    attrs: vec![],
                },
                children: vec![],
            }],
            root: 0,
        };
        let mut stack = vec![(html_el, 0usize, 0usize)];
        while let Some((handle, id, depth)) = stack.pop() {
            if depth > MAX_DEPTH {
                return Err(Unsupported("fragment-too-deep"));
            }
            let kids = handle.children.borrow().clone();
            for kid in kids {
                if let Some(kid_id) = frag.push(&kid)? {
                    frag.nodes[id].children.push(kid_id);
                    stack.push((kid, kid_id, depth + 1));
                }
            }
        }
        Ok(frag)
    }

    fn push(&mut self, handle: &Handle) -> Result<Option<usize>, Unsupported> {
        let kind = match &handle.data {
            NodeData::Element { name, attrs, .. } => {
                if &*name.ns != "http://www.w3.org/1999/xhtml" {
                    return Err(Unsupported("fragment-foreign-ns"));
                }
                let attrs = attrs.borrow();
                if attrs.len() > MAX_ATTRIBUTES {
                    return Err(Unsupported("fragment-too-many-attrs"));
                }
                let mut pairs = Vec::with_capacity(attrs.len());
                for a in attrs.iter() {
                    pairs.push((a.name.local.to_string(), a.value.to_string()));
                }
                FKind::Element {
                    name: name.local.to_string(),
                    attrs: pairs,
                }
            }
            NodeData::Text { contents } => FKind::Text(contents.borrow().to_string()),
            NodeData::Comment { contents } => FKind::Comment(contents.to_string()),
            NodeData::Document | NodeData::Doctype { .. } | NodeData::ProcessingInstruction { .. } => {
                return Err(Unsupported("fragment-non-html-node"));
            }
        };
        let id = self.nodes.len();
        self.nodes.push(FNode {
            kind,
            children: vec![],
        });
        Ok(Some(id))
    }

    fn to_html(&self) -> String {
        let mut out = String::new();
        for &child in &self.nodes[self.root].children {
            self.write_node(child, &mut out);
        }
        out
    }

    fn write_node(&self, id: usize, out: &mut String) {
        match &self.nodes[id].kind {
            FKind::Comment(c) => {
                out.push_str("<!--");
                out.push_str(c);
                out.push_str("-->");
            }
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
            FKind::Element { name, attrs } => {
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
                if VOID_ELEMENTS.contains(&name.as_str()) {
                    return;
                }
                for &child in &self.nodes[id].children {
                    self.write_node(child, out);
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
    let pat = format!(
        r#"(https?://[\w-]+(?:\.[\w-]+)*(?::\d{{1,5}})?)?(?:/({ctx_table})/({ctx_id})|/(users|assessment_questions|groups|folders)/([^\s"<'?/]+))?/(\w+)(?:/([^\s"<'?/]*)([^\s"<']*))?"#
    );
    Regex::new(&pat).map_err(|_| Unsupported("toplevel-regex"))
}

/// Stage 1: parse HTML5 fragment, add `loading="lazy"` to matching `<img>`/`<iframe>`,
/// serialize, and collect all `files`/`media_attachments_iframe` URL matches.
pub fn prepare_api_user_content(
    html: &str,
    ctx_table: &str,
    ctx_id: i64,
) -> Result<(String, Vec<FileUrlMatch>), Unsupported> {
    if html.chars().all(char::is_whitespace) {
        return Ok((html.to_string(), Vec::new()));
    }
    let re = toplevel_regex(ctx_table, ctx_id)?;
    let mut frag = Frag::parse(html)?;

    // Check for unsupported constructs and add `loading="lazy"` (`add_lazy_loading`).
    for node in &mut frag.nodes {
        if let FKind::Element { name, attrs } = &mut node.kind {
            if matches!(name.as_str(), "object" | "embed" | "script" | "style" | "template") {
                return Err(Unsupported("api_user_content special element"));
            }
            if name == "a" && has_class(attrs, "instructure_inline_media_comment") {
                return Err(Unsupported("api_user_content media comment"));
            }
            if name == "img" && has_class(attrs, "equation_image") {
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
        if raw_obj_id.contains('~') {
            return Err(Unsupported("api_user_content shard id"));
        }
        let Ok(obj_id) = raw_obj_id.parse::<i64>() else {
            continue;
        };
        if obj_id <= 0 {
            continue;
        }
        let rest = cap.get(8).map(|m| m.as_str().to_string()).unwrap_or_default();
        matches.push(FileUrlMatch {
            raw_match: full.to_string(),
            host,
            context_type: ctype,
            context_id: cid,
            kind: kind.to_string(),
            obj_id,
            rest,
        });
    }

    Ok((stage1, matches))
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
    let re = toplevel_regex(ctx_table, ctx_id)?;
    let substituted = if replacements.is_empty() {
        stage1.to_string()
    } else {
        re.replace_all(stage1, |caps: &regex::Captures<'_>| {
            let full = caps.get(0).unwrap().as_str();
            if IGNORE_CLOSING_TAGS.contains(&full) {
                return full.to_string();
            }
            replacements
                .get(full)
                .cloned()
                .unwrap_or_else(|| full.to_string())
        })
        .into_owned()
    };

    let mut frag = Frag::parse(&substituted)?;
    for node in &mut frag.nodes {
        if let FKind::Element { name, attrs } = &mut node.kind {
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
                template: |c, o| {
                    if c.get(0).unwrap().as_str().contains("titleize=0") {
                        return Err(Unsupported("api_endpoint titleize=0"));
                    }
                    Ok(format!("{o}/api/v1/courses/{}/pages/{}", &c[1], &c[2]))
                },
            },
            ApiRouteRule {
                re: Regex::new(&format!(r"^/groups/({id})/(?:wiki|pages)/([^/?]+)(?:\?[^/]+)?")).unwrap(),
                ret_type: "Page",
                template: |c, o| {
                    if c.get(0).unwrap().as_str().contains("titleize=0") {
                        return Err(Unsupported("api_endpoint titleize=0"));
                    }
                    Ok(format!("{o}/api/v1/groups/{}/pages/{}", &c[1], &c[2]))
                },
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
        ]
    })
}

fn api_endpoint_info(url: &str, origin: &str) -> Result<Option<(String, &'static str)>, Unsupported> {
    if url.contains("/external_tools/retrieve?url=") {
        return Err(Unsupported("api_endpoint sessionless_launch"));
    }
    for rule in api_route_rules() {
        if let Some(caps) = rule.re.captures(url) {
            let ep = (rule.template)(&caps, origin)?;
            return Ok(Some((ep, rule.ret_type)));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
