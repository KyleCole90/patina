//! High-traffic quiz assignment overrides & all_quizzes API routes:
//! - `GET /api/v1/courses/{course_id}/quizzes/assignment_overrides` (103 reqs, 29 files)
//! - `GET /api/v1/courses/{course_id}/new_quizzes/assignment_overrides` (101 reqs, 29 files)
//! - `GET /api/v1/courses/{course_id}/all_quizzes` (27 reqs)

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::quizzes_store::{self as qdb, NewQuizFullRow, QuizOverrideRow};
use serde_json::{Map, Value, json};

use super::super::courses::{
    Outcome, accept_language, english, english_context, find_course, require_user, unauthorized,
};
use super::common::{
    BaseDates, QuizJsonOpts, eval_course_perms, eval_quiz_rights, fmt_opt_f64, fmt_opt_str,
    fmt_time, group_overrides_by_quiz, load_course_perm, load_observer_context,
    new_quiz_visible_to_user, quiz_visible_to_user, resolve_dates_visible_to,
    serialize_quiz_json, quizzes_tab_enabled,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};

pub async fn classic_overrides_index(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        overrides_action(call, course_id, lang, false)
    })
    .await
}

pub async fn new_quizzes_overrides_index(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        overrides_action(call, course_id, lang, true)
    })
    .await
}

pub async fn all_quizzes_index(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| all_quizzes_action(call, course_id, lang)).await
}

fn extract_quiz_ids(call: &Call) -> Result<Option<Vec<i64>>, Fallback> {
    let Some(Param::List(items)) = call.params.value("quiz_assignment_overrides") else {
        return Ok(None);
    };
    let Some(Param::Hash(first)) = items.first() else {
        return Ok(None);
    };
    let Some(qids_param) = first.get("quiz_ids") else {
        return Ok(None);
    };
    let mut ids = Vec::new();
    match qids_param {
        Param::List(arr) => {
            for v in arr {
                if let Some(s) = v.text() {
                    if let Ok(id) = s.trim().parse::<i64>() {
                        ids.push(id);
                    } else if !s.trim().is_empty() {
                        return Err(Fallback("non-numeric quiz_ids in assignment_overrides"));
                    }
                }
            }
        }
        other => {
            if let Some(s) = other.text() {
                if !s.trim().is_empty() {
                    if let Ok(id) = s.trim().parse::<i64>() {
                        ids.push(id);
                    } else {
                        return Err(Fallback("non-numeric quiz_id in assignment_overrides"));
                    }
                }
            }
        }
    }
    if ids.is_empty() {
        Ok(None)
    } else {
        Ok(Some(ids))
    }
}

