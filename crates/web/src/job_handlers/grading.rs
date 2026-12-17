//! Grading callbacks that need the application's module progression engine.
mod alert;
mod asset;
mod autograde;
mod outsvc;
pub(super) mod scheduled;
mod text;
use super::Call;
use canvas_db::{module_events as events, modules_rows as modules};
use canvas_jobs::ruby::RubyValue as R;
use canvas_jobs::worker::{Env, JobError};
use canvas_web_core::Clock;
use canvas_web_core::routes::modules::module_action::{self, ActionEnv};

pub(super) const TAGS: &[&str] = &[
    "ScheduledPost.process_scheduled_posts",
    "Assignment#post_scheduled_submissions",
    "Assignment#post_scheduled_comments",
    "Lti::AssetProcessorNotifier.notify_asset_processors",
    "AutoGradeOrchestrationService#run_auto_grader",
    "Assignment#call_outcome_alignment_service_clone",
    "OutcomesService::Service.toggle_feature_flag",
    "AssignmentUtil.process_due_date_reminder",
    "Submission#extract_text",
    "Assignment.remove_user_as_final_grader_immediately",
    "Assignment#do_auto_peer_review",
    "Assignment#hide_submissions",
    "Assignment#post_submissions",
    "Assignment#multiple_module_actions",
    "Assignment#recalculate_module_progressions",
    "Assignment#run_if_overrides_changed!",
    "Quizzes::Quiz#run_if_overrides_changed!",
    "Quizzes::Quiz#destroy_related_submissions",
    "Quizzes::Quiz#update_existing_submissions",
    "ContextModule#evaluate_all_progressions",
    "Course#generate_csv",
    "Gradebook::FinalGradeOverrides.process_bulk_update",
    "Submission#context_module_action",
];

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    if matches!(
        call.tag.as_str(),
        "ScheduledPost.process_scheduled_posts"
            | "Assignment#post_scheduled_submissions"
            | "Assignment#post_scheduled_comments"
    ) {
        return scheduled::perform(env, call).await;
    }
    if matches!(
        call.tag.as_str(),
        "AutoGradeOrchestrationService#run_auto_grader"
    ) {
        return autograde::perform(env, call).await;
    }
    if matches!(
        call.tag.as_str(),
        "Lti::AssetProcessorNotifier.notify_asset_processors"
    ) {
        return asset::perform(env, call).await;
    }
    if matches!(
        call.method.as_str(),
        "call_outcome_alignment_service_clone" | "toggle_feature_flag"
    ) {
        return outsvc::perform(env, call).await;
    }
    if call.tag == "AssignmentUtil.process_due_date_reminder" {
        return alert::perform(env, call).await;
    }
    if call.tag == "Submission#extract_text" {
        return text::perform(env, call).await;
    }
    if call.tag == "Gradebook::FinalGradeOverrides.process_bulk_update" {
        return canvas_web_grading::routes::gradebook::update_overrides(super::app(), env, call)
            .await;
    }
    let invalid = || JobError::new(format!("Invalid arguments for {}", call.tag));
    if call.tag == "Assignment.remove_user_as_final_grader_immediately" {
        let [R::Int(user), R::Int(course)] = call.args.as_slice() else {
            return Err(invalid());
        };
        let zone = canvas_web_core::routes::calendar::tz::CalTz::utc();
        for assignment in
            canvas_db::enrollments_store::final_grader_assignment_ids(env.pool, *course, *user)
                .await?
        {
            canvas_web_core::routes::enrollments::callbacks::clear_final_grader(
                env.pool,
                assignment,
                &zone,
                env.now(),
            )
            .await
            .map_err(|e| JobError::new(e.0))?;
        }
        return Ok(());
    }
    let R::ActiveRecord { class, id } = &call.receiver else {
        return Err(invalid());
    };
    if call.tag == "Course#generate_csv" {
        let [
            R::ActiveRecord {
                class: p,
                id: progress,
            },
            R::ActiveRecord { class: u, id: user },
            options,
            R::ActiveRecord {
                class: a,
                id: attachment,
            },
        ] = call.args.as_slice()
        else {
            return Err(invalid());
        };
        if p != "Progress" || u != "User" || a != "Attachment" {
            return Err(invalid());
        }
        return canvas_web_grading::routes::gradebook::generate_csv(
            super::app(),
            env,
            *id,
            *progress,
            *user,
            options,
            *attachment,
        )
        .await;
    }
    let pool = env.pool;
    let clock = Clock::Frozen(env.now().and_utc());
    let action_env = |root| ActionEnv {
        app: super::app(),
        clock: &clock,
        domain_root_account_id: root,
    };
    if matches!(
        call.method.as_str(),
        "hide_submissions" | "post_submissions"
    ) {
        return visibility(env, call, *id, &clock).await;
    }
    if call.method == "do_auto_peer_review" {
        let (course, root): (i64, i64) = sqlx::query_as(
            "SELECT context_id, root_account_id FROM public.assignments WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| JobError::not_found(class))?;
        return canvas_web_assignments::routes::assignments::auto_assign(
            super::app(),
            course,
            root,
            *id,
            env.now(),
        )
        .await
        .map_err(|e| JobError::new(e.0));
    }
    if matches!(
        call.method.as_str(),
        "destroy_related_submissions" | "update_existing_submissions"
    ) {
        let remove = call.method == "destroy_related_submissions";
        let (course, assignment): (i64,Option<i64>) = sqlx::query_as(
            "SELECT context_id, CASE WHEN $2 THEN COALESCE(last_assignment_id,assignment_id) ELSE assignment_id END
             FROM public.quizzes WHERE id = $1"
        ).bind(id).bind(remove).fetch_optional(pool).await?.ok_or_else(|| JobError::not_found(class))?;
        let Some(assignment) = assignment else {
            return Ok(());
        };
        let course = canvas_db::serializer_rows::courses(pool, &[course])
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| JobError::not_found("Course"))?;
        return canvas_web_quizzes::routes::quizzes::common::apply_quiz_links(
            action_env(course.root_account_id),
            None,
            &call.job_id.to_string(),
            &course,
            *id,
            assignment,
            remove,
            env.now(),
        )
        .await
        .map_err(|e| JobError::new(e.0));
    }
    if call.tag == "Assignment#run_if_overrides_changed!" {
        let students = match call.args.first() {
            None | Some(R::Nil) => None,
            Some(R::Array(ids)) => Some(
                ids.iter()
                    .map(|v| match v {
                        R::Int(id) => Ok(*id),
                        R::Str(s) => s.parse().map_err(|_| invalid()),
                        _ => Err(invalid()),
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            _ => return Err(invalid()),
        };
        let actor = match call.args.get(1) {
            Some(R::ActiveRecord { id, .. }) | Some(R::Int(id)) => Some(*id),
            None | Some(R::Nil) => None,
            _ => return Err(invalid()),
        };
        let asg = events::action_assignment(pool, *id)
            .await?
            .ok_or_else(|| JobError::not_found(class))?;
        let course = modules::find_course(pool, asg.context_id)
            .await?
            .ok_or_else(|| JobError::not_found("Course"))?;
        let tags = events::all_context_module_tags(pool, &asg, true).await?;
        let ids = tags.into_iter().filter_map(|(_, id)| id).collect();
        relock(
            env,
            action_env(course.root_account_id),
            &course,
            ids,
            students.as_deref(),
        )
        .await?;
        return env.recompute_after_override(*id, actor).await;
    }
    let (assignment, users, action, score) = match (class.as_str(), call.args.as_slice()) {
        ("Quizzes::Quiz", []) => return relock_quiz(env, *id, &clock).await,
        ("Assignment", [R::Array(submissions)]) => {
            let ids = submissions
                .iter()
                .map(|v| match v {
                    R::Int(id) => Ok(*id),
                    _ => Err(invalid()),
                })
                .collect::<Result<Vec<_>, _>>()?;
            let root: i64 =
                sqlx::query_scalar("SELECT root_account_id FROM public.assignments WHERE id = $1")
                    .bind(id)
                    .fetch_optional(pool)
                    .await?
                    .ok_or_else(|| JobError::not_found(class))?;
            return module_action::recalculate_module_progressions(action_env(root), *id, &ids)
                .await
                .map_err(|err| JobError::new(err.0));
        }
        ("ContextModule", []) => {
            let module = modules::context_modules_by_ids(pool, &[*id])
                .await?
                .into_iter()
                .next()
                .ok_or_else(|| JobError::not_found(class))?;
            let course = modules::find_course(pool, module.context_id)
                .await?
                .ok_or_else(|| JobError::not_found("Course"))?;
            return module_action::evaluate_all_progressions(
                action_env(course.root_account_id),
                &course,
                &module,
            )
            .await
            .map_err(|err| JobError::new(err.0));
        }
        ("Submission", []) => {
            // Submission#submitted_at uses updated_at when a submission type is set.
            let (assignment, user, score, submitted): (i64, i64, Option<f64>, bool) = sqlx::query_as(
                "SELECT assignment_id, user_id, score::float8,
                        submission_type IS NOT NULL AND COALESCE(submitted_at, updated_at) IS NOT NULL
                 FROM public.submissions WHERE id = $1",
            )
            .bind(id)
            .fetch_optional(pool)
            .await?
            .ok_or_else(|| JobError::not_found(class))?;
            let action = if score.is_some() {
                "scored"
            } else if submitted {
                "submitted"
            } else {
                return Ok(());
            };
            if !sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT FROM public.users WHERE id = $1)",
            )
            .bind(user)
            .fetch_one(pool)
            .await?
            {
                return Ok(());
            }
            (assignment, vec![user], action, score)
        }
        ("Assignment", [R::Array(ids), R::Symbol(action), points @ ..]) => {
            let score = match points {
                [] | [R::Nil] => None,
                [R::Float(score)] => Some(*score),
                [R::Int(score)] => Some(*score as f64),
                [R::BigDecimal(score)] => {
                    Some(canvas_core::yaml::parse_bigdecimal(score).map_err(|_| invalid())?)
                }
                _ => return Err(invalid()),
            };
            let mut users = Vec::new();
            for value in ids {
                let R::Int(user) = value else {
                    return Err(invalid());
                };
                if !users.contains(user) {
                    users.push(*user);
                }
            }
            (*id, users, action.as_str(), score)
        }
        _ => return Err(invalid()),
    };
    let Some(asg) = events::action_assignment(pool, assignment).await? else {
        return if class == "Assignment" {
            Err(JobError::not_found(class))
        } else {
            Ok(())
        };
    };
    let Some(course) = modules::find_course(pool, asg.context_id).await? else {
        return Ok(());
    };
    for user in users {
        if class == "Assignment" && !events::is_current_student(pool, asg.context_id, user).await? {
            continue;
        }
        module_action::assignment_module_action(
            action_env(course.root_account_id),
            &asg,
            user,
            action,
            score,
        )
        .await
        .map_err(|err| JobError::new(err.0))?;
    }
    Ok(())
}

