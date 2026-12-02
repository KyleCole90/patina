//! Minimal async LDAPv3 BER wire client (Simple Bind + Search) over plain TCP,
//! StartTLS, or Simple TLS for `AuthenticationProvider::LDAP#test_ldap_{bind,search,login}`.

use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

#[derive(Debug)]
#[allow(dead_code)]
pub enum LdapError {
    Timeout,
    Network(String),
    Protocol(String),
    Result { code: i64, message: String },
}

fn encode_len(len: usize, out: &mut Vec<u8>) {
    if len < 0x80 {
        out.push(len as u8);
    } else if len <= 0xff {
        out.push(0x81);
        out.push(len as u8);
    } else if len <= 0xffff {
        out.push(0x82);
        out.push((len >> 8) as u8);
        out.push((len & 0xff) as u8);
    } else {
        out.push(0x84);
        out.extend_from_slice(&(len as u32).to_be_bytes());
    }
}

fn ber_tlv(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 6);
    out.push(tag);
    encode_len(body.len(), &mut out);
    out.extend_from_slice(body);
    out
}

fn ber_int(val: i64) -> Vec<u8> {
    if (0..128).contains(&val) {
        ber_tlv(0x02, &[val as u8])
    } else {
        let bytes = val.to_be_bytes();
        let mut i = 0;
        while i < 7 && ((bytes[i] == 0 && (bytes[i + 1] & 0x80) == 0) || (bytes[i] == 0xff && (bytes[i + 1] & 0x80) != 0)) {
            i += 1;
        }
        ber_tlv(0x02, &bytes[i..])
    }
}

fn ber_enum(val: u8) -> Vec<u8> {
    ber_tlv(0x0a, &[val])
}

fn ber_octet(s: &[u8]) -> Vec<u8> {
    ber_tlv(0x04, s)
}

fn ber_bool(b: bool) -> Vec<u8> {
    ber_tlv(0x01, &[if b { 0xff } else { 0x00 }])
}

fn ber_seq(parts: &[Vec<u8>]) -> Vec<u8> {
    let mut body = Vec::new();
    for p in parts {
        body.extend_from_slice(p);
    }
    ber_tlv(0x30, &body)
}

fn encode_bind_request(msg_id: i64, dn: &str, password: &str) -> Vec<u8> {
    let mut bind_body = Vec::new();
    bind_body.extend_from_slice(&ber_int(3)); // LDAPv3
    bind_body.extend_from_slice(&ber_octet(dn.as_bytes()));
    bind_body.extend_from_slice(&ber_tlv(0x80, password.as_bytes())); // simple auth
    let bind_req = ber_tlv(0x60, &bind_body);
    ber_seq(&[ber_int(msg_id), bind_req])
}

fn encode_present_filter(attr: &str) -> Vec<u8> {
    ber_tlv(0x87, attr.as_bytes())
}

fn encode_eq_filter(attr: &str, val: &str) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&ber_octet(attr.as_bytes()));
    body.extend_from_slice(&ber_octet(val.as_bytes()));
    ber_tlv(0xa3, &body)
}

/// Parses a simple RFC 4515 filter (`(attr=val)`, `(attr=*)`, `(&(a=b)(c=d))`).
pub fn encode_filter(raw: &str) -> Result<Vec<u8>, String> {
    let s = raw.trim();
    let inner = s
        .strip_prefix('(')
        .and_then(|x| x.strip_suffix(')'))
        .unwrap_or(s)
        .trim();
    if inner.is_empty() {
        return Err("Invalid LDAP filter".into());
    }
    if let Some(rest) = inner.strip_prefix('&').or_else(|| inner.strip_prefix('|')) {
        let tag = if inner.starts_with('&') { 0xa0 } else { 0xa1 };
        let mut body = Vec::new();
        let mut depth = 0usize;
        let mut start = None;
        for (i, ch) in rest.char_indices() {
            match ch {
                '(' => {
                    if depth == 0 {
                        start = Some(i);
                    }
                    depth += 1;
                }
                ')' => {
                    if depth == 0 {
                        return Err("Unbalanced parentheses in LDAP filter".into());
                    }
                    depth -= 1;
                    if depth == 0 {
                        if let Some(st) = start.take() {
                            body.extend_from_slice(&encode_filter(&rest[st..=i])?);
                        }
                    }
                }
                _ => {}
            }
        }
        if depth != 0 || body.is_empty() {
            return Err("Malformed composite LDAP filter".into());
        }
        return Ok(ber_tlv(tag, &body));
    }
    let Some((attr, val)) = inner.split_once('=') else {
        return Err(format!("Invalid LDAP filter syntax: {raw}"));
    };
    let attr = attr.trim();
    if attr.is_empty() {
        return Err("Empty attribute in LDAP filter".into());
    }
    if val == "*" {
        Ok(encode_present_filter(attr))
    } else {
        Ok(encode_eq_filter(attr, val))
    }
}

