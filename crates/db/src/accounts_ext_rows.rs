//! Postgres queries for account notifications, CSP settings, account reports,
//! shared brand configs, alerts, and Kaltura plugin settings.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

use crate::Error as DbError;

// ---------------------------------------------------------------------------
// Account notifications
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, FromRow)]
pub struct AccountNotificationRow {
    pub id: i64,
    pub subject: Option<String>,
    pub icon: Option<String>,
    pub message: Option<String>,
    pub account_id: i64,
    pub user_id: i64,
    pub start_at: crate::civil_date::WideTime,
    pub end_at: crate::civil_date::WideTime,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub required_account_service: Option<String>,
    pub months_in_display_cycle: Option<i32>,
    pub domain_specific: bool,
    pub send_message: bool,
    pub messages_sent_at: Option<NaiveDateTime>,
    pub workflow_state: String,
    pub account_root_account_id: Option<i64>,
    pub account_settings: Option<String>,
    pub author_short_name: Option<String>,
    pub author_name: Option<String>,
}

#[derive(Debug, Clone, FromRow)]
pub struct NotificationRoleRow {
    pub account_notification_id: i64,
    pub role_id: Option<i64>,
    pub role_name: Option<String>,
    pub role_root_account_id: Option<i64>,
    pub role_base_role_type: Option<String>,
}

#[derive(Debug, Clone, FromRow)]
pub struct UserEnrollmentContextRow {
    pub course_id: i64,
    pub course_account_id: i64,
    pub course_root_account_id: i64,
    pub role_id: i64,
    pub enrollment_type: String,
}

#[derive(Debug, Clone, FromRow)]
pub struct UserAccountRoleRow {
    pub account_id: i64,
    pub root_account_id: i64,
    pub role_id: i64,
}

