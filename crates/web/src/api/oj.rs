//! `JSON.parse` as Oj 3.17's mimic of the json gem runs it (the parser
//! `ActiveSupport::JSON.decode` reaches): `oj_parse2` and its readers in
//! `ext/oj/parse.c`, compat callbacks, `allow_invalid`, no depth limit.
//! Errors carry Oj's words, key path, line and column, and the source.

use serde_json::{Map, Number, Value};

/// A parse that succeeded, with what serde_json can't hold.
pub(crate) struct Parsed {
    pub value: Value,
    /// A string (or key) whose bytes aren't UTF-8; Rails'
    /// `check_param_encoding` raises on it.
    pub invalid_utf8: bool,
    /// A number Ruby holds as a Bignum, `Infinity` or `NaN`.
    pub unrepresentable: bool,
    /// Nested to within [`STACK_MARGIN`] of where Rails' parameter
    /// recursions overflow Ruby's stack. Past that Rails answers from
    /// whichever handler the overflow lands in (a failsafe 500, with an
    /// `ErrorReport` in a narrow band), so the request is Rails' to answer.
    pub too_deep: bool,
}

/// The exception `JSON.parse` raises: its class and message.
pub(crate) struct ParseError {
    pub class: &'static str,
    pub message: String,
}

impl ParseError {
    fn json(message: String) -> ParseError {
        ParseError { class: "JSON::ParserError", message }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Next {
    ArrayNew,
    ArrayElement,
    ArrayComma,
    HashNew,
    HashKey,
    HashColon,
    HashValue,
    HashComma,
}

impl Next {
    fn describe(self) -> &'static str {
        match self {
            Next::ArrayNew => "array element or close",
            Next::ArrayElement => "array element",
            Next::ArrayComma | Next::HashComma => "comma",
            Next::HashNew => "hash pair or close",
            Next::HashKey => "hash key",
            Next::HashColon => "colon",
            Next::HashValue => "hash value",
        }
    }
}

/// Past this many open containers the parse stops as `too_deep`: Rails'
/// recursions overflow long before (an array level is the cheapest).
const MAX_DEPTH: usize = 1100;

enum Container {
    Array(Vec<Value>),
    Hash(Map<String, Value>),
}

struct Frame {
    val: Container,
    next: Next,
    /// `parent->key`: the last key read, kept past its value unless it was
    /// unescaped into its own buffer.
    key: Option<Vec<u8>>,
    /// `klen`, which outlives a freed key.
    klen: usize,
    key_owned: bool,
    /// Rails' stack cost of the deepest path below, for `too_deep`.
    cost: u32,
}

impl Frame {
    fn new(val: Container, next: Next) -> Frame {
        Frame { val, next, key: None, klen: 0, key_owned: false, cost: 0 }
    }
    fn array_len(&self) -> Option<usize> {
        match &self.val {
            Container::Array(v) => Some(v.len()),
            Container::Hash(_) => None,
        }
    }
}

/// A finished value and its stack cost.
struct Item {
    value: Value,
    cost: u32,
}

// Ruby stack that Rails' middleware spends walking params before it raises
// `SystemStackError`, fitted to 15 shapes probed on three routes of slot
// 13's Rails (they agree): an array is 36 plus its deepest element, a hash
// 50 plus its deepest value, a scalar 36. The params root (a top-level
// object, or the `_json` wrapper around anything else) is free.
const ARRAY_COST: u32 = 36;
const HASH_COST: u32 = 50;
const SCALAR_COST: u32 = 36;
const STACK_BUDGET: u32 = 37_040;
/// Two hash levels of slack for the fit.
const STACK_MARGIN: u32 = 100;

struct Parser<'a> {
    json: &'a [u8],
    cur: usize,
    stack: Vec<Frame>,
    result: Option<Item>,
    err: Option<String>,
    invalid_utf8: bool,
    unrepresentable: bool,
}

