//! The LTI 1.1 POX bodies of `lti_api#grade_passback`: what Nokogiri reads
//! from the request (`at_css` with the document's default namespace),
//! libxml2's re-serialization of it (`@xml.to_s`, kept in the error report),
//! and `LtiResponse#to_xml` / `LtiResponse::Legacy#to_xml`.
//!
//! Nokogiri recovers from malformed XML and libxml2 transcodes other
//! encodings; a body roxmltree can't parse, or one declaring another
//! encoding, falls back instead.

use roxmltree::{Document, Node, NodeType, ParsingOptions};

use crate::api::Fallback;

/// A parsed request body: `Nokogiri::XML.parse(request.body)`.
pub struct Pox<'a> {
    /// `None`: an empty body (a document with no root).
    doc: Option<Document<'a>>,
    /// The declaration's `version` (defaults to `"1.0"`).
    version: String,
    /// The declaration's `encoding`, which libxml2 writes back (and with
    /// which it writes non-ASCII text raw rather than as `&#x..;`).
    encoding: Option<String>,
    /// The declaration's `standalone` (`"yes"` or `"no"`).
    standalone: Option<String>,
    /// An encoding libxml2 accepts on parse but Ruby's `Encoding.find`
    /// rejects inside `Nokogiri::XML::Document#to_s` (`ArgumentError`).
    ruby_encoding_err: Option<String>,
    /// The body has a `<![CDATA[`, which roxmltree merges into text.
    cdata: bool,
    text: &'a str,
}

pub fn parse(body: &[u8]) -> Result<Pox<'_>, Fallback> {
    if body.is_empty() {
        return Ok(Pox {
            doc: None,
            version: "1.0".into(),
            encoding: None,
            standalone: None,
            ruby_encoding_err: None,
            cdata: false,
            text: "",
        });
    }
    let text = std::str::from_utf8(body).map_err(|_| Fallback("grade_passback non-UTF-8 body"))?;
    if text.starts_with('\u{feff}') {
        return Err(Fallback("grade_passback body with a BOM"));
    }
    let (decl, rest) = parse_declaration(text)?;
    let opts = ParsingOptions { allow_dtd: false, ..ParsingOptions::default() };
    let doc = if rest.trim().is_empty() {
        None
    } else {
        Some(Document::parse_with_options(rest, opts).map_err(|_| Fallback("grade_passback XML Nokogiri recovers from"))?)
    };
    Ok(Pox {
        doc,
        version: decl.version,
        encoding: decl.encoding,
        standalone: decl.standalone,
        ruby_encoding_err: decl.ruby_encoding_err,
        cdata: rest.contains("<![CDATA["),
        text: rest,
    })
}

struct XmlDecl {
    version: String,
    encoding: Option<String>,
    standalone: Option<String>,
    ruby_encoding_err: Option<String>,
}

