use crate::{Result, jobs};
use canvas_jobs::ruby::{self, PerformableMethod as Method, RubyOptions, RubyValue as R, Sender};
use canvas_web_core::routes::auth::crypto::canvas_slug;
use chrono::{NaiveDateTime, TimeDelta, Utc};
use sqlx::{PgConnection, query, query_as, query_scalar};

// The parent version is written by the child's save callback, before
// the child's own version. The initial snapshots precede excused=false.
async fn version(db: &mut PgConnection, id: i64, columns: &[String]) -> Result<()> {
    let (row, created): (String, NaiveDateTime) =
        query_as("SELECT to_jsonb(s)::text,created_at FROM submissions s WHERE id=$1")
            .bind(id)
            .fetch_one(&mut *db)
            .await?;
    let row: serde_json::Value = serde_json::from_str(&row)?;
    let mut fields = Vec::new();
    for column in columns {
        let value = match column.as_str() {
            "created_at" => R::Anchor(1, Box::new(ruby::naive_utc_to_time_with_zone(created))),
            "updated_at" => R::Alias(1),
            "turnitin_data" => R::Hash(vec![]),
            _ => match &row[column] {
                serde_json::Value::String(v) => R::Str(v.clone()),
                serde_json::Value::Number(v) => {
                    R::Int(v.as_i64().ok_or("Unexpected submission field")?)
                }
                serde_json::Value::Bool(v) => R::Bool(*v),
                serde_json::Value::Null => R::Nil,
                _ => return Err(format!("Unexpected submission column {column}").into()),
            },
        };
        fields.push((R::Str(column.clone()), value));
    }
    let yaml = ruby::yaml::encode_ruby(&R::Hash(fields));
    let table = format!("versions_{}", id / 5_000_000);
    let partition: bool = query_scalar("SELECT to_regclass($1) IS NOT NULL")
        .bind(&table)
        .fetch_one(&mut *db)
        .await?;
    let table = if partition { &table } else { "versions" };
    query(&format!("WITH v AS (INSERT INTO {table}(versionable_id,versionable_type,number,yaml,created_at) VALUES($1,'Submission',1,$2,now()) RETURNING id)
        INSERT INTO submission_versions(context_id,context_type,assignment_id,user_id,version_id,root_account_id,created_at,updated_at)
        SELECT course_id,'Course',assignment_id,user_id,v.id,root_account_id,now(),now() FROM v CROSS JOIN submissions WHERE submissions.id=$1"))
        .bind(id).bind(yaml).execute(db).await?;
    Ok(())
}

pub async fn run(db: &mut PgConnection, local: bool) -> Result<()> {
    let missing: Vec<(i64, i64, i64, i64, i64, bool)> =
        query_as(include_str!("../sql/submissions.sql"))
            .bind(local)
            .fetch_all(&mut *db)
            .await?;
    if missing.is_empty() {
        return Ok(());
    }
    let columns:Vec<String>=query_scalar("SELECT attname::text FROM pg_attribute WHERE attrelid='submissions'::regclass AND attnum>0 AND NOT attisdropped ORDER BY attnum").fetch_all(&mut *db).await?;
    let shard = jobs::shard(db).await?;
    let sender = if local {
        Sender::SelfObject
    } else {
        Sender::Bypass
    };
    for (child, user, course, root, parent, checkpoints) in missing {
        let mut created = Vec::new();
        for assignment in std::iter::once(child).chain(checkpoints.then_some(parent)) {
            let id:Option<i64>=query_scalar("INSERT INTO submissions(assignment_id,user_id,course_id,root_account_id,workflow_state,anonymous_id,lti_id,created_at,updated_at)
                SELECT $1,$2,$3,$4,'unsubmitted',$5,gen_random_uuid()::text,now(),now()
                WHERE NOT EXISTS(SELECT FROM submissions WHERE assignment_id=$1 AND user_id=$2) ON CONFLICT DO NOTHING RETURNING id")
                .bind(assignment).bind(user).bind(course).bind(root).bind(canvas_slug(None,5)).fetch_optional(&mut *db).await?;
            if let Some(id) = id {
                created.push(id);
            }
        }
        for &id in created.iter().rev() {
            version(db, id, &columns).await?;
        }
        if let [_, id] = created.as_slice() {
            query("UPDATE submissions SET excused=false WHERE id=$1")
                .bind(id)
                .execute(&mut *db)
                .await?;
        }
        for id in created {
            jobs::send(
                db,
                Method::on_record("Course", course, "clear_todo_list_cache")
                    .sender(sender)
                    .arg(R::Symbol("admins".into())),
                RubyOptions {
                    singleton: Some(format!("course_clear_cache_{}_admins", canvas_db::shards::global_id(shard, course))),
                    run_at: Some(Utc::now().naive_utc() + TimeDelta::seconds(15)),
                    ..Default::default()
                },
            )
            .await?;
            jobs::send(
                db,
                Method::on_record("Submission", id, "context_module_action").sender(sender),
                RubyOptions {
                    singleton: Some(format!("submission_context_module_action_{}", canvas_db::shards::global_id(shard, id))),
                    ..Default::default()
                },
            )
            .await?;
            crate::invalidate(&format!(
                "{{cache_register/users/{}}}/submissions",
                canvas_db::shards::global_id(shard, user)
            ))?;
        }
    }
    Ok(())
}
