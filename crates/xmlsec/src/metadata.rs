//! `AuthenticationProvider::SAML#idp_metadata`: the provider's stored
//! metadata (`SAML2::Entity.parse`) when it is schema-valid, else the
//! synthetic metadata built from its columns.

use roxmltree::Node;

use crate::keys::{Certificate, PublicKey, ruby_decode64};
use crate::saml::{Idp, Raised, child, children, content, ruby_strip, strip_pem_armor};
use crate::{ns, schema};

pub const HTTP_REDIRECT: &str = "urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect";

/// `SAML2::Endpoint`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub binding: Option<String>,
    pub location: Option<String>,
    pub response_location: Option<String>,
}

impl Endpoint {
    pub fn effective_response_location(&self) -> Option<&str> {
        self.response_location.as_deref().or(self.location.as_deref())
    }
}

/// `Endpoint::Array#choose_endpoint(binding)`
pub fn choose_endpoint<'e>(eps: &'e [Endpoint], binding: &str) -> Option<&'e Endpoint> {
    eps.iter().find(|e| e.binding.as_deref() == Some(binding))
}

/// `SAML2::KeyDescriptor`
#[derive(Debug, Clone, Default)]
pub struct KeyDescriptor {
    pub use_: Option<String>,
    pub x509: Option<String>,
    pub key: Option<PublicKey>,
}

/// The first `IdentityProvider` role of `idp_metadata`.
#[derive(Debug, Clone, Default)]
pub struct IdpMetadata {
    pub entity_id: Option<String>,
    pub sso: Vec<Endpoint>,
    pub slo: Vec<Endpoint>,
    pub keys: Vec<KeyDescriptor>,
    pub formats: Vec<String>,
    pub want_signed: Option<bool>,
    pub fingerprints: Vec<String>,
    /// the synthetic metadata pushes `signing_keys` PEM strings into `keys`
    /// (a bug): reading the signing keys then raises
    pub string_keys: bool,
}

impl IdpMetadata {
    /// The keys `Response#validate` trusts: `signing_keys`' certificates
    /// and key values, and the fingerprints.
    pub fn to_idp(&self) -> Result<Idp, Raised> {
        if self.string_keys {
            return Err(Raised { class: "NoMethodError", message: "undefined method 'signing?' for an instance of String".into() });
        }
        let signing = self.keys.iter().filter(|k| k.use_.as_deref().is_none_or(|u| u == "signing"));
        let mut idp = Idp { entity_id: self.entity_id.clone(), fingerprints: self.fingerprints.clone(), ..Default::default() };
        for k in signing {
            if let Some(x) = &k.x509 {
                let cert = Certificate::from_base64(x)
                    .map_err(|_| Raised { class: "OpenSSL::X509::CertificateError", message: "PEM_read_bio_X509: no start line".into() })?;
                idp.certs.push(cert);
            }
            if let Some(key) = &k.key {
                idp.keys.push(key.clone());
            }
        }
        Ok(idp)
    }
}

/// The provider columns `idp_metadata` reads.
#[derive(Debug, Clone, Default)]
pub struct Columns<'a> {
    pub idp_entity_id: Option<&'a str>,
    pub log_in_url: Option<&'a str>,
    pub log_out_url: Option<&'a str>,
    pub certificate_fingerprint: Option<&'a str>,
    /// `settings["metadata"]`
    pub metadata: Option<&'a str>,
    /// `settings["metadata_source"] == "generated"`
    pub synthetic: bool,
    pub signing_certificates: Vec<String>,
    pub signing_keys: Vec<String>,
}

fn present(s: Option<&str>) -> Option<&str> {
    s.filter(|v| !v.trim().is_empty())
}

fn nil_method(method: &str, on: &str) -> Raised {
    Raised { class: "NoMethodError", message: format!("undefined method '{method}' for {on}") }
}

const GROUP: &str = "an instance of SAML2::Entity::Group";

/// `idp_metadata.identity_providers.first`: `None` for an entity with no
/// `IDPSSODescriptor`. Raises where Ruby would (a group of entities).
pub fn idp_metadata(c: &Columns) -> Result<Option<IdpMetadata>, Raised> {
    if let Some(xml) = present(c.metadata) {
        if let Some(found) = parsed(xml, c)? {
            return Ok(found);
        }
    }
    Ok(Some(synthetic(c)))
}

