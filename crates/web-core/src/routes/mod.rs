//! The Rust-handled routes. A path listed here with a method it doesn't
//! handle still goes to Rails, so a route only takes what it ports.

pub mod accessibility;
pub mod accounts;
pub mod assignments;
pub mod calendar;
pub mod auth;
pub mod chrome;
pub mod courses;
pub mod dashboard;
pub mod context_pages;
pub mod dev_keys;
pub mod discussions;
pub mod enrollments;
pub mod eportfolios;
pub mod feature_flags;
pub mod files;
pub use files::kaltura_config;
pub mod grading_config;
pub mod graphql;
pub mod groups_collab;
pub mod inbox;
pub mod modules;
pub mod outcomes_rubrics;
pub mod pages;
pub mod pacing;
pub mod grading_content;
pub mod polls_ai;
pub mod profile;
pub mod sis_jobs;
pub mod speedgrader;
pub mod submissions;
pub mod users;
pub mod quizzes;
pub mod respondus;
pub mod security;
pub mod migrations;
pub mod lti;
pub mod gradebook;
pub mod raw_request;
pub mod misc;
pub use misc::has_session_cookie;
pub mod gated;
pub use gated::{career_redirect, show_career_switch};
pub use files::{MODULE_GATED_ATTACHMENT, attachment_json_raises, attachment_json_unported, module_gate_locks};
use axum::routing::MethodRouter;

use crate::{AppState, proxy};

pub fn ported(route: MethodRouter<AppState>) -> MethodRouter<AppState> {
    route.fallback(proxy::forward)
}

/// The route table. canvas-web's `app()` sets it: `api::reroute` needs it,
/// but the area crates that build it depend on this crate.
pub static TABLE: std::sync::OnceLock<fn() -> axum::Router<crate::AppState>> = std::sync::OnceLock::new();