/// Why [`Parser::parse2`] stopped early.
enum Stop {
    /// An exception a reader raises (`rb_raise`), without Oj's location
    /// and source suffix.
    Raised(&'static str, String),
    /// Nested past [`MAX_DEPTH`].
    TooDeep,
}

pub(crate) fn parse(json: &[u8]) -> Result<Parsed, ParseError> {
    if json.is_empty() {
        return Err(ParseError::json("An empty string is not a valid JSON string.".into()));
    }
    let mut p = Parser { json, cur: 0, stack: Vec::new(), result: None, err: None, invalid_utf8: false, unrepresentable: false };
    let raised = match p.parse2() {
        Err(Stop::TooDeep) => {
            return Ok(Parsed { value: Value::Null, invalid_utf8: false, unrepresentable: false, too_deep: true });
        }
        Err(Stop::Raised(class, message)) => Some((class, message)),
        Ok(()) => None,
    };
    if p.result.is_none() {
        p.set_error(1239, "Empty input".into());
    }
    // a reader's `rb_raise` escapes unless "Empty input" was set
    if let (Some((class, message)), None) = (raised, &p.err) {
        return Err(ParseError { class, message });
    }
    // Oj's "not terminated" errors can't happen here: input ends at a NUL,
    // and a NUL before the first document closes is "unexpected character".
    if let Some(msg) = p.err {
        // `err.msg` keeps 126 bytes; the source follows up to its first NUL
        let mut bytes = msg.into_bytes();
        bytes.truncate(126);
        let src = json.split(|&b| b == 0).next().unwrap_or_default();
        bytes.extend_from_slice(b" in '");
        bytes.extend_from_slice(src);
        return Err(ParseError::json(String::from_utf8_lossy(&bytes).into_owned()));
    }
    let item = p.result.expect("a value without an error");
    let root_cost = match &item.value {
        Value::Object(_) => item.cost - HASH_COST,
        // `{ _json: data }`
        _ => item.cost,
    };
    Ok(Parsed {
        value: item.value,
        invalid_utf8: p.invalid_utf8,
        unrepresentable: p.unrepresentable,
        too_deep: root_cost > STACK_BUDGET - STACK_MARGIN,
    })
}

impl Parser<'_> {
    /// The byte at `i`, NUL past the end (Ruby strings are NUL-terminated).
    fn at(&self, i: usize) -> u8 {
        self.json.get(i).copied().unwrap_or(0)
    }

    /// `oj_set_error_at`: the message, the key path, then the line and
    /// column of `cur - 1`.
    fn set_error(&mut self, line: u32, what: String) {
        // msg[256]: the path stops before `end`, 254 bytes in
        const END: usize = 254;
        let mut msg = what.into_bytes();
        if msg.len() > END {
            msg.truncate(END - 2);
        }
        if msg.len() + 3 < END {
            msg.extend_from_slice(b" (after ");
            let start = msg.len();
            for f in &self.stack {
                if END <= msg.len() + 1 + f.klen {
                    break;
                }
                if let Some(key) = &f.key {
                    if start < msg.len() {
                        msg.push(b'.');
                    }
                    msg.extend_from_slice(key);
                } else if let Some(len) = f.array_len() {
                    if END <= msg.len() + 12 {
                        break;
                    }
                    msg.extend_from_slice(format!("[{len}]").as_bytes());
                }
            }
            msg.push(b')');
        }
        let (mut n, mut col) = (1, 1);
        let mut c = self.cur as isize - 1;
        while 0 < c && self.at(c as usize) != b'\n' {
            col += 1;
            c -= 1;
        }
        while 0 < c {
            if self.at(c as usize) == b'\n' {
                n += 1;
            }
            c -= 1;
        }
        let mut out = msg;
        out.extend_from_slice(format!(" at line {n}, column {col} [parse.c:{line}]").as_bytes());
        self.err = Some(lossy(out));
    }

    fn err_at(&mut self, line: u32, what: &str) {
        self.set_error(line, what.to_string());
    }

