//! Pure-Rust ERB preprocessor for Canvas YAML configuration files
//! (`config/database.yml`, `config/delayed_jobs.yml`, `config/periodic_jobs.yml`).
//!
//! Evaluates `<%= ... %>`, `<% ... %>`, `<%- ... -%>`, `<%# ... %>`, `<%%`, and
//! `%%>` without invoking Ruby, covering the Ruby subset used in Rails configs:
//! `ENV[...]` / `ENV.fetch(...)`, `Rails.env`, `Rails.root`, `File.*`,
//! `Etc.nprocessors`, `Socket.gethostname`, locals, `if`/`elsif`/`else`/`unless`,
//! `for`/`.each`/`.times` loops, string interpolation `"#{...}"`, arithmetic,
//! comparisons, boolean logic, arrays, hashes, and common string/numeric methods.

use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// Runtime context for ERB evaluation.
pub struct Context<'a> {
    pub rails_env: String,
    pub root: PathBuf,
    env_lookup: &'a (dyn Fn(&str) -> Option<String> + Sync),
}

impl<'a> Context<'a> {
    pub fn with_lookup(
        rails_env: impl Into<String>,
        root: impl Into<PathBuf>,
        env_lookup: &'a (dyn Fn(&str) -> Option<String> + Sync),
    ) -> Self {
        Self {
            rails_env: rails_env.into(),
            root: root.into(),
            env_lookup,
        }
    }

    pub fn from_system(rails_env: impl Into<String>, root: impl Into<PathBuf>) -> Context<'static> {
        static SYS: fn(&str) -> Option<String> = |k| env::var(k).ok();
        Context {
            rails_env: rails_env.into(),
            root: root.into(),
            env_lookup: &SYS,
        }
    }
}

/// Render an ERB template string to text using the given context.
pub fn render(template: &str, ctx: &Context<'_>) -> Result<String, String> {
    let nodes = parse_template(template)?;
    let mut vars = HashMap::new();
    let mut out = String::with_capacity(template.len());
    eval_nodes(&nodes, ctx, &mut vars, &mut out)?;
    Ok(out)
}

#[derive(Debug, Clone, PartialEq)]
enum Val {
    Nil,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Array(Vec<Val>),
    Hash(Vec<(Val, Val)>),
    Range(i64, i64, bool),
    RailsEnv(String),
    RailsRoot(PathBuf),
    Builtin(&'static str),
}

impl Val {
    fn truthy(&self) -> bool {
        !matches!(self, Val::Nil | Val::Bool(false))
    }

    fn to_ruby_string(&self) -> String {
        match self {
            Val::Nil => String::new(),
            Val::Bool(true) => "true".into(),
            Val::Bool(false) => "false".into(),
            Val::Int(n) => n.to_string(),
            Val::Float(f) => {
                if f.fract() == 0.0 && f.is_finite() {
                    format!("{f:.1}")
                } else {
                    f.to_string()
                }
            }
            Val::Str(s) | Val::RailsEnv(s) => s.clone(),
            Val::RailsRoot(p) => p.to_string_lossy().into_owned(),
            Val::Array(items) => {
                let parts: Vec<String> = items.iter().map(Val::inspect).collect();
                format!("[{}]", parts.join(", "))
            }
            Val::Hash(pairs) => {
                let parts: Vec<String> = pairs
                    .iter()
                    .map(|(k, v)| format!("{} => {}", k.inspect(), v.inspect()))
                    .collect();
                format!("{{{}}}", parts.join(", "))
            }
            Val::Range(a, b, excl) => {
                if *excl { format!("{a}...{b}") } else { format!("{a}..{b}") }
            }
            Val::Builtin(name) => (*name).to_string(),
        }
    }

    fn inspect(&self) -> String {
        match self {
            Val::Nil => "nil".into(),
            Val::Str(s) => format!("{s:?}"),
            other => other.to_ruby_string(),
        }
    }

    fn to_i(&self) -> i64 {
        match self {
            Val::Int(n) => *n,
            Val::Float(f) => *f as i64,
            Val::Str(s) => ruby_str_to_i(s),
            Val::Bool(true) => 1,
            _ => 0,
        }
    }

    fn to_f(&self) -> f64 {
        match self {
            Val::Float(f) => *f,
            Val::Int(n) => *n as f64,
            Val::Str(s) => s.trim().parse::<f64>().unwrap_or(0.0),
            _ => 0.0,
        }
    }

    fn is_blank(&self) -> bool {
        match self {
            Val::Nil | Val::Bool(false) => true,
            Val::Str(s) => s.trim().is_empty(),
            Val::Array(a) => a.is_empty(),
            Val::Hash(h) => h.is_empty(),
            _ => false,
        }
    }

    fn is_empty(&self) -> bool {
        match self {
            Val::Str(s) => s.is_empty(),
            Val::Array(a) => a.is_empty(),
            Val::Hash(h) => h.is_empty(),
            _ => false,
        }
    }
}

fn ruby_str_to_i(s: &str) -> i64 {
    let t = s.trim_start();
    let (neg, rest) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let mut n: i64 = 0;
    for b in rest.bytes() {
        if b.is_ascii_digit() {
            n = n.saturating_mul(10).saturating_add(i64::from(b - b'0'));
        } else if b == b'_' {
            continue;
        } else {
            break;
        }
    }
    if neg { -n } else { n }
}

#[derive(Debug)]
enum Tag {
    Text(String),
    Expr(String),
    Code(String),
}

fn tokenize_template(src: &str) -> Result<Vec<Tag>, String> {
    let mut tags = Vec::new();
    let mut text = String::new();
    let mut rest = src;
    while !rest.is_empty() {
        if let Some(pos) = rest.find("<%") {
            text.push_str(&rest[..pos]);
            rest = &rest[pos + 2..];
            if let Some(after) = rest.strip_prefix('%') {
                text.push_str("<%");
                rest = after;
                continue;
            }
            // Trim leading horizontal whitespace if `<%-`
            let (kind, rest_after_kind) = if let Some(r) = rest.strip_prefix('#') {
                ('#', r)
            } else if let Some(r) = rest.strip_prefix('=') {
                ('=', r)
            } else if let Some(r) = rest.strip_prefix('-') {
                let trim_from = text.rfind('\n').map_or(0, |i| i + 1);
                if text[trim_from..].bytes().all(|b| b == b' ' || b == b'\t') {
                    text.truncate(trim_from);
                }
                ('-', r)
            } else {
                (' ', rest)
            };
            rest = rest_after_kind;
            // Find matching `%>` (skipping quoted strings inside Ruby code)
            let end = find_tag_end(rest, kind == '#')
                .ok_or_else(|| "unterminated ERB tag".to_string())?;
            let raw_body = &rest[..end];
            rest = &rest[end + 2..];
            let (body, trim_after) = if kind != '#' {
                if let Some(stripped) = raw_body.strip_suffix('-') {
                    (stripped, true)
                } else {
                    (raw_body, false)
                }
            } else {
                (raw_body, false)
            };
            if trim_after {
                if let Some(r) = rest.strip_prefix("\r\n") {
                    rest = r;
                } else if let Some(r) = rest.strip_prefix('\n') {
                    rest = r;
                }
            }
            if !text.is_empty() {
                tags.push(Tag::Text(std::mem::take(&mut text)));
            }
            match kind {
                '#' => {}
                '=' => tags.push(Tag::Expr(body.trim().to_string())),
                _ => {
                    let trimmed = body.trim();
                    if !trimmed.is_empty() {
                        tags.push(Tag::Code(trimmed.to_string()));
                    }
                }
            }
        } else {
            text.push_str(rest);
            break;
        }
    }
    if !text.is_empty() {
        tags.push(Tag::Text(text));
    }
    // Unescape literal `%%>` in text nodes
    for tag in &mut tags {
        if let Tag::Text(s) = tag
            && s.contains("%%>")
        {
            *s = s.replace("%%>", "%>");
        }
    }
    Ok(tags)
}

fn find_tag_end(s: &str, is_comment: bool) -> Option<usize> {
    if is_comment {
        return s.find("%>");
    }
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'\'' || b == b'"' {
            quote = Some(b);
            i += 1;
            continue;
        }
        if b == b'%' && i + 1 < bytes.len() && bytes[i + 1] == b'>' {
            return Some(i);
        }
        i += 1;
    }
    None
}

#[derive(Debug)]
enum Node {
    Text(String),
    Expr(String),
    Stmt(String),
    If {
        branches: Vec<(String, bool /* negate */, Vec<Node>)>,
        else_body: Vec<Node>,
    },
    ForEach {
        var: String,
        idx_var: Option<String>,
        iter_expr: String,
        body: Vec<Node>,
    },
}