pub async fn find_active_notification(
    pool: &PgPool,
    id: i64,
) -> Result<Option<AccountNotificationRow>, DbError> {
    Ok(sqlx::query_as::<_, AccountNotificationRow>(
        "SELECT an.id, an.subject, an.icon, an.message, an.account_id, an.user_id, \
                an.start_at, an.end_at, an.created_at, an.updated_at, \
                an.required_account_service, an.months_in_display_cycle, \
                an.domain_specific, an.send_message, an.messages_sent_at, an.workflow_state, \
                a.root_account_id AS account_root_account_id, \
                a.settings AS account_settings, \
                u.short_name AS author_short_name, u.name AS author_name \
         FROM account_notifications an \
         JOIN accounts a ON a.id = an.account_id \
         LEFT JOIN users u ON u.id = an.user_id \
         WHERE an.id = $1 AND an.workflow_state <> 'deleted'",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?)
}

pub async fn find_account_notification(
    pool: &PgPool,
    account_id: i64,
    id: i64,
) -> Result<Option<AccountNotificationRow>, DbError> {
    Ok(sqlx::query_as::<_, AccountNotificationRow>(
        "SELECT an.id, an.subject, an.icon, an.message, an.account_id, an.user_id, \
                an.start_at, an.end_at, an.created_at, an.updated_at, \
                an.required_account_service, an.months_in_display_cycle, \
                an.domain_specific, an.send_message, an.messages_sent_at, an.workflow_state, \
                a.root_account_id AS account_root_account_id, \
                a.settings AS account_settings, \
                u.short_name AS author_short_name, u.name AS author_name \
         FROM account_notifications an \
         JOIN accounts a ON a.id = an.account_id \
         LEFT JOIN users u ON u.id = an.user_id \
         WHERE an.account_id = $1 AND an.id = $2 AND an.workflow_state <> 'deleted'",
    )
    .bind(account_id)
    .bind(id)
    .fetch_optional(pool)
    .await?)
}

pub async fn load_notifications_for_accounts(
    pool: &PgPool,
    account_ids: &[i64],
    root_account_id: i64,
    include_all: bool,
    start_at_max: NaiveDateTime,
    end_at_min: NaiveDateTime,
) -> Result<Vec<AccountNotificationRow>, DbError> {
    if account_ids.is_empty() {
        return Ok(Vec::new());
    }
    if include_all {
        Ok(sqlx::query_as::<_, AccountNotificationRow>(
            "SELECT an.id, an.subject, an.icon, an.message, an.account_id, an.user_id, \
                    an.start_at, an.end_at, an.created_at, an.updated_at, \
                    an.required_account_service, an.months_in_display_cycle, \
                    an.domain_specific, an.send_message, an.messages_sent_at, an.workflow_state, \
                    a.root_account_id AS account_root_account_id, \
                    a.settings AS account_settings, \
                    u.short_name AS author_short_name, u.name AS author_name \
             FROM account_notifications an \
             JOIN accounts a ON a.id = an.account_id \
             LEFT JOIN users u ON u.id = an.user_id \
             WHERE an.workflow_state <> 'deleted' \
               AND an.account_id = ANY($1) \
               AND (an.domain_specific = FALSE OR (CASE WHEN a.root_account_id = 0 THEN a.id ELSE a.root_account_id END) = $2) \
             ORDER BY an.start_at DESC",
        )
        .bind(account_ids)
        .bind(root_account_id)
        .fetch_all(pool)
        .await?)
    } else {
        Ok(sqlx::query_as::<_, AccountNotificationRow>(
            "SELECT an.id, an.subject, an.icon, an.message, an.account_id, an.user_id, \
                    an.start_at, an.end_at, an.created_at, an.updated_at, \
                    an.required_account_service, an.months_in_display_cycle, \
                    an.domain_specific, an.send_message, an.messages_sent_at, an.workflow_state, \
                    a.root_account_id AS account_root_account_id, \
                    a.settings AS account_settings, \
                    u.short_name AS author_short_name, u.name AS author_name \
             FROM account_notifications an \
             JOIN accounts a ON a.id = an.account_id \
             LEFT JOIN users u ON u.id = an.user_id \
             WHERE an.workflow_state <> 'deleted' \
               AND an.account_id = ANY($1) \
               AND an.start_at <= $3 \
               AND an.end_at >= $4 \
               AND (an.domain_specific = FALSE OR (CASE WHEN a.root_account_id = 0 THEN a.id ELSE a.root_account_id END) = $2) \
             ORDER BY an.start_at DESC",
        )
        .bind(account_ids)
        .bind(root_account_id)
        .bind(start_at_max)
        .bind(end_at_min)
        .fetch_all(pool)
        .await?)
    }
}

pub async fn load_notification_roles(
    pool: &PgPool,
    notification_ids: &[i64],
) -> Result<Vec<NotificationRoleRow>, DbError> {
    if notification_ids.is_empty() {
        return Ok(Vec::new());
    }
    Ok(sqlx::query_as::<_, NotificationRoleRow>(
        "SELECT anr.account_notification_id, anr.role_id, \
                r.name AS role_name, r.root_account_id AS role_root_account_id, \
                r.base_role_type AS role_base_role_type \
         FROM account_notification_roles anr \
         LEFT JOIN roles r ON r.id = anr.role_id \
         WHERE anr.account_notification_id = ANY($1) \
           AND anr.workflow_state <> 'deleted' \
         ORDER BY anr.id ASC",
    )
    .bind(notification_ids)
    .fetch_all(pool)
    .await?)
}

/// `user.enrollments...shard(user.in_region_associated_shards)`: OSS
/// `associated_shards` is `[Shard.default]`, so only login-shard rows count.
pub async fn user_active_or_pending_enrollment_contexts(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<UserEnrollmentContextRow>, DbError> {
    Ok(sqlx::query_as::<_, UserEnrollmentContextRow>(
        "SELECT e.course_id, c.account_id AS course_account_id, \
                c.root_account_id AS course_root_account_id, \
                e.role_id, e.type AS enrollment_type \
         FROM enrollments e \
         JOIN enrollment_states es ON es.enrollment_id = e.id \
         JOIN courses c ON c.id = e.course_id \
         WHERE e.user_id = $1 AND e.id < $2 \
           AND es.restricted_access = FALSE \
           AND es.state IN ('active', 'invited', 'pending_invited', 'pending_active') \
           AND c.workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .bind(canvas_core::id::IDS_PER_SHARD)
    .fetch_all(pool)
    .await?)
}

/// `user.account_users.active.shard(user.in_region_associated_shards)`:
/// login-shard rows only, as for enrollments above.
pub async fn user_active_account_roles(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<UserAccountRoleRow>, DbError> {
    Ok(sqlx::query_as::<_, UserAccountRoleRow>(
        "SELECT au.account_id, \
                (CASE WHEN a.root_account_id = 0 THEN a.id ELSE a.root_account_id END) AS root_account_id, \
                au.role_id \
         FROM account_users au \
         JOIN accounts a ON a.id = au.account_id \
         WHERE au.user_id = $1 AND au.id < $2 \
           AND au.workflow_state <> 'deleted' \
           AND a.workflow_state = 'active'",
    )
    .bind(user_id)
    .bind(canvas_core::id::IDS_PER_SHARD)
    .fetch_all(pool)
    .await?)
}

/// AccountNotification#create_alert runs inside the notification save,
/// after its role links have been persisted. ObserverAlert validates the
/// student link again even if a matching threshold already exists.
pub async fn insert_announcement_alerts(
    conn: &mut sqlx::PgConnection,
    notification_id: i64,
    now: NaiveDateTime,
) -> Result<(), DbError> {
    sqlx::query(
        "INSERT INTO observer_alerts
           (observer_alert_threshold_id, context_type, context_id, alert_type, workflow_state,
            action_date, title, created_at, updated_at, user_id, observer_id)
         SELECT t.id, 'AccountNotification', n.id, t.alert_type, 'unread',
                n.start_at, n.subject, $2, $2, t.user_id, t.observer_id
           FROM account_notifications n
           JOIN user_account_associations a ON a.account_id = n.account_id
           JOIN observer_alert_thresholds t ON t.observer_id = a.user_id
          WHERE n.id = $1 AND n.start_at <= $2
            AND t.workflow_state <> 'deleted' AND t.alert_type = 'institution_announcement'
            AND (NOT EXISTS (SELECT 1 FROM account_notification_roles r
                              WHERE r.account_notification_id = n.id AND r.workflow_state <> 'deleted')
                 OR EXISTS (SELECT 1 FROM account_notification_roles r
                             JOIN roles role ON role.id = r.role_id
                            WHERE r.account_notification_id = n.id AND r.workflow_state <> 'deleted'
                              AND role.name IN ('StudentEnrollment', 'ObserverEnrollment')))
            AND (EXISTS (SELECT 1 FROM user_observers l
                          WHERE l.observer_id = t.observer_id AND l.user_id = t.user_id AND l.workflow_state <> 'deleted')
                 OR EXISTS (SELECT 1 FROM enrollments e
                             WHERE e.user_id = t.observer_id AND e.associated_user_id = t.user_id AND e.workflow_state = 'active'))
            AND NOT EXISTS (SELECT 1 FROM observer_alerts x
                             WHERE x.context_type = 'AccountNotification' AND x.context_id = n.id
                               AND x.observer_alert_threshold_id = t.id)
          ORDER BY t.id",
    )
    .bind(notification_id)
    .bind(now)
    .execute(conn)
    .await?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct CreateNotificationArgs {
    pub account_id: i64,
    pub user_id: i64,
    pub subject: String,
    pub message: String,
    pub icon: String,
    pub start_at: crate::civil_date::WideTime,
    pub end_at: crate::civil_date::WideTime,
    pub required_account_service: Option<String>,
    pub months_in_display_cycle: Option<i32>,
    pub domain_specific: bool,
    pub send_message: bool,
}

pub async fn insert_notification(
    pool: &PgPool,
    args: &CreateNotificationArgs,
    role_ids: &[Option<i64>],
    now: NaiveDateTime,
) -> Result<AccountNotificationRow, DbError> {
    let mut tx = pool.begin().await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO account_notifications \
         (account_id, user_id, subject, message, icon, start_at, end_at, \
          required_account_service, months_in_display_cycle, domain_specific, \
          send_message, workflow_state, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, 'active', $12, $12) \
         RETURNING id",
    )
    .bind(args.account_id)
    .bind(args.user_id)
    .bind(&args.subject)
    .bind(&args.message)
    .bind(&args.icon)
    .bind(args.start_at)
    .bind(args.end_at)
    .bind(args.required_account_service.as_deref())
    .bind(args.months_in_display_cycle)
    .bind(args.domain_specific)
    .bind(args.send_message)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;

    for rid in role_ids {
        sqlx::query(
            "INSERT INTO account_notification_roles \
             (account_notification_id, role_id, workflow_state) \
             VALUES ($1, $2, 'active')",
        )
        .bind(id)
        .bind(*rid)
        .execute(&mut *tx)
        .await?;
    }

    insert_announcement_alerts(&mut tx, id, now).await?;
    sqlx::query("UPDATE accounts SET updated_at = $2 WHERE id = $1")
        .bind(args.account_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;
    find_active_notification(pool, id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)
}

#[derive(Debug, Clone)]
pub struct UpdateNotificationArgs {
    pub id: i64,
    pub account_id: i64,
    pub subject: String,
    pub message: String,
    pub icon: String,
    pub start_at: crate::civil_date::WideTime,
    pub end_at: crate::civil_date::WideTime,
    pub required_account_service: Option<String>,
    pub months_in_display_cycle: Option<i32>,
    pub domain_specific: bool,
    pub send_message: bool,
    pub messages_sent_at: Option<NaiveDateTime>,
}

pub async fn update_notification(
    pool: &PgPool,
    args: &UpdateNotificationArgs,
    new_role_ids: &[Option<i64>],
    remove_role_ids: &[Option<i64>],
    now: NaiveDateTime,
) -> Result<AccountNotificationRow, DbError> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "UPDATE account_notifications \
         SET subject = $2, message = $3, icon = $4, start_at = $5, end_at = $6, \
             required_account_service = $7, months_in_display_cycle = $8, \
             domain_specific = $9, send_message = $10, messages_sent_at = $11, updated_at = $12 \
         WHERE id = $1",
    )
    .bind(args.id)
    .bind(&args.subject)
    .bind(&args.message)
    .bind(&args.icon)
    .bind(args.start_at)
    .bind(args.end_at)
    .bind(args.required_account_service.as_deref())
    .bind(args.months_in_display_cycle)
    .bind(args.domain_specific)
    .bind(args.send_message)
    .bind(args.messages_sent_at)
    .bind(now)
    .execute(&mut *tx)
    .await?;

    for rid in remove_role_ids {
        match rid {
            Some(r) => {
                sqlx::query(
                    "UPDATE account_notification_roles SET workflow_state = 'deleted' \
                     WHERE account_notification_id = $1 AND role_id = $2 AND workflow_state <> 'deleted'",
                )
                .bind(args.id)
                .bind(*r)
                .execute(&mut *tx)
                .await?;
            }
            None => {
                sqlx::query(
                    "UPDATE account_notification_roles SET workflow_state = 'deleted' \
                     WHERE account_notification_id = $1 AND role_id IS NULL AND workflow_state <> 'deleted'",
                )
                .bind(args.id)
                .execute(&mut *tx)
                .await?;
            }
        }
    }

    for rid in new_role_ids {
        // Reactivate existing soft-deleted role link or insert new one (unique index on (account_notification_id, role_id))
        let reactivated = match rid {
            Some(r) => {
                sqlx::query(
                    "UPDATE account_notification_roles SET workflow_state = 'active' \
                     WHERE account_notification_id = $1 AND role_id = $2",
                )
                .bind(args.id)
                .bind(*r)
                .execute(&mut *tx)
                .await?
                .rows_affected()
            }
            None => {
                sqlx::query(
                    "UPDATE account_notification_roles SET workflow_state = 'active' \
                     WHERE account_notification_id = $1 AND role_id IS NULL",
                )
                .bind(args.id)
                .execute(&mut *tx)
                .await?
                .rows_affected()
            }
        };
        if reactivated == 0 {
            sqlx::query(
                "INSERT INTO account_notification_roles \
                 (account_notification_id, role_id, workflow_state) \
                 VALUES ($1, $2, 'active')",
            )
            .bind(args.id)
            .bind(*rid)
            .execute(&mut *tx)
            .await?;
        }
    }

    insert_announcement_alerts(&mut tx, args.id, now).await?;
    sqlx::query("UPDATE accounts SET updated_at = $2 WHERE id = $1")
        .bind(args.account_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;
    find_active_notification(pool, args.id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)
}

pub async fn soft_delete_notification(
    pool: &PgPool,
    id: i64,
    account_id: i64,
    now: NaiveDateTime,
) -> Result<(), DbError> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "UPDATE account_notification_roles SET workflow_state = 'deleted' \
         WHERE account_notification_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE account_notifications SET workflow_state = 'deleted', updated_at = $2 \
         WHERE id = $1",
    )
    .bind(id)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE accounts SET updated_at = $2 WHERE id = $1")
        .bind(account_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn user_preferences_yaml(pool: &PgPool, user_id: i64) -> Result<Option<String>, DbError> {
    let pref: Option<Option<String>> =
        sqlx::query_scalar("SELECT preferences FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_optional(pool)
            .await?;
    Ok(pref.flatten())
}

pub async fn update_user_preferences_yaml(
    pool: &PgPool,
    user_id: i64,
    yaml: &str,
    now: NaiveDateTime,
) -> Result<(), DbError> {
    let mut tx = crate::shards::begin_translated(pool, user_id).await?;
    sqlx::query("UPDATE users SET preferences = $2, updated_at = $3 WHERE id = $1")
        .bind(user_id)
        .bind(yaml)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn get_user_preference_value(
    pool: &PgPool,
    user_id: i64,
    key: &str,
) -> Result<Option<String>, DbError> {
    let val: Option<Option<String>> = sqlx::query_scalar(
        "SELECT value FROM user_preference_values \
         WHERE user_id = $1 AND key = $2 AND sub_key IS NULL LIMIT 1",
    )
    .bind(user_id)
    .bind(key)
    .fetch_optional(pool)
    .await?;
    Ok(val.flatten())
}

pub async fn upsert_user_preference_value(
    pool: &PgPool,
    user_id: i64,
    key: &str,
    value_yaml: &str,
) -> Result<(), DbError> {
    // the user's shard, like every `UserPreferenceValue` row
    let mut tx = crate::shards::begin_translated(pool, user_id).await?;
    let updated = sqlx::query(
        "UPDATE user_preference_values SET value = $3 \
         WHERE user_id = $1 AND key = $2 AND sub_key IS NULL",
    )
    .bind(user_id)
    .bind(key)
    .bind(value_yaml)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if updated == 0 {
        sqlx::query(
            "INSERT INTO user_preference_values (user_id, key, sub_key, value) \
             VALUES ($1, $2, NULL, $3)",
        )
        .bind(user_id)
        .bind(key)
        .bind(value_yaml)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// CSP settings
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, FromRow)]
pub struct CourseCspRow {
    pub id: i64,
    pub account_id: i64,
    pub root_account_id: i64,
    pub workflow_state: String,
    pub settings: Option<String>,
}

pub async fn find_course_csp(pool: &PgPool, course_id: i64) -> Result<Option<CourseCspRow>, DbError> {
    Ok(sqlx::query_as::<_, CourseCspRow>(
        "SELECT id, account_id, root_account_id, workflow_state, settings \
         FROM courses WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?)
}

pub async fn update_course_settings_yaml(
    pool: &PgPool,
    course_id: i64,
    settings_yaml: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), DbError> {
    sqlx::query("UPDATE courses SET settings = $2, updated_at = $3 WHERE id = $1")
        .bind(course_id)
        .bind(settings_yaml)
        .bind(now)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn active_csp_domains(pool: &PgPool, account_id: i64) -> Result<Vec<String>, DbError> {
    Ok(sqlx::query_scalar(
        "SELECT domain FROM csp_domains \
         WHERE account_id = $1 AND workflow_state <> 'deleted' \
         ORDER BY domain ASC",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await?)
}

pub async fn upsert_csp_domain(
    pool: &PgPool,
    account_id: i64,
    domain: &str,
    now: NaiveDateTime,
) -> Result<(), DbError> {
    sqlx::query(
        "INSERT INTO csp_domains (account_id, domain, workflow_state, created_at, updated_at) \
         VALUES ($1, $2, 'active', $3, $3) \
         ON CONFLICT (account_id, domain) DO UPDATE \
         SET workflow_state = 'active', updated_at = $3",
    )
    .bind(account_id)
    .bind(domain)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn soft_delete_csp_domain(
    pool: &PgPool,
    account_id: i64,
    domain: &str,
    now: NaiveDateTime,
) -> Result<(), DbError> {
    sqlx::query(
        "UPDATE csp_domains SET workflow_state = 'deleted', updated_at = $3 \
         WHERE account_id = $1 AND domain = $2 AND workflow_state <> 'deleted'",
    )
    .bind(account_id)
    .bind(domain)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn count_active_external_tools_for_accounts(
    pool: &PgPool,
    account_ids: &[i64],
) -> Result<i64, DbError> {
    if account_ids.is_empty() {
        return Ok(0);
    }
    let cnt: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM context_external_tools \
         WHERE context_type = 'Account' AND context_id = ANY($1) AND workflow_state <> 'deleted'",
    )
    .bind(account_ids)
    .fetch_one(pool)
    .await?;
    Ok(cnt)
}

pub async fn count_active_external_tools_for_course(
    pool: &PgPool,
    course_id: i64,
) -> Result<i64, DbError> {
    let cnt: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM context_external_tools \
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    Ok(cnt)
}

pub async fn setting_get(pool: &PgPool, name: &str) -> Result<Option<String>, DbError> {
    let val: Option<Option<String>> =
        sqlx::query_scalar("SELECT value FROM settings WHERE name = $1")
            .bind(name)
            .fetch_optional(pool)
            .await?;
    Ok(val.flatten())
}

// ---------------------------------------------------------------------------
// Account reports
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, FromRow)]
pub struct AccountReportRow {
    pub id: i64,
    pub user_id: i64,
    pub message: Option<String>,
    pub account_id: i64,
    pub attachment_id: Option<i64>,
    pub workflow_state: String,
    pub report_type: Option<String>,
    pub progress: Option<i32>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub parameters: Option<String>,
    pub current_line: Option<i32>,
    pub total_lines: Option<i32>,
    pub start_at: Option<NaiveDateTime>,
    pub end_at: Option<NaiveDateTime>,
}

pub async fn list_account_reports(
    pool: &PgPool,
    account_id: i64,
    report_type: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<AccountReportRow>, i64), DbError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM account_reports \
         WHERE account_id = $1 AND report_type = $2 AND workflow_state <> 'deleted'",
    )
    .bind(account_id)
    .bind(report_type)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query_as::<_, AccountReportRow>(
        "SELECT id, user_id, message, account_id, attachment_id, workflow_state, \
                report_type, progress, created_at, updated_at, parameters, \
                current_line, total_lines, start_at, end_at \
         FROM account_reports \
         WHERE account_id = $1 AND report_type = $2 AND workflow_state <> 'deleted' \
         ORDER BY created_at DESC \
         LIMIT $3 OFFSET $4",
    )
    .bind(account_id)
    .bind(report_type)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    Ok((rows, total))
}

pub async fn last_reports_for_account(
    pool: &PgPool,
    account_id: i64,
    report_types: &[String],
) -> Result<Vec<AccountReportRow>, DbError> {
    if report_types.is_empty() {
        return Ok(Vec::new());
    }
    Ok(sqlx::query_as::<_, AccountReportRow>(
        "SELECT DISTINCT ON (report_type) \
                id, user_id, message, account_id, attachment_id, workflow_state, \
                report_type, progress, created_at, updated_at, parameters, \
                current_line, total_lines, start_at, end_at \
         FROM account_reports \
         WHERE account_id = $1 AND report_type = ANY($2) AND workflow_state <> 'deleted' \
         ORDER BY report_type, created_at DESC",
    )
    .bind(account_id)
    .bind(report_types)
    .fetch_all(pool)
    .await?)
}

pub async fn find_active_report(
    pool: &PgPool,
    account_id: i64,
    report_type: &str,
    id: i64,
) -> Result<Option<AccountReportRow>, DbError> {
    Ok(sqlx::query_as::<_, AccountReportRow>(
        "SELECT id, user_id, message, account_id, attachment_id, workflow_state, \
                report_type, progress, created_at, updated_at, parameters, \
                current_line, total_lines, start_at, end_at \
         FROM account_reports \
         WHERE account_id = $1 AND report_type = $2 AND id = $3 AND workflow_state <> 'deleted'",
    )
    .bind(account_id)
    .bind(report_type)
    .bind(id)
    .fetch_optional(pool)
    .await?)
}

pub async fn find_created_or_running_report(
    pool: &PgPool,
    account_id: i64,
    report_type: &str,
    id: i64,
) -> Result<Option<AccountReportRow>, DbError> {
    Ok(sqlx::query_as::<_, AccountReportRow>(
        "SELECT id, user_id, message, account_id, attachment_id, workflow_state, \
                report_type, progress, created_at, updated_at, parameters, \
                current_line, total_lines, start_at, end_at \
         FROM account_reports \
         WHERE account_id = $1 AND report_type = $2 AND id = $3 \
           AND workflow_state IN ('created', 'running', 'compiling')",
    )
    .bind(account_id)
    .bind(report_type)
    .bind(id)
    .fetch_optional(pool)
    .await?)
}

pub async fn recent_reports_for_account(
    pool: &PgPool,
    account_id: i64,
    report_type: &str,
    since: NaiveDateTime,
) -> Result<Vec<AccountReportRow>, DbError> {
    Ok(sqlx::query_as::<_, AccountReportRow>(
        "SELECT id, user_id, message, account_id, attachment_id, workflow_state, \
                report_type, progress, created_at, updated_at, parameters, \
                current_line, total_lines, start_at, end_at \
         FROM account_reports \
         WHERE account_id = $1 AND report_type = $2 \
           AND workflow_state IN ('created', 'running', 'compiling') \
           AND created_at >= $3 \
         ORDER BY created_at DESC",
    )
    .bind(account_id)
    .bind(report_type)
    .bind(since)
    .fetch_all(pool)
    .await?)
}

pub async fn insert_account_report(
    pool: &PgPool,
    account_id: i64,
    user_id: i64,
    report_type: &str,
    parameters_yaml: Option<&str>,
    now: NaiveDateTime,
) -> Result<AccountReportRow, DbError> {
    let mut tx = crate::shards::begin_translated(pool, account_id).await?;
    let row = sqlx::query_as::<_, AccountReportRow>(
        "INSERT INTO account_reports \
         (account_id, user_id, report_type, parameters, workflow_state, progress, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, 'created', 0, $5, $5) \
         RETURNING id, user_id, message, account_id, attachment_id, workflow_state, \
                   report_type, progress, created_at, updated_at, parameters, \
                   current_line, total_lines, start_at, end_at",
    )
    .bind(account_id)
    .bind(user_id)
    .bind(report_type)
    .bind(parameters_yaml)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row)
}

pub async fn update_account_report_state(
    pool: &PgPool,
    id: i64,
    new_state: &str,
    now: NaiveDateTime,
) -> Result<AccountReportRow, DbError> {
    let mut tx = crate::shards::begin_translated(pool, id).await?;
    let row = sqlx::query_as::<_, AccountReportRow>(
        "UPDATE account_reports SET workflow_state = $2, updated_at = $3 \
         WHERE id = $1 \
         RETURNING id, user_id, message, account_id, attachment_id, workflow_state, \
                   report_type, progress, created_at, updated_at, parameters, \
                   current_line, total_lines, start_at, end_at",
    )
    .bind(id)
    .bind(new_state)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE account_report_runners SET workflow_state = 'aborted', updated_at = $2 \
         WHERE account_report_id = $1 AND workflow_state NOT IN ('complete', 'error', 'aborted')",
    )
    .bind(id)
    .bind(now)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(row)
}

pub async fn any_enrollment_term_exists(
    pool: &PgPool,
    root_account_id: i64,
    ids: &[i64],
) -> Result<bool, DbError> {
    if ids.is_empty() {
        return Ok(false);
    }
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS( \
             SELECT 1 FROM enrollment_terms \
             WHERE root_account_id = $1 AND id = ANY($2) AND workflow_state <> 'deleted' \
         )",
    )
    .bind(root_account_id)
    .bind(ids)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

// ---------------------------------------------------------------------------
// Shared brand configs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, FromRow)]
pub struct SharedBrandConfigRow {
    pub id: i64,
    pub account_id: Option<i64>,
    pub brand_config_md5: String,
    pub name: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

pub async fn brand_config_exists(pool: &PgPool, md5: &str) -> Result<bool, DbError> {
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM brand_configs WHERE md5 = $1)")
            .bind(md5)
            .fetch_one(pool)
            .await?;
    Ok(exists)
}

pub async fn find_shared_brand_config(
    pool: &PgPool,
    id: i64,
) -> Result<Option<SharedBrandConfigRow>, DbError> {
    Ok(sqlx::query_as::<_, SharedBrandConfigRow>(
        "SELECT id, account_id, brand_config_md5, name, created_at, updated_at \
         FROM shared_brand_configs WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?)
}

pub async fn insert_shared_brand_config(
    pool: &PgPool,
    account_id: i64,
    name: Option<&str>,
    brand_config_md5: &str,
    now: NaiveDateTime,
) -> Result<SharedBrandConfigRow, DbError> {
    Ok(sqlx::query_as::<_, SharedBrandConfigRow>(
        "INSERT INTO shared_brand_configs \
         (account_id, name, brand_config_md5, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $4) \
         RETURNING id, account_id, brand_config_md5, name, created_at, updated_at",
    )
    .bind(account_id)
    .bind(name)
    .bind(brand_config_md5)
    .bind(now)
    .fetch_one(pool)
    .await?)
}

pub async fn update_shared_brand_config(
    pool: &PgPool,
    id: i64,
    name: Option<&str>,
    brand_config_md5: &str,
    now: NaiveDateTime,
) -> Result<SharedBrandConfigRow, DbError> {
    Ok(sqlx::query_as::<_, SharedBrandConfigRow>(
        "UPDATE shared_brand_configs \
         SET name = $2, brand_config_md5 = $3, updated_at = $4 \
         WHERE id = $1 \
         RETURNING id, account_id, brand_config_md5, name, created_at, updated_at",
    )
    .bind(id)
    .bind(name)
    .bind(brand_config_md5)
    .bind(now)
    .fetch_one(pool)
    .await?)
}

pub async fn delete_shared_brand_config(pool: &PgPool, id: i64) -> Result<(), DbError> {
    sqlx::query("DELETE FROM shared_brand_configs WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Plugin settings (Kaltura) & User account associations
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, FromRow)]
pub struct PluginSettingRow {
    pub settings: Option<String>,
    pub disabled: Option<bool>,
}

pub async fn find_plugin_setting(
    pool: &PgPool,
    name: &str,
) -> Result<Option<PluginSettingRow>, DbError> {
    Ok(sqlx::query_as::<_, PluginSettingRow>(
        "SELECT settings, disabled FROM plugin_settings WHERE name = $1 LIMIT 1",
    )
    .bind(name)
    .fetch_optional(pool)
    .await?)
}

pub async fn user_associated_with_account(
    pool: &PgPool,
    account_id: i64,
    user_id: i64,
) -> Result<bool, DbError> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM user_account_associations WHERE account_id = $1 AND user_id = $2)",
    )
    .bind(account_id)
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

#[derive(Debug, Clone, FromRow)]
pub struct SimpleRoleRow {
    pub id: i64,
    pub name: String,
    pub workflow_state: String,
    pub root_account_id: Option<i64>,
}

pub async fn find_simple_roles_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<SimpleRoleRow>, DbError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    Ok(sqlx::query_as::<_, SimpleRoleRow>(
        "SELECT id, name, workflow_state, root_account_id FROM roles WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?)
}

/// First active authentication provider's `auth_type` on a root account (`Account#delegated_authentication?`).
pub async fn first_active_auth_provider_type(
    pool: &PgPool,
    account_id: i64,
) -> Result<Option<String>, DbError> {
    Ok(sqlx::query_scalar(
        "SELECT auth_type FROM authentication_providers
         WHERE account_id = $1 AND workflow_state = 'active'
         ORDER BY position NULLS LAST, id
         LIMIT 1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await?
    .flatten())
}

#[derive(Debug, Clone, FromRow)]
pub struct AccountAvatarUserRow {
    pub id: i64,
    pub name: Option<String>,
    pub short_name: Option<String>,
    pub avatar_state: Option<String>,
    pub avatar_image_url: Option<String>,
    pub avatar_image_source: Option<String>,
    pub email: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct AccountAvatarCounts {
    pub all: i64,
    pub reported: i64,
    pub re_reported: i64,
    pub submitted: i64,
    pub selected: i64,
}

/// Counts of users with non-null `avatar_image_url` in an account, by avatar state.
pub async fn account_avatar_counts(
    pool: &PgPool,
    account_id: i64,
    selected: &str,
) -> Result<AccountAvatarCounts, DbError> {
    let rows: Vec<(Option<String>, i64)> = sqlx::query_as(
        "SELECT u.avatar_state, COUNT(DISTINCT u.id)
         FROM users u
         INNER JOIN user_account_associations uaa ON uaa.user_id = u.id
         WHERE uaa.account_id = $1
           AND u.avatar_image_url IS NOT NULL
           AND u.avatar_state IS NOT NULL
         GROUP BY u.avatar_state",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await?;
    let mut counts = AccountAvatarCounts::default();
    for (state, n) in rows {
        if state.as_deref() != Some("none") {
            counts.all += n;
        }
        if state.as_deref() == Some(selected) {
            counts.selected = n;
        }
        match state.as_deref() {
            Some("reported") => counts.reported = n,
            Some("re_reported") => counts.re_reported = n,
            Some("submitted") => counts.submitted = n,
            _ => {}
        }
    }
    if selected == "any" {
        counts.selected = counts.all;
    }
    Ok(counts)
}

/// List users for `AccountsController#avatars` matching `avatar_state` (`"any"` or specific state).
pub async fn list_account_avatar_users(
    pool: &PgPool,
    account_id: i64,
    avatar_state: &str,
    limit: i64,
    offset: i64,
) -> Result<Vec<AccountAvatarUserRow>, DbError> {
    let rows = if avatar_state == "any" {
        sqlx::query_as::<_, AccountAvatarUserRow>(
            "SELECT DISTINCT ON (u.avatar_image_updated_at, u.id)
                    u.id, u.name, u.short_name, u.avatar_state,
                    u.avatar_image_url, u.avatar_image_source,
                    (SELECT cc.path FROM communication_channels cc
                     WHERE cc.user_id = u.id AND cc.path_type = 'email' AND cc.workflow_state <> 'retired'
                     ORDER BY cc.position, cc.id LIMIT 1) AS email
             FROM users u
             INNER JOIN user_account_associations uaa ON uaa.user_id = u.id
             WHERE uaa.account_id = $1
               AND u.avatar_image_url IS NOT NULL
               AND u.avatar_state IS NOT NULL
               AND u.avatar_state <> 'none'
             ORDER BY u.avatar_image_updated_at DESC NULLS LAST, u.id DESC
             LIMIT $2 OFFSET $3",
        )
        .bind(account_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_as::<_, AccountAvatarUserRow>(
            "SELECT DISTINCT ON (u.avatar_image_updated_at, u.id)
                    u.id, u.name, u.short_name, u.avatar_state,
                    u.avatar_image_url, u.avatar_image_source,
                    (SELECT cc.path FROM communication_channels cc
                     WHERE cc.user_id = u.id AND cc.path_type = 'email' AND cc.workflow_state <> 'retired'
                     ORDER BY cc.position, cc.id LIMIT 1) AS email
             FROM users u
             INNER JOIN user_account_associations uaa ON uaa.user_id = u.id
             WHERE uaa.account_id = $1
               AND u.avatar_image_url IS NOT NULL
               AND u.avatar_state = $2
             ORDER BY u.avatar_image_updated_at DESC NULLS LAST, u.id DESC
             LIMIT $3 OFFSET $4",
        )
        .bind(account_id)
        .bind(avatar_state)
        .bind(limit)
        .bind(offset)
        .fetch_all(pool)
        .await?
    };
    Ok(rows)
}

// ---------------------------------------------------------------------------
// Account settings page helpers
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct AccountSettingsExtras {
    pub has_alerts: bool,
    pub has_ext_keys: bool,
    pub nav_links: Vec<(i64, String, String, bool, bool, bool)>,
    pub turnitin_pledge: Option<String>,
    pub turnitin_originality: Option<String>,
    pub template_courses: Vec<(i64, String)>,
}

pub async fn account_settings_extras(
    pool: &PgPool,
    account_id: i64,
    root_account_id: i64,
) -> Result<AccountSettingsExtras, DbError> {
    let has_alerts: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM alerts \
         WHERE context_type = 'Account' AND context_id = $1)",
    )
    .bind(account_id)
    .fetch_one(pool)
    .await?;

    let has_ext_keys: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM external_integration_keys \
         WHERE context_type = 'Account' AND context_id = $1)",
    )
    .bind(account_id)
    .fetch_one(pool)
    .await?;

    let nav_links = sqlx::query_as(
        "SELECT id, label, url, course_nav, account_nav, user_nav FROM nav_menu_links
         WHERE account_id = $1 AND workflow_state = 'active' ORDER BY id",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await?;

    let turnitin: Option<(Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT turnitin_pledge, turnitin_originality FROM accounts WHERE id = $1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await?;
    let (turnitin_pledge, turnitin_originality) = turnitin.unwrap_or((None, None));

    let template_courses: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, COALESCE(name, '') FROM courses \
         WHERE root_account_id = $1 AND template = TRUE AND workflow_state <> 'deleted' \
         ORDER BY LOWER(COALESCE(name, '')) ASC, id ASC",
    )
    .bind(root_account_id)
    .fetch_all(pool)
    .await?;

    Ok(AccountSettingsExtras {
        has_alerts,
        has_ext_keys,
        nav_links,
        turnitin_pledge,
        turnitin_originality,
        template_courses,
    })
}

pub async fn account_settings_announcements(
    pool: &PgPool,
    account_id: i64,
    limit: i64,
) -> Result<Vec<i64>, DbError> {
    Ok(sqlx::query_scalar(
        "SELECT id FROM account_notifications \
         WHERE account_id = $1 AND workflow_state <> 'deleted' \
         ORDER BY start_at DESC LIMIT $2",
    )
    .bind(account_id)
    .bind(limit)
    .fetch_all(pool)
    .await?)
}

#[derive(Debug, Clone, FromRow)]
pub struct AccountSettingsAdminRow {
    pub id: i64,
    pub user_id: i64,
    pub role_id: i64,
    pub role_name: String,
    pub user_name: Option<String>,
    pub sortable_name: Option<String>,
    pub email: Option<String>,
}

pub async fn account_settings_admins(
    pool: &PgPool,
    account_id: i64,
) -> Result<Vec<AccountSettingsAdminRow>, DbError> {
    Ok(sqlx::query_as::<_, AccountSettingsAdminRow>(
        "SELECT au.id, au.user_id, au.role_id, r.name AS role_name, \
                u.name AS user_name, u.sortable_name, \
                (SELECT cc.path FROM communication_channels cc \
                 WHERE cc.user_id = u.id AND cc.path_type = 'email' AND cc.workflow_state <> 'retired' \
                 ORDER BY cc.position, cc.id LIMIT 1) AS email \
         FROM account_users au \
         INNER JOIN users u ON u.id = au.user_id \
         INNER JOIN roles r ON r.id = au.role_id \
         WHERE au.account_id = $1 \
           AND au.workflow_state = 'active'",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await?)
}

pub async fn has_active_auth_provider(
    pool: &PgPool,
    root_account_id: i64,
    auth_type: &str,
) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM authentication_providers \
         WHERE account_id = $1 AND workflow_state = 'active' AND auth_type = $2)",
    )
    .bind(root_account_id)
    .bind(auth_type)
    .fetch_one(pool)
    .await?)
}

pub async fn has_non_canvas_auth_provider(
    pool: &PgPool,
    root_account_id: i64,
) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM authentication_providers \
         WHERE account_id = $1 AND workflow_state = 'active' AND auth_type <> 'canvas')",
    )
    .bind(root_account_id)
    .fetch_one(pool)
    .await?)
}
// ---------------------------------------------------------------------------
// Alerts & Alert Criteria (`AlertsController` + `accounts#settings`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, FromRow)]
pub struct AlertRow {
    pub id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub recipients: String,
    pub repetition: Option<i32>,
}

