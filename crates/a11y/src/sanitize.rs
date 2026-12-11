//! Port of `CanvasSanitize` (`gems/canvas_sanitize/lib/canvas_sanitize/canvas_sanitize.rb`)
//! over `sanitize` 7.0.0 + Nokogiri HTML5 (`html5ever` + `markup5ever_rcdom`).
//!
//! Designed to be reusable across route groups (`calendar`, `users`, `pages`,
//! `discussions`, `eportfolios`, `groups`, `outcomes_rubrics`, `dashboard`).
//! Any input whose HTML/CSS edge cases might diverge from Ruby's Nokogiri/Crass
//! returns `Err(Unsupported(...))` so callers can safely fall back to Rails.

use std::sync::LazyLock;

use html5ever::tendril::TendrilSink;
use html5ever::{QualName, local_name, ns};
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use regex::Regex;

use crate::Unsupported;

const MAX_TREE_DEPTH: usize = 10_000;
const MAX_ATTRIBUTES: usize = 400;

/// Canvas's customized `Sanitize::Transformers::CleanElement::REGEX_DATA_ATTR`.
/// Note: Rust's `regex` crate does not support lookahead, so the forbidden prefixes
/// are checked explicitly before matching this regex.
static DATA_ATTR_TAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[a-z_][0-9A-Za-z_.\u{00E0}-\u{00F6}\u{00F8}-\u{017F}\u{01DD}-\u{02AF}-]*$")
        .unwrap()
});

const FORBIDDEN_DATA_PREFIXES: &[&str] = &[
    "xml",
    "kyle-menu",
    "turn-into-dialog",
    "flash-message",
    "popup-within",
    "html-tooltip-title",
    "method",
];

/// `Sanitize::REGEX_PROTOCOL` (Ruby's `\s` is ASCII whitespace only).
static REGEX_PROTOCOL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[\t\n\x0B\x0C\r ]*([^/#]*?)(?::|&#0*58|&#x0*3a)").unwrap()
});

/// `$1.downcase` after `value =~ Sanitize::REGEX_PROTOCOL`, or `None` when
/// the value has no protocol (`:relative`).
pub(crate) fn protocol_of(value: &str) -> Option<String> {
    REGEX_PROTOCOL
        .captures(value)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_lowercase())
}

/// Ruby's `\s` (and `String#strip`'s whitespace, less NUL).
fn is_ruby_space(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\x0B' | '\x0C' | '\r' | ' ')
}

/// `Sanitize::Config::DEFAULT[:remove_contents]`.
const REMOVE_CONTENTS: &[&str] = &[
    "iframe",
    "math",
    "noembed",
    "noframes",
    "noscript",
    "plaintext",
    "script",
    "style",
    "svg",
    "xmp",
];

/// `Sanitize::Config::DEFAULT[:whitespace_elements]`.
const WHITESPACE_ELEMENTS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "br",
    "dd",
    "div",
    "dl",
    "dt",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "li",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "ul",
];

/// HTML5 void elements (serialized without a closing tag).
const VOID_ELEMENTS: &[&str] = &[
    "area", "base", "basefont", "bgsound", "br", "col", "embed", "frame", "hr", "img", "input",
    "keygen", "link", "meta", "param", "source", "track", "wbr",
];

/// `CanvasSanitize::SANITIZE[:elements]`.
const ALLOWED_ELEMENTS: &[&str] = &[
    "a",
    "abbr",
    "acronym",
    "address",
    "annotation",
    "annotation-xml",
    "area",
    "article",
    "aside",
    "audio",
    "b",
    "bdo",
    "big",
    "blockquote",
    "br",
    "caption",
    "cite",
    "code",
    "col",
    "colgroup",
    "dd",
    "del",
    "details",
    "dfn",
    "div",
    "dl",
    "dt",
    "em",
    "embed",
    "figcaption",
    "figure",
    "font",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "i",
    "iframe",
    "img",
    "ins",
    "kbd",
    "legend",
    "li",
    "maction",
    "maligngroup",
    "malignmark",
    "map",
    "mark",
    "math",
    "menclose",
    "merror",
    "mfenced",
    "mfrac",
    "mglyph",
    "mi",
    "mlabeledtr",
    "mlongdiv",
    "mmultiscripts",
    "mn",
    "mo",
    "mover",
    "mpadded",
    "mphantom",
    "mprescripts",
    "mroot",
    "mrow",
    "ms",
    "mscarries",
    "mscarry",
    "msgroup",
    "msline",
    "mspace",
    "msqrt",
    "msrow",
    "mstack",
    "mstyle",
    "msub",
    "msubsup",
    "msup",
    "mtable",
    "mtd",
    "mtext",
    "mtr",
    "munder",
    "munderover",
    "nav",
    "none",
    "object",
    "ol",
    "p",
    "param",
    "picture",
    "pre",
    "q",
    "rp",
    "rt",
    "ruby",
    "samp",
    "section",
    "semantics",
    "small",
    "source",
    "span",
    "strike",
    "strong",
    "sub",
    "summary",
    "sup",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "time",
    "tr",
    "track",
    "tt",
    "u",
    "ul",
    "var",
    "video",
];

/// `CanvasSanitize::SANITIZE[:attributes][:all]` (excluding `:data`, handled separately).
const ALL_ATTRS: &[&str] = &[
    "aria-atomic",
    "aria-autocomplete",
    "aria-busy",
    "aria-checked",
    "aria-controls",
    "aria-describedby",
    "aria-description",
    "aria-disabled",
    "aria-dropeffect",
    "aria-expanded",
    "aria-flowto",
    "aria-grabbed",
    "aria-haspopup",
    "aria-hidden",
    "aria-invalid",
    "aria-label",
    "aria-labelledby",
    "aria-level",
    "aria-live",
    "aria-multiline",
    "aria-multiselectable",
    "aria-orientation",
    "aria-owns",
    "aria-pressed",
    "aria-readonly",
    "aria-relevant",
    "aria-required",
    "aria-selected",
    "aria-sort",
    "aria-valuemax",
    "aria-valuemin",
    "aria-valuenow",
    "aria-valuetext",
    "class",
    "dir",
    "id",
    "lang",
    "role",
    "style",
    "title",
];

