//! What the SAML endpoints share: `config/saml.yml` (`AuthenticationProvider::SAML.config`,
//! its private keys and certificates), a provider's `idp_metadata`, and
//! the HTTP-Redirect binding (`SAML2::Bindings::HTTPRedirect`).

use std::io::Write as _;
use std::path::PathBuf;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use canvas_db::auth_rows::AuthProviderRow;
use canvas_xmlsec::dsig::DigestAlg;
use canvas_xmlsec::metadata::{self, IdpMetadata};
use canvas_xmlsec::saml::{Kind, ParseError, Raised};
use rsa::RsaPrivateKey;
use serde_json::Value;
use yaml_rust2::Yaml;

use crate::api::Fallback;

pub(super) const RSA_SHA1: &str = "http://www.w3.org/2000/09/xmldsig#rsa-sha1";
pub(super) const RSA_SHA256: &str = "http://www.w3.org/2001/04/xmldsig-more#rsa-sha256";
const DSA_SHA1: &str = "http://www.w3.org/2000/09/xmldsig#dsa-sha1";
/// `SAML2.config[:max_message_size]`
pub(super) const MAX_MESSAGE_SIZE: usize = 1024 * 1024;

/// A `SAML2::InvalidMessage` (or the `OpenSSL::X509::CertificateError`
/// the controller answers with 422), or Rails' 500.
pub(super) enum Failure {
    Invalid(String),
    Certificate(String),
    Raise(Fallback),
}

impl From<Fallback> for Failure {
    fn from(f: Fallback) -> Self {
        Failure::Raise(f)
    }
}

impl From<Raised> for Failure {
    fn from(r: Raised) -> Self {
        if r.class == "OpenSSL::X509::CertificateError" {
            Failure::Certificate(r.message)
        } else {
            Failure::Raise(Fallback::raised(r.class, r.message))
        }
    }
}

impl From<ParseError> for Failure {
    fn from(e: ParseError) -> Self {
        match e {
            ParseError::Corrupt => Failure::Invalid("SAML2::CorruptMessage".into()),
            ParseError::Unknown(m) => Failure::Invalid(m),
        }
    }
}

pub(super) fn invalid(class: &str) -> Failure {
    Failure::Invalid(class.into())
}

/// `ConfigFile.load("saml") || {}`
fn config() -> Option<Yaml> {
    super::otp_mail::config_file("saml")
}

fn yaml_strs(v: &Yaml) -> Vec<String> {
    match v {
        Yaml::String(s) => vec![s.clone()],
        Yaml::Array(a) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        _ => Vec::new(),
    }
}

/// `resolve_saml_key_path`: relative to `config/`, and only if it exists.
pub(super) fn resolve(path: &str) -> Option<PathBuf> {
    let p = PathBuf::from(path);
    let p = if p.is_relative() {
        let root = std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into());
        PathBuf::from(root).join("config").join(p)
    } else {
        p
    };
    p.exists().then_some(p)
}

fn encryption() -> Option<Yaml> {
    let c = config()?;
    let e = c["encryption"].clone();
    matches!(e, Yaml::Hash(_)).then_some(e)
}

/// `private_keys.values`, each read with `OpenSSL::PKey::RSA.new`.
pub(super) fn private_keys() -> Result<Vec<RsaPrivateKey>, Fallback> {
    let Some(enc) = encryption() else { return Ok(Vec::new()) };
    let mut paths: Vec<PathBuf> = Vec::new();
    for p in yaml_strs(&enc["private_key"]).into_iter().take(1).chain(yaml_strs(&enc["additional_private_keys"])) {
        if let Some(path) = resolve(&p)
            && !paths.contains(&path)
        {
            paths.push(path);
        }
    }
    paths
        .iter()
        .map(|p| {
            let pem = std::fs::read_to_string(p).unwrap_or_default();
            canvas_xmlsec::keys::rsa_private_key_from_pem(&pem)
                .map_err(|_| Fallback::raised("OpenSSL::PKey::RSAError", "Neither PUB key nor PRIV key: unsupported".into()))
        })
        .collect()
}

/// `AuthenticationProvider::SAML.private_key`, for a provider that signs.
pub(super) fn signing_key(aac: &AuthProviderRow) -> Result<Option<(RsaPrivateKey, String)>, Fallback> {
    let Some(alg) = sig_alg(aac) else { return Ok(None) };
    Ok(private_keys()?.into_iter().next().map(|k| (k, alg)))
}

/// The certificate files of `encryption: certificate:` and, when
/// `include_all`, `additional_certificates:` (the SP's encryption keys).
pub(super) fn certificate_files(include_all: bool) -> Vec<String> {
    let Some(enc) = encryption() else { return Vec::new() };
    let mut out = Vec::new();
    let mut first = true;
    for p in yaml_strs(&enc["certificate"]) {
        let Some(path) = resolve(&p) else { continue };
        if first || include_all {
            out.push(std::fs::read_to_string(path).unwrap_or_default());
        }
        first = false;
    }
    if include_all {
        for p in yaml_strs(&enc["additional_certificates"]) {
            if let Some(path) = resolve(&p) {
                out.push(std::fs::read_to_string(path).unwrap_or_default());
            }
        }
    }
    out
}

