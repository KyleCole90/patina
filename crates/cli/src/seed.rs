//! Provision the Consul key tree and Vault KV mount from Canvas config.
use crate::Result;
use serde_json::{Value, json};
use std::{
    env, fs,
    io::Write,
    process::{Command, Stdio},
};

pub(crate) fn config(name: &str) -> Result<Value> {
    let path = format!("config/{name}.yml");
    let yaml = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Value::Null),
        Err(e) => return Err(e.into()),
    };
    if yaml.contains("<%") {
        return Err(format!("{path} must be rendered before seeding").into());
    }
    let environment = env::var("RAILS_ENV").unwrap_or_else(|_| "development".into());
    Ok(canvas_core::yaml::decode(&yaml)?.as_json()?[&environment].take())
}

// Feed credentials and settings through stdin, keeping them out of argv.
// curl's quoted config syntax recognizes backslash, quote, CR, LF and tab.
pub(crate) fn quoted(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\r', "\\r")
        .replace('\n', "\\n")
        .replace('\t', "\\t")
}

pub(crate) fn send(
    method: &str,
    url: &str,
    header: &str,
    token: Option<&str>,
    body: &str,
) -> Result<()> {
    let mut config = format!("data-raw = \"{}\"\n", quoted(body));
    if let Some(token) = token {
        if token.contains(['\r', '\n']) {
            return Err("invalid token".into());
        }
        config.push_str(&format!("header = \"{header}: {}\"\n", quoted(token)));
    }
    let mut child = Command::new("curl")
        .args([
            "-q",
            "--fail",
            "--silent",
            "--show-error",
            "--globoff",
            "--proto",
            "=http,https",
            "--output",
            "/dev/null",
            "--request",
            method,
            "--config",
            "-",
            "--url",
            url,
        ])
        .stdin(Stdio::piped())
        .spawn()?;
    let sent = child.stdin.take().unwrap().write_all(config.as_bytes());
    let status = child.wait()?;
    sent?;
    if !status.success() {
        return Err(format!("{method} failed ({status})").into());
    }
    Ok(())
}

fn tree(base: &str, value: &Value, token: Option<&str>) -> Result<()> {
    if let Value::Object(children) = value {
        for (key, v) in children {
            let path = key
                .bytes()
                .map(|b| match b {
                    b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                        char::from(b).to_string()
                    }
                    _ => format!("%{b:02X}"),
                })
                .collect::<String>();
            tree(&format!("{base}/{path}"), v, token)?;
        }
    } else {
        let body = match value {
            Value::Null => String::new(),
            Value::String(s) => s.clone(),
            _ => value.to_string(),
        };
        send(
            "PUT",
            &format!("{base}?cas=0"),
            "X-Consul-Token",
            token,
            &body,
        )?;
    }
    Ok(())
}

pub fn consul() -> Result<()> {
    let cfg = config("consul")?;
    let settings = config("dynamic_settings")?;
    if !settings.is_object() {
        return Err("missing dynamic settings".into());
    }
    let scheme = if cfg["ssl"] == false { "http" } else { "https" };
    let host = cfg["host"].as_str().ok_or("missing Consul host")?;
    let port = cfg["port"].as_u64().ok_or("missing Consul port")?;
    tree(
        &format!("{scheme}://{host}:{port}/v1/kv"),
        &settings,
        cfg["acl_token"].as_str(),
    )
}

fn setting(cfg: &Value, key: &str) -> Result<Option<String>> {
    if let Some(path) = cfg[format!("{key}_path")].as_str() {
        return Ok(Some(
            fs::read_to_string(path)?
                .trim_end_matches(['\n', '\r'])
                .to_owned(),
        ));
    }
    Ok(cfg[key].as_str().map(str::to_owned))
}

pub fn vault() -> Result<()> {
    let cfg = config("vault")?;
    let addr = setting(&cfg, "addr")?
        .or_else(|| env::var("VAULT_ADDR").ok())
        .ok_or("missing Vault address")?;
    let mount = cfg["kv_mount"].as_str().unwrap_or("app-canvas");
    let token = if matches!(
        env::var("VAULT_IAM_AUTH_ENABLED").as_deref(),
        Ok("1" | "true" | "yes")
    ) {
        let mut login = Command::new("vault");
        login
            .env("VAULT_ADDR", &addr)
            .args(["login", "-method=aws", "-token-only"]);
        if let Ok(path) = env::var("VAULT_AWS_AUTH_PATH") {
            login.arg(format!("-path={path}"));
        }
        if let Ok(header) = env::var("VAULT_AWS_AUTH_HEADER_VALUE") {
            login.arg(format!("header_value={header}"));
        }
        let out = login
            .arg(format!("role={}", env::var("VAULT_AWS_AUTH_ROLE")?))
            .output()?;
        if !out.status.success() {
            return Err("Vault AWS login failed".into());
        }
        Some(String::from_utf8(out.stdout)?.trim_end().to_owned())
    } else {
        setting(&cfg, "token")?.or_else(|| env::var("VAULT_TOKEN").ok())
    };
    let payload = json!({"options":{"version":1},"config":{"default_lease_ttl":"10s"},"type":"kv","description":"Application secrets for canvas"});
    send(
        "POST",
        &format!("{}/v1/sys/mounts/{mount}", addr.trim_end_matches('/')),
        "X-Vault-Token",
        token.as_deref(),
        &payload.to_string(),
    )
}