async fn overrides_action(
    call: Call,
    raw_course_id: String,
    lang: Option<String>,
    new_quizzes: bool,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;

    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let pool = call.ctx.app.db.default_pool();
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let mut cp = eval_course_perms(&mut perm, &course, me).await?;
    load_observer_context(pool, course.id, me, &mut cp).await?;

    if !cp.read {
        return Ok(unauthorized(&call));
    }

    // `differentiation_tag_overrides` when `context.account.allow_assign_to_differentiation_tags?`
    if let Some(uid) = me {
        let chain = canvas_db::page_env_store::account_chain_settings(pool, course.account_id).await?;
        let allowed = crate::page::env_helpers::account_inherited_bool(&chain, "allow_assign_to_differentiation_tags", false);
        cp.diff_tag_group_ids =
            Some(if allowed { qdb::user_differentiation_tag_ids(pool, uid).await? } else { Vec::new() });
    }
    let can_manage = cp.read_as_admin || cp.may_manage_assignments();
    let filter_ids = extract_quiz_ids(&call)?;
    let student_secs = if let Some(uid) = me {
        qdb::user_student_section_ids(pool, course.id, uid).await?
    } else {
        Vec::new()
    };
    let active_sections_count = qdb::course_active_section_count(pool, course.id).await?;

    if !new_quizzes {
        let quizzes = qdb::list_course_quizzes(
            pool,
            course.id,
            !can_manage,
            None,
            filter_ids.as_deref(),
        )
        .await?;
        let qids: Vec<i64> = quizzes.iter().map(|q| q.id).collect();
        let aids: Vec<i64> = quizzes.iter().filter_map(|q| q.assignment_id).collect();
        let all_ovs = qdb::active_overrides_for_quizzes(pool, &qids, &aids).await?;
        let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
        let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
        let ovs_by_quiz = group_overrides_by_quiz(&quizzes, &all_ovs);

        let mut visible = Vec::with_capacity(quizzes.len());
        for q in &quizzes {
            let q_ovs: Vec<&QuizOverrideRow> = ovs_by_quiz
                .get(&q.id)
                .map(|idxs| idxs.iter().map(|&i| &all_ovs[i]).collect())
                .unwrap_or_default();
            if quiz_visible_to_user(q, &cp, me, &q_ovs, &ov_students, &student_secs)? {
                visible.push((q, q_ovs));
            }
        }

        let Some(page) = Page::from_params(&call.params, visible.len()) else {
            return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
        };
        let mut out = Vec::new();
        for (q, q_ovs) in page.slice(&visible) {
            let base = BaseDates {
                due_at: q.due_at,
                unlock_at: q.unlock_at,
                lock_at: q.lock_at,
                only_visible_to_overrides: q.only_visible_to_overrides,
            };
            let due_dates = resolve_dates_visible_to(
                &base,
                q_ovs,
                &ov_students,
                &cp,
                me,
                &student_secs,
                active_sections_count,
                false,
            )?;
            let mut item = Map::new();
            item.insert("quiz_id".into(), Value::Number(q.id.into()));
            item.insert(
                "due_dates".into(),
                Value::Array(due_dates.iter().map(|d| d.to_json()).collect()),
            );
            if can_manage {
                let all_dates = resolve_dates_visible_to(
                    &base,
                    q_ovs,
                    &ov_students,
                    &cp,
                    me,
                    &student_secs,
                    active_sections_count,
                    true,
                )?;
                item.insert(
                    "all_dates".into(),
                    Value::Array(all_dates.iter().map(|d| d.to_json()).collect()),
                );
            }
            out.push(Value::Object(item));
        }

        let base_url = format!(
            "{}/api/v1/courses/{}/quizzes/assignment_overrides",
            call.origin, course.id
        );
        let link = page.link_header(&base_url, &call.params);
        let body = json!({ "quiz_assignment_overrides": out });
        let res = call.json(body);
        Ok(api::with_link(res, &link))
    } else {
        let asgs = qdb::list_course_new_quiz_assignments(
            pool,
            course.id,
            !can_manage,
            None,
            filter_ids.as_deref(),
        )
        .await?;
        let aids: Vec<i64> = asgs.iter().map(|a| a.id).collect();
        let all_ovs = qdb::active_overrides_for_quizzes(pool, &[], &aids).await?;
        let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
        let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
        let mut ovs_by_asg: HashMap<i64, Vec<&QuizOverrideRow>> = HashMap::new();
        for o in &all_ovs {
            if let Some(aid) = o.assignment_id {
                ovs_by_asg.entry(aid).or_default().push(o);
            }
        }

        let mut visible = Vec::with_capacity(asgs.len());
        for a in &asgs {
            let a_ovs = ovs_by_asg.get(&a.id).cloned().unwrap_or_default();
            if !cp.is_teacher_or_admin_for_da() {
                if a_ovs.iter().any(|o| o.context_module_id.is_some()) {
                    return Err(Fallback("new quiz module overrides visibility"));
                }
                if a.only_visible_to_overrides {
                    let Some(uid) = me else { continue };
                    let ok = a_ovs.iter().any(|o| {
                        !o.unassign_item
                            && match o.set_type.as_str() {
                                "Course" => true,
                                "CourseSection" => {
                                    o.set_id.is_some_and(|sid| student_secs.contains(&sid))
                                }
                                "ADHOC" => ov_students
                                    .get(&o.id)
                                    .is_some_and(|uids| uids.contains(&uid)),
                                _ => false,
                            }
                    });
                    if !ok {
                        continue;
                    }
                }
            }
            visible.push((a, a_ovs));
        }

        let Some(page) = Page::from_params(&call.params, visible.len()) else {
            return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
        };
        let mut out = Vec::new();
        for (a, a_ovs) in page.slice(&visible) {
            let base = BaseDates {
                due_at: a.due_at,
                unlock_at: a.unlock_at,
                lock_at: a.lock_at,
                only_visible_to_overrides: a.only_visible_to_overrides,
            };
            let due_dates = resolve_dates_visible_to(
                &base,
                a_ovs,
                &ov_students,
                &cp,
                me,
                &student_secs,
                active_sections_count,
                false,
            )?;
            let mut item = Map::new();
            item.insert("quiz_id".into(), Value::Number(a.id.into()));
            item.insert(
                "due_dates".into(),
                Value::Array(due_dates.iter().map(|d| d.to_json()).collect()),
            );
            if can_manage {
                let all_dates = resolve_dates_visible_to(
                    &base,
                    a_ovs,
                    &ov_students,
                    &cp,
                    me,
                    &student_secs,
                    active_sections_count,
                    true,
                )?;
                item.insert(
                    "all_dates".into(),
                    Value::Array(all_dates.iter().map(|d| d.to_json()).collect()),
                );
            }
            out.push(Value::Object(item));
        }

        let base_url = format!(
            "{}/api/v1/courses/{}/new_quizzes/assignment_overrides",
            call.origin, course.id
        );
        let link = page.link_header(&base_url, &call.params);
        let body = json!({ "quiz_assignment_overrides": out });
        let res = call.json(body);
        Ok(api::with_link(res, &link))
    }
}

