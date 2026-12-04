//! The axum app. Routes in `routes::table` are served here; every other
//! request goes to Rails through `proxy`, unchanged.

mod after_write;
mod pg_classes;
pub mod api;
mod browser_support;
mod canvas_http;
mod activity;
mod auth;
mod conditional;
pub mod ctx;
pub mod dynamic_settings;
pub mod file_store;
pub mod i18n;
pub mod inst_access;
pub mod master_courses;
pub mod page;
pub mod page_view;
mod policy_flags;
pub mod user_content;
mod notifications;
pub mod proxy;
pub mod redirect;
pub mod request_context;
pub mod remote_ip;
mod rescue;
mod route_actions;
mod routes;
pub mod session;
pub mod site_admin;
mod session_sync;
mod throttle;
pub mod time_parse;

use std::sync::Arc;

use axum::Router;
use canvas_core::cookie::CookieKey;
use canvas_db::Shards;

pub use auth::{Login, Real, Source};
pub use ctx::{Clock, Ctx, CtxError};

/// Boot-time state, fixed for the process's lifetime.
pub struct App {
    pub db: Shards,
    /// From `CANVAS_SESSION_SECRET` or `settings.session_secret_key`. `None` means no session can be read.
    pub cookie_key: Option<CookieKey>,
    /// `security.yml` `encryption_key`, then any previous keys.
    pub encryption_keys: Vec<String>,
    /// Booted with `CANVAS_TEST_SERVER_MODE=1`: honor the `X-Canvas-Test-*` headers.
    pub test_mode: bool,
    pub upstream: proxy::Upstream,
    /// `Feature.definitions`, loaded at boot.
    pub flags: canvas_flags::Registry,
}

pub type AppState = Arc<App>;

pub fn app(state: AppState) -> Router {
    if state.test_mode {
        canvas_serializers::account::use_utc_default_time_zone();
    }
    routes::table()
        .fallback(proxy::forward)
        .layer(axum::middleware::from_fn_with_state(state.clone(), page_view::layer))
        .layer(axum::middleware::from_fn_with_state(state.clone(), activity::layer))
        .layer(axum::middleware::from_fn_with_state(state.clone(), conditional::layer))
        .layer(axum::middleware::from_fn_with_state(state.clone(), session_sync::layer))
        .layer(axum::middleware::from_fn_with_state(state.clone(), throttle::layer))
        .layer(axum::middleware::from_fn_with_state(state.clone(), request_context::layer))
        .with_state(state)
}
