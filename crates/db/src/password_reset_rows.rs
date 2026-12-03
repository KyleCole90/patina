//! Rows for `PseudonymsController#change_password` (a reset link).

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

/// `Pseudonym.find(id)`: `(user_id, account_id)`.
pub async fn pseudonym_owner(pool: &PgPool, id: i64) -> Result<Option<(i64, i64)>, sqlx::Error> {
    sqlx::query_as("SELECT user_id, account_id FROM public.pseudonyms WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

#[derive(Debug, FromRow)]
pub struct ResetChannel {
    pub id: i64,
    pub workflow_state: String,
    pub path_type: String,
    pub build_pseudonym_on_confirm: Option<bool>,
    pub has_policies: bool,
}

/// `user.communication_channels.where(confirmation_code: nonce)` not expired,
/// `.first` in the association's `position` order.
pub async fn channel_for_nonce(
    pool: &PgPool,
    user_id: i64,
    nonce: &str,
    now: NaiveDateTime,
) -> Result<Option<ResetChannel>, sqlx::Error> {
    sqlx::query_as(
        "SELECT c.id, c.workflow_state, c.path_type, c.build_pseudonym_on_confirm,
                EXISTS (SELECT 1 FROM public.notification_policies np
                        WHERE np.communication_channel_id = c.id) AS has_policies
         FROM public.communication_channels c
         WHERE c.user_id = $1 AND c.confirmation_code = $2
           AND (c.confirmation_code_expires_at IS NULL OR c.confirmation_code_expires_at > $3)
         ORDER BY c.position, c.id LIMIT 1",
    )
    .bind(user_id)
    .bind(nonce)
    .bind(now)
    .fetch_optional(pool)
    .await
}

pub async fn user_workflow_state(pool: &PgPool, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT workflow_state FROM public.users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
}

pub struct Reset<'a> {
    pub pseudonym_id: i64,
    pub crypted: &'a str,
    pub salt: &'a str,
    pub persistence_token: &'a str,
    pub cc_id: i64,
    pub new_code: &'a str,
    /// `cc.confirm` moves an unconfirmed channel to active
    pub confirm: bool,
    /// the channel went active without policies (`consider_building_notification_policies`)
    pub build_policies: bool,
    /// `user.register` moves a pre_registered/creation_pending user
    pub register_user: Option<i64>,
    pub now: NaiveDateTime,
}

/// The `User.transaction` of `change_password`: the pseudonym's new password,
/// `cc.set_confirmation_code(reset: true)`, `cc.confirm` (building the
/// channel's notification policies when it goes active), and `user.register`.
pub async fn reset_password(
    pool: &PgPool,
    r: &Reset<'_>,
    frequency: impl Fn(Option<&str>) -> &'static str,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "UPDATE public.pseudonyms
         SET crypted_password = $2, password_salt = $3, persistence_token = $4,
             password_auto_generated = false, updated_at = $5
         WHERE id = $1",
    )
    .bind(r.pseudonym_id)
    .bind(r.crypted)
    .bind(r.salt)
    .bind(r.persistence_token)
    .bind(r.now)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE public.communication_channels
         SET confirmation_code = $2, confirmation_code_expires_at = NULL,
             workflow_state = CASE WHEN $3 THEN 'active' ELSE workflow_state END, updated_at = $4
         WHERE id = $1",
    )
    .bind(r.cc_id)
    .bind(r.new_code)
    .bind(r.confirm)
    .bind(r.now)
    .execute(&mut *tx)
    .await?;
    if r.build_policies {
        let notifications: Vec<(i64, Option<String>)> =
            sqlx::query_as("SELECT id, category FROM public.notifications").fetch_all(&mut *tx).await?;
        for (id, category) in notifications {
            sqlx::query(
                "INSERT INTO public.notification_policies (notification_id, communication_channel_id, frequency, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, $4) ON CONFLICT DO NOTHING",
            )
            .bind(id)
            .bind(r.cc_id)
            .bind(frequency(category.as_deref()))
            .bind(r.now)
            .execute(&mut *tx)
            .await?;
        }
    }
    if let Some(uid) = r.register_user {
        sqlx::query("UPDATE public.users SET workflow_state = 'registered', updated_at = $2 WHERE id = $1")
            .bind(uid)
            .bind(r.now)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await
}
