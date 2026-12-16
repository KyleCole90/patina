//! Account-default grading changes run inline in test, or fan out by course.
use super::{Call, Env, JobError, PerformableMethod, R, RubyJob, RubyOptions, Strand, priority, ruby};
use canvas_db::rubrics_upload_tail as db;
use canvas_web_assignments::routes::grading_config::regrade_affected_assignments;

fn number(value: &R) -> Result<i64, JobError> {
    if let R::Int(id) = value {
        return Ok(*id);
    }
    Err(JobError::new("Expected an integer id"))
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let R::ActiveRecord { class, id } = &call.receiver else {
        return Err(JobError::new("Expected an account"));
    };
    if class != "Account"
        || !sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT FROM accounts WHERE id = $1)")
            .bind(id)
            .fetch_one(env.pool)
            .await?
    {
        return Err(JobError::not_found("Account"));
    }
    let (assignments, scheme) = match (call.method.as_str(), call.args.as_slice()) {
        ("regrade_affected_assignments", [R::Array(ids), scheme]) => (Some(ids), scheme),
        ("recompute_assignments_using_account_default", [scheme]) => (None, scheme),
        _ => return Err(JobError::new("Invalid account grading arguments")),
    };
    let standard = match scheme {
        R::Nil => None,
        value => Some(number(value)?),
    };
    if let Some(ids) = assignments {
        let ids = ids.iter().map(number).collect::<Result<Vec<_>, _>>()?;
        return regrade_affected_assignments(env.pool, &ids, standard, env.now())
            .await
            .map_err(|err| JobError::new(err.0));
    }
    if let Some(id) = standard
        && canvas_db::grading_config_rows::standard(env.pool, id).await?.is_none()
    {
        return Err(JobError::not_found("GradingStandard"));
    }
    let shard = canvas_db::default_shard_id(env.pool).await?;
    let server = canvas_db::lti_ags::default_database_server_id(env.pool)
        .await?
        .unwrap_or_else(|| {
            if super::super::app().test_mode {
                "test"
            } else {
                "production"
            }
            .to_owned()
        });
    let mut stack = vec![*id];
    let mut visited = std::collections::HashSet::new();
    while let Some(account) = stack.pop() {
        if !visited.insert(account) {
            continue;
        }
        for course in db::courses_using_account_default_grading(env.pool, account).await? {
            let ids = db::affected_assignment_ids_for_course(env.pool, course).await?;
            if env.local {
                regrade_affected_assignments(env.pool, &ids, standard, env.now())
                    .await
                    .map_err(|err| JobError::new(err.0))?;
                continue;
            }
            let job = RubyJob::PerformableMethod(
                PerformableMethod::on_record("Account", account, "regrade_affected_assignments")
                    .arg(R::Array(ids.into_iter().map(R::Int).collect()))
                    .arg(scheme.clone())
                    .sender(ruby::Sender::SelfObject),
            );
            let global = shard * canvas_core::id::IDS_PER_SHARD + course;
            let opts = RubyOptions {
                priority: priority::LOWER,
                shard_id: ruby::shard_id_from_default(shard),
                strand: Strand::One(format!(r#"["recalc_account_default", {server:?}]"#)),
                singleton: Some(format!("recalc_account_default:{global}")),
                ..Default::default()
            };
            let mut conn = env.pool.acquire().await?;
            ruby::enqueue(&mut conn, &job, &opts, env.now())
                .await
                .map_err(|err| JobError::new(format!("{err:?}")))?;
        }
        stack.extend(
            db::sub_accounts_without_grading_standard(env.pool, account)
                .await?
                .into_iter()
                .rev(),
        );
    }
    Ok(())
}
