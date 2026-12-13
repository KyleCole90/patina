//! Postgres access for the Canvas schema: the pool, shard routing, and one
//! module per table with its row struct and queries.

pub mod access_tokens;
pub mod misc_rows;
pub mod accessibility_scans;
pub mod accounts;
pub mod api_find;
pub mod accounts_rows;
pub mod unreg_a_rows;
pub mod accounts_roles_rows;
pub mod accounts_ext_rows;
pub mod asset_access;
pub mod module_events;
pub mod module_item_locks;
pub mod assignment_versions;
pub mod quiz_versions;
pub mod brand_configs_rows;
pub mod checkpoint_writes;
pub mod assignments_store;
pub mod assignments_submittable;
pub mod auditors;
pub mod audit_rows;
pub mod auth_admin_rows;
pub mod auth_rows;
pub mod bearer_tokens;
pub mod auth_error_reports;
pub mod auth_push;
pub mod auth_remember;
pub mod calendar_rows;
pub mod calendar_web_rows;
pub mod comm_channels_extra;
pub mod groups_web_rows;
pub mod undelete_rows;
pub mod calendar_feed_rows;
pub mod chrome_counts;
pub mod course_reports_rows;
pub mod courses_rows;
pub mod locks_rows;
pub mod password_reset_rows;
pub mod fuc_tail3_rows;
pub mod csp_tools;
pub mod lti_gates_rows;
pub mod lti_reg_rows;
pub mod courses_self_enroll;
pub mod courses_settings_rows;
pub mod dashboard_rows;
pub mod conference_join_rows;
pub mod canvadoc_rows;
pub mod config;
pub mod llm_rows;
pub mod developer_keys;
pub mod dev_keys_lti;
pub mod dev_keys_store;
pub mod discussions_anon;
pub mod discussions_store;
pub mod discussions_dup_rows;
pub mod discussions_uploads;
pub mod enrollment_state_rows;
pub mod enrollments_store;
pub mod eportfolios;
pub mod feature_flag_writes;
pub mod feature_flags;
pub mod files_store;
pub mod files_groups_rows;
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
pub mod graphql_w17_discussions;
pub mod graphql_wave10;
pub mod graphql_people;
pub mod groups_collab_store;
pub mod google_drive_rows;
pub mod inbox_store;
pub mod k5_rows;
pub mod pg_raw;
pub mod pg_error;
pub mod submission_plagiarism;
pub mod tool_proxy_update;
pub mod master_courses;
pub mod module_course_paces;
pub mod modules_rows;
pub mod assignment_slm;
pub mod modules_html_rows;
pub mod nav_tabs;
pub mod notifications;
pub mod confirmations_store;
pub mod outcomes_rubrics_rows;
pub mod outcomes_rubrics_writes;
pub mod rubric_assessments_extra;
pub mod outcomes_html_extra;
pub mod rubrics_upload_tail;
pub mod pages_store;
pub mod user_content_store;
pub mod page_env_store;
pub mod page_views;
pub mod query_time;
pub mod page_locale;
pub mod pacing_rows;
pub mod blackout_dates_rows;
pub mod polls_ai;
pub mod pseudonyms;
pub mod recent_activity;
pub mod public_feeds_rows;
pub mod registration_rows;
pub mod serializer_rows;
pub mod serializer_course_rows;
pub mod serializer_assignment_rows;
pub mod settings;
pub mod request_throttle;
pub mod sis_jobs_rows;
pub mod speedgrader_rows;
pub mod submissions_checkpoints;
pub mod submissions_grading;
pub mod submission_comment_files;
pub mod submissions_rows;
pub mod turnitin_rows;
mod shards;
pub mod unported;
pub mod users;
pub mod users_profile_form;
pub mod users_file_access;
pub mod users_rows;
pub mod users_merge_enrollments;
pub mod gradebook_rows;
pub mod graphql_tuning;
pub mod gradebook_rubrics_rows;
pub mod grade_calculator;
pub mod score_statistics;
pub mod submission_callbacks;
pub mod lti13_launch;
pub mod lti_ags;
pub mod lti13_resource_links;
pub mod lti13_sourcedid;
pub mod lti_grade_passback;
pub mod lti_rows;
pub mod lti_tii_rows;
pub mod migrations_rows;
pub mod quizzes_store;

pub use config::DbConfig;
pub use shards::{Shard, Shards, default_shard_id};
pub use sqlx::{Error, PgPool};
pub use sqlx::PgConnection;

/// Ruby String#unicode_normalize(:nfc), using PostgreSQL's Unicode tables.
pub async fn normalize_nfc(pool: &PgPool, text: &str) -> Result<String, sqlx::Error> {
    sqlx::query_scalar("SELECT normalize($1, NFC)")
        .bind(text)
        .fetch_one(pool)
        .await
}

/// `connection.verify!`: one round trip.
pub async fn ping(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT 1").execute(pool).await.map(drop)
}
pub mod blueprint_ui;
pub mod graphql_w12_outcomes;
pub mod graphql_w12_writes;
pub mod graphql_w12_inbox;
pub mod graphql_reads;
pub mod graphql_notif_prefs;
pub mod notify_store;
pub mod observer_grade_alerts;
pub mod media_services_rows;
pub mod conference_extra_rows;
pub mod media_objects_rows;
pub mod users_destroy_rows;
pub mod files_reorder_rows;
pub mod respondus_rows;
pub mod notify_w21_rows;
