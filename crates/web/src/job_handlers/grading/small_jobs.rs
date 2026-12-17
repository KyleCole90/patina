//! Maintenance jobs submitted by the job console and upload controllers.
use super::{Call, Clock, Env, JobError, R};
use canvas_web_core::{Ctx, api, routes::files::purge::InstFs};

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    match (&call.receiver, call.method.as_str()) {
        (_, "run_unstucker!") => unblock(env, call).await,
        (R::ActiveRecord { id, .. }, "safe_delete_unused_instfs_uuid") => {
            let [R::Str(uuid)] = call.args.as_slice() else {
                return Err(JobError::new("Expected InstFS UUID"));
            };
            let (current, root): (Option<String>, i64) =
                sqlx::query_as("SELECT instfs_uuid, root_account_id FROM attachments WHERE id=$1")
                    .bind(id)
                    .fetch_one(env.pool)
                    .await?;
            if current.as_ref() == Some(uuid) {
                return Err(JobError::new("instfs_uuid in use"));
            }
            let shared: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM attachments WHERE instfs_uuid=$1)")
                    .bind(uuid)
                    .fetch_one(env.pool)
                    .await?;
            if shared {
                return Ok(());
            }
            let call = service(env, root).await?;
            let fs = InstFs::load(&call).map_err(|e| JobError::new(e.0))?;
            let url = fs.signed_url(&format!("/files/{uuid}"));
            let response = canvas_web_core::canvas_http::request_full(
                "DELETE",
                &url,
                4,
                call.ctx.app.test_mode,
            )
            .await
            .map_err(|e| JobError::new(format!("{e:?}")))?;
            if response.status != 200 {
                return Err(JobError::new(format!(
                    "received code \"{}\" from service, with message \"{}\"",
                    response.status,
                    String::from_utf8_lossy(&response.body)
                )));
            }
            Ok(())
        }
        (R::ActiveRecord { id, .. }, "invite_users_from_context") => {
            let (ctx, ctx_id, title, root): (String,i64,String,i64) = sqlx::query_as(
                "SELECT context_type,context_id,title,root_account_id FROM web_conferences WHERE id=$1"
            ).bind(id).fetch_one(env.pool).await?;
            let ids = match call.args.first() {
                Some(R::Array(values)) => Some(
                    values
                        .iter()
                        .filter_map(|v| match v {
                            R::Int(id) => Some(*id),
                            R::Str(s) => s.parse().ok(),
                            _ => None,
                        })
                        .collect(),
                ),
                _ => None,
            };
            let service = service(env, root).await?;
            canvas_web_groups::routes::groups_collab::invite_queued(
                &service, *id, &ctx, ctx_id, &title, root, ids,
            )
            .await
            .map_err(|e| JobError::new(e.0))?;
            Ok(())
        }
        _ => Err(JobError::new("Invalid maintenance job")),
    }
}

pub(super) async fn service(env: &Env<'_>, root: i64) -> Result<api::Call, JobError> {
    let root = canvas_db::accounts::find(env.pool, root)
        .await?
        .ok_or_else(|| JobError::not_found("Account"))?;
    Ok(api::Call {
        ctx: Ctx::for_service(
            super::super::app(),
            Clock::Frozen(env.now().and_utc()),
            root,
        ),
        params: Default::default(),
        enc: Default::default(),
        origin: "http://localhost".into(),
    })
}

async fn unblock(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let shards = canvas_db::auth_admin_rows::list_delayed_job_shards(env.pool).await?;
    if let Some(R::Array(filter)) = call.keyword("shard_ids")
        && !filter.is_empty()
        && !shards.iter().any(|s| {
            filter.iter().any(|v| match v {
                R::Int(i) => s.id == *i,
                R::Str(raw) => raw.parse().ok() == Some(s.id),
                _ => false,
            })
        })
    {
        return Ok(());
    }
    // SwitchmanInstJobs::JobsMigrator releases the first job even for
    // n-strands. The delete trigger fills the remaining slots on completion.
    for (column, scope) in [
        ("strand", "strand IS NOT NULL"),
        ("singleton", "strand IS NULL AND singleton IS NOT NULL"),
    ] {
        let sql = format!(
            "WITH candidates AS (
            SELECT DISTINCT {column} AS name FROM delayed_jobs WHERE {scope}
        ), blocked AS (
            SELECT name FROM candidates c WHERE NOT EXISTS (
                SELECT 1 FROM delayed_jobs j WHERE j.{column}=c.name
                AND (j.next_in_strand OR j.source='JobsMigrator::StrandBlocker')
            )
        ), heads AS (
            SELECT DISTINCT ON ({column}) id FROM delayed_jobs
            WHERE {column} IN (SELECT name FROM blocked)
            AND shard_id NOT IN (SELECT id FROM switchman_shards WHERE block_stranded OR jobs_held)
            ORDER BY {column},strand_order_override,id LIMIT 10000
        )
        UPDATE delayed_jobs SET next_in_strand=true WHERE id IN (SELECT id FROM heads)"
        );
        while sqlx::query(&sql).execute(env.pool).await?.rows_affected() > 0 {}
    }
    Ok(())
}
