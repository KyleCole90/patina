//! Ruby lexer and I18nliner call extractor matching `Prism::Translation::RubyParser`
//! + `I18nliner::Extractors::RubyExtractor` + `I18nExtraction::Extensions`.
use std::collections::{HashSet, VecDeque};

#[derive(Clone, Debug, PartialEq)]
pub enum TokKind {
    Ident(String),
    Const(String),
    Sym(String),
    KwKey(String),
    Str(String),
    InterpStr(Vec<(usize, String)>),
    Int(i64),
    Float(f64),
    OtherLit,
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Comma,
    Dot,
    ColonColon,
    FatArrow,
    Plus,
    Semicolon,
    Newline,
    Pipe,
    Do,
    End,
    Def,
    Class,
    Module,
    Begin,
    If,
    Unless,
    Case,
    While,
    Until,
    For,
    Then,
    Else,
    Elsif,
    When,
    Rescue,
    Ensure,
    Nil,
    True,
    False,
    Op(String),
    Eof,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub kind: TokKind,
    pub line: usize,
    pub space_before: bool,
}

#[derive(Debug)]
struct PendingHeredoc {
    tok_idx: usize,
    delim: String,
    allow_indent: bool,
    squiggly: bool,
    interp: bool,
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

fn is_ident_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

fn can_end_value(kind: &TokKind) -> bool {
    matches!(
        kind,
        TokKind::Ident(_)
            | TokKind::Const(_)
            | TokKind::Sym(_)
            | TokKind::Str(_)
            | TokKind::InterpStr(_)
            | TokKind::Int(_)
            | TokKind::Float(_)
            | TokKind::OtherLit
            | TokKind::RParen
            | TokKind::RBracket
            | TokKind::RBrace
            | TokKind::End
            | TokKind::Nil
            | TokKind::True
            | TokKind::False
    )
}

fn prev_allows_regex(prev: Option<&Token>, next_is_ws: bool) -> bool {
    let Some(p) = prev else {
        return true;
    };
    match &p.kind {
        TokKind::Ident(_) | TokKind::Const(_) => !next_is_ws,
        k => !can_end_value(k),
    }
}

fn prev_allows_percent_lit(prev: Option<&Token>, next_char: u8, space_before: bool) -> bool {
    let Some(p) = prev else {
        return true;
    };
    if !can_end_value(&p.kind) {
        return true;
    }
    // After a method name followed by space: `t %{foo}`, `before_label :k, %q(foo)`
    if space_before && matches!(p.kind, TokKind::Ident(_) | TokKind::Const(_)) {
        return matches!(
            next_char,
            b'q' | b'Q'
                | b'w'
                | b'W'
                | b'i'
                | b'I'
                | b'r'
                | b'x'
                | b's'
                | b'{'
                | b'('
                | b'['
                | b'<'
                | b'|'
                | b'/'
                | b'!'
        );
    }
    false
}

pub fn tokenize(source: &str, start_line: usize) -> Vec<Token> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut line = start_line;
    let mut tokens: Vec<Token> = Vec::new();
    let mut pending_heredocs: VecDeque<PendingHeredoc> = VecDeque::new();
    let mut space_before = true;

    while i < len {
        let b = bytes[i];

        // Check `=begin` and `__END__` at start of line
        if i == 0 || bytes[i - 1] == b'\n' {
            if source[i..].starts_with("=begin")
                && bytes.get(i + 6).is_none_or(|c| c.is_ascii_whitespace())
            {
                while i < len {
                    if let Some(nl) = source[i..].find('\n') {
                        let line_str = &source[i..i + nl];
                        i += nl + 1;
                        line += 1;
                        if line_str == "=end"
                            || (line_str.starts_with("=end")
                                && line_str
                                    .as_bytes()
                                    .get(4)
                                    .is_some_and(|c| c.is_ascii_whitespace()))
                        {
                            break;
                        }
                    } else {
                        i = len;
                        break;
                    }
                }
                space_before = true;
                continue;
            }
            if source[i..].starts_with("__END__")
                && matches!(bytes.get(i + 7), None | Some(b'\n') | Some(b'\r'))
            {
                break;
            }
        }

        // Whitespace (non-newline)
        if matches!(b, b' ' | b'\t' | b'\r' | 0x0c | 0x0b) {
            i += 1;
            space_before = true;
            continue;
        }

        // Backslash line continuation
        if b == b'\\'
            && i + 1 < len
            && (bytes[i + 1] == b'\n'
                || (bytes[i + 1] == b'\r' && i + 2 < len && bytes[i + 2] == b'\n'))
        {
            if bytes[i + 1] == b'\r' {
                i += 3;
            } else {
                i += 2;
            }
            line += 1;
            space_before = true;
            continue;
        }

        // Newline (also consumes pending heredocs for this line!)
        if b == b'\n' {
            tokens.push(Token {
                kind: TokKind::Newline,
                line,
                space_before,
            });
            i += 1;
            line += 1;
            space_before = true;
            while let Some(hd) = pending_heredocs.pop_front() {
                let (tok_kind, new_i, new_line) = read_heredoc_body(source, i, line, &hd);
                tokens[hd.tok_idx].kind = tok_kind;
                i = new_i;
                line = new_line;
            }
            continue;
        }

        // Comment
        if b == b'#' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            space_before = true;
            continue;
        }

        let tok_line = line;
        let sb = space_before;
        space_before = false;

        // Single-quoted string (or `'key':` keyword key)
        if b == b'\'' {
            let (s, next_i, next_line) = read_single_quoted(source, i + 1, line);
            i = next_i;
            line = next_line;
            if i < len && bytes[i] == b':' && bytes.get(i + 1) != Some(&b':') {
                i += 1;
                tokens.push(Token {
                    kind: TokKind::KwKey(s),
                    line: tok_line,
                    space_before: sb,
                });
            } else {
                tokens.push(Token {
                    kind: TokKind::Str(s),
                    line: tok_line,
                    space_before: sb,
                });
            }
            continue;
        }

        // Double-quoted string (or `"key":` keyword key)
        if b == b'"' {
            let (kind, next_i, next_line) =
                read_double_quoted(source, i + 1, line, b'"', None, true);
            i = next_i;
            line = next_line;
            if let TokKind::Str(ref s) = kind
                && i < len
                && bytes[i] == b':'
                && bytes.get(i + 1) != Some(&b':')
            {
                let key = s.clone();
                i += 1;
                tokens.push(Token {
                    kind: TokKind::KwKey(key),
                    line: tok_line,
                    space_before: sb,
                });
            } else {
                tokens.push(Token {
                    kind,
                    line: tok_line,
                    space_before: sb,
                });
            }
            continue;
        }

        // Backtick command string
        if b == b'`' {
            let prev_is_def_or_dot = tokens
                .last()
                .is_some_and(|t| matches!(t.kind, TokKind::Def | TokKind::Dot));
            if !prev_is_def_or_dot {
                let (kind, next_i, next_line) =
                    read_double_quoted(source, i + 1, line, b'`', None, true);
                i = next_i;
                line = next_line;
                let final_kind = match kind {
                    TokKind::InterpStr(segs) => TokKind::InterpStr(segs),
                    _ => TokKind::OtherLit,
                };
                tokens.push(Token {
                    kind: final_kind,
                    line: tok_line,
                    space_before: sb,
                });
                continue;
            }
        }

        // Heredoc `<<`
        if b == b'<' && i + 1 < len && bytes[i + 1] == b'<' {
            let prev_is_class = tokens.last().is_some_and(|t| t.kind == TokKind::Class);
            if !prev_is_class
                && let Some((hd, after_marker)) =
                    try_parse_heredoc_marker(source, i, tokens.last(), sb)
            {
                let tok_idx = tokens.len();
                tokens.push(Token {
                    kind: TokKind::Str(String::new()),
                    line: tok_line,
                    space_before: sb,
                });
                pending_heredocs.push_back(PendingHeredoc {
                    tok_idx,
                    delim: hd.0,
                    allow_indent: hd.1,
                    squiggly: hd.2,
                    interp: hd.3,
                });
                i = after_marker;
                continue;
            }
            if i + 2 < len && bytes[i + 2] == b'=' {
                i += 3;
                tokens.push(Token {
                    kind: TokKind::Op("<<=".into()),
                    line: tok_line,
                    space_before: sb,
                });
            } else {
                i += 2;
                tokens.push(Token {
                    kind: TokKind::Op("<<".into()),
                    line: tok_line,
                    space_before: sb,
                });
            }
            continue;
        }

        // Percent literals `%...`
        if b == b'%'
            && i + 1 < len
            && prev_allows_percent_lit(tokens.last(), bytes[i + 1], sb)
            && let Some((kind, next_i, next_line)) = try_read_percent_literal(source, i, line)
        {
            i = next_i;
            line = next_line;
            tokens.push(Token {
                kind,
                line: tok_line,
                space_before: sb,
            });
            continue;
        }

