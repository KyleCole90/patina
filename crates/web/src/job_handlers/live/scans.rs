use super::{Call, Env, JobError};
use canvas_core::yaml::{self, Value as Y};
use chrono::{NaiveDateTime, TimeDelta};
use serde_json::json;

pub(super) async fn process(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    if !super::super::periodic::site_feature(env, "new_quizzes_scanning_youtube_links").await? {
        return Ok(());
    }
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM progresses WHERE tag='youtube_embed_scan' AND context_type='Course'
        AND workflow_state='waiting_for_external_tool' AND created_at<=$1 ORDER BY id",
    )
    .bind(env.now() - TimeDelta::hours(1))
    .fetch_all(env.pool)
    .await?;
    for id in ids {
        if let Err(error) = retry(env, call, id).await {
            tracing::warn!(id, error = error.message, "YouTube scan retry failed");
        }
    }
    Ok(())
}

fn set(pairs: &mut Vec<(Y, Y)>, key: &str, value: Y) {
    let key = Y::Symbol(key.into());
    if let Some((_, v)) = pairs.iter_mut().find(|(k, _)| *k == key) {
        *v = value;
    } else {
        pairs.push((key, value));
    }
}

async fn retry(env: &Env<'_>, call: &Call, id: i64) -> Result<(), JobError> {
    let mut tx = env.pool.begin().await?;
    let row:Option<(i64,NaiveDateTime,Option<String>)>=sqlx::query_as(
        "SELECT context_id,created_at,results FROM progresses WHERE id=$1 AND workflow_state='waiting_for_external_tool' FOR UPDATE"
    ).bind(id).fetch_optional(&mut *tx).await?;
    let Some((course, created, raw)) = row else {
        return Ok(());
    };
    let mut results = yaml::decode(raw.as_deref().unwrap_or("--- {}")).map_err(|e| JobError::new(e.ruby_message()))?;
    let attempts = results.get("retry_count").and_then(Y::as_i64).unwrap_or(0);
    let now = env.now();
    let timeout = created <= now - TimeDelta::hours(3) || attempts >= 3;
    if !timeout && let Some(last) = results.get("last_retry_at") {
        let time = match last {
            Y::Time(t) => chrono::NaiveDate::from_ymd_opt(t.year, t.month.into(), t.day.into())
                .and_then(|d| d.and_hms_nano_opt(t.hour.into(), t.min.into(), t.sec.into(), t.nsec))
                .and_then(|d| d.checked_sub_signed(TimeDelta::seconds(t.utc_offset.into()))),
            Y::Str(text) => canvas_web_core::time_parse::chrono_db_cast(text).ok().flatten(),
            _ => None,
        }
        .ok_or_else(|| JobError::new("Invalid scan retry timestamp"))?;
        if time >= now - TimeDelta::hours(1) {
            return Ok(());
        }
    }
    let (Y::Hash(pairs) | Y::HashWithIndifferentAccess(pairs)) = &mut results else {
        return Err(JobError::new("Invalid scan results"));
    };
    let timestamp = Y::Time(canvas_jobs::ruby::naive_utc_to_yaml_time(now));
    let tool = if timeout {
        set(pairs, "new_quizzes_scan_status", Y::Str("timeout".into()));
        set(
            pairs,
            "error",
            Y::Str("Timed out waiting for New Quizzes scan results after 3 hours".into()),
        );
        set(pairs, "completed_at", timestamp.clone());
        set(pairs, "timeout_at", timestamp);
        None
    } else {
        set(pairs, "retry_count", Y::Int(attempts + 1));
        set(pairs, "last_retry_at", timestamp);
        Some(sqlx::query_scalar::<_,i64>(
            "SELECT t.content_id FROM assignments a JOIN content_tags t ON t.context_id=a.id AND t.context_type='Assignment'
             JOIN context_external_tools e ON e.id=t.content_id AND t.content_type='ContextExternalTool'
             WHERE a.context_id=$1 AND a.context_type='Course' AND a.type='Assignment' AND a.workflow_state<>'deleted'
               AND e.tool_id='Quizzes 2' ORDER BY a.id DESC LIMIT 1"
        ).bind(course).fetch_one(&mut *tx).await?)
    };
    sqlx::query("UPDATE progresses SET results=$2,updated_at=$3,workflow_state=CASE WHEN $4 THEN 'completed' ELSE workflow_state END,
        completion=CASE WHEN $4 THEN 100 ELSE completion END WHERE id=$1")
        .bind(id).bind(yaml::encode(&results)).bind(now).bind(timeout).execute(&mut *tx).await?;
    tx.commit().await?;
    if let Some(tool) = tool {
        let base = call.shard_id.unwrap_or_default() * canvas_core::id::IDS_PER_SHARD;
        super::emit(
            env,
            call,
            "scan_youtube_links",
            json!({"scan_id":id.to_string(),"canvas_id":(base+course).to_string(),"external_tool_id":tool.to_string()}),
        )
        .await?;
    }
    Ok(())
}
