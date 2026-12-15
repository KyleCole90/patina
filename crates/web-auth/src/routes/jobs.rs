//! `POST /rust_test/run_jobs`, the Rust half of the spec harness's
//! `run_jobs` (rust/docs/test-mode-contract.md): drain Rust's job queue at
//! the request's clock and answer how many jobs ran. Test mode only; outside
//! it the path goes to Rails, which has no such route.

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
        return crate::proxy::forward(State(app), req).await.into_response();
    }
    let (parts, _) = req.into_parts();
    let clock = match Ctx::build(&app, &parts).await {
        Ok(ctx) => ctx.clock,
        Err(e) => return e.into_response(),
    };
    let now = move || clock.now_naive();
    let env = canvas_jobs::worker::Env { pool: app.db.default_pool(), flags: &app.flags, local: true, now: &now };
    match canvas_jobs::worker::drain(&env, "spec run_jobs").await {
        Ok(ran) => (StatusCode::OK, [("content-type", "application/json")], format!("{{\"ran\":{ran}}}")).into_response(),
        Err(e) => {
            tracing::error!("run_jobs: {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}