        // Regex literal `/`
        if b == b'/' {
            let next_is_ws = bytes
                .get(i + 1)
                .is_some_and(|c| c.is_ascii_whitespace() || *c == b'=');
            let prev_non_nl = tokens.last();
            if !matches!(bytes.get(i + 1), Some(b'=')) && prev_allows_regex(prev_non_nl, next_is_ws)
            {
                let (kind, next_i, next_line) = read_regex_literal(source, i + 1, line);
                i = next_i;
                line = next_line;
                tokens.push(Token {
                    kind,
                    line: tok_line,
                    space_before: sb,
                });
                continue;
            }
            if bytes.get(i + 1) == Some(&b'=') {
                i += 2;
                tokens.push(Token {
                    kind: TokKind::Op("/=".into()),
                    line: tok_line,
                    space_before: sb,
                });
            } else {
                i += 1;
                tokens.push(Token {
                    kind: TokKind::Op("/".into()),
                    line: tok_line,
                    space_before: sb,
                });
            }
            continue;
        }

        // Character literal `?x` vs ternary `?`
        if b == b'?' {
            let prev_val = tokens.last().is_some_and(|t| can_end_value(&t.kind));
            if !prev_val && i + 1 < len && !bytes[i + 1].is_ascii_whitespace() {
                if bytes[i + 1] == b'\\' {
                    let (ch_str, next_i, next_line) = read_escape_char(source, i + 2, line);
                    i = next_i;
                    line = next_line;
                    tokens.push(Token {
                        kind: TokKind::Str(ch_str),
                        line: tok_line,
                        space_before: sb,
                    });
                    continue;
                } else {
                    let ch = source[i + 1..].chars().next().unwrap();
                    let after = i + 1 + ch.len_utf8();
                    let next_is_ident = bytes.get(after).is_some_and(|c| is_ident_cont(*c));
                    if !next_is_ident {
                        i = after;
                        tokens.push(Token {
                            kind: TokKind::Str(ch.to_string()),
                            line: tok_line,
                            space_before: sb,
                        });
                        continue;
                    }
                }
            }
            i += 1;
            tokens.push(Token {
                kind: TokKind::Op("?".into()),
                line: tok_line,
                space_before: sb,
            });
            continue;
        }

        // `::` or Symbol `:foo` / `:"foo"` / `:'foo'`
        if b == b':' {
            if i + 1 < len && bytes[i + 1] == b':' {
                i += 2;
                tokens.push(Token {
                    kind: TokKind::ColonColon,
                    line: tok_line,
                    space_before: sb,
                });
                continue;
            }
            let prev_is_val_no_space = !sb && tokens.last().is_some_and(|t| can_end_value(&t.kind));
            if !prev_is_val_no_space && i + 1 < len {
                match bytes[i + 1] {
                    b'\'' => {
                        let (s, next_i, next_line) = read_single_quoted(source, i + 2, line);
                        i = next_i;
                        line = next_line;
                        tokens.push(Token {
                            kind: TokKind::Sym(s),
                            line: tok_line,
                            space_before: sb,
                        });
                        continue;
                    }
                    b'"' => {
                        let (kind, next_i, next_line) =
                            read_double_quoted(source, i + 2, line, b'"', None, true);
                        i = next_i;
                        line = next_line;
                        let sym_kind = match kind {
                            TokKind::Str(s) => TokKind::Sym(s),
                            TokKind::InterpStr(segs) => TokKind::InterpStr(segs),
                            _ => TokKind::OtherLit,
                        };
                        tokens.push(Token {
                            kind: sym_kind,
                            line: tok_line,
                            space_before: sb,
                        });
                        continue;
                    }
                    c if is_ident_start(c) || c == b'@' || c == b'$' => {
                        let start = i + 1;
                        let mut p = start;
                        if bytes[p] == b'@' {
                            p += 1;
                            if p < len && bytes[p] == b'@' {
                                p += 1;
                            }
                        } else if bytes[p] == b'$' {
                            p += 1;
                        }
                        while p < len && is_ident_cont(bytes[p]) {
                            p += 1;
                        }
                        // Ruby lexes `:a=>` as `:a` then `=>`, never as the setter `:a=`.
                        let next = bytes.get(p + 1).copied();
                        let suffix = match bytes.get(p) {
                            Some(b'?' | b'!') => next != Some(b'='),
                            Some(b'=') => !matches!(next, Some(b'=' | b'~' | b'>')),
                            _ => false,
                        };
                        if suffix {
                            p += 1;
                        }
                        let sym = source[start..p].to_string();
                        i = p;
                        tokens.push(Token {
                            kind: TokKind::Sym(sym),
                            line: tok_line,
                            space_before: sb,
                        });
                        continue;
                    }
                    _ => {}
                }
            }
            i += 1;
            tokens.push(Token {
                kind: TokKind::Op(":".into()),
                line: tok_line,
                space_before: sb,
            });
            continue;
        }

