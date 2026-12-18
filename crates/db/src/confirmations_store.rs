//! `CommunicationChannel#send_confirmation!` for `communication_channels#re_send_confirmation`:
//! the channel's save (`confirmation_sent_count`, `set_root_account_ids`) and the
//! one Registration message `BroadcastPolicy` sends to the channel itself
//! (`p.to { self }`), staged with its `MessageDispatcher::DeliverWorker` job.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

/// The user facts `send_confirmation!` and its broadcast read.
#[derive(Clone, Debug, FromRow)]
pub struct ConfirmUser {
    pub id: i64,
    pub name: Option<String>,
    pub short_name: Option<String>,
    pub otp_communication_channel_id: Option<i64>,
    pub workflow_state: String,
    pub locale: Option<String>,
    pub root_account_ids: Option<Vec<i64>>,
}

pub async fn user(pool: &PgPool, id: i64) -> Result<Option<ConfirmUser>, sqlx::Error> {
    sqlx::query_as("SELECT id, name, short_name, otp_communication_channel_id, workflow_state, locale, root_account_ids FROM users WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ConfirmChannel {
    pub id: i64,
    pub path: String,
    pub path_type: String,
    pub workflow_state: String,
    pub bounce_count: i32,
    pub confirmation_code: Option<String>,
    pub confirmation_sent_count: i32,
    pub build_pseudonym_on_confirm: Option<bool>,
}

const COLS: &str = "id, path, path_type, workflow_state, bounce_count, confirmation_code, confirmation_sent_count, build_pseudonym_on_confirm";

/// `user.communication_channels.find(id)` (retired ones included).
pub async fn channel(pool: &PgPool, user_id: i64, id: i64) -> Result<Option<ConfirmChannel>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {COLS} FROM communication_channels WHERE user_id = $1 AND id = $2"))
        .bind(user_id)
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `user.communication_channel`: the first unretired channel by position.
pub async fn default_channel(pool: &PgPool, user_id: i64) -> Result<Option<ConfirmChannel>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {COLS} FROM communication_channels WHERE user_id = $1 AND workflow_state <> 'retired' \
         ORDER BY position, id LIMIT 1"
    ))
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// `uniqueness_of_path`: another unretired channel of the user with the same path and type.
pub async fn path_taken(pool: &PgPool, cc: &ConfirmChannel, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM communication_channels WHERE lower(path) = lower($1) AND user_id = $2 \
         AND path_type = $3 AND workflow_state IN ('unconfirmed', 'active') AND id <> $4)",
    )
    .bind(&cc.path)
    .bind(user_id)
    .bind(if cc.path_type == "personal_email" { "email" } else { &cc.path_type })
    .bind(cc.id)
    .fetch_one(pool)
    .await
}

/// `asset.pseudonym || asset.user.pseudonym` in confirm_registration.
pub async fn registration_settings(pool: &PgPool, user: i64, path: &str) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar::<_, Option<String>>(
        "SELECT a.settings FROM pseudonyms p JOIN accounts a ON p.account_id = a.id
          WHERE p.user_id = $1 AND (LOWER(p.unique_id) = LOWER($2) OR p.workflow_state <> 'deleted')
          ORDER BY (LOWER(p.unique_id) = LOWER($2)) DESC NULLS LAST, p.position, p.id LIMIT 1",
    )
    .bind(user)
    .bind(path)
    .fetch_optional(pool)
    .await
    .map(Option::flatten)
}

/// One staged message to the channel.
#[derive(Clone, Debug)]
pub struct ConfirmMessage {
    pub notification: crate::notify_store::Notification,
    pub path_type: &'static str,
    pub rendered: crate::notify_store::Rendered,
    pub root_account_id: i64,
}

impl ConfirmMessage {
    /// Broadcast directly to this channel, bypassing notification preferences.
    pub async fn stage(
        &self,
        conn: &mut sqlx::PgConnection,
        user_id: i64,
        cc: &ConfirmChannel,
        pseudonym_id: Option<i64>,
        now: NaiveDateTime,
    ) -> Result<(), sqlx::Error> {
        use crate::notify_store::{Delivery, Plan, write_on};
        let plan = Plan {
            deliveries: vec![Delivery { user_id, channel_id: cc.id, to: cc.path.clone() }],
            ..Plan::default()
        };
        let (kind, id) = match pseudonym_id {
            Some(id) => {
                // Pseudonym#send_confirmation! and #send_registration_notification!
                // save the login, including an existing pending registration.
                sqlx::query("UPDATE pseudonyms SET updated_at = $2 WHERE id = $1 AND updated_at IS DISTINCT FROM $2")
                    .bind(id).bind(now).execute(&mut *conn).await?;
                ("Pseudonym", id)
            },
            None => ("CommunicationChannel", cc.id),
        };
        write_on(
            conn, &self.notification, &plan, kind, id, Some(self.root_account_id),
            std::slice::from_ref(&self.rendered), self.path_type, now,
        ).await?;
        Ok(())
    }
}

