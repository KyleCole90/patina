//! `CommunicationChannelsController#confirm` (`/register/:nonce`): the channel
//! lookup and the creation_pending registration writes.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

#[derive(Debug, Clone, FromRow)]
pub struct ConfirmChannel {
    pub id: i64,
    pub user_id: i64,
    pub path: String,
    pub path_type: String,
    pub workflow_state: String,
    pub confirmation_redirect: Option<String>,
}

/// `CommunicationChannel.unretired.where.not(path_type: "push").find_by_confirmation_code(code)`.
pub async fn channel_by_code(pool: &PgPool, code: &str) -> Result<Option<ConfirmChannel>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, path, path_type, workflow_state, confirmation_redirect FROM public.communication_channels
         WHERE confirmation_code = $1 AND workflow_state <> 'retired' AND path_type <> 'push' LIMIT 1",
    )
    .bind(code)
    .fetch_optional(pool)
    .await
}

/// Whatever would make Rails pick a root account other than the domain's for a
/// creation_pending user: any enrollment (`@user.enrollments.first`) or any
/// admin role (`@user.adminable_accounts`).
pub async fn user_has_enrollments_or_admin(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.enrollments WHERE user_id = $1)
             OR EXISTS (SELECT 1 FROM public.account_users WHERE user_id = $1)",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Any active login of `user_id` on `account_id` (the auto-generated-password
/// login Rails would reuse, or one that makes `cc.active?` users registrable).
pub async fn user_has_active_pseudonym(pool: &PgPool, account_id: i64, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.pseudonyms WHERE account_id = $1 AND user_id = $2 AND workflow_state = 'active')",
    )
    .bind(account_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `@root_account.pseudonyms.active_only.by_unique_id(unique_id).exists?`.
pub async fn active_unique_id_exists(pool: &PgPool, account_id: i64, unique_id: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.pseudonyms
                        WHERE account_id = $1 AND workflow_state = 'active' AND LOWER(unique_id) = LOWER($2))",
    )
    .bind(account_id)
    .bind(unique_id)
    .fetch_one(pool)
    .await
}

/// Any email channel of the user at `path` (`communication_channels.email.by_path`).
pub async fn user_email_channel_exists(pool: &PgPool, user_id: i64, path: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.communication_channels
                        WHERE user_id = $1 AND path_type = 'email' AND LOWER(path) = LOWER($2))",
    )
    .bind(user_id)
    .bind(path)
    .fetch_one(pool)
    .await
}

pub struct Registration<'a> {
    pub user_id: i64,
    pub root_id: i64,
    pub cc_id: i64,
    pub time_zone: Option<&'a str>,
    pub subscribe_to_emails: Option<bool>,
    /// The user's whole new `preferences` YAML, when terms were accepted.
    pub preferences: Option<&'a str>,
    pub unique_id: &'a str,
    pub unique_id_normalized: &'a str,
    pub crypted_password: &'a str,
    pub password_salt: &'a str,
    pub persistence_token: &'a str,
    pub single_access_token: &'a str,
    pub perishable_token: &'a str,
    pub remote_ip: Option<&'a str>,
    /// A new unconfirmed email channel for a login that isn't the confirmed
    /// path: `(confirmation_code)`.
    pub new_cc_code: Option<&'a str>,
    pub spt_salt: &'a str,
    pub spt_crypted: &'a str,
    pub now: NaiveDateTime,
}

