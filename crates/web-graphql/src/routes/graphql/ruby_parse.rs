//! graphql-ruby 2.5's lexer and parser (`GraphQL::Language::{Lexer,Parser}`),
//! ported only far enough to report the same parse error: message, line and
//! column. Valid documents are parsed again by `async_graphql_parser`.

#[derive(Debug, PartialEq)]
pub(super) struct ParseError {
    pub message: String,
    /// `None` for "Unexpected end of document" (Rails' `"locations": []`).
    pub at: Option<(usize, usize)>,
}

impl ParseError {
    pub fn to_json(&self) -> serde_json::Value {
        match self.at {
            Some((line, column)) => serde_json::json!({
                "message": self.message,
                "locations": [{ "line": line, "column": column }],
            }),
            None => serde_json::json!({ "message": self.message, "locations": [] }),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tok {
    Punct(&'static str, char),
    Ellipsis,
    Str,
    Int,
    Float,
    Ident,
    Kw(&'static str),
    Unknown,
}

impl Tok {
    fn name(self) -> &'static str {
        match self {
            Tok::Punct(n, _) => n,
            Tok::Ellipsis => "ELLIPSIS",
            Tok::Str => "STRING",
            Tok::Int => "INT",
            Tok::Float => "FLOAT",
            Tok::Ident => "IDENTIFIER",
            Tok::Kw(k) => k,
            Tok::Unknown => "UNKNOWN_CHAR",
        }
    }
}

const KEYWORDS: [(&str, &str); 19] = [
    ("on", "ON"), ("fragment", "FRAGMENT"), ("true", "TRUE"), ("false", "FALSE"), ("null", "NULL"),
    ("query", "QUERY"), ("mutation", "MUTATION"), ("subscription", "SUBSCRIPTION"), ("schema", "SCHEMA"),
    ("scalar", "SCALAR"), ("type", "TYPE"), ("extend", "EXTEND"), ("implements", "IMPLEMENTS"),
    ("interface", "INTERFACE"), ("union", "UNION"), ("enum", "ENUM"), ("input", "INPUT"),
    ("directive", "DIRECTIVE"), ("repeatable", "REPEATABLE"),
];

fn punct(b: u8) -> Option<Tok> {
    Some(Tok::Punct(
        match b {
            b'{' => "LCURLY",
            b'}' => "RCURLY",
            b'(' => "LPAREN",
            b')' => "RPAREN",
            b'[' => "LBRACKET",
            b']' => "RBRACKET",
            b':' => "COLON",
            b'$' => "VAR_SIGN",
            b'@' => "DIR_SIGN",
            b'=' => "EQUALS",
            b'!' => "BANG",
            b'|' => "PIPE",
            b'&' => "AMP",
            _ => return None,
        },
        b as char,
    ))
}

fn word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

type R<T> = Result<T, ParseError>;

struct Lexer<'a> {
    s: &'a str,
    b: &'a [u8],
    /// StringScanner#pos
    at: usize,
    /// StringScanner#matched_size (nil after a failed match)
    matched: Option<usize>,
    /// start of the current token (`@pos`, nil before the first)
    pos: Option<usize>,
    tokens: usize,
    max_tokens: usize,
    finished: bool,
}

impl<'a> Lexer<'a> {
    fn line_column(&self) -> (usize, usize) {
        // `@scanner.string[0..@pos]`: a character range taken at a byte offset
        let upto: String = match self.pos {
            Some(p) => self.s.chars().take(p + 1).collect(),
            None => String::new(),
        };
        let line = upto.matches('\n').count() + 1;
        // String#split drops trailing empty fields
        let column = upto.trim_end_matches('\n').rsplit('\n').next().map_or(0, |l| l.chars().count());
        (line, column)
    }

    fn error(&self, message: String) -> ParseError {
        ParseError { message, at: Some(self.line_column()) }
    }

    fn skip_ignored(&mut self) {
        let start = self.at;
        loop {
            match self.b.get(self.at) {
                Some(b'\t' | b'\n' | b'\r' | b' ' | b',') => self.at += 1,
                // `\#.*$`: up to (not including) a newline
                Some(b'#') => {
                    while self.b.get(self.at).is_some_and(|&c| c != b'\n') {
                        self.at += 1;
                    }
                }
                _ => break,
            }
        }
        self.matched = Some(self.at - start);
    }

    fn advance(&mut self) -> R<Option<Tok>> {
        self.skip_ignored();
        if self.at >= self.b.len() {
            self.finished = true;
            return Ok(None);
        }
        self.tokens += 1;
        if self.tokens > self.max_tokens {
            return Err(self.error("This query is too large to execute.".into()));
        }
        self.pos = Some(self.at);
        let c = self.b[self.at];
        if let Some(t) = punct(c) {
            self.at += 1;
            return Ok(Some(t));
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            let start = self.at;
            let mut end = start + 1;
            while end < self.b.len() && word(self.b[end]) {
                end += 1;
            }
            let text = &self.s[start..end];
            self.at = end;
            self.matched = Some(end - start);
            let first_is_kw = KEYWORDS.iter().any(|(k, _)| k.as_bytes()[0] == c);
            if first_is_kw && let Some((_, name)) = KEYWORDS.iter().find(|(k, _)| *k == text) {
                return Ok(Some(Tok::Kw(name)));
            }
            return Ok(Some(Tok::Ident));
        }
        if c.is_ascii_digit() || c == b'-' {
            if let Some((len, float)) = numeric(&self.b[self.at..]) {
                self.at += len;
                self.matched = Some(len);
                return Ok(Some(if float { Tok::Float } else { Tok::Int }));
            }
            // `@scanner.scan(/-\s?[a-z0-9]*/i)`
            let mut j = self.at;
            let value = if self.b[j] == b'-' {
                j += 1;
                if self.b.get(j).is_some_and(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)) {
                    j += 1;
                }
                while self.b.get(j).is_some_and(u8::is_ascii_alphanumeric) {
                    j += 1;
                }
                let v = self.s[self.at..j].to_string();
                self.at = j;
                format!(": {}", ruby_inspect(&v))
            } else {
                String::new()
            };
            return Err(self.error(format!("Expected type 'number', but it was malformed{value}.")));
        }
        if c == b'.' {
            if self.b.get(self.at + 1) != Some(&b'.') || self.b.get(self.at + 2) != Some(&b'.') {
                let end = (self.at + 3).min(self.b.len());
                let text = String::from_utf8_lossy(&self.b[self.at..end]).into_owned();
                return Err(self.error(format!("Expected `...`, actual: {}", ruby_inspect(&text))));
            }
            self.at += 3;
            return Ok(Some(Tok::Ellipsis));
        }
        if c == b'"' {
            if let Some(len) = block_string(&self.b[self.at..]).or_else(|| quoted_string(&self.b[self.at..])) {
                self.at += len;
                self.matched = Some(len);
                return Ok(Some(Tok::Str));
            }
            self.matched = None;
            return Err(self.error("Expected string or block string, but it was malformed".into()));
        }
        self.at += 1;
        Ok(Some(Tok::Unknown))
    }

    fn token_value(&self) -> String {
        let m = self.matched.unwrap_or(0);
        String::from_utf8_lossy(&self.b[self.at.saturating_sub(m)..self.at]).into_owned()
    }

    fn debug_token_value(&self, tok: Option<Tok>) -> String {
        match tok {
            Some(Tok::Punct(_, c)) => c.to_string(),
            Some(Tok::Ellipsis) => "...".into(),
            Some(Tok::Str) => self.token_value(),
            _ if self.matched.is_none() => {
                self.s.get(self.at..).and_then(|r| r.chars().next()).map(String::from).unwrap_or_default()
            }
            _ => self.token_value(),
        }
    }
}

/// `-?(0|[1-9][0-9]*)(\.[0-9]+[eE][+-]?[0-9]+|\.[0-9]+|[eE][+-]?[0-9]+)?`
fn numeric(b: &[u8]) -> Option<(usize, bool)> {
    let mut i = 0;
    if b.first() == Some(&b'-') {
        i += 1;
    }
    match b.get(i) {
        Some(b'0') => i += 1,
        Some(b'1'..=b'9') => {
            while b.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
        }
        _ => return None,
    }
    let digits = |mut j: usize| {
        let s = j;
        while b.get(j).is_some_and(u8::is_ascii_digit) {
            j += 1;
        }
        (j > s).then_some(j)
    };
    let exp = |j: usize| {
        if !matches!(b.get(j), Some(b'e' | b'E')) {
            return None;
        }
        let k = if matches!(b.get(j + 1), Some(b'+' | b'-')) { j + 2 } else { j + 1 };
        digits(k)
    };
    if b.get(i) == Some(&b'.')
        && let Some(j) = digits(i + 1)
    {
        return Some((exp(j).unwrap_or(j), true));
    }
    if let Some(j) = exp(i) {
        return Some((j, true));
    }
    Some((i, false))
}

/// QUOTED_STRING_REGEXP: `"` then escaped quotes, plain characters (no `"`, `\`,
/// newline), `\u` escapes or simple escapes, then `"`.
fn quoted_string(b: &[u8]) -> Option<usize> {
    let mut i = 1;
    loop {
        match b.get(i)? {
            b'"' => return Some(i + 1),
            b'\n' | b'\r' => return None,
            b'\\' => match b.get(i + 1)? {
                b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => i += 2,
                b'u' => {
                    let hex = |k: usize| b.get(k).is_some_and(u8::is_ascii_alphanumeric);
                    if (i + 2..i + 6).all(hex) {
                        i += 6;
                    } else if b.get(i + 2) == Some(&b'{') {
                        let mut k = i + 3;
                        while hex(k) {
                            k += 1;
                        }
                        if k - (i + 3) < 4 || b.get(k) != Some(&b'}') {
                            return None;
                        }
                        i = k + 1;
                    } else {
                        return None;
                    }
                }
                _ => return None,
            },
            _ => i += 1,
        }
    }
}

/// BLOCK_STRING_REGEXP: `"""` ... `"""`, where the body never holds `"""`
/// unless escaped.
fn block_string(b: &[u8]) -> Option<usize> {
    if !b.starts_with(b"\"\"\"") {
        return None;
    }
    let mut i = 3;
    loop {
        if b.get(i..i + 3) == Some(b"\"\"\"") {
            return Some(i + 3);
        }
        match b.get(i)? {
            b'\\' if b.get(i + 1..i + 4) == Some(b"\"\"\"") => i += 4,
            _ => i += 1,
        }
    }
}

/// Ruby's `String#inspect` for the ASCII and UTF-8 text a lexer error shows.
pub(super) fn ruby_inspect(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\u{0c}' => out.push_str("\\f"),
            '\u{0b}' => out.push_str("\\v"),
            '\u{08}' => out.push_str("\\b"),
            '\u{07}' => out.push_str("\\a"),
            '\u{1b}' => out.push_str("\\e"),
            '#' => out.push('#'),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => out.push_str(&format!("\\x{:02X}", c as u32)),
            c => out.push(c),
        }
    }
    // `#{`, `#$` and `#@` are escaped by inspect
    out.replace("#{", "\\#{").replace("#$", "\\#$").replace("#@", "\\#@") + "\""
}