/// The stored metadata when schema-valid; `None` falls back to synthetic.
fn parsed(xml: &str, c: &Columns) -> Result<Option<Option<IdpMetadata>>, Raised> {
    // `Nokogiri::XML` recovers where this refuses; metadata is
    // schema-checked when saved, so a refused document is the rare case
    let Ok(doc) = crate::parse(xml) else { return Ok(None) };
    let root = doc.root_element();
    let md = |n: Node, name: &str| n.is_element() && n.tag_name().namespace() == Some(ns::MD) && n.tag_name().name() == name;
    let idp_entity_id = present(c.idp_entity_id);
    let entity = if md(root, "EntitiesDescriptor") {
        let Some(want) = idp_entity_id else {
            // the group itself: valid, then `identity_providers` raises
            return if schema::validate(schema::metadata(), &doc).errors.is_empty() {
                Err(nil_method("identity_providers", GROUP))
            } else {
                Ok(None)
            };
        };
        let mut found = None;
        for n in root.children().filter(|n| md(*n, "EntityDescriptor") || md(*n, "EntitiesDescriptor")) {
            if md(n, "EntitiesDescriptor") {
                return Err(nil_method("entity_id", GROUP));
            }
            if n.attribute("entityID") == Some(want) {
                found = Some(n);
                break;
            }
        }
        found
    } else if md(root, "EntityDescriptor") {
        Some(root)
    } else {
        None
    };
    let fps = present(c.certificate_fingerprint);
    let Some(entity) = entity else {
        if c.synthetic && fps.is_some() {
            return Err(nil_method("identity_providers", "nil"));
        }
        return Ok(None);
    };
    if !schema::validate(schema::metadata(), &doc).errors.is_empty() {
        return Ok(None);
    }
    let Some(role) = children(entity, ns::MD, "IDPSSODescriptor").next() else {
        return Ok(Some(None));
    };
    let mut idp = read_role(entity, role);
    if c.synthetic {
        if let Some(fp) = fps {
            idp.fingerprints = fp.split_whitespace().map(str::to_string).collect();
        }
    }
    Ok(Some(Some(idp)))
}

/// Unlike reading legacy provider columns, assigning metadata must
/// reject invalid schema, an ambiguous group, or multiple IdP roles.
pub fn assigned(xml: &str, entity_id: Option<&str>) -> Result<IdpMetadata, String> {
    let doc = crate::parse(xml).map_err(|_| "Invalid schema")?;
    if !schema::validate(schema::metadata(), &doc).errors.is_empty() {
        return Err("Invalid schema".into());
    }
    let root = doc.root_element();
    let entity = if root.tag_name().name() == "EntitiesDescriptor" {
        children(root, ns::MD, "EntityDescriptor")
            .find(|n| n.attribute("entityID") == present(entity_id))
            .ok_or("Must be a single Entity")?
    } else {
        root
    };
    let mut roles = children(entity, ns::MD, "IDPSSODescriptor");
    let role = roles.next();
    let count = usize::from(role.is_some()) + roles.count();
    match role {
        Some(r) if count == 1 => Ok(read_role(entity, r)),
        _ => Err(format!("Must provide exactly one IDPSSODescriptor; found {count}")),
    }
}

fn read_role(entity: Node, role: Node) -> IdpMetadata {
    IdpMetadata {
        entity_id: entity.attribute("entityID").map(str::to_string),
        sso: endpoints(role, "SingleSignOnService"),
        slo: endpoints(role, "SingleLogoutService"),
        keys: children(role, ns::MD, "KeyDescriptor").map(key_descriptor).collect(),
        formats: children(role, ns::MD, "NameIDFormat").map(content).collect(),
        want_signed: match role.attribute("WantAuthnRequestsSigned") {
            Some("true" | "1") => Some(true),
            Some("false" | "0") => Some(false),
            _ => None,
        },
        ..Default::default()
    }
}

