//! `Canvas::Vault` (lib/base/canvas/vault.rb) and the secrets it backs:
//! `Rails.application.credentials` (`Canvas::Credentials`: the encrypted
//! credentials file, `config/credentials.test.yml` in test, then Vault's
//! `<kv_mount>/data/secrets`) and `Canvas::Vault::AwsCredentialProvider`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine;
use yaml_rust2::yaml::Hash;
use yaml_rust2::{Yaml, YamlLoader};

use crate::api::Fallback;

fn canvas_root() -> PathBuf {
    PathBuf::from(std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into()))
}

fn load_yaml_file(path: &Path) -> Option<Yaml> {
    let text = std::fs::read_to_string(path).ok()?;
    YamlLoader::load_from_str(&text).ok()?.into_iter().next()
}

fn present(v: &Yaml) -> bool {
    !v.is_badvalue() && !v.is_null()
}

/// `ConfigFile.load("vault")`: this environment's section.
fn config(test_mode: bool) -> Option<Yaml> {
    let env = crate::dynamic_settings::rails_env(test_mode);
    load_yaml_file(&canvas_root().join("config/vault.yml")).map(|d| d[env.as_str()].clone()).filter(present)
}

/// `Canvas::Vault.addr`: `addr_path`'s contents, `addr`, then `VAULT_ADDR`.
fn addr(cfg: Option<&Yaml>) -> Option<String> {
    if let Some(c) = cfg {
        if let Some(p) = c["addr_path"].as_str() {
            return std::fs::read_to_string(p).ok().map(|s| s.trim_end_matches(['\r', '\n']).to_string());
        }
        if let Some(h) = c.as_hash()
            && let Some(v) = h.get(&Yaml::String("addr".into()))
        {
            return v.as_str().map(str::to_string);
        }
    }
    std::env::var("VAULT_ADDR").ok().filter(|s| !s.trim().is_empty())
}

/// `Canvas::Vault.token`: `token_path`'s contents, else `token`.
fn token(cfg: Option<&Yaml>) -> Option<String> {
    let c = cfg?;
    if let Some(p) = c["token_path"].as_str() {
        return std::fs::read_to_string(p).ok().map(|s| s.trim_end_matches(['\r', '\n']).to_string());
    }
    c["token"].as_str().map(str::to_string)
}

/// `Canvas::Vault.kv_mount`.
pub fn kv_mount(test_mode: bool) -> String {
    config(test_mode)
        .and_then(|c| c["kv_mount"].as_str().filter(|s| !s.is_empty()).map(str::to_string))
        .unwrap_or_else(|| "app-canvas".into())
}

fn json_to_yaml(v: &serde_json::Value) -> Yaml {
    match v {
        serde_json::Value::Null => Yaml::Null,
        serde_json::Value::Bool(b) => Yaml::Boolean(*b),
        serde_json::Value::Number(n) => match n.as_i64() {
            Some(i) => Yaml::Integer(i),
            None => Yaml::Real(n.to_string()),
        },
        serde_json::Value::String(s) => Yaml::String(s.clone()),
        serde_json::Value::Array(a) => Yaml::Array(a.iter().map(json_to_yaml).collect()),
        serde_json::Value::Object(o) => {
            Yaml::Hash(o.iter().map(|(k, v)| (Yaml::String(k.clone()), json_to_yaml(v))).collect())
        }
    }
}

/// A secret read: its `data` and the lease Vault gave it.
struct Secret {
    data: Option<Yaml>,
    lease: Option<i64>,
}

