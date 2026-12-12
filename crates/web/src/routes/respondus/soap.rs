//! The SOAP 1.1 rpc/encoded messages soap4r reads and writes for the
//! Respondus API (`soap4r-middleware`, `SOAP::RPC::Router`).

const ENV_NS: &str = "http://schemas.xmlsoap.org/soap/envelope/";
const ENC_NS: &str = "http://schemas.xmlsoap.org/soap/encoding/";
const XSD_NS: &str = "http://www.w3.org/2001/XMLSchema";
const XSI_NS: &str = "http://www.w3.org/2001/XMLSchema-instance";
const API_NS: &str = "urn:RespondusAPI";
/// One `RespondusAPIPort::Methods` entry: its `in` count and `out` names
/// (after the `errorStatus` retval).
pub(super) struct Op {
    pub name: &'static str,
    pub arity: usize,
    pub outs: &'static [&'static str],
}

const SC: &[&str] = &["serverStatus", "context"];

pub(super) const OPS: &[Op] = &[
    Op { name: "IdentifyServer", arity: 3, outs: &["serverStatus", "context", "identification"] },
    Op { name: "ValidateAuth", arity: 4, outs: SC },
    Op { name: "GetServerItems", arity: 4, outs: &["serverStatus", "context", "itemList"] },
    Op { name: "SelectServerItem", arity: 6, outs: SC },
    Op { name: "PublishServerItem", arity: 8, outs: &["serverStatus", "context", "itemID"] },
    Op { name: "DeleteServerItem", arity: 5, outs: SC },
    Op { name: "ReplaceServerItem", arity: 8, outs: SC },
    Op { name: "RetrieveServerItem", arity: 8, outs: &["serverStatus", "context", "fileName", "fileData"] },
    Op { name: "AppendServerItem", arity: 8, outs: SC },
    Op { name: "GetAttachmentLink", arity: 7, outs: &["serverStatus", "context", "linkPath"] },
    Op { name: "UploadAttachment", arity: 8, outs: SC },
    Op { name: "DownloadAttachment", arity: 6, outs: &["serverStatus", "context", "fileName", "fileData"] },
];

/// A Ruby String argument: UTF-8 from text, ASCII-8BIT from base64.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RStr {
    pub bytes: Vec<u8>,
    pub binary: bool,
}

impl RStr {
    pub fn is(&self, s: &str) -> bool {
        self.bytes == s.as_bytes()
    }

    /// `String#blank?`: empty or only whitespace (Unicode whitespace for
    /// UTF-8 strings).
    pub fn blank(&self) -> bool {
        match (self.binary, std::str::from_utf8(&self.bytes)) {
            (false, Ok(s)) => s.chars().all(char::is_whitespace),
            _ => self.bytes.iter().all(|b| matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')),
        }
    }

    pub fn text(&self) -> Option<&str> {
        std::str::from_utf8(&self.bytes).ok()
    }
}

/// `make_call` maps every non-String argument to nil.
pub(super) type Arg = Option<RStr>;

pub(super) struct Call {
    pub op: &'static Op,
    pub args: Vec<Arg>,
}

/// An exception escaping the SOAP middleware. This endpoint runs before
/// controller dispatch, so faults go to the HTML exception page even under /api.
#[derive(Debug)]
pub(super) struct Fault(pub &'static str, pub String);

fn encoding_error(message: impl Into<String>) -> Fault {
    Fault("SOAP::EncodingStyle::Handler::EncodingStyleError", message.into())
}

/// StreamHandler.parse_media_type echoes the original case of the charset.
fn charset(content_type: Option<&str>) -> Option<String> {
    let ct = content_type?;
    let lower = ct.to_ascii_lowercase();
    let rest = lower.strip_prefix("text/xml")?;
    if rest.is_empty() {
        return Some("utf-8".into());
    }
    let value = rest.trim_start().strip_prefix(';')?.trim_start().strip_prefix("charset=")?;
    let raw = &ct[ct.len() - value.len()..];
    let value = raw.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(raw);
    (!value.is_empty() && !value.contains('"')).then(|| value.to_string())
}

fn header_param<'a>(ct: &'a str, name: &str) -> Option<&'a str> {
    ct.split(';').skip(1).find_map(|param| {
        let (key, value) = param.trim().split_once('=')?;
        key.trim().eq_ignore_ascii_case(name).then(|| value.trim().trim_matches('"'))
    })
}

