//! Reporting::CountsReport. Each run appends both snapshots; only the
//! last entry within a progressive period is replaced.
use crate::worker::{Env, JobError};
use chrono::{Datelike, Months, NaiveDate, TimeDelta};
use serde_json::{Value, json};

pub(super) async fn run(env: &Env<'_>) -> Result<(), JobError> {
    let now = env.now();
    let yesterday = now.date() - TimeDelta::days(1);
    let at = yesterday.and_hms_opt(23, 59, 0).unwrap();
    let roots: Vec<(i64, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT id,name,external_status FROM accounts WHERE root_account_id=0 AND id<>0
         AND workflow_state<>'deleted' AND external_status IS DISTINCT FROM 'test' ORDER BY id",
    )
    .fetch_all(env.pool)
    .await?;
    let base = canvas_db::default_shard_id(env.pool).await? * canvas_core::id::IDS_PER_SHARD;
    for (id, name, status) in roots {
        let (courses, teachers, students, users): (i64, i64, i64, i64) = sqlx::query_as(
            "WITH available AS (SELECT id FROM courses WHERE root_account_id=$1 AND workflow_state='available'
                AND (NOT $2 OR updated_at>$3))
             SELECT (SELECT count(*) FROM available),
                count(DISTINCT e.user_id) FILTER (WHERE e.type='TeacherEnrollment'),
                count(DISTINCT e.user_id) FILTER (WHERE e.type='StudentEnrollment'),
                count(DISTINCT e.user_id)
             FROM enrollments e JOIN available a ON a.id=e.course_id JOIN pseudonyms p ON p.user_id=e.user_id
             WHERE e.workflow_state<>'deleted' AND e.type<>'StudentViewEnrollment'
               AND p.workflow_state='active' AND p.last_request_at>$4",
        )
        .bind(id)
        .bind(status.as_deref() == Some("active"))
        .bind(at - Months::new(1))
        .bind(now - TimeDelta::days(30))
        .fetch_one(env.pool)
        .await?;
        let (files, files_size, media, media_size): (i64, i64, i64, i64) = if courses == 0 {
            (0, 0, 0, 0)
        } else {
            sqlx::query_as(
                "SELECT * FROM (SELECT count(*),coalesce(sum(size),0)::bigint FROM attachments
                 WHERE namespace IN ($1,$2) AND root_attachment_id IS NULL AND file_state<>'deleted') f,
                 (SELECT count(*),coalesce(sum(total_size),0)::bigint FROM media_objects
                 WHERE root_account_id=$3 AND attachment_id IS NULL AND workflow_state<>'deleted') m",
            )
            .bind(format!("account_{id}"))
            .bind(format!("account_{}", base + id))
            .bind(id)
            .fetch_one(env.pool)
            .await?
        };
        let detail = json!({"generated_at":at.and_utc().timestamp_millis(),"id":id,"name":name,"external_status":status,
            "courses":courses,"teachers":teachers,"students":students,"users":users,"files":files,
            "files_size":files_size,"media_files":media,"media_files_size":media_size*1000});
        let previous: Option<String> = sqlx::query_scalar(
            "SELECT data FROM report_snapshots WHERE account_id=$1 AND report_type='counts_progressive_detailed' ORDER BY id DESC LIMIT 1"
        ).bind(id).fetch_optional(env.pool).await?;
        let mut history = match previous {
            Some(s) => serde_json::from_str(&s).map_err(|e| JobError::new(e.to_string()))?,
            None => json!({"yearly":[],"monthly":[],"weekly":[]}),
        };
        advance(&mut history, &detail, yesterday)?;
        for (kind, data) in [("counts_detailed", detail), ("counts_progressive_detailed", history)] {
            sqlx::query("INSERT INTO report_snapshots(account_id,report_type,data,created_at,updated_at) VALUES($1,$2,$3,$4,$5)")
                .bind(id).bind(kind).bind(data.to_string()).bind(at).bind(now).execute(env.pool).await?;
        }
    }
    Ok(())
}

fn advance(history: &mut Value, detail: &Value, date: NaiveDate) -> Result<(), JobError> {
    if !history.is_object() {
        return Err(JobError::new("Invalid progressive report"));
    }
    history["generated_at"] = detail["generated_at"].clone();
    let mut period = json!({"year":date.year()});
    for (key, limit) in [("yearly", usize::MAX), ("monthly", 24), ("weekly", 52)] {
        match key {
            "monthly" => period["month"] = json!(date.month()),
            "weekly" => period["week"] = json!(date.iso_week().week()),
            _ => {}
        }
        let entries = history[key]
            .as_array_mut()
            .ok_or_else(|| JobError::new("Invalid report period"))?;
        if entries.last().is_some_and(|row| {
            row["year"] == period["year"]
                && match key {
                    "monthly" => row["month"] == period["month"],
                    "weekly" => row["week"] == period["week"],
                    _ => true,
                }
        }) {
            entries.pop();
        }
        let mut row = period.clone();
        for field in [
            "institutions",
            "courses",
            "teachers",
            "students",
            "users",
            "files",
            "files_size",
            "media_files",
            "media_files_size",
        ] {
            row[field] = detail[field].clone();
        }
        entries.push(row);
        entries.drain(..entries.len().saturating_sub(limit));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_a_week_spanning_months_and_bounds_history() {
        let mut history = json!({"yearly":[],"monthly":[],"weekly":[]});
        let mut day = NaiveDate::from_ymd_opt(2024, 1, 1).unwrap();
        let end = NaiveDate::from_ymd_opt(2027, 4, 1).unwrap();
        while day <= end {
            advance(&mut history, &json!({"courses":day.day()}), day).unwrap();
            day = day.succ_opt().unwrap();
        }
        assert_eq!(history["yearly"].as_array().unwrap().len(), 4);
        assert_eq!(history["monthly"].as_array().unwrap().len(), 24);
        assert_eq!(history["weekly"].as_array().unwrap().len(), 52);
        assert_eq!(history["monthly"][22]["courses"], 31);
        assert_eq!(history["weekly"][51]["courses"], 1);
        assert_eq!(history["weekly"][50]["week"], 12);
    }
}