/// Vault::API::Auth#aws_iam signs GetCallerIdentity locally. The signed
/// request goes to Vault, which sends it to STS after checking the role.
fn iam_token(addr: &str) -> Result<String, Fallback> {
    use base64::engine::general_purpose::STANDARD;
    use serde_json::json;
    const STS: &str = "https://sts.amazonaws.com";
    const BODY: &str = "Action=GetCallerIdentity&Version=2011-06-15";
    static TOKEN: OnceLock<Mutex<Option<(Instant, String)>>> = OnceLock::new();
    let mut cache = TOKEN.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    if let Some((until, token)) = cache.as_ref()
        && Instant::now() < *until
    {
        return Ok(token.clone());
    }
    let role = std::env::var("VAULT_AWS_AUTH_ROLE").unwrap_or_default();
    if role.trim().is_empty() {
        return Err(Fallback::raised("Canvas::Vault::VaultAuthError", "VAULT_AWS_AUTH_ROLE required for IAM authentication".into()));
    }
    let creds = crate::aws_sigv4::Creds::from_env().ok_or_else(|| {
        Fallback::raised("Aws::Sigv4::Errors::MissingCredentialsError", "unable to sign request without credentials set".into())
    })?;
    let mut headers = vec![
        ("User-Agent", "VaultRuby/0.20.1 (+github.com/hashicorp/vault-ruby)"),
        ("Content-Type", "application/x-www-form-urlencoded; charset=utf-8"),
    ];
    let server = std::env::var("VAULT_AWS_AUTH_HEADER_VALUE").unwrap_or_default();
    if !server.trim().is_empty() {
        headers.push(("X-Vault-AWS-IAM-Server-ID", &server));
    }
    let signature = crate::aws_sigv4::sign_post(&creds, "sts", "us-east-1", STS, &headers, BODY.as_bytes(), chrono::Utc::now());
    let mut signed = serde_json::Map::new();
    for (name, value) in headers {
        signed.insert(name.into(), json!(value));
    }
    signed.insert("host".into(), json!("sts.amazonaws.com"));
    for (name, value) in signature {
        if !signed.keys().any(|k| k.eq_ignore_ascii_case(&name)) {
            signed.insert(name, json!(value));
        }
    }
    let payload = json!({
        "role": role, "iam_http_request_method": "POST", "iam_request_url": STANDARD.encode(STS),
        "iam_request_headers": STANDARD.encode(serde_json::Value::Object(signed).to_string()),
        "iam_request_body": STANDARD.encode(BODY),
    });
    let route = std::env::var("VAULT_AWS_AUTH_PATH").unwrap_or_else(|_| "aws".into());
    let url = format!("{}/{}", addr.trim_end_matches('/'), route.trim_start_matches('/'));
    let result = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().ok()?;
        Some(rt.block_on(crate::canvas_http::post_with_headers(&url, &[("Content-Type", "application/json")], payload.to_string().as_bytes())))
    }).join().ok().flatten();
    let error = match result {
        Some(Ok(response)) if (200..300).contains(&response.status) => {
            let body: serde_json::Value = serde_json::from_slice(&response.body)
                .map_err(|e| Fallback::raised("JSON::ParserError", e.to_string()))?;
            let token = body["auth"]["client_token"].as_str()
                .ok_or_else(|| Fallback::raised("NoMethodError", "undefined method 'client_token' for nil".into()))?;
            let seconds = body["auth"]["lease_duration"].as_u64().unwrap_or_default().saturating_sub(300);
            let now = Instant::now();
            *cache = Some((now.checked_add(Duration::from_secs(seconds)).unwrap_or(now), token.into()));
            return Ok(token.into());
        }
        Some(Ok(response)) => format!("The Vault server at `{addr}' responded with a {}", response.status),
        Some(Err(e)) => format!("{e:?}"),
        None => "no response".into(),
    };
    cache.as_ref().map(|(_, t)| t.clone()).ok_or_else(|| {
        Fallback::raised("Canvas::Vault::VaultAuthError", format!("Failed to authenticate to Vault with IAM: {error}"))
    })
}

/// `api_client.logical.read(path)`: `None` data for a missing secret.
fn logical_read(path: &str, test_mode: bool) -> Result<Secret, Fallback> {
    let cfg = config(test_mode);
    let Some(addr) = addr(cfg.as_ref()).filter(|a| a != "file") else {
        // `FileClient#read`: `@config.fetch(key_path, {})`
        let env = crate::dynamic_settings::rails_env(test_mode);
        let data = load_yaml_file(&canvas_root().join("config/vault_contents.yml"))
            .map(|d| d[env.as_str()][path].clone())
            .filter(present)
            .unwrap_or_else(|| Yaml::Hash(Hash::new()));
        return Ok(Secret { data: Some(data), lease: None });
    };
    // `ActiveModel::Type::Boolean.new.cast(ENV["VAULT_IAM_AUTH_ENABLED"])`
    let secret = if std::env::var("VAULT_IAM_AUTH_ENABLED").is_ok_and(|v| !matches!(v.to_lowercase().as_str(), "" | "0" | "f" | "false" | "off")) {
        Some(iam_token(&addr)?)
    } else {
        token(cfg.as_ref())
    };
    let url = format!("{}/v1/{path}", addr.trim_end_matches('/'));
    let headers: Vec<(String, String)> = secret.map(|t| vec![("X-Vault-Token".into(), t)]).unwrap_or_default();
    // Rails reads this at boot; here once, on a thread of its own so a
    // runtime of any flavor can wait for it.
    let res = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().ok()?;
        let hs: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        Some(rt.block_on(crate::canvas_http::get_with_headers(&url, &hs)))
    })
    .join()
    .ok()
    .flatten();
    let res = match res {
        Some(Ok(r)) => r,
        Some(Err(e)) => return Err(Fallback::raised("Vault::HTTPConnectionError", format!("{e:?}"))),
        None => return Err(Fallback::raised("Vault::HTTPConnectionError", "no response".into())),
    };
    match res.status {
        200 => {
            let body: serde_json::Value = serde_json::from_slice(&res.body)
                .map_err(|e| Fallback::raised("JSON::ParserError", e.to_string()))?;
            let lease = body["lease_duration"].as_i64();
            Ok(Secret { data: Some(json_to_yaml(&body["data"])), lease })
        }
        404 => Ok(Secret { data: None, lease: None }),
        s => Err(Fallback::raised(
            "Vault::HTTPClientError",
            format!("The Vault server at `{addr}' responded with a {s}"),
        )),
    }
}