        // Numbers
        if b.is_ascii_digit() {
            let start = i;
            if b == b'0'
                && i + 1 < len
                && matches!(bytes[i + 1], b'x' | b'X' | b'b' | b'B' | b'o' | b'O')
            {
                i += 2;
                while i < len && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') {
                    i += 1;
                }
                let raw: String = source[start + 2..i].chars().filter(|&c| c != '_').collect();
                let radix = match bytes[start + 1] {
                    b'x' | b'X' => 16,
                    b'b' | b'B' => 2,
                    _ => 8,
                };
                let n = i64::from_str_radix(&raw, radix).unwrap_or(0);
                tokens.push(Token {
                    kind: TokKind::Int(n),
                    line: tok_line,
                    space_before: sb,
                });
            } else {
                while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                    i += 1;
                }
                let mut is_float = false;
                if i + 1 < len && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                    is_float = true;
                    i += 1;
                    while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                        i += 1;
                    }
                }
                if i < len && matches!(bytes[i], b'e' | b'E') {
                    let save = i;
                    i += 1;
                    if i < len && matches!(bytes[i], b'+' | b'-') {
                        i += 1;
                    }
                    if i < len && bytes[i].is_ascii_digit() {
                        is_float = true;
                        while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                            i += 1;
                        }
                    } else {
                        i = save;
                    }
                }
                let raw: String = source[start..i].chars().filter(|&c| c != '_').collect();
                let kind = if is_float {
                    TokKind::Float(raw.parse().unwrap_or(0.0))
                } else {
                    TokKind::Int(raw.parse().unwrap_or(0))
                };
                tokens.push(Token {
                    kind,
                    line: tok_line,
                    space_before: sb,
                });
            }
            continue;
        }

        // Instance/class/global variables `@foo`, `@@foo`, `$foo`
        if b == b'@' || b == b'$' {
            let start = i;
            i += 1;
            if b == b'@' && i < len && bytes[i] == b'@' {
                i += 1;
            }
            if b == b'$' && i < len && !is_ident_start(bytes[i]) {
                // Special global like `$?`, `$!`, `$~`, `$1`, `$:`
                i += 1;
            } else {
                while i < len && is_ident_cont(bytes[i]) {
                    i += 1;
                }
            }
            tokens.push(Token {
                kind: TokKind::Ident(source[start..i].to_string()),
                line: tok_line,
                space_before: sb,
            });
            continue;
        }

        // Identifiers, Constants, Keywords, Keyword keys `foo:`
        if is_ident_start(b) {
            let start = i;
            let ch = source[i..].chars().next().unwrap();
            i += ch.len_utf8();
            while i < len && is_ident_cont(bytes[i]) {
                let c = source[i..].chars().next().unwrap();
                i += c.len_utf8();
            }
            let after_dot_or_def = tokens.last().is_some_and(|t| {
                matches!(t.kind, TokKind::Dot | TokKind::Def | TokKind::ColonColon)
            });

            // Optional trailing `?` or `!` (not `!=` or `?:`)
            if i < len
                && ((bytes[i] == b'?' && !bytes.get(i + 1).is_some_and(|c| is_ident_cont(*c)))
                    || (bytes[i] == b'!' && bytes.get(i + 1) != Some(&b'=')))
            {
                // Make sure `?` isn't a ternary operator `flag? a : b`? No, in Ruby `flag?` IS part of ident!
                i += 1;
            }

            let word = &source[start..i];

            // Keyword argument key `foo:` (not `foo::` and not preceded by `.` or `def`)
            if !after_dot_or_def && i < len && bytes[i] == b':' && bytes.get(i + 1) != Some(&b':') {
                i += 1;
                tokens.push(Token {
                    kind: TokKind::KwKey(word.to_string()),
                    line: tok_line,
                    space_before: sb,
                });
                continue;
            }

            let kind = if after_dot_or_def {
                if word.as_bytes()[0].is_ascii_uppercase() {
                    TokKind::Const(word.to_string())
                } else {
                    TokKind::Ident(word.to_string())
                }
            } else {
                match word {
                    "do" => TokKind::Do,
                    "end" => TokKind::End,
                    "def" => TokKind::Def,
                    "class" => TokKind::Class,
                    "module" => TokKind::Module,
                    "begin" => TokKind::Begin,
                    "if" => TokKind::If,
                    "unless" => TokKind::Unless,
                    "case" => TokKind::Case,
                    "while" => TokKind::While,
                    "until" => TokKind::Until,
                    "for" => TokKind::For,
                    "then" => TokKind::Then,
                    "else" => TokKind::Else,
                    "elsif" => TokKind::Elsif,
                    "when" => TokKind::When,
                    "rescue" => TokKind::Rescue,
                    "ensure" => TokKind::Ensure,
                    "nil" => TokKind::Nil,
                    "true" => TokKind::True,
                    "false" => TokKind::False,
                    _ if word.as_bytes()[0].is_ascii_uppercase() => {
                        TokKind::Const(word.to_string())
                    }
                    _ => TokKind::Ident(word.to_string()),
                }
            };
            tokens.push(Token {
                kind,
                line: tok_line,
                space_before: sb,
            });
            continue;
        }

        // Punctuation and operators
        match b {
            b'(' => {
                i += 1;
                tokens.push(Token {
                    kind: TokKind::LParen,
                    line: tok_line,
                    space_before: sb,
                });
            }
            b')' => {
                i += 1;
                tokens.push(Token {
                    kind: TokKind::RParen,
                    line: tok_line,
                    space_before: sb,
                });
            }
            b'[' => {
                i += 1;
                tokens.push(Token {
                    kind: TokKind::LBracket,
                    line: tok_line,
                    space_before: sb,
                });
            }
            b']' => {
                i += 1;
                tokens.push(Token {
                    kind: TokKind::RBracket,
                    line: tok_line,
                    space_before: sb,
                });
            }
            b'{' => {
                i += 1;
                tokens.push(Token {
                    kind: TokKind::LBrace,
                    line: tok_line,
                    space_before: sb,
                });
            }
            b'}' => {
                i += 1;
                tokens.push(Token {
                    kind: TokKind::RBrace,
                    line: tok_line,
                    space_before: sb,
                });
            }
            b',' => {
                i += 1;
                tokens.push(Token {
                    kind: TokKind::Comma,
                    line: tok_line,
                    space_before: sb,
                });
            }
            b';' => {
                i += 1;
                tokens.push(Token {
                    kind: TokKind::Semicolon,
                    line: tok_line,
                    space_before: sb,
                });
            }
            b'.' => {
                if i + 1 < len && bytes[i + 1] == b'.' {
                    if i + 2 < len && bytes[i + 2] == b'.' {
                        i += 3;
                        tokens.push(Token {
                            kind: TokKind::Op("...".into()),
                            line: tok_line,
                            space_before: sb,
                        });
                    } else {
                        i += 2;
                        tokens.push(Token {
                            kind: TokKind::Op("..".into()),
                            line: tok_line,
                            space_before: sb,
                        });
                    }
                } else {
                    i += 1;
                    tokens.push(Token {
                        kind: TokKind::Dot,
                        line: tok_line,
                        space_before: sb,
                    });
                }
            }
            b'&' if i + 1 < len && bytes[i + 1] == b'.' => {
                i += 2;
                tokens.push(Token {
                    kind: TokKind::Dot,
                    line: tok_line,
                    space_before: sb,
                });
            }
            b'=' if i + 1 < len && bytes[i + 1] == b'>' => {
                i += 2;
                tokens.push(Token {
                    kind: TokKind::FatArrow,
                    line: tok_line,
                    space_before: sb,
                });
            }
            b'+' if bytes.get(i + 1) != Some(&b'=') => {
                i += 1;
                tokens.push(Token {
                    kind: TokKind::Plus,
                    line: tok_line,
                    space_before: sb,
                });
            }
            b'|' if !matches!(bytes.get(i + 1), Some(b'|') | Some(b'=')) => {
                i += 1;
                tokens.push(Token {
                    kind: TokKind::Pipe,
                    line: tok_line,
                    space_before: sb,
                });
            }
            b'-' if i + 1 < len && bytes[i + 1] == b'>' => {
                i += 2;
                tokens.push(Token {
                    kind: TokKind::Op("->".into()),
                    line: tok_line,
                    space_before: sb,
                });
            }
            _ => {
                // Multi-char operators
                let two = source.get(i..i + 2);
                let three = source.get(i..i + 3);
                let op_len = match three {
                    Some("===" | "<=>" | "||=" | "&&=" | "**=" | ">>=") => 3,
                    _ => match two {
                        Some(
                            "==" | "!=" | "<=" | ">=" | "=~" | "!~" | "||" | "&&" | "+=" | "-="
                            | "*=" | "%=" | "&=" | "|=" | "^=" | "**" | ">>",
                        ) => 2,
                        _ => 1,
                    },
                };
                let op = source[i..i + op_len].to_string();
                i += op_len;
                tokens.push(Token {
                    kind: TokKind::Op(op),
                    line: tok_line,
                    space_before: sb,
                });
            }
        }
    }

    // Consume any remaining pending heredocs if file ended without trailing newline
    while let Some(hd) = pending_heredocs.pop_front() {
        let (tok_kind, _, _) = read_heredoc_body(source, i, line, &hd);
        tokens[hd.tok_idx].kind = tok_kind;
    }

    tokens.push(Token {
        kind: TokKind::Eof,
        line,
        space_before: true,
    });
    tokens
}

