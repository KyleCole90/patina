//! The Rust-handled routes. A path listed here with a method it doesn't
//! handle still goes to Rails, so a route only takes what it ports.

pub(crate) mod accessibility;
mod action_not_found;
mod block_editor_templates;
mod accounts;
mod assignments;
pub(crate) mod calendar;
mod audit;
pub(crate) mod auth;
pub(crate) mod chrome;
mod courses;
mod dashboard;
mod context_pages;
pub(crate) mod dev_keys;
pub(crate) mod discussions;
mod enrollments;
mod eportfolios;
mod feature_flags;
mod files;
pub(crate) use files::kaltura_config;
mod grading_config;
mod graphql;
pub(crate) mod groups_collab;
mod health;
mod inbox;
mod info;
mod jobs;
mod k5_subject;
mod modules;
mod outcomes_rubrics;
mod pages;
mod page_views;
mod pacing;
mod grading_content;
mod polls_ai;
mod profile;
mod sis_jobs;
pub(crate) mod speedgrader;
mod submissions;
pub(crate) mod users;
mod quizzes;
pub(crate) mod respondus;
mod registration;
pub(crate) mod security;
mod release_notes;
mod migrations;
pub(crate) mod lti;
mod gradebook;
pub(crate) mod raw_request;
mod microfrontends;
mod misc;
pub(crate) use misc::has_session_cookie;
mod bookmarks;
mod gated;
pub(crate) use gated::{career_redirect, show_career_switch};
pub(crate) use files::{MODULE_GATED_ATTACHMENT, attachment_json_raises, attachment_json_unported, module_gate_locks};

use axum::Router;
use axum::routing::{MethodRouter, get};

use crate::{AppState, proxy};

pub fn table() -> Router<AppState> {
    use feature_flags as ff;
    Router::new()
        .route("/health_check", ported(get(health::check)))
        .route("/profile/communication", ported(get(profile::communication)))
        .route("/account_notifications", ported(get(profile::past_global_announcements)))
        .route("/api/v1/accounts/{account_id}/features", ported(get(ff::account_index)))
        .route("/api/v1/courses/{course_id}/features", ported(get(ff::course_index)))
        .route("/api/v1/users/{user_id}/features", ported(get(ff::user_index)))
        .route("/api/v1/accounts/{account_id}/features/enabled", ported(get(ff::account_enabled)))
        .route("/api/v1/courses/{course_id}/features/enabled", ported(get(ff::course_enabled)))
        .route("/api/v1/users/{user_id}/features/enabled", ported(get(ff::user_enabled)))
        .route("/api/v1/accounts/{account_id}/features/flags/{feature}", ported(get(ff::account_show)))
        .route("/api/v1/courses/{course_id}/features/flags/{feature}", ported(get(ff::course_show)))
        .route("/api/v1/users/{user_id}/features/flags/{feature}", ported(get(ff::user_show)))
        .merge(chrome::routes())
        .merge(action_not_found::routes())
        .merge(block_editor_templates::routes())
        .merge(calendar::routes())
        .merge(courses::routes())
        .merge(dashboard::routes())
        .merge(enrollments::routes())
        .merge(context_pages::routes())
        .merge(grading_config::routes())
        .merge(graphql::routes())
        .merge(groups_collab::routes())
        .merge(dev_keys::routes())
        .merge(discussions::routes())
        .merge(eportfolios::routes())
        .merge(inbox::routes())
        .merge(info::routes())
        .merge(accessibility::routes())
        .merge(accounts::routes())
        .merge(assignments::routes())
        .merge(audit::routes())
        .merge(auth::routes())
        .merge(ff::routes())
        .merge(files::routes())
        .merge(jobs::routes())
        .merge(modules::routes())
        .merge(outcomes_rubrics::routes())
        .merge(pages::routes())
        .merge(page_views::routes())
        .merge(pacing::routes())
        .merge(grading_content::routes())
        .merge(sis_jobs::routes())
        .merge(speedgrader::routes())
        .merge(submissions::routes())
        .merge(polls_ai::routes())
        .merge(users::routes())
        .merge(quizzes::routes())
        .merge(registration::routes())
        .merge(security::routes())
        .merge(release_notes::routes())
        .merge(migrations::routes())
        .merge(lti::routes())
        .merge(gradebook::routes())
        .merge(microfrontends::routes())
        .merge(misc::routes())
        .merge(bookmarks::routes())
        .merge(gated::routes())
        .merge(respondus::routes())
}

pub(crate) fn ported(route: MethodRouter<AppState>) -> MethodRouter<AppState> {
    route.fallback(proxy::forward)
}

#[cfg(test)]
mod table_tests {
    /// axum panics while building the table when two groups register the
    /// same path (both with a fallback) or the same path with different
    /// parameter names. This runs that build so `cargo test` catches it
    /// instead of every slot's Rust server dying at boot.
    #[test]
    fn route_table_builds() {
        let _ = super::table();
    }
}
