//! `CanvasSecurity.config`: the Rails env's section of `config/security.yml`,
//! read once. `encryption_key` comes from `ENCRYPTION_KEY` at boot instead
//! ([`crate::EncryptionKeys`]).

use std::sync::OnceLock;

use yaml_rust2::{Yaml, YamlLoader};

use crate::api::Fallback;

/// CanvasSecurity.decode_jwt appends these keys before trying any
/// caller-provided key. A configuration error is a RuntimeError.
pub fn jwt_encryption_keys() -> Result<&'static [String], Fallback> {
    configured().as_deref().map_err(|message| Fallback::raised("RuntimeError", (*message).into()))
}

/// A module, discussion or submission may not render an assignment.
/// Keep the serializer preflight signature, but defer the error until
/// assignment_json actually signs secure_params.
pub fn assignment_key() -> Result<Option<&'static str>, Fallback> {
    Ok(jwt_encryption_keys_or_none().first().map(String::as_str))
}

pub fn assignment_key_error() -> &'static str {
    configured().as_ref().err().copied().unwrap_or("jwt encryption key required, see config/security.yml")
}

/// The keys, or none where [`jwt_encryption_keys`] raises. Only for readers
/// that still treat that as "no key matched" (LTI 2 and file JWT checks).
pub fn jwt_encryption_keys_or_none() -> &'static [String] {
    configured().as_deref().unwrap_or(&[])
}

/// A controller that is about to sign a token always reaches the
/// CanvasSecurity configuration checks and raises on a missing or bad key.
pub fn signing_key() -> Result<&'static str, Fallback> {
    configured()
        .as_ref()
        .map(|keys| keys[0].as_str())
        .map_err(|message| Fallback::raised("RuntimeError", (*message).into()))
}

fn configured() -> &'static Result<Vec<String>, &'static str> {
    static KEYS: OnceLock<Result<Vec<String>, &'static str>> = OnceLock::new();
    KEYS.get_or_init(|| jwt_keys_from(&yml_text(), &rails_env()))
}

fn yml_text() -> String {
    let root = std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into());
    std::fs::read_to_string(std::path::Path::new(&root).join("config/security.yml")).unwrap_or_default()
}

/// `CanvasSecurity.config["lti_iss"]`, read once.
pub fn lti_iss() -> Option<&'static str> {
    static ISS: OnceLock<Option<String>> = OnceLock::new();
    ISS.get_or_init(|| lti_iss_from(&yml_text(), &rails_env())).as_deref()
}

fn lti_iss_from(yml: &str, env: &str) -> Option<String> {
    let doc = YamlLoader::load_from_str(yml).ok().and_then(|d| d.into_iter().next()).unwrap_or(Yaml::Null);
    lookup(&doc[env], "lti_iss").and_then(scalar)
}

/// `Lti::Oidc.auth_domain` for platform storage and OpenID configuration.
pub fn oidc_auth_domain(current: &str) -> String {
    if rails_env_local() {
        return current.to_string();
    }
    match lti_iss() {
        None => current.to_string(),
        Some(i) if i.starts_with("http:") || i.starts_with("https:") => uri_host(i),
        Some(i) => i.to_string(),
    }
}

/// Rails URL helpers keep the request port when the host override omits it.
pub fn oidc_origin(origin: &str, host: &str) -> String {
    let (scheme, authority) = origin.split_once("://").unwrap_or(("http", ""));
    let port = authority.rsplit_once(':').map(|(_, p)| p).filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    match port {
        Some(p) if !host.contains(':') => format!("{scheme}://{host}:{p}"),
        _ => format!("{scheme}://{host}"),
    }
}

/// `URI(iss).host` for an http(s) URL.
fn uri_host(iss: &str) -> String {
    let rest = iss.split_once("://").map_or("", |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    match host_port.strip_prefix('[') {
        Some(v6) => format!("[{}]", v6.split(']').next().unwrap_or_default()),
        None => host_port.split(':').next().unwrap_or_default().to_string(),
    }
}

/// `Rails.env.local?`: development or test.
pub fn rails_env_local() -> bool {
    matches!(rails_env().as_str(), "development" | "test")
}

/// `CanvasSecurity.jwt_encryption_key`.
pub fn jwt_encryption_key() -> Result<&'static str, Fallback> {
    // `jwt_keys_from` rejects an empty list.
    Ok(&jwt_encryption_keys()?[0])
}

fn rails_env() -> String {
    crate::dynamic_settings::rails_env(std::env::var("CANVAS_TEST_SERVER_MODE").as_deref() == Ok("1"))
}

fn jwt_keys_from(yml: &str, env: &str) -> Result<Vec<String>, &'static str> {
    let doc = YamlLoader::load_from_str(yml).ok().and_then(|d| d.into_iter().next()).unwrap_or(Yaml::Null);
    // `Array.wrap(config["jwt_encryption_keys"]).map(&:to_s)`
    let keys: Vec<String> = match lookup(&doc[env], "jwt_encryption_keys") {
        Some(Yaml::Array(a)) => a.iter().filter_map(scalar).collect(),
        Some(v) => scalar(v).into_iter().collect(),
        None => vec![],
    };
    if keys.is_empty() {
        return Err("jwt encryption key required, see config/security.yml");
    }
    if keys.iter().any(|k| k.chars().count() != 64) {
        return Err("jwt encryption key must be 64 characters");
    }
    Ok(keys)
}

/// `block[key]`, following `<<:` merges as Psych does.
fn lookup<'a>(block: &'a Yaml, key: &str) -> Option<&'a Yaml> {
    let Yaml::Hash(h) = block else { return None };
    if let Some(v) = h.get(&Yaml::String(key.into())).filter(|v| !v.is_null()) {
        return Some(v);
    }
    match h.get(&Yaml::String("<<".into()))? {
        Yaml::Array(parents) => parents.iter().find_map(|p| lookup(p, key)),
        parent => lookup(parent, key),
    }
}

fn scalar(v: &Yaml) -> Option<String> {
    match v {
        Yaml::String(s) | Yaml::Real(s) => Some(s.clone()),
        Yaml::Integer(i) => Some(i.to_string()),
        Yaml::Boolean(b) => Some(b.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn reads_the_env_section_through_merges() {
        let yml = format!("production: &default\n  jwt_encryption_keys:\n    - {KEY}\ntest:\n  <<: *default\n");
        assert_eq!(jwt_keys_from(&yml, "test").unwrap(), vec![KEY.to_string()]);
        let own = format!("production:\n  jwt_encryption_keys: [{KEY}]\ntest:\n  jwt_encryption_keys: '{}'\n", "b".repeat(64));
        assert_eq!(jwt_keys_from(&own, "test").unwrap(), vec!["b".repeat(64)]);
    }

    #[test]
    fn reads_lti_iss_through_merges() {
        let yml = "production: &default\n  lti_iss: 'https://canvas.instructure.com'\ntest:\n  <<: *default\n";
        assert_eq!(lti_iss_from(yml, "test").as_deref(), Some("https://canvas.instructure.com"));
        assert_eq!(lti_iss_from("test:\n  a: 1\n", "test"), None);
    }

    #[test]
    fn raises_like_canvas_security() {
        let none = "test:\n  encryption_key: abc\n";
        assert_eq!(jwt_keys_from(none, "test"), Err("jwt encryption key required, see config/security.yml"));
        assert_eq!(jwt_keys_from("", "test"), Err("jwt encryption key required, see config/security.yml"));
        let short = "test:\n  jwt_encryption_keys:\n    - short\n";
        assert_eq!(jwt_keys_from(short, "test"), Err("jwt encryption key must be 64 characters"));
    }
}
