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
mod html_text;
pub mod i18n;
pub mod inflector;
pub mod inst_access;
pub mod master_courses;
pub mod page;
pub mod page_view;
mod policy_flags;
pub mod user_content;
mod notifications;
pub(crate) mod notifications_enrollment;
pub(crate) mod notifications_w21;
pub mod proxy;
pub mod redirect;
pub mod request_context;
pub mod remote_ip;
mod rescue;
pub mod ruby_uri;
mod route_actions;
mod routes;
pub mod security_yml;
pub mod session;
pub mod site_admin;
pub mod stringex;
mod session_sync;
mod shard;
mod throttle;
pub mod time_parse;
mod vault;
mod aws_sigv4;
mod dynamodb;
mod release_note;

use std::sync::Arc;

use axum::Router;
use canvas_core::cookie::CookieKey;
use canvas_db::Shards;

pub use auth::{Login, Real, Source};
pub use ctx::{Clock, Ctx, CtxError};

/// Boot-time state, fixed for the process's lifetime.
pub struct App {
    pub db: Shards,
    /// From `CANVAS_SESSION_SECRET` or `settings.session_secret_key`.
    pub cookie_key: CookieKey,
    pub encryption_keys: EncryptionKeys,
    /// Booted with `CANVAS_TEST_SERVER_MODE=1`: honor the `X-Canvas-Test-*` headers.
    pub test_mode: bool,
    pub upstream: proxy::Upstream,
    /// `Feature.definitions`, loaded at boot.
    pub flags: canvas_flags::Registry,
}

/// `security.yml`'s `encryption_key`, then any previous keys. Never empty:
/// Rails aborts its boot without the key (`validate_encryption_key` in
/// `config/initializers/canvas_security.rb`), and so does `canvas-server`.
pub struct EncryptionKeys(Vec<String>);

impl EncryptionKeys {
    pub fn new(current: String, previous: Vec<String>) -> EncryptionKeys {
        EncryptionKeys(std::iter::once(current).chain(previous).collect())
    }

    /// `CanvasSecurity.encryption_key`.
    pub fn current(&self) -> &String {
        &self.0[0]
    }
}

impl std::ops::Deref for EncryptionKeys {
    type Target = [String];
    fn deref(&self) -> &[String] {
        &self.0
    }
}

pub type AppState = Arc<App>;

pub fn app(state: AppState) -> Router {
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
