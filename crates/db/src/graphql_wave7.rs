//! Rows for wave 7 GraphQL operations (`routes/graphql/ops_wave7.rs`).

use std::collections::HashMap;

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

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
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query(
        "UPDATE discussion_topic_participants \
         SET expanded = $1, preferred_language = $2, sort_order = $3, \
             summary_enabled = $4, updated_at = $5 WHERE id = $6",
    )
    .bind(expanded)
    .bind(preferred_language)
    .bind(sort_order)
    .bind(summary_enabled)
    .bind(now)
    .bind(scope.stored(id)?)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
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
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    let read_at = (new_state == "read").then_some(now);
    let res = match forced {
        Some(f) => {
            sqlx::query(
                "INSERT INTO discussion_entry_participants \
                 (discussion_entry_id, user_id, root_account_id, workflow_state, read_at, forced_read_state) \
                 VALUES ($1, $2, $3, $4, $5, $6) \
                 ON CONFLICT (discussion_entry_id, user_id) \
                 DO UPDATE SET forced_read_state = $6, workflow_state = $4, read_at = $5 \
                 WHERE (discussion_entry_participants.forced_read_state, \
                        discussion_entry_participants.workflow_state, \
                        discussion_entry_participants.read_at) \
                       IS DISTINCT FROM ($6, $4::varchar, $5::timestamp)",
            )
            .bind(scope.stored(entry_id)?)
            .bind(scope.stored(user_id)?)
            .bind(scope.stored(root_account_id)?)
            .bind(new_state)
            .bind(read_at)
            .bind(f)
            .execute(&mut *scope.tx)
            .await?
        }
        None => {
            sqlx::query(
                "INSERT INTO discussion_entry_participants \
                 (discussion_entry_id, user_id, root_account_id, workflow_state, read_at) \
                 VALUES ($1, $2, $3, $4, $5) \
                 ON CONFLICT (discussion_entry_id, user_id) \
                 DO UPDATE SET workflow_state = $4, read_at = $5 \
                 WHERE (discussion_entry_participants.workflow_state, \
                        discussion_entry_participants.read_at) \
                       IS DISTINCT FROM ($4::varchar, $5::timestamp)",
            )
            .bind(scope.stored(entry_id)?)
            .bind(scope.stored(user_id)?)
            .bind(scope.stored(root_account_id)?)
            .bind(new_state)
            .bind(read_at)
            .execute(&mut *scope.tx)
            .await?
        }
    };
    let __res = res.rows_affected() > 0;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Active (`workflow_state <> 'deleted'`) entries among `ids`.
pub async fn active_entry_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM discussion_entries \
         WHERE id = ANY($1) AND workflow_state <> 'deleted'",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `DiscussionEntry#change_rating` without the materialized view refresh:
/// locks the entry, skips an unchanged rating, upserts the participant's
/// rating (no timestamps on update, like Rails' raw upsert) and moves the
/// `DiscussionEntryParticipant.upsert_for_entries(report_type:)`: true when a
/// row was inserted or changed (its `RETURNING id`), which is when
/// `change_report_type` enqueues the report notification.
pub async fn change_report_type(
    pool: &PgPool,
    entry_id: i64,
    user_id: i64,
    root_account_id: i64,
    report_type: &str,
) -> Result<bool, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    let id: Option<i64> = sqlx::query_scalar(
        "INSERT INTO discussion_entry_participants \
         (discussion_entry_id, user_id, root_account_id, workflow_state, read_at, report_type) \
         VALUES ($1, $2, $3, 'unread', NULL, $4) \
         ON CONFLICT (discussion_entry_id, user_id) \
         DO UPDATE SET report_type = $4 \
         WHERE (discussion_entry_participants.report_type) IS DISTINCT FROM ($4) \
         RETURNING id",
    )
    .bind(scope.stored(entry_id)?)
    .bind(scope.stored(user_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(report_type)
    .fetch_optional(&mut *scope.tx)
    .await?;
    let __res = id.is_some();
    scope.tx.commit().await?;
    Ok(__res)
}

/// entry's aggregates. Returns whether the rating changed.
pub async fn change_rating(
    pool: &PgPool,
    entry_id: i64,
    user_id: i64,
    root_account_id: i64,
    new_rating: i32,
) -> Result<bool, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    sqlx::query("SELECT id FROM discussion_entries WHERE id = $1 FOR UPDATE")
        .bind(scope.stored(entry_id)?)
        .execute(&mut *scope.tx)
        .await?;
    let old: Option<i32> = sqlx::query_scalar(
        "SELECT rating FROM discussion_entry_participants \
         WHERE discussion_entry_id = $1 AND user_id = $2",
    )
    .bind(scope.stored(entry_id)?)
    .bind(scope.stored(user_id)?)
    .fetch_optional(&mut *scope.tx)
    .await?
    .flatten();
    if old == Some(new_rating) {
        scope.tx.rollback().await?;
        return Ok(false);
    }
    sqlx::query(
        "INSERT INTO discussion_entry_participants \
         (discussion_entry_id, user_id, root_account_id, workflow_state, read_at, rating) \
         VALUES ($1, $2, $3, 'unread', NULL, $4) \
         ON CONFLICT (discussion_entry_id, user_id) \
         DO UPDATE SET rating = $4 \
         WHERE (discussion_entry_participants.rating) IS DISTINCT FROM ($4)",
    )
    .bind(scope.stored(entry_id)?)
    .bind(scope.stored(user_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(new_rating)
    .execute(&mut *scope.tx)
    .await?;
    sqlx::query(
        "UPDATE discussion_entries \
         SET rating_count = COALESCE(rating_count, 0) + $1, \
             rating_sum = COALESCE(rating_sum, 0) + $2 WHERE id = $3",
    )
    .bind(1 - i32::from(old.is_some()))
    .bind(new_rating - old.unwrap_or(0))
    .bind(scope.stored(entry_id)?)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(true)
}

pub async fn has_any_notification(pool: &PgPool, names: &[&str]) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.notifications WHERE name = ANY($1))")
        .bind(names)
        .fetch_one(pool)
        .await
}

