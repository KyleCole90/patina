//! Progress::Work starts and completes the progress around these methods.
use super::{Call, Env, JobError, R};
use canvas_core::yaml::{Value as Y, encode};
use canvas_web_core::{
    api,
    ctx::{Clock, Ctx},
};

pub(super) fn field<'a>(object: &'a R, name: &str) -> Option<&'a R> {
    let pairs = match object {
        R::Object { ivars, .. } => ivars,
        R::HashWithIndifferentAccess(pairs) | R::Hash(pairs) => pairs,
        _ => return None,
    };
    pairs
        .iter()
        .find_map(|(key, value)| matches!(key, R::Str(s) | R::Symbol(s) if s == name).then_some(value))
}

pub(super) fn record(value: Option<&R>, expected: &str) -> Result<i64, JobError> {
    match value {
        Some(R::ActiveRecord { class, id }) if class == expected => Ok(*id),
        _ => Err(JobError::new(format!("Expected {expected}"))),
    }
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let account = record(field(&call.receiver, "context"), "Account")?;
    let actor = record(field(&call.receiver, "current_user"), "User")?;
    let progress = record(call.args.first(), "Progress")?;
    let Some(R::Array(ids)) = call.keyword("user_ids") else {
        return Err(JobError::new("Expected user_ids"));
    };
    let event = call.keyword("user_params").and_then(|p| field(p, "event"));
    let update = call.method == "update_users";
    let context = canvas_db::accounts::find(env.pool, account)
        .await?
        .ok_or_else(|| JobError::not_found("Account"))?;
    let root = match context.root_account_id {
        Some(root) if root != 0 => canvas_db::accounts::find(env.pool, root)
            .await?
            .ok_or_else(|| JobError::not_found("Account"))?,
        _ => context,
    };
    if canvas_db::users::profile(env.pool, actor).await?.is_none() {
        return Err(JobError::not_found("User"));
    }
    let service = api::Call {
        ctx: Ctx::for_service(super::super::app(), Clock::Frozen(env.now().and_utc()), root),
        params: Default::default(),
        enc: Default::default(),
        origin: String::new(),
    };
    let mut errors = Vec::new();
    let mut previous = 0;
    let mut changed = env.now();
    {
        let mut conn = env.pool.acquire().await?;
        canvas_db::submissions_grading::set_progress_completion(&mut conn, progress, 0.0).await?;
    }
    for (index, value) in ids.iter().enumerate() {
        let (raw, key) = match value {
            R::Str(s) => (s.clone(), Y::Str(s.clone())),
            R::Int(id) => (id.to_string(), Y::Int(*id)),
            _ => return Err(JobError::new("Invalid user id")),
        };
        let result = apply(&service, account, actor, &raw, update, event).await;
        let error = match result {
            Ok(true) => None,
            Ok(false) => Some("Can not be removed".to_string()),
            Err(message) => {
                let action = if update { "updating" } else { "removing" };
                Some(format!("Error {action} user: {message}"))
            }
        };
        if let Some(error) = error {
            if let Some((_, old)) = errors.iter_mut().find(|(k, _)| *k == key) {
                *old = Y::Str(error);
            } else {
                errors.push((key, Y::Str(error)));
            }
        }
        let completion = 100.0 * (index + 1) as f64 / ids.len() as f64;
        if completion as i64 != previous || (env.now() - changed).num_seconds() > 15 {
            let mut conn = env.pool.acquire().await?;
            canvas_db::submissions_grading::set_progress_completion(&mut conn, progress, completion).await?;
            previous = completion as i64;
            changed = env.now();
        }
    }
    let yaml = encode(&Y::Hash(vec![(Y::Symbol("errors".into()), Y::Hash(errors))]));
    let mut conn = env.pool.acquire().await?;
    canvas_jobs::progress::set_results(&mut conn, progress, &yaml, env.now()).await?;
    Ok(())
}

async fn apply(
    service: &api::Call,
    account: i64,
    actor: i64,
    raw: &str,
    update: bool,
    event: Option<&R>,
) -> Result<bool, String> {
    let pool = service.ctx.app.db.default_pool();
    let id = api::find::user_id(pool, service.ctx.domain_root_account.id, Some(actor), raw)
        .await
        .map_err(|e| api::Fallback::from(e).0.to_string())?;
    let missing = || format!("Couldn't find User with API id '{raw}'");
    let id = id.ok_or_else(missing)?;
    if canvas_db::users::profile(pool, id)
        .await
        .map_err(|e| e.to_string())?
        .is_none()
    {
        return Err(missing());
    }
    if !canvas_db::accounts_ext_rows::user_associated_with_account(pool, account, id)
        .await
        .map_err(|e| e.to_string())?
    {
        // The Ruby body calls `continue`, which raises and is rescued per user.
        return Err("undefined local variable or method 'continue' for an instance of Account::BulkUpdate".into());
    }
    if !update {
        return canvas_web_accounts::routes::accounts::bulk_remove_user(&service.ctx, actor, id)
            .await
            .map_err(|err| err.0.to_owned());
    }
    if actor != id
        && let Some(R::Str(action)) = event
        && matches!(action.as_str(), "suspend" | "unsuspend")
    {
        canvas_web_users::routes::users::suspend_pseudonyms(service, actor, id, action, service.ctx.clock.now_naive())
            .await
            .map_err(|err| err.0.to_owned())?;
    }
    Ok(true)
}
