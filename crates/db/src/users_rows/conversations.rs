use chrono::NaiveDateTime;

/// Move participant state and message links in the same transaction as
/// the merge. Look up hash collisions after each move since two source
/// conversations can acquire the same hash during one merge.
pub struct ParticipantMove {
    id: i64,
    private_hash: fn(&[i64], Option<&str>) -> String,
}

pub fn participant_moves(ids: &[i64], private_hash: fn(&[i64], Option<&str>) -> String) -> Vec<ParticipantMove> {
    ids.iter().map(|&id| ParticipantMove { id, private_hash }).collect()
}

/// Only participant collisions call remove_or_delete_messages.
pub async fn duplicate_threads(pool: &sqlx::PgPool, moves: &[ParticipantMove], target: i64) -> Result<Vec<i64>, sqlx::Error> {
    if moves.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<_> = moves.iter().map(|m| m.id).collect();
    sqlx::query_scalar(
        "SELECT DISTINCT p.conversation_id FROM public.conversation_participants p
         JOIN public.conversation_participants other ON other.conversation_id = p.conversation_id AND other.user_id = $2
         WHERE p.id = ANY($1) AND p.user_id <> $2",
    )
    .bind(&ids)
    .bind(target)
    .fetch_all(pool)
    .await
}

async fn consolidate_participants(
    conn: &mut sqlx::PgConnection,
    old: i64,
    existing: i64,
    moving_thread: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let (user, state, conversation): (i64, String, i64) =
        sqlx::query_as("SELECT user_id, workflow_state, conversation_id FROM public.conversation_participants WHERE id = $1")
            .bind(old)
            .fetch_one(&mut *conn)
            .await?;
    let (target, previous): (i64, String) =
        sqlx::query_as("SELECT user_id, workflow_state FROM public.conversation_participants WHERE id = $1 FOR UPDATE")
            .bind(existing)
            .fetch_one(&mut *conn)
            .await?;
    if (state == "unread" || previous == "archived") && state != previous {
        sqlx::query(
            "UPDATE public.conversation_participants SET workflow_state = $2,
            updated_at = CASE WHEN $3 THEN updated_at ELSE $4 END WHERE id = $1",
        )
        .bind(existing)
        .bind(&state)
        .bind(moving_thread)
        .bind(now)
        .execute(&mut *conn)
        .await?;
        if state == "unread" {
            crate::inbox_store::bump_unread_count_on(&mut *conn, target, 1, now).await?;
        }
    }
    if moving_thread {
        sqlx::query(
            "UPDATE public.conversation_message_participants SET conversation_participant_id = $2
                     WHERE conversation_participant_id = $1",
        )
        .bind(old)
        .bind(existing)
        .execute(&mut *conn)
        .await?;
    } else {
        sqlx::query(
            "DELETE FROM public.conversation_message_participants p USING public.conversation_messages m
                     WHERE p.conversation_message_id = m.id AND m.conversation_id = $1 AND p.user_id = $2",
        )
        .bind(conversation)
        .bind(user)
        .execute(&mut *conn)
        .await?;
    }
    if state == "unread" {
        crate::inbox_store::bump_unread_count_on(&mut *conn, user, -1, now).await?;
    }
    sqlx::query("DELETE FROM public.conversation_participants WHERE id = $1")
        .bind(old)
        .execute(conn)
        .await?;
    Ok(())
}

async fn merge_threads(conn: &mut sqlx::PgConnection, source: i64, target: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let pairs: Vec<(i64, Option<i64>)> = sqlx::query_as(
        "SELECT a.id, b.id FROM public.conversation_participants a
         LEFT JOIN public.conversation_participants b ON b.conversation_id = $2 AND b.user_id = a.user_id
         WHERE a.conversation_id = $1",
    )
    .bind(source)
    .bind(target)
    .fetch_all(&mut *conn)
    .await?;
    for (old, existing) in pairs {
        if let Some(existing) = existing {
            consolidate_participants(conn, old, existing, true, now).await?;
        } else {
            sqlx::query("UPDATE public.conversation_participants SET conversation_id = $2 WHERE id = $1")
                .bind(old)
                .bind(target)
                .execute(&mut *conn)
                .await?;
        }
    }
    sqlx::query("UPDATE public.conversation_messages SET conversation_id = $2 WHERE conversation_id = $1")
        .bind(source)
        .bind(target)
        .execute(&mut *conn)
        .await?;
    // ConversationParticipant#update_cached_data! preserves an invisible
    // thread's last_message_at and does not regenerate the participant tags.
    let cleared: Vec<i64> = sqlx::query_scalar(
        "WITH summary AS (
           SELECT p.id, p.workflow_state, p.user_id, COUNT(m.id) FILTER (WHERE NOT m.generated) AS n,
             MAX(m.created_at) FILTER (WHERE NOT m.generated) AS latest,
             MAX(m.created_at) FILTER (WHERE NOT m.generated AND m.author_id = p.user_id) AS authored,
             BOOL_OR(m.has_attachments) AS attachments, BOOL_OR(m.has_media_objects) AS media
           FROM public.conversation_participants p
           LEFT JOIN public.conversation_message_participants l ON l.user_id = p.user_id
              AND l.workflow_state IS DISTINCT FROM 'deleted'
           LEFT JOIN public.conversation_messages m ON m.id = l.conversation_message_id AND m.conversation_id = $1
           WHERE p.conversation_id = $1 GROUP BY p.id
         ), data AS (SELECT s.*, p.last_message_at IS NOT NULL AND n > 0 AS visible
                     FROM summary s JOIN public.conversation_participants p USING (id))
         UPDATE public.conversation_participants p SET updated_at = $2,
           message_count = CASE WHEN visible THEN n ELSE 0 END,
           last_message_at = CASE WHEN visible THEN latest END,
           visible_last_authored_at = CASE WHEN visible THEN authored END,
           has_attachments = visible AND COALESCE(attachments, false),
           has_media_objects = visible AND COALESCE(media, false),
           tags = CASE WHEN visible THEN p.tags END, label = CASE WHEN visible THEN p.label END,
           workflow_state = CASE WHEN NOT visible AND p.workflow_state = 'unread' THEN 'read' ELSE p.workflow_state END
         FROM data d WHERE d.id = p.id RETURNING CASE WHEN NOT visible AND d.workflow_state = 'unread' THEN d.user_id ELSE 0 END",
    )
    .bind(target)
    .bind(now)
    .fetch_all(&mut *conn)
    .await?;
    for user in cleared.into_iter().filter(|&id| id != 0) {
        crate::inbox_store::bump_unread_count_on(&mut *conn, user, -1, now).await?;
    }
    sqlx::query("DELETE FROM public.conversations WHERE id = $1")
        .bind(source)
        .execute(conn)
        .await?;
    Ok(())
}

