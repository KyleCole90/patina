use super::{Env, JobError};
use canvas_web_core::{
    api::paginate::ruby_to_i,
    inflector::underscore,
    routes::auth::redis_client::{RedisClient, Resp},
};
use chrono::TimeDelta;

// Rails' cache value wraps a context-specific string in a binary entry.
// Only use the expected string prefix and decimal timestamp from that entry.
fn context_suffix(raw: &[u8], kind: &str, id: i64) -> Option<String> {
    let prefix = format!("{}_{id}-", underscore(kind));
    let start = raw
        .windows(prefix.len())
        .position(|w| w == prefix.as_bytes())?
        + prefix.len();
    let len = raw[start..]
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    if len == 0 {
        return None;
    }
    Some(format!(
        "{prefix}{}",
        std::str::from_utf8(&raw[start..start + len]).ok()?
    ))
}

pub(super) async fn invalidate(
    local: bool,
    users: Vec<i64>,
    kind: Option<String>,
    id: Option<i64>,
) -> Result<(), JobError> {
    // Rails uses NullStore in the test environment. RedisCacheStore turns
    // connection failures into cache misses.
    if local || users.is_empty() {
        return Ok(());
    }
    tokio::task::spawn_blocking(move || {
        let Ok(mut redis) = RedisClient::connect(false) else {
            return;
        };
        let suffix = kind.zip(id).and_then(|(kind, id)| {
            let key = format!("rails80:context_stream_item_key/{kind}/{id}");
            let Resp::Bulk(Some(raw)) = redis.cmd(&["GET", &key]).ok()? else {
                return None;
            };
            context_suffix(&raw, &kind, id)
        });
        for group in users.chunks(500) {
            let mut keys = vec![];
            for user in group {
                let dashboard = format!("rails80:recent_stream_items3/{user}/");
                if let Some(suffix) = &suffix {
                    keys.push(format!("{dashboard}{suffix}"));
                }
                keys.push(dashboard);
            }
            let mut cmd = vec!["DEL"];
            cmd.extend(keys.iter().map(String::as_str));
            if redis.cmd(&cmd).is_err() {
                break;
            }
        }
    })
    .await
    .map_err(|e| JobError::new(e.to_string()))
}

pub(super) async fn expire(env: &Env<'_>) -> Result<(), JobError> {
    let ttl = canvas_db::settings::get(env.pool, "stream_items_ttl").await?;
    let cutoff = TimeDelta::try_seconds(ruby_to_i(ttl.as_deref().unwrap_or("2419200")))
        .and_then(|d| env.now().checked_sub_signed(d))
        .ok_or_else(|| JobError::new("invalid stream retention"))?;
    loop {
        let mut tx = env.pool.begin().await?;
        let rows:Vec<(i64,Option<String>,Option<i64>)>=sqlx::query_as("SELECT id,context_type,context_id FROM stream_items WHERE updated_at<$1 LIMIT 1000 FOR UPDATE")
            .bind(cutoff).fetch_all(&mut *tx).await?;
        if rows.is_empty() {
            tx.commit().await?;
            break;
        }
        let ids: Vec<_> = rows.iter().map(|r| r.0).collect();
        let instances:Vec<(i64,i64)>=sqlx::query_as("DELETE FROM stream_item_instances WHERE stream_item_id=ANY($1) RETURNING stream_item_id,user_id")
            .bind(&ids).fetch_all(&mut *tx).await?;
        sqlx::query("DELETE FROM stream_items WHERE id=ANY($1)")
            .bind(&ids)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        let mut recipients = std::collections::HashMap::<i64, Vec<i64>>::new();
        for (id, user) in instances {
            recipients.entry(id).or_default().push(user);
        }
        for (id, kind, ctx) in rows {
            if let Some(users) = recipients.remove(&id) {
                invalidate(env.local, users, kind, ctx).await?;
            }
        }
    }
    sqlx::query("VACUUM stream_items").execute(env.pool).await?;
    sqlx::query("VACUUM stream_item_instances")
        .execute(env.pool)
        .await?;
    Ok(())
}

#[test]
fn only_extract_the_requested_context_token() {
    let data = b"\x04\x08course_123-1782950400\x06:ET";
    assert_eq!(
        context_suffix(data, "Course", 123).as_deref(),
        Some("course_123-1782950400")
    );
    assert_eq!(context_suffix(data, "Course", 12), None);
}

pub(super) async fn create(env: &Env<'_>, id: i64) -> Result<(), JobError> {
    use super::{CalTz, job_error, service_call, store, stream_items};
    let msg = store::find_messages_by_ids(env.pool, &[id])
        .await?
        .pop()
        .ok_or_else(|| JobError::not_found("ConversationMessage"))?;
    let Some(conv) = msg.conversation_id else {
        return Ok(());
    };
    if msg.asset_type.as_deref() == Some("Submission") {
        return Ok(());
    }
    let root = match msg
        .context_id
        .filter(|_| msg.context_type.as_deref() == Some("Account"))
    {
        Some(root) => root,
        None => {
            canvas_web_core::site_admin::default_at(super::super::app(), env.now())
                .await
                .map_err(job_error)?
                .id
        }
    };
    let service = service_call(env, root).await?;
    let users = store::preload_participants(env.pool, &[conv]).await?;
    let zone = stream_items::Zone {
        name: "Etc/UTC".into(),
        tz: CalTz::utc(),
    };
    stream_items::generate(
        &service,
        env.pool,
        conv,
        id,
        msg.author_id.unwrap_or_default(),
        &users,
        &zone,
        env.now(),
    )
    .await
    .map_err(job_error)
}
