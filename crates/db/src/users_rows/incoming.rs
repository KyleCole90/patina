//! The original notification, its authenticated sender and reply context.
use chrono::{Datelike, NaiveDateTime};
use sqlx::{Error, PgConnection, PgPool};

#[derive(sqlx::FromRow)]
pub struct Original {
    pub user_id: Option<i64>,
    pub context_type: Option<String>,
    pub context_id: Option<i64>,
    pub suspended: bool,
}

pub async fn original(pool: &PgPool, id: i64) -> Result<Option<Original>, Error> {
    sqlx::query_as(
        "SELECT m.user_id, m.context_type, m.context_id,
        COALESCE((SELECT bool_and(workflow_state = 'suspended') FROM public.pseudonyms
                  WHERE user_id = m.user_id AND workflow_state <> 'deleted'), false) AS suspended
        FROM public.messages m WHERE m.id = $1 AND notification_id IS NOT NULL LIMIT 1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn channel(pool: &PgPool, user: Option<i64>, address: &str) -> Result<Option<(i64, i64, String)>, Error> {
    sqlx::query_as(
        "SELECT id, user_id, path FROM public.communication_channels
        WHERE ($1::bigint IS NULL OR user_id = $1) AND lower(path) = lower($2)
          AND workflow_state = 'active' AND path_type = 'email' ORDER BY id LIMIT 1",
    )
    .bind(user)
    .bind(address)
    .fetch_optional(pool)
    .await
}

pub async fn entry(pool: &PgPool, id: i64, mention: bool) -> Result<Option<(i64, i64, String)>, Error> {
    sqlx::query_as(
        "SELECT discussion_topic_id, id, workflow_state FROM public.discussion_entries
        WHERE id = CASE WHEN $2 THEN (SELECT discussion_entry_id FROM public.mentions WHERE id = $1) ELSE $1 END",
    )
    .bind(id)
    .bind(mention)
    .fetch_optional(pool)
    .await
}

pub async fn submission(pool: &PgPool, id: i64) -> Result<Option<(i64, Option<i64>)>, Error> {
    sqlx::query_as("SELECT submission_id, provisional_grade_id FROM public.submission_comments WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn context_member(pool: &PgPool, kind: &str, id: i64, user: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT CASE WHEN $1 = 'Group' THEN EXISTS (
        SELECT 1 FROM public.group_memberships WHERE group_id = $2 AND user_id = $3 AND workflow_state = 'accepted')
        ELSE EXISTS (SELECT 1 FROM public.enrollments WHERE course_id = $2 AND user_id = $3
                    AND workflow_state NOT IN ('deleted','rejected')) END",
    )
    .bind(kind)
    .bind(id)
    .bind(user)
    .fetch_one(pool)
    .await
}

/// A bounce has no notification or context. Keep the dispatch worker
/// together with its message even if immediate SMTP delivery later fails.
pub async fn stage_bounce(
    conn: &mut PgConnection,
    channel: &(i64, i64, String),
    from: &str,
    name: &str,
    subject: &str,
    body: &str,
    now: NaiveDateTime,
) -> Result<i64, Error> {
    let week = now.iso_week();
    sqlx::query_scalar(&format!(
        "INSERT INTO messages_{}_{:02} (id, \"to\", \"from\", subject, body, delay_for, dispatch_at,
            workflow_state, communication_channel_id, user_id, created_at, updated_at, path_type, from_name, to_email)
         VALUES (nextval('messages_id_seq'),$1,$2,$3,$4,0,$5::timestamp + interval '5 minutes','staged',$6,$7,$5,$5,'email',$8,true)
         RETURNING id",
        week.year(),
        week.week()
    ))
    .bind(&channel.2)
    .bind(from)
    .bind(subject)
    .bind(body)
    .bind(now)
    .bind(channel.0)
    .bind(channel.1)
    .bind(name)
    .fetch_one(conn)
    .await
}

pub async fn reply_recipients(pool: &PgPool, conversation: i64, message: i64, author: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT p.user_id FROM public.conversation_participants p
         JOIN public.conversation_message_participants m ON m.user_id = p.user_id AND m.conversation_message_id = $2
         JOIN public.stream_items s ON s.asset_type = 'Conversation' AND s.asset_id = p.conversation_id
         JOIN public.stream_item_instances i ON i.stream_item_id = s.id AND i.user_id = p.user_id
         WHERE p.conversation_id = $1 AND p.user_id <> $3 AND p.subscribed IS NOT FALSE ORDER BY p.user_id",
    )
    .bind(conversation)
    .bind(message)
    .bind(author)
    .fetch_all(pool)
    .await
}

pub async fn complete_bounce(pool: &PgPool, id: i64, now: NaiveDateTime) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE messages SET workflow_state = 'sent', sent_at = $2, updated_at = $2, dispatch_at = $2 WHERE id = $1 AND workflow_state = 'staged'")
        .bind(scope.stored(id)?).bind(now).execute(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    Ok(())
}
