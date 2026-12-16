//! Gradebook::ApplyScoreToUngradedSubmissions.process_apply_score
use super::{
    CourseId, Perms, Policy, UserId, db,
    final_overrides::{field, id, number},
};
use crate::{
    AppState,
    routes::{
        modules::module_action::{ActionEnv, with_module_actions_env},
        speedgrader::common::course_account_membership_allows,
    },
};
use canvas_core::yaml;
use canvas_db::{assignments_store, submissions_grading as grades};
use canvas_jobs::{
    progress,
    registry::Call,
    ruby::RubyValue as R,
    worker::{Env, JobError},
};
use canvas_web_core::Clock;

pub async fn apply_score(app: &AppState, env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let invalid = || JobError::new("Invalid apply score payload");
    let [
        R::ActiveRecord {
            class: p,
            id: progress,
        },
        R::ActiveRecord {
            class: c,
            id: course,
        },
        R::ActiveRecord {
            class: u,
            id: teacher,
        },
        options @ R::Struct { class, .. },
    ] = call.args.as_slice()
    else {
        return Err(invalid());
    };
    if p != "Progress"
        || c != "Course"
        || u != "User"
        || class != "Gradebook::ApplyScoreToUngradedSubmissions::Options"
    {
        return Err(invalid());
    }
    let ids = |key| match field(options, key) {
        Some(R::Array(values)) => Ok(values.iter().map(id).collect::<Vec<_>>()),
        _ => Err(invalid()),
    };
    let flag = |key| field(options, key) == Some(&R::Bool(true));
    let percent = number(field(options, "percent").ok_or_else(invalid)?).map_err(|_| invalid())?;
    let pool = env.pool;
    let now = env.now();
    let GradingScope {
        course,
        visible,
        admin,
        checkpoints,
        ..
    } = grading_scope(app, env, *course, *teacher, false).await?;
    let request_id = call.job_id.to_string();
    let rows:Vec<(i64,i64,i64,Option<f64>)>=sqlx::query_as(
      "SELECT s.id,s.assignment_id,s.user_id,a.points_possible::float8 FROM public.submissions s
       JOIN public.assignments a ON a.id=s.assignment_id
       WHERE a.context_type='Course' AND a.context_id=$1 AND a.id=ANY($2)
         AND a.submission_types <> 'not_graded'
         AND (a.moderated_grading IS NOT TRUE OR (a.grades_published_at IS NOT NULL AND a.final_grader_id=$3))
         AND s.user_id=ANY($4) AND s.user_id=ANY($5)
         AND s.workflow_state <> 'deleted' AND s.grade IS NULL AND s.excused IS NOT TRUE
         AND (NOT $6 OR s.cached_due_date < $7) ORDER BY s.id")
      .bind(course.id).bind(ids("assignment_ids")?).bind(teacher).bind(ids("student_ids")?)
      .bind(visible).bind(flag("only_apply_to_past_due")).bind(now).fetch_all(pool).await?;
    let clock = Clock::Frozen(now.and_utc());
    let mut affected = std::collections::BTreeSet::new();
    let mut errors = Vec::new();
    for (submission, assignment, user, points) in rows {
        let opts = grades::GradeStudentOpts {
            grader_id: *teacher,
            grade: None,
            score: percent.map(|pct| pct * points.unwrap_or_default() / 100.),
            excuse: Some(flag("excused")),
            prefer_points_over_scheme: false,
            sub_assignment_tag: None,
            submission_type: None,
            url: None,
            body: None,
            post_manually: assignments_store::assignment_post_manually(pool, course.id, assignment)
                .await?,
            discussion_checkpoints_enabled: checkpoints,
            grader_is_account_admin: admin,
            request_id: &request_id,
        };
        let ctx = ActionEnv {
            app,
            clock: &clock,
            domain_root_account_id: course.root_account_id,
        };
        let result = with_module_actions_env(
            ctx,
            grades::apply_score_to_ungraded(pool, assignment, user, &opts, now),
        )
        .await;
        if matches!(result, Ok(Ok(_))) {
            if flag("mark_as_missing") {
                sqlx::query(
                    "UPDATE public.submissions SET late_policy_status='missing' WHERE id=$1",
                )
                .bind(submission)
                .execute(pool)
                .await?;
            }
            affected.insert(user);
        } else if errors.len() < 100 {
            errors.push(R::Hash(vec![
                (R::Symbol("assignment_id".into()), R::Int(assignment)),
                (
                    R::Symbol("error".into()),
                    R::Symbol("failed_to_update".into()),
                ),
                (R::Symbol("student_id".into()), R::Int(user)),
            ]));
        }
    }
    env.recompute_student_scores(course.id, &affected.into_iter().collect::<Vec<_>>())
        .await?;
    let result = yaml::encode_ruby(&R::Hash(vec![(
        R::Symbol("errors".into()),
        R::Array(errors),
    )]));
    let mut conn = pool.acquire().await?;
    progress::set_results(&mut conn, *progress, &result, now).await?;
    Ok(())
}

pub struct GradingScope {
    pub course: db::CourseRow,
    pub visible: Vec<i64>,
    pub admin: bool,
    pub checkpoints: bool,
    pub outcome_extra_credit: bool,
    pub manage_grades: bool,
}

pub async fn grading_scope(
    app: &AppState,
    env: &Env<'_>,
    course: i64,
    teacher: i64,
    inactive: bool,
) -> Result<GradingScope, JobError> {
    let pool = env.pool;
    let now = env.now();
    let course = db::find_course_by_id(pool, course)
        .await?
        .ok_or_else(|| JobError::not_found("Course"))?;
    let mut perms = Perms::for_user(app, &course, Some(teacher), course.root_account_id, now)
        .await
        .map_err(|e| JobError::new(e.0))?;
    let visibility = perms
        .visibility_filter(pool, course.id, teacher)
        .await
        .map_err(|e| JobError::new(e.0))?;
    let visible =
        db::visible_student_user_ids(pool, course.id, inactive, !inactive, &visibility).await?;
    let checkpoints = perms
        .account_flag(course.account_id, "discussion_checkpoints")
        .await
        .map_err(|e| JobError::new(e.0))?;
    let facts = &perms.facts;
    let info = facts
        .courses
        .get(&CourseId(course.id))
        .ok_or_else(|| JobError::not_found("Course"))?;
    let admin = perms
        .pf
        .settle(&perms.fenv, |f| {
            course_account_membership_allows(
                &Policy::new(facts, f, now),
                info,
                UserId(teacher),
                None,
            )
        })
        .await?;
    let outcome_extra_credit = perms
        .course_flag(course.id, "outcome_extra_credit")
        .await
        .map_err(|e| JobError::new(e.0))?;
    let manage_grades = perms
        .grants_course(course.id, Some(teacher), "manage_grades")
        .await
        .map_err(|e| JobError::new(e.0))?;
    Ok(GradingScope {
        manage_grades,
        course,
        visible,
        admin,
        checkpoints,
        outcome_extra_credit,
    })
}
/// A new rubric has no grading associations or read-only lock.
pub async fn can_edit_rubric(
    app: &AppState,
    env: &Env<'_>,
    id: i64,
    user: i64,
) -> Result<bool, JobError> {
    let course = db::find_course_by_id(env.pool, id)
        .await?
        .ok_or_else(|| JobError::not_found("Course"))?;
    let mut perms = Perms::for_user(app, &course, Some(user), course.root_account_id, env.now())
        .await
        .map_err(|e| JobError::new(e.0))?;
    perms
        .grants_course_any(
            id,
            Some(user),
            &["manage_assignments_edit", "manage_rubrics"],
        )
        .await
        .map_err(|e| JobError::new(e.0))
}
