//! What course and account navigation reads: the context rows, the LTI
//! tools that add tabs, whether a course has each kind of content, and the
//! course badge count the layout prints.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

/// The `courses` columns a course page shell reads.
#[derive(Clone, Debug, FromRow)]
pub struct NavCourse {
    pub id: i64,
    pub name: Option<String>,
    pub course_code: Option<String>,
    pub account_id: i64,
    pub root_account_id: i64,
    /// `serialize :tab_configuration`: a Psych YAML array of hashes.
    pub tab_configuration: Option<String>,
    pub time_zone: Option<String>,
    pub horizon_course: bool,
    pub homeroom_course: bool,
    pub template: bool,
    pub workflow_state: String,
    /// The term's name: `Default Term` hides the left side's subtitle.
    pub term_name: Option<String>,
}

pub async fn course(pool: &PgPool, id: i64) -> Result<Option<NavCourse>, sqlx::Error> {
    sqlx::query_as(
        "SELECT c.id, c.name, c.course_code, c.account_id, c.root_account_id, c.tab_configuration,
                c.time_zone, c.horizon_course, c.homeroom_course, c.template, c.workflow_state,
                t.name AS term_name
         FROM public.courses c LEFT JOIN public.enrollment_terms t ON t.id = c.enrollment_term_id
         WHERE c.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// The `accounts` columns an account page shell reads.
#[derive(Clone, Debug, FromRow)]
pub struct NavAccount {
    pub id: i64,
    pub name: Option<String>,
    pub parent_account_id: Option<i64>,
    pub root_account_id: Option<i64>,
    pub workflow_state: String,
    pub allow_sis_import: bool,
    pub default_time_zone: Option<String>,
}

pub async fn account(pool: &PgPool, id: i64) -> Result<Option<NavAccount>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, parent_account_id, root_account_id, workflow_state, allow_sis_import,
                default_time_zone
         FROM public.accounts WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// An active LTI tool (`ContextExternalTool.active`) with its placements.
#[derive(Clone, Debug, FromRow)]
pub struct NavTool {
    pub id: i64,
    pub context_type: String,
    pub context_id: i64,
    pub name: String,
    /// `serialize :settings`: Psych YAML (a HashWithIndifferentAccess).
    pub settings: Option<String>,
    pub lti_version: String,
    pub developer_key_id: Option<i64>,
    pub tool_id: Option<String>,
    pub placements: Vec<String>,
}

/// Every active tool, anywhere. A page reads them by context.
pub async fn active_tools(pool: &PgPool) -> Result<Vec<NavTool>, sqlx::Error> {
    sqlx::query_as(
        "SELECT t.id, t.context_type, t.context_id, t.name, t.settings, t.lti_version,
                t.developer_key_id, t.tool_id,
                COALESCE(array_agg(p.placement_type::text) FILTER (WHERE p.placement_type IS NOT NULL), '{}') AS placements
         FROM public.context_external_tools t
         LEFT JOIN public.context_external_tool_placements p ON p.context_external_tool_id = t.id
         WHERE t.workflow_state NOT IN ('deleted', 'disabled')
         GROUP BY t.id ORDER BY t.id",
    )
    .fetch_all(pool)
    .await
}

/// `Context#active_record_types` for the tabs a course can mark unused.
#[derive(Clone, Copy, Debug, Default, FromRow)]
pub struct CourseContent {
    pub files: bool,
    pub modules: bool,
    pub quizzes: bool,
    pub assignments: bool,
    pub pages: bool,
    pub announcements: bool,
    pub outcomes: bool,
    pub discussions: bool,
}

pub async fn course_content(pool: &PgPool, course: i64) -> Result<CourseContent, sqlx::Error> {
    sqlx::query_as(
        "SELECT
           EXISTS (SELECT 1 FROM public.attachments WHERE context_type = 'Course' AND context_id = $1 AND file_state = 'available') AS files,
           EXISTS (SELECT 1 FROM public.context_modules WHERE context_type = 'Course' AND context_id = $1 AND workflow_state = 'active') AS modules,
           (EXISTS (SELECT 1 FROM public.quizzes WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted')
            OR EXISTS (SELECT 1 FROM public.assignments a JOIN public.content_tags ct ON ct.context_type = 'Assignment' AND ct.context_id = a.id
                       JOIN public.context_external_tools t ON ct.content_type = 'ContextExternalTool' AND t.id = ct.content_id
                       WHERE a.context_type = 'Course' AND a.context_id = $1 AND a.workflow_state <> 'deleted'
                         AND a.submission_types = 'external_tool' AND t.tool_id = 'Quizzes 2')) AS quizzes,
           EXISTS (SELECT 1 FROM public.assignments WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted') AS assignments,
           EXISTS (SELECT 1 FROM public.wiki_pages WHERE context_type = 'Course' AND context_id = $1 AND workflow_state = 'active') AS pages,
           EXISTS (SELECT 1 FROM public.discussion_topics WHERE context_type = 'Course' AND context_id = $1 AND type = 'Announcement' AND workflow_state <> 'deleted') AS announcements,
           EXISTS (SELECT 1 FROM public.content_tags ct JOIN public.learning_outcomes o ON o.id = ct.content_id WHERE ct.context_type = 'Course' AND ct.context_id = $1 AND ct.tag_type = 'learning_outcome_association' AND ct.workflow_state <> 'deleted' AND ct.content_type = 'LearningOutcome') AS outcomes,
           EXISTS (SELECT 1 FROM public.discussion_topics WHERE context_type = 'Course' AND context_id = $1 AND type IS NULL AND workflow_state <> 'deleted') AS discussions",
    )
    .bind(course)
    .fetch_one(pool)
    .await
}

/// `associated_courses.not_deleted.any?` for an account.
pub async fn account_has_courses(pool: &PgPool, account: i64, root: bool) -> Result<bool, sqlx::Error> {
    let sql = if root {
        "SELECT EXISTS (SELECT 1 FROM public.courses WHERE root_account_id = $1 AND workflow_state <> 'deleted')"
    } else {
        "SELECT EXISTS (SELECT 1 FROM public.courses c WHERE c.workflow_state <> 'deleted' AND EXISTS
           (SELECT 1 FROM public.course_account_associations a
            WHERE a.course_id = c.id AND a.account_id = $1 AND a.course_section_id IS NULL))"
    };
    sqlx::query_scalar(sql).bind(account).fetch_one(pool).await
}

/// A user's `Submission` `ContentParticipationCount` in a course.
#[derive(Clone, Copy, Debug, FromRow)]
pub struct BadgeCount {
    pub unread_count: i32,
    pub updated_at: NaiveDateTime,
}

pub async fn badge_count(pool: &PgPool, course: i64, user: i64) -> Result<Option<BadgeCount>, sqlx::Error> {
    sqlx::query_as(
        "SELECT unread_count, updated_at FROM public.content_participation_counts
         WHERE context_type = 'Course' AND context_id = $1 AND user_id = $2 AND content_type = 'Submission'
         ORDER BY id LIMIT 1",
    )
    .bind(course)
    .bind(user)
    .fetch_optional(pool)
    .await
}

/// `ContentParticipationCount.create_or_update` for a user who isn't a
/// student in the course: a new row with no unread submissions.
pub async fn create_badge_count(
    pool: &PgPool,
    course: i64,
    user: i64,
    root_account: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO public.content_participation_counts
           (content_type, context_type, context_id, user_id, unread_count, created_at, updated_at, root_account_id)
         VALUES ('Submission', 'Course', $1, $2, 0, $3, $3, $4)",
    )
    .bind(course)
    .bind(user)
    .bind(now)
    .bind(root_account)
    .execute(pool)
    .await
    .map(drop)
}

/// LTI 2 message handlers (`Lti::MessageHandler.lti_apps_tabs`) or an
/// enabled plugin setting (web conferences, collaborations): tabs the port
/// doesn't build.
pub async fn unported_tab_sources(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.lti_message_handlers)
             OR EXISTS (SELECT 1 FROM public.plugin_settings WHERE disabled IS NOT TRUE)",
    )
    .fetch_one(pool)
    .await
}

/// `Course#exceeds_accessibility_scan_limit?`'s total: pages, scannable
/// assignments, discussions and announcements.
pub async fn accessibility_resource_count(pool: &PgPool, course: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT
           (SELECT count(*) FROM public.wiki_pages WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted')
         + (SELECT count(*) FROM public.assignments a WHERE a.context_type = 'Course' AND a.context_id = $1
              AND a.workflow_state <> 'deleted' AND a.submission_types <> 'online_quiz'
              AND NOT EXISTS (SELECT 1 FROM public.content_tags ct JOIN public.context_external_tools t
                                ON ct.content_type = 'ContextExternalTool' AND t.id = ct.content_id
                              WHERE ct.context_type = 'Assignment' AND ct.context_id = a.id AND t.tool_id = 'Quizzes 2'))
         + (SELECT count(*) FROM public.discussion_topics WHERE context_type = 'Course' AND context_id = $1
              AND workflow_state <> 'deleted' AND type IS NULL AND assignment_id IS NULL)
         + (SELECT count(*) FROM public.discussion_topics WHERE context_type = 'Course' AND context_id = $1
              AND workflow_state <> 'deleted' AND type = 'Announcement')",
    )
    .bind(course)
    .fetch_one(pool)
    .await
}