#[derive(Debug, Clone, FromRow)]
pub struct AlertCriterionRow {
    pub id: i64,
    pub alert_id: Option<i64>,
    pub criterion_type: Option<String>,
    pub threshold: Option<f64>,
}

pub async fn list_alerts_for_context(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
) -> Result<Vec<AlertRow>, DbError> {
    Ok(sqlx::query_as::<_, AlertRow>(
        "SELECT id, context_id, context_type, recipients, repetition \
         FROM alerts \
         WHERE context_type = $1 AND context_id = $2 \
         ORDER BY id ASC",
    )
    .bind(context_type)
    .bind(context_id)
    .fetch_all(pool)
    .await?)
}

pub async fn load_alert_criteria(
    pool: &PgPool,
    alert_ids: &[i64],
) -> Result<Vec<AlertCriterionRow>, DbError> {
    if alert_ids.is_empty() {
        return Ok(Vec::new());
    }
    Ok(sqlx::query_as::<_, AlertCriterionRow>(
        "SELECT id, alert_id, criterion_type, threshold \
         FROM alert_criteria \
         WHERE alert_id = ANY($1) \
         ORDER BY id ASC",
    )
    .bind(alert_ids)
    .fetch_all(pool)
    .await?)
}

pub async fn find_alert_in_context(
    pool: &PgPool,
    id: i64,
    context_type: &str,
    context_id: i64,
) -> Result<Option<AlertRow>, DbError> {
    Ok(sqlx::query_as::<_, AlertRow>(
        "SELECT id, context_id, context_type, recipients, repetition \
         FROM alerts \
         WHERE id = $1 AND context_type = $2 AND context_id = $3",
    )
    .bind(id)
    .bind(context_type)
    .bind(context_id)
    .fetch_optional(pool)
    .await?)
}