    fn parse2(&mut self) -> Result<(), Stop> {
        let mut first = true;
        loop {
            self.next_non_white();
            if first {
                if self.at(self.cur) == 0 {
                    self.err_at(863, "unexpected character");
                }
            } else if self.at(self.cur) != 0 {
                self.err_at(870, "unexpected characters after the JSON document");
            }
            let c = self.at(self.cur);
            self.cur += 1;
            match c {
                b'{' => self.push(Container::Hash(Map::new()), Next::HashNew)?,
                b'}' => self.hash_end(),
                b':' => self.colon(),
                b'[' => self.push(Container::Array(Vec::new()), Next::ArrayNew)?,
                b']' => self.array_end(),
                b',' => self.comma(),
                b'"' => self.read_str(),
                b'+' => {
                    self.err_at(885, "unexpected character");
                    return Ok(());
                }
                b'-' | b'0'..=b'9' => {
                    self.cur -= 1;
                    self.read_num()?;
                }
                b'I' | b'N' => self.err_at(911, "unexpected character"),
                b't' => self.read_word(b"rue", Value::Bool(true), 118, "expected true"),
                b'f' => self.read_word(b"alse", Value::Bool(false), 126, "expected false"),
                b'n' => {
                    if self.at(self.cur) == b'u' {
                        self.read_word(b"ull", Value::Null, 110, "expected null");
                    } else {
                        self.cur -= 1;
                        self.read_num()?;
                    }
                }
                b'/' => {
                    self.skip_comment();
                    if first {
                        continue;
                    }
                }
                0 => {
                    self.cur -= 1;
                    return Ok(());
                }
                _ => {
                    self.err_at(931, "unexpected character");
                    return Ok(());
                }
            }
            if self.err.is_some() {
                return Ok(());
            }
            if self.stack.is_empty() {
                first = false;
            }
        }
    }

    fn next_non_white(&mut self) {
        while matches!(self.at(self.cur), b' ' | b'\t' | 0x0c | b'\n' | b'\r') {
            self.cur += 1;
        }
    }

    fn skip_comment(&mut self) {
        match self.at(self.cur) {
            b'*' => {
                self.cur += 1;
                while self.cur < self.json.len() {
                    if self.at(self.cur) == b'*' && self.at(self.cur + 1) == b'/' {
                        self.cur += 2;
                        return;
                    }
                    self.cur += 1;
                }
                // Oj's loop ends at `end` without its error
            }
            b'/' => {
                while !matches!(self.at(self.cur), b'\n' | b'\r' | 0x0c | 0) {
                    self.cur += 1;
                }
            }
            _ => self.err_at(64, "invalid comment format"),
        }
    }

    fn read_word(&mut self, rest: &[u8], v: Value, line: u32, what: &str) {
        // `'r' == *pi->cur++ && ...` stops advancing at the first mismatch
        for &want in rest {
            let got = self.at(self.cur);
            self.cur += 1;
            if got != want {
                self.err_at(line, what);
                return;
            }
        }
        self.add_value(Item { value: v, cost: SCALAR_COST });
    }

    fn push(&mut self, val: Container, next: Next) -> Result<(), Stop> {
        if self.stack.len() >= MAX_DEPTH {
            return Err(Stop::TooDeep);
        }
        if self.result.is_none() {
            // `stack.head->val` now holds a value: no "Empty input"
            self.result = Some(Item { value: Value::Null, cost: 0 });
        }
        self.stack.push(Frame::new(val, next));
        Ok(())
    }

    /// `add_value`: a finished value into its parent, or the result.
    fn add_value(&mut self, item: Item) {
        self.add_value_at(item, 98);
    }

    /// `add_value`, or `read_num`'s copy of it, which errors at `line`.
    fn add_value_at(&mut self, item: Item, line: u32) {
        let Some(parent) = self.stack.last_mut() else {
            self.result = Some(item);
            return;
        };
        match parent.next {
            Next::ArrayNew | Next::ArrayElement => {
                parent.cost = parent.cost.max(item.cost);
                if let Container::Array(v) = &mut parent.val {
                    v.push(item.value);
                }
                parent.next = Next::ArrayComma;
            }
            Next::HashValue => {
                parent.cost = parent.cost.max(item.cost);
                if let Container::Hash(m) = &mut parent.val {
                    let key = parent.key.as_deref().unwrap_or_default();
                    let key = match std::str::from_utf8(key) {
                        Ok(k) => k.to_string(),
                        Err(_) => {
                            self.invalid_utf8 = true;
                            String::from_utf8_lossy(key).into_owned()
                        }
                    };
                    m.insert(key, item.value);
                }
                if parent.key_owned {
                    parent.key = None;
                    parent.key_owned = false;
                }
                parent.next = Next::HashComma;
            }
            next => {
                let what = format!("expected {}", next.describe());
                self.set_error(line, what);
            }
        }
    }

