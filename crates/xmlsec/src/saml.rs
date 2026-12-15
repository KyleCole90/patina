//! The parts of the `saml2` gem (3.3.1) Canvas's SAML login and logout
//! use: `Message.parse`, `Response#validate` (schema, signatures,
//! decryption, conditions), `Signable#validate_signature`, and reading the
//! assertion Canvas logs in with.

use std::collections::HashMap;

use roxmltree::{Document, Node};
use rsa::RsaPrivateKey;

use crate::dsig::{self, DsigError, IdMap};
use crate::keys::{Certificate, PublicKey, format_fingerprint};
use crate::schema::{self, parse_xs_datetime, text_of};
use crate::{ns, xenc};

/// Nokogiri's element serialization for the provider debugging console.
/// Preserve whitespace in mixed content, especially signed XML. Never use
/// this representation for signature verification.
pub fn debug_xml(xml: &str) -> String {
    fn render(node: Node, xml: &str, depth: usize, out: &mut String) {
        let raw = &xml[node.range()];
        if !node.is_element() || depth >= 128 {
            out.push_str(raw);
            return;
        }
        let Some(first) = node.first_child() else {
            if let Some((tag, _)) = raw.split_once("></") {
                out.push_str(tag);
                out.push_str("/>");
            } else {
                out.push_str(raw);
            }
            return;
        };
        let indent = !node.children().any(|n| n.is_text());
        out.push_str(&xml[node.range().start..first.range().start]);
        for child in node.children() {
            if indent {
                out.push('\n');
                out.push_str(&"  ".repeat(depth + 1));
            }
            render(child, xml, depth + 1, out);
        }
        if indent {
            out.push('\n');
            out.push_str(&"  ".repeat(depth));
        }
        out.push_str(&xml[node.last_child().unwrap().range().end..node.range().end]);
    }

    let Ok(doc) = crate::parse(xml) else { return xml.to_string() };
    let mut out = String::new();
    render(doc.root_element(), xml, 0, &mut out);
    out
}

pub const STATUS_SUCCESS: &str = "urn:oasis:names:tc:SAML:2.0:status:Success";

/// Seconds since the epoch and nanoseconds (a Ruby `Time`).
pub type Time = (i64, u32);

/// `SAML2::Message.parse` failures (both `SAML2::InvalidMessage`s).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// `CorruptMessage`: strict XML parsing failed
    Corrupt,
    /// `UnknownMessage`: `Unknown message <name>`
    Unknown(String),
}

/// An exception Rails raises out of the action (a 500, or the
/// `OpenSSL::X509::CertificateError` the controller answers with 422).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Raised {
    pub class: &'static str,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Response,
    LogoutRequest,
    LogoutResponse,
    AuthnRequest,
    Assertion,
    Request,
    StatusResponse,
}

impl Kind {
    /// The Ruby class name (`SAML2::Response`).
    pub fn class_name(self) -> &'static str {
        match self {
            Kind::Response => "SAML2::Response",
            Kind::LogoutRequest => "SAML2::LogoutRequest",
            Kind::LogoutResponse => "SAML2::LogoutResponse",
            Kind::AuthnRequest => "SAML2::AuthnRequest",
            Kind::Assertion => "SAML2::Assertion",
            Kind::Request => "SAML2::Request",
            Kind::StatusResponse => "SAML2::StatusResponse",
        }
    }
}

/// `Message.parse(xml)`: strict XML (any DTD refused), then the root's
/// local name picks the class.
pub fn message_kind(xml: &str) -> Result<Kind, ParseError> {
    let doc = crate::parse(xml).map_err(|_| ParseError::Corrupt)?;
    let name = doc.root_element().tag_name().name();
    Ok(match name {
        "Response" => Kind::Response,
        "LogoutRequest" => Kind::LogoutRequest,
        "LogoutResponse" => Kind::LogoutResponse,
        "AuthnRequest" => Kind::AuthnRequest,
        "Assertion" => Kind::Assertion,
        "Request" => Kind::Request,
        "StatusResponse" => Kind::StatusResponse,
        other => return Err(ParseError::Unknown(format!("Unknown message {other}"))),
    })
}

/// Ruby's `String#strip` (whitespace and NUL).
pub fn ruby_strip(s: &str) -> &str {
    s.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | '\0'))
}

pub(crate) fn is(n: Node, uri: &str, name: &str) -> bool {
    n.is_element() && n.tag_name().namespace() == Some(uri) && n.tag_name().name() == name
}

pub(crate) fn child<'a, 'i>(n: Node<'a, 'i>, uri: &str, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| is(*c, uri, name))
}

