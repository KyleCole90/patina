//! The Rust Canvas server. Boot reads the same config Rails does (database,
//! session secret, encryption key), then serves the ported routes and
//! proxies the rest to `CANVAS_UPSTREAM`.
//!
//! Env: `CANVAS_UPSTREAM` (http://host:port, required), `PORT` (3000),
//! `CANVAS_TEST_SERVER_MODE=1`, `ENCRYPTION_KEY` (`config/security.yml`),
//! `CANVAS_SESSION_SECRET` (else `settings.session_secret_key`, written when
//! missing, except in test mode), and the
//! database vars `canvas_db::DbConfig` reads.

use std::env;
use std::sync::Arc;

use canvas_core::cookie::CookieKey;
use canvas_db::{DbConfig, Shards, settings};
use canvas_web::{App, proxy::Upstream};

/// Runtime threads' stack. Handler futures reach hundreds of KB at the
/// gate profile's opt-level, and polling a deep one (graphql
/// UpdateDiscussionTopic) overflowed tokio's 2 MiB default, aborting the
/// whole server.
const THREAD_STACK: usize = 16 << 20;

fn main() {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(THREAD_STACK)
        .build()
        .expect("tokio runtime")
        .block_on(serve());
}

async fn serve() {
    use tracing_subscriber::prelude::*;
    let env_filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into());
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().with_filter(env_filter))
        // sqlx's per-statement events (debug), for `db_runtime`; printed by
        // the fmt layer only when its own filter asks for them
        .with(DbTime.with_filter(tracing_subscriber::filter::Targets::new().with_target("sqlx::query", tracing::Level::DEBUG)))
        .init();
    if let Err(e) = run().await {
        tracing::error!("boot: {e}");
        std::process::exit(1);
    }
}

/// Adds each statement's `elapsed_secs` to the running request's
/// `canvas_db::query_time` total.
struct DbTime;

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for DbTime {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        struct Secs(Option<f64>);
        impl tracing::field::Visit for Secs {
            fn record_f64(&mut self, field: &tracing::field::Field, value: f64) {
                if field.name() == "elapsed_secs" {
                    self.0 = Some(value);
                }
            }
            fn record_debug(&mut self, _: &tracing::field::Field, _: &dyn std::fmt::Debug) {}
        }
        let mut secs = Secs(None);
        event.record(&mut secs);
        if let Some(s) = secs.0 {
            canvas_db::query_time::add(s);
        }
    }
}

async fn run() -> Result<(), String> {
    let upstream =
        Upstream::new(&env::var("CANVAS_UPSTREAM").map_err(|_| "CANVAS_UPSTREAM is not set")?)?;
    let db = Shards::connect(&DbConfig::from_env()?)
        .await
        .map_err(|e| format!("database: {e}"))?;

    let test_mode = env::var("CANVAS_TEST_SERVER_MODE").as_deref() == Ok("1");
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
        Ok(k) if k.len() >= 20 => canvas_web::EncryptionKeys::new(k, vec![]),
        _ => {
            return Err(
                "ENCRYPTION_KEY must be at least 20 characters (config/security.yml)".into(),
            );
        }
    };

    let flags = load_flags(test_mode)?;
    let app = Arc::new(App {
        db,
        cookie_key,
        encryption_keys,
        test_mode,
        upstream,
        flags,
    });
    if !app.test_mode {
        // a job worker beside the server; test mode drains on `run_jobs`
        let app = app.clone();
        tokio::spawn(async move {
            let name = format!("{}:{}", env::var("HOSTNAME").unwrap_or_else(|_| "rust".into()), std::process::id());
            let now = || canvas_jobs::chrono::Utc::now().naive_utc();
            let env = canvas_jobs::worker::Env { pool: app.db.default_pool(), flags: &app.flags, local: false, now: &now };
            canvas_jobs::worker::run(&env, &name).await
        });
    }
    let port = env::var("PORT").unwrap_or_else(|_| "3000".into());
    let listener = tokio::net::TcpListener::bind(format!("0.0.0.0:{port}"))
        .await
        .map_err(|e| format!("bind {port}: {e}"))?;
    tracing::info!("listening on {port}, test mode {}", app.test_mode);
    // the peer address `request.remote_ip` starts from
    axum::serve(listener, canvas_web::app(app).into_make_service_with_connect_info::<std::net::SocketAddr>())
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
