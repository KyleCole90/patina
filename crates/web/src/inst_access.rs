//! `InstAccessSupport` (`config/initializers/inst_access_support.rb`),
//! `InstAccess::Token` (gem `inst_access`), and
//! `AuthenticationMethods::InstAccessToken` (`lib/authentication_methods/inst_access_token.rb`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use base64::Engine;
use canvas_core::id::IDS_PER_SHARD;
use canvas_db::PgPool;
use canvas_db::accounts::{self, Account};
use canvas_db::developer_keys::{self, DeveloperKey};
use canvas_db::pseudonyms;
use canvas_db::users;
use canvas_flags::{Env as FlagEnv, Target};
use hmac::{Hmac, Mac};
use rsa::pkcs1::{DecodeRsaPrivateKey, DecodeRsaPublicKey};
use rsa::pkcs8::{DecodePrivateKey, DecodePublicKey};
use rsa::{BigUint, Pkcs1v15Sign, RsaPrivateKey, RsaPublicKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256, Sha384, Sha512};
use yaml_rust2::{Yaml, YamlLoader};

use crate::App;
use crate::auth::{Login, Real, Source};
use crate::ctx::{Clock, CtxError};
use crate::dynamic_settings;

const DEFAULT_ISSUER: &str = "instructure:inst_access";

#[derive(Clone, Debug)]
enum ServiceKey {
    Oct(Vec<u8>),
    Rsa(RsaPublicKey),
}

#[derive(Clone, Debug)]
struct InstAccessConfig {
    signing_key: RsaPublicKey,
    signing_private_key: Option<RsaPrivateKey>,
    encryption_key: Option<RsaPublicKey>,
    issuers: Vec<String>,
    service_jwks: HashMap<String, ServiceKey>,
}

/// Parameters for `InstAccess::Token.for_user` (`InstAccessTokensController#create`).
pub struct MintParams<'a> {
    pub user_uuid: &'a str,
    pub account_uuid: &'a str,
    pub canvas_domain: &'a str,
    pub real_user_uuid: Option<&'a str>,
    pub real_user_shard_id: Option<i64>,
    pub user_global_id: i64,
    pub real_user_global_id: Option<i64>,
    pub region: Option<&'a str>,
    pub now: i64,
    pub unencrypted: bool,
}

/// Errors raised by `InstAccess::Token.for_user` / `#to_token_string`.
#[derive(Debug)]
pub enum MintError {
    Config(&'static str),
    Argument(&'static str),
}

/// Verified InstAccess token claims (`InstAccess::Token`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstAccessToken {
    pub user_uuid: Option<String>,
    pub account_uuid: Option<String>,
    pub masquerading_user_uuid: Option<String>,
    pub masquerading_user_shard_id: Option<i64>,
    pub client_id: Option<String>,
    pub instructure_service: bool,
    pub jti: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ParseOutcome {
    /// Not an InstAccess token (or InstAccess is not configured); fall through
    /// to standard OAuth `AccessToken` lookup.
    NotInstAccess,
    /// Recognized as an InstAccess token, but signature or expiration failed
    /// (`AccessTokenError` -> 401 `Invalid access token.`).
    Invalid,
    Valid(InstAccessToken),
}

static CONFIG: OnceLock<Mutex<Option<Option<Arc<InstAccessConfig>>>>> = OnceLock::new();

fn config_slot() -> &'static Mutex<Option<Option<Arc<InstAccessConfig>>>> {
    CONFIG.get_or_init(|| Mutex::new(None))
}

/// Clears the cached InstAccess configuration (`Canvas::Reloader.on_reload`).
pub fn reset_cache() {
    if let Ok(mut g) = config_slot().lock() {
        *g = None;
    }
}

async fn load_config(pool: Option<&PgPool>, test_mode: bool) -> Option<Arc<InstAccessConfig>> {
    if let Ok(g) = config_slot().lock()
        && let Some(cached) = &*g
    {
        return cached.clone();
    }
    let built = build_config(pool, test_mode).await.map(Arc::new);
    if let Ok(mut g) = config_slot().lock() {
        *g = Some(built.clone());
    }
    built
}

fn canvas_root() -> PathBuf {
    PathBuf::from(std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into()))
}

fn load_yaml_file(path: &std::path::Path) -> Option<Yaml> {
    let text = std::fs::read_to_string(path).ok()?;
    YamlLoader::load_from_str(&text).ok()?.into_iter().next()
}

/// Loads `Rails.application.credentials.inst_access_signature`:
/// `config/credentials.<env>.yml` (in test) merged with `Canvas::Vault.read("<kv_mount>/data/secrets")[:data]`.
fn load_credentials_section(test_mode: bool) -> Option<Yaml> {
    credentials_section("inst_access_signature", test_mode)
}