fn parse_template(src: &str) -> Result<Vec<Node>, String> {
    let tags = tokenize_template(src)?;
    let mut pos = 0;
    let (nodes, stop) = parse_block(&tags, &mut pos, false)?;
    if let Some(tok) = stop {
        return Err(format!("unexpected ERB control tag `{tok}`"));
    }
    Ok(nodes)
}

#[derive(Debug)]
enum BlockStop {
    Elsif(String),
    Else,
    End,
}

impl std::fmt::Display for BlockStop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BlockStop::Elsif(_) => f.write_str("elsif"),
            BlockStop::Else => f.write_str("else"),
            BlockStop::End => f.write_str("end"),
        }
    }
}

fn strip_ruby_comment(code: &str) -> &str {
    let bytes = code.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
        } else if b == b'\'' || b == b'"' {
            quote = Some(b);
        } else if b == b'#' {
            return code[..i].trim();
        }
        i += 1;
    }
    code.trim()
}

fn parse_block(tags: &[Tag], pos: &mut usize, allow_stop: bool) -> Result<(Vec<Node>, Option<BlockStop>), String> {
    let mut nodes = Vec::new();
    while *pos < tags.len() {
        match &tags[*pos] {
            Tag::Text(s) => {
                nodes.push(Node::Text(s.clone()));
                *pos += 1;
            }
            Tag::Expr(e) => {
                nodes.push(Node::Expr(e.clone()));
                *pos += 1;
            }
            Tag::Code(raw) => {
                let code = strip_ruby_comment(raw);
                if code.is_empty() {
                    *pos += 1;
                    continue;
                }
                if code == "end" || code == "}" {
                    if allow_stop {
                        *pos += 1;
                        return Ok((nodes, Some(BlockStop::End)));
                    }
                    return Err("unexpected `end` in ERB".into());
                }
                if code == "else" {
                    if allow_stop {
                        *pos += 1;
                        return Ok((nodes, Some(BlockStop::Else)));
                    }
                    return Err("unexpected `else` in ERB".into());
                }
                if let Some(cond) = strip_keyword(code, "elsif") {
                    if allow_stop {
                        *pos += 1;
                        return Ok((nodes, Some(BlockStop::Elsif(cond.to_string()))));
                    }
                    return Err("unexpected `elsif` in ERB".into());
                }
                if let Some(cond) = strip_keyword(code, "if") {
                    *pos += 1;
                    nodes.push(parse_if(tags, pos, cond.to_string(), false)?);
                    continue;
                }
                if let Some(cond) = strip_keyword(code, "unless") {
                    *pos += 1;
                    nodes.push(parse_if(tags, pos, cond.to_string(), true)?);
                    continue;
                }
                if let Some((var, idx, iter_expr)) = parse_loop_header(code) {
                    *pos += 1;
                    let (body, stop) = parse_block(tags, pos, true)?;
                    match stop {
                        Some(BlockStop::End) => {}
                        _ => return Err("unterminated loop block in ERB".into()),
                    }
                    nodes.push(Node::ForEach { var, idx_var: idx, iter_expr, body });
                    continue;
                }
                nodes.push(Node::Stmt(code.to_string()));
                *pos += 1;
            }
        }
    }
    Ok((nodes, None))
}

fn parse_if(tags: &[Tag], pos: &mut usize, first_cond: String, negate: bool) -> Result<Node, String> {
    let mut branches = Vec::new();
    let mut else_body = Vec::new();
    let mut cur_cond = Some((first_cond, negate));
    loop {
        let (body, stop) = parse_block(tags, pos, true)?;
        if let Some((cond, neg)) = cur_cond.take() {
            branches.push((cond, neg, body));
        } else {
            else_body = body;
        }
        match stop {
            Some(BlockStop::Elsif(next)) => cur_cond = Some((next, false)),
            Some(BlockStop::Else) => cur_cond = None,
            Some(BlockStop::End) => break,
            None => return Err("unterminated `if`/`unless` block in ERB".into()),
        }
    }
    Ok(Node::If { branches, else_body })
}

fn strip_keyword<'a>(code: &'a str, kw: &str) -> Option<&'a str> {
    let rest = code.strip_prefix(kw)?;
    let first = rest.chars().next()?;
    if first.is_ascii_whitespace() || first == '(' {
        // Ignore single-line `if ... then ... end` (handled as expression/statement)
        if code.ends_with(" end") {
            return None;
        }
        Some(rest.trim())
    } else {
        None
    }
}

fn parse_loop_header(code: &str) -> Option<(String, Option<String>, String)> {
    // `for x in expr`
    if let Some(rest) = code.strip_prefix("for ")
        && let Some((lhs, rhs)) = rest.split_once(" in ")
    {
        return Some((lhs.trim().to_string(), None, rhs.trim().to_string()));
    }
    // `<expr>.each do |x|` / `<expr>.each_with_index do |x, i|` / `<n>.times do |i|` / `... { |x|`
    let (head, params) = if let Some((h, p)) = code.split_once(" do ") {
        (h.trim(), p.trim())
    } else if let Some(h) = code.strip_suffix(" do") {
        (h.trim(), "")
    } else if let Some((h, p)) = code.split_once('{') {
        if code.trim_end().ends_with('}') {
            return None;
        }
        (h.trim(), p.trim())
    } else {
        return None;
    };
    let (var, idx) = if let Some(inner) = params.strip_prefix('|').and_then(|s| s.strip_suffix('|')) {
        let mut parts = inner.split(',').map(str::trim).filter(|s| !s.is_empty());
        let first = parts.next().unwrap_or("_").to_string();
        let second = parts.next().map(str::to_string);
        (first, second)
    } else {
        ("_".to_string(), None)
    };
    if let Some(base) = head.strip_suffix(".each_with_index") {
        return Some((var, idx, base.trim().to_string()));
    }
    if let Some(base) = head.strip_suffix(".each") {
        return Some((var, None, base.trim().to_string()));
    }
    if let Some(base) = head.strip_suffix(".times") {
        return Some((var, None, format!("0...({base})")));
    }
    None
}

fn eval_nodes(
    nodes: &[Node],
    ctx: &Context<'_>,
    vars: &mut HashMap<String, Val>,
    out: &mut String,
) -> Result<(), String> {
    for node in nodes {
        match node {
            Node::Text(t) => out.push_str(t),
            Node::Expr(expr) => {
                let val = eval_expr(expr, ctx, vars)?;
                out.push_str(&val.to_ruby_string());
            }
            Node::Stmt(stmt) => {
                eval_stmt_list(stmt, ctx, vars)?;
            }
            Node::If { branches, else_body } => {
                let mut matched = false;
                for (cond, negate, body) in branches {
                    let truth = eval_expr(cond, ctx, vars)?.truthy();
                    if if *negate { !truth } else { truth } {
                        eval_nodes(body, ctx, vars, out)?;
                        matched = true;
                        break;
                    }
                }
                if !matched {
                    eval_nodes(else_body, ctx, vars, out)?;
                }
            }
            Node::ForEach { var, idx_var, iter_expr, body } => {
                let items = match eval_expr(iter_expr, ctx, vars)? {
                    Val::Array(v) => v,
                    Val::Range(a, b, excl) => {
                        let end = if excl { b } else { b + 1 };
                        (a..end).map(Val::Int).collect()
                    }
                    Val::Hash(pairs) => pairs
                        .into_iter()
                        .map(|(k, v)| Val::Array(vec![k, v]))
                        .collect(),
                    other => return Err(format!("cannot iterate over {}", other.inspect())),
                };
                for (i, item) in items.into_iter().enumerate() {
                    if let Some(idx) = idx_var {
                        if let Val::Array(ref pair) = item
                            && pair.len() == 2
                            && iter_expr.contains("hash")
                        {
                            vars.insert(var.clone(), pair[0].clone());
                            vars.insert(idx.clone(), pair[1].clone());
                        } else {
                            vars.insert(var.clone(), item);
                            vars.insert(idx.clone(), Val::Int(i as i64));
                        }
                    } else {
                        vars.insert(var.clone(), item);
                    }
                    eval_nodes(body, ctx, vars, out)?;
                }
            }
        }
    }
    Ok(())
}

fn eval_stmt_list(stmt: &str, ctx: &Context<'_>, vars: &mut HashMap<String, Val>) -> Result<(), String> {
    for raw in split_top_level_stmts(stmt) {
        let s = strip_ruby_comment(raw.trim());
        if s.is_empty() {
            continue;
        }
        // Check assignment: `name = expr`, `name ||= expr`, `name += expr`
        if let Some((lhs, op, rhs)) = split_assignment(s) {
            match op {
                "=" => {
                    let v = eval_expr(rhs, ctx, vars)?;
                    vars.insert(lhs.to_string(), v);
                }
                "||=" => {
                    let existing = vars.get(lhs).is_some_and(Val::truthy);
                    if !existing {
                        let v = eval_expr(rhs, ctx, vars)?;
                        vars.insert(lhs.to_string(), v);
                    }
                }
                "+=" => {
                    let cur = vars.get(lhs).cloned().unwrap_or(Val::Nil);
                    let rhs_v = eval_expr(rhs, ctx, vars)?;
                    let sum = eval_add(cur, rhs_v)?;
                    vars.insert(lhs.to_string(), sum);
                }
                _ => {}
            }
        } else {
            let _ = eval_expr(s, ctx, vars)?;
        }
    }
    Ok(())
}

