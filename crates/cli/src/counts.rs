//! Reporting::CountsReport snapshots for the current database.
use crate::Result;
use canvas_core::id::IDS_PER_SHARD;
use serde_json::{Value, json};
use sqlx::PgPool;

const TOTALS: &str = r#"
WITH courses_used AS (
  SELECT id FROM courses
  WHERE root_account_id=$1 AND workflow_state='available'
  AND ($2 <> 'active' OR updated_at > current_date-1+time '23:59'-interval '1 month')
), users_used AS (
  SELECT e.user_id,e.type FROM enrollments e JOIN pseudonyms p ON p.user_id=e.user_id
  WHERE e.workflow_state<>'deleted' AND e.type<>'StudentViewEnrollment'
  AND e.course_id IN (SELECT id FROM courses_used)
  AND p.workflow_state='active' AND p.last_request_at>now()-interval '30 days'
), files_used AS (
  SELECT size FROM attachments WHERE namespace IN ($3,$4)
  AND root_attachment_id IS NULL AND file_state<>'deleted'
), media_used AS (
  SELECT total_size FROM media_objects WHERE root_account_id=$1
  AND attachment_id IS NULL AND workflow_state<>'deleted'
)
SELECT (SELECT count(*) FROM courses_used),
       count(DISTINCT user_id) FILTER (WHERE type='TeacherEnrollment'),
       count(DISTINCT user_id) FILTER (WHERE type='StudentEnrollment'),
       count(DISTINCT user_id),
       (SELECT count(*) FROM files_used), (SELECT COALESCE(sum(size),0)::bigint FROM files_used),
       (SELECT count(*) FROM media_used), (SELECT COALESCE(sum(total_size),0)::bigint*1000 FROM media_used)
FROM users_used
"#;

fn append(
    history: &mut Value,
    key: &str,
    mut entry: Value,
    counts: &Value,
    limit: usize,
) -> Result<()> {
    let series = history[key]
        .as_array_mut()
        .ok_or("invalid progressive counts")?;
    if series.last().is_some_and(|last| {
        last["year"] == entry["year"]
            && match key {
                "yearly" => true,
                "monthly" => last["month"] == entry["month"],
                _ => last["week"] == entry["week"],
            }
    }) {
        series.pop();
    }
    entry["institutions"] = Value::Null;
    for (k, v) in counts.as_object().unwrap() {
        entry[k] = v.clone();
    }
    series.push(entry);
    series.drain(..series.len().saturating_sub(limit));
    Ok(())
}

pub async fn report(pool: &PgPool) -> Result<()> {
    let (year, month, week, timestamp): (i32, i32, i32, i64) = sqlx::query_as(
        "SELECT extract(year from current_date-1)::int,extract(month from current_date-1)::int,
          extract(week from current_date-1)::int,extract(epoch from (current_date-1+time '23:59'))::bigint*1000")
        .fetch_one(pool).await?;
    let shard = canvas_db::shards::default_shard_id(pool).await?;
    let roots: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT id,name,external_status FROM accounts WHERE root_account_id=0 AND id<>0
         AND workflow_state<>'deleted' AND external_status<>'test' AND id<$1 ORDER BY id",
    )
    .bind(IDS_PER_SHARD)
    .fetch_all(pool)
    .await?;
    for (id, name, status) in roots {
        let (courses, teachers, students, users, files, size, media, media_size): (
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
        ) = sqlx::query_as(TOTALS)
            .bind(id)
            .bind(&status)
            .bind(format!("account_{id}"))
            .bind(format!("account_{}", shard * IDS_PER_SHARD + id))
            .fetch_one(pool)
            .await?;
        let counts = json!({"courses":courses,"teachers":teachers,"students":students,"users":users,
            "files":if courses>0 {files}else{0},"files_size":if courses>0 {size}else{0},
            "media_files":if courses>0 {media}else{0},"media_files_size":if courses>0 {media_size}else{0}});
        let mut detail =
            json!({"generated_at":timestamp,"id":id,"name":name,"external_status":status});
        for (k, v) in counts.as_object().unwrap() {
            detail[k] = v.clone();
        }
        let previous: Option<String> = sqlx::query_scalar(
            "SELECT data FROM report_snapshots WHERE account_id=$1
            AND report_type='counts_progressive_detailed' ORDER BY id DESC LIMIT 1",
        )
        .bind(id)
        .fetch_optional(pool)
        .await?;
        let mut history = match previous {
            Some(data) => serde_json::from_str(&data)?,
            None => json!({"yearly":[],"monthly":[],"weekly":[]}),
        };
        history["generated_at"] = timestamp.into();
        append(
            &mut history,
            "yearly",
            json!({"year":year}),
            &counts,
            usize::MAX,
        )?;
        append(
            &mut history,
            "monthly",
            json!({"year":year,"month":month}),
            &counts,
            24,
        )?;
        append(
            &mut history,
            "weekly",
            json!({"year":year,"month":month,"week":week}),
            &counts,
            52,
        )?;
        for (kind, values) in [
            ("counts_detailed", detail),
            ("counts_progressive_detailed", history),
        ] {
            sqlx::query(
                "INSERT INTO report_snapshots(report_type,data,created_at,updated_at,account_id)
                         VALUES($1,$2,current_date-1+time '23:59',now(),$3)",
            )
            .bind(kind)
            .bind(values.to_string())
            .bind(id)
            .execute(pool)
            .await?;
        }
    }
    Ok(())
}