    fn array_end(&mut self) {
        let Some(frame) = self.stack.pop() else {
            self.err_at(780, "unexpected array close");
            return;
        };
        if !matches!(frame.next, Next::ArrayComma | Next::ArrayNew) {
            let what = format!("expected {}, not an array close", frame.next.describe());
            self.set_error(785, what);
            return;
        }
        let Container::Array(v) = frame.val else { unreachable!("array state on a hash") };
        let value = Value::Array(v);
        self.add_value(Item { value, cost: ARRAY_COST.saturating_add(frame.cost) });
    }

    fn hash_end(&mut self) {
        let Some(frame) = self.stack.last() else {
            self.err_at(805, "unexpected hash close");
            return;
        };
        if !matches!(frame.next, Next::HashComma | Next::HashNew) {
            let what = format!("expected {}, not a hash close", frame.next.describe());
            self.set_error(810, what);
            return;
        }
        let frame = self.stack.pop().expect("peeked");
        let Container::Hash(m) = frame.val else { unreachable!("hash state on an array") };
        let value = Value::Object(m);
        self.add_value(Item { value, cost: HASH_COST.saturating_add(frame.cost) });
    }

    fn comma(&mut self) {
        match self.stack.last_mut() {
            Some(f) if f.next == Next::ArrayComma => f.next = Next::ArrayElement,
            Some(f) if f.next == Next::HashComma => f.next = Next::HashKey,
            Some(_) => self.err_at(830, "unexpected comma"),
            None => self.err_at(824, "unexpected comma"),
        }
    }

    fn colon(&mut self) {
        match self.stack.last_mut() {
            Some(f) if f.next == Next::HashColon => f.next = Next::HashValue,
            _ => self.err_at(840, "unexpected colon"),
        }
    }

    /// `scan_func`: the next `\0`, `\\` or `"` before `end`.
    fn scan(&self, from: usize) -> usize {
        let mut i = from;
        while i < self.json.len() && !matches!(self.json[i], 0 | b'\\' | b'"') {
            i += 1;
        }
        i
    }

    fn read_str(&mut self) {
        let start = self.cur;
        self.cur = self.scan(self.cur);
        if self.json.len() <= self.cur {
            self.err_at(534, "quoted string not terminated");
            return;
        }
        match self.at(self.cur) {
            0 => {
                self.err_at(538, "NULL byte in string");
                return;
            }
            b'\\' => return self.read_escaped_str(start),
            _ => {}
        }
        let bytes = self.json[start..self.cur].to_vec();
        if self.string_value(bytes, false, 583) {
            self.cur += 1;
        }
    }

    /// The string's place in its parent: a key, a value or the result.
    /// False after an error.
    fn string_value(&mut self, bytes: Vec<u8>, owned: bool, err_line: u32) -> bool {
        let Some(parent) = self.stack.last_mut() else {
            let value = self.text(bytes);
            self.result = Some(Item { value, cost: SCALAR_COST });
            return true;
        };
        match parent.next {
            Next::HashNew | Next::HashKey => {
                parent.klen = bytes.len();
                parent.key = Some(bytes);
                parent.key_owned = owned;
                parent.next = Next::HashColon;
                true
            }
            Next::ArrayNew | Next::ArrayElement | Next::HashValue => {
                let value = self.text(bytes);
                self.add_value(Item { value, cost: SCALAR_COST });
                true
            }
            next => {
                let what = format!("expected {}, not a string", next.describe());
                self.set_error(err_line, what);
                false
            }
        }
    }

    fn text(&mut self, bytes: Vec<u8>) -> Value {
        match String::from_utf8(bytes) {
            Ok(s) => Value::String(s),
            Err(e) => {
                self.invalid_utf8 = true;
                Value::String(String::from_utf8_lossy(e.as_bytes()).into_owned())
            }
        }
    }