/// MIMEMessage.parse uses the part named by start, defaulting to the first.
/// An attachment maps to a SOAP object, not a String, in make_call.
fn mime_root<'a>(ct: &str, body: &'a [u8]) -> Result<(&'a str, &'a [u8]), Fault> {
    let invalid = || Fault("SOAP::MIMEMessage::MIMEMessageError", "This message contains no valid parts!".into());
    let boundary = header_param(ct, "boundary").filter(|s| !s.is_empty()).ok_or_else(invalid)?;
    // Rack has read multipart bodies with a recognized boundary by
    // the time Soap4r::Middleware calls rack.input.read without rewinding.
    if body.starts_with(format!("--{boundary}\r\n").as_bytes()) {
        return Err(invalid());
    }
    let marker = format!("--{boundary}");
    let start = header_param(ct, "start").map(|s| s.trim_matches(['<', '>']));
    let mut part = None;
    let mut offset = 0;
    for line in body.split_inclusive(|b| *b == b'\n') {
        let line_start = offset;
        offset += line.len();
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.strip_suffix(b"--").unwrap_or(line) != marker.as_bytes() {
            continue;
        }
        if let Some(begin) = part.replace(offset) {
            let data = &body[begin..line_start];
            let (header, content) = data.windows(4).position(|w| w == b"\r\n\r\n").map(|i| (&data[..i], &data[i+4..]))
                .or_else(|| data.windows(2).position(|w| w == b"\n\n").map(|i| (&data[..i], &data[i+2..])))
                .ok_or_else(invalid)?;
            let header = std::str::from_utf8(header).map_err(|_| invalid())?;
            let field = |key: &str| header.lines().find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case(key).then(|| value.trim())
            });
            if start.is_none() || start == field("content-id").map(|s| s.trim_matches(['<', '>'])) {
                return Ok((field("content-type").ok_or_else(invalid)?, content));
            }
        }
    }
    Err(invalid())
}

pub(super) fn request(ct: Option<&str>, body: &[u8]) -> Result<(Option<String>, Call), Fault> {
    let (ct, body) = match ct {
        Some(ct) if ct.split(';').next().unwrap_or_default().trim().eq_ignore_ascii_case("multipart/related") => {
            let (inner, data) = mime_root(ct, body)?;
            (Some(inner), data)
        }
        _ => (ct, body),
    };
    let charset = charset(ct);
    let converted;
    let xml = match charset.as_deref().unwrap_or_default().to_ascii_lowercase().as_str() {
        "iso-8859-1" | "iso8859-1" => {
            converted = body.iter().copied().map(char::from).collect::<String>();
            converted.as_bytes()
        }
        "utf-8" | "utf8" | "us-ascii" | "ascii" | "" => body,
        _ => return Err(Fault("XSD::Charset::CharsetConversionError", "Converter not found: X_UNKNOWN -> UTF8".into())),
    };
    let parsed = parse(xml)?;
    Ok((charset, parsed))
}

