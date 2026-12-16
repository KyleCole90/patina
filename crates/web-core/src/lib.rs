//! The axum app. Routes in `routes::table` are served here; every other
//! request goes to Rails through `proxy`, unchanged.

pub mod after_write;
pub mod pg_classes;
pub mod api;
pub mod browser_support;
pub mod canvas_http;
pub mod activity;
pub mod auth;
pub mod conditional;
pub mod ctx;
pub mod dynamic_settings;
pub mod file_store;
pub mod html_text;
pub mod i18n;
pub mod inflector;
pub mod inst_access;
pub mod master_courses;
pub mod page;
pub mod page_view;
pub mod policy_flags;
pub mod user_content;
pub mod notifications;
pub mod notifications_enrollment;
pub mod notifications_w21;
pub mod proxy;
pub mod redirect;
pub mod request_context;
pub mod remote_ip;
pub mod rescue;
pub mod ruby_uri;
pub mod route_actions;
pub mod routes;
pub mod security_yml;
pub mod session;
pub mod site_admin;
pub mod stringex;
pub mod session_sync;
pub mod shard;
pub mod throttle;
pub mod time_parse;
pub mod vault;
pub mod aws_sigv4;
pub mod dynamodb;
pub mod release_note;

use std::sync::Arc;
use canvas_core::cookie::CookieKey;
use canvas_db::Shards;

pub use auth::{Login, Real, Source};
pub use ctx::{Clock, Ctx, CtxError};

/// Boot-time state, fixed for the process's lifetime.
#[derive(Clone)]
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
#[derive(Clone)]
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