    /// Entered at the first `\\`; `cur` stays there except where Oj moves it.
    fn read_escaped_str(&mut self, start: usize) {
        let mut buf = self.json[start..self.cur].to_vec();
        let mut s = self.cur;
        while self.at(s) != b'"' {
            let scanned = self.scan(s);
            if scanned >= self.json.len() || self.at(scanned) == 0 {
                self.err_at(408, "quoted string not terminated");
                return;
            }
            buf.extend_from_slice(&self.json[s..scanned]);
            s = scanned;
            if self.at(s) == b'\\' {
                s += 1;
                match self.at(s) {
                    b'n' => buf.push(b'\n'),
                    b'r' => buf.push(b'\r'),
                    b't' => buf.push(b'\t'),
                    b'f' => buf.push(0x0c),
                    b'b' => buf.push(0x08),
                    b'"' => buf.push(b'"'),
                    b'/' => buf.push(b'/'),
                    b'\\' => buf.push(b'\\'),
                    b'u' => {
                        s += 1;
                        let Some(mut code) = self.read_hex(s) else { return };
                        s += 3;
                        if (0xD800..=0xDFFF).contains(&code) {
                            let c1 = (code.wrapping_sub(0xD800)) & 0x3FF;
                            s += 1;
                            if self.at(s) != b'\\' || self.at(s + 1) != b'u' {
                                // allow_invalid
                                s -= 1;
                                unicode_to_chars(&mut buf, code);
                                s += 1;
                                continue;
                            }
                            s += 2;
                            let Some(c2) = self.read_hex(s) else { return };
                            s += 3;
                            let c2 = c2.wrapping_sub(0xDC00) & 0x3FF;
                            code = ((c1 << 10) | c2) + 0x10000;
                        }
                        unicode_to_chars(&mut buf, code);
                    }
                    // compat mode keeps an unknown escape's character
                    other => buf.push(other),
                }
                s += 1;
            }
        }
        if self.string_value(buf, true, 518) {
            self.cur = s + 1;
        }
    }

    fn read_hex(&mut self, h: usize) -> Option<u32> {
        let mut b = 0u32;
        for i in 0..4 {
            let c = self.at(h + i);
            b <<= 4;
            b += match c {
                b'0'..=b'9' => (c - b'0') as u32,
                b'A'..=b'F' => (c - b'A' + 10) as u32,
                b'a'..=b'f' => (c - b'a' + 10) as u32,
                _ => {
                    self.err_at(143, "invalid hex character");
                    return None;
                }
            };
        }
        Some(b)
    }

