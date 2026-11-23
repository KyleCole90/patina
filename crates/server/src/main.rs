//! The Rust Canvas server. Boot reads the same config Rails does (database,
//! session secret, encryption key), then serves the ported routes and
//! proxies the rest to `CANVAS_UPSTREAM`.
//!
//! Env: `CANVAS_UPSTREAM` (http://host:port, required), `PORT` (3000),
//! `CANVAS_TEST_SERVER_MODE=1`, `ENCRYPTION_KEY` (`config/security.yml`),
//! `CANVAS_SESSION_SECRET` (else `settings.session_secret_key`, except in test
//! mode), and the
//! database vars `canvas_db::DbConfig` reads.

use std::env;
use std::sync::Arc;

use canvas_core::cookie::CookieKey;
use canvas_db::{DbConfig, Shards, settings};
use canvas_web::{App, proxy::Upstream};

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    if let Err(e) = run().await {
        tracing::error!("boot: {e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), String> {
    let upstream =
        Upstream::new(&env::var("CANVAS_UPSTREAM").map_err(|_| "CANVAS_UPSTREAM is not set")?)?;
    let db = Shards::connect(&DbConfig::from_env()?)
        .await
        .map_err(|e| format!("database: {e}"))?;

    let test_mode = env::var("CANVAS_TEST_SERVER_MODE").as_deref() == Ok("1");
    // Rails reads the secret once at boot, from the env or else this row. The
    // spec harness deletes settings rows, so test mode takes only the env.
    let secret = match env::var("CANVAS_SESSION_SECRET") {
        Ok(s) => Some(s),
        Err(_) if test_mode => {
            return Err("test mode needs CANVAS_SESSION_SECRET (rust/config/test-mode.env)".into());
        }
        Err(_) => settings::get(db.default_pool(), "session_secret_key")
            .await
            .map_err(|e| format!("session secret: {e}"))?,
    };
    let cookie_key = match secret {
        Some(s) => Some(CookieKey::new(&s).map_err(|e| format!("session secret: {e:?}"))?),
        None => {
            tracing::warn!("no session_secret_key; sessions will not be read");
            None
        }
    };
    let encryption_keys = match env::var("ENCRYPTION_KEY") {
        Ok(k) if k.len() >= 20 => vec![k],
        _ => {
            return Err(
                "ENCRYPTION_KEY must be at least 20 characters (config/security.yml)".into(),
            );
        }
    };

    let app = Arc::new(App {
        db,
        cookie_key,
        encryption_keys,
        test_mode,
        upstream,
    });
    let port = env::var("PORT").unwrap_or_else(|_| "3000".into());
    let listener = tokio::net::TcpListener::bind(format!("0.0.0.0:{port}"))
        .await
        .map_err(|e| format!("bind {port}: {e}"))?;
    tracing::info!("listening on {port}, test mode {}", app.test_mode);
    axum::serve(listener, canvas_web::app(app))
        .with_graceful_shutdown(async {
            // docker stop sends SIGTERM
            let mut term =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                    .expect("SIGTERM handler");
            tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = term.recv() => {} }
        })
        .await
        .map_err(|e| e.to_string())
}
