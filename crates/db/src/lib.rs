//! Postgres access for the Canvas schema: the pool, shard routing, and one
//! module per table with its row struct and queries.

pub mod access_tokens;
pub mod accessibility_scans;
pub mod accounts;
pub mod api_find;
pub mod accounts_rows;
pub mod accounts_roles_rows;
pub mod accounts_ext_rows;
pub mod assignment_versions;
pub mod checkpoint_writes;
pub mod assignments_store;
pub mod auditors;
pub mod audit_rows;
pub mod auth_rows;
pub mod calendar_rows;
pub mod calendar_feed_rows;
pub mod chrome_counts;
pub mod courses_rows;
pub mod courses_self_enroll;
pub mod courses_settings_rows;
pub mod dashboard_rows;
pub mod config;
pub mod developer_keys;
pub mod dev_keys_store;
pub mod discussions_store;
pub mod enrollments_store;
pub mod eportfolios;
pub mod feature_flag_writes;
pub mod feature_flags;
pub mod files_store;
pub mod grants;
pub mod grading_config_rows;
pub mod graphql_rows;
pub mod graphql_modules_rows;
pub mod graphql_inbox_outcomes;
pub mod graphql_dashboard;
pub mod graphql_discussions;
pub mod graphql_grading;
pub mod graphql_wave6;
pub mod graphql_wave7;
pub mod graphql_wave10;
pub mod graphql_people;
pub mod groups_collab_store;
pub mod inbox_store;
pub mod k5_rows;
pub mod modules_rows;
pub mod modules_html_rows;
pub mod nav_tabs;
pub mod notifications;
pub mod outcomes_rubrics_rows;
pub mod outcomes_rubrics_writes;
pub mod pages_store;
pub mod user_content_store;
pub mod page_env_store;
pub mod page_views;
pub mod pacing_rows;
pub mod polls_ai;
pub mod pseudonyms;
pub mod recent_activity;
pub mod public_feeds_rows;
pub mod registration_rows;
pub mod serializer_rows;
pub mod serializer_course_rows;
pub mod serializer_assignment_rows;
pub mod settings;
pub mod sis_jobs_rows;
pub mod speedgrader_rows;
pub mod submissions_checkpoints;
pub mod submissions_grading;
pub mod submissions_rows;
mod shards;
pub mod unported;
pub mod users;
pub mod users_profile_form;
pub mod users_rows;
pub mod gradebook_rows;
pub mod gradebook_rubrics_rows;
pub mod grade_calculator;
pub mod lti_rows;
pub mod migrations_rows;
pub mod quizzes_store;

pub use config::DbConfig;
pub use shards::{Shard, Shards, default_shard_id};
pub use sqlx::{Error, PgPool};
pub use sqlx::PgConnection;

/// `connection.verify!`: one round trip.
pub async fn ping(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT 1").execute(pool).await.map(drop)
}
pub mod blueprint_ui;
pub mod graphql_w12_outcomes;
pub mod graphql_w12_writes;
pub mod graphql_w12_inbox;
pub mod graphql_reads;
pub mod notify_store;
