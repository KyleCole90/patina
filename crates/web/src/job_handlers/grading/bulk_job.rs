//! Enrollment::BulkUpdate#bulk_enrollment on a Progress job.
use super::{Call, Clock, Env, JobError, R, dates::field};
use canvas_web_core::{Ctx, api};

fn string(value: &R) -> Option<String> {
    match value {
        R::Int(id) => Some(id.to_string()),
        R::Str(s) => Some(s.clone()),
        _ => None,
    }
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let Some(R::ActiveRecord { id, .. }) = field(&call.receiver, "context") else {
        return Err(JobError::new("Expected enrollment account"));
    };
    let account = canvas_db::accounts::find(env.pool, *id)
        .await?
        .ok_or_else(|| JobError::not_found("Account"))?;
    let root = canvas_db::accounts::find(env.pool, account.root_account_id.unwrap_or(*id))
        .await?
        .ok_or_else(|| JobError::not_found("Account"))?;
    let service = api::Call {
        ctx: Ctx::for_service(
            super::super::app(),
            Clock::Frozen(env.now().and_utc()),
            root,
        ),
        params: Default::default(),
        enc: Default::default(),
        origin: "http://localhost".into(),
    };
    let ids = |key| match call.keyword(key) {
        Some(R::Array(values)) => Ok(values.iter().filter_map(string).collect::<Vec<_>>()),
        _ => Err(JobError::new("Missing enrollment ids")),
    };
    let kind = call
        .keyword("enrollment_type")
        .and_then(string)
        .unwrap_or_else(|| "StudentEnrollment".into());
    let errors = canvas_web_courses::routes::enrollments::enroll_batch(
        &service,
        &ids("user_ids")?,
        &ids("course_ids")?,
        &kind,
        call.keyword("role_id")
            .and_then(string)
            .and_then(|s| s.parse().ok()),
        call.keyword("start_at").and_then(string),
        call.keyword("end_at").and_then(string),
    )
    .await
    .map_err(|e| JobError::new(e.0))?;
    if let Some(R::ActiveRecord { class, id }) = call.args.first()
        && class == "Progress"
    {
        let mut results = Vec::new();
        for (user, msg) in errors {
            let key = R::Int(user);
            results.retain(|(k, _)| k != &key);
            results.push((key, R::Str(msg)));
        }
        let result = R::Hash(vec![(R::Symbol("errors".into()), R::Hash(results))]);
        let mut conn = env.pool.acquire().await?;
        canvas_jobs::progress::set_results(
            &mut conn,
            *id,
            &canvas_core::yaml::encode_ruby(&result),
            env.now(),
        )
        .await?;
    }
    Ok(())
}
