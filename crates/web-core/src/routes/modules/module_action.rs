//! The part of `routes::modules::module_action` other areas use; the rest is in
//! rust/crates/web-modules/src/routes/modules/module_action.rs.

use canvas_db::module_events::{self as ev, ActionAssignment, ModuleEvent};
use canvas_db::modules_rows::{self as mdb, CourseRow, RequirementMet};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use chrono::NaiveDateTime;

use super::{ModPerm, course_conditional_release_enabled, progression};
use crate::api::Fallback;
use crate::ctx::Ctx;

pub mod quiz_score;

/// What running module actions needs from the request: the app, its clock and the
/// domain root account (a `Ctx`, or an LTI service call that has none).
#[derive(Clone, Copy)]
pub struct ActionEnv<'a> {
    pub app: &'a crate::AppState,
    pub clock: &'a crate::ctx::Clock,
    pub domain_root_account_id: i64,
}

impl<'a> From<&'a Ctx> for ActionEnv<'a> {
    fn from(ctx: &'a Ctx) -> Self {
        ActionEnv { app: &ctx.app, clock: &ctx.clock, domain_root_account_id: ctx.domain_root_account.id }
    }
}

impl<'a> ActionEnv<'a> {
    pub async fn perm(&self, scope: GroupScope, module_ids: &[i64]) -> Result<ModPerm<'a>, Fallback> {
        ModPerm::load_env(self.app, self.clock, self.domain_root_account_id, scope, None, module_ids, &[]).await
    }
}

/// Runs `f` (a grading write) with a module event collector, then the module
/// actions and pre-planned grade notifications Rails runs inline during that write.
pub async fn with_module_actions<T, E, F>(ctx: &Ctx, f: F) -> Result<Result<T, E>, Fallback>
where
    F: std::future::Future<Output = Result<T, E>>,
{
    let base = crate::notifications::base_url(ctx);
    with_module_actions_inner(ActionEnv::from(ctx), &base, Some(ctx), f).await
}

