//! The part of `routes::quizzes::overrides_api` other areas use; the rest is in
//! rust/crates/web-quizzes/src/routes/quizzes/overrides_api.rs.

use std::collections::HashMap;
use canvas_db::quizzes_store::{self as qdb, NewQuizFullRow, QuizOverrideRow};
use serde_json::{Map, Value, json};

use super::super::courses::find_course;
use super::common::{BaseDates, eval_course_perms, fmt_opt_f64, fmt_opt_str, fmt_time, load_course_perm, load_observer_context, resolve_dates_visible_to};
use crate::api::{Call, Fallback};

/// The course rights `QuizzesNext::QuizSerializer#permissions` reads.
pub struct NewQuizPerms {
    pub set_grading_scheme: bool,
    pub view_unpublished_items: bool,
    pub read_course_content: bool,
    pub select_final_grade: bool,
}

#[allow(clippy::too_many_arguments)]
pub async fn serialize_new_quiz_json(
    origin: &str,
    me: Option<i64>,
    pool: &canvas_db::PgPool,
    perms: &NewQuizPerms,
    course: &canvas_db::serializer_rows::Course,
    nq: &NewQuizFullRow,
    cp: &super::common::CoursePerms,
    nq_ovs: &[&QuizOverrideRow],
    ov_students: &HashMap<i64, Vec<i64>>,
    student_secs: &[i64],
    active_sections_count: i64,
    in_paced: bool,
    periods: &[qdb::GradingPeriodRow],
    now: chrono::NaiveDateTime,
) -> Result<Value, Fallback> {
    let base = BaseDates {
        due_at: nq.due_at.map(Into::into),
        unlock_at: nq.unlock_at.map(Into::into),
        lock_at: nq.lock_at.map(Into::into),
        only_visible_to_overrides: nq.only_visible_to_overrides,
    };
    let due_dates = resolve_dates_visible_to(
        &base,
        nq_ovs,
        ov_students,
        cp,
        me,
        student_secs,
        active_sections_count,
        false,
    )?;
    let (eff_due, eff_lock, eff_unlock) = if cp.user_has_been_student && !due_dates.is_empty() {
        (due_dates[0].due_at, due_dates[0].lock_at, due_dates[0].unlock_at)
    } else {
        (base.due_at, base.lock_at, base.unlock_at)
    };

    let (can_set_gs, can_view_unpub, can_read_content, can_select_final) = (
        perms.set_grading_scheme,
        perms.view_unpublished_items,
        perms.read_course_content,
        perms.select_final_grade,
    );

    let published = nq.workflow_state == "published";
    let read_asg = (published && cp.read)
        || (!published && can_view_unpub && (can_read_content || cp.read))
        || cp.manage_assignments_add;
    let can_update = cp.manage_assignments_edit
        && (!nq.moderated_grading || nq.final_grader_id.is_none() || can_select_final);
    let in_closed_gp = !periods.is_empty()
        && ((!nq.only_visible_to_overrides
            && super::common::date_in_closed_grading_period(nq.due_at, periods, now))
            || nq_ovs
                .iter()
                .any(|o| super::common::date_in_closed_grading_period(o.due_at, periods, now)));
    let can_delete =
        cp.manage_assignments_delete && (cp.account_membership_allows || !in_closed_gp);

    let date_locked = !in_paced
        && (eff_unlock.is_some_and(|u| u > now.into()) || eff_lock.is_some_and(|l| l <= now.into()));
    let excused = if published && cp.participate_as_student {
        if let Some(uid) = me {
            qdb::submission_excused_for_student(pool, nq.id, uid).await?
        } else {
            false
        }
    } else {
        false
    };
    let can_submit = published
        && cp.participate_as_student
        && !date_locked
        && !excused
        && !cp.user_is_observer;

    let permissions = json!({
        "read": read_asg,
        "read_own_submission": published && cp.read,
        "submit": can_submit,
        "attach_submission_comment_files": cp.manage_grades || cp.participate_as_student,
        "grade": cp.manage_grades,
        "manage_files_add": cp.manage_grades,
        "manage_files_edit": cp.manage_grades,
        "manage_files_delete": cp.manage_grades,
        "set_grading_scheme": can_set_gs,
        "create": cp.manage_assignments_add,
        "update": can_update,
        "delete": can_delete,
        "manage_assign_to": me.is_some() && cp.manage_assignments_edit,
    });

    let settings_json: Value = nq
        .settings
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null);
    let ldb = settings_json.get("lockdown_browser");
    let req_ldb = ldb
        .and_then(|v| v.get("require_lockdown_browser"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let req_ldb_res = ldb
        .and_then(|v| v.get("require_lockdown_browser_for_results"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let req_ldb_mon = ldb
        .and_then(|v| v.get("require_lockdown_browser_monitor"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let ldb_mon_data = ldb
        .and_then(|v| v.get("lockdown_browser_monitor_data"))
        .cloned()
        .unwrap_or(Value::Null);
    let access_code = ldb
        .and_then(|v| v.get("access_code"))
        .cloned()
        .unwrap_or(Value::Null);

    let html_url = format!("{}/courses/{}/assignments/{}", origin, course.id, nq.id);
    let mobile_url = format!(
        "{}/courses/{}/assignments/{}?force_user=1&persist_headless=1",
        origin, course.id, nq.id
    );

    let mut m = Map::new();
    m.insert("id".into(), Value::Number(nq.id.into()));
    m.insert("title".into(), fmt_opt_str(nq.title.as_deref()));
    m.insert("description".into(), fmt_opt_str(nq.description.as_deref()));
    m.insert("quiz_type".into(), Value::String("quizzes.next".into()));
    m.insert("due_at".into(), fmt_time(eff_due));
    m.insert("lock_at".into(), fmt_time(eff_lock));
    m.insert("unlock_at".into(), fmt_time(eff_unlock));
    m.insert("published".into(), Value::Bool(published));
    m.insert("points_possible".into(), fmt_opt_f64(nq.points_possible));
    m.insert("can_update".into(), Value::Bool(can_update));
    m.insert("assignment_id".into(), Value::Number(nq.id.into()));
    m.insert(
        "assignment_group_id".into(),
        nq.assignment_group_id
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );
    m.insert("migration_id".into(), fmt_opt_str(nq.migration_id.as_deref()));
    m.insert(
        "only_visible_to_overrides".into(),
        Value::Bool(nq.only_visible_to_overrides),
    );
    m.insert("post_to_sis".into(), Value::Bool(nq.post_to_sis));
    m.insert(
        "allowed_attempts".into(),
        nq.allowed_attempts
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );
    m.insert("permissions".into(), permissions);
    m.insert("html_url".into(), Value::String(html_url));
    m.insert("mobile_url".into(), Value::String(mobile_url));
    m.insert("can_duplicate".into(), Value::Bool(true));
    m.insert("course_id".into(), Value::Number(nq.context_id.into()));
    m.insert(
        "original_course_id".into(),
        nq.duplicate_of_context_id
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );
    m.insert(
        "original_assignment_id".into(),
        nq.duplicate_of_id
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );
    m.insert(
        "workflow_state".into(),
        Value::String(nq.workflow_state.clone()),
    );
    m.insert(
        "original_assignment_name".into(),
        fmt_opt_str(nq.duplicate_of_title.as_deref()),
    );
    m.insert(
        "original_quiz_id".into(),
        nq.migrate_from_id
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );
    m.insert("require_lockdown_browser".into(), Value::Bool(req_ldb));
    m.insert(
        "require_lockdown_browser_for_results".into(),
        Value::Bool(req_ldb_res),
    );
    m.insert(
        "require_lockdown_browser_monitor".into(),
        Value::Bool(req_ldb_mon),
    );
    m.insert("lockdown_browser_monitor_data".into(), ldb_mon_data);
    m.insert("access_code".into(), access_code);
    m.insert("in_paced_course".into(), Value::Bool(in_paced));
    m.insert("question_count".into(), Value::Number(0.into()));
    Ok(Value::Object(m))
}

/// `quizzes_next_json([assignment], context, user, session)` for one assignment
/// (`ContentExport`'s `migrated_quiz` include). `None` when it isn't the course's.
pub async fn new_quiz_json_by_id(call: &Call, course_id: i64, asg_id: i64) -> Result<Option<Value>, Fallback> {
    let course = match find_course(call, &course_id.to_string()).await? {
        Ok(c) => c,
        Err(_) => return Ok(None),
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(nq) = qdb::new_quiz_assignment_full_by_id(pool, course.id, asg_id).await? else {
        return Ok(None);
    };
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(call, course.id, &[]).await?;
    let mut cp = eval_course_perms(&mut perm, &course, me).await?;
    load_observer_context(pool, course.id, me, &mut cp).await?;
    let ovs = qdb::active_overrides_for_quizzes(pool, &[], &[nq.id]).await?;
    let ov_ids: Vec<i64> = ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let nq_ovs: Vec<&QuizOverrideRow> = ovs.iter().filter(|o| o.assignment_id == Some(nq.id)).collect();
    let student_secs = match me {
        Some(uid) => qdb::user_student_section_ids(pool, course.id, uid).await?,
        None => Vec::new(),
    };
    let active_sections_count = qdb::course_active_section_count(pool, course.id).await?;
    let in_paced = qdb::course_enable_paces(pool, course.id).await?;
    let periods = if qdb::course_has_grading_periods(pool, course.id).await? {
        qdb::course_grading_periods(pool, course.id).await?
    } else {
        Vec::new()
    };
    let u = me.map(canvas_policy::ids::UserId);
    let cid = canvas_policy::ids::CourseId(course.id);
    let perms = perm
        .ask(|p| {
            let c = &p.facts.courses[&cid];
            NewQuizPerms {
                set_grading_scheme: p.grants(c, u, "set_grading_scheme"),
                view_unpublished_items: p.grants(c, u, "view_unpublished_items"),
                read_course_content: p.grants(c, u, "read_course_content"),
                select_final_grade: p.grants(c, u, "select_final_grade"),
            }
        })
        .await?;
    let v = serialize_new_quiz_json(
        &call.origin,
        me,
        pool,
        &perms,
        &course,
        &nq,
        &cp,
        &nq_ovs,
        &ov_students,
        &student_secs,
        active_sections_count,
        in_paced,
        &periods,
        call.ctx.clock.now_naive(),
    )
    .await?;
    Ok(Some(v))
}
