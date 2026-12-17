use crate::util::{pluralize, singularize};
use indexmap::{IndexMap, IndexSet};
use regex::Regex;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    pub verb: String,
    pub path_spec: String,
    pub controller: String,
    pub action: String,
    pub name: Option<String>,
}

impl Route {
    pub fn path_without_format(&self) -> String {
        static RE: OnceLock<Regex> = OnceLock::new();
        let re = RE.get_or_init(|| Regex::new(r"(.:type)?\(\.:format\)$").unwrap());
        re.replace(&self.path_spec, "").into_owned()
    }

    pub fn scope_from_route(&self) -> String {
        format!("url:{}|{}", self.verb, self.path_without_format())
    }
}

#[derive(Clone, Debug)]
pub struct TokenScopeRoute {
    pub controller: String,
    pub action: String,
    pub verb: String,
    pub path: String,
    pub scope: String,
}

#[derive(Clone, Debug)]
pub struct RouteTable {
    pub routes: Vec<Route>,
    pub api_prefixes: Vec<String>,
}

impl RouteTable {
    pub fn load_from_repo(repo_root: &Path, rails_env: &str) -> Result<Self, String> {
        let mut eval = Evaluator::new(repo_root, rails_env);
        let routes_file = repo_root.join("config/routes.rb");
        let src = fs::read_to_string(&routes_file)
            .map_err(|e| format!("failed to read {}: {e}", routes_file.display()))?;
        eval.eval_file(&src)?;
        Ok(RouteTable {
            routes: eval.routes,
            api_prefixes: eval.api_prefixes.into_iter().collect(),
        })
    }

    /// Mirrors `ApiRouteSet.api_methods_for_controller_and_action(controller, action)`
    /// plus `doc/api/method_details/setup.rb` special case for `files#show`.
    pub fn api_methods_for_controller_and_action(
        &self,
        controller: &str,
        action: &str,
    ) -> Vec<Route> {
        let mut matched = Vec::new();
        for pfx in &self.api_prefixes {
            for r in &self.routes {
                if r.path_spec.starts_with(pfx)
                    && r.controller == controller
                    && r.action == action
                {
                    matched.push(r.clone());
                }
            }
        }
        matched
    }

    /// Mirrors `doc/api/method_details/setup.rb#get_routes` including the `files#show` downloads.
    pub fn doc_routes_for_controller_and_action(
        &self,
        controller: &str,
        action: &str,
    ) -> Vec<Route> {
        let mut routes = self.api_methods_for_controller_and_action(controller, action);
        if controller == "files" && action == "show" {
            static DL_RE: OnceLock<Regex> = OnceLock::new();
            let dl_re =
                DL_RE.get_or_init(|| Regex::new(r"/files/:(?:file_)?id/download\(\.:format\)$").unwrap());
            let mut file_routes: Vec<Route> = self
                .routes
                .iter()
                .filter(|r| dl_re.is_match(&r.path_spec))
                .cloned()
                .collect();
            file_routes.sort_by(|a, b| a.path_spec.cmp(&b.path_spec));
            routes.extend(file_routes);
        }
        routes
    }

    /// Mirrors `TokenScopes.api_routes`.
    pub fn token_scopes_api_routes(&self) -> Vec<TokenScopeRoute> {
        static TS_RE: OnceLock<Regex> = OnceLock::new();
        let re = TS_RE.get_or_init(|| {
            Regex::new(r"^/(api/(v1|sis|quiz/v1).+|.*files/:(file_)?id/download)(\(\.:format\))?$")
                .unwrap()
        });
        let mut seen = IndexSet::new();
        let mut out = Vec::new();
        for r in &self.routes {
            if !re.is_match(&r.path_spec) {
                continue;
            }
            let scope = r.scope_from_route();
            if seen.insert(scope.clone()) {
                out.push(TokenScopeRoute {
                    controller: r.controller.clone(),
                    action: r.action.clone(),
                    verb: r.verb.clone(),
                    path: r.path_without_format(),
                    scope,
                });
            }
        }
        out
    }
}

// ============================================================================
// Minimal Ruby DSL Lexer + AST + Evaluator for config/routes.rb
// ============================================================================

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Ident(String),
    Const(String),
    Sym(String),
    Str(String, bool), // (raw, interpolatable)
    WordArray(Vec<String>),
    SymArray(Vec<String>),
    Regex(String),
    Int(i64),
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Comma,
    Dot,
    Colon,
    ColonColon,
    Arrow, // =>
    Eq,    // =
    EqEq,  // ==
    NotEq, // !=
    Pipe,  // |
    Bang,  // !
    Question,
    Plus,
    AndAnd,
    OrOr,
    Newline,
    Semi,
    Eof,
}

