//! HtmlTextHelper#format_message(text).first. Find URLs on the original
//! text so the HTML escaping of adjacent text cannot change the matches.

use std::fmt::Write;
use std::sync::LazyLock;

use regex::Regex;

use crate::redirect::html_escape;

// twitter-text 3.1.0 lib/assets/tld_lib.yml, country and generic names.
// Prefer longer suffixes because the end assertion is checked separately.
static DOMAIN: LazyLock<Regex> = LazyLock::new(|| {
    let mut names: Vec<_> = include_str!("twitter_tlds.txt")
        .split_whitespace()
        .collect();
    names.sort_by_key(|s| std::cmp::Reverse(s.len()));
    let letter = r"[^\s\p{Cc}\p{Cf}[:punct:]\u{fffe}\u{ffff}]";
    let sub = format!(r"{letter}(?:[_\-\w]*{letter})?\.");
    let name = format!(r"{letter}(?:(?:{letter}|-)*{letter})?\.");
    Regex::new(&format!(
        r"(?i)(https?://)?((?:{sub})*{name}(?:xn--[0-9a-z]+|{}))",
        names.join("|")
    ))
    .expect("URL domains")
});

static SUFFIX: LazyLock<Regex> = LazyLock::new(|| {
    let letters = r"a-z0-9\p{Cyrillic}\p{Latin}\u{0300}-\u{036f}";
    let path = format!(r"[{letters}!*';:=+,.$/%#\[\]\p{{Pd}}_~&|@]");
    let group = format!(r"\((?:{path}+|{path}*\({path}+\){path}*)\)");
    let end = format!(r"[{letters}=_#/+\-]");
    let query = r"\?[a-z0-9!?*'();:&=+$/%#\[\]\-_.,~|@]*[a-z0-9_&=#/\-]";
    Regex::new(&format!(
        r"(?i)\A(?::[0-9]+)?(/(?:(?:{path}|{group})*(?:{end}|{group}))?)?(?:{query})?"
    ))
    .expect("URL paths")
});

fn linkify(text: &str) -> String {
    if !text.contains('.') {
        return html_escape(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for caps in DOMAIN.captures_iter(text) {
        let whole = caps.get(0).unwrap();
        let mut start = whole.start();
        let mut end = whole.end();
        if start < cursor
            || text[end..].starts_with(|c: char| c.is_ascii_alphanumeric() || "@+-".contains(c))
        {
            continue;
        }
        let explicit = caps.get(1).is_some();
        if let Some(prev) = text[..start].chars().next_back()
            && (prev.is_ascii_alphanumeric()
                || "@＠$#＃".contains(prev)
                || (!explicit && "-_./".contains(prev)))
        {
            continue;
        }
        let domain = &caps[2];
        if !explicit {
            // With no protocol the extractor keeps only the Latin part.
            static LATIN: LazyLock<Regex> = LazyLock::new(|| {
                Regex::new(r"(?i)(?:[a-z0-9_\-\p{Latin}\u{0300}-\u{036f}]+\.)+[^.]+\z").unwrap()
            });
            let Some(ascii) = LATIN.find(domain) else {
                continue;
            };
            start += ascii.start();
        }
        let rest = &text[end..];
        if explicit
            && domain.eq_ignore_ascii_case("t.co")
            && rest.starts_with('/')
            && rest[1..].starts_with(|c: char| c.is_ascii_alphanumeric())
        {
            let slug = rest[1..]
                .bytes()
                .take_while(u8::is_ascii_alphanumeric)
                .count();
            if slug > 40 {
                continue;
            }
            end += slug + 1;
        } else if let Some(suffix) = SUFFIX.captures(rest) {
            if explicit || suffix.get(1).is_some() {
                end += suffix[0].len();
            }
        }
        let url = &text[start..end];
        if url == "linkplaceholder.example.com"
            || url.chars().count() + if explicit { 0 } else { 8 } > 4096
        {
            continue;
        }
        out.push_str(&html_escape(&text[cursor..start]));
        let scheme = if url.starts_with("https://") || url.starts_with("http://") {
            ""
        } else {
            "http://"
        };
        let href = html_escape(&url.replace('\'', "%27"));
        let _ = write!(out, "<a href='{scheme}{href}'>{}</a>", html_escape(url));
        cursor = end;
    }
    out.push_str(&html_escape(&text[cursor..]));
    out
}

pub fn format_message(s: &str, locale: &str) -> String {
    let msg = linkify(s).replace("\r\n", "\n").replace('\n', "<br/>\r\n");
    let mut lines: Vec<&str> = msg.split('\n').collect();
    while lines.last() == Some(&"") {
        lines.pop();
    }
    let clump = |q: &[&str]| {
        format!(
            "<div class='quoted_text_holder'><a href='#' class='show_quoted_text_link'>{}</a><div class='quoted_text' style='display: none;'>{}</div></div>",
            html_escape(&crate::i18n::t(locale, "lib.text_helper.quoted_text_toggle", "show quoted text", &[])),
            q.join("\n")
        )
    };
    let mut out: Vec<String> = Vec::new();
    let mut quote: Vec<&str> = Vec::new();
    for line in lines {
        if line.starts_with("&gt;") || line.starts_with('>') {
            quote.push(line);
        } else {
            if !quote.is_empty() {
                out.push(clump(&quote));
                quote.clear();
            }
            out.push(line.to_string());
        }
    }
    if !quote.is_empty() {
        out.push(clump(&quote));
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    fn format_message(s: &str) -> String {
        super::format_message(s, "en")
    }

    #[test]
    fn profile_links() {
        assert_eq!(
            format_message("go to example.org, <b> & a@site.com"),
            "go to <a href='http://example.org'>example.org</a>, &lt;b&gt; &amp; a@site.com"
        );
        assert_eq!(
            format_message("https://a.io/a'b?q=x&v=2."),
            "<a href='https://a.io/a%27b?q=x&amp;v=2'>https://a.io/a&#39;b?q=x&amp;v=2</a>."
        );
        assert_eq!(
            format_message("http://t.co/foo/bar"),
            "<a href='http://t.co/foo'>http://t.co/foo</a>/bar"
        );
        assert_eq!(
            format_message("π 😊\n> ok"),
            "π 😊<br/>\r\n<div class='quoted_text_holder'><a href='#' class='show_quoted_text_link'>show quoted text</a><div class='quoted_text' style='display: none;'>&gt; ok</div></div>"
        );
    }
}
