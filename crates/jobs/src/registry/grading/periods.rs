//! Grading period and enrollment score recomputations.
use super::{Call, Env, JobError, R, numeric_id};
use crate::ruby::{self, PerformableMethod, RubyJob, RubyOptions};
use canvas_db::feature_flags::ContextRef;
use canvas_db::{assignment_slm, grade_calculator, gradebook_rows, grading_config_rows as rows};

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    match (&call.receiver, call.method.as_str(), call.args.as_slice()) {
        (R::Class(class), "recompute_final_score", [user, course]) if class == "Enrollment" => {
            let users = match user {
                R::Nil => vec![],
                R::Array(items) => items.iter().map(numeric_id).collect::<Result<_, _>>()?,
                id => vec![numeric_id(id)?],
            };
            let course = numeric_id(course)?;
            let period = call
                .keyword("grading_period_id")
                .filter(|v| **v != R::Nil)
                .map(numeric_id)
                .transpose()?;
            let all = !matches!(
                call.keyword("update_all_grading_period_scores"),
                Some(R::Bool(false))
            );
            recompute(env, course, &users, period, all).await
        }
        (
            R::ActiveRecord { class, id },
            "recompute_scores_for_batch",
            [R::Int(min), R::Int(max), R::Bool(all)],
        ) if class == "EnrollmentTerm" => {
            if !sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT FROM public.enrollment_terms WHERE id = $1)",
            )
            .bind(id)
            .fetch_one(env.pool)
            .await?
            {
                return Err(JobError::not_found(class));
            }
            for course in rows::term_active_course_ids(env.pool, *id).await? {
                if (*min..=*max).contains(&course) {
                    recompute_course(env, course, *all, None).await?;
                }
            }
            Ok(())
        }
        (R::ActiveRecord { class, id }, method, []) if class == "GradingPeriodGroup" => {
            let cleanup = method == "cleanup_associations_and_recompute_scores";
            let group = rows::group(env.pool, *id)
                .await?
                .ok_or_else(|| JobError::not_found(class))?;
            if cleanup {
                // The scores query reuses grading_periods.active *after*
                // the periods are deleted, so those scores no longer match.
                sqlx::query(
                    "UPDATE public.grading_periods SET workflow_state = 'deleted', updated_at = $2
                            WHERE grading_period_group_id = $1 AND workflow_state = 'active'",
                )
                .bind(id)
                .bind(env.now())
                .execute(env.pool)
                .await?;
            }
            let shard = canvas_db::default_shard_id(env.pool).await?;
            let global = |id: i64| shard * canvas_core::id::IDS_PER_SHARD + id;
            let shard_id = ruby::shard_id_from_default(shard);
            if let Some(course) = group.course_id {
                if cleanup || env.local {
                    let actor = match call.keyword("updating_user") {
                        Some(R::ActiveRecord { id, .. }) => Some(*id),
                        _ => None,
                    };
                    return recompute_course(env, course, cleanup, actor).await;
                }
                let job = ruby::course_recompute_student_scores(
                    course,
                    global(course),
                    None,
                    None,
                    false,
                    shard_id,
                );
                return enqueue(env, job).await;
            }
            let terms = if cleanup {
                sqlx::query_scalar::<_, i64>(
                    "UPDATE public.enrollment_terms SET grading_period_group_id = NULL,
                            updated_at = $2 WHERE grading_period_group_id = $1 RETURNING id",
                )
                .bind(id)
                .bind(env.now())
                .fetch_all(env.pool)
                .await?
            } else {
                rows::group_active_term_ids(env.pool, *id).await?
            };
            let mut terms = terms;
            terms.sort_unstable();
            let strand = format!("GradingPeriodGroup:{}", global(*id));
            for term in terms {
                if env.local {
                    for course in rows::term_active_course_ids(env.pool, term).await? {
                        recompute_course(env, course, cleanup, None).await?;
                    }
                } else {
                    for (min, max) in rows::active_course_id_ranges(env.pool, term, 1000).await? {
                        enqueue(
                            env,
                            ruby::enrollment_term_recompute_scores_for_batch(
                                term, min, max, cleanup, &strand, shard_id,
                            ),
                        )
                        .await?;
                    }
                }
            }
            Ok(())
        }
        _ => Err(JobError::new(format!("Invalid arguments for {}", call.tag))),
    }
}

