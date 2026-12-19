//! `Pygments.highlight(code, lexer: "html")` from pygments.rb 4.0.0, which
//! runs Pygments 2.19.2's `HtmlLexer` through the default `HtmlFormatter`.
//!
//! The lexer is `pygments/lexers/html.py`'s `HtmlLexer` state machine with
//! each rule's regex written as a matcher. Its `<script>` and `<style>` rules
//! hand their content to the JavaScript and CSS lexers, which are not ported:
//! a block that reaches them is an error, never a silent difference.

use std::fmt;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tok {
    Text,
    Whitespace,
    Error,
    Punctuation,
    Tag,
    Attribute,
    Entity,
    Operator,
    String,
    CommentPreproc,
    CommentMultiline,
}

impl Tok {
    /// `HtmlFormatter`'s css class (`STANDARD_TYPES`); Text has none.
    fn class(self) -> &'static str {
        match self {
            Tok::Text => "",
            Tok::Whitespace => "w",
            Tok::Error => "err",
            Tok::Punctuation => "p",
            Tok::Tag => "nt",
            Tok::Attribute => "na",
            Tok::Entity => "ni",
            Tok::Operator => "o",
            Tok::String => "s",
            Tok::CommentPreproc => "cp",
            Tok::CommentMultiline => "cm",
        }
    }
}

#[derive(Debug)]
pub struct Unsupported(pub &'static str);

impl fmt::Display for Unsupported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the Pygments {} lexer is not ported (embedded in an html code block)", self.0)
    }
}

impl std::error::Error for Unsupported {}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Root,
    Tag,
    Attr,
}

/// Python `re`'s `\s` on str (`str.isspace`).
fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

/// Python `re`'s `\w` on str.
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Byte length of the longest run at the start of `s` whose chars satisfy `f`.
fn run(s: &str, f: impl Fn(char) -> bool) -> usize {
    s.char_indices().find(|&(_, c)| !f(c)).map_or(s.len(), |(i, _)| i)
}

/// `prefix(.*?)suffix` with DOTALL at the start of `s`: the match length.
fn delimited(s: &str, prefix: &str, suffix: &str) -> Option<usize> {
    let rest = s.get(..prefix.len()).filter(|p| p.eq_ignore_ascii_case(prefix)).map(|_| &s[prefix.len()..])?;
    rest.find(suffix).map(|i| prefix.len() + i + suffix.len())
}

/// `(<)(\s*)(NAME)` where NAME is matched by `name` (returns its length).
fn open_tag(s: &str, name: impl Fn(&str) -> usize) -> Option<[usize; 3]> {
    if !s.starts_with('<') {
        return None;
    }
    let ws = run(&s[1..], is_space);
    let n = name(&s[1 + ws..]);
    (n > 0).then_some([1, ws, n])
}

fn literal_ci(lit: &'static str) -> impl Fn(&str) -> usize {
    move |s: &str| if s.get(..lit.len()).is_some_and(|p| p.eq_ignore_ascii_case(lit)) { lit.len() } else { 0 }
}

fn tag_name(s: &str) -> usize {
    run(s, |c| is_word(c) || matches!(c, ':' | '.' | '-'))
}

fn attr_name(s: &str) -> usize {
    run(s, |c| is_word(c) || matches!(c, ':' | '-'))
}

