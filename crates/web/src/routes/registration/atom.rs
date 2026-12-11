//! `AtomFeedHelper.render_xml`: `RSS::Maker.make("atom")`, reparsed with
//! `Nokogiri::XML` and printed again with `to_s`.
//!
//! The reparse is what the output shows. libxml2 normalizes line ends (a
//! `\r\n` or `\r` becomes `\n`; in an attribute, every `\r\n`, `\r`, `\n` and
//! `\t` becomes a space) and prints `"` in text as is. A character XML
//! forbids (a C0 control other than tab, newline and return; U+FFFE; U+FFFF)
//! is an error that its recovery mode survives: text drops the character, an
//! attribute holds U+FFFD for a control (U+FFFE and U+FFFF stay), and from
//! then on every entity reference in text (`&amp;`, `&lt;`, `&gt;` and the
//! `&quot;` RSS::Maker writes) is dropped. Attributes keep theirs. Text that
//! ends up empty prints as a self-closing element. Probed on the Rails test
//! server (rss 0.3.2, w22-accounts LOG).

use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use chrono::NaiveDateTime;

use crate::api::Fallback;
use crate::routes::calendar::tz::CalTz;

/// One `to_atom` hash. `None` for an author or content is the nil that makes
/// RSS::Maker raise `NotSetError`.
pub(crate) struct Entry {
    pub title: String,
    pub author: Option<String>,
    pub content: Option<String>,
    pub id: String,
    pub link: String,
    pub published: NaiveDateTime,
    pub updated: NaiveDateTime,
    /// `CalendarEvent` and `ConversationMessage` pass `.utc` times: `Z` in any zone.
    pub utc: bool,
}

/// The feed's own fields.
pub(crate) struct Feed<'a> {
    pub title: &'a str,
    pub link: &'a str,
    /// `id:`, else the link.
    pub id: Option<&'a str>,
    pub now: NaiveDateTime,
    pub zone: &'a CalTz,
}

/// An entry with a nil author name or content: Rails raises
/// `RSS::NotSetError` ("required variables of maker.item.author are not
/// set: name"), and its 500 page carries the feed's user and the atom
/// content type, which the shared error page doesn't model. Rails answers it.
fn not_set() -> Fallback {
    Fallback("atom entry without an author name or content")
}

fn forbidden(c: char) -> bool {
    ((c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r')) || c == '\u{FFFE}' || c == '\u{FFFF}'
}

/// The document as libxml2 prints it back, built in document order.
struct Doc {
    out: String,
    /// A forbidden character came earlier in the document.
    error: bool,
}

impl Doc {
    /// `<tag>text</tag>` (or `<tag/>`), after `indent`.
    fn elem(&mut self, indent: &str, tag: &str, open_attrs: &str, text: &str) {
        let mut body = String::with_capacity(text.len());
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    body.push('\n');
                }
                c if forbidden(c) => self.error = true,
                '&' | '<' | '>' | '"' if self.error => {}
                '&' => body.push_str("&amp;"),
                '<' => body.push_str("&lt;"),
                '>' => body.push_str("&gt;"),
                c => body.push(c),
            }
        }
        if body.is_empty() {
            self.out.push_str(&format!("{indent}<{tag}{open_attrs}/>\n"));
        } else {
            self.out.push_str(&format!("{indent}<{tag}{open_attrs}>{body}</{tag}>\n"));
        }
    }

    /// An attribute value, escaped as libxml2 prints it.
    fn attr(&mut self, value: &str) -> String {
        let mut out = String::with_capacity(value.len());
        let mut chars = value.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    out.push(' ');
                }
                '\n' | '\t' => out.push(' '),
                '\u{FFFE}' | '\u{FFFF}' => {
                    self.error = true;
                    out.push(c);
                }
                c if forbidden(c) => {
                    self.error = true;
                    out.push('\u{FFFD}');
                }
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                c => out.push(c),
            }
        }
        out
    }

    fn raw(&mut self, s: &str) {
        self.out.push_str(s);
    }
}

