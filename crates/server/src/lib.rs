//! Shared application boot for the HTTP server and standalone job worker.
use std::env;
use std::sync::Arc;

use canvas_core::cookie::CookieKey;
use canvas_db::{DbConfig, Shards, settings};
use canvas_web::App;

pub async fn boot() -> Result<canvas_web::AppState, String> {
    let db = Shards::connect(&DbConfig::from_env()?)
        .await
        .map_err(|e| format!("database: {e}"))?;

    let test_mode = env::var("CANVAS_TEST_SERVER_MODE").as_deref() == Ok("1");
    if test_mode {
        // jobs read account time zones too, not only the web app
        canvas_web::use_test_mode_defaults();
    }
    // Rails reads the secret once at boot, from the env or else this row,
    // which it writes when missing (`config/initializers/session_store.rb`).
    // The spec harness deletes settings rows, so test mode takes only the env.
    let secret = match env::var("CANVAS_SESSION_SECRET") {
        Ok(s) if !s.is_empty() => s,
        _ if test_mode => {
            return Err("test mode needs CANVAS_SESSION_SECRET (rust/config/test-mode.env)".into());
        }
        _ => settings::get_or_set_nx(db.default_pool(), "session_secret_key", &canvas_web::session::random_secret())
            .await
            .map_err(|e| format!("session secret: {e}"))?
            .ok_or("session secret: settings.session_secret_key is NULL")?,
    };
    let cookie_key = CookieKey::new(&secret).map_err(|e| format!("session secret: {e:?}"))?;
    canvas_web::session::configure(canvas_web::session::load_store_options(db.default_pool(), test_mode).await?);
    let encryption_keys = match env::var("ENCRYPTION_KEY") {
        Ok(k) if k.len() >= 20 => {
            canvas_web::EncryptionKeys::new(k, canvas_web::security_yml::previous_encryption_keys())
        }
        _ => {
            return Err(
                "ENCRYPTION_KEY must be at least 20 characters (config/security.yml)".into(),
            );
        }
    };
    canvas_web::security_yml::validate_encryption_key(db.default_pool(), &encryption_keys).await?;
    canvas_web::job_handlers::init_statsd().await?;
    canvas_web::cdn::init(&canvas_web::api::outgoing_mail::rails_env()).await;

    let flags = load_flags(test_mode)?;
    let app = Arc::new(App {
        db,
        cookie_key,
        encryption_keys,
        test_mode,
        flags,
    });
    canvas_web::job_handlers::register(app.clone());
    Ok(app)
}

/// `config/feature_flags/*.yml` and each plugin's, under `CANVAS_ROOT`
/// (default: the working directory, the Rails root in the web image).
fn load_flags(test_mode: bool) -> Result<canvas_flags::Registry, String> {
    let root = std::path::PathBuf::from(env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into()));
    let mut dirs = vec![root.join("config/feature_flags")];
    if let Ok(plugins) = std::fs::read_dir(root.join("gems/plugins")) {
        for p in plugins.flatten() {
            let d = p.path().join("config/feature_flags");
            if d.is_dir() {
                dirs.push(d);
            }
        }
    }
    let dirs: Vec<&std::path::Path> = dirs.iter().map(|d| d.as_path()).collect();
    let env = if test_mode {
        canvas_flags::Environment::Ci
    } else {
        canvas_flags::Environment::Production
    };
    let reg = canvas_flags::Registry::load(&dirs, env).map_err(|e| format!("feature flags: {e}"))?;
    tracing::info!("{} feature definitions", reg.all().len());
    Ok(reg)
}
