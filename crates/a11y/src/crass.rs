//! `Sanitize::CSS#properties` (sanitize 7.0.0) over Crass 1.0.6: tokenize an
//! inline `style` value, parse it as a list of declarations, drop what the
//! allowlist rejects, and re-serialize the surviving tokens' original text.
//!
//! The structure follows `crass/tokenizer.rb` and `crass/parser.rb` method by
//! method, because the output is built from each token's raw text and every
//! quirk (unclosed blocks gaining their closing character, comments vanishing,
//! `\r\n` becoming `\n`) has to match. Comments are never preserved and IE
//! hacks are off, as in `CanvasSanitize::SANITIZE[:css]`.

/// Token kinds, `create_token(type)` in the tokenizer. Values the sanitizer
/// never reads (numbers, ranges) are not kept.
#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Whitespace,
    Ident(String),
    Function(String),
    AtKeyword(String),
    Str(String),
    BadString,
    Url(String),
    BadUrl,
    Delim(char),
    Numeric,
    Colon,
    Semicolon,
    Open(char),
    Close(char),
    Other,
}

#[derive(Clone, Debug)]
struct Token {
    kind: Kind,
    raw: String,
}

/// A component value: a token, a parsed function, or a simple block.
#[derive(Clone, Debug)]
enum Cv {
    Tok(Token),
    /// `consume_function`: `raw` is every underlying token's text from the
    /// function token through its `)` (Crass stringifies `:tokens`).
    Func { name: String, value: Vec<Cv>, raw: String },
    /// `consume_simple_block`: stringified as start + value + end, so an
    /// unclosed block gains its closing character.
    Block { start: char, end: char, value: Vec<Cv> },
}

impl Cv {
    fn stringify(&self, out: &mut String) {
        match self {
            Cv::Tok(t) => out.push_str(&t.raw),
            Cv::Func { raw, .. } => out.push_str(raw),
            Cv::Block { start, end, value } => {
                out.push(*start);
                for v in value {
                    v.stringify(out);
                }
                out.push(*end);
            }
        }
    }

    fn kind(&self) -> Option<&Kind> {
        match self {
            Cv::Tok(t) => Some(&t.kind),
            _ => None,
        }
    }
}

// --- Tokenizer -------------------------------------------------------------

fn is_ws(c: char) -> bool {
    matches!(c, '\n' | '\t' | ' ')
}

fn is_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-' || c as u32 >= 0x80
}

fn is_name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || c as u32 >= 0x80
}

fn is_non_printable(c: char) -> bool {
    matches!(c as u32, 0x00..=0x08 | 0x0B | 0x0E..=0x1F | 0x7F)
}

struct Tokenizer {
    s: Vec<char>,
    pos: usize,
    marker: usize,
    current: Option<char>,
}

impl Tokenizer {
    fn new(input: &str) -> Self {
        // `preprocess`: CRLF, CR and FF become LF; NUL becomes U+FFFD.
        let mut s = Vec::with_capacity(input.len());
        let mut it = input.chars().peekable();
        while let Some(c) = it.next() {
            match c {
                '\r' => {
                    if it.peek() == Some(&'\n') {
                        it.next();
                    }
                    s.push('\n');
                }
                '\x0C' => s.push('\n'),
                '\0' => s.push('\u{FFFD}'),
                _ => s.push(c),
            }
        }
        Tokenizer { s, pos: 0, marker: 0, current: None }
    }

    fn eos(&self) -> bool {
        self.pos >= self.s.len()
    }

    fn peek_at(&self, i: usize) -> Option<char> {
        self.s.get(self.pos + i).copied()
    }

    fn peek(&self) -> Option<char> {
        self.peek_at(0)
    }

    fn consume(&mut self) -> Option<char> {
        if self.pos < self.s.len() {
            let c = self.s[self.pos];
            self.pos += 1;
            self.current = Some(c);
            Some(c)
        } else {
            None
        }
    }

