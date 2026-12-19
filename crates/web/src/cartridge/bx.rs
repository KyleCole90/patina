//! `Builder::XmlMarkup.new(indent: 2)` as the CC exporter uses it: the same
//! text and attribute escaping, nil/empty tag forms and indentation, so a
//! port of a Rails builder block writes byte-identical XML.

pub const CANVAS_NS: &str = "http://canvas.instructure.com/xsd/cccv1p0";
pub const XSD_URI: &str = "https://canvas.instructure.com/xsd/cccv1p0.xsd";
pub const XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";

/// `Builder::XChar.encode`: invalid XML chars become U+FFFD, then `& < >`.
pub fn text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\t' | '\n' | '\r' => out.push(c),
            c if (c as u32) < 0x20 || c == '\u{FFFE}' || c == '\u{FFFF}' => out.push('\u{FFFD}'),
            // XChar maps the C1 range to its CP1252 characters
            c if ('\u{80}'..='\u{9f}').contains(&c) => out.push(cp1252(c)),
            c => out.push(c),
        }
    }
    out
}

/// `_escape_attribute`: text escaping plus newlines and double quotes.
pub fn attr(s: &str) -> String {
    text(s).replace('\n', "&#10;").replace('\r', "&#13;").replace('"', "&quot;")
}

fn cp1252(c: char) -> char {
    const MAP: [(u32, u32); 27] = [
        (128, 8364), (130, 8218), (131, 402), (132, 8222), (133, 8230), (134, 8224), (135, 8225),
        (136, 710), (137, 8240), (138, 352), (139, 8249), (140, 338), (142, 381), (145, 8216),
        (146, 8217), (147, 8220), (148, 8221), (149, 8226), (150, 8211), (151, 8212), (152, 732),
        (153, 8482), (154, 353), (155, 8250), (156, 339), (158, 382), (159, 376),
    ];
    MAP.iter()
        .find(|(k, _)| *k == c as u32)
        .and_then(|(_, v)| char::from_u32(*v))
        .unwrap_or(c)
}

/// One `XmlMarkup` document with `indent: 2`.
#[derive(Default)]
pub struct Bx {
    out: String,
    stack: Vec<String>,
    base: usize,
}

impl Bx {
    pub fn new() -> Self {
        Self::default()
    }

    /// A fragment written inside `level` open elements of another document.
    pub fn nested(level: usize) -> Self {
        Self { base: level, ..Self::default() }
    }

    /// `document.instruct!`
    pub fn instruct() -> Self {
        let mut b = Self::new();
        b.out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        b
    }

    fn indent(&mut self) {
        for _ in 0..(self.base + self.stack.len()) * 2 {
            self.out.push(' ');
        }
    }

    fn start(&mut self, name: &str, attrs: &[(&str, &str)]) {
        self.indent();
        self.out.push('<');
        self.out.push_str(name);
        for (k, v) in attrs {
            self.out.push(' ');
            self.out.push_str(k);
            self.out.push_str("=\"");
            self.out.push_str(&attr(v));
            self.out.push('"');
        }
    }

    /// `tag!(name, attrs) do ... end`: opens a block; pair with `close`.
    pub fn open(&mut self, name: &str, attrs: &[(&str, &str)]) {
        self.start(name, attrs);
        self.out.push_str(">\n");
        self.stack.push(name.to_string());
    }

    /// The root element with Canvas' namespace attributes.
    pub fn open_canvas(&mut self, name: &str, identifier: Option<&str>) {
        let schema = format!("{CANVAS_NS} {XSD_URI}");
        let mut attrs: Vec<(&str, &str)> = Vec::new();
        if let Some(id) = identifier {
            attrs.push(("identifier", id));
        }
        attrs.extend([("xmlns", CANVAS_NS), ("xmlns:xsi", XSI), ("xsi:schemaLocation", schema.as_str())]);
        self.open(name, &attrs);
    }

    pub fn close(&mut self) {
        let name = self.stack.pop().expect("Bx::close without open");
        self.indent();
        self.out.push_str("</");
        self.out.push_str(&name);
        self.out.push_str(">\n");
    }

    /// `tag!(name, attrs, value)`: `None` is Ruby nil (`<name/>`), `Some("")`
    /// is an empty string (`<name></name>`).
    pub fn tag_a(&mut self, name: &str, attrs: &[(&str, &str)], val: Option<&str>) {
        self.start(name, attrs);
        match val {
            None => self.out.push_str("/>\n"),
            Some(v) => {
                self.out.push('>');
                self.out.push_str(&text(v));
                self.out.push_str("</");
                self.out.push_str(name);
                self.out.push_str(">\n");
            }
        }
    }

    pub fn tag(&mut self, name: &str, val: Option<&str>) {
        self.tag_a(name, &[], val);
    }

    /// A non-nil value.
    pub fn s(&mut self, name: &str, val: &str) {
        self.tag(name, Some(val));
    }

    pub fn b(&mut self, name: &str, val: bool) {
        self.tag(name, Some(if val { "true" } else { "false" }));
    }

    /// Ruby `Integer#to_s`.
    pub fn i(&mut self, name: &str, val: i64) {
        self.tag(name, Some(&val.to_string()));
    }

    /// Ruby `Float#to_s`.
    pub fn f(&mut self, name: &str, val: f64) {
        self.tag(name, Some(&rf(val)));
    }

    pub fn opt_s(&mut self, name: &str, val: Option<&str>) {
        self.tag(name, val);
    }

    pub fn opt_b(&mut self, name: &str, val: Option<bool>) {
        self.tag(name, val.map(|b| if b { "true" } else { "false" }));
    }

    pub fn opt_i(&mut self, name: &str, val: Option<i64>) {
        let v = val.map(|v| v.to_string());
        self.tag(name, v.as_deref());
    }

    pub fn opt_f(&mut self, name: &str, val: Option<f64>) {
        let v = val.map(rf);
        self.tag(name, v.as_deref());
    }

    /// `text!`: raw escaped text at the current position (no indent/newline).
    pub fn raw(&mut self, s: &str) {
        self.out.push_str(s);
    }

    /// The text so far, with elements still open (written by hand after).
    pub fn finish_open(self) -> String {
        self.out
    }

    pub fn finish(self) -> String {
        debug_assert!(self.stack.is_empty(), "unclosed {:?}", self.stack);
        self.out
    }
}

/// Ruby `Float#to_s`.
pub fn rf(x: f64) -> String {
    canvas_web_core::throttle::ruby_float(x)
}
