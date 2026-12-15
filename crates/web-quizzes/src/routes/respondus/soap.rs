//! The SOAP 1.1 rpc/encoded messages soap4r reads and writes for the
//! Respondus API (`soap4r-middleware`, `SOAP::RPC::Router`).

pub use canvas_web_core::routes::respondus::soap::*;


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
