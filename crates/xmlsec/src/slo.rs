//! Single logout messages: reading an IdP's `LogoutRequest` or
//! `LogoutResponse`, and building the ones Canvas sends
//! (`to_s(pretty: false)` of `SAML2::LogoutRequest.initiate` and
//! `LogoutResponse.respond_to`).

use crate::dsig::IdMap;
use crate::keys::Certificate;
use crate::saml::{self, Kind, NameId, ParseError, Raised, child, children, content};
use crate::{ns, schema};

/// What the logout endpoint reads from a message.
#[derive(Debug, Clone, Default)]
pub struct Message {
    pub kind: Option<Kind>,
    pub id: Option<String>,
    /// `issuer&.id`
    pub issuer: Option<String>,
    pub destination: Option<String>,
    pub in_response_to: Option<String>,
    /// a `LogoutRequest`'s `saml:NameID`
    pub name_id: Option<NameId>,
    pub session_index: Vec<String>,
    /// a `LogoutResponse`'s status codes, outermost first
    pub status_codes: Vec<String>,
    pub status_message: Option<String>,
    pub status_detail: Option<String>,
}

impl Message {
    /// `status.success?`
    pub fn success(&self) -> bool {
        self.status_codes.first().map(String::as_str) == Some(saml::STATUS_SUCCESS)
    }
}

/// `Message.parse(xml)` and the fields read from it.
pub fn parse(xml: &str) -> Result<Message, ParseError> {
    let kind = saml::message_kind(xml)?;
    let doc = crate::parse(xml).map_err(|_| ParseError::Corrupt)?;
    let root = doc.root_element();
    let mut m = Message {
        kind: Some(kind),
        id: root.attribute("ID").map(str::to_string),
        issuer: saml::issuer(root),
        destination: root.attribute("Destination").map(str::to_string),
        in_response_to: root.attribute("InResponseTo").map(str::to_string),
        name_id: child(root, ns::SAML, "NameID").map(saml::name_id),
        session_index: children(root, ns::SAMLP, "SessionIndex").map(content).collect(),
        ..Default::default()
    };
    if let Some(status) = child(root, ns::SAMLP, "Status") {
        let mut code = child(status, ns::SAMLP, "StatusCode");
        while let Some(c) = code {
            m.status_codes.push(c.attribute("Value").unwrap_or_default().to_string());
            code = child(c, ns::SAMLP, "StatusCode");
        }
        m.status_message = child(status, ns::SAMLP, "StatusMessage").map(content);
        m.status_detail = child(status, ns::SAMLP, "StatusDetail").map(content);
    }
    Ok(m)
}

/// `valid_schema?`
pub fn valid_schema(xml: &str) -> bool {
    crate::parse(xml).is_ok_and(|doc| schema::validate(schema::protocol(), &doc).errors.is_empty())
}

/// `signed?`
pub fn signed(xml: &str) -> bool {
    crate::parse(xml).is_ok_and(|doc| saml::signature_for(&doc, doc.root_element()).ok().flatten().is_some())
}

/// `validate_signature(cert: certificates)`: the errors.
pub fn validate_signature(xml: &str, certs: &[Certificate]) -> Result<Vec<String>, Raised> {
    let doc = crate::parse(xml).map_err(|e| Raised { class: "Nokogiri::XML::SyntaxError", message: e.to_string() })?;
    let root = doc.root_element();
    let sig = saml::signature_for(&doc, root)?;
    let ids = IdMap::root_only(&doc);
    saml::validate_signature(&doc, &ids, sig, &[], &[], certs)
}

fn open(name: &str, id: &str, issue_instant: &str, destination: Option<&str>) -> String {
    let mut s = format!(
        "<samlp:{name} xmlns:samlp=\"{}\" xmlns:saml=\"{}\" ID=\"{}\" Version=\"2.0\" IssueInstant=\"{}\"",
        ns::SAMLP,
        ns::SAML,
        crate::xml_attr(id),
        crate::xml_attr(issue_instant)
    );
    if let Some(d) = destination {
        s.push_str(&format!(" Destination=\"{}\"", crate::xml_attr(d)));
    }
    s
}

fn element(name: &str, value: Option<&str>) -> String {
    match value {
        None | Some("") => format!("<{name}/>"),
        Some(v) => format!("<{name}>{}</{name}>", crate::xml_text(v)),
    }
}

