//! The Rust-handled routes. A path listed here with a method it doesn't
//! handle still goes to Rails, so a route only takes what it ports.

use canvas_web_core::routes::*;
use canvas_web_accounts::routes::{accounts, dev_keys, migrations, sis_jobs};
use canvas_web_assignments::routes::{assignments, grading_config, grading_content};
use canvas_web_auth::routes::{action_not_found, auth, bookmarks, chrome, feature_flags, gated, health, info, jobs, microfrontends, misc, registration, release_notes, security};
use canvas_web_courses::routes::{audit, block_editor_templates, context_pages, courses, enrollments};
use canvas_web_discussions::routes::{discussions};
use canvas_web_files::routes::{files};
use canvas_web_grading::routes::{gradebook, outcomes_rubrics};
use canvas_web_graphql::routes::{graphql};
use canvas_web_groups::routes::{calendar, groups_collab};
use canvas_web_lti::routes::{lti};
use canvas_web_modules::routes::{accessibility, modules, pacing, pages};
use canvas_web_quizzes::routes::{quizzes, respondus};
use canvas_web_submissions::routes::{eportfolios, polls_ai, speedgrader, submissions};
use canvas_web_users::routes::{dashboard, inbox, page_views, profile, users};

use axum::Router;
use axum::routing::get;

use crate::AppState;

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
