//! Assignment saves enqueue independent callbacks for grade changes and
//! resaving submissions. Only the former creates explicit versions.
use super::{Call, Env, JobError, R, periods};
use crate::ruby;
use canvas_db::{assignments_store as store, gradebook_rows, submissions_grading as grades};

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let invalid = || JobError::new("Invalid assignment update arguments");
    let R::ActiveRecord { class, id } = &call.receiver else {
        return Err(invalid());
    };
    let a = grades::load_grading_assignment(env.pool, *id)
        .await?
        .ok_or_else(|| JobError::not_found(class))?;
    let course = a.context_id;
    let manual = store::assignment_post_manually(env.pool, course, *id).await?;
    let checkpoints = periods::flag(env, a.root_account_id, "discussion_checkpoints").await?;
    let request = call.job_id.to_string();
    let error = |e| JobError::new(format!("{e:?}"));
    if call.method == "update_submissions" {
        for submission in store::assignment_submission_ids(env.pool, *id).await? {
            grades::resave_submission_in_job(
                env.pool,
                submission,
                manual,
                checkpoints,
                &request,
                env.now(),
            )
            .await
            .map_err(error)?;
        }
        return Ok(());
    }
    let user = match call.args.as_slice() {
        [R::ActiveRecord { class, id }] if class == "User" => Some(*id),
        [R::Nil] => None,
        _ => return Err(invalid()),
    };
    let prev:Option<String> = sqlx::query_scalar("SELECT yaml FROM public.versions WHERE versionable_type = 'Assignment' AND versionable_id = $1 ORDER BY number DESC OFFSET 1 LIMIT 1")
        .bind(id).fetch_optional(env.pool).await?;
    let points = match prev {
        Some(data) => canvas_core::yaml::decode(&data)
            .map_err(|e| JobError::new(e.to_string()))?
            .get("points_possible")
            .and_then(|v| v.as_f64()),
        None => a.points_possible,
    };
    for submission in store::assignment_graded_submission_ids(env.pool, *id).await? {
        grades::regrade_for_assignment_job(
            env.pool,
            submission,
            user,
            points,
            manual,
            checkpoints,
            &request,
            env.now(),
        )
        .await
        .map_err(error)?;
    }
    if env.local {
        let users = gradebook_rows::admin_visible_student_ids(env.pool, course).await?;
        periods::recompute(env, course, &users, None, true).await
    } else {
        let shard = canvas_db::default_shard_id(env.pool).await?;
        let global = shard * canvas_core::id::IDS_PER_SHARD + course;
        periods::enqueue(
            env,
            ruby::course_recompute_student_scores(course, global, None, None, true, call.shard_id),
        )
        .await
    }
}