/// Parse an optional leading `<?xml ...?>` declaration as libxml2 + Nokogiri
/// interpret it, returning the parsed declaration and the body after `?>` so
/// `roxmltree` can parse UTF-8 documents with any valid XML declaration.
fn parse_declaration(text: &str) -> Result<(XmlDecl, &str), Fallback> {
    let default = XmlDecl {
        version: "1.0".into(),
        encoding: None,
        standalone: None,
        ruby_encoding_err: None,
    };
    let Some(after_tag) = text.strip_prefix("<?xml") else {
        return Ok((default, text));
    };
    if !after_tag.starts_with([' ', '\t', '\r', '\n']) {
        return Ok((default, text));
    }
    let Some(end_idx) = after_tag.find("?>") else {
        return Err(Fallback("grade_passback XML Nokogiri recovers from"));
    };
    let decl_str = &after_tag[..end_idx];
    let rest = &after_tag[end_idx + 2..];
    let mut attrs = Vec::new();
    let mut s = decl_str.trim_start();
    while !s.is_empty() {
        let Some(eq) = s.find('=') else {
            return Err(Fallback("grade_passback XML Nokogiri recovers from"));
        };
        let name = s[..eq].trim().to_string();
        let v = s[eq + 1..].trim_start();
        let Some(q) = v.chars().next().filter(|c| *c == '"' || *c == '\'') else {
            return Err(Fallback("grade_passback XML Nokogiri recovers from"));
        };
        let Some(end) = v[1..].find(q) else {
            return Err(Fallback("grade_passback XML Nokogiri recovers from"));
        };
        attrs.push((name, v[1..1 + end].to_string()));
        s = v[end + 2..].trim_start();
    }
    let mut version = "1.0".to_string();
    let mut encoding = None;
    let mut standalone = None;
    let mut ruby_encoding_err = None;
    for (k, v) in attrs {
        match k.as_str() {
            "version" if matches!(v.as_str(), "1.0" | "1.1") => version = v,
            "standalone" if matches!(v.as_str(), "yes" | "no") => standalone = Some(v),
            "encoding" => {
                if v.eq_ignore_ascii_case("utf-8") {
                    encoding = Some(v);
                } else if v.eq_ignore_ascii_case("utf8") || v.eq_ignore_ascii_case("latin1") {
                    // libxml2 accepts the alias and stores it on `doc.encoding`,
                    // then Ruby's `Encoding.find` raises `ArgumentError` on `to_s`.
                    ruby_encoding_err = Some(format!("unknown encoding name - {v}"));
                    encoding = Some(v);
                } else if (v.eq_ignore_ascii_case("us-ascii")
                    || v.eq_ignore_ascii_case("ascii")
                    || v.eq_ignore_ascii_case("iso-8859-1"))
                    && rest.is_ascii()
                {
                    encoding = Some(v);
                } else if v.eq_ignore_ascii_case("utf_8") {
                    // libxml2 rejects the unknown encoding name and leaves `doc.encoding = nil`.
                    encoding = None;
                } else {
                    return Err(Fallback("grade_passback XML declaration Nokogiri handles"));
                }
            }
            _ => return Err(Fallback("grade_passback XML declaration Nokogiri handles")),
        }
    }
    Ok((XmlDecl { version, encoding, standalone, ruby_encoding_err }, rest))
}

impl<'a> Pox<'a> {
    /// The root's default namespace: `at_css` names only match elements in it.
    fn default_ns(&self) -> Option<&str> {
        let root = self.doc.as_ref()?.root_element();
        root.namespaces().find(|n| n.name().is_none()).map(|n| n.uri())
    }

    fn named(&self, n: Node, name: &str) -> bool {
        n.is_element() && n.tag_name().name() == name && n.tag_name().namespace() == self.default_ns()
    }

    /// `at_css("a b > c")`: the first element in document order the
    /// selector matches (` ` descendant, `>` child).
    pub fn at(&self, selector: &str) -> Option<Node<'_, 'a>> {
        let doc = self.doc.as_ref()?;
        let mut steps: Vec<(bool, &str)> = Vec::new();
        let mut child = false;
        for tok in selector.split_whitespace() {
            if tok == ">" {
                child = true;
                continue;
            }
            steps.push((child, tok));
            child = false;
        }
        doc.descendants().find(|n| self.matches(*n, &steps))
    }

    fn matches(&self, n: Node, steps: &[(bool, &str)]) -> bool {
        let Some(((child, name), rest)) = steps.split_last() else { return true };
        if !self.named(n, name) {
            return false;
        }
        if rest.is_empty() {
            return true;
        }
        if *child {
            n.parent_element().is_some_and(|p| self.matches(p, rest))
        } else {
            n.ancestors().skip(1).any(|a| a.is_element() && self.matches(a, rest))
        }
    }

