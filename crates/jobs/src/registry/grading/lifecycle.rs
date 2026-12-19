//! Delayed SubmissionLifecycleManager and LatePolicyApplicator instances.
use super::{Call, Env, JobError, R, field, numeric_id, periods};
use crate::ruby::{self, PerformableMethod, RubyJob, RubyOptions};
use canvas_db::{assignment_slm, grading_config_rows as rows, submissions_grading};

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    run(env, &call.receiver, &call.method, &call.args).await
}

async fn run(env: &Env<'_>, receiver: &R, method: &str, args: &[R]) -> Result<(), JobError> {
    let R::ActiveRecord { class, id } = field(receiver, "course")? else {
        return Err(JobError::new("Missing course"));
    };
    if class != "Course" || !args.is_empty() {
        return Err(JobError::new("Invalid lifecycle arguments"));
    }
    let course = *id;
    let root = rows::course_root_account_id(env.pool, course)
        .await?
        .ok_or_else(|| JobError::not_found(class))?;
    if method == "process" {
        let R::Array(assignments) = field(receiver, "assignments")? else {
            return Err(JobError::new("Invalid late policy assignments"));
        };
        let mut ids = Vec::with_capacity(assignments.len());
        for assignment in assignments {
            let R::ActiveRecord { class, id } = assignment else {
                return Err(JobError::new("Invalid assignment"));
            };
            if !matches!(class.as_str(), "Assignment" | "SubAssignment") {
                return Err(JobError::new("Expected assignment"));
            }
            ids.push(*id);
        }
        if ids.is_empty() {
            return Ok(());
        }
        return submissions_grading::process_late_policy(env.pool, course, &ids, env.now())
            .await
            .map_err(|e| JobError::new(format!("{e:?}")));
    }
    let ids = |key| -> Result<Vec<i64>, JobError> {
        let R::Array(values) = field(receiver, key)? else {
            return Err(JobError::new(format!("Invalid {key}")));
        };
        values.iter().map(numeric_id).collect()
    };
    let assignments = ids("assignment_ids")?;
    let students = ids("user_ids")?;
    let enabled = |key| matches!(field(receiver, key), Ok(R::Bool(true)));
    let actor = field(receiver, "executing_user_id")
        .ok()
        .filter(|v| **v != R::Nil)
        .map(numeric_id)
        .transpose()?;
    let checkpoints = if enabled("create_sub_assignment_submissions") {
        match assignment_slm::checkpointed_parent_account(env.pool, course, &assignments).await? {
            Some(account) => periods::flag(env, account, "discussion_checkpoints").await?,
            None => false,
        }
    } else {
        false
    };
    let deprioritize = match canvas_db::accounts::special(env.pool, "site_admin").await? {
        Some(site) => {
            periods::flag(
                env,
                site.id,
                "deprioritize_section_overrides_for_nonactive_enrollments",
            )
            .await?
        }
        None => false,
    };
    let apply_late = !enabled("skip_late_policy_applicator");
    let run = assignment_slm::SlmRun {
        course_id: course,
        root_account_id: root,
        assignment_ids: &assignments,
        update_grades: enabled("update_grades"),
        deprioritize_nonactive: deprioritize,
        checkpoints,
        executing_user: actor,
        late_policy: env.local && apply_late,
    };
    assignment_slm::recompute_for_students(env.pool, &run, &students, env.now())
        .await
        .map_err(|e| match e {
            assignment_slm::SlmError::Db(e) if canvas_db::retriable::message(&e).is_some() => e.into(),
            e => JobError::new(format!("{e:?}")),
        })?;
    if !apply_late {
        return Ok(());
    }
    let single = assignments.len() == 1;
    if !single && !enabled("run_late_policy_applicator_for_course") {
        return Ok(());
    }
    if env.local {
        if !single {
            submissions_grading::late_policy_applicator_for_course(
                env.pool,
                course,
                &assignments,
                env.now(),
            )
            .await
            .map_err(|e| JobError::new(format!("{e:?}")))?;
        }
        return Ok(());
    }
    queue_late_policy(env, course, root, &assignments).await
}

