//! `Mustache.render(template, hash)` from the mustache 1.1.2 gem, for the
//! tags a styleguide template uses: variables (`{{x}}`, `{{{x}}}`,
//! `{{&x}}`), sections (`{{#x}}`, `{{^x}}`, `{{/x}}`) and comments. Partials
//! and delimiter changes are errors. Standalone-line handling follows the
//! gem's parser, including its quirks.

use std::collections::HashMap;

pub enum Value {
    Nil,
    Str(String),
    List(Vec<Context>),
}

pub type Context = HashMap<&'static str, Value>;

enum Node {
    Static(String),
    Var { name: String, escape: bool },
    Section { name: String, inverted: bool, body: Vec<Node> },
}

/// `ALLOWED_CONTENT = /(\w|[?!\/.-])*/`
fn allowed(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '?' | '!' | '/' | '.' | '-')
}

/// `\s` in a Ruby regexp.
fn ruby_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r')
}

fn parse(src: &str) -> Result<Vec<Node>, String> {
    // Each open section: (name, nodes collected so far in the parent).
    let mut stack: Vec<(String, bool, Vec<Node>)> = vec![];
    let mut result: Vec<Node> = vec![];
    let mut pos = 0;
    while pos < src.len() {
        let start_of_line = pos == 0 || src.as_bytes()[pos - 1] == b'\n';
        let padding = src[pos..].bytes().take_while(|b| *b == b' ' || *b == b'\t').count();
        if !src[pos + padding..].starts_with("{{") {
            // scan_text: up to the earliest match of `(^[ \t]*)?{{` (none at pos).
            let bytes = src.as_bytes();
            let next = (pos + 1..src.len())
                .find(|&p| {
                    let pad = if bytes[p - 1] == b'\n' {
                        bytes[p..].iter().take_while(|b| **b == b' ' || **b == b'\t').count()
                    } else {
                        0
                    };
                    bytes[p + pad..].starts_with(b"{{")
                })
                .unwrap_or(src.len());
            push_static(&mut result, &src[pos..next]);
            pos = next;
            continue;
        }
        let pad = &src[pos..pos + padding];
        if !start_of_line && !pad.is_empty() {
            push_static(&mut result, pad);
        }
        let mut i = pos + padding + 2;
        let ty = src[i..].chars().next().filter(|c| "#^/=!<>&{".contains(*c));
        if let Some(c) = ty {
            i += c.len_utf8();
        }
        i += src[i..].chars().take_while(|c| ruby_space(*c)).map(char::len_utf8).sum::<usize>();
        let content = if ty == Some('!') || ty == Some('=') {
            // scan_until_exclusive(/\s*!?}}/)
            let close = src[i..].find("}}").ok_or("Unclosed tag")? + i;
            let mut end = close;
            if ty.is_some_and(|t| src[..end].ends_with(t)) {
                end -= 1;
            }
            end = src[..end].trim_end_matches(ruby_space).len().max(i);
            let content = src[i..end].to_string();
            i = end;
            content
        } else {
            let n = src[i..].chars().take_while(|c| allowed(*c)).map(char::len_utf8).sum::<usize>();
            let content = src[i..i + n].to_string();
            i += n;
            content
        };
        if content.is_empty() {
            return Err("Illegal content in tag".into());
        }
        i += src[i..].chars().take_while(|c| ruby_space(*c)).map(char::len_utf8).sum::<usize>();
        let balance = match ty {
            Some('{') => Some('}'),
            other => other,
        };
        if let Some(b) = balance {
            if src[i..].starts_with(b) {
                i += b.len_utf8();
            }
        }
        if !src[i..].starts_with("}}") {
            return Err("Unclosed tag".into());
        }
        i += 2;
        let last_index = result.len();
        match ty {
            None | Some('&') | Some('{') => result.push(Node::Var { name: content, escape: ty.is_none() }),
            Some('#') | Some('^') => {
                stack.push((content, ty == Some('^'), std::mem::take(&mut result)));
            }
            Some('/') => {
                let (name, inverted, parent) = stack.pop().ok_or_else(|| format!("Closing unopened {content:?}"))?;
                if name != content {
                    return Err(format!("Unclosed section {name:?}"));
                }
                let body = std::mem::replace(&mut result, parent);
                result.push(Node::Section { name, inverted, body });
            }
            Some('!') => {}
            Some(c) => return Err(format!("unsupported mustache tag type {c:?}")),
        }
        // Standalone tags eat their line's newline; others keep the padding.
        if start_of_line && i < src.len() {
            let peek: String = src[i..].chars().take(2).collect();
            let skip_ws = matches!(ty, Some('#' | '^' | '/' | '<' | '>' | '=' | '!'));
            if peek.contains('\n') && skip_ws {
                if src[i..].starts_with('\n') {
                    i += 1;
                } else if src[i..].starts_with("\r\n") {
                    i += 2;
                }
            } else if !pad.is_empty() {
                // `prev.insert(last_index, ...)`: before the tag in the list
                // the tag went into (a section opener's parent).
                match ty {
                    Some('#' | '^') => stack.last_mut().unwrap().2.insert(last_index, Node::Static(pad.to_string())),
                    Some('/') => {
                        // the closing tag's padding was already folded into
                        // the section's raw text; the gem inserts it into the
                        // section body (prev), at the index it had then.
                        if let Some(Node::Section { body, .. }) = result.last_mut() {
                            body.insert(last_index.min(body.len()), Node::Static(pad.to_string()));
                        }
                    }
                    _ => result.insert(last_index, Node::Static(pad.to_string())),
                }
            }
        }
        pos = i;
    }
    if let Some((name, ..)) = stack.pop() {
        return Err(format!("Unclosed section {name:?}"));
    }
    Ok(result)
}

