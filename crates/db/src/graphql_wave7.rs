//! Rows for wave 7 GraphQL operations (`routes/graphql/ops_wave7.rs`).

use chrono::NaiveDateTime;
use sqlx::PgPool;

/// Saves the participant columns `UpdateDiscussionTopicParticipant` sets.
pub async fn update_topic_participant_prefs(
    pool: &PgPool,
    id: i64,
    expanded: Option<bool>,
    preferred_language: Option<&str>,
    sort_order: &str,
    summary_enabled: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.discussion_topic_participants \
         SET expanded = $1, preferred_language = $2, sort_order = $3, \
             summary_enabled = $4, updated_at = $5 WHERE id = $6",
    )
    .bind(expanded)
    .bind(preferred_language)
    .bind(sort_order)
    .bind(summary_enabled)
    .bind(now)
    .bind(id)
    .execute(pool)
    .await
    .map(drop)
}

/// `DiscussionEntryParticipant.upsert_for_entries` for one entry with a
/// `new_state` (and optional `forced`). Like Rails it sets no timestamps on
/// update and skips rows whose columns already match. Returns whether a row
/// was inserted or updated (Rails' returned ids).
pub async fn upsert_entry_state(
    pool: &PgPool,
    entry_id: i64,
    user_id: i64,
    root_account_id: i64,
    new_state: &str,
    forced: Option<bool>,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let read_at = (new_state == "read").then_some(now);
    let res = match forced {
        Some(f) => {
            sqlx::query(
                "INSERT INTO public.discussion_entry_participants \
                 (discussion_entry_id, user_id, root_account_id, workflow_state, read_at, forced_read_state) \
                 VALUES ($1, $2, $3, $4, $5, $6) \
                 ON CONFLICT (discussion_entry_id, user_id) \
                 DO UPDATE SET forced_read_state = $6, workflow_state = $4, read_at = $5 \
                 WHERE (discussion_entry_participants.forced_read_state, \
                        discussion_entry_participants.workflow_state, \
                        discussion_entry_participants.read_at) \
                       IS DISTINCT FROM ($6, $4::varchar, $5::timestamp)",
            )
            .bind(entry_id)
            .bind(user_id)
            .bind(root_account_id)
            .bind(new_state)
            .bind(read_at)
            .bind(f)
            .execute(pool)
            .await?
        }
        None => {
            sqlx::query(
                "INSERT INTO public.discussion_entry_participants \
                 (discussion_entry_id, user_id, root_account_id, workflow_state, read_at) \
                 VALUES ($1, $2, $3, $4, $5) \
                 ON CONFLICT (discussion_entry_id, user_id) \
                 DO UPDATE SET workflow_state = $4, read_at = $5 \
                 WHERE (discussion_entry_participants.workflow_state, \
                        discussion_entry_participants.read_at) \
                       IS DISTINCT FROM ($4::varchar, $5::timestamp)",
            )
            .bind(entry_id)
            .bind(user_id)
            .bind(root_account_id)
            .bind(new_state)
            .bind(read_at)
            .execute(pool)
            .await?
        }
    };
    Ok(res.rows_affected() > 0)
}

/// Active (`workflow_state <> 'deleted'`) entries among `ids`.
pub async fn active_entry_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.discussion_entries \
         WHERE id = ANY($1) AND workflow_state <> 'deleted'",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `DiscussionEntry#change_rating` without the materialized view refresh:
/// locks the entry, skips an unchanged rating, upserts the participant's
/// rating (no timestamps on update, like Rails' raw upsert) and moves the
/// entry's aggregates. Returns whether the rating changed.
pub async fn change_rating(
    pool: &PgPool,
    entry_id: i64,
    user_id: i64,
    root_account_id: i64,
    new_rating: i32,
) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT id FROM public.discussion_entries WHERE id = $1 FOR UPDATE")
        .bind(entry_id)
        .execute(&mut *tx)
        .await?;
    let old: Option<i32> = sqlx::query_scalar(
        "SELECT rating FROM public.discussion_entry_participants \
         WHERE discussion_entry_id = $1 AND user_id = $2",
    )
    .bind(entry_id)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?
    .flatten();
    if old == Some(new_rating) {
        tx.rollback().await?;
        return Ok(false);
    }
    sqlx::query(
        "INSERT INTO public.discussion_entry_participants \
         (discussion_entry_id, user_id, root_account_id, workflow_state, read_at, rating) \
         VALUES ($1, $2, $3, 'unread', NULL, $4) \
         ON CONFLICT (discussion_entry_id, user_id) \
         DO UPDATE SET rating = $4 \
         WHERE (discussion_entry_participants.rating) IS DISTINCT FROM ($4)",
    )
    .bind(entry_id)
    .bind(user_id)
    .bind(root_account_id)
    .bind(new_rating)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE public.discussion_entries \
         SET rating_count = COALESCE(rating_count, 0) + $1, \
             rating_sum = COALESCE(rating_sum, 0) + $2 WHERE id = $3",
    )
    .bind(1 - i32::from(old.is_some()))
    .bind(new_rating - old.unwrap_or(0))
    .bind(entry_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}
