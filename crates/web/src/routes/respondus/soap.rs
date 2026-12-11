//! The SOAP 1.1 rpc/encoded messages soap4r reads and writes for the
//! Respondus API (`soap4r-middleware`, `SOAP::RPC::Router`). Anything
//! outside the shapes soap4r is known to read the same way falls back.

use crate::api::Fallback;

const ENV_NS: &str = "http://schemas.xmlsoap.org/soap/envelope/";
const ENC_NS: &str = "http://schemas.xmlsoap.org/soap/encoding/";
const XSD_NS: &str = "http://www.w3.org/2001/XMLSchema";
const XSI_NS: &str = "http://www.w3.org/2001/XMLSchema-instance";
const API_NS: &str = "urn:RespondusAPI";
/// Stands in for NUL while parsing: REXML reads a raw NUL in a value (the
/// spec's polling `fileData`), roxmltree refuses it.
const NUL_STAND_IN: char = '\u{E000}';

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

/// `parse_media_type`: the request's charset when its Content-Type is
/// `text/xml`, else none; the response's Content-Type echoes it. Only UTF-8
/// is read the same way.
pub(super) fn charset(content_type: Option<&str>) -> Result<Option<String>, Fallback> {
    let Some(ct) = content_type else { return Ok(None) };
    if ct.contains('\n') {
        return Err(Fallback("respondus multi-line Content-Type"));
    }
    let lower = ct.to_ascii_lowercase();
    if lower.starts_with("multipart/") {
        return Err(Fallback("respondus MIME SOAP request"));
    }
    let Some(rest) = lower.strip_prefix("text/xml") else { return Ok(None) };
    if rest.is_empty() {
        return Ok(Some("utf-8".into()));
    }
    // `\s*;\s*charset=([^"]+|"[^"]+")`
    let rest = rest.trim_start_matches(char::is_whitespace);
    let Some(rest) = rest.strip_prefix(';') else { return Ok(None) };
    let rest = rest.trim_start_matches(char::is_whitespace);
    let Some(value) = rest.strip_prefix("charset=") else { return Ok(None) };
    let start = ct.len() - value.len();
    let raw = &ct[start..];
    let ok = (raw.starts_with('"') && raw.len() > 2 && raw.ends_with('"') && !raw[1..raw.len() - 1].contains('"'))
        || (!raw.is_empty() && !raw.contains('"'));
    if !ok {
        return Ok(None);
    }
    let charset = raw.replace('"', "");
    if !charset.eq_ignore_ascii_case("utf-8") {
        return Err(Fallback("respondus non-UTF-8 charset"));
    }
    Ok(Some(charset))
}

pub(super) fn parse(body: &[u8]) -> Result<Call, Fallback> {
    let text = std::str::from_utf8(body).map_err(|_| Fallback("respondus non-UTF-8 body"))?;
    if text.contains(NUL_STAND_IN) || text.starts_with('\u{feff}') {
        return Err(Fallback("respondus body shape"));
    }
    if let Some(decl) = text.strip_prefix("<?xml").and_then(|r| r.split_once("?>")).map(|(d, _)| d) {
        let lower = decl.to_ascii_lowercase();
        if let Some(i) = lower.find("encoding") {
            let v = lower[i + 8..].trim_start().trim_start_matches('=').trim_start();
            let v = v.trim_start_matches(['"', '\'']);
            if !v.starts_with("utf-8") || !matches!(v.as_bytes().get(5), Some(b'"' | b'\'')) {
                return Err(Fallback("respondus non-UTF-8 XML"));
            }
        }
    }
    if text.contains("<!") {
        // DOCTYPE, CDATA or comments: REXML's reading isn't proven the same
        return Err(Fallback("respondus XML markup"));
    }
    let owned = text.replace('\0', &NUL_STAND_IN.to_string());
    let doc = roxmltree::Document::parse(&owned).map_err(|_| Fallback("respondus malformed XML"))?;
    let env = doc.root_element();
    if !is(env, ENV_NS, "Envelope") || has_attrs(env) {
        return Err(Fallback("respondus envelope shape"));
    }
    let body_el = match elements(env)?.as_slice() {
        [b] if is(*b, ENV_NS, "Body") => *b,
        [h, b] if is(*h, ENV_NS, "Header") && is(*b, ENV_NS, "Body") && elements(*h)?.is_empty() && !has_attrs(*h) => *b,
        _ => return Err(Fallback("respondus envelope shape")),
    };
    if has_attrs(body_el) {
        return Err(Fallback("respondus body attributes"));
    }
    // soap4r writes an object passed twice (a frozen "" literal) once, as a
    // multi-ref element after the operation that each use points to by href
    let Some((&op_el, targets)) = elements(body_el)?.split_first().map(|(o, t)| (o, t.to_vec())) else {
        return Err(Fallback("respondus body shape"));
    };
    let mut refs = Vec::new();
    for t in targets {
        let id = t.attribute("id").ok_or(Fallback("respondus body shape"))?;
        if t.attribute((ENV_NS, "encodingStyle")) != Some(ENC_NS) || refs.iter().any(|(i, _, _)| *i == id) {
            return Err(Fallback("respondus multi-ref shape"));
        }
        refs.push((id, t, false));
    }
    if op_el.tag_name().namespace() != Some(API_NS) {
        return Err(Fallback("respondus unknown operation"));
    }
    let op = OPS
        .iter()
        .find(|o| o.name == op_el.tag_name().name())
        .ok_or(Fallback("respondus unknown operation"))?;
    if op_el.attributes().any(|a| !(a.namespace() == Some(ENV_NS) && a.name() == "encodingStyle")) {
        return Err(Fallback("respondus operation attributes"));
    }
    let style = op_el
        .ancestors()
        .find_map(|n| n.attribute((ENV_NS, "encodingStyle")));
    if style != Some(ENC_NS) {
        return Err(Fallback("respondus non-encoded request"));
    }
    let mut args = Vec::new();
    for p in elements(op_el)? {
        let href = p.attribute("href").filter(|_| p.attributes().len() == 1 && p.children().next().is_none());
        let a = match href {
            Some(h) => {
                let id = h.strip_prefix('#').ok_or(Fallback("respondus multi-ref shape"))?;
                let r = refs.iter_mut().find(|(i, _, _)| *i == id).ok_or(Fallback("respondus multi-ref shape"))?;
                r.2 = true;
                arg(r.1, true)?
            }
            None => arg(p, false)?,
        };
        args.push(a);
    }
    if refs.iter().any(|r| !r.2) {
        return Err(Fallback("respondus multi-ref shape"));
    }
    Ok(Call { op, args })
}

