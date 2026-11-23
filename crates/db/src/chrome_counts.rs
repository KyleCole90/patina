//! The counters the page chrome polls (route group `chrome`):
//! `users.unread_conversations_count`, a user's unread received content
//! shares, and the two halves of `User#fake_student?`.

use sqlx::PgPool;

/// `users.unread_conversations_count`; `None` for a NULL column.
pub async fn unread_conversations(pool: &PgPool, user_id: i64) -> Result<Option<i32>, sqlx::Error> {
    sqlx::query_scalar("SELECT unread_conversations_count FROM public.users WHERE id = $1")
        .bind(user_id)
        .fetch_one(pool)
        .await
}

/// `user.received_content_shares.where(read_state: "unread").count`.
pub async fn unread_received_shares(pool: &PgPool, user_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM public.content_shares
         WHERE type = 'ReceivedContentShare' AND user_id = $1 AND read_state = 'unread'",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `users.preferences` (Psych YAML), and whether the user has a
/// `StudentViewEnrollment`: `fake_student?` needs the `:fake_student`
/// preference and the enrollment.
pub async fn fake_student_facts(
    pool: &PgPool,
    user_id: i64,
) -> Result<(Option<String>, bool), sqlx::Error> {
    sqlx::query_as(
        "SELECT preferences, EXISTS (SELECT 1 FROM public.enrollments
           WHERE user_id = u.id AND type = 'StudentViewEnrollment')
         FROM public.users u WHERE id = $1",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Whether `User#roles(root)` has `student`: an active student or student
/// view enrollment in the root account.
pub async fn student_in_root(pool: &PgPool, user_id: i64, root_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.enrollments
           WHERE user_id = $1 AND root_account_id = $2 AND workflow_state = 'active'
             AND type IN ('StudentEnrollment', 'StudentViewEnrollment'))",
    )
    .bind(user_id)
    .bind(root_id)
    .fetch_one(pool)
    .await
}

/// Facts for `User#roles(root_account)`: distinct active enrollment types in
/// `root_id`, plus whether the user has any active `account_users` in `root_id`
/// (or its sub-accounts / site_admin), and whether any is a root/site admin.
pub async fn user_roles_facts(
    pool: &PgPool,
    user_id: i64,
    root_id: i64,
    site_admin_id: Option<i64>,
) -> Result<(Vec<String>, bool, bool), sqlx::Error> {
    let types: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT type FROM public.enrollments
         WHERE user_id = $1 AND root_account_id = $2 AND workflow_state = 'active'",
    )
    .bind(user_id)
    .bind(root_id)
    .fetch_all(pool)
    .await?;
    let account_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT au.account_id FROM public.account_users au
           JOIN public.accounts a ON a.id = au.account_id
         WHERE au.user_id = $1 AND au.workflow_state = 'active'
           AND (au.account_id = $2 OR a.root_account_id = $2 OR ($3::bigint IS NOT NULL AND au.account_id = $3))",
    )
    .bind(user_id)
    .bind(root_id)
    .bind(site_admin_id)
    .fetch_all(pool)
    .await?;
    let is_admin = !account_ids.is_empty();
    let is_root_admin = account_ids.iter().any(|&a| a == root_id || Some(a) == site_admin_id);
    Ok((types, is_admin, is_root_admin))
}

/// Primary email of a user (`user.email`), for `ErrorReport#guess_email`.
pub async fn user_email(pool: &PgPool, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT path FROM public.communication_channels
         WHERE user_id = $1 AND path_type = 'email' AND workflow_state IN ('active', 'unconfirmed')
         ORDER BY position ASC, id ASC LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// Columns inserted by `ErrorsController#create`.
#[derive(Debug)]
pub struct NewErrorReport<'a> {
    pub subject: Option<&'a str>,
    pub comments: Option<&'a str>,
    pub email: Option<&'a str>,
    pub url: Option<&'a str>,
    pub message: Option<&'a str>,
    pub category: Option<&'a str>,
    pub backtrace: &'a str,
    pub user_agent: Option<&'a str>,
    pub request_method: Option<&'a str>,
    pub http_env: &'a str,
    pub data: &'a str,
    pub request_context_id: &'a str,
    pub user_id: Option<i64>,
    pub account_id: i64,
    pub during_tests: bool,
}

pub async fn insert_error_report(
    pool: &PgPool,
    r: &NewErrorReport<'_>,
    now: chrono::NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO public.error_reports
           (subject, comments, email, url, message, category, backtrace, user_agent,
            request_method, http_env, data, request_context_id, user_id, account_id,
            during_tests, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $16)
         RETURNING id",
    )
    .bind(r.subject)
    .bind(r.comments)
    .bind(r.email)
    .bind(r.url)
    .bind(r.message)
    .bind(r.category)
    .bind(r.backtrace)
    .bind(r.user_agent)
    .bind(r.request_method)
    .bind(r.http_env)
    .bind(r.data)
    .bind(r.request_context_id)
    .bind(r.user_id)
    .bind(r.account_id)
    .bind(r.during_tests)
    .bind(now)
    .fetch_one(pool)
    .await
}

/// True if any enabled `plugin_settings` row exists (e.g. ticketing plugins).
pub async fn any_enabled_plugin(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.plugin_settings WHERE NOT disabled)")
        .fetch_one(pool)
        .await
}

/// Active course existence check for `HorizonController#validate_course`.
pub async fn course_active(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.courses WHERE id = $1 AND workflow_state != 'deleted')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// True if a course has any active entities `HorizonService.validate_course_contents` inspects.
pub async fn horizon_has_entities(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.assignments WHERE context_type = 'Course' AND context_id = $1 AND workflow_state != 'deleted')
           OR EXISTS (SELECT 1 FROM public.groups WHERE context_type = 'Course' AND context_id = $1 AND workflow_state != 'deleted')
           OR EXISTS (SELECT 1 FROM public.discussion_topics WHERE context_type = 'Course' AND context_id = $1 AND workflow_state != 'deleted')
           OR EXISTS (SELECT 1 FROM public.quizzes WHERE context_type = 'Course' AND context_id = $1 AND workflow_state != 'deleted')
           OR EXISTS (SELECT 1 FROM public.collaborations WHERE context_type = 'Course' AND context_id = $1 AND workflow_state != 'deleted')
           OR EXISTS (SELECT 1 FROM public.learning_outcome_links WHERE context_type = 'Course' AND context_id = $1 AND workflow_state != 'deleted')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}