    /// `at_css(selector).try(:content)`: every descendant text node.
    pub fn content(&self, selector: &str) -> Option<String> {
        self.at(selector).map(|n| n.descendants().filter(|d| d.is_text()).filter_map(|d| d.text()).collect())
    }

    /// `at_css("imsx_POXBody *:first").try(:name)`: the first element (any
    /// namespace) that is its parent's first element child, under a body.
    pub fn first_body_child_name(&self) -> Option<String> {
        let doc = self.doc.as_ref()?;
        doc.descendants()
            .find(|n| {
                n.is_element()
                    && n.prev_sibling_element().is_none()
                    && n.ancestors().skip(1).any(|a| self.named(a, "imsx_POXBody"))
            })
            .map(|n| n.tag_name().name().to_string())
    }

    /// `@xml.to_s`: libxml2's `xmlDocDumpFormatMemory` with formatting on.
    /// Returns `Ok(Err(msg))` when Nokogiri raises on `to_s` (e.g. `Encoding.find`).
    pub fn to_s(&self) -> Result<Result<String, String>, Fallback> {
        if let Some(err) = &self.ruby_encoding_err {
            return Ok(Err(err.clone()));
        }
        let mut out = format!("<?xml version=\"{}\"", self.version);
        if let Some(e) = &self.encoding {
            out.push_str(&format!(" encoding=\"{e}\""));
        }
        if let Some(st) = &self.standalone {
            out.push_str(&format!(" standalone=\"{st}\""));
        }
        out.push_str("?>\n");
        let Some(doc) = &self.doc else { return Ok(Ok(out)) };
        if self.cdata {
            return Err(Fallback("grade_passback error report of a CDATA body"));
        }
        let root = doc.root_element();
        // namespace declarations only on the root, each URI under one prefix
        let decls: Vec<_> = root.namespaces().collect();
        let declared = self.text.matches("xmlns").count();
        if declared != decls.len()
            || decls.iter().enumerate().any(|(i, a)| decls[..i].iter().any(|b| b.uri() == a.uri()))
        {
            return Err(Fallback("grade_passback error report of nested namespaces"));
        }
        let raw = self.encoding.is_some();
        for n in doc.root().children() {
            match n.node_type() {
                NodeType::Element => dump(&mut out, n, true, 0, raw)?,
                NodeType::Comment | NodeType::PI => dump(&mut out, n, false, 0, raw)?,
                _ => continue,
            }
            out.push('\n');
        }
        Ok(Ok(out))
    }
}

fn prefixed(n: Node, ns: Option<&str>, local: &str) -> Result<String, Fallback> {
    match ns {
        None => Ok(local.to_string()),
        Some(uri) => match n.lookup_prefix(uri) {
            Some(p) => Ok(format!("{p}:{local}")),
            None if n.default_namespace() == Some(uri) => Ok(local.to_string()),
            None => Err(Fallback("grade_passback error report namespace prefix")),
        },
    }
}