fn read_single_quoted(source: &str, mut i: usize, mut line: usize) -> (String, usize, usize) {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut out = String::new();
    while i < len {
        let b = bytes[i];
        if b == b'\\' && i + 1 < len {
            let next = bytes[i + 1];
            if next == b'\'' || next == b'\\' {
                out.push(next as char);
                i += 2;
                continue;
            }
            out.push('\\');
            i += 1;
            continue;
        }
        if b == b'\'' {
            i += 1;
            break;
        }
        if b == b'\n' {
            line += 1;
        }
        let ch = source[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    (out, i, line)
}

fn read_escape_char(source: &str, mut i: usize, mut line: usize) -> (String, usize, usize) {
    let bytes = source.as_bytes();
    let len = bytes.len();
    if i >= len {
        return (String::new(), i, line);
    }
    let b = bytes[i];
    i += 1;
    let s = match b {
        b'n' => "\n".to_string(),
        b'r' => "\r".to_string(),
        b't' => "\t".to_string(),
        b'f' => "\x0c".to_string(),
        b'v' => "\x0b".to_string(),
        b'b' => "\x08".to_string(),
        b'a' => "\x07".to_string(),
        b'e' => "\x1b".to_string(),
        b's' => " ".to_string(),
        b'\n' => {
            line += 1;
            String::new()
        }
        b'\r' if i < len && bytes[i] == b'\n' => {
            i += 1;
            line += 1;
            String::new()
        }
        b'x' => {
            let mut val = 0u32;
            let mut count = 0;
            while count < 2 && i < len && bytes[i].is_ascii_hexdigit() {
                val = val * 16 + hex_val(bytes[i]);
                i += 1;
                count += 1;
            }
            char::from_u32(val)
                .map(|c| c.to_string())
                .unwrap_or_default()
        }
        b'u' => {
            if i < len && bytes[i] == b'{' {
                i += 1;
                let mut out = String::new();
                while i < len && bytes[i] != b'}' {
                    if bytes[i].is_ascii_whitespace() {
                        i += 1;
                        continue;
                    }
                    let mut val = 0u32;
                    while i < len && bytes[i].is_ascii_hexdigit() {
                        val = val * 16 + hex_val(bytes[i]);
                        i += 1;
                    }
                    if let Some(c) = char::from_u32(val) {
                        out.push(c);
                    }
                }
                if i < len && bytes[i] == b'}' {
                    i += 1;
                }
                out
            } else {
                let mut val = 0u32;
                for _ in 0..4 {
                    if i < len && bytes[i].is_ascii_hexdigit() {
                        val = val * 16 + hex_val(bytes[i]);
                        i += 1;
                    }
                }
                char::from_u32(val)
                    .map(|c| c.to_string())
                    .unwrap_or_default()
            }
        }
        b'0'..=b'7' => {
            let mut val = (b - b'0') as u32;
            for _ in 0..2 {
                if i < len && (b'0'..=b'7').contains(&bytes[i]) {
                    val = val * 8 + (bytes[i] - b'0') as u32;
                    i += 1;
                } else {
                    break;
                }
            }
            char::from_u32(val)
                .map(|c| c.to_string())
                .unwrap_or_default()
        }
        _ => {
            let ch = source[i - 1..].chars().next().unwrap();
            i = (i - 1) + ch.len_utf8();
            ch.to_string()
        }
    };
    (s, i, line)
}

fn hex_val(b: u8) -> u32 {
    match b {
        b'0'..=b'9' => (b - b'0') as u32,
        b'a'..=b'f' => (b - b'a' + 10) as u32,
        b'A'..=b'F' => (b - b'A' + 10) as u32,
        _ => 0,
    }
}

fn read_interp_expr(source: &str, mut i: usize, mut line: usize) -> (String, usize, usize) {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let start = i;
    let mut depth = 1usize;
    let mut quote: Option<u8> = None;
    while i < len && depth > 0 {
        let b = bytes[i];
        if b == b'\n' {
            line += 1;
            i += 1;
            continue;
        }
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < len {
                if bytes[i + 1] == b'\n' {
                    line += 1;
                }
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            } else if q == b'"' && b == b'#' && i + 1 < len && bytes[i + 1] == b'{' {
                let (_, ni, nl) = read_interp_expr(source, i + 2, line);
                i = ni;
                line = nl;
                continue;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' | b'\'' => {
                quote = Some(b);
                i += 1;
            }
            b'%' if let Some(end) = skip_percent_literal(bytes, i) => {
                line += bytes[i..end].iter().filter(|&&c| c == b'\n').count();
                i = end;
            }
            b'#' => {
                while i < len && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    let expr = source[start..i].to_string();
                    return (expr, i + 1, line);
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    (source[start..i].to_string(), i, line)
}

fn read_double_quoted(
    source: &str,
    mut i: usize,
    mut line: usize,
    close: u8,
    open: Option<u8>,
    interp: bool,
) -> (TokKind, usize, usize) {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut out = String::new();
    let mut interps: Vec<(usize, String)> = Vec::new();
    let mut has_interp = false;
    let mut depth = 1usize;

    while i < len {
        let b = bytes[i];
        if b == b'\\' && i + 1 < len {
            if !interp {
                let next = bytes[i + 1];
                if next == close || next == b'\\' || open == Some(next) {
                    out.push(next as char);
                    i += 2;
                    continue;
                }
                out.push('\\');
                i += 1;
                continue;
            }
            let (esc, ni, nl) = read_escape_char(source, i + 1, line);
            out.push_str(&esc);
            i = ni;
            line = nl;
            continue;
        }
        if let Some(op) = open
            && b == op
        {
            depth += 1;
            out.push(b as char);
            i += 1;
            continue;
        }
        if b == close {
            depth -= 1;
            i += 1;
            if depth == 0 {
                break;
            }
            out.push(b as char);
            continue;
        }
        if interp && b == b'#' && i + 1 < len {
            if bytes[i + 1] == b'{' {
                has_interp = true;
                let expr_line = line;
                let (expr, ni, nl) = read_interp_expr(source, i + 2, line);
                interps.push((expr_line, expr));
                i = ni;
                line = nl;
                continue;
            } else if matches!(bytes[i + 1], b'@' | b'$')
                && bytes
                    .get(i + 2)
                    .is_some_and(|c| is_ident_start(*c) || *c == b'@')
            {
                has_interp = true;
                i += 2;
                while i < len && is_ident_cont(bytes[i]) {
                    i += 1;
                }
                continue;
            }
        }
        if b == b'\n' {
            line += 1;
        }
        let ch = source[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    let kind = if has_interp {
        TokKind::InterpStr(interps)
    } else {
        TokKind::Str(out)
    };
    (kind, i, line)
}

/// End offset of a `%r{...}`-style literal at `i`, so quotes and braces
/// inside it don't end an interpolation early.
fn skip_percent_literal(bytes: &[u8], i: usize) -> Option<usize> {
    let mut p = i + 1;
    if bytes.get(p).is_some_and(|c| b"qQwWiIrsx".contains(c)) {
        p += 1;
    }
    let open_b = *bytes.get(p)?;
    if open_b.is_ascii_alphanumeric()
        || open_b.is_ascii_whitespace()
        || (p == i + 1 && paired_delimiter(open_b).0.is_none())
    {
        return None;
    }
    let (open, close) = paired_delimiter(open_b);
    let mut depth = 1usize;
    p += 1;
    while p < bytes.len() {
        match bytes[p] {
            b'\\' => p += 1,
            c if Some(c) == open && open != Some(close) => depth += 1,
            c if c == close => {
                depth -= 1;
                if depth == 0 {
                    return Some(p + 1);
                }
            }
            _ => {}
        }
        p += 1;
    }
    None
}

fn paired_delimiter(b: u8) -> (Option<u8>, u8) {
    match b {
        b'(' => (Some(b'('), b')'),
        b'[' => (Some(b'['), b']'),
        b'{' => (Some(b'{'), b'}'),
        b'<' => (Some(b'<'), b'>'),
        other => (None, other),
    }
}

fn try_read_percent_literal(
    source: &str,
    i: usize,
    line: usize,
) -> Option<(TokKind, usize, usize)> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    if i + 1 >= len {
        return None;
    }
    let next = bytes[i + 1];
    let (lit_type, delim_idx) = if matches!(
        next,
        b'q' | b'Q' | b'w' | b'W' | b'i' | b'I' | b'r' | b'x' | b's'
    ) {
        if i + 2 >= len
            || bytes[i + 2].is_ascii_alphanumeric()
            || bytes[i + 2].is_ascii_whitespace()
        {
            return None;
        }
        (next, i + 2)
    } else if !next.is_ascii_alphanumeric() && !next.is_ascii_whitespace() && next != b'=' {
        (b'Q', i + 1)
    } else {
        return None;
    };

    let (open, close) = paired_delimiter(bytes[delim_idx]);
    let interp = matches!(lit_type, b'Q' | b'W' | b'I' | b'r' | b'x');
    let (raw_kind, mut next_i, next_line) =
        read_double_quoted(source, delim_idx + 1, line, close, open, interp);

    if lit_type == b'r' {
        while next_i < len
            && matches!(
                bytes[next_i],
                b'i' | b'm' | b'x' | b'o' | b'n' | b'e' | b'u' | b's'
            )
        {
            next_i += 1;
        }
    }

    let kind = match lit_type {
        b'q' | b'Q' => raw_kind,
        b's' => match raw_kind {
            TokKind::Str(s) => TokKind::Sym(s),
            _ => TokKind::OtherLit,
        },
        _ => match raw_kind {
            TokKind::InterpStr(segs) => TokKind::InterpStr(segs),
            _ => TokKind::OtherLit,
        },
    };
    Some((kind, next_i, next_line))
}

fn read_regex_literal(source: &str, mut i: usize, mut line: usize) -> (TokKind, usize, usize) {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut in_bracket = false;
    let mut interps = Vec::new();
    while i < len {
        let b = bytes[i];
        if b == b'\\' && i + 1 < len {
            if bytes[i + 1] == b'\n' {
                line += 1;
            }
            i += 2;
            continue;
        }
        if b == b'[' {
            in_bracket = true;
            i += 1;
            continue;
        }
        if b == b']' && in_bracket {
            in_bracket = false;
            i += 1;
            continue;
        }
        if b == b'/' && !in_bracket {
            i += 1;
            while i < len
                && matches!(
                    bytes[i],
                    b'i' | b'm' | b'x' | b'o' | b'n' | b'e' | b'u' | b's'
                )
            {
                i += 1;
            }
            break;
        }
        if b == b'#' && i + 1 < len && bytes[i + 1] == b'{' {
            let expr_line = line;
            let (expr, ni, nl) = read_interp_expr(source, i + 2, line);
            interps.push((expr_line, expr));
            i = ni;
            line = nl;
            continue;
        }
        if b == b'\n' {
            line += 1;
        }
        i += 1;
    }
    let kind = if interps.is_empty() {
        TokKind::OtherLit
    } else {
        TokKind::InterpStr(interps)
    };
    (kind, i, line)
}

/// Returns `Some(((delim, allow_indent, squiggly, interp), after_idx))` if `<<` begins a heredoc.
fn try_parse_heredoc_marker(
    source: &str,
    i: usize,
    prev: Option<&Token>,
    space_before: bool,
) -> Option<((String, bool, bool, bool), usize)> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut p = i + 2;
    if p >= len || bytes[p].is_ascii_whitespace() || bytes[p] == b'=' {
        return None;
    }

    let mut allow_indent = false;
    let mut squiggly = false;
    if bytes[p] == b'-' {
        allow_indent = true;
        p += 1;
    } else if bytes[p] == b'~' {
        allow_indent = true;
        squiggly = true;
        p += 1;
    }

    if p >= len {
        return None;
    }

    // Bare `<<IDENT` without `-` or `~` and without quotes: make sure it's not `a<<b` shift!
    let quoted = matches!(bytes[p], b'\'' | b'"' | b'`');
    if !allow_indent && !quoted {
        if let Some(pt) = prev
            && can_end_value(&pt.kind)
        {
            // Only treat as heredoc after a value token if there was space AND it's a method ident
            if !space_before || !matches!(pt.kind, TokKind::Ident(_) | TokKind::Const(_)) {
                return None;
            }
        }
    }

    let (delim, interp, end_p) = if quoted {
        let q = bytes[p];
        p += 1;
        let start = p;
        while p < len && bytes[p] != q && bytes[p] != b'\n' {
            p += 1;
        }
        if p >= len || bytes[p] != q {
            return None;
        }
        let d = source[start..p].to_string();
        (d, q != b'\'', p + 1)
    } else if is_ident_start(bytes[p]) {
        let start = p;
        while p < len && (bytes[p].is_ascii_alphanumeric() || bytes[p] == b'_') {
            p += 1;
        }
        (source[start..p].to_string(), true, p)
    } else {
        return None;
    };

    if delim.is_empty() {
        return None;
    }
    Some(((delim, allow_indent, squiggly, interp), end_p))
}

fn read_heredoc_body(
    source: &str,
    mut i: usize,
    mut line: usize,
    hd: &PendingHeredoc,
) -> (TokKind, usize, usize) {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let body_start = i;
    let body_start_line = line;
    let mut body_end = i;

    while i < len {
        let line_start = i;
        while i < len && bytes[i] != b'\n' {
            i += 1;
        }
        let line_content = source[line_start..i].trim_end_matches('\r');
        let matched = if hd.allow_indent {
            line_content.trim_start_matches([' ', '\t']) == hd.delim
        } else {
            line_content == hd.delim
        };
        if i < len && bytes[i] == b'\n' {
            i += 1;
            line += 1;
        }
        if matched {
            body_end = line_start;
            break;
        }
        body_end = i;
    }

    let raw = &source[body_start..body_end];
    let dedented = if hd.squiggly {
        dedent_heredoc(raw)
    } else {
        raw.to_string()
    };

    if !hd.interp {
        return (TokKind::Str(dedented), i, line);
    }

    // Parse escapes & `#{...}` interpolations in heredoc body
    let (kind, _, _) = parse_heredoc_interp(&dedented, body_start_line);
    (kind, i, line)
}

fn dedent_heredoc(raw: &str) -> String {
    // Ruby `<<~`: find minimum leading spaces/tabs on non-blank lines (ignoring blank lines).
    let mut min_indent: Option<usize> = None;
    for l in raw.split('\n') {
        let trimmed = l.trim_end_matches('\r');
        if trimmed.trim_matches([' ', '\t']).is_empty() {
            continue;
        }
        let indent = trimmed
            .bytes()
            .take_while(|&b| b == b' ' || b == b'\t')
            .count();
        min_indent = Some(match min_indent {
            Some(m) => m.min(indent),
            None => indent,
        });
    }
    let strip = min_indent.unwrap_or(0);
    if strip == 0 {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let lines: Vec<&str> = raw.split_inclusive('\n').collect();
    for l in lines {
        let avail = l.bytes().take_while(|&b| b == b' ' || b == b'\t').count();
        let cut = avail.min(strip);
        out.push_str(&l[cut..]);
    }
    out
}

fn parse_heredoc_interp(s: &str, start_line: usize) -> (TokKind, usize, usize) {
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut line = start_line;
    let mut out = String::with_capacity(len);
    let mut interps = Vec::new();
    let mut has_interp = false;

    while i < len {
        let b = bytes[i];
        if b == b'\\' && i + 1 < len {
            let (esc, ni, nl) = read_escape_char(s, i + 1, line);
            out.push_str(&esc);
            i = ni;
            line = nl;
            continue;
        }
        if b == b'#' && i + 1 < len {
            if bytes[i + 1] == b'{' {
                has_interp = true;
                let expr_line = line;
                let (expr, ni, nl) = read_interp_expr(s, i + 2, line);
                interps.push((expr_line, expr));
                i = ni;
                line = nl;
                continue;
            } else if matches!(bytes[i + 1], b'@' | b'$')
                && bytes
                    .get(i + 2)
                    .is_some_and(|c| is_ident_start(*c) || *c == b'@')
            {
                has_interp = true;
                i += 2;
                while i < len && is_ident_cont(bytes[i]) {
                    i += 1;
                }
                continue;
            }
        }
        if b == b'\n' {
            line += 1;
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    let kind = if has_interp {
        TokKind::InterpStr(interps)
    } else {
        TokKind::Str(out)
    };
    (kind, i, line)
}

// ---------------------------------------------------------------------------
// AST Call Extractor (mirrors I18nliner::Extractors::RubyExtractor + Canvas)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub enum ArgVal {
    Str(String),
    Sym(String),
    Number,
    Bool(bool),
    Nil,
    Hash(Vec<(ArgVal, ArgVal)>),
    Unsupported,
}

#[derive(Clone, Debug)]
pub struct ExtractedCall {
    pub line: usize,
    pub receiver: Option<String>, // None, Some("I18n"), or Some("__expr__")
    pub method: String,
    pub args: Vec<ArgVal>,
    pub plugin_scope: Option<String>,
}

const TRANSLATE_CALLS: &[&str] = &["t", "translate", "mt", "ot"];
const LABEL_CALLS: &[&str] = &[
    "label",
    "blabel",
    "label_tag",
    "_label_symbol_translation",
    "before_label",
];
const ALL_CALLS: &[&str] = &[
    "t",
    "translate",
    "mt",
    "ot",
    "label",
    "blabel",
    "label_tag",
    "_label_symbol_translation",
    "before_label",
    "label_with_symbol_translation",
];

pub fn is_label_call(method: &str) -> bool {
    LABEL_CALLS.contains(&method)
}

pub fn is_all_call(method: &str) -> bool {
    ALL_CALLS.contains(&method)
}

pub fn quick_pattern_match(source: &str) -> bool {
    // Matches `I18nExtraction::Extensions::RubyExtractor.pattern`
    // Calls: t, translate, mt, ot, label, blabel, label_tag, _label_symbol_translation, before_label
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    while i < len {
        // `\W` boundaries: a word may start with a digit (`9t` is no match).
        if bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' {
            let start = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let w = &source[start..i];
            if TRANSLATE_CALLS.contains(&w) || LABEL_CALLS.contains(&w) {
                return true;
            }
        } else {
            i += 1;
        }
    }
    false
}

#[derive(Clone, Debug)]
enum BlockFrame {
    Def {
        name: String,
        is_singleton: bool,
    },
    LoopHeader,
    /// A `do |params| ... end` block; its params die at `end`.
    Block,
    Other,
}

struct Extractor<'a> {
    tokens: &'a [Token],
    pos: usize,
    blocks: Vec<BlockFrame>,
    lvars: Vec<HashSet<String>>,
    /// One entry per open `{`: whether it opened a block lvar scope.
    braces: Vec<bool>,
    plugin_scope: Option<String>,
    calls: Vec<ExtractedCall>,
}

/// Prism parses a comment-only file to nil, and I18nliner then prints no
/// progress dot for it.
pub fn has_code(source: &str) -> bool {
    tokenize(source, 1)
        .iter()
        .any(|t| !matches!(t.kind, TokKind::Newline | TokKind::Semicolon | TokKind::Eof))
}

pub fn extract_calls(source: &str, start_line: usize) -> Vec<ExtractedCall> {
    let tokens = tokenize(source, start_line);
    let mut ex = Extractor {
        tokens: &tokens,
        pos: 0,
        blocks: Vec::new(),
        lvars: vec![HashSet::new()],
        braces: Vec::new(),
        plugin_scope: None,
        calls: Vec::new(),
    };
    ex.walk(None);
    ex.calls
}

impl<'a> Extractor<'a> {
    fn peek(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().unwrap())
    }

    fn peek_at(&self, offset: usize) -> &Token {
        self.tokens
            .get(self.pos + offset)
            .unwrap_or_else(|| self.tokens.last().unwrap())
    }

    fn current_defn(&self) -> Option<&str> {
        self.blocks.iter().rev().find_map(|b| match b {
            BlockFrame::Def {
                name,
                is_singleton: false,
            } => Some(name.as_str()),
            _ => None,
        })
    }

    fn is_lvar(&self, name: &str) -> bool {
        self.lvars.last().is_some_and(|s| s.contains(name))
    }

    /// Blocks see the enclosing locals; their own params stay inside.
    fn push_block_scope(&mut self) {
        let outer = self.lvars.last().cloned().unwrap_or_default();
        self.lvars.push(outer);
    }

    fn add_lvar(&mut self, name: String) {
        if let Some(top) = self.lvars.last_mut() {
            top.insert(name);
        }
    }

    fn extract_interp(&mut self, segs: &[(usize, String)]) {
        for (seg_line, code) in segs {
            let mut sub_calls = extract_calls(code, *seg_line);
            for c in &mut sub_calls {
                if c.plugin_scope.is_none() {
                    c.plugin_scope = self.plugin_scope.clone();
                }
            }
            self.calls.extend(sub_calls);
        }
    }

    fn walk(&mut self, stop_at: Option<&TokKind>) {
        while self.pos < self.tokens.len() {
            let kind = self.peek().kind.clone();
            if kind == TokKind::Eof {
                break;
            }
            if let Some(stop) = stop_at
                && &kind == stop
            {
                break;
            }
            self.step();
        }
    }

    fn step(&mut self) {
        let tok = self.peek().clone();
        match &tok.kind {
            TokKind::InterpStr(segs) => {
                let segs = segs.clone();
                self.pos += 1;
                self.extract_interp(&segs);
            }
            TokKind::Def => {
                self.parse_def();
            }
            TokKind::Class | TokKind::Module | TokKind::Begin | TokKind::Case => {
                self.pos += 1;
                self.blocks.push(BlockFrame::Other);
                if matches!(tok.kind, TokKind::Class | TokKind::Module) {
                    self.lvars.push(HashSet::new());
                }
            }
            TokKind::While | TokKind::Until | TokKind::For => {
                let is_block = matches!(tok.kind, TokKind::For) || self.is_statement_start();
                self.pos += 1;
                if is_block {
                    self.blocks.push(BlockFrame::LoopHeader);
                }
            }
            TokKind::If | TokKind::Unless => {
                let is_block = self.is_statement_start();
                self.pos += 1;
                if is_block {
                    self.blocks.push(BlockFrame::Other);
                }
            }
            TokKind::Newline | TokKind::Semicolon => {
                self.pos += 1;
                if matches!(self.blocks.last(), Some(BlockFrame::LoopHeader)) {
                    *self.blocks.last_mut().unwrap() = BlockFrame::Other;
                }
            }
            TokKind::Do => {
                self.pos += 1;
                if matches!(self.blocks.last(), Some(BlockFrame::LoopHeader)) {
                    *self.blocks.last_mut().unwrap() = BlockFrame::Other;
                } else {
                    self.blocks.push(BlockFrame::Block);
                    self.push_block_scope();
                }
                self.parse_block_params();
            }
            TokKind::LBrace => {
                self.pos += 1;
                // Could be a block `{ |x| ... }` or a hash `{ ... }`
                let is_block = self.peek().kind == TokKind::Pipe;
                if is_block {
                    self.push_block_scope();
                }
                self.braces.push(is_block);
                self.parse_block_params();
            }
            TokKind::RBrace => {
                self.pos += 1;
                if self.braces.pop() == Some(true) && self.lvars.len() > 1 {
                    self.lvars.pop();
                }
            }
            TokKind::End => {
                self.pos += 1;
                if let Some(frame) = self.blocks.pop()
                    && matches!(frame, BlockFrame::Def { .. } | BlockFrame::Block)
                    && self.lvars.len() > 1
                {
                    self.lvars.pop();
                }
            }
            TokKind::Const(cname) => {
                let cname = cname.clone();
                // Check `Canvas::Plugin.register("name", ...)` or `Plugin.register(...)`
                if cname == "Plugin"
                    && self.peek_at(1).kind == TokKind::Dot
                    && matches!(&self.peek_at(2).kind, TokKind::Ident(m) if m == "register")
                {
                    self.parse_plugin_register();
                    return;
                }
                // Check `I18n.t(...)` / `I18n.translate(...)` / `I18n.mt(...)` / `I18n.ot(...)`
                if cname == "I18n"
                    && self.peek_at(1).kind == TokKind::Dot
                    && let TokKind::Ident(m) = &self.peek_at(2).kind
                    && is_all_call(m)
                {
                    let method = m.clone();
                    let call_line = self.peek_at(2).line;
                    self.pos += 3;
                    self.handle_extractable_call(Some("I18n".to_string()), method, call_line);
                    return;
                }
                self.pos += 1;
            }
            TokKind::Dot => {
                // `expr.label ...` / `expr.blabel ...` / etc.
                if let TokKind::Ident(m) = &self.peek_at(1).kind
                    && is_label_call(m)
                {
                    let method = m.clone();
                    let call_line = self.peek_at(1).line;
                    self.pos += 2;
                    self.handle_extractable_call(Some("__expr__".to_string()), method, call_line);
                    return;
                }
                self.pos += 1;
            }
            TokKind::Ident(name) => {
                let name = name.clone();
                let line = tok.line;

                // Assignment `x = ...` (record lvar!)
                if matches!(&self.peek_at(1).kind, TokKind::Op(op) if op == "=" || op == "||=" || op == "&&=")
                {
                    self.add_lvar(name);
                    self.pos += 2;
                    return;
                }

                // Multi-assignment `a, b = ...`
                if self.peek_at(1).kind == TokKind::Comma && self.looks_like_multi_assign() {
                    self.consume_multi_assign_lvars();
                    return;
                }

                // Bare extractable call (`t`, `translate`, `mt`, `ot`, `label`, `blabel`, `label_tag`, `before_label`, ...)
                if is_all_call(&name) && self.is_bare_call(&name) {
                    self.pos += 1;
                    self.handle_extractable_call(None, name, line);
                    return;
                }

                self.pos += 1;
            }
            _ => {
                self.pos += 1;
            }
        }
    }

    fn is_statement_start(&self) -> bool {
        if self.pos == 0 {
            return true;
        }
        let prev = &self.tokens[self.pos - 1].kind;
        matches!(
            prev,
            TokKind::Newline
                | TokKind::Semicolon
                | TokKind::LParen
                | TokKind::LBracket
                | TokKind::LBrace
                | TokKind::Comma
                | TokKind::FatArrow
                | TokKind::Do
                | TokKind::Then
                | TokKind::Else
                | TokKind::Elsif
                | TokKind::When
                | TokKind::Rescue
                | TokKind::Ensure
                | TokKind::KwKey(_)
                | TokKind::Op(_)
                | TokKind::Plus
        )
    }

    fn is_bare_call(&self, name: &str) -> bool {
        // Not preceded by `.` or `::` or `def`
        if self.pos > 0
            && matches!(
                self.tokens[self.pos - 1].kind,
                TokKind::Dot | TokKind::ColonColon | TokKind::Def
            )
        {
            return false;
        }
        let next = self.peek_at(1);
        // `t(...)` or `t (...)` is ALWAYS a call even if `t` is an lvar!
        if next.kind == TokKind::LParen {
            return true;
        }
        if self.is_lvar(name) {
            return false;
        }
        // Does an argument follow on the same line?
        if next.line != self.peek().line {
            return false;
        }
        match &next.kind {
            TokKind::Str(_)
            | TokKind::InterpStr(_)
            | TokKind::Sym(_)
            | TokKind::KwKey(_)
            | TokKind::LBrace
            | TokKind::LBracket
            | TokKind::Int(_)
            | TokKind::Float(_)
            | TokKind::True
            | TokKind::False
            | TokKind::Nil
            | TokKind::Const(_)
            | TokKind::Ident(_) => true,
            // Wait: `t` followed by `.foo` or `,` or `)` or `]` or `}` or `;` or operator is NOT a translate call with args
            _ => false,
        }
    }

    fn looks_like_multi_assign(&self) -> bool {
        let mut k = self.pos;
        while k < self.tokens.len() {
            match &self.tokens[k].kind {
                TokKind::Ident(_) | TokKind::Comma => k += 1,
                TokKind::Op(op) if op == "=" => return true,
                _ => return false,
            }
        }
        false
    }

    fn consume_multi_assign_lvars(&mut self) {
        while self.pos < self.tokens.len() {
            match self.peek().kind.clone() {
                TokKind::Ident(n) => {
                    self.add_lvar(n);
                    self.pos += 1;
                }
                TokKind::Comma => self.pos += 1,
                TokKind::Op(ref op) if op == "=" => {
                    self.pos += 1;
                    break;
                }
                _ => break,
            }
        }
    }

    fn parse_def(&mut self) {
        self.pos += 1; // skip `def`
        let mut is_singleton = false;
        // Skip optional `self.` or `Const.` or `expr.`
        if self.peek_at(1).kind == TokKind::Dot {
            is_singleton = true;
            self.pos += 2;
        }
        let name = match &self.peek().kind {
            TokKind::Ident(s) | TokKind::Const(s) | TokKind::Op(s) => {
                let s = s.clone();
                self.pos += 1;
                s
            }
            TokKind::Plus => {
                self.pos += 1;
                "+".to_string()
            }
            TokKind::LBracket if self.peek_at(1).kind == TokKind::RBracket => {
                self.pos += 2;
                "[]".to_string()
            }
            _ => String::new(),
        };
        // Optional `=` setter suffix (e.g., `def foo=`)
        if matches!(&self.peek().kind, TokKind::Op(op) if op == "=") && !self.peek().space_before {
            self.pos += 1;
        }

        let mut params = HashSet::new();
        // Parse parameter list (either `(a, b = default)` or bare until newline/semicolon/`=`)
        if self.peek().kind == TokKind::LParen {
            self.pos += 1;
            let mut depth = 1usize;
            // Default values (`a = t(...)`, `b: t(...)`) are code that
            // Prism visits, so extract the calls they contain.
            let mut default: Option<Vec<Token>> = None;
            while self.pos < self.tokens.len() && depth > 0 {
                let tok = self.peek().clone();
                self.pos += 1;
                match &tok.kind {
                    TokKind::LParen => depth += 1,
                    TokKind::RParen => depth -= 1,
                    TokKind::Comma if depth == 1 => {}
                    TokKind::Eof => break,
                    _ => {}
                }
                let ends_param = depth == 0 || (depth == 1 && tok.kind == TokKind::Comma);
                if ends_param {
                    if let Some(code) = default.take() {
                        self.extract_default(code, &name, is_singleton, &params);
                    }
                    continue;
                }
                if let Some(code) = default.as_mut() {
                    code.push(tok);
                    continue;
                }
                match tok.kind {
                    TokKind::Ident(p) if depth == 1 => {
                        params.insert(p);
                    }
                    TokKind::KwKey(p) if depth == 1 => {
                        params.insert(p);
                        default = Some(Vec::new());
                    }
                    TokKind::Op(op) if depth == 1 && op == "=" => default = Some(Vec::new()),
                    TokKind::InterpStr(segs) => self.extract_interp(&segs),
                    _ => {}
                }
            }
        } else {
            // Bare params on same line until Newline, Semicolon, or `=` (endless def)
            while self.pos < self.tokens.len() {
                match self.peek().kind.clone() {
                    TokKind::Newline | TokKind::Semicolon | TokKind::Eof => break,
                    TokKind::Op(ref op) if op == "=" => break,
                    TokKind::Ident(p) => {
                        params.insert(p);
                        self.pos += 1;
                    }
                    TokKind::KwKey(p) => {
                        params.insert(p);
                        self.pos += 1;
                    }
                    _ => self.pos += 1,
                }
            }
        }

        // Endless method `def foo(x) = expr` has NO `end`!
        let is_endless = matches!(&self.peek().kind, TokKind::Op(op) if op == "=");
        if !is_endless {
            self.blocks.push(BlockFrame::Def { name, is_singleton });
            self.lvars.push(params);
        }
    }

    fn extract_default(
        &mut self,
        mut code: Vec<Token>,
        name: &str,
        is_singleton: bool,
        params: &HashSet<String>,
    ) {
        if code.is_empty() {
            return;
        }
        let line = code.last().unwrap().line;
        code.push(Token {
            kind: TokKind::Eof,
            line,
            space_before: false,
        });
        let mut blocks = self.blocks.clone();
        blocks.push(BlockFrame::Def {
            name: name.to_string(),
            is_singleton,
        });
        let mut sub = Extractor {
            tokens: &code,
            pos: 0,
            blocks,
            lvars: vec![params.clone()],
            braces: Vec::new(),
            plugin_scope: self.plugin_scope.clone(),
            calls: Vec::new(),
        };
        sub.walk(None);
        self.calls.extend(sub.calls);
    }

    fn parse_block_params(&mut self) {
        if self.peek().kind != TokKind::Pipe {
            return;
        }
        self.pos += 1;
        while self.pos < self.tokens.len() {
            match self.peek().kind.clone() {
                TokKind::Pipe | TokKind::Newline | TokKind::Eof => {
                    if self.peek().kind == TokKind::Pipe {
                        self.pos += 1;
                    }
                    break;
                }
                TokKind::Ident(p) => {
                    self.add_lvar(p);
                    self.pos += 1;
                }
                _ => self.pos += 1,
            }
        }
    }

    fn parse_plugin_register(&mut self) {
        // Consume `Plugin`, `.`, `register`
        self.pos += 3;
        let has_parens = self.peek().kind == TokKind::LParen && !self.peek().space_before;
        if has_parens {
            self.pos += 1;
        }
        while self.peek().kind == TokKind::Newline {
            self.pos += 1;
        }
        let new_scope = match &self.peek().kind {
            TokKind::Str(s) | TokKind::Sym(s) => Some(format!("plugins.{s}")),
            _ => None,
        };
        let saved = self.plugin_scope.clone();
        if new_scope.is_some() {
            self.plugin_scope = new_scope;
        }

        if has_parens {
            let mut depth = 1usize;
            while self.pos < self.tokens.len() && depth > 0 {
                match self.peek().kind {
                    TokKind::LParen => {
                        depth += 1;
                        self.pos += 1;
                    }
                    TokKind::RParen => {
                        depth -= 1;
                        self.pos += 1;
                    }
                    TokKind::Eof => break,
                    _ => self.step(),
                }
            }
        } else {
            // Unparenthesized register call until unnested newline
            let mut depth = 0usize;
            while self.pos < self.tokens.len() {
                match self.peek().kind {
                    TokKind::LParen | TokKind::LBracket | TokKind::LBrace => {
                        depth += 1;
                        self.step();
                    }
                    TokKind::RParen | TokKind::RBracket | TokKind::RBrace if depth > 0 => {
                        depth -= 1;
                        self.step();
                    }
                    TokKind::Newline | TokKind::Semicolon | TokKind::Eof if depth == 0 => break,
                    _ => self.step(),
                }
            }
        }

        // Also handle trailing `do ... end` block on `Plugin.register`
        if self.peek().kind == TokKind::Do {
            let start_blocks = self.blocks.len();
            self.step(); // pushes `Do`
            while self.pos < self.tokens.len() && self.blocks.len() > start_blocks {
                self.step();
            }
        }

        self.plugin_scope = saved;
    }

    fn handle_extractable_call(&mut self, receiver: Option<String>, method: String, line: usize) {
        let skip = self.current_defn().is_some_and(is_all_call);
        let extractable = !skip
            && (receiver.is_none()
                || receiver.as_deref() == Some("I18n")
                || is_label_call(&method));

        let args = self.parse_call_args();
        if extractable {
            self.calls.push(ExtractedCall {
                line,
                receiver,
                method,
                args,
                plugin_scope: self.plugin_scope.clone(),
            });
        }
    }

    fn parse_call_args(&mut self) -> Vec<ArgVal> {
        let mut args = Vec::new();
        let mut kw_pairs: Vec<(ArgVal, ArgVal)> = Vec::new();

        let has_parens = self.peek().kind == TokKind::LParen && !self.peek().space_before;
        if has_parens {
            self.pos += 1;
            self.skip_newlines();
            if self.peek().kind == TokKind::RParen {
                self.pos += 1;
                return args;
            }
            loop {
                self.skip_newlines();
                if matches!(self.peek().kind, TokKind::RParen | TokKind::Eof) {
                    if self.peek().kind == TokKind::RParen {
                        self.pos += 1;
                    }
                    break;
                }
                self.parse_one_arg(&mut args, &mut kw_pairs, true);
                self.skip_newlines();
                if self.peek().kind == TokKind::Comma {
                    self.pos += 1;
                } else if self.peek().kind == TokKind::RParen {
                    self.pos += 1;
                    break;
                } else {
                    // Recover gracefully
                    self.skip_until_arg_sep(true);
                    if self.peek().kind == TokKind::Comma {
                        self.pos += 1;
                    } else {
                        if self.peek().kind == TokKind::RParen {
                            self.pos += 1;
                        }
                        break;
                    }
                }
            }
        } else {
            // Unparenthesized call arguments
            loop {
                if self.at_unparen_arg_end() {
                    break;
                }
                self.parse_one_arg(&mut args, &mut kw_pairs, false);
                if self.peek().kind == TokKind::Comma {
                    self.pos += 1;
                    self.skip_newlines();
                } else {
                    break;
                }
            }
        }

        if !kw_pairs.is_empty() {
            args.push(ArgVal::Hash(kw_pairs));
        }
        args
    }

    fn skip_newlines(&mut self) {
        while self.peek().kind == TokKind::Newline {
            self.pos += 1;
        }
    }

    fn at_unparen_arg_end(&self) -> bool {
        matches!(
            self.peek().kind,
            TokKind::Newline
                | TokKind::Semicolon
                | TokKind::RParen
                | TokKind::RBracket
                | TokKind::RBrace
                | TokKind::Do
                | TokKind::End
                | TokKind::If
                | TokKind::Unless
                | TokKind::While
                | TokKind::Until
                | TokKind::Then
                | TokKind::Else
                | TokKind::Elsif
                | TokKind::When
                | TokKind::Rescue
                | TokKind::Ensure
                | TokKind::Eof
        )
    }

    fn parse_one_arg(
        &mut self,
        args: &mut Vec<ArgVal>,
        kw_pairs: &mut Vec<(ArgVal, ArgVal)>,
        in_parens: bool,
    ) {
        // Keyword argument `foo: val` or shorthand `foo:` (value omitted)
        if let TokKind::KwKey(k) = self.peek().kind.clone() {
            self.pos += 1;
            let val = if matches!(
                self.peek().kind,
                TokKind::Comma
                    | TokKind::RParen
                    | TokKind::RBrace
                    | TokKind::Newline
                    | TokKind::Semicolon
                    | TokKind::Eof
            ) {
                ArgVal::Unsupported
            } else {
                self.skip_newlines();
                self.parse_expr(in_parens)
            };
            kw_pairs.push((ArgVal::Sym(k), val));
            return;
        }

        // Double-splat `**opts` in keyword position
        if matches!(&self.peek().kind, TokKind::Op(op) if op == "**") {
            self.pos += 1;
            let _ = self.parse_expr(in_parens);
            kw_pairs.push((ArgVal::Unsupported, ArgVal::Unsupported));
            return;
        }

        let val = self.parse_expr(in_parens);
        // Check if followed by `=>` (bare hash rocket argument `k => v`)
        if self.peek().kind == TokKind::FatArrow {
            self.pos += 1;
            self.skip_newlines();
            let rhs = self.parse_expr(in_parens);
            kw_pairs.push((val, rhs));
        } else {
            if !kw_pairs.is_empty() {
                args.push(ArgVal::Hash(std::mem::take(kw_pairs)));
            }
            args.push(val);
        }
    }

    fn parse_expr(&mut self, in_parens: bool) -> ArgVal {
        let mut val = self.parse_primary(in_parens);

        // Handle adjacent string literals (`"a" "b"`) and string `+` concatenation (`"a" + "b"`)
        loop {
            // Adjacent string literal
            if let ArgVal::Str(ref mut acc) = val
                && let TokKind::Str(next_s) = &self.peek().kind
            {
                acc.push_str(next_s);
                self.pos += 1;
                continue;
            }
            // Binary `+` concatenation (`str + str` -> Str, else Unsupported while still walking RHS)
            if self.peek().kind == TokKind::Plus {
                // Only continue across `+` if we aren't at a statement boundary
                self.pos += 1;
                self.skip_newlines();
                let rhs = self.parse_primary(in_parens);
                match (&mut val, rhs) {
                    (ArgVal::Str(acc), ArgVal::Str(rs)) => acc.push_str(&rs),
                    _ => val = ArgVal::Unsupported,
                }
                continue;
            }
            break;
        }

        // If the expression continues with operators, method calls `.foo`, indexing `[...]`,
        // ternary `? :`, etc., consume the rest of the expression (walking for nested `t(...)` calls!)
        // and downgrade `val` to `ArgVal::Unsupported`!
        if !self.at_expr_end(in_parens) {
            val = ArgVal::Unsupported;
            self.consume_rest_of_expr(in_parens);
        }

        val
    }

    fn at_expr_end(&self, in_parens: bool) -> bool {
        match self.peek().kind {
            TokKind::Comma | TokKind::FatArrow | TokKind::Eof | TokKind::Semicolon => true,
            TokKind::RParen | TokKind::RBracket | TokKind::RBrace => true,
            TokKind::Newline if in_parens => {
                // In parens, newline ends expr unless next non-nl token is `.` or `+`
                let mut k = self.pos + 1;
                while matches!(self.tokens.get(k).map(|t| &t.kind), Some(TokKind::Newline)) {
                    k += 1;
                }
                !matches!(
                    self.tokens.get(k).map(|t| &t.kind),
                    Some(TokKind::Dot | TokKind::Plus)
                )
            }
            TokKind::Newline => true,
            TokKind::Do
            | TokKind::End
            | TokKind::If
            | TokKind::Unless
            | TokKind::While
            | TokKind::Until
            | TokKind::Then
            | TokKind::Else
            | TokKind::Elsif
            | TokKind::When
            | TokKind::Rescue
            | TokKind::Ensure
                if !in_parens =>
            {
                true
            }
            _ => false,
        }
    }

    fn parse_primary(&mut self, in_parens: bool) -> ArgVal {
        let tok = self.peek().clone();
        match tok.kind {
            TokKind::Str(s) => {
                self.pos += 1;
                ArgVal::Str(s)
            }
            TokKind::Sym(s) => {
                self.pos += 1;
                ArgVal::Sym(s)
            }
            TokKind::Int(_) | TokKind::Float(_) => {
                self.pos += 1;
                ArgVal::Number
            }
            TokKind::True => {
                self.pos += 1;
                ArgVal::Bool(true)
            }
            TokKind::False => {
                self.pos += 1;
                ArgVal::Bool(false)
            }
            TokKind::Nil => {
                self.pos += 1;
                ArgVal::Nil
            }
            TokKind::LBrace => self.parse_hash_literal(),
            TokKind::LParen => {
                // Parenthesized expression (could contain nested `t(...)` or a single literal)
                self.pos += 1;
                self.skip_newlines();
                let mut depth = 1usize;
                // Fast check: simple `("str")` or `("a" + "b")`
                let save = self.pos;
                let inner = self.parse_expr(true);
                self.skip_newlines();
                if self.peek().kind == TokKind::RParen {
                    self.pos += 1;
                    return inner;
                }
                // Complex parenthesized expression: rewind? No, we already parsed part,
                // just consume until matching `)` walking for nested calls!
                let _ = save;
                while self.pos < self.tokens.len() && depth > 0 {
                    match self.peek().kind {
                        TokKind::LParen => {
                            depth += 1;
                            self.pos += 1;
                        }
                        TokKind::RParen => {
                            depth -= 1;
                            self.pos += 1;
                        }
                        TokKind::Eof => break,
                        _ => self.step(),
                    }
                }
                ArgVal::Unsupported
            }
            TokKind::LBracket => {
                // Array literal: I18nliner treats `:array` as UnsupportedExpression (after walking elements)
                self.pos += 1;
                let mut depth = 1usize;
                while self.pos < self.tokens.len() && depth > 0 {
                    match self.peek().kind {
                        TokKind::LBracket => {
                            depth += 1;
                            self.pos += 1;
                        }
                        TokKind::RBracket => {
                            depth -= 1;
                            self.pos += 1;
                        }
                        TokKind::Eof => break,
                        _ => self.step(),
                    }
                }
                ArgVal::Unsupported
            }
            TokKind::InterpStr(segs) => {
                self.pos += 1;
                self.extract_interp(&segs);
                ArgVal::Unsupported
            }
            _ => {
                // Walk one step (which handles nested `t(...)`, `I18n.t(...)`, `-> { t ... }`, etc.)
                let _ = in_parens;
                self.step();
                ArgVal::Unsupported
            }
        }
    }

    fn parse_hash_literal(&mut self) -> ArgVal {
        self.pos += 1; // skip `{`
        let mut pairs = Vec::new();
        loop {
            self.skip_newlines();
            match self.peek().kind {
                TokKind::RBrace => {
                    self.pos += 1;
                    break;
                }
                TokKind::Eof => break,
                _ => {}
            }
            if let TokKind::KwKey(k) = self.peek().kind.clone() {
                self.pos += 1;
                let v = if matches!(
                    self.peek().kind,
                    TokKind::Comma | TokKind::RBrace | TokKind::Newline | TokKind::Eof
                ) {
                    ArgVal::Unsupported
                } else {
                    self.skip_newlines();
                    self.parse_expr(true)
                };
                pairs.push((ArgVal::Sym(k), v));
            } else if matches!(&self.peek().kind, TokKind::Op(op) if op == "**") {
                self.pos += 1;
                let _ = self.parse_expr(true);
                pairs.push((ArgVal::Unsupported, ArgVal::Unsupported));
            } else {
                let k = self.parse_expr(true);
                self.skip_newlines();
                if self.peek().kind == TokKind::FatArrow {
                    self.pos += 1;
                    self.skip_newlines();
                    let v = self.parse_expr(true);
                    pairs.push((k, v));
                } else {
                    // Not a hash (e.g. a Ruby block `{ ... }`?): walk until `}`
                    while !matches!(self.peek().kind, TokKind::RBrace | TokKind::Eof) {
                        self.step();
                    }
                    if self.peek().kind == TokKind::RBrace {
                        self.pos += 1;
                    }
                    return ArgVal::Unsupported;
                }
            }
            self.skip_newlines();
            if self.peek().kind == TokKind::Comma {
                self.pos += 1;
            }
        }
        ArgVal::Hash(pairs)
    }

    fn consume_rest_of_expr(&mut self, in_parens: bool) {
        let mut paren_depth = 0usize;
        let mut bracket_depth = 0usize;
        let mut brace_depth = 0usize;
        let base_blocks = self.blocks.len();

        while self.pos < self.tokens.len() {
            let at_top = paren_depth == 0
                && bracket_depth == 0
                && brace_depth == 0
                && self.blocks.len() == base_blocks;
            if at_top && self.at_expr_end(in_parens) {
                break;
            }
            match self.peek().kind {
                TokKind::Eof => break,
                TokKind::LParen => {
                    paren_depth += 1;
                    self.pos += 1;
                }
                TokKind::RParen => {
                    if paren_depth == 0 {
                        break;
                    }
                    paren_depth -= 1;
                    self.pos += 1;
                }
                TokKind::LBracket => {
                    bracket_depth += 1;
                    self.pos += 1;
                }
                TokKind::RBracket => {
                    if bracket_depth == 0 {
                        break;
                    }
                    bracket_depth -= 1;
                    self.pos += 1;
                }
                TokKind::LBrace => {
                    brace_depth += 1;
                    self.step();
                }
                TokKind::RBrace => {
                    if brace_depth == 0 {
                        break;
                    }
                    brace_depth -= 1;
                    self.pos += 1;
                }
                _ => self.step(),
            }
        }
    }

    fn skip_until_arg_sep(&mut self, in_parens: bool) {
        self.consume_rest_of_expr(in_parens);
    }
}