pub async fn has_context_module_tags_for_topics(
    pool: &PgPool,
    topic_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS ( \
           SELECT 1 FROM content_tags \
           WHERE content_type = 'DiscussionTopic' \
             AND content_id = ANY($1) \
             AND tag_type = 'context_module' \
             AND workflow_state <> 'deleted' \
         )",
    )
    .bind(topic_ids)
    .fetch_one(pool)
    .await
}

pub async fn has_active_overrides_for_topic(
    pool: &PgPool,
    topic_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS ( \
           SELECT 1 FROM assignment_overrides \
           WHERE discussion_topic_id = $1 AND workflow_state = 'active' \
         )",
    )
    .bind(topic_id)
    .fetch_one(pool)
    .await
}

pub async fn entry_exists(pool: &PgPool, entry_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM discussion_entries WHERE id = $1)")
        .bind(entry_id)
        .fetch_one(pool)
        .await
}

pub async fn find_attachment_owner(
    pool: &PgPool,
    attachment_id: i64,
) -> Result<Option<Option<i64>>, sqlx::Error> {
    let row: Option<(Option<i64>,)> =
        sqlx::query_as("SELECT user_id FROM attachments WHERE id = $1")
            .bind(attachment_id)
            .fetch_optional(pool)
            .await?;
    Ok(row.map(|(u,)| u))
}

pub async fn find_entry_for_parent(
    pool: &PgPool,
    topic_id: i64,
    entry_id: i64,
) -> Result<Option<(i64, Option<i64>, Option<i32>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, root_entry_id, depth FROM discussion_entries \
         WHERE id = $1 AND discussion_topic_id = $2",
    )
    .bind(entry_id)
    .bind(topic_id)
    .fetch_optional(pool)
    .await
}

pub struct CreateEntryInput<'a> {
    pub topic_id: i64,
    pub root_topic_id: Option<i64>,
    pub user_id: i64,
    pub root_account_id: i64,
    pub message: Option<&'a str>,
    pub parent_id: Option<i64>,
    pub root_entry_id: Option<i64>,
    pub depth: i32,
    pub attachment_id: Option<i64>,
    pub quoted_entry_id: Option<i64>,
    pub is_anonymous_author: bool,
    pub update_last_reply_at: bool,
    pub now: NaiveDateTime,
}