pub async fn insert_alert(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    recipients_yaml: &str,
    repetition: Option<i32>,
    criteria: &[(Option<String>, f64)],
    now: NaiveDateTime,
) -> Result<(AlertRow, Vec<AlertCriterionRow>), DbError> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;
    let mut alert = sqlx::query_as::<_, AlertRow>(
        "INSERT INTO alerts (context_id, context_type, recipients, repetition, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $5) \
         RETURNING id, context_id, context_type, recipients, repetition",
    )
    .bind(scope.stored(context_id)?)
    .bind(context_type)
    .bind(recipients_yaml)
    .bind(repetition)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?;

    let mut out_criteria = Vec::with_capacity(criteria.len());
    for (ctype, thresh) in criteria {
        let mut row = sqlx::query_as::<_, AlertCriterionRow>(
            "INSERT INTO alert_criteria (alert_id, criterion_type, threshold) \
             VALUES ($1, $2, $3) \
             RETURNING id, alert_id, criterion_type, threshold",
        )
        .bind(alert.id)
        .bind(ctype)
        .bind(*thresh)
        .fetch_one(&mut *scope.tx)
        .await?;
        row.id = scope.returned(row.id)?;
        row.alert_id = row.alert_id.map(|v| scope.returned(v)).transpose()?;
        out_criteria.push(row);
    }

    alert.id = scope.returned(alert.id)?;
    alert.context_id = scope.returned(alert.context_id)?;
    scope.tx.commit().await?;
    Ok((alert, out_criteria))
}