/// `SAML2::LogoutRequest.initiate(idp, NameID.new(issuer), name_id, session_index)`
pub fn logout_request_xml(
    id: &str,
    issue_instant: &str,
    destination: Option<&str>,
    issuer: &str,
    name_id: &NameIdOut,
    session_index: &[String],
) -> String {
    let mut s = open("LogoutRequest", id, issue_instant, destination);
    s.push('>');
    s.push_str(&element("saml:Issuer", Some(issuer)));
    s.push_str("<saml:NameID");
    for (k, v) in [("Format", &name_id.format), ("NameQualifier", &name_id.name_qualifier), ("SPNameQualifier", &name_id.sp_name_qualifier)] {
        if let Some(v) = v {
            s.push_str(&format!(" {k}=\"{}\"", crate::xml_attr(v)));
        }
    }
    match name_id.id.as_deref() {
        None | Some("") => s.push_str("/>"),
        Some(v) => s.push_str(&format!(">{}</saml:NameID>", crate::xml_text(v))),
    }
    for idx in session_index {
        s.push_str(&element("samlp:SessionIndex", Some(idx)));
    }
    s.push_str("</samlp:LogoutRequest>\n");
    s
}

/// A `SAML2::NameID` built from session values (any part may be nil).
#[derive(Debug, Clone, Default)]
pub struct NameIdOut {
    pub id: Option<String>,
    pub format: Option<String>,
    pub name_qualifier: Option<String>,
    pub sp_name_qualifier: Option<String>,
}

/// `SAML2::LogoutResponse.respond_to(request, idp, NameID.new(issuer), status, message:)`
pub fn logout_response_xml(
    id: &str,
    issue_instant: &str,
    destination: Option<&str>,
    in_response_to: Option<&str>,
    issuer: &str,
    status: &str,
    message: Option<&str>,
) -> String {
    let mut s = open("LogoutResponse", id, issue_instant, destination);
    if let Some(irt) = in_response_to {
        s.push_str(&format!(" InResponseTo=\"{}\"", crate::xml_attr(irt)));
    }
    s.push('>');
    s.push_str(&element("saml:Issuer", Some(issuer)));
    s.push_str(&format!("<samlp:Status><samlp:StatusCode Value=\"{}\"/>", crate::xml_attr(status)));
    if let Some(m) = message {
        s.push_str(&element("samlp:StatusMessage", Some(m)));
    }
    s.push_str("</samlp:Status></samlp:LogoutResponse>\n");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_like_saml2() {
        let nid = NameIdOut {
            id: Some("bob@x".into()),
            format: Some("urn:oasis:names:tc:SAML:1.1:nameid-format:emailAddress".into()),
            name_qualifier: Some("nq".into()),
            sp_name_qualifier: None,
        };
        let xml = logout_request_xml("_1", "2026-12-14T02:35:35Z", Some("https://idp.example.com/slo?a=1&b=x y"), "http://canvas/saml2", &nid, &["sess1".into()]);
        assert_eq!(xml, r#"<samlp:LogoutRequest xmlns:samlp="urn:oasis:names:tc:SAML:2.0:protocol" xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion" ID="_1" Version="2.0" IssueInstant="2026-12-14T02:35:35Z" Destination="https://idp.example.com/slo?a=1&amp;b=x y"><saml:Issuer>http://canvas/saml2</saml:Issuer><saml:NameID Format="urn:oasis:names:tc:SAML:1.1:nameid-format:emailAddress" NameQualifier="nq">bob@x</saml:NameID><samlp:SessionIndex>sess1</samlp:SessionIndex></samlp:LogoutRequest>
"#);
        let empty = logout_request_xml("_2", "t", None, "i", &NameIdOut::default(), &[]);
        assert!(empty.ends_with("<saml:Issuer>i</saml:Issuer><saml:NameID/></samlp:LogoutRequest>\n"));
        let resp = logout_response_xml("_3", "2026-12-14T02:35:35Z", Some("https://idp.example.com/slo-resp"), Some("_1"), "http://canvas/saml2", "urn:oasis:names:tc:SAML:2.0:status:Responder", Some("No current session"));
        assert_eq!(resp, r#"<samlp:LogoutResponse xmlns:samlp="urn:oasis:names:tc:SAML:2.0:protocol" xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion" ID="_3" Version="2.0" IssueInstant="2026-12-14T02:35:35Z" Destination="https://idp.example.com/slo-resp" InResponseTo="_1"><saml:Issuer>http://canvas/saml2</saml:Issuer><samlp:Status><samlp:StatusCode Value="urn:oasis:names:tc:SAML:2.0:status:Responder"/><samlp:StatusMessage>No current session</samlp:StatusMessage></samlp:Status></samlp:LogoutResponse>
"#);
        let m = parse(&resp).unwrap();
        assert!(!m.success());
        assert_eq!(m.in_response_to.as_deref(), Some("_1"));
        assert_eq!(m.issuer.as_deref(), Some("http://canvas/saml2"));
    }
}
