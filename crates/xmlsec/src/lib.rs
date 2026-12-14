//! A pure-Rust XML signature and encryption checker for SAML, matching
//! what the `saml2` gem accepts through nokogiri and libxmlsec1.

pub mod c14n;
pub mod dsig;
pub mod keys;
pub mod saml;
pub mod schema;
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