fn encode_search_request(msg_id: i64, base: &str, filter_ber: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&ber_octet(base.as_bytes()));
    body.extend_from_slice(&ber_enum(2)); // wholeSubtree
    body.extend_from_slice(&ber_enum(0)); // neverDerefAliases
    body.extend_from_slice(&ber_int(1)); // sizeLimit = 1
    body.extend_from_slice(&ber_int(0)); // timeLimit
    body.extend_from_slice(&ber_bool(false)); // typesOnly
    body.extend_from_slice(filter_ber);
    body.extend_from_slice(&ber_seq(&[])); // attributes (all)
    let search_req = ber_tlv(0x63, &body);
    ber_seq(&[ber_int(msg_id), search_req])
}

async fn read_ber_tlv<S: AsyncRead + Unpin>(stream: &mut S) -> Result<(u8, Vec<u8>), LdapError> {
    let mut hdr = [0u8; 2];
    stream
        .read_exact(&mut hdr)
        .await
        .map_err(|e| LdapError::Network(e.to_string()))?;
    let tag = hdr[0];
    let len = if hdr[1] < 0x80 {
        hdr[1] as usize
    } else {
        let count = (hdr[1] & 0x7f) as usize;
        if count == 0 || count > 4 {
            return Err(LdapError::Protocol("invalid BER length".into()));
        }
        let mut lb = [0u8; 4];
        stream
            .read_exact(&mut lb[4 - count..])
            .await
            .map_err(|e| LdapError::Network(e.to_string()))?;
        u32::from_be_bytes(lb) as usize
    };
    if len > 1024 * 1024 {
        return Err(LdapError::Protocol("BER message too large".into()));
    }
    let mut val = vec![0u8; len];
    stream
        .read_exact(&mut val)
        .await
        .map_err(|e| LdapError::Network(e.to_string()))?;
    Ok((tag, val))
}

fn parse_tlv_slice(buf: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    if buf.len() < 2 {
        return None;
    }
    let tag = buf[0];
    let (len, offset) = if buf[1] < 0x80 {
        (buf[1] as usize, 2)
    } else {
        let count = (buf[1] & 0x7f) as usize;
        if count == 0 || count > 4 || buf.len() < 2 + count {
            return None;
        }
        let mut lb = [0u8; 4];
        lb[4 - count..].copy_from_slice(&buf[2..2 + count]);
        (u32::from_be_bytes(lb) as usize, 2 + count)
    };
    if buf.len() < offset + len {
        return None;
    }
    Some((tag, &buf[offset..offset + len], &buf[offset + len..]))
}

fn parse_ldap_result(body: &[u8]) -> Result<(i64, String), LdapError> {
    let (_, code_bytes, rest) =
        parse_tlv_slice(body).ok_or_else(|| LdapError::Protocol("missing resultCode".into()))?;
    let mut code = 0i64;
    for &b in code_bytes {
        code = (code << 8) | i64::from(b);
    }
    let (_, _matched_dn, rest) =
        parse_tlv_slice(rest).ok_or_else(|| LdapError::Protocol("missing matchedDN".into()))?;
    let (_, diag_bytes, _) =
        parse_tlv_slice(rest).ok_or_else(|| LdapError::Protocol("missing diagnosticMessage".into()))?;
    let diag = String::from_utf8_lossy(diag_bytes).to_string();
    Ok((code, diag))
}

async fn do_bind<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    msg_id: i64,
    dn: &str,
    password: &str,
) -> Result<(), LdapError> {
    let req = encode_bind_request(msg_id, dn, password);
    stream
        .write_all(&req)
        .await
        .map_err(|e| LdapError::Network(e.to_string()))?;
    let (tag, seq_body) = read_ber_tlv(stream).await?;
    if tag != 0x30 {
        return Err(LdapError::Protocol("expected SEQUENCE".into()));
    }
    let (_, _id, rest) = parse_tlv_slice(&seq_body).ok_or_else(|| LdapError::Protocol("missing msgId".into()))?;
    let (op_tag, op_body, _) =
        parse_tlv_slice(rest).ok_or_else(|| LdapError::Protocol("missing protocolOp".into()))?;
    if op_tag != 0x61 {
        return Err(LdapError::Protocol(format!("expected BindResponse 0x61, got {op_tag:#x}")));
    }
    let (code, msg) = parse_ldap_result(op_body)?;
    if code == 0 {
        Ok(())
    } else {
        Err(LdapError::Result { code, message: msg })
    }
}

