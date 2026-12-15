//! Port of `HtmlTextHelper#html_to_text` (no options): the plain-text
//! rendering Canvas puts in iCal `DESCRIPTION`s and notification bodies.
//!
//! Ruby parses with libxml's HTML4 parser (`Nokogiri::HTML.fragment`); this
//! walks html5ever's tree instead, so markup where the two parsers build
//! different trees (tables, forms, blocks nested in inline elements or
//! paragraphs, raw-text elements with content) is refused.

use crate::Unsupported;
use crate::dom::{Dom, Id, Kind};

/// Elements libxml's `html40ElementTable` describes as block
/// (`ElementDescription#block?`); every other name, HTML5 ones included,
/// has no description there and is not block.
const BLOCK: &[&str] = &[
    "address", "area", "base", "blockquote", "body", "caption", "center", "col", "colgroup", "dd",
    "dir", "div", "dl", "dt", "fieldset", "form", "frame", "frameset", "h1", "h2", "h3", "h4",
    "h5", "h6", "head", "hr", "html", "isindex", "legend", "li", "link", "menu", "meta",
    "noframes", "noscript", "ol", "optgroup", "option", "p", "param", "pre", "style", "table",
    "tbody", "td", "tfoot", "th", "thead", "title", "tr", "ul",
];

/// Elements whose tree or text the two parsers build differently.
const REFUSED: &[&str] = &[
    "table", "tbody", "thead", "tfoot", "tr", "td", "th", "caption", "col", "colgroup", "form",
    "fieldset", "legend", "select", "option", "optgroup", "textarea", "frameset", "frame", "head",
    "title", "meta", "base", "style", "noscript", "noframes", "isindex", "template", "plaintext",
    "xmp", "listing", "noembed", "button", "math", "svg",
];

/// Elements html5ever reads as raw text; libxml parses their content as markup.
const RAW_TEXT: &[&str] = &["iframe", "script", "textarea", "title", "style", "xmp", "noembed"];

/// `html_to_text(html)`.
pub fn html_to_text(html: &str) -> Result<String, Unsupported> {
    if html.chars().all(ruby_space) {
        return Ok(String::new());
    }
    let dom = Dom::parse_bounded(html)?;
    check(&dom, dom.body, false)?;
    Ok(render(&dom))
}

/// Calendar feeds also accept tables, forms and foreign markup. Walk the
/// parsed fragment with the same HTML4 block and whitespace rules.
pub fn calendar_text(html: &str) -> Result<String, Unsupported> {
    let dom = Dom::parse_bounded(&format!("<body>{html}"))?;
    Ok(render(&dom))
}

fn render(dom: &Dom) -> String {
    let mut text = String::new();
    for &kid in &dom.node(dom.body).children {
        text.push_str(&node_text(dom, kid, false));
    }
    normalize(&text)
}

fn check(dom: &Dom, id: Id, in_inline_or_p: bool) -> Result<(), Unsupported> {
    for &kid in &dom.node(id).children {
        let Some(el) = dom.element(kid) else { continue };
        if el.prefix.is_some() {
            return Err(Unsupported("html_to_text foreign element"));
        }
        let name = el.name.as_str();
        if REFUSED.contains(&name) {
            return Err(Unsupported("html_to_text element libxml parses differently"));
        }
        let block = BLOCK.contains(&name);
        if block && in_inline_or_p {
            return Err(Unsupported("html_to_text block inside inline"));
        }
        if RAW_TEXT.contains(&name) && !dom.text(kid).chars().all(ruby_space) {
            return Err(Unsupported("html_to_text raw text element content"));
        }
        check(dom, kid, in_inline_or_p || !block || name == "p")?;
    }
    Ok(())
}

