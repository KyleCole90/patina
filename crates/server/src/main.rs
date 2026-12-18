//! The Rust Canvas server. Boot reads the same config Rails does (database,
//! session secret, encryption key), then serves every route.
//!
//! Env: `PORT` (3000),
//! `CANVAS_TEST_SERVER_MODE=1`, `ENCRYPTION_KEY` (`config/security.yml`),
//! `CANVAS_SESSION_SECRET` (else `settings.session_secret_key`, written when
//! missing, except in test mode), and the
//! database vars `canvas_db::DbConfig` reads.

use std::env;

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
    let app = canvas_server::boot().await?;
    // CANVAS_JOB_WORKER=0 serves web only, with jobs left to canvas-jobs
    let worker = env::var("CANVAS_JOB_WORKER").as_deref() != Ok("0");
    if !app.test_mode && worker {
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
