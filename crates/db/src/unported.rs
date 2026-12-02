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
    user_preference_values_besides(pool, user_id, false).await
}

/// [`user_preference_values`], also allowing `course_nicknames` rows for
/// pages that read them.
pub async fn user_preference_values_besides(pool: &PgPool, user_id: i64, nicknames: bool) -> Result<bool, sqlx::Error> {
    let sql = USER_PREFERENCE_VALUES_SQL.replace(
        "'unread_submission_annotations',",
        if nicknames { "'unread_submission_annotations', 'course_nicknames'," } else { "'unread_submission_annotations'," },
    );
    exists(pool, &sql, Some(user_id)).await
}

const USER_PREFERENCE_VALUES_SQL: &str = "SELECT EXISTS (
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
                'unread_submission_annotations', 'unread_rubric_comments',
                'module_links_default_new_tab', 'new_user_tutorial_statuses', 'visited_tabs'
              )
        )";

/// Whether any of `start` accounts, or an ancestor of one, is a K5 account:
/// it has an `enable_as_k5_account` setting (any value, so inherited and
/// disabled ones count) or a root account lists it in `k5_accounts`.
/// A superset of `K5::UserService` and `Course#elementary_enabled?`.
async fn k5_chain(pool: &PgPool, start: &str, id: i64) -> Result<bool, sqlx::Error> {
    let sql = format!(
        r"WITH RECURSIVE k5 AS (
            SELECT id FROM public.accounts WHERE settings LIKE '%enable_as_k5_account%'
            UNION
            SELECT m[1]::bigint FROM public.accounts a,
              regexp_matches(substring(a.settings FROM E'k5_accounts:\n((?:- [0-9]+\n)+)'), '- ([0-9]+)', 'g') m
            WHERE a.settings LIKE E'%k5_accounts:\n- %'
          ),
          start AS ({start}),
          chain AS (
            SELECT id FROM start
            UNION
            SELECT a.parent_account_id FROM public.accounts a JOIN chain ON a.id = chain.id
            WHERE a.parent_account_id IS NOT NULL
          )
          SELECT EXISTS (SELECT 1 FROM chain JOIN k5 USING (id))"
    );
    exists(pool, &sql, Some(id)).await
}

/// `K5::UserService#k5_user?` could be true: an enrollment (any state) or
/// account user of `user_id` sits under a K5 account.
pub async fn k5_user_association(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    k5_chain(
        pool,
        "SELECT c.account_id AS id FROM public.enrollments e JOIN public.courses c ON c.id = e.course_id WHERE e.user_id = $1
         UNION SELECT account_id FROM public.account_users WHERE user_id = $1",
        user_id,
    )
    .await
}

/// `Course#elementary_enabled?` or `use_classic_font_in_k5?` could be true.
pub async fn k5_course(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    k5_chain(pool, "SELECT account_id AS id FROM public.courses WHERE id = $1", course_id).await
}

/// `tab_configuration` of each course in
/// `Course.where(id: user.enrollments.active_by_date.select(:course_id), homeroom_course: false)`
/// (the K-5 dashboard's `HIDE_K5_DASHBOARD_GRADES_TAB`).
pub async fn k5_active_course_tab_configs(pool: &PgPool, user_id: i64) -> Result<Vec<Option<String>>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT c.tab_configuration FROM public.courses c
         WHERE NOT c.homeroom_course AND c.id IN (
           SELECT e.course_id FROM public.enrollments e
           JOIN public.enrollment_states es ON es.enrollment_id = e.id
           WHERE e.user_id = $1 AND es.state = 'active')",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}