pub(super) async fn enqueue(
    env: &Env<'_>,
    (job, opts): (RubyJob, RubyOptions),
) -> Result<(), JobError> {
    let mut conn = env.pool.acquire().await?;
    ruby::enqueue(&mut conn, &job, &opts, env.now())
        .await
        .map_err(|e| JobError::new(format!("{e:?}")))?;
    Ok(())
}

pub(in crate::registry) async fn flag(env: &Env<'_>, account: i64, name: &str) -> Result<bool, JobError> {
    let site_admin_id = canvas_db::accounts::special(env.pool, "site_admin")
        .await?
        .map(|a| a.id);
    let flags = canvas_flags::Env {
        pool: env.pool,
        registry: env.flags,
        site_admin_id,
        domain_root_account_id: None,
        local: env.local,
    };
    let target = canvas_flags::Target::existing(&flags, ContextRef::Account(account)).await?;
    Ok(flags.feature_enabled(&target, name).await?)
}

pub(super) async fn recompute(
    env: &Env<'_>,
    course: i64,
    users: &[i64],
    period: Option<i64>,
    all: bool,
) -> Result<(), JobError> {
    if users.is_empty() {
        return Ok(());
    }
    let Some(root) = rows::course_root_account_id(env.pool, course).await? else {
        return Ok(());
    };
    let opts = grade_calculator::RecomputeOptions {
        grading_period_id: period,
        update_all_grading_period_scores: all,
        ignore_unposted_anonymous: flag(env, root, "grade_calc_ignore_unposted_anonymous").await?,
        score_statistics: env.local,
        ..Default::default()
    };
    grade_calculator::recompute_final_score(env.pool, users, course, env.now(), opts).await?;
    if !env.local {
        let shard = canvas_db::default_shard_id(env.pool).await?;
        let global = |id: i64| shard * canvas_core::id::IDS_PER_SHARD + id;
        let job = RubyJob::PerformableMethod(
            PerformableMethod::on_class("ScoreStatisticsGenerator", "update_score_statistics")
                .arg(R::Int(course)),
        );
        let delay: i64 = sqlx::query_scalar("SELECT floor(random() * 121)::bigint + 10")
            .fetch_one(env.pool)
            .await?;
        let opts = RubyOptions {
            singleton: Some(format!("ScoreStatisticsGenerator:{}", global(course))),
            strand: crate::queue::Strand::N(
                "ScoreStatisticsGenerator".into(),
                Some(global(root).to_string()),
            ),
            shard_id: ruby::shard_id_from_default(shard),
            run_at: Some(env.now() + chrono::TimeDelta::seconds(delay)),
            on_conflict: Some(crate::queue::OnConflict::Patient),
            ..Default::default()
        };
        enqueue(env, (job, opts)).await?;
    }
    Ok(())
}

async fn recompute_course(
    env: &Env<'_>,
    course: i64,
    all: bool,
    actor: Option<i64>,
) -> Result<(), JobError> {
    let students = gradebook_rows::admin_visible_student_ids(env.pool, course).await?;
    recompute(env, course, &students, None, all).await?;
    if !all {
        return Ok(());
    }
    let (ids, _) = rows::course_active_assignments(env.pool, course).await?;
    if ids.is_empty() {
        return Ok(());
    }
    let root = rows::course_root_account_id(env.pool, course)
        .await?
        .ok_or_else(|| JobError::not_found("Course"))?;
    let checkpoints =
        match assignment_slm::checkpointed_parent_account(env.pool, course, &ids).await? {
            Some(account) => flag(env, account, "discussion_checkpoints").await?,
            None => false,
        };
    let deprioritize = match canvas_db::accounts::special(env.pool, "site_admin").await? {
        Some(site) => {
            flag(
                env,
                site.id,
                "deprioritize_section_overrides_for_nonactive_enrollments",
            )
            .await?
        }
        None => false,
    };
    let run = assignment_slm::SlmRun {
        course_id: course,
        root_account_id: root,
        assignment_ids: &ids,
        update_grades: false,
        deprioritize_nonactive: deprioritize,
        checkpoints,
        executing_user: actor,
        late_policy: true,
    };
    assignment_slm::recompute(env.pool, &run, env.now())
        .await
        .map_err(|e| JobError::new(format!("{e:?}")))
}