pub async fn update_alert(
    pool: &PgPool,
    id: i64,
    recipients_yaml: &str,
    repetition: Option<i32>,
    criteria: Option<&[(Option<String>, f64)]>,
    now: NaiveDateTime,
) -> Result<(AlertRow, Vec<AlertCriterionRow>), DbError> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let local_id = scope.stored(id)?;
    let mut alert = sqlx::query_as::<_, AlertRow>(
        "UPDATE alerts \
         SET recipients = $2, repetition = $3, updated_at = $4 \
         WHERE id = $1 \
         RETURNING id, context_id, context_type, recipients, repetition",
    )
    .bind(local_id)
    .bind(recipients_yaml)
    .bind(repetition)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?;

    let out_criteria = if let Some(list) = criteria {
        sqlx::query("DELETE FROM alert_criteria WHERE alert_id = $1")
            .bind(local_id)
            .execute(&mut *scope.tx)
            .await?;
        let mut rows = Vec::with_capacity(list.len());
        for (ctype, thresh) in list {
            let mut row = sqlx::query_as::<_, AlertCriterionRow>(
                "INSERT INTO alert_criteria (alert_id, criterion_type, threshold) \
                 VALUES ($1, $2, $3) \
                 RETURNING id, alert_id, criterion_type, threshold",
            )
            .bind(local_id)
            .bind(ctype)
            .bind(*thresh)
            .fetch_one(&mut *scope.tx)
            .await?;
            row.id = scope.returned(row.id)?;
            row.alert_id = row.alert_id.map(|v| scope.returned(v)).transpose()?;
            rows.push(row);
        }
        rows
    } else {
        let mut rows = sqlx::query_as::<_, AlertCriterionRow>(
            "SELECT id, alert_id, criterion_type, threshold \
             FROM alert_criteria WHERE alert_id = $1 ORDER BY id ASC",
        )
        .bind(local_id)
        .fetch_all(&mut *scope.tx)
        .await?;
        for row in &mut rows {
            row.id = scope.returned(row.id)?;
            row.alert_id = row.alert_id.map(|v| scope.returned(v)).transpose()?;
        }
        rows
    };

    alert.id = scope.returned(alert.id)?;
    alert.context_id = scope.returned(alert.context_id)?;
    scope.tx.commit().await?;
    Ok((alert, out_criteria))
}

pub async fn delete_alert(pool: &PgPool, id: i64) -> Result<(), DbError> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let local_id = scope.stored(id)?;
    sqlx::query("DELETE FROM alert_criteria WHERE alert_id = $1")
        .bind(local_id)
        .execute(&mut *scope.tx)
        .await?;
    sqlx::query("DELETE FROM alerts WHERE id = $1")
        .bind(local_id)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

#[derive(Debug, Clone, FromRow)]
pub struct AccountSettingsAnnouncementRow {
    pub id: i64,
    pub subject: Option<String>,
    pub icon: Option<String>,
    pub message: Option<String>,
    pub user_id: Option<i64>,
    pub start_at: NaiveDateTime,
    pub end_at: NaiveDateTime,
    pub required_account_service: Option<String>,
    pub months_in_display_cycle: Option<i32>,
    pub domain_specific: bool,
    pub send_message: bool,
    pub messages_sent_at: Option<NaiveDateTime>,
    pub author_short_name: Option<String>,
    pub author_name: Option<String>,
    pub author_pronouns: Option<String>,
}