fn split_top_level_stmts(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let bytes = s.as_bytes();
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
        } else {
            match b {
                b'\'' | b'"' => quote = Some(b),
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => depth -= 1,
                b';' | b'\n' if depth == 0 => {
                    parts.push(&s[start..i]);
                    start = i + 1;
                }
                _ => {}
            }
        }
        i += 1;
    }
    parts.push(&s[start..]);
    parts
}

fn split_assignment(s: &str) -> Option<(&str, &'static str, &str)> {
    let bytes = s.as_bytes();
    let mut i = 0;
    if i >= bytes.len() || !(bytes[i].is_ascii_lowercase() || bytes[i] == b'_') {
        return None;
    }
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    let name = &s[..i];
    if matches!(name, "if" | "unless" | "elsif" | "else" | "end" | "true" | "false" | "nil" | "not" | "and" | "or") {
        return None;
    }
    let rest = s[i..].trim_start();
    if let Some(rhs) = rest.strip_prefix("||=") {
        return Some((name, "||=", rhs.trim()));
    }
    if let Some(rhs) = rest.strip_prefix("+=") {
        return Some((name, "+=", rhs.trim()));
    }
    if let Some(rhs) = rest.strip_prefix('=')
        && !rhs.starts_with('=')
        && !rhs.starts_with('>')
        && !rhs.starts_with('~')
    {
        return Some((name, "=", rhs.trim()));
    }
    None
}

// --- Expression Parser & Evaluator ---

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Ident(String),
    Int(i64),
    Float(f64),
    Str(String, bool /* double-quoted */),
    Sym(String),
    Op(&'static str),
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Comma,
    Dot,
    SafeDot,
    Colon,
    Question,
    Pipe,
}

fn lex_expr(src: &str) -> Result<Vec<Tok>, String> {
    let mut out = Vec::new();
    let bytes = src.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'#' {
            // Comment to end of line
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'\'' || b == b'"' {
            let dbl = b == b'"';
            let q = b;
            i += 1;
            let mut s = String::new();
            let mut interp_depth = 0usize;
            while i < bytes.len() {
                let c = bytes[i];
                if dbl && c == b'#' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                    s.push('#');
                    s.push('{');
                    i += 2;
                    interp_depth += 1;
                    continue;
                }
                if interp_depth > 0 {
                    if c == b'{' {
                        interp_depth += 1;
                    } else if c == b'}' {
                        interp_depth -= 1;
                    }
                    s.push(c as char);
                    i += 1;
                    continue;
                }
                if c == b'\\' && i + 1 < bytes.len() {
                    let next = bytes[i + 1];
                    if dbl {
                        match next {
                            b'n' => s.push('\n'),
                            b'r' => s.push('\r'),
                            b't' => s.push('\t'),
                            b'\\' => s.push('\\'),
                            b'"' => s.push('"'),
                            b'#' => s.push('#'),
                            other => {
                                s.push('\\');
                                s.push(other as char);
                            }
                        }
                    } else if next == b'\'' || next == b'\\' {
                        s.push(next as char);
                    } else {
                        s.push('\\');
                        s.push(next as char);
                    }
                    i += 2;
                    continue;
                }
                if c == q {
                    i += 1;
                    break;
                }
                let ch = src[i..].chars().next().unwrap();
                s.push(ch);
                i += ch.len_utf8();
            }
            out.push(Tok::Str(s, dbl));
            continue;
        }
        if b == b'%' && i + 2 < bytes.len() && matches!(bytes[i + 1], b'w' | b'W' | b'i' | b'I') {
            let open = bytes[i + 2];
            let close = match open {
                b'[' => b']',
                b'(' => b')',
                b'{' => b'}',
                b'<' => b'>',
                other => other,
            };
            i += 3;
            let start = i;
            while i < bytes.len() && bytes[i] != close {
                i += 1;
            }
            let body = &src[start..i];
            if i < bytes.len() {
                i += 1;
            }
            out.push(Tok::LBracket);
            for (idx, word) in body.split_whitespace().enumerate() {
                if idx > 0 {
                    out.push(Tok::Comma);
                }
                out.push(Tok::Str(word.to_string(), false));
            }
            out.push(Tok::RBracket);
            continue;
        }
        if b.is_ascii_digit() {
            let start = i;
            if b == b'0' && i + 1 < bytes.len() && matches!(bytes[i + 1], b'x' | b'X') {
                i += 2;
                while i < bytes.len() && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') {
                    i += 1;
                }
                let cleaned = src[start + 2..i].replace('_', "");
                let v = i64::from_str_radix(&cleaned, 16)
                    .map_err(|e| format!("invalid hex integer: {e}"))?;
                out.push(Tok::Int(v));
                continue;
            }
            let mut is_float = false;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                i += 1;
            }
            if i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                is_float = true;
                i += 1;
                while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                    i += 1;
                }
            }
            let cleaned = src[start..i].replace('_', "");
            if is_float {
                let f = cleaned.parse::<f64>().map_err(|e| format!("invalid float: {e}"))?;
                out.push(Tok::Float(f));
            } else {
                let n = cleaned.parse::<i64>().map_err(|e| format!("invalid int: {e}"))?;
                out.push(Tok::Int(n));
            }
            continue;
        }
        if b == b':' && i + 1 < bytes.len() && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_') {
            // Distinguish symbol `:foo` from ternary `a ? b :c` or `::`
            let prev_is_val = matches!(
                out.last(),
                Some(Tok::Ident(_) | Tok::Int(_) | Tok::Float(_) | Tok::Str(..) | Tok::RParen | Tok::RBracket)
            );
            if !prev_is_val && bytes.get(i + 1) != Some(&b':') {
                i += 1;
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'?' | b'!')) {
                    i += 1;
                }
                out.push(Tok::Sym(src[start..i].to_string()));
                continue;
            }
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            // Allow trailing `?` or `!` on method/ident names (unless `?` is ternary: check next char)
            if i < bytes.len() && bytes[i] == b'!' && bytes.get(i + 1) != Some(&b'=') {
                i += 1;
            } else if i < bytes.len() && bytes[i] == b'?' {
                // In Ruby `foo?` is an ident only when preceded by `.` / `&.` or followed by `(` / `,` / `)` / end / op
                let after = bytes.get(i + 1).copied();
                let after_dot = matches!(out.last(), Some(Tok::Dot | Tok::SafeDot));
                if after_dot || matches!(after, Some(b'(')) {
                    i += 1;
                }
            }
            out.push(Tok::Ident(src[start..i].to_string()));
            continue;
        }
        // Multi-char operators
        let rest = &src[i..];
        let matched_op = [
            "...", "..", "||", "&&", "==", "!=", "<=", ">=", "=>", "**", "::", "&.",
        ]
        .into_iter()
        .find(|op| rest.starts_with(op));
        if let Some(op) = matched_op {
            match op {
                "&." => out.push(Tok::SafeDot),
                _ => out.push(Tok::Op(op)),
            }
            i += op.len();
            continue;
        }
        match b {
            b'(' => out.push(Tok::LParen),
            b')' => out.push(Tok::RParen),
            b'[' => out.push(Tok::LBracket),
            b']' => out.push(Tok::RBracket),
            b'{' => out.push(Tok::LBrace),
            b'}' => out.push(Tok::RBrace),
            b',' => out.push(Tok::Comma),
            b'.' => out.push(Tok::Dot),
            b':' => out.push(Tok::Colon),
            b'?' => out.push(Tok::Question),
            b'|' => out.push(Tok::Pipe),
            b'+' => out.push(Tok::Op("+")),
            b'-' => out.push(Tok::Op("-")),
            b'*' => out.push(Tok::Op("*")),
            b'/' => out.push(Tok::Op("/")),
            b'%' => out.push(Tok::Op("%")),
            b'<' => out.push(Tok::Op("<")),
            b'>' => out.push(Tok::Op(">")),
            b'!' => out.push(Tok::Op("!")),
            other => return Err(format!("unexpected character `{}` in ERB expression", other as char)),
        }
        i += 1;
    }
    Ok(out)
}