/// Inserts a new `discussion_entries` row, its initial v1 `discussion_entry_versions`
/// row, and touches the topic (+ `last_reply_at` when stale/nil and `root_topic` if any).
pub async fn insert_discussion_entry(
    pool: &PgPool,
    input: &CreateEntryInput<'_>,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, input.root_account_id).await?;
    let entry_id: i64 = sqlx::query_scalar(
        "INSERT INTO discussion_entries \
         (message, discussion_topic_id, user_id, parent_id, root_entry_id, depth, \
          attachment_id, quoted_entry_id, is_anonymous_author, root_account_id, \
          workflow_state, legacy, include_reply_preview, lti_id, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, \
                 'active', true, false, gen_random_uuid()::text, $11, $11) \
         RETURNING id",
    )
    .bind(input.message)
    .bind(scope.stored(input.topic_id)?)
    .bind(scope.stored(input.user_id)?)
    .bind(scope.stored_opt(input.parent_id)?)
    .bind(scope.stored_opt(input.root_entry_id)?)
    .bind(input.depth)
    .bind(scope.stored_opt(input.attachment_id)?)
    .bind(scope.stored_opt(input.quoted_entry_id)?)
    .bind(input.is_anonymous_author)
    .bind(scope.stored(input.root_account_id)?)
    .bind(input.now)
    .fetch_one(&mut *scope.tx)
    .await?;

    // create_discussion_entry_versions only runs on a changed message.
    if let Some(message) = input.message {
        sqlx::query(
            "INSERT INTO discussion_entry_versions \
             (discussion_entry_id, root_account_id, user_id, version, message, created_at, updated_at) \
             VALUES ($1, $2, $3, 1, $4, $5, $5)",
        )
        .bind(entry_id)
        .bind(scope.stored(input.root_account_id)?)
        .bind(scope.stored(input.user_id)?)
        .bind(message)
        .bind(input.now)
        .execute(&mut *scope.tx)
        .await?;
    }

    if input.update_last_reply_at {
        sqlx::query(
            "UPDATE discussion_topics \
             SET last_reply_at = GREATEST(COALESCE(last_reply_at, $1), $1), updated_at = $1 \
             WHERE id = $2",
        )
        .bind(input.now)
        .bind(scope.stored(input.topic_id)?)
        .execute(&mut *scope.tx)
        .await?;
    } else {
        sqlx::query("UPDATE discussion_topics SET updated_at = $1 WHERE id = $2")
            .bind(input.now)
            .bind(scope.stored(input.topic_id)?)
            .execute(&mut *scope.tx)
            .await?;
    }

    if let Some(rtid) = input.root_topic_id {
        sqlx::query("UPDATE discussion_topics SET updated_at = $1 WHERE id = $2")
            .bind(input.now)
            .bind(rtid)
            .execute(&mut *scope.tx)
            .await?;
    }

    let __res = scope.returned(entry_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Runs `DiscussionEntry#create_participants` (after transaction commit).
pub async fn create_entry_participants(
    pool: &PgPool,
    topic_id: i64,
    entry_id: i64,
    user_id: i64,
    root_account_id: i64,
    root_topic_group_category_id: Option<i64>,
    _topic_summary_enabled: bool,
    subscribe_author: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if let Some(gcid) = root_topic_group_category_id {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?; let __r = sqlx::query(
            "UPDATE discussion_topic_participants dtp \
             SET unread_entry_count = unread_entry_count + 1 \
             WHERE dtp.discussion_topic_id = $1 AND dtp.user_id <> $2 \
               AND NOT EXISTS ( \
                 SELECT 1 FROM group_memberships gm \
                 INNER JOIN groups g ON g.id = gm.group_id \
                 WHERE g.group_category_id = $3 \
                   AND g.workflow_state <> 'deleted' \
                   AND gm.workflow_state <> 'deleted' \
                   AND gm.user_id = dtp.user_id \
               )",
        )
        .bind(scope.stored(topic_id)?)
        .bind(scope.stored(user_id)?)
        .bind(gcid)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
    } else {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?; let __r = sqlx::query(
            "UPDATE discussion_topic_participants \
             SET unread_entry_count = unread_entry_count + 1 \
             WHERE discussion_topic_id = $1 AND user_id <> $2",
        )
        .bind(scope.stored(topic_id)?)
        .bind(scope.stored(user_id)?)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
    }

    upsert_entry_state(pool, entry_id, user_id, root_account_id, "read", None, now).await?;

    let existing: Option<(i64, Option<bool>)> = sqlx::query_as(
        "SELECT id, subscribed FROM discussion_topic_participants \
         WHERE discussion_topic_id = $1 AND user_id = $2",
    )
    .bind(topic_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;

    match existing {
        None => {
            let active_count: i64 = sqlx::query_scalar(
                "SELECT COUNT(*)::bigint FROM discussion_entries \
                 WHERE discussion_topic_id = $1 AND workflow_state <> 'deleted'",
            )
            .bind(topic_id)
            .fetch_one(pool)
            .await?;
            let new_count = (active_count - 1).max(0) as i32;
            { let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?; let __r = sqlx::query(
                "INSERT INTO discussion_topic_participants \
                 (discussion_topic_id, user_id, root_account_id, unread_entry_count, \
                  workflow_state, subscribed, created_at, updated_at) \
                 VALUES ($1, $2, $3, $4, 'unread', $5, $6, $6) \
                 ON CONFLICT (discussion_topic_id, user_id) DO NOTHING",
            )
            .bind(scope.stored(topic_id)?)
            .bind(scope.stored(user_id)?)
            .bind(scope.stored(root_account_id)?)
            .bind(new_count)
            .bind(subscribe_author)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
        }
        Some((id, sub)) => {
            if sub != Some(true) && subscribe_author {
                { let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?; let __r = sqlx::query(
                    "UPDATE discussion_topic_participants \
                     SET subscribed = true, updated_at = $1 WHERE id = $2",
                )
                .bind(now)
                .bind(id)
                .execute(&mut *scope.tx)
                .await?; scope.tx.commit().await?; __r };
            }
        }
    }
    Ok(())
}

pub async fn touch_topic_participant_users(
    pool: &PgPool,
    topic_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, topic_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE users SET updated_at = $1 \
         WHERE id IN (SELECT user_id FROM discussion_topic_participants WHERE discussion_topic_id = $2)",
    )
    .bind(now)
    .bind(scope.stored(topic_id)?)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

#[derive(Debug, FromRow)]
pub struct StreamEntryRow {
    pub id: i64,
    pub message: Option<String>,
    pub discussion_topic_id: Option<i64>,
    pub user_id: Option<i64>,
    pub parent_id: Option<i64>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub attachment_id: Option<i64>,
    pub workflow_state: Option<String>,
    pub deleted_at: Option<NaiveDateTime>,
    pub migration_id: Option<String>,
    pub editor_id: Option<i64>,
    pub root_entry_id: Option<i64>,
    pub depth: Option<i32>,
    pub rating_count: Option<i32>,
    pub rating_sum: Option<i32>,
    pub root_account_id: i64,
    pub legacy: bool,
    pub include_reply_preview: bool,
    pub is_anonymous_author: bool,
    pub quoted_entry_id: Option<i64>,
    pub edited_at: Option<NaiveDateTime>,
    pub pin_type: Option<String>,
    pub pinned_by_id: Option<i64>,
    pub lti_id: Option<String>,
    pub user_short_name: Option<String>,
}

pub async fn latest_root_entries_for_stream(
    pool: &PgPool,
    topic_id: i64,
    limit: i64,
) -> Result<(i64, Vec<StreamEntryRow>), sqlx::Error> {
    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM discussion_entries \
         WHERE discussion_topic_id = $1 AND parent_id IS NULL AND workflow_state <> 'deleted'",
    )
    .bind(topic_id)
    .fetch_one(pool)
    .await?;

    let mut rows: Vec<StreamEntryRow> = sqlx::query_as(
        "SELECT de.id, de.message, de.discussion_topic_id, de.user_id, de.parent_id, \
                de.created_at, de.updated_at, de.attachment_id, de.workflow_state, \
                de.deleted_at, de.migration_id, de.editor_id, de.root_entry_id, de.depth, \
                de.rating_count, de.rating_sum, de.root_account_id, de.legacy, \
                de.include_reply_preview, de.is_anonymous_author, de.quoted_entry_id, \
                de.edited_at, de.pin_type, de.pinned_by_id, de.lti_id, \
                COALESCE(u.short_name, u.name) AS user_short_name \
         FROM discussion_entries de \
         LEFT JOIN users u ON u.id = de.user_id \
         WHERE de.discussion_topic_id = $1 AND de.parent_id IS NULL AND de.workflow_state <> 'deleted' \
         ORDER BY de.created_at DESC LIMIT $2",
    )
    .bind(topic_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    rows.reverse();
    Ok((total, rows))
}

#[derive(Debug, FromRow)]
pub struct StreamTopicExtraRow {
    pub context_code: Option<String>,
    pub position: Option<i32>,
    pub migration_id: Option<String>,
    pub old_assignment_id: Option<i64>,
    pub subtopics_refreshed_at: Option<NaiveDateTime>,
    pub last_assignment_id: Option<i64>,
    pub external_feed_id: Option<i64>,
    pub ordered_pinned_posts: Option<Vec<i32>>,
    pub user_short_name: Option<String>,
}

pub async fn stream_topic_extra(
    pool: &PgPool,
    topic_id: i64,
) -> Result<Option<StreamTopicExtraRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT dt.context_code, dt.position, dt.migration_id, dt.old_assignment_id, \
                dt.subtopics_refreshed_at, dt.last_assignment_id, dt.external_feed_id, \
                dt.ordered_pinned_posts, COALESCE(u.short_name, u.name) AS user_short_name \
         FROM discussion_topics dt \
         LEFT JOIN users u ON u.id = dt.user_id \
         WHERE dt.id = $1",
    )
    .bind(topic_id)
    .fetch_optional(pool)
    .await
}

/// Active participating user IDs for a Course (admins + students by date, no observers).
pub async fn active_course_participant_ids(
    pool: &PgPool,
    course_id: i64,
    now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.user_id FROM enrollments e \
         INNER JOIN users u ON u.id = e.user_id \
         WHERE e.course_id = $1 \
           AND e.workflow_state = 'active' \
           AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment', 'StudentEnrollment') \
           AND (e.start_at IS NULL OR e.start_at <= $2) \
           AND (e.end_at IS NULL OR e.end_at >= $2) \
           AND u.workflow_state <> 'deleted' \
         ORDER BY e.user_id",
    )
    .bind(course_id)
    .bind(now)
    .fetch_all(pool)
    .await
}

pub async fn active_group_participant_ids(
    pool: &PgPool,
    group_id: i64,
    parent_course_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    let mut ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT gm.user_id FROM group_memberships gm \
         INNER JOIN users u ON u.id = gm.user_id \
         WHERE gm.group_id = $1 AND gm.workflow_state = 'accepted' \
           AND u.workflow_state <> 'deleted'",
    )
    .bind(group_id)
    .fetch_all(pool)
    .await?;

    if let Some(cid) = parent_course_id {
        let admins: Vec<i64> = sqlx::query_scalar(
            "SELECT DISTINCT e.user_id FROM enrollments e \
             INNER JOIN users u ON u.id = e.user_id \
             WHERE e.course_id = $1 \
               AND e.workflow_state = 'active' \
               AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment') \
               AND (e.start_at IS NULL OR e.start_at <= $2) \
               AND (e.end_at IS NULL OR e.end_at >= $2) \
               AND u.workflow_state <> 'deleted'",
        )
        .bind(cid)
        .bind(now)
        .fetch_all(pool)
        .await?;
        ids.extend(admins);
    }
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

pub async fn topic_participant_read_states(
    pool: &PgPool,
    topic_id: i64,
    user_ids: &[i64],
) -> Result<HashMap<i64, String>, sqlx::Error> {
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT user_id, workflow_state FROM discussion_topic_participants \
         WHERE discussion_topic_id = $1 AND user_id = ANY($2)",
    )
    .bind(topic_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

pub async fn upsert_discussion_topic_stream_item(
    pool: &PgPool,
    topic_id: i64,
    context_type: &str,
    context_id: i64,
    data_yaml: &str,
    user_ids: &[i64],
    read_states: &HashMap<i64, String>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(());
    }
    let stream_item_id = save_stream_item(pool, "DiscussionTopic", topic_id, Some(context_type), Some(context_id), data_yaml, now).await?;

    let mut sorted = user_ids.to_vec();
    sorted.sort_unstable();
    sorted.dedup();

    for (user_shard, uids) in crate::shards::group_by_shard(&sorted) {
        let mut scope = crate::shards::WriteScope::for_shard(pool, user_shard).await?;
        let stored_si = scope.stored(stream_item_id)?;
        let stored_ctx = scope.stored(context_id)?;
        let stored_uids = scope.stored_slice(&uids)?;
        sqlx::query(
            "DELETE FROM stream_item_instances \
             WHERE stream_item_id = $1 AND user_id = ANY($2)",
        )
        .bind(stored_si)
        .bind(&stored_uids)
        .execute(&mut *scope.tx)
        .await?;

        let states: Vec<&str> = uids
            .iter()
            .map(|uid| read_states.get(uid).map_or("unread", String::as_str))
            .collect();

        sqlx::query(
            "INSERT INTO stream_item_instances \
             (stream_item_id, user_id, hidden, workflow_state, context_type, context_id) \
             SELECT $1, u.uid, false, u.ws, $2, $3 \
             FROM UNNEST($4::bigint[], $5::varchar[]) AS u(uid, ws)",
        )
        .bind(stored_si)
        .bind(context_type)
        .bind(stored_ctx)
        .bind(&stored_uids)
        .bind(&states)
        .execute(&mut *scope.tx)
        .await?;

        // `User.where(id:).touch_all`: rows locked and updated in id order
        sqlx::query(
            "UPDATE users SET updated_at = $1 WHERE id IN \
             (SELECT id FROM users WHERE id = ANY($2) ORDER BY id FOR NO KEY UPDATE SKIP LOCKED)",
        )
            .bind(now)
            .bind(&stored_uids)
            .execute(&mut *scope.tx)
            .await?;
        scope.tx.commit().await?;
    }

    Ok(())
}

pub async fn existing_user_ids(pool: &PgPool, user_ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(Vec::new());
    }
    // `User.where(id: user_ids).each`: no ORDER BY, so Postgres' order
    crate::notify_store::heap_order(pool, user_ids).await
}