    fn reconsume(&mut self) {
        if self.pos > 0 {
            self.pos -= 1;
        }
    }

    /// `peek(n)` as a three-slot window (missing chars are `None`).
    fn window(&self, first: Option<char>, from: usize) -> [Option<char>; 3] {
        [first, self.peek_at(from), self.peek_at(from + 1)]
    }

    fn token(&self, kind: Kind) -> Token {
        Token { kind, raw: self.s[self.marker..self.pos].iter().collect() }
    }

    fn tokenize(mut self) -> Vec<Token> {
        let mut out = Vec::new();
        while let Some(t) = self.consume_token() {
            out.push(t);
        }
        out
    }

    fn consume_token(&mut self) -> Option<Token> {
        loop {
            if self.eos() {
                return None;
            }
            self.marker = self.pos;
            // Comments are consumed and dropped (preserve_comments: false).
            if self.peek() == Some('/') && self.peek_at(1) == Some('*') {
                self.pos += 2;
                let mut closed = false;
                while !self.eos() {
                    if self.s[self.pos] == '*' && self.peek_at(1) == Some('/') {
                        self.pos += 2;
                        self.current = Some('/');
                        closed = true;
                        break;
                    }
                    self.pos += 1;
                }
                if !closed {
                    self.pos = self.s.len();
                    self.current = self.s.last().copied();
                }
                continue;
            }
            break;
        }
        if self.peek().is_some_and(is_ws) {
            while self.peek().is_some_and(is_ws) {
                self.consume();
            }
            return Some(self.token(Kind::Whitespace));
        }
        let c = self.consume().unwrap();
        let tok = match c {
            '"' | '\'' => self.consume_string(c),
            '#' => {
                if self.peek().is_some_and(is_name) || valid_escape(self.peek(), self.peek_at(1)) {
                    self.consume_name();
                    self.token(Kind::Other)
                } else {
                    self.token(Kind::Delim(c))
                }
            }
            '$' | '*' | '^' | '~' => {
                if self.peek() == Some('=') {
                    self.consume();
                    self.token(Kind::Other)
                } else {
                    self.token(Kind::Delim(c))
                }
            }
            '(' | '[' | '{' => self.token(Kind::Open(c)),
            ')' | ']' | '}' => self.token(Kind::Close(c)),
            '+' | '.' => {
                if start_number(self.window(Some(c), 0)) {
                    self.reconsume();
                    self.consume_numeric()
                } else {
                    self.token(Kind::Delim(c))
                }
            }
            ',' => self.token(Kind::Other),
            '-' => {
                let three = self.window(Some(c), 0);
                if start_number(three) {
                    self.reconsume();
                    self.consume_numeric()
                } else if self.peek() == Some('-') && self.peek_at(1) == Some('>') {
                    self.consume();
                    self.consume();
                    self.token(Kind::Other)
                } else if start_identifier(three) {
                    self.reconsume();
                    self.consume_ident()
                } else {
                    self.token(Kind::Delim(c))
                }
            }
            ':' => self.token(Kind::Colon),
            ';' => self.token(Kind::Semicolon),
            '<' => {
                if self.peek() == Some('!') && self.peek_at(1) == Some('-') && self.peek_at(2) == Some('-') {
                    self.consume();
                    self.consume();
                    self.consume();
                    self.token(Kind::Other)
                } else {
                    self.token(Kind::Delim(c))
                }
            }
            '@' => {
                if start_identifier(self.window(self.peek(), 1)) {
                    let name = self.consume_name();
                    self.token(Kind::AtKeyword(name))
                } else {
                    self.token(Kind::Delim(c))
                }
            }
            '\\' => {
                if valid_escape(Some(c), self.peek()) {
                    self.reconsume();
                    self.consume_ident()
                } else {
                    self.token(Kind::Delim(c))
                }
            }
            'U' | 'u' => {
                if self.peek() == Some('+')
                    && self.peek_at(1).is_some_and(|d| d.is_ascii_hexdigit() || d == '?')
                {
                    self.consume();
                    self.consume_unicode_range();
                    self.token(Kind::Other)
                } else {
                    self.reconsume();
                    self.consume_ident()
                }
            }
            '|' => {
                if matches!(self.peek(), Some('=' | '|')) {
                    self.consume();
                    self.token(Kind::Other)
                } else {
                    self.token(Kind::Delim(c))
                }
            }
            _ if c.is_ascii_digit() => {
                self.reconsume();
                self.consume_numeric()
            }
            _ if is_name_start(c) => {
                self.reconsume();
                self.consume_ident()
            }
            _ => self.token(Kind::Delim(c)),
        };
        Some(tok)
    }