/// `Canvas::Vault.addr` names a real Vault server for this environment.
pub(crate) fn vault_over_http(root: &std::path::Path, test_mode: bool) -> bool {
    let env = crate::dynamic_settings::rails_env(test_mode);
    let cfg = std::fs::read_to_string(root.join("config/vault.yml"))
        .ok()
        .and_then(|t| yaml_rust2::YamlLoader::load_from_str(&t).ok())
        .and_then(|d| d.into_iter().next())
        .map(|d| d[env.as_str()].clone())
        .filter(|c| !c.is_badvalue() && !c.is_null());
    let addr = cfg
        .as_ref()
        .and_then(|c| c["addr_path"].as_str().map(|_| "path".to_string()).or_else(|| c["addr"].as_str().map(str::to_string)))
        .or_else(|| std::env::var("VAULT_ADDR").ok().filter(|s| !s.is_empty()));
    addr.is_some_and(|a| a != "file")
}

/// `Rails.application.credentials.<key>` from the sources this port reads:
/// `config/credentials.<env>.yml` (in test) and a file-backed Vault.
pub(crate) fn credentials_section(key: &str, test_mode: bool) -> Option<Yaml> {
    let root = canvas_root();
    let env = dynamic_settings::rails_env(test_mode);
    let mut conf: Option<Yaml> = None;

    if env == "test"
        && let Some(doc) = load_yaml_file(&root.join(format!("config/credentials.{env}.yml")))
    {
        let sec = &doc[key];
        if !sec.is_badvalue() && !sec.is_null() {
            conf = Some(sec.clone());
        }
    }

    // Check file-backed Vault (`config/vault.yml` absent or addr nil/"file" -> `config/vault_contents.yml`).
    let vault_cfg = load_yaml_file(&root.join("config/vault.yml")).and_then(|d| {
        let s = d[env.as_str()].clone();
        (!s.is_badvalue() && !s.is_null()).then_some(s)
    });
    let kv_mount = vault_cfg
        .as_ref()
        .and_then(|c| c["kv_mount"].as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("app-canvas");
    let addr = vault_cfg
        .as_ref()
        .and_then(|c| {
            c["addr_path"]
                .as_str()
                .and_then(|p| std::fs::read_to_string(p).ok().map(|s| s.trim().to_string()))
                .or_else(|| c["addr"].as_str().map(str::to_string))
        })
        .or_else(|| std::env::var("VAULT_ADDR").ok().filter(|s| !s.is_empty()));

    if addr.is_none() || addr.as_deref() == Some("file") {
        let key_path = format!("{kv_mount}/data/secrets");
        if let Some(vc) = load_yaml_file(&root.join("config/vault_contents.yml")) {
            let env_sec = &vc[env.as_str()];
            let vault_sec = &env_sec[key_path.as_str()]["data"][key];
            if !vault_sec.is_badvalue() && !vault_sec.is_null() {
                conf = Some(vault_sec.clone());
            }
        }
    }

    conf
}

async fn build_config(pool: Option<&PgPool>, test_mode: bool) -> Option<InstAccessConfig> {
    let conf = load_credentials_section(test_mode)?;
    let raw_key_b64 = conf["private_key"].as_str()?;
    let decoded_pem = decode_base64_relaxed(raw_key_b64)?;
    let pem_str = std::str::from_utf8(&decoded_pem).ok()?;
    let signing_private_key = parse_rsa_private_from_pem(pem_str);
    let signing_key = signing_private_key
        .as_ref()
        .map(RsaPrivateKey::to_public_key)
        .or_else(|| parse_rsa_public_from_pem(pem_str))?;
    let encryption_key = conf["encryption_public_key"]
        .as_str()
        .and_then(decode_base64_relaxed)
        .and_then(|b| std::str::from_utf8(&b).ok().map(str::to_string))
        .and_then(|s| parse_rsa_public_from_pem(&s));

    let mut merged_keys: Vec<(String, Yaml)> = Vec::new();
    if let Some(dyn_yml) = dynamic_settings::find(None)
        .tree("private")
        .get_failsafe(pool, test_mode, "inst_access_service_keys.yml")
        .await
        && let Some(doc) = YamlLoader::load_from_str(&dyn_yml).ok().and_then(|d| d.into_iter().next())
        && let Some(map) = doc.as_hash()
    {
        for (k, v) in map {
            if let Some(ks) = k.as_str() {
                merged_keys.push((ks.to_string(), v.clone()));
            }
        }
    }
    if let Some(map) = conf["service_keys"].as_hash() {
        for (k, v) in map {
            if let Some(ks) = k.as_str() {
                if let Some(pos) = merged_keys.iter().position(|(existing, _)| existing == ks) {
                    merged_keys[pos].1 = v.clone();
                } else {
                    merged_keys.push((ks.to_string(), v.clone()));
                }
            }
        }
    }

    let mut issuers = Vec::new();
    let mut service_jwks = HashMap::new();
    for (kid, entry) in merged_keys {
        if let Some(iss) = entry["issuer"].as_str() {
            issuers.push(iss.to_string());
        }
        match entry["key_type"].as_str() {
            Some("oct") => {
                if let Some(secret) = entry["secret"].as_str() {
                    service_jwks.insert(kid, ServiceKey::Oct(secret.as_bytes().to_vec()));
                }
            }
            Some("RSA") => {
                if let (Some(n_b64), Some(e_b64)) = (entry["n"].as_str(), entry["e"].as_str())
                    && let (Some(n_bytes), Some(e_bytes)) = (decode_b64url(n_b64), decode_b64url(e_b64))
                    && let Ok(pub_key) = RsaPublicKey::new(
                        BigUint::from_bytes_be(&n_bytes),
                        BigUint::from_bytes_be(&e_bytes),
                    )
                {
                    service_jwks.insert(kid, ServiceKey::Rsa(pub_key));
                }
            }
            other => {
                tracing::warn!("InstAccess key {kid} has unsupported key_type {other:?}");
            }
        }
    }

    Some(InstAccessConfig {
        signing_key,
        signing_private_key,
        encryption_key,
        issuers,
        service_jwks,
    })
}

fn parse_rsa_private_from_pem(pem: &str) -> Option<RsaPrivateKey> {
    let mut b64 = String::new();
    let mut in_body = false;
    let mut header_kind = "";
    for line in pem.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("-----BEGIN ") {
            in_body = true;
            header_kind = rest.trim_end_matches('-').trim();
        } else if t.starts_with("-----END ") {
            break;
        } else if in_body {
            b64.push_str(t);
        }
    }
    let der = base64::engine::general_purpose::STANDARD.decode(&b64).ok()?;
    match header_kind {
        "RSA PRIVATE KEY" => RsaPrivateKey::from_pkcs1_der(&der).ok(),
        "PRIVATE KEY" => RsaPrivateKey::from_pkcs8_der(&der).ok(),
        _ => RsaPrivateKey::from_pkcs1_der(&der)
            .or_else(|_| RsaPrivateKey::from_pkcs8_der(&der))
            .ok(),
    }
}