/// `Canvas::Vault.read(path)` with its cache: a lease's half, else 30
/// minutes' half of the default 10.
pub fn read(path: &str, test_mode: bool) -> Result<Option<Yaml>, Fallback> {
    static CACHE: OnceLock<Mutex<HashMap<String, (Instant, Yaml)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some((until, v)) = cache.lock().ok().and_then(|c| c.get(path).cloned())
        && Instant::now() < until
    {
        return Ok(Some(v));
    }
    let secret = logical_read(path, test_mode)?;
    let Some(data) = secret.data else {
        return Err(Fallback::raised("Canvas::Vault::MissingVaultSecret", format!("nil credentials found for {path}")));
    };
    let ttl = secret
        .lease
        .filter(|l| *l > 0)
        .or_else(|| data["ttl"].as_i64().filter(|l| *l > 0))
        .unwrap_or(600);
    if let Ok(mut c) = cache.lock() {
        c.insert(path.to_string(), (Instant::now() + Duration::from_secs((ttl / 2).max(0) as u64), data.clone()));
    }
    Ok(Some(data))
}

/// `Canvas::Vault::AwsCredentialProvider.new(path).credentials`: the access
/// key, secret key and session token.
pub fn aws_credentials(path: &str, test_mode: bool) -> Result<(Option<String>, Option<String>, Option<String>), Fallback> {
    let data = read(path, test_mode)?.unwrap_or(Yaml::Null);
    let blank = match &data {
        Yaml::Hash(h) => h.is_empty(),
        _ => !present(&data),
    };
    if blank {
        return Err(Fallback::raised("Canvas::Vault::VaultConfigError", format!("failed to read config for {path}")));
    }
    let s = |k: &str| data[k].as_str().map(str::to_string);
    Ok((s("access_key"), s("secret_key"), s("security_token")))
}

/// `Canvas::AwsCredentialProvider.new(name, vault_path).credentials`: Vault
/// when a path is configured, else `Rails.application.credentials.<name>`
/// (`aws_access_key_id`, `aws_secret_access_key`, `aws_security_token`).
/// Errors are the Ruby exception's class and message.
pub fn aws_provider_credentials(
    name: &str,
    vault_path: Option<&str>,
    test_mode: bool,
) -> Result<crate::aws_sigv4::Creds, (&'static str, String)> {
    let (key, secret, token) = match vault_path {
        Some(path) => aws_credentials(path, test_mode)
            .map_err(|_| ("Canvas::Vault::VaultConfigError", format!("failed to read config for {path}")))?,
        None => {
            let creds = credential(name, test_mode)
                .map_err(|_| ("ActiveSupport::MessageEncryptor::InvalidMessage", String::new()))?
                .ok_or(("NoMethodError", "undefined method '[]' for nil".to_string()))?;
            let s = |k: &str| creds[k].as_str().map(str::to_string);
            (s("aws_access_key_id"), s("aws_secret_access_key"), s("aws_security_token"))
        }
    };
    match (key.filter(|k| !k.is_empty()), secret.filter(|s| !s.is_empty())) {
        (Some(access_key_id), Some(secret_access_key)) => Ok(crate::aws_sigv4::Creds {
            access_key_id,
            secret_access_key,
            session_token: token,
        }),
        _ => Err(("Aws::Errors::MissingCredentialsError", "unable to sign request without credentials set".into())),
    }
}

/// `[key].pack("H*")`.
fn unhex(s: &str) -> Option<Vec<u8>> {
    (0..s.len() / 2).map(|i| u8::from_str_radix(s.get(2 * i..2 * i + 2)?, 16).ok()).collect()
}

/// A Marshal-dumped `String`'s bytes.
fn marshal_string(b: &[u8]) -> Option<&[u8]> {
    let rest = b.strip_prefix(&[4, 8])?;
    let rest = rest.strip_prefix(b"I").unwrap_or(rest);
    let rest = rest.strip_prefix(b"\"")?;
    let (&c, rest) = rest.split_first()?;
    let (len, rest) = match c as i8 {
        0 => (0usize, rest),
        n @ 1..=4 => {
            let n = n as usize;
            let bytes = rest.get(..n)?;
            (bytes.iter().rev().fold(0usize, |a, &x| (a << 8) | x as usize), &rest[n..])
        }
        n @ 5..=127 => ((n - 5) as usize, rest),
        _ => return None,
    };
    rest.get(..len)
}