pub(super) async fn on_permanent_failure(
    _: &Env<'_>,
    _: &Call,
    _: &JobError,
) -> Result<(), sqlx::Error> {
    Ok(())
}

// A quiz and its assignment may belong to different modules. Rails walks
// each set of prerequisites independently, guarding against cycles.
async fn relock_quiz(env: &Env<'_>, quiz_id: i64, clock: &Clock) -> Result<(), JobError> {
    let (course_id, assignment): (i64, Option<i64>) =
        sqlx::query_as("SELECT context_id, assignment_id FROM public.quizzes WHERE id = $1")
            .bind(quiz_id)
            .fetch_optional(env.pool)
            .await?
            .ok_or_else(|| JobError::not_found("Quizzes::Quiz"))?;
    let course = modules::find_course(env.pool, course_id)
        .await?
        .ok_or_else(|| JobError::not_found("Course"))?;
    let ctx = ActionEnv {
        app: super::app(),
        clock,
        domain_root_account_id: course.root_account_id,
    };

    for (kind, id) in [("Quizzes::Quiz", Some(quiz_id)), ("Assignment", assignment)] {
        let Some(id) = id else { continue };
        let stack = sqlx::query_scalar::<_, i64>(
            "SELECT id FROM public.context_modules WHERE id IN (
                 SELECT context_module_id FROM public.content_tags
                 WHERE content_type = $1 AND content_id = $2 AND workflow_state <> 'deleted'
             )",
        )
        .bind(kind)
        .bind(id)
        .fetch_all(env.pool)
        .await?;
        relock(env, ctx, &course, stack, None).await?;
    }
    Ok(())
}