async fn queue_late_policy(
    env: &Env<'_>,
    course: i64,
    root: i64,
    ids: &[i64],
) -> Result<(), JobError> {
    let single = ids.len() == 1;
    let eligible: Vec<(i64, Option<String>)> = sqlx::query_as(
        "SELECT a.id, a.type FROM assignments a JOIN courses c ON c.id = a.context_id
         WHERE a.context_type = 'Course' AND a.context_id = $1 AND a.id = ANY($2)
           AND a.workflow_state = 'published' AND NOT COALESCE(a.has_sub_assignments, FALSE)
           AND CASE WHEN $3 THEN a.points_possible > 0 ELSE c.workflow_state IN ('available','completed') END",
    )
    .bind(course)
    .bind(ids)
    .bind(single)
    .fetch_all(env.pool)
    .await?;
    if eligible.is_empty() {
        return Ok(());
    }
    let shard = env.current_shard_id().await?;
    let global = |id: i64| canvas_db::shards::global_id(shard, id);
    let singleton = if single {
        format!(
            "late_policy_applicator:calculator:Assignment:{}",
            global(ids[0])
        )
    } else {
        let hash:String = sqlx::query_scalar("SELECT encode(sha256(convert_to(string_agg(id::text, ',' ORDER BY id),'UTF8')),'hex') FROM unnest($1::bigint[]) AS ids(id)")
            .bind(ids).fetch_one(env.pool).await?;
        format!(
            "late_policy_applicator:calculator:Course:{}:AssignmentsHash:{hash}",
            global(course)
        )
    };
    let assignments = eligible
        .into_iter()
        .map(|(id, class)| R::ActiveRecord {
            class: class
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Assignment".into()),
            id,
        })
        .collect();
    let job = RubyJob::PerformableMethod(PerformableMethod::on_object(
        "LatePolicyApplicator",
        vec![
            (
                R::Str("course".into()),
                R::ActiveRecord {
                    class: "Course".into(),
                    id: course,
                },
            ),
            (R::Str("assignments".into()), R::Array(assignments)),
            (R::Str("relevant_submissions".into()), R::Hash(Vec::new())),
        ],
        "process",
    ));
    let opts = RubyOptions {
        singleton: Some(singleton),
        strand: crate::queue::Strand::N(
            "LatePolicyApplicator".into(),
            Some(global(root).to_string()),
        ),
        shard_id: ruby::shard_id_from_default(shard),
        ..Default::default()
    };
    periods::enqueue(env, (job, opts)).await
}

