//! The `test` block of `config/database.yml`, which is ERB over these env
//! vars. `DATABASE_URL` overrides the whole thing.

use std::env;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DbConfig {
    pub url: String,
}

impl DbConfig {
    pub fn from_env() -> Result<DbConfig, String> {
        Self::from_lookup(|k| env::var(k).ok())
    }

    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<DbConfig, String> {
        if let Some(url) = get("DATABASE_URL") {
            return Ok(DbConfig { url });
        }
        let or = |k: &str, d: &str| get(k).unwrap_or_else(|| d.to_string());
        // database.yml uses ENV.fetch with no default, so boot fails without it
        let password = get("POSTGRES_PASSWORD").ok_or("POSTGRES_PASSWORD is not set")?;
        Ok(DbConfig {
            url: format!(
                "postgres://{}:{}@{}/{}",
                or("CANVAS_DATABASE_USERNAME", "postgres"),
                password,
                or("CANVAS_DATABASE_HOST", "postgres"),
                or("CANVAS_DATABASE_TEST", "canvas_test"),
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirrors_database_yml_defaults() {
        let cfg = DbConfig::from_lookup(|k| (k == "POSTGRES_PASSWORD").then(|| "pw".into()));
        assert_eq!(
            cfg.unwrap().url,
            "postgres://postgres:pw@postgres/canvas_test"
        );
        assert!(DbConfig::from_lookup(|_| None).is_err());
        let url = DbConfig::from_lookup(|k| (k == "DATABASE_URL").then(|| "postgres://x/y".into()));
        assert_eq!(url.unwrap().url, "postgres://x/y");
    }
}