fn parse(body: &[u8]) -> Result<Call, Fault> {
    let text = std::str::from_utf8(body)
        .map_err(|_| Fault("ArgumentError", "invalid byte sequence in UTF-8".into()))?
        .trim_start_matches('\u{feff}');
    // REXML accepts the driver's literal NUL sentinel. Avoid confusing an
    // actual private-use character in the XML with the polling sentinel.
    let stand_in = if text.contains('\0') {
        ('\u{E000}'..='\u{F8FF}').find(|&c| !text.contains(c))
    } else {
        None
    };
    let replaced;
    let xml = if let Some(c) = stand_in {
        replaced = text.replace('\0', &c.to_string());
        &replaced
    } else {
        text
    };
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| {
            // REXML has consumed the start tag's name, and expects
            // attributes or a closing '>' when the stream ends.
            let unfinished_tag = xml.rsplit_once('<').is_some_and(|(_, name)| {
                name.starts_with(|c: char| c.is_alphabetic() || c == '_')
                    && name.chars().all(|c| c.is_alphanumeric() || matches!(c, ':' | '_' | '.' | '-'))
            });
            let message = if unfinished_tag {
                format!("Invalid attribute name: <>\nLine: {}\nPosition: {}\nLast 80 unconsumed characters:\n",
                    xml.lines().count(), xml.len())
            } else if matches!(e, roxmltree::Error::UnclosedRootNode) {
                let mut stack = Vec::new();
                for tag in xml.split('<').skip(1).filter_map(|s| s.split_once('>').map(|t| t.0.trim())) {
                    if tag.starts_with('/') {
                        stack.pop();
                    } else if !tag.starts_with(['?', '!']) && !tag.ends_with('/') &&
                        let Some(name) = tag.split_whitespace().next()
                    {
                        stack.push(name);
                    }
                }
                format!("Missing end tag for '/{}'\nLine: {}\nPosition: {}\nLast 80 unconsumed characters:\n",
                    stack.join("/"), xml.lines().count(), xml.len())
            } else {
                e.to_string()
            };
            Fault("REXML::ParseException", message)
        })?;
    let env = doc.root_element();
    let missing = || Fault("NoMethodError", "undefined method 'body' for an instance of SOAP::SOAPStruct".into());
    if !env.has_tag_name((ENV_NS, "Envelope")) {
        return Err(missing());
    }
    let body = env.children().find(|n| n.has_tag_name((ENV_NS, "Body"))).ok_or_else(missing)?;
    let operation = body.children().find(|n| n.is_element())
        .ok_or_else(|| Fault("ArgumentError", "illegal SOAP marshal format".into()))?;
    let tag = operation.tag_name();
    let op = OPS.iter().find(|op| tag.namespace() == Some(API_NS) && op.name == tag.name())
        .ok_or_else(|| Fault("SOAP::RPCRoutingError", format!(
            "operation: {{{}}}{} not supported", tag.namespace().unwrap_or_default(), tag.name()
        )))?;
    let mut refs = std::collections::HashMap::new();
    for node in body.descendants().filter(|n| n.is_element()) {
        if let Some(id) = node.attribute("id") {
            refs.entry(id).or_insert(node);
        }
    }
    let mut args = Vec::new();
    for mut param in operation.children().filter(|n| n.is_element()) {
        let mut visited = std::collections::HashSet::new();
        while let Some(href) = param.attribute("href") {
            if href.starts_with("cid:") {
                break;
            }
            let id = href.strip_prefix('#')
                .ok_or_else(|| Fault("ArgumentError", format!("illegal refid {href}")))?;
            if !visited.insert(id) {
                return Err(encoding_error(format!("unresolved reference: {id}")));
            }
            param = *refs.get(id).ok_or_else(|| encoding_error(format!("unresolved reference: {id}")))?;
        }
        args.push(arg(param, stand_in)?);
    }
    Ok(Call { op, args })
}

fn arg(p: roxmltree::Node, stand_in: Option<char>) -> Result<Arg, Fault> {
    if matches!(p.attribute((XSI_NS, "nil")), Some("true" | "1")) || p.attribute("href").is_some() {
        return Ok(None);
    }
    let ty = p.attribute((XSI_NS, "type"));
    let mut text: String = p.children().filter(|c| c.is_text()).filter_map(|c| c.text()).collect();
    if let Some(c) = stand_in {
        text = text.replace(c, "\0");
    }
    if p.children().any(|c| c.is_element()) {
        return if ty.is_some() && !text.trim().is_empty() {
            Err(encoding_error("illegal parent: "))
        } else {
            Ok(None)
        };
    }
    if ty.is_none() && text.is_empty() {
        return Ok(None);
    }
    let kind = ty.and_then(|t| t.split_once(':')).and_then(|(prefix, local)| {
        matches!(p.lookup_namespace_uri(Some(prefix)), Some(XSD_NS | ENC_NS)).then_some(local)
    });
    match kind {
        Some("base64Binary" | "base64") => Ok(Some(RStr { bytes: decode_ruby_base64(text.as_bytes()), binary: true })),
        Some("hexBinary") => {
            let mut bytes = Vec::new();
            let mut digits = text.chars().filter(|ch| !ch.is_ascii_whitespace());
            while let Some(hi) = digits.next() {
                let lo = digits.next().unwrap_or('0');
                let Some(byte) = hi.to_digit(16).zip(lo.to_digit(16)) else {
                    return Err(Fault("XSD::ValueSpaceError", format!("{{{XSD_NS}}}hexBinary: cannot accept '{text}'")));
                };
                bytes.push((byte.0 * 16 + byte.1) as u8);
            }
            Ok(Some(RStr { bytes, binary: true }))
        }
        Some(t @ ("int" | "integer" | "long" | "short" | "byte" | "unsignedInt" | "unsignedLong" |
                  "unsignedShort" | "unsignedByte")) => {
            if text.trim().parse::<i128>().is_err() {
                return Err(Fault("XSD::ValueSpaceError", format!("{{{XSD_NS}}}{t}: cannot accept '{text}'")));
            }
            Ok(None)
        }
        Some("boolean" | "float" | "double" | "dateTime" | "date" | "time" | "anyURI" | "QName") => Ok(None),
        _ => Ok(Some(RStr { bytes: text.into_bytes(), binary: false })),
    }
}


