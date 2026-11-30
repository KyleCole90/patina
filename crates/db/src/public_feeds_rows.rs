//! `AnnouncementsController#public_feed`: the enrollment behind a feed code
//! and the course's latest published announcements.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

#[derive(Debug, Clone, FromRow)]
pub struct FeedEnrollment {
    pub user_id: i64,
    pub course_id: i64,
    pub course_name: Option<String>,
    pub course_workflow_state: String,
}

/// `Enrollment.where(uuid:).first` with its course.
pub async fn enrollment_by_uuid(pool: &PgPool, uuid: &str) -> Result<Option<FeedEnrollment>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.user_id, e.course_id, c.name AS course_name, c.workflow_state AS course_workflow_state
         FROM public.enrollments e JOIN public.courses c ON c.id = e.course_id
         WHERE e.uuid = $1 LIMIT 1",
    )
    .bind(uuid)
    .fetch_optional(pool)
    .await
}

#[derive(Debug, Clone, FromRow)]
pub struct FeedAnnouncement {
    pub id: i64,
    pub title: Option<String>,
    pub message: Option<String>,
    pub user_id: Option<i64>,
    pub author_name: Option<String>,
    pub author_exists: bool,
    pub is_section_specific: Option<bool>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

/// `@context.announcements.published.by_posted_at.limit(15)`.
pub async fn latest_announcements(pool: &PgPool, course_id: i64) -> Result<Vec<FeedAnnouncement>, sqlx::Error> {
    sqlx::query_as(
        "SELECT t.id, t.title, t.message, t.user_id, u.name AS author_name, (u.id IS NOT NULL) AS author_exists,
                t.is_section_specific, t.unlock_at, t.lock_at, t.created_at, t.updated_at
         FROM public.discussion_topics t LEFT JOIN public.users u ON u.id = t.user_id
         WHERE t.context_type = 'Course' AND t.context_id = $1 AND t.type = 'Announcement'
           AND t.workflow_state = 'active'
         ORDER BY COALESCE(t.unlock_at, t.delayed_post_at, t.posted_at, t.created_at) DESC, t.created_at DESC, t.id DESC
         LIMIT 15",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `PluginSetting.find_by_name(name)`: `(id, settings, disabled)`.
pub async fn plugin_setting_row(
    pool: &PgPool,
    name: &str,
) -> Result<Option<(i64, Option<String>, Option<bool>)>, sqlx::Error> {
    sqlx::query_as("SELECT id, settings, disabled FROM public.plugin_settings WHERE name = $1 LIMIT 1")
        .bind(name)
        .fetch_optional(pool)
        .await
}

