//! XML-DSig verification as `libxmlsec1` 1.2.33 does it for
//! `Nokogiri::XML::Node#verify_with(key:)` (nokogiri-xmlsec-instructure):
//! the key is given, `KeyInfo` is never consulted, and references may only
//! point into the same document (`""` or `#id`).

use std::collections::HashMap;

use base64::Engine as _;
use roxmltree::{Document, Node};
use sha1::Sha1;
use sha2::{Digest, Sha224, Sha256, Sha384, Sha512};
use subtle::ConstantTimeEq;

use crate::c14n::{self, Method, NodeSet};
use crate::keys::PublicKey;
use crate::ns;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DsigError {
    /// xmlsec raised (`XMLSec::VerificationError`): a malformed or
    /// unsupported signature
    Malformed(String),
    /// the signature parsed but didn't verify (`verify_with` returned false)
    Invalid(String),
}

/// The elements an `#id` reference can name: the `ID` attributes of SAML
/// elements and the `Id` attributes of XML-DSig/XML-Enc ones (the
/// attributes the SAML schemas type `xs:ID`), and `xml:id`. A value used
/// twice fails, as schema validation fails on a duplicate `xs:ID`.
pub struct IdMap<'a, 'i> {
    map: HashMap<String, Node<'a, 'i>>,
}

impl<'a, 'i> IdMap<'a, 'i> {
    pub fn build(doc: &'a Document<'i>) -> Result<Self, String> {
        let mut map = HashMap::new();
        for n in doc.descendants().filter(|n| n.is_element()) {
            let uri = n.tag_name().namespace().unwrap_or("");
            let mut ids: Vec<&str> = Vec::new();
            if matches!(uri, ns::SAML | ns::SAMLP | ns::MD) {
                ids.extend(n.attribute("ID"));
            }
            if matches!(uri, ns::DSIG | ns::XENC | ns::XENC11) {
                ids.extend(n.attribute("Id"));
            }
            ids.extend(n.attribute((ns::XML, "id")));
            for id in ids {
                if map.insert(id.to_string(), n).is_some() {
                    return Err(format!("ID {id} is not unique"));
                }
            }
        }
        Ok(IdMap { map })
    }

    /// The IDs schema validation registered.
    pub fn from_map(map: HashMap<String, Node<'a, 'i>>) -> Self {
        IdMap { map }
    }

    /// Only the IDs registered without schema validation: the message
    /// element's own (`set_id_attribute("ID")`) and `xml:id`s.
    pub fn root_only(doc: &'a Document<'i>) -> Self {
        let mut map = HashMap::new();
        for n in doc.descendants().filter(|n| n.is_element()) {
            if let Some(id) = n.attribute((ns::XML, "id")) {
                map.entry(id.to_string()).or_insert(n);
            }
        }
        let root = doc.root_element();
        if let Some(id) = root.attribute("ID") {
            map.insert(id.to_string(), root);
        }
        IdMap { map }
    }