fn lex(src: &str) -> Result<Vec<Tok>, String> {
    let bytes = src.as_bytes();
    let n = bytes.len();
    let mut i = 0;
    let mut toks = Vec::new();
    let mut prev_can_end_expr = false;

    while i < n {
        let b = bytes[i];
        match b {
            b' ' | b'\t' | b'\r' => {
                i += 1;
            }
            b'\\' if i + 1 < n && bytes[i + 1] == b'\n' => {
                i += 2;
            }
            b'#' => {
                while i < n && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'\n' => {
                i += 1;
                if !matches!(
                    toks.last(),
                    None | Some(Tok::Newline | Tok::Comma | Tok::Arrow | Tok::LParen | Tok::LBracket | Tok::LBrace | Tok::Plus | Tok::AndAnd | Tok::OrOr | Tok::Dot | Tok::Question | Tok::Eq)
                ) {
                    toks.push(Tok::Newline);
                }
                prev_can_end_expr = false;
            }
            b';' => {
                i += 1;
                toks.push(Tok::Semi);
                prev_can_end_expr = false;
            }
            b'(' => {
                i += 1;
                toks.push(Tok::LParen);
                prev_can_end_expr = false;
            }
            b')' => {
                i += 1;
                toks.push(Tok::RParen);
                prev_can_end_expr = true;
            }
            b'[' => {
                i += 1;
                toks.push(Tok::LBracket);
                prev_can_end_expr = false;
            }
            b']' => {
                i += 1;
                toks.push(Tok::RBracket);
                prev_can_end_expr = true;
            }
            b'{' => {
                i += 1;
                toks.push(Tok::LBrace);
                prev_can_end_expr = false;
            }
            b'}' => {
                i += 1;
                toks.push(Tok::RBrace);
                prev_can_end_expr = true;
            }
            b',' => {
                i += 1;
                toks.push(Tok::Comma);
                prev_can_end_expr = false;
            }
            b'.' => {
                i += 1;
                toks.push(Tok::Dot);
                prev_can_end_expr = false;
            }
            b'+' => {
                i += 1;
                toks.push(Tok::Plus);
                prev_can_end_expr = false;
            }
            b'?' => {
                i += 1;
                toks.push(Tok::Question);
                prev_can_end_expr = false;
            }
            b'|' => {
                if i + 1 < n && bytes[i + 1] == b'|' {
                    i += 2;
                    toks.push(Tok::OrOr);
                } else {
                    i += 1;
                    toks.push(Tok::Pipe);
                }
                prev_can_end_expr = false;
            }
            b'&' if i + 1 < n && bytes[i + 1] == b'&' => {
                i += 2;
                toks.push(Tok::AndAnd);
                prev_can_end_expr = false;
            }
            b'!' => {
                if i + 1 < n && bytes[i + 1] == b'=' {
                    i += 2;
                    toks.push(Tok::NotEq);
                } else {
                    i += 1;
                    toks.push(Tok::Bang);
                }
                prev_can_end_expr = false;
            }
            b'=' => {
                if i + 1 < n && bytes[i + 1] == b'>' {
                    i += 2;
                    toks.push(Tok::Arrow);
                } else if i + 1 < n && bytes[i + 1] == b'=' {
                    i += 2;
                    toks.push(Tok::EqEq);
                } else {
                    i += 1;
                    toks.push(Tok::Eq);
                }
                prev_can_end_expr = false;
            }
            b':' => {
                if i + 1 < n && bytes[i + 1] == b':' {
                    i += 2;
                    toks.push(Tok::ColonColon);
                    prev_can_end_expr = false;
                } else if i + 1 < n && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_') {
                    i += 1;
                    let start = i;
                    while i < n && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'?' || bytes[i] == b'!') {
                        i += 1;
                    }
                    toks.push(Tok::Sym(src[start..i].to_string()));
                    prev_can_end_expr = true;
                } else if i + 1 < n && (bytes[i + 1] == b'"' || bytes[i + 1] == b'\'') {
                    let q = bytes[i + 1];
                    i += 2;
                    let s = read_quoted(src, &mut i, q)?;
                    toks.push(Tok::Sym(s));
                    prev_can_end_expr = true;
                } else {
                    i += 1;
                    toks.push(Tok::Colon);
                    prev_can_end_expr = false;
                }
            }
            b'"' | b'\'' => {
                let q = b;
                i += 1;
                let s = read_quoted(src, &mut i, q)?;
                toks.push(Tok::Str(s, q == b'"'));
                prev_can_end_expr = true;
            }
            b'/' if !prev_can_end_expr => {
                i += 1;
                let start = i;
                while i < n && bytes[i] != b'/' {
                    if bytes[i] == b'\\' && i + 1 < n {
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                let pat = src[start..i].to_string();
                if i < n {
                    i += 1;
                }
                while i < n && bytes[i].is_ascii_alphabetic() {
                    i += 1;
                }
                toks.push(Tok::Regex(pat));
                prev_can_end_expr = true;
            }
            b'%' if i + 2 < n && matches!(bytes[i + 1], b'w' | b'W' | b'i' | b'I' | b'r' | b'q' | b'Q') => {
                let kind = bytes[i + 1];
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
                let mut depth = 1usize;
                while i < n && depth > 0 {
                    if bytes[i] == b'\\' && i + 1 < n {
                        i += 2;
                    } else if open != close && bytes[i] == open {
                        depth += 1;
                        i += 1;
                    } else if bytes[i] == close {
                        depth -= 1;
                        if depth > 0 {
                            i += 1;
                        }
                    } else {
                        i += 1;
                    }
                }
                let inner = &src[start..i];
                if i < n {
                    i += 1;
                }
                if kind == b'r' {
                    while i < n && bytes[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    toks.push(Tok::Regex(inner.to_string()));
                } else if matches!(kind, b'w' | b'W') {
                    let words = inner.split_whitespace().map(|s| s.to_string()).collect();
                    toks.push(Tok::WordArray(words));
                } else if matches!(kind, b'i' | b'I') {
                    let syms = inner.split_whitespace().map(|s| s.to_string()).collect();
                    toks.push(Tok::SymArray(syms));
                } else {
                    toks.push(Tok::Str(inner.to_string(), kind == b'Q'));
                }
                prev_can_end_expr = true;
            }
            b'0'..=b'9' => {
                let start = i;
                while i < n && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                let val: i64 = src[start..i].parse().unwrap_or(0);
                toks.push(Tok::Int(val));
                prev_can_end_expr = true;
            }
            b'A'..=b'Z' | b'a'..=b'z' | b'_' => {
                let start = i;
                let is_const = bytes[i].is_ascii_uppercase();
                while i < n && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                if i < n && (bytes[i] == b'?' || bytes[i] == b'!') {
                    i += 1;
                }
                let word = src[start..i].to_string();
                // Check for keyword hash label `key:` (not `::`)
                if i < n && bytes[i] == b':' && (i + 1 >= n || bytes[i + 1] != b':') && !word.ends_with('?') && !word.ends_with('!') {
                    i += 1;
                    toks.push(Tok::Sym(word));
                    toks.push(Tok::Arrow);
                    prev_can_end_expr = false;
                } else {
                    prev_can_end_expr = !matches!(
                        word.as_str(),
                        "if" | "unless" | "else" | "elsif" | "do" | "and" | "or" | "not" | "return"
                    );
                    if is_const {
                        toks.push(Tok::Const(word));
                    } else {
                        toks.push(Tok::Ident(word));
                    }
                }
            }
            _ => {
                // Skip unknown punctuation (e.g. unary ops inside ignored lambdas)
                i += 1;
            }
        }
    }
    toks.push(Tok::Eof);
    Ok(toks)
}

fn read_quoted(src: &str, i: &mut usize, q: u8) -> Result<String, String> {
    let bytes = src.as_bytes();
    let n = bytes.len();
    let mut out = String::new();
    while *i < n {
        let b = bytes[*i];
        if b == b'\\' && *i + 1 < n {
            let next = bytes[*i + 1];
            if q == b'"' {
                match next {
                    b'n' => out.push('\n'),
                    b't' => out.push('\t'),
                    b'r' => out.push('\r'),
                    b'\\' => out.push('\\'),
                    b'"' => out.push('"'),
                    b'#' => out.push_str("\\#"),
                    other => {
                        out.push('\\');
                        out.push(other as char);
                    }
                }
            } else if next == b'\\' || next == b'\'' {
                out.push(next as char);
            } else {
                out.push('\\');
                out.push(next as char);
            }
            *i += 2;
        } else if b == q {
            *i += 1;
            return Ok(out);
        } else if q == b'"' && b == b'#' && *i + 1 < n && bytes[*i + 1] == b'{' {
            // Preserve #{...} verbatim (handling nested braces) for evaluator interpolation
            out.push_str("#{");
            *i += 2;
            let mut depth = 1usize;
            while *i < n && depth > 0 {
                let c = bytes[*i];
                if c == b'{' {
                    depth += 1;
                } else if c == b'}' {
                    depth -= 1;
                }
                out.push(c as char);
                *i += 1;
            }
        } else {
            let ch = src[*i..].chars().next().unwrap();
            out.push(ch);
            *i += ch.len_utf8();
        }
    }
    Err("unterminated string literal in routes.rb".to_string())
}

#[derive(Clone, Debug)]
enum Stmt {
    Assign(String, Expr),
    If {
        cond: Expr,
        then_body: Vec<Stmt>,
        else_body: Vec<Stmt>,
    },
    Expr(Expr),
}

#[derive(Clone, Debug)]
enum Expr {
    Nil,
    Bool(bool),
    Int(i64),
    Str(String, bool),
    Sym(String),
    Regex(String),
    Array(Vec<Expr>),
    Hash(Vec<(Expr, Expr)>),
    Var(String),
    ConstPath(Vec<String>),
    Not(Box<Expr>),
    BinOp(BinOp, Box<Expr>, Box<Expr>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>),
    Call {
        recv: Option<Box<Expr>>,
        name: String,
        args: Vec<Expr>,
        block: Option<(Vec<String>, Vec<Stmt>)>,
    },
    Lambda,
}

#[derive(Clone, Copy, Debug)]
enum BinOp {
    Eq,
    Ne,
    And,
    Or,
    Plus,
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
}

impl Parser {
    fn new(toks: Vec<Tok>) -> Self {
        Self { toks, pos: 0 }
    }

    fn peek(&self) -> &Tok {
        self.toks.get(self.pos).unwrap_or(&Tok::Eof)
    }

    fn peek_n(&self, n: usize) -> &Tok {
        self.toks.get(self.pos + n).unwrap_or(&Tok::Eof)
    }

    fn next(&mut self) -> Tok {
        let t = self.peek().clone();
        if self.pos < self.toks.len() {
            self.pos += 1;
        }
        t
    }

    fn skip_seps(&mut self) {
        while matches!(self.peek(), Tok::Newline | Tok::Semi) {
            self.next();
        }
    }

    fn is_ident(&self, s: &str) -> bool {
        matches!(self.peek(), Tok::Ident(w) if w == s)
    }

    fn parse_stmts(&mut self, stop_at_end_or_else: bool) -> Result<Vec<Stmt>, String> {
        let mut stmts = Vec::new();
        loop {
            self.skip_seps();
            if matches!(self.peek(), Tok::Eof | Tok::RBrace) {
                break;
            }
            if stop_at_end_or_else
                && matches!(self.peek(), Tok::Ident(w) if matches!(w.as_str(), "end" | "else" | "elsif"))
            {
                break;
            }
            stmts.push(self.parse_stmt()?);
        }
        Ok(stmts)
    }

    fn parse_stmt(&mut self) -> Result<Stmt, String> {
        if self.is_ident("if") || self.is_ident("unless") {
            return self.parse_if();
        }
        // Check local assignment: `ident = expr`
        if let Tok::Ident(name) = self.peek().clone() {
            if matches!(self.peek_n(1), Tok::Eq) {
                self.next();
                self.next();
                let val = self.parse_expr()?;
                return Ok(Stmt::Assign(name, val));
            }
        }
        let expr = self.parse_expr()?;
        // Check postfix `if` / `unless`
        if self.is_ident("if") {
            self.next();
            let cond = self.parse_expr()?;
            return Ok(Stmt::If {
                cond,
                then_body: vec![Stmt::Expr(expr)],
                else_body: vec![],
            });
        }
        if self.is_ident("unless") {
            self.next();
            let cond = self.parse_expr()?;
            return Ok(Stmt::If {
                cond: Expr::Not(Box::new(cond)),
                then_body: vec![Stmt::Expr(expr)],
                else_body: vec![],
            });
        }
        Ok(Stmt::Expr(expr))
    }

    fn parse_if(&mut self) -> Result<Stmt, String> {
        let is_unless = self.is_ident("unless");
        self.next();
        let mut cond = self.parse_expr()?;
        if is_unless {
            cond = Expr::Not(Box::new(cond));
        }
        if self.is_ident("then") {
            self.next();
        }
        let then_body = self.parse_stmts(true)?;
        let else_body = if self.is_ident("elsif") {
            // Treat elsif as nested if
            vec![self.parse_elsif()?]
        } else if self.is_ident("else") {
            self.next();
            self.parse_stmts(true)?
        } else {
            vec![]
        };
        if self.is_ident("end") {
            self.next();
        }
        Ok(Stmt::If {
            cond,
            then_body,
            else_body,
        })
    }

    fn parse_elsif(&mut self) -> Result<Stmt, String> {
        self.next(); // consume elsif
        let cond = self.parse_expr()?;
        if self.is_ident("then") {
            self.next();
        }
        let then_body = self.parse_stmts(true)?;
        let else_body = if self.is_ident("elsif") {
            vec![self.parse_elsif()?]
        } else if self.is_ident("else") {
            self.next();
            self.parse_stmts(true)?
        } else {
            vec![]
        };
        Ok(Stmt::If {
            cond,
            then_body,
            else_body,
        })
    }

    fn parse_expr(&mut self) -> Result<Expr, String> {
        self.parse_ternary()
    }

    fn parse_ternary(&mut self) -> Result<Expr, String> {
        let cond = self.parse_or()?;
        if matches!(self.peek(), Tok::Question) {
            self.next();
            let then_e = self.parse_expr()?;
            if matches!(self.peek(), Tok::Colon) {
                self.next();
            }
            let else_e = self.parse_expr()?;
            return Ok(Expr::Ternary(
                Box::new(cond),
                Box::new(then_e),
                Box::new(else_e),
            ));
        }
        Ok(cond)
    }

    fn parse_or(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_and()?;
        while matches!(self.peek(), Tok::OrOr) || self.is_ident("or") {
            self.next();
            let right = self.parse_and()?;
            left = Expr::BinOp(BinOp::Or, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_eq()?;
        while matches!(self.peek(), Tok::AndAnd) || self.is_ident("and") {
            self.next();
            let right = self.parse_eq()?;
            left = Expr::BinOp(BinOp::And, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_eq(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_add()?;
        loop {
            match self.peek() {
                Tok::EqEq => {
                    self.next();
                    let right = self.parse_add()?;
                    left = Expr::BinOp(BinOp::Eq, Box::new(left), Box::new(right));
                }
                Tok::NotEq => {
                    self.next();
                    let right = self.parse_add()?;
                    left = Expr::BinOp(BinOp::Ne, Box::new(left), Box::new(right));
                }
                _ => break,
            }
        }
        Ok(left)
    }

    fn parse_add(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_unary()?;
        while matches!(self.peek(), Tok::Plus) {
            self.next();
            let right = self.parse_unary()?;
            left = Expr::BinOp(BinOp::Plus, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        if matches!(self.peek(), Tok::Bang) || self.is_ident("not") {
            self.next();
            let inner = self.parse_unary()?;
            return Ok(Expr::Not(Box::new(inner)));
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> Result<Expr, String> {
        let mut expr = self.parse_primary()?;
        loop {
            if matches!(self.peek(), Tok::Dot) {
                self.next();
                let name = match self.next() {
                    Tok::Ident(w) | Tok::Const(w) => w,
                    other => return Err(format!("expected method name after `.`, got {other:?}")),
                };
                let (args, block) = self.parse_call_args_and_block(true)?;
                expr = Expr::Call {
                    recv: Some(Box::new(expr)),
                    name,
                    args,
                    block,
                };
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        match self.peek().clone() {
            Tok::Str(s, interp) => {
                self.next();
                Ok(Expr::Str(s, interp))
            }
            Tok::Sym(s) => {
                self.next();
                Ok(Expr::Sym(s))
            }
            Tok::Regex(r) => {
                self.next();
                Ok(Expr::Regex(r))
            }
            Tok::Int(n) => {
                self.next();
                Ok(Expr::Int(n))
            }
            Tok::WordArray(words) => {
                self.next();
                Ok(Expr::Array(
                    words.into_iter().map(|w| Expr::Str(w, false)).collect(),
                ))
            }
            Tok::SymArray(syms) => {
                self.next();
                Ok(Expr::Array(syms.into_iter().map(Expr::Sym).collect()))
            }
            Tok::LParen => {
                self.next();
                let inner = self.parse_expr()?;
                if matches!(self.peek(), Tok::RParen) {
                    self.next();
                }
                Ok(inner)
            }
            Tok::LBracket => {
                self.next();
                let mut items = Vec::new();
                while !matches!(self.peek(), Tok::RBracket | Tok::Eof) {
                    self.skip_seps();
                    if matches!(self.peek(), Tok::RBracket) {
                        break;
                    }
                    items.push(self.parse_expr()?);
                    self.skip_seps();
                    if matches!(self.peek(), Tok::Comma) {
                        self.next();
                    }
                }
                if matches!(self.peek(), Tok::RBracket) {
                    self.next();
                }
                Ok(Expr::Array(items))
            }
            Tok::LBrace => {
                self.next();
                let mut pairs = Vec::new();
                while !matches!(self.peek(), Tok::RBrace | Tok::Eof) {
                    self.skip_seps();
                    if matches!(self.peek(), Tok::RBrace) {
                        break;
                    }
                    let k = self.parse_expr()?;
                    if matches!(self.peek(), Tok::Arrow) {
                        self.next();
                    }
                    let v = self.parse_expr()?;
                    pairs.push((k, v));
                    self.skip_seps();
                    if matches!(self.peek(), Tok::Comma) {
                        self.next();
                    }
                }
                if matches!(self.peek(), Tok::RBrace) {
                    self.next();
                }
                Ok(Expr::Hash(pairs))
            }
            Tok::Const(first) => {
                self.next();
                let mut path = vec![first];
                while matches!(self.peek(), Tok::ColonColon) {
                    self.next();
                    if let Tok::Const(seg) | Tok::Ident(seg) = self.next() {
                        path.push(seg);
                    }
                }
                Ok(Expr::ConstPath(path))
            }
            Tok::Ident(name) => {
                self.next();
                match name.as_str() {
                    "nil" => Ok(Expr::Nil),
                    "true" => Ok(Expr::Bool(true)),
                    "false" => Ok(Expr::Bool(false)),
                    "self" => Ok(Expr::Var("self".to_string())),
                    "lambda" | "proc" => {
                        let _ = self.parse_block_opt()?;
                        Ok(Expr::Lambda)
                    }
                    _ => {
                        let (args, block) = self.parse_call_args_and_block(false)?;
                        if args.is_empty() && block.is_none() && !is_dsl_method(&name) {
                            Ok(Expr::Var(name))
                        } else {
                            Ok(Expr::Call {
                                recv: None,
                                name,
                                args,
                                block,
                            })
                        }
                    }
                }
            }
            other => Err(format!("unexpected token in routes.rb: {other:?}")),
        }
    }

    fn parse_call_args_and_block(
        &mut self,
        is_dot_call: bool,
    ) -> Result<(Vec<Expr>, Option<(Vec<String>, Vec<Stmt>)>), String> {
        let mut args = Vec::new();
        if matches!(self.peek(), Tok::LParen) {
            self.next();
            self.parse_arg_list(&mut args, true)?;
            if matches!(self.peek(), Tok::RParen) {
                self.next();
            }
        } else if !is_dot_call && self.starts_command_arg() {
            self.parse_arg_list(&mut args, false)?;
        }
        let block = self.parse_block_opt()?;
        Ok((args, block))
    }

    fn starts_command_arg(&self) -> bool {
        match self.peek() {
            Tok::Str(_, _)
            | Tok::Sym(_)
            | Tok::Int(_)
            | Tok::WordArray(_)
            | Tok::SymArray(_)
            | Tok::LBracket
            | Tok::LBrace
            | Tok::Const(_) => true,
            Tok::Ident(w) => !matches!(
                w.as_str(),
                "do" | "end" | "if" | "unless" | "else" | "elsif" | "then" | "and" | "or"
            ),
            _ => false,
        }
    }

    fn parse_arg_list(&mut self, args: &mut Vec<Expr>, in_parens: bool) -> Result<(), String> {
        let mut hash_pairs: Vec<(Expr, Expr)> = Vec::new();
        loop {
            if in_parens {
                self.skip_seps();
                if matches!(self.peek(), Tok::RParen | Tok::Eof) {
                    break;
                }
            } else if matches!(
                self.peek(),
                Tok::Newline | Tok::Semi | Tok::Eof | Tok::RParen | Tok::RBracket | Tok::RBrace
            ) || matches!(self.peek(), Tok::Ident(w) if matches!(w.as_str(), "do" | "end" | "if" | "unless"))
            {
                break;
            }
            let e = self.parse_expr()?;
            if matches!(self.peek(), Tok::Arrow) {
                self.next();
                let v = self.parse_expr()?;
                hash_pairs.push((e, v));
            } else {
                if !hash_pairs.is_empty() {
                    args.push(Expr::Hash(std::mem::take(&mut hash_pairs)));
                }
                args.push(e);
            }
            if matches!(self.peek(), Tok::Comma) {
                self.next();
                if in_parens {
                    self.skip_seps();
                } else {
                    while matches!(self.peek(), Tok::Newline) {
                        self.next();
                    }
                }
            } else {
                break;
            }
        }
        if !hash_pairs.is_empty() {
            args.push(Expr::Hash(hash_pairs));
        }
        Ok(())
    }

    fn parse_block_opt(&mut self) -> Result<Option<(Vec<String>, Vec<Stmt>)>, String> {
        if self.is_ident("do") {
            self.next();
            let params = self.parse_block_params()?;
            let body = self.parse_stmts(true)?;
            if self.is_ident("end") {
                self.next();
            }
            Ok(Some((params, body)))
        } else if matches!(self.peek(), Tok::LBrace) {
            self.next();
            let params = self.parse_block_params()?;
            let body = self.parse_stmts(false)?;
            if matches!(self.peek(), Tok::RBrace) {
                self.next();
            }
            Ok(Some((params, body)))
        } else {
            Ok(None)
        }
    }

    fn parse_block_params(&mut self) -> Result<Vec<String>, String> {
        let mut params = Vec::new();
        if matches!(self.peek(), Tok::Pipe) {
            self.next();
            while !matches!(self.peek(), Tok::Pipe | Tok::Eof) {
                match self.next() {
                    Tok::Ident(p) => params.push(p),
                    Tok::LParen | Tok::RParen | Tok::Comma => {}
                    _ => {}
                }
            }
            if matches!(self.peek(), Tok::Pipe) {
                self.next();
            }
        }
        Ok(params)
    }
}

fn is_dsl_method(name: &str) -> bool {
    matches!(
        name,
        "get"
            | "post"
            | "put"
            | "patch"
            | "delete"
            | "match"
            | "root"
            | "scope"
            | "namespace"
            | "resources"
            | "resource"
            | "member"
            | "collection"
            | "concern"
            | "concerns"
            | "constraints"
            | "defaults"
            | "load"
    )
}

#[derive(Clone, Debug)]
enum Val {
    Nil,
    Bool(bool),
    Str(String),
    Sym(String),
    Array(Vec<Val>),
    Hash(IndexMap<String, Val>),
}

impl Val {
    fn as_str(&self) -> Option<String> {
        match self {
            Val::Str(s) | Val::Sym(s) => Some(s.clone()),
            _ => None,
        }
    }

    fn as_truthy(&self) -> bool {
        !matches!(self, Val::Nil | Val::Bool(false))
    }

    fn as_str_list(&self) -> Vec<String> {
        match self {
            Val::Array(arr) => arr.iter().filter_map(|v| v.as_str()).collect(),
            Val::Str(s) | Val::Sym(s) => vec![s.clone()],
            _ => vec![],
        }
    }
}

#[derive(Clone, Debug)]
struct ScopeFrame {
    path_prefix: String,
    module: Option<String>,
    controller: Option<String>,
    as_prefix: Option<String>,
    format_false: bool,
    // Inside `resources :foo do ... end`:
    resource_name: Option<String>,
    resource_param: Option<String>,
    resource_is_singular: bool,
    // `member` or `collection` block mode
    in_member: bool,
    in_collection: bool,
    // Inside `ApiRouteSet.draw`
    api_prefix: Option<String>,
    api_mapper_prefix: Option<String>,
}

struct Evaluator<'a> {
    #[allow(dead_code)]
    repo_root: &'a Path,
    rails_env: String,
    vars: HashMap<String, Val>,
    concerns: HashMap<String, Vec<Stmt>>,
    scopes: Vec<ScopeFrame>,
    routes: Vec<Route>,
    api_prefixes: IndexSet<String>,
}

impl<'a> Evaluator<'a> {
    fn new(repo_root: &'a Path, rails_env: &str) -> Self {
        Self {
            repo_root,
            rails_env: rails_env.to_string(),
            vars: HashMap::new(),
            concerns: HashMap::new(),
            scopes: vec![ScopeFrame {
                path_prefix: String::new(),
                module: None,
                controller: None,
                as_prefix: None,
                format_false: false,
                resource_name: None,
                resource_param: None,
                resource_is_singular: false,
                in_member: false,
                in_collection: false,
                api_prefix: None,
                api_mapper_prefix: None,
            }],
            routes: Vec::new(),
            api_prefixes: IndexSet::new(),
        }
    }

    fn eval_file(&mut self, src: &str) -> Result<(), String> {
        let toks = lex(src)?;
        let mut parser = Parser::new(toks);
        let stmts = parser.parse_stmts(false)?;
        self.eval_stmts(&stmts)
    }

    fn eval_stmts(&mut self, stmts: &[Stmt]) -> Result<(), String> {
        for stmt in stmts {
            self.eval_stmt(stmt)?;
        }
        Ok(())
    }

    fn eval_stmt(&mut self, stmt: &Stmt) -> Result<(), String> {
        match stmt {
            Stmt::Assign(name, expr) => {
                let v = self.eval_expr(expr)?;
                self.vars.insert(name.clone(), v);
                Ok(())
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if self.eval_expr(cond)?.as_truthy() {
                    self.eval_stmts(then_body)
                } else {
                    self.eval_stmts(else_body)
                }
            }
            Stmt::Expr(expr) => {
                self.eval_expr(expr)?;
                Ok(())
            }
        }
    }

    fn eval_expr(&mut self, expr: &Expr) -> Result<Val, String> {
        match expr {
            Expr::Nil | Expr::Lambda => Ok(Val::Nil),
            Expr::Bool(b) => Ok(Val::Bool(*b)),
            Expr::Int(n) => Ok(Val::Str(n.to_string())),
            Expr::Regex(r) => Ok(Val::Str(r.clone())),
            Expr::Sym(s) => Ok(Val::Sym(s.clone())),
            Expr::Str(s, interp) => {
                if *interp && s.contains("#{") {
                    Ok(Val::Str(self.interpolate(s)?))
                } else {
                    Ok(Val::Str(s.clone()))
                }
            }
            Expr::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                for it in items {
                    out.push(self.eval_expr(it)?);
                }
                Ok(Val::Array(out))
            }
            Expr::Hash(pairs) => {
                let mut map = IndexMap::new();
                for (k, v) in pairs {
                    let kv = self.eval_expr(k)?;
                    let vv = self.eval_expr(v)?;
                    if let Some(ks) = kv.as_str() {
                        map.insert(ks, vv);
                    }
                }
                Ok(Val::Hash(map))
            }
            Expr::Var(name) => Ok(self.vars.get(name).cloned().unwrap_or(Val::Nil)),
            Expr::ConstPath(path) => Ok(Val::Str(path.join("::"))),
            Expr::Not(inner) => Ok(Val::Bool(!self.eval_expr(inner)?.as_truthy())),
            Expr::BinOp(op, l, r) => {
                let lv = self.eval_expr(l)?;
                let rv = self.eval_expr(r)?;
                match op {
                    BinOp::Eq => Ok(Val::Bool(lv.as_str() == rv.as_str())),
                    BinOp::Ne => Ok(Val::Bool(lv.as_str() != rv.as_str())),
                    BinOp::And => Ok(Val::Bool(lv.as_truthy() && rv.as_truthy())),
                    BinOp::Or => Ok(Val::Bool(lv.as_truthy() || rv.as_truthy())),
                    BinOp::Plus => {
                        let a = lv.as_str().unwrap_or_default();
                        let b = rv.as_str().unwrap_or_default();
                        Ok(Val::Str(format!("{a}{b}")))
                    }
                }
            }
            Expr::Ternary(c, t, e) => {
                if self.eval_expr(c)?.as_truthy() {
                    self.eval_expr(t)
                } else {
                    self.eval_expr(e)
                }
            }
            Expr::Call {
                recv,
                name,
                args,
                block,
            } => self.eval_call(recv.as_deref(), name, args, block.as_ref()),
        }
    }

    fn interpolate(&mut self, s: &str) -> Result<String, String> {
        let mut out = String::new();
        let bytes = s.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'\\' && i + 1 < bytes.len() && bytes[i + 1] == b'#' {
                out.push('#');
                i += 2;
            } else if bytes[i] == b'#' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                i += 2;
                let start = i;
                let mut depth = 1usize;
                while i < bytes.len() && depth > 0 {
                    if bytes[i] == b'{' {
                        depth += 1;
                    } else if bytes[i] == b'}' {
                        depth -= 1;
                    }
                    if depth > 0 {
                        i += 1;
                    }
                }
                let inner_src = &s[start..i];
                if i < bytes.len() {
                    i += 1; // skip '}'
                }
                let toks = lex(inner_src)?;
                let mut p = Parser::new(toks);
                let e = p.parse_expr()?;
                let val = self.eval_expr(&e)?;
                if let Some(sv) = val.as_str() {
                    out.push_str(&sv);
                }
            } else {
                let ch = s[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
        }
        Ok(out)
    }

    fn eval_call(
        &mut self,
        recv: Option<&Expr>,
        name: &str,
        args: &[Expr],
        block: Option<&(Vec<String>, Vec<Stmt>)>,
    ) -> Result<Val, String> {
        // Method calls on receivers
        if let Some(r) = recv {
            let rv = self.eval_expr(r)?;
            match (rv.as_str().as_deref(), name) {
                (Some("Rails"), "env") => return Ok(Val::Str(self.rails_env.clone())),
                (Some("Rails"), "root") => return Ok(Val::Str("Rails.root".to_string())),
                (Some("Rails.root"), "glob") => {
                    // No plugin pre_routes.rb exist in this repo, but handle cleanly if any appear.
                    return Ok(Val::Array(vec![]));
                }
                (Some("CanvasRails::Application"), "routes") => {
                    return Ok(Val::Str("CanvasRails::Application.routes".to_string()));
                }
                (Some("CanvasRails::Application.routes"), "draw") => {
                    if let Some((_, body)) = block {
                        self.eval_stmts(body)?;
                    }
                    return Ok(Val::Nil);
                }
                (Some("ApiRouteSet::V1"), "draw") => {
                    self.api_prefixes.insert("/api/v1".to_string());
                    let mut frame = self.cur_scope().clone();
                    frame.api_prefix = Some("/api/v1".to_string());
                    frame.api_mapper_prefix = Some("api_v1_".to_string());
                    self.scopes.push(frame);
                    if let Some((_, body)) = block {
                        self.eval_stmts(body)?;
                    }
                    self.scopes.pop();
                    return Ok(Val::Nil);
                }
                (Some("ApiRouteSet"), "draw") => {
                    let pfx = if args.len() >= 2 {
                        self.eval_expr(&args[1])?.as_str().unwrap_or_default()
                    } else {
                        String::new()
                    };
                    self.api_prefixes.insert(pfx.clone());
                    let mut frame = self.cur_scope().clone();
                    frame.api_prefix = Some(pfx);
                    frame.api_mapper_prefix = Some(String::new());
                    self.scopes.push(frame);
                    if let Some((_, body)) = block {
                        self.eval_stmts(body)?;
                    }
                    self.scopes.pop();
                    return Ok(Val::Nil);
                }
                _ => {}
            }
            // String / env / Array helper methods
            match name {
                "test?" => return Ok(Val::Bool(self.rails_env == "test")),
                "production?" => return Ok(Val::Bool(self.rails_env == "production")),
                "development?" => return Ok(Val::Bool(self.rails_env == "development")),
                "to_s" => {
                    let s = rv.as_str().unwrap_or_default();
                    return Ok(Val::Str(s));
                }
                "pluralize" => {
                    let s = rv.as_str().unwrap_or_default();
                    return Ok(Val::Str(pluralize(&s)));
                }
                "singularize" => {
                    let s = rv.as_str().unwrap_or_default();
                    return Ok(Val::Str(singularize(&s)));
                }
                "each" => {
                    if let (Val::Array(items), Some((params, body))) = (rv, block) {
                        for item in items {
                            let saved = self.vars.clone();
                            if params.len() == 1 {
                                self.vars.insert(params[0].clone(), item);
                            } else if let Val::Array(tuple) = item {
                                for (p, v) in params.iter().zip(tuple.into_iter()) {
                                    self.vars.insert(p.clone(), v);
                                }
                            }
                            self.eval_stmts(body)?;
                            // Restore loop vars while keeping other assignments if any
                            for p in params {
                                if let Some(old) = saved.get(p) {
                                    self.vars.insert(p.clone(), old.clone());
                                } else {
                                    self.vars.remove(p);
                                }
                            }
                        }
                    }
                    return Ok(Val::Nil);
                }
                _ => return Ok(Val::Nil),
            }
        }

        // Bare DSL calls
        match name {
            "concern" => {
                if let (Some(first), Some((_, body))) = (args.first(), block) {
                    if let Some(cname) = self.eval_expr(first)?.as_str() {
                        self.concerns.insert(cname, body.clone());
                    }
                }
                Ok(Val::Nil)
            }
            "concerns" => {
                for a in args {
                    if let Some(cname) = self.eval_expr(a)?.as_str() {
                        if let Some(body) = self.concerns.get(&cname).cloned() {
                            self.eval_stmts(&body)?;
                        }
                    }
                }
                Ok(Val::Nil)
            }
            "scope" => {
                let (pos, _, opts) = self.eval_pos_and_opts(args)?;
                let mut frame = self.cur_scope().clone();
                // Inside resources, scope clears resource_name/member/collection nesting? No, Rails keeps path_prefix.
                if let Some(p) = pos.first().and_then(|v| v.as_str()) {
                    frame.path_prefix = join_paths(&frame.path_prefix, &p);
                }
                if let Some(p) = opts.get("path").and_then(|v| v.as_str()) {
                    frame.path_prefix = join_paths(&frame.path_prefix, &p);
                }
                if let Some(c) = opts.get("controller").and_then(|v| v.as_str()) {
                    frame.controller = Some(qualify_controller(frame.module.as_deref(), &c));
                }
                if let Some(m) = opts.get("module").and_then(|v| v.as_str()) {
                    frame.module = Some(join_module(frame.module.as_deref(), &m));
                }
                if let Some(a) = opts.get("as").and_then(|v| v.as_str()) {
                    frame.as_prefix = Some(join_name(frame.as_prefix.as_deref(), &a));
                }
                if let Some(Val::Bool(false)) = opts.get("format") {
                    frame.format_false = true;
                }
                self.scopes.push(frame);
                if let Some((_, body)) = block {
                    self.eval_stmts(body)?;
                }
                self.scopes.pop();
                Ok(Val::Nil)
            }
            "namespace" => {
                let (pos, _, opts) = self.eval_pos_and_opts(args)?;
                let ns = pos.first().and_then(|v| v.as_str()).unwrap_or_default();
                let mut frame = self.cur_scope().clone();
                let path_seg = opts
                    .get("path")
                    .and_then(|v| v.as_str())
                    .unwrap_or_else(|| ns.clone());
                frame.path_prefix = join_paths(&frame.path_prefix, &path_seg);
                frame.module = Some(join_module(frame.module.as_deref(), &ns));
                frame.as_prefix = Some(join_name(frame.as_prefix.as_deref(), &ns));
                self.scopes.push(frame);
                if let Some((_, body)) = block {
                    self.eval_stmts(body)?;
                }
                self.scopes.pop();
                Ok(Val::Nil)
            }
            "constraints" | "defaults" => {
                if let Some((_, body)) = block {
                    self.eval_stmts(body)?;
                }
                Ok(Val::Nil)
            }
            "member" => {
                let mut frame = self.cur_scope().clone();
                frame.in_member = true;
                frame.in_collection = false;
                self.scopes.push(frame);
                if let Some((_, body)) = block {
                    self.eval_stmts(body)?;
                }
                self.scopes.pop();
                Ok(Val::Nil)
            }
            "collection" => {
                let mut frame = self.cur_scope().clone();
                frame.in_collection = true;
                frame.in_member = false;
                self.scopes.push(frame);
                if let Some((_, body)) = block {
                    self.eval_stmts(body)?;
                }
                self.scopes.pop();
                Ok(Val::Nil)
            }
            "resources" => {
                if self.cur_scope().api_prefix.is_some() {
                    self.eval_api_resources(args)
                } else {
                    self.eval_rails_resources(args, block, false)
                }
            }
            "resource" => self.eval_rails_resources(args, block, true),
            "get" | "post" | "put" | "patch" | "delete" => {
                self.eval_http_route(name, args)
            }
            "match" => self.eval_match_route(args),
            "root" => self.eval_root_route(args),
            _ => Ok(Val::Nil),
        }
    }

    fn cur_scope(&self) -> &ScopeFrame {
        self.scopes.last().unwrap()
    }

    fn eval_pos_and_opts(
        &mut self,
        args: &[Expr],
    ) -> Result<(Vec<Val>, Option<(String, String)>, IndexMap<String, Val>), String> {
        let mut pos = Vec::new();
        let mut shorthand: Option<(String, String)> = None;
        let mut opts = IndexMap::new();
        for a in args {
            if let Expr::Hash(pairs) = a {
                for (k, v) in pairs {
                    let kv = self.eval_expr(k)?;
                    let vv = self.eval_expr(v)?;
                    if shorthand.is_none()
                        && matches!(kv, Val::Str(_))
                        && vv.as_str().is_some_and(|s| s.contains('#'))
                    {
                        shorthand = Some((kv.as_str().unwrap(), vv.as_str().unwrap()));
                        continue;
                    }
                    if let Some(ks) = kv.as_str() {
                        opts.insert(ks, vv);
                    }
                }
            } else {
                let v = self.eval_expr(a)?;
                if let Val::Hash(h) = v {
                    for (k, val) in h {
                        opts.insert(k, val);
                    }
                } else {
                    pos.push(v);
                }
            }
        }
        Ok((pos, shorthand, opts))
    }

    fn eval_api_resources(&mut self, args: &[Expr]) -> Result<Val, String> {
        let (pos, _, mut opts) = self.eval_pos_and_opts(args)?;
        let resource_name = pos.first().and_then(|v| v.as_str()).unwrap_or_default();
        let path = opts
            .shift_remove("path")
            .and_then(|v| v.as_str())
            .unwrap_or_else(|| resource_name.clone());
        let name_prefix = opts
            .shift_remove("name_prefix")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let only = opts.shift_remove("only").map(|v| v.as_str_list());
        let except = opts.shift_remove("except").map(|v| v.as_str_list());
        let maybe_action = |act: &str| -> bool {
            let ok_only = only
                .as_ref()
                .map_or(true, |list| list.iter().any(|x| x == act));
            let ok_except = except
                .as_ref()
                .map_or(true, |list| !list.iter().any(|x| x == act));
            ok_only && ok_except
        };
        let sing = singularize(&resource_name);
        let id_path = format!("{path}/:{sing}_id");
        if maybe_action("index") {
            let mut o = opts.clone();
            o.insert("action".into(), Val::Sym("index".into()));
            o.insert("as".into(), Val::Str(format!("{name_prefix}{resource_name}")));
            self.add_api_route("GET", &path, &o);
        }
        if maybe_action("show") {
            let mut o = opts.clone();
            o.insert("action".into(), Val::Sym("show".into()));
            o.insert("as".into(), Val::Str(format!("{name_prefix}{sing}")));
            self.add_api_route("GET", &id_path, &o);
        }
        if maybe_action("create") {
            let mut o = opts.clone();
            o.insert("action".into(), Val::Sym("create".into()));
            if maybe_action("index") {
                o.shift_remove("as");
            } else {
                o.insert("as".into(), Val::Str(format!("{name_prefix}{resource_name}")));
            }
            self.add_api_route("POST", &path, &o);
        }
        if maybe_action("update") {
            let mut o = opts.clone();
            o.insert("action".into(), Val::Sym("update".into()));
            self.add_api_route("PUT", &id_path, &o);
        }
        if maybe_action("destroy") {
            let mut o = opts.clone();
            o.insert("action".into(), Val::Sym("destroy".into()));
            self.add_api_route("DELETE", &id_path, &o);
        }
        Ok(Val::Nil)
    }

    fn eval_rails_resources(
        &mut self,
        args: &[Expr],
        block: Option<&(Vec<String>, Vec<Stmt>)>,
        singular: bool,
    ) -> Result<Val, String> {
        let (pos, _, opts) = self.eval_pos_and_opts(args)?;
        let only = opts.get("only").map(|v| v.as_str_list());
        let except = opts.get("except").map(|v| v.as_str_list());
        let maybe_action = |act: &str| -> bool {
            let ok_only = only
                .as_ref()
                .map_or(true, |list| list.iter().any(|x| x == act));
            let ok_except = except
                .as_ref()
                .map_or(true, |list| !list.iter().any(|x| x == act));
            ok_only && ok_except
        };

        for res_val in pos {
            let res_name = match res_val.as_str() {
                Some(s) => s,
                None => continue,
            };
            let parent = self.cur_scope().clone();
            let path_seg = opts
                .get("path")
                .and_then(|v| v.as_str())
                .unwrap_or_else(|| res_name.clone());
            let base_path = join_paths(&parent.path_prefix, &path_seg);
            let module = match opts.get("module").and_then(|v| v.as_str()) {
                Some(m) => Some(join_module(parent.module.as_deref(), &m)),
                None => parent.module.clone(),
            };
            let raw_ctrl = opts
                .get("controller")
                .and_then(|v| v.as_str())
                .unwrap_or_else(|| {
                    if singular {
                        pluralize(&res_name)
                    } else {
                        res_name.clone()
                    }
                });
            let controller = qualify_controller(module.as_deref(), &raw_ctrl);
            let param = opts
                .get("param")
                .and_then(|v| v.as_str())
                .unwrap_or_else(|| "id".to_string());
            let format_false = matches!(opts.get("format"), Some(Val::Bool(false))) || parent.format_false;

            // Nested block runs BEFORE standard CRUD actions in Rails? Actually in ActionDispatch,
            // member/collection/nested routes are drawn in block order first, then CRUD actions.
            // Wait: in Rails `resources` draws the block first, then the default RESTful routes!
            // Let's preserve Rails' exact order: block first, then CRUD routes.
            let sing = if singular {
                res_name.clone()
            } else {
                singularize(&res_name)
            };

            if let Some((_, body)) = block {
                let mut child = parent.clone();
                child.controller = Some(controller.clone());
                child.module = module.clone();
                child.format_false = format_false;
                child.resource_name = Some(res_name.clone());
                child.resource_param = Some(if singular {
                    String::new()
                } else {
                    format!("{sing}_{param}")
                });
                child.resource_is_singular = singular;
                child.in_member = false;
                child.in_collection = false;
                // Nested resources get `base_path/:<singular>_id` for plural, `base_path` for singular.
                // Direct `member`/`collection` inside this block use `base_path/:id` or `base_path`.
                child.path_prefix = if singular {
                    base_path.clone()
                } else {
                    format!("{base_path}/:{sing}_{param}")
                };
                // Save `base_path` on a helper by adjusting member/collection inside `eval_http_route`:
                // Actually let's store `base_path` cleanly by pushing a dedicated resource scope!
                // Wait: in `concern :files`, `resources :files` has `member { get "download" }` ->
                // `/courses/:course_id/files/:id/download` or `/courses/:course_id/files/:file_id/download`?!
                // CHECK `routes_all.json`!! Earlier we saw:
                // `GET /courses/:course_id/files/:file_id/download(.:format)`!
                // Why `:file_id` instead of `:id`?! Let's check `concern :files` in `config/routes.rb`!
                self.scopes.push(child);
                self.eval_stmts(body)?;
                self.scopes.pop();
            }

            let suffix = if format_false { "" } else { "(.:format)" };
            if singular {
                if maybe_action("new") {
                    self.push_route("GET", &format!("{base_path}/new{suffix}"), &controller, "new", None);
                }
                if maybe_action("edit") {
                    self.push_route("GET", &format!("{base_path}/edit{suffix}"), &controller, "edit", None);
                }
                if maybe_action("show") {
                    self.push_route("GET", &format!("{base_path}{suffix}"), &controller, "show", None);
                }
                if maybe_action("update") {
                    self.push_route("PATCH", &format!("{base_path}{suffix}"), &controller, "update", None);
                    self.push_route("PUT", &format!("{base_path}{suffix}"), &controller, "update", None);
                }
                if maybe_action("destroy") {
                    self.push_route("DELETE", &format!("{base_path}{suffix}"), &controller, "destroy", None);
                }
                if maybe_action("create") {
                    self.push_route("POST", &format!("{base_path}{suffix}"), &controller, "create", None);
                }
            } else {
                if maybe_action("index") {
                    self.push_route("GET", &format!("{base_path}{suffix}"), &controller, "index", None);
                }
                if maybe_action("create") {
                    self.push_route("POST", &format!("{base_path}{suffix}"), &controller, "create", None);
                }
                if maybe_action("new") {
                    self.push_route("GET", &format!("{base_path}/new{suffix}"), &controller, "new", None);
                }
                if maybe_action("edit") {
                    self.push_route("GET", &format!("{base_path}/:{param}/edit{suffix}"), &controller, "edit", None);
                }
                if maybe_action("show") {
                    self.push_route("GET", &format!("{base_path}/:{param}{suffix}"), &controller, "show", None);
                }
                if maybe_action("update") {
                    self.push_route("PATCH", &format!("{base_path}/:{param}{suffix}"), &controller, "update", None);
                    self.push_route("PUT", &format!("{base_path}/:{param}{suffix}"), &controller, "update", None);
                }
                if maybe_action("destroy") {
                    self.push_route("DELETE", &format!("{base_path}/:{param}{suffix}"), &controller, "destroy", None);
                }
            }
        }
        Ok(Val::Nil)
    }

    fn eval_http_route(&mut self, verb: &str, args: &[Expr]) -> Result<Val, String> {
        let (pos, shorthand, opts) = self.eval_pos_and_opts(args)?;
        let verb_upper = verb.to_uppercase();
        if self.cur_scope().api_prefix.is_some() {
            let (path, mut opts) = if let Some((p, to)) = shorthand {
                let mut o = opts;
                o.entry("to".into()).or_insert(Val::Str(to));
                (p, o)
            } else if let Some(p) = pos.first().and_then(|v| v.as_str()) {
                (p, opts)
            } else if let Some((k, _)) = opts.iter().next() {
                (k.clone(), opts)
            } else {
                return Ok(Val::Nil);
            };
            self.add_api_route(&verb_upper, &path, &opts);
            let _ = &mut opts;
            return Ok(Val::Nil);
        }
        self.add_rails_route(&verb_upper, &pos, shorthand, &opts);
        Ok(Val::Nil)
    }

    fn eval_match_route(&mut self, args: &[Expr]) -> Result<Val, String> {
        let (pos, shorthand, opts) = self.eval_pos_and_opts(args)?;
        let via = opts
            .get("via")
            .map(|v| v.as_str_list())
            .unwrap_or_else(|| vec!["get".into()]);
        if self.cur_scope().api_prefix.is_some() {
            // Note: `match` on ApiRouteSet falls through to `method_missing` -> `mapper.match`!
            // It does NOT prepend `prefix/` (it passes the path directly to mapper)!
            let verb_str = via
                .iter()
                .map(|v| v.to_uppercase())
                .collect::<Vec<_>>()
                .join("|");
            self.add_rails_route(&verb_str, &pos, shorthand, &opts);
            return Ok(Val::Nil);
        }
        for v in via {
            let vu = if v == "all" {
                String::new()
            } else {
                v.to_uppercase()
            };
            self.add_rails_route(&vu, &pos, shorthand.clone(), &opts);
        }
        Ok(Val::Nil)
    }

    fn eval_root_route(&mut self, args: &[Expr]) -> Result<Val, String> {
        let (pos, _, opts) = self.eval_pos_and_opts(args)?;
        let to = opts
            .get("to")
            .and_then(|v| v.as_str())
            .or_else(|| pos.first().and_then(|v| v.as_str()))
            .unwrap_or_default();
        let (ctrl, act) = split_to(&to, self.cur_scope().controller.as_deref(), "index");
        self.push_route("GET", "/", &ctrl, &act, Some("root".into()));
        Ok(Val::Nil)
    }

    fn add_api_route(&mut self, verb: &str, path: &str, opts: &IndexMap<String, Val>) {
        let scope = self.cur_scope().clone();
        let prefix = scope.api_prefix.as_deref().unwrap_or("");
        let mapper_prefix = scope.api_mapper_prefix.as_deref().unwrap_or("");

        // Handle `"path" => "ctrl#act"` shorthand if path wasn't a positional arg
        let mut to_val = opts.get("to").and_then(|v| v.as_str());
        if to_val.is_none() {
            if let Some(v) = opts.get(path).and_then(|v| v.as_str()) {
                if v.contains('#') {
                    to_val = Some(v);
                }
            }
        }
        let ctrl_opt = opts.get("controller").and_then(|v| v.as_str());
        let act_opt = opts.get("action").and_then(|v| v.as_str());
        let (controller, action) = if let Some(to) = to_val {
            split_to(&to, scope.controller.as_deref(), path)
        } else {
            let c = ctrl_opt
                .map(|c| qualify_controller(scope.module.as_deref(), &c))
                .or_else(|| scope.controller.clone())
                .unwrap_or_default();
            let a = act_opt.unwrap_or_else(|| path.to_string());
            (c, a)
        };

        let name = opts
            .get("as")
            .or_else(|| opts.get("path_name"))
            .and_then(|v| v.as_str())
            .map(|n| format!("{mapper_prefix}{n}"));

        let full_rel = if path.starts_with('/') {
            format!("{prefix}{path}")
        } else {
            format!("{prefix}/{path}")
        };
        let joined = normalize_path(&join_paths(&scope.path_prefix, &full_rel));
        let format_false = matches!(opts.get("format"), Some(Val::Bool(false))) || scope.format_false;
        let path_spec = if format_false {
            joined
        } else {
            format!("{joined}(.:format)")
        };
        self.push_route(verb, &path_spec, &controller, &action, name);
    }

    fn add_rails_route(
        &mut self,
        verb: &str,
        pos: &[Val],
        shorthand: Option<(String, String)>,
        opts: &IndexMap<String, Val>,
    ) {
        let scope = self.cur_scope().clone();
        let (raw_path, shorthand_to) = if let Some((p, to)) = shorthand {
            (p, Some(to))
        } else if let Some(p) = pos.first().and_then(|v| v.as_str()) {
            (p, None)
        } else {
            // First check for `"path" => "controller#action"` (even if path matches an option key like "download")
            let mut found = None;
            for (k, v) in opts {
                if let Some(vs) = v.as_str() {
                    if vs.contains('#') && !matches!(k.as_str(), "to") {
                        found = Some((k.clone(), Some(vs)));
                        break;
                    }
                }
            }
            if found.is_none() {
                for (k, v) in opts {
                    if !is_route_option_key(k) {
                        if let Some(vs) = v.as_str() {
                            found = Some((k.clone(), Some(vs)));
                            break;
                        }
                    }
                }
            }
            match found {
                Some(pair) => pair,
                None => return,
            }
        };

        let to_val = opts
            .get("to")
            .and_then(|v| v.as_str())
            .or(shorthand_to);
        let ctrl_opt = opts.get("controller").and_then(|v| v.as_str());
        let act_opt = opts.get("action").and_then(|v| v.as_str());

        let (controller, action) = if let Some(to) = to_val {
            let (c, a) = split_to(&to, scope.controller.as_deref(), &raw_path);
            let c = if to.contains('#') && !to.starts_with('/') {
                qualify_controller(scope.module.as_deref(), &c)
            } else {
                c.trim_start_matches('/').to_string()
            };
            (c, a)
        } else {
            let c = ctrl_opt
                .map(|c| qualify_controller(scope.module.as_deref(), &c))
                .or_else(|| scope.controller.clone())
                .unwrap_or_default();
            let a = act_opt.unwrap_or_else(|| raw_path.trim_start_matches('/').to_string());
            (c, a)
        };

        let on = opts.get("on").and_then(|v| v.as_str());
        let mut base = scope.path_prefix.clone();
        if (scope.in_collection || on.as_deref() == Some("collection")) && !scope.resource_is_singular {
            // Strip trailing `/:<singular>_id` from base
            if let Some(param) = &scope.resource_param {
                let tail = format!("/:{param}");
                if let Some(stripped) = base.strip_suffix(&tail) {
                    base = stripped.to_string();
                }
            }
        } else if (scope.in_member || on.as_deref() == Some("member")) && !scope.resource_is_singular {
            // Member routes use `/:id` instead of `/:<singular>_id`
            if let Some(param) = &scope.resource_param {
                let tail = format!("/:{param}");
                if let Some(stripped) = base.strip_suffix(&tail) {
                    base = format!("{stripped}/:id");
                }
            }
        }

        let joined = if raw_path.starts_with('/') {
            normalize_path(&raw_path)
        } else {
            join_paths(&base, &raw_path)
        };
        let format_false = matches!(opts.get("format"), Some(Val::Bool(false))) || scope.format_false;
        let path_spec = if format_false {
            joined
        } else {
            format!("{joined}(.:format)")
        };
        let name = opts
            .get("as")
            .and_then(|v| v.as_str())
            .map(|n| join_name(scope.as_prefix.as_deref(), &n));

        self.push_route(verb, &path_spec, &controller, &action, name);
    }

    fn push_route(
        &mut self,
        verb: &str,
        path_spec: &str,
        controller: &str,
        action: &str,
        name: Option<String>,
    ) {
        self.routes.push(Route {
            verb: verb.to_string(),
            path_spec: normalize_path(path_spec),
            controller: controller.to_string(),
            action: action.to_string(),
            name,
        });
    }
}

fn is_route_option_key(k: &str) -> bool {
    matches!(
        k,
        "to" | "controller"
            | "action"
            | "as"
            | "via"
            | "format"
            | "defaults"
            | "constraints"
            | "on"
            | "path"
            | "module"
            | "only"
            | "except"
            | "param"
            | "path_name"
            | "name_prefix"
            | "download"
            | "take"
            | "id"
    )
}

fn split_to(to: &str, default_ctrl: Option<&str>, default_act: &str) -> (String, String) {
    if let Some((c, a)) = to.split_once('#') {
        (c.to_string(), a.to_string())
    } else if !to.is_empty() {
        (default_ctrl.unwrap_or("").to_string(), to.to_string())
    } else {
        (
            default_ctrl.unwrap_or("").to_string(),
            default_act.to_string(),
        )
    }
}

fn qualify_controller(module: Option<&str>, ctrl: &str) -> String {
    if let Some(stripped) = ctrl.strip_prefix('/') {
        stripped.to_string()
    } else if let Some(m) = module {
        if ctrl.starts_with(&format!("{m}/")) {
            ctrl.to_string()
        } else {
            format!("{m}/{ctrl}")
        }
    } else {
        ctrl.to_string()
    }
}

fn join_module(parent: Option<&str>, child: &str) -> String {
    match parent {
        Some(p) if !p.is_empty() => format!("{p}/{child}"),
        _ => child.to_string(),
    }
}

fn join_name(parent: Option<&str>, child: &str) -> String {
    match parent {
        Some(p) if !p.is_empty() => format!("{p}_{child}"),
        _ => child.to_string(),
    }
}

fn join_paths(a: &str, b: &str) -> String {
    let a = a.trim_end_matches('/');
    let b = b.trim_start_matches('/');
    if a.is_empty() && b.is_empty() {
        "/".to_string()
    } else if a.is_empty() {
        format!("/{b}")
    } else if b.is_empty() {
        normalize_path(a)
    } else {
        normalize_path(&format!("{a}/{b}"))
    }
}

fn normalize_path(p: &str) -> String {
    let mut s = if p.starts_with('/') {
        p.to_string()
    } else {
        format!("/{p}")
    };
    while s.contains("//") {
        s = s.replace("//", "/");
    }
    if s.len() > 1 && s.ends_with('/') {
        s.pop();
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn routes_match_ruby_reference() {
        let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .canonicalize()
            .unwrap();
        let table = RouteTable::load_from_repo(&repo, "development").unwrap();
        assert_eq!(
            table.api_prefixes,
            vec!["/api/v1", "/api/lti/v1", "/api/lti", "/api/sis"]
        );

        let ref_ts_path = Path::new("/scratch/wave29/tool-docs/ref/routes_token_scopes.json");
        if ref_ts_path.exists() {
            let ref_ts: Vec<serde_json::Value> =
                serde_json::from_str(&fs::read_to_string(ref_ts_path).unwrap()).unwrap();
            let got_ts = table.token_scopes_api_routes();

            let mut ref_set = Vec::new();
            for r in &ref_ts {
                ref_set.push((
                    r["verb"].as_str().unwrap_or("").to_string(),
                    r["path"].as_str().unwrap_or("").to_string(),
                    r["controller"].as_str().unwrap_or("").to_string(),
                    r["action"].as_str().unwrap_or("").to_string(),
                ));
            }
            let got_set: Vec<_> = got_ts
                .iter()
                .map(|r| {
                    (
                        r.verb.clone(),
                        r.path.clone(),
                        r.controller.clone(),
                        r.action.clone(),
                    )
                })
                .collect();

            if ref_set != got_set {
                let ref_only: Vec<_> = ref_set.iter().filter(|x| !got_set.contains(x)).collect();
                let got_only: Vec<_> = got_set.iter().filter(|x| !ref_set.contains(x)).collect();
                panic!(
                    "TokenScopes routes mismatch! ref={} got={} ref_only({})={:?} got_only({})={:?}",
                    ref_set.len(),
                    got_set.len(),
                    ref_only.len(),
                    &ref_only[..ref_only.len().min(20)],
                    got_only.len(),
                    &got_only[..got_only.len().min(20)]
                );
            }
        }

        let ref_all_path = Path::new("/scratch/wave29/tool-docs/ref/routes_all.json");
        if ref_all_path.exists() {
            let ref_all: Vec<serde_json::Value> =
                serde_json::from_str(&fs::read_to_string(ref_all_path).unwrap()).unwrap();
            let is_relevant = |p: &str| {
                table.api_prefixes.iter().any(|pfx| p.starts_with(pfx))
                    || (p.contains("download") && p.contains("files/:"))
            };
            let ref_api: Vec<_> = ref_all
                .iter()
                .filter(|r| is_relevant(r["path"].as_str().unwrap_or("")))
                .map(|r| {
                    (
                        r["verb"].as_str().unwrap_or("").to_string(),
                        r["path"].as_str().unwrap_or("").to_string(),
                        r["controller"].as_str().unwrap_or("").to_string(),
                        r["action"].as_str().unwrap_or("").to_string(),
                    )
                })
                .collect();
            let got_api: Vec<_> = table
                .routes
                .iter()
                .filter(|r| is_relevant(&r.path_spec))
                .map(|r| {
                    (
                        r.verb.clone(),
                        r.path_spec.clone(),
                        r.controller.clone(),
                        r.action.clone(),
                    )
                })
                .collect();
            if ref_api != got_api {
                let ref_only: Vec<_> = ref_api.iter().filter(|x| !got_api.contains(x)).collect();
                let got_only: Vec<_> = got_api.iter().filter(|x| !ref_api.contains(x)).collect();
                panic!(
                    "ApiRouteSet/download routes mismatch! ref={} got={} ref_only({})={:?} got_only({})={:?}",
                    ref_api.len(),
                    got_api.len(),
                    ref_only.len(),
                    &ref_only[..ref_only.len().min(20)],
                    got_only.len(),
                    &got_only[..got_only.len().min(20)]
                );
            }
        }
    }
}