/// `ActiveSupport::EncryptedFile#decrypt`: AES-128-GCM over
/// `data--iv--tag`, then `Marshal.load`.
fn decrypt(content: &str, key_hex: &str) -> Option<String> {
    use ring::aead::{AES_128_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
    let b64 = base64::engine::general_purpose::STANDARD;
    let mut parts = content.trim().split("--");
    let (data, iv, tag) = (parts.next()?, parts.next()?, parts.next()?);
    let (mut buf, iv, tag) = (b64.decode(data).ok()?, b64.decode(iv).ok()?, b64.decode(tag).ok()?);
    buf.extend_from_slice(&tag);
    let key = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &unhex(key_hex.trim())?).ok()?);
    let plain = key.open_in_place(Nonce::try_assume_unique_for_key(&iv).ok()?, Aad::empty(), &mut buf).ok()?;
    String::from_utf8(marshal_string(plain)?.to_vec()).ok()
}

/// `Rails.application.config.credentials`' encrypted file: the
/// environment's own when it exists, with its key file or `RAILS_MASTER_KEY`.
/// `{}` without a file or a key.
fn encrypted(test_mode: bool) -> Result<Hash, Fallback> {
    let root = canvas_root();
    let env = crate::dynamic_settings::rails_env(test_mode);
    let env_content = root.join(format!("config/credentials/{env}.yml.enc"));
    let (content, key_path) = if env_content.exists() {
        (env_content, root.join(format!("config/credentials/{env}.key")))
    } else {
        (root.join("config/credentials.yml.enc"), root.join("config/master.key"))
    };
    let key = std::env::var("RAILS_MASTER_KEY")
        .ok()
        .filter(|k| !k.is_empty())
        .or_else(|| std::fs::read_to_string(&key_path).ok().map(|k| k.trim().to_string()));
    let (Some(key), Ok(text)) = (key, std::fs::read_to_string(&content)) else {
        return Ok(Hash::new());
    };
    let yaml = decrypt(&text, &key).ok_or_else(|| {
        Fallback::raised("ActiveSupport::MessageEncryptor::InvalidMessage", "ActiveSupport::MessageEncryptor::InvalidMessage".into())
    })?;
    Ok(match YamlLoader::load_from_str(&yaml).ok().and_then(|d| d.into_iter().next()) {
        Some(Yaml::Hash(h)) => h,
        _ => Hash::new(),
    })
}

fn load_credentials(test_mode: bool) -> Result<Hash, Fallback> {
    let mut out = encrypted(test_mode)?;
    let env = crate::dynamic_settings::rails_env(test_mode);
    if env == "test"
        && let Some(Yaml::Hash(h)) = load_yaml_file(&canvas_root().join(format!("config/credentials.{env}.yml")))
    {
        out.extend(h);
    }
    let path = format!("{}/data/secrets", kv_mount(test_mode));
    if let Some(Yaml::Hash(h)) = logical_read(&path, test_mode)?.data.map(|d| d["data"].clone()) {
        out.extend(h);
    }
    Ok(out)
}

/// `Rails.application.credentials`, loaded once as Rails loads it at boot
/// (a load that raised is tried again on the next request).
pub fn credentials(test_mode: bool) -> Result<&'static Hash, Fallback> {
    static LOADED: OnceLock<Hash> = OnceLock::new();
    if let Some(h) = LOADED.get() {
        return Ok(h);
    }
    let h = load_credentials(test_mode)?;
    Ok(LOADED.get_or_init(|| h))
}

/// `Rails.application.credentials.<key>`.
pub fn credential(key: &str, test_mode: bool) -> Result<Option<Yaml>, Fallback> {
    Ok(credentials(test_mode)?.get(&Yaml::String(key.into())).filter(|v| present(v)).cloned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decrypts_rails_credentials() {
        // `ActiveSupport::EncryptedFile#write` with this key (Rails 8.0)
        let key = "00112233445566778899aabbccddeeff";
        let content = include_str!("../../web/tests/fixtures/credentials.yml.enc");
        assert_eq!(decrypt(content, key).as_deref(), Some("recaptcha_keys:\n  server_key: sk\n"));
        assert_eq!(decrypt(content, "ffffffffffffffffffffffffffffffff"), None);
    }

    #[test]
    fn reads_marshal_strings() {
        assert_eq!(marshal_string(b"\x04\x08I\"\x07hi\x06:\x06ET").map(|b| b.to_vec()), Some(b"hi".to_vec()));
        let long = [b"\x04\x08I\"\x02\x2c\x01".as_slice(), &[b'x'; 300], b"\x06:\x06ET"].concat();
        assert_eq!(marshal_string(&long).map(<[u8]>::len), Some(300));
    }
}
