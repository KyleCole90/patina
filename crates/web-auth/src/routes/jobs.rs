//! `POST /rust_test/run_jobs`, the Rust half of the spec harness's
//! `run_jobs` (rust/docs/test-mode-contract.md): drain Rust's job queue at
//! the request's clock and answer how many jobs ran. Test mode only; outside
//! it there is no such route.

use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use serde_json::json;

use crate::AppState;
use crate::ctx::Ctx;

pub fn routes() -> Router<AppState> {
    Router::new().route("/rust_test/run_jobs", super::ported(post(run_jobs)))
}

async fn run_jobs(State(app): State<AppState>, req: Request) -> Response {
    if !app.test_mode {
        return crate::routes::chrome::routing_not_found_route(State(app), req).await;
    }
    let (parts, _) = req.into_parts();
    let header = |name: &str| {
        parts
            .headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    let http_cb = header("x-canvas-test-http-callback").filter(|s| !s.is_empty());
    let jobs_only = header("x-canvas-rust-jobs-only").as_deref() == Some("1")
        || std::env::var("CANVAS_RUST_JOBS_ONLY").as_deref() == Ok("1");
    let fail_job_tag = header("x-canvas-test-fail-job").and_then(|v| {
        let (tag, msg) = v.split_once('|').unwrap_or((v.as_str(), "simulated failure"));
        (!tag.is_empty()).then(|| (tag.to_owned(), msg.to_owned()))
    });
    let hooks = Arc::new(canvas_jobs::worker::TestHooks {
        job_id_override: header("x-canvas-test-job-id").and_then(|v| v.parse::<i64>().ok()),
        fail_progress_complete: header("x-canvas-test-fail-progress-complete"),
        fail_job_tag,
        ..Default::default()
    });
    let clock = match Ctx::build(&app, &parts).await {
        Ok(ctx) => ctx.clock,
        Err(e) => return e.into_response(),
    };
    let now = move || clock.now_naive();
    let env = canvas_jobs::worker::Env { pool: app.db.default_pool(), flags: &app.flags, local: true, now: &now };
    let ran = canvas_web_core::canvas_http::with_test_http_callback(
        http_cb,
        canvas_jobs::worker::with_test_hooks(hooks.clone(), async {
            if jobs_only {
                canvas_jobs::worker::drain_all(&env, "spec run_jobs").await
            } else {
                canvas_jobs::worker::drain(&env, "spec run_jobs").await
            }
        }),
    )
    .await;
    match ran {
        Ok(ran) => {
            let statsd = hooks.statsd.lock().map(|g| g.clone()).unwrap_or_default();
            let body = json!({ "ran": ran, "statsd": statsd }).to_string();
            (StatusCode::OK, [("content-type", "application/json")], body).into_response()
        }
        Err(e) => {
            tracing::error!("run_jobs: {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}
