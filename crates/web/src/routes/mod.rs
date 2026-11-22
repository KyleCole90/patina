//! The Rust-handled routes. A path listed here with a method it doesn't
//! handle still goes to Rails, so a route only takes what it ports.

mod health;

use axum::Router;
use axum::routing::{MethodRouter, get};

use crate::{AppState, proxy};

pub fn table() -> Router<AppState> {
    Router::new().route("/health_check", ported(get(health::check)))
}

fn ported(route: MethodRouter<AppState>) -> MethodRouter<AppState> {
    route.fallback(proxy::forward)
}