async fn relock(
    env: &Env<'_>,
    ctx: ActionEnv<'_>,
    course: &modules::CourseRow,
    mut stack: Vec<i64>,
    students: Option<&[i64]>,
) -> Result<(), JobError> {
    let all = modules::course_modules(env.pool, course.id, true).await?;
    stack.reverse();
    let mut seen = std::collections::HashSet::new();
    while let Some(mid) = stack.pop() {
        if !seen.insert(mid) {
            continue;
        }
        if canvas_db::assignments_submittable::lock_module_progressions(env.pool, mid, students)
            .await?
            > 0
        {
            if let Some(cm) = modules::context_modules_by_ids(env.pool, &[mid])
                .await?
                .first()
            {
                module_action::evaluate_after_change(ctx, course, cm)
                    .await
                    .map_err(|e| JobError::new(e.0))?;
            }
        }
        for cm in all.iter().rev() {
            let prereqs = modules::parse_prerequisites(cm.prerequisites.as_deref())
                .map_err(|e| JobError::new(format!("{e:?}")))?;
            if prereqs
                .iter()
                .any(|p| p.kind == "context_module" && p.id == mid)
            {
                stack.push(cm.id);
            }
        }
    }
    Ok(())
}

async fn visibility(
    env: &Env<'_>,
    call: &Call,
    assignment: i64,
    clock: &Clock,
) -> Result<(), JobError> {
    use canvas_db::submissions_grading as grades;
    use canvas_jobs::{progress, ruby};
    let pool = env.pool;
    let now = env.now();
    let invalid = || JobError::new("Invalid submission IDs");
    let selected = match call.keyword("submission_ids") {
        None | Some(R::Nil) => None,
        Some(R::Array(values)) => Some(
            values
                .iter()
                .map(|v| match v {
                    R::Int(id) => Ok(*id),
                    R::Str(s) => s.parse().map_err(|_| invalid()),
                    _ => Err(invalid()),
                })
                .collect::<Result<Vec<i64>, _>>()?,
        ),
        _ => return Err(invalid()),
    };
    let (course, root): (i64, i64) =
        sqlx::query_as("SELECT context_id, root_account_id FROM public.assignments WHERE id = $1")
            .bind(assignment)
            .fetch_optional(pool)
            .await?
            .ok_or_else(|| JobError::not_found("Assignment"))?;
    let rows: Vec<(i64,i64)> = sqlx::query_as(
        "SELECT id, user_id FROM public.submissions
         WHERE assignment_id = $1 AND workflow_state <> 'deleted' AND ($2::bigint[] IS NULL OR id = ANY($2))"
    ).bind(assignment).bind(selected).fetch_all(pool).await?;
    if rows.is_empty() {
        return Ok(());
    }
    let (ids, users): (Vec<_>, Vec<_>) = rows.into_iter().unzip();
    let skip_time = matches!(call.keyword("skip_updating_timestamp"), Some(R::Bool(true)));
    let skip_refresh = !matches!(
        call.keyword("skip_content_participation_refresh"),
        Some(R::Bool(false))
    );
    let posting = matches!(
        call.method.as_str(),
        "post_submissions" | "post_scheduled_submissions"
    );
    if posting {
        let skip_muted = matches!(call.keyword("skip_muted_changed"), Some(R::Bool(true)));
        let notifications = grades::plan_posted_notifications(pool, assignment, course, now)
            .await
            .map_err(|e| JobError::new(format!("{e:?}")))?;
        let ctx = ActionEnv {
            app: super::app(),
            clock,
            domain_root_account_id: root,
        };
        module_action::with_module_actions_env(
            ctx,
            grades::post_submissions(
                pool,
                assignment,
                course,
                Some(&ids),
                skip_time,
                skip_muted,
                skip_refresh,
                notifications,
                now,
            ),
        )
        .await
        .map_err(|e| JobError::new(e.0))?
        .map_err(|e| JobError::new(format!("{e:?}")))?;
    } else {
        grades::hide_submissions(
            pool,
            assignment,
            course,
            &ids,
            &users,
            skip_time,
            skip_refresh,
            now,
        )
        .await?;
    }
    if let Some(R::ActiveRecord { id, .. }) = call.keyword("progress") {
        let posted = if posting && !skip_time {
            ruby::naive_utc_to_time_with_zone(now)
        } else {
            R::Nil
        };
        let results = R::Hash(vec![
            (R::Symbol("assignment_id".into()), R::Int(assignment)),
            (R::Symbol("posted_at".into()), posted),
            (
                R::Symbol("user_ids".into()),
                R::Array(users.into_iter().map(R::Int).collect()),
            ),
        ]);
        let mut conn = pool.acquire().await?;
        progress::set_results(
            &mut conn,
            *id,
            &canvas_core::yaml::encode_ruby(&results),
            now,
        )
        .await?;
    }
    Ok(())
}