fn is(n: roxmltree::Node, ns: &str, name: &str) -> bool {
    n.tag_name().namespace() == Some(ns) && n.tag_name().name() == name
}

fn has_attrs(n: roxmltree::Node) -> bool {
    n.attributes().len() > 0
}

/// The element children, refusing non-blank text and other node kinds.
fn elements<'a, 'i>(n: roxmltree::Node<'a, 'i>) -> Result<Vec<roxmltree::Node<'a, 'i>>, Fallback> {
    let mut out = Vec::new();
    for c in n.children() {
        if c.is_element() {
            out.push(c);
        } else if !(c.is_text() && c.text().is_some_and(|t| t.chars().all(|ch| matches!(ch, ' ' | '\t' | '\n' | '\r')))) {
            return Err(Fallback("respondus mixed content"));
        }
    }
    Ok(out)
}

/// One parameter; a multi-ref `target` also carries its id and encodingStyle.
fn arg(p: roxmltree::Node, target: bool) -> Result<Arg, Fallback> {
    let mut ty = None;
    let mut nil = false;
    for a in p.attributes() {
        match (a.namespace(), a.name()) {
            (Some(XSI_NS), "type") => ty = Some(a.value()),
            (Some(XSI_NS), "nil") if a.value() == "true" => nil = true,
            (None, "id") | (Some(ENV_NS), "encodingStyle") if target => {}
            _ => return Err(Fallback("respondus parameter attributes")),
        }
    }
    let mut text = String::new();
    for c in p.children() {
        match c.text() {
            Some(t) if c.is_text() => text.push_str(t),
            _ => return Err(Fallback("respondus structured parameter")),
        }
    }
    let text = text.replace(NUL_STAND_IN, "\0");
    if nil {
        return Ok(None);
    }
    let kind = match ty {
        None => "string",
        Some(t) => {
            let (prefix, local) = t.split_once(':').ok_or(Fallback("respondus parameter type"))?;
            match (p.lookup_namespace_uri(Some(prefix)), local) {
                (Some(XSD_NS), "string") | (Some(ENC_NS), "string") => "string",
                (Some(XSD_NS), "base64Binary") | (Some(ENC_NS), "base64") => "base64",
                (
                    Some(XSD_NS | ENC_NS),
                    "int" | "integer" | "long" | "short" | "byte" | "unsignedInt" | "unsignedLong"
                    | "unsignedShort" | "unsignedByte" | "boolean" | "float" | "double" | "decimal"
                    | "dateTime" | "date" | "time",
                ) => return Ok(None),
                _ => return Err(Fallback("respondus parameter type")),
            }
        }
    };
    if kind == "string" {
        return Ok(Some(RStr { bytes: text.into_bytes(), binary: false }));
    }
    Ok(Some(RStr { bytes: decode_ruby_base64(text.as_bytes()), binary: true }))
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

/// The response envelope: `result[0]` is `errorStatus`, then one value per
/// `out` parameter; a missing one is nil.
pub(super) fn response(op: &Op, result: &[Option<Out>]) -> String {
    let mut buf = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\" ?>\n\
         <env:Envelope xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"\n    \
         xmlns:xsd=\"http://www.w3.org/2001/XMLSchema\"\n    \
         xmlns:env=\"http://schemas.xmlsoap.org/soap/envelope/\">\n  <env:Body>",
    );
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
        assert_eq!(charset(None).ok(), Some(None));
        assert_eq!(charset(Some("application/soap+xml")).ok(), Some(None));
        assert_eq!(charset(Some("text/xml")).ok(), Some(Some("utf-8".into())));
        assert_eq!(charset(Some("text/xml; charset=\"UTF-8\"")).ok(), Some(Some("UTF-8".into())));
        assert_eq!(charset(Some("text/xml;charset=utf-8")).ok(), Some(Some("utf-8".into())));
        assert!(charset(Some("text/xml; charset=iso-8859-1")).is_err());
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
        assert!(parse(body.replace("href=\"#id13984\"", "xsi:type=\"xsd:string\"").as_bytes()).is_err());
    }

    #[test]
    fn escapes_like_soap4r() {
        assert_eq!(esc("a<&>\"'\r\tb é"), "a&lt;&amp;&gt;&quot;&apos;&#xd;\tb é");
    }
}