/// A value literal, as graphql-ruby's parser builds it (`Int` and `Float`
/// already converted with `to_i` and `to_f`).
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Val {
    Int(String),
    Float(f64),
    Str(String),
    Bool(bool),
    Null,
    Enum(String),
    List(Vec<Val>),
    Object(usize, Vec<Arg>),
    Var(usize, String),
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum TypeRef {
    Named(String),
    List(Box<TypeRef>),
    NonNull(Box<TypeRef>),
}

impl TypeRef {
    pub fn base(&self) -> &str {
        match self {
            TypeRef::Named(n) => n,
            TypeRef::List(t) | TypeRef::NonNull(t) => t.base(),
        }
    }
}

impl std::fmt::Display for TypeRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TypeRef::Named(n) => f.write_str(n),
            TypeRef::List(t) => write!(f, "[{t}]"),
            TypeRef::NonNull(t) => write!(f, "{t}!"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Arg {
    pub pos: usize,
    pub name: String,
    pub value: Val,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Directive {
    pub pos: usize,
    pub name: String,
    pub args: Vec<Arg>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Field {
    pub pos: usize,
    pub alias: Option<String>,
    pub name: String,
    pub args: Vec<Arg>,
    pub directives: Vec<Directive>,
    pub selections: Vec<Selection>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Selection {
    Field(Field),
    Spread { pos: usize, name: String, directives: Vec<Directive> },
    Inline { pos: usize, on: Option<String>, directives: Vec<Directive>, selections: Vec<Selection> },
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct VarDef {
    pub pos: usize,
    pub name: String,
    pub ty: TypeRef,
    pub default: Option<Val>,
    pub directives: Vec<Directive>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Operation {
    pub pos: usize,
    pub kind: &'static str,
    pub name: Option<String>,
    pub vars: Vec<VarDef>,
    pub directives: Vec<Directive>,
    pub selections: Vec<Selection>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Fragment {
    pub pos: usize,
    pub name: Option<String>,
    pub on: String,
    pub directives: Vec<Directive>,
    pub selections: Vec<Selection>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Definition {
    Operation(Operation),
    Fragment(Fragment),
    /// A type system definition or extension, at its position.
    TypeSystem(usize),
}

pub(super) struct Document<'a> {
    text: &'a str,
    pub definitions: Vec<Definition>,
}

impl Document<'_> {
    /// `Parser#line_at` and `#column_at`: a node's byte position.
    pub fn line_col(&self, pos: usize) -> (usize, usize) {
        let before = &self.text.as_bytes()[..pos.min(self.text.len())];
        let line = before.iter().filter(|&&b| b == b'\n').count() + 1;
        // past the last line break, the column counts from the document start
        let more = self.text.as_bytes().get(pos..).is_some_and(|rest| rest.contains(&b'\n'));
        let column = match before.iter().rposition(|&b| b == b'\n') {
            Some(nl) if more => pos - nl,
            _ => pos + 1,
        };
        (line, column)
    }
}

struct Parser<'a> {
    lx: Lexer<'a>,
    tok: Option<Tok>,
    depth: usize,
}

/// Ruby raises SystemStackError long before this; any document that deep
/// is "too large" to Rails as well.
const MAX_NESTING: usize = 2_000;

impl Parser<'_> {
    fn advance(&mut self) -> R<()> {
        self.tok = self.lx.advance()?;
        Ok(())
    }

    fn at(&self, name: &str) -> bool {
        self.tok.is_some_and(|t| t.name() == name)
    }

    fn pos(&self) -> usize {
        self.lx.pos.unwrap_or(0)
    }

    /// `Parser#raise_parse_error` names the position in the message too;
    /// the lexer's own errors don't.
    fn fail(&self, message: String) -> ParseError {
        let (line, column) = self.lx.line_column();
        self.lx.error(format!("{message} at [{line}, {column}]"))
    }

    fn expect(&mut self, name: &str) -> R<()> {
        if !self.at(name) {
            let actual = self.tok.map_or("(none)", Tok::name);
            let dbg = ruby_inspect(&self.debug_token_value()?);
            return Err(self.fail(format!("Expected {name}, actual: {actual} ({dbg})")));
        }
        self.advance()
    }

    fn expect_one_of(&self, names: &[&str]) -> ParseError {
        let actual = self.tok.map_or("NOTHING", Tok::name);
        let dbg = match self.debug_token_value() {
            Ok(v) => ruby_inspect(&v),
            Err(e) => return e,
        };
        self.fail(format!("Expected one of {}, actual: {actual} ({dbg})", names.join(", ")))
    }

    /// `Lexer#debug_token_value`: a STRING token shows its decoded value.
    fn debug_token_value(&self) -> R<String> {
        if self.tok == Some(Tok::Str) {
            return self.string_value();
        }
        Ok(self.lx.debug_token_value(self.tok))
    }

    /// `Lexer#string_value` of the current STRING token.
    fn string_value(&self) -> R<String> {
        let raw = self.lx.token_value();
        if let Some(body) = raw.strip_prefix("\"\"\"").and_then(|r| r.strip_suffix("\"\"\"")) {
            return Ok(trim_block(&body.replace("\\\"\"\"", "\"\"\"")));
        }
        let body = raw.strip_prefix('"').and_then(|r| r.strip_suffix('"')).unwrap_or(&raw);
        unescape(body).ok_or_else(|| self.lx.error(format!("Bad unicode escape in {}", ruby_inspect(body))))
    }

    fn nest<T>(&mut self, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        self.depth += 1;
        if self.depth > MAX_NESTING {
            return Err(ParseError { message: "This query is too large to execute.".into(), at: None });
        }
        let out = f(self);
        self.depth -= 1;
        out
    }

    fn document(&mut self) -> R<Vec<Definition>> {
        self.advance()?;
        if self.tok.is_none() {
            return Err(ParseError { message: "Unexpected end of document".into(), at: None });
        }
        let mut defs = vec![self.definition()?];
        while !self.lx.finished {
            defs.push(self.definition()?);
        }
        Ok(defs)
    }

    fn definition(&mut self) -> R<Definition> {
        match self.tok.map(Tok::name) {
            Some("FRAGMENT") => {
                let pos = self.pos();
                self.expect("FRAGMENT")?;
                let name = if self.at("ON") { None } else { Some(self.name()?) };
                self.expect("ON")?;
                let on = self.name()?;
                let directives = self.directives()?;
                let selections = self.selection_set()?;
                Ok(Definition::Fragment(Fragment { pos, name, on, directives, selections }))
            }
            Some("QUERY" | "MUTATION" | "SUBSCRIPTION" | "LCURLY") => {
                let pos = self.pos();
                let kind = if self.at("LCURLY") { "query" } else { self.operation_type()? };
                let name = match self.tok.map(Tok::name) {
                    Some("LPAREN" | "LCURLY" | "DIR_SIGN") => None,
                    _ => Some(self.name()?),
                };
                let mut vars = Vec::new();
                if self.at("LPAREN") {
                    self.expect("LPAREN")?;
                    while !self.at("RPAREN") {
                        let pos = self.pos();
                        self.expect("VAR_SIGN")?;
                        let name = self.name()?;
                        self.expect("COLON")?;
                        let Some(ty) = self.ty()? else {
                            return Err(self.fail(format!("Missing type definition for variable: ${name}")));
                        };
                        let default = if self.at("EQUALS") {
                            self.advance()?;
                            Some(self.value()?)
                        } else {
                            None
                        };
                        let directives = self.directives()?;
                        vars.push(VarDef { pos, name, ty, default, directives });
                    }
                    self.expect("RPAREN")?;
                }
                let directives = self.directives()?;
                let selections = self.selection_set()?;
                Ok(Definition::Operation(Operation { pos, kind, name, vars, directives, selections }))
            }
            Some("EXTEND") => {
                let pos = self.pos();
                self.advance()?;
                match self.tok.map(Tok::name) {
                    Some("SCALAR") => {
                        self.advance()?;
                        self.name()?;
                        self.directives()?;
                    }
                    Some("TYPE") => {
                        self.advance()?;
                        self.name()?;
                        self.implements()?;
                        self.directives()?;
                        if self.at("LCURLY") {
                            self.field_definitions()?;
                        }
                    }
                    Some("INTERFACE") => {
                        self.advance()?;
                        self.name()?;
                        self.directives()?;
                        self.implements()?;
                        if self.at("LCURLY") {
                            self.field_definitions()?;
                        }
                    }
                    Some("UNION") => {
                        self.advance()?;
                        self.name()?;
                        self.directives()?;
                        self.union_members()?;
                    }
                    Some("ENUM") => {
                        self.advance()?;
                        self.name()?;
                        self.directives()?;
                        self.enum_values()?;
                    }
                    Some("INPUT") => {
                        self.advance()?;
                        self.name()?;
                        self.directives()?;
                        self.input_fields()?;
                    }
                    Some("SCHEMA") => {
                        self.advance()?;
                        self.directives()?;
                        if self.at("LCURLY") {
                            self.advance()?;
                            self.schema_ops()?;
                        }
                    }
                    _ => return Err(self.expect_one_of(&["SCHEMA", "SCALAR", "TYPE", "ENUM", "INPUT", "UNION", "INTERFACE"])),
                }
                Ok(Definition::TypeSystem(pos))
            }
            _ => {
                let pos = self.pos();
                if self.at("STRING") {
                    self.string_value()?;
                    self.expect("STRING")?;
                }
                match self.tok.map(Tok::name) {
                    Some("SCHEMA") => {
                        self.advance()?;
                        self.directives()?;
                        self.expect("LCURLY")?;
                        self.schema_ops()?;
                    }
                    Some("DIRECTIVE") => {
                        self.advance()?;
                        self.expect("DIR_SIGN")?;
                        self.name()?;
                        self.argument_definitions()?;
                        if self.at("REPEATABLE") {
                            self.advance()?;
                        }
                        self.expect("ON")?;
                        self.name()?;
                        while self.at("PIPE") {
                            self.advance()?;
                            self.name()?;
                        }
                    }
                    Some("TYPE") => {
                        self.advance()?;
                        self.name()?;
                        self.implements()?;
                        self.directives()?;
                        if self.at("LCURLY") {
                            self.field_definitions()?;
                        }
                    }
                    Some("INTERFACE") => {
                        self.advance()?;
                        self.name()?;
                        self.implements()?;
                        self.directives()?;
                        self.field_definitions()?;
                    }
                    Some("UNION") => {
                        self.advance()?;
                        self.name()?;
                        self.directives()?;
                        self.union_members()?;
                    }
                    Some("SCALAR") => {
                        self.advance()?;
                        self.name()?;
                        self.directives()?;
                    }
                    Some("ENUM") => {
                        self.advance()?;
                        self.name()?;
                        self.directives()?;
                        self.enum_values()?;
                    }
                    Some("INPUT") => {
                        self.advance()?;
                        self.name()?;
                        self.directives()?;
                        self.input_fields()?;
                    }
                    _ => return Err(self.expect_one_of(&["SCHEMA", "SCALAR", "TYPE", "ENUM", "INPUT", "UNION", "INTERFACE"])),
                }
                Ok(Definition::TypeSystem(pos))
            }
        }
    }

    /// The `{ query: X ... }` body after its opening brace.
    fn schema_ops(&mut self) -> R<()> {
        while !self.at("RCURLY") {
            if self.at("QUERY") || self.at("MUTATION") || self.at("SUBSCRIPTION") {
                self.advance()?;
                self.expect("COLON")?;
                self.name()?;
            } else {
                return Err(self.expect_one_of(&["QUERY", "MUTATION", "SUBSCRIPTION"]));
            }
        }
        self.expect("RCURLY")
    }

    fn description(&mut self) -> R<()> {
        if self.at("STRING") {
            self.string_value()?;
            self.expect("STRING")?;
        }
        Ok(())
    }

    fn input_fields(&mut self) -> R<()> {
        if self.at("LCURLY") {
            self.expect("LCURLY")?;
            while !self.at("RCURLY") {
                self.input_value_definition()?;
            }
            self.expect("RCURLY")?;
        }
        Ok(())
    }

    fn enum_values(&mut self) -> R<()> {
        if self.at("LCURLY") {
            self.expect("LCURLY")?;
            while !self.at("RCURLY") {
                self.description()?;
                if self.at("TRUE") || self.at("FALSE") || self.at("NULL") {
                    self.expect("IDENTIFIER")?;
                } else {
                    self.name()?;
                }
                self.directives()?;
            }
            self.expect("RCURLY")?;
        }
        Ok(())
    }

    fn union_members(&mut self) -> R<()> {
        if self.at("EQUALS") {
            self.expect("EQUALS")?;
            if self.at("PIPE") {
                self.advance()?;
            }
            self.name()?;
            while self.at("PIPE") {
                self.advance()?;
                self.name()?;
            }
        }
        Ok(())
    }

    fn implements(&mut self) -> R<()> {
        if self.at("IMPLEMENTS") {
            self.advance()?;
            loop {
                if self.at("AMP") {
                    self.advance()?;
                }
                if !self.at("IDENTIFIER") {
                    break;
                }
                self.name()?;
            }
        }
        Ok(())
    }

    fn field_definitions(&mut self) -> R<()> {
        self.expect("LCURLY")?;
        while !self.at("RCURLY") {
            self.description()?;
            self.name()?;
            self.argument_definitions()?;
            self.expect("COLON")?;
            self.ty()?;
            self.directives()?;
        }
        self.expect("RCURLY")
    }

    fn argument_definitions(&mut self) -> R<()> {
        if self.at("LPAREN") {
            self.advance()?;
            while !self.at("RPAREN") {
                self.input_value_definition()?;
            }
            self.expect("RPAREN")?;
        }
        Ok(())
    }

    fn input_value_definition(&mut self) -> R<()> {
        self.description()?;
        self.name()?;
        self.expect("COLON")?;
        self.ty()?;
        if self.at("EQUALS") {
            self.advance()?;
            self.value()?;
        }
        self.directives()?;
        Ok(())
    }

    /// `Parser#type`: `None` where Ruby returns nil.
    fn ty(&mut self) -> R<Option<TypeRef>> {
        self.nest(|p| {
            let parsed = match p.tok.map(Tok::name) {
                Some("IDENTIFIER") => Some(TypeRef::Named(p.name()?)),
                Some("LBRACKET") => {
                    p.expect("LBRACKET")?;
                    let inner = p.ty()?;
                    p.expect("RBRACKET")?;
                    inner.map(|t| TypeRef::List(Box::new(t)))
                }
                _ => None,
            };
            if p.at("BANG")
                && let Some(t) = parsed
            {
                p.expect("BANG")?;
                return Ok(Some(TypeRef::NonNull(Box::new(t))));
            }
            Ok(parsed)
        })
    }

    fn operation_type(&mut self) -> R<&'static str> {
        let kind = match self.tok.map(Tok::name) {
            Some("QUERY") => "query",
            Some("MUTATION") => "mutation",
            Some("SUBSCRIPTION") => "subscription",
            _ => return Err(self.expect_one_of(&["QUERY", "MUTATION", "SUBSCRIPTION"])),
        };
        self.advance()?;
        Ok(kind)
    }

    fn selection_set(&mut self) -> R<Vec<Selection>> {
        self.nest(|p| {
            p.expect("LCURLY")?;
            let mut out = Vec::new();
            while !p.at("RCURLY") {
                let pos = p.pos();
                if p.at("ELLIPSIS") {
                    p.advance()?;
                    match p.tok.map(Tok::name) {
                        Some("ON" | "DIR_SIGN" | "LCURLY") => {
                            let on = if p.at("ON") {
                                p.advance()?;
                                Some(p.name()?)
                            } else {
                                None
                            };
                            let directives = p.directives()?;
                            let selections = p.selection_set()?;
                            out.push(Selection::Inline { pos, on, directives, selections });
                        }
                        _ => {
                            let name = if p.at("ON") {
                                p.expect("IDENTIFIER")?;
                                String::new()
                            } else {
                                p.name()?
                            };
                            let directives = p.directives()?;
                            out.push(Selection::Spread { pos, name, directives });
                        }
                    }
                } else {
                    let mut name = p.name()?;
                    let mut alias = None;
                    if p.at("COLON") {
                        p.advance()?;
                        alias = Some(name);
                        name = p.name()?;
                    }
                    let args = if p.at("LPAREN") { p.arguments()? } else { Vec::new() };
                    let directives = if p.at("DIR_SIGN") { p.directives()? } else { Vec::new() };
                    let selections = if p.at("LCURLY") { p.selection_set()? } else { Vec::new() };
                    out.push(Selection::Field(Field { pos, alias, name, args, directives, selections }));
                }
            }
            p.expect("RCURLY")?;
            Ok(out)
        })
    }

    fn name(&mut self) -> R<String> {
        match self.tok {
            Some(Tok::Ident | Tok::Kw(_)) => {
                let text = self.lx.token_value();
                self.advance()?;
                Ok(text)
            }
            _ => {
                self.expect("NAME")?;
                unreachable!("expect fails without a name")
            }
        }
    }

    fn directives(&mut self) -> R<Vec<Directive>> {
        let mut out = Vec::new();
        while self.at("DIR_SIGN") {
            let pos = self.pos();
            self.advance()?;
            let name = self.name()?;
            let args = self.arguments()?;
            out.push(Directive { pos, name, args });
        }
        Ok(out)
    }

    fn arguments(&mut self) -> R<Vec<Arg>> {
        let mut args = Vec::new();
        if self.at("LPAREN") {
            self.advance()?;
            while !self.at("RPAREN") {
                let pos = self.pos();
                let name = self.name()?;
                self.expect("COLON")?;
                let value = self.value()?;
                args.push(Arg { pos, name, value });
            }
            if args.is_empty() {
                self.expect("ARGUMENT_NAME")?;
            }
            self.expect("RPAREN")?;
        }
        Ok(args)
    }

    fn value(&mut self) -> R<Val> {
        self.nest(|p| match p.tok {
            Some(Tok::Int) => {
                let v = p.lx.token_value();
                p.advance()?;
                Ok(Val::Int(v))
            }
            Some(Tok::Float) => {
                let v = p.lx.token_value();
                p.advance()?;
                Ok(Val::Float(v.parse().unwrap_or(0.0)))
            }
            Some(Tok::Str) => {
                let v = p.string_value()?;
                p.expect("STRING")?;
                Ok(Val::Str(v))
            }
            Some(Tok::Kw("TRUE")) => {
                p.advance()?;
                Ok(Val::Bool(true))
            }
            Some(Tok::Kw("FALSE")) => {
                p.advance()?;
                Ok(Val::Bool(false))
            }
            Some(Tok::Kw("NULL")) => {
                p.advance()?;
                Ok(Val::Null)
            }
            Some(Tok::Ident | Tok::Kw(_)) => {
                let v = p.lx.token_value();
                p.advance()?;
                Ok(Val::Enum(v))
            }
            Some(Tok::Punct("LBRACKET", _)) => {
                p.advance()?;
                let mut list = Vec::new();
                while !p.at("RBRACKET") {
                    list.push(p.value()?);
                }
                p.expect("RBRACKET")?;
                Ok(Val::List(list))
            }
            Some(Tok::Punct("LCURLY", _)) => {
                let start = p.pos();
                p.advance()?;
                let mut args = Vec::new();
                while !p.at("RCURLY") {
                    let pos = p.pos();
                    let name = p.name()?;
                    p.expect("COLON")?;
                    let value = p.value()?;
                    args.push(Arg { pos, name, value });
                }
                p.expect("RCURLY")?;
                Ok(Val::Object(start, args))
            }
            Some(Tok::Punct("VAR_SIGN", _)) => {
                let pos = p.pos();
                p.advance()?;
                Ok(Val::Var(pos, p.name()?))
            }
            _ => {
                p.expect("VALUE")?;
                unreachable!("expect fails without a value")
            }
        })
    }
}

/// `Lexer#string_value` for a quoted string's body: `None` for a bad escape.
fn unescape(body: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = body.chars().peekable();
    let hex4 = |s: &str| (s.len() == 4 && s.chars().all(|c| c.is_ascii_hexdigit())).then(|| u32::from_str_radix(s, 16).ok()).flatten();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next()? {
            '"' => out.push('"'),
            '\\' => out.push('\\'),
            '/' => out.push('/'),
            'b' => out.push('\u{08}'),
            'f' => out.push('\u{0c}'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'u' => {
                let rest: String = chars.clone().collect();
                let (cp, used) = if let Some(braced) = rest.strip_prefix('{') {
                    let end = braced.find('}')?;
                    let digits = &braced[..end];
                    if digits.len() < 4 || !digits.chars().all(|c| c.is_ascii_hexdigit()) {
                        return None;
                    }
                    (u32::from_str_radix(digits, 16).ok()?, end + 2)
                } else {
                    (hex4(rest.get(..4)?)?, 4)
                };
                for _ in 0..used {
                    chars.next();
                }
                let rest: String = chars.clone().collect();
                let low = rest.strip_prefix("\\u").and_then(|r| r.get(..4)).and_then(hex4);
                let ch = match low {
                    Some(lo) if (0xD800..=0xDBFF).contains(&cp) && (0xDC00..=0xDFFF).contains(&lo) => {
                        for _ in 0..6 {
                            chars.next();
                        }
                        char::from_u32((cp - 0xD800) * 0x400 + (lo - 0xDC00) + 0x10000)?
                    }
                    _ => char::from_u32(cp)?,
                };
                out.push(ch);
            }
            _ => return None,
        }
    }
    Some(out)
}

/// `GraphQL::Language::BlockString.trim_whitespace`.
fn trim_block(s: &str) -> String {
    if s.is_empty() {
        return String::new();
    }
    if !s.contains('\n') && !s.starts_with(' ') {
        return s.to_string();
    }
    // String#split drops trailing empty fields
    let mut lines: Vec<String> = s.trim_end_matches('\n').split('\n').map(String::from).collect();
    let mut common: Option<usize> = None;
    for line in lines.iter().skip(1) {
        let indent = line.len() - line.trim_start_matches(' ').len();
        if indent < line.len() && common.is_none_or(|c| indent < c) {
            common = Some(indent);
        }
    }
    if let Some(c) = common.filter(|c| *c > 0) {
        for line in lines.iter_mut().skip(1) {
            let cut = c.min(line.len());
            line.replace_range(..cut, "");
        }
    }
    let blank = |l: &String| l.chars().all(char::is_whitespace);
    while lines.first().is_some_and(blank) {
        lines.remove(0);
    }
    while lines.last().is_some_and(blank) {
        lines.pop();
    }
    lines.join("\n")
}

/// graphql-ruby's parse of `text`: its document, or the error it raises.
pub(super) fn parse(text: &str, max_tokens: usize) -> Result<Document<'_>, ParseError> {
    let lx = Lexer {
        s: text,
        b: text.as_bytes(),
        at: 0,
        matched: None,
        pos: None,
        tokens: 0,
        max_tokens,
        finished: false,
    };
    let definitions = Parser { lx, tok: None, depth: 0 }.document()?;
    Ok(Document { text, definitions })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err(text: &str) -> (String, Option<(usize, usize)>) {
        let e = parse(text, 5_000).err().unwrap();
        (e.message, e.at)
    }

    #[test]
    fn matches_graphql_ruby_messages() {
        // messages and positions from Rails on the same documents
        assert_eq!(
            err(r#"query X { course(id: "1") { name "#),
            (r#"Expected NAME, actual: (none) (" ") at [1, 29]"#.into(), Some((1, 29)))
        );
        assert_eq!(
            err("}{"),
            ("Expected one of SCHEMA, SCALAR, TYPE, ENUM, INPUT, UNION, INTERFACE, actual: RCURLY (\"}\") at [1, 1]".into(), Some((1, 1)))
        );
        assert_eq!(err("# nothing"), ("Unexpected end of document".into(), None));
        let deep = r#"{ __type(name: "Course") { fields { type { ofType { ofType { ofType { ofType { ofType { ofType { ofType { ofType { ofType { ofType { ofType { ofType { ofType { name } } } } } } } } } } } } } } } }"#;
        assert_eq!(err(deep), (r#"Expected NAME, actual: (none) ("") at [1, 196]"#.into(), Some((1, 196))));
        let many = format!("{{ {} }}", vec!["__typename"; 5001].join(" "));
        assert_eq!(err(&many), ("This query is too large to execute.".into(), Some((1, 54981))));
    }

    #[test]
    fn parses_valid_documents() {
        for d in [
            "{ __typename }",
            r#"query X($a: [ID!]! = ["1"], $b: Boolean = true) @x { a: f(x: {y: [1, 2.5e3, -0, null, ENUM]}) @include(if: $b) { ...F ... on T { g } ... @skip(if: true) { h } } } fragment F on T { i }"#,
            "mutation M { m(input: {s: \"\"\"block \\\"\"\" text\"\"\"}) { ok } }",
            "type T { f(a: Int = 1): [String!]! } schema { query: T }",
        ] {
            assert!(parse(d, 5_000).is_ok(), "{d}");
        }
        let doc = parse("query X {\n  a: f(x: \"\\u00e9\\n\") }", 5_000).ok().unwrap();
        let Definition::Operation(op) = &doc.definitions[0] else { panic!() };
        let Selection::Field(f) = &op.selections[0] else { panic!() };
        // `column_at` past the last line break counts from the document start
        assert_eq!((f.alias.as_deref(), f.name.as_str(), doc.line_col(f.pos)), (Some("a"), "f", (2, 13)));
        assert_eq!(f.args[0].value, Val::Str("é\n".into()));
        let doc = parse("query X {\n  a: f\n}", 5_000).ok().unwrap();
        let Definition::Operation(op) = &doc.definitions[0] else { panic!() };
        let Selection::Field(f) = &op.selections[0] else { panic!() };
        assert_eq!(doc.line_col(f.pos), (2, 3));
    }
}