    /// `read_num` in compat mode, then `oj_num_as_value`.
    fn read_num(&mut self) -> Result<(), Stop> {
        let str_start = self.cur;
        let mut neg = false;
        let (mut nan, mut i_nonzero, mut big, mut has_exp, mut decimal) = (false, false, false, false, false);
        if self.at(self.cur) == b'-' {
            self.cur += 1;
            neg = true;
        }
        match self.at(self.cur) {
            b'I' => {
                // allow_nan is off
                self.err_at(630, "not a number or other value");
                return Ok(());
            }
            b'N' | b'n' => {
                if self.at(self.cur + 1) != b'a' || !matches!(self.at(self.cur + 2), b'N' | b'n') {
                    self.err_at(637, "not a number or other value");
                    return Ok(());
                }
                self.cur += 3;
                nan = true;
            }
            _ => {
                let mut dec_cnt = 0;
                let mut zero1 = false;
                while self.at(self.cur) == b'0' {
                    zero1 = true;
                    self.cur += 1;
                }
                while self.at(self.cur).is_ascii_digit() {
                    if i_nonzero {
                        dec_cnt += 1;
                    }
                    if self.at(self.cur) != b'0' {
                        i_nonzero = true;
                    }
                    self.cur += 1;
                }
                if i_nonzero && zero1 {
                    self.err_at(660, "not a number");
                    return Ok(());
                }
                // `INT64_MAX <= ni.i` is checked with the text below
                if dec_cnt > 15 {
                    big = true;
                }
                if self.at(self.cur) == b'.' {
                    self.cur += 1;
                    decimal = true;
                    let pos = self.cur - str_start;
                    if pos == 1 || (pos == 2 && neg) || !self.at(self.cur).is_ascii_digit() {
                        self.err_at(if pos == 1 || (pos == 2 && neg) { 675 } else { 679 }, "not a number");
                        return Ok(());
                    }
                    while self.at(self.cur).is_ascii_digit() {
                        self.cur += 1;
                    }
                }
                if matches!(self.at(self.cur), b'e' | b'E') {
                    has_exp = true;
                    self.cur += 1;
                    if matches!(self.at(self.cur), b'-' | b'+') {
                        self.cur += 1;
                    }
                    let mut exp: u64 = 0;
                    while self.at(self.cur).is_ascii_digit() {
                        exp = (exp * 10 + (self.at(self.cur) - b'0') as u64).min(u64::MAX / 20);
                        if exp >= 100_000 {
                            big = true;
                        }
                        self.cur += 1;
                    }
                }
            }
        }
        let text = std::str::from_utf8(&self.json[str_start..self.cur]).expect("ASCII number");
        let value = if nan {
            self.unrepresentable = true;
            Value::Null
        } else if !decimal && !has_exp {
            // a fixnum: leading zeros are gone, `-` alone is 0
            let digits = text.trim_start_matches('-').trim_start_matches('0');
            let signed = if neg && !digits.is_empty() { format!("-{digits}") } else { digits.to_string() };
            if digits.is_empty() {
                Value::Number(0.into())
            } else if let Ok(i) = signed.parse::<i64>() {
                Value::Number(i.into())
            } else if let Ok(u) = signed.parse::<u64>() {
                Value::Number(u.into())
            } else {
                self.unrepresentable = true;
                Value::Null
            }
        } else {
            // `strtod` (or BigDecimal#to_f) must take the whole text
            let raised = if big {
                Stop::Raised("Oj::ParseError", "Invalid value for BigDecimal()".into())
            } else {
                Stop::Raised("JSON::ParserError", "Invalid float".into())
            };
            let Some(d) = strtod_whole(text) else { return Err(raised) };
            match Number::from_f64(d) {
                Some(n) => Value::Number(n),
                None => {
                    self.unrepresentable = true;
                    Value::Null
                }
            }
        };
        self.add_value_at(Item { value, cost: SCALAR_COST }, 762);
        Ok(())
    }
}

/// `strtod` (or `BigDecimal(text).to_f`) over the number's text, if it
/// reads every byte.
fn strtod_whole(text: &str) -> Option<f64> {
    // Rust's parser takes exactly the JSON number grammar `strtod` would
    // read in full here, plus forms (`1.`, `.5`, `inf`) Oj never passes
    text.parse::<f64>().ok().filter(|_| !text.ends_with(['e', 'E', '+', '-']))
}

/// `unicode_to_chars`: Oj's UTF-8 encoder, surrogates included.
fn unicode_to_chars(buf: &mut Vec<u8>, code: u32) {
    if code <= 0x7F {
        buf.push(code as u8);
    } else if code <= 0x7FF {
        buf.extend([0xC0 | (code >> 6) as u8, 0x80 | (code & 0x3F) as u8]);
    } else if code <= 0xFFFF {
        buf.extend([0xE0 | (code >> 12) as u8, 0x80 | ((code >> 6) & 0x3F) as u8, 0x80 | (code & 0x3F) as u8]);
    } else {
        buf.extend([
            0xF0 | (code >> 18) as u8,
            0x80 | ((code >> 12) & 0x3F) as u8,
            0x80 | ((code >> 6) & 0x3F) as u8,
            0x80 | (code & 0x3F) as u8,
        ]);
    }
}