pub async fn account_settings_announcements_full(
    pool: &PgPool,
    account_id: i64,
    limit: i64,
) -> Result<Vec<AccountSettingsAnnouncementRow>, DbError> {
    Ok(sqlx::query_as::<_, AccountSettingsAnnouncementRow>(
        "SELECT an.id, an.subject, an.icon, an.message, an.user_id, \
                an.start_at, an.end_at, an.required_account_service, \
                an.months_in_display_cycle, an.domain_specific, \
                an.send_message, an.messages_sent_at, \
                u.short_name AS author_short_name, u.name AS author_name, \
                u.pronouns AS author_pronouns \
         FROM account_notifications an \
         LEFT JOIN users u ON u.id = an.user_id \
         WHERE an.account_id = $1 AND an.workflow_state <> 'deleted' \
         ORDER BY an.created_at DESC \
         LIMIT $2",
    )
    .bind(account_id)
    .bind(limit)
    .fetch_all(pool)
    .await?)
}

/// `report_snapshots.detailed.order(:created_at).last.try(:data)`.
pub async fn detailed_snapshot(pool: &PgPool, account_id: i64) -> Result<Option<String>, DbError> {
    Ok(sqlx::query_scalar(
        "SELECT COALESCE(data, '{}') FROM report_snapshots
          WHERE account_id = $1 AND report_type = 'counts_detailed' ORDER BY created_at DESC LIMIT 1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await?)
}

#[derive(Debug, Clone, FromRow)]
pub struct StatsCourseRow {
    pub id: i64,
    pub name: Option<String>,
    pub created_at: NaiveDateTime,
    pub start_at: Option<NaiveDateTime>,
    pub conclude_at: Option<NaiveDateTime>,
    pub teacher_id: Option<i64>,
    pub teacher_name: Option<String>,
}

/// `@account.associated_courses.active.recently_{created,started,ended}`:
/// `kind` picks the window column and order. Root accounts use
/// `all_courses`; sub-accounts the section-less course account associations.
pub async fn account_recent_courses(
    pool: &PgPool,
    account_id: i64,
    is_root: bool,
    kind: &str,
    now: NaiveDateTime,
) -> Result<Vec<StatsCourseRow>, DbError> {
    let (col, order, limit) = match kind {
        "created" => ("created_at", "created_at", 50),
        "started" => ("start_at", "start_at", 10),
        _ => ("conclude_at", "start_at", 10),
    };
    let scope = if is_root {
        "c.root_account_id = $1"
    } else {
        "EXISTS (SELECT 1 FROM course_account_associations caa
                 WHERE caa.account_id = $1 AND caa.course_section_id IS NULL
                   AND caa.course_id = c.id)"
    };
    let sql = format!(
        "SELECT c.id, c.name, c.created_at, c.start_at, c.conclude_at,
                teacher.id AS teacher_id, teacher.name AS teacher_name
         FROM courses c
         LEFT JOIN LATERAL (
            SELECT u.id, u.name FROM users u
              JOIN enrollments e ON e.user_id = u.id
             WHERE e.course_id = c.id AND e.type = 'TeacherEnrollment'
               AND e.workflow_state NOT IN ('rejected', 'deleted') ORDER BY e.id LIMIT 1
         ) teacher ON true
         WHERE {scope} AND c.workflow_state <> 'deleted'
           AND c.{col} BETWEEN $2 - interval '1 month' AND $2
         ORDER BY c.{order} DESC LIMIT {limit}"
    );
    Ok(sqlx::query_as(&sql).bind(account_id).bind(now).fetch_all(pool).await?)
}

#[derive(Debug, Clone, FromRow)]
pub struct StatsLoginRow {
    pub id: i64,
    pub name: Option<String>,
    pub current_login_at: NaiveDateTime,
    pub last_login_at: Option<NaiveDateTime>,
}

/// ActiveRecord limits the distinct id + sort-column pairs before
/// eager-loading the pseudonyms. The template displays the maximum of
/// both login timestamps over the resulting user's matching logins.
pub async fn account_recent_logins(
    pool: &PgPool,
    account_id: i64,
    now: NaiveDateTime,
) -> Result<Vec<StatsLoginRow>, DbError> {
    Ok(sqlx::query_as(
        "WITH recent AS (
            SELECT DISTINCT p.current_login_at, u.id FROM users u
              JOIN user_account_associations a ON a.user_id = u.id
              JOIN pseudonyms p ON p.user_id = u.id
             WHERE a.account_id = $1 AND p.current_login_at > $2 - interval '1 month'
             ORDER BY p.current_login_at DESC LIMIT 25
         )
         SELECT u.id, u.name, p.current_login_at, p.last_login_at
           FROM users u JOIN pseudonyms p ON p.user_id = u.id
          WHERE u.id IN (SELECT id FROM recent) AND p.current_login_at > $2 - interval '1 month'
          ORDER BY p.current_login_at DESC",
    )
    .bind(account_id)
    .bind(now)
    .fetch_all(pool)
    .await?)
}

#[derive(Debug, Clone, FromRow)]
pub struct AccountUserRecord {
    pub id: i64,
    pub account_id: i64,
    pub user_id: i64,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub role_id: i64,
    pub workflow_state: String,
    pub sis_batch_id: Option<i64>,
    pub root_account_id: i64,
}

/// An `account_users` row in column order, for `render json: account_user`.
pub async fn account_user_record(pool: &PgPool, id: i64) -> Result<Option<AccountUserRecord>, DbError> {
    Ok(sqlx::query_as(
        "SELECT id, account_id, user_id, created_at, updated_at, role_id, workflow_state,
                sis_batch_id, root_account_id
         FROM account_users WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?)
}

/// The terms `shared/_enrollment_term_select` lists for a root account:
/// `default_enrollment_term`, then its other active terms
/// (`not_default`) split into started/not ended, not started, and ended,
/// each `by_name`.
pub struct TermSelect {
    pub default: Option<(i64, String)>,
    pub active: Vec<(i64, String)>,
    pub future: Vec<(i64, String)>,
    pub past: Vec<(i64, String)>,
}

pub async fn term_select(pool: &PgPool, root_id: i64, now: NaiveDateTime) -> Result<TermSelect, sqlx::Error> {
    let default: Option<(i64, String)> = sqlx::query_as(
        "SELECT id, name FROM enrollment_terms
         WHERE root_account_id = $1 AND workflow_state <> 'deleted' AND name = 'Default Term' ORDER BY id LIMIT 1",
    )
    .bind(root_id)
    .fetch_optional(pool)
    .await?;
    let bucket = |cond: &str| {
        format!(
            "SELECT id, name FROM enrollment_terms
             WHERE root_account_id = $1 AND workflow_state <> 'deleted' AND name <> 'Default Term' AND {cond}
             ORDER BY (name COLLATE public.\"und-u-kn-true\"), id"
        )
    };
    let fetch = |cond: &str| {
        let sql = bucket(cond);
        async move { sqlx::query_as::<_, (i64, String)>(&sql).bind(root_id).bind(now).fetch_all(pool).await }
    };
    Ok(TermSelect {
        default,
        active: fetch("(start_at IS NULL OR start_at < $2) AND (end_at IS NULL OR end_at >= $2)").await?,
        future: fetch("start_at IS NOT NULL AND start_at > $2").await?,
        past: fetch("end_at < $2").await?,
    })
}

/// Whether the account has any non-deleted `account_reports` row.
/// `AccountReport.last_complete_reports(account:)`: per report type, the
/// newest non-deleted report at progress 100.
pub async fn last_complete_reports_for_account(
    pool: &PgPool,
    account_id: i64,
    report_types: &[String],
) -> Result<Vec<AccountReportRow>, DbError> {
    Ok(sqlx::query_as::<_, AccountReportRow>(
        "SELECT DISTINCT ON (report_type) \
                id, user_id, message, account_id, attachment_id, workflow_state, \
                report_type, progress, created_at, updated_at, parameters, \
                current_line, total_lines, start_at, end_at \
         FROM account_reports \
         WHERE account_id = $1 AND report_type = ANY($2) AND workflow_state <> 'deleted' AND progress = 100 \
         ORDER BY report_type, created_at DESC",
    )
    .bind(account_id)
    .bind(report_types)
    .fetch_all(pool)
    .await?)
}

/// Account#denormalize_horizon_account_if_changed on disabling Horizon.
pub async fn disable_horizon_courses(pool: &PgPool, id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query(
        "UPDATE courses SET horizon_course = false
          WHERE workflow_state <> 'deleted' AND id IN
                (SELECT course_id FROM course_account_associations WHERE account_id = $1)",
    )
    .bind(scope.stored(id)?)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await
}

/// Account#update_account_associations and ContextControl.update_paths_for_reparent.
/// Keep existing association ids and timestamps when only the depth changes.
pub async fn set_parent_account(pool: &PgPool, account_id: i64, parent: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, account_id).await?;
    let account_id = scope.stored(account_id)?;
    let parent = scope.stored(parent)?;
    let paths: (String, String) = sqlx::query_as(
        "WITH RECURSIVE chain(leaf, id, path, parent_id) AS (
            SELECT id, id, 'a' || id || '.', parent_account_id FROM accounts WHERE id IN ($1,$2)
            UNION ALL
            SELECT leaf, a.id, 'a' || a.id || '.' || path, a.parent_account_id
              FROM chain JOIN accounts a ON a.id = parent_id
         )
         SELECT max(path) FILTER (WHERE leaf = $1), max(path) FILTER (WHERE leaf = $2) || 'a' || $1 || '.'
           FROM chain WHERE parent_id IS NULL",
    )
    .bind(account_id)
    .bind(parent)
    .fetch_one(&mut *scope.tx)
    .await?;
    sqlx::query("UPDATE accounts SET parent_account_id = $2, updated_at = $3 WHERE id = $1")
        .bind(account_id)
        .bind(parent)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    sqlx::query("UPDATE lti_context_controls SET path = replace(path, $1, $2) WHERE path LIKE '%' || $1 || '%'")
        .bind(&paths.0)
        .bind(&paths.1)
        .execute(&mut *scope.tx)
        .await?;
    let courses: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM courses WHERE account_id = $1
         UNION SELECT course_id FROM course_account_associations WHERE account_id = $1 ORDER BY 1",
    )
    .bind(account_id)
    .fetch_all(&mut *scope.tx)
    .await?;
    // For each active section include the original and cross-listed courses'
    // chains, keeping the shortest distance to any common ancestor.
    sqlx::query(
        "WITH RECURSIVE starting AS (
            SELECT c.id AS course_id, c.root_account_id, NULL::bigint AS section_id, c.account_id
              FROM courses c WHERE c.id = ANY($1)
            UNION
            SELECT c.id, c.root_account_id, s.id, source.account_id
              FROM courses c JOIN course_sections s ON s.course_id = c.id
              JOIN courses source ON source.id IN (c.id, s.nonxlist_course_id)
             WHERE c.id = ANY($1) AND s.workflow_state = 'active'
         ), chain AS (
            SELECT *, 0 AS depth FROM starting
            UNION ALL
            SELECT c.course_id, c.root_account_id, c.section_id, a.parent_account_id, c.depth + 1
              FROM chain c JOIN accounts a ON a.id = c.account_id
             WHERE a.parent_account_id IS NOT NULL AND c.depth < 64
         ), desired AS (
            SELECT course_id, root_account_id, section_id, account_id, min(depth) AS depth
              FROM chain GROUP BY course_id, root_account_id, section_id, account_id
         ), matched AS (
            SELECT d.*, old.id AS old_id, old.depth AS old_depth
              FROM desired d LEFT JOIN course_account_associations old
                ON old.course_id = d.course_id AND old.account_id = d.account_id
               AND old.course_section_id IS NOT DISTINCT FROM d.section_id
         ), prune AS (
            DELETE FROM course_account_associations
             WHERE course_id = ANY($1) AND id NOT IN (SELECT old_id FROM matched WHERE old_id IS NOT NULL)
         ), update_depth AS (
            UPDATE course_account_associations a SET depth = m.depth FROM matched m
             WHERE a.id = m.old_id AND m.old_depth <> m.depth
         )
         INSERT INTO course_account_associations
            (course_id, root_account_id, course_section_id, account_id, depth, created_at, updated_at)
         SELECT course_id, root_account_id, section_id, account_id, depth, $2, $2 FROM matched
          WHERE old_id IS NULL ORDER BY course_id, section_id NULLS LAST, depth, account_id",
    )
    .bind(&courses)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    let users: Vec<i64> = sqlx::query_scalar(
        "SELECT user_id FROM user_account_associations WHERE account_id = $1
         UNION SELECT user_id FROM enrollments WHERE course_id = ANY($2)",
    )
    .bind(account_id)
    .bind(&courses)
    .fetch_all(&mut *scope.tx)
    .await?;
    crate::courses_rows::rebuild_account_associations(&mut scope.tx, &users, Some(now)).await?;
    scope.tx.commit().await
}

