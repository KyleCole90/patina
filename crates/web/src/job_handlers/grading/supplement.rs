//! Cross-domain callbacks found by scanning the remaining enqueue sites.
use super::{Call, Clock, Env, JobError, R, modules};
use canvas_db::{access_tokens, accounts};
use canvas_web_core::{Ctx, api};

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let R::ActiveRecord { class, id } = &call.receiver else {
        return Err(JobError::new("Expected callback receiver"));
    };
    let pool = env.pool;
    let now = env.now();
    match call.tag.as_str() {
        "AccessToken#used!" => {
            let prior: Option<chrono::NaiveDateTime> =
                sqlx::query_scalar("SELECT last_used_at FROM access_tokens WHERE id=$1")
                    .bind(id)
                    .fetch_optional(pool)
                    .await?
                    .ok_or_else(|| JobError::not_found(class))?;
            let at = call
                .keyword("at")
                .and_then(super::lti_download::submitted_at)
                .unwrap_or(now);
            access_tokens::touch_at(pool, *id, prior, now, at).await?;
        }
        "EnrollmentTerm#touch_all_courses" => {
            sqlx::query("UPDATE courses SET updated_at=$2 WHERE enrollment_term_id=$1")
                .bind(id)
                .bind(now)
                .execute(pool)
                .await?;
        }
        "ContextModule#update_downstreams" => {
            let cm = modules::context_modules_by_ids(pool, &[*id])
                .await?
                .into_iter()
                .next()
                .ok_or_else(|| JobError::not_found(class))?;
            let mut tx = pool.begin().await?;
            canvas_web_modules::routes::modules::update_downstreams(&mut tx, &cm, now)
                .await.map_err(|e| JobError::new(e.0))?;
            tx.commit().await?;
        }
        "Course#batch_update_context_modules" => {
            let progress = match call.args.first() {
                Some(R::ActiveRecord { class, id }) if class == "Progress" => Some(*id),
                None | Some(R::Nil) => None,
                _ => return Err(JobError::new("Expected module progress")),
            };
            let Some(R::Str(event) | R::Symbol(event)) = call.keyword("event") else {
                return Err(JobError::new("Expected module event"));
            };
            let Some(R::Array(ids)) = call.keyword("module_ids") else {
                return Err(JobError::new("Expected module ids"));
            };
            let ids: Vec<i64> = ids
                .iter()
                .filter_map(|v| match v {
                    R::Int(n) => Some(*n),
                    R::Str(s) => s.parse().ok(),
                    _ => None,
                })
                .collect();
            let skip = call.keyword("skip_content_tags") == Some(&R::Bool(true));
            let course = modules::find_course(pool, *id)
                .await?
                .ok_or_else(|| JobError::not_found("Course"))?;
            let root = accounts::find(pool, course.root_account_id)
                .await?
                .ok_or_else(|| JobError::not_found("Account"))?;
            let service = api::Call {
                ctx: Ctx::for_service(super::super::app(), Clock::Frozen(now.and_utc()), root),
                params: Default::default(),
                enc: Default::default(),
                origin: "http://localhost".into(),
            };
            let actor: Option<i64> =
                sqlx::query_scalar("SELECT user_id FROM progresses WHERE id=$1")
                    .bind(progress)
                    .fetch_optional(pool)
                    .await?
                    .flatten();
            let modules: Vec<_> = modules::context_modules_by_ids(pool, &ids)
                .await?
                .into_iter()
                .filter(|m| m.context_id == course.id && m.context_type == "Course" && !m.deleted())
                .collect();
            for (i, m) in modules.iter().enumerate() {
                if let Some(pid) = progress {
                    let updated=sqlx::query("UPDATE progresses SET completion=$2,updated_at=$3 WHERE id=$1 AND workflow_state<>'failed'").bind(pid).bind(100.*i as f64/modules.len() as f64).bind(now).execute(pool).await?;
                    if updated.rows_affected() == 0 {
                        break;
                    }
                }
                canvas_web_modules::routes::modules::batch_update_one(
                    &service, &course, m, actor, event, skip,
                )
                .await
                .map_err(|e| JobError::new(e.0))?;
            }
        }
        _ => return Err(JobError::new("Invalid callback")),
    }
    Ok(())
}