/// `QuizzesNext::QuizzesApiController#index` (`GET /api/v1/courses/{course_id}/all_quizzes`).
async fn all_quizzes_action(call: Call, raw_course_id: String, lang: Option<String>) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;

    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let pool = call.ctx.app.db.default_pool();
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let mut cp = eval_course_perms(&mut perm, &course, me).await?;
    load_observer_context(pool, course.id, me, &mut cp).await?;

    if !cp.read {
        return Ok(unauthorized(&call));
    }
    if !quizzes_tab_enabled(&call, &mut perm, &course, me).await? {
        return Ok(call.error(ApiError::NotFound));
    }

    if qdb::course_has_master_course(pool, course.id).await? {
        return Err(Fallback("all_quizzes master course restrictions"));
    }
    // `log_api_asset_access(["quizzes.next", @context], ...)`: not for the
    // app's own requests (`in_app?`) or pages after the first
    let logs = crate::routes::groups_collab::is_token_request(&call)
        && call.params.get("page").map_or(0, crate::api::paginate::ruby_to_i) <= 1;
    if let (Some(uid), true) = (me, logs) {
        let _ = qdb::log_asset_user_access(
            pool,
            uid,
            "Course",
            course.id,
            course.root_account_id,
            &format!("quizzes.next:course_{}", course.id),
            "quizzes",
            "other",
            Some("quizzes"),
            call.ctx.clock.now_naive(),
        )
        .await;
    }

    let search = call.params.get("search_term").filter(|s| !s.is_empty());

    let quizzes =
        qdb::list_course_quizzes(pool, course.id, !cp.read_as_admin, search, None).await?;
    let only_pub_nq = !(cp.read_as_admin || cp.may_manage_assignments());
    let new_quizzes =
        qdb::list_course_new_quiz_assignments_full(pool, course.id, only_pub_nq, search).await?;

    let qids: Vec<i64> = quizzes.iter().map(|q| q.id).collect();
    let mut aids: Vec<i64> = quizzes.iter().filter_map(|q| q.assignment_id).collect();
    for nq in &new_quizzes {
        aids.push(nq.id);
    }
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &qids, &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let ovs_by_quiz = group_overrides_by_quiz(&quizzes, &all_ovs);
    let mut ovs_by_asg: HashMap<i64, Vec<&QuizOverrideRow>> = HashMap::new();
    for o in &all_ovs {
        if let Some(aid) = o.assignment_id {
            ovs_by_asg.entry(aid).or_default().push(o);
        }
    }
    let student_secs = if let Some(uid) = me {
        qdb::user_student_section_ids(pool, course.id, uid).await?
    } else {
        Vec::new()
    };

    enum AllQuizItem<'a> {
        Classic(&'a qdb::QuizRow, Vec<&'a QuizOverrideRow>),
        NewQuiz(&'a NewQuizFullRow, Vec<&'a QuizOverrideRow>),
    }

    let mut visible: Vec<AllQuizItem<'_>> = Vec::with_capacity(quizzes.len() + new_quizzes.len());
    for q in &quizzes {
        let q_ovs: Vec<&QuizOverrideRow> = ovs_by_quiz
            .get(&q.id)
            .map(|idxs| idxs.iter().map(|&i| &all_ovs[i]).collect())
            .unwrap_or_default();
        if quiz_visible_to_user(q, &cp, me, &q_ovs, &ov_students, &student_secs)? {
            visible.push(AllQuizItem::Classic(q, q_ovs));
        }
    }
    for nq in &new_quizzes {
        let nq_ovs = ovs_by_asg.get(&nq.id).cloned().unwrap_or_default();
        if new_quiz_visible_to_user(nq, &cp, me, &nq_ovs, &ov_students, &student_secs)? {
            visible.push(AllQuizItem::NewQuiz(nq, nq_ovs));
        }
    }

    let Some(page) = Page::from_params(&call.params, visible.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };

    let active_sections_count = qdb::course_active_section_count(pool, course.id).await?;
    let asg_meta_map = qdb::quiz_assignments_meta(pool, &aids).await?;
    let subs_quiz_ids = qdb::quiz_ids_with_student_submissions(pool, &qids).await?;
    let subs_asg_ids = qdb::assignment_ids_with_submissions(pool, &aids).await?;
    let ver_map = qdb::version_numbers_batch(pool, "Quizzes::Quiz", &qids).await?;
    let mod_quiz_ids = qdb::quiz_ids_in_modules(pool, course.id, &qids).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let in_paced = qdb::course_enable_paces(pool, course.id).await?;
    let periods = if has_gp {
        qdb::course_grading_periods(pool, course.id).await?
    } else {
        Vec::new()
    };
    let now = call.ctx.clock.now_naive();

    let opts = QuizJsonOpts::default();
    let mut out = Vec::new();
    for item in page.slice(&visible) {
        match item {
            AllQuizItem::Classic(q, q_ovs) => {
                let am = q.assignment_id.and_then(|aid| asg_meta_map.get(&aid));
                let rights = eval_quiz_rights(pool, &course, q, &cp, me, true, has_gp, call.ctx.clock.now_naive()).await?;
                let can_unpub = !subs_quiz_ids.contains(&q.id)
                    && q.assignment_id.is_none_or(|aid| !subs_asg_ids.contains(&aid));
                let ver = ver_map.get(&q.id).copied().unwrap_or(0);
                let v = serialize_quiz_json(
                    &call,
                    pool,
                    &course,
                    q,
                    am,
                    &cp,
                    &rights,
                    q_ovs,
                    &ov_students,
                    &student_secs,
                    active_sections_count,
                    ver,
                    can_unpub,
                    mod_quiz_ids.contains(&q.id),
                    in_paced,
                    &opts,
                )
                .await?;
                out.push(v);
            }
            AllQuizItem::NewQuiz(nq, nq_ovs) => {
                let me = call.ctx.login.as_ref().map(|l| l.user.id);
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
                    nq,
                    &cp,
                    nq_ovs,
                    &ov_students,
                    &student_secs,
                    active_sections_count,
                    in_paced,
                    &periods,
                    now,
                )
                .await?;
                out.push(v);
            }
        }
    }

    let base_url = format!("{}/api/v1/courses/{}/all_quizzes", call.origin, course.id);
    let link = page.link_header(&base_url, &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

/// The course rights `QuizzesNext::QuizSerializer#permissions` reads.
pub(super) struct NewQuizPerms {
    pub set_grading_scheme: bool,
    pub view_unpublished_items: bool,
    pub read_course_content: bool,
    pub select_final_grade: bool,
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn serialize_new_quiz_json(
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
    if let Some(desc) = &nq.description {
        if desc.contains("/files/")
            || desc.contains("$CANVAS_")
            || desc.contains("instructure_file_link")
        {
            return Err(Fallback("new quiz description user_content rewrite"));
        }
    }

    let base = BaseDates {
        due_at: nq.due_at,
        unlock_at: nq.unlock_at,
        lock_at: nq.lock_at,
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
        (nq.due_at, nq.lock_at, nq.unlock_at)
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
        && (eff_unlock.is_some_and(|u| u > now) || eff_lock.is_some_and(|l| l <= now));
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
pub(crate) async fn new_quiz_json_by_id(call: &Call, course_id: i64, asg_id: i64) -> Result<Option<Value>, Fallback> {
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
