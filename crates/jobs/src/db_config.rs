//! `config/database.yml` loader with ERB preprocessing and YAML merge keys.
//!
//! Resolves PostgreSQL connection URLs and per-server `timezone` entries for
//! the standalone worker and periodic scheduler without spawning Ruby.

use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use canvas_core::yaml::Value;

use crate::erb::{self, Context};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerEntry {
    pub name: String,
    pub url: Option<String>,
    pub timezone: Option<String>,
    pub region: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct DatabaseYml {
    pub servers: HashMap<String, ServerEntry>,
    /// Server names in file order, as Switchman's `DatabaseServer.all`.
    pub order: Vec<String>,
}

impl DatabaseYml {
    /// Load and render `CANVAS_ROOT/config/database.yml` if present.
    pub fn load_default(rails_env: &str) -> Result<Option<Self>, String> {
        let root = PathBuf::from(env::var_os("CANVAS_ROOT").unwrap_or_else(|| ".".into()));
        let path = root.join("config/database.yml");
        match fs::read_to_string(&path) {
            Ok(raw) => {
                let ctx = Context::from_system(rails_env, &root);
                Self::parse(&raw, &ctx).map(Some)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("read {}: {e}", path.display())),
        }
    }

    pub fn load_from(path: &Path, rails_env: &str, root: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
        let ctx = Context::from_system(rails_env, root);
        Self::parse(&raw, &ctx)
    }

    pub fn parse(raw: &str, ctx: &Context<'_>) -> Result<Self, String> {
        let rendered = erb::render(raw, ctx)?;
        let doc = canvas_core::yaml::decode(&rendered).map_err(|e| e.ruby_message())?;
        let Some(entries) = doc.as_hash() else {
            return Err("expected mapping in config/database.yml".into());
        };
        let mut servers = HashMap::new();
        let mut order = Vec::new();
        for (k, v) in entries {
            let Some(name) = k.as_str() else { continue };
            let Some(section) = v.as_hash() else { continue };
            let url = build_pg_url(section);
            let timezone = v
                .get("timezone")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let region = v.get("region").and_then(scalar_string);
            order.push(name.to_owned());
            servers.insert(
                name.to_owned(),
                ServerEntry {
                    name: name.to_owned(),
                    url,
                    timezone,
                    region,
                },
            );
        }
        Ok(Self { servers, order })
    }

    pub fn url_for(&self, server_id: &str) -> Option<&str> {
        self.servers.get(server_id).and_then(|s| s.url.as_deref())
    }

    pub fn timezone_for(&self, server_id: &str) -> Option<&str> {
        self.servers.get(server_id).and_then(|s| s.timezone.as_deref())
    }

    pub fn region_for(&self, server_id: &str) -> Option<&str> {
        self.servers.get(server_id).and_then(|s| s.region.as_deref())
    }
}

fn scalar_string(v: &Value) -> Option<String> {
    match v {
        Value::Str(s) if !s.is_empty() => Some(s.clone()),
        Value::Int(n) => Some(n.to_string()),
        _ => None,
    }
}

fn get_str(pairs: &[(Value, Value)], key: &str) -> Option<String> {
    pairs
        .iter()
        .find(|(k, _)| k.as_str() == Some(key))
        .and_then(|(_, v)| scalar_string(v))
}

fn pct_encode_userinfo(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

fn build_pg_url(pairs: &[(Value, Value)]) -> Option<String> {
    if let Some(url) = get_str(pairs, "url") {
        return Some(url);
    }
    let database = get_str(pairs, "database")?;
    let adapter = get_str(pairs, "adapter").unwrap_or_else(|| "postgresql".into());
    if !matches!(adapter.as_str(), "postgresql" | "postgres" | "postgis") {
        return None;
    }
    let host = get_str(pairs, "host").unwrap_or_else(|| "localhost".into());
    let port = get_str(pairs, "port");
    let username = get_str(pairs, "username");
    let password = get_str(pairs, "password");

    let mut url = String::from("postgres://");
    if let Some(u) = username {
        url.push_str(&pct_encode_userinfo(&u));
        if let Some(p) = password {
            url.push(':');
            url.push_str(&pct_encode_userinfo(&p));
        }
        url.push('@');
    }
    url.push_str(&host);
    if let Some(port) = port {
        url.push(':');
        url.push_str(&port);
    }
    url.push('/');
    url.push_str(&database);
    Some(url)
}

/// Resolve `timezone` for a database server from `CANVAS_DATABASE_TIMEZONE` or
/// ERB-evaluated `config/database.yml`.
pub fn database_timezone(database: &str, rails_env: &str) -> Option<String> {
    if let Ok(name) = env::var("CANVAS_DATABASE_TIMEZONE")
        && !name.is_empty()
    {
        return Some(name);
    }
    let yml = DatabaseYml::load_default(rails_env).ok()??;
    yml.timezone_for(database)
        .or_else(|| yml.timezone_for(rails_env))
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_erb_database_yml_with_anchors_ports_and_timezones() {
        let lookup = |k: &str| match k {
            "POSTGRES_PASSWORD" => Some("p@ss/w:rd".into()),
            "CANVAS_DATABASE_HOST" => Some("pg.local".into()),
            "DB_TZ" => Some("America/Denver".into()),
            _ => None,
        };
        let raw = r#"
common: &common
  adapter: postgresql
  host: <%= ENV.fetch('CANVAS_DATABASE_HOST', 'localhost') %>
  port: <%= ENV.fetch('CANVAS_DATABASE_PORT', '5433') %>
  username: canvas
  password: <%= ENV.fetch('POSTGRES_PASSWORD') %>
  timezone: <%= ENV['DB_TZ'] || 'UTC' %>

production:
  <<: *common
  database: canvas_prod

shard2:
  <<: *common
  database: canvas_shard_2
  timezone: Europe/Paris
"#;
        let ctx = Context::with_lookup("production", ".", &lookup);
        let cfg = DatabaseYml::parse(raw, &ctx).unwrap();
        assert_eq!(
            cfg.url_for("production"),
            Some("postgres://canvas:p%40ss%2Fw%3Ard@pg.local:5433/canvas_prod")
        );
        assert_eq!(cfg.timezone_for("production"), Some("America/Denver"));
        assert_eq!(
            cfg.url_for("shard2"),
            Some("postgres://canvas:p%40ss%2Fw%3Ard@pg.local:5433/canvas_shard_2")
        );
        assert_eq!(cfg.timezone_for("shard2"), Some("Europe/Paris"));
    }
}