/// `InstAccess::Token.for_user(...).to_token_string` (or `to_unencrypted_token_string`).
pub(crate) async fn mint_token(
    pool: Option<&PgPool>,
    test_mode: bool,
    p: &MintParams<'_>,
) -> Result<String, MintError> {
    if p.user_uuid.trim().is_empty() || p.account_uuid.trim().is_empty() {
        return Err(MintError::Argument("Must provide user uuid and account uuid"));
    }
    let Some(cfg) = load_config(pool, test_mode).await else {
        return Err(MintError::Config("InstAccess is not configured!"));
    };
    let Some(priv_key) = cfg.signing_private_key.as_ref() else {
        return Err(MintError::Config("Private signing key needed to produce tokens"));
    };
    let mut payload = serde_json::Map::new();
    payload.insert("iss".into(), json!(DEFAULT_ISSUER));
    payload.insert("jti".into(), json!(crate::page::services_jwt::random_uuid_v4()));
    payload.insert("iat".into(), json!(p.now));
    payload.insert("exp".into(), json!(p.now + 3600));
    payload.insert("sub".into(), json!(p.user_uuid));
    payload.insert("acct".into(), json!(p.account_uuid));
    payload.insert("canvas_domain".into(), json!(p.canvas_domain));
    if let Some(masq) = p.real_user_uuid {
        payload.insert("masq_sub".into(), json!(masq));
    }
    if let Some(shard) = p.real_user_shard_id {
        payload.insert("masq_shard".into(), json!(shard));
    }
    payload.insert("debug_user_global_id".into(), json!(p.user_global_id.to_string()));
    if let Some(rgid) = p.real_user_global_id {
        payload.insert("debug_masq_global_id".into(), json!(rgid.to_string()));
    }
    if let Some(region) = p.region {
        payload.insert("region".into(), json!(region));
    }
    let jws = sign_rs256_jws(&Value::Object(payload), priv_key, None)
        .map_err(|_| MintError::Config("Private signing key needed to produce tokens"))?;
    if p.unencrypted {
        return Ok(jws);
    }
    let Some(enc_key) = cfg.encryption_key.as_ref() else {
        return Err(MintError::Config("Encryption key is not configured"));
    };
    encrypt_rsa_oaep_a128cbc_hs256(enc_key, jws.as_bytes())
        .map_err(|_| MintError::Config("Encryption key is not configured"))
}

struct OsRng;

impl rsa::rand_core::RngCore for OsRng {
    fn next_u32(&mut self) -> u32 {
        let mut b = [0u8; 4];
        self.fill_bytes(&mut b);
        u32::from_le_bytes(b)
    }
    fn next_u64(&mut self) -> u64 {
        let mut b = [0u8; 8];
        self.fill_bytes(&mut b);
        u64::from_le_bytes(b)
    }
    fn fill_bytes(&mut self, dest: &mut [u8]) {
        getrandom::fill(dest).expect("OS randomness");
    }
    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), rsa::rand_core::Error> {
        self.fill_bytes(dest);
        Ok(())
    }
}

impl rsa::rand_core::CryptoRng for OsRng {}

pub(crate) fn sign_rs256_jws(
    payload: &Value,
    priv_key: &RsaPrivateKey,
    kid: Option<&str>,
) -> Result<String, rsa::Error> {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let hdr = match kid {
        Some(k) => json!({ "typ": "JWT", "alg": "RS256", "kid": k }),
        None => json!({ "typ": "JWT", "alg": "RS256" }),
    };
    let head = URL_SAFE_NO_PAD.encode(hdr.to_string().as_bytes());
    let body = URL_SAFE_NO_PAD.encode(payload.to_string().as_bytes());
    let signing_input = format!("{head}.{body}");
    let digest = Sha256::digest(signing_input.as_bytes());
    let sig = priv_key.sign(Pkcs1v15Sign::new::<Sha256>(), &digest)?;
    Ok(format!("{signing_input}.{}", URL_SAFE_NO_PAD.encode(sig)))
}