fn push_static(nodes: &mut Vec<Node>, s: &str) {
    if !s.is_empty() {
        nodes.push(Node::Static(s.to_string()));
    }
}

/// `CGI.escapeHTML`.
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

fn lookup<'a>(stack: &[&'a Context], name: &str) -> Option<&'a Value> {
    stack.iter().rev().find_map(|ctx| ctx.get(name))
}

fn render_nodes(nodes: &[Node], stack: &mut Vec<&Context>, out: &mut String) {
    for node in nodes {
        match node {
            Node::Static(s) => out.push_str(s),
            Node::Var { name, escape: esc } => {
                if let Some(Value::Str(s)) = lookup(stack, name) {
                    out.push_str(&if *esc { escape(s) } else { s.clone() });
                }
            }
            Node::Section { name, inverted, body } => {
                let value = lookup(stack, name);
                let empty = match value {
                    None | Some(Value::Nil) => true,
                    Some(Value::List(l)) => l.is_empty(),
                    Some(Value::Str(s)) => *inverted && s.is_empty(),
                };
                if *inverted {
                    if empty {
                        render_nodes(body, stack, out);
                    }
                    continue;
                }
                match value {
                    Some(Value::List(items)) => {
                        for item in items {
                            stack.push(item);
                            render_nodes(body, stack, out);
                            stack.pop();
                        }
                    }
                    Some(Value::Str(_)) => render_nodes(body, stack, out),
                    _ => {}
                }
            }
        }
    }
}

pub fn render(template: &str, data: &Context) -> Result<String, String> {
    let nodes = parse(template)?;
    let mut out = String::new();
    render_nodes(&nodes, &mut vec![data], &mut out);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(pairs: Vec<(&'static str, Value)>) -> Context {
        pairs.into_iter().collect()
    }

    #[test]
    fn renders_like_the_gem() {
        let data = ctx(vec![
            ("docs", Value::List(vec![
                ctx(vec![("id", Value::Str("a'b".into())), ("prose", Value::Str("<p>x</p>\n".into()))]),
                ctx(vec![("id", Value::Str("c".into())), ("prose", Value::Str("y".into()))]),
            ])),
            ("js", Value::Str("<js>".into())),
        ]);
        let tpl = "<h1>\n{{!-- note --}}\n\n<div>\n  {{#docs}}\n    <s class=\"{{id}}\">{{{prose}}}</s>\n  {{/docs}}\n</div>\n{{^none}}none{{/none}}<script>{{{js}}}</script>\n";
        assert_eq!(
            render(tpl, &data).unwrap(),
            "<h1>\n\n<div>\n    <s class=\"a&#39;b\"><p>x</p>\n</s>\n    <s class=\"c\">y</s>\n</div>\nnone<script><js></script>\n"
        );
    }
}
