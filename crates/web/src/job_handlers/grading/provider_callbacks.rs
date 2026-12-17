//! Provider restoration uses the previous provider timestamp. A login deleted
//! independently, even on the same provider, must stay deleted.
use super::{Call, Env, JobError, R, dates::field, lti_download::submitted_at};
use canvas_db::{auth_rows, courses_rows, submissions_grading::generate_uuid_v4};
use canvas_web_core::{api::error_report::hostname, ctx::random_alnum, routes::lti::reg_services};
use chrono::NaiveDateTime;

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let pool = env.pool;
    if call.method == "invalidate_cache_key" {
        let Some(R::ActiveRecord { class, id }) = field(&call.receiver, "account") else {
            return Err(JobError::new("Expected navigation account"));
        };
        let updated: NaiveDateTime =
            sqlx::query_scalar("SELECT updated_at FROM accounts WHERE id=$1")
                .bind(id)
                .fetch_optional(pool)
                .await?
                .ok_or_else(|| JobError::not_found(class))?;
        reg_services::invalidate_navigation_cache(
            super::super::app().test_mode,
            canvas_db::default_shard_id(pool).await?,
            *id,
            updated,
        );
        return Ok(());
    }
    let R::ActiveRecord { class, id } = &call.receiver else {
        return Err(JobError::new("Expected authentication provider"));
    };
    let stamp: NaiveDateTime =
        sqlx::query_scalar("SELECT updated_at FROM authentication_providers WHERE id=$1")
            .bind(id)
            .fetch_optional(pool)
            .await?
            .ok_or_else(|| JobError::not_found(class))?;
    let restore = call.method == "restore_soft_deleted_pseudonyms";
    let previous = if restore {
        Some(
            call.args
                .first()
                .and_then(submitted_at)
                .ok_or_else(|| JobError::new("Expected previous provider timestamp"))?,
        )
    } else {
        None
    };
    let audit = !restore
        && canvas_db::settings::get(pool, "pseudonym_auditor_killswitch")
            .await?
            .as_deref()
            != Some("true");
    let mut last = 0_i64;
    loop {
        let batch:Vec<(i64,i64,i64)>=sqlx::query_as("SELECT id,user_id,account_id FROM pseudonyms WHERE authentication_provider_id=$1 AND id>$2 AND CASE WHEN $3::timestamp IS NULL THEN workflow_state<>'deleted' ELSE workflow_state='deleted' AND deleted_at=$3 END ORDER BY id LIMIT 1000").bind(id).bind(last).bind(previous).fetch_all(pool).await?;
        if batch.is_empty() {
            break;
        }
        for (pid, user, account) in batch {
            last = pid;
            let now = env.now();
            let updated=sqlx::query("UPDATE pseudonyms SET workflow_state=$2,deleted_at=$3,updated_at=$4,perishable_token=$5 WHERE id=$1 AND CASE WHEN $6::timestamp IS NULL THEN workflow_state<>'deleted' ELSE workflow_state='deleted' AND deleted_at=$6 END").bind(pid).bind(if restore{"active"}else{"deleted"}).bind((!restore).then_some(stamp)).bind(now).bind(random_alnum(20)).bind(previous).execute(pool).await?;
            if updated.rows_affected() == 0 {
                continue;
            }
            if audit {
                auth_rows::insert_pseudonym_audit(
                    pool,
                    pid,
                    account,
                    0,
                    "deleted",
                    &hostname(),
                    &std::process::id().to_string(),
                    &generate_uuid_v4(),
                    Some(&call.job_id.to_string()),
                    now,
                )
                .await?;
            }
            let fake = auth_rows::user_is_fake_student(pool, user).await?;
            let mut tx = pool.begin().await?;
            courses_rows::sync_user_account_associations(&mut tx, user, fake, now).await?;
            tx.commit().await?;
        }
    }
    Ok(())
}