pub(crate) fn children<'a, 'i>(n: Node<'a, 'i>, uri: &'static str, name: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
    n.children().filter(move |c| is(*c, uri, name))
}

/// `node.content.strip`
pub fn content(n: Node) -> String {
    ruby_strip(&text_of(n)).to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NameId {
    pub id: String,
    pub format: Option<String>,
    pub name_qualifier: Option<String>,
    pub sp_name_qualifier: Option<String>,
}

pub fn name_id(n: Node) -> NameId {
    NameId {
        id: content(n),
        format: n.attribute("Format").map(str::to_string),
        name_qualifier: n.attribute("NameQualifier").map(str::to_string),
        sp_name_qualifier: n.attribute("SPNameQualifier").map(str::to_string),
    }
}

/// A converted `AttributeValue` (`SAML2::Attribute#convert_from_xsi`).
#[derive(Debug, Clone, PartialEq)]
pub enum AttrValue {
    Str(String),
    Bool(bool),
    /// `xs:date` (`Date.parse`), kept as written
    Date(String),
    /// `xs:dateTime` (`Time.parse`)
    Time(Time),
    Nil,
    List(Vec<AttrValue>),
}

/// The issuer of a message: `saml:Issuer` content.
pub fn issuer(n: Node) -> Option<String> {
    child(n, ns::SAML, "Issuer").map(content)
}

/// The identity provider, from its metadata (`aac.idp_metadata`).
#[derive(Debug, Clone, Default)]
pub struct Idp {
    pub entity_id: Option<String>,
    pub certs: Vec<Certificate>,
    pub keys: Vec<PublicKey>,
    pub fingerprints: Vec<String>,
}

/// The service provider (`aac.sp_metadata`): its entity ID, and the
/// `config/saml.yml` keys it decrypts with.
#[derive(Debug, Clone, Default)]
pub struct Sp {
    pub entity_id: String,
    pub private_keys: Vec<RsaPrivateKey>,
    pub encryption_certs: Vec<Certificate>,
}

/// The `dsig:Signature` that signs `el` (`Signable#signature`): the first
/// in the document whose first reference names `el`'s `ID`, or `""` for
/// the root.
pub fn signature_for<'a, 'i>(doc: &'a Document<'i>, el: Node<'a, 'i>) -> Result<Option<Node<'a, 'i>>, Raised> {
    let id = el.attribute("ID");
    for sig in doc.descendants().filter(|n| is(*n, ns::DSIG, "Signature")) {
        let reference = child(sig, ns::DSIG, "SignedInfo").and_then(|si| child(si, ns::DSIG, "Reference"));
        let Some(reference) = reference else {
            return Err(Raised { class: "NoMethodError", message: "undefined method '[]' for nil".into() });
        };
        match reference.attribute("URI") {
            Some("") => {
                if el == doc.root_element() {
                    return Ok(Some(sig));
                }
            }
            Some(u) => {
                if u == format!("#{}", id.unwrap_or("")) {
                    return Ok(Some(sig));
                }
            }
            None => {}
        }
    }
    Ok(None)
}

/// `KeyInfo.from_xml`: the embedded certificate and/or `RSAKeyValue`.
pub struct SigningKey {
    pub x509: Option<String>,
    pub key: Option<PublicKey>,
}

impl SigningKey {
    pub fn from_signature(sig: Node) -> Option<SigningKey> {
        let ki = child(sig, ns::DSIG, "KeyInfo")?;
        let x509 = child(ki, ns::DSIG, "X509Data")
            .and_then(|d| child(d, ns::DSIG, "X509Certificate"))
            .map(|c| strip_pem_armor(&content(c)));
        let key = child(ki, ns::DSIG, "KeyValue").and_then(|kv| child(kv, ns::DSIG, "RSAKeyValue")).and_then(|rkv| {
            let m = child(rkv, ns::DSIG, "Modulus").map(|n| crate::keys::ruby_decode64(&content(n)))?;
            let e = child(rkv, ns::DSIG, "Exponent").map(|n| crate::keys::ruby_decode64(&content(n)))?;
            PublicKey::from_rsa_parts(&m, &e).ok()
        });
        Some(SigningKey { x509, key })
    }

    /// `certificate`: raises `OpenSSL::X509::CertificateError` when the
    /// embedded certificate doesn't parse.
    pub fn certificate(&self) -> Result<Option<Certificate>, Raised> {
        match &self.x509 {
            None => Ok(None),
            Some(x) => Certificate::from_base64(x)
                .map(Some)
                .map_err(|_| Raised { class: "OpenSSL::X509::CertificateError", message: "PEM_read_bio_X509: no start line".into() }),
        }
    }

    pub fn public_key(&self) -> Result<Option<PublicKey>, Raised> {
        if let Some(k) = &self.key {
            return Ok(Some(k.clone()));
        }
        Ok(self.certificate()?.map(|c| c.public_key))
    }

    pub fn fingerprint(&self) -> Result<Option<String>, Raised> {
        Ok(self.certificate()?.map(|c| c.fingerprint()))
    }
}

/// `x509=`: drops `-----BEGIN/END CERTIFICATE-----` armor.
pub fn strip_pem_armor(s: &str) -> String {
    let mut out = s.to_string();
    for marker in ["BEGIN", "END"] {
        while let Some(i) = out.find(&format!("-----{marker} CERTIFICATE-----")) {
            out.replace_range(i..i + marker.len() + 22, "");
        }
    }
    ruby_strip(&out).to_string()
}

/// `Signable#validate_signature(key:, fingerprint:, cert:)`: the errors.
pub fn validate_signature<'a, 'i>(
    doc: &'a Document<'i>,
    ids: &IdMap<'a, 'i>,
    sig: Option<Node<'a, 'i>>,
    keys: &[PublicKey],
    fingerprints: &[String],
    certs: &[Certificate],
) -> Result<Vec<String>, Raised> {
    let Some(sig) = sig else { return Ok(vec!["not signed".into()]) };
    let signing_key = SigningKey::from_signature(sig);
    let mut trusted: Vec<Vec<u8>> = keys.iter().filter_map(PublicKey::spki_der).collect();
    let mut trusted_keys: Vec<PublicKey> = keys.to_vec();
    let mut certs: Vec<Certificate> = certs.to_vec();
    for fp in fingerprints {
        if let Some(sk) = &signing_key {
            if sk.fingerprint()?.as_deref() == Some(format_fingerprint(fp).as_str()) {
                if let Some(c) = sk.certificate()? {
                    certs.push(c);
                }
            }
        }
    }
    for c in &certs {
        trusted.extend(c.public_key.spki_der());
        trusted_keys.push(c.public_key.clone());
    }
    let verification_key = match &signing_key {
        Some(sk) => match sk.public_key()? {
            Some(pk) if pk.spki_der().is_some_and(|d| trusted.contains(&d)) => Some(pk),
            _ => None,
        },
        None => trusted_keys.first().cloned(),
    };
    let Some(key) = verification_key else {
        return Ok(vec!["no trusted signing key found".into()]);
    };
    Ok(match dsig::verify(doc, ids, sig, &key) {
        Ok(()) => Vec::new(),
        Err(DsigError::Invalid(m)) => vec![m],
        Err(DsigError::Malformed(m)) => vec![format!("error occurred during signature verification: {m}")],
    })
}

pub(crate) fn time_attr(n: Node, name: &str) -> Option<Time> {
    n.attribute(name).and_then(|v| parse_xs_datetime(ruby_strip(v)))
}

/// Ruby `Time#to_s` for a UTC time.
pub fn time_to_s(t: Time) -> String {
    let days = t.0.div_euclid(86400);
    let secs = t.0.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC", secs / 3600, (secs / 60) % 60, secs % 60)
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn add_secs(t: Time, s: i64) -> Time {
    (t.0 + s, t.1)
}

/// What `validate` left behind: the errors, and the document as it then
/// stood (decrypted, if it decrypted anything).
pub struct Validated {
    pub errors: Vec<String>,
    pub xml: String,
}

struct Checker<'s> {
    sp: &'s Sp,
    idp: &'s Idp,
}

/// `SAML2::Response#validate(service_provider:, identity_provider:,
/// verification_time:, ignore_audience_condition:)`; without a
/// `verification_time` it is `now`, or the response's `IssueInstant` when
/// that is less than 5 minutes ahead.
pub fn validate_response(xml: &str, sp: &Sp, idp: &Idp, now: Time, verification_time: Option<Time>, ignore_audience: bool) -> Result<Validated, Raised> {
    let c = Checker { sp, idp };
    let mut xml = xml.to_string();
    let mut errors = Vec::new();
    let r = c.run(&mut xml, &mut errors, now, verification_time, ignore_audience);
    r.map(|()| Validated { errors, xml })
}

impl Checker<'_> {
    fn run(&self, xml: &mut String, errors: &mut Vec<String>, now: Time, explicit: Option<Time>, ignore_audience: bool) -> Result<(), Raised> {
        let text = xml.clone();
        let doc = crate::parse(&text).map_err(|e| Raised { class: "Nokogiri::XML::SyntaxError", message: e.to_string() })?;
        let v = schema::validate(schema::protocol(), &doc);
        if !v.errors.is_empty() {
            errors.extend(v.errors);
            return Ok(());
        }
        let root = doc.root_element();
        let issue_instant = time_attr(root, "IssueInstant").unwrap_or(now);
        let vt = match explicit {
            Some(t) => t,
            None if issue_instant > now && issue_instant < add_secs(now, 300) => issue_instant,
            None => now,
        };

        let assertions: Vec<Node> = children(root, ns::SAML, "Assertion").collect();
        let issuer = issuer(root).or_else(|| assertions.first().and_then(|a| issuer(*a)));
        if self.idp.entity_id.as_deref() != issuer.as_deref() {
            errors.push(format!(
                "received unexpected message from '{}'; expected it to be from '{}'",
                issuer.unwrap_or_default(),
                self.idp.entity_id.clone().unwrap_or_default()
            ));
            return Ok(());
        }
        if self.idp.fingerprints.is_empty() && self.idp.certs.is_empty() && self.idp.keys.is_empty() {
            errors.push("could not find certificate to validate message".into());
            return Ok(());
        }
        let ids = IdMap::from(v.ids);
        let mut response_signed = false;
        if let Some(sig) = signature_for(&doc, root)? {
            let e = validate_signature(&doc, &ids, Some(sig), &self.idp.keys, &self.idp.fingerprints, &self.idp.certs)?;
            if !e.is_empty() {
                errors.extend(e);
                return Ok(());
            }
            response_signed = true;
        }
        let mut signed_assertions: Vec<String> = Vec::new();
        for a in &assertions {
            let Some(sig) = signature_for(&doc, *a)? else { continue };
            let e = validate_signature(&doc, &ids, Some(sig), &self.idp.keys, &self.idp.fingerprints, &self.idp.certs)?;
            if !e.is_empty() {
                errors.extend(e);
                return Ok(());
            }
            signed_assertions.push(a.attribute("ID").unwrap_or("").to_string());
        }
        drop(assertions);
        drop(doc);

        if !self.sp.private_keys.is_empty() && self.decrypt(xml)? {
            if let Some(e) = schema_errors(xml) {
                errors.extend(e);
                return Ok(());
            }
        }

        let text = xml.clone();
        let doc = crate::parse(&text).map_err(|e| Raised { class: "Nokogiri::XML::SyntaxError", message: e.to_string() })?;
        let v = schema::validate(schema::protocol(), &doc);
        let ids = IdMap::from(v.ids);
        let root = doc.root_element();
        let status = child(root, ns::SAMLP, "Status");
        let code = status.and_then(|s| child(s, ns::SAMLP, "StatusCode")).and_then(|c| c.attribute("Value"));
        if code != Some(STATUS_SUCCESS) {
            let shown = status.map(|s| &text[s.range()]).unwrap_or("");
            errors.push(format!("response is not successful: {shown}"));
            return Ok(());
        }
        let assertions: Vec<Node> = children(root, ns::SAML, "Assertion").collect();
        if assertions.is_empty() {
            errors.push("no assertion found".into());
            return Ok(());
        }
        let ids_in_order: Vec<String> = assertions.iter().map(|a| a.attribute("ID").unwrap_or("").to_string()).collect();
        for (idx, a) in assertions.iter().enumerate() {
            let assertion_signed = signed_assertions.contains(&ids_in_order[idx]);
            if !response_signed && !assertion_signed {
                let sig = signature_for(&doc, *a)?;
                if sig.is_none() {
                    errors.push("neither response nor assertion were signed".into());
                    return Ok(());
                }
                let e = validate_signature(&doc, &ids, sig, &[], &self.idp.fingerprints, &self.idp.certs)?;
                if !e.is_empty() {
                    errors.extend(e);
                    return Ok(());
                }
            }
            let conditions = child(*a, ns::SAML, "Conditions");
            let not_on_or_after = conditions.and_then(|c| time_attr(c, "NotOnOrAfter"));
            let a_issued = time_attr(*a, "IssueInstant").unwrap_or(vt);
            if not_on_or_after.is_none() && (add_secs(a_issued, 300) < vt || add_secs(a_issued, -300) > vt) {
                errors.push("assertion not recently issued".into());
                return Ok(());
            }
            if let Some(c) = conditions {
                let e = validate_conditions(c, vt, &self.sp.entity_id, ignore_audience);
                if !e.is_empty() {
                    errors.extend(e);
                    return Ok(());
                }
            }
            if self.sp.private_keys.is_empty() {
                continue;
            }
            // `assertion.decrypt`: every `EncryptedData` left in the
            // document (an `EncryptedID`, say), then the schema again
            let mut copy = xml.clone();
            if self.decrypt(&mut copy)? {
                *xml = copy;
                if let Some(e) = schema_errors(xml) {
                    errors.extend(e);
                    return Ok(());
                }
                // the remaining assertions are re-read from the new document
                return self.after_decrypt(xml, errors, idx + 1, vt, response_signed, &signed_assertions, ignore_audience);
            }
        }
        Ok(())
    }

    /// The assertion loop's remaining iterations after a decryption
    /// replaced content (the cached assertion list is stale in Ruby too,
    /// but its nodes are the same ones).
    #[allow(clippy::too_many_arguments)]
    fn after_decrypt(&self, xml: &mut String, errors: &mut Vec<String>, from: usize, vt: Time, response_signed: bool, signed: &[String], ignore_audience: bool) -> Result<(), Raised> {
        let text = xml.clone();
        let doc = crate::parse(&text).map_err(|e| Raised { class: "Nokogiri::XML::SyntaxError", message: e.to_string() })?;
        let v = schema::validate(schema::protocol(), &doc);
        let ids = IdMap::from(v.ids);
        let root = doc.root_element();
        let assertions: Vec<Node> = children(root, ns::SAML, "Assertion").collect();
        for a in assertions.iter().skip(from) {
            let assertion_signed = signed.iter().any(|s| Some(s.as_str()) == a.attribute("ID"));
            if !response_signed && !assertion_signed {
                let sig = signature_for(&doc, *a)?;
                if sig.is_none() {
                    errors.push("neither response nor assertion were signed".into());
                    return Ok(());
                }
                let e = validate_signature(&doc, &ids, sig, &[], &self.idp.fingerprints, &self.idp.certs)?;
                if !e.is_empty() {
                    errors.extend(e);
                    return Ok(());
                }
            }
            let conditions = child(*a, ns::SAML, "Conditions");
            let not_on_or_after = conditions.and_then(|c| time_attr(c, "NotOnOrAfter"));
            let a_issued = time_attr(*a, "IssueInstant").unwrap_or(vt);
            if not_on_or_after.is_none() && (add_secs(a_issued, 300) < vt || add_secs(a_issued, -300) > vt) {
                errors.push("assertion not recently issued".into());
                return Ok(());
            }
            if let Some(c) = conditions {
                let e = validate_conditions(c, vt, &self.sp.entity_id, ignore_audience);
                if !e.is_empty() {
                    errors.extend(e);
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    /// `Base#decrypt` with `find_decryption_key`: each `EncryptedData`'s
    /// parent is replaced by the first node of its plaintext. A failed
    /// decryption is swallowed, as the gem's rescue does.
    fn decrypt(&self, xml: &mut String) -> Result<bool, Raised> {
        let text = xml.clone();
        let doc = crate::parse(&text).map_err(|e| Raised { class: "Nokogiri::XML::SyntaxError", message: e.to_string() })?;
        let ids = IdMap::from(schema::validate(schema::protocol(), &doc).ids);
        let eds: Vec<Node> = doc.descendants().filter(|n| is(*n, ns::XENC, "EncryptedData")).collect();
        if eds.is_empty() {
            return Ok(false);
        }
        let mut splices: Vec<(std::ops::Range<usize>, String)> = Vec::new();
        for ed in &eds {
            let keys = self.decryption_keys(*ed)?;
            let Some(parent) = ed.parent_element() else { continue };
            if splices.iter().any(|(r, _)| r.start <= parent.range().start && parent.range().end <= r.end || parent.range().start <= r.start && r.end <= parent.range().end) {
                continue;
            }
            for key in keys {
                let Ok(plain) = xenc::decrypt(*ed, &ids, key) else { continue };
                let Ok(plain) = String::from_utf8(plain) else { continue };
                if let Some(rep) = first_node(*ed, parent, &plain) {
                    splices.push((parent.range(), rep));
                }
                break;
            }
        }
        splices.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
        for (r, rep) in splices {
            xml.replace_range(r, &rep);
        }
        Ok(true)
    }

    /// `find_decryption_key`: the private key matching a certificate the
    /// `EncryptedKey` names, else all of them.
    fn decryption_keys(&self, ed: Node) -> Result<Vec<&RsaPrivateKey>, Raised> {
        use rsa::traits::PublicKeyParts;
        let datas = child(ed, ns::DSIG, "KeyInfo")
            .and_then(|ki| child(ki, ns::XENC, "EncryptedKey"))
            .and_then(|ek| child(ek, ns::DSIG, "KeyInfo"))
            .map(|ki| children(ki, ns::DSIG, "X509Data").collect::<Vec<_>>())
            .unwrap_or_default();
        for d in datas {
            let cert = if let Some(c) = child(d, ns::DSIG, "X509Certificate") {
                Some(Certificate::from_base64(&content(c)).map_err(|_| Raised { class: "OpenSSL::X509::CertificateError", message: "PEM_read_bio_X509: no start line".into() })?)
            } else if let Some(is) = child(d, ns::DSIG, "X509IssuerSerial") {
                let serial = child(is, ns::DSIG, "X509SerialNumber").map(content).unwrap_or_default();
                let serial: Vec<u8> = decimal_to_be_bytes(&serial);
                self.sp.encryption_certs.iter().find(|c| trim_zeros(&c.serial) == trim_zeros(&serial)).cloned()
            } else {
                None
            };
            let Some(cert) = cert else { continue };
            let crate::keys::PublicKey::Rsa(pk) = &cert.public_key else { continue };
            if let Some(k) = self.sp.private_keys.iter().find(|k| k.n() == pk.n() && k.e() == pk.e()) {
                return Ok(vec![k]);
            }
        }
        Ok(self.sp.private_keys.iter().collect())
    }
}

fn trim_zeros(b: &[u8]) -> &[u8] {
    let i = b.iter().position(|x| *x != 0).unwrap_or(b.len());
    &b[i..]
}

/// `String#to_i` of a decimal serial, as big-endian bytes.
fn decimal_to_be_bytes(s: &str) -> Vec<u8> {
    let digits: String = s.trim().chars().take_while(|c| c.is_ascii_digit()).collect();
    let mut out: Vec<u8> = vec![0];
    for d in digits.bytes() {
        let mut carry = u32::from(d - b'0');
        for b in out.iter_mut().rev() {
            let v = u32::from(*b) * 10 + carry;
            *b = (v & 0xff) as u8;
            carry = v >> 8;
        }
        while carry > 0 {
            out.insert(0, (carry & 0xff) as u8);
            carry >>= 8;
        }
    }
    out
}

fn schema_errors(xml: &str) -> Option<Vec<String>> {
    let doc = crate::parse(xml).ok()?;
    let v = schema::validate(schema::protocol(), &doc);
    (!v.errors.is_empty()).then_some(v.errors)
}

/// The first node of `plain` parsed where `ed` sits, as XML text that
/// means the same in `parent`'s place: an element gets the namespace
/// declarations it relied on from around `ed`.
fn first_node(ed: Node, parent: Node, plain: &str) -> Option<String> {
    let scope = crate::c14n::in_scope(ed);
    let mut wrapper = String::from("<w");
    for (p, u) in &scope {
        let u = u.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;");
        if p.is_empty() {
            wrapper.push_str(&format!(" xmlns=\"{u}\""));
        } else {
            wrapper.push_str(&format!(" xmlns:{p}=\"{u}\""));
        }
    }
    wrapper.push('>');
    wrapper.push_str(plain);
    wrapper.push_str("</w>");
    let doc = crate::parse(&wrapper).ok()?;
    let first = doc.root_element().first_child()?;
    let r = first.range();
    let slice = &wrapper[r.start..r.end];
    if !first.is_element() {
        return Some(slice.to_string());
    }
    // namespaces the element used from `ed`'s scope but `parent`'s
    // parent doesn't bind the same way
    let outer = parent.parent_element().map(crate::c14n::in_scope).unwrap_or_default();
    let own: Vec<String> = first
        .namespaces()
        .map(|n| n.name().unwrap_or("").to_string())
        .filter(|p| {
            let decl = if p.is_empty() { "xmlns=".to_string() } else { format!("xmlns:{p}=") };
            wrapper[first.range()].split('>').next().is_some_and(|tag| tag.contains(&decl))
        })
        .collect();
    let mut extra = String::new();
    for (p, u) in &scope {
        if own.contains(p) || outer.get(p) == Some(u) {
            continue;
        }
        let u = u.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;");
        if p.is_empty() {
            extra.push_str(&format!(" xmlns=\"{u}\""));
        } else {
            extra.push_str(&format!(" xmlns:{p}=\"{u}\""));
        }
    }
    let qlen = crate::c14n::element_qname(first).len();
    let mut out = slice.to_string();
    out.insert_str(1 + qlen, &extra);
    Some(out)
}

/// `Conditions#validate`
pub fn validate_conditions(c: Node, vt: Time, audience: &str, ignore_audience: bool) -> Vec<String> {
    let mut errors = Vec::new();
    if let Some(nb) = time_attr(c, "NotBefore") {
        if vt < nb {
            errors.push(format!("not_before {} is later than now ({})", time_to_s(nb), time_to_s(vt)));
        }
    }
    if let Some(na) = time_attr(c, "NotOnOrAfter") {
        if vt >= na {
            errors.push(format!("not_on_or_after {} is earlier than now ({})", time_to_s(na), time_to_s(vt)));
        }
    }
    for r in c.children().filter(|n| n.is_element()) {
        match r.tag_name().name() {
            "AudienceRestriction" => {
                if ignore_audience {
                    continue;
                }
                let list: Vec<String> = children(r, ns::SAML, "Audience").map(content).collect();
                if !list.iter().any(|a| a == audience) {
                    errors.push(format!("audience {audience} not in allowed list of {}", list.join(", ")));
                }
            }
            "OneTimeUse" => {}
            other => errors.push(format!("unable to validate {other} condition")),
        }
    }
    errors
}

/// What Canvas reads from a response after `valid_response?`.
#[derive(Debug, Clone, Default)]
pub struct ResponseData {
    pub id: Option<String>,
    pub in_response_to: Option<String>,
    pub destination: Option<String>,
    pub issuer: Option<String>,
    /// the response's own `issuer` (not the assertion's)
    pub response_issuer: Option<String>,
    /// the first assertion's
    pub name_id: Option<NameId>,
    /// `assertion.attribute_statements.first.to_h`; `None` when it raised
    pub attributes: Option<Vec<(String, AttrValue)>>,
    pub session_index: Option<String>,
    pub has_assertion: bool,
    pub one_time_use: bool,
    pub not_on_or_after: Option<Time>,
    /// `[response, *assertions].filter_map(&:signing_key)` certificates (base64)
    pub signing_certs: Vec<String>,
    pub missing_signature: bool,
}

pub fn response_data(xml: &str) -> Option<ResponseData> {
    let doc = crate::parse(xml).ok()?;
    let root = doc.root_element();
    let assertions: Vec<Node> = children(root, ns::SAML, "Assertion").collect();
    let mut d = ResponseData {
        id: root.attribute("ID").map(str::to_string),
        in_response_to: root.attribute("InResponseTo").map(str::to_string),
        destination: root.attribute("Destination").map(str::to_string),
        issuer: issuer(root).or_else(|| assertions.first().and_then(|a| issuer(*a))),
        response_issuer: issuer(root),
        has_assertion: !assertions.is_empty(),
        ..Default::default()
    };
    for el in std::iter::once(root).chain(assertions.iter().copied()) {
        if let Ok(Some(sig)) = signature_for(&doc, el) {
            if let Some(x) = SigningKey::from_signature(sig).and_then(|k| k.x509) {
                d.signing_certs.push(x);
            }
        } else {
            d.missing_signature = true;
        }
    }
    if let Some(a) = assertions.first() {
        d.name_id = child(*a, ns::SAML, "Subject").and_then(|s| child(s, ns::SAML, "NameID")).map(name_id);
        let statements: Vec<Node> = a.children().filter(|n| is(*n, ns::SAML, "AuthnStatement") || is(*n, ns::SAML, "AttributeStatement")).collect();
        d.session_index = statements
            .iter()
            .find(|s| s.tag_name().name() == "AuthnStatement")
            .and_then(|s| s.attribute("SessionIndex").map(str::to_string));
        d.attributes = match statements.iter().find(|s| s.tag_name().name() == "AttributeStatement") {
            Some(s) => attribute_hash(*s),
            None => Some(Vec::new()),
        };
        if let Some(c) = child(*a, ns::SAML, "Conditions") {
            d.one_time_use = c.children().any(|r| r.is_element() && r.tag_name().name() == "OneTimeUse");
            d.not_on_or_after = time_attr(c, "NotOnOrAfter");
        }
    }
    Some(d)
}

/// The X500 attribute profile's OIDs (`SAML2::Attribute::X500`).
pub const X500_OIDS: &[(&str, &str)] = &[
    ("urn:oid:2.5.4.42", "givenName"),
    ("urn:oid:2.5.4.4", "sn"),
    ("urn:oid:2.16.840.1.113730.3.1.241", "displayName"),
    ("urn:oid:2.16.840.1.113730.3.1.3", "employeeNumber"),
    ("urn:oid:2.16.840.1.113730.3.1.4", "employeeType"),
    ("urn:oid:2.16.840.1.113730.3.1.39", "preferredLanguage"),
    ("urn:oid:1.3.6.1.4.1.5923.1.1.1.1", "eduPersonAffiliation"),
    ("urn:oid:1.3.6.1.4.1.5923.1.1.1.11", "eduPersonAssurance"),
    ("urn:oid:1.3.6.1.4.1.5923.1.1.1.7", "eduPersonEntitlement"),
    ("urn:oid:1.3.6.1.4.1.5923.1.1.1.2", "eduPersonNickname"),
    ("urn:oid:1.3.6.1.4.1.5923.1.1.1.3", "eduPersonOrgDN"),
    ("urn:oid:1.3.6.1.4.1.5923.1.1.1.4", "eduPersonOrgUnitDN"),
    ("urn:oid:1.3.6.1.4.1.5923.1.1.1.5", "eduPersonPrimaryAffiliation"),
    ("urn:oid:1.3.6.1.4.1.5923.1.1.1.8", "eduPersonPrimaryOrgUnitDN"),
    ("urn:oid:1.3.6.1.4.1.5923.1.1.1.6", "eduPersonPrincipalName"),
    ("urn:oid:1.3.6.1.4.1.5923.1.1.1.9", "eduPersonScopedAffiliation"),
    ("urn:oid:1.3.6.1.4.1.5923.1.1.1.10", "eduPersonTargetedID"),
    ("urn:oid:0.9.2342.19200300.100.1.1", "uid"),
    ("urn:oid:0.9.2342.19200300.100.1.3", "mail"),
];

/// `AttributeStatement#to_h`: friendly names, then names over them.
fn attribute_hash(stmt: Node) -> Option<Vec<(String, AttrValue)>> {
    struct A {
        name: Option<String>,
        friendly: Option<String>,
        value: AttrValue,
    }
    let mut attrs = Vec::new();
    for a in children(stmt, ns::SAML, "Attribute") {
        let name = a.attribute("Name").map(str::to_string);
        let mut friendly = a.attribute("FriendlyName").map(str::to_string);
        let x500 = a.attribute((ns::X500, "Encoding")).is_some()
            || (matches!(a.attribute("NameFormat"), None | Some("urn:oasis:names:tc:SAML:2.0:attrname-format:uri"))
                && X500_OIDS.iter().any(|(o, _)| Some(*o) == name.as_deref()));
        if x500 && friendly.is_none() {
            friendly = X500_OIDS.iter().find(|(o, _)| Some(*o) == name.as_deref()).map(|(_, f)| f.to_string());
        }
        let mut values = Vec::new();
        for v in children(a, ns::SAML, "AttributeValue") {
            values.push(convert_value(v)?);
        }
        let value = match values.len() {
            0 => AttrValue::Nil,
            1 => values.pop().expect("one"),
            _ => AttrValue::List(values),
        };
        attrs.push(A { name, friendly, value });
    }
    let build = |by_friendly: bool| -> Vec<(Option<String>, AttrValue)> {
        let mut out: Vec<(Option<String>, AttrValue)> = Vec::new();
        for a in &attrs {
            let key = if by_friendly { a.friendly.clone().or_else(|| a.name.clone()) } else { a.name.clone() };
            match out.iter_mut().find(|(k, _)| *k == key) {
                Some((_, prior)) => {
                    let mut list = match std::mem::replace(prior, AttrValue::Nil) {
                        AttrValue::List(l) => l,
                        other => vec![other],
                    };
                    match &a.value {
                        AttrValue::List(l) => list.extend(l.iter().cloned()),
                        v => list.push(v.clone()),
                    }
                    *prior = AttrValue::List(list);
                }
                None => out.push((key, a.value.clone())),
            }
        }
        out
    };
    let mut merged: Vec<(Option<String>, AttrValue)> = build(true);
    for (k, v) in build(false) {
        match merged.iter_mut().find(|(mk, _)| *mk == k) {
            Some(slot) => slot.1 = v,
            None => merged.push((k, v)),
        }
    }
    // a `nil` key (an attribute without a Name) can't be looked up by name
    Some(merged.into_iter().filter_map(|(k, v)| k.map(|k| (k, v))).collect())
}

/// `convert_from_xsi`; `None` where Ruby's conversion raises.
fn convert_value(v: Node) -> Option<AttrValue> {
    let text = content(v);
    let Some(t) = v.attribute((ns::XSI, "type")) else { return Some(AttrValue::Str(text)) };
    let (p, local) = match t.split_once(':') {
        Some((p, l)) => (Some(p), l),
        None => (None, t),
    };
    let uri = v.lookup_namespace_uri(p);
    if uri != Some(ns::XS) {
        return Some(AttrValue::Str(text));
    }
    Some(match local {
        "boolean" => AttrValue::Bool(text == "true" || text == "1"),
        "date" => AttrValue::Date(text),
        "dateTime" => AttrValue::Time(parse_xs_datetime(&text)?),
        _ => AttrValue::Str(text),
    })
}

impl<'a, 'i> From<HashMap<String, Node<'a, 'i>>> for IdMap<'a, 'i> {
    fn from(map: HashMap<String, Node<'a, 'i>>) -> Self {
        IdMap::from_map(map)
    }
}