/// `api_find(User, "sis_user_id:…")`: users joined to an active pseudonym
/// with that SIS id in the domain root account.
pub async fn user_ids_by_sis_user_id(pool: &PgPool, root_id: i64, sis: &str) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM pseudonyms
         WHERE sis_user_id = $1 AND account_id = $2 AND workflow_state <> 'deleted' ORDER BY user_id",
    )
    .bind(sis)
    .bind(root_id)
    .fetch_all(pool)
    .await
}

/// A user's active pseudonym, for `remove_from_root_account`.
#[derive(Debug, sqlx::FromRow)]
pub struct RemovePseudonym {
    pub id: i64,
    pub account_id: i64,
    pub sis_user_id: Option<String>,
}

/// The user's active pseudonyms in every account, by `[position, id]`.
pub async fn active_pseudonyms_for_user(pool: &PgPool, user_id: i64) -> Result<Vec<RemovePseudonym>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, account_id, sis_user_id FROM pseudonyms
         WHERE user_id = $1 AND workflow_state <> 'deleted' ORDER BY position NULLS LAST, id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Whether `user_id` has an active pseudonym with a SIS id in `root_id`
/// (`account.pseudonyms.active.where(user_id:).sis`).
pub async fn has_active_sis_pseudonym(pool: &PgPool, root_id: i64, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pseudonyms WHERE account_id = $1 AND user_id = $2
                        AND workflow_state <> 'deleted' AND sis_user_id IS NOT NULL)",
    )
    .bind(root_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// What `User#remove_from_root_account` would touch in `root_id`.
#[derive(Debug)]
pub struct RemoveScope {
    /// `(enrollment id, course id, workflow_state)` of non-deleted enrollments
    pub enrollments: Vec<(i64, i64, String)>,
    /// active account_users on the root's accounts
    pub account_user_ids: Vec<i64>,
    /// `associated_accounts.where.not(id: root)`
    pub other_roots: bool,
}

pub async fn remove_scope(pool: &PgPool, root_id: i64, user_id: i64) -> Result<RemoveScope, sqlx::Error> {
    let enrollments: Vec<(i64, i64, String)> = sqlx::query_as(
        "SELECT id, course_id, workflow_state FROM enrollments
         WHERE user_id = $1 AND root_account_id = $2 AND workflow_state <> 'deleted' ORDER BY id",
    )
    .bind(user_id)
    .bind(root_id)
    .fetch_all(pool)
    .await?;
    let account_user_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT au.id FROM account_users au JOIN accounts a ON a.id = au.account_id
         WHERE au.user_id = $1 AND au.workflow_state <> 'deleted' AND (a.id = $2 OR a.root_account_id = $2)
         ORDER BY au.id",
    )
    .bind(user_id)
    .bind(root_id)
    .fetch_all(pool)
    .await?;
    // associated_accounts includes subaccounts. Rails samples this
    // before removing any enrollments or logins.
    let other_roots: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM user_account_associations uaa
          JOIN accounts a ON a.id = uaa.account_id WHERE uaa.user_id = $1 AND a.id <> $2)",
    )
    .bind(user_id)
    .bind(root_id)
    .fetch_one(pool)
    .await?;
    Ok(RemoveScope { enrollments, account_user_ids, other_roots })
}

/// `Pseudonym#destroy`: deleted, `deleted_at`, and Authlogic's new
/// perishable token on save.
pub async fn delete_pseudonym_for_removal(
    conn: &mut sqlx::PgConnection,
    id: i64,
    perishable_token: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE pseudonyms SET workflow_state = 'deleted', deleted_at = $2, updated_at = $2,
                perishable_token = $3 WHERE id = $1",
    )
    .bind(id)
    .bind(now)
    .bind(perishable_token)
    .execute(conn)
    .await?;
    Ok(())
}

/// `communication_channels.unretired.each(&:destroy)`.
pub async fn retire_user_channels(conn: &mut sqlx::PgConnection, user_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE communication_channels SET workflow_state = 'retired', updated_at = $2
         WHERE user_id = $1 AND workflow_state <> 'retired'",
    )
    .bind(user_id)
    .bind(now)
    .execute(conn)
    .await?;
    Ok(())
}

/// `update_account_associations` once nothing in the root links the user:
/// drop its rows for the root's accounts.
pub async fn delete_root_user_associations(conn: &mut sqlx::PgConnection, root_id: i64, user_id: i64) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM user_account_associations uaa USING accounts a
         WHERE a.id = uaa.account_id AND uaa.user_id = $1 AND (a.id = $2 OR a.root_account_id = $2)",
    )
    .bind(user_id)
    .bind(root_id)
    .execute(conn)
    .await?;
    Ok(())
}

/// The `users` columns `User#to_json` prints (all but `serialization_excludes`).
#[derive(Debug, sqlx::FromRow)]
pub struct UserJsonRow {
    pub id: i64,
    pub name: Option<String>,
    pub sortable_name: Option<String>,
    pub workflow_state: String,
    pub time_zone: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub avatar_image_url: Option<String>,
    pub avatar_image_source: Option<String>,
    pub avatar_image_updated_at: Option<NaiveDateTime>,
    pub school_name: Option<String>,
    pub school_position: Option<String>,
    pub short_name: Option<String>,
    pub deleted_at: Option<NaiveDateTime>,
    pub show_user_services: Option<bool>,
    pub reminder_time_for_due_dates: Option<i32>,
    pub reminder_time_for_grading: Option<i32>,
    pub storage_quota: Option<i64>,
    pub visible_inbox_types: Option<String>,
    pub subscribe_to_emails: Option<bool>,
    pub preferences: Option<String>,
    pub avatar_state: Option<String>,
    pub locale: Option<String>,
    pub browser_locale: Option<String>,
    pub unread_conversations_count: Option<i32>,
    pub stuck_sis_fields: Option<String>,
    pub public: Option<bool>,
    pub initial_enrollment_type: Option<String>,
    pub crocodoc_id: Option<i32>,
    pub last_logged_out: Option<NaiveDateTime>,
    pub lti_context_id: Option<String>,
    pub turnitin_id: Option<i64>,
    pub lti_id: Option<String>,
    pub pronouns: Option<String>,
    pub root_account_ids: Option<Vec<i64>>,
    pub merged_into_user_id: Option<i64>,
    pub instructure_identity_id: Option<String>,
}