/// Ruby `Base64.decode64` (`String#unpack1("m")`): ignores non-base64 bytes,
/// stops at `=`, and decodes 2- or 3-char trailing groups without padding.
fn decode_ruby_base64(input: &[u8]) -> Vec<u8> {
    let mut vals = Vec::with_capacity(input.len());
    for &b in input {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => continue,
        };
        vals.push(v);
    }
    let mut out = Vec::with_capacity(vals.len() * 3 / 4);
    for chunk in vals.chunks(4) {
        match chunk {
            [a, b, c, d] => {
                out.push((a << 2) | (b >> 4));
                out.push((b << 4) | (c >> 2));
                out.push((c << 6) | d);
            }
            [a, b, c] => {
                out.push((a << 2) | (b >> 4));
                out.push((b << 4) | (c >> 2));
            }
            [a, b] => {
                out.push((a << 2) | (b >> 4));
            }
            _ => {}
        }
    }
    out
}

/// One returned value, as `Mapping.obj2soap` writes it.
pub(super) enum Out {
    Str(String),
    Int(i64),
    /// An `NVPairList` of (name, value) pairs.
    List(Vec<(Option<String>, String)>),
}

/// `SOAP::Generator#get_encoded`.
fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\r' => out.push_str("&#xd;"),
            c => out.push(c),
        }
    }
    out
}

fn string_el(buf: &mut String, indent: &str, name: &str, v: Option<&str>) {
    match v {
        Some(v) => buf.push_str(&format!("\n{indent}<{name} xsi:type=\"xsd:string\">{}</{name}>", esc(v))),
        None => buf.push_str(&format!("\n{indent}<{name} xsi:nil=\"true\"></{name}>")),
    }
}

fn envelope() -> String {
    String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\" ?>\n\
         <env:Envelope xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"\n    \
         xmlns:xsd=\"http://www.w3.org/2001/XMLSchema\"\n    \
         xmlns:env=\"http://schemas.xmlsoap.org/soap/envelope/\">\n  <env:Body>",
    )
}

