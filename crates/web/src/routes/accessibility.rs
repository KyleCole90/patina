//! Route group `accessibility` (rust/docs/route-groups.md). Owned by one worker.

use axum::Router;

use crate::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
}
