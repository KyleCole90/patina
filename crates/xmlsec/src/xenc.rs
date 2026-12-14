//! XML-Enc decryption of an `EncryptedData` element with an RSA private
//! key, as `Nokogiri::XML::Node#decrypt_with(key:)` does: the content key
//! comes from an `EncryptedKey` in the `KeyInfo` (or one a
//! `RetrievalMethod` names), RSA-1_5 or RSA-OAEP; the data is AES-CBC or
//! AES-GCM.

use aes::cipher::{BlockDecryptMut, KeyIvInit, block_padding::NoPadding};
use aes_gcm::aead::{Aead, KeyInit};
use roxmltree::Node;
use rsa::{Oaep, Pkcs1v15Encrypt, RsaPrivateKey};

use crate::dsig::{IdMap, base64_content};
use crate::ns;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecryptError(pub String);

fn err(m: &str) -> DecryptError {
    DecryptError(m.to_string())
}

fn is(n: Node, uri: &str, name: &str) -> bool {
    n.is_element() && n.tag_name().namespace() == Some(uri) && n.tag_name().name() == name
}

fn child<'a, 'i>(n: Node<'a, 'i>, uri: &str, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| is(*c, uri, name))
}

fn cipher_value(n: Node) -> Result<Vec<u8>, DecryptError> {
    let cd = child(n, ns::XENC, "CipherData").ok_or_else(|| err("no CipherData"))?;
    let cv = child(cd, ns::XENC, "CipherValue").ok_or_else(|| err("no CipherValue (CipherReference is not supported)"))?;
    base64_content(cv).ok_or_else(|| err("CipherValue is not base64"))
}

/// Decrypt the key an `EncryptedKey` carries.
fn decrypt_key(ek: Node, key: &RsaPrivateKey) -> Result<Vec<u8>, DecryptError> {
    let m = child(ek, ns::XENC, "EncryptionMethod").ok_or_else(|| err("no EncryptionMethod"))?;
    let alg = m.attribute("Algorithm").ok_or_else(|| err("no Algorithm"))?;
    let ct = cipher_value(ek)?;
    let digest = child(m, ns::DSIG, "DigestMethod").and_then(|d| d.attribute("Algorithm"));
    let mgf = child(m, ns::XENC11, "MGF").and_then(|d| d.attribute("Algorithm"));
    if child(m, ns::XENC, "OAEPparams").is_some() {
        return Err(err("OAEPparams are not supported"));
    }
    match alg {
        "http://www.w3.org/2001/04/xmlenc#rsa-1_5" => key.decrypt(Pkcs1v15Encrypt, &ct).map_err(|_| err("key decryption failed")),
        "http://www.w3.org/2001/04/xmlenc#rsa-oaep-mgf1p" | "http://www.w3.org/2009/xmlenc11#rsa-oaep" => {
            let mgf = if alg.ends_with("rsa-oaep-mgf1p") { None } else { mgf };
            let padding = oaep(digest, mgf)?;
            key.decrypt(padding, &ct).map_err(|_| err("key decryption failed"))
        }
        _ => Err(err("unsupported key transport")),
    }
}

fn oaep(digest: Option<&str>, mgf: Option<&str>) -> Result<Oaep, DecryptError> {
    use sha1::Sha1;
    use sha2::{Sha224, Sha256, Sha384, Sha512};
    macro_rules! with_mgf {
        ($d:ty) => {
            match mgf {
                None | Some("http://www.w3.org/2009/xmlenc11#mgf1sha1") => Ok(Oaep::new_with_mgf_hash::<$d, Sha1>()),
                Some("http://www.w3.org/2009/xmlenc11#mgf1sha224") => Ok(Oaep::new_with_mgf_hash::<$d, Sha224>()),
                Some("http://www.w3.org/2009/xmlenc11#mgf1sha256") => Ok(Oaep::new_with_mgf_hash::<$d, Sha256>()),
                Some("http://www.w3.org/2009/xmlenc11#mgf1sha384") => Ok(Oaep::new_with_mgf_hash::<$d, Sha384>()),
                Some("http://www.w3.org/2009/xmlenc11#mgf1sha512") => Ok(Oaep::new_with_mgf_hash::<$d, Sha512>()),
                Some(_) => Err(err("unsupported MGF")),
            }
        };
    }
    match digest {
        None | Some("http://www.w3.org/2000/09/xmldsig#sha1") => with_mgf!(Sha1),
        Some("http://www.w3.org/2001/04/xmldsig-more#sha224") => with_mgf!(Sha224),
        Some("http://www.w3.org/2001/04/xmlenc#sha256") => with_mgf!(Sha256),
        Some("http://www.w3.org/2001/04/xmldsig-more#sha384") => with_mgf!(Sha384),
        Some("http://www.w3.org/2001/04/xmlenc#sha512") => with_mgf!(Sha512),
        Some(_) => Err(err("unsupported OAEP digest")),
    }
}