impl ConfirmMessage {
    /// `send_confirmation!`'s broadcast after the channel saved in its own
    /// transaction: the message on the user's shard, its job on the channel's.
    pub async fn deliver(&self, pool: &PgPool, user_id: i64, cc: &ConfirmChannel, now: NaiveDateTime) -> Result<(), sqlx::Error> {
        use crate::notify_store::{Delivery, Plan};
        let mut plan = Plan {
            deliveries: vec![Delivery { user_id, channel_id: cc.id, to: cc.path.clone() }],
            ..Plan::default()
        };
        plan.paths.insert(cc.id, self.path_type.to_owned());
        let root = channel_root_account(pool, user_id, &cc.path).await?;
        crate::notify_store::write(
            pool, &self.notification, &plan, "CommunicationChannel", cc.id, root,
            std::slice::from_ref(&self.rendered), now,
        ).await?;
        Ok(())
    }
}

/// `Message#context_root_account` for a channel: `CommunicationChannel#context`
/// is the account of the login matching the path, else of the user's first
/// undeleted login; the message stores that account's root.
async fn channel_root_account(pool: &PgPool, user_id: i64, path: &str) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COALESCE(NULLIF(a.root_account_id, 0), a.id) FROM pseudonyms p JOIN accounts a ON a.id = p.account_id \
         WHERE p.user_id = $1 AND (LOWER(p.unique_id) = LOWER($2) OR p.workflow_state <> 'deleted') \
         ORDER BY LOWER(p.unique_id) = LOWER($2) DESC, p.position, p.id LIMIT 1",
    )
    .bind(user_id)
    .bind(path)
    .fetch_optional(pool)
    .await
}

/// The channel save, its optional login and the message and its job.
/// Returns whether the user gained a root account association.
pub async fn send(
    pool: &PgPool,
    user: &ConfirmUser,
    cc: &ConfirmChannel,
    msg: Option<&ConfirmMessage>,
    login: Option<&crate::auth_rows::NewPseudonym<'_>>,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let mut gained = false;
    if let Some(p) = login {
        crate::auth_rows::insert_pseudonym_on(&mut tx, p).await?;
        if !matches!(user.workflow_state.as_str(), "creation_pending" | "deleted") {
            gained = crate::auth_rows::ensure_user_account_association_on(&mut tx, p.account_id, user.id, now).await?;
        }
    }
    send_in(&mut tx, user, cc, msg, login.is_some(), now).await?;
    tx.commit().await?;
    Ok(gained)
}

/// The channel save and its message, inside the caller's transaction.
pub(crate) async fn send_in(
    conn: &mut sqlx::PgConnection,
    user: &ConfirmUser,
    cc: &ConfirmChannel,
    msg: Option<&ConfirmMessage>,
    built_login: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE communication_channels SET confirmation_sent_count = $2, root_account_ids = $3, updated_at = $4, confirmation_code = $5, \
                build_pseudonym_on_confirm = CASE WHEN $6 THEN FALSE ELSE build_pseudonym_on_confirm END \
         WHERE id = $1",
    )
    .bind(cc.id)
    .bind(cc.confirmation_sent_count + 1)
    .bind(user.root_account_ids.clone().unwrap_or_default())
    .bind(now)
    .bind(&cc.confirmation_code)
    .bind(built_login)
    .execute(&mut *conn)
    .await?;
    if let Some(m) = msg {
        m.stage(conn, user.id, cc, None, now).await?;
    }
    Ok(())
}

/// The enrollment is looked up on the active shard by both id and user,
/// before checking whether the sender may add a user in this role.
#[derive(FromRow)]
pub struct Invitation {
    pub id: i64,
    pub kind: String,
    pub state: String,
    pub self_enrolled: Option<bool>,
    pub course_id: i64,
    pub course: String,
    pub account: String,
    pub template: Option<bool>,
    pub root: i64,
    pub role: Option<String>,
    pub uuid: Option<String>,
    pub login: Option<String>,
}

pub async fn invitation(pool: &PgPool, id: i64, user: i64) -> Result<Option<Invitation>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id, e.type AS kind, e.workflow_state AS state, e.self_enrolled,
                e.course_id, c.name AS course, a.name AS account, c.template, c.root_account_id AS root,
                CASE WHEN r.workflow_state <> 'built_in' THEN r.name END AS role, e.uuid,
                (SELECT p.unique_id FROM pseudonyms p WHERE p.user_id = e.user_id
                    AND p.workflow_state <> 'deleted' ORDER BY p.position, p.id LIMIT 1) AS login
           FROM enrollments e JOIN courses c ON c.id = e.course_id
           JOIN accounts a ON c.root_account_id = a.id
           LEFT JOIN roles r ON r.id = e.role_id
          WHERE e.id = $1 AND e.user_id = $2",
    )
    .bind(id)
    .bind(user)
    .fetch_optional(pool)
    .await
}
