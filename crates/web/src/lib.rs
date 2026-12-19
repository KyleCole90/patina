//! The axum app, including static files and routing errors.

pub use canvas_web_core::*;

mod routes;
pub mod cartridge;
pub mod job_handlers;

use axum::Router;

/// Defaults the Rails test harness sets (`rails_test_mode.rb`).
pub fn use_test_mode_defaults() {
    canvas_serializers::account::use_utc_default_time_zone();
}

pub fn app(state: AppState) -> Router {
    let _ = canvas_web_core::routes::TABLE.set(routes::table);
    if state.test_mode {
        use_test_mode_defaults();
    }
    routes::table()
        .fallback(proxy::unmatched)
        .layer(axum::middleware::from_fn_with_state(state.clone(), page_view::layer))
        .layer(axum::middleware::from_fn_with_state(state.clone(), activity::layer))
        .layer(axum::middleware::from_fn_with_state(state.clone(), conditional::layer))
        .layer(axum::middleware::from_fn_with_state(state.clone(), session_sync::layer))
        .layer(axum::middleware::from_fn_with_state(state.clone(), throttle::layer))
        .layer(axum::middleware::from_fn_with_state(state.clone(), request_context::layer))
        .layer(axum::middleware::from_fn_with_state(state.clone(), proxy::static_files::layer))
        .with_state(state)
}