fn encrypt_rsa_oaep_a128cbc_hs256(enc_key: &RsaPublicKey, plaintext: &[u8]) -> Result<String, rsa::Error> {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let protected = URL_SAFE_NO_PAD.encode(br#"{"alg":"RSA-OAEP","enc":"A128CBC-HS256"}"#);
    let mut cek = [0u8; 32];
    let mut iv = [0u8; 16];
    getrandom::fill(&mut cek).expect("OS randomness");
    getrandom::fill(&mut iv).expect("OS randomness");
    let encrypted_key = enc_key.encrypt(&mut OsRng, rsa::Oaep::new::<canvas_core::security::Sha1>(), &cek)?;
    let enc_key_16: [u8; 16] = cek[16..32].try_into().expect("16 bytes");
    let mac_key_16: [u8; 16] = cek[0..16].try_into().expect("16 bytes");
    let ciphertext = canvas_core::security::aes128_cbc_pkcs7_encrypt(&enc_key_16, &iv, plaintext);
    let al = ((protected.len() as u64) * 8).to_be_bytes();
    let mut mac = Hmac::<Sha256>::new_from_slice(&mac_key_16).expect("any key length");
    mac.update(protected.as_bytes());
    mac.update(&iv);
    mac.update(&ciphertext);
    mac.update(&al);
    let tag_full = mac.finalize().into_bytes();
    let tag = &tag_full[..16];
    Ok(format!(
        "{protected}.{}.{}.{}.{}",
        URL_SAFE_NO_PAD.encode(encrypted_key),
        URL_SAFE_NO_PAD.encode(iv),
        URL_SAFE_NO_PAD.encode(ciphertext),
        URL_SAFE_NO_PAD.encode(tag),
    ))
}

fn decode_base64_relaxed(s: &str) -> Option<Vec<u8>> {
    let cleaned: String = s.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    // Ruby's Base64.decode64 ignores missing trailing '=' padding.
    let pad = (4 - (cleaned.len() % 4)) % 4;
    let padded = format!("{cleaned}{}", "=".repeat(pad));
    base64::engine::general_purpose::STANDARD.decode(padded).ok()
}

fn decode_b64url(s: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(s.trim_end_matches('='))
        .ok()
}

fn parse_rsa_public_from_pem(pem: &str) -> Option<RsaPublicKey> {
    let mut b64 = String::new();
    let mut in_body = false;
    let mut header_kind = "";
    for line in pem.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("-----BEGIN ") {
            in_body = true;
            header_kind = rest.trim_end_matches('-').trim();
        } else if t.starts_with("-----END ") {
            break;
        } else if in_body {
            b64.push_str(t);
        }
    }
    let der = base64::engine::general_purpose::STANDARD.decode(&b64).ok()?;
    match header_kind {
        "RSA PRIVATE KEY" => RsaPrivateKey::from_pkcs1_der(&der).ok().map(|k| k.to_public_key()),
        "PRIVATE KEY" => RsaPrivateKey::from_pkcs8_der(&der).ok().map(|k| k.to_public_key()),
        "RSA PUBLIC KEY" => RsaPublicKey::from_pkcs1_der(&der).ok(),
        "PUBLIC KEY" => RsaPublicKey::from_public_key_der(&der).ok(),
        _ => RsaPrivateKey::from_pkcs1_der(&der)
            .map(|k| k.to_public_key())
            .or_else(|_| RsaPrivateKey::from_pkcs8_der(&der).map(|k| k.to_public_key()))
            .or_else(|_| RsaPublicKey::from_pkcs1_der(&der))
            .or_else(|_| RsaPublicKey::from_public_key_der(&der))
            .ok(),
    }
}

fn verify_hmac(alg: &str, secret: &[u8], signing_input: &[u8], sig: &[u8]) -> bool {
    match alg {
        "HS256" => {
            let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret) else { return false };
            mac.update(signing_input);
            mac.verify_slice(sig).is_ok()
        }
        "HS384" => {
            let Ok(mut mac) = Hmac::<Sha384>::new_from_slice(secret) else { return false };
            mac.update(signing_input);
            mac.verify_slice(sig).is_ok()
        }
        "HS512" => {
            let Ok(mut mac) = Hmac::<Sha512>::new_from_slice(secret) else { return false };
            mac.update(signing_input);
            mac.verify_slice(sig).is_ok()
        }
        _ => false,
    }
}

fn verify_rsa(alg: &str, key: &RsaPublicKey, signing_input: &[u8], sig: &[u8]) -> bool {
    match alg {
        "RS256" => {
            let digest = Sha256::digest(signing_input);
            key.verify(Pkcs1v15Sign::new::<Sha256>(), &digest, sig).is_ok()
        }
        "RS384" => {
            let digest = Sha384::digest(signing_input);
            key.verify(Pkcs1v15Sign::new::<Sha384>(), &digest, sig).is_ok()
        }
        "RS512" => {
            let digest = Sha512::digest(signing_input);
            key.verify(Pkcs1v15Sign::new::<Sha512>(), &digest, sig).is_ok()
        }
        _ => false,
    }
}

