//! Course.do_batch_update and ProgressRunner's grouped error messages.
use super::{Call, Env, JobError, R, db};
use canvas_jobs::progress::{self, Event};
use canvas_policy::{
    enrollment_facts::GroupScope,
    ids::{AccountId, CourseId, UserId},
};
use canvas_web_core::ctx::{Clock, Ctx};
use canvas_web_core::routes::courses::Perm;

pub(super) async fn perform(env: &Env<'_>, job: &Call) -> Result<(), JobError> {
    let [
        R::ActiveRecord { class: p, id: pid },
        R::ActiveRecord { class: u, id: user },
        R::Array(ids),
        params,
        rest @ ..,
    ] = job.args.as_slice()
    else {
        return Err(JobError::new(
            "Expected progress, user, course IDs and event",
        ));
    };
    if p != "Progress" || u != "User" {
        return Err(JobError::new("Invalid course batch records"));
    }
    let event = match params {
        R::HashWithIndifferentAccess(fields) | R::Hash(fields) => fields
            .iter()
            .find_map(|(key, value)| match (key, value) {
                (R::Str(k) | R::Symbol(k), R::Str(name)) if k == "event" => Some(name.as_str()),
                _ => None,
            })
            .unwrap_or(""),
        _ => return Err(JobError::new("Expected course parameters")),
    };
    let source = match rest {
        [] => "manual",
        [R::Symbol(name) | R::Str(name)] => name,
        _ => return Err(JobError::new("Expected course update source")),
    };
    let pool = env.pool;
    let account: i64 = sqlx::query_scalar(
        "SELECT context_id FROM progresses WHERE id=$1 AND context_type='Account'",
    )
    .bind(pid)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| JobError::not_found("Progress"))?;
    if !sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT FROM users WHERE id=$1)")
        .bind(user)
        .fetch_one(pool)
        .await?
    {
        return Err(JobError::not_found("User"));
    }
    if let Err(err) = run_batch(env, account, *pid, *user, ids, event, source).await {
        let mut tx = pool.begin().await?;
        progress::set_message(&mut tx, *pid, &err.message, env.now()).await?;
        progress::fire(&mut tx, *pid, Event::Fail, env.now()).await?;
        tx.commit().await?;
    }
    Ok(())
}

async fn run_batch(
    env: &Env<'_>,
    account: i64,
    pid: i64,
    user: i64,
    ids: &[R],
    event: &str,
    source: &str,
) -> Result<(), JobError> {
    let pool = env.pool;
    let mut conn = pool.acquire().await?;
    progress::fire(&mut conn, pid, Event::Start, env.now()).await?;
    drop(conn);
    let mut done = 0usize;
    let mut processed = 0usize;
    let mut errors: Vec<(String, Vec<String>)> = Vec::new();
    for batch in ids.chunks((ids.len() / 20).max(4)) {
        for raw in batch {
            let id = match raw {
                R::Int(id) => id.to_string(),
                R::UInt(id) => id.to_string(),
                R::Str(id) => id.clone(),
                _ => String::new(),
            };
            let result = match id.parse() {
                Ok(cid) => update_one(env, account, user, cid, event, source).await,
                Err(_) => Err(JobError::new("The course was not found")),
            };
            match result {
                Ok(()) => done += 1,
                Err(err) => {
                    if let Some((_, group)) = errors.iter_mut().find(|(k, _)| *k == err.message) {
                        group.push(id);
                    } else {
                        errors.push((err.message, vec![id]))
                    }
                }
            }
        }
        processed += batch.len();
        let mut conn = pool.acquire().await?;
        db::set_progress_completion(&mut conn, pid, 100.0 * processed as f64 / ids.len() as f64)
            .await?;
    }
    let mut message = if done == 1 {
        "1 course processed".to_owned()
    } else {
        format!("{done} courses processed")
    };
    for (msg, group) in errors {
        message.push_str(&format!("\n{msg}: {}", group.join(", ")))
    }
    let mut tx = pool.begin().await?;
    db::set_progress_completion(&mut tx, pid, 100.0).await?;
    progress::set_message(&mut tx, pid, &message, env.now()).await?;
    let finish = if done == 0 {
        Event::Fail
    } else {
        if let Some(msg) = canvas_jobs::worker::test_fail_progress_complete() {
            return Err(JobError::new(msg));
        }
        Event::Complete
    };
    progress::fire(&mut tx, pid, finish, env.now()).await?;
    tx.commit().await?;
    Ok(())
}

async fn update_one(
    env: &Env<'_>,
    account: i64,
    user: i64,
    id: i64,
    event: &str,
    source: &str,
) -> Result<(), JobError> {
    let pool = env.pool;
    let associated:bool=sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM courses c JOIN accounts a ON a.id = $1 WHERE c.id=$2 AND
            CASE WHEN a.root_account_id=0 THEN c.root_account_id=a.id ELSE EXISTS(
                SELECT FROM course_account_associations ca WHERE ca.course_id=c.id
                AND ca.account_id=a.id AND ca.course_section_id IS NULL) END)"
    ).bind(account).bind(id).fetch_one(pool).await?;
    let course = db::course_by_id(pool, id)
        .await?
        .filter(|c| associated && (c.workflow_state != "deleted" || event == "undelete"))
        .ok_or_else(|| JobError::new("The course was not found"))?;
    let root = canvas_db::accounts::find(pool, course.root_account_id)
        .await?
        .ok_or_else(|| JobError::not_found("Account"))?;
    let ctx = Ctx::for_service(
        super::super::app(),
        Clock::Frozen(env.now().and_utc()),
        root,
    );
    let scope = GroupScope {
        users: vec![UserId(user)],
        courses: vec![CourseId(id)],
        accounts: vec![
            AccountId(course.account_id),
            AccountId(course.root_account_id),
        ],
        ..Default::default()
    };
    let mut perm = Perm::load_for_context(&ctx, &scope)
        .await
        .map_err(|e| JobError::new(e.0))?;
    if !perm
        .ask(|p| {
            p.facts
                .courses
                .get(&CourseId(id))
                .is_some_and(|course| p.grants(course, Some(UserId(user)), "update"))
        })
        .await
        .map_err(|e| JobError::new(e.0))?
    {
        return Err(JobError::new("Access was denied"));
    }
    canvas_web_courses::routes::courses::batch_update_one(ctx, &course, user, source, event)
        .await
        .map_err(|e| JobError::new(e.0))
}
