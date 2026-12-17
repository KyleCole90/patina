//! AssetUserAccessLog.compact. Keep each batch and its bookmark atomic.
use super::{Env, JobError, PerformableMethod, RubyOptions, Strand, enqueue, settings};
use chrono::Datelike;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const KEY: &str = "aua_logs_compaction_state";

pub(super) async fn run(env: &Env<'_>, shard_id: Option<i64>) -> Result<(), JobError> {
    let raw: Option<String> = sqlx::query_scalar(
        "SELECT settings FROM plugin_settings WHERE name='asset_user_access_logs' ORDER BY id LIMIT 1",
    )
    .fetch_optional(env.pool)
    .await?
    .flatten();
    if settings(raw.as_deref())?.get("write_path").and_then(|v| v.as_str()) != Some("log") {
        return Ok(());
    }
    let today = env.now().weekday().num_days_from_sunday() as usize;
    for day in [(today + 6) % 7, today] {
        if !partition(env, day, day != today).await? {
            let server: Option<String> =
                sqlx::query_scalar("SELECT database_server_id FROM switchman_shards WHERE id=$1")
                    .bind(shard_id)
                    .fetch_optional(env.pool)
                    .await?
                    .flatten();
            let server = server.unwrap_or_else(|| {
                std::env::var("RAILS_ENV")
                    .unwrap_or_else(|_| if env.local { "test".into() } else { "production".into() })
            });
            enqueue(
                env,
                PerformableMethod::on_class("AssetUserAccessLog", "compact"),
                RubyOptions {
                    shard_id,
                    priority: 40,
                    strand: Strand::One(format!("AssetUserAccessLog.compact:{server}")),
                    ..Default::default()
                },
            )
            .await?;
            break;
        }
    }
    Ok(())
}

async fn save(env: &Env<'_>, conn: &mut sqlx::PgConnection, state: &Value) -> Result<(), JobError> {
    sqlx::query(
        "INSERT INTO canvas_metadata(key,payload,created_at,updated_at) VALUES($1,$2,$3,$3)
 ON CONFLICT(key) DO UPDATE SET payload=excluded.payload,updated_at=excluded.updated_at",
    )
    .bind(KEY)
    .bind(state)
    .bind(env.now())
    .execute(conn)
    .await?;
    Ok(())
}

async fn partition(env: &Env<'_>, day: usize, yesterday: bool) -> Result<bool, JobError> {
    let started = Instant::now();
    let table = format!("aua_logs_{day}");
    let (Some(first), Some(last)) =
        sqlx::query_as::<_, (Option<i64>, Option<i64>)>(&format!("SELECT min(id),max(id) FROM {table}"))
            .fetch_one(env.pool)
            .await?
    else {
        return Ok(true);
    };
    let mut state:Value=sqlx::query_scalar("SELECT payload FROM canvas_metadata WHERE key=$1").bind(KEY).fetch_optional(env.pool).await?.unwrap_or_else(||json!({"max_log_ids":[0,0,0,0,0,0,0],"pulsar_partition_iterators":{},"temp_root_account_max_log_ids":{}}));
    if state["pulsar_partition_iterators"].is_null() {
        state["pulsar_partition_iterators"] = json!({})
    }
    let mut pos = state["max_log_ids"][day]
        .as_i64()
        .ok_or_else(|| JobError::new("Invalid access log bookmark"))?
        .max(first - 1);
    let ripcord = state["temp_root_account_max_log_ids"]
        .as_object()
        .is_some_and(|m| !m.is_empty());
    let roots = ripcord
        && sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM accounts WHERE root_account_id=0 AND id<>0 AND workflow_state<>'deleted')",
        )
        .fetch_one(env.pool)
        .await?;
    let filter = if roots {
        "JOIN asset_user_accesses a ON a.id=l.asset_user_access_id JOIN accounts r ON r.id=a.root_account_id AND r.root_account_id=0 AND r.id<>0 AND r.workflow_state<>'deleted' AND l.id>COALESCE(($3::jsonb->r.id::text->>$4)::bigint,$1)"
    } else {
        ""
    };
    let sql=format!("WITH segment AS (
 SELECT l.asset_user_access_id, count(l.asset_user_access_id) views,date_trunc('second',max(l.created_at)) stamp,max(l.id) top
 FROM {table} l {filter} WHERE l.id>$1 AND l.id<=$2 GROUP BY l.asset_user_access_id
 ), applied AS (UPDATE asset_user_accesses a SET view_score=COALESCE(a.view_score,0)+s.views,
 updated_at=GREATEST(a.updated_at,s.stamp),last_access=GREATEST(a.last_access,s.stamp)
 FROM segment s WHERE a.id=s.asset_user_access_id) SELECT max(top) FROM segment");
    while pos < last {
        let mut tx = env.pool.begin().await?;
        let end = pos.saturating_add(10_000);
        let mut query = sqlx::query_scalar::<_, Option<i64>>(&sql).bind(pos).bind(end);
        if roots {
            query = query.bind(&state["temp_root_account_max_log_ids"]).bind(day as i32)
        }
        let top = query.fetch_one(&mut *tx).await?;
        pos = if let Some(top) = top {
            top
        } else {
            let Some(next) = sqlx::query_scalar::<_, Option<i64>>(&format!("SELECT min(id) FROM {table} WHERE id>$1"))
                .bind(end)
                .fetch_one(&mut *tx)
                .await?
            else {
                return Ok(false);
            };
            next - 1
        };
        state["max_log_ids"][day] = json!(pos);
        save(env, &mut tx, &state).await?;
        tx.commit().await?;
        if top.is_some() {
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        if started.elapsed() > Duration::from_secs(300) {
            return Ok(false);
        }
    }
    if ripcord {
        state["temp_root_account_max_log_ids"] = json!({});
        save(env, &mut *env.pool.acquire().await?, &state).await?;
    }
    if yesterday {
        let mut tx = env.pool.begin().await?;
        sqlx::query(&format!("LOCK TABLE {table} IN ACCESS EXCLUSIVE MODE"))
            .execute(&mut *tx)
            .await?;
        if sqlx::query_scalar::<_, Option<i64>>(&format!("SELECT max(id) FROM {table}"))
            .fetch_one(&mut *tx)
            .await?
            .is_some_and(|id| id <= pos)
        {
            sqlx::query(&format!("TRUNCATE {table}")).execute(&mut *tx).await?;
            state["max_log_ids"][day] = json!(0);
            save(env, &mut tx, &state).await?;
        }
        tx.commit().await?;
    }
    Ok(true)
}