pub(super) async fn move_participants(
    conn: &mut sqlx::PgConnection,
    moves: &[ParticipantMove],
    target: i64,
    now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    let mut changed = Vec::new();
    for m in moves {
        let row: Option<(i64, i64, String, Option<String>, Option<i64>)> = sqlx::query_as(
            "SELECT p.user_id, p.conversation_id, p.workflow_state, c.private_hash,
                    (SELECT id FROM public.conversation_participants WHERE user_id = $2 AND conversation_id = c.id LIMIT 1)
             FROM public.conversation_participants p JOIN public.conversations c ON c.id = p.conversation_id
             WHERE p.id = $1 FOR UPDATE OF p, c",
        )
        .bind(m.id)
        .bind(target)
        .fetch_optional(&mut *conn)
        .await?;
        let Some((old, conversation, state, hash, existing)) = row else {
            continue;
        };
        if old == target {
            continue;
        }
        sqlx::query("UPDATE public.conversation_messages SET author_id = $1 WHERE conversation_id = $2 AND author_id = $3")
            .bind(target)
            .bind(conversation)
            .bind(old)
            .execute(&mut *conn)
            .await?;
        if let Some(existing) = existing {
            consolidate_participants(conn, m.id, existing, false, now).await?;
            // Destroying a duplicate participant calls delete_messages.
            // Merging private threads instead moves their message links.
            if !changed.contains(&conversation) {
                changed.push(conversation);
            }
        } else {
            sqlx::query(
                "UPDATE public.conversation_message_participants p SET user_id = $1
                FROM public.conversation_messages m WHERE p.conversation_message_id = m.id
                AND m.conversation_id = $2 AND p.user_id = $3",
            )
            .bind(target)
            .bind(conversation)
            .bind(old)
            .execute(&mut *conn)
            .await?;
            sqlx::query("UPDATE public.conversation_participants SET user_id = $1, updated_at = $2 WHERE id = $3")
                .bind(target)
                .bind(now)
                .bind(m.id)
                .execute(&mut *conn)
                .await?;
            if state == "unread" {
                crate::inbox_store::bump_unread_count_on(&mut *conn, target, 1, now).await?;
                crate::inbox_store::bump_unread_count_on(&mut *conn, old, -1, now).await?;
            }
        }
        if let Some(old_hash) = hash.filter(|h| !h.is_empty()) {
            let users = sqlx::query_scalar("SELECT user_id FROM public.conversation_participants WHERE conversation_id = $1")
                .bind(conversation)
                .fetch_all(&mut *conn)
                .await?;
            let hash = (m.private_hash)(&users, None);
            if hash == old_hash {
                continue;
            }
            let other = sqlx::query_scalar("SELECT conversation_id FROM public.conversation_participants WHERE private_hash = $1 LIMIT 1")
                .bind(&hash)
                .fetch_optional(&mut *conn)
                .await?;
            if let Some(other) = other {
                merge_threads(conn, conversation, other, now).await?;
                changed.retain(|&id| id != conversation);
            } else {
                sqlx::query("UPDATE public.conversations SET private_hash = $1, updated_at = $2 WHERE id = $3")
                    .bind(&hash)
                    .bind(now)
                    .bind(conversation)
                    .execute(&mut *conn)
                    .await?;
                sqlx::query("UPDATE public.conversation_participants SET private_hash = $1 WHERE conversation_id = $2")
                    .bind(&hash)
                    .bind(conversation)
                    .execute(&mut *conn)
                    .await?;
            }
        }
    }
    Ok(changed)
}