/// Soap4r::Middleware#setup_response raises the serialized SOAP fault.
pub(super) fn server_fault(message: &str) -> Fault {
    let mut buf = envelope();
    buf.push_str(&format!("\n    <env:Fault xmlns:n1=\"{ENC_NS}\"\n        env:encodingStyle=\"{ENC_NS}\">"));
    buf.push_str("\n      <faultcode>env:Server</faultcode>");
    string_el(&mut buf, "      ", "faultstring", Some(message));
    string_el(&mut buf, "      ", "faultactor", Some("Class"));
    if message == "NotImplementedError" {
        // This ScriptError serializes its cause, unlike an ArgumentError.
        // The Rust service has no Ruby backtrace to attach.
        buf.push_str(r#"
      <detail xmlns:n2="http://www.ruby-lang.org/xmlns/ruby/type/custom"
          xsi:type="n2:SOAPException">
        <excn_type_name xsi:type="xsd:string">NotImplementedError</excn_type_name>
        <cause xmlns:n3="http://www.ruby-lang.org/xmlns/ruby/type/1.6"
            xsi:type="n3:NotImplementedError">
          <message xsi:type="xsd:string">NotImplementedError</message>
          <backtrace n1:arrayType="xsd:anyType[0]"
              xsi:type="n1:Array"></backtrace>
        </cause>
      </detail>"#);
    } else {
        string_el(&mut buf, "      ", "detail", Some(
            "failed to serialize detail object: Cannot map SOAP::Mapping::SOAPException to SOAP/OM."
        ));
    }
    buf.push_str("\n    </env:Fault>\n  </env:Body>\n</env:Envelope>");
    Fault("RuntimeError", buf)
}

/// The response envelope: `result[0]` is `errorStatus`, then one value per
/// `out` parameter; a missing one is nil.
pub(super) fn response(op: &Op, result: &[Option<Out>]) -> String {
    let mut buf = envelope();
    buf.push_str(&format!(
        "\n    <n1:{}Response env:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"\n        \
         xmlns:n1=\"urn:RespondusAPI\">",
        op.name
    ));
    let names = std::iter::once("errorStatus").chain(op.outs.iter().copied());
    for (i, name) in names.enumerate() {
        match result.get(i).and_then(Option::as_ref) {
            None => string_el(&mut buf, "      ", name, None),
            Some(Out::Str(s)) => string_el(&mut buf, "      ", name, Some(s)),
            Some(Out::Int(n)) => buf.push_str(&format!("\n      <{name} xsi:type=\"xsd:int\">{n}</{name}>")),
            Some(Out::List(items)) if items.is_empty() => {
                buf.push_str(&format!("\n      <{name} xsi:type=\"n1:NVPairList\"></{name}>"));
            }
            Some(Out::List(items)) => {
                buf.push_str(&format!("\n      <{name} xsi:type=\"n1:NVPairList\">"));
                for (n, v) in items {
                    buf.push_str("\n        <item xsi:type=\"n1:NVPair\">");
                    string_el(&mut buf, "          ", "name", n.as_deref());
                    string_el(&mut buf, "          ", "value", Some(v));
                    buf.push_str("\n        </item>");
                }
                buf.push_str(&format!("\n      </{name}>"));
            }
        }
    }
    buf.push_str(&format!("\n    </n1:{}Response>\n  </env:Body>\n</env:Envelope>", op.name));
    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charsets_like_parse_media_type() {
        assert_eq!(charset(None), None);
        assert_eq!(charset(Some("application/soap+xml")), None);
        assert_eq!(charset(Some("text/xml")), Some("utf-8".into()));
        assert_eq!(charset(Some("text/xml; charset=\"UTF-8\"")), Some("UTF-8".into()));
        assert_eq!(charset(Some("text/xml;charset=utf-8")), Some("utf-8".into()));
        assert_eq!(charset(Some("text/xml; charset=iso-8859-1")).as_deref(), Some("iso-8859-1"));
    }

    #[test]
    fn reads_the_spec_driver_request() {
        let body = "<?xml version=\"1.0\" encoding=\"utf-8\" ?>\n<env:Envelope xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"\n    xmlns:xsd=\"http://www.w3.org/2001/XMLSchema\"\n    xmlns:env=\"http://schemas.xmlsoap.org/soap/envelope/\">\n  <env:Body>\n    <n1:PublishServerItem env:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"\n        xmlns:n1=\"urn:RespondusAPI\">\n      <userName xsi:type=\"xsd:string\">u&amp;</userName>\n      <password xsi:nil=\"true\"></password>\n      <context xsi:type=\"xsd:string\"></context>\n      <fileData xsi:type=\"xsd:string\">\0</fileData>\n    </n1:PublishServerItem>\n  </env:Body>\n</env:Envelope>";
        let call = parse(body.as_bytes()).unwrap();
        assert_eq!(call.op.name, "PublishServerItem");
        assert_eq!(call.args[0].as_ref().unwrap().bytes, b"u&");
        assert_eq!(call.args[1], None);
        assert_eq!(call.args[2].as_ref().unwrap().bytes, b"");
        assert_eq!(call.args[3].as_ref().unwrap().bytes, b"\0");
    }

    #[test]
    fn resolves_multi_refs() {
        // the spec driver's IdentifyServer("", "", ""): one frozen "" object
        let body = "<?xml version=\"1.0\" encoding=\"utf-8\" ?>\n<env:Envelope xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"\n    xmlns:xsd=\"http://www.w3.org/2001/XMLSchema\"\n    xmlns:env=\"http://schemas.xmlsoap.org/soap/envelope/\">\n  <env:Body>\n    <n1:IdentifyServer env:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"\n        xmlns:n1=\"urn:RespondusAPI\">\n      <userName href=\"#id13984\"></userName>\n      <password href=\"#id13984\"></password>\n      <context href=\"#id13984\"></context>\n    </n1:IdentifyServer>\n    <userName env:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"\n        xsi:type=\"xsd:string\"\n        id=\"id13984\"></userName>\n  </env:Body>\n</env:Envelope>";
        let call = parse(body.as_bytes()).unwrap();
        assert_eq!(call.args.len(), 3);
        assert!(call.args.iter().all(|a| a.as_ref().unwrap().bytes.is_empty()));
        assert!(parse(body.replace("#id13984\"></context>", "#nope\"></context>").as_bytes()).is_err());
        assert!(parse(body.replace(" href=\"#id13984\"></context>", "></context>").as_bytes()).is_ok());
        assert!(parse(body.replace("href=\"#id13984\"", "xsi:type=\"xsd:string\"").as_bytes()).is_ok());
    }

    #[test]
    fn escapes_like_soap4r() {
        assert_eq!(esc("a<&>\"'\r\tb é"), "a&lt;&amp;&gt;&quot;&apos;&#xd;\tb é");
    }
}