pub async fn insert_mentions(
    pool: &PgPool,
    entry_id: i64,
    user_ids: &[i64],
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(());
    }

    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    let __res = {    sqlx::query(
        "INSERT INTO mentions \
         (discussion_entry_id, user_id, root_account_id, workflow_state, created_at, updated_at) \
         SELECT $1, u.uid, $2, 'active', $3, $3 \
         FROM UNNEST($4::bigint[]) AS u(uid)",
    )
    .bind(scope.stored(entry_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .bind(scope.stored_slice(user_ids)?)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// An entry's `(mention id, user id)` rows, in creation order.
pub async fn entry_mention_users(pool: &PgPool, entry_id: i64) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as("SELECT id, user_id FROM mentions WHERE discussion_entry_id = $1 ORDER BY id")
        .bind(entry_id)
        .fetch_all(pool)
        .await
}

/// `DiscussionEntry#parse_and_create_mentions` (`mentions.find_or_create_by!(user:, root_account_id:)`).
pub async fn ensure_mentions(
    pool: &PgPool,
    entry_id: i64,
    user_ids: &[i64],
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(());
    }

    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    let __res = {    sqlx::query(
        "INSERT INTO mentions \
         (discussion_entry_id, user_id, root_account_id, workflow_state, created_at, updated_at) \
         SELECT $1, u.uid, $2, 'active', $3, $3 \
         FROM UNNEST($4::bigint[]) AS u(uid) \
         WHERE NOT EXISTS ( \
             SELECT 1 FROM mentions m \
             WHERE m.discussion_entry_id = $1 \
               AND m.user_id = u.uid \
               AND m.root_account_id = $2 \
         )",
    )
    .bind(scope.stored(entry_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .bind(scope.stored_slice(user_ids)?)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `DiscussionTopic::MaterializedView.for(topic)`: inserts the blank row when absent.
pub async fn ensure_materialized_view(
    pool: &PgPool,
    topic_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, topic_id).await?;
    let __res = {
    sqlx::query(
        "INSERT INTO discussion_topic_materialized_views \
         (discussion_topic_id, created_at, updated_at) \
         VALUES ($1, $2, $2) \
         ON CONFLICT (discussion_topic_id) DO NOTHING",
    )
    .bind(scope.stored(topic_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn stream_entry_by_id(
    pool: &PgPool,
    entry_id: i64,
) -> Result<Option<StreamEntryRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT de.id, de.message, de.discussion_topic_id, de.user_id, de.parent_id, \
                de.created_at, de.updated_at, de.attachment_id, de.workflow_state, \
                de.deleted_at, de.migration_id, de.editor_id, de.root_entry_id, de.depth, \
                de.rating_count, de.rating_sum, de.root_account_id, de.legacy, \
                de.include_reply_preview, de.is_anonymous_author, de.quoted_entry_id, \
                de.edited_at, de.pin_type, de.pinned_by_id, de.lti_id, \
                COALESCE(u.short_name, u.name) AS user_short_name \
         FROM discussion_entries de \
         LEFT JOIN users u ON u.id = de.user_id \
         WHERE de.id = $1",
    )
    .bind(entry_id)
    .fetch_optional(pool)
    .await
}

pub async fn upsert_discussion_entry_stream_item(
    pool: &PgPool,
    entry_id: i64,
    context_type: &str,
    context_id: i64,
    data_yaml: &str,
    user_ids: &[i64],
    read_states: &HashMap<i64, String>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(());
    }
    let stream_item_id = save_stream_item(pool, "DiscussionEntry", entry_id, Some(context_type), Some(context_id), data_yaml, now).await?;

    let mut sorted = user_ids.to_vec();
    sorted.sort_unstable();
    sorted.dedup();

    for (user_shard, uids) in crate::shards::group_by_shard(&sorted) {
        let mut scope = crate::shards::WriteScope::for_shard(pool, user_shard).await?;
        let stored_si = scope.stored(stream_item_id)?;
        let stored_ctx = scope.stored(context_id)?;
        let stored_uids = scope.stored_slice(&uids)?;
        sqlx::query(
            "DELETE FROM stream_item_instances \
             WHERE stream_item_id = $1 AND user_id = ANY($2)",
        )
        .bind(stored_si)
        .bind(&stored_uids)
        .execute(&mut *scope.tx)
        .await?;

        let states: Vec<&str> = uids
            .iter()
            .map(|uid| read_states.get(uid).map_or("unread", String::as_str))
            .collect();

        sqlx::query(
            "INSERT INTO stream_item_instances \
             (stream_item_id, user_id, hidden, workflow_state, context_type, context_id) \
             SELECT $1, u.uid, false, u.ws, $2, $3 \
             FROM UNNEST($4::bigint[], $5::varchar[]) AS u(uid, ws)",
        )
        .bind(stored_si)
        .bind(context_type)
        .bind(stored_ctx)
        .bind(&stored_uids)
        .bind(&states)
        .execute(&mut *scope.tx)
        .await?;

        // `User.where(id:).touch_all`: rows locked and updated in id order
        sqlx::query(
            "UPDATE users SET updated_at = $1 WHERE id IN \
             (SELECT id FROM users WHERE id = ANY($2) ORDER BY id FOR NO KEY UPDATE SKIP LOCKED)",
        )
            .bind(now)
            .bind(&stored_uids)
            .execute(&mut *scope.tx)
            .await?;
        scope.tx.commit().await?;
    }

    Ok(())
}

/// `DiscussionTopic#user_ids_who_have_posted_and_admins`.
pub async fn topic_user_ids_who_have_posted_and_admins(
    pool: &PgPool,
    topic_id: i64,
    course_id: Option<i64>,
) -> Result<Vec<i64>, sqlx::Error> {
    // `discussion_entries.active.pluck(:user_id).uniq`: the association's
    // `created_at` order, each author where they first posted
    let posted: Vec<i64> = sqlx::query_scalar(
        "SELECT user_id FROM discussion_entries \
         WHERE discussion_topic_id = $1 AND workflow_state <> 'deleted' AND user_id IS NOT NULL \
         ORDER BY created_at, id",
    )
    .bind(topic_id)
    .fetch_all(pool)
    .await?;
    let mut ids: Vec<i64> = Vec::with_capacity(posted.len());
    for id in posted {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    if let Some(cid) = course_id {
        let admins: Vec<i64> = sqlx::query_scalar(
            "SELECT user_id FROM enrollments \
             WHERE course_id = $1 AND workflow_state = 'active' \
               AND type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')",
        )
        .bind(cid)
        .fetch_all(pool)
        .await?;
        ids.extend(admins);
    }
    Ok(ids)
}

pub async fn topic_attachment_summary(
    pool: &PgPool,
    attachment_id: i64,
) -> Result<Option<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as("SELECT id, display_name FROM attachments WHERE id = $1")
        .bind(attachment_id)
        .fetch_optional(pool)
        .await
}

pub async fn topic_section_visibility_ids(
    pool: &PgPool,
    topic_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT course_section_id FROM discussion_topic_section_visibilities \
         WHERE discussion_topic_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(topic_id)
    .fetch_all(pool)
    .await
}

#[derive(Debug, FromRow)]
pub struct GradedTopicAssignmentRow {
    pub id: i64,
    pub workflow_state: String,
    pub has_sub_assignments: bool,
    pub only_visible_to_overrides: bool,
    pub group_category_id: Option<i64>,
}

pub async fn find_graded_topic_assignment(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<GradedTopicAssignmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, workflow_state, COALESCE(has_sub_assignments, false) AS has_sub_assignments, \
                COALESCE(only_visible_to_overrides, false) AS only_visible_to_overrides, \
                group_category_id \
         FROM assignments WHERE id = $1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

pub async fn has_context_module_tags_for_assignment(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS ( \
           SELECT 1 FROM content_tags \
           WHERE content_type = 'Assignment' \
             AND content_id = $1 \
             AND tag_type = 'context_module' \
             AND workflow_state <> 'deleted' \
         )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

pub async fn has_active_overrides_for_assignment(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS ( \
           SELECT 1 FROM assignment_overrides \
           WHERE assignment_id = $1 AND workflow_state = 'active' \
         )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

pub async fn find_active_submission_for_user(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
) -> Result<Option<(i64, Option<String>, String, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, submission_type, workflow_state, attachment_ids \
         FROM submissions \
         WHERE assignment_id = $1 AND user_id = $2 AND workflow_state <> 'deleted' \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(assignment_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// The attachments of a user's active entries in a topic, ascending, as
/// `all_entries_for_user.where.not(attachment_id: nil).pluck(:attachment_id).sort`.
/// A user's active entries in a topic for `ensure_submission` with
/// checkpoints: the first top-level entry, and the replies' count and first.
/// `current_user.student_enrollments.where(course_id:).exists?`
pub async fn user_has_student_enrollment(pool: &PgPool, course_id: i64, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM enrollments WHERE course_id = $1 AND user_id = $2 AND type = 'StudentEnrollment')",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn user_entry_checkpoint_stats(
    pool: &PgPool,
    topic_id: i64,
    user_id: i64,
) -> Result<(Option<NaiveDateTime>, i64, Option<NaiveDateTime>), sqlx::Error> {
    sqlx::query_as(
        "SELECT MIN(created_at) FILTER (WHERE root_entry_id IS NULL), \
                COUNT(*) FILTER (WHERE root_entry_id IS NOT NULL), \
                MIN(created_at) FILTER (WHERE root_entry_id IS NOT NULL) \
         FROM discussion_entries \
         WHERE discussion_topic_id = $1 AND user_id = $2 AND workflow_state <> 'deleted'",
    )
    .bind(topic_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn user_entry_attachment_ids(pool: &PgPool, topic_id: i64, user_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT attachment_id FROM discussion_entries \
         WHERE discussion_topic_id = $1 AND user_id = $2 \
           AND workflow_state <> 'deleted' AND attachment_id IS NOT NULL \
         ORDER BY attachment_id ASC",
    )
    .bind(topic_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `Submission#update_attachment_associations` for attachments the caller
/// checked are the submitter's own (`context_type == "User"`).
pub async fn ensure_submission_attachment_associations(
    pool: &PgPool,
    submission_id: i64,
    root_account_id: i64,
    attachment_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    for aid in attachment_ids {
        sqlx::query(
            "INSERT INTO attachment_associations \
                (context_type, context_id, attachment_id, user_id, context_concern, root_account_id, created_at, updated_at) \
             SELECT 'Submission', $1, $2, NULL, NULL, $3, $4, $4 \
             WHERE NOT EXISTS ( \
               SELECT 1 FROM attachment_associations \
               WHERE context_type = 'Submission' AND context_id = $1 AND attachment_id = $2 \
             )",
        )
        .bind(scope.stored(submission_id)?)
        .bind(aid)
        .bind(scope.stored(root_account_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

pub async fn sync_discussion_submission_attachments(
    pool: &PgPool,
    topic_id: i64,
    user_id: i64,
    submission_id: i64,
    current_attachment_ids: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, submission_id).await?;
    let att_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT attachment_id FROM discussion_entries \
         WHERE discussion_topic_id = $1 AND user_id = $2 \
           AND workflow_state <> 'deleted' AND attachment_id IS NOT NULL \
         ORDER BY attachment_id ASC",
    )
    .bind(scope.stored(topic_id)?)
    .bind(scope.stored(user_id)?)
    .fetch_all(&mut *scope.tx)
    .await?;
    let joined = att_ids
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    if current_attachment_ids.unwrap_or("") != joined {
        sqlx::query(
            "UPDATE submissions SET attachment_ids = $1, updated_at = $2 WHERE id = $3",
        )
        .bind(&joined)
        .bind(now)
        .bind(scope.stored(submission_id)?)
        .execute(&mut *scope.tx)
        .await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

/// `DiscussionTopic#has_threaded_replies?`
pub async fn topic_has_threaded_replies(
    pool: &PgPool,
    topic_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM discussion_entries \
           WHERE parent_id IS NOT NULL AND workflow_state <> 'deleted' \
             AND (discussion_topic_id = $1 \
                  OR discussion_topic_id IN ( \
                    SELECT id FROM discussion_topics WHERE root_topic_id = $1 \
                  )) \
         )",
    )
    .bind(topic_id)
    .fetch_one(pool)
    .await
}

/// `DiscussionEntry.active.where("discussion_topic_id=? AND created_at > ?", topic_id, since).distinct.pluck(:user_id)`
pub async fn recent_entry_author_ids(
    pool: &PgPool,
    topic_id: i64,
    since: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM discussion_entries \
         WHERE discussion_topic_id = $1 AND workflow_state <> 'deleted' \
           AND created_at > $2 AND user_id IS NOT NULL",
    )
    .bind(topic_id)
    .bind(since)
    .fetch_all(pool)
    .await
}

/// Users matched by active `assignment_overrides` on `discussion_topic_id = topic_id`
/// (`ADHOC` override students + `CourseSection` participating students).
pub async fn topic_override_visible_user_ids(
    pool: &PgPool,
    topic_id: i64,
    course_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    let mut ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT aos.user_id \
         FROM assignment_overrides ao \
         JOIN assignment_override_students aos \
           ON aos.assignment_override_id = ao.id AND aos.workflow_state = 'active' \
         WHERE ao.discussion_topic_id = $1 AND ao.workflow_state = 'active' \
           AND ao.set_type = 'ADHOC'",
    )
    .bind(topic_id)
    .fetch_all(pool)
    .await?;
    let sec_users: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT e.user_id \
         FROM assignment_overrides ao \
         JOIN enrollments e \
           ON e.course_id = $2 AND e.course_section_id = ao.set_id \
           AND e.workflow_state = 'active' \
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
         WHERE ao.discussion_topic_id = $1 AND ao.workflow_state = 'active' \
           AND ao.set_type = 'CourseSection'",
    )
    .bind(topic_id)
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    ids.extend(sec_users);
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

/// `DiscussionTopic#child_topic_for(user)`: the active group child topic whose
/// group the user is an accepted member of.
pub async fn child_topic_for_user(
    pool: &PgPool,
    root_topic_id: i64,
    user_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT dt.id FROM discussion_topics dt \
         JOIN groups g ON g.id = dt.context_id AND dt.context_type = 'Group' \
           AND g.workflow_state <> 'deleted' \
         JOIN group_memberships gm ON gm.group_id = g.id \
           AND gm.user_id = $2 AND gm.workflow_state = 'accepted' \
         WHERE dt.root_topic_id = $1 AND dt.workflow_state <> 'deleted' \
         ORDER BY dt.id ASC LIMIT 1",
    )
    .bind(root_topic_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// `Submission#cached_due_date` on an active submission row (written by SLM for
/// differentiated assignments).
pub async fn submission_cached_due_date(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
) -> Result<Option<Option<NaiveDateTime>>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT cached_due_date FROM submissions \
         WHERE assignment_id = $1 AND user_id = $2 AND workflow_state <> 'deleted' \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(assignment_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// `StreamItem.generate_or_update`: update the asset's item, else create
/// it. An upsert would spend a `stream_items` id on every update.
pub async fn save_stream_item(
    pool: &PgPool,
    asset_type: &str,
    asset_id: i64,
    context_type: Option<&str>,
    context_id: Option<i64>,
    data_yaml: &str,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id.unwrap_or(0)).await?;
    let local_yaml = scope.localize_yaml_ids(data_yaml);
    let updated: Option<i64> = sqlx::query_scalar(
        "UPDATE stream_items SET data = $3, updated_at = $4 \
         WHERE asset_type = $1 AND asset_id = $2 RETURNING id",
    )
    .bind(asset_type)
    .bind(scope.stored(asset_id)?)
    .bind(&local_yaml)
    .bind(now)
    .fetch_optional(&mut *scope.tx)
    .await?;
    if let Some(raw_id) = updated {
        let id = scope.returned(raw_id)?;
        scope.tx.commit().await?;
        return Ok(id);
    }
    let raw_id: i64 = sqlx::query_scalar(
        "INSERT INTO stream_items \
         (asset_type, asset_id, context_type, context_id, data, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $6) RETURNING id",
    )
    .bind(asset_type)
    .bind(scope.stored(asset_id)?)
    .bind(context_type)
    .bind(scope.stored_opt(context_id)?)
    .bind(&local_yaml)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?;
    let id = scope.returned(raw_id)?;
    scope.tx.commit().await?;
    Ok(id)
}