fn element_attrs(el: &str) -> &'static [&'static str] {
    match el {
        "a" => &["href", "target", "name"],
        "area" => &["alt", "coords", "href", "shape", "target"],
        "blockquote" | "q" => &["cite"],
        "col" | "colgroup" => &["span", "width"],
        "img" => &["align", "alt", "height", "src", "usemap", "width", "longdesc"],
        "iframe" => &[
            "src",
            "width",
            "height",
            "name",
            "align",
            "frameborder",
            "scrolling",
            "allow",
            "sandbox",
            "loading",
            "allowfullscreen",
            "webkitallowfullscreen",
            "mozallowfullscreen",
        ],
        "ol" => &["start", "type"],
        "table" => &[
            "summary",
            "width",
            "border",
            "cellpadding",
            "cellspacing",
            "center",
            "frame",
            "rules",
        ],
        "tr" => &["align", "valign", "dir"],
        "td" => &[
            "abbr", "axis", "colspan", "rowspan", "width", "align", "valign", "dir",
        ],
        "th" => &[
            "abbr", "axis", "colspan", "rowspan", "width", "align", "valign", "dir", "scope",
        ],
        "ul" => &["type"],
        "param" => &["name", "value"],
        "object" => &["width", "height", "style", "data", "type", "classid", "codebase"],
        "source" => &["media", "width", "height", "sizes", "src", "srcset", "type"],
        "embed" => &[
            "name",
            "src",
            "type",
            "allowfullscreen",
            "pluginspage",
            "wmode",
            "allowscriptaccess",
            "width",
            "height",
        ],
        "video" | "audio" => &[
            "name",
            "src",
            "allowfullscreen",
            "allow",
            "muted",
            "poster",
            "width",
            "height",
            "controls",
            "playsinline",
        ],
        "track" => &["default", "kind", "label", "src", "srclang"],
        "font" => &["face", "color", "size"],
        "map" => &["name"],
        // MathML
        "annotation" | "annotation-xml" => &[
            "href",
            "xref",
            "intent",
            "arg",
            // Ruby lists `definitionURL`, which never matches the downcased
            // name, so the attribute is always dropped.
            "encoding",
            "cd",
            "name",
            "src",
        ],
        "maction" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "actiontype",
            "selection",
        ],
        "maligngroup" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "groupalign",
        ],
        "malignmark" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "edge",
        ],
        "math" => &[
            "href",
            "xref",
            "display",
            "maxwidth",
            "overflow",
            "altimg",
            "altimg-width",
            "altimg-height",
            "altimg-valign",
            "alttext",
            "cdgroup",
            "intent",
            "arg",
            "mathcolor",
            "mathbackground",
            "scriptlevel",
            "displaystyle",
            "scriptsizemultiplier",
            "scriptminsize",
            "infixlinebreakstyle",
            "decimalpoint",
            "mathvariant",
            "mathsize",
            "width",
            "height",
            "valign",
            "form",
            "fence",
            "separator",
            "lspace",
            "rspace",
            "stretchy",
            "symmetric",
            "maxsize",
            "minsize",
            "largeop",
            "movablelimits",
            "accent",
            "linebreak",
            "lineleading",
            "linebreakstyle",
            "linebreakmultchar",
            "indentalign",
            "indentshift",
            "indenttarget",
            "indentalignfirst",
            "indentshiftfirst",
            "indentalignlast",
            "indentshiftlast",
            "depth",
            "lquote",
            "rquote",
            "linethickness",
            "numalign",
            "denomalign",
            "bevelled",
            "voffset",
            "open",
            "close",
            "separators",
            "notation",
            "subscriptshift",
            "superscriptshift",
            "accentunder",
            "align",
            "rowalign",
            "columnalign",
            "groupalign",
            "alignmentscope",
            "columnwidth",
            "rowspacing",
            "columnspacing",
            "rowlines",
            "columnlines",
            "frame",
            "framespacing",
            "equalrows",
            "equalcolumns",
            "side",
            "minlabelspacing",
            "rowspan",
            "columnspan",
            "edge",
            "stackalign",
            "charalign",
            "charspacing",
            "longdivstyle",
            "position",
            "shift",
            "location",
            "crossout",
            "length",
            "leftoverhang",
            "rightoverhang",
            "mslinethickness",
            "selection",
            "xmlns",
        ],
        "menclose" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "notation",
        ],
        "merror" | "mlabeledtr" | "mphantom" | "mprescripts" | "mroot" | "mrow" | "msqrt"
        | "none" => &["href", "xref", "mathcolor", "mathbackground", "intent", "arg"],
        "mfenced" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "open",
            "close",
            "separators",
        ],
        "mfrac" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "linethickness",
            "numalign",
            "denomalign",
            "bevelled",
        ],
        "mglyph" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "src",
            "alt",
            "width",
            "height",
            "valign",
        ],
        "mi" | "mn" | "mspace" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "mathvariant",
            "mathsize",
        ],
        "mlongdiv" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "longdivstyle",
            "align",
            "stackalign",
            "charalign",
            "charspacing",
        ],
        "mmultiscripts" | "msubsup" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "subscriptshift",
            "superscriptshift",
        ],
        "mo" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "mathvariant",
            "mathsize",
            "form",
            "fence",
            "separator",
            "lspace",
            "rspace",
            "stretchy",
            "symmetric",
            "maxsize",
            "minsize",
            "largeop",
            "movablelimits",
            "accent",
            "linebreak",
            "lineleading",
            "linebreakstyle",
            "linebreakmultchar",
            "indentalign",
            "indentshift",
            "indenttarget",
            "indentalignfirst",
            "indentshiftfirst",
            "indentalignlast",
            "indentshiftlast",
        ],
        "mover" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "accent",
            "align",
        ],
        "mpadded" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "height",
            "depth",
            "width",
            "lspace",
            "voffset",
        ],
        "ms" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "mathvariant",
            "mathsize",
            "lquote",
            "rquote",
        ],
        "mscarries" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "position",
            "location",
            "crossout",
            "scriptsizemultiplier",
        ],
        "mscarry" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "location",
            "crossout",
        ],
        "msgroup" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "position",
            "shift",
        ],
        "msline" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "position",
            "length",
            "leftoverhang",
            "rightoverhang",
            "mslinethickness",
        ],
        "msrow" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "position",
        ],
        "mstack" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "align",
            "stackalign",
            "charalign",
            "charspacing",
        ],
        "mstyle" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "scriptlevel",
            "displaystyle",
            "scriptsizemultiplier",
            "scriptminsize",
            "infixlinebreakstyle",
            "decimalpoint",
            "mathvariant",
            "mathsize",
            "width",
            "height",
            "valign",
            "form",
            "fence",
            "separator",
            "lspace",
            "rspace",
            "stretchy",
            "symmetric",
            "maxsize",
            "minsize",
            "largeop",
            "movablelimits",
            "accent",
            "linebreak",
            "lineleading",
            "linebreakstyle",
            "linebreakmultchar",
            "indentalign",
            "indentshift",
            "indenttarget",
            "indentalignfirst",
            "indentshiftfirst",
            "indentalignlast",
            "indentshiftlast",
            "depth",
            "lquote",
            "rquote",
            "linethickness",
            "numalign",
            "denomalign",
            "bevelled",
            "voffset",
            "open",
            "close",
            "separators",
            "notation",
            "subscriptshift",
            "superscriptshift",
            "accentunder",
            "align",
            "rowalign",
            "columnalign",
            "groupalign",
            "alignmentscope",
            "columnwidth",
            "rowspacing",
            "columnspacing",
            "rowlines",
            "columnlines",
            "frame",
            "framespacing",
            "equalrows",
            "equalcolumns",
            "side",
            "minlabelspacing",
            "rowspan",
            "columnspan",
            "edge",
            "stackalign",
            "charalign",
            "charspacing",
            "longdivstyle",
            "position",
            "shift",
            "location",
            "crossout",
            "length",
            "leftoverhang",
            "rightoverhang",
            "mslinethickness",
            "selection",
        ],
        "msub" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "subscriptshift",
        ],
        "msup" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "superscriptshift",
        ],
        "mtable" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "align",
            "rowalign",
            "columnalign",
            "groupalign",
            "alignmentscope",
            "columnwidth",
            "width",
            "rowspacing",
            "columnspacing",
            "rowlines",
            "columnlines",
            "frame",
            "framespacing",
            "equalrows",
            "equalcolumns",
            "displaystyle",
            "side",
            "minlabelspacing",
        ],
        "mtd" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "rowspan",
            "columnspan",
            "rowalign",
            "columnalign",
            "groupalign",
        ],
        "mtext" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "mathvariant",
            "mathsize",
            "width",
            "height",
            "depth",
            "linebreak",
        ],
        "mtr" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "rowalign",
            "columnalign",
            "groupalign",
        ],
        "munder" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "accentunder",
            "align",
        ],
        "munderover" => &[
            "href",
            "xref",
            "mathcolor",
            "mathbackground",
            "intent",
            "arg",
            "accent",
            "accentunder",
            "align",
        ],
        "semantics" => &["href", "xref", "intent", "arg", "encoding"],
        _ => &[],
    }
}

