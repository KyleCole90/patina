//! Worker pool configuration wrapper over `canvas_jobs::config::PoolConfig`
//! plus `database.yml` ERB environment bootstrapping for standalone `canvas-jobs`.

use std::env;
use std::path::{Path, PathBuf};

pub use canvas_jobs::config::{HealthCheckConfig, PoolConfig, WorkQueueMode};
use canvas_jobs::db_config::DatabaseYml;

pub fn canvas_root() -> PathBuf {
    PathBuf::from(env::var_os("CANVAS_ROOT").unwrap_or_else(|| ".".into()))
}

pub fn rails_env(local: bool) -> String {
    env::var("RAILS_ENV")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| if local { "test".into() } else { "production".into() })
}

/// Populate `DATABASE_URL`, `CANVAS_DATABASE_URL_<server>`, and default
/// `CANVAS_UPSTREAM` from ERB-evaluated `config/database.yml` when unset so
/// `canvas-jobs` boots cleanly using only Rails' config files.
pub fn bootstrap_env_from_database_yml(local: bool) -> Result<(), String> {
    if env::var_os("CANVAS_UPSTREAM").is_none() {
        // Standalone job worker never proxies HTTP requests.
        unsafe { env::set_var("CANVAS_UPSTREAM", "http://127.0.0.1:1") };
    }
    let env_name = rails_env(local);
    let Some(yml) = DatabaseYml::load_default(&env_name)? else {
        return Ok(());
    };
    if env::var_os("DATABASE_URL").is_none()
        && let Some(url) = yml.url_for(&env_name)
    {
        unsafe { env::set_var("DATABASE_URL", url) };
    }
    if env::var_os("CANVAS_DATABASE_TIMEZONE").is_none()
        && let Some(tz) = yml.timezone_for(&env_name)
    {
        unsafe { env::set_var("CANVAS_DATABASE_TIMEZONE", tz) };
    }
    for (name, entry) in &yml.servers {
        if matches!(
            name.as_str(),
            "common" | "default" | "development" | "test" | "production"
        ) {
            continue;
        }
        let Some(ref url) = entry.url else { continue };
        let key = format!("CANVAS_DATABASE_URL_{name}");
        if env::var_os(&key).is_none() {
            unsafe { env::set_var(key, url) };
        }
    }
    Ok(())
}

pub fn resolve_logfile(cfg: &PoolConfig, pid_dir: &Path) -> PathBuf {
    let raw = &cfg.last_ditch_logfile;
    let p = Path::new(raw);
    let target = if p.is_absolute() {
        p.to_path_buf()
    } else {
        canvas_root().join(p)
    };
    if let Some(parent) = target.parent()
        && std::fs::create_dir_all(parent).is_ok()
    {
        return target;
    }
    pid_dir.join("delayed_job.log")
}