fn parse_with_config(cfg: Option<&InstAccessConfig>, raw: &str, now_unix: i64) -> ParseOutcome {
    let mut parts = raw.split('.');
    let (Some(h_b64), Some(p_b64), Some(s_b64), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return ParseOutcome::NotInstAccess;
    };
    let (Some(h_bytes), Some(p_bytes)) = (decode_b64url(h_b64), decode_b64url(p_b64)) else {
        return ParseOutcome::NotInstAccess;
    };
    let (Ok(header), Ok(payload)) = (
        serde_json::from_slice::<Value>(&h_bytes),
        serde_json::from_slice::<Value>(&p_bytes),
    ) else {
        return ParseOutcome::NotInstAccess;
    };
    let Some(iss) = payload.get("iss").and_then(Value::as_str) else {
        return ParseOutcome::NotInstAccess;
    };
    // `InstAccess::Token.token?` + `AuthenticationMethods::InstAccessToken.parse`
    // When unconfigured, Rails rescues ConfigError and returns false.
    let Some(cfg) = cfg else {
        return ParseOutcome::NotInstAccess;
    };
    if iss != DEFAULT_ISSUER && !cfg.issuers.iter().any(|i| i == iss) {
        return ParseOutcome::NotInstAccess;
    }

    let Some(sig) = decode_b64url(s_b64) else {
        return ParseOutcome::Invalid;
    };
    let Some(alg) = header.get("alg").and_then(Value::as_str) else {
        return ParseOutcome::Invalid;
    };
    let signing_input = &raw.as_bytes()[..h_b64.len() + 1 + p_b64.len()];

    let mut verified = false;
    if !cfg.service_jwks.is_empty()
        && let Some(kid) = header.get("kid").and_then(Value::as_str)
        && let Some(key) = cfg.service_jwks.get(kid)
    {
        verified = match key {
            ServiceKey::Oct(secret) => verify_hmac(alg, secret, signing_input, &sig),
            ServiceKey::Rsa(pub_key) => verify_rsa(alg, pub_key, signing_input, &sig),
        };
    }
    if !verified {
        verified = verify_rsa(alg, &cfg.signing_key, signing_input, &sig);
    }
    if !verified {
        return ParseOutcome::Invalid;
    }

    let Some(exp) = payload.get("exp").and_then(Value::as_i64) else {
        return ParseOutcome::Invalid;
    };
    if exp < now_unix {
        return ParseOutcome::Invalid;
    }

    let str_claim = |k: &str| payload.get(k).and_then(Value::as_str).map(str::to_string);
    let client_id = payload.get("client_id").and_then(|v| match v {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    });
    let masq_shard = payload.get("masq_shard").and_then(|v| match v {
        Value::Number(n) => n.as_i64(),
        Value::String(s) if s == "default" => Some(0),
        Value::String(s) => s.parse().ok(),
        _ => None,
    });

    ParseOutcome::Valid(InstAccessToken {
        user_uuid: str_claim("sub"),
        account_uuid: str_claim("acct"),
        masquerading_user_uuid: str_claim("masq_sub"),
        masquerading_user_shard_id: masq_shard,
        client_id,
        instructure_service: payload.get("instructure_service").and_then(Value::as_bool) == Some(true),
        jti: str_claim("jti"),
    })
}

/// `AuthenticationMethods::InstAccessToken.parse(token_string)`.
pub async fn parse(app: &App, token_string: &str, now_unix: i64) -> ParseOutcome {
    let cfg = load_config(Some(app.db.default_pool()), app.test_mode).await;
    parse_with_config(cfg.as_deref(), token_string, now_unix)
}

/// `AuthenticationMethods::InstAccessToken::Authentication#verified_token_for`:
/// returns `Some(token)` only when `token_string` is a valid, non-expired InstAccess token.
pub async fn verify_for_throttle(app: &App, token_string: &str, now_unix: i64) -> Option<InstAccessToken> {
    match parse(app, token_string, now_unix).await {
        ParseOutcome::Valid(tok) => Some(tok),
        _ => None,
    }
}

fn unauthorized() -> CtxError {
    CtxError::Unauthorized {
        body: json!({ "errors": [{ "message": "Invalid access token." }] }),
        www_authenticate: true,
    }
}