#[derive(Clone, Copy)]
enum ProtocolRule {
    Default,      // http, https, relative
    AnchorHref,   // ftp, http, https, mailto, tel, relative
    MediaSrc,     // data, http, https, relative
}

impl ProtocolRule {
    fn allows(&self, proto: Option<&str>) -> bool {
        match proto {
            None => true, // :relative is in all Canvas protocol lists
            Some(p) => match self {
                ProtocolRule::Default => matches!(p, "http" | "https"),
                ProtocolRule::AnchorHref => {
                    matches!(p, "ftp" | "http" | "https" | "mailto" | "tel")
                }
                ProtocolRule::MediaSrc => matches!(p, "data" | "http" | "https"),
            },
        }
    }
}

fn protocol_rule(el: &str, attr: &str) -> Option<ProtocolRule> {
    match (el, attr) {
        ("a", "href") => Some(ProtocolRule::AnchorHref),
        ("a", "data-url" | "data-item-href") => Some(ProtocolRule::Default),
        ("blockquote" | "q", "cite") => Some(ProtocolRule::Default),
        ("img" | "embed" | "iframe", "src") => Some(ProtocolRule::Default),
        ("object", "data") => Some(ProtocolRule::Default),
        ("audio" | "video" | "source" | "track", "src") => Some(ProtocolRule::MediaSrc),
        // `missing_protocol_elements` fallback in CanvasSanitize: any other element
        // that allows href/src/cite gets DEFAULT_PROTOCOLS.
        (_, "href" | "src" | "cite") if element_attrs(el).contains(&attr) => {
            Some(ProtocolRule::Default)
        }
        _ => None,
    }
}

/// `CanvasSanitize::SANITIZE[:css][:properties]`.
const ALLOWED_CSS_PROPS: &[&str] = &[
    "align-content",
    "align-items",
    "align-self",
    "background",
    "background-attachment",
    "background-color",
    "background-image",
    "background-position",
    "background-position-x",
    "background-position-y",
    "background-repeat",
    "border",
    "border-bottom",
    "border-bottom-color",
    "border-bottom-style",
    "border-bottom-width",
    "border-collapse",
    "border-color",
    "border-left",
    "border-left-color",
    "border-left-style",
    "border-left-width",
    "border-radius",
    "border-right",
    "border-right-color",
    "border-right-style",
    "border-right-width",
    "border-spacing",
    "border-style",
    "border-top",
    "border-top-color",
    "border-top-style",
    "border-top-width",
    "border-width",
    "clear",
    "clip",
    "color",
    "column-gap",
    "cursor",
    "direction",
    "display",
    "flex",
    "flex-basis",
    "flex-direction",
    "flex-flow",
    "flex-grow",
    "flex-shrink",
    "flex-wrap",
    "float",
    "font",
    "font-family",
    "font-size",
    "font-stretch",
    "font-style",
    "font-variant",
    "font-width",
    "gap",
    "grid",
    "grid-area",
    "grid-auto-columns",
    "grid-auto-flow",
    "grid-auto-rows",
    "grid-column",
    "grid-column-end",
    "grid-column-gap",
    "grid-column-start",
    "grid-gap",
    "grid-row",
    "grid-row-end",
    "grid-row-gap",
    "grid-row-start",
    "grid-template",
    "grid-template-areas",
    "grid-template-columns",
    "grid-template-rows",
    "height",
    "justify-content",
    "justify-items",
    "justify-self",
    "left",
    "line-height",
    "list-style",
    "list-style-image",
    "list-style-position",
    "list-style-type",
    "margin",
    "margin-bottom",
    "margin-left",
    "margin-offset",
    "margin-right",
    "margin-top",
    "max-height",
    "max-width",
    "min-height",
    "min-width",
    "order",
    "overflow",
    "overflow-x",
    "overflow-y",
    "padding",
    "padding-bottom",
    "padding-left",
    "padding-right",
    "padding-top",
    "place-content",
    "place-items",
    "place-self",
    "position",
    "right",
    "row-gap",
    "table-layout",
    "text-align",
    "text-decoration",
    "text-indent",
    "top",
    "user-select",
    "vertical-align",
    "visibility",
    "white-space",
    "width",
    "z-index",
    "zoom",
];

fn is_allowed_data_attr(attr_name: &str) -> bool {
    let Some(rest) = attr_name.strip_prefix("data-") else {
        return false;
    };
    if FORBIDDEN_DATA_PREFIXES
        .iter()
        .any(|p| rest.starts_with(p))
    {
        return false;
    }
    DATA_ATTR_TAIL.is_match(rest)
}

fn is_unsuitable_char(c: char) -> bool {
    let cp = c as u32;
    matches!(cp, 0x0001..=0x0008 | 0x000B | 0x000E..=0x001F | 0x007F..=0x009F | 0xFDD0..=0xFDEF)
        || (cp & 0xFFFF) == 0xFFFE
        || (cp & 0xFFFF) == 0xFFFF
}

fn preprocess(html: &str) -> String {
    if !html.chars().any(is_unsuitable_char) {
        return html.to_string();
    }
    html.chars().filter(|&c| !is_unsuitable_char(c)).collect()
}

/// `Sanitize::CSS#properties(css)` with `CanvasSanitize::SANITIZE[:css]`.
fn clean_inline_css(css: &str) -> String {
    crate::crass::sanitize_properties(css, |p| ALLOWED_CSS_PROPS.binary_search(&p).is_ok())
}

#[derive(Clone, Debug)]
enum OutNode {
    Text(String),
    Element {
        name: String,
        /// HTML namespace: only these get void and `<pre>` newline rules.
        html: bool,
        attrs: Vec<(String, String)>,
        children: Vec<OutNode>,
    },
}