/// The lexer's tokens for `text` (already preprocessed).
fn lex(text: &str) -> Result<Vec<(Tok, &str)>, Unsupported> {
    let mut out = vec![];
    let mut stack = vec![State::Root];
    let mut pos = 0;
    while pos < text.len() {
        let s = &text[pos..];
        let state = *stack.last().unwrap();
        match state {
            State::Root => {
                let n = run(s, |c| c != '<' && c != '&');
                if n > 0 {
                    emit(&mut out, &mut pos, &[(Tok::Text, n)], text);
                    continue;
                }
                if s.starts_with('&') {
                    let body = &s[1..];
                    let end = body.char_indices().find(|&(_, c)| c == ';' || is_space(c));
                    if let Some((i, ';')) = end {
                        emit(&mut out, &mut pos, &[(Tok::Entity, i + 2)], text);
                        continue;
                    }
                }
                if let Some(n) = delimited(s, "<![CDATA[", "]]>") {
                    emit(&mut out, &mut pos, &[(Tok::CommentPreproc, n)], text);
                    continue;
                }
                if let Some(n) = delimited(s, "<!--", "-->") {
                    emit(&mut out, &mut pos, &[(Tok::CommentMultiline, n)], text);
                    continue;
                }
                if let Some(n) = delimited(s, "<?", "?>") {
                    emit(&mut out, &mut pos, &[(Tok::CommentPreproc, n)], text);
                    continue;
                }
                if s.starts_with("<!") {
                    if let Some(i) = s[2..].find('>') {
                        emit(&mut out, &mut pos, &[(Tok::CommentPreproc, i + 3)], text);
                        continue;
                    }
                }
                if open_tag(s, literal_ci("script")).is_some() {
                    return Err(Unsupported("JavaScript"));
                }
                if open_tag(s, literal_ci("style")).is_some() {
                    return Err(Unsupported("CSS"));
                }
                if let Some([a, b, c]) = open_tag(s, tag_name) {
                    emit(&mut out, &mut pos, &[(Tok::Punctuation, a), (Tok::Text, b), (Tok::Tag, c)], text);
                    stack.push(State::Tag);
                    continue;
                }
                // (<)(\s*)(/)(\s*)([\w:.-]+)(\s*)(>)
                if let Some(lens) = close_tag(s) {
                    let toks = [Tok::Punctuation, Tok::Text, Tok::Punctuation, Tok::Text, Tok::Tag, Tok::Text, Tok::Punctuation];
                    let parts: Vec<_> = toks.into_iter().zip(lens).collect();
                    emit(&mut out, &mut pos, &parts, text);
                    continue;
                }
            }
            State::Tag => {
                let n = run(s, is_space);
                if n > 0 {
                    emit(&mut out, &mut pos, &[(Tok::Text, n)], text);
                    continue;
                }
                // ([\w:-]+\s*)(=)(\s*)
                let name = attr_name(s);
                if name > 0 {
                    let ws = run(&s[name..], is_space);
                    if s[name + ws..].starts_with('=') {
                        let ws2 = run(&s[name + ws + 1..], is_space);
                        emit(&mut out, &mut pos, &[(Tok::Attribute, name + ws), (Tok::Operator, 1), (Tok::Text, ws2)], text);
                        stack.push(State::Attr);
                    } else {
                        emit(&mut out, &mut pos, &[(Tok::Attribute, name)], text);
                    }
                    continue;
                }
                // (/?)(\s*)(>)
                let slash = usize::from(s.starts_with('/'));
                let ws = run(&s[slash..], is_space);
                if s[slash + ws..].starts_with('>') {
                    emit(&mut out, &mut pos, &[(Tok::Punctuation, slash), (Tok::Text, ws), (Tok::Punctuation, 1)], text);
                    pop(&mut stack);
                    continue;
                }
            }
            State::Attr => {
                let quoted = ['"', '\''].into_iter().find_map(|q| {
                    s.strip_prefix(q).and_then(|r| r.find(q)).map(|i| i + 2)
                });
                let n = quoted.unwrap_or_else(|| run(s, |c| !is_space(c) && c != '>'));
                if n > 0 {
                    emit(&mut out, &mut pos, &[(Tok::String, n)], text);
                    pop(&mut stack);
                    continue;
                }
            }
        }
        // No rule matched: a newline resets to root, anything else is an Error.
        let c = s.chars().next().unwrap();
        if c == '\n' {
            stack = vec![State::Root];
            emit(&mut out, &mut pos, &[(Tok::Whitespace, 1)], text);
        } else {
            emit(&mut out, &mut pos, &[(Tok::Error, c.len_utf8())], text);
        }
    }
    Ok(out)
}

/// Emits consecutive groups of `parts` (empty ones skipped, as in bygroups).
fn emit<'a>(out: &mut Vec<(Tok, &'a str)>, pos: &mut usize, parts: &[(Tok, usize)], text: &'a str) {
    for &(t, n) in parts {
        if n > 0 {
            out.push((t, &text[*pos..*pos + n]));
        }
        *pos += n;
    }
}