    fn consume_bad_url(&mut self) {
        while !self.eos() {
            if valid_escape(self.current, self.peek()) {
                self.consume_escaped();
            } else if valid_escape(self.peek(), self.peek_at(1)) {
                self.consume();
                self.consume_escaped();
            } else if self.consume() == Some(')') {
                break;
            }
        }
    }

    fn consume_escaped(&mut self) -> char {
        if self.eos() {
            return '\u{FFFD}';
        }
        let mut hex = String::new();
        while hex.len() < 6 && self.peek().is_some_and(|c| c.is_ascii_hexdigit()) {
            hex.push(self.consume().unwrap());
        }
        if !hex.is_empty() {
            if self.peek().is_some_and(is_ws) {
                self.consume();
            }
            let cp = u32::from_str_radix(&hex, 16).unwrap();
            return if cp == 0 || (0xD800..=0xDFFF).contains(&cp) || cp > 0x10FFFF {
                '\u{FFFD}'
            } else {
                char::from_u32(cp).unwrap_or('\u{FFFD}')
            };
        }
        self.consume().unwrap()
    }

    fn consume_ident(&mut self) -> Token {
        let value = self.consume_name();
        if self.peek() == Some('(') {
            self.consume();
            if value.to_lowercase() == "url" {
                // `@s.consume while @s.peek(2) =~ /\A[\n\t ]+\z/`
                while self.peek().is_some_and(is_ws)
                    && self.peek_at(1).is_none_or(is_ws)
                {
                    self.consume();
                }
                let quoted = match self.peek() {
                    Some('"' | '\'') => true,
                    Some(c) if is_ws(c) => matches!(self.peek_at(1), Some('"' | '\'')),
                    _ => false,
                };
                if quoted {
                    self.token(Kind::Function(value))
                } else {
                    self.consume_url()
                }
            } else {
                self.token(Kind::Function(value))
            }
        } else {
            self.token(Kind::Ident(value))
        }
    }

    fn consume_name(&mut self) -> String {
        let mut out = String::new();
        while !self.eos() {
            if self.peek().is_some_and(is_name) {
                while self.peek().is_some_and(is_name) {
                    out.push(self.consume().unwrap());
                }
                continue;
            }
            self.consume();
            if valid_escape(self.current, self.peek()) {
                out.push(self.consume_escaped());
            } else {
                self.reconsume();
                return out;
            }
        }
        out
    }