fn sanitize_children(
    kids: &[Handle],
    depth: usize,
    out: &mut Vec<OutNode>,
    strip_all: bool,
    drop_non_media_ids: bool,
) -> Result<(), Unsupported> {
    if depth > MAX_TREE_DEPTH {
        return Err(Unsupported("html-tree-too-deep"));
    }
    for kid in kids {
        match &kid.data {
            NodeData::Text { contents } => {
                out.push(OutNode::Text(contents.borrow().to_string()));
            }
            NodeData::Comment { .. } | NodeData::Doctype { .. } | NodeData::ProcessingInstruction { .. } => {
                // Stripped by CleanComment / CleanDoctype
            }
            NodeData::Document => {
                let inner = kid.children.borrow().clone();
                sanitize_children(&inner, depth + 1, out, strip_all, drop_non_media_ids)?;
            }
            NodeData::Element {
                name,
                attrs,
                template_contents,
                ..
            } => {
                // Gumbo keeps a template's contents as ordinary children.
                let children_of = || match &*template_contents.borrow() {
                    Some(frag) => frag.children.borrow().clone(),
                    None => kid.children.borrow().clone(),
                };
                let el_ns = &*name.ns;
                if el_ns != "http://www.w3.org/1999/xhtml"
                    && el_ns != "http://www.w3.org/1998/Math/MathML"
                    && el_ns != "http://www.w3.org/2000/svg"
                {
                    return Err(Unsupported("unknown-namespace"));
                }
                let raw_name = name.local.to_string();
                let lower = raw_name.to_ascii_lowercase();
                if el_ns == "http://www.w3.org/2000/svg" {
                    // svg is not allowlisted and is in REMOVE_CONTENTS
                    continue;
                }
                if strip_all || ALLOWED_ELEMENTS.binary_search(&lower.as_str()).is_err() {
                    let inner = children_of();
                    let is_ws = WHITESPACE_ELEMENTS.binary_search(&lower.as_str()).is_ok();
                    if is_ws {
                        out.push(OutNode::Text(" ".to_string()));
                    }
                    if REMOVE_CONTENTS.binary_search(&lower.as_str()).is_err() && !inner.is_empty() {
                        sanitize_children(&inner, depth + 1, out, strip_all, drop_non_media_ids)?;
                    }
                    if is_ws && !inner.is_empty() {
                        out.push(OutNode::Text(" ".to_string()));
                    }
                    continue;
                }

                let borrowed_attrs = attrs.borrow();
                if borrowed_attrs.len() > MAX_ATTRIBUTES {
                    return Err(Unsupported("too-many-attributes"));
                }
                let el_specific = element_attrs(&lower);
                let is_media_anchor = drop_non_media_ids
                    && lower == "a"
                    && borrowed_attrs.iter().any(|a| {
                        a.name.ns.is_empty()
                            && (&*a.name.local).eq_ignore_ascii_case("class")
                            && a.value
                                .split_ascii_whitespace()
                                .any(|tok| tok == "instructure_inline_media_comment")
                    });
                let mut clean_attrs: Vec<(String, String)> = Vec::with_capacity(borrowed_attrs.len());
                for attr in borrowed_attrs.iter() {
                    // Foreign attributes (`xlink:href`) are checked by local
                    // name and written back with their prefix.
                    let prefix = match &*attr.name.ns {
                        "" => "",
                        "http://www.w3.org/1999/xlink" => "xlink:",
                        "http://www.w3.org/XML/1998/namespace" => "xml:",
                        "http://www.w3.org/2000/xmlns/" if &*attr.name.local != "xmlns" => "xmlns:",
                        "http://www.w3.org/2000/xmlns/" => "",
                        _ => return Err(Unsupported("namespaced-attribute")),
                    };
                    let attr_name = (&*attr.name.local).to_lowercase();
                    if drop_non_media_ids && attr_name == "id" && !is_media_anchor {
                        continue;
                    }
                    let allowed = ALL_ATTRS.binary_search(&attr_name.as_str()).is_ok()
                        || el_specific.contains(&attr_name.as_str())
                        || is_allowed_data_attr(&attr_name);
                    if !allowed {
                        continue;
                    }
                    let mut val = attr.value.to_string();
                    // CanvasSanitize custom transformer: `remove_spaces_from_ids`
                    if attr_name == "id" && val.chars().any(is_ruby_space) {
                        val = val.chars().filter(|&c| !is_ruby_space(c)).collect();
                    }
                    // Protocol check
                    if let Some(rule) = protocol_rule(&lower, &attr_name) {
                        if !rule.allows(protocol_of(&val).as_deref()) {
                            continue;
                        }
                        val = val.trim_matches(|c| is_ruby_space(c) || c == '\0').to_string();
                    }
                    // Libxml2 workaround escaping
                    if matches!(attr_name.as_str(), "action" | "href" | "src")
                        || (lower == "a" && attr_name == "name")
                    {
                        if val.contains([' ', '"']) {
                            val = val.replace(' ', "%20").replace('"', "%22");
                        }
                    }
                    // Inline CSS sanitization
                    if attr_name == "style" {
                        let cleaned = clean_inline_css(&val);
                        if cleaned.trim_matches(is_ruby_space).is_empty() {
                            continue;
                        }
                        val = cleaned;
                    }
                    clean_attrs.push((format!("{prefix}{attr_name}"), val));
                }

                let mut clean_children = Vec::new();
                if lower != "iframe" {
                    let inner = children_of();
                    sanitize_children(&inner, depth + 1, &mut clean_children, strip_all, drop_non_media_ids)?;
                }
                out.push(OutNode::Element {
                    name: lower,
                    html: el_ns == "http://www.w3.org/1999/xhtml",
                    attrs: clean_attrs,
                    children: clean_children,
                });
            }
        }
    }
    Ok(())
}

