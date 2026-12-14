//! Public keys from certificates, `SubjectPublicKeyInfo` and
//! `RSAKeyValue`s, and RSA private keys, compared and used as OpenSSL does.

use base64::Engine as _;
use der::{Decode, Encode};
use rsa::pkcs1::DecodeRsaPrivateKey;
use rsa::pkcs8::{DecodePrivateKey, DecodePublicKey};
use rsa::{BigUint, Pkcs1v15Sign, RsaPrivateKey, RsaPublicKey};
use sha1::Sha1;
use sha2::{Digest, Sha224, Sha256, Sha384, Sha512};

use crate::dsig::{DigestAlg, DsigError, KeyKind};

#[derive(Clone, Debug)]
pub enum PublicKey {
    Rsa(RsaPublicKey),
    /// another algorithm (EC, DSA): Ruby's `PKey#to_s` isn't its PEM for
    /// these, so saml2 never matches or verifies with one
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyError(pub String);

const RSA_OID: &str = "1.2.840.113549.1.1.1";

impl PublicKey {
    /// A `SubjectPublicKeyInfo` in DER.
    pub fn from_spki_der(der: &[u8]) -> Result<Self, KeyError> {
        let spki = spki::SubjectPublicKeyInfoRef::from_der(der).map_err(|e| KeyError(e.to_string()))?;
        match spki.algorithm.oid.to_string().as_str() {
            RSA_OID => RsaPublicKey::from_public_key_der(der).map(Self::Rsa).map_err(|e| KeyError(e.to_string())),
            _ => Ok(Self::Unsupported),
        }
    }

    /// A PEM `PUBLIC KEY` (or `RSA PUBLIC KEY`), or a certificate.
    pub fn from_pem(pem: &str) -> Result<Self, KeyError> {
        let (label, der) = pem_decode(pem)?;
        match label.as_str() {
            "PUBLIC KEY" => Self::from_spki_der(&der),
            "RSA PUBLIC KEY" => {
                use rsa::pkcs1::DecodeRsaPublicKey;
                RsaPublicKey::from_pkcs1_der(&der).map(Self::Rsa).map_err(|e| KeyError(e.to_string()))
            }
            "CERTIFICATE" => Ok(Certificate::from_der(&der)?.public_key),
            other => Err(KeyError(format!("unsupported PEM {other}"))),
        }
    }

    /// `RSAKeyValue`'s big-endian modulus and exponent.
    pub fn from_rsa_parts(n: &[u8], e: &[u8]) -> Result<Self, KeyError> {
        RsaPublicKey::new(BigUint::from_bytes_be(n), BigUint::from_bytes_be(e))
            .map(Self::Rsa)
            .map_err(|e| KeyError(e.to_string()))
    }

    /// The key as a DER `SubjectPublicKeyInfo`: OpenSSL's `public_key.to_s`
    /// compares keys by this encoding.
    pub fn spki_der(&self) -> Option<Vec<u8>> {
        use rsa::pkcs8::EncodePublicKey;
        match self {
            Self::Rsa(k) => k.to_public_key_der().ok().map(|d| d.as_bytes().to_vec()),
            Self::Unsupported => None,
        }
    }

    pub fn verify(&self, kind: KeyKind, alg: DigestAlg, data: &[u8], sig: &[u8]) -> Result<bool, DsigError> {
        let hashed = alg.digest(data);
        match (self, kind) {
            (Self::Rsa(k), KeyKind::Rsa) => {
                let scheme = match alg {
                    DigestAlg::Sha1 => Pkcs1v15Sign::new::<Sha1>(),
                    DigestAlg::Sha224 => Pkcs1v15Sign::new::<Sha224>(),
                    DigestAlg::Sha256 => Pkcs1v15Sign::new::<Sha256>(),
                    DigestAlg::Sha384 => Pkcs1v15Sign::new::<Sha384>(),
                    DigestAlg::Sha512 => Pkcs1v15Sign::new::<Sha512>(),
                };
                Ok(k.verify(scheme, &hashed, sig).is_ok())
            }
            _ => Err(DsigError::Malformed("key does not match the signature method".into())),
        }
    }