    fn consume_number(&mut self) {
        if matches!(self.peek(), Some('+' | '-')) {
            self.consume();
        }
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.consume();
        }
        if self.peek() == Some('.') && self.peek_at(1).is_some_and(|c| c.is_ascii_digit()) {
            self.consume();
            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                self.consume();
            }
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            let digits_at = if matches!(self.peek_at(1), Some('+' | '-')) { 2 } else { 1 };
            if self.peek_at(digits_at).is_some_and(|c| c.is_ascii_digit()) {
                for _ in 0..digits_at {
                    self.consume();
                }
                while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                    self.consume();
                }
            }
        }
    }

    fn consume_numeric(&mut self) -> Token {
        self.consume_number();
        if start_identifier(self.window(self.peek(), 1)) {
            self.consume_name();
        } else if self.peek() == Some('%') {
            self.consume();
        }
        self.token(Kind::Numeric)
    }

    fn consume_string(&mut self, ending: char) -> Token {
        let mut value = String::new();
        while !self.eos() {
            let c = self.consume().unwrap();
            if c == ending {
                break;
            }
            match c {
                '\n' => {
                    self.reconsume();
                    return self.token(Kind::BadString);
                }
                '\\' => match self.peek() {
                    None => {}
                    Some('\n') => {
                        self.consume();
                    }
                    Some(_) => value.push(self.consume_escaped()),
                },
                _ => value.push(c),
            }
        }
        self.token(Kind::Str(value))
    }

    fn consume_unicode_range(&mut self) {
        let mut len = 0;
        while len < 6 && self.peek().is_some_and(|c| c.is_ascii_hexdigit()) {
            self.consume();
            len += 1;
        }
        let mut wild = false;
        while len < 6 && self.peek() == Some('?') {
            self.consume();
            len += 1;
            wild = true;
        }
        if wild {
            return;
        }
        if self.peek() == Some('-') && self.peek_at(1).is_some_and(|c| c.is_ascii_hexdigit()) {
            self.consume();
            let mut n = 0;
            while n < 6 && self.peek().is_some_and(|c| c.is_ascii_hexdigit()) {
                self.consume();
                n += 1;
            }
        }
    }

    fn consume_url(&mut self) -> Token {
        let mut value = String::new();
        while self.peek().is_some_and(is_ws) {
            self.consume();
        }
        while !self.eos() {
            let c = self.consume().unwrap();
            match c {
                ')' => break,
                _ if is_ws(c) => {
                    while self.peek().is_some_and(is_ws) {
                        self.consume();
                    }
                    if self.eos() || self.peek() == Some(')') {
                        self.consume();
                        break;
                    }
                    self.consume_bad_url();
                    return self.token(Kind::BadUrl);
                }
                '"' | '\'' | '(' => {
                    self.consume_bad_url();
                    return self.token(Kind::BadUrl);
                }
                _ if is_non_printable(c) => {
                    self.consume_bad_url();
                    return self.token(Kind::BadUrl);
                }
                '\\' => {
                    if valid_escape(self.current, self.peek()) {
                        value.push(self.consume_escaped());
                    } else {
                        self.consume_bad_url();
                        return self.token(Kind::BadUrl);
                    }
                }
                _ => value.push(c),
            }
        }
        self.token(Kind::Url(value))
    }
}

/// `valid_escape?`: a backslash not followed by a newline (end of input counts
/// as valid, as in Ruby where `nil != "\n"`).
fn valid_escape(first: Option<char>, second: Option<char>) -> bool {
    first == Some('\\') && second != Some('\n')
}

/// `start_identifier?` over a three-character window.
fn start_identifier(t: [Option<char>; 3]) -> bool {
    match t[0] {
        Some('-') => {
            t[1] == Some('-') || t[1].is_some_and(is_name_start) || valid_escape(t[1], t[2])
        }
        Some('\\') => valid_escape(t[0], t[1]),
        Some(c) => is_name_start(c),
        None => false,
    }
}

/// `start_number?` over a three-character window.
fn start_number(t: [Option<char>; 3]) -> bool {
    let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
    match t[0] {
        Some('+' | '-') => digit(t[1]) || (t[1] == Some('.') && digit(t[2])),
        Some('.') => digit(t[1]),
        Some(c) => c.is_ascii_digit(),
        None => false,
    }
}

// --- Parser ----------------------------------------------------------------

struct Tokens {
    toks: Vec<Token>,
    pos: usize,
}

impl Tokens {
    fn consume(&mut self) -> Option<Token> {
        let t = self.toks.get(self.pos).cloned();
        if t.is_some() {
            self.pos += 1;
        }
        t
    }