/// The feed's XML, or `NotSetError` for an entry with a nil author or content.
pub(crate) fn render_xml(feed: &Feed, entries: &[Entry]) -> Result<String, Fallback> {
    for e in entries {
        if e.author.is_none() {
            return Err(not_set());
        }
        if e.content.is_none() {
            return Err(not_set());
        }
    }
    let zone_stamp = |t: NaiveDateTime| crate::page::env_helpers::iso8601_in(feed.zone, t);
    let utc_stamp = |t: NaiveDateTime| crate::page::env_helpers::iso8601_in(&CalTz::utc(), t);
    let mut d = Doc {
        out: String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<feed xmlns=\"http://www.w3.org/2005/Atom\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n  <author>\n    <name>canvas-lms</name>\n  </author>\n",
        ),
        error: false,
    };
    d.elem("  ", "id", "", feed.id.unwrap_or(feed.link));
    let href = d.attr(feed.link);
    d.raw(&format!("  <link href=\"{href}\" rel=\"self\"/>\n"));
    d.elem("  ", "title", "", feed.title);
    d.raw(&format!("  <updated>{}</updated>\n", zone_stamp(feed.now)));
    for e in entries {
        let st = |t| if e.utc { utc_stamp(t) } else { zone_stamp(t) };
        d.raw("  <entry>\n    <author>\n");
        d.elem("      ", "name", "", e.author.as_deref().unwrap_or_default());
        d.raw("    </author>\n");
        d.elem("    ", "content", " type=\"html\"", e.content.as_deref().unwrap_or_default());
        d.elem("    ", "id", "", &e.id);
        let href = d.attr(&e.link);
        d.raw(&format!("    <link href=\"{href}\"/>\n"));
        d.raw(&format!("    <published>{}</published>\n", st(e.published)));
        d.elem("    ", "title", "", &e.title);
        d.raw(&format!("    <updated>{}</updated>\n", st(e.updated)));
        d.raw(&format!("    <dc:date>{}</dc:date>\n  </entry>\n", st(e.updated)));
    }
    d.raw(&format!("  <dc:date>{}</dc:date>\n</feed>\n", zone_stamp(feed.now)));
    Ok(d.out)
}

/// `render plain:` of the XML with the Atom content type, after
/// `cache_buster`'s no-cache headers.
pub(crate) fn response(xml: String) -> Response {
    let mut res = xml.into_response();
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/atom+xml; charset=utf-8"));
    crate::routes::auth::login_redirect::no_cache(res)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(f: impl FnOnce(&mut Doc)) -> String {
        let mut d = Doc { out: String::new(), error: false };
        f(&mut d);
        d.out
    }

    #[test]
    fn entity_refs_drop_after_an_error() {
        // Rails: "a & b\u0001 & c" => "a &amp; b  c"; the next title "a&b" => "ab"
        let out = doc(|d| {
            d.elem("", "t", "", "a & b\u{1} & c");
            d.elem("", "t", "", "a&b");
        });
        assert_eq!(out, "<t>a &amp; b  c</t>\n<t>ab</t>\n");
    }

    #[test]
    fn line_ends_and_quotes() {
        // Rails: "a\r\nb\rc" => "a\nb\nc"; text `c"q'` stays
        let out = doc(|d| d.elem("", "t", "", "a\r\nb\rc\"q'"));
        assert_eq!(out, "<t>a\nb\nc\"q'</t>\n");
    }

    #[test]
    fn attributes_keep_refs_and_mark_controls() {
        // Rails: href "http://a/b?c=1&d=\u0001x" => "http://a/b?c=1&amp;d=\u{FFFD}x", and later text loses refs
        let out = doc(|d| {
            let a = d.attr("http://a/b?c=1&d=\u{1}x\r\n\t\"");
            d.raw(&a);
            d.elem("", "t", "", "x&y");
        });
        assert_eq!(out, "http://a/b?c=1&amp;d=\u{FFFD}x  &quot;<t>xy</t>\n");
    }

    #[test]
    fn empty_text_self_closes() {
        assert_eq!(doc(|d| d.elem("", "content", " type=\"html\"", "\u{1}")), "<content type=\"html\"/>\n");
    }
}