fn endpoints(role: Node, name: &'static str) -> Vec<Endpoint> {
    children(role, ns::MD, name)
        .map(|n| Endpoint {
            binding: n.attribute("Binding").map(str::to_string),
            location: n.attribute("Location").map(str::to_string),
            response_location: n.attribute("ResponseLocation").map(str::to_string),
        })
        .collect()
}

/// `KeyDescriptor#from_xml`: the `KeyInfo`'s certificate and RSA key value.
fn key_descriptor(n: Node) -> KeyDescriptor {
    let ki = child(n, ns::DSIG, "KeyInfo");
    let x509 = ki
        .and_then(|k| child(k, ns::DSIG, "X509Data"))
        .and_then(|d| child(d, ns::DSIG, "X509Certificate"))
        .map(|c| strip_pem_armor(&content(c)));
    let key = ki
        .and_then(|k| child(k, ns::DSIG, "KeyValue"))
        .and_then(|kv| child(kv, ns::DSIG, "RSAKeyValue"))
        .and_then(|rkv| {
            let m = ruby_decode64(ruby_strip(&content(child(rkv, ns::DSIG, "Modulus")?)));
            let e = ruby_decode64(ruby_strip(&content(child(rkv, ns::DSIG, "Exponent")?)));
            PublicKey::from_rsa_parts(&m, &e).ok()
        });
    KeyDescriptor { use_: n.attribute("use").map(str::to_string), x509, key }
}

/// `synthetic_idp_metadata`
fn synthetic(c: &Columns) -> IdpMetadata {
    let mut slo = Vec::new();
    if let Some(url) = present(c.log_out_url) {
        slo.push(Endpoint { binding: Some(HTTP_REDIRECT.into()), location: Some(url.into()), response_location: None });
    }
    IdpMetadata {
        entity_id: c.idp_entity_id.map(str::to_string),
        sso: vec![Endpoint { binding: Some(HTTP_REDIRECT.into()), location: c.log_in_url.map(str::to_string), response_location: None }],
        slo,
        keys: c
            .signing_certificates
            .iter()
            .map(|x| KeyDescriptor { use_: Some("signing".into()), x509: Some(strip_pem_armor(x)), key: None })
            .collect(),
        fingerprints: c.certificate_fingerprint.unwrap_or_default().split_whitespace().map(str::to_string).collect(),
        string_keys: !c.signing_keys.is_empty(),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MD: &str = r#"<md:EntityDescriptor xmlns:md="urn:oasis:names:tc:SAML:2.0:metadata" entityID="https://idp.example.com/idp"><md:IDPSSODescriptor protocolSupportEnumeration="urn:oasis:names:tc:SAML:2.0:protocol"><md:SingleLogoutService Binding="urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect" Location="https://idp.example.com/slo" ResponseLocation="https://idp.example.com/slo-r"/><md:SingleSignOnService Binding="urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect" Location="https://idp.example.com/sso"/></md:IDPSSODescriptor></md:EntityDescriptor>"#;

    #[test]
    fn stored_metadata() {
        let c = Columns { metadata: Some(MD), certificate_fingerprint: Some("aa bb"), ..Default::default() };
        let idp = idp_metadata(&c).unwrap().unwrap();
        assert_eq!(idp.entity_id.as_deref(), Some("https://idp.example.com/idp"));
        assert_eq!(choose_endpoint(&idp.slo, HTTP_REDIRECT).unwrap().effective_response_location(), Some("https://idp.example.com/slo-r"));
        // fingerprints come back only for synthetic metadata
        assert!(idp.fingerprints.is_empty());
    }

    #[test]
    fn invalid_metadata_is_synthetic() {
        let c = Columns {
            metadata: Some("<md:EntityDescriptor xmlns:md=\"urn:oasis:names:tc:SAML:2.0:metadata\"/>"),
            idp_entity_id: Some("e"),
            log_in_url: Some("https://x/sso"),
            certificate_fingerprint: Some("AA:BB  cc"),
            ..Default::default()
        };
        let idp = idp_metadata(&c).unwrap().unwrap();
        assert_eq!(idp.entity_id.as_deref(), Some("e"));
        assert!(idp.slo.is_empty());
        assert_eq!(idp.fingerprints, vec!["AA:BB", "cc"]);
        assert_eq!(idp.sso[0].location.as_deref(), Some("https://x/sso"));
    }
}