    fn peek(&self) -> Option<&Token> {
        self.toks.get(self.pos)
    }

    fn reconsume(&mut self) {
        if self.pos > 0 {
            self.pos -= 1;
        }
    }

    fn raw_since(&self, start: usize) -> String {
        self.toks[start..self.pos].iter().map(|t| t.raw.as_str()).collect()
    }

    /// `consume_component_value` (the token at `pos` is consumed).
    fn component_value(&mut self) -> Option<Cv> {
        let t = self.consume()?;
        Some(match t.kind {
            Kind::Open(c) => self.simple_block(c),
            Kind::Function(_) => self.function(t),
            _ => Cv::Tok(t),
        })
    }

    fn simple_block(&mut self, start: char) -> Cv {
        let end = match start {
            '{' => '}',
            '[' => ']',
            _ => ')',
        };
        let mut value = Vec::new();
        while let Some(t) = self.consume() {
            if t.kind == Kind::Close(end) {
                break;
            }
            self.reconsume();
            value.extend(self.component_value());
        }
        Cv::Block { start, end, value }
    }

    fn function(&mut self, tok: Token) -> Cv {
        let Kind::Function(name) = &tok.kind else { unreachable!() };
        let name = name.clone();
        let start = self.pos - 1;
        let mut value = Vec::new();
        while let Some(t) = self.consume() {
            if t.kind == Kind::Close(')') {
                break;
            }
            self.reconsume();
            value.extend(self.component_value());
        }
        Cv::Func { name, value, raw: self.raw_since(start) }
    }

    /// `consume_at_rule`: swallowed, since no at-rule is allowlisted.
    fn skip_at_rule(&mut self) {
        self.consume();
        while let Some(t) = self.consume() {
            match t.kind {
                Kind::Semicolon => break,
                Kind::Open('{') => {
                    self.simple_block('{');
                    break;
                }
                _ => {
                    self.reconsume();
                    self.component_value();
                }
            }
        }
    }
}

/// One entry of `parse_properties`' result, reduced to what `tree!` reads.
enum Node {
    Whitespace(String),
    Semicolon(String),
    AtRule,
    Error,
    Property { name: String, children: Vec<Cv>, tokens: Vec<Cv> },
}

/// `Parser.parse_properties` (`consume_declarations` + `consume_declaration`).
fn parse_properties(css: &str) -> Vec<Node> {
    let mut input = Tokens { toks: Tokenizer::new(css).tokenize(), pos: 0 };
    let mut out = Vec::new();
    while let Some(t) = input.consume() {
        match &t.kind {
            Kind::Whitespace => out.push(Node::Whitespace(t.raw)),
            Kind::Semicolon => out.push(Node::Semicolon(t.raw)),
            Kind::AtKeyword(_) => {
                input.reconsume();
                input.skip_at_rule();
                out.push(Node::AtRule);
            }
            Kind::Ident(name) => {
                let name = name.clone();
                let mut decl = vec![Cv::Tok(t)];
                while input.peek().is_some_and(|n| n.kind != Kind::Semicolon) {
                    decl.extend(input.component_value());
                }
                out.push(declaration(name, decl));
            }
            _ => {
                out.push(Node::Error);
                input.reconsume();
                while input.peek().is_some_and(|n| n.kind != Kind::Semicolon) {
                    input.component_value();
                }
            }
        }
    }
    out
}

