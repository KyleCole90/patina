//! Term edits invalidate enrollment states before queuing.
//! The local Rails adapter performs the second stage inline.
use super::{Call, Env, JobError, R};
use canvas_jobs::{
    queue::{Strand, priority},
    ruby::{self, PerformableMethod, RubyJob, RubyOptions},
};

async fn process(
    env: &Env<'_>,
    ids: &[i64],
    method: PerformableMethod,
    strand: Strand,
) -> Result<(), JobError> {
    if env.local {
        return super::super::courses::process_states_for_ids(env, ids).await;
    }
    let shard = canvas_db::default_shard_id(env.pool).await?;
    let opts = RubyOptions {
        priority: priority::LOW,
        shard_id: ruby::shard_id_from_default(shard),
        strand,
        ..Default::default()
    };
    let mut conn = env.pool.acquire().await?;
    ruby::enqueue(
        &mut conn,
        &RubyJob::PerformableMethod(method),
        &opts,
        env.now(),
    )
    .await
    .map_err(|e| JobError::new(format!("{e:?}")))?;
    Ok(())
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let [term @ R::ActiveRecord { class, id }, rest @ ..] = call.args.as_slice() else {
        return Err(JobError::new("Expected term"));
    };
    if class != "EnrollmentTerm" {
        return Err(JobError::new("Expected term"));
    }
    let kind = match rest {
        [] | [R::Nil] => None,
        [R::Str(s)] => Some(s.as_str()),
        _ => return Err(JobError::new("Expected enrollment type")),
    };
    let root: i64 = sqlx::query_scalar("SELECT root_account_id FROM enrollment_terms WHERE id=$1")
        .bind(id)
        .fetch_optional(env.pool)
        .await?
        .ok_or_else(|| JobError::not_found("EnrollmentTerm"))?;
    let gid = canvas_db::default_shard_id(env.pool).await? * canvas_core::id::IDS_PER_SHARD + root;
    let mut last = 0_i64;
    loop {
        let ids:Vec<i64>=sqlx::query_scalar("SELECT e.id FROM enrollments e JOIN courses c ON c.id=e.course_id WHERE c.enrollment_term_id=$1 AND e.id>$2 AND ($3::text IS NULL OR e.type=$3) ORDER BY e.id LIMIT 1000").bind(id).bind(last).bind(kind).fetch_all(env.pool).await?;
        let Some(&end) = ids.last() else { break };
        last = end;
        let changed=sqlx::query("UPDATE enrollment_states SET lock_version=COALESCE(lock_version,0)+1,state_is_current=false WHERE enrollment_id=ANY($1) AND state IN ('pending_invited','pending_active','invited','active','completed','inactive')").bind(&ids).execute(env.pool).await?;
        if changed.rows_affected() == 0 {
            continue;
        }
        let method =
            PerformableMethod::on_class("EnrollmentState", "process_term_states_in_ranges").args(
                vec![
                    R::Int(ids[0]),
                    R::Int(end),
                    term.clone(),
                    rest.first().cloned().unwrap_or(R::Nil),
                ],
            );
        let pending: Vec<i64> = if env.local {
            sqlx::query_scalar("SELECT enrollment_id FROM enrollment_states WHERE enrollment_id=ANY($1) AND (NOT state_is_current OR NOT access_is_current)").bind(&ids).fetch_all(env.pool).await?
        } else {
            vec![]
        };
        process(
            env,
            &pending,
            method,
            Strand::N("invalidate_states_for_term".into(), Some(gid.to_string())),
        )
        .await?;
    }
    Ok(())
}