/// [`with_module_actions`] without a `Ctx`.
pub async fn with_module_actions_env<T, E, F>(env: ActionEnv<'_>, f: F) -> Result<Result<T, E>, Fallback>
where
    F: std::future::Future<Output = Result<T, E>>,
{
    with_module_actions_inner(env, "http://localhost", None, f).await
}

pub async fn with_module_actions_inner<T, E, F>(
    env: ActionEnv<'_>,
    base: &str,
    req: Option<&Ctx>,
    f: F,
) -> Result<Result<T, E>, Fallback>
where
    F: std::future::Future<Output = Result<T, E>>,
{
    let (out, events) = ev::collect(f).await;
    if out.is_ok() {
        // `f` wrote: Rails must not redo it
        run_events_with_base(env, base, req, &events).await.map_err(Fallback::after_write)?;
    }
    Ok(out)
}

// write-safety-answered: run only by `with_module_actions_inner`, after its write
/// `req` is the request, when there is one: an observer alert's title uses its locale.
pub async fn run_events_with_base(
    ctx: ActionEnv<'_>,
    base: &str,
    req: Option<&Ctx>,
    events: &[ModuleEvent],
) -> Result<(), Fallback> {
    let pool = ctx.app.db.default_pool();
    for e in events {
        match e {
            ModuleEvent::Action { assignment_id, user_id, action, points, students_only } => {
                let Some(asg) = ev::action_assignment(pool, *assignment_id).await? else {
                    continue;
                };
                // `context.students.where(id: student_ids)`
                if *students_only && !ev::is_current_student(pool, asg.context_id, *user_id).await? {
                    continue;
                }
                assignment_module_action(ctx, &asg, *user_id, action, *points).await?;
            }
            ModuleEvent::Recalculate { assignment_id, submission_ids } => {
                recalculate_module_progressions(ctx, *assignment_id, submission_ids).await?;
            }
            ModuleEvent::ConditionalRelease { assignment_id, submission_id, user_id, score } => {
                queue_conditional_release_handler(ctx, *assignment_id, *submission_id, *user_id, *score).await?;
            }
            ModuleEvent::GradeAlert(alert) => create_grade_alerts(ctx, req, alert).await?,
            ModuleEvent::Plagiarism { submission_id, service } => {
                let shard = canvas_jobs::ruby::shard_id_from_default(canvas_db::default_shard_id(pool).await?);
                crate::routes::submissions::turnitin_resubmit::enqueue_plagiarism_job(
                    pool,
                    *service,
                    *submission_id,
                    shard,
                    ctx.clock.now_naive(),
                )
                .await?;
            }
            ModuleEvent::QuizScore {
                qsid,
                submission_id,
                assignment_id,
                score,
                entered_score,
                graded,
            } => {
                quiz_score::apply(
                    ctx,
                    *qsid,
                    *submission_id,
                    *assignment_id,
                    *score,
                    *entered_score,
                    *graded,
                )
                .await?;
            }
            ModuleEvent::InstructorNotice {
                kind,
                course_id,
                submission_id,
                student_id,
            } => {
                if let Some(notice) = canvas_db::notify_store::notification_by_name(pool, kind.name()).await? {
                    let candidates =
                        canvas_db::graphql_wave6::instructor_candidates_for_student(pool, *course_id, *student_id)
                            .await?;
                    if candidates.is_empty() {
                        continue;
                    }
                    let course = CourseId(*course_id);
                    let scope = GroupScope {
                        courses: vec![course],
                        users: candidates.iter().copied().map(UserId).collect(),
                        ..Default::default()
                    };
                    let mut perm=ctx.perm(scope,&[]).await?;
                    let recipients=perm.ask(|p|{
                        let Some(c)=p.facts.courses.get(&course) else {return vec![]};
                        candidates.iter().copied().filter(|&id|{
                            let me=Some(UserId(id));
                            p.grants(c,me,"view_all_grades") || p.grants(c,me,"manage_grades")
                        }).collect::<Vec<_>>()
                    }).await?;
                    crate::notifications::send_instructor_notice(pool,base,*kind,&notice,*submission_id,&recipients,ctx.clock.now_naive()).await?;
                }
            }
            ModuleEvent::GradeNotification(ev) => {
                crate::notifications::send_grade_notification(
                    ctx.app,
                    ctx.domain_root_account_id,
                    base,
                    ev,
                    ctx.clock.now_naive(),
                )
                .await?;
            }
        }
    }
    Ok(())
}

/// `create_assignment_grade_alerts`: an `ObserverAlert` for each threshold the
/// score passed, titled in the request's `I18n.locale`.
// write-safety-answered: run only by `with_module_actions_inner`, after its write
pub async fn create_grade_alerts(
    env: ActionEnv<'_>,
    req: Option<&Ctx>,
    alert: &canvas_db::observer_grade_alerts::GradeAlert,
) -> Result<(), Fallback> {
    use canvas_db::observer_grade_alerts as oga;
    let pool = env.app.db.default_pool();
    let passed = oga::passed_thresholds(pool, alert).await?;
    if passed.is_empty() {
        return Ok(());
    }
    let Some((asg_title, course_code, course_locale, account_id)) = oga::names(pool, alert.assignment_id).await? else {
        return Ok(());
    };
    let locale = match req {
        Some(ctx) => {
            crate::api::locale::infer(ctx, crate::api::locale::Context::Course(course_locale.as_deref(), account_id)).await?
        }
        // a tool's service call grades as the tool (`autograded?`), which makes no alerts
        None => "en".to_string(),
    };
    let title = crate::i18n::t_inferred(
        &locale,
        "Assignment graded: %{grade} on %{assignment_name} in %{course_code}",
        &[
            ("grade", alert.grade.as_deref().unwrap_or("")),
            ("assignment_name", &asg_title),
            ("course_code", &course_code),
        ],
    );
    let now = env.clock.now_naive();
    for (id, observer, ty) in &passed {
        oga::create(pool, alert, (*id, *observer, ty), &title, now).await?;
    }
    Ok(())
}

/// `Submission#queue_conditional_release_grade_change_handler`, when
/// `assignment.queue_conditional_release_grade_change_handler?` (the course has
/// conditional release): a Progress whose job runs `OverrideHandler.handle_grade_change`,
/// then the module actions the grade's `update_final_score` left to it.
// write-safety-answered: run only by `with_module_actions_env`, after its write
pub async fn queue_conditional_release_handler(
    ctx: ActionEnv<'_>,
    assignment_id: i64,
    submission_id: i64,
    user_id: i64,
    score: Option<f64>,
) -> Result<(), Fallback> {
    use canvas_jobs::queue::Strand;
    use canvas_jobs::ruby::{RubyValue, Target, progress_job_options, progress_process_job, shard_id_from_default};
    let pool = ctx.app.db.default_pool();
    let Some(asg) = ev::action_assignment(pool, assignment_id).await? else {
        return Ok(());
    };
    let Some(course) = mdb::find_course(pool, asg.context_id).await? else {
        return Ok(());
    };
    let scope = GroupScope { courses: vec![CourseId(course.id)], ..Default::default() };
    let mut perm = ctx.perm(scope, &[]).await?;
    if !course_conditional_release_enabled(&mut perm, &course).await? {
        return Ok(());
    }
    let now = ctx.clock.now_naive();
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let gid = |id: i64| if default_shard == 0 { id } else { default_shard * 10_000_000_000_000 + id };
    let settings = canvas_db::outcomes_rubrics_rows::plugin_settings_by_name(pool,"conditional_release_tuning")
        .await?.and_then(|(raw,_)|raw).filter(|raw|!raw.trim().is_empty())
        .map(|raw|crate::api::raised::yaml(&raw)).transpose()?;
    let priority = match settings.as_ref().and_then(|s|s.get("priority")).and_then(|v|v.as_str()) {
        Some("high") => canvas_jobs::queue::priority::HIGH,
        Some("normal") => canvas_jobs::queue::priority::NORMAL,
        _ => canvas_jobs::queue::priority::LOW,
    };
    let mut tx = pool.begin().await?;
    let progress =
        canvas_jobs::progress::create(&mut tx, "conditional_release_handler", "Submission", submission_id, None, now)
            .await?;
    let mut opts = progress_job_options(shard_id_from_default(default_shard));
    opts.priority = priority;
    opts.strand = Strand::One(format!("conditional_release_grade_change:{}", gid(assignment_id)));
    progress_process_job(
        &mut tx,
        &progress,
        Target::Module("ConditionalRelease::OverrideHandler".into()),
        "handle_grade_change",
        vec![RubyValue::ActiveRecord { class: "Submission".into(), id: submission_id }],
        vec![],
        opts,
        false,
        now,
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;
    tx.commit().await?;
    // `assignment.delay_if_production(strand:).multiple_module_actions([user_id], :scored, score)`
    if ev::is_current_student(pool, asg.context_id, user_id).await? {
        assignment_module_action(ctx, &asg, user_id, "scored", score).await?;
    }
    Ok(())
}

/// `AbstractAssignment#recalculate_module_progressions(submission_ids)`: modules with a
/// score requirement on the assignment mark the students' progressions outdated, then
/// `evaluate_all_progressions` (inline outside production).
// write-safety-answered: run only by `with_module_actions_env`, after its write
pub async fn recalculate_module_progressions(ctx: ActionEnv<'_>, assignment_id: i64, submission_ids: &[i64]) -> Result<(), Fallback> {
    let pool = ctx.app.db.default_pool();
    let student_ids = ev::submitted_or_graded_user_ids(pool, assignment_id, submission_ids).await?;
    if student_ids.is_empty() {
        return Ok(());
    }
    let Some(asg) = ev::action_assignment(pool, assignment_id).await? else {
        return Ok(());
    };
    let Some(course) = mdb::find_course(pool, asg.context_id).await? else {
        return Ok(());
    };
    let scope = GroupScope { courses: vec![CourseId(course.id)], ..Default::default() };
    let mut perm = ctx.perm(scope, &[]).await?;
    let wiki_pages = asg.submission_types.as_deref() == Some("wiki_page")
        && course_conditional_release_enabled(&mut perm, &course).await?;
    let tags = ev::all_context_module_tags(pool, &asg, wiki_pages).await?;
    if tags.is_empty() {
        return Ok(());
    }
    let tag_ids: Vec<i64> = tags.iter().map(|t| t.0).collect();
    let module_ids: Vec<i64> = mdb::uniq_i64(tags.iter().filter_map(|t| t.1).collect::<Vec<i64>>());
    // `ContextModule.where(id:).ordered`
    let mut modules = mdb::context_modules_by_ids(pool, &module_ids).await?;
    modules.sort_by_key(|m| (m.position.is_none(), m.position, m.id));
    for cm in &modules {
        let reqs = mdb::parse_completion_requirements(cm.completion_requirements.as_deref()).map_err(crate::api::raised::stored_yaml)?;
        let scored = reqs
            .iter()
            .any(|r| (r.kind == "min_score" || r.kind == "min_percentage") && tag_ids.contains(&r.id));
        if !scored {
            continue;
        }
        if ev::outdate_current_progressions(pool, cm.id, &student_ids).await? == 0 {
            continue;
        }
        evaluate_after_change(ctx, &course, cm).await?;
    }
    Ok(())
}

/// ContextModule#relock_progressions and Assignment#recalculate_module_progressions
/// use the same per-module singleton after invalidating a progression.
pub async fn evaluate_after_change(ctx: ActionEnv<'_>, course: &CourseRow, cm: &mdb::ContextModuleRow) -> Result<(), Fallback> {
    use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions};

    if ctx.app.test_mode {
        return evaluate_all_progressions(ctx, course, cm).await;
    }
    let pool = ctx.app.db.default_pool();
    let shard = canvas_db::default_shard_id(pool).await?;
    let global = |id| shard * canvas_core::id::IDS_PER_SHARD + id;
    let job = RubyJob::PerformableMethod(PerformableMethod::on_record("ContextModule", cm.id, "evaluate_all_progressions"));
    let opts = RubyOptions {
        strand: canvas_jobs::queue::Strand::N("evaluate_module_progressions".into(), Some(global(course.id).to_string())),
        singleton: Some(format!("evaluate_module_progressions:{}", global(cm.id))),
        shard_id: ruby::shard_id_from_default(shard),
        ..Default::default()
    };
    let mut conn = pool.acquire().await?;
    ruby::enqueue(&mut conn, &job, &opts, ctx.clock.now_naive()).await.map_err(Fallback::after_write)?;
    Ok(())
}

/// `ContextModule#evaluate_all_progressions`: every outdated progression of the module,
/// in id batches; a concluded student's is only marked current.
pub async fn evaluate_all_progressions(ctx: ActionEnv<'_>, course: &CourseRow, cm: &mdb::ContextModuleRow) -> Result<(), Fallback> {
    let pool = ctx.app.db.default_pool();
    let progs = ev::outdated_progression_ids(pool, cm.id).await?;
    if progs.is_empty() {
        return Ok(());
    }
    let user_ids: Vec<i64> = progs.iter().map(|p| p.1).collect();
    let concluded = ev::concluded_user_ids(pool, course.id, &user_ids).await?;
    let scope = GroupScope {
        users: user_ids.iter().map(|u| UserId(*u)).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ctx.perm(scope, &[cm.id]).await?;
    let now = ctx.clock.now_naive();
    for (prog_id, user_id) in progs {
        if concluded.contains(&user_id) {
            ev::mark_progression_current(pool, prog_id).await?;
            continue;
        }
        let Some(prog) = mdb::find_progression(pool, cm.id, user_id).await? else {
            continue;
        };
        progression::evaluate_existing(pool, &mut perm, course, cm, prog, now).await?;
    }
    Ok(())
}

pub async fn assignment_module_action(
    ctx: ActionEnv<'_>,
    asg: &ActionAssignment,
    user_id: i64,
    action: &str,
    points: Option<f64>,
) -> Result<(), Fallback> {
    let pool = ctx.app.db.default_pool();
    let Some(course) = mdb::find_course(pool, asg.context_id).await? else {
        return Ok(());
    };
    let scope = GroupScope {
        users: vec![UserId(user_id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ctx.perm(scope, &[]).await?;
    let wiki_pages = asg.submission_types.as_deref() == Some("wiki_page")
        && course_conditional_release_enabled(&mut perm, &course).await?;
    let tags = ev::all_context_module_tags(pool, asg, wiki_pages).await?;
    if tags.is_empty() {
        return Ok(());
    }
    let module_ids: Vec<i64> = mdb::uniq_i64(tags.iter().filter_map(|t| t.1).collect::<Vec<i64>>());
    let tag_ids: Vec<i64> = tags.iter().map(|t| t.0).collect();
    canvas_policy::modules_facts::load_into(pool, &mut perm.facts, &module_ids, &tag_ids).await?;
    let now = ctx.clock.now_naive();
    for (tag_id, module_id) in tags {
        let Some(module_id) = module_id else { continue };
        // each tag reloads its module: an earlier pass can evaluate it as a prerequisite
        let Some(cm) = mdb::context_modules_by_ids(pool, &[module_id]).await?.into_iter().next() else {
            continue;
        };
        update_for(pool, &mut perm, &course, &cm, tag_id, asg, user_id, action, points, now).await?;
    }
    Ok(())
}

/// `ContextModule#update_for(user, action, tag, points)`.
#[allow(clippy::too_many_arguments)]
// write-safety: records a requirement met at most once, then recomputes; Rails' rerun finds it met
pub async fn update_for(
    pool: &canvas_db::PgPool,
    perm: &mut ModPerm<'_>,
    course: &CourseRow,
    cm: &mdb::ContextModuleRow,
    tag_id: i64,
    asg: &ActionAssignment,
    user_id: i64,
    action: &str,
    points: Option<f64>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let participates = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(user_id)), "participate_as_student"))
        .await?;
    if !participates {
        return Ok(());
    }
    let Some(prog) = progression::evaluate_for(pool, perm, course, cm, user_id, now).await? else {
        return Ok(());
    };
    if prog.workflow_state == "locked" {
        return Ok(());
    }
    // `completion_requirement_for(action, tag)`
    let reqs = mdb::parse_completion_requirements(cm.completion_requirements.as_deref()).map_err(crate::api::raised::stored_yaml)?;
    let Some(req) = reqs.iter().find(|r| {
        r.id == tag_id
            && match r.kind.as_str() {
                "must_view" => action == "read" || action == "contributed",
                "must_mark_done" => action == "done",
                "must_contribute" => action == "contributed",
                "must_submit" | "min_score" | "min_percentage" => action == "scored" || action == "submitted",
                _ => false,
            }
    }) else {
        return Ok(());
    };
    // `update_requirement_met`
    let muted = asg.muted == Some(true);
    let met = match req.kind.as_str() {
        "must_submit" => false,
        "min_score" => points.is_some_and(|p| p >= req.min_score.unwrap_or(0.0)) && !muted,
        "min_percentage" => match asg.points_possible.filter(|pp| *pp > 0.0) {
            Some(pp) => points.is_some_and(|p| p / pp * 100.0 >= req.min_percentage.unwrap_or(0.0)) && !muted,
            None => true,
        },
        _ => true,
    };
    let mut reqs_met = mdb::parse_requirements_met(prog.requirements_met.as_deref()).map_err(crate::api::raised::stored_yaml)?;
    let as_met = RequirementMet {
        id: req.id,
        kind: req.kind.clone(),
        min_score: req.min_score,
        min_percentage: req.min_percentage,
    };
    if !met {
        reqs_met.retain(|r| r != &as_met);
    } else if !reqs_met.contains(&as_met) {
        reqs_met.push(as_met);
    } else {
        return Ok(());
    }
    // `save!` (after_save :touch_user), then `delay_if_production.evaluate!` inline
    let saved = canvas_db::quizzes_store::save_progression_requirements_met(
        pool,
        prog.id,
        &mdb::dump_requirements_met(&reqs_met),
        now,
    )
    .await?;
    mdb::touch_user(pool, user_id, now).await?;
    progression::evaluate_existing(pool, perm, course, cm, saved, now).await?;
    Ok(())
}