fn node_text(dom: &Dom, id: Id, pre: bool) -> String {
    let el = match &dom.node(id).kind {
        Kind::Text(t) => return if pre { t.clone() } else { squash_space(t) },
        Kind::Comment(_) => return String::new(),
        Kind::Element(el) => el,
    };
    let name = el.name.as_str();
    let children = |pre: bool| -> String {
        dom.node(id).children.iter().map(|&c| node_text(dom, c, pre)).collect()
    };
    let text = match name {
        "link" | "script" => String::new(),
        "pre" => children(true),
        "img" => match dom.attr(id, "src") {
            Some(src) => match dom.attr(id, "alt") {
                Some(alt) => format!("[{alt}] ({src})"),
                None => src.to_string(),
            },
            None => String::new(),
        },
        "br" => "\n".to_string(),
        _ => {
            let sub = children(pre);
            match name {
                "a" => match dom.attr(id, "href") {
                    Some(href) if href == sub => sub,
                    Some(href) => format!("[{sub}] ({href})"),
                    None => sub,
                },
                "h1" => banner(&sub, '*', false),
                "h2" => banner(&sub, '-', false),
                "h3" | "h4" | "h5" | "h6" => banner(&sub, '-', true),
                "li" => format!("* {sub}"),
                _ => sub,
            }
        }
    };
    if BLOCK.contains(&name) {
        format!("\n\n{text}\n\n")
    } else {
        text
    }
}

/// `banner(text, char:, underline:)` with no `line_width`.
fn banner(text: &str, ch: char, underline: bool) -> String {
    if text.is_empty() {
        return String::new();
    }
    let width = text
        .split_inclusive('\n')
        .map(|l| ruby_strip(l).chars().count())
        .max()
        .unwrap_or(0);
    let line: String = std::iter::repeat_n(ch, width).collect();
    if underline {
        format!("{text}\n{line}")
    } else {
        format!("{line}\n{text}\n{line}")
    }
}

/// Ruby's `\s`: space, `\t`, `\n`, `\v`, `\f`, `\r`.
fn ruby_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\u{b}' | '\u{c}' | '\r')
}

/// `text.gsub(/\s+/, " ")`.
fn squash_space(t: &str) -> String {
    let mut out = String::with_capacity(t.len());
    let mut in_space = false;
    for c in t.chars() {
        if ruby_space(c) {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(c);
            in_space = false;
        }
    }
    out
}

/// Ruby `String#strip`: whitespace and NUL.
fn ruby_strip(s: &str) -> &str {
    s.trim_matches(|c| ruby_space(c) || c == '\0')
}

/// The `squeeze!`/`gsub!`/`strip!` tail of `html_to_text`.
fn normalize(text: &str) -> String {
    // squeeze!(" ")
    let mut s = String::with_capacity(text.len());
    let mut prev_space = false;
    for c in text.chars() {
        if c == ' ' && prev_space {
            continue;
        }
        prev_space = c == ' ';
        s.push(c);
    }
    // gsub!(/\r\n?/, "\n")
    let s = s.replace("\r\n", "\n").replace('\r', "\n");
    // gsub!(/\n +/, "\n") and gsub!(/ +\n/, "\n"): spaces are single after squeeze
    let s = s.replace("\n ", "\n").replace(" \n", "\n");
    // gsub!(/\n\n\n+/, "\n\n")
    let mut out = String::with_capacity(s.len());
    let mut newlines = 0;
    for c in s.chars() {
        if c == '\n' {
            newlines += 1;
            if newlines <= 2 {
                out.push(c);
            }
        } else {
            newlines = 0;
            out.push(c);
        }
    }
    ruby_strip(&out).to_string()
}

#[cfg(test)]
mod tests {
    use super::html_to_text;

    fn t(html: &str) -> String {
        html_to_text(html).unwrap()
    }

    #[test]
    fn matches_ruby_html_to_text() {
        assert_eq!(t("<p>Welcome to <b>Feed 101</b>!</p>"), "Welcome to Feed 101!");
        assert_eq!(t("secret stuff here"), "secret stuff here");
        assert_eq!(t(""), "");
        assert_eq!(t("<p>a</p> <p>b</p>"), "a\n\nb");
        assert_eq!(t("a<br>b"), "a\nb");
        assert_eq!(t("<a href=\"/x\">link</a>"), "[link] (/x)");
        assert_eq!(t("<a href=\"/x\">/x</a>"), "/x");
        assert_eq!(t("<img src=\"/i.png\" alt=\"pic\">"), "[pic] (/i.png)");
        assert_eq!(t("<h1>Title</h1>body"), "*****\nTitle\n*****\n\nbody");
        assert_eq!(t("<ul><li>one</li><li>two</li></ul>"), "* one\n\n* two");
        assert_eq!(t("x &amp; y"), "x & y");
        assert!(html_to_text("<table><tr><td>x</td></tr></table>").is_err());
        assert!(html_to_text("<span><div>x</div></span>").is_err());
    }
}