// SIS imports defer the class method if ten recomputations are already
// running on this shard. Recheck after each delay before queuing the work.
pub(super) async fn resume(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let invalid = || JobError::new("Invalid deferred SIS arguments");
    let [
        R::Array(users),
        course @ R::ActiveRecord { class, id },
        R::Array(assignments),
        opts,
    ] = call.args.as_slice()
    else {
        return Err(invalid());
    };
    if class != "Course" {
        return Err(invalid());
    }
    if assignments.is_empty() {
        return Ok(());
    }
    let assignments = assignments
        .iter()
        .map(numeric_id)
        .collect::<Result<Vec<_>, _>>()?;
    let user_ids = users
        .iter()
        .map(numeric_id)
        .collect::<Result<Vec<_>, _>>()?;
    let actor = match field(opts, "executing_user") {
        Ok(R::ActiveRecord { id, .. }) => Some(*id),
        Err(_) | Ok(R::Nil) => None,
        Ok(value) => Some(numeric_id(value)?),
    };
    let enabled = |name| matches!(field(opts, name), Ok(R::Bool(true)));
    let update = enabled("update_grades");
    let sis = enabled("sis_import");
    let shard = env.current_shard_id().await?;
    let global = canvas_db::shards::global_id(shard, *id);
    let auditable = sqlx::query_scalar("SELECT id FROM assignments WHERE id = ANY($1) AND (moderated_grading OR anonymous_grading)")
        .bind(&assignments).fetch_all(env.pool).await?;
    let (job, mut options) = ruby::submission_lifecycle_manager_recompute_course(
        *id,
        global,
        assignments,
        auditable,
        update,
        actor,
        "SubmissionLifecycleManager.recompute_users_for_course",
        false,
        call.shard_id,
    );
    let RubyJob::PerformableMethod(mut method) = job else {
        return Err(invalid());
    };
    let ruby::Target::Object { class, ivars } = &mut method.object else {
        return Err(invalid());
    };
    let (_, values) = ivars
        .iter_mut()
        .find(|(k, _)| matches!(k,R::Str(s) if s=="user_ids"))
        .ok_or_else(invalid)?;
    *values = R::Array(users.clone());
    if env.local {
        return run(
            env,
            &R::Object {
                class: class.clone(),
                ivars: ivars.clone(),
            },
            "recompute",
            &[],
        )
        .await;
    }
    options.singleton = if enabled("require_singleton") {
        let hash:String = sqlx::query_scalar("SELECT encode(sha256(convert_to(coalesce(string_agg(id::text, ':' ORDER BY id),''),'UTF8')),'hex') FROM unnest($1::bigint[]) AS ids(id)")
            .bind(user_ids).fetch_one(env.pool).await?;
        Some(format!(
            "cached_due_date:calculator:Course:{global}:Users:{hash}:UpdateGrades:{}",
            i32::from(update)
        ))
    } else {
        None
    };
    if sis {
        let login = env.login_pool();
        let running:i64=sqlx::query_scalar("SELECT count(*) FROM delayed_jobs WHERE locked_at IS NOT NULL AND shard_id IS NOT DISTINCT FROM $1 AND tag = 'SubmissionLifecycleManager#recompute_for_sis_import'")
            .bind(call.shard_id).fetch_one(&login).await?;
        if running >= 10 {
            options.run_at = Some(env.now() + chrono::TimeDelta::seconds(10));
            method = PerformableMethod::on_class("SubmissionLifecycleManager", &call.method)
                .arg(R::Array(users.clone()))
                .arg(course.clone())
                .arg(call.args[2].clone())
                .arg(opts.clone());
        } else {
            method.method = "recompute_for_sis_import".into();
        }
    }
    periods::enqueue(env, (RubyJob::PerformableMethod(method), options)).await
}

impl Env<'_> {
    /// Assignment#run_if_overrides_changed! limits module relocking to the
    /// supplied students but refreshes due dates for the whole assignment.
    pub async fn recompute_after_override(
        &self,
        assignment: i64,
        actor: Option<i64>,
    ) -> Result<(), JobError> {
        let Some((course, update, audit)) = sqlx::query_as::<_, (i64, bool, bool)>(
            "SELECT context_id, COALESCE(only_visible_to_overrides,FALSE),
                    COALESCE(moderated_grading OR anonymous_grading,FALSE)
             FROM assignments WHERE id = $1 AND workflow_state <> 'deleted'",
        )
        .bind(assignment)
        .fetch_optional(self.pool)
        .await?
        else {
            return Ok(());
        };
        let shard = self.current_shard_id().await?;
        let global = |id| canvas_db::shards::global_id(shard, id);
        let (job, mut options) = ruby::submission_lifecycle_manager_recompute_course(
            course,
            global(course),
            vec![assignment],
            if audit { vec![assignment] } else { vec![] },
            update,
            actor,
            "Assignment#run_if_overrides_changed!",
            true,
            ruby::shard_id_from_default(shard),
        );
        if self.local {
            let RubyJob::PerformableMethod(PerformableMethod {
                object: ruby::Target::Object { class, ivars },
                ..
            }) = job
            else {
                return Err(JobError::new("Expected lifecycle receiver"));
            };
            return run(self, &R::Object { class, ivars }, "recompute", &[]).await;
        }
        options.singleton = Some(format!(
            "cached_due_date:calculator:Assignment:{}:UpdateGrades:{}",
            global(assignment),
            i32::from(update)
        ));
        periods::enqueue(self, (job, options)).await
    }
}