/// The `register` branch of `confirm`: the new channel (if any), `@user.save!`,
/// `@pseudonym.save!` with its account association, `cc.confirm`,
/// `@user.register`, and the `PseudonymSession` login (two logins counted, as
/// Rails' session save does, and a `SessionPersistenceToken`). Returns the
/// pseudonym id.
pub async fn register(pool: &PgPool, r: &Registration<'_>) -> Result<i64, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let login_cc = match r.new_cc_code {
        Some(code) => {
            sqlx::query_scalar::<_, i64>(
                "INSERT INTO public.communication_channels (path, path_type, position, user_id, workflow_state,
                                                            confirmation_code, bounce_count, confirmation_sent_count,
                                                            root_account_ids, created_at, updated_at)
                 VALUES ($1, 'email',
                         (SELECT COALESCE(MAX(position), 0) + 1 FROM public.communication_channels WHERE user_id = $2),
                         $2, 'unconfirmed', $3, 0, 1, '{}', $4, $4) RETURNING id",
            )
            .bind(r.unique_id)
            .bind(r.user_id)
            .bind(code)
            .bind(r.now)
            .fetch_one(&mut *tx)
            .await?
        }
        None => r.cc_id,
    };
    sqlx::query(
        "UPDATE public.users SET time_zone = COALESCE($2, time_zone),
                                 subscribe_to_emails = COALESCE($3, subscribe_to_emails),
                                 preferences = COALESCE($4, preferences, E'--- {}\n'),
                                 workflow_state = 'registered', updated_at = $5
         WHERE id = $1",
    )
    .bind(r.user_id)
    .bind(r.time_zone)
    .bind(r.subscribe_to_emails)
    .bind(r.preferences)
    .bind(r.now)
    .execute(&mut *tx)
    .await?;
    let pseudonym_id: i64 = sqlx::query_scalar(
        "INSERT INTO public.pseudonyms (user_id, account_id, workflow_state, unique_id, unique_id_normalized,
                                        crypted_password, password_salt, password_auto_generated, persistence_token,
                                        single_access_token, perishable_token, position, stuck_sis_fields, unique_ids,
                                        login_count, failed_login_count, last_request_at, current_login_at, last_login_at,
                                        current_login_ip, last_login_ip, communication_channel_id, created_at, updated_at)
         VALUES ($1, $2, 'active', $3, $4, $5, $6, false, $7, $8, $9, 1, 'unique_id,workflow_state', '{}',
                 2, 0, $10, $10, $10, $11, $11, $12, $10, $10) RETURNING id",
    )
    .bind(r.user_id)
    .bind(r.root_id)
    .bind(r.unique_id)
    .bind(r.unique_id_normalized)
    .bind(r.crypted_password)
    .bind(r.password_salt)
    .bind(r.persistence_token)
    .bind(r.single_access_token)
    .bind(r.perishable_token)
    .bind(r.now)
    .bind(r.remote_ip)
    .bind(login_cc)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO public.user_account_associations (user_id, account_id, root_account_id, depth, created_at, updated_at)
         VALUES ($1, $2, $2, 0, $3, $3) ON CONFLICT DO NOTHING",
    )
    .bind(r.user_id)
    .bind(r.root_id)
    .bind(r.now)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE public.communication_channels SET workflow_state = 'active', updated_at = $2 WHERE id = $1")
        .bind(r.cc_id)
        .bind(r.now)
        .execute(&mut *tx)
        .await?;
    build_policies_for_channel(&mut tx, r.cc_id, r.now).await?;
    sqlx::query(
        "INSERT INTO public.session_persistence_tokens (token_salt, crypted_token, pseudonym_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $4)",
    )
    .bind(r.spt_salt)
    .bind(r.spt_crypted)
    .bind(pseudonym_id)
    .bind(r.now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(pseudonym_id)
}

/// `cc.confirm` and `@user.touch` in `User.transaction`, for a registered
/// user confirming their own channel: `set_root_account_ids` from the user,
/// then (the channel just went active) `NotificationPolicy.build_policies_for_channel`
/// over `Notification.all` with each one's default frequency. `None` when the
/// channel would also build a pseudonym (`build_pseudonym_on_confirm`).
pub async fn confirm_registered_channel(
    pool: &PgPool,
    cc_id: i64,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<Option<()>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let build: Option<bool> =
        sqlx::query_scalar("SELECT build_pseudonym_on_confirm FROM public.communication_channels WHERE id = $1")
            .bind(cc_id)
            .fetch_one(&mut *tx)
            .await?;
    if build == Some(true) {
        return Ok(None);
    }
    sqlx::query(
        "UPDATE public.communication_channels SET workflow_state = 'active', updated_at = $2,
             root_account_ids = (SELECT root_account_ids FROM public.users WHERE id = $3)
         WHERE id = $1",
    )
    .bind(cc_id)
    .bind(now)
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    build_policies_for_channel(&mut tx, cc_id, now).await?;
    sqlx::query("UPDATE public.users SET updated_at = $2 WHERE id = $1")
        .bind(user_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Some(()))
}

/// `NotificationPolicy.build_policies_for_channel` when a channel goes active:
/// a default policy per notification (`Notification.all`), unless it has any.
pub(crate) async fn build_policies_for_channel(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    cc_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let has_policies: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.notification_policies WHERE communication_channel_id = $1)")
            .bind(cc_id)
            .fetch_one(&mut **tx)
            .await?;
    if has_policies {
        return Ok(());
    }
    let notifications: Vec<(i64, Option<String>)> =
        sqlx::query_as("SELECT id, category FROM public.notifications").fetch_all(&mut **tx).await?;
    for (id, category) in notifications {
        sqlx::query(
            "INSERT INTO public.notification_policies (notification_id, communication_channel_id, frequency, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $4) ON CONFLICT DO NOTHING",
        )
        .bind(id)
        .bind(cc_id)
        .bind(crate::notify_store::default_frequency(category.as_deref().unwrap_or("")))
        .bind(now)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}