/// `xmlNodeDumpOutput`: children are indented only while no ancestor-or-self
/// has a text child.
fn dump(out: &mut String, n: Node, format: bool, depth: usize, raw: bool) -> Result<(), Fallback> {
    match n.node_type() {
        NodeType::Text => escape(out, n.text().unwrap_or(""), false, raw),
        NodeType::Comment => {
            out.push_str("<!--");
            out.push_str(n.text().unwrap_or(""));
            out.push_str("-->");
        }
        NodeType::PI => {
            let pi = n.pi().ok_or(Fallback("grade_passback PI"))?;
            out.push_str("<?");
            out.push_str(pi.target);
            if let Some(v) = pi.value {
                out.push(' ');
                out.push_str(v);
            }
            out.push_str("?>");
        }
        NodeType::Element => {
            let name = prefixed(n, n.tag_name().namespace(), n.tag_name().name())?;
            out.push('<');
            out.push_str(&name);
            if n.parent_element().is_none() {
                for ns in n.namespaces() {
                    match ns.name() {
                        Some(p) => out.push_str(&format!(" xmlns:{p}=\"")),
                        None => out.push_str(" xmlns=\""),
                    }
                    escape(out, ns.uri(), true, raw);
                    out.push('"');
                }
            }
            for a in n.attributes() {
                out.push(' ');
                out.push_str(&prefixed(n, a.namespace(), a.name())?);
                out.push_str("=\"");
                escape(out, a.value(), true, raw);
                out.push('"');
            }
            if !n.has_children() {
                out.push_str("/>");
                return Ok(());
            }
            out.push('>');
            let format = format && !n.children().any(|c| c.is_text());
            for c in n.children() {
                if format {
                    out.push('\n');
                    out.push_str(&"  ".repeat(depth + 1));
                }
                dump(out, c, format, depth + 1, raw)?;
            }
            if format {
                out.push('\n');
                out.push_str(&"  ".repeat(depth));
            }
            out.push_str("</");
            out.push_str(&name);
            out.push('>');
        }
        NodeType::Root => {}
    }
    Ok(())
}

/// libxml2's text and attribute escaping; without a declared encoding,
/// non-ASCII becomes a character reference.
fn escape(out: &mut String, s: &str, attr: bool, raw: bool) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push_str("&#13;"),
            '"' if attr => out.push_str("&quot;"),
            '\n' if attr => out.push_str("&#10;"),
            '\t' if attr => out.push_str("&#9;"),
            c if !raw && !c.is_ascii() => out.push_str(&format!("&#x{:X};", c as u32)),
            c => out.push(c),
        }
    }
}

/// `node.content = value`'s escaping in the UTF-8 response envelope.
fn text(s: &str) -> String {
    let mut out = String::new();
    escape(&mut out, s, false, true);
    out
}

fn element(name: &str, value: Option<&str>) -> String {
    match value.filter(|v| !v.is_empty()) {
        Some(v) => format!("<{name}>{}</{name}>", text(v)),
        None => format!("<{name}/>"),
    }
}

/// What `LtiResponse#to_xml` fills in.
pub struct Envelope<'a> {
    pub code_major: &'a str,
    pub description: Option<&'a str>,
    pub message_ref: Option<&'a str>,
    pub operation_ref: Option<&'a str>,
    /// `self.body`, already serialized (`inner_html=` keeps it as is).
    pub body: Option<&'a str>,
    pub error_code: Option<&'a str>,
}

/// `LtiResponse#to_xml`.
pub fn envelope(e: &Envelope) -> String {
    let error_code = match e.error_code.filter(|c| !c.is_empty()) {
        Some(c) => format!("<ext_canvas_error_code>{}</ext_canvas_error_code>", text(c)),
        None => String::new(),
    };
    let body = match e.body.filter(|b| !b.trim().is_empty()) {
        Some(b) => format!("<imsx_POXBody>{b}</imsx_POXBody>"),
        None => "<imsx_POXBody>\n  </imsx_POXBody>".to_string(),
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<imsx_POXEnvelopeResponse xmlns=\"http://www.imsglobal.org/services/ltiv1p1/xsd/imsoms_v1p0\">\n  \
<imsx_POXHeader>\n    <imsx_POXResponseHeaderInfo>\n      <imsx_version>V1.0</imsx_version>\n      \
<imsx_messageIdentifier/>\n      <imsx_statusInfo>\n        {}\n        \
<imsx_severity>status</imsx_severity>\n        {}\n        {}\n        {}\n        {error_code}\n      \
</imsx_statusInfo>\n    </imsx_POXResponseHeaderInfo>\n  </imsx_POXHeader>\n  {body}\n\
</imsx_POXEnvelopeResponse>\n",
        element("imsx_codeMajor", Some(e.code_major)),
        element("imsx_description", e.description),
        element("imsx_messageRefIdentifier", e.message_ref),
        element("imsx_operationRefIdentifier", e.operation_ref),
    )
}