/// The `certificate:` files alone (the SP's signing keys in its metadata).
pub(super) fn signing_certificate_files() -> Vec<String> {
    let Some(enc) = encryption() else { return Vec::new() };
    yaml_strs(&enc["certificate"]).iter().filter_map(|p| resolve(p)).map(|p| std::fs::read_to_string(p).unwrap_or_default()).collect()
}

/// `tech_contact_name` and `tech_contact_email`
pub(super) fn tech_contact() -> (String, Vec<String>) {
    let c = config().unwrap_or(Yaml::Null);
    let name = c["tech_contact_name"].as_str().map(str::to_string).unwrap_or_else(|| "Webmaster".into());
    (name, yaml_strs(&c["tech_contact_email"]))
}

pub(super) fn settings(aac: &AuthProviderRow) -> Value {
    serde_json::from_str(&aac.settings).unwrap_or(Value::Null)
}

/// `sig_alg`: `settings["sig_alg"].presence`
pub(super) fn sig_alg(aac: &AuthProviderRow) -> Option<String> {
    settings(aac).get("sig_alg").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string)
}

fn str_list(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        _ => Vec::new(),
    }
}

/// `aac.signing_certificates`: `settings["signing_certificates"]`
pub(super) fn signing_certificates(aac: &AuthProviderRow) -> Vec<String> {
    str_list(settings(aac).get("signing_certificates"))
}

/// `aac.idp_metadata.identity_providers.first`
pub(super) fn idp_metadata(aac: &AuthProviderRow) -> Result<Option<IdpMetadata>, Failure> {
    let s = settings(aac);
    let metadata = s.get("metadata").and_then(Value::as_str);
    let c = metadata::Columns {
        idp_entity_id: aac.idp_entity_id.as_deref(),
        log_in_url: aac.log_in_url.as_deref(),
        log_out_url: aac.log_out_url.as_deref(),
        certificate_fingerprint: aac.certificate_fingerprint.as_deref(),
        metadata,
        synthetic: s.get("metadata_source").and_then(Value::as_str) == Some("generated"),
        signing_certificates: str_list(s.get("signing_certificates")),
        signing_keys: str_list(s.get("signing_keys")),
    };
    Ok(metadata::idp_metadata(&c)?)
}

/// `NoMethodError` on the `nil` an entity without an IdP role gives.
pub(super) fn no_idp(method: &str) -> Failure {
    Failure::Raise(Fallback::raised("NoMethodError", format!("undefined method '{method}' for nil")))
}

/// `URI.encode_www_form_component`
pub(super) fn www_form_escape(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// `URI.decode_www_form`
pub(super) fn decode_www_form(q: &str) -> Vec<(String, String)> {
    form_urlencoded::parse(q.as_bytes()).map(|(k, v)| (k.into_owned(), v.into_owned())).collect()
}

fn encode_www_form(pairs: &[(String, String)]) -> String {
    pairs.iter().map(|(k, v)| format!("{}={}", www_form_escape(k), www_form_escape(v))).collect::<Vec<_>>().join("&")
}

/// `HTTPRedirect.encode(message, relay_state:, private_key:, sig_alg:)`:
/// the destination with the deflated message (and its signature) in the query.
pub(super) fn redirect_encode(
    destination: Option<&str>,
    kind: Kind,
    xml: &str,
    relay_state: Option<&str>,
    signing: Option<(&RsaPrivateKey, &str)>,
) -> Result<String, Fallback> {
    let Some(dest) = destination else {
        return Err(Fallback::raised("URI::InvalidURIError", "bad URI(is not URI?): nil".into()));
    };
    if !super::cas::ruby_uri_ok(dest) {
        return Err(Fallback::raised("URI::InvalidURIError", format!("bad URI(is not URI?): {}", crate::api::raised::ruby_inspect_str(dest))));
    }
    let (before_frag, frag) = match dest.split_once('#') {
        Some((b, f)) => (b, Some(f)),
        None => (dest, None),
    };
    let (path, query) = match before_frag.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (before_frag, None),
    };
    let mut pairs: Vec<(String, String)> = query.map(decode_www_form).unwrap_or_default();
    pairs.retain(|(k, _)| !matches!(k.as_str(), "SAMLEncoding" | "SAMLRequest" | "SAMLResponse" | "RelayState" | "SigAlg" | "Signature"));
    let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    let _ = enc.write_all(xml.as_bytes());
    let deflated = enc.finish().unwrap_or_default();
    let param = if matches!(kind, Kind::AuthnRequest | Kind::LogoutRequest | Kind::Request) { "SAMLRequest" } else { "SAMLResponse" };
    let mut q = vec![(param.to_string(), B64.encode(deflated))];
    if let Some(rs) = relay_state {
        q.push(("RelayState".into(), rs.to_string()));
    }
    if let Some((key, alg)) = signing {
        if ![DSA_SHA1, RSA_SHA1, RSA_SHA256].contains(&alg) {
            return Err(Fallback::raised("ArgumentError", format!("Unsupported signature algorithm {alg}")));
        }
        q.push(("SigAlg".into(), alg.to_string()));
        let base = encode_www_form(&q);
        let digest = if alg == RSA_SHA256 { DigestAlg::Sha256 } else { DigestAlg::Sha1 };
        let sig = canvas_xmlsec::keys::sign_rsa(key, digest, base.as_bytes())
            .map_err(|e| Fallback::raised("OpenSSL::PKey::PKeyError", e.0))?;
        q.push(("Signature".into(), B64.encode(sig)));
    }
    pairs.extend(q);
    let mut out = format!("{path}?{}", encode_www_form(&pairs));
    if let Some(f) = frag {
        out.push('#');
        out.push_str(f);
    }
    Ok(out)
}

