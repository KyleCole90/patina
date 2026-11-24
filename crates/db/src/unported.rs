//! Presence checks for tables whose rows would change a page the port
//! renders but that it doesn't read yet. A handler that finds rows here
//! hands the request to Rails instead of rendering without them.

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

/// `user_preference_values` rows, which `get_preference` reads for keys
/// stored outside `users.preferences`. Gradebook preferences are read by
/// the gradebook routes and do not affect the shared page layout shell.
pub async fn user_preference_values(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    exists(
        pool,
        "SELECT EXISTS (
            SELECT 1 FROM public.user_preference_values
            WHERE user_id = $1
              AND key NOT IN (
                'gradebook_version', 'gradebook_settings',
                'gradebook_column_order', 'gradebook_column_size',
                'course_grades_assignment_order'
              )
        )",
        Some(user_id),
    )
    .await
}