pub async fn user_json_row(pool: &PgPool, id: i64) -> Result<Option<UserJsonRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, sortable_name, workflow_state, time_zone, created_at, updated_at, avatar_image_url,
                avatar_image_source, avatar_image_updated_at, school_name, school_position, short_name, deleted_at,
                show_user_services, reminder_time_for_due_dates, reminder_time_for_grading, storage_quota,
                visible_inbox_types, subscribe_to_emails, preferences, avatar_state, locale, browser_locale,
                unread_conversations_count, stuck_sis_fields, public, initial_enrollment_type, crocodoc_id,
                last_logged_out, lti_context_id, turnitin_id, lti_id, pronouns, root_account_ids,
                merged_into_user_id, instructure_identity_id
         FROM users WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn has_account_reports(pool: &PgPool, account_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM account_reports WHERE account_id = $1 AND workflow_state <> 'deleted')")
        .bind(account_id)
        .fetch_one(pool)
        .await
}

/// What `accounts#sis_import` reads besides the account: its
/// `current_sis_batch_id`, its SIS batch count, and whether `user_id` is an
/// active admin of it.
pub async fn sis_import_state(pool: &PgPool, account_id: i64, user_id: i64) -> Result<(Option<i64>, i64, bool), sqlx::Error> {
    sqlx::query_as(
        "SELECT a.current_sis_batch_id,
                (SELECT COUNT(*) FROM sis_batches b WHERE b.account_id = a.id AND b.workflow_state = 'created'),
                EXISTS (SELECT 1 FROM account_users au
                        WHERE au.account_id = a.id AND au.user_id = $2 AND au.workflow_state = 'active')
         FROM accounts a WHERE a.id = $1",
    )
    .bind(account_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// A `brand_configs` row as `row_to_json` (column order, for `as_json`).
pub async fn brand_config_json(pool: &PgPool, md5: &str) -> Result<Option<String>, DbError> {
    Ok(sqlx::query_scalar("SELECT row_to_json(b)::text FROM brand_configs b WHERE md5 = $1")
        .bind(md5)
        .fetch_optional(pool)
        .await?)
}

/// Brand configs outside `root_id` that `effective_brand_config` could pick:
/// any other account's own, including the site admin's.
pub async fn brand_configs_besides_root(pool: &PgPool, root_id: i64) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM accounts WHERE brand_config_md5 IS NOT NULL AND id <> $1)",
    )
    .bind(root_id)
    .fetch_one(pool)
    .await?)
}

/// `account.brand_config_md5`.
pub async fn account_brand_md5(pool: &PgPool, account_id: i64) -> Result<Option<String>, DbError> {
    Ok(sqlx::query_scalar("SELECT brand_config_md5 FROM accounts WHERE id = $1")
        .bind(account_id)
        .fetch_optional(pool)
        .await?
        .flatten())
}

/// `account.users_name_like(term).paginate(page:)`: `fast_all_users.name_like(term)`
/// as Rails builds it (one `UNION` of the four `wildcard` matches, inside the
/// account's `user_account_associations`), its `count(:all)`, and one page
/// of `(id, name)` in `order_by_sortable_name` order.
pub async fn users_name_like_page(
    pool: &PgPool,
    account_id: i64,
    pattern: &str,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<(i64, Option<String>)>), sqlx::Error> {
    const BASE: &str = r#"SELECT DISTINCT "users".* FROM "public"."users" INNER JOIN "public"."user_account_associations" ON "users"."id" = "user_account_associations"."user_id""#;
    const IN_ACCOUNT: &str = r#""user_account_associations"."account_id" = $1 AND "users"."workflow_state" != 'deleted'"#;
    let pseudonyms = r#" INNER JOIN "public"."pseudonyms" ON "pseudonyms"."user_id" = "users"."id""#;
    let from = format!(
        "FROM ({BASE} WHERE {IN_ACCOUNT} AND ((LOWER(users.name) LIKE $2))
UNION
{BASE} WHERE {IN_ACCOUNT} AND ((LOWER(users.short_name) LIKE $2))
UNION
{BASE}{pseudonyms} WHERE {IN_ACCOUNT} AND ((LOWER(pseudonyms.sis_user_id) LIKE $2)) AND \"pseudonyms\".\"workflow_state\" = 'active'
UNION
{BASE}{pseudonyms} WHERE {IN_ACCOUNT} AND ((LOWER(pseudonyms.unique_id) LIKE $2)) AND \"pseudonyms\".\"workflow_state\" = 'active') users {} WHERE {IN_ACCOUNT}",
        r#"INNER JOIN "public"."user_account_associations" ON "users"."id" = "user_account_associations"."user_id""#,
    );
    let cols = r#"users.id, users.updated_at, users.name, users.sortable_name, (sortable_name COLLATE "public"."und-u-kn-true")"#;
    let count: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM (SELECT DISTINCT {cols} {from}) subquery_for_count"))
        .bind(account_id)
        .bind(pattern)
        .fetch_one(pool)
        .await?;
    if count <= offset {
        return Ok((count, Vec::new()));
    }
    type Row = (i64, Option<NaiveDateTime>, Option<String>, Option<String>, Option<String>);
    let rows = sqlx::query_as::<_, Row>(&format!(
        r#"SELECT DISTINCT {cols} {from} ORDER BY (sortable_name COLLATE "public"."und-u-kn-true") ASC, users.id ASC LIMIT $3 OFFSET $4"#
    ))
    .bind(account_id)
    .bind(pattern)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    Ok((count, rows.into_iter().map(|r| (r.0, r.2)).collect()))
}

/// `account.all_accounts.active.name_like(query).limit(limit)`: accounts
/// whose `root_account_id` is `account_id`, in `all_accounts`' `name` order.
pub async fn all_accounts_name_like(
    pool: &PgPool,
    account_id: i64,
    pattern: &str,
    limit: i64,
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name FROM accounts
         WHERE root_account_id = $1 AND workflow_state <> 'deleted' AND LOWER(accounts.name) LIKE $2
         ORDER BY name LIMIT $3",
    )
    .bind(account_id)
    .bind(pattern)
    .bind(limit)
    .fetch_all(pool)
    .await
}

pub struct MenuLink {
    pub label: String,
    pub url: String,
    pub course_nav: bool,
    pub account_nav: bool,
    pub user_nav: bool,
}

/// NavMenuLink.sync_with_link_objects. Existing links are retained by id
/// only. A missing id soft-deletes the old link in the same transaction.
pub async fn sync_menu_links(
    pool: &PgPool,
    account: i64,
    root: i64,
    keep: &[String],
    new: &[MenuLink],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, account).await?;
    let account = scope.stored(account)?;
    let root = scope.stored(root)?;
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM nav_menu_links
          WHERE account_id = $1 AND workflow_state = 'active' AND id::text <> ALL($2) FOR UPDATE",
    )
    .bind(account)
    .bind(keep)
    .fetch_all(&mut *scope.tx)
    .await?;
    for link in new {
        sqlx::query(
            "INSERT INTO nav_menu_links
                (account_id, root_account_id, label, url, course_nav, account_nav, user_nav, workflow_state, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,'active',$8,$8)",
        )
        .bind(account)
        .bind(root)
        .bind(&link.label)
        .bind(&link.url)
        .bind(link.course_nav)
        .bind(link.account_nav)
        .bind(link.user_nav)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    }
    if !ids.is_empty() {
        sqlx::query("UPDATE nav_menu_links SET workflow_state = 'deleted', updated_at = $2 WHERE id = ANY($1)")
            .bind(&ids)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
    }
    scope.tx.commit().await
}

/// UserObservationLink#destroy and Eportfolio#destroy run even when
/// another login remains on this shard.
pub async fn remove_user_links(
    conn: &mut sqlx::PgConnection,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let pairs: Vec<(i64, i64, i64)> = sqlx::query_as(
        "UPDATE user_observers SET workflow_state = 'deleted', updated_at = $2
          WHERE (user_id = $1 OR observer_id = $1) AND workflow_state <> 'deleted'
          RETURNING observer_id, user_id, root_account_id",
    )
    .bind(user_id)
    .bind(now)
    .fetch_all(&mut *conn)
    .await?;
    for (observer, student, root) in pairs {
        let ids: Vec<i64> = sqlx::query_scalar(
            "UPDATE enrollments SET workflow_state = 'deleted', updated_at = $4
              WHERE user_id = $1 AND associated_user_id = $2 AND root_account_id = $3
                AND type = 'ObserverEnrollment' AND workflow_state <> 'deleted' RETURNING id",
        )
        .bind(observer)
        .bind(student)
        .bind(root)
        .bind(now)
        .fetch_all(&mut *conn)
        .await?;
        for id in ids {
            crate::enrollments_store::upsert_enrollment_state(conn, id, root, "deleted", None, None, false, now).await?;
        }
        crate::courses_rows::rebuild_account_associations(conn, &[observer], Some(now)).await?;
        crate::enrollments_store::touch_user(conn, observer, now).await?;
    }
    sqlx::query(
        "UPDATE eportfolios SET workflow_state = 'deleted', updated_at = $2, deleted_at = $2
         WHERE user_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .bind(now)
    .execute(conn)
    .await?;
    Ok(())
}
