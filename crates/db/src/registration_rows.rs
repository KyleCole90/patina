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
    pub build_pseudonym_on_confirm: Option<bool>,
}

/// `CommunicationChannel.unretired.where.not(path_type: "push").find_by_confirmation_code(code)`.
pub async fn channel_by_code(pool: &PgPool, code: &str) -> Result<Option<ConfirmChannel>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, path, path_type, workflow_state, confirmation_redirect, build_pseudonym_on_confirm FROM communication_channels
         WHERE confirmation_code = $1 AND workflow_state <> 'retired' AND path_type <> 'push' LIMIT 1",
    )
    .bind(code)
    .fetch_optional(pool)
    .await
}

/// `confirm` uses the pending user's first enrollment, then the first
/// adminable account, before falling back to the domain root.
pub async fn confirmation_root(pool: &PgPool, user_id: i64, pending: bool) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COALESCE(
           (SELECT root_account_id FROM enrollments WHERE user_id = $1 AND $2 ORDER BY id LIMIT 1),
           (SELECT COALESCE(NULLIF(a.root_account_id, 0), a.id) FROM accounts a
              JOIN account_users au ON au.account_id = a.id
             WHERE au.user_id = $1 AND au.workflow_state = 'active' AND a.workflow_state = 'active'
             ORDER BY a.id LIMIT 1))",
    )
    .bind(user_id)
    .bind(pending)
    .fetch_one(pool)
    .await
}

/// The first login for a pre-registered user supplies the root account.
pub async fn first_login_account(pool: &PgPool, user_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT account_id FROM pseudonyms WHERE user_id = $1 ORDER BY position, id LIMIT 1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
}

pub async fn automatic_login(pool: &PgPool, account_id: i64, user_id: i64) -> Result<Option<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, unique_id FROM pseudonyms
          WHERE account_id = $1 AND user_id = $2 AND workflow_state = 'active' AND password_auto_generated
          ORDER BY id LIMIT 1",
    )
    .bind(account_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

#[derive(FromRow)]
pub struct Invitation {
    pub enrollment_id: i64,
    pub course_id: i64,
    pub course_name: String,
    pub root_id: i64,
    pub student: bool,
    pub uuid: String,
}

pub async fn invitation(pool: &PgPool, user_id: i64, uuid: &str) -> Result<Option<Invitation>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id AS enrollment_id, e.course_id, c.name AS course_name, c.root_account_id AS root_id,
                e.type = 'StudentEnrollment' AS student, e.uuid
           FROM enrollments e JOIN courses c ON c.id = e.course_id
          WHERE e.user_id = $1 AND e.workflow_state = 'invited' AND e.uuid = $2 ORDER BY e.id LIMIT 1",
    )
    .bind(user_id)
    .bind(uuid)
    .fetch_optional(pool)
    .await
}

#[derive(FromRow)]
pub struct MergeLogin {
    pub user_id: i64,
    pub name: String,
    pub unique_id: String,
    pub account_id: i64,
    pub account_name: String,
    pub matches_path: bool,
}

/// CommunicationChannel#merge_candidates limits the channel search before
/// de-duplicating users. Prefer the exact root login, then one per account.
pub async fn merge_logins(
    pool: &PgPool, cc: &ConfirmChannel, root_id: i64, include_current: Option<i64>,
) -> Result<Vec<MergeLogin>, sqlx::Error> {
    sqlx::query_as(
        "WITH channels AS (
           SELECT user_id FROM communication_channels
            WHERE workflow_state = 'active' AND lower(path) = lower($1) AND path_type = $2
              AND $2 <> 'push' AND user_id <> $3 LIMIT 11
         ), candidates AS (
           SELECT user_id FROM channels WHERE (SELECT count(*) FROM channels) <= 10
           UNION SELECT $5::bigint
         )
         SELECT DISTINCT ON (u.id, a.id) u.id AS user_id, COALESCE(u.name, '') AS name, p.unique_id,
                a.id AS account_id, a.name AS account_name, u.id IN (SELECT user_id FROM channels) AS matches_path
           FROM candidates ch JOIN users u ON u.id = ch.user_id
           JOIN pseudonyms p ON p.user_id = u.id AND p.workflow_state = 'active'
           JOIN accounts a ON a.id = p.account_id
          WHERE (p.account_id = $4 OR NOT EXISTS (
                   SELECT 1 FROM pseudonyms x WHERE x.user_id = u.id AND x.account_id = $4 AND x.workflow_state = 'active'))
            AND NOT EXISTS (SELECT 1 FROM user_observers l WHERE l.workflow_state = 'active'
                            AND ((l.user_id = $3 AND l.observer_id = u.id) OR (l.user_id = u.id AND l.observer_id = $3)))
          ORDER BY u.id, a.id, (p.sis_user_id IS NOT NULL) DESC, p.position, p.id",
    )
    .bind(&cc.path)
    .bind(&cc.path_type)
    .bind(cc.user_id)
    .bind(root_id)
    .bind(include_current)
    .fetch_all(pool)
    .await
}