/// The message's bytes as text (a key in it may not be UTF-8).
fn lossy(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    /// Rails' answers for scripts/w25-api-users/oj_corpus.rb's inputs.
    #[test]
    fn matches_rails_corpus() {
        let corpus = include_bytes!("../../tests/fixtures/oj_corpus.jsonl");
        let mut checked = 0;
        for line in corpus.split(|&b| b == b'\n').filter(|l| !l.is_empty()) {
            // Ruby wrote the bytes of strings that aren't UTF-8 as they are
            let raw_ok = std::str::from_utf8(line).is_ok();
            let row: serde_json::Value = serde_json::from_str(&String::from_utf8_lossy(line)).unwrap();
            let input = base64::engine::general_purpose::STANDARD.decode(row["in"].as_str().unwrap()).unwrap();
            let shown = String::from_utf8_lossy(&input).into_owned();
            match (parse(&input), row.get("err")) {
                (Err(ParseError { class, message: got }), Some(want)) => {
                    assert_eq!(class, row["class"].as_str().unwrap(), "{shown:?}");
                    let want = want.as_str().unwrap();
                    if raw_ok {
                        assert_eq!(got, want, "{shown:?}");
                    } else {
                        assert_eq!(got.split(" in '").next(), want.split(" in '").next(), "{shown:?}");
                    }
                }
                (Ok(p), None) if row.get("unjson").is_some() || !raw_ok => assert!(p.invalid_utf8, "{shown:?}"),
                (Ok(p), None) => {
                    let want: serde_json::Value = serde_json::from_str(row["ok"].as_str().unwrap()).unwrap();
                    assert!(!p.invalid_utf8, "{shown:?}");
                    if p.unrepresentable {
                        // Bignum past u64, Infinity or NaN (`to_json` gives null)
                        let text = serde_json::to_string(&want).unwrap();
                        assert!(text.contains("null") || text.len() > 19, "{shown:?}");
                    } else {
                        assert!(same(&p.value, &want), "{shown:?}: {} vs {want}", p.value);
                    }
                }
                (got, want) => panic!("{shown:?}: got {:?}, want {want:?}", got.map(|p| p.value).map_err(|e| e.message)),
            }
            checked += 1;
        }
        assert!(checked > 140);
    }

    fn same(a: &Value, b: &Value) -> bool {
        match (a, b) {
            (Value::Number(x), Value::Number(y)) => {
                let (x, y) = (x.as_f64().unwrap(), y.as_f64().unwrap());
                // Oj dumps floats with 16 significant digits
                x == y || ((x - y) / y).abs() < 1e-15
            }
            (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same(x, y)),
            (Value::Object(x), Value::Object(y)) => {
                x.len() == y.len() && x.iter().zip(y).all(|((kx, vx), (ky, vy))| kx == ky && same(vx, vy))
            }
            _ => a == b,
        }
    }

    fn nest(open: &str, leaf: &str, close: &str, n: usize) -> Vec<u8> {
        format!("{}{leaf}{}", open.repeat(n), close.repeat(n)).into_bytes()
    }

    /// The deepest shapes slot 13's Rails took before `SystemStackError`
    /// (scripts/w25-api-users/oj_probe.py): Rust serves to three levels short.
    #[test]
    fn rails_stack_depths() {
        let deep = |b: Vec<u8>| parse(&b).ok().unwrap().too_deep;
        let (h, a) = ("{\"a\":", "[");
        for (open, leaf, close, ok) in [
            (h, "1", "}", 741),
            (h, "{}", "}", 740),
            (h, "[]", "}", 741),
            (h, "{\"b\":1}", "}", 740),
            (a, "1", "]", 1027),
            (a, "{}", "]", 1027),
            (a, "", "]", 1028),
            ("[{\"a\":", "1", "}]", 430),
            ("[{\"a\":", "{}", "}]", 430),
            ("[{\"a\":", "[]", "}]", 430),
            ("{\"a\":[", "1", "]}", 430),
            ("{\"a\":[", "{}", "]}", 430),
        ] {
            assert!(!deep(nest(open, leaf, close, ok - 3)), "{open}{leaf} x{}", ok - 3);
            assert!(deep(nest(open, leaf, close, ok + 1)), "{open}{leaf} x{}", ok + 1);
        }
        for (leaf, ok) in [("1", 1027), ("{}", 1027)] {
            let body = |n: usize| format!("{{\"a\":{}{leaf}{}}}", "[".repeat(n), "]".repeat(n)).into_bytes();
            assert!(!deep(body(ok - 3)) && deep(body(ok + 1)), "object root, arrays, {leaf}");
        }
        // far past the stack, the parse stops: the request is Rails'
        assert!(deep(nest("[", "x", "]", 50_000)));
    }
}
