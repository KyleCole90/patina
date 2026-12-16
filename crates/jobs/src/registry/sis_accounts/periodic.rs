//! Jobs fanned out to individual shards by Delayed::Periodic.
use super::{Env, JobError, accounts};

pub(super) async fn rebuild_roots(env: &Env<'_>) -> Result<(), JobError> {
    // Account.root_accounts.active.non_shadow excludes the dummy root
    // and any records whose global ID is local to a different shard.
    let mut after = 0i64;
    loop {
        let roots: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM accounts WHERE root_account_id = 0 AND workflow_state <> 'deleted'
             AND id > $1 AND id < $2 ORDER BY id LIMIT 1000",
        )
        .bind(after)
        .bind(canvas_core::id::IDS_PER_SHARD)
        .fetch_all(env.pool)
        .await?;
        if roots.is_empty() {
            return Ok(());
        }
        for id in roots {
            accounts::rebuild(env, id).await?;
            after = id;
        }
    }
}

pub(super) async fn preserve_grades(env: &Env<'_>) -> Result<(), JobError> {
    let now = env.now();
    let recent: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT c.id,c.account_id FROM courses c LEFT JOIN enrollment_terms t ON t.id=c.enrollment_term_id
         WHERE c.grading_standard_id IS NULL AND COALESCE(c.conclude_at,t.end_at)
           BETWEEN $1::timestamp - interval '1 day' AND $1 ORDER BY c.id",
    )
    .bind(now)
    .fetch_all(env.pool)
    .await?;
    let mut standards = std::collections::HashMap::new();
    for &(_, account) in &recent {
        if let std::collections::hash_map::Entry::Vacant(entry) = standards.entry(account) {
            let chain = canvas_db::enrollments_store::account_chain_ids(env.pool, account).await?;
            let grade =
                canvas_db::assignments_store::account_chain_default_grading_standard_id(env.pool, &chain).await?;
            entry.insert(grade);
        }
    }
    let mut tx = env.pool.begin().await?;
    for (course, account) in recent {
        sqlx::query("UPDATE courses SET grading_standard_id = $1, updated_at = $2 WHERE id = $3")
            .bind(standards[&account])
            .bind(now)
            .bind(course)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}