pub async fn first_active_login(pool: &PgPool, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT unique_id FROM pseudonyms WHERE user_id = $1 AND workflow_state = 'active' ORDER BY position, id LIMIT 1")
        .bind(user_id).fetch_optional(pool).await
}

/// `@root_account.pseudonyms.active_only.by_unique_id(unique_id).exists?`.
pub async fn active_unique_id_exists(pool: &PgPool, account_id: i64, unique_id: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pseudonyms
                        WHERE account_id = $1 AND workflow_state = 'active' AND LOWER(unique_id) = LOWER($2))",
    )
    .bind(account_id)
    .bind(unique_id)
    .fetch_one(pool)
    .await
}

pub async fn email_channel(
    pool: &PgPool,
    user_id: i64,
    path: &str,
) -> Result<Option<crate::confirmations_store::ConfirmChannel>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, path, path_type, workflow_state, bounce_count, confirmation_code,
                confirmation_sent_count, build_pseudonym_on_confirm
         FROM communication_channels
         WHERE user_id = $1 AND path_type IN ('email', 'personal_email') AND LOWER(path) = LOWER($2)
         ORDER BY position, id LIMIT 1",
    )
    .bind(user_id)
    .bind(path)
    .fetch_optional(pool)
    .await
}

pub struct RegistrationEmail {
    pub channel: crate::confirmations_store::ConfirmChannel,
    pub user: crate::confirmations_store::ConfirmUser,
    pub message: Option<crate::confirmations_store::ConfirmMessage>,
}

impl RegistrationEmail {
    async fn save(&self, conn: &mut sqlx::PgConnection, now: NaiveDateTime) -> Result<i64, sqlx::Error> {
        let mut cc = self.channel.clone();
        if cc.id == 0 {
            cc.id = sqlx::query_scalar(
                "INSERT INTO communication_channels (path, path_type, position, user_id, workflow_state,
                                                            confirmation_code, bounce_count, confirmation_sent_count,
                                                            root_account_ids, created_at, updated_at)
                 VALUES ($1, $5, (SELECT COALESCE(MAX(position), 0) + 1 FROM communication_channels WHERE user_id = $2),
                         $2, 'unconfirmed', $3, 0, 0, '{}', $4, $4) RETURNING id",
            )
            .bind(&cc.path)
            .bind(self.user.id)
            .bind(&cc.confirmation_code)
            .bind(now)
            .bind(&cc.path_type)
            .fetch_one(&mut *conn)
            .await?;
        } else if cc.workflow_state == "retired" {
            sqlx::query("UPDATE communication_channels SET workflow_state = 'unconfirmed' WHERE id = $1")
                .bind(cc.id).execute(&mut *conn).await?;
        }
        if cc.workflow_state != "active" {
            crate::confirmations_store::send_in(conn, &self.user, &cc, self.message.as_ref(), false, now).await?;
        }
        Ok(cc.id)
    }
}

/// Confirming a pre-registered user's already active channel or adding an
/// address before the redirect to login.
pub async fn finish_confirmation(
    pool: &PgPool,
    register: Option<i64>,
    extra: Option<&RegistrationEmail>,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, register.unwrap_or(0)).await?;
    let mut changed = false;
    if let Some(id) = register {
        sqlx::query("UPDATE users SET workflow_state = 'registered', updated_at = $2 WHERE id = $1")
            .bind(id).bind(now).execute(&mut *scope.tx).await?;
        changed = crate::courses_rows::rebuild_account_associations(&mut scope.tx, &[id], Some(now))
            .await?.is_some_and(|ids| ids.contains(&id));
    }
    if let Some(email) = extra {
        email.save(&mut scope.tx, now).await?;
    }
    scope.tx.commit().await?;
    Ok(changed)
}

pub struct MergeConfirmation {
    pub channel_id: i64,
    pub notifications_disabled: bool,
    pub acceptance: Option<crate::enrollments_store::InvitationAcceptance>,
}

pub struct Registration<'a> {
    pub acceptance: Option<&'a crate::enrollments_store::InvitationAcceptance>,
    pub existing_login: Option<i64>,
    pub user_id: i64,
    pub root_id: i64,
    pub cc_id: i64,
    pub time_zone: Option<Option<&'a str>>,
    pub subscribe_to_emails: Option<Option<bool>>,
    pub notifications_disabled: bool,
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
    pub login_email: Option<&'a RegistrationEmail>,
    pub personal_email: Option<&'a RegistrationEmail>,
    pub spt_salt: &'a str,
    pub spt_crypted: &'a str,
    pub now: NaiveDateTime,
}

