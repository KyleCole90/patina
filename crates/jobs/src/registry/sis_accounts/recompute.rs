//! UserMerge and SplitUsers both schedule this enrollment callback.
use super::{Env, JobError, RubyValue};
use crate::ruby::{self, RubyJob, Target};

pub(super) async fn grades(env: &Env<'_>, user: i64) -> Result<(), JobError> {
    let courses: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT id, root_account_id FROM courses WHERE id IN
         (SELECT course_id FROM enrollments WHERE user_id = $1 AND type = 'StudentEnrollment')",
    )
    .bind(user)
    .fetch_all(env.pool)
    .await?;
    for (course, root) in courses {
        let ids = canvas_db::courses_rows::course_active_assignment_ids(env.pool, course).await?;
        if ids.is_empty() {
            continue;
        }
        if env.local {
            canvas_db::modules_rows::recompute_slm_for_users_with_grades(
                env.pool,
                course,
                root,
                &ids,
                &[user],
                env.now(),
            )
            .await?;
            continue;
        }

        // SubmissionLifecycleManager.recompute_users_for_course delays in
        // production and scopes the singleton to the sorted list of users.
        let auditable = sqlx::query_scalar(
            "SELECT id FROM assignments WHERE id = ANY($1) AND (anonymous_grading OR moderated_grading)",
        )
        .bind(&ids)
        .fetch_all(env.pool)
        .await?;
        let digest: String = sqlx::query_scalar("SELECT encode(sha256(convert_to($1, 'UTF8')), 'hex')")
            .bind(user.to_string())
            .fetch_one(env.pool)
            .await?;
        let shard = canvas_db::default_shard_id(env.pool).await?;
        let global = shard * canvas_core::id::IDS_PER_SHARD + course;
        let (mut job, mut opts) = ruby::submission_lifecycle_manager_recompute_course(
            course,
            global,
            ids,
            auditable,
            true,
            None,
            "/usr/src/app/app/models/enrollment.rb:1145:in 'block in Enrollment.recompute_due_dates_and_scores'",
            false,
            ruby::shard_id_from_default(shard),
        );
        let RubyJob::PerformableMethod(method) = &mut job else {
            unreachable!()
        };
        let Target::Object { ivars, .. } = &mut method.object else {
            unreachable!()
        };
        let (_, users) = ivars
            .iter_mut()
            .find(|(k, _)| matches!(k, RubyValue::Str(key) if key == "user_ids"))
            .expect("SubmissionLifecycleManager user_ids");
        *users = RubyValue::Array(vec![RubyValue::Int(user)]);
        opts.singleton = Some(format!(
            "cached_due_date:calculator:Course:{global}:Users:{digest}:UpdateGrades:1"
        ));
        let mut conn = env.pool.acquire().await?;
        ruby::enqueue(&mut conn, &job, &opts, env.now())
            .await
            .map_err(|e| JobError::new(format!("{e:?}")))?;
    }
    Ok(())
}