/// `rescue_from SAML2::InvalidMessage` / `CertificateError` and the 500.
pub(super) fn answer(ctx: &crate::ctx::Ctx, f: Failure) -> crate::routes::auth::Outcome {
    match f {
        Failure::Invalid(m) => super::saml::plain_status(ctx, axum::http::StatusCode::BAD_REQUEST, &m),
        Failure::Certificate(m) => super::saml::plain_status(ctx, axum::http::StatusCode::UNPROCESSABLE_ENTITY, &m),
        Failure::Raise(f) => Err(f),
    }
}

/// `HTTP_POST.decode`'s message: the base64 (`Base64.decode64`, size-checked).
pub(super) fn post_decode(b64: &str) -> Result<String, Failure> {
    if b64.len() > MAX_MESSAGE_SIZE {
        return Err(invalid("SAML2::MessageTooLarge"));
    }
    let bytes = canvas_xmlsec::keys::ruby_decode64(b64);
    // strict parsing of non-UTF-8 documents isn't ported: those are corrupt here
    String::from_utf8(bytes).map_err(|_| invalid("SAML2::CorruptMessage"))
}

/// `HTTPRedirect.decode`'s inflate: strict base64, raw inflate, 1MB cap.
pub(super) fn redirect_inflate(b64: &str) -> Result<String, Failure> {
    if b64.len() > MAX_MESSAGE_SIZE {
        return Err(invalid("SAML2::MessageTooLarge"));
    }
    let deflated = B64.decode(b64).map_err(|_| invalid("SAML2::CorruptMessage"))?;
    let mut z = flate2::Decompress::new(false);
    let mut out: Vec<u8> = Vec::new();
    loop {
        let (seen_in, seen_out) = (z.total_in(), z.total_out());
        out.reserve(64 * 1024);
        let status = z
            .decompress_vec(&deflated[seen_in as usize..], &mut out, flate2::FlushDecompress::None)
            .map_err(|_| invalid("SAML2::CorruptMessage"))?;
        if status == flate2::Status::StreamEnd {
            break;
        }
        if out.len() > MAX_MESSAGE_SIZE {
            return Err(invalid("SAML2::MessageTooLarge"));
        }
        // `zstream.finish` on a stream that never ended: `BufError`
        if z.total_in() == seen_in && z.total_out() == seen_out {
            return Err(invalid("SAML2::CorruptMessage"));
        }
    }
    if out.len() > MAX_MESSAGE_SIZE {
        return Err(invalid("SAML2::MessageTooLarge"));
    }
    String::from_utf8(out).map_err(|_| invalid("SAML2::CorruptMessage"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_like_saml2() {
        let url = redirect_encode(Some("https://idp/slo?a=1&b=x+y&SAMLRequest=old#f"), Kind::LogoutRequest, "<x/>", Some("r s"), None).unwrap();
        assert!(url.starts_with("https://idp/slo?a=1&b=x+y&SAMLRequest="));
        assert!(url.ends_with("&RelayState=r+s#f"));
        let b64 = url.split("SAMLRequest=").nth(1).unwrap().split('&').next().unwrap().replace("%2B", "+").replace("%2F", "/").replace("%3D", "=");
        assert_eq!(redirect_inflate(&b64).ok().as_deref(), Some("<x/>"));
    }

    #[test]
    fn inflate_rejects_garbage() {
        assert!(matches!(redirect_inflate("not base64!"), Err(Failure::Invalid(m)) if m == "SAML2::CorruptMessage"));
        assert!(matches!(redirect_inflate(&B64.encode(b"\xff\xff\xff")), Err(Failure::Invalid(m)) if m == "SAML2::CorruptMessage"));
    }
}
