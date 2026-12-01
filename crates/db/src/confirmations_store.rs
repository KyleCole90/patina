//! `CommunicationChannel#send_confirmation!` for `communication_channels#re_send_confirmation`:
//! the channel's save (`confirmation_sent_count`, `set_root_account_ids`) and the
//! one Registration message `BroadcastPolicy` sends to the channel itself
//! (`p.to { self }`), staged with its `MessageDispatcher::DeliverWorker` job.

use chrono::{Datelike, Duration, NaiveDateTime};
use sqlx::{FromRow, PgPool};

/// The user facts `send_confirmation!` and its broadcast read.
#[derive(Clone, Debug, FromRow)]
pub struct ConfirmUser {
    pub id: i64,
    pub name: Option<String>,
    pub workflow_state: String,
    pub locale: Option<String>,
    pub root_account_ids: Option<Vec<i64>>,
}

pub async fn user(pool: &PgPool, id: i64) -> Result<Option<ConfirmUser>, sqlx::Error> {
    sqlx::query_as("SELECT id, name, workflow_state, locale, root_account_ids FROM public.users WHERE id = $1")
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
    sqlx::query_as(&format!("SELECT {COLS} FROM public.communication_channels WHERE user_id = $1 AND id = $2"))
        .bind(user_id)
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `user.communication_channel`: the first unretired channel by position.
pub async fn default_channel(pool: &PgPool, user_id: i64) -> Result<Option<ConfirmChannel>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {COLS} FROM public.communication_channels WHERE user_id = $1 AND workflow_state <> 'retired' \
         ORDER BY position, id LIMIT 1"
    ))
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// `uniqueness_of_path`: another unretired channel of the user with the same path and type.
pub async fn path_taken(pool: &PgPool, cc: &ConfirmChannel, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.communication_channels WHERE lower(path) = lower($1) AND user_id = $2 \
         AND path_type = $3 AND workflow_state IN ('unconfirmed', 'active') AND id <> $4)",
    )
    .bind(&cc.path)
    .bind(user_id)
    .bind(&cc.path_type)
    .bind(cc.id)
    .fetch_one(pool)
    .await
}

/// One staged message to the channel.
#[derive(Clone, Debug)]
pub struct ConfirmMessage {
    pub notification_id: i64,
    pub notification_name: String,
    pub delay_for: i32,
    pub path_type: &'static str,
    pub subject: String,
    pub body: String,
    pub html_body: Option<String>,
    pub url: Option<String>,
    pub from_name: String,
    pub root_account_id: i64,
}

/// The save, then the message and its job. Returns the message id.
pub async fn send(
    pool: &PgPool,
    user: &ConfirmUser,
    cc: &ConfirmChannel,
    msg: Option<&ConfirmMessage>,
    now: NaiveDateTime,
) -> Result<Option<i64>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "UPDATE public.communication_channels SET confirmation_sent_count = $2, root_account_ids = $3, updated_at = $4 \
         WHERE id = $1",
    )
    .bind(cc.id)
    .bind(cc.confirmation_sent_count + 1)
    .bind(user.root_account_ids.clone().unwrap_or_default())
    .bind(now)
    .execute(&mut *tx)
    .await?;
    let Some(m) = msg else {
        tx.commit().await?;
        return Ok(None);
    };
    let iso = now.date().iso_week();
    let table = format!("messages_{}_{:02}", iso.year(), iso.week());
    let dispatch_at = now + Duration::seconds(m.delay_for as i64);
    let id: i64 = sqlx::query_scalar(&format!(
        "INSERT INTO public.{table} (id, \"to\", subject, delay_for, dispatch_at, workflow_state, notification_id, \
           communication_channel_id, context_id, context_type, user_id, created_at, updated_at, notification_name, \
           url, path_type, from_name, to_email, root_account_id, body, html_body) \
         VALUES (nextval('public.messages_id_seq'), $1, $2, $3, $4, 'staged', $5, $6, $6, 'CommunicationChannel', $7, $8, $8, \
           $9, $10, $11, $12, true, $13, $14, $15) RETURNING id"
    ))
    .bind(&cc.path)
    .bind(&m.subject)
    .bind(m.delay_for)
    .bind(dispatch_at)
    .bind(m.notification_id)
    .bind(cc.id)
    .bind(user.id)
    .bind(now)
    .bind(&m.notification_name)
    .bind(&m.url)
    .bind(m.path_type)
    .bind(&m.from_name)
    .bind(m.root_account_id)
    .bind(&m.body)
    .bind(&m.html_body)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO public.delayed_jobs (priority, attempts, handler, queue, run_at, created_at, updated_at, tag, max_attempts) \
         VALUES (25, 0, $1, 'canvas_queue', $2, $3, $3, 'MessageDispatcher::DeliverWorker#perform', 15)",
    )
    .bind(format!("--- !ruby/struct:MessageDispatcher::DeliverWorker\nmessage: !ruby/ActiveRecord:Message {id}\n"))
    .bind(dispatch_at)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(id))
}
