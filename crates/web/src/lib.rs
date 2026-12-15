//! The axum app. Routes in `routes::table` are served here; every other
//! request goes to Rails through `proxy`, unchanged.

pub use canvas_web_core::*;

mod routes;

use axum::Router;

pub fn app(state: AppState) -> Router {
    let _ = canvas_web_core::routes::TABLE.set(routes::table);
    if state.test_mode {
        canvas_serializers::account::use_utc_default_time_zone();
    }
    routes::table()
        .fallback(proxy::unmatched)
        .layer(axum::middleware::from_fn_with_state(state.clone(), page_view::layer))
        .layer(axum::middleware::from_fn_with_state(state.clone(), activity::layer))
        .layer(axum::middleware::from_fn_with_state(state.clone(), conditional::layer))
        .layer(axum::middleware::from_fn_with_state(state.clone(), session_sync::layer))
        .layer(axum::middleware::from_fn_with_state(state.clone(), throttle::layer))
        .layer(axum::middleware::from_fn_with_state(state.clone(), request_context::layer))
        .layer(axum::middleware::from_fn_with_state(state.clone(), shard::layer))
        .with_state(state)
}