    pub fn get(&self, id: &str) -> Option<Node<'a, 'i>> {
        self.map.get(id).copied()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DigestAlg {
    Sha1,
    Sha224,
    Sha256,
    Sha384,
    Sha512,
}

impl DigestAlg {
    pub fn from_uri(uri: &str) -> Option<Self> {
        Some(match uri {
            "http://www.w3.org/2000/09/xmldsig#sha1" => Self::Sha1,
            "http://www.w3.org/2001/04/xmldsig-more#sha224" => Self::Sha224,
            "http://www.w3.org/2001/04/xmlenc#sha256" => Self::Sha256,
            "http://www.w3.org/2001/04/xmldsig-more#sha384" => Self::Sha384,
            "http://www.w3.org/2001/04/xmlenc#sha512" => Self::Sha512,
            _ => return None,
        })
    }

    pub fn digest(self, data: &[u8]) -> Vec<u8> {
        match self {
            Self::Sha1 => Sha1::digest(data).to_vec(),
            Self::Sha224 => Sha224::digest(data).to_vec(),
            Self::Sha256 => Sha256::digest(data).to_vec(),
            Self::Sha384 => Sha384::digest(data).to_vec(),
            Self::Sha512 => Sha512::digest(data).to_vec(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyKind {
    Rsa,
    /// recognized so it fails as xmlsec fails it: saml2 never matches an
    /// EC key (`OpenSSL::PKey::EC#to_s` isn't its PEM)
    Ecdsa,
}

/// `SignatureMethod`: the key type and the digest.
pub fn signature_method(uri: &str) -> Option<(KeyKind, DigestAlg)> {
    use DigestAlg::*;
    Some(match uri {
        "http://www.w3.org/2000/09/xmldsig#rsa-sha1" => (KeyKind::Rsa, Sha1),
        "http://www.w3.org/2001/04/xmldsig-more#rsa-sha224" => (KeyKind::Rsa, Sha224),
        "http://www.w3.org/2001/04/xmldsig-more#rsa-sha256" => (KeyKind::Rsa, Sha256),
        "http://www.w3.org/2001/04/xmldsig-more#rsa-sha384" => (KeyKind::Rsa, Sha384),
        "http://www.w3.org/2001/04/xmldsig-more#rsa-sha512" => (KeyKind::Rsa, Sha512),
        u if u.starts_with("http://www.w3.org/2001/04/xmldsig-more#ecdsa-") => (KeyKind::Ecdsa, Sha256),
        _ => return None,
    })
}

const C14N: &str = "http://www.w3.org/TR/2001/REC-xml-c14n-20010315";
const C14N_COMMENTS: &str = "http://www.w3.org/TR/2001/REC-xml-c14n-20010315#WithComments";
const EXC_C14N: &str = "http://www.w3.org/2001/10/xml-exc-c14n#";
const EXC_C14N_COMMENTS: &str = "http://www.w3.org/2001/10/xml-exc-c14n#WithComments";
const ENVELOPED: &str = "http://www.w3.org/2000/09/xmldsig#enveloped-signature";

/// A canonicalization `Algorithm` with its `InclusiveNamespaces`.
fn c14n_method(node: Node) -> Option<(Method, bool)> {
    let alg = node.attribute("Algorithm")?;
    let prefixes = || {
        node.children()
            .find(|c| c.is_element() && c.tag_name().namespace() == Some(EXC_C14N) && c.tag_name().name() == "InclusiveNamespaces")
            .and_then(|c| c.attribute("PrefixList"))
            .map(|l| l.split_ascii_whitespace().map(str::to_string).collect())
            .unwrap_or_default()
    };
    Some(match alg {
        C14N => (Method::Inclusive, false),
        C14N_COMMENTS => (Method::Inclusive, true),
        EXC_C14N => (Method::Exclusive(prefixes()), false),
        EXC_C14N_COMMENTS => (Method::Exclusive(prefixes()), true),
        _ => return None,
    })
}

fn is(n: Node, uri: &str, name: &str) -> bool {
    n.is_element() && n.tag_name().namespace() == Some(uri) && n.tag_name().name() == name
}

fn elements<'a, 'i>(n: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    n.children().filter(|c| c.is_element())
}

/// Base64 content as xmlsec's base64 transform reads it (whitespace ignored).
pub fn base64_content(n: Node) -> Option<Vec<u8>> {
    let text: String = n
        .children()
        .filter(|c| c.is_text())
        .filter_map(|c| c.text())
        .collect::<String>()
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    base64::engine::general_purpose::STANDARD.decode(text).ok()
}

/// The reference's node set and transforms, canonicalized.
fn reference_octets<'a, 'i>(
    doc: &'a Document<'i>,
    ids: &IdMap<'a, 'i>,
    signature: Node<'a, 'i>,
    reference: Node<'a, 'i>,
    transforms: Option<Node<'a, 'i>>,
) -> Result<Vec<u8>, DsigError> {
    let malformed = |m: &str| DsigError::Malformed(m.to_string());
    let uri = reference.attribute("URI").ok_or_else(|| malformed("reference without a URI"))?;
    let apex = if uri.is_empty() {
        doc.root()
    } else if let Some(id) = uri.strip_prefix('#') {
        if id.starts_with("xpointer(") {
            return Err(malformed("xpointer references are not supported"));
        }
        ids.get(id).ok_or_else(|| malformed("reference target not found"))?
    } else {
        return Err(malformed("only same-document references are allowed"));
    };
    let mut set = NodeSet { apex, exclude: None, comments: false };
    let mut method = None;
    if let Some(t) = transforms {
        for tr in elements(t) {
            if !is(tr, ns::DSIG, "Transform") {
                return Err(malformed("unexpected node in Transforms"));
            }
            if method.is_some() {
                // a node-set transform after octets
                return Err(malformed("transform after canonicalization"));
            }
            let alg = tr.attribute("Algorithm").unwrap_or("");
            if alg == ENVELOPED {
                // drops the signature only where it lies in the node set
                if signature.ancestors().any(|a| a == apex) {
                    set.exclude = Some(signature);
                }
            } else if let Some((m, _comments)) = c14n_method(tr) {
                // comments were dropped when the URI was dereferenced
                method = Some(m);
            } else {
                return Err(malformed("unsupported transform"));
            }
        }
    }
    Ok(c14n::canonicalize(&set, &method.unwrap_or(Method::Inclusive)))
}

/// `Signature#verify_with(key:)`: every reference's digest, then the
/// signature value over the canonical `SignedInfo`.
pub fn verify<'a, 'i>(
    doc: &'a Document<'i>,
    ids: &IdMap<'a, 'i>,
    signature: Node<'a, 'i>,
    key: &PublicKey,
) -> Result<(), DsigError> {
    let malformed = |m: &str| DsigError::Malformed(m.to_string());
    if !is(signature, ns::DSIG, "Signature") {
        return Err(malformed("Can only verify a Signature node"));
    }
    let mut kids = elements(signature);
    let signed_info = kids.next().filter(|n| is(*n, ns::DSIG, "SignedInfo")).ok_or_else(|| malformed("SignedInfo expected"))?;
    let sig_value = kids.next().filter(|n| is(*n, ns::DSIG, "SignatureValue")).ok_or_else(|| malformed("SignatureValue expected"))?;
    let mut next = kids.next();
    if next.is_some_and(|n| is(n, ns::DSIG, "KeyInfo")) {
        next = kids.next();
    }
    while let Some(n) = next {
        if !is(n, ns::DSIG, "Object") {
            return Err(malformed("unexpected node in Signature"));
        }
        next = kids.next();
    }

    let mut si = elements(signed_info);
    let canon = si.next().filter(|n| is(*n, ns::DSIG, "CanonicalizationMethod")).ok_or_else(|| malformed("CanonicalizationMethod expected"))?;
    let (canon_method, canon_comments) = c14n_method(canon).ok_or_else(|| malformed("unsupported canonicalization"))?;
    let sm = si.next().filter(|n| is(*n, ns::DSIG, "SignatureMethod")).ok_or_else(|| malformed("SignatureMethod expected"))?;
    let (kind, sig_digest) = sm
        .attribute("Algorithm")
        .and_then(signature_method)
        .ok_or_else(|| malformed("unsupported signature method"))?;
    let refs: Vec<Node> = si.collect();
    if refs.is_empty() || refs.iter().any(|r| !is(*r, ns::DSIG, "Reference")) {
        return Err(malformed("Reference expected"));
    }

    let mut all_digests_ok = true;
    for r in refs {
        let mut rk = elements(r);
        let mut cur = rk.next();
        let transforms = cur.filter(|n| is(*n, ns::DSIG, "Transforms"));
        if transforms.is_some() {
            cur = rk.next();
        }
        let dm = cur.filter(|n| is(*n, ns::DSIG, "DigestMethod")).ok_or_else(|| malformed("DigestMethod expected"))?;
        let dv = rk.next().filter(|n| is(*n, ns::DSIG, "DigestValue")).ok_or_else(|| malformed("DigestValue expected"))?;
        if rk.next().is_some() {
            return Err(malformed("unexpected node in Reference"));
        }
        let alg = dm.attribute("Algorithm").and_then(DigestAlg::from_uri).ok_or_else(|| malformed("unsupported digest"))?;
        let expected = base64_content(dv).ok_or_else(|| malformed("DigestValue is not base64"))?;
        let octets = reference_octets(doc, ids, signature, r, transforms)?;
        let actual = alg.digest(&octets);
        if !bool::from(actual.as_slice().ct_eq(expected.as_slice())) {
            all_digests_ok = false;
        }
    }

    let si_octets = c14n::canonicalize(
        &NodeSet { apex: signed_info, exclude: None, comments: canon_comments },
        &canon_method,
    );
    let value = base64_content(sig_value).ok_or_else(|| malformed("SignatureValue is not base64"))?;
    let sig_ok = key.verify(kind, sig_digest, &si_octets, &value)?;
    if all_digests_ok && sig_ok {
        Ok(())
    } else {
        Err(DsigError::Invalid("signature is invalid".into()))
    }
}
