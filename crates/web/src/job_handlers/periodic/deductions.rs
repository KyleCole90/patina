//! MissingPolicyApplicator. The enrollment and assignment filters select a
//! batch, then Submission.missing is rechecked at UPDATE time.
use super::{Call, Env, JobError, site_feature};
use canvas_db::{grade_calculator, submissions_grading as grades};
use canvas_jobs::{
    queue::Strand,
    ruby::{self, PerformableMethod as Method, RubyJob, RubyOptions, RubyValue as R, Sender},
};
use canvas_web_core::{ctx::Clock, routes::modules::module_action};
use chrono::TimeDelta;
use indexmap::IndexMap;

pub(super) async fn apply(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let missing = canvas_jobs::registry::MISSING_SUBMISSION;
    let now = env.now();
    let sql = format!(
        "SELECT DISTINCT s.id,a.id,l.missing_submission_deduction::float8
 FROM submissions s JOIN assignments a ON a.id=s.assignment_id
 JOIN courses c ON c.id=a.context_id AND a.context_type='Course'
 JOIN late_policies l ON l.course_id=c.id
 JOIN enrollments e ON e.course_id=c.id AND e.user_id=s.user_id
 LEFT JOIN grading_periods p ON p.id=s.grading_period_id
 WHERE s.id>$1 AND s.workflow_state<>'deleted' AND a.workflow_state='published'
 AND e.workflow_state NOT IN ('rejected','completed','deleted')
 AND s.score IS NULL AND s.grade IS NULL AND s.cached_due_date BETWEEN $2 AND $3
 AND l.missing_submission_deduction_enabled AND a.has_sub_assignments IS NOT TRUE
 AND (p.close_date IS NULL OR p.close_date>=$3) AND {missing} ORDER BY s.id LIMIT 1000"
    );
    let mut last = 0;
    loop {
        let rows: Vec<(i64, i64, f64)> = sqlx::query_as(&sql)
            .bind(last)
            .bind(now - TimeDelta::days(1))
            .bind(now)
            .fetch_all(env.pool)
            .await?;
        if rows.is_empty() {
            return Ok(());
        }
        let mut groups = IndexMap::<i64, (f64, Vec<i64>)>::new();
        for (id, assignment, deduction) in rows {
            last = id;
            groups
                .entry(assignment)
                .or_insert_with(|| (deduction, vec![]))
                .1
                .push(id);
        }
        for (assignment, (deduction, ids)) in groups {
            grade(env, call, assignment, deduction, &ids).await?;
        }
    }
}

async fn grade(env: &Env<'_>, call: &Call, id: i64, deduction: f64, ids: &[i64]) -> Result<(), JobError> {
    let Some(asg) = grades::load_grading_assignment(env.pool, id).await? else {
        return Ok(());
    };
    let Some(course) = grades::load_grading_course(env.pool, asg.context_id).await? else {
        return Ok(());
    };
    let now = env.now();
    let scheme = grades::resolve_grading_standard_or_default(env.pool, &asg, &course, now).await?;
    let score = grade_calculator::late_policy_points_for_missing(
        deduction,
        asg.points_possible.unwrap_or_default(),
        asg.grading_type_str(),
    );
    let grade = grades::score_to_grade(score, None, asg.points_possible, asg.grading_type_str(), &scheme);
    let manual=sqlx::query_scalar::<_,bool>("SELECT post_manually FROM post_policies WHERE assignment_id=$1 OR (course_id=$2 AND assignment_id IS NULL) ORDER BY assignment_id NULLS LAST LIMIT 1").bind(id).bind(course.id).fetch_optional(env.pool).await?.unwrap_or(false);
    let update = format!(
        "UPDATE submissions s SET score=$2,published_score=$2,grade=$3,published_grade=$3,graded_at=$4,
 grader_id=NULL,posted_at=$5,grade_matches_current_submission=true,updated_at=$4,workflow_state='graded'
 FROM assignments a WHERE s.assignment_id=a.id AND s.id=ANY($1) AND s.workflow_state<>'deleted' AND {}
 RETURNING s.user_id,s.id",
        canvas_jobs::registry::MISSING_SUBMISSION
    );
    let mut rows: Vec<(i64, i64)> = sqlx::query_as(&update)
        .bind(ids)
        .bind(score)
        .bind(&grade)
        .bind(now)
        .bind((!manual).then_some(now))
        .fetch_all(env.pool)
        .await?;
    if rows.is_empty() {
        return Ok(());
    }
    rows.sort_by_key(|r| r.1);
    if !manual && canvas_db::module_events::is_trigger_assignment(env.pool, id).await? {
        let clock = Clock::Frozen(now.and_utc());
        let action = module_action::ActionEnv {
            app: super::super::app(),
            clock: &clock,
            domain_root_account_id: asg.root_account_id,
        };
        for &(user, sub) in &rows {
            module_action::queue_conditional_release_handler(action, id, sub, user, Some(score))
                .await
                .map_err(|e| JobError::new(e.0))?;
        }
    }
    if let Some(parent) = asg.parent_assignment_id {
        for &(user, _) in &rows {
            grades::aggregate_checkpoint_submissions(env.pool, parent, user, now).await?;
        }
    }
    let record = |class: &str, id| R::ActiveRecord {
        class: class.into(),
        id,
    };
    let subs = R::Array(rows.iter().map(|r| record("Submission", r.1)).collect());
    let users = R::Array(rows.iter().map(|r| R::Int(r.0)).collect());
    let args = R::Array(
        rows.iter()
            .map(|&(user, sub)| R::Array(vec![R::Int(user), R::Int(sub), R::Int(course.id)]))
            .collect(),
    );
    let opts = RubyOptions {
        shard_id: call.shard_id,
        ..Default::default()
    };
    if site_feature(env, "fix_missing_policy_applicator_gradebook_history").await? {
        if env.local {
            grades::record_bulk_grade_changes(env.pool, ids, "MISSING", now).await?;
        } else {
            dispatch(
                env,
                call,
                Method::on_class("Auditors::GradeChange", "bulk_record_submission_events").arg(subs),
                opts.clone(),
            )
            .await?;
        }
    }
    let global = call.shard_id.unwrap_or_default() * canvas_core::id::IDS_PER_SHARD + asg.root_account_id;
    dispatch(
        env,
        call,
        Method::on_class("Auditors::GradeChange", "create_content_participations")
            .arg(args)
            .arg(record("Assignment", id))
            .arg(users.clone()),
        RubyOptions {
            strand: Strand::One(format!("CreateParticipationsForMissingPolicy:{global}")),
            ..opts.clone()
        },
    )
    .await?;
    dispatch(
        env,
        call,
        Method::on_record("Course", course.id, "recompute_student_scores_without_send_later")
            .arg(users)
            .kwarg("grading_period_id", R::Nil)
            .kwarg("update_all_grading_period_scores", R::Bool(true)),
        RubyOptions {
            max_attempts: 10,
            ..opts
        },
    )
    .await
}

async fn dispatch(env: &Env<'_>, call: &Call, method: Method, opts: RubyOptions) -> Result<(), JobError> {
    let job = RubyJob::PerformableMethod(method.sender(Sender::Bypass));
    if env.local {
        let inline = Call::parse(call.job_id, call.shard_id, &job.tag(), &job.handler())?;
        return Box::pin(inline.perform(env)).await;
    }
    ruby::enqueue(&mut *env.pool.acquire().await?, &job, &opts, env.now())
        .await
        .map_err(|e| JobError::new(format!("{e:?}")))?;
    Ok(())
}