/// `AuthenticationMethods#load_pseudonym_from_inst_access_token`:
/// returns `Ok(None)` when `tok` is not an InstAccess token, `Ok(Some(login))`
/// when authenticated, or `Err(CtxError::Unauthorized)` on any validation error.
pub async fn load_login(
    app: &App,
    clock: &Clock,
    root: &Account,
    tok: &str,
) -> Result<Option<Login>, CtxError> {
    let token = match parse(app, tok, clock.now().timestamp()).await {
        ParseOutcome::NotInstAccess => return Ok(None),
        ParseOutcome::Invalid => return Err(unauthorized()),
        ParseOutcome::Valid(t) => t,
    };

    let pool = app.db.default_pool();
    let current_user = match token.user_uuid.as_deref().filter(|s| !s.is_empty()) {
        Some(uuid) => users::find_active_by_uuid(pool, uuid).await?,
        None => None,
    };
    let current_pseudonym = match &current_user {
        Some(u) => pseudonyms::sis_for(pool, u.id, root.id).await?,
        None => None,
    };
    let mut real = None;
    if current_user.is_some()
        && current_pseudonym.is_some()
        && let (Some(masq_uuid), Some(masq_shard)) =
            (token.masquerading_user_uuid.as_deref(), token.masquerading_user_shard_id)
    {
        let default_shard = canvas_db::default_shard_id(pool).await?;
        if masq_shard != 0 && masq_shard != default_shard {
            return Err(CtxError::Unsupported("inst_access cross-shard masquerade"));
        }
        let Some(real_user) = users::find_active_by_uuid(pool, masq_uuid).await? else {
            return Err(unauthorized());
        };
        let real_pseudonym = pseudonyms::sis_for(pool, real_user.id, root.id).await?;
        real = Some(Real {
            user: real_user,
            pseudonym: real_pseudonym,
        });
    }

    if !token_matches_tenant(app, pool, &token, root).await? {
        return Err(unauthorized());
    }
    if !usable_developer_key(app, pool, &token, root).await? {
        return Err(unauthorized());
    }

    let (Some(user), Some(pseudonym)) = (current_user, current_pseudonym) else {
        return Err(unauthorized());
    };

    Ok(Some(Login {
        user,
        pseudonym: Some(pseudonym),
        source: Source::InstAccess,
        real,
    }))
}

async fn account_flag_enabled(
    app: &App,
    pool: &PgPool,
    site_admin_id: Option<i64>,
    root_id: i64,
    target_account_id: i64,
    feature: &str,
) -> bool {
    let flag_env = FlagEnv {
        pool,
        registry: &app.flags,
        site_admin_id,
        domain_root_account_id: Some(root_id),
        local: app.test_mode,
    };
    let Ok(target) = Target::account(&flag_env, target_account_id).await else {
        return false;
    };
    flag_env.feature_enabled(&target, feature).await.unwrap_or(false)
}

async fn token_matches_tenant(
    app: &App,
    pool: &PgPool,
    token: &InstAccessToken,
    root: &Account,
) -> Result<bool, CtxError> {
    let Some(acct_uuid) = token.account_uuid.as_deref().filter(|s| !s.trim().is_empty()) else {
        return Ok(true);
    };
    let root_uuid = accounts::uuid(pool, root.id).await?;
    let matches = root_uuid.as_deref() == Some(acct_uuid);
    let Some(site_admin) = accounts::special(pool, "site_admin").await? else {
        return Ok(true);
    };
    let enforced = account_flag_enabled(
        app,
        pool,
        Some(site_admin.id),
        root.id,
        site_admin.id,
        "enforce_service_token_tenant_matching",
    )
    .await;
    if enforced { Ok(matches) } else { Ok(true) }
}