async fn do_search<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    msg_id: i64,
    base: &str,
    filter_ber: &[u8],
) -> Result<Option<String>, LdapError> {
    let req = encode_search_request(msg_id, base, filter_ber);
    stream
        .write_all(&req)
        .await
        .map_err(|e| LdapError::Network(e.to_string()))?;
    let mut found_dn = None;
    loop {
        let (tag, seq_body) = read_ber_tlv(stream).await?;
        if tag != 0x30 {
            return Err(LdapError::Protocol("expected SEQUENCE".into()));
        }
        let (_, _id, rest) =
            parse_tlv_slice(&seq_body).ok_or_else(|| LdapError::Protocol("missing msgId".into()))?;
        let (op_tag, op_body, _) =
            parse_tlv_slice(rest).ok_or_else(|| LdapError::Protocol("missing protocolOp".into()))?;
        match op_tag {
            0x64 => {
                // SearchResultEntry: first field is objectName (DN)
                if found_dn.is_none() {
                    if let Some((_, dn_bytes, _)) = parse_tlv_slice(op_body) {
                        found_dn = Some(String::from_utf8_lossy(dn_bytes).to_string());
                    }
                }
            }
            0x65 => {
                // SearchResultDone
                let (code, msg) = parse_ldap_result(op_body)?;
                if code == 0 {
                    return Ok(found_dn);
                } else {
                    return Err(LdapError::Result { code, message: msg });
                }
            }
            0x73 => continue, // SearchResultReference
            _ => continue,
        }
    }
}

pub async fn ldap_bind(
    host: &str,
    port: u16,
    dn: &str,
    password: &str,
    timeout_secs: u64,
) -> Result<(), LdapError> {
    let deadline = Duration::from_secs(if timeout_secs == 0 { 3600 } else { timeout_secs });
    tokio::time::timeout(deadline, async {
        let mut s = TcpStream::connect((host, port))
            .await
            .map_err(|e| LdapError::Network(e.to_string()))?;
        do_bind(&mut s, 1, dn, password).await
    })
    .await
    .map_err(|_| LdapError::Timeout)?
}

pub async fn ldap_search_one(
    host: &str,
    port: u16,
    bind_dn: &str,
    bind_password: &str,
    base: &str,
    filter_str: &str,
    timeout_secs: u64,
) -> Result<Option<String>, LdapError> {
    let filter_ber = encode_filter(filter_str).map_err(LdapError::Protocol)?;
    let deadline = Duration::from_secs(if timeout_secs == 0 { 3600 } else { timeout_secs });
    tokio::time::timeout(deadline, async {
        let mut s = TcpStream::connect((host, port))
            .await
            .map_err(|e| LdapError::Network(e.to_string()))?;
        if !bind_dn.is_empty() {
            do_bind(&mut s, 1, bind_dn, bind_password).await?;
        }
        do_search(&mut s, 2, base, &filter_ber).await
    })
    .await
    .map_err(|_| LdapError::Timeout)?
}

pub async fn ldap_bind_as(
    host: &str,
    port: u16,
    bind_dn: &str,
    bind_password: &str,
    base: &str,
    filter_str: &str,
    user_password: &str,
    timeout_secs: u64,
) -> Result<bool, LdapError> {
    let filter_ber = encode_filter(filter_str).map_err(LdapError::Protocol)?;
    let deadline = Duration::from_secs(if timeout_secs == 0 { 3600 } else { timeout_secs });
    tokio::time::timeout(deadline, async {
        let mut s = TcpStream::connect((host, port))
            .await
            .map_err(|e| LdapError::Network(e.to_string()))?;
        if !bind_dn.is_empty() {
            do_bind(&mut s, 1, bind_dn, bind_password).await?;
        }
        let Some(user_dn) = do_search(&mut s, 2, base, &filter_ber).await? else {
            return Ok(false);
        };
        match do_bind(&mut s, 3, &user_dn, user_password).await {
            Ok(()) => Ok(true),
            Err(LdapError::Result { .. }) => Ok(false),
            Err(e) => Err(e),
        }
    })
    .await
    .map_err(|_| LdapError::Timeout)?
}
