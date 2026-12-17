//! `POST /rust_test/run_jobs`, the Rust half of the spec harness's
//! `run_jobs` (rust/docs/test-mode-contract.md): drain Rust's job queue at
//! the request's clock and answer how many jobs ran. Test mode only; outside
//! it there is no such route.

use axum::Router;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;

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
    let http_cb = parts
        .headers
        .get("x-canvas-test-http-callback")
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let clock = match Ctx::build(&app, &parts).await {
        Ok(ctx) => ctx.clock,
        Err(e) => return e.into_response(),
    };
    let now = move || clock.now_naive();
    let env = canvas_jobs::worker::Env { pool: app.db.default_pool(), flags: &app.flags, local: true, now: &now };
    match canvas_web_core::canvas_http::with_test_http_callback(
        http_cb,
        canvas_jobs::worker::drain(&env, "spec run_jobs"),
    )
    .await
    {
        Ok(ran) => (StatusCode::OK, [("content-type", "application/json")], format!("{{\"ran\":{ran}}}")).into_response(),
        Err(e) => {
            tracing::error!("run_jobs: {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}