/// The `EncryptedKey` for an `EncryptedData`: in its `KeyInfo`, or the one
/// a `RetrievalMethod` points at.
fn encrypted_key<'a, 'i>(ed: Node<'a, 'i>, ids: &IdMap<'a, 'i>) -> Result<Node<'a, 'i>, DecryptError> {
    let ki = child(ed, ns::DSIG, "KeyInfo").ok_or_else(|| err("no KeyInfo"))?;
    if let Some(ek) = child(ki, ns::XENC, "EncryptedKey") {
        return Ok(ek);
    }
    if let Some(rm) = child(ki, ns::DSIG, "RetrievalMethod") {
        let id = rm
            .attribute("URI")
            .and_then(|u| u.strip_prefix('#'))
            .ok_or_else(|| err("RetrievalMethod must name a same-document EncryptedKey"))?;
        let ek = ids.get(id).ok_or_else(|| err("RetrievalMethod target not found"))?;
        if is(ek, ns::XENC, "EncryptedKey") {
            return Ok(ek);
        }
    }
    Err(err("no EncryptedKey"))
}

/// Decrypt an `EncryptedData` to its plaintext (the XML it replaces).
pub fn decrypt<'a, 'i>(ed: Node<'a, 'i>, ids: &IdMap<'a, 'i>, key: &RsaPrivateKey) -> Result<Vec<u8>, DecryptError> {
    if !is(ed, ns::XENC, "EncryptedData") {
        return Err(err("not an EncryptedData"));
    }
    let alg = child(ed, ns::XENC, "EncryptionMethod")
        .and_then(|m| m.attribute("Algorithm"))
        .ok_or_else(|| err("no EncryptionMethod"))?;
    let ek = encrypted_key(ed, ids)?;
    let cek = decrypt_key(ek, key)?;
    let ct = cipher_value(ed)?;
    let plain = match alg {
        "http://www.w3.org/2001/04/xmlenc#aes128-cbc" => cbc::<aes::Aes128>(&cek, &ct, 16)?,
        "http://www.w3.org/2001/04/xmlenc#aes192-cbc" => cbc::<aes::Aes192>(&cek, &ct, 24)?,
        "http://www.w3.org/2001/04/xmlenc#aes256-cbc" => cbc::<aes::Aes256>(&cek, &ct, 32)?,
        "http://www.w3.org/2009/xmlenc11#aes128-gcm" => gcm::<aes_gcm::Aes128Gcm>(&cek, &ct, 16)?,
        "http://www.w3.org/2009/xmlenc11#aes256-gcm" => gcm::<aes_gcm::Aes256Gcm>(&cek, &ct, 32)?,
        _ => return Err(err("unsupported data encryption")),
    };
    Ok(plain)
}

fn cbc<C>(key: &[u8], ct: &[u8], key_len: usize) -> Result<Vec<u8>, DecryptError>
where
    C: aes::cipher::BlockCipher + aes::cipher::BlockDecrypt + aes::cipher::KeyInit,
    cbc::Decryptor<C>: KeyIvInit,
{
    if key.len() != key_len || ct.len() < 32 || ct.len() % 16 != 0 {
        return Err(err("bad key or ciphertext length"));
    }
    let (iv, body) = ct.split_at(16);
    let dec = cbc::Decryptor::<C>::new_from_slices(key, iv).map_err(|_| err("bad key"))?;
    let mut buf = body.to_vec();
    let plain = dec.decrypt_padded_mut::<NoPadding>(&mut buf).map_err(|_| err("decryption failed"))?;
    // XML-Enc padding: the last byte is the pad length (1..=16), the rest arbitrary
    let pad = usize::from(*plain.last().ok_or_else(|| err("empty plaintext"))?);
    if pad == 0 || pad > 16 || pad > plain.len() {
        return Err(err("bad padding"));
    }
    let n = plain.len() - pad;
    Ok(plain[..n].to_vec())
}

fn gcm<G>(key: &[u8], ct: &[u8], key_len: usize) -> Result<Vec<u8>, DecryptError>
where
    G: Aead + KeyInit,
{
    if key.len() != key_len || ct.len() < 12 + 16 {
        return Err(err("bad key or ciphertext length"));
    }
    let (iv, body) = ct.split_at(12);
    let cipher = G::new_from_slice(key).map_err(|_| err("bad key"))?;
    cipher
        .decrypt(aes_gcm::Nonce::from_slice(iv), body)
        .map_err(|_| err("decryption failed"))
}
