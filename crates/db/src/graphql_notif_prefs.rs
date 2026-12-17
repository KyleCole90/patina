//! Rows and queries for the account notification preferences GraphQL
//! operations. Lists Rails reads without ORDER BY are read here without one
//! too, so both servers see the same heap order.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

#[derive(Clone, Debug, FromRow)]
pub struct Notif {
    pub id: i64,
    pub name: Option<String>,
    pub category: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct Channel {
    pub id: i64,
    pub path: String,
    pub path_type: String,
}

#[derive(Clone, Debug, FromRow)]
pub struct Policy {
    pub id: i64,
    pub notification_id: Option<i64>,
    pub communication_channel_id: i64,
    pub frequency: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct UserFacts {
    pub preferences: Option<String>,
    pub locale: Option<String>,
}

/// `Notification.all_cached` (`all.to_a`).
pub async fn notifications(pool: &PgPool) -> Result<Vec<Notif>, sqlx::Error> {
    sqlx::query_as("SELECT id, name, category FROM public.notifications").fetch_all(pool).await
}

/// `Notification.where(category:)`.
pub async fn notifications_in_category(pool: &PgPool, category: &str) -> Result<Vec<Notif>, sqlx::Error> {
    sqlx::query_as("SELECT id, name, category FROM public.notifications WHERE category = $1")
        .bind(category)
        .fetch_all(pool)
        .await
}

/// `user.communication_channels.supported.unretired`.
pub async fn channels(pool: &PgPool, user_id: i64) -> Result<Vec<Channel>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, path, path_type FROM public.communication_channels
         WHERE user_id = $1 AND path_type <> 'sms' AND workflow_state <> 'retired'
         ORDER BY communication_channels.position ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `CommunicationChannel.find(id)`: its owner.
pub async fn channel_owner(pool: &PgPool, cc_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT user_id FROM public.communication_channels WHERE id = $1")
        .bind(cc_id)
        .fetch_optional(pool)
        .await
}

/// `communication_channel.notification_policies.to_a`.
pub async fn policies(pool: &PgPool, cc_id: i64) -> Result<Vec<Policy>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, notification_id, communication_channel_id, frequency
         FROM public.notification_policies WHERE communication_channel_id = $1",
    )
    .bind(cc_id)
    .fetch_all(pool)
    .await
}

/// `communication_channel.notification_policies.where(notification_id:).first`.
pub async fn policy_for(pool: &PgPool, cc_id: i64, notification_id: i64) -> Result<Option<Policy>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, notification_id, communication_channel_id, frequency
         FROM public.notification_policies
         WHERE communication_channel_id = $1 AND notification_id = $2
         ORDER BY id ASC LIMIT 1",
    )
    .bind(cc_id)
    .bind(notification_id)
    .fetch_optional(pool)
    .await
}

/// `create_notification_policies_for_channel`: insert, or on a unique
/// violation read the existing row.
pub async fn create_policy(
    pool: &PgPool,
    cc_id: i64,
    notification_id: i64,
    frequency: &str,
    now: NaiveDateTime,
) -> Result<Option<Policy>, sqlx::Error> {
    let row: Option<Policy> = { let mut scope = crate::shards::WriteScope::for_parent(pool, cc_id).await?; let __r = sqlx::query_as(
        "INSERT INTO notification_policies
         (notification_id, communication_channel_id, frequency, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $4)
         ON CONFLICT DO NOTHING
         RETURNING id, notification_id, communication_channel_id, frequency",
    )
    .bind(scope.stored(notification_id)?)
    .bind(scope.stored(cc_id)?)
    .bind(frequency)
    .bind(now)
    .fetch_optional(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };
    match row {
        Some(r) => Ok(Some(r)),
        None => policy_for(pool, cc_id, notification_id).await,
    }
}

pub async fn update_policy_frequency(
    pool: &PgPool,
    id: i64,
    frequency: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query("UPDATE notification_policies SET frequency = $1, updated_at = $2 WHERE id = $3")
        .bind(frequency)
        .bind(now)
        .bind(scope.stored(id)?)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `channel.notification_policy_overrides.where(context_id:, context_type: "Account")`.
pub async fn account_overrides(pool: &PgPool, cc_id: i64, account_id: i64) -> Result<Vec<Policy>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, notification_id, communication_channel_id, frequency
         FROM public.notification_policy_overrides
         WHERE communication_channel_id = $1 AND context_id = $2 AND context_type = 'Account'",
    )
    .bind(cc_id)
    .bind(account_id)
    .fetch_all(pool)
    .await
}

/// `Account.find(id)`: `Some(root_account_id)` (None for a root account).
pub async fn account_root(pool: &PgPool, id: i64) -> Result<Option<Option<i64>>, sqlx::Error> {
    sqlx::query_scalar("SELECT root_account_id FROM public.accounts WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn account_settings_and_locale(
    pool: &PgPool,
    id: i64,
) -> Result<Option<(Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as("SELECT settings, default_locale FROM public.accounts WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `User.find(id)` for `legacyNode` (any workflow state).
pub async fn user_facts(pool: &PgPool, id: i64) -> Result<Option<UserFacts>, sqlx::Error> {
    sqlx::query_as("SELECT preferences, locale FROM public.users WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `observer_enrollments.any? || as_observer_observation_links.any?`.
pub async fn is_observer(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.enrollments WHERE user_id = $1 AND type = 'ObserverEnrollment')
             OR EXISTS (SELECT 1 FROM public.user_observers WHERE observer_id = $1 AND workflow_state <> 'deleted')",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn update_user_preferences(
    pool: &PgPool,
    user_id: i64,
    yaml: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    sqlx::query("UPDATE users SET preferences = $1, updated_at = $2 WHERE id = $3")
        .bind(yaml)
        .bind(now)
        .bind(scope.stored(user_id)?)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// A policy or override on one of the user's channels names a notification
/// that no longer exists (`NotificationPreloader` raises RecordNotFound).
pub async fn has_dangling_notification(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.notification_policies np
                          JOIN public.communication_channels cc ON cc.id = np.communication_channel_id
                         WHERE cc.user_id = $1 AND np.notification_id IS NOT NULL
                           AND NOT EXISTS (SELECT 1 FROM public.notifications n WHERE n.id = np.notification_id))
             OR EXISTS (SELECT 1 FROM public.notification_policy_overrides o
                          JOIN public.communication_channels cc ON cc.id = o.communication_channel_id
                         WHERE cc.user_id = $1 AND o.notification_id IS NOT NULL
                           AND NOT EXISTS (SELECT 1 FROM public.notifications n WHERE n.id = o.notification_id))",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}
