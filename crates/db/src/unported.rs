//! Presence checks for tables whose rows would change a page the port
//! renders but that it doesn't read yet. A handler that finds rows here
//! hands the request to Rails instead of rendering without them.

use chrono::NaiveDateTime;
use sqlx::PgPool;

async fn exists(pool: &PgPool, sql: &str, id: Option<i64>) -> Result<bool, sqlx::Error> {
    let q = sqlx::query_scalar(sql);
    match id {
        Some(id) => q.bind(id).fetch_one(pool).await,
        None => q.fetch_one(pool).await,
    }
}

/// `NavMenuLink` rows, which add user and course navigation tabs.
pub async fn nav_menu_links(pool: &PgPool) -> Result<bool, sqlx::Error> {
    exists(pool, "SELECT EXISTS (SELECT 1 FROM public.nav_menu_links)", None).await
}

/// Global announcements (`AccountNotification`).
pub async fn account_notifications(pool: &PgPool) -> Result<bool, sqlx::Error> {
    exists(pool, "SELECT EXISTS (SELECT 1 FROM public.account_notifications)", None).await
}

/// Group memberships that aren't deleted: the Groups nav link and
/// `current_active_groups?`.
pub async fn group_memberships(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    exists(
        pool,
        "SELECT EXISTS (SELECT 1 FROM public.group_memberships WHERE user_id = $1 AND workflow_state <> 'deleted')",
        Some(user_id),
    )
    .await
}

/// `User#current_active_groups?`: whether the user belongs to at least one
/// active collaborative group whose Course or Account context is available.
pub async fn has_current_active_groups(
    pool: &PgPool,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1
           FROM public.group_memberships gm
           JOIN public.groups g ON g.id = gm.group_id
           LEFT JOIN public.courses c ON g.context_type = 'Course' AND c.id = g.context_id
           LEFT JOIN public.enrollment_terms t ON t.id = c.enrollment_term_id
           LEFT JOIN public.accounts a ON g.context_type = 'Account' AND a.id = g.context_id
           WHERE gm.user_id = $1
             AND gm.workflow_state = 'accepted'
             AND g.non_collaborative = false
             AND g.workflow_state <> 'deleted'
             AND (
               (g.context_type = 'Account' AND a.id IS NOT NULL)
               OR (
                 g.context_type = 'Course'
                 AND c.id IS NOT NULL
                 AND c.workflow_state = 'available'
                 AND NOT (
                   CASE
                     WHEN c.restrict_enrollments_to_course_dates AND c.conclude_at IS NOT NULL THEN c.conclude_at < $2
                     WHEN t.end_at IS NOT NULL THEN t.end_at < $2
                     ELSE false
                   END
                 )
               )
             )
         )",
    )
    .bind(user_id)
    .bind(now)
    .fetch_one(pool)
    .await
}

/// Reads a scalar (`sub_key IS NULL`) `user_preference_values` row's raw YAML value.
pub async fn preference_value(
    pool: &PgPool,
    user_id: i64,
    key: &str,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT value FROM public.user_preference_values
         WHERE user_id = $1 AND key = $2 AND sub_key IS NULL
         LIMIT 1",
    )
    .bind(user_id)
    .bind(key)
    .fetch_optional(pool)
    .await
}

/// `user_preference_values` rows, which `get_preference` reads for keys
/// stored outside `users.preferences`. Keys that do not affect the shared
/// page layout shell are excluded.
pub async fn user_preference_values(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    exists(
        pool,
        "SELECT EXISTS (
            SELECT 1 FROM public.user_preference_values
            WHERE user_id = $1
              AND key NOT IN (
                'gradebook_version', 'gradebook_settings',
                'gradebook_column_order', 'gradebook_column_size',
                'course_grades_assignment_order',
                'selected_calendar_contexts', 'enabled_account_calendars',
                'account_calendar_events_seen', 'viewed_auto_subscribed_account_calendars',
                'files_ui_version', 'learning_mastery_gradebook_settings',
                'learner_dashboard_tab_selection', 'widget_dashboard_config',
                'educator_dashboard_config', 'custom_colors', 'dashboard_positions',
                'split_screen_view_deeply_nested_alert', 'send_scores_in_emails_override',
                'unread_submission_annotations', 'unread_rubric_comments'
              )
        )",
        Some(user_id),
    )
    .await
}