fn escape_text(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '\u{00A0}' => out.push_str("&nbsp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
}

fn escape_attr(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '\u{00A0}' => out.push_str("&nbsp;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
}

fn serialize_nodes(nodes: &[OutNode], out: &mut String) {
    for node in nodes {
        match node {
            OutNode::Text(t) => escape_text(t, out),
            OutNode::Element {
                name,
                html,
                attrs,
                children,
            } => {
                out.push('<');
                out.push_str(name);
                for (k, v) in attrs {
                    out.push(' ');
                    out.push_str(k);
                    out.push_str("=\"");
                    escape_attr(v, out);
                    out.push('"');
                }
                out.push('>');
                if *html
                    && matches!(name.as_str(), "pre" | "textarea" | "listing")
                    && matches!(children.first(), Some(OutNode::Text(t)) if t.starts_with('\n'))
                {
                    out.push('\n');
                }
                if !*html || VOID_ELEMENTS.binary_search(&name.as_str()).is_err() {
                    serialize_nodes(children, out);
                    out.push_str("</");
                    out.push_str(name);
                    out.push('>');
                }
            }
        }
    }
}

/// Ports `Sanitize.clean(html, CanvasSanitize::SANITIZE)`.
pub fn clean_canvas(html: &str) -> Result<String, Unsupported> {
    clean_with(html, false, false)
}

/// Ports `Sanitize.clean(html, DiscussionEntry.sanitize_config)`:
/// `CanvasSanitize::SANITIZE` except `id` is stripped on every element other
/// than `a.instructure_inline_media_comment`.
pub fn clean_discussion_entry(html: &str) -> Result<String, Unsupported> {
    clean_with(html, false, true)
}

/// Ports `Sanitize.clean(html)` with `Sanitize::Config::DEFAULT`: every element
/// is removed, keeping its text (and a space around whitespace elements).
pub fn clean_default(html: &str) -> Result<String, Unsupported> {
    clean_with(html, true, false)
}

/// `Sanitize::Config::BASIC[:elements]` (sorted).
const BASIC_ELEMENTS: &[&str] = &[
    "a", "abbr", "b", "blockquote", "br", "cite", "code", "dd", "dfn", "dl", "dt", "em", "i",
    "kbd", "li", "mark", "ol", "p", "pre", "q", "s", "samp", "small", "strike", "strong", "sub",
    "sup", "time", "u", "ul", "var",
];

/// Extra elements passed by announcement templates to `html_to_simple_html`.
const ANNOUNCEMENT_EXTRA_ELEMENTS: &[&str] = &["caption", "span", "table", "tbody", "td", "tr"];

fn basic_element_attrs(el: &str, announcement_tags: bool) -> &'static [&'static str] {
    match el {
        "a" => &["href"],
        "abbr" => &["title"],
        "blockquote" => &["cite"],
        "dfn" => &["title"],
        "q" => &["cite"],
        "time" => &["datetime", "pubdate"],
        "table" if announcement_tags => &["border", "style", "cellspacing", "cellpadding"],
        "span" if announcement_tags => &["style"],
        _ => &[],
    }
}

fn basic_protocol_allows(el: &str, attr: &str, proto: Option<&str>) -> bool {
    match (el, attr) {
        ("a", "href") => matches!(proto, None | Some("ftp" | "http" | "https" | "mailto")),
        ("blockquote" | "q", "cite") => matches!(proto, None | Some("http" | "https")),
        _ => true,
    }
}

fn sanitize_basic_children(
    kids: &[Handle],
    depth: usize,
    out: &mut Vec<OutNode>,
    announcement_tags: bool,
    base_url: &str,
) -> Result<(), Unsupported> {
    if depth > MAX_TREE_DEPTH {
        return Err(Unsupported("html-tree-too-deep"));
    }
    for kid in kids {
        match &kid.data {
            NodeData::Text { contents } => {
                out.push(OutNode::Text(contents.borrow().to_string()));
            }
            NodeData::Comment { .. } | NodeData::Doctype { .. } | NodeData::ProcessingInstruction { .. } => {}
            NodeData::Document => {
                let inner = kid.children.borrow().clone();
                sanitize_basic_children(&inner, depth + 1, out, announcement_tags, base_url)?;
            }
            NodeData::Element {
                name,
                attrs,
                template_contents,
                ..
            } => {
                let children_of = || match &*template_contents.borrow() {
                    Some(frag) => frag.children.borrow().clone(),
                    None => kid.children.borrow().clone(),
                };
                let el_ns = &*name.ns;
                if el_ns != "http://www.w3.org/1999/xhtml"
                    && el_ns != "http://www.w3.org/1998/Math/MathML"
                    && el_ns != "http://www.w3.org/2000/svg"
                {
                    return Err(Unsupported("unknown-namespace"));
                }
                let lower = name.local.to_string().to_ascii_lowercase();
                if el_ns == "http://www.w3.org/2000/svg" {
                    continue;
                }
                let allowed_el = BASIC_ELEMENTS.binary_search(&lower.as_str()).is_ok()
                    || (announcement_tags && ANNOUNCEMENT_EXTRA_ELEMENTS.binary_search(&lower.as_str()).is_ok());
                if !allowed_el {
                    let inner = children_of();
                    let is_ws = WHITESPACE_ELEMENTS.binary_search(&lower.as_str()).is_ok();
                    if is_ws {
                        out.push(OutNode::Text(" ".to_string()));
                    }
                    if REMOVE_CONTENTS.binary_search(&lower.as_str()).is_err() && !inner.is_empty() {
                        sanitize_basic_children(&inner, depth + 1, out, announcement_tags, base_url)?;
                    }
                    if is_ws && !inner.is_empty() {
                        out.push(OutNode::Text(" ".to_string()));
                    }
                    continue;
                }

                let borrowed_attrs = attrs.borrow();
                if borrowed_attrs.len() > MAX_ATTRIBUTES {
                    return Err(Unsupported("too-many-attributes"));
                }
                let el_specific = basic_element_attrs(&lower, announcement_tags);
                let mut clean_attrs: Vec<(String, String)> = Vec::with_capacity(borrowed_attrs.len() + 1);
                for attr in borrowed_attrs.iter() {
                    if !attr.name.ns.is_empty() {
                        continue;
                    }
                    let attr_name = (&*attr.name.local).to_lowercase();
                    if !el_specific.contains(&attr_name.as_str()) {
                        continue;
                    }
                    let mut val = attr.value.to_string();
                    if !announcement_tags && !basic_protocol_allows(&lower, &attr_name, protocol_of(&val).as_deref()) {
                        continue;
                    }
                    if !announcement_tags && matches!((lower.as_str(), attr_name.as_str()), ("a", "href") | ("blockquote" | "q", "cite")) {
                        val = val.trim_matches(|c| is_ruby_space(c) || c == '\0').to_string();
                    }
                    if attr_name == "href" {
                        if val.contains([' ', '"']) {
                            val = val.replace(' ', "%20").replace('"', "%22");
                        }
                        // `append_base_url`: prefix relative hrefs not matching `/^https?|mailto|ftp/`
                        let has_scheme = val.starts_with("http")
                            || val.starts_with("mailto")
                            || val.starts_with("ftp");
                        if !has_scheme && !base_url.is_empty() {
                            let tail = if base_url.ends_with('/') {
                                val.strip_prefix('/').unwrap_or(&val)
                            } else {
                                &val
                            };
                            val = format!("{base_url}{tail}");
                        }
                    }
                    clean_attrs.push((attr_name, val));
                }
                if !announcement_tags && lower == "a" {
                    clean_attrs.push(("rel".to_string(), "nofollow".to_string()));
                }
                let mut clean_children = Vec::new();
                let inner = children_of();
                sanitize_basic_children(&inner, depth + 1, &mut clean_children, announcement_tags, base_url)?;
                out.push(OutNode::Element {
                    name: lower,
                    html: el_ns == "http://www.w3.org/1999/xhtml",
                    attrs: clean_attrs,
                    children: clean_children,
                });
            }
        }
    }
    Ok(())
}

/// Ports `HtmlTextHelper#html_to_simple_html(html, base_url:, tags:, attributes:)`.
pub fn html_to_simple_html(html: &str, announcement_tags: bool, base_url: &str) -> Result<String, Unsupported> {
    if html.chars().all(is_ruby_space) {
        return Ok(String::new());
    }
    if !select_raw_safe(html) {
        return Err(Unsupported("select-element"));
    }
    let pre = preprocess(html);
    let opts = html5ever::ParseOpts {
        tree_builder: html5ever::tree_builder::TreeBuilderOpts {
            scripting_enabled: false,
            ..Default::default()
        },
        ..Default::default()
    };
    let rc = html5ever::parse_fragment(
        RcDom::default(),
        opts,
        QualName::new(None, ns!(html), local_name!("body")),
        vec![],
        false,
    )
    .one(pre.as_str());
    let root_kids: Vec<Handle> = {
        let doc_kids = rc.document.children.borrow();
        if let Some(first) = doc_kids.first() {
            if matches!(&first.data, NodeData::Element { name, .. } if &*name.local == "html") {
                first.children.borrow().clone()
            } else {
                doc_kids.clone()
            }
        } else {
            vec![]
        }
    };
    let mut cleaned = Vec::new();
    sanitize_basic_children(&root_kids, 0, &mut cleaned, announcement_tags, base_url)?;
    let mut out = String::with_capacity(pre.len());
    serialize_nodes(&cleaned, &mut out);
    Ok(out)
}

/// html5ever 0.40 follows the customizable `<select>` content model (keeping
/// `<a>`, `<div>`, `<textarea>`, etc. inside a `<select>`); Gumbo's `InSelect`
/// mode drops arbitrary tags and closes `<select>` on `<textarea>`/`<keygen>`/table tags.
pub(crate) fn has_select(html: &str) -> bool {
    html.len() >= 7 && html.as_bytes().windows(7).any(|w| w.eq_ignore_ascii_case(b"<select"))
}

/// True iff every `<select>...</select>` span in raw `html` contains only tags
/// (`option`, `optgroup`, `hr`, comments, and closing `select`) where html5ever
/// and Gumbo build identical DOM trees.
pub(crate) fn select_raw_safe(html: &str) -> bool {
    if !has_select(html) {
        return true;
    }
    let b = html.as_bytes();
    let len = b.len();
    let mut i = 0usize;
    let mut in_select = false;
    while i < len {
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        if b[i..].starts_with(b"<!--") {
            match html[i + 4..].find("-->") {
                Some(rel) => i = i + 4 + rel + 3,
                None => return !in_select,
            }
            continue;
        }
        if i + 1 >= len {
            return !in_select;
        }
        let next = b[i + 1];
        if next == b'!' || next == b'?' {
            if in_select {
                return false;
            }
            match html[i + 2..].find('>') {
                Some(rel) => i = i + 2 + rel + 1,
                None => return true,
            }
            continue;
        }
        let (is_close, name_start) = if next == b'/' { (true, i + 2) } else { (false, i + 1) };
        let mut name_end = name_start;
        while name_end < len && b[name_end].is_ascii_alphabetic() {
            name_end += 1;
        }
        while name_end < len
            && (b[name_end].is_ascii_alphanumeric() || b[name_end] == b'-' || b[name_end] == b'_')
        {
            name_end += 1;
        }
        if name_end == name_start {
            i += 1;
            continue;
        }
        if name_end < len
            && !b[name_end].is_ascii_whitespace()
            && b[name_end] != b'>'
            && b[name_end] != b'/'
        {
            i += 1;
            continue;
        }
        let tag = &html[name_start..name_end];
        // Advance to end of tag, respecting quoted attribute values.
        let mut j = name_end;
        let mut quote: Option<u8> = None;
        while j < len {
            let ch = b[j];
            if let Some(q) = quote {
                if ch == q {
                    quote = None;
                }
            } else if ch == b'"' || ch == b'\'' {
                quote = Some(ch);
            } else if ch == b'>' {
                break;
            }
            j += 1;
        }
        if j >= len {
            return !in_select;
        }
        let tag_end = j + 1;
        if !in_select {
            if !is_close && tag.eq_ignore_ascii_case("select") {
                in_select = true;
            } else if !is_close
                && matches!(
                    tag.to_ascii_lowercase().as_str(),
                    "script" | "style" | "textarea" | "title" | "xmp" | "iframe" | "noembed" | "noframes" | "plaintext"
                )
            {
                let close = format!("</{}", tag.to_ascii_lowercase());
                let mut k = tag_end;
                let mut found = None;
                while k + close.len() <= len {
                    if b[k..k + close.len()].eq_ignore_ascii_case(close.as_bytes()) {
                        if let Some(gt) = html[k + close.len()..].find('>') {
                            found = Some(k + close.len() + gt + 1);
                            break;
                        }
                    }
                    k += 1;
                }
                i = found.unwrap_or(len);
                continue;
            }
        } else if is_close && tag.eq_ignore_ascii_case("select") {
            in_select = false;
        } else if tag.eq_ignore_ascii_case("option")
            || tag.eq_ignore_ascii_case("optgroup")
            || (!is_close && tag.eq_ignore_ascii_case("hr"))
        {
            // Allowed inside <select> in both Gumbo and html5ever.
        } else {
            return false;
        }
        i = tag_end;
    }
    true
}

/// Verifies every `<select>` element in an html5ever DOM contains only nodes
/// Gumbo's `InSelect` mode also produces (no reconstructed formatting elements
/// or foreign namespaces).
pub(crate) fn select_dom_safe(handles: &[Handle]) -> bool {
    fn check_in_select(h: &Handle, parent: &str) -> bool {
        match &h.data {
            NodeData::Text { .. } | NodeData::Comment { .. } => true,
            NodeData::Element { name, .. } => {
                if &*name.ns != "http://www.w3.org/1999/xhtml" {
                    return false;
                }
                let tag = &*name.local;
                let ok = match parent {
                    "select" => matches!(tag, "option" | "optgroup" | "hr"),
                    "optgroup" => matches!(tag, "option" | "hr"),
                    _ => false,
                };
                if !ok {
                    return false;
                }
                h.children.borrow().iter().all(|c| check_in_select(c, tag))
            }
            _ => false,
        }
    }
    fn walk(h: &Handle) -> bool {
        if let NodeData::Element { name, template_contents, .. } = &h.data {
            if &*name.local == "select" {
                if &*name.ns != "http://www.w3.org/1999/xhtml" {
                    return false;
                }
                return h.children.borrow().iter().all(|c| check_in_select(c, "select"));
            }
            if let Some(tc) = &*template_contents.borrow() {
                if !tc.children.borrow().iter().all(walk) {
                    return false;
                }
            }
        }
        h.children.borrow().iter().all(walk)
    }
    handles.iter().all(walk)
}

fn clean_with(html: &str, strip_all: bool, drop_non_media_ids: bool) -> Result<String, Unsupported> {
    if html.is_empty() {
        return Ok(String::new());
    }
    let check_select = has_select(html);
    if check_select && !select_raw_safe(html) {
        return Err(Unsupported("select-element"));
    }
    let pre = preprocess(html);
    // Gumbo parses with scripting off: `<noscript>` content is markup.
    let opts = html5ever::ParseOpts {
        tree_builder: html5ever::tree_builder::TreeBuilderOpts {
            scripting_enabled: false,
            ..Default::default()
        },
        ..Default::default()
    };
    let rc = html5ever::parse_fragment(
        RcDom::default(),
        opts,
        QualName::new(None, ns!(html), local_name!("body")),
        vec![],
        false,
    )
    .one(pre.as_str());
    // html5ever wraps fragment content inside an `<html>` child of document
    let root_kids: Vec<Handle> = {
        let doc_kids = rc.document.children.borrow();
        if let Some(first) = doc_kids.first() {
            if matches!(&first.data, NodeData::Element { name, .. } if &*name.local == "html")
            {
                first.children.borrow().clone()
            } else {
                doc_kids.clone()
            }
        } else {
            vec![]
        }
    };
    if check_select && !select_dom_safe(&root_kids) {
        return Err(Unsupported("select-element"));
    }
    let mut cleaned = Vec::new();
    sanitize_children(&root_kids, 0, &mut cleaned, strip_all, drop_non_media_ids)?;
    let mut out = String::with_capacity(pre.len());
    serialize_nodes(&cleaned, &mut out);
    Ok(out)
}

/// Ports `Nokogiri::HTML(html).text`: extracts all text content after HTML parsing.
pub fn html_text(html: &str) -> String {
    if !html.contains('<') && !html.contains('&') {
        return html.to_string();
    }
    let rc = html5ever::parse_document(RcDom::default(), Default::default()).one(html);
    let mut out = String::with_capacity(html.len());
    collect_text(&rc.document, &mut out);
    out
}

fn collect_text(handle: &Handle, out: &mut String) {
    match &handle.data {
        NodeData::Text { contents } => out.push_str(&contents.borrow()),
        NodeData::Document | NodeData::Element { .. } => {
            for kid in handle.children.borrow().iter() {
                collect_text(kid, out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The allowlists match `CanvasSanitize::SANITIZE` (dumped to
    /// tests/fixtures/sanitize_config.json). Ruby compares downcased
    /// attribute names, so a mixed-case Ruby entry can never match.
    #[test]
    fn allowlists_match_ruby() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/sanitize_config.json");
        let cfg: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let strs = |v: &serde_json::Value| -> Vec<String> {
            let mut v: Vec<String> = v.as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect();
            v.dedup();
            v
        };
        assert_eq!(strs(&cfg["elements"]), ALLOWED_ELEMENTS.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let all = strs(&cfg["attributes"]["all"]);
        let mut rust_all: Vec<String> = ALL_ATTRS.iter().map(|s| s.to_string()).collect();
        rust_all.push("data".into());
        rust_all.sort();
        assert_eq!(all, rust_all, "attributes[:all]");
        for (el, attrs) in cfg["attributes"].as_object().unwrap() {
            if el == "all" {
                continue;
            }
            let mut want: Vec<String> = strs(attrs).into_iter().filter(|a| *a == a.to_lowercase()).collect();
            let mut got: Vec<String> = element_attrs(el).iter().map(|s| s.to_string()).collect();
            want.sort();
            got.sort();
            assert_eq!(want, got, "attributes[{el}]");
        }
        for el in ALLOWED_ELEMENTS {
            for attr in ["href", "src", "cite", "data", "data-url", "data-item-href", "poster"] {
                let want = cfg["protocols"][el][attr].as_array().map(|p| p.iter().map(|x| x.as_str().unwrap().to_string()).collect::<Vec<_>>());
                let allowed = element_attrs(el).contains(&attr) || ALL_ATTRS.contains(&attr) || attr.starts_with("data-");
                let got = protocol_rule(el, attr).filter(|_| allowed).map(|r| {
                    ["ftp", "http", "https", "mailto", "tel", "data"]
                        .iter()
                        .filter(|p| r.allows(Some(p)))
                        .map(|p| p.to_string())
                        .chain(std::iter::once("relative".to_string()))
                        .collect::<Vec<_>>()
                });
                let want = want.map(|mut w| {
                    w.sort();
                    w
                });
                let got = got.map(|mut g| {
                    g.sort();
                    g
                });
                if want.is_some() || allowed {
                    assert_eq!(want, got, "protocols[{el}][{attr}]");
                }
            }
        }
    }

    #[test]
    fn basic_canvas_sanitize_cases() {
        assert_eq!(
            clean_canvas(r#"<a href="tel:+14123815500">Call Number</a>"#).unwrap(),
            r#"<a href="tel:+14123815500">Call Number</a>"#
        );
        assert_eq!(
            clean_canvas("<p lang='es' dir='rtl'>Hola</p>").unwrap(),
            r#"<p lang="es" dir="rtl">Hola</p>"#
        );
        assert_eq!(
            clean_canvas("<p data-item-id='1234'>Item</p>").unwrap(),
            r#"<p data-item-id="1234">Item</p>"#
        );
        assert_eq!(
            clean_canvas("<a data-method='post' data-url='javascript:alert(1)'>X</a>").unwrap(),
            "<a>X</a>"
        );
        assert_eq!(
            clean_canvas("<p><style>button { color: white; }</style>keep</p>").unwrap(),
            "<p>keep</p>"
        );
        assert_eq!(
            clean_canvas("<script>alert(1)</script><p>ok</p>").unwrap(),
            "<p>ok</p>"
        );
        assert_eq!(
            clean_canvas(r#"<div id="my id   with  tabs"></div>"#).unwrap(),
            r#"<div id="myidwithtabs"></div>"#
        );
        assert_eq!(
            clean_canvas(r#"<font face="Comic Sans MS" color="blue" size="3" bacon="yes">hi</font>"#)
                .unwrap(),
            r#"<font face="Comic Sans MS" color="blue" size="3">hi</font>"#
        );
        assert_eq!(
            clean_canvas(r#"<math href="javascript:alert(1)">CLICKME</math>"#).unwrap(),
            "<math>CLICKME</math>"
        );
        assert_eq!(
            clean_canvas(r#"<div style="bacon: 5px; border-left-color: #fff;"></div>"#).unwrap(),
            r#"<div style=" border-left-color: #fff;"></div>"#
        );
        assert_eq!(
            clean_canvas(r#"<audio controls="" src="data:audio/mp3;base64,abc"></audio>"#).unwrap(),
            r#"<audio controls="" src="data:audio/mp3;base64,abc"></audio>"#
        );
    }

    #[test]
    fn ruby_oracle_parity() {
        let cases: &[(&str, &str, &str)] = &[
            (
                "<p>Hello <b>world</b> &amp; friends</p>",
                "<p>Hello <b>world</b> &amp; friends</p>",
                "Hello world & friends",
            ),
            ("<p>Line 1<br>Line 2</p>", "<p>Line 1<br>Line 2</p>", "Line 1Line 2"),
            (
                r#"<p><a href="https://example.com?a=1&b=2" target="_blank" onclick="evil()">Link</a></p>"#,
                r#"<p><a href="https://example.com?a=1&amp;b=2" target="_blank">Link</a></p>"#,
                "Link",
            ),
            (
                r#"<a href="tel:+14123815500">Call Number</a>"#,
                r#"<a href="tel:+14123815500">Call Number</a>"#,
                "Call Number",
            ),
            ("<p lang='es' dir='rtl'>Hola</p>", r#"<p lang="es" dir="rtl">Hola</p>"#, "Hola"),
            (
                "<p data-item-id='1234' data-method='post' data-url='javascript:alert(1)' data-item-href='javascript:alert(2)'>Item</p>",
                r#"<p data-item-id="1234" data-url="javascript:alert(1)" data-item-href="javascript:alert(2)">Item</p>"#,
                "Item",
            ),
            (
                r#"<track src="http://google.com"></track>"#,
                r#"<track src="http://google.com">"#,
                "",
            ),
            (r#"<math href="javascript:alert(1)">CLICKME</math>"#, "<math>CLICKME</math>", "CLICKME"),
            (
                r#"<abbr title="Internationalization">I18N</abbr>"#,
                r#"<abbr title="Internationalization">I18N</abbr>"#,
                "I18N",
            ),
            (
                "<div style='margin: -18px;height: 10px;'></div>",
                r#"<div style="margin: -18px;height: 10px;"></div>"#,
                "",
            ),
            (
                "<div style='bacon: 5px; border-left-color: #fff;'></div>",
                r#"<div style=" border-left-color: #fff;"></div>"#,
                "",
            ),
            (
                r#"<font face="Comic Sans MS" color="blue" size="3" bacon="yes">hello</font>"#,
                r#"<font face="Comic Sans MS" color="blue" size="3">hello</font>"#,
                "hello",
            ),
            (
                r#"<math xmlns="http://www.w3.org/1998/Math/MathML"><mrow intent="power($base, $exp)"><mi arg="base" foo="bar">x</mi><mn arg="exp">2</mn></mrow></math>"#,
                r#"<math xmlns="http://www.w3.org/1998/Math/MathML"><mrow intent="power($base, $exp)"><mi arg="base">x</mi><mn arg="exp">2</mn></mrow></math>"#,
                "x2",
            ),
            (
                r#"<math xmlns="http://www.w3.org/1998/Math/MathML"><mfrac numalign="left" denomalign="right"><mn>1</mn><mn>2</mn></mfrac></math>"#,
                r#"<math xmlns="http://www.w3.org/1998/Math/MathML"><mfrac numalign="left" denomalign="right"><mn>1</mn><mn>2</mn></mfrac></math>"#,
                "12",
            ),
            (
                "<p><style>button { color: white !important; }</style>but not me</p>",
                "<p>but not me</p>",
                "button { color: white !important; }but not me",
            ),
            (
                r#"<audio controls="" src="data:audio/mp3;base64,abc"></audio>"#,
                r#"<audio controls="" src="data:audio/mp3;base64,abc"></audio>"#,
                "",
            ),
            (
                r#"<video controls="" src="data:video/mp4;base64,abc"></video>"#,
                r#"<video controls="" src="data:video/mp4;base64,abc"></video>"#,
                "",
            ),
            (
                r#"<source type="audio/mp3" src="data:audio/mp3;base64,abc">"#,
                r#"<source type="audio/mp3" src="data:audio/mp3;base64,abc">"#,
                "",
            ),
            (
                r#"<div id="my id    with      tabs    and  spaces"></div>"#,
                r#"<div id="myidwithtabsandspaces"></div>"#,
                "",
            ),
            ("<script>alert(1)</script><p>ok</p>", "<p>ok</p>", "alert(1)ok"),
            ("<!-- comment --><p>hi</p>", "<p>hi</p>", "hi"),
            (
                "<p>foo &nbsp; bar < unknown > baz</p>",
                "<p>foo &nbsp; bar &lt; unknown &gt; baz</p>",
                "foo \u{00A0} bar < unknown > baz",
            ),
            (
                "<div><p>nested</p><custom-tag>inner</custom-tag></div>",
                "<div><p>nested</p>inner</div>",
                "nestedinner",
            ),
            (
                r#"<img src="https://example.com/a b.png" alt="pic" width="100">"#,
                r#"<img src="https://example.com/a%20b.png" alt="pic" width="100">"#,
                "",
            ),
            (
                r#"<iframe src="https://example.com/embed" width="300" height="200">fallback</iframe>"#,
                r#"<iframe src="https://example.com/embed" width="300" height="200"></iframe>"#,
                "fallback",
            ),
            (
                r#"<table><thead><tr><th scope="col">H</th></tr></thead><tbody><tr><td colspan="2">C</td></tr></tbody></table>"#,
                r#"<table><thead><tr><th scope="col">H</th></tr></thead><tbody><tr><td colspan="2">C</td></tr></tbody></table>"#,
                "HC",
            ),
            (
                r#"<span style="font-family: 'Times New Roman','serif'; color: #17375e; font-size: 12pt; mso-fareast-font-family: 'Times New Roman';"><p></p></span>"#,
                r#"<span style="font-family: 'Times New Roman','serif'; color: #17375e; font-size: 12pt; "><p></p></span>"#,
                "",
            ),
        ];
        for &(input, expected_clean, expected_text) in cases {
            assert_eq!(clean_canvas(input).unwrap(), expected_clean, "clean mismatch for {input}");
            assert_eq!(html_text(input), expected_text, "text mismatch for {input}");
        }
    }

    #[test]
    fn xss_fixtures_safe() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../gems/canvas_sanitize/spec/fixtures/xss");
        let mut checked = 0usize;
        for entry in std::fs::read_dir(&dir).expect("xss fixtures dir") {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("xss") {
                continue;
            }
            let raw = std::fs::read_to_string(&path).unwrap();
            let mut lines = raw.splitn(2, '\n');
            let check = lines.next().unwrap().trim();
            let body = lines.next().unwrap_or("");
            if let Ok(cleaned) = clean_canvas(body) {
                let re = Regex::new(&format!("(?i){check}")).unwrap();
                assert!(
                    !re.is_match(&cleaned),
                    "XSS fixture {:?} matched /{check}/i in cleaned output: {cleaned:?}",
                    path.file_name().unwrap()
                );
            }
            checked += 1;
        }
        assert!(checked >= 90, "expected >= 90 xss fixtures, got {checked}");
    }

    #[test]
    fn html_text_extracts_plain_text() {
        assert_eq!(html_text("plain text"), "plain text");
        assert_eq!(html_text("<p>Hello <b>world</b> &amp; friends</p>"), "Hello world & friends");
    }

    #[test]
    fn sorted_tables_invariant() {
        assert!(ALLOWED_ELEMENTS.windows(2).all(|w| w[0] < w[1]));
        assert!(ALL_ATTRS.windows(2).all(|w| w[0] < w[1]));
        assert!(ALLOWED_CSS_PROPS.windows(2).all(|w| w[0] < w[1]));
        assert!(REMOVE_CONTENTS.windows(2).all(|w| w[0] < w[1]));
        assert!(WHITESPACE_ELEMENTS.windows(2).all(|w| w[0] < w[1]));
        assert!(VOID_ELEMENTS.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn select_and_nul_and_discussion_entry_match_rails() {
        // Valid <select> matches Nokogiri/Gumbo in CanvasSanitize.
        assert_eq!(
            clean_canvas(r#"<p>Pick <select name="q"><option value="1">a</option><option value="2">b</option></select></p>"#).unwrap(),
            "<p>Pick ab</p>"
        );
        assert_eq!(
            clean_canvas(r#"<table><tr><td><select><option>a</option></select></td></tr></table>"#).unwrap(),
            "<table><tbody><tr><td>a</td></tr></tbody></table>"
        );
        assert_eq!(
            clean_canvas(r#"<select><option>a</option><hr><option>b</option></select>"#).unwrap(),
            "a<hr>b"
        );
        // Malformed / customizable <select> stays Unsupported.
        assert!(clean_canvas(r#"<select><div>hi</div><option>a</option></select>"#).is_err());
        assert!(clean_canvas(r#"<select><option><b>bold</b></option></select>"#).is_err());
        assert!(clean_canvas(r#"<select><textarea>t</textarea></select>"#).is_err());
        // NUL bytes match Rails Sanitize.clean.
        assert_eq!(clean_canvas("<p>a\0b</p>").unwrap(), "<p>ab</p>");
        assert_eq!(clean_canvas("<p title=\"a\0b\">x</p>").unwrap(), "<p title=\"a\u{fffd}b\">x</p>");
        // DiscussionEntry.sanitize_config drops id except on a.instructure_inline_media_comment.
        assert_eq!(
            clean_discussion_entry(r#"<p id="x"><a id="y" href="/c">hi</a><a id="media_comment_1" class="instructure_inline_media_comment video_comment" href="/m">v</a></p>"#).unwrap(),
            r#"<p><a href="/c">hi</a><a id="media_comment_1" class="instructure_inline_media_comment video_comment" href="/m">v</a></p>"#
        );
    }
}

#[cfg(test)]
mod clean_default_tests {
    use super::clean_default;

    /// Outputs from Rails' `Sanitize.clean` (rust/scripts/user-content/sanitize_oracle.rb).
    #[test]
    fn matches_rails_sanitize_clean() {
        for (input, want) in [
            ("<p>Hello <b>world</b></p>", " Hello world "),
            ("a<br>b", "a b"),
            ("<div>x</div><div>y</div>", " x  y "),
            ("<script>alert(1)</script>ok", "ok"),
            ("1 &lt; 2 &amp; 3 > 2", "1 &lt; 2 &amp; 3 &gt; 2"),
            ("<p>café&nbsp;bar</p>", " café&nbsp;bar "),
            ("<ul><li>one</li><li>two</li></ul>", "  one  two  "),
            ("<a href=\"x\">link</a> \"quoted\" 'single'", "link \"quoted\" 'single'"),
            ("<p></p>text", " text"),
            ("<style>p{}</style><iframe>x</iframe>z", "z"),
            ("<img src=x>pic", "pic"),
            ("<p>Outcome <em>desc</em><br/>line2</p>\n<p>more</p>", " Outcome desc line2 \n more "),
        ] {
            assert_eq!(clean_default(input).unwrap(), want, "input: {input:?}");
        }
    }
}