/// `handle_read_result`'s body, the score already `Float#to_s`.
pub fn read_result_body(score: Option<&str>) -> String {
    format!(
        "<readResultResponse>\n  <result>\n    <resultScore>\n      <language>en</language>\n      {}\n    \
</resultScore>\n  </result>\n</readResultResponse>\n",
        element("textString", score)
    )
}

/// `LtiResponse::Legacy#to_xml` (its envelope's mistyped closing tag is
/// repaired by libxml2's recovery).
pub fn legacy(code_major: &str, result: Option<(&str, &str)>) -> String {
    let result = match result {
        Some((sourcedid, score)) => format!(
            "<result>\n    {}\n    <resultscore>\n      <resultvaluesourcedid>decimal</resultvaluesourcedid>\n      \
{}\n      <language>en-US</language>\n    </resultscore>\n  </result>",
            element("sourcedid", Some(sourcedid)),
            element("textstring", Some(score)),
        ),
        None => String::new(),
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<message_response>\n  <lti_message_type/>\n  <statusinfo>\n    \
{}\n    <severity>Status</severity>\n    <codeminor>fullsuccess</codeminor>\n  </statusinfo>\n  {result}\n\
</message_response>\n",
        element("codemajor", Some(code_major)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Captured from Nokogiri 1.x / libxml2 in the web container
    /// (`/scratch/wave18-leftovers/lti-hits/fx/nk.rb`).
    #[test]
    fn serializes_like_libxml2() {
        let decl = "<?xml version = \"1.0\" encoding = \"UTF-8\"?>\n<imsx_POXEnvelopeRequest xmlns = \"http://x\">\n  <a b='1' c=\"&quot;&lt;\">t&amp;&gt;&#233;é&#13;</a>\n  <e></e><f/><!-- c -->\n</imsx_POXEnvelopeRequest>\n";
        assert_eq!(
            parse(decl.as_bytes()).unwrap().to_s().unwrap().unwrap(),
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<imsx_POXEnvelopeRequest xmlns=\"http://x\">\n  <a b=\"1\" c=\"&quot;&lt;\">t&amp;&gt;éé&#13;</a>\n  <e/><f/><!-- c -->\n</imsx_POXEnvelopeRequest>\n"
        );
        let nodecl = "<imsx_POXEnvelopeRequest xmlns = \"http://x\"><a>é\r\n</a></imsx_POXEnvelopeRequest>";
        assert_eq!(
            parse(nodecl.as_bytes()).unwrap().to_s().unwrap().unwrap(),
            "<?xml version=\"1.0\"?>\n<imsx_POXEnvelopeRequest xmlns=\"http://x\">\n  <a>&#xE9;\n</a>\n</imsx_POXEnvelopeRequest>\n"
        );
        let pi = "<?xml version=\"1.0\"?>\n<!-- top --><r xmlns:p=\"u\" p:q=\"1\"><p:s>x</p:s>\t</r>\n<!-- after -->";
        assert_eq!(
            parse(pi.as_bytes()).unwrap().to_s().unwrap().unwrap(),
            "<?xml version=\"1.0\"?>\n<!-- top -->\n<r xmlns:p=\"u\" p:q=\"1\"><p:s>x</p:s>\t</r>\n<!-- after -->\n"
        );
        let attrs = "<r a=\"x\ny\tz&#10;\" b='\"'>></r>";
        assert_eq!(parse(attrs.as_bytes()).unwrap().to_s().unwrap().unwrap(), "<?xml version=\"1.0\"?>\n<r a=\"x y z&#10;\" b=\"&quot;\">&gt;</r>\n");
        assert_eq!(parse(b"").unwrap().to_s().unwrap().unwrap(), "<?xml version=\"1.0\"?>\n");
        let unknown = "<imsx_POXEnvelopeRequest xmlns = \"http://www.imsglobal.org/services/ltiv1p1/xsd/imsoms_v1p0\"></imsx_POXEnvelopeRequest>";
        assert_eq!(
            parse(unknown.as_bytes()).unwrap().to_s().unwrap().unwrap(),
            "<?xml version=\"1.0\"?>\n<imsx_POXEnvelopeRequest xmlns=\"http://www.imsglobal.org/services/ltiv1p1/xsd/imsoms_v1p0\"/>\n"
        );
        let bad_enc = "<?xml version=\"1.0\" encoding=\"utf8\"?><r/>";
        assert_eq!(
            parse(bad_enc.as_bytes()).unwrap().to_s().unwrap(),
            Err("unknown encoding name - utf8".to_string())
        );
        let standalone = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><r/>";
        assert_eq!(
            parse(standalone.as_bytes()).unwrap().to_s().unwrap().unwrap(),
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<r/>\n"
        );
    }

    #[test]
    fn selects_like_nokogiri() {
        let ns = "xmlns=\"http://www.imsglobal.org/services/ltiv1p1/xsd/imsoms_v1p0\"";
        let first = |x: &str| parse(x.as_bytes()).unwrap().first_body_child_name();
        assert_eq!(first(&format!("<r {ns}><imsx_POXBody>\n <fooRequest><x/></fooRequest><bar/></imsx_POXBody></r>")).as_deref(), Some("fooRequest"));
        assert_eq!(first(&format!("<r {ns}><imsx_POXBody><p:fooRequest xmlns:p='u'/><barRequest/></imsx_POXBody></r>")).as_deref(), Some("fooRequest"));
        assert_eq!(first(&format!("<r {ns}><a><imsx_POXBody>text<b>x</b></imsx_POXBody></a></r>")).as_deref(), Some("b"));
        assert_eq!(first(&format!("<r {ns}><imsx_POXBody> </imsx_POXBody><imsx_POXBody><z/></imsx_POXBody></r>")).as_deref(), Some("z"));
        assert_eq!(first("<r><imsx_POXBody><fooRequest/></imsx_POXBody></r>").as_deref(), Some("fooRequest"));
        assert_eq!(first("<p:r xmlns:p='http://www.imsglobal.org/services/ltiv1p1/xsd/imsoms_v1p0'><p:imsx_POXBody><p:fooRequest/></p:imsx_POXBody></p:r>"), None);
        assert_eq!(first("<r><imsx_POXBody xmlns='http://q'><fooRequest/></imsx_POXBody></r>"), None);
        let body = format!("<r {ns}><imsx_POXBody><fooRequest><x>a<y>b</y></x></fooRequest></imsx_POXBody></r>");
        let p = parse(body.as_bytes()).unwrap();
        assert_eq!(p.content("imsx_POXBody fooRequest > x").as_deref(), Some("ab"));
        assert_eq!(p.content("imsx_POXBody > x"), None);
    }

    #[test]
    fn renders_the_envelopes() {
        let success = envelope(&Envelope {
            code_major: "success",
            description: None,
            message_ref: Some("999"),
            operation_ref: Some("replaceResult"),
            body: Some("<replaceResultResponse/>"),
            error_code: None,
        });
        assert_eq!(success, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<imsx_POXEnvelopeResponse xmlns=\"http://www.imsglobal.org/services/ltiv1p1/xsd/imsoms_v1p0\">\n  <imsx_POXHeader>\n    <imsx_POXResponseHeaderInfo>\n      <imsx_version>V1.0</imsx_version>\n      <imsx_messageIdentifier/>\n      <imsx_statusInfo>\n        <imsx_codeMajor>success</imsx_codeMajor>\n        <imsx_severity>status</imsx_severity>\n        <imsx_description/>\n        <imsx_messageRefIdentifier>999</imsx_messageRefIdentifier>\n        <imsx_operationRefIdentifier>replaceResult</imsx_operationRefIdentifier>\n        \n      </imsx_statusInfo>\n    </imsx_POXResponseHeaderInfo>\n  </imsx_POXHeader>\n  <imsx_POXBody><replaceResultResponse/></imsx_POXBody>\n</imsx_POXEnvelopeResponse>\n");
        let failure = envelope(&Envelope {
            code_major: "failure",
            description: Some("Invalid <sourcedid> & \"x\"\n[EID_5]"),
            message_ref: Some("a&b"),
            operation_ref: Some("readResult"),
            body: Some("<readResultResponse/>"),
            error_code: Some("sourcedid_invalid"),
        });
        assert_eq!(failure, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<imsx_POXEnvelopeResponse xmlns=\"http://www.imsglobal.org/services/ltiv1p1/xsd/imsoms_v1p0\">\n  <imsx_POXHeader>\n    <imsx_POXResponseHeaderInfo>\n      <imsx_version>V1.0</imsx_version>\n      <imsx_messageIdentifier/>\n      <imsx_statusInfo>\n        <imsx_codeMajor>failure</imsx_codeMajor>\n        <imsx_severity>status</imsx_severity>\n        <imsx_description>Invalid &lt;sourcedid&gt; &amp; \"x\"\n[EID_5]</imsx_description>\n        <imsx_messageRefIdentifier>a&amp;b</imsx_messageRefIdentifier>\n        <imsx_operationRefIdentifier>readResult</imsx_operationRefIdentifier>\n        <ext_canvas_error_code>sourcedid_invalid</ext_canvas_error_code>\n      </imsx_statusInfo>\n    </imsx_POXResponseHeaderInfo>\n  </imsx_POXHeader>\n  <imsx_POXBody><readResultResponse/></imsx_POXBody>\n</imsx_POXEnvelopeResponse>\n");
        let unsupported = envelope(&Envelope {
            code_major: "unsupported",
            description: Some("Request could not be handled. ¯\\_(ツ)_/¯\n[EID_12]"),
            message_ref: None,
            operation_ref: None,
            body: None,
            error_code: None,
        });
        assert!(unsupported.contains("<imsx_messageRefIdentifier/>\n        <imsx_operationRefIdentifier/>\n        \n      </imsx_statusInfo>"));
        assert!(unsupported.ends_with("  <imsx_POXBody>\n  </imsx_POXBody>\n</imsx_POXEnvelopeResponse>\n"));
        let read = envelope(&Envelope { code_major: "success", description: None, message_ref: Some("9"), operation_ref: Some("readResult"), body: Some(&read_result_body(None)), error_code: None });
        assert!(read.contains("  <imsx_POXBody><readResultResponse>\n  <result>\n    <resultScore>\n      <language>en</language>\n      <textString/>\n    </resultScore>\n  </result>\n</readResultResponse>\n</imsx_POXBody>\n</imsx_POXEnvelopeResponse>\n"));
        assert_eq!(legacy("Success", None), "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<message_response>\n  <lti_message_type/>\n  <statusinfo>\n    <codemajor>Success</codemajor>\n    <severity>Status</severity>\n    <codeminor>fullsuccess</codeminor>\n  </statusinfo>\n  \n</message_response>\n");
        assert_eq!(legacy("Failure", Some(("1-2-3-4-a&b", "0.75"))), "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<message_response>\n  <lti_message_type/>\n  <statusinfo>\n    <codemajor>Failure</codemajor>\n    <severity>Status</severity>\n    <codeminor>fullsuccess</codeminor>\n  </statusinfo>\n  <result>\n    <sourcedid>1-2-3-4-a&amp;b</sourcedid>\n    <resultscore>\n      <resultvaluesourcedid>decimal</resultvaluesourcedid>\n      <textstring>0.75</textstring>\n      <language>en-US</language>\n    </resultscore>\n  </result>\n</message_response>\n");
    }
}