fn pop(stack: &mut Vec<State>) {
    if stack.len() > 1 {
        stack.pop();
    }
}

fn close_tag(s: &str) -> Option<[usize; 7]> {
    let mut i = 0;
    s.starts_with('<').then_some(())?;
    i += 1;
    let ws1 = run(&s[i..], is_space);
    i += ws1;
    s[i..].starts_with('/').then_some(())?;
    i += 1;
    let ws2 = run(&s[i..], is_space);
    i += ws2;
    let name = tag_name(&s[i..]);
    (name > 0).then_some(())?;
    i += name;
    let ws3 = run(&s[i..], is_space);
    i += ws3;
    s[i..].starts_with('>').then_some([1, ws1, 1, ws2, name, ws3, 1])
}

/// `Lexer._preprocess_lexer_input` with the default options.
fn preprocess(code: &str) -> String {
    let code = code.strip_prefix('\u{feff}').unwrap_or(code);
    let code = code.replace("\r\n", "\n").replace('\r', "\n");
    let mut code = code.trim_matches('\n').to_string();
    if !code.ends_with('\n') {
        code.push('\n');
    }
    code
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// `HtmlFormatter._format_lines` (no line numbers, no anchors), joined.
fn format_lines(tokens: &[(Tok, &str)]) -> String {
    let mut out = String::new();
    let mut lspan = String::new();
    let mut line = String::new();
    let close = |span: &str| if span.is_empty() { "" } else { "</span>" };
    for &(tok, value) in tokens {
        let cspan = match tok.class() {
            "" => String::new(),
            c => format!("<span class=\"{c}\">"),
        };
        let escaped = escape(value);
        let parts: Vec<&str> = escaped.split('\n').collect();
        let (last, full) = parts.split_last().unwrap();
        for part in full {
            if !line.is_empty() {
                if lspan != cspan && !part.is_empty() {
                    line += close(&lspan);
                    line += &cspan;
                    line += part;
                    line += close(&cspan);
                } else {
                    line += part;
                    line += close(&lspan);
                }
                line.push('\n');
                out += &line;
                line.clear();
            } else if !part.is_empty() {
                out += &cspan;
                out += part;
                out += close(&cspan);
                out.push('\n');
            } else {
                out.push('\n');
            }
        }
        if !line.is_empty() && !last.is_empty() {
            if lspan != cspan {
                line += close(&lspan);
                line += &cspan;
                line += last;
                lspan = cspan;
            } else {
                line += last;
            }
        } else if !last.is_empty() {
            line = format!("{cspan}{last}");
            lspan = cspan;
        }
    }
    if !line.is_empty() {
        line += close(&lspan);
        line.push('\n');
        out += &line;
    }
    out
}

/// `Pygments.highlight(code, lexer: "html")`; empty code is returned as is,
/// and pygments.rb `rstrip`s the formatter's output.
pub fn highlight_html(code: &str) -> Result<String, Unsupported> {
    if code.is_empty() {
        return Ok(String::new());
    }
    let text = preprocess(code);
    let tokens = lex(&text)?;
    Ok(format!("<div class=\"highlight\"><pre><span></span>{}</pre></div>", format_lines(&tokens)))
}

#[cfg(test)]
mod tests {
    use super::highlight_html;

    #[test]
    fn highlights_like_pygments() {
        assert_eq!(
            highlight_html("\n<div class=\"a b\">\n  x &amp; y\n</div>\n").unwrap(),
            "<div class=\"highlight\"><pre><span></span><span class=\"p\">&lt;</span><span class=\"nt\">div</span> \
             <span class=\"na\">class</span><span class=\"o\">=</span><span class=\"s\">&quot;a b&quot;</span>\
             <span class=\"p\">&gt;</span>\n  x <span class=\"ni\">&amp;amp;</span> y\n\
             <span class=\"p\">&lt;/</span><span class=\"nt\">div</span><span class=\"p\">&gt;</span>\n</pre></div>"
        );
    }

    #[test]
    fn script_needs_the_javascript_lexer() {
        assert!(highlight_html("<script>x</script>").is_err());
    }
}
