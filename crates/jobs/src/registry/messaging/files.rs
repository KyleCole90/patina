use super::{
    Call, Env, JobError, PerformableMethod, RubyJob, RubyOptions, RubyValue as R, Sender, ruby,
};
use canvas_core::yaml;
use canvas_db::notify_store as notify;
use chrono::{NaiveDateTime, TimeDelta};
use sqlx::FromRow;

#[derive(FromRow)]
struct Batch {
    attachment_id: i64,
    context_id: Option<i64>,
    context_type: Option<String>,
    last_upload: NaiveDateTime,
    names: Vec<Option<String>>,
}

pub(super) async fn process(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let quiet = env.now() - TimeDelta::minutes(5);
    let cutoff = env.now() - TimeDelta::days(5);
    loop {
        let batches = sqlx::query_as::<_, Batch>(
            "SELECT MIN(id) AS attachment_id, context_id, context_type,
                    MAX(updated_at) AS last_upload, ARRAY_AGG(display_name) AS names
               FROM attachments WHERE need_notify GROUP BY context_id, context_type
             HAVING MAX(updated_at) < $1 LIMIT 500",
        )
        .bind(quiet)
        .fetch_all(env.pool)
        .await?;
        if batches.is_empty() {
            return Ok(());
        }
        for batch in batches {
            // Rails clears even discarded or inaccessible groups. Leave a
            // concurrent upload newer than the snapshot for the next pass.
            loop {
                let result = sqlx::query(
                    "UPDATE attachments SET need_notify=NULL WHERE id IN (
                        SELECT id FROM attachments WHERE need_notify
                         AND context_id IS NOT DISTINCT FROM $1
                         AND context_type IS NOT DISTINCT FROM $2
                         AND updated_at <= $3 ORDER BY id LIMIT 10000)
                     AND updated_at <= $3",
                )
                .bind(batch.context_id)
                .bind(&batch.context_type)
                .bind(batch.last_upload)
                .execute(env.pool)
                .await?;
                if result.rows_affected() < 10000 {
                    break;
                }
            }
            if batch.last_upload >= cutoff {
                enqueue(env, call, batch).await?;
            }
        }
    }
}

fn files_hidden(config: Option<&str>) -> Result<bool, JobError> {
    let Some(raw) = config.filter(|s| !s.is_empty()) else {
        return Ok(false);
    };
    let tabs =
        yaml::decode(raw).map_err(|e| JobError::new(format!("invalid course tabs: {e:?}")))?;
    Ok(tabs
        .as_array()
        .unwrap_or_default()
        .iter()
        .find(|tab| tab.get("id").and_then(|v| v.as_i64()) == Some(11))
        .and_then(|tab| tab.get("hidden"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false))
}

async fn enqueue(env: &Env<'_>, call: &Call, batch: Batch) -> Result<(), JobError> {
    let Some(context_id) = batch.context_id else {
        return Ok(());
    };
    let uploader: Option<i64> = sqlx::query_scalar("SELECT user_id FROM attachments WHERE id=$1")
        .bind(batch.attachment_id)
        .fetch_optional(env.pool)
        .await?
        .ok_or_else(|| JobError::not_found("Attachment"))?;
    let recipients = match batch.context_type.as_deref() {
        Some("Course") => {
            let course: Option<(Option<String>, bool)> = sqlx::query_as(
                "SELECT c.tab_configuration,
                        COALESCE(a.locked OR a.file_state='hidden' OR a.lock_at<$2 OR a.unlock_at>$2
                              OR f.locked OR f.workflow_state='hidden' OR f.lock_at<$2 OR f.unlock_at>$2, false)
                   FROM attachments a JOIN courses c ON c.id=a.context_id
                   LEFT JOIN enrollment_terms t ON t.id=c.enrollment_term_id
                   LEFT JOIN folders f ON f.id=a.folder_id
                  WHERE a.id=$1 AND c.workflow_state='available'
                    AND COALESCE(CASE WHEN c.restrict_enrollments_to_course_dates THEN c.conclude_at END,
                                 t.end_at, $2) >= $2",
            ).bind(batch.attachment_id).bind(env.now()).fetch_optional(env.pool).await?;
            let Some((tabs, locked)) = course else {
                return Ok(());
            };
            if locked || files_hidden(tabs.as_deref())? {
                notify::course_participating_admin_ids(env.pool, context_id).await?
            } else {
                notify::course_participants_by_date(env.pool, context_id).await?
            }
        }
        Some("Group") => {
            sqlx::query_scalar(
                "SELECT DISTINCT u.id FROM group_memberships gm JOIN users u ON u.id=gm.user_id
              WHERE gm.group_id=$1 AND gm.workflow_state='accepted' ORDER BY u.id",
            )
            .bind(context_id)
            .fetch_all(env.pool)
            .await?
        }
        _ => return Ok(()),
    };
    let keys: Vec<_> = recipients
        .into_iter()
        .filter(|id| Some(*id) != uploader)
        .map(|id| R::Str(format!("user_{id}")))
        .collect();
    if keys.is_empty() {
        return Ok(());
    }
    let name = if batch.names.len() > 1 {
        "New Files Added"
    } else {
        "New File Added"
    };
    let notification = notify::notification_by_name(env.pool, name)
        .await?
        .map_or(R::Nil, |n| R::ActiveRecord {
            class: "Notification".into(),
            id: n.id,
        });
    let data = R::Hash(vec![
        (R::Symbol("count".into()), R::Int(batch.names.len() as i64)),
        (
            R::Symbol("display_names".into()),
            R::Array(
                batch
                    .names
                    .into_iter()
                    .map(|v| v.map_or(R::Nil, R::Str))
                    .collect(),
            ),
        ),
    ]);
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_class("DelayedNotification", "process")
            .args(vec![
                R::ActiveRecord {
                    class: "Attachment".into(),
                    id: batch.attachment_id,
                },
                notification,
                R::Array(keys),
                data,
            ])
            .sender(if env.local {
                Sender::SelfObject
            } else {
                Sender::Bypass
            }),
    );
    let opts = RubyOptions {
        priority: 30,
        shard_id: call.shard_id,
        ..Default::default()
    };
    let mut conn = env.pool.acquire().await?;
    ruby::enqueue(&mut conn, &job, &opts, env.now())
        .await
        .map_err(|e| JobError::new(format!("queue file notification: {e:?}")))?;
    Ok(())
}

#[test]
fn only_the_files_tab_limits_recipients() {
    assert!(!files_hidden(None).unwrap());
    assert!(!files_hidden(Some("---\n- :id: 12\n  :hidden: true\n")).unwrap());
    assert!(files_hidden(Some("---\n- :id: 11\n  :hidden: true\n")).unwrap());
}