    /// Verify an RSA signature over `data` (the HTTP-Redirect binding).
    pub fn verify_rsa(&self, alg: DigestAlg, data: &[u8], sig: &[u8]) -> bool {
        self.verify(KeyKind::Rsa, alg, data, sig).unwrap_or(false)
    }
}

/// An X.509 certificate: its DER (for the SHA1 fingerprint) and key.
#[derive(Clone, Debug)]
pub struct Certificate {
    pub der: Vec<u8>,
    pub public_key: PublicKey,
    pub serial: Vec<u8>,
}

impl Certificate {
    pub fn from_der(der: &[u8]) -> Result<Self, KeyError> {
        let cert = x509_cert::Certificate::from_der(der).map_err(|e| KeyError(e.to_string()))?;
        let spki = cert
            .tbs_certificate
            .subject_public_key_info
            .to_der()
            .map_err(|e| KeyError(e.to_string()))?;
        Ok(Certificate {
            der: der.to_vec(),
            public_key: PublicKey::from_spki_der(&spki)?,
            serial: cert.tbs_certificate.serial_number.as_bytes().to_vec(),
        })
    }

    /// `OpenSSL::X509::Certificate.new(Base64.decode64(text))`
    pub fn from_base64(text: &str) -> Result<Self, KeyError> {
        Self::from_der(&ruby_decode64(text))
    }

    /// PEM, or DER (`OpenSSL::X509::Certificate.new` takes either).
    pub fn from_pem_or_der(data: &[u8]) -> Result<Self, KeyError> {
        if let Ok(s) = std::str::from_utf8(data) {
            if s.contains("-----BEGIN") {
                let (_, der) = pem_decode(s)?;
                return Self::from_der(&der);
            }
        }
        Self::from_der(data)
    }

    /// `SAML2::KeyInfo#fingerprint`: the SHA1 of the DER, colon-separated.
    pub fn fingerprint(&self) -> String {
        format_fingerprint(&hex(&Sha1::digest(&self.der)))
    }
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// `SAML2::KeyInfo.format_fingerprint`
pub fn format_fingerprint(fp: &str) -> String {
    let h: Vec<char> = fp.to_lowercase().chars().filter(|c| c.is_ascii_hexdigit()).collect();
    let mut out = String::new();
    for (i, c) in h.iter().enumerate() {
        out.push(*c);
        if i % 2 == 1 && i + 1 < h.len() {
            out.push(':');
        }
    }
    out
}

/// Ruby's lenient `Base64.decode64`: skips anything outside the alphabet
/// and stops at `=`.
pub fn ruby_decode64(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => continue,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

fn pem_decode(pem: &str) -> Result<(String, Vec<u8>), KeyError> {
    let begin = pem.find("-----BEGIN ").ok_or_else(|| KeyError("no PEM header".into()))?;
    let rest = &pem[begin + 11..];
    let label_end = rest.find("-----").ok_or_else(|| KeyError("bad PEM header".into()))?;
    let label = rest[..label_end].to_string();
    let body_start = label_end + 5;
    let end_marker = format!("-----END {label}-----");
    let body_end = rest.find(&end_marker).ok_or_else(|| KeyError("no PEM footer".into()))?;
    let body: String = rest[body_start..body_end].chars().filter(|c| !c.is_whitespace()).collect();
    let der = base64::engine::general_purpose::STANDARD
        .decode(body)
        .map_err(|e| KeyError(e.to_string()))?;
    Ok((label, der))
}

/// An RSA private key in PEM (PKCS#1 or PKCS#8).
pub fn rsa_private_key_from_pem(pem: &str) -> Result<RsaPrivateKey, KeyError> {
    let (label, der) = pem_decode(pem)?;
    match label.as_str() {
        "RSA PRIVATE KEY" => RsaPrivateKey::from_pkcs1_der(&der).map_err(|e| KeyError(e.to_string())),
        "PRIVATE KEY" => RsaPrivateKey::from_pkcs8_der(&der).map_err(|e| KeyError(e.to_string())),
        other => Err(KeyError(format!("unsupported private key PEM {other}"))),
    }
}

/// `private_key.sign(digest, data)`: an RSA PKCS#1 v1.5 signature (the
/// HTTP-Redirect binding's `Signature`).
pub fn sign_rsa(key: &RsaPrivateKey, alg: DigestAlg, data: &[u8]) -> Result<Vec<u8>, KeyError> {
    let hashed = alg.digest(data);
    let scheme = match alg {
        DigestAlg::Sha1 => Pkcs1v15Sign::new::<Sha1>(),
        DigestAlg::Sha224 => Pkcs1v15Sign::new::<Sha224>(),
        DigestAlg::Sha256 => Pkcs1v15Sign::new::<Sha256>(),
        DigestAlg::Sha384 => Pkcs1v15Sign::new::<Sha384>(),
        DigestAlg::Sha512 => Pkcs1v15Sign::new::<Sha512>(),
    };
    key.sign(scheme, &hashed).map_err(|e| KeyError(e.to_string()))
}
