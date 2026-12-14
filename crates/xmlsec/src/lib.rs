//! A pure-Rust XML signature and encryption checker for SAML, matching
//! what the `saml2` gem accepts through nokogiri and libxmlsec1.

pub mod c14n;
pub mod dsig;
pub mod keys;
pub mod metadata;
pub mod saml;
pub mod schema;
pub mod slo;
pub mod xenc;

pub mod ns {
    pub const DSIG: &str = "http://www.w3.org/2000/09/xmldsig#";
    pub const XENC: &str = "http://www.w3.org/2001/04/xmlenc#";
    pub const XENC11: &str = "http://www.w3.org/2009/xmlenc11#";
    pub const SAML: &str = "urn:oasis:names:tc:SAML:2.0:assertion";
    pub const SAMLP: &str = "urn:oasis:names:tc:SAML:2.0:protocol";
    pub const MD: &str = "urn:oasis:names:tc:SAML:2.0:metadata";
    pub const XS: &str = "http://www.w3.org/2001/XMLSchema";
    pub const XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";
    pub const X500: &str = "urn:oasis:names:tc:SAML:2.0:profiles:attribute:X500";
    pub const XML: &str = "http://www.w3.org/XML/1998/namespace";
}

/// Parse as `Nokogiri::XML(xml, &:strict)` would accept it, except that a
/// DTD (and so any entity declaration) is refused.
pub fn parse(xml: &str) -> Result<roxmltree::Document<'_>, roxmltree::Error> {
    roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions { allow_dtd: false, nodes_limit: 1_000_000 },
    )
}

/// libxml2's attribute escaping; non-ASCII as character references (the
/// built document has no encoding).
pub fn xml_attr(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\t' => out.push_str("&#9;"),
            c if !c.is_ascii() => out.push_str(&format!("&#x{:X};", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// libxml2's text escaping (`\r` as `&#xD;`).
pub fn xml_text(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push_str("&#xD;"),
            c if !c.is_ascii() => out.push_str(&format!("&#x{:X};", c as u32)),
            c => out.push(c),
        }
    }
    out
}