fn eval_expr(expr: &str, ctx: &Context<'_>, vars: &mut HashMap<String, Val>) -> Result<Val, String> {
    let toks = lex_expr(expr)?;
    if toks.is_empty() {
        return Ok(Val::Nil);
    }
    let mut p = Parser { toks: &toks, pos: 0, ctx, vars };
    let val = p.parse_postfix_cond()?;
    if p.pos < p.toks.len() {
        return Err(format!("unexpected token `{:?}` in ERB expression `{expr}`", p.toks[p.pos]));
    }
    Ok(val)
}

struct Parser<'a, 'b> {
    toks: &'a [Tok],
    pos: usize,
    ctx: &'a Context<'b>,
    vars: &'a mut HashMap<String, Val>,
}

impl<'a, 'b> Parser<'a, 'b> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }

    fn eat(&mut self, tok: &Tok) -> bool {
        if self.peek() == Some(tok) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn parse_postfix_cond(&mut self) -> Result<Val, String> {
        // Inline `if cond then a else b end`
        if matches!(self.peek(), Some(Tok::Ident(s)) if s == "if" || s == "unless") {
            let neg = matches!(self.peek(), Some(Tok::Ident(s)) if s == "unless");
            self.pos += 1;
            let cond = self.parse_or()?.truthy();
            let _ = self.eat(&Tok::Ident("then".into()));
            let take_then = if neg { !cond } else { cond };
            let then_start = self.pos;
            let val = if take_then {
                self.parse_or()?
            } else {
                self.skip_until_kw(&["else", "end"]);
                Val::Nil
            };
            if self.eat(&Tok::Ident("else".into())) {
                if !take_then {
                    let else_val = self.parse_or()?;
                    let _ = self.eat(&Tok::Ident("end".into()));
                    return Ok(else_val);
                }
                self.skip_until_kw(&["end"]);
            }
            let _ = self.eat(&Tok::Ident("end".into()));
            let _ = then_start;
            return Ok(val);
        }
        let val = self.parse_ternary()?;
        if matches!(self.peek(), Some(Tok::Ident(s)) if s == "if" || s == "unless") {
            let neg = matches!(self.peek(), Some(Tok::Ident(s)) if s == "unless");
            self.pos += 1;
            let cond = self.parse_or()?.truthy();
            return Ok(if if neg { !cond } else { cond } { val } else { Val::Nil });
        }
        Ok(val)
    }

    fn skip_until_kw(&mut self, kws: &[&str]) {
        let mut depth = 0i32;
        while let Some(tok) = self.peek() {
            match tok {
                Tok::LParen | Tok::LBracket | Tok::LBrace => depth += 1,
                Tok::RParen | Tok::RBracket | Tok::RBrace => depth -= 1,
                Tok::Ident(s) if depth == 0 && kws.contains(&s.as_str()) => break,
                _ => {}
            }
            self.pos += 1;
        }
    }

    fn parse_ternary(&mut self) -> Result<Val, String> {
        let cond = self.parse_or()?;
        if self.eat(&Tok::Question) {
            if cond.truthy() {
                let then_v = self.parse_ternary()?;
                if !self.eat(&Tok::Colon) {
                    return Err("expected `:` in ternary expression".into());
                }
                self.skip_ternary_branch();
                Ok(then_v)
            } else {
                self.skip_until_colon();
                if !self.eat(&Tok::Colon) {
                    return Err("expected `:` in ternary expression".into());
                }
                self.parse_ternary()
            }
        } else {
            Ok(cond)
        }
    }

    fn skip_until_colon(&mut self) {
        let mut depth = 0i32;
        let mut q = 0i32;
        while let Some(tok) = self.peek() {
            match tok {
                Tok::LParen | Tok::LBracket | Tok::LBrace => depth += 1,
                Tok::RParen | Tok::RBracket | Tok::RBrace => depth -= 1,
                Tok::Question if depth == 0 => q += 1,
                Tok::Colon if depth == 0 => {
                    if q == 0 {
                        break;
                    }
                    q -= 1;
                }
                _ => {}
            }
            self.pos += 1;
        }
    }

    fn skip_ternary_branch(&mut self) {
        let mut depth = 0i32;
        while let Some(tok) = self.peek() {
            match tok {
                Tok::LParen | Tok::LBracket | Tok::LBrace => depth += 1,
                Tok::RParen | Tok::RBracket | Tok::RBrace => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                Tok::Comma | Tok::Colon if depth == 0 => break,
                Tok::Ident(s) if depth == 0 && matches!(s.as_str(), "if" | "unless" | "else" | "end") => break,
                _ => {}
            }
            self.pos += 1;
        }
    }

    fn parse_or(&mut self) -> Result<Val, String> {
        let mut left = self.parse_and()?;
        while self.eat(&Tok::Op("||")) || self.eat(&Tok::Ident("or".into())) {
            if left.truthy() {
                self.skip_or_rhs();
            } else {
                left = self.parse_and()?;
            }
        }
        Ok(left)
    }

    fn skip_or_rhs(&mut self) {
        let mut depth = 0i32;
        while let Some(tok) = self.peek() {
            match tok {
                Tok::LParen | Tok::LBracket | Tok::LBrace => depth += 1,
                Tok::RParen | Tok::RBracket | Tok::RBrace => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                Tok::Comma | Tok::Question | Tok::Colon | Tok::Op("||") if depth == 0 => break,
                Tok::Ident(s) if depth == 0 && matches!(s.as_str(), "or" | "if" | "unless" | "then" | "else" | "end") => break,
                _ => {}
            }
            self.pos += 1;
        }
    }

    fn parse_and(&mut self) -> Result<Val, String> {
        let mut left = self.parse_range()?;
        while self.eat(&Tok::Op("&&")) || self.eat(&Tok::Ident("and".into())) {
            if !left.truthy() {
                self.skip_and_rhs();
            } else {
                left = self.parse_range()?;
            }
        }
        Ok(left)
    }

    fn skip_and_rhs(&mut self) {
        let mut depth = 0i32;
        while let Some(tok) = self.peek() {
            match tok {
                Tok::LParen | Tok::LBracket | Tok::LBrace => depth += 1,
                Tok::RParen | Tok::RBracket | Tok::RBrace => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                Tok::Comma | Tok::Question | Tok::Colon | Tok::Op("||") | Tok::Op("&&") if depth == 0 => break,
                Tok::Ident(s) if depth == 0 && matches!(s.as_str(), "or" | "and" | "if" | "unless" | "then" | "else" | "end") => break,
                _ => {}
            }
            self.pos += 1;
        }
    }

    fn parse_range(&mut self) -> Result<Val, String> {
        let left = self.parse_cmp()?;
        if self.eat(&Tok::Op("..")) {
            let right = self.parse_cmp()?;
            return Ok(Val::Range(left.to_i(), right.to_i(), false));
        }
        if self.eat(&Tok::Op("...")) {
            let right = self.parse_cmp()?;
            return Ok(Val::Range(left.to_i(), right.to_i(), true));
        }
        Ok(left)
    }

    fn parse_cmp(&mut self) -> Result<Val, String> {
        let left = self.parse_add()?;
        let op = match self.peek() {
            Some(Tok::Op(o @ ("==" | "!=" | "<" | "<=" | ">" | ">="))) => *o,
            _ => return Ok(left),
        };
        self.pos += 1;
        let right = self.parse_add()?;
        let res = match op {
            "==" => vals_eq(&left, &right),
            "!=" => !vals_eq(&left, &right),
            "<" => vals_cmp(&left, &right)? < 0,
            "<=" => vals_cmp(&left, &right)? <= 0,
            ">" => vals_cmp(&left, &right)? > 0,
            ">=" => vals_cmp(&left, &right)? >= 0,
            _ => unreachable!(),
        };
        Ok(Val::Bool(res))
    }

    fn parse_add(&mut self) -> Result<Val, String> {
        let mut left = self.parse_mul()?;
        loop {
            if self.eat(&Tok::Op("+")) {
                let right = self.parse_mul()?;
                left = eval_add(left, right)?;
            } else if self.eat(&Tok::Op("-")) {
                let right = self.parse_mul()?;
                left = match (left, right) {
                    (Val::Int(a), Val::Int(b)) => Val::Int(a - b),
                    (a, b) => Val::Float(a.to_f() - b.to_f()),
                };
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_mul(&mut self) -> Result<Val, String> {
        let mut left = self.parse_unary()?;
        loop {
            if self.eat(&Tok::Op("*")) {
                let right = self.parse_unary()?;
                left = match (left, right) {
                    (Val::Int(a), Val::Int(b)) => Val::Int(a * b),
                    (Val::Str(s), Val::Int(n)) => Val::Str(s.repeat(n.max(0) as usize)),
                    (a, b) => Val::Float(a.to_f() * b.to_f()),
                };
            } else if self.eat(&Tok::Op("/")) {
                let right = self.parse_unary()?;
                left = match (left, right) {
                    (Val::Int(a), Val::Int(b)) => {
                        if b == 0 {
                            return Err("division by zero in ERB".into());
                        }
                        Val::Int(a.div_euclid(b))
                    }
                    (a, b) => Val::Float(a.to_f() / b.to_f()),
                };
            } else if self.eat(&Tok::Op("%")) {
                let right = self.parse_unary()?;
                left = match (left, right) {
                    (Val::Int(a), Val::Int(b)) => {
                        if b == 0 {
                            return Err("modulo by zero in ERB".into());
                        }
                        Val::Int(a.rem_euclid(b))
                    }
                    (a, b) => Val::Float(a.to_f() % b.to_f()),
                };
            } else if self.eat(&Tok::Op("**")) {
                let right = self.parse_unary()?;
                left = match (left, right) {
                    (Val::Int(a), Val::Int(b)) if b >= 0 => Val::Int(a.saturating_pow(b as u32)),
                    (a, b) => Val::Float(a.to_f().powf(b.to_f())),
                };
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Val, String> {
        if self.eat(&Tok::Op("!")) || self.eat(&Tok::Ident("not".into())) {
            return Ok(Val::Bool(!self.parse_unary()?.truthy()));
        }
        if self.eat(&Tok::Op("-")) {
            return Ok(match self.parse_unary()? {
                Val::Int(n) => Val::Int(-n),
                Val::Float(f) => Val::Float(-f),
                other => return Err(format!("cannot negate {}", other.inspect())),
            });
        }
        if self.eat(&Tok::Op("+")) {
            return self.parse_unary();
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> Result<Val, String> {
        let mut val = self.parse_primary()?;
        loop {
            if self.eat(&Tok::LBracket) {
                let idx = self.parse_or()?;
                if !self.eat(&Tok::RBracket) {
                    return Err("expected `]`".into());
                }
                val = self.eval_index(val, idx)?;
            } else if self.eat(&Tok::Dot) || self.eat(&Tok::SafeDot) {
                let safe = self.toks[self.pos - 1] == Tok::SafeDot;
                let method = match self.peek() {
                    Some(Tok::Ident(m)) => {
                        let m = m.clone();
                        self.pos += 1;
                        m
                    }
                    _ => return Err("expected method name after `.`".into()),
                };
                let args = if self.eat(&Tok::LParen) {
                    self.parse_arg_list()?
                } else {
                    Vec::new()
                };
                let block = self.parse_optional_inline_block()?;
                if safe && matches!(val, Val::Nil) {
                    val = Val::Nil;
                } else {
                    val = self.eval_method(val, &method, args, block)?;
                }
            } else if self.eat(&Tok::Op("::")) {
                let next = match self.peek() {
                    Some(Tok::Ident(m)) => {
                        let m = m.clone();
                        self.pos += 1;
                        m
                    }
                    _ => return Err("expected constant name after `::`".into()),
                };
                val = match (val, next.as_str()) {
                    (Val::Builtin("ENV"), _) => Val::Builtin("ENV"),
                    _ => Val::Str(next),
                };
            } else {
                break;
            }
        }
        Ok(val)
    }

    fn parse_arg_list(&mut self) -> Result<Vec<Val>, String> {
        let mut args = Vec::new();
        if self.eat(&Tok::RParen) {
            return Ok(args);
        }
        loop {
            args.push(self.parse_ternary()?);
            if !self.eat(&Tok::Comma) {
                break;
            }
            if self.peek() == Some(&Tok::RParen) {
                break;
            }
        }
        if !self.eat(&Tok::RParen) {
            return Err("expected `)` after arguments".into());
        }
        Ok(args)
    }

    fn parse_optional_inline_block(&mut self) -> Result<Option<(Option<String>, Vec<Tok>)>, String> {
        if !self.eat(&Tok::LBrace) {
            return Ok(None);
        }
        let param = if self.eat(&Tok::Pipe) {
            let p = match self.peek() {
                Some(Tok::Ident(s)) => {
                    let s = s.clone();
                    self.pos += 1;
                    Some(s)
                }
                _ => None,
            };
            if !self.eat(&Tok::Pipe) {
                return Err("expected `|` closing block parameter".into());
            }
            p
        } else {
            None
        };
        let mut depth = 1usize;
        let mut body = Vec::new();
        while let Some(tok) = self.peek() {
            match tok {
                Tok::LBrace => depth += 1,
                Tok::RBrace => {
                    depth -= 1;
                    if depth == 0 {
                        self.pos += 1;
                        return Ok(Some((param, body)));
                    }
                }
                _ => {}
            }
            body.push(tok.clone());
            self.pos += 1;
        }
        Err("unterminated `{ ... }` block in ERB".into())
    }

    fn parse_primary(&mut self) -> Result<Val, String> {
        let tok = self.peek().cloned().ok_or_else(|| "unexpected end of ERB expression".to_string())?;
        match tok {
            Tok::Int(n) => {
                self.pos += 1;
                Ok(Val::Int(n))
            }
            Tok::Float(f) => {
                self.pos += 1;
                Ok(Val::Float(f))
            }
            Tok::Str(s, dbl) => {
                self.pos += 1;
                if dbl && s.contains("#{") {
                    Ok(Val::Str(self.interpolate_string(&s)?))
                } else {
                    Ok(Val::Str(s))
                }
            }
            Tok::Sym(s) => {
                self.pos += 1;
                Ok(Val::Str(s))
            }
            Tok::LParen => {
                self.pos += 1;
                let v = self.parse_postfix_cond()?;
                if !self.eat(&Tok::RParen) {
                    return Err("expected `)`".into());
                }
                Ok(v)
            }
            Tok::LBracket => {
                self.pos += 1;
                let mut items = Vec::new();
                if !self.eat(&Tok::RBracket) {
                    loop {
                        items.push(self.parse_ternary()?);
                        if !self.eat(&Tok::Comma) {
                            break;
                        }
                        if self.peek() == Some(&Tok::RBracket) {
                            break;
                        }
                    }
                    if !self.eat(&Tok::RBracket) {
                        return Err("expected `]`".into());
                    }
                }
                Ok(Val::Array(items))
            }
            Tok::LBrace => {
                self.pos += 1;
                let mut pairs = Vec::new();
                if !self.eat(&Tok::RBrace) {
                    loop {
                        let key = if let Some(Tok::Ident(k)) = self.peek().cloned()
                            && self.toks.get(self.pos + 1) == Some(&Tok::Colon)
                        {
                            self.pos += 2;
                            Val::Str(k)
                        } else {
                            let k = self.parse_ternary()?;
                            if !self.eat(&Tok::Op("=>")) {
                                return Err("expected `=>` in hash literal".into());
                            }
                            k
                        };
                        let v = self.parse_ternary()?;
                        pairs.push((key, v));
                        if !self.eat(&Tok::Comma) {
                            break;
                        }
                        if self.peek() == Some(&Tok::RBrace) {
                            break;
                        }
                    }
                    if !self.eat(&Tok::RBrace) {
                        return Err("expected `}`".into());
                    }
                }
                Ok(Val::Hash(pairs))
            }
            Tok::Ident(name) => {
                self.pos += 1;
                match name.as_str() {
                    "true" => Ok(Val::Bool(true)),
                    "false" => Ok(Val::Bool(false)),
                    "nil" => Ok(Val::Nil),
                    "ENV" => Ok(Val::Builtin("ENV")),
                    "Rails" => Ok(Val::Builtin("Rails")),
                    "File" => Ok(Val::Builtin("File")),
                    "Etc" => Ok(Val::Builtin("Etc")),
                    "Socket" => Ok(Val::Builtin("Socket")),
                    "YAML" => Ok(Val::Builtin("YAML")),
                    "JSON" => Ok(Val::Builtin("JSON")),
                    "Integer" if self.eat(&Tok::LParen) => {
                        let args = self.parse_arg_list()?;
                        let s = args.first().ok_or("Integer() requires an argument")?;
                        match s {
                            Val::Int(n) => Ok(Val::Int(*n)),
                            Val::Str(t) => t
                                .trim()
                                .parse::<i64>()
                                .map(Val::Int)
                                .map_err(|e| format!("invalid value for Integer(): {t:?} ({e})")),
                            other => Err(format!("invalid value for Integer(): {}", other.inspect())),
                        }
                    }
                    "Float" if self.eat(&Tok::LParen) => {
                        let args = self.parse_arg_list()?;
                        let s = args.first().ok_or("Float() requires an argument")?;
                        match s {
                            Val::Float(f) => Ok(Val::Float(*f)),
                            Val::Int(n) => Ok(Val::Float(*n as f64)),
                            Val::Str(t) => t
                                .trim()
                                .parse::<f64>()
                                .map(Val::Float)
                                .map_err(|e| format!("invalid value for Float(): {t:?} ({e})")),
                            other => Err(format!("invalid value for Float(): {}", other.inspect())),
                        }
                    }
                    "String" if self.eat(&Tok::LParen) => {
                        let args = self.parse_arg_list()?;
                        Ok(Val::Str(args.first().map_or_else(String::new, Val::to_ruby_string)))
                    }
                    "Array" if self.eat(&Tok::LParen) => {
                        let args = self.parse_arg_list()?;
                        Ok(match args.into_iter().next() {
                            None | Some(Val::Nil) => Val::Array(vec![]),
                            Some(Val::Array(a)) => Val::Array(a),
                            Some(v) => Val::Array(vec![v]),
                        })
                    }
                    _ => {
                        if let Some(v) = self.vars.get(&name) {
                            Ok(v.clone())
                        } else {
                            Err(format!("unknown variable or constant `{name}` in ERB"))
                        }
                    }
                }
            }
            other => Err(format!("unexpected token `{other:?}` in ERB expression")),
        }
    }

    fn interpolate_string(&mut self, s: &str) -> Result<String, String> {
        let mut out = String::with_capacity(s.len());
        let bytes = s.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'#' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                i += 2;
                let start = i;
                let mut depth = 1usize;
                let mut q: Option<u8> = None;
                while i < bytes.len() && depth > 0 {
                    let b = bytes[i];
                    if let Some(quote) = q {
                        if b == b'\\' && i + 1 < bytes.len() {
                            i += 2;
                            continue;
                        }
                        if b == quote {
                            q = None;
                        }
                    } else if b == b'\'' || b == b'"' {
                        q = Some(b);
                    } else if b == b'{' {
                        depth += 1;
                    } else if b == b'}' {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    i += 1;
                }
                let inner = &s[start..i];
                if i < bytes.len() {
                    i += 1;
                }
                let val = eval_expr(inner, self.ctx, self.vars)?;
                out.push_str(&val.to_ruby_string());
            } else {
                let ch = s[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
        }
        Ok(out)
    }

    fn eval_index(&self, target: Val, idx: Val) -> Result<Val, String> {
        match target {
            Val::Builtin("ENV") => {
                let key = idx.to_ruby_string();
                Ok((self.ctx.env_lookup)(&key).map_or(Val::Nil, Val::Str))
            }
            Val::Array(items) => {
                let n = idx.to_i();
                let pos = if n < 0 {
                    (items.len() as i64 + n) as usize
                } else {
                    n as usize
                };
                Ok(items.get(pos).cloned().unwrap_or(Val::Nil))
            }
            Val::Hash(pairs) => {
                let key = idx.to_ruby_string();
                Ok(pairs
                    .into_iter()
                    .find(|(k, _)| k.to_ruby_string() == key)
                    .map_or(Val::Nil, |(_, v)| v))
            }
            Val::Str(s) => {
                let n = idx.to_i();
                let chars: Vec<char> = s.chars().collect();
                let pos = if n < 0 {
                    (chars.len() as i64 + n) as usize
                } else {
                    n as usize
                };
                Ok(chars.get(pos).map_or(Val::Nil, |c| Val::Str(c.to_string())))
            }
            Val::Nil => Ok(Val::Nil),
            other => Err(format!("cannot index into {}", other.inspect())),
        }
    }

    fn eval_block(&mut self, param: Option<&str>, arg: Val, body: &[Tok]) -> Result<Val, String> {
        let prev = param.and_then(|p| self.vars.get(p).cloned().map(|v| (p.to_string(), v)));
        if let Some(p) = param {
            self.vars.insert(p.to_string(), arg);
        }
        let mut sub = Parser { toks: body, pos: 0, ctx: self.ctx, vars: self.vars };
        let res = sub.parse_postfix_cond();
        if let Some(p) = param {
            if let Some((_, old)) = prev {
                self.vars.insert(p.to_string(), old);
            } else {
                self.vars.remove(p);
            }
        }
        res
    }

    fn eval_method(
        &mut self,
        recv: Val,
        method: &str,
        args: Vec<Val>,
        block: Option<(Option<String>, Vec<Tok>)>,
    ) -> Result<Val, String> {
        match (&recv, method) {
            (Val::Builtin("ENV"), "fetch") => {
                let key = args
                    .first()
                    .ok_or("ENV.fetch requires a key")?
                    .to_ruby_string();
                if let Some(v) = (self.ctx.env_lookup)(&key) {
                    return Ok(Val::Str(v));
                }
                if let Some(def) = args.get(1) {
                    return Ok(def.clone());
                }
                if let Some((param, body)) = block {
                    return self.eval_block(param.as_deref(), Val::Str(key), &body);
                }
                Err(format!("KeyError: key not found: {key:?}"))
            }
            (Val::Builtin("ENV"), "key?" | "has_key?" | "include?") => {
                let key = args.first().ok_or("ENV.key? requires a key")?.to_ruby_string();
                Ok(Val::Bool((self.ctx.env_lookup)(&key).is_some()))
            }
            (Val::Builtin("Rails"), "env") => Ok(Val::RailsEnv(self.ctx.rails_env.clone())),
            (Val::Builtin("Rails"), "root") => Ok(Val::RailsRoot(self.ctx.root.clone())),
            (Val::RailsEnv(e), "production?") => Ok(Val::Bool(e == "production")),
            (Val::RailsEnv(e), "development?") => Ok(Val::Bool(e == "development")),
            (Val::RailsEnv(e), "test?") => Ok(Val::Bool(e == "test")),
            (Val::RailsEnv(e), "local?") => Ok(Val::Bool(matches!(e.as_str(), "development" | "test"))),
            (Val::RailsEnv(e), "to_s") => Ok(Val::Str(e.clone())),
            (Val::RailsRoot(root), "join") => {
                let mut p = root.clone();
                for a in args {
                    p.push(a.to_ruby_string());
                }
                Ok(Val::RailsRoot(p))
            }
            (Val::RailsRoot(root), "to_s") => Ok(Val::Str(root.to_string_lossy().into_owned())),
            (Val::Builtin("Etc"), "nprocessors") => {
                let n = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
                Ok(Val::Int(n as i64))
            }
            (Val::Builtin("Socket"), "gethostname") => {
                Ok(Val::Str(hostname()))
            }
            (Val::Builtin("File"), "read") => {
                let p = resolve_path(&self.ctx.root, &args.first().ok_or("File.read requires path")?.to_ruby_string());
                fs::read_to_string(&p)
                    .map(Val::Str)
                    .map_err(|e| format!("File.read({}): {e}", p.display()))
            }
            (Val::Builtin("File"), "exist?" | "exists?") => {
                let p = resolve_path(&self.ctx.root, &args.first().ok_or("File.exist? requires path")?.to_ruby_string());
                Ok(Val::Bool(p.exists()))
            }
            (Val::Builtin("File"), "file?") => {
                let p = resolve_path(&self.ctx.root, &args.first().ok_or("File.file? requires path")?.to_ruby_string());
                Ok(Val::Bool(p.is_file()))
            }
            (Val::Builtin("File"), "directory?") => {
                let p = resolve_path(&self.ctx.root, &args.first().ok_or("File.directory? requires path")?.to_ruby_string());
                Ok(Val::Bool(p.is_dir()))
            }
            (Val::Builtin("File"), "join") => {
                let mut p = PathBuf::new();
                for a in args {
                    p.push(a.to_ruby_string());
                }
                Ok(Val::Str(p.to_string_lossy().into_owned()))
            }
            (Val::Builtin("File"), "expand_path") => {
                let path = args.first().ok_or("File.expand_path requires path")?.to_ruby_string();
                let base = args.get(1).map(|v| PathBuf::from(v.to_ruby_string())).unwrap_or_else(|| self.ctx.root.clone());
                Ok(Val::Str(normalize_path(&base.join(path)).to_string_lossy().into_owned()))
            }
            (Val::Builtin("File"), "dirname") => {
                let s = args.first().ok_or("File.dirname requires path")?.to_ruby_string();
                Ok(Val::Str(
                    Path::new(&s)
                        .parent()
                        .map_or_else(|| ".".to_string(), |p| p.to_string_lossy().into_owned()),
                ))
            }
            (Val::Builtin("File"), "basename") => {
                let s = args.first().ok_or("File.basename requires path")?.to_ruby_string();
                Ok(Val::Str(
                    Path::new(&s)
                        .file_name()
                        .map_or_else(String::new, |p| p.to_string_lossy().into_owned()),
                ))
            }
            (Val::Builtin("JSON"), "parse") => {
                let s = args.first().ok_or("JSON.parse requires string")?.to_ruby_string();
                let v: serde_json::Value = serde_json::from_str(&s).map_err(|e| format!("JSON.parse: {e}"))?;
                Ok(json_to_val(v))
            }
            (Val::Builtin("YAML"), "load" | "safe_load") => {
                let s = args.first().ok_or("YAML.load requires string")?.to_ruby_string();
                let v = canvas_core::yaml::decode(&s).map_err(|e| e.to_string())?;
                Ok(yaml_to_val(v))
            }
            (_, "nil?") => Ok(Val::Bool(matches!(recv, Val::Nil))),
            (_, "blank?") => Ok(Val::Bool(recv.is_blank())),
            (_, "present?") => Ok(Val::Bool(!recv.is_blank())),
            (_, "presence") => Ok(if recv.is_blank() { Val::Nil } else { recv }),
            (_, "empty?") => Ok(Val::Bool(recv.is_empty())),
            (_, "to_s") => Ok(Val::Str(recv.to_ruby_string())),
            (_, "to_sym") => Ok(Val::Str(recv.to_ruby_string())),
            (_, "to_i") => Ok(Val::Int(recv.to_i())),
            (_, "to_f") => Ok(Val::Float(recv.to_f())),
            (_, "freeze" | "dup") => Ok(recv),
            // String methods
            (Val::Str(s), "strip") => Ok(Val::Str(s.trim().to_string())),
            (Val::Str(s), "lstrip") => Ok(Val::Str(s.trim_start().to_string())),
            (Val::Str(s), "rstrip") => Ok(Val::Str(s.trim_end().to_string())),
            (Val::Str(s), "chomp") => {
                let sep = args.first().map(Val::to_ruby_string);
                let out = match sep {
                    Some(suffix) => s.strip_suffix(&suffix).unwrap_or(s).to_string(),
                    None => s.strip_suffix("\r\n").or_else(|| s.strip_suffix('\n')).unwrap_or(s).to_string(),
                };
                Ok(Val::Str(out))
            }
            (Val::Str(s), "downcase") => Ok(Val::Str(s.to_lowercase())),
            (Val::Str(s), "upcase") => Ok(Val::Str(s.to_uppercase())),
            (Val::Str(s), "length" | "size") => Ok(Val::Int(s.chars().count() as i64)),
            (Val::Str(s), "split") => {
                let parts: Vec<Val> = match args.first() {
                    None | Some(Val::Nil) => s.split_whitespace().map(|p| Val::Str(p.to_string())).collect(),
                    Some(sep) => s.split(&sep.to_ruby_string()).map(|p| Val::Str(p.to_string())).collect(),
                };
                Ok(Val::Array(parts))
            }
            (Val::Str(s), "start_with?") => {
                Ok(Val::Bool(args.iter().any(|a| s.starts_with(&a.to_ruby_string()))))
            }
            (Val::Str(s), "end_with?") => {
                Ok(Val::Bool(args.iter().any(|a| s.ends_with(&a.to_ruby_string()))))
            }
            (Val::Str(s), "include?") => {
                let needle = args.first().ok_or("include? requires argument")?.to_ruby_string();
                Ok(Val::Bool(s.contains(&needle)))
            }
            (Val::Str(s), "gsub") => {
                let pat = args.first().ok_or("gsub requires pattern")?.to_ruby_string();
                let rep = args.get(1).ok_or("gsub requires replacement")?.to_ruby_string();
                Ok(Val::Str(s.replace(&pat, &rep)))
            }
            (Val::Str(s), "sub") => {
                let pat = args.first().ok_or("sub requires pattern")?.to_ruby_string();
                let rep = args.get(1).ok_or("sub requires replacement")?.to_ruby_string();
                Ok(Val::Str(s.replacen(&pat, &rep, 1)))
            }
            // Numeric methods & ActiveSupport units
            (Val::Int(n), "abs") => Ok(Val::Int(n.abs())),
            (Val::Int(n), "positive?") => Ok(Val::Bool(*n > 0)),
            (Val::Int(n), "negative?") => Ok(Val::Bool(*n < 0)),
            (Val::Int(n), "zero?") => Ok(Val::Bool(*n == 0)),
            (Val::Int(n), "even?") => Ok(Val::Bool(*n % 2 == 0)),
            (Val::Int(n), "odd?") => Ok(Val::Bool(*n % 2 != 0)),
            (Val::Int(n), "clamp") => {
                let lo = args.first().ok_or("clamp requires min")?.to_i();
                let hi = args.get(1).ok_or("clamp requires max")?.to_i();
                Ok(Val::Int((*n).clamp(lo, hi)))
            }
            (Val::Int(n), "second" | "seconds") => Ok(Val::Int(*n)),
            (Val::Int(n), "minute" | "minutes") => Ok(Val::Int(n * 60)),
            (Val::Int(n), "hour" | "hours") => Ok(Val::Int(n * 3600)),
            (Val::Int(n), "day" | "days") => Ok(Val::Int(n * 86_400)),
            (Val::Int(n), "kilobyte" | "kilobytes") => Ok(Val::Int(n * 1024)),
            (Val::Int(n), "megabyte" | "megabytes") => Ok(Val::Int(n * 1024 * 1024)),
            (Val::Int(n), "gigabyte" | "gigabytes") => Ok(Val::Int(n * 1024 * 1024 * 1024)),
            // Array methods
            (Val::Array(a), "length" | "size" | "count") => Ok(Val::Int(a.len() as i64)),
            (Val::Array(a), "first") => Ok(a.first().cloned().unwrap_or(Val::Nil)),
            (Val::Array(a), "last") => Ok(a.last().cloned().unwrap_or(Val::Nil)),
            (Val::Array(a), "join") => {
                let sep = args.first().map_or_else(String::new, Val::to_ruby_string);
                Ok(Val::Str(a.iter().map(Val::to_ruby_string).collect::<Vec<_>>().join(&sep)))
            }
            (Val::Array(a), "include?") => {
                let target = args.first().ok_or("include? requires argument")?;
                Ok(Val::Bool(a.iter().any(|x| vals_eq(x, target))))
            }
            (Val::Array(a), "compact") => {
                Ok(Val::Array(a.iter().filter(|v| !matches!(v, Val::Nil)).cloned().collect()))
            }
            (Val::Array(a), "reverse") => {
                let mut out = a.clone();
                out.reverse();
                Ok(Val::Array(out))
            }
            (Val::Array(a), "min") => {
                let mut best = a.first().cloned().unwrap_or(Val::Nil);
                for item in a.iter().skip(1) {
                    if vals_cmp(item, &best)? < 0 {
                        best = item.clone();
                    }
                }
                Ok(best)
            }
            (Val::Array(a), "max") => {
                let mut best = a.first().cloned().unwrap_or(Val::Nil);
                for item in a.iter().skip(1) {
                    if vals_cmp(item, &best)? > 0 {
                        best = item.clone();
                    }
                }
                Ok(best)
            }
            (Val::Array(a), "map" | "collect") => {
                let (param, body) = block.ok_or("map requires a block")?;
                let mut res = Vec::with_capacity(a.len());
                for item in a.clone() {
                    res.push(self.eval_block(param.as_deref(), item, &body)?);
                }
                Ok(Val::Array(res))
            }
            (Val::Array(a), "select" | "filter") => {
                let (param, body) = block.ok_or("select requires a block")?;
                let mut res = Vec::new();
                for item in a.clone() {
                    if self.eval_block(param.as_deref(), item.clone(), &body)?.truthy() {
                        res.push(item);
                    }
                }
                Ok(Val::Array(res))
            }
            (Val::Array(a), "reject") => {
                let (param, body) = block.ok_or("reject requires a block")?;
                let mut res = Vec::new();
                for item in a.clone() {
                    if !self.eval_block(param.as_deref(), item.clone(), &body)?.truthy() {
                        res.push(item);
                    }
                }
                Ok(Val::Array(res))
            }
            (Val::Range(a, b, excl), "to_a") => {
                let end = if *excl { *b } else { *b + 1 };
                Ok(Val::Array((*a..end).map(Val::Int).collect()))
            }
            // Hash methods
            (Val::Hash(h), "fetch") => {
                let key = args.first().ok_or("Hash#fetch requires key")?.to_ruby_string();
                if let Some((_, v)) = h.iter().find(|(k, _)| k.to_ruby_string() == key) {
                    return Ok(v.clone());
                }
                if let Some(def) = args.get(1) {
                    return Ok(def.clone());
                }
                if let Some((param, body)) = block {
                    return self.eval_block(param.as_deref(), Val::Str(key), &body);
                }
                Err(format!("KeyError: key not found: {key:?}"))
            }
            (Val::Hash(h), "key?" | "has_key?" | "include?") => {
                let key = args.first().ok_or("key? requires key")?.to_ruby_string();
                Ok(Val::Bool(h.iter().any(|(k, _)| k.to_ruby_string() == key)))
            }
            (Val::Hash(h), "keys") => Ok(Val::Array(h.iter().map(|(k, _)| k.clone()).collect())),
            (Val::Hash(h), "values") => Ok(Val::Array(h.iter().map(|(_, v)| v.clone()).collect())),
            (Val::Hash(h), "dig") => {
                let mut cur = Val::Hash(h.clone());
                for a in args {
                    cur = self.eval_index(cur, a)?;
                }
                Ok(cur)
            }
            _ => Err(format!("unsupported ERB method `{method}` on {}", recv.inspect())),
        }
    }
}

fn eval_add(left: Val, right: Val) -> Result<Val, String> {
    match (left, right) {
        (Val::Int(a), Val::Int(b)) => Ok(Val::Int(a + b)),
        (Val::Float(a), Val::Float(b)) => Ok(Val::Float(a + b)),
        (Val::Int(a), Val::Float(b)) => Ok(Val::Float(a as f64 + b)),
        (Val::Float(a), Val::Int(b)) => Ok(Val::Float(a + b as f64)),
        (Val::Str(a), Val::Str(b)) => Ok(Val::Str(format!("{a}{b}"))),
        (Val::Array(mut a), Val::Array(b)) => {
            a.extend(b);
            Ok(Val::Array(a))
        }
        (a, b) => Err(format!("cannot add {} and {}", a.inspect(), b.inspect())),
    }
}

fn vals_eq(a: &Val, b: &Val) -> bool {
    match (a, b) {
        (Val::Int(x), Val::Float(y)) => (*x as f64) == *y,
        (Val::Float(x), Val::Int(y)) => *x == (*y as f64),
        (Val::RailsEnv(x), Val::Str(y)) | (Val::Str(y), Val::RailsEnv(x)) => x == y,
        (Val::RailsRoot(x), Val::Str(y)) | (Val::Str(y), Val::RailsRoot(x)) => {
            x.to_string_lossy() == y.as_str()
        }
        _ => a == b,
    }
}

fn vals_cmp(a: &Val, b: &Val) -> Result<i32, String> {
    match (a, b) {
        (Val::Int(x), Val::Int(y)) => Ok(x.cmp(y) as i32),
        (Val::Int(x), Val::Float(y)) => Ok((*x as f64).total_cmp(y) as i32),
        (Val::Float(x), Val::Int(y)) => Ok(x.total_cmp(&(*y as f64)) as i32),
        (Val::Float(x), Val::Float(y)) => Ok(x.total_cmp(y) as i32),
        (Val::Str(x), Val::Str(y)) => Ok(x.cmp(y) as i32),
        _ => Err(format!("cannot compare {} and {}", a.inspect(), b.inspect())),
    }
}

fn resolve_path(root: &Path, raw: &str) -> PathBuf {
    let p = Path::new(raw);
    if p.is_absolute() { p.to_path_buf() } else { root.join(p) }
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

fn hostname() -> String {
    if let Ok(h) = fs::read_to_string("/proc/sys/kernel/hostname") {
        let trimmed = h.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    env::var("HOSTNAME").unwrap_or_else(|_| "localhost".into())
}

fn json_to_val(v: serde_json::Value) -> Val {
    match v {
        serde_json::Value::Null => Val::Nil,
        serde_json::Value::Bool(b) => Val::Bool(b),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Val::Int(i)
            } else {
                Val::Float(n.as_f64().unwrap_or(0.0))
            }
        }
        serde_json::Value::String(s) => Val::Str(s),
        serde_json::Value::Array(a) => Val::Array(a.into_iter().map(json_to_val).collect()),
        serde_json::Value::Object(m) => {
            Val::Hash(m.into_iter().map(|(k, v)| (Val::Str(k), json_to_val(v))).collect())
        }
    }
}

fn yaml_to_val(v: canvas_core::yaml::Value) -> Val {
    use canvas_core::yaml::Value as Y;
    match v {
        Y::Nil => Val::Nil,
        Y::Bool(b) => Val::Bool(b),
        Y::Int(i) => Val::Int(i),
        Y::Float(f) => Val::Float(f),
        Y::Str(s) | Y::Symbol(s) => Val::Str(s),
        Y::Array(a) => Val::Array(a.into_iter().map(yaml_to_val).collect()),
        Y::Hash(pairs) | Y::HashWithIndifferentAccess(pairs) => {
            Val::Hash(pairs.into_iter().map(|(k, v)| (yaml_to_val(k), yaml_to_val(v))).collect())
        }
        _ => Val::Nil,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_ctx<'a>(lookup: &'a (dyn Fn(&str) -> Option<String> + Sync)) -> Context<'a> {
        Context::with_lookup("production", "/srv/canvas", lookup)
    }

    #[test]
    fn renders_database_yml_erb_with_anchors_and_conditionals() {
        let lookup = |k: &str| match k {
            "POSTGRES_PASSWORD" => Some("s3cret".into()),
            "CANVAS_DATABASE_HOST" => Some("db.internal".into()),
            "DB_TZ" => Some("America/Denver".into()),
            _ => None,
        };
        let tpl = r#"
common: &common
  adapter: postgresql
  host: <%= ENV.fetch('CANVAS_DATABASE_HOST', 'postgres') %>
  password: <%= ENV.fetch('POSTGRES_PASSWORD') %>
  port: <%= (ENV['DB_PORT'] || '5432').to_i %>
  <%# comment ignored %>
  <% if ENV['DB_TZ'].present? %>
  timezone: <%= ENV['DB_TZ'] %>
  <% end %>
production:
  <<: *common
  database: <%= ENV.fetch('CANVAS_DATABASE_PRODUCTION', 'canvas_production') %>
"#;
        let rendered = render(tpl, &test_ctx(&lookup)).unwrap();
        let doc = canvas_core::yaml::decode(&rendered).unwrap();
        let prod = doc.get("production").unwrap();
        assert_eq!(prod.get("host").and_then(|v| v.as_str()), Some("db.internal"));
        assert_eq!(prod.get("password").and_then(|v| v.as_str()), Some("s3cret"));
        assert_eq!(prod.get("port").and_then(|v| v.as_i64()), Some(5432));
        assert_eq!(prod.get("timezone").and_then(|v| v.as_str()), Some("America/Denver"));
        assert_eq!(prod.get("database").and_then(|v| v.as_str()), Some("canvas_production"));
    }

    #[test]
    fn supports_loops_locals_interpolation_and_rails_helpers() {
        let lookup = |k: &str| match k {
            "WORKER_COUNT" => Some("3".into()),
            "ENABLE_CONSUL" => Some("true".into()),
            "CONSUL_URL" => Some("http://127.0.0.1:8500".into()),
            _ => None,
        };
        let tpl = r#"
<% count = ENV.fetch('WORKER_COUNT', '1').to_i %>
<%= Rails.env %>:
  worker_max_job_count: <%= 10 * 2 %>
  worker_max_memory_usage: <%= 1.gigabyte %>
  workers:
  <% %w[fast slow].each do |q| %>
  - queue: <%= "canvas_#{q}" %>
    workers: <%= q == 'fast' ? count : 1 %>
  <% end %>
  <%- if ENV['ENABLE_CONSUL'] == 'true' -%>
  health_check:
    type: consul
    url: <%= ENV['CONSUL_URL'] %>
  <%- end -%>
"#;
        let rendered = render(tpl, &test_ctx(&lookup)).unwrap();
        let doc = canvas_core::yaml::decode(&rendered).unwrap();
        let prod = doc.get("production").unwrap();
        assert_eq!(prod.get("worker_max_job_count").and_then(|v| v.as_i64()), Some(20));
        assert_eq!(prod.get("worker_max_memory_usage").and_then(|v| v.as_i64()), Some(1_073_741_824));
        let workers = prod.get("workers").unwrap().as_array().unwrap();
        assert_eq!(workers.len(), 2);
        assert_eq!(workers[0].get("queue").and_then(|v| v.as_str()), Some("canvas_fast"));
        assert_eq!(workers[0].get("workers").and_then(|v| v.as_i64()), Some(3));
        assert_eq!(workers[1].get("queue").and_then(|v| v.as_str()), Some("canvas_slow"));
        assert_eq!(workers[1].get("workers").and_then(|v| v.as_i64()), Some(1));
        assert_eq!(
            prod.get("health_check").and_then(|h| h.get("type")).and_then(|v| v.as_str()),
            Some("consul")
        );
    }

    #[test]
    fn errors_on_missing_env_fetch_without_default() {
        let lookup = |_: &str| None;
        let err = render("pw: <%= ENV.fetch('REQUIRED_SECRET') %>", &test_ctx(&lookup)).unwrap_err();
        assert!(err.contains("REQUIRED_SECRET"), "{err}");
    }
}