async fn usable_developer_key(
    app: &App,
    pool: &PgPool,
    token: &InstAccessToken,
    root: &Account,
) -> Result<bool, CtxError> {
    let Some(raw_cid) = token.client_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(true);
    };
    let Ok(parsed_id) = raw_cid.parse::<i64>() else {
        return Ok(false);
    };
    let local_id = if parsed_id >= IDS_PER_SHARD {
        let shard = canvas_db::default_shard_id(pool).await?;
        let base = shard * IDS_PER_SHARD;
        if parsed_id >= base && parsed_id < base + IDS_PER_SHARD {
            parsed_id - base
        } else {
            return Ok(false);
        }
    } else {
        parsed_id
    };

    let Some(dk) = developer_keys::find_for_inst_access(pool, local_id).await? else {
        return Ok(false);
    };
    if dk.workflow_state != "active" {
        return Ok(false);
    }
    if dk.test_cluster_only {
        let checks = canvas_db::settings::get(pool, "dev_key_test_cluster_checks_enabled")
            .await?
            .is_some_and(|v| !v.trim().is_empty());
        if checks {
            return Ok(false);
        }
    }

    let site_admin = accounts::special(pool, "site_admin").await?.map(|a| a.id);
    if dk.is_lti_key {
        let deact = account_flag_enabled(
            app,
            pool,
            site_admin,
            root.id,
            root.id,
            "lti_deactivate_registrations",
        )
        .await;
        if deact {
            let active = match dk.lti_registration_id {
                Some(rid) => canvas_db::lti13_launch::registration_state(pool, rid).await?.as_deref() == Some("active"),
                None => false,
            };
            return Ok(active);
        }
    }

    let key_ref = DeveloperKey {
        id: dk.id,
        account_id: dk.account_id,
        workflow_state: dk.workflow_state,
        auto_expire_tokens: false,
        require_scopes: false,
    };
    let binding = developer_keys::binding_state(pool, &key_ref, site_admin, &[root.id]).await?;
    Ok(binding.as_deref() == Some("on"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::traits::PublicKeyParts;

    fn make_jwt(header: &Value, payload: &Value, sign: impl FnOnce(&[u8]) -> Vec<u8>) -> String {
        let b64 = |v: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v);
        let h = b64(header.to_string().as_bytes());
        let p = b64(payload.to_string().as_bytes());
        let input = format!("{h}.{p}");
        let sig = b64(&sign(input.as_bytes()));
        format!("{input}.{sig}")
    }

    // Real 2048-bit test RSA key from config/vault_contents.yml.example
    const EXAMPLE_RSA_B64: &str = "LS0tLS1CRUdJTiBSU0EgUFJJVkFURSBLRVktLS0tLQpNSUlFb3dJQkFBS0NBUUVBeHFFZThtV0oyaW5wZmhhR0lLd2hmeGdZOEM0TVhlMDR6clVPTHlZWThpT0xRTUYxCm5JUk15K20xZ29KRVNlUElmS3g3NjFFeXNnWCszVkhBdGpwVnk4cU5zVi9vdzRSUG5FKzR0WUhNZWRWSis2eE0Kb3VXd0kvNTVsbDlHc2VaOVdseVRrZmNwS2ZxM1ZuWVNtVGlrR0QvdW0rdDdwZURhKyszdFJIbVU2aUNqVVFDNwplaVFqdXJoRzloUmI0NXA3UitXTjE5MFpnMForVVZFZXRNVlJmNC9ncHEwZ0xrNzNpdllrZlJ0akNuWXluRWZOClNnNEV6UW45NXhzcG5JckV5UmpTa2FoRUJMU0oyTDAwMkxBcWhsQUR3UVFuM25KRU9GNlRkNS9LVlhYZW5wbjEKVUp0S3Q0Wk9YVHBSTGtIejkreXJjRGxFM25uSmhUWlh5SUpnWHdJREFRQUJBb0lCQUVOOXh0S3RYc2hpK21RdQpDaGc2OU16SEp0NGhmM0ZBNUU4VVpVUHZDWVhwUHUxYmJ2ZW1XcVBrL3hoZjVBMUpXVHZIcmZtWTV3Vm5sU0NsCm9Ub3FHekg2V3VmOHcwMy8vTDhMdGFMeS9rUWRqWngzQUxsUEcyazNsQi9jc3R4TENhZjFFZTJFa3BlaGliOVcKc2w0ZXlWODJCZ0V6NUJsS2pJNFMyODZyRTBiMEE5ZVcyZVQvSlk4dFJ4STRvWitNNUtKaWh6YVpRZFgyWFBOZApNNnJnRkJLaWR5SG0yWXF5WWtjSGlySW5FY0dJL0J2eUxqNzFsbXBkNnBRVnVsSW55aWVYSFdGaENWVFRwQnB1Ci96eHA3RytOK1oxeUpuZzBOK3dpakFKS3BObEljK2k1a0lDdGNiZjVWSmU2U3ZnSlpIZ1I2bnJZK2FiZUQ5dFEKak5maXFzVUNnWUVBNU51eFJucTM1NTVXTFJUUFYvSTNsWG1WdE02b215Nlk5QmZtUGo3SG5nNXJFN2R4aHo1VwpSNys3YkpuVUxuOCtBQkVYTU5lSlNXV2EvWnpEbWszR3ZES29OZ0prY2VuVjB4VDJrN0E0b0hNQmZQTnRHQUcvCjFySXpaUGd3WjVaYmVKcEtQN014ZnFEdUF1REVOU3lsZXZVNEdoNnJMRXVMMWM0emFBWUFTVVVDZ1lFQTNpK28KeHAyakI3YS9tSDlnMldIbDU1Y2hBd0E0b2dBaU1udlhDQWVLTUdzKzd3b0I0Rmc1YTlwbi82cStRK2EvbGJvTQozS2EyWnZkTUZwWkZIWTQyRTU2WDN2WUFHMFI0QWttSmdqOEdzS1ViUm5MMU5ielBmUWl4L29oSGtVaUw2Z1N2CmJ6dTFlS0l3NUk0MzVXNURGenlzOEg5R2dSa1JuYTkvOTBSNGsxTUNnWUFNL25CRlNTaHg3U3FGYXI0UEIwQ2kKcXdHVi8zblJQY2NQYk4vMHZzbkVycHJqeHJHYWRTNmU2a0x3K3BieWdPVDdTZjBnRjh6Q3J4TXF2U0RaL1BxQQpxdnVqL1dUSWx2YytBZDJ5S3ZvOEdldUd0YWVIQ21waS9VRXZ4V3V5SmZaUmxha0xqdGdMa1lXU0FrTUJwZVJMClkrcm9pTDg5UjVqTDdlWTdUTVB0WlFLQmdCejROOWhWdTJrSkVlZ3ZTNUJzYkU2SzdQbjRNR29tL0U1NnlTbTUKMmZIQU9mOXUzWm5EeHhEaDlFZG9tdEE5cU9NNzArdDlMVEUxczAwS29NNWV1WHhMWkYvazBWUzgwNnp3cTZZNAowNFY2c1ppNDZuSHNRVjE3SWNJZlFMMlhxTzZGVjk1MytZeFdFV3ZyZ3l3OStTOXhjTmNXc1RtcDdCc1VRK29ZCm1tUVRBb0dCQUlIMFFDcjcwd2I0eEN1UE9ZZElwaHhKb2I5aDM0MFA1UWlwM3AyY3NoNXhWOTBWOHZMa3ZwWnYKN0haWHlUQXBBQ3BZdlFEMmNkNGZYK3M2MUJIVXE0emZvU29MN2hNZk1HRGlUYWlrSFZ6OU9KaGxCdmpySkxZWQpqUEtLVEZqbkRGTllPYmw3T0dKMVJIS2lPOWFudUV6b0tRc20xVHR4VmlCN0xFTjA1OVZrCi0tLS0tRU5EIFJTQSBQUklWQVRFIEtFWS0tLS0tCg";

    fn example_priv_key() -> RsaPrivateKey {
        let pem_bytes = decode_base64_relaxed(EXAMPLE_RSA_B64).unwrap();
        let pem = std::str::from_utf8(&pem_bytes).unwrap();
        let b64: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
        let der = base64::engine::general_purpose::STANDARD.decode(&b64).unwrap();
        RsaPrivateKey::from_pkcs1_der(&der).unwrap()
    }

    #[test]
    fn verifies_rsa_oct_invalid_expired_and_non_inst_access() {
        let priv_key = example_priv_key();
        let pub_key = priv_key.to_public_key();
        let n_b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(pub_key.n().to_bytes_be());
        let e_b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(pub_key.e().to_bytes_be());
        let mut service_jwks = HashMap::new();
        service_jwks.insert("oct-1".into(), ServiceKey::Oct(b"astringthatisactually32byteslong".to_vec()));
        service_jwks.insert(
            "rsa-1".into(),
            ServiceKey::Rsa(
                RsaPublicKey::new(
                    BigUint::from_bytes_be(&decode_b64url(&n_b64).unwrap()),
                    BigUint::from_bytes_be(&decode_b64url(&e_b64).unwrap()),
                )
                .unwrap(),
            ),
        );
        let cfg = InstAccessConfig {
            signing_key: pub_key,
            signing_private_key: Some(priv_key.clone()),
            encryption_key: None,
            issuers: vec!["quiz-api.instructure.com".into()],
            service_jwks,
        };

        // 1. RSA signed with default signing key
        let rsa_tok = make_jwt(
            &json!({"typ": "JWT", "alg": "RS256"}),
            &json!({"iss": DEFAULT_ISSUER, "sub": "u-1", "acct": "a-1", "exp": 2000, "jti": "j-1", "client_id": 42, "instructure_service": true}),
            |input| {
                let d = Sha256::digest(input);
                priv_key.sign(Pkcs1v15Sign::new::<Sha256>(), &d).unwrap()
            },
        );
        let res = parse_with_config(Some(&cfg), &rsa_tok, 1500);
        assert_eq!(
            res,
            ParseOutcome::Valid(InstAccessToken {
                user_uuid: Some("u-1".into()),
                account_uuid: Some("a-1".into()),
                masquerading_user_uuid: None,
                masquerading_user_shard_id: None,
                client_id: Some("42".into()),
                instructure_service: true,
                jti: Some("j-1".into()),
            })
        );

        // 2. Expired RSA token -> Invalid
        assert_eq!(parse_with_config(Some(&cfg), &rsa_tok, 2001), ParseOutcome::Invalid);

        // 3. HS256 oct service key
        let oct_tok = make_jwt(
            &json!({"typ": "JWT", "alg": "HS256", "kid": "oct-1"}),
            &json!({"iss": "quiz-api.instructure.com", "sub": "u-2", "exp": 2000}),
            |input| {
                let mut m = Hmac::<Sha256>::new_from_slice(b"astringthatisactually32byteslong").unwrap();
                m.update(input);
                m.finalize().into_bytes().to_vec()
            },
        );
        assert!(matches!(parse_with_config(Some(&cfg), &oct_tok, 1500), ParseOutcome::Valid(_)));

        // 4. Bad signature on recognized issuer -> Invalid
        let bad_sig = make_jwt(
            &json!({"typ": "JWT", "alg": "HS256", "kid": "oct-1"}),
            &json!({"iss": "quiz-api.instructure.com", "sub": "u-2", "exp": 2000}),
            |_| vec![0u8; 32],
        );
        assert_eq!(parse_with_config(Some(&cfg), &bad_sig, 1500), ParseOutcome::Invalid);

        // 5. Unrecognized issuer or non-JWT -> NotInstAccess
        assert_eq!(parse_with_config(Some(&cfg), "plain-oauth-token", 1500), ParseOutcome::NotInstAccess);
        let other_iss = make_jwt(
            &json!({"typ": "JWT", "alg": "HS256"}),
            &json!({"iss": "other-service", "sub": "u-2", "exp": 2000}),
            |_| vec![0u8; 32],
        );
        assert_eq!(parse_with_config(Some(&cfg), &other_iss, 1500), ParseOutcome::NotInstAccess);
    }
}
