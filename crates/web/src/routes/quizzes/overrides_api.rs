//! High-traffic quiz assignment overrides & all_quizzes API routes:
//! - `GET /api/v1/courses/{course_id}/quizzes/assignment_overrides` (103 reqs, 29 files)
//! - `GET /api/v1/courses/{course_id}/new_quizzes/assignment_overrides` (101 reqs, 29 files)
//! - `GET /api/v1/courses/{course_id}/all_quizzes` (27 reqs)

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::quizzes_store::{self as qdb, QuizOverrideRow};
use serde_json::{Map, Value, json};

use super::super::courses::{
    Outcome, accept_language, english, english_context, find_course, require_user, unauthorized,
};
use super::common::{
    BaseDates, QuizJsonOpts, eval_course_perms, eval_quiz_rights, group_overrides_by_quiz,
    load_course_perm, quiz_visible_to_user, resolve_dates_visible_to, serialize_quiz_json,
    quizzes_tab_enabled,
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
    let cp = eval_course_perms(&mut perm, &course, me).await?;

    if !cp.read {
        return Ok(unauthorized(&call));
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
    let cp = eval_course_perms(&mut perm, &course, me).await?;

    if !cp.read {
        return Ok(unauthorized(&call));
    }
    if !quizzes_tab_enabled(&call, &mut perm, &course, me).await? {
        return Ok(call.error(ApiError::NotFound));
    }

    // Token requests call `log_api_asset_access`
    if let Some(uid) = me {
        let _ = qdb::log_asset_user_access(
            pool,
            uid,
            "Course",
            course.id,
            course.root_account_id,
            &format!("quizzes:course_{}", course.id),
            "quizzes",
            "other",
            Some("quizzes"),
            call.ctx.clock.now_naive(),
        )
        .await;
    }

    let search = call.params.get("search_term").filter(|s| !s.is_empty());
    let new_quizzes = qdb::list_course_new_quiz_assignments(
        pool,
        course.id,
        !cp.read_as_admin,
        search,
        None,
    )
    .await?;
    if !new_quizzes.is_empty() {
        // New Quizzes external service `ListNewQuizzesWithQuestionCountService` + `QuizzesNext::QuizSerializer`
        return Err(Fallback("all_quizzes with quiz_lti assignments"));
    }

    if qdb::course_has_master_course(pool, course.id).await? {
        return Err(Fallback("all_quizzes master course restrictions"));
    }

    let quizzes =
        qdb::list_course_quizzes(pool, course.id, !cp.read_as_admin, search, None).await?;
    let qids: Vec<i64> = quizzes.iter().map(|q| q.id).collect();
    let aids: Vec<i64> = quizzes.iter().filter_map(|q| q.assignment_id).collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &qids, &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let ovs_by_quiz = group_overrides_by_quiz(&quizzes, &all_ovs);
    let student_secs = if let Some(uid) = me {
        qdb::user_student_section_ids(pool, course.id, uid).await?
    } else {
        Vec::new()
    };

    let mut visible = Vec::new();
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

    let active_sections_count = qdb::course_active_section_count(pool, course.id).await?;
    let asg_meta_map = qdb::quiz_assignments_meta(pool, &aids).await?;
    let subs_quiz_ids = qdb::quiz_ids_with_student_submissions(pool, &qids).await?;
    let subs_asg_ids = qdb::assignment_ids_with_submissions(pool, &aids).await?;
    let ver_map = qdb::version_numbers_batch(pool, "Quizzes::Quiz", &qids).await?;
    let mod_quiz_ids = qdb::quiz_ids_in_modules(pool, course.id, &qids).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let in_paced = qdb::course_enable_paces(pool, course.id).await?;

    let opts = QuizJsonOpts::default();
    let mut out = Vec::new();
    for (q, q_ovs) in page.slice(&visible) {
        let am = q.assignment_id.and_then(|aid| asg_meta_map.get(&aid));
        let rights = eval_quiz_rights(pool, &course, q, &cp, me, true, has_gp).await?;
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

    let base_url = format!("{}/api/v1/courses/{}/all_quizzes", call.origin, course.id);
    let link = page.link_header(&base_url, &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}
