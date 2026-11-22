use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;

use crate::AppState;

/// `InfoController#health_check`: 200 "canvas ok" once the database answers.
pub async fn check(State(app): State<AppState>) -> impl IntoResponse {
    match canvas_db::ping(app.db.default_pool()).await {
        Ok(()) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            "canvas ok",
        )
            .into_response(),
        Err(e) => {
            tracing::error!("health_check: {e}");
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        }
    }
}