/// `consume_declaration` over one declaration's component values.
fn declaration(name: String, tokens: Vec<Cv>) -> Node {
    let mut i = 1;
    while tokens.get(i).and_then(Cv::kind) == Some(&Kind::Whitespace) {
        i += 1;
    }
    if tokens.get(i).and_then(Cv::kind) != Some(&Kind::Colon) {
        return Node::Error;
    }
    let mut value: Vec<Cv> = tokens[i + 1..].to_vec();
    // `!important`: the last two significant values are `!` and `important`.
    let significant: Vec<usize> = value
        .iter()
        .enumerate()
        .filter(|(_, v)| !matches!(v.kind(), Some(Kind::Whitespace | Kind::Semicolon)))
        .map(|(i, _)| i)
        .collect();
    if let [.., bang, imp] = significant[..] {
        let is_bang = value[bang].kind() == Some(&Kind::Delim('!'));
        let is_imp = matches!(value[imp].kind(), Some(Kind::Ident(v)) if v.to_lowercase() == "important");
        if is_bang && is_imp {
            value.truncate(bang);
        }
    }
    if value.last().and_then(Cv::kind) == Some(&Kind::Semicolon) {
        value.pop();
    }
    Node::Property { name, children: value, tokens }
}

// --- Sanitize::CSS ---------------------------------------------------------

/// `Sanitize::CSS#valid_url?` with Canvas's `DEFAULT_PROTOCOLS`.
fn url_allowed(url: &str) -> bool {
    match crate::sanitize::protocol_of(url) {
        Some(p) => p == "http" || p == "https",
        None => true,
    }
}

fn valid_url_function(value: &[Cv]) -> bool {
    let mut url = None;
    for v in value {
        match v.kind() {
            Some(Kind::Str(s)) => {
                if url.is_some() {
                    return false;
                }
                url = Some(s.as_str());
            }
            Some(Kind::Whitespace) => {}
            _ => return false,
        }
    }
    url.is_some_and(url_allowed)
}

fn valid_image(value: &[Cv]) -> bool {
    value.iter().all(|v| match v.kind() {
        Some(Kind::Str(s)) => url_allowed(s),
        _ => true,
    })
}

/// `Sanitize::CSS#property!`: whether the declaration survives.
fn property_allowed(name: &str, children: &[Cv], allowed: impl Fn(&str) -> bool) -> bool {
    if !allowed(&name.to_lowercase()) {
        return false;
    }
    let mut nodes: Vec<&Cv> = children.iter().collect();
    let mut combined = String::new();
    let mut i = 0;
    while i < nodes.len() {
        let child = nodes[i];
        i += 1;
        match child {
            Cv::Tok(t) => match &t.kind {
                Kind::Ident(v) => combined.push_str(&v.to_lowercase()),
                Kind::Url(u) => {
                    if !url_allowed(u) {
                        return false;
                    }
                }
                Kind::BadUrl => return false,
                _ => {}
            },
            Cv::Func { name, value, .. } => {
                let fname = name.to_lowercase();
                if fname == "url" && !valid_url_function(value) {
                    return false;
                }
                if matches!(fname.as_str(), "image" | "image-set" | "-webkit-image-set")
                    && !valid_image(value)
                {
                    return false;
                }
                combined.push_str(&fname);
                if fname == "expression" || combined == "expression" {
                    return false;
                }
                nodes.extend(value.iter());
            }
            Cv::Block { .. } => {}
        }
    }
    true
}

/// `Sanitize::CSS.new(config).properties(css)` for a property allowlist.
pub(crate) fn sanitize_properties(css: &str, allowed: impl Fn(&str) -> bool) -> String {
    let mut out = String::new();
    let mut preceded_by_property = false;
    for node in parse_properties(css) {
        match node {
            Node::Whitespace(raw) => out.push_str(&raw),
            Node::Semicolon(raw) => {
                if preceded_by_property {
                    preceded_by_property = false;
                    out.push_str(&raw);
                }
            }
            Node::AtRule => preceded_by_property = false,
            Node::Error => {}
            Node::Property { name, children, tokens } => {
                preceded_by_property = property_allowed(&name, &children, &allowed);
                if preceded_by_property {
                    for t in &tokens {
                        t.stringify(&mut out);
                    }
                }
            }
        }
    }
    out
}