/// The `register` branch of `confirm`: the new channel (if any), `@user.save!`,
/// `@pseudonym.save!` with its account association, `cc.confirm`,
/// `@user.register`, and the `PseudonymSession` login (two logins counted, as
/// Rails' session save does, and a `SessionPersistenceToken`). Returns the
/// pseudonym id.
pub async fn register_in(tx: &mut sqlx::PgConnection, r: &Registration<'_>) -> Result<i64, sqlx::Error> {
    let login_cc = match r.login_email {
        Some(email) => email.save(tx, r.now).await?,
        None => r.cc_id,
    };
    sqlx::query(
        "UPDATE users SET time_zone = CASE WHEN $6 THEN $2 ELSE time_zone END,
                                 subscribe_to_emails = CASE WHEN $7 THEN $3 ELSE subscribe_to_emails END,
                                 preferences = COALESCE($4, preferences, E'--- {}\n'),
                                 workflow_state = 'registered', updated_at = $5
         WHERE id = $1",
    )
    .bind(r.user_id)
    .bind(r.time_zone.flatten())
    .bind(r.subscribe_to_emails.flatten())
    .bind(r.preferences)
    .bind(r.now)
    .bind(r.time_zone.is_some())
    .bind(r.subscribe_to_emails.is_some())
    .execute(&mut *tx)
    .await?;
    let pseudonym_id = if let Some(id) = r.existing_login {
        sqlx::query(
            "UPDATE pseudonyms SET crypted_password = $2, password_salt = $3, password_auto_generated = false,
                    persistence_token = $4, login_count = COALESCE(login_count, 0) + 2, failed_login_count = 0,
                    last_request_at = $5, current_login_at = $5, last_login_at = $5, current_login_ip = $6,
                    last_login_ip = $6, communication_channel_id = $7, updated_at = $5
              WHERE id = $1 AND user_id = $8 AND password_auto_generated RETURNING id",
        )
        .bind(id)
        .bind(r.crypted_password)
        .bind(r.password_salt)
        .bind(r.persistence_token)
        .bind(r.now)
        .bind(r.remote_ip)
        .bind(login_cc)
        .bind(r.user_id)
        .fetch_one(&mut *tx)
        .await?;
        id
    } else {
        sqlx::query_scalar(
        "INSERT INTO pseudonyms (user_id, account_id, workflow_state, unique_id, unique_id_normalized,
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
    .await?
    };
    crate::courses_rows::rebuild_account_associations(tx, &[r.user_id], Some(r.now)).await?;
    sqlx::query("UPDATE communication_channels SET workflow_state = 'active', updated_at = $2 WHERE id = $1")
        .bind(r.cc_id)
        .bind(r.now)
        .execute(&mut *tx)
        .await?;
    build_channel_policies(tx, r.cc_id, r.notifications_disabled, r.now).await?;
    sqlx::query(
        "INSERT INTO session_persistence_tokens (token_salt, crypted_token, pseudonym_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $4)",
    )
    .bind(r.spt_salt)
    .bind(r.spt_crypted)
    .bind(pseudonym_id)
    .bind(r.now)
    .execute(&mut *tx)
    .await?;
    if let Some(acceptance) = r.acceptance {
        acceptance.apply(tx, r.now).await?;
    }
    if let Some(email) = r.personal_email {
        email.save(tx, r.now).await?;
    }
    Ok(pseudonym_id)
}

pub struct ConfirmationLogin {
    pub account_id: i64,
    pub persistence: String,
    pub single_access: String,
    pub perishable: String,
    pub remote_ip: Option<String>,
}

/// CommunicationChannel#consider_building_pseudonym. Read the existing login
/// inside the transaction so a concurrent password change cannot be missed.
pub(crate) async fn build_login(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    cc_id: i64,
    login: &ConfirmationLogin,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let row: Option<(i64, String)> = sqlx::query_as(
        "UPDATE communication_channels SET build_pseudonym_on_confirm = false
         WHERE id = $1 AND build_pseudonym_on_confirm RETURNING user_id, path"
    ).bind(cc_id).fetch_optional(&mut **tx).await?;
    let Some((user, path)) = row else { return Ok(()) };
    sqlx::query(
        "INSERT INTO pseudonyms
            (user_id, account_id, workflow_state, unique_id, unique_id_normalized, crypted_password, password_salt,
             persistence_token, single_access_token, perishable_token, position, stuck_sis_fields, unique_ids,
             login_count, failed_login_count, last_request_at, current_login_at, current_login_ip, created_at, updated_at)
         SELECT $1, $2, 'active', $3, LOWER($3), p.crypted_password, p.password_salt,
                $4, $5, $6, (SELECT COALESCE(MAX(position),0)+1 FROM pseudonyms WHERE user_id=$1),
                'unique_id,workflow_state', '{}', 1, 0, $7, $7, $8, $7, $7
         FROM pseudonyms p
         WHERE p.user_id = $1 AND p.account_id = $2 AND p.workflow_state = 'active'
           AND NOT EXISTS (SELECT 1 FROM pseudonyms WHERE account_id=$2 AND workflow_state='active'
                            AND unique_id_normalized=LOWER($3))
         ORDER BY p.id LIMIT 1"
    ).bind(user).bind(login.account_id).bind(path).bind(&login.persistence).bind(&login.single_access)
        .bind(&login.perishable).bind(now).bind(login.remote_ip.as_deref()).execute(&mut **tx).await?;
    Ok(())
}

/// `cc.confirm` and `@user.touch` in one transaction.
pub async fn confirm_registered_channel(
    pool: &PgPool,
    cc_id: i64,
    user_id: i64,
    notifications_disabled: bool,
    extra: Option<&RegistrationEmail>,
    login: Option<&ConfirmationLogin>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    if let Some(email) = extra {
        email.save(&mut tx, now).await?;
    }
    if let Some(login) = login {
        build_login(&mut tx, cc_id, login, now).await?;
    }
    activate_channel(&mut tx, cc_id, user_id, notifications_disabled, now).await?;
    tx.commit().await
}

pub(crate) async fn activate_channel(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    cc_id: i64,
    user_id: i64,
    notifications_disabled: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE communication_channels SET workflow_state = 'active', updated_at = $2,
             root_account_ids = (SELECT root_account_ids FROM users WHERE id = $3)
         WHERE id = $1",
    )
    .bind(cc_id)
    .bind(now)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    build_channel_policies(tx, cc_id, notifications_disabled, now).await?;
    sqlx::query("UPDATE users SET updated_at = $2 WHERE id = $1")
        .bind(user_id)
        .bind(now)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// `NotificationPolicy.build_policies_for_channel` when a channel goes active:
/// a default policy per notification (`Notification.all`), unless it has any.
pub(crate) async fn build_policies_for_channel(
    tx: &mut sqlx::PgConnection,
    cc_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    build_channel_policies(tx, cc_id, false, now).await
}

/// The same, with `default_notifications_disabled` turning each policy off.
pub(crate) async fn build_channel_policies(
    tx: &mut sqlx::PgConnection,
    cc_id: i64,
    notifications_disabled: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let notifications: Vec<(i64, Option<String>)> =
        sqlx::query_as("SELECT id, category FROM notifications ORDER BY id").fetch_all(&mut *tx).await?;
    build_policies_from(tx, cc_id, &notifications, notifications_disabled, now).await
}

/// The same with the notifications given: `Notification` is unsharded, so
/// a channel on another shard takes the default shard's list.
pub async fn build_policies_from(
    tx: &mut sqlx::PgConnection,
    cc_id: i64,
    notifications: &[(i64, Option<String>)],
    notifications_disabled: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let has_policies: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM notification_policies WHERE communication_channel_id = $1)")
            .bind(cc_id)
            .fetch_one(&mut *tx)
            .await?;
    if has_policies {
        return Ok(());
    }
    for (id, category) in notifications {
        sqlx::query(
            "INSERT INTO notification_policies (notification_id, communication_channel_id, frequency, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $4) ON CONFLICT DO NOTHING",
        )
        .bind(*id)
        .bind(cc_id)
        .bind(if notifications_disabled { "never" } else { crate::notify_store::default_frequency(category.as_deref().unwrap_or("")) })
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    Ok(())
}

/// Transferring an invitation changes its owner and accepts it in one save.
/// Require the original invite to still belong to the confirming user.
pub async fn transfer_invitation(
    pool: &PgPool,
    original: i64,
    plan: &crate::enrollments_store::InvitationAcceptance,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let e = &plan.enrollment;
    let mut scope = crate::shards::WriteScope::for_parent(pool, original).await?;
    sqlx::query_scalar::<_, i64>(
        "UPDATE enrollments SET user_id = $1 WHERE id = $2 AND user_id = $3 AND workflow_state = 'invited' RETURNING id",
    ).bind(e.user_id).bind(e.id).bind(scope.stored(original)?).fetch_one(&mut *scope.tx).await?;
    plan.apply(&mut scope.tx, now).await?;
    crate::enrollments_store::touch_user(&mut scope.tx, original, now).await?;
    // accept saves a workflow change on an existing enrollment. Neither
    // user is re-associated until a later account association refresh.
    scope.tx.commit().await
}
